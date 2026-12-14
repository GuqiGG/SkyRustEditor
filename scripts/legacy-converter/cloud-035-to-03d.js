#!/usr/bin/env node
'use strict';

/**
 * Convert the 0.15 / v53-54 volumetric-cloud block of a LVL0 LOD0 segment into
 * the 0.35.1 / v60+ sparse form.
 *
 * Format reference: SkyBstbake (`.meshes` unpacker) documents the per-version
 * layout; the field meanings below were verified against 0.15.1
 * `CloudBarn::SetCloudData` (0x9c8f3c) and 0.35.1 `sub_14A0F74` (same
 * function, annotated).
 *
 *   old (v<55):
 *     u32 present
 *     3i origin, 3i dims
 *     dims.x*dims.y*dims.z bytes  coarse 8-bit distance / density mask
 *     u32 binCount, 6*binCount bytes (3 x i16 bin coords)
 *     u32 distSize;  LZ4(dist)      // per bin distBinVoxDim^3 bytes
 *     u32 amb01Size; LZ4(amb01)     // per bin 8 * ambBinVoxDim^3 bytes
 *     u32 amb2Size;  LZ4(amb2)      // per bin ambBinVoxDim^3 bytes
 *     f32 voxelScale, u32 distBinVoxDim, u32 ambBinVoxDim
 *     proxy mesh: u32 vc, u32 ic, 16*vc bytes, 2*ic bytes
 *     [v>=54] u8
 *
 *   new (v>=60):
 *     u32 present
 *     3i origin, 3i dims
 *     u32 binCount, 6*binCount bytes
 *     u32 distSize, amb01Size, amb2Size, packedSize
 *     LZ4 blobs in that order; packed is 2 bytes per *dense* bin voxel
 *     f32 voxelScale, u32 distBinVoxDim, u32 ambBinVoxDim
 *
 * The per-bin distance grids changed their 8-bit encoding (old: 255 = solid
 * sentinel, 0 = empty sentinel; new: signed distance with 128 = surface and
 * 127 = solid sentinel). The mapping below was calibrated on Night_JarCave,
 * which ships in both 0.15 (v54) and 0.35.1 (v61):
 *
 *     e(d) = d == 255 ? 127 : d < 25 ? 128 : (d + 103) & 0xff
 *
 * The ambient chunks are byte-identical between the two bakes (90%+ equal),
 * so their compressed blobs are copied verbatim.
 *
 * The new "packed" dense grid is a 16-bit custom float (1 sign + 5 exponent +
 * 10 mantissa, exponent bias 15). On Night_JarCave it is a linear function of
 * the old 8-bit coarse mask for mask >= 28:
 *
 *     float = 0.436441 * mask - 10.490184
 *
 * with mask 1..27 clamped to +2.0 (just inside) and mask 0 mapped to -2.0
 * (empty sentinel, the old mask's outside value).
 */

const lz4 = require('./lib/lz4.js');

const OLD_DIST_SOLID = 255;
const OLD_DIST_EMPTY = 0;
const NEW_DIST_SOLID = 127;
const NEW_DIST_EMPTY = 128;
const DIST_SURFACE_OLD = 25;
const DIST_OFFSET = 103; // new = old + 103 (mod 256) for the gradient shell
const MASK_LINEAR_SLOPE = 0.436441;
const MASK_LINEAR_OFFSET = -10.490184;
// Deep interiors saturate at 255 in the old 8-bit mask, so the linear map loses
// their distance. The new bake stores the true SDF there; a 26-neighbour
// distance transform from the empty voxels reproduces it with corr 0.97 and
// MAE ~17 world units on Night_JarCave (calibrated scale below).
const INTERIOR_EDT_SCALE = 20.0;

function need(buf, p, n) {
  if (p + n > buf.length) throw new Error(`cloud block truncated (need ${n} at ${p}, size ${buf.length})`);
}

function readU32(buf, p) {
  need(buf, p, 4);
  return buf.readUInt32LE(p);
}

/**
 * Parse the old cloud block at `start`; returns the parsed fields plus `end`.
 */
function parseOldCloudBlock(dec, start, version) {
  let p = start;
  const present = readU32(dec, p); p += 4;
  if (present === 0) return { present: 0, end: p };

  need(dec, p, 24);
  const origin = [dec.readInt32LE(p), dec.readInt32LE(p + 4), dec.readInt32LE(p + 8)];
  const dims = [dec.readInt32LE(p + 12), dec.readInt32LE(p + 16), dec.readInt32LE(p + 20)];
  p += 24;
  const maskSize = Math.abs(dims[0] * dims[1] * dims[2]);
  need(dec, p, maskSize);
  const mask = dec.slice(p, p + maskSize);
  p += maskSize;

  const binCount = readU32(dec, p); p += 4;
  need(dec, p, 6 * binCount);
  const bins = dec.slice(p, p + 6 * binCount);
  p += 6 * binCount;

  const sizes = [readU32(dec, p), readU32(dec, p + 4), readU32(dec, p + 8)];
  p += 12;
  const chunks = [];
  for (const size of sizes) {
    need(dec, p, size);
    chunks.push(dec.slice(p, p + size));
    p += size;
  }

  need(dec, p, 12 + 8);
  const voxelScale = dec.readFloatLE(p);
  const distBinVoxDim = readU32(dec, p + 4);
  const ambBinVoxDim = readU32(dec, p + 8);
  p += 12;

  const proxyVertexCount = readU32(dec, p);
  const proxyIndexCount = readU32(dec, p + 4);
  p += 8;
  need(dec, p, 16 * proxyVertexCount + 2 * proxyIndexCount);
  p += 16 * proxyVertexCount + 2 * proxyIndexCount;

  if (version >= 0x36) p += 1;

  return {
    present: 1,
    origin,
    dims,
    maskSize,
    mask,
    binCount,
    bins,
    sizes,
    chunks,
    voxelScale,
    distBinVoxDim,
    ambBinVoxDim,
    proxy: { vertices: proxyVertexCount, indices: proxyIndexCount },
    end: p,
  };
}

/** old per-bin distance byte -> 0.35.1 signed-distance byte */
function convertDistByte(d) {
  if (d === OLD_DIST_SOLID) return NEW_DIST_SOLID;
  if (d < DIST_SURFACE_OLD) return NEW_DIST_EMPTY;
  return (d + DIST_OFFSET) & 0xff;
}

/** Encode a float into the 0.35.1 1-5-10 packed distance format. */
function packDistance(value) {
  const f = new Float32Array(1);
  const u = new Uint32Array(f.buffer);
  f[0] = value;
  const bits = u[0];
  const sign = (bits >>> 31) & 1;
  let exp = (bits >>> 23) & 0xff;
  let mant = bits & 0x7fffff;

  if (value === 0 || exp === 0) {
    // underflow: clamp to the smallest representable magnitude
    return (sign << 15) | 0;
  }
  // Round the 23-bit mantissa to 10 bits.
  let m10 = Math.round(mant / (1 << 13));
  if (m10 === 1024) {
    m10 = 0;
    exp += 1;
  }
  let e5 = exp - 112; // 0x38000000 has exponent 0x70 == 112 (2^-15)
  if (e5 < 0) { e5 = 0; m10 = 0; }
  if (e5 > 31) { e5 = 31; m10 = 1023; }
  return (sign << 15) | (e5 << 10) | m10;
}

/** Inverse of packDistance, for verification only. */
function unpackDistance(u16) {
  const f = new Float32Array(1);
  const u = new Uint32Array(f.buffer);
  u[0] = ((((u16 & 0x3ff) << 13) | (((u16 >> 10) & 0x1f) << 23) | ((u16 & 0x8000) ? 0x80000000 : 0)) + 0x38000000) >>> 0;
  return f[0];
}

/** old coarse mask byte -> packed 16-bit float bits */
function convertMaskByte(m, interiorEdt = 0) {
  if (m === OLD_DIST_EMPTY) return packDistance(-2.0);
  if (m < 28) return packDistance(2.0);
  if (m === OLD_DIST_SOLID) return packDistance(Math.max(2.0, interiorEdt * INTERIOR_EDT_SCALE));
  return packDistance(MASK_LINEAR_SLOPE * m + MASK_LINEAR_OFFSET);
}

/**
 * Distance (in coarse cells) from every voxel to the nearest mask==0 voxel,
 * 26-neighbourhood. Used for the saturated-solid interior values.
 */
function emptyDistanceTransform(mask, dims) {
  const [dx, dy, dz] = dims;
  const n = dx * dy * dz;
  const dist = new Int32Array(n).fill(-1);
  const queue = new Int32Array(n);
  let head = 0;
  let tail = 0;
  for (let i = 0; i < n; i++) {
    if (mask[i] === OLD_DIST_EMPTY) {
      dist[i] = 0;
      queue[tail++] = i;
    }
  }
  const plane = dx * dy;
  while (head < tail) {
    const i = queue[head++];
    const z = (i / plane) | 0;
    const rem = i - z * plane;
    const y = (rem / dx) | 0;
    const x = rem - y * dx;
    const d1 = dist[i] + 1;
    for (let oz = -1; oz <= 1; oz++) {
      const Z = z + oz;
      if (Z < 0 || Z >= dz) continue;
      for (let oy = -1; oy <= 1; oy++) {
        const Y = y + oy;
        if (Y < 0 || Y >= dy) continue;
        for (let ox = -1; ox <= 1; ox++) {
          if (!ox && !oy && !oz) continue;
          const X = x + ox;
          if (X < 0 || X >= dx) continue;
          const j = X + (Y + dy * Z) * dx;
          if (dist[j] === -1) {
            dist[j] = d1;
            queue[tail++] = j;
          }
        }
      }
    }
  }
  return dist;
}

/**
 * Build the v60+ cloud block from a parsed old block.
 * Returns { block, info }.
 */
function buildNewCloudBlock(old) {
  // Per-bin distance: decompress -> LUT -> recompress.
  const distRawSize = old.binCount * old.distBinVoxDim ** 3;
  let distRaw;
  try {
    distRaw = lz4.decompressBlock(old.chunks[0], distRawSize + 16);
  } catch (e) {
    throw new Error(`cloud dist chunk: ${e.message}`);
  }
  if (distRaw.length !== distRawSize) {
    throw new Error(`cloud dist chunk decompressed ${distRaw.length}, expected ${distRawSize}`);
  }
  const distConverted = Buffer.allocUnsafe(distRawSize);
  for (let i = 0; i < distRawSize; i++) distConverted[i] = convertDistByte(distRaw[i]);
  const distBlob = lz4.compressBlock(distConverted);

  // Ambient chunks keep their encoding: copy the compressed blobs verbatim.
  const amb01Blob = old.chunks[1];
  const amb2Blob = old.chunks[2];

  // Dense coarse grid: 2 bytes per bin voxel, custom float.
  const denseVox = old.maskSize;
  const edt = emptyDistanceTransform(old.mask, old.dims);
  const packed = Buffer.allocUnsafe(2 * denseVox);
  for (let i = 0; i < denseVox; i++) packed.writeUInt16LE(convertMaskByte(old.mask[i], edt[i]), i * 2);
  const packedBlob = lz4.compressBlock(packed);

  const header = Buffer.alloc(4 + 12 + 12 + 4 + 6 * old.binCount + 16);
  let p = 0;
  header.writeUInt32LE(1, p); p += 4; // present
  header.writeInt32LE(old.origin[0], p); header.writeInt32LE(old.origin[1], p + 4); header.writeInt32LE(old.origin[2], p + 8); p += 12;
  header.writeInt32LE(old.dims[0], p); header.writeInt32LE(old.dims[1], p + 4); header.writeInt32LE(old.dims[2], p + 8); p += 12;
  header.writeUInt32LE(old.binCount, p); p += 4;
  old.bins.copy(header, p); p += 6 * old.binCount;
  header.writeUInt32LE(distBlob.length, p); p += 4;
  header.writeUInt32LE(amb01Blob.length, p); p += 4;
  header.writeUInt32LE(amb2Blob.length, p); p += 4;
  header.writeUInt32LE(packedBlob.length, p); p += 4;

  // v60+ order: sizes, blobs, then voxelScale / voxel dims.
  const tail = Buffer.alloc(12);
  tail.writeFloatLE(old.voxelScale, 0);
  tail.writeUInt32LE(old.distBinVoxDim, 4);
  tail.writeUInt32LE(old.ambBinVoxDim, 8);

  const block = Buffer.concat([header, distBlob, amb01Blob, amb2Blob, packedBlob, tail]);
  return {
    block,
    info: {
      origin: old.origin,
      dims: old.dims,
      binCount: old.binCount,
      maskBytes: denseVox,
      distBytes: distRawSize,
      distBlob: distBlob.length,
      amb01Blob: amb01Blob.length,
      amb2Blob: amb2Blob.length,
      packedBlob: packedBlob.length,
      proxyDropped: old.proxy,
    },
  };
}

/**
 * Parse the v60+ cloud block (for verification / official-level inspection).
 */
function parseNewCloudBlock(dec, start) {
  let p = start;
  const present = readU32(dec, p); p += 4;
  if (present === 0) return { present: 0, end: p };
  need(dec, p, 24);
  const origin = [dec.readInt32LE(p), dec.readInt32LE(p + 4), dec.readInt32LE(p + 8)];
  const dims = [dec.readInt32LE(p + 12), dec.readInt32LE(p + 16), dec.readInt32LE(p + 20)];
  p += 24;
  const binCount = readU32(dec, p); p += 4;
  need(dec, p, 6 * binCount);
  const bins = dec.slice(p, p + 6 * binCount);
  p += 6 * binCount;
  const sizes = [readU32(dec, p), readU32(dec, p + 4), readU32(dec, p + 8), readU32(dec, p + 12)];
  p += 16;
  const chunks = [];
  for (const size of sizes) {
    need(dec, p, size);
    chunks.push(dec.slice(p, p + size));
    p += size;
  }
  need(dec, p, 12);
  const voxelScale = dec.readFloatLE(p);
  const distBinVoxDim = readU32(dec, p + 4);
  const ambBinVoxDim = readU32(dec, p + 8);
  p += 12;
  return { present: 1, origin, dims, binCount, bins, sizes, chunks, voxelScale, distBinVoxDim, ambBinVoxDim, end: p };
}

module.exports = {
  parseOldCloudBlock,
  parseNewCloudBlock,
  buildNewCloudBlock,
  convertDistByte,
  convertMaskByte,
  packDistance,
  unpackDistance,
};

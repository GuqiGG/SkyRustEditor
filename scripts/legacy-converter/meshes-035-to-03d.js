#!/usr/bin/env node
'use strict';

/**
 * Legacy LOD terrain groups, immediately after the mesh list.
 *
 *   u32 groupCount
 *   repeat:
 *     u32 groupBstGuid
 *     u8  flag
 *     Vector3, Vector3            (bounds)
 *     u32 vertexCount; u32 indexCount
 *     36 * vertexCount bytes      (terrain vertices, same 36-byte layout as 0x3D)
 *     u32 blobSize; blob[blobSize] (0 in SkyHub2)
 *     Vector3, Vector3, f32, u32 x4
 *     8 * tessCount bytes         (tessellation edge data)
 *     u32 x3                      (aux array counts)
 *     4*c0 + 2*c1 + 4*c2 bytes    (aux arrays)
 *     if c1 == 0: 2 * indexCount bytes   (uint16 indices)   <-- what we need
 *
 * The 0x3D tail replaces this with meshopt-compressed vertex/index buffers:
 *   u32 gateCount (=0)
 *   u32 skirtCount; repeat { u32 vtxCount, u32 vtxBlobLen, blob, u32 idxCount, u32 idxBlobLen, blob }
 *   u32 tailCount (=0)
 */
function parseTerrainGroups(dec, start) {
  let p = start;
  const need = (n) => {
    if (p + n > dec.length) throw new Error('terrain section out of bounds');
  };
  const u32 = () => {
    need(4);
    const v = dec.readUInt32LE(p);
    p += 4;
    return v;
  };

  const groupCount = u32();
  if (groupCount > 64) return { groups: null, reason: `unexpected group count ${groupCount}` };

  const groups = [];
  for (let g = 0; g < groupCount; g++) {
    u32(); // bstGuid
    p += 1; // flag
    p += 24; // bounds
    const vertexCount = u32();
    const indexCount = u32();
    if (vertexCount < 3 || vertexCount > 2_000_000) return { groups: null, reason: `bad vertex count ${vertexCount}` };
    if (indexCount < 3 || indexCount % 3 !== 0 || indexCount > 10_000_000) {
      return { groups: null, reason: `bad index count ${indexCount}` };
    }
    need(36 * vertexCount);
    const vertices = dec.slice(p, p + 36 * vertexCount);
    p += 36 * vertexCount;

    const blobSize = u32();
    if (blobSize > 8_000_000) return { groups: null, reason: `bad blob size ${blobSize}` };
    need(blobSize);
    p += blobSize;

    p += 12 + 12 + 4; // vectors + float
    u32(); u32(); u32();
    const tessCount = u32();
    if (tessCount > 4_000_000) return { groups: null, reason: `bad tess count ${tessCount}` };
    need(8 * tessCount);
    p += 8 * tessCount;

    const aux0 = u32();
    const aux1 = u32();
    const aux2 = u32();
    if (aux1 !== 0) {
      return { groups: null, reason: 'tessellated index generation (aux1 != 0) is not supported yet' };
    }
    // stream order: 4*aux1, 2*aux2, 4*aux0
    need(4 * aux1 + 2 * aux2 + 4 * aux0);
    p += 4 * aux1 + 2 * aux2 + 4 * aux0;

    need(2 * indexCount);
    // Copy: the meshopt encoder wraps the buffer in a Uint16Array, which needs
    // an even byteOffset; a subarray of the LOD stream is not guaranteed to be.
    const indices = Buffer.from(dec.slice(p, p + 2 * indexCount));
    p += 2 * indexCount;

    // Indices must stay inside the vertex buffer; otherwise the group layout is wrong.
    for (let i = 0; i < indexCount; i++) {
      if (indices.readUInt16LE(i * 2) >= vertexCount) {
        return { groups: null, reason: `index out of range in group ${g}` };
      }
    }

    groups.push({ vertexCount, indexCount, vertices, indices });
  }

  return { groups, end: p };
}

/**
 * 0x3D LOD0 tail (sub_18C92AC): cloud block, skirt meshes, occluder.
 *
 * The meshopt records here are *skirts*, not terrain - since v56 the terrain
 * itself lives in the GEO0 container section (see geo0-035-to-03d.js). 0.15's
 * skirt data is a mesh of 40-byte vertices; 0x3D stores the same mesh as a
 * 36-byte meshopt vertex stream (the trailing 4 bytes per vertex are dropped).
 */
async function buildLodTail(dec, terrainStart, options = {}) {
  const parsed = parseTerrainGroups(dec, terrainStart);
  if (!parsed.groups) {
    throw new Error(`unsupported terrain data: ${parsed.reason}`);
  }

  const info = {
    groups: parsed.groups.length,
    vertices: 0,
    indices: 0,
    bytes: 0,
    oldSectionEnd: parsed.end,
    occluder: null,
    skirt: null,
    cloud: null,
  };

  // 0x35 tail order (LevelData::LoadLod, 0.15.1): cloud bake data, skirt
  // chains (SkirtData), occluder. 0x3D keeps all three, with the cloud block
  // re-encoded and the skirt chains replaced by meshopt skirt meshes.
  let cloudBlock = Buffer.alloc(4);
  const cloud = parseOldCloudBlock(dec, parsed.end, options.version);
  info.cloud = cloud.present
    ? {
        origin: cloud.origin,
        dims: cloud.dims,
        binCount: cloud.binCount,
        maskBytes: cloud.maskSize,
        compressed: cloud.sizes,
        voxelScale: cloud.voxelScale,
        distBinVoxDim: cloud.distBinVoxDim,
        ambBinVoxDim: cloud.ambBinVoxDim,
        proxy: cloud.proxy,
      }
    : { present: 0 };

  const skirts = parseOldSkirtMeshes(dec, cloud.end);
  info.skirt = { meshes: skirts.meshes.length, vertices: 0, indices: 0 };
  const skirtParts = [];
  const su32 = (v) => {
    const b = Buffer.allocUnsafe(4);
    b.writeUInt32LE(v >>> 0);
    skirtParts.push(b);
  };
  su32(skirts.meshes.length);
  for (const mesh of skirts.meshes) {
    const vertexBlob = Buffer.from(
      MeshoptEncoder.encodeVertexBuffer(mesh.vertices, mesh.vertexCount, 36)
    );
    // The encoder needs an even byteOffset for Uint16Array views.
    const indices = Buffer.from(mesh.indices);
    const indexBlob = Buffer.from(
      MeshoptEncoder.encodeIndexBuffer(indices, mesh.indexCount, 2)
    );
    su32(mesh.vertexCount);
    su32(vertexBlob.length);
    skirtParts.push(vertexBlob);
    su32(mesh.indexCount);
    su32(indexBlob.length);
    skirtParts.push(indexBlob);
    info.skirt.vertices += mesh.vertexCount;
    info.skirt.indices += mesh.indexCount;
  }
  const skirtBlock = Buffer.concat(skirtParts);
  info.skirt.bytes = skirtBlock.length;

  const occ = parseOldOccluder(dec, skirts.end);
  if (occ.end !== dec.length) throw new Error('unexpected bytes after legacy LOD0 occluder');
  const extra = dec.slice(skirts.end);
  info.occluder = { entries: occ.entries, vertices: occ.vertices, indices: occ.indices, bytes: extra.length };

  if (cloud.present) {
    if (options.cloudConversion === false) {
      info.cloud.note = 'conversion disabled (--no-cloud-conversion)';
    } else {
      const converted = buildNewCloudBlock(cloud);
      cloudBlock = converted.block;
      info.cloud.converted = converted.info;
    }
  }
  const tail = Buffer.concat([cloudBlock, skirtBlock, extra]);
  info.bytes = tail.length;
  return { tail, terrain: info, groups: parsed.groups };
}

/**
 * 0x35/0x36 skirt block (SkirtData, v<57 layout):
 *
 *   u32 count
 *   per mesh: u32 vertexCount, vertexCount x 40B (36B vertex + 4B userData),
 *             u32 indexCount, indexCount x u16
 *
 * 0x3D keeps the same mesh but stores 36-byte vertices in meshopt streams.
 */
function parseOldSkirtMeshes(dec, start) {
  let p = start;
  const need = (n) => {
    if (p + n > dec.length) throw new Error('skirt section out of bounds');
  };
  const u32 = () => {
    need(4);
    const v = dec.readUInt32LE(p);
    p += 4;
    return v;
  };

  const count = u32();
  if (count > 100_000) throw new Error('bad skirt mesh count');
  const meshes = [];
  let totalVerts = 0;
  let totalIndices = 0;
  for (let i = 0; i < count; i++) {
    const vertexCount = u32();
    if (vertexCount > 2_000_000) throw new Error('bad skirt vertex count');
    need(40 * vertexCount);
    const raw = dec.slice(p, p + 40 * vertexCount);
    p += 40 * vertexCount;
    const vertices = Buffer.allocUnsafe(36 * vertexCount);
    for (let v = 0; v < vertexCount; v++) {
      raw.copy(vertices, v * 36, v * 40, v * 40 + 36);
    }
    const indexCount = u32();
    if (indexCount > 4_000_000) throw new Error('bad skirt index count');
    need(2 * indexCount);
    const indices = Buffer.from(dec.slice(p, p + 2 * indexCount));
    p += 2 * indexCount;
    meshes.push({ vertexCount, vertices, indexCount, indices });
    totalVerts += vertexCount;
    totalIndices += indexCount;
  }
  return { meshes, end: p, info: { meshes: count, vertices: totalVerts, indices: totalIndices } };
}

/** Parse the 0x35 occluder section (identical layout to 0x3D section 3). */
function parseOldOccluder(dec, start) {
  let p = start;
  const need = (n) => {
    if (p + n > dec.length) throw new Error('occluder section out of bounds');
  };
  const u32 = () => {
    need(4);
    const v = dec.readUInt32LE(p);
    p += 4;
    return v;
  };

  const entries = u32();
  if (entries > 1024) throw new Error('bad occluder entry count');
  let vertices = 0;
  let indices = 0;
  for (let i = 0; i < entries; i++) {
    const a = u32();
    const b = u32();
    need(16 * a + 2 * b);
    p += 16 * a + 2 * b;
    vertices += a;
    indices += b;
  }
  return { entries, vertices, indices, end: p };
}

/**
 * BstBaked.meshes 0x33–0x36 -> 0x3D converter.
 *
 * Format evidence (IDA):
 *   - LevelData::Write / BinaryFile::SerializeTOC (0.15.1, symbols)
 *   - LevelData::Load / sub_18CB250 + sub_18C92AC (0.35.1, libBootloader.so)
 *
 * Container (both versions):
 *   0x00 u32 magic 'LVL0' (0x304C564C)
 *   0x04 u32 version
 *   0x08 u8  sectionCount, then count * { char[4] name, u32 offset, u32 length }
 *        (TOC area is 0x64 bytes; entries start at 0x0C, 12 bytes each)
 *   0x6C u32 (read when version >= 0x35)
 *   0x6C (0x70 since 0x35) six f32 bounds
 *   0x84 (0x88 since 0x35) earliest section offset
 *
 * Every section payload is a raw LZ4 block (no frame header), decompressed with
 * LZ4_decompress_safe.
 *
 * LOD section, decompressed:
 *   u32 materialBindingCount
 *   repeat:
 *     u32 nameLen; char name[nameLen]
 *     u32 flags
 *     u32 submeshCount
 *     u8  singleVertex
 *     repeat submeshCount:
 *       u32 vertexCount
 *       u32 indexByteCount
 *       (singleVertex ? 12 : 12 * vertexCount) bytes   // opaque packed baked lighting
 *       indexByteCount bytes                            // opaque per-triangle data
 *   [legacy] terrain groups (see parseTerrainGroups)
 *   Both layouts then contain cloud, skirt, and occluder blocks.
 */

const fs = require('fs');
const lz4 = require('./lib/lz4.js');
const MeshoptEncoder = require('./lib/meshopt_encoder.js');
const MeshoptDecoder = require('./lib/meshopt_decoder.js');
const { parseOldCloudBlock, buildNewCloudBlock } = require('./cloud-035-to-03d.js');
const { buildGeo0, parseGeo0, decodeGeo0Vertices } = require('./geo0-035-to-03d.js');

const MAGIC = 0x304c564c;
const TOC_BASE = 0x08;
const TOC_SIZE = 0x64;
const TOC_ENTRY_BASE = TOC_BASE + 4; // 0x0C
const HEADER_SIZE = 0x88;
const MIN_LOD_VERSION = 0x3c;
const TARGET_VERSION = 0x3d;

function parseToc(buf, headerSize = HEADER_SIZE) {
  if (buf.length < headerSize) throw new Error('truncated LVL0 header');
  const count = buf[TOC_BASE];
  if (4 + 12 * count > TOC_SIZE) throw new Error('invalid LVL0 section count');
  const entries = [];
  for (let i = 0; i < count; i++) {
    const off = TOC_ENTRY_BASE + i * 12;
    entries.push({
      name: buf.slice(off, off + 4).toString('ascii'),
      offset: buf.readUInt32LE(off + 4),
      length: buf.readUInt32LE(off + 8),
    });
  }
  let end = headerSize;
  for (const entry of [...entries].sort((a, b) => a.offset - b.offset)) {
    if (entry.offset < end || !entry.length || entry.offset + entry.length > buf.length) {
      throw new Error(`invalid LVL0 section range for ${entry.name}`);
    }
    end = entry.offset + entry.length;
  }
  return entries;
}

/** Walk the decompressed LOD stream and return the byte length of the mesh list. */
function meshListEnd(dec) {
  let p = 0;
  const names = [];
  const readU32 = () => {
    if (p + 4 > dec.length) throw new Error(`LOD truncated at ${p}`);
    const v = dec.readUInt32LE(p);
    p += 4;
    return v;
  };

  const meshCount = readU32();
  for (let i = 0; i < meshCount; i++) {
    const nameLen = readU32();
    if (nameLen > 200 || p + nameLen > dec.length) {
      throw new Error(`bad name length ${nameLen} for mesh #${i} at ${p}`);
    }
    names.push(dec.slice(p, p + nameLen).toString('utf8'));
    p += nameLen;
    readU32(); // flags
    const submeshCount = readU32();
    if (submeshCount > 64) throw new Error(`bad submesh count ${submeshCount} for mesh #${i}`);
    if (p >= dec.length || dec[p] > 1) throw new Error(`bad singleVertex flag for mesh #${i}`);
    const singleVertex = dec[p++];
    for (let s = 0; s < submeshCount; s++) {
      const vertexCount = readU32();
      const indexBytes = readU32();
      p += (singleVertex ? 12 : 12 * vertexCount) + indexBytes;
      if (p > dec.length) throw new Error(`mesh #${i} submesh #${s} out of bounds`);
    }
  }
  return { meshCount, end: p, names };
}

function buildContainer({ version, tocField, boundsA, boundsB, sections }) {
  const buf = Buffer.alloc(HEADER_SIZE);
  buf.writeUInt32LE(MAGIC, 0);
  buf.writeUInt32LE(version, 4);

  // TOC: count byte + entries, plus the two bytes the writer left as 0xFF in
  // 0x35 files. Zero is what the current writer emits.
  buf[TOC_BASE] = sections.length;

  let cursor = HEADER_SIZE;
  const payload = [];
  for (let i = 0; i < sections.length; i++) {
    const e = TOC_ENTRY_BASE + i * 12;
    buf.write(sections[i].name, e, 4, 'ascii');
    buf.writeUInt32LE(cursor, e + 4);
    buf.writeUInt32LE(sections[i].data.length, e + 8);
    payload.push(sections[i].data);
    cursor += sections[i].data.length;
  }

  buf.writeUInt32LE(tocField >>> 0, 0x6c);
  boundsA.copy(buf, 0x70);
  boundsB.copy(buf, 0x7c);

  return Buffer.concat([buf, ...payload]);
}

async function convert(inputFile, outputFile, options = {}) {
  await Promise.all([MeshoptEncoder.ready, MeshoptDecoder.ready]);

  const src = fs.readFileSync(inputFile);
  if (src.length < 8 || src.readUInt32LE(0) !== MAGIC) throw new Error('not a LVL0 file');
  const srcVersion = src.readUInt32LE(4);
  if (srcVersion < 0x33 || srcVersion > 0x36) {
    throw new Error(`unsupported LVL0 source version 0x${srcVersion.toString(16)}`);
  }

  const boundsOffset = srcVersion < 0x35 ? 0x6c : 0x70;
  const toc = parseToc(src, boundsOffset + 24);
  const [lodEntry] = toc;
  if (toc.length !== 1 || lodEntry.name !== 'LOD0') {
    throw new Error('expected a single legacy LOD0 section');
  }

  const lodRaw = src.slice(lodEntry.offset, lodEntry.offset + lodEntry.length);
  const lodDec = lz4.decompressBlock(lodRaw, 64 * 1024 * 1024);
  const { meshCount, end, names } = meshListEnd(lodDec);

  // The old 0x35 terrain groups become the 0x3D GEO0 section; the LOD0 tail
  // carries the cloud block, the converted skirt meshes and the occluder.
  const { tail, terrain, groups } = await buildLodTail(lodDec, end, { ...options, version: srcVersion });
  const convertedDec = Buffer.concat([lodDec.slice(0, end), tail]);

  const convertedRaw = lz4.compressBlock(convertedDec);
  const geo = await buildGeo0(groups);
  terrain.geo0 = geo.info;
  const out = buildContainer({
    version: TARGET_VERSION,
    tocField: srcVersion < 0x35 ? 0 : src.readUInt32LE(0x6c),
    boundsA: src.slice(boundsOffset, boundsOffset + 12),
    boundsB: src.slice(boundsOffset + 12, boundsOffset + 24),
    sections: [
      { name: 'GEO0', data: geo.section },
      { name: 'LOD0', data: convertedRaw },
    ],
  });

  if (options.verify && !(await verifyBuffer(out))) throw new Error('output verification failed');
  fs.writeFileSync(outputFile, out, { flag: 'wx' });
  return {
    srcVersion,
    srcSize: src.length,
    outSize: out.length,
    meshCount,
    lodDecSize: lodDec.length,
    kept: end,
    droppedOldTail: lodDec.length - end,
    terrain,
    lodCompressed: convertedRaw.length,
    names,
  };
}

/**
 * Parse the 0x3D LOD0 tail (sub_18C92AC order): cloud block, skirt meshopt
 * records, occluder records. Since v56 the terrain lives in GEO0; these
 * meshopt records are skirts.
 */
function parseLodTail(dec, start) {
  let p = start;
  const need = (n) => {
    if (p + n > dec.length) throw new Error(`LOD tail out of bounds at ${p}`);
  };
  const u32 = () => {
    need(4);
    const v = dec.readUInt32LE(p);
    p += 4;
    return v;
  };

  const cloudPresent = u32();
  let cloudCells = 0;
  let cloudBlobs = [0, 0, 0, 0];
  if (cloudPresent) {
    need(24);
    p += 24;
    cloudCells = u32();
    need(6 * cloudCells);
    p += 6 * cloudCells;
    cloudBlobs = [u32(), u32(), u32(), u32()];
    need(cloudBlobs.reduce((a, b) => a + b, 0) + 12);
    p += cloudBlobs.reduce((a, b) => a + b, 0);
    p += 4;
    u32();
    u32();
  }

  const cloudEnd = p; // first skirt record starts here
  const skirtCount = u32();
  let vertices = 0;
  let indices = 0;
  for (let i = 0; i < skirtCount; i++) {
    const vc = u32();
    const vb = u32();
    need(vb);
    p += vb;
    const ic = u32();
    const ib = u32();
    need(ib);
    p += ib;
    vertices += vc;
    indices += ic;
  }

  const extraCount = u32();
  for (let i = 0; i < extraCount; i++) {
    const a = u32();
    const b = u32();
    need(16 * a + 2 * b);
    p += 16 * a + 2 * b;
  }

  return { cloudPresent, cloudCells, cloudBlobs, cloudEnd, skirtCount, vertices, indices, extraCount, end: p };
}

/** Re-parse the produced file the same way the 0.35.1 loader would. */
async function verifyBuffer(buf) {
  await Promise.all([MeshoptEncoder.ready, MeshoptDecoder.ready]);
  const checks = [];
  checks.push(['magic', buf.readUInt32LE(0) === MAGIC]);
  const ver = buf.readUInt32LE(4);
  checks.push(['version 0x3C/0x3D', (ver & 0xfffffffe) === MIN_LOD_VERSION]);
  const toc = parseToc(buf);
  const lod = toc.find((e) => e.name === 'LOD0');
  checks.push(['LOD0 present', !!lod]);
  if (lod) {
    checks.push(['LOD0 ends at EOF', lod.offset + lod.length === buf.length]);
    const dec = lz4.decompressBlock(buf.slice(lod.offset, lod.offset + lod.length), 64 * 1024 * 1024);
    const { meshCount, end } = meshListEnd(dec);
    let tail = null;
    try {
      tail = parseLodTail(dec, end);
      checks.push(['tail consumes whole segment', tail.end === dec.length]);
      checks.push(['valid cloud presence flag', tail.cloudPresent <= 1]);
    } catch (e) {
      checks.push([`tail parse (${e.message})`, false]);
    }
    if (tail && tail.skirtCount) {
      // Decode the first skirt mesh to prove the meshopt blobs are valid.
      let ok = true;
      try {
        let p = tail.cloudEnd + 4; // skip skirt count, point at first record
        const vc = dec.readUInt32LE(p);
        const vb = dec.readUInt32LE(p + 4);
        const vblob = dec.slice(p + 8, p + 8 + vb);
        const out = Buffer.alloc(vc * 36);
        MeshoptDecoder.decodeVertexBuffer(out, vc, 36, vblob);
        const q = p + 8 + vb;
        const ic = dec.readUInt32LE(q);
        const ib = dec.readUInt32LE(q + 4);
        const iblob = dec.slice(q + 8, q + 8 + ib);
        const iout = Buffer.alloc(ic * 2);
        MeshoptDecoder.decodeIndexBuffer(iout, ic, 2, iblob);
        let maxIndex = 0;
        for (let i = 0; i < ic; i++) maxIndex = Math.max(maxIndex, iout.readUInt16LE(i * 2));
        ok = maxIndex < vc;
      } catch (e) {
        ok = false;
      }
      checks.push(['skirt meshopt blobs decode', ok]);
    }
    console.log(
      `  meshes: ${meshCount}, decompressed: ${dec.length}, meshlists: ${end}` +
      (tail ? `, skirts: ${tail.skirtCount} (${tail.vertices} vtx / ${tail.indices} idx)` : '')
    );
  }

  const geoEntry = toc.find((e) => e.name === 'GEO0');
  checks.push(['GEO0 present', !!geoEntry]);
  if (geoEntry) {
    const geo = buf.slice(geoEntry.offset, geoEntry.offset + geoEntry.length);
    let parsed = null;
    try {
      parsed = parseGeo0(geo);
      checks.push(['GEO0 structure valid', true]);
    } catch (e) {
      checks.push([`GEO0 parse (${e.message})`, false]);
    }
    if (parsed) {
      checks.push(['GEO0 vertices decode', await decodeGeo0Vertices(geo, parsed).then(() => true).catch(() => false)]);
      console.log(
        `  geo0: ${parsed.vertexCount} vtx, ${parsed.indexBytes} index bytes, ${parsed.patchCount} patches,` +
        ` arrays ${parsed.arrayCounts.join('/')}`
      );
    }
  }
  let ok = true;
  for (const [name, pass] of checks) {
    console.log(`  ${pass ? 'OK  ' : 'FAIL'} ${name}`);
    ok = ok && pass;
  }
  return ok;
}

async function verify(file) {
  return verifyBuffer(fs.readFileSync(file));
}

if (require.main === module) {
  const [input, output, ...flags] = process.argv.slice(2);
  if (!input || !output || output.startsWith('--') || flags.some((flag) => flag !== '--verify')) {
    console.error('usage: node meshes-035-to-03d.js IN OUT [--verify]');
    process.exitCode = 1;
  } else {
    convert(input, output, { verify: flags.includes('--verify') })
      .then(({ srcVersion, meshCount, terrain }) => {
        console.log(`Converted 0x${srcVersion.toString(16)} to 0x3D: ${meshCount} baked meshes, ${terrain.geo0.patches} terrain patches`);
      })
      .catch((error) => {
        console.error(error.message);
        process.exitCode = 1;
      });
  }
}

module.exports = { convert, verify, parseToc, meshListEnd, parseTerrainGroups, parseLodTail };

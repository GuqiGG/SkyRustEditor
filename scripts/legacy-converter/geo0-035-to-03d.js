#!/usr/bin/env node
'use strict';

/**
 * Build a 0.35.1 `GEO0` section from 0.15 terrain groups.
 *
 * Since v56 the terrain lives in the `GEO0` container section, not in the LOD0
 * stream (the meshopt records in LOD0 are *skirt* meshes - the loader passes
 * them to the "ObjectSkirt" batch). v57+ GEO0 layout (verified against
 * SkyBstbake and 0.35.1 LevelData::LoadLod / sub_18C92AC):
 *
 *   u32 indexBytes          total bytes of 3-byte triangle indices
 *   u32 vertexCount
 *   u32 patchCountA
 *   u32 patchCountB
 *   u32 arrayCcount
 *   [vertexCount != 0] u32 vertexBlobSize + meshopt vertex blob (stride 36)
 *   indexBytes bytes        per triangle 3 x u8, local to the patch
 *   (A+B) x 56B patch table {
 *       u32 indexByteOffset   global offset into the index bytes
 *       u32 vertexStart       global vertex index
 *       u32 arrayCOffset    (cumulative arrayC index; `layer` entries follow)
 *       u16 indexByteLength
 *       u8  vertexCount       (<= 255, index bytes are u8)
 *       u8  layer             (observed 1..5, per terrain layer/group)
 *       f32 x3 aabbMin
 *       f32 x3 aabbMax
 *       16 bytes metadata     (zero in many official patches)
 *   }
 *   arrayCcount x 8 bytes
 *   [v61] wayfinder region grid (omitted when absent)
 *
 * The patch table partitions the vertex buffer exactly: vertexStart is the
 * running sum of the per-patch vertex counts, and the index bytes are local
 * offsets (the engine adds vertexStart).
 */

const MeshoptEncoder = require('./lib/meshopt_encoder.js');
const MeshoptDecoder = require('./lib/meshopt_decoder.js');

const HEADER_SIZE = 20;
const PATCH_STRIDE = 56;
const MAX_PATCH_VERTS = 255; // u8 vertexCount
const MAX_PATCH_TRIS = 255; // u8 arrayC triangle count
const MAX_PATCH_INDEX_BYTES = 0xffff; // u16 indexByteLength

function pushU32(arr, v) {
  const b = Buffer.allocUnsafe(4);
  b.writeUInt32LE(v >>> 0);
  arr.push(b);
}

/**
 * Split one terrain group into patches and append them to the GEO0 builder
 * state. Vertices are re-indexed per patch, so the global buffer is the
 * concatenation of patch-local vertex sets (which is exactly what the engine
 * expects: patches partition the buffer).
 */
function addGroup(state, group) {
  const idx = group.indices;
  const verts = group.vertices;
  const triCount = Math.floor(group.indexCount / 3);
  const local = new Map(); // original vertex -> local index
  let order = []; // original vertex indices in local order
  let tris = []; // [a,b,c] local indices
  let batchStart = -1;

  const aabb = () => {
    const min = [Infinity, Infinity, Infinity];
    const max = [-Infinity, -Infinity, -Infinity];
    for (const oi of order) {
      const o = oi * 36;
      for (let k = 0; k < 3; k++) {
        const v = verts.readFloatLE(o + k * 4);
        if (v < min[k]) min[k] = v;
        if (v > max[k]) max[k] = v;
      }
    }
    return { min, max };
  };

  const flush = () => {
    if (!tris.length) return;
    const ibByteLen = tris.length * 3;
    if (ibByteLen > MAX_PATCH_INDEX_BYTES) throw new Error('GEO0 patch index bytes overflow');
    if (order.length > MAX_PATCH_VERTS) throw new Error('GEO0 patch vertex overflow');
    if (tris.length > MAX_PATCH_TRIS) throw new Error('GEO0 patch triangle overflow');

    const vertexStart = state.vertexCount;
    const indexByteOffset = state.indexByteTotal;
    const indexBuf = Buffer.allocUnsafe(ibByteLen);
    let q = 0;
    for (const t of tris) {
      indexBuf[q++] = t[0];
      indexBuf[q++] = t[1];
      indexBuf[q++] = t[2];
    }
    state.indexBytes.push(indexBuf);
    for (const oi of order) state.vertexBlob.push(verts.slice(oi * 36, oi * 36 + 36));
    const box = aabb();

    // arrayC: one 8-byte entry per (patch, material). The 0.35.1 terrain barn
    // (sub_236B5CC) reads material = entry[0], triangles = entry[1],
    // vertices = entry[2]; patches reference `layer` consecutive entries
    // starting at patch+8. Counts are:
    //   triangles: patch triangles touching the material with weight > 0
    //   vertices:  distinct patch vertices referenced by those triangles
    // (verified against every arrayC entry of Night_JarCave / Prairie_Village).
    const matSlot = new Map();
    const matIds = [];
    for (const oi of order) {
      const o = oi * 36;
      for (let j = 0; j < 4; j++) {
        const id = verts[o + 16 + j];
        const w = verts[o + 20 + j];
        if (id !== 0 && w > 0 && !matSlot.has(id)) {
          matSlot.set(id, matIds.length);
          matIds.push(id);
        }
      }
    }
    const triCounts = new Array(matIds.length).fill(0);
    const vertSets = matIds.map(() => new Set());
    const triMin = new Array(matIds.length).fill(Infinity);
    const triMax = new Array(matIds.length).fill(-1);
    for (let ti = 0; ti < tris.length; ti++) {
      const t = tris[ti];
      const hit = new Set();
      for (const li of t) {
        const o = order[li] * 36;
        for (let j = 0; j < 4; j++) {
          const id = verts[o + 16 + j];
          const w = verts[o + 20 + j];
          if (id !== 0 && w > 0) hit.add(matSlot.get(id));
        }
      }
      for (const mi of hit) {
        triCounts[mi]++;
        if (ti < triMin[mi]) triMin[mi] = ti;
        if (ti > triMax[mi]) triMax[mi] = ti;
        for (const li of t) vertSets[mi].add(li);
      }
    }
    // The vertex range stored in arrayC is the min/max patch-local vertex that
    // carries the material (weight > 0), not just the endpoints of its
    // triangles: 803/803 official Prairie_Village entries match this rule.
    const vertMin = new Array(matIds.length).fill(Infinity);
    const vertMax = new Array(matIds.length).fill(-1);
    for (let li = 0; li < order.length; li++) {
      const o = order[li] * 36;
      for (let j = 0; j < 4; j++) {
        const id = verts[o + 16 + j];
        const w = verts[o + 20 + j];
        if (id !== 0 && w > 0) {
          const mi = matSlot.get(id);
          if (li < vertMin[mi]) vertMin[mi] = li;
          if (li > vertMax[mi]) vertMax[mi] = li;
        }
      }
    }
    const arrayCOffset = state.arrayCCount;
    state.arrayCCount += matIds.length;
    for (let mi = 0; mi < matIds.length; mi++) {
      if (triCounts[mi] > 255 || vertSets[mi].size > 255) {
        throw new Error('GEO0 arrayC count overflow');
      }
      const ent = Buffer.alloc(8);
      ent[0] = matIds[mi];
      ent[1] = triCounts[mi];
      ent[2] = vertSets[mi].size;
      ent[3] = triMax[mi] < 0 ? 0 : triMin[mi];
      ent[4] = triMax[mi] < 0 ? 0 : triMax[mi];
      ent[5] = vertMax[mi] < 0 ? 0 : vertMin[mi];
      ent[6] = vertMax[mi] < 0 ? 0 : vertMax[mi];
      state.arrayC.push(ent);
    }

    const entry = Buffer.alloc(PATCH_STRIDE);
    entry.writeUInt32LE(indexByteOffset, 0);
    entry.writeUInt32LE(vertexStart, 4);
    entry.writeUInt32LE(arrayCOffset, 8);
    entry.writeUInt16LE(ibByteLen, 12);
    entry.writeUInt8(order.length, 14);
    entry.writeUInt8(matIds.length & 0xff, 15);
    entry.writeFloatLE(box.min[0], 16);
    entry.writeFloatLE(box.min[1], 20);
    entry.writeFloatLE(box.min[2], 24);
    entry.writeFloatLE(box.max[0], 28);
    entry.writeFloatLE(box.max[1], 32);
    entry.writeFloatLE(box.max[2], 36);
    state.patchTable.push(entry);

    state.patchCount++;
    state.vertexCount += order.length;
    state.indexByteTotal += ibByteLen;

    local.clear();
    order = [];
    tris = [];
    batchStart = -1;
  };

  for (let t = 0; t < triCount; t++) {
    const a = idx.readUInt16LE(t * 6);
    const b = idx.readUInt16LE(t * 6 + 2);
    const c = idx.readUInt16LE(t * 6 + 4);
    // Count vertices not yet in this patch.
    let missing = 0;
    if (!local.has(a)) missing++;
    if (!local.has(b) && b !== a) missing++;
    if (!local.has(c) && c !== a && c !== b) missing++;
    if (local.size + missing > MAX_PATCH_VERTS || tris.length >= MAX_PATCH_TRIS) flush();

    if (batchStart < 0) batchStart = t;
    const add = (oi) => {
      if (!local.has(oi)) {
        local.set(oi, order.length);
        order.push(oi);
      }
      return local.get(oi);
    };
    tris.push([add(a), add(b), add(c)]);
  }
  flush();
}

/**
 * @param {Array} groups  parsed 0x35 terrain groups ({vertices, indices, vertexCount, indexCount})
 * @returns {{section: Buffer, info: object}}
 */
async function buildGeo0(groups) {
  await Promise.all([MeshoptEncoder.ready]);

  const state = {
    indexBytes: [],
    vertexBlob: [],
    patchTable: [],
    arrayC: [],
    patchCount: 0,
    vertexCount: 0,
    indexByteTotal: 0,
    arrayCCount: 0,
  };
  for (let gi = 0; gi < groups.length; gi++) {
    addGroup(state, groups[gi]);
  }

  const indexBytes = Buffer.concat(state.indexBytes);
  const vertexBlob = Buffer.concat(state.vertexBlob);
  const vertexCompressed = Buffer.from(
    MeshoptEncoder.encodeVertexBuffer(vertexBlob, state.vertexCount, 36)
  );

  const counts = Buffer.alloc(HEADER_SIZE);
  counts.writeUInt32LE(indexBytes.length, 0);
  counts.writeUInt32LE(state.vertexCount, 4);
  counts.writeUInt32LE(state.patchCount, 8); // all patches in array A
  counts.writeUInt32LE(0, 12); // array B
  counts.writeUInt32LE(state.arrayCCount, 16); // array C entries

  const vblobLen = Buffer.alloc(4);
  vblobLen.writeUInt32LE(vertexCompressed.length, 0);

  // The engine only reads the blob length when vertexCount != 0.
  const payload = state.vertexCount
    ? [counts, vblobLen, vertexCompressed, indexBytes, ...state.patchTable, ...state.arrayC]
    : [counts, indexBytes, ...state.patchTable, ...state.arrayC];

  const section = Buffer.concat(payload);

  return {
    section,
    info: {
      groups: groups.length,
      patches: state.patchCount,
      vertices: state.vertexCount,
      indexBytes: indexBytes.length,
      vertexBlob: vertexCompressed.length,
      arrays: [state.patchCount, 0, state.arrayCCount],
    },
  };
}

/**
 * Parse/validate a GEO0 v57+ section (0.35.1 semantics).
 */
function parseGeo0(buf) {
  if (buf.length < HEADER_SIZE) throw new Error('GEO0 too small');
  const indexBytes = buf.readUInt32LE(0);
  const vertexCount = buf.readUInt32LE(4);
  const a = buf.readUInt32LE(8);
  const b = buf.readUInt32LE(12);
  const c = buf.readUInt32LE(16);
  let p = HEADER_SIZE;
  let vertexCompressed = 0;
  if (vertexCount) {
    vertexCompressed = buf.readUInt32LE(p);
    p += 4 + vertexCompressed;
  }
  const indexData = buf.slice(p, p + indexBytes);
  p += indexBytes;
  const patchCount = a + b;
  if (p + patchCount * PATCH_STRIDE + c * 8 > buf.length) throw new Error('GEO0 arrays out of bounds');
  const patches = [];
  for (let i = 0; i < patchCount; i++) {
    const e = p + i * PATCH_STRIDE;
    patches.push({
      indexByteOffset: buf.readUInt32LE(e),
      vertexStart: buf.readUInt32LE(e + 4),
      arrayCOffset: buf.readUInt32LE(e + 8),
      indexByteLength: buf.readUInt16LE(e + 12),
      vertexCount: buf[e + 14],
      layer: buf[e + 15],
    });
  }
  p += patchCount * PATCH_STRIDE + c * 8;
  const arrayCOffset = p - c * 8;
  const arrayC = [];
  for (let i = 0; i < c; i++) {
    const o = arrayCOffset + i * 8;
    arrayC.push({
      material: buf[o],
      triangles: buf[o + 1],
      vertices: buf[o + 2],
      triMin: buf[o + 3],
      triMax: buf[o + 4],
      vertMin: buf[o + 5],
      vertMax: buf[o + 6],
      pad: buf[o + 7],
      raw: buf.slice(o, o + 8),
    });
  }

  // Validate partitioning + local index bounds.
  let expectVertexStart = 0;
  let indexEnd = 0;
  let expectArrayCOffset = 0;
  for (const patch of patches) {
    if (patch.vertexStart !== expectVertexStart) throw new Error('GEO0 patch vertex ranges are not contiguous');
    if (patch.vertexCount === 0) throw new Error('GEO0 empty patch');
    if (patch.indexByteOffset !== indexEnd) throw new Error('GEO0 patch index offsets are not contiguous');
    if (patch.indexByteLength % 3 !== 0) throw new Error('GEO0 index byte length not triangle aligned');
    if (patch.arrayCOffset !== expectArrayCOffset) throw new Error('GEO0 arrayC offsets are not contiguous');
    if (patch.arrayCOffset + patch.layer > c) throw new Error('GEO0 patch references arrayC out of range');
    for (let k = 0; k < patch.indexByteLength; k += 3) {
      for (let j = 0; j < 3; j++) {
        if (indexData[patch.indexByteOffset + k + j] >= patch.vertexCount) {
          throw new Error('GEO0 patch index out of range');
        }
      }
    }
    const patchTris = patch.indexByteLength / 3;
    for (let e = 0; e < patch.layer; e++) {
      const ent = arrayC[patch.arrayCOffset + e];
      if (ent.triMin > ent.triMax || ent.triMax >= patchTris) throw new Error('GEO0 arrayC triangle range invalid');
      if (ent.vertMin > ent.vertMax || ent.vertMax >= patch.vertexCount) throw new Error('GEO0 arrayC vertex range invalid');
    }
    expectVertexStart += patch.vertexCount;
    indexEnd += patch.indexByteLength;
    expectArrayCOffset += patch.layer;
  }
  if (expectVertexStart !== vertexCount) throw new Error('GEO0 patches do not cover the vertex buffer');
  if (indexEnd !== indexBytes) throw new Error('GEO0 patches do not cover the index buffer');
  if (expectArrayCOffset !== c) throw new Error('GEO0 patches do not cover arrayC');

  return {
    indexBytes,
    vertexCount,
    patchCount,
    arrayCounts: [a, b, c],
    vertexCompressed,
    patches,
    arrayC,
    end: p,
  };
}

/** Decode the GEO0 vertex buffer (meshopt, stride 36). */
async function decodeGeo0Vertices(buf, parsed) {
  await Promise.all([MeshoptDecoder.ready]);
  if (!parsed.vertexCount) return Buffer.alloc(0);
  const out = Buffer.alloc(parsed.vertexCount * 36);
  const blob = buf.slice(HEADER_SIZE + 4, HEADER_SIZE + 4 + parsed.vertexCompressed);
  MeshoptDecoder.decodeVertexBuffer(out, parsed.vertexCount, 36, blob);
  return out;
}

module.exports = { buildGeo0, parseGeo0, decodeGeo0Vertices, HEADER_SIZE, PATCH_STRIDE };

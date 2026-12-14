'use strict';

const assert = require('node:assert/strict');
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { test } = require('node:test');
const lz4 = require('./lib/lz4.js');
const { parseToc, parseLodTail } = require('./meshes-035-to-03d.js');

function fixture(version, tail = Buffer.alloc(16)) {
  const boundsOffset = version < 0x35 ? 0x6c : 0x70;
  const bounds = Buffer.alloc(24);
  [-1, -2, -3, 1, 2, 3].forEach((value, i) => bounds.writeFloatLE(value, 4 * i));
  const header = Buffer.alloc(boundsOffset + bounds.length);
  header.write('LVL0');
  header.writeUInt32LE(version, 4);
  header[8] = 1;
  header.write('LOD0', 12);
  header.writeUInt32LE(header.length, 16);
  if (version >= 0x35) header.writeUInt32LE(42, 0x6c);
  bounds.copy(header, boundsOffset);
  const lod = lz4.compressBlock(Buffer.concat([Buffer.alloc(4), tail]));
  header.writeUInt32LE(lod.length, 20);
  return { input: Buffer.concat([header, lod]), bounds };
}

function run(input, output) {
  return spawnSync(process.execPath, [path.join(__dirname, 'meshes-035-to-03d.js'), input, output, '--verify'], { encoding: 'utf8' });
}

for (const version of [0x33, 0x34, 0x35, 0x36]) {
  test(`converts empty LOD0 in 0x${version.toString(16)} and preserves bounds`, (t) => {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'legacy-lvl0-'));
    t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
    const src = path.join(dir, 'src.meshes');
    const dst = path.join(dir, 'dst.meshes');
    const { input, bounds } = fixture(version);
    fs.writeFileSync(src, input);
    const result = run(src, dst);
    assert.equal(result.status, 0, result.stderr);
    const out = fs.readFileSync(dst);
    assert.equal(out.readUInt32LE(4), 0x3d);
    assert.equal(out.readUInt32LE(0x6c), version < 0x35 ? 0 : 42);
    assert.deepEqual(out.subarray(0x70, 0x88), bounds);
    const [geo, lod] = parseToc(out);
    assert.deepEqual(out.subarray(geo.offset, geo.offset + geo.length), Buffer.alloc(20));
    const dec = lz4.decompressBlock(out.subarray(lod.offset, lod.offset + lod.length), 1024);
    assert.equal(dec.readUInt32LE(0), 0);
    assert.equal(parseLodTail(dec, 4).end, dec.length);
    assert.notEqual(run(src, dst).status, 0);
    assert.deepEqual(fs.readFileSync(dst), out);
  });
}

test('rejects unsupported versions and unparsed legacy tail bytes before writing', (t) => {
  const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'legacy-lvl0-'));
  t.after(() => fs.rmSync(dir, { recursive: true, force: true }));
  const src = path.join(dir, 'src.meshes');
  const dst = path.join(dir, 'dst.meshes');
  for (const [input, error] of [
    [fixture(0x37).input, /unsupported LVL0 source version/],
    [fixture(0x34, Buffer.alloc(17)).input, /unexpected bytes after legacy LOD0 occluder/],
  ]) {
    fs.writeFileSync(src, input);
    const result = run(src, dst);
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, error);
    assert.equal(fs.existsSync(dst), false);
  }
});

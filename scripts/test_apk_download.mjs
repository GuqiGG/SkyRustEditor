import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
class Element {
  constructor(tag = 'div') { this.tag = tag; this.children = []; this.hidden = false; this.disabled = false; this.attrs = {}; this.events = {}; this.isConnected = true; }
  setAttribute(k, v) { this.attrs[k] = v; }
  removeAttribute(k) { delete this.attrs[k]; if (k === 'value') delete this.value; }
  append(item) { this.children.push(item); if (item.tag === 'dialog') current = item; }
  querySelector(key) { return this.nodes[key]; }
  querySelectorAll() { return [this.nodes['.apk-cancel'], this.nodes['.apk-primary']].filter(e => !e.hidden && !e.disabled); }
  set innerHTML(_) { this.nodes = Object.fromEntries(['[role=status]', '.apk-details', 'progress', '.apk-transfer', '.apk-cancel', '.apk-primary'].map(k => [k, new Element()])); this.nodes['.apk-primary'].hidden = true; }
  addEventListener(k, fn) { this.events[k] = fn; }
  showModal() { this.open = true; }
  close() { this.open = false; }
  remove() { this.isConnected = false; }
  focus() { document.activeElement = this; }
}
let current;
const opener = new Element('button');
globalThis.document = { activeElement: opener, createElement: tag => new Element(tag), head: new Element(), body: new Element(), getElementById: () => null };
const sent = [];
globalThis.window = { ipc: { postMessage(text) { sent.push(JSON.parse(text.split('\n')[1])); } } };
const source = readFileSync(new URL('../web/apk-download.js', import.meta.url), 'utf8');
const { chooseLatestApk } = await import('data:text/javascript;base64,' + Buffer.from(source).toString('base64'));
function emit(payload) { window.skyApkDownloadStatus({ id: sent.at(-1).id, ...payload }); }
let result = chooseLatestApk();
assert.deepEqual(sent.map(x => x.action), ['metadata'], 'opening does not start APK transfer');
emit({ state: 'empty', message: '还没有导入包体' });
assert.equal(current.nodes['[role=status]'].textContent, '还没有导入包体');
assert.equal(current.nodes.progress.hidden, true);
assert(!current.nodes['.apk-details'].textContent.includes('%'));
current.nodes['.apk-cancel'].onclick();
assert.equal(await result, null);
assert.equal(document.activeElement, opener);
result = chooseLatestApk();
emit({ state: 'ready', version: null, total: null, sha256: null });
assert.equal(sent.at(-1).action, 'metadata');
assert(current.nodes['.apk-details'].textContent.includes('未提供版本号'));
current.nodes['.apk-primary'].onclick();
assert.equal(sent.at(-1).action, 'start');
emit({ state: 'downloading', received: 1048576, total: null, speed: 524288 });
assert.equal(current.nodes.progress.value, undefined);
assert(current.nodes['.apk-transfer'].textContent.includes('1.0 MiB · 总量未知 · 512.0 KiB/s'));
assert(!current.nodes['.apk-transfer'].textContent.includes('%'));
emit({ state: 'downloading', received: 1048576, total: 2097152, speed: 524288 });
assert.equal(current.nodes.progress.value, 1048576);
assert(current.nodes['.apk-transfer'].textContent.includes('50%'));
current.nodes['.apk-cancel'].onclick();
assert.equal(sent.at(-1).action, 'cancel');
emit({ state: 'cancelled' });
assert.equal(await result, null);
result = chooseLatestApk();
emit({ state: 'ready', version: '1.2.3', total: 100 });
current.nodes['.apk-primary'].onclick();
emit({ state: 'error', error: '连接中断' });
assert.equal(current.nodes['[role=status]'].textContent, '连接中断');
current.nodes['.apk-primary'].onclick();
assert.equal(sent.at(-1).action, 'start');
emit({ state: 'importing' });
assert.equal(current.nodes['.apk-cancel'].disabled, true);
emit({ state: 'complete', source: 'library-123' });
assert.equal(await result, 'library-123');
assert.equal(document.activeElement, opener);
result = chooseLatestApk();
const beforeConfirm = sent.filter(x => x.action === 'start').length;
emit({ state: 'ready', version: '0.35.2', total: 2854004003, sha256: '66712115a933bbad087f61135113d3517bc092860dcb633deb4285f294e1788e' });
assert(current.nodes['.apk-details'].textContent.includes('版本 0.35.2 · 2.7 GiB · 将校验 SHA-256'));
assert.equal(sent.filter(x => x.action === 'start').length, beforeConfirm, '2.85 GB metadata never starts the download');
assert.equal(current.nodes['.apk-primary'].textContent, '确认下载');
current.nodes['.apk-primary'].onclick();
assert.equal(sent.filter(x => x.action === 'start').length, beforeConfirm + 1);
emit({ state: 'downloading', received: 2147483648, total: 2854004003, speed: 12582912 });
assert.equal(current.nodes.progress.max, 2854004003, 'large total does not overflow signed 32-bit');
assert.equal(current.nodes.progress.value, 2147483648);
assert(current.nodes['.apk-transfer'].textContent.includes('2.0 GiB / 2.7 GiB · 75% · 12.0 MiB/s'));
emit({ state: 'downloading', received: 2147483648, total: null, speed: 0 });
assert.equal(current.nodes.progress.value, undefined);
assert(current.nodes['.apk-transfer'].textContent.includes('2.0 GiB · 总量未知 · 0 B/s'));
assert(!current.nodes['.apk-transfer'].textContent.includes('%'));
current.nodes['.apk-cancel'].onclick();
emit({ state: 'cancelled' });
assert.equal(await result, null);
console.log('APK UI checks passed: empty, explicit confirmation, real bytes/s, unknown length, cancellation, retry, isolated source, focus restore, live 0.35.2 / 2,854,004,003-byte metadata and >2 GiB transfer.');

// Run with: node scripts/test_music_controls.mjs
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';
import { test } from 'node:test';

const source = readFileSync(new URL('../web/music.js', import.meta.url), 'utf8');

function desktop(storage = new Map()) {
  const messages = [];
  const warnings = [];
  const observers = new Map();
  const listeners = new Map();
  const timers = new Map();
  let nextTimer = 0;
  let level = 'CandleSpace';
  const node = () => ({
    attrs: new Map(), textContent: '', title: '',
    setAttribute(key, value) { this.attrs.set(key, String(value)); },
  });
  const label = node();
  const bar = { append(controls) { this.controls = controls; } };
  const editor = { hidden: true, querySelector: selector => selector === '.topbar' ? bar : null };
  const window = {
    ipc: { postMessage: value => messages.push(value.split('\n')) },
    addEventListener: (event, handler) => listeners.set(event, handler),
  };
  const attach = runInNewContext(source.replace('export function attachMusic', 'function attachMusic') + '\nattachMusic', {
    window,
    document: {
      getElementById: id => ({ 'screen-editor': editor, 'map-switch-name': label })[id],
      createElement: () => ({
        ...node(),
        set innerHTML(html) {
          this.children = Array.from(html.matchAll(/<(button|input|span)\b[^>]*>/g), ([tag]) => ({
            ...node(), value: tag.match(/\bvalue="([^"]+)"/)?.[1],
          }));
        },
      }),
    },
    localStorage: {
      getItem: key => storage.get(key) ?? null,
      setItem: (key, value) => storage.set(key, String(value)),
    },
    MutationObserver: class {
      constructor(callback) { this.callback = callback; }
      observe(target) { observers.set(target, this.callback); }
    },
    setTimeout(callback) {
      timers.set(++nextTimer, callback);
      return nextTimer;
    },
    clearTimeout: id => timers.delete(id),
    console: { warn: (...args) => warnings.push(args) },
  }, { filename: 'web/music.js' });
  attach(() => level);
  const [pause, mute, volume, status] = bar.controls.children;
  return {
    pause, mute, volume, status, messages, warnings,
    reply: window.skyMusicStatus,
    show(visible) { editor.hidden = !visible; observers.get(editor)(); },
    switchTo(nextLevel) { level = nextLevel; observers.get(label)(); },
    pageEvent(event) { listeners.get(event)(); },
    flushTimers() {
      for (const [id, callback] of timers) {
        timers.delete(id);
        callback();
      }
    },
  };
}

const ipc = (id, level, volume, mute, pause) => ['music', id, level, volume, mute, pause].map(String);

test('pause, mute, and debounced volume send the current state and survive reload', () => {
  const storage = new Map();
  const ui = desktop(storage);
  assert.deepEqual(ui.messages, []);
  ui.show(true);
  ui.pause.onclick();
  ui.mute.onclick();
  ui.volume.value = '42';
  ui.volume.oninput();
  ui.volume.value = '67';
  ui.volume.oninput();
  assert.equal(ui.messages.length, 3);
  ui.flushTimers();
  assert.deepEqual(ui.messages, [
    ipc(1, 'CandleSpace', 35, 0, 0),
    ipc(2, 'CandleSpace', 35, 0, 1),
    ipc(3, 'CandleSpace', 35, 1, 1),
    ipc(4, 'CandleSpace', 67, 1, 1),
  ]);

  const reload = desktop(storage);
  reload.show(true);
  assert.equal(reload.pause.attrs.get('aria-pressed'), 'true');
  assert.equal(reload.mute.attrs.get('aria-pressed'), 'true');
  assert.equal(reload.volume.value, '67');
  reload.pause.onclick();
  reload.mute.onclick();
  assert.deepEqual(reload.messages, [
    ipc(1, 'CandleSpace', 67, 1, 1),
    ipc(2, 'CandleSpace', 67, 1, 0),
    ipc(3, 'CandleSpace', 67, 0, 0),
  ]);
});

test('level switch, stale replies, and native status errors', () => {
  const ui = desktop();
  ui.show(true);
  ui.reply(1, 'nincandlespace', null);
  assert.equal(ui.status.textContent, 'nincandlespace');
  ui.switchTo('Rain');
  ui.switchTo('Rain');
  assert.equal(ui.messages.length, 2);
  assert.deepEqual(ui.messages.at(-1), ipc(2, 'Rain', 35, 0, 0));
  ui.reply(1, null, 'stale error');
  ui.reply(1, 'nincandlespace', null);
  assert.equal(ui.status.textContent, '正在加载…');
  assert.deepEqual(ui.warnings, []);
  ui.reply(2, null, 'audio bank missing');
  assert.equal(ui.status.textContent, '音乐不可用');
  assert.equal(ui.status.title, 'audio bank missing');
  assert.equal(ui.warnings.length, 1);
  ui.reply(2, 'explore3', null);
  assert.equal(ui.status.textContent, 'explore3');
  assert.equal(ui.status.title, 'explore3');
  ui.switchTo('QuietMap');
  ui.reply(3, null, null);
  assert.equal(ui.status.textContent, '此场景无音乐');
});

test('hiding or navigating away stops playback and cancels a pending volume request', () => {
  const ui = desktop();
  ui.show(true);
  ui.volume.value = '24';
  ui.volume.oninput();
  ui.show(false);
  ui.flushTimers();
  assert.equal(ui.messages.length, 2);
  assert.deepEqual(ui.messages.at(-1), ipc(2, '', 24, 0, 0));
  ui.reply(2, null, 'late error');
  assert.equal(ui.status.textContent, '');
  ui.show(true);
  ui.pageEvent('pagehide');
  assert.deepEqual(ui.messages.at(-1), ipc(4, '', 24, 0, 0));
  ui.pageEvent('pageshow');
  assert.deepEqual(ui.messages.at(-1), ipc(5, 'CandleSpace', 24, 0, 0));
});

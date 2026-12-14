import assert from 'node:assert/strict';
import { readFileSync, writeFileSync } from 'node:fs';
import { setTimeout as delay } from 'node:timers/promises';

const [port, snapshot, screenshot] = process.argv.slice(2);
const endpoint = 'http://127.0.0.1:' + port + '/json/list';
async function until(check, label) {
    for (let i = 0; i < 120; i++) {
        const result = await check();
        if (result) return result;
        await delay(500);
    }
    throw new Error('Timed out: ' + label);
}
const page = await until(async () => {
    const targets = await fetch(endpoint).then(r => r.json()).catch(() => []);
    return targets.find(t => t.url.includes('sky.localhost') && t.url.includes('play=1'));
}, 'player WebView2');
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((resolve, reject) => {
    ws.addEventListener('open', resolve);
    ws.addEventListener('error', reject);
});
let id = 0;
const pending = new Map();
ws.addEventListener('message', e => {
    const msg = JSON.parse(e.data);
    const finish = pending.get(msg.id);
    if (finish) { pending.delete(msg.id); finish(msg); }
});
function send(method, params = {}) {
    return new Promise((resolve, reject) => {
        const next = ++id;
        pending.set(next, msg => msg.error ? reject(msg.error) : resolve(msg.result));
        ws.send(JSON.stringify({ id: next, method, params }));
    });
}
async function value(expression) {
    const reply = await send('Runtime.evaluate', { expression, returnByValue: true });
    assert(!reply.exceptionDetails, reply.exceptionDetails?.text);
    return reply.result.value;
}
try {
    await until(() => value(
        "window.skyCam?.level() === 'CandleSpace' && document.querySelector('#viewport-msg').hidden && !!document.querySelector('#stat-draws').textContent"
    ), 'CandleSpace rendered');
    assert.equal(await value('window.skyPlayerScene'), readFileSync(snapshot, 'utf8'));
    assert.equal(await value("document.querySelector('#btn-walk').getAttribute('aria-pressed')"), 'true');
    assert.equal(await value("getComputedStyle(document.querySelector('.topbar')).display"), 'none');
    assert.equal(await value("Object.keys(localStorage).filter(k => k.startsWith('sky.sceneEdits.')).length"), 0);
    const before = await value('window.skyCam.get()');
    await send('Page.bringToFront');
    const key = { code: 'KeyD', key: 'd', windowsVirtualKeyCode: 68 };
    await send('Input.dispatchKeyEvent', { type: 'keyDown', ...key });
    await delay(600);
    await send('Input.dispatchKeyEvent', { type: 'keyUp', ...key });
    const after = await value('window.skyCam.get()');
    const movement = Math.hypot(after[0] - before[0], after[2] - before[2]);
    assert(movement > 0.35, JSON.stringify({ before, after }));
    if (screenshot) {
        const { data } = await send('Page.captureScreenshot', { format: 'png' });
        writeFileSync(screenshot, Buffer.from(data, 'base64'));
    }
    console.log({ movement, draws: await value("document.querySelector('#stat-draws').textContent") });
} finally { ws.close(); }

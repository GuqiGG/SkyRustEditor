// Run against the desktop service with an asset library and a local Chrome CDP endpoint.
import assert from 'node:assert/strict';
import { setTimeout as delay } from 'node:timers/promises';

const origin = process.argv[2] ?? 'http://127.0.0.1:8137';
const cdp = 'http://127.0.0.1:19227';
const page = await (await fetch(cdp + '/json/new?about:blank', { method: 'PUT' })).json();
const ws = new WebSocket(page.webSocketDebuggerUrl);
await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
let lastId = 0;
const pending = new Map();
ws.onmessage = ({ data }) => {
    const { id, result, error } = JSON.parse(data);
    pending.get(id)?.(error ? Promise.reject(Error(error.message)) : result);
    pending.delete(id);
};
const send = (method, params = {}) => new Promise(resolve => {
    pending.set(++lastId, resolve);
    ws.send(JSON.stringify({ id: lastId, method, params }));
});
async function evaluate(expression) {
    const { result, exceptionDetails } = await send('Runtime.evaluate', { expression, returnByValue: true });
    if (exceptionDetails) throw Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
}
async function until(expression) {
    for (let tries = 0; tries < 150; tries++) {
        if (await evaluate(expression)) return;
        await delay(200);
    }
    throw Error(expression + ': ' + await evaluate('document.body.innerText.slice(0, 1200)'));
}
const count = 'Number(document.querySelector("#edit-count").textContent)';
const ready = '!document.querySelector("#screen-editor").hidden && !document.querySelector("#edit-toggle").disabled';
const openEdit = 'document.querySelector("#edit-toggle").click()';
const selectLast = 'document.querySelector("#edit-node-list button:first-child").click()';
const walkButton = 'document.querySelector("#btn-walk")';
async function assertWalkLanding([x, y, z], expectedEyeY, label) {
    // Reposition the walker in midair via the timeline camera, then let gravity land it.
    const start = [x, y + 3.5, z, 3.142, 0];
    await evaluate(walkButton + '.click(); skyCam.set(...' + JSON.stringify(start) + ')');
    assert.equal(await evaluate(walkButton + '.getAttribute("aria-pressed")'), 'true');
    let consecutive = 0;
    let eye;
    for (let tries = 0; tries < 75; tries++) {
        eye = (await evaluate('skyCam.get()')).slice(0, 3);
        const [eyeX, eyeY, eyeZ] = eye;
        if (Math.abs(eyeX - x) < 0.05 && Math.abs(eyeY - expectedEyeY) < 0.05 && Math.abs(eyeZ - z) < 0.05) {
            if (++consecutive === 3) break;
        } else {
            consecutive = 0;
        }
        await delay(100);
    }
    assert.equal(consecutive, 3, label + ': expected eye Y ' + expectedEyeY + ', last XYZ ' + eye);
    await evaluate(walkButton + '.click()');
}
const camera = '-0.35,5,10.25,3.142,-0.65';
const level = '/?dev=1&level=CandleSpace&cam=' + encodeURIComponent(camera);
let archive;
try {
    await send('Page.enable');
    await send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
    await send('Page.addScriptToEvaluateOnNewDocument', { source:         'window.blockDraws = []; const p = WebGL2RenderingContext.prototype; const draw = p.drawElementsInstanced; p.drawElementsInstanced = function(mode, count, type, offset, instances) { if (count === 36 && type === this.UNSIGNED_SHORT && this.getUniformLocation(this.getParameter(this.CURRENT_PROGRAM), "u_vp")) window.blockDraws.push(instances); return draw.apply(this, arguments); };' });
    await send('Page.navigate', { url: origin + level });
    await until(ready);
    await evaluate(openEdit);
    const storage = 'Object.keys(localStorage).filter(k => k.startsWith("sky.sceneEdits."))';
    archive = await evaluate(storage + '.map(k => [k, localStorage.getItem(k)])');
    assert.equal(await evaluate(count), 0, 'use a clean map on the test origin');
    await evaluate('document.querySelector("#edit-asset-grid [data-tile=block]").click()');
    for (const xOffset of [-24, 24]) {
        const [x, y] = await evaluate(            '(() => {const r=document.querySelector("#canvas").getBoundingClientRect();return [r.x+r.width/2+(' + xOffset + '),r.y+r.height*0.58]})()');
        for (const type of ['mousePressed', 'mouseReleased']) {
            await send('Input.dispatchMouseEvent', { type, x, y, button: 'left', clickCount: 1 });
        }
    }
    await until(count + ' === 2 && blockDraws.includes(2)');
    const [key] = (await evaluate(storage)).filter(k => !archive.some(([old]) => old === k));
    assert.ok(key);
    const read = 'JSON.parse(localStorage.getItem(' + JSON.stringify(key) + '))';
    const placed = await evaluate(read);
    assert.equal(placed.version, 1);
    assert.deepEqual(placed.nodes.map(n => n.id), [1, 2]);
    assert.notDeepEqual(placed.nodes[0].position, placed.nodes[1].position);
    const original = placed.nodes[0].position;
    const timeOrigin = await evaluate('performance.timeOrigin');
    await send('Page.reload', { ignoreCache: true });
    await until('performance.timeOrigin !== ' + timeOrigin + ' && ' + ready);
    await evaluate(openEdit);
    await until(count + ' === 2 && blockDraws.includes(2)');
    assert.deepEqual(await evaluate(read), placed);
    await evaluate(selectLast);
    await send('Input.dispatchKeyEvent', { type: 'keyDown', code: 'Delete', key: 'Delete' });
    await until(count + ' === 1 && blockDraws.includes(1)');
    assert.deepEqual((await evaluate(read)).nodes, placed.nodes.slice(0, 1));
    await send('Page.navigate', { url: origin + '/?dev=1&level=Dawn' });
    await until('location.search.includes("Dawn") && ' + ready);
    await evaluate(openEdit);
    assert.equal(await evaluate(count), 0);
    await send('Page.navigate', { url: origin + level });
    await until('location.search.includes("CandleSpace") && ' + ready);
    await evaluate(openEdit);
    await until(count + ' === 1');
    await evaluate(openEdit);
    // A one-meter block elevates the 1.5-meter player eye above the ground.
    await assertWalkLanding(original, original[1] + 2.5, 'saved block supports the walker after reopening CandleSpace');
    await evaluate(openEdit);
    await evaluate(selectLast);
    await send('Input.dispatchKeyEvent', { type: 'keyDown', code: 'Delete', key: 'Delete' });
    await until(count + ' === 0');
    await evaluate(openEdit);
    assert.deepEqual((await evaluate(read)).nodes, []);
    await assertWalkLanding(original, original[1] + 1.5, 'undo drops the walker back to the terrain');
    console.log('Placement, instanced draw, reload, undo, walk collision, and map isolation passed:', placed.nodes);
} finally {
    try {
        if (archive) await evaluate('(' + JSON.stringify(archive) + ' && (() => { const old = new Map(' + JSON.stringify(archive) + '); for (const key of Object.keys(localStorage)) { if (key.startsWith("sky.sceneEdits.") && !old.has(key)) localStorage.removeItem(key); } })())');
    } finally {
        ws.close();
        await fetch(cdp + '/json/close/' + page.id);
    }
}

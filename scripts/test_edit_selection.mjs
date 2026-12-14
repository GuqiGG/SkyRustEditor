// Real Chrome CDP regression for the editing workspace. Run against fresh WASM.
import assert from 'node:assert/strict';
import { setTimeout as delay } from 'node:timers/promises';
import { localWeb } from './test_local_web.mjs';

const upstream = process.argv[2] ?? 'http://127.0.0.1:8137';
const cdp = process.env.SKY_TEST_CDP ?? 'http://127.0.0.1:19227';
const { webSocketDebuggerUrl } = await (await fetch(cdp + '/json/version')).json();
const disk = await localWeb(upstream);
const ws = new WebSocket(webSocketDebuggerUrl);
let requestId = 0, sessionId, browserContextId, storageKey;
const pending = new Map();
ws.onmessage = ({ data }) => {
    const { id, result, error } = JSON.parse(data);
    const waiter = pending.get(id);
    if (!waiter) return;
    pending.delete(id);
    if (error) waiter.reject(Error(error.message));
    else waiter.resolve(result);
};
const command = (method, params = {}, sid) => new Promise((resolve, reject) => {
    const id = ++requestId;
    pending.set(id, { resolve, reject });
    ws.send(JSON.stringify({ id, method, params, sessionId: sid }));
});
const send = (method, params) => command(method, params, sessionId);
async function evaluate(expression) {
    const reply = await send('Runtime.evaluate', { expression, returnByValue: true });
    if (reply.exceptionDetails) throw Error(reply.exceptionDetails.exception?.description ?? reply.exceptionDetails.text);
    return reply.result.value;
}
async function until(expression, label = expression) {
    for (let attempt = 0; attempt < 150; attempt++) {
        if (await evaluate(expression)) return;
        await delay(200);
    }
    assert.fail(`${label}\n${await evaluate('document.body.innerText.slice(0, 1600)')}`);
}
const element = id => `document.getElementById(${JSON.stringify(id)})`;
const click = id => evaluate(`${element(id)}.click()`);
const ready = `${element('edit-toggle')} && !${element('edit-toggle')}.disabled && !${element('screen-editor')}.hidden`;
const stored = () => `localStorage.getItem(${JSON.stringify(storageKey)})`;
const snapshot = () => evaluate(stored());
const normalized = node => ({ rotation: [0, 0, 0], scale: [1, 1, 1], ...node });
const selectionCount = `${element('edit-selection-count')}?.dataset.count`;
const selectionBox = element('edit-selection-box');
const selected = count => until(`${selectionCount} === ${JSON.stringify(String(count))}`, `Selection must contain ${count} objects`);
async function key(key, code = key.length === 1 ? 'Key' + key.toUpperCase() : key) {
    const special = { Escape: 27, Enter: 13, Delete: 46, Backspace: 8 };
    const windowsVirtualKeyCode = special[key] ?? key.toUpperCase().charCodeAt(0);
    for (const type of ['keyDown', 'keyUp']) {
        await send('Input.dispatchKeyEvent', { type, key, code, windowsVirtualKeyCode });
    }
}
const mouse = (type, [x, y], button = 'none', buttons = 0) => send('Input.dispatchMouseEvent', {
    type, x, y, button, buttons, ...(type === 'mouseMoved' ? {} : { clickCount: 1 }),
});
async function pointer(point, button = 'left') {
    await mouse('mousePressed', point, button, button === 'left' ? 1 : 2);
    await mouse('mouseReleased', point, button);
}
async function realClick(id) {
    const point = await evaluate(`(() => { const r=${element(id)}.getBoundingClientRect(); return [r.x+r.width/2,r.y+r.height/2] })()`);
    assert.equal(await evaluate(`document.elementFromPoint(${point.join(',')})?.closest('button')?.id`), id);
    await pointer(point);
}
const sceneNodes = [[-2, 104.5, 0], [2, 104.5, 0], [5, 104.5, 0]].map((position, index) => ({
    id: index + 1, kind: 'block', position,
}));

// Camera yaw and pitch are zero, pointing along -Z. A unit block's origin is its bottom center.
function blockBounds([x, y, z], rect) {
    const focal = rect.height / (2 * Math.tan(Math.PI / 6));
    const points = [];
    for (const dx of [-0.5, 0.5]) for (const dy of [0, 1]) for (const dz of [-0.5, 0.5]) {
        const depth = 10 - z - dz;
        points.push([rect.x + rect.width / 2 + focal * (x + dx) / depth,
            rect.y + rect.height / 2 - focal * (y + dy - 105) / depth]);
    }
    return {
        left: Math.min(...points.map(p => p[0])), right: Math.max(...points.map(p => p[0])),
        top: Math.min(...points.map(p => p[1])), bottom: Math.max(...points.map(p => p[1])),
        centerX: rect.x + rect.width / 2 + focal * x / (10 - z),
    };
}

// Capture actual non-ghost WebGL instance positions and matrices during passive preview.
const observeTransforms = `(() => {
    const gl = WebGL2RenderingContext.prototype;
    const bufferData = gl.bufferData;
    const programs = new WeakMap();
    window.selectionUploads = [];
    gl.bufferData = function(target, data, usage, ...rest) {
        if (target === this.ARRAY_BUFFER && usage === this.STREAM_DRAW && ArrayBuffer.isView(data)
            && [12, 24, 36, 64, 128, 192].includes(data.byteLength)) {
            const program = this.getParameter(this.CURRENT_PROGRAM);
            if (program && !programs.has(program)) programs.set(program, {
                block: this.getAttribLocation(program, 'a_origin') === 1 && this.getAttribLocation(program, 'a_corner') === 0,
                primitive: this.getUniformLocation(program, 'u_primitiveGhost'),
            });
            const meta = program && programs.get(program);
            const stride = meta?.block ? 3 : meta?.primitive && !this.getUniform(program, meta.primitive) ? 16 : 0;
            if (stride && data.byteLength % (4 * stride) === 0) {
                const view = new DataView(data.buffer, data.byteOffset, data.byteLength);
                const values = Array.from({length: data.byteLength / 4}, (_, i) => view.getFloat32(i * 4, true));
                selectionUploads.push({ stride, values });
                if (selectionUploads.length > 90) selectionUploads.shift();
            }
        }
        return bufferData.call(this, target, data, usage, ...rest);
    };
})()`;
const clearUploads = () => evaluate('selectionUploads.length = 0');
function near(actual, expected, description) {
    assert.ok(Math.abs(actual - expected) < 0.0001, `${description}. Got ${actual}, expected ${expected}`);
}

try {
    await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
    ({ browserContextId } = await command('Target.createBrowserContext', { disposeOnDetach: true }));
    const { targetId } = await command('Target.createTarget', { url: 'about:blank', browserContextId });
    ({ sessionId } = await command('Target.attachToTarget', { targetId, flatten: true }));
    await send('Page.enable');
    await send('Page.addScriptToEvaluateOnNewDocument', { source: observeTransforms });
    await send('Emulation.setDeviceMetricsOverride', { width: 1920, height: 1000, deviceScaleFactor: 1, mobile: false });
    await send('Page.bringToFront');
    const url = disk.origin + '/?dev=1&level=CandleSpace&cam=';
    await send('Page.navigate', { url: url + '-0.35,5,10.25,3.142,-0.65' });
    await until(ready, 'Editor must load');
    await click('edit-toggle');
    await until('document.querySelector("#edit-asset-grid [data-tile=block]")');
    await evaluate('document.querySelector("#edit-asset-grid [data-tile=block]").click()');
    await pointer(await evaluate(`(() => {const r=${element('canvas')}.getBoundingClientRect(); return [r.x+r.width/2,r.y+r.height/2]})()`));
    await until('Object.keys(localStorage).some(k => k.startsWith("sky.sceneEdits."))', 'Placing one block discovers the scene key');
    storageKey = await evaluate('Object.keys(localStorage).find(k => k.startsWith("sky.sceneEdits."))');
    const scene = JSON.parse(await snapshot());
    await evaluate(`localStorage.setItem(${JSON.stringify(storageKey)}, ${JSON.stringify(JSON.stringify({ ...scene, nodes: sceneNodes, next_id: 4 }))})`);
    const seededCamera = '0,105,10,0,0';
    await send('Page.navigate', { url: url + seededCamera });
    await until(`Array.isArray(window.selectionUploads) && ${ready}`, 'Editor must reload the seeded scene');
    await click('edit-toggle');
    await click('edit-tool-select');
    await until('document.querySelectorAll("#edit-node-list [data-node]").length === 3');
    const baseline = await snapshot();
    const baselineScene = JSON.parse(baseline);
    let savedBaseline = baseline;
    async function undoToBaseline(label) {
        await click('edit-undo');
        savedBaseline = await snapshot();
        assert.deepEqual(JSON.parse(savedBaseline), baselineScene, label);
    }
    const rect = await evaluate(`${element('canvas')}.getBoundingClientRect().toJSON()`);
    const [a, b, c] = sceneNodes.map(node => blockBounds(node.position, rect));
    const start = [Math.floor(a.left - 8), Math.floor(Math.min(a.top, b.top, c.top) - 8)];
    const end = [Math.round((c.centerX + c.right) / 2), Math.ceil(Math.max(a.bottom, b.bottom, c.bottom) + 8)];
    assert.ok(end[0] > c.centerX && end[0] < c.right && end[0] > b.right,
        'Fixture includes the third center while clipping its bounds');
    const focusCanvas = () => evaluate(`${element('canvas')}.focus()`);
    async function boxSelect(from = start, to = end) {
        assert.equal(await evaluate(`document.elementFromPoint(${from.join(',')})?.id`), 'canvas', 'Marquee starts on canvas');
        await mouse('mousePressed', from, 'left', 1);
        await mouse('mouseMoved', to, 'none', 1);
        await until(`!${selectionBox}.hidden`, 'Marquee is visible while the mouse is down');
        assert.equal(await evaluate(`getComputedStyle(${selectionBox}).position`), 'fixed');
        assert.equal(await snapshot(), savedBaseline, 'Marquee preview does not change the scene');
        await mouse('mouseReleased', to, 'left');
        await until(`${selectionBox}.hidden`);
        await selected(2);
    }
    await boxSelect();
    await boxSelect(end, start);

    // Begin each mode at an explicit cursor location and move with buttons=0.
    const cursor = [Math.round(rect.x + rect.width * 0.47), Math.round(rect.y + rect.height * 0.42)];
    const moved = [cursor[0] + 70, cursor[1] - 35];
    const cases = [
        { mode: 'move', shortcut: 'g', axis: 'x', property: 'position', indices: [1, 2], confirm: 'enter' },
        { mode: 'rotate', shortcut: 'r', axis: 'y', property: 'rotation', indices: [0, 2], confirm: 'left' },
        { mode: 'scale', shortcut: 's', axis: 'z', property: 'scale', indices: [0, 1], confirm: 'enter' },
    ];
    async function preview({ mode, shortcut, axis }) {
        await focusCanvas();
        await mouse('mouseMoved', cursor);
        await key(shortcut);
        await key(axis);
        await clearUploads();
        await mouse('mouseMoved', moved);
        const change = mode === 'move'
            ? `stride===3 ? values.some((x,i)=>i%3===0 && Math.abs(x+2)>.0001 && Math.abs(x-2)>.0001 && Math.abs(x-5)>.0001) : false`
            : `stride===16 && values.some((x,i)=>i%16===${mode === 'rotate' ? 2 : 10} && Math.abs(x-${mode === 'rotate' ? 0 : 1})>.0001)`;
        await until(`selectionUploads.some(({stride,values}) => ${change})`, `${mode} reaches WebGL without pressing a mouse button`);
        assert.equal(await snapshot(), savedBaseline, `${mode} preview does not save`);
    }
    for (const test of cases) {
        const { mode, axis, property, indices } = test;
        await preview(test);
        if (test.confirm === 'left') await pointer(moved);
        else await key('Enter');
        await until(`${stored()} !== ${JSON.stringify(savedBaseline)}`, `${mode} confirmation commits`);
        const transformed = JSON.parse(await snapshot()).nodes.map(normalized);
        assert.equal(transformed.length, sceneNodes.length);
        assert.deepEqual(transformed[2], normalized(sceneNodes[2]), `${mode} excludes the clipped third object`);
        const chosen = 'xyz'.indexOf(axis);
        const change = index => transformed[index][property][chosen] - normalized(sceneNodes[index])[property][chosen];
        assert.ok(Math.abs(change(0)) > 0.0001, `${mode} changes constrained ${axis.toUpperCase()}`);
        near(change(0), change(1), `${mode} applies equal deltas to both selected blocks`);
        for (let index = 0; index < 2; index++) for (const coordinate of indices) {
            near(transformed[index][property][coordinate], normalized(sceneNodes[index])[property][coordinate], `${mode} preserves unconstrained coordinates`);
        }
        await undoToBaseline(`${mode} undoes both changes in one step`);
        await boxSelect();
    }

    for (const [test, cancel] of cases.map((test, i) => [test, ['Escape', 'right', 'blur'][i]])) {
        await preview(test);
        if (cancel === 'right') await pointer(moved, 'right');
        else if (cancel === 'blur') {
            const { targetId: other } = await command('Target.createTarget', { url: 'about:blank', browserContextId });
            try {
                await command('Target.activateTarget', { targetId: other });
                await until('!document.hasFocus()', 'Activating another Chrome tab blurs the editor');
            } finally {
                await command('Target.closeTarget', { targetId: other });
                await send('Page.bringToFront');
            }
        } else await key(cancel);
        await clearUploads();
        await until('selectionUploads.some(({stride,values}) => stride===3 && values.length===9 && values[0]===-2 && values[3]===2 && values[6]===5)', `${cancel} restores the rendered transforms`);
        assert.equal(await snapshot(), savedBaseline, `${cancel} cancels without saving`);
        await boxSelect();
    }

    await evaluate(`${element('edit-search')}.value='abc'; ${element('edit-search')}.focus(); ${element('edit-search')}.setSelectionRange(0, 0)`);
    await key('Delete');
    assert.equal(await evaluate(`${element('edit-search')}.value`), 'bc', 'Delete edits focused text');
    assert.equal(await snapshot(), savedBaseline, 'Delete in text input leaves scene intact');
    await selected(2);
    await evaluate(`${element('edit-search')}.value=''; ${element('edit-search')}.dispatchEvent(new Event('input', {bubbles:true})); ${element('edit-search')}.blur()`);
    for (const method of ['button', 'Delete']) {
        if (method === 'button') await realClick('edit-delete');
        else { await focusCanvas(); await key('Delete'); }
        await until(`JSON.parse(${stored()}).nodes.length === 1`, `${method} deletes both selected blocks`);
        assert.deepEqual(JSON.parse(await snapshot()).nodes.map(normalized), [normalized(sceneNodes[2])]);
        await selected(0);
        await undoToBaseline(`${method} deletion undoes in one step`);
        await boxSelect();
    }
    console.log('PASS: complete bounds marquee, batch G/R/S WebGL preview and X/Y/Z constraints, Enter/click commit, Esc/right-click/tab blur cancel, one-step undo, batch Delete and text focus guard');
} finally {
    try {
        if (browserContextId) await command('Target.disposeBrowserContext', { browserContextId });
    } finally {
        ws.close();
        await disk.close();
    }
}

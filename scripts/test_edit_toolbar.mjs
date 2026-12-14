// Browser-check compact toolbar CSS and SVG controls without loading WASM.
import assert from 'node:assert/strict';
import {readFile, writeFile} from 'node:fs/promises';
const cdp = process.env.SKY_TEST_CDP ?? 'http://127.0.0.1:19227';
const browser = await (await fetch(cdp + '/json/version')).json();
const ws = new WebSocket(browser.webSocketDebuggerUrl);
await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
let id = 0;
const pending = new Map();
ws.onmessage = ({data}) => {
    const response = JSON.parse(data), item = pending.get(response.id);
    if (item) { pending.delete(response.id); response.error ? item.reject(Error(response.error.message)) : item.resolve(response.result); }
};
const command = (method, params = {}, sessionId) => new Promise((resolve, reject) => {
    pending.set(++id, {resolve, reject}); ws.send(JSON.stringify({id, method, params, sessionId}));
});
const html = await readFile('web/index.html', 'utf8'), css = await readFile('web/style.css', 'utf8');
const start = html.indexOf('<section class="edit-pane edit-brushes"'), end = html.indexOf('</section>', start) + 10;
assert.ok(start >= 0 && end > start, 'brush section exists');
const gizmoStart = html.indexOf('<svg id="edit-gizmo"'), gizmoEnd = html.indexOf('</svg>', gizmoStart) + 6;
const mock = '<!doctype html><html><head><meta charset=utf-8><meta name="viewport" content="width=device-width, initial-scale=1"><style>' + css + '</style></head><body class=scene-editing><main class=editor><div class=viewport>' + html.slice(gizmoStart, gizmoEnd) + '</div><div id=edit-workspace><section class="edit-pane edit-library"></section>' + html.slice(start, end) + '<section class="edit-pane edit-inspector"></section></div></main></body></html>';
const {targetId} = await command('Target.createTarget', {url: 'about:blank'});
const {sessionId} = await command('Target.attachToTarget', {targetId, flatten: true});
const send = (method, params = {}) => command(method, params, sessionId);
const evaluate = async expression => {
    const response = await send('Runtime.evaluate', {expression, returnByValue: true, awaitPromise: true});
    if (response.exceptionDetails) throw Error(response.exceptionDetails.exception?.description ?? response.exceptionDetails.text);
    return response.result.value;
};
try {
    await send('Page.enable'); await send('Runtime.enable');
    await send('Emulation.setDeviceMetricsOverride', {width: 1440, height: 900, deviceScaleFactor: 1, mobile: false});
    await send('Page.navigate', {url: 'data:text/html;charset=utf-8,' + encodeURIComponent(mock)});
    for (let i = 0; i < 50; i++) {
        if (await evaluate('document.querySelectorAll("#edit-brush-grid button").length===4')) break;
        await new Promise(resolve => setTimeout(resolve, 100));
    }
    const desktop = await evaluate(`(()=>{
        const panel=document.querySelector('.edit-brushes'), rect=panel.getBoundingClientRect(), style=getComputedStyle(panel);
        return {height:rect.height,width:rect.width,background:style.backgroundColor,blur:style.backdropFilter,
            icons:[...document.querySelectorAll('.edit-preset-icon')].map(x=>[x.getBoundingClientRect().width,x.getBoundingClientRect().height]),
            tools:[...document.querySelectorAll('#edit-tools button, #edit-transform-modes button:not(#edit-animation)')].map(b=>({icon:!!b.querySelector('svg'),label:b.textContent.trim(),height:b.getBoundingClientRect().height})),
            images:[...document.querySelectorAll('#edit-brush-grid img')].map(x=>x.hidden)};
    })()`);
    assert.equal(desktop.icons.length, 4); assert.ok(desktop.icons.every(([w,h]) => w >= 20 && h >= 20));
    assert.equal(desktop.tools.length, 7); assert.ok(desktop.tools.every(t => t.icon && t.label && t.height >= 28));
    assert.deepEqual(desktop.images, [true,true,true,true]); assert.ok(desktop.height <= 260, 'toolbar remains compact');
    assert.ok(desktop.blur.includes('blur('), 'toolbar retains glass blur');
    await evaluate(`(()=>{
        const g=document.getElementById('edit-gizmo');g.hidden=false;g.dataset.mode='rotate';
        document.querySelectorAll('#edit-gizmo > path').forEach((p,i)=>p.setAttribute('d','M100 '+(100+i*15)+'h80'));
    })()`);
    assert.deepEqual(await evaluate(`['line','path'].map(t=>[...document.querySelectorAll('#edit-gizmo > '+t)].every(e=>getComputedStyle(e).display==='none'))`), [true,false], 'rotation shows rings only');
    await evaluate(`document.getElementById('edit-gizmo').dataset.mode='scale'`);
    assert.deepEqual(await evaluate(`['line','path'].map(t=>[...document.querySelectorAll('#edit-gizmo > '+t)].every(e=>getComputedStyle(e).display==='none'))`), [false,true], 'scale shows axis handles only');
    assert.equal(await evaluate(`!!document.querySelector('#edit-gizmo-square rect')`), true, 'scale has a real square marker');
    await send('Emulation.setDeviceMetricsOverride', {width: 390, height: 844, deviceScaleFactor: 1, mobile: true});
    const mobile = await evaluate(`(()=>{const r=document.querySelector('.edit-brushes').getBoundingClientRect();return {height:r.height,width:r.width,viewport:innerWidth,modeWidths:[...document.querySelectorAll('#edit-transform-modes button:not(#edit-animation)')].map(b=>b.getBoundingClientRect().width)}})()`);
    assert.ok(mobile.width <= mobile.viewport); assert.ok(mobile.height < 844); assert.ok(mobile.modeWidths.every(w => w > 60));
    await writeFile('target/edit-toolbar.png', Buffer.from((await send('Page.captureScreenshot', {format:'png'})).data, 'base64'));
    console.log(JSON.stringify({desktop,mobile,screenshot:'target/edit-toolbar.png'}, null, 2));
} finally { await command('Target.closeTarget', {targetId}); ws.close(); }

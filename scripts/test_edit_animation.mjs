// Native Rail authoring regression, using the real editor + CDP keyboard/mouse.
// SKY_TEST_DISK_WEB=1 serves the local WASM build over a separate isolated origin.
import assert from 'node:assert/strict';
import { setTimeout as delay } from 'node:timers/promises';
import { mkdir, writeFile } from 'node:fs/promises';
import { localWeb } from './test_local_web.mjs';

const upstream = process.argv[2] ?? 'http://127.0.0.1:8137';
const disk = process.env.SKY_TEST_DISK_WEB ? await localWeb(upstream) : null;
const origin = disk?.origin ?? upstream;
const cdp = process.env.SKY_TEST_CDP ?? 'http://127.0.0.1:19227';
const browser = await (await fetch(cdp + '/json/version')).json();
const ws = new WebSocket(browser.webSocketDebuggerUrl);
await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
let lastId = 0, sessionId, browserContextId;
const pending = new Map();
ws.onmessage = ({ data }) => {
    const { id, result, error } = JSON.parse(data), p = pending.get(id);
    if (!p) return;
    pending.delete(id);
    error ? p.reject(Error(error.message)) : p.resolve(result);
};
const command = (method, params = {}, sid) => new Promise((resolve, reject) => {
    const id = ++lastId;
    pending.set(id, { resolve, reject });
    ws.send(JSON.stringify({ id, method, params, ...(sid ? { sessionId: sid } : {}) }));
});
const send = (method, params = {}) => command(method, params, sessionId);
async function evaluate(expression) {
    const { result, exceptionDetails } = await send('Runtime.evaluate', { expression, returnByValue: true });
    if (exceptionDetails) throw Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
}
async function until(expression, label) {
    for (let i = 0; i < 150; i++) {
        if (await evaluate(expression)) return;
        await delay(200);
    }
    throw Error((label ?? expression) + ': ' + await evaluate('document.body.innerText.slice(-1600)'));
}
const click = id => evaluate(`document.getElementById(${JSON.stringify(id)}).click()`);
const blur = () => evaluate('document.activeElement?.blur()');
async function change(id, value, event = 'change') {
    await evaluate(`(()=>{const e=document.getElementById(${JSON.stringify(id)});e.${typeof value === 'boolean' ? 'checked' : 'value'}=${JSON.stringify(value)};e.dispatchEvent(new Event(${JSON.stringify(event)},{bubbles:true}));})()`);
}
async function shortcut(key) {
    const params = { code: 'Key' + key.toUpperCase(), key, modifiers: 2, windowsVirtualKeyCode: key.toUpperCase().charCodeAt(0) };
    await send('Input.dispatchKeyEvent', { type: 'keyDown', ...params });
    await send('Input.dispatchKeyEvent', { type: 'keyUp', ...params });
}
async function pointer(x, y) {
    for (const type of ['mousePressed', 'mouseReleased']) await send('Input.dispatchMouseEvent', {
        type, x, y, button: 'left', buttons: type === 'mouseReleased' ? 0 : 1, clickCount: 1,
    });
}
const ready = 'document.querySelector("#screen-editor") && !document.querySelector("#screen-editor").hidden && !document.querySelector("#edit-toggle").disabled';
let storageKey;
const doc = () => evaluate(`JSON.parse(localStorage.getItem(${JSON.stringify(storageKey)}))`);
const trackFor = (scene, id) => scene.animations?.find(t => t.target.kind === 'node' && t.target.index === id);
const selectNode = id => evaluate(`document.querySelector('#edit-node-list [data-node="${id}"]').click()`);
// Read the actual per-instance model buffer consumed by the editable-asset draw.
// The source code uploads Uint8Array bytes with bufferData, rather than Float32Array16 bufferSubData.
const observePose = `(()=>{
    window.animationModelUploads=[];
    const p=WebGL2RenderingContext.prototype, upload=p.bufferData;
    p.bufferData=function(target,data,usage,...rest){
        const program=this.getParameter(this.CURRENT_PROGRAM);
        if(target===this.ARRAY_BUFFER && usage===this.STREAM_DRAW && ArrayBuffer.isView(data)
            && data.byteLength===64 && program && this.getUniformLocation(program,'u_assetGhost')
            && !this.getUniform(program,this.getUniformLocation(program,'u_assetGhost'))){
            const view=new DataView(data.buffer,data.byteOffset,64),matrix=[];
            for(let i=0;i<16;i++)matrix.push(view.getFloat32(i*4,true));
            window.animationModelUploads.push({matrix,time:Number(document.querySelector('#animation-time')?.value)});
            if(window.animationModelUploads.length>120)window.animationModelUploads.shift();
        }
        return upload.call(this,target,data,usage,...rest);
    };
})()`;
async function poseAt(time) {
    await evaluate('window.animationModelUploads=[]');
    await change('animation-time', String(time), 'input');
    await until(`animationModelUploads.some(p=>Math.abs(p.time-${time})<0.001)`, 'Animated asset uploads its actual model matrix');
    return evaluate(`animationModelUploads.filter(p=>Math.abs(p.time-${time})<0.001).at(-1).matrix`);
}
async function screenshot(path) {
    const image = await send('Page.captureScreenshot', { format: 'png', captureBeyondViewport: false });
    await mkdir('target', { recursive: true });
    await writeFile(path, Buffer.from(image.data, 'base64'));
}
async function sourceClone() {
    const r = await evaluate('(()=>{const r=document.querySelector("#canvas").getBoundingClientRect();return {x:r.x,y:r.y,w:r.width,h:r.height}})()');
    const visited = new Set();
    for (let row = 1; row <= 12; row++) for (let col = 1; col <= 16; col++) {
        const x = r.x + r.w * col / 17, y = r.y + r.h * row / 13;
        if (!await evaluate(`document.elementFromPoint(${x},${y})?.id === 'canvas'`)) continue;
        await click('edit-tool-select'); await pointer(x, y);
        const hit = await evaluate('(()=>{const e=document.querySelector("#edit-selected");return {kind:e.dataset.sourceKind,index:Number(e.dataset.sourceIndex)}})()');
        if (hit.kind !== 'instance' || visited.has(hit.index)) continue;
        visited.add(hit.index);
        await blur(); await shortcut('c');
        if (!await evaluate('document.querySelector("#edit-status").textContent.startsWith("已复制完整组件属性")')) continue;
        await shortcut('v');
        await until('Number(document.querySelector("#edit-count").textContent) === 1', 'Static source must create an authored clone');
        [storageKey] = await evaluate('Object.keys(localStorage).filter(k=>k.startsWith("sky.sceneEdits."))');
        assert.ok(storageKey);
        return (await doc()).nodes[0];
    }
    assert.fail('Could not select/copy a static native LevelMesh');
}

try {
    ({ browserContextId } = await command('Target.createBrowserContext', { disposeOnDetach: true }));
    const { targetId } = await command('Target.createTarget', { url: 'about:blank', browserContextId });
    ({ sessionId } = await command('Target.attachToTarget', { targetId, flatten: true }));
    await send('Page.enable'); await send('Runtime.enable');
    await send('Page.addScriptToEvaluateOnNewDocument', { source: observePose });
    await send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
    await send('Page.bringToFront');
    await send('Page.navigate', { url: origin + '/?dev=1&level=CandleSpace&cam=-0.35,5,10.25,3.142,-0.65' });
    await until(ready, 'Editor must load'); await click('edit-toggle');
    await until('document.body.classList.contains("scene-editing")');
    const node = await sourceClone();
    await selectNode(node.id); await click('edit-animation');
    await until('!document.querySelector("#edit-animation-panel").hidden && !document.querySelector("#animation-add").disabled');
    await click('animation-add');
    await until('!document.querySelector("#animation-controls").hidden');
    const initial = await doc(), originalTrack = trackFor(initial, node.id);
    assert.equal(initial.version, 5, 'Track authoring promotes scene to v5');
    assert.equal(originalTrack.points.length, 2);
    assert.deepEqual(originalTrack.points[0], node.position);
    assert.equal(originalTrack.duration, 5);
    assert.equal(originalTrack.enabled, true);
    console.log('Animation track created', { id: node.id, source: node.source_instance.object_name });

    const previousCamera = await evaluate('skyCam.get()');
    await evaluate(`skyCam.set(...${JSON.stringify([node.position[0] + 1.5, node.position[1] + 3, node.position[2] + 10, 0, -0.25])})`);
    await change('animation-duration', '2.5');
    await change('animation-loop', true); await change('animation-orient', true);
    await change('animation-enabled', false);
    assert.equal(trackFor(await doc(), node.id).enabled, false, 'Enabled checkbox persists');
    await until('document.querySelector("#animation-path path")?.getAttribute("d").length > 0', 'Disabled track remains visible for editing');
    const disabledPose0 = await poseAt(0), disabledPoseMid = await poseAt(1.25);
    assert.deepEqual(disabledPoseMid, disabledPose0, 'Disabled track remains static during timeline scrubbing');
    assert.ok(await evaluate('document.querySelector("#animation-path circle") !== null'), 'Disabled track retains path-point handles');
    await change('animation-enabled', true);
    const point = node.position.map((v, i) => v + [0.25, 0.5, -0.75][i]);
    for (const [i, axis] of ['x', 'y', 'z'].entries()) await change('animation-' + axis, String(point[i]));
    const edited = trackFor(await doc(), node.id);
    assert.equal(edited.duration, 2.5); assert.equal(edited.looping, true); assert.equal(edited.orient, true);
    for (let i = 0; i < 3; i++) assert.ok(Math.abs(edited.points[0][i] - point[i]) < 1e-5, 'XYZ input persists');
    const twoPoints = structuredClone(edited);
    await click('animation-insert');
    let inserted = trackFor(await doc(), node.id);
    assert.equal(inserted.points.length, 3, 'Insert point adds midpoint');
    for (let i = 0; i < 3; i++) assert.ok(Math.abs(inserted.points[1][i] - (twoPoints.points[0][i] + twoPoints.points[1][i]) / 2) < 1e-5);
    await change('animation-points', '1'); await click('animation-remove-point');
    assert.deepEqual(trackFor(await doc(), node.id), twoPoints, 'Remove selected midpoint restores both endpoints');
    await click('animation-remove-point');
    assert.deepEqual(trackFor(await doc(), node.id), twoPoints, 'Two endpoints cannot be removed');

    // The camera frames both endpoint handles for an actual SVG hit-test.
    await change('animation-points', '0');
    const pointSelector = '#animation-path circle[data-point="1"]';
    await until(`(()=>{const e=document.querySelector(${JSON.stringify(pointSelector)});if(!e)return false;const r=e.getBoundingClientRect();return r.x>0&&r.y>0&&r.right<innerWidth&&r.bottom<innerHeight&&document.elementFromPoint(r.x+r.width/2,r.y+r.height/2)===e})()`, 'Second SVG path point must be visible and hit-testable');
    const endpoint = await evaluate(`(()=>{const r=document.querySelector(${JSON.stringify(pointSelector)}).getBoundingClientRect();return [r.x+r.width/2,r.y+r.height/2]})()`);
    await pointer(...endpoint);
    await until('document.querySelector("#animation-points").value === "1"', 'Actual SVG point click selects corresponding dropdown option');
    for (const [axis, i] of [['x', 0], ['y', 1], ['z', 2]]) {
        const value = await evaluate(`Number(document.querySelector('#animation-${axis}').value)`);
        assert.ok(Math.abs(value - twoPoints.points[1][i]) < 1e-5, 'SVG selection synchronizes point XYZ fields');
    }
    await evaluate(`skyCam.set(...${JSON.stringify(previousCamera)})`);
    const beforePreview = await doc();
    await evaluate('document.querySelector("#animation-time").scrollIntoView({block:"nearest"})');
    const pose0 = await poseAt(0);
    await screenshot('target/test-animation-0.png');
    const poseMid = await poseAt(1.25);
    await screenshot('target/test-animation-mid.png');
    const displacement = Math.hypot(...poseMid.slice(12, 15).map((v, i) => v - pose0[12 + i]));
    assert.ok(displacement > 0.1, 'Scrubbing changes actual WebGL model translation, not only UI time');
    assert.notDeepEqual(pose0, poseMid, 'Rendered model matrix changes between zero and midpoint');
    await writeFile('target/test-animation-poses.json', JSON.stringify({ pose0, poseMid, displacement }, null, 2));
    console.log('Actual WebGL pose displacement', displacement, 'screenshots: target/test-animation-{0,mid}.png');
    await change('animation-time', '1.25', 'input');
    await until('document.querySelector("#animation-clock").textContent === "1.25 s"', 'Timeline updates preview clock');
    assert.equal(await evaluate('document.querySelector("#animation-play").textContent'), '播放');
    await click('animation-play');
    await until('Number.parseFloat(document.querySelector("#animation-clock").textContent) > 1.4', 'Playback clock advances');
    await click('animation-play');
    const paused = await evaluate('document.querySelector("#animation-clock").textContent');
    await delay(250);
    assert.equal(await evaluate('document.querySelector("#animation-clock").textContent'), paused, 'Pause freezes clock');
    await click('animation-stop');
    await until('document.querySelector("#animation-clock").textContent === "0.00 s"', 'Stop returns clock to zero');
    assert.deepEqual(await doc(), beforePreview, 'Timeline and playback do not modify authored scene');

    await blur(); await shortcut('c'); await shortcut('v');
    await until('Number(document.querySelector("#edit-count").textContent) === 2', 'Copy/paste animated source creates another node');
    const copied = await doc(), clone = copied.nodes.find(n => n.id !== node.id), cloneTrack = trackFor(copied, clone.id);
    assert.deepEqual({ ...clone, id: node.id }, node, 'Animated source node properties remain intact');
    assert.deepEqual({ ...cloneTrack, target: twoPoints.target }, twoPoints, 'Pasted animation retains properties and retargets new node ID');
    assert.deepEqual(trackFor(copied, node.id), twoPoints, 'Copy leaves original track unchanged');
    const timeOrigin = await evaluate('performance.timeOrigin');
    await send('Page.reload', { ignoreCache: true });
    await until(`performance.timeOrigin !== ${timeOrigin} && ${ready}`, 'Reload must finish');
    await click('edit-toggle');
    assert.deepEqual(await doc(), copied, 'Node/track/source reference persist on reload');
    await selectNode(clone.id); await click('edit-animation');
    await until('!document.querySelector("#animation-controls").hidden');
    assert.equal(await evaluate('Number(document.querySelector("#animation-duration").value)'), 2.5);
    assert.equal(await evaluate('document.querySelector("#animation-loop").checked && document.querySelector("#animation-orient").checked'), true);
    await click('animation-delete');
    assert.equal(trackFor(await doc(), clone.id), undefined, 'Delete removes only selected track');
    assert.deepEqual(trackFor(await doc(), node.id), twoPoints);
    await blur(); await shortcut('z');
    assert.deepEqual((await doc()).animations, copied.animations, 'Ctrl+Z restores deleted track');
    await blur();
    await send('Input.dispatchKeyEvent', { type: 'keyDown', code: 'Delete', key: 'Delete', windowsVirtualKeyCode: 46 });
    await send('Input.dispatchKeyEvent', { type: 'keyUp', code: 'Delete', key: 'Delete', windowsVirtualKeyCode: 46 });
    assert.equal((await doc()).nodes.length, 1, 'Deleting node removes it');
    assert.equal(trackFor(await doc(), clone.id), undefined, 'Deleting node removes its animation');
    await shortcut('z');
    const restored = await doc();
    assert.deepEqual(restored.nodes, copied.nodes, 'Undo restores deleted node');
    assert.deepEqual(restored.animations, copied.animations, 'Undo restores its full animation');
    console.log('Animation passed: add v5/two points; duration/flags/XYZ; disabled visible/static; SVG point click; point insert/remove; timeline/play/pause/stop; Ctrl+C/V retarget; reload; track/node delete+undo.');
} finally {
    try { if (browserContextId) await command('Target.disposeBrowserContext', { browserContextId }); }
    finally { ws.close(); if (disk) await disk.close(); }
}

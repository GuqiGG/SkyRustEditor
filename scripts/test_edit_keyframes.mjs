// Object keyframe regression, using the real editor + CDP keyboard/mouse.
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
async function shortcut(key, modifiers = 0) {
    const params = { code: key.length === 1 ? 'Key' + key.toUpperCase() : key, key, modifiers, windowsVirtualKeyCode: key === 'Delete' ? 46 : key.toUpperCase().charCodeAt(0) };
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
            window.animationModelUploads.push({matrix,time:Number(document.querySelector('#object-track')?.dataset.time)});
            if(window.animationModelUploads.length>120)window.animationModelUploads.shift();
        }
        return upload.call(this,target,data,usage,...rest);
    };
})()`;
const openTrack = 'document.querySelector("#object-track.open .ct-lane")';
const rect = selector => evaluate(`document.querySelector(${JSON.stringify(selector)}).getBoundingClientRect().toJSON()`);
async function clickAt(selector) {
    const r = await rect(selector);
    await pointer(r.x + r.width / 2, r.y + r.height / 2);
}
async function scrub(time) {
    const r = await rect('#object-track .ct-lane');
    const dur = await evaluate('JSON.parse(document.querySelector("#object-track").dataset.track).dur');
    if (time === 0 || time === dur) {
        const count = await evaluate('document.querySelectorAll("#object-track .ct-key").length');
        await clickAt(`#object-track .ct-key[data-key="${time === 0 ? 0 : count - 1}"]`);
    } else await pointer(r.x + r.width * time / dur, r.top - 5);
}
async function dragKey(index, ratio) {
    const k = await rect(`#object-track .ct-key[data-key="${index}"]`);
    const lane = await rect('#object-track .ct-lane');
    const y = k.y + k.height/2;
    for (const [type,x] of [['mousePressed',k.x+k.width/2],['mouseMoved',lane.x+lane.width*ratio],['mouseReleased',lane.x+lane.width*ratio]]) {
        await send('Input.dispatchMouseEvent',{type,x,y,button:'left',buttons:type==='mouseReleased'?0:1,clickCount:1});
    }
}
async function transform(field,value) {
    await evaluate(`(()=>{const e=document.querySelector('[data-transform="${field}"]');e.value=${JSON.stringify(value)};e.dispatchEvent(new Event('change',{bubbles:true}));})()`);
}
async function poseAt(time) {
    await evaluate('window.animationModelUploads=[]');
    await scrub(time);
    await until(`animationModelUploads.some(p=>Math.abs(p.time-${time})<0.02)`, 'Animated asset uploads its actual model matrix');
    return evaluate(`animationModelUploads.filter(p=>Math.abs(p.time-${time})<0.02).at(-1).matrix`);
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
        await blur(); await shortcut('c', 2);
        if (!await evaluate('document.querySelector("#edit-status").textContent.startsWith("已复制完整组件属性")')) continue;
        await shortcut('v', 2);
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
    await send('Emulation.setDeviceMetricsOverride', { width: 1440, height: 1000, deviceScaleFactor: 1, mobile: false });
    await send('Page.navigate', { url: origin + '/?dev=1&level=CandleSpace&cam=-0.35,5,10.25,3.142,-0.65' });
    await until(ready); await click('edit-toggle');
    const source = await sourceClone();
    // Use the discovered mesh in an authored TRS node. A provenance-backed clone can
    // acquire shear from local rotation over a nonuniform source transform.
    const fixture = await doc();
    const { source_instance, ...node } = source;
    node.position = [0, 5, 0];
    fixture.nodes[0] = node;
    await evaluate(`localStorage.setItem(${JSON.stringify(storageKey)},${JSON.stringify(JSON.stringify(fixture))})`);
    const fixtureOrigin = await evaluate('performance.timeOrigin');
    await send('Page.navigate',{url:origin + '/?dev=1&level=CandleSpace&cam=0,5,10,0,0'});
    await until(`performance.timeOrigin!==${fixtureOrigin} && ${ready}`);
    await click('edit-toggle');
    await selectNode(node.id); await click('edit-animation');
    await until('document.querySelector("#animation-new-keyframes") && !document.querySelector("#animation-new-keyframes").disabled');
    await click('animation-new-keyframes');
    await until('!document.querySelector("#animation-controls").hidden');
    let track = trackFor(await doc(), node.id);
    assert.equal((await doc()).version, 6);
    assert.equal(track.keyframes.length, 2);
    await until(openTrack); await delay(450);
    assert.equal(await evaluate('!!document.querySelector("#camtrack .ct-lane")'), true);
    assert.equal(await evaluate('document.querySelector("#animation-legacy-tools").hidden'), true);
    await clickAt('#object-track .ct-key[data-key="1"]');
    assert.equal(await evaluate('Number(document.querySelector("#object-track").dataset.time)'), track.duration, 'End diamond selects end time');
    const baseBefore = (await doc()).nodes[0];
    const move = (x,y) => send('Input.dispatchMouseEvent',{type:'mouseMoved',x,y,buttons:0});
    await blur();
    await move(650,420); await shortcut('g'); await shortcut('x'); await move(730,420);
    assert.deepEqual((await doc()).nodes[0],baseBefore);
    await pointer(730,420);
    track=trackFor(await doc(),node.id);
    assert.notEqual(track.keyframes.at(-1).position[0],track.keyframes[0].position[0],'Left click saves G to the playhead key');
    await move(840,500); await shortcut('r'); await shortcut('y'); await move(840,575);
    await pointer(840,575);
    track=trackFor(await doc(),node.id);
    assert.notDeepEqual(track.keyframes.at(-1).rotation,track.keyframes[0].rotation,'Left click saves R to the playhead key');
    assert.deepEqual((await doc()).nodes[0],baseBefore,'Animation transforms leave the base pose intact');
    await transform('position:0', node.position[0] + 1.5);
    await transform('rotation:1', 90);
    await transform('scale:1', 2);
    await blur(); await shortcut('i');
    track=trackFor(await doc(),node.id);
    const end=track.keyframes.at(-1);
    assert.ok(Math.abs(end.position[0] - track.keyframes[0].position[0]) > 1, JSON.stringify({ keys: track.keyframes, node: (await doc()).nodes[0], ui: await evaluate('document.querySelector("#object-track").dataset.track'), status: await evaluate('document.querySelector("#edit-status").textContent') }));
    assert.ok(Math.abs(end.rotation[1]-track.keyframes[0].rotation[1]) > 0.1, 'I records actual scene rotation');
    assert.ok(Math.abs(end.scale[1] - track.keyframes[0].scale[1]) > 0.1, 'I records actual scene scale');
    const before=await doc(), duration=track.duration;
    const pose0=await poseAt(0), pose1=await poseAt(duration);
    const lengths=m=>[0,4,8].map(i=>Math.hypot(...m.slice(i,i+3)));
    lengths(pose1).forEach((v,i)=>assert.ok(Math.abs(v-end.scale[i])<1e-4,'Rendered scale matches saved keyframe'));
    assert.ok(pose0.slice(0,12).some((v,i)=>Math.abs(v-pose1[i])>.1),'Rendered rotation/scale changes');
    assert.deepEqual(await doc(),before,'Scrubbing does not save preview pose into scene');
    await scrub(duration*.4); await shortcut('i');
    track=trackFor(await doc(),node.id);
    assert.equal(track.keyframes.length,3);
    assert.ok(Math.abs(track.keyframes[1].time-duration*.4)<0.02);
    await dragKey(1,.65);
    track=trackFor(await doc(),node.id);
    assert.ok(Math.abs(track.keyframes[1].time-duration*.65)<0.02, 'Dragging the shared diamond retimes the key');
    await shortcut('Delete');
    assert.equal((await doc()).nodes.length,1, 'Delete acts on timeline, not the selected object');
    assert.equal(trackFor(await doc(),node.id).keyframes.length,2);
    await scrub(duration*.5); await shortcut('i');
    track=trackFor(await doc(),node.id);
    const playback = () => evaluate('JSON.parse(document.querySelector("#object-track").dataset.track).playing');
    await shortcut('p'); assert.equal(await playback(), true);
    await shortcut('p'); assert.equal(await playback(), false);
    const saved=await doc();
    await blur(); await shortcut('c',2); await shortcut('v',2);
    await until('Number(document.querySelector("#edit-count").textContent)===2');
    const copied=await doc(), clone=copied.nodes.find(n=>n.id!==node.id);
    assert.deepEqual(trackFor(copied,clone.id).keyframes,track.keyframes,'Copy retains every full TRS key');
    const timeOrigin=await evaluate('performance.timeOrigin');
    await send('Page.reload',{ignoreCache:true});
    await until(`performance.timeOrigin!==${timeOrigin} && ${ready}`);
    await click('edit-toggle');
    assert.deepEqual(await doc(),copied,'Reload restores keyframe times, rotation, scale and target');
    // Remove the coincident clone before observing one target's GPU matrix.
    await selectNode(clone.id); await click('edit-delete');
    await until('Number(document.querySelector("#edit-count").textContent)===1');
    await selectNode(node.id); await click('edit-animation');
    await until('!document.querySelector("#animation-controls").hidden');
    await until(openTrack); await delay(450);
    assert.equal(await evaluate('document.querySelectorAll("#object-track .ct-key").length'),3);
    await clickAt('#object-track .ct-key[data-key="2"]');
    assert.equal(await evaluate('Number(document.querySelector("#object-track").dataset.time)'),duration);
    const restored=await poseAt(duration);
    restored.forEach((v,i)=>assert.ok(Math.abs(v-pose1[i])<1e-4,'Reload restores rendered transform'));
    await writeFile('target/test-edit-keyframes-result.json',JSON.stringify({node:node.id,keys:track.keyframes,pose0,pose1,restored},null,2));
    console.log('PASS: TRS keys with nonuniform scale/rotation save, actual WebGL pose, timed insertion, copy retarget and reload restoration');
} finally {
    try { if(browserContextId) await command('Target.disposeBrowserContext',{browserContextId}); }
    finally { ws.close(); if(disk) await disk.close(); }
}

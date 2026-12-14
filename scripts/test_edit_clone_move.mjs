// Reproduce Ctrl+C/Ctrl+V -> G -> left-click against the packaged editor and existing Chrome.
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
let lastId = 0, sessionId, browserContextId, storageKey;
const pending = new Map();
ws.onmessage = ({ data }) => {
    const { id, result, error } = JSON.parse(data), p = pending.get(id);
    if (!p) return;
    pending.delete(id); error ? p.reject(Error(error.message)) : p.resolve(result);
};
const command = (method, params = {}, sid) => new Promise((resolve, reject) => {
    const id = ++lastId; pending.set(id, { resolve, reject });
    ws.send(JSON.stringify({ id, method, params, ...(sid ? { sessionId: sid } : {}) }));
});
const send = (method, params = {}) => command(method, params, sessionId);
async function evaluate(expression) {
    const { result, exceptionDetails } = await send('Runtime.evaluate', { expression, returnByValue: true });
    if (exceptionDetails) throw Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
}
async function until(expression, label = expression) {
    for (let i = 0; i < 600; i++) { if (await evaluate(expression)) return; await delay(200); }
    throw Error(label + ': ' + await evaluate('document.body.innerText.slice(-1200)'));
}
const click = id => evaluate(`document.getElementById(${JSON.stringify(id)}).click()`);
const doc = () => evaluate(`JSON.parse(localStorage.getItem(${JSON.stringify(storageKey)}))`);
const selectNode = id => evaluate(`document.querySelector('#edit-node-list [data-node="${id}"]').click()`);
async function key(key, modifiers = 0) {
    for (const type of ['keyDown', 'keyUp']) await send('Input.dispatchKeyEvent', {
        type, key, code: key.length === 1 ? 'Key' + key.toUpperCase() : key, modifiers,
        windowsVirtualKeyCode: key === 'Enter' ? 13 : key.toUpperCase().charCodeAt(0),
    });
}
const mouse = (type, [x, y], button = 'none', buttons = 0) => send('Input.dispatchMouseEvent', {
    type, x, y, button, buttons, ...(type === 'mouseMoved' ? {} : { clickCount: 1 }),
});
async function pointer(point) { await mouse('mousePressed', point, 'left', 1); await mouse('mouseReleased', point, 'left'); }
const ready = 'document.querySelector("#screen-editor") && !document.querySelector("#screen-editor").hidden && !document.querySelector("#edit-toggle").disabled';
const observe = `(()=>{window.cloneMoveUploads=[];const p=WebGL2RenderingContext.prototype,old=p.bufferData;p.bufferData=function(target,data,usage,...rest){const program=this.getParameter(this.CURRENT_PROGRAM);if(target===this.ARRAY_BUFFER&&usage===this.STREAM_DRAW&&ArrayBuffer.isView(data)&&data.byteLength===64&&program&&this.getUniformLocation(program,'u_assetGhost')&&!this.getUniform(program,this.getUniformLocation(program,'u_assetGhost'))){const v=new DataView(data.buffer,data.byteOffset,64);cloneMoveUploads.push(Array.from({length:16},(_,i)=>v.getFloat32(i*4,true)));if(cloneMoveUploads.length>120)cloneMoveUploads.shift();}return old.call(this,target,data,usage,...rest)}})()`;
const near = (a, b, label) => assert.ok(Math.abs(a - b) < 0.0002, `${label}: ${a} != ${b}`);
const results = [];
try {
    ({ browserContextId } = await command('Target.createBrowserContext', { disposeOnDetach: true }));
    const { targetId } = await command('Target.createTarget', { url: 'about:blank', browserContextId });
    ({ sessionId } = await command('Target.attachToTarget', { targetId, flatten: true }));
    await send('Page.enable'); await send('Runtime.enable');
    await send('Page.addScriptToEvaluateOnNewDocument', { source: observe });
    await send('Emulation.setDeviceMetricsOverride', { width: 1440, height: 1000, deviceScaleFactor: 1, mobile: false });
    await send('Page.bringToFront');
    await send('Page.navigate', { url: origin + '/?dev=1&level=CandleSpace&cam=-0.35,5,10.25,3.142,-0.65' });
    await until(ready); await click('edit-toggle');
    const rect = await evaluate('document.querySelector("#canvas").getBoundingClientRect().toJSON()');
    let source;
    const visited = new Set();
    outer: for (let row = 1; row <= 12; row++) for (let col = 1; col <= 16; col++) {
        const point = [rect.x + rect.width * col / 17, rect.y + rect.height * row / 13];
        if (!await evaluate(`document.elementFromPoint(${point.join(',')})?.id==='canvas'`)) continue;
        await click('edit-tool-select'); await pointer(point);
        const hit = await evaluate('document.querySelector("#edit-selected").dataset.sourceIndex');
        if (hit === undefined || visited.has(hit)) continue;
        visited.add(hit); await evaluate('document.activeElement?.blur()'); await key('c', 2);
        if (!await evaluate('document.querySelector("#edit-status").textContent.startsWith("已复制完整组件属性")')) continue;
        await key('v', 2); await until('Number(document.querySelector("#edit-count").textContent)===1');
        storageKey = await evaluate('Object.keys(localStorage).find(k=>k.startsWith("sky.sceneEdits."))');
        source = (await doc()).nodes[0]; break outer;
    }
    assert.ok(source, 'Copy one real native source instance');
    const initial = await doc();
    for (const mode of ['static-source', 'keyframes', 'rail']) {
        const fixture = structuredClone(initial);
        fixture.version = mode === 'keyframes' ? 6 : mode === 'rail' ? 5 : 2;
        fixture.nodes = [{ ...source, id: 41, position: [0, 105, 0] }];
        fixture.next_id = 42; fixture.original_edits = []; fixture.animations = [];
        if (mode !== 'static-source') {
            const track = { target: {kind: 'node', index: 41}, points: [], duration: 5, looping: false, orient: false, enabled: true };
            if (mode === 'keyframes') track.keyframes = [
                {time: 0, position: [0,105,0], rotation: [.2,.3,.4], scale: [1,2,3]},
                {time: 5, position: [3,107,-1], rotation: [.4,.2,.1], scale: [2,3,1]},
            ];
            else track.points = [[0,105,0],[3,107,-1]];
            fixture.animations.push(track);
        }
        await evaluate(`localStorage.setItem(${JSON.stringify(storageKey)},${JSON.stringify(JSON.stringify(fixture))})`);
        await send('Page.navigate', {url: origin + '/?dev=1&level=CandleSpace&cam=0,105,10,0,0'});
        await until(ready); await click('edit-toggle'); await selectNode(41);
        await evaluate('document.activeElement?.blur()'); await key('c', 2); await key('v', 2);
        await until('Number(document.querySelector("#edit-count").textContent)===2');
        const copied = await doc(), clone = copied.nodes.find(n => n.id !== 41);
        assert.deepEqual({...clone,id:41}, fixture.nodes[0], 'Copy retains complete source matrix and node data');
        if (mode !== 'static-source') assert.deepEqual(copied.animations.find(t=>t.target.index===clone.id), {...fixture.animations[0],target:{kind:'node',index:clone.id}});
        await selectNode(41); await click('edit-delete'); await selectNode(clone.id);
        if (mode === 'rail') {
            await click('edit-animation');
            await evaluate('(()=>{const e=document.querySelector("#animation-time");e.value="2";e.dispatchEvent(new Event("input",{bubbles:true}))})()');
            await delay(100);
        }
        await evaluate('document.querySelector("#canvas").focus()');
        const r = await evaluate('document.querySelector("#canvas").getBoundingClientRect().toJSON()');
        const from = [r.x + r.width*.48,r.y + r.height*.42], to = [from[0]+70,from[1]];
        const pathBefore = mode !== 'rail' ? null : await evaluate('document.querySelector("#animation-path path")?.getAttribute("d")');
        if (mode === 'rail') assert.ok(pathBefore, 'The authored animation displays its path');
        await mouse('mouseMoved',from); await key('g'); await key('x');
        await evaluate('cloneMoveUploads=[]'); await mouse('mouseMoved',to);
        if (pathBefore) assert.notEqual(await evaluate('document.querySelector("#animation-path path")?.getAttribute("d")'),pathBefore,'The whole path preview follows G before confirmation');
        await until('cloneMoveUploads.length>2', 'Preview uploads its real matrix');
        const preview = await evaluate('cloneMoveUploads.at(-1)');
        await pointer(to); await delay(300);
        const moved = await doc(), node = moved.nodes[0], delta = node.position.map((v,i)=>v-clone.position[i]);
        assert.ok(Math.abs(delta[0]) > .01, 'Left-click commits G move');
        assert.deepEqual(node.source_instance, source.source_instance, 'Full source matrix is retained exactly');
        const rendered = await evaluate('cloneMoveUploads.at(-1)');
        if (mode === 'static-source') rendered.forEach((v,i)=>near(v,preview[i],'Static source stays at preview after confirmation'));
        else {
            const before = fixture.animations[0], after = moved.animations[0];
            const points = t => mode === 'keyframes' ? t.keyframes.map(k=>k.position) : t.points;
            points(after).forEach((p,i)=>p.forEach((v,j)=>near(v,points(before)[i][j]+delta[j],mode+' entire track translates')));
            if(mode==='keyframes') after.keyframes.forEach((k,i)=>assert.deepEqual({...k,position:before.keyframes[i].position},before.keyframes[i], 'Key times, rotation, scale stay unchanged'));
            near(rendered[12],preview[12],mode+' remains moved after animation tick');
        }
        const committed = await doc();
        await key('z', 2);
        await until(`JSON.parse(localStorage.getItem(${JSON.stringify(storageKey)})).nodes[0].position[0]===${clone.position[0]}`, mode+' one-step undo restores base');
        const undone = await doc();
        assert.deepEqual(undone.nodes[0],clone,mode+' undo restores the complete source clone');
        if (mode !== 'static-source') {
            assert.deepEqual(undone.animations, copied.animations.filter(t=>t.target.index===clone.id),mode+' undo restores the whole original track');
        }
        await evaluate(`localStorage.setItem(${JSON.stringify(storageKey)},${JSON.stringify(JSON.stringify(committed))})`);
        await send('Page.reload', {ignoreCache:true}); await until(ready); await click('edit-toggle');
        assert.deepEqual(await doc(),committed, mode+' full scene survives reload');
        results.push({mode,delta,previewPosition:preview.slice(12,15),renderedPosition:rendered.slice(12,15)});
        console.log('PASS', mode, results.at(-1));
    }
    await mkdir('target',{recursive:true});
    await writeFile('target/test-edit-clone-move-result.json', JSON.stringify(results,null,2));
} finally {
    try { if(browserContextId) await command('Target.disposeBrowserContext',{browserContextId}); }
    finally { ws.close(); if (disk) await disk.close(); }
}

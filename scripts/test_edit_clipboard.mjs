// Ctrl+C/V regression. Requires desktop assets + CDP; SKY_TEST_DISK_WEB uses the local web build.
import assert from 'node:assert/strict';
import { setTimeout as delay } from 'node:timers/promises';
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
    const { id, result, error } = JSON.parse(data);
    const p = pending.get(id);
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
    throw Error((label ?? expression) + ': ' + await evaluate('document.body.innerText.slice(0,1200)'));
}
const click = id => evaluate(`document.getElementById(${JSON.stringify(id)}).click()`);
const blur = () => evaluate('document.activeElement?.blur()');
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
const keys = 'Object.keys(localStorage).filter(k=>k.startsWith("sky.sceneEdits."))';
const ready = 'document.querySelector("#screen-editor") && !document.querySelector("#screen-editor").hidden && !document.querySelector("#edit-toggle").disabled';
let storageKey;
const doc = () => evaluate(`JSON.parse(localStorage.getItem(${JSON.stringify(storageKey)}))`);
async function importDoc(value) {
    await evaluate(`(()=>{window.confirm=()=>true;const file=new File([${JSON.stringify(JSON.stringify(value))}], 'clipboard-test.json', {type:'application/json'});const transfer=new DataTransfer();transfer.items.add(file);const input=document.querySelector('#edit-import-file');input.files=transfer.files;input.dispatchEvent(new Event('change',{bubbles:true}));})()`);
    await until(`JSON.parse(localStorage.getItem(${JSON.stringify(storageKey)})).nodes.length === ${value.nodes.length}`, 'Fixture import must finish');
}
// Observe the existing public worker transport before its transferable buffer detaches.
// RequestBody::LoadEditMesh is enum 5; parse only id, variant, key/path and Option discriminant.
const observeWorker = `(()=>{
    window.clipboardMeshRequests=[];
    const post=Worker.prototype.postMessage;
    Worker.prototype.postMessage=function(message,...rest){
        try {
            const bytes=message.bin;
            if(bytes instanceof Uint8Array){
                let offset=0;
                const uint=()=>{let n=0,s=0,b;do{b=bytes[offset++];n+=(b&127)*2**s;s+=7;if(s>35)throw Error('varint');}while(b&128);return n};
                const str=()=>{const n=uint(),v=new TextDecoder().decode(bytes.subarray(offset,offset+n));offset+=n;return v};
                uint();
                if(uint()===5){const key=str(),path=str(),binding=bytes[offset++];window.clipboardMeshRequests.push({key,path,binding,bindingBytes:Array.from(bytes.subarray(offset))});}
            }
        }catch{}
        return post.call(this,message,...rest);
    };
})()`;

async function copyOriginal() {
    const r = await evaluate('(()=>{const r=document.querySelector("#canvas").getBoundingClientRect();return {x:r.x,y:r.y,w:r.width,h:r.height}})()');
    const visited = new Set();
    for (let row = 1; row <= 12; row++) for (let col = 1; col <= 16; col++) {
        const x = r.x + r.w * col / 17, y = r.y + r.h * row / 13;
        if (!await evaluate(`document.elementFromPoint(${x},${y})?.id === 'canvas'`)) continue;
        await click('edit-tool-select');
        await pointer(x, y);
        const hit = await evaluate('(()=>{const e=document.querySelector("#edit-selected");return {kind:e.dataset.sourceKind,index:Number(e.dataset.sourceIndex)}})()');
        if (hit.kind !== 'instance' || visited.has(hit.index)) continue;
        visited.add(hit.index);
        await blur();
        await shortcut('c');
        if (!await evaluate('document.querySelector("#edit-status").textContent.startsWith("已复制完整组件属性")')) continue;
        await shortcut('v');
        await until('Number(document.querySelector("#edit-count").textContent) === 1', 'Original paste creates a node');
        [storageKey] = await evaluate(keys);
        assert.ok(storageKey);
        return hit;
    }
    assert.fail('No static native LevelMesh could be copied: ' + await evaluate('document.querySelector("#edit-status").textContent'));
}

try {
    ({ browserContextId } = await command('Target.createBrowserContext', { disposeOnDetach: true }));
    const { targetId } = await command('Target.createTarget', { url: 'about:blank', browserContextId });
    ({ sessionId } = await command('Target.attachToTarget', { targetId, flatten: true }));
    await send('Page.enable'); await send('Runtime.enable');
    await send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
    await send('Page.addScriptToEvaluateOnNewDocument', { source: observeWorker });
    await send('Page.bringToFront');
    await send('Page.navigate', { url: origin + '/?dev=1&level=CandleSpace&cam=-0.35,5,10.25,3.142,-0.65' });
    await until(ready, 'Editor must load');
    assert.deepEqual(await evaluate(keys), [], 'Test browser context starts without edits');
    await click('edit-toggle');
    await until('document.body.classList.contains("scene-editing")');

    const hit = await copyOriginal();
    const originalDoc = await doc();
    const sourceNode = originalDoc.nodes[0];
    const source = sourceNode.source_instance;
    assert.equal(sourceNode.kind, 'asset');
    assert.equal(source.index, hit.index);
    assert.equal(source.library, originalDoc.library);
    assert.equal(source.level, originalDoc.level);
    assert.ok(source.object_name && source.resource && sourceNode.asset_key, 'Exact source name/resource/model are retained');
    assert.equal(source.transform.length, 16);
    assert.deepEqual(sourceNode.position, source.transform.slice(12, 15));
    assert.deepEqual(sourceNode.rotation ?? [0, 0, 0], [0, 0, 0]);
    assert.deepEqual(sourceNode.scale ?? [1, 1, 1], [1, 1, 1]);
    const sourceKey = `source-instance:${source.index}:${new TextEncoder().encode(source.object_name).length}:${source.object_name}:${new TextEncoder().encode(source.resource).length}:${source.resource}:${sourceNode.asset_key}`;
    await until(`clipboardMeshRequests.some(r=>r.key===${JSON.stringify(sourceKey)})`, 'Source clone must request its own material binding key');
    const request = await evaluate(`clipboardMeshRequests.find(r=>r.key===${JSON.stringify(sourceKey)})`);
    assert.equal(request.path.toLowerCase(), sourceNode.asset_key.toLowerCase());
    assert.ok(request.binding === 0 || request.binding === 1, 'Exact source material Option is carried by LoadEditMesh');
    if (request.binding === 1) assert.ok(request.bindingBytes.length > 0, 'Source material bytes are present');
    const timeOrigin = await evaluate('performance.timeOrigin');
    await send('Page.reload', { ignoreCache: true });
    await until(`performance.timeOrigin !== ${timeOrigin} && ${ready}`, 'Reload must finish');
    await click('edit-toggle');
    assert.deepEqual(await doc(), originalDoc, 'Source identity, full matrix and node persist on reload');
    await until(`clipboardMeshRequests.some(r=>r.key===${JSON.stringify(sourceKey)})`, 'Reload must rebind the exact original material');
    assert.deepEqual(await evaluate(`clipboardMeshRequests.find(r=>r.key===${JSON.stringify(sourceKey)})`), request);

    // Use the proven existing mesh as an authored Asset, with every nondefault node property.
    const fixture = structuredClone(originalDoc);
    fixture.nodes = [{ id: 41, kind: 'asset', asset_key: sourceNode.asset_key,
        position: [2.25, 3.5, -4.75], rotation: [0.25, -0.5, 0.75], scale: [1.25, 2.5, 0.75] }];
    fixture.next_id = 42; fixture.animations = []; fixture.original_edits = [];
    await importDoc(fixture);
    await evaluate('document.querySelector("#edit-node-list [data-node=\\"41\\"]").click()');
    await blur(); await shortcut('c');
    const before = await doc();
    await shortcut('v');
    await until(`JSON.parse(localStorage.getItem(${JSON.stringify(storageKey)})).nodes.length === 2`, 'Authored keyboard paste creates a node');
    const pasted = await doc();
    const clone = pasted.nodes.find(n => n.id !== 41);
    assert.ok(clone && clone.id !== 41);
    assert.deepEqual({ ...clone, id: 41 }, before.nodes[0], 'All authored properties clone unchanged except ID');
    await shortcut('z');
    await until(`JSON.parse(localStorage.getItem(${JSON.stringify(storageKey)})).nodes.length === 1`, 'Ctrl+Z undoes paste');
    assert.deepEqual((await doc()).nodes, before.nodes);

    // The global scene handler must leave text fields their browser keyboard actions.
    await evaluate(`(()=>{const e=document.querySelector('#edit-search');e.focus();e.value='input clipboard guard';e.select();})()`);
    const beforeInput = await doc();
    await shortcut('c'); await shortcut('v');
    assert.deepEqual(await doc(), beforeInput, 'Focused input Ctrl+C/V must not mutate the scene');
    await blur(); await shortcut('v');
    await until(`JSON.parse(localStorage.getItem(${JSON.stringify(storageKey)})).nodes.length === 2`, 'Input copy must not replace the editor clipboard');
    const afterInput = (await doc()).nodes.find(n => n.id !== 41);
    assert.deepEqual({ ...afterInput, id: 41 }, before.nodes[0]);
    console.log('Clipboard passed: native source/material key + reload; authored full properties + new ID; Ctrl+Z; input focus guard.', { source: source.object_name, binding: request.binding });
} finally {
    try { if (browserContextId) await command('Target.disposeBrowserContext', { browserContextId }); }
    finally { ws.close(); if (disk) await disk.close(); }
}

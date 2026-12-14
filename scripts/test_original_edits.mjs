// Browser regression for source-level instance and terrain edits.
// Run with the desktop asset service and Chrome CDP; SKY_TEST_DISK_WEB serves the local web build.
import assert from 'node:assert/strict';
import { localWeb } from './test_local_web.mjs';
import { setTimeout as delay } from 'node:timers/promises';

const upstream = process.argv[2] ?? 'http://127.0.0.1:8137';
const disk = process.env.SKY_TEST_DISK_WEB ? await localWeb(upstream) : null;
const origin = disk?.origin ?? upstream;
const cdp = process.env.SKY_TEST_CDP ?? 'http://127.0.0.1:19227';
const browser = await (await fetch(cdp + '/json/version')).json();
const ws = new WebSocket(browser.webSocketDebuggerUrl);
await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
let lastId = 0;
let sessionId;
let browserContextId;
const pending = new Map();
ws.onmessage = ({ data }) => {
    const { id, result, error } = JSON.parse(data);
    const command = pending.get(id);
    if (!command) return;
    if (error) command.reject(Error(error.message));
    else command.resolve(result);
    pending.delete(id);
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
async function until(expression, message = expression) {
    for (let i = 0; i < 150; i++) {
        if (await evaluate(expression)) return;
        await delay(200);
    }
    throw Error(message + ': ' + await evaluate('document.body.innerText.slice(0, 1000)'));
}
const click = id => evaluate('document.getElementById(' + JSON.stringify(id) + ').click()');
const pointer = async (x, y, types = ['mousePressed', 'mouseReleased']) => {
    for (const type of types) await send('Input.dispatchMouseEvent', {
        type, x, y, button: 'left', buttons: type === 'mouseReleased' ? 0 : 1, clickCount: 1,
    });
};
const storedKeys = 'Object.keys(localStorage).filter(k => k.startsWith("sky.sceneEdits."))';
const url = origin + '/?dev=1&level=CandleSpace&cam=-0.35,5,10.25,3.142,-0.65';
const ready = 'document.querySelector("#screen-editor") && !document.querySelector("#screen-editor").hidden && !document.querySelector("#edit-toggle").disabled';

async function findOriginal(kind) {
    const rect = await evaluate('(()=>{const r=document.querySelector("#canvas").getBoundingClientRect();return {x:r.x,y:r.y,w:r.width,h:r.height}})()');
    assert.ok(rect.w > 100 && rect.h > 100, 'main viewport canvas must be visible');
    // Probe interior canvas pixels with actual mouse events. No application test hooks or synthetic DOM events.
    for (let row = 1; row <= 12; row++) {
        for (let col = 1; col <= 16; col++) {
            const x = rect.x + rect.w * col / 17;
            const y = rect.y + rect.h * row / 13;
            if (!await evaluate('document.elementFromPoint(' + x + ',' + y + ')?.id === "canvas"')) continue;
            await click('edit-tool-select');
            await pointer(x, y);
            const hit = await evaluate('(()=>{const e=document.querySelector(\'[data-testid="edit-selected"]\');return e?{kind:e.dataset.sourceKind,index:Number(e.dataset.sourceIndex),text:e.textContent.trim()}:null})()');
            if (hit?.kind === kind) return { ...hit, x, y };
        }
    }
    assert.fail('No original ' + kind + ' selected: ' + await evaluate('JSON.stringify({text:document.querySelector("#edit-selected")?.outerHTML,status:document.querySelector("#edit-status")?.textContent,cam:skyCam.get(),element:document.elementFromPoint(640,400)?.outerHTML.slice(0,200)})'));
}

try {
    ({ browserContextId } = await command('Target.createBrowserContext', { disposeOnDetach: true }));
    const { targetId } = await command('Target.createTarget', { url: 'about:blank', browserContextId });
    ({ sessionId } = await command('Target.attachToTarget', { targetId, flatten: true }));
    await send('Page.enable');
    await send('Runtime.enable');
    await send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
    await send('Page.bringToFront');
    await send('Page.navigate', { url });
    await until(ready, 'Editor must load on MainStreet');
    assert.deepEqual(await evaluate(storedKeys), [], 'isolated disk fixture must start without scene edits');
    await click('edit-toggle');
    await until('document.body.classList.contains("scene-editing")', 'Scene edit mode must open');
    await until('document.querySelector("#edit-tool-select")', 'Original-object select tool must be present');
    await click('edit-tool-select');

    console.log('Selecting original instance');
    const instance = await findOriginal('instance');
    assert.ok(Number.isInteger(instance.index) && instance.index >= 0, 'selection marker must identify the payload instance index');
    const inputSelector = '[data-transform="position:0"]';
    const beforeX = await evaluate('Number(document.querySelector(' + JSON.stringify(inputSelector) + ')?.value)');
    assert.ok(Number.isFinite(beforeX), 'selected source transform fields must show its initial position');
    // Selection is transient; it must not write a no-op original override.
    const keysBeforeTransform = await evaluate(storedKeys);
    assert.ok(keysBeforeTransform.length <= 1, 'selecting a source must not create unrelated scene documents');
    const movedX = beforeX + 0.75;
    await evaluate(`(()=>{const e=document.querySelector('[data-transform="position:0"]');e.value=${JSON.stringify(String(movedX))};e.dispatchEvent(new Event("change",{bubbles:true}))})()`);
    const keys = await evaluate(storedKeys);
    assert.equal(keys.length, 1, 'transform creates one source scene document: ' + await evaluate("JSON.stringify({keys:Object.keys(localStorage),status:document.querySelector('#edit-status').textContent,value:document.querySelector('[data-transform=\"position:0\"]').value,valid:document.querySelector('[data-transform=\"position:0\"]').checkValidity()})"));
    const [key] = keys;
    const doc = () => evaluate('JSON.parse(localStorage.getItem(' + JSON.stringify(key) + '))');
    const entry = d => d.original_edits?.find(e => e.target.kind === 'instance' && e.target.index === instance.index);
    const moved = await doc();
    assert.ok(moved.version >= 4);
    assert.equal(entry(moved).position[0], movedX, 'numeric transform must update the original instance edit');
    assert.equal(await evaluate('document.querySelector("#edit-save-state").dataset.state'), 'saved', 'source transform must persist');
    const timeOrigin = await evaluate('performance.timeOrigin');
    await send('Page.reload', { ignoreCache: true });
    await until('performance.timeOrigin !== ' + timeOrigin + ' && ' + ready, 'Editor must reload from the isolated disk fixture');
    await click('edit-toggle');
    await until('document.body.classList.contains("scene-editing")', 'Editor must reopen after reload');
    await until('localStorage.getItem(' + JSON.stringify(key) + ') !== null', 'Source edit document must survive reload');
    assert.deepEqual(await doc(), moved, 'original transform must persist byte-for-byte through reload');

    // Select the same original object again using CDP mouse input and exercise delete/undo.
    await click('edit-tool-select');
    const selectedAgain = await findOriginal('instance');
    assert.equal(selectedAgain.index, instance.index, 'same source instance must be selectable after reload');
    await send('Input.dispatchKeyEvent', { type: 'keyDown', code: 'Delete', key: 'Delete', windowsVirtualKeyCode: 46 });
    await until('Boolean(' + JSON.stringify(key) + ') && (JSON.parse(localStorage.getItem(' + JSON.stringify(key) + ')).original_edits||[]).some(e=>e.target.kind==="instance"&&e.target.index===' + instance.index + '&&e.deleted)', 'Delete must persist a hidden original instance');
    assert.equal(entry(await doc()).deleted, true);
    await click('edit-undo');
    await until('!(JSON.parse(localStorage.getItem(' + JSON.stringify(key) + ')).original_edits||[]).some(e=>e.target.kind==="instance"&&e.target.index===' + instance.index + '&&e.deleted)', 'Undo must restore the original instance');
    assert.equal(entry(await doc()).position[0], movedX, 'undoing delete must retain the prior original transform');

    // Terrain chunk selection/deletion and restore exercise original terrain targeting independently of brush stamps.
    await evaluate('(()=>{const c=skyCam.get();c[4]=-1.5;skyCam.set(...c)})()');
    console.log('Selecting original terrain');
    const terrain = await findOriginal('terrain_chunk');
    console.log('Terrain selected', terrain);
    assert.ok(Number.isInteger(terrain.index) && terrain.index >= 0, 'terrain selection marker must identify the source chunk');
    const beforeTerrainMove = await doc();
    const terrainX = await evaluate(`Number(document.querySelector('[data-transform="position:0"]').value)`);
    await evaluate(
        `(()=>{const e=document.querySelector('[data-transform="position:0"]');e.value=${JSON.stringify(String(terrainX + 0.25))};e.dispatchEvent(new Event("change",{bubbles:true}))})()`
    );
    assert.equal((await doc()).original_edits.find(e=>e.target.kind==='terrain_chunk'&&e.target.index===terrain.index).position[0], terrainX + 0.25, 'original terrain numeric move must persist');
    await click('edit-undo');
    assert.deepEqual(await doc(), beforeTerrainMove, 'terrain move undo must restore the prior scene');
    await send('Input.dispatchKeyEvent', { type: 'keyDown', code: 'Delete', key: 'Delete', windowsVirtualKeyCode: 46 });
    await until('(JSON.parse(localStorage.getItem(' + JSON.stringify(key) + ')).original_edits||[]).some(e=>e.target.kind==="terrain_chunk"&&e.target.index===' + terrain.index + '&&e.deleted)', 'Delete must persist an original terrain chunk edit');
    await click('edit-undo');
    await until('!(JSON.parse(localStorage.getItem(' + JSON.stringify(key) + ')).original_edits||[]).some(e=>e.target.kind==="terrain_chunk"&&e.target.index===' + terrain.index + '&&e.deleted)', 'Undo must restore the original terrain chunk');

    // Sculpt the source terrain with the normal Ground brush and verify persisted stamps + undo.
    console.log('Sculpting original terrain');
    const beforeSculpt = await doc();
    await click('edit-tool-brush');
    await until('document.querySelector("#edit-brush-grid [data-tile=ground]")', 'Ground terrain brush must be available');
    await evaluate('document.querySelector("#edit-brush-grid [data-tile=ground]").click()');
    const mode = await evaluate('document.getElementById("edit-terrain-mode")?.value ?? null');
    if (mode !== null) {
        await evaluate('(()=>{const e=document.getElementById("edit-terrain-mode");e.value="raise";e.dispatchEvent(new Event("change",{bubbles:true}))})()');
        await evaluate('(()=>{const e=document.getElementById("edit-ground-height");if(e)e.value="0.75";const r=document.getElementById("edit-ground-radius");if(r)r.value="1.5"})()');
        const brush = await evaluate('(()=>{const r=document.querySelector("#canvas").getBoundingClientRect();return [r.x+r.width*.5,r.y+r.height*.54]})()');
        await pointer(brush[0], brush[1], ['mousePressed']);
        await pointer(brush[0] + 120, brush[1], ['mouseMoved']);
        await pointer(brush[0] + 120, brush[1], ['mouseReleased']);
        const sculpted = await doc();
        assert.ok((sculpted.terrain_stamps?.length ?? 0) > (beforeSculpt.terrain_stamps?.length ?? 0), 'ground brush stroke must persist terrain sculpt stamps');
        await click('edit-undo');
        await until('(JSON.parse(localStorage.getItem(' + JSON.stringify(key) + ')).terrain_stamps?.length ?? 0) === ' + (beforeSculpt.terrain_stamps?.length ?? 0), 'Undo must revert terrain sculpt');
        assert.deepEqual(await doc(), beforeSculpt, 'terrain sculpt undo must restore the prior source edit document');
    } else {
        assert.fail('Ground brush must expose terrain sculpt mode on the selected source level');
    }
    const originalOnly = await doc();
    const imported = structuredClone(originalOnly);
    imported.original_edits[0].position[0] += 0.125;
    await evaluate(`(()=>{window.confirm=()=>true;const file=new File([${JSON.stringify(JSON.stringify(imported))}], 'original-edits.json', {type:'application/json'});const transfer=new DataTransfer();transfer.items.add(file);const input=document.querySelector('#edit-import-file');input.files=transfer.files;input.dispatchEvent(new Event('change',{bubbles:true}));})()`);
    await until(`JSON.parse(localStorage.getItem(${JSON.stringify(key)})).original_edits[0].position[0] === ${imported.original_edits[0].position[0]}`, 'Scene import must apply original overrides');
    assert.deepEqual(await doc(), imported);
    await click('edit-undo');
    assert.deepEqual(await doc(), originalOnly);
    await evaluate(`(()=>{window.patchIpc=[]; window.ipc={postMessage:s=>window.patchIpc.push(s)}; document.querySelector('#edit-steam-export').click()})()`);
    const ipc = await evaluate('window.patchIpc');
    assert.equal(ipc.length, 1, 'Original-only edits must reach Steam export IPC');
    assert.deepEqual(JSON.parse(ipc[0].split('\n')[2]), originalOnly);
    console.log('Original instance nearest-hit selection, numeric transform/save/reload, delete/undo, original terrain delete/undo, and terrain sculpt/undo passed.');
} finally {
    try {
        if (browserContextId) await command('Target.disposeBrowserContext', { browserContextId });
    } finally {
        ws.close();
        if (disk) await disk.close();
    }
}

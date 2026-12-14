// Run against the desktop service with an asset library and a local Chrome CDP endpoint.
import assert from 'node:assert/strict';
import { writeFile } from 'node:fs/promises';
import { setTimeout as delay } from 'node:timers/promises';

import { localWeb } from './test_local_web.mjs';
const disk = process.env.SKY_TEST_DISK_WEB ? await localWeb(process.argv[2] ?? 'http://127.0.0.1:8137') : null;
const origin = disk?.origin ?? process.argv[2] ?? 'http://127.0.0.1:8137';
const cdp = process.env.SKY_TEST_CDP ?? 'http://127.0.0.1:19227';
const browser = await (await fetch(cdp + '/json/version')).json();
const ws = new WebSocket(browser.webSocketDebuggerUrl);
await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
let lastId = 0;
const pending = new Map();
let onDialog;
ws.onmessage = ({ data }) => {
    const { id, result, error, method, params, sessionId: eventSessionId } = JSON.parse(data);
    if (method === 'Page.javascriptDialogOpening' && eventSessionId === sessionId) onDialog?.(params);
    const command = pending.get(id);
    if (!command) return;
    if (error) command.reject(Error(error.message));
    else command.resolve(result);
    pending.delete(id);
};
const command = (method, params = {}, sessionId) => new Promise((resolve, reject) => {
    pending.set(++lastId, { resolve, reject });
    ws.send(JSON.stringify({ id: lastId, method, params, sessionId }));
});
let browserContextId;
let sessionId;
const send = (method, params) => command(method, params, sessionId);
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
const url = origin + '/?dev=1&level=CandleSpace&cam=-0.35,5,10.25,3.142,-0.65';
const ready = '!document.querySelector("#screen-editor").hidden && !document.querySelector("#edit-toggle").disabled';
const storage = 'Object.keys(localStorage).filter(k => k.startsWith("sky.sceneEdits."))';
const count = 'Number(document.querySelector("#edit-count").textContent)';
const click = id => evaluate('document.getElementById(' + JSON.stringify(id) + ').click()');
async function resetEdits(accept) {
    const opened = new Promise(resolve => { onDialog = resolve; });
    const clicked = click('edit-reset');
    try {
        // A native confirm blocks Runtime.evaluate until CDP answers it.
        const dialog = await Promise.race([
            opened,
            clicked.then(() => assert.fail('Reset returned without opening its confirmation')),
            delay(5000, undefined, { ref: false }).then(() => assert.fail('Timed out waiting for reset confirmation')),
        ]);
        await send('Page.handleJavaScriptDialog', { accept });
        await clicked;
        assert.equal(dialog.type, 'confirm');
    } finally {
        onDialog = undefined;
    }
}
const tile = (grid, key) => evaluate('document.querySelector('+JSON.stringify('#'+grid+' button[data-tile="'+key+'"]')+').click()');
const readyPreview = 'i => i?.complete && i.naturalWidth > 32 && i.naturalHeight > 32';
function hasPreviewPixels(img) {
    const canvas = document.createElement('canvas');
    canvas.width = img.naturalWidth;
    canvas.height = img.naturalHeight;
    const ctx = canvas.getContext('2d');
    ctx.drawImage(img, 0, 0);
    const pixels = ctx.getImageData(0, 0, canvas.width, canvas.height).data;
    return pixels.some((value, offset) => offset % 4 === 3 && value > 0);
}

// Observe main-canvas draws without adding test exports to the app.
function traceDraws() {
    const proto = WebGL2RenderingContext.prototype;
    const active = new WeakMap(), programs = new WeakMap(), boundVao = new WeakMap(), layouts = new WeakMap();
    const draws = window.editDraws = { grass: 0, flower: 0, cloud: 0, material: 0 };
    window.terrainUploads = 0;
    const arrayBuffers = new WeakMap(), terrainBuffers = new WeakSet();
    window.cloudVolumeUploads = 0;
    const nativeTex3D = proto.texImage3D;
    proto.texImage3D = function (...args) {
        if (this.canvas.id === 'canvas') window.cloudVolumeUploads++;
        return nativeTex3D.apply(this, args);
    };
    const wrap = (name, observe) => {
        const native = proto[name];
        proto[name] = function (...args) {
            const result = native.apply(this, args);
            if (this.canvas.id === 'canvas') observe(this, active.get(this), args, result);
            return result;
        };
    };
    wrap('bufferData', (gl, _, [target, data, usage]) => {
        if (target === gl.ARRAY_BUFFER && usage === gl.DYNAMIC_DRAW && terrainBuffers.has(arrayBuffers.get(gl)) && data?.length) {
            window.terrainUploads++;
            let fingerprint = 2166136261;
            for (const byte of data) fingerprint = Math.imul(fingerprint ^ byte, 16777619);
            window.terrainFingerprint = fingerprint >>> 0;
        }
    });
    wrap('useProgram', (gl, _, [program]) => active.set(gl, program));
    wrap('getUniformLocation', (_, __, [program, name], location) => {
        if (location && (name === 'u_cloudSparse' || name === 'u_cloudSparseDist')) programs.set(program, 'cloud');
        if (location && name === 'u_material1') programs.set(program, 'material');
    });
    wrap('bindBuffer', (gl, _, [target, buffer]) => { if (target === gl.ARRAY_BUFFER) arrayBuffers.set(gl, buffer); });
    wrap('bindVertexArray', (gl, _, [vao]) => boundVao.set(gl, vao));
    wrap('vertexAttribPointer', (gl, _, [index, size, type, normalized, stride]) => {
        const vao = boundVao.get(gl);
        if (vao) layouts.set(vao, stride);
        // Terrain has a 36-byte vertex layout; identify its buffer, not one asset version’s vertex count.
        if (stride === 36 && arrayBuffers.get(gl)) terrainBuffers.add(arrayBuffers.get(gl));
    });
    wrap('drawArraysInstanced', (gl, _, [mode, first, vertices, instances]) => {
        // GrassBlade uses a 4-vertex strip and the official 24-byte instance layout.
        if (mode === gl.TRIANGLE_STRIP && vertices === 4 && instances > 0 &&
            layouts.get(boundVao.get(gl)) === 24) draws.grass += instances;
    });
    wrap('drawArrays', (gl, program, [mode, first, vertices]) => {
        // Flower uses points with the official 44-byte vertex layout.
        if (mode === gl.POINTS && layouts.get(boundVao.get(gl)) === 44) draws.flower += vertices;
        if (programs.get(program) === 'cloud') draws.cloud++;
    });
    wrap('drawElementsInstanced', (_, program) => {
        if (programs.get(program) === 'material') draws.material++;
    });
}

// Sample base-level vegetation per frame so normal map vegetation cannot satisfy a brush assertion.
async function drawDelta() {
    const { result, exceptionDetails } = await send('Runtime.evaluate', {
        expression: 'new Promise(resolve => requestAnimationFrame(() => {const a={...editDraws}; requestAnimationFrame(() => resolve(Object.fromEntries(Object.keys(a).map(k=>[k,editDraws[k]-a[k]]))))}))',
        returnByValue: true, awaitPromise: true,
    });
    if (exceptionDetails) throw Error(exceptionDetails.exception?.description ?? exceptionDetails.text);
    return result.value;
}
async function expectDraw(kind, baseline) {
    for (let tries = 0; tries < 150; tries++) {
        if ((await drawDelta())[kind] > baseline) return;
        await delay(200);
    }
    assert.fail('No additional ' + kind + ' draws after editing');
}
async function pointer(x, y, types = ['mousePressed', 'mouseReleased']) {
    for (const type of types) await send('Input.dispatchMouseEvent', { type, x, y, button: 'left', buttons: type === 'mouseReleased' ? 0 : 1, clickCount: 1 });
}
try {
    ({ browserContextId } = await command('Target.createBrowserContext', { disposeOnDetach: true }));
    const { targetId } = await command('Target.createTarget', { url: 'about:blank', browserContextId });
    ({ sessionId } = await command('Target.attachToTarget', { targetId, flatten: true }));
    await send('Page.enable');
    await send('Emulation.setDeviceMetricsOverride', { width: 1280, height: 800, deviceScaleFactor: 1, mobile: false });
    await send('Page.addScriptToEvaluateOnNewDocument', { source: `(${traceDraws})()` });
    await send('Page.bringToFront');
    await send('Page.navigate', { url });
    await until(ready);
    assert.deepEqual(await evaluate(storage), []);
    await evaluate('skyEditFeedback({message:"正在检查导出资源…",kind:"progress",progress:null,busy:true})');
    assert.equal(await evaluate('document.querySelector("#edit-operation").hidden'), false);
    assert.equal(await evaluate('document.querySelector("#edit-operation-progress").hasAttribute("value")'), false);
    assert.equal(await evaluate('document.querySelector("#edit-operation-close").hidden'), true);
    await evaluate('skyEditFeedback({message:"检查完成",kind:"success",progress:100,busy:false})');
    assert.equal(await evaluate('document.querySelector("#edit-operation-close").hidden'), false);
    await click('edit-operation-close');
    assert.equal(await evaluate('document.querySelector("#edit-operation").hidden'), true);
    await click('edit-toggle');
    assert.equal(await evaluate('document.body.classList.contains("scene-editing")'), true);
    assert.equal(await evaluate('document.querySelectorAll("#edit-categories button").length'), 9);
    const brushImages = 'Array.from(document.querySelectorAll("#edit-brush-grid img[data-preview=ready]"))';
    await until(brushImages + '.filter(' + readyPreview + ').length === 4');
    assert.equal(await evaluate(brushImages + '.every(' + hasPreviewPixels + ')'), true);
    assert.equal(await evaluate('Array.from(document.querySelectorAll("#edit-brush-grid .edit-preset-icon")).filter(i => i.getBoundingClientRect().width >= 20).length'), 4, 'brush presets use visible SVG icons');
    assert.equal(await evaluate(brushImages + '.every(i => i.hidden && i.getBoundingClientRect().height === 0)'), true, 'thumbnail bridge images stay hidden');
    const stockPixels = await evaluate(`['cloud','ground'].map(key => {
        const img = document.getElementById('edit-preview-'+key);
        const c = document.createElement('canvas'); c.width=img.naturalWidth; c.height=img.naturalHeight;
        const ctx=c.getContext('2d'); ctx.drawImage(img,0,0);
        const d=ctx.getImageData(0,0,c.width,c.height).data, bg=[...d.slice(0,3)];
        let subject=0, green=0, bright=0;
        for(let i=0;i<d.length;i+=4){
            if(bg.some((v,k)=>Math.abs(v-d[i+k])>15)) subject++;
            if(d[i+1]>d[i]*1.15 && d[i+1]>d[i+2]*1.1) green++;
            if((d[i]+d[i+1]+d[i+2])/3>150) bright++;
        }
        return {key,subject,green,bright,total:c.width*c.height};
    })`);
    assert.ok(stockPixels[0].bright > stockPixels[0].total * 0.18, 'stock cloud must have a visible light silhouette');
    assert.ok(stockPixels[1].green > stockPixels[1].total * 0.2, 'stock ground must retain green material');
    assert.ok(stockPixels.every(s => s.subject > s.total * 0.2), 'stock subjects must fill their thumbnails');
    for (const category of ['furniture','props','scene']) {
        await evaluate('document.querySelector('+JSON.stringify('[data-category="'+category+'"]')+').click()');
        await until('Array.from(document.querySelectorAll("#edit-asset-grid img[data-preview=ready]")).some(' + readyPreview + ')');
        assert.equal(await evaluate('Array.from(document.querySelectorAll("#edit-asset-grid .edit-tile-name")).some(i=>/\\.mesh$/i.test(i.textContent))'), false);
    }
    const first = await evaluate('document.querySelector("#edit-asset-grid [data-tile]").dataset.tile');
    await click('edit-page-next');
    assert.notEqual(await evaluate('document.querySelector("#edit-asset-grid [data-tile]").dataset.tile'),first);
    await click('edit-page-prev');
    assert.equal(await evaluate('document.querySelector("#edit-asset-grid [data-tile]").dataset.tile'),first);
    const baseline = await evaluate(count);
    const [x, y] = await evaluate('(() => {const r=document.querySelector("#canvas").getBoundingClientRect();return [r.x+r.width/2,r.y+r.height*.54]})()');
    assert.equal(await evaluate('document.elementFromPoint(' + x + ',' + y + ').id'), 'canvas');
    const visibleAsset = await evaluate('Array.from(document.querySelectorAll("#edit-asset-grid button")).find(b=>(' + readyPreview + ')(b.querySelector("img[data-preview=ready]")))?.dataset.tile');
    assert.match(visibleAsset, /^asset:/);
    assert.equal(await evaluate('(' + hasPreviewPixels + ')(document.querySelector(' + JSON.stringify('[data-tile="' + visibleAsset + '"] img') + '))'), true);
    if (process.argv[3]) {
        const screenshot = await send('Page.captureScreenshot', { format: 'png' });
        await writeFile(process.argv[3], Buffer.from(screenshot.data, 'base64'));
    }
    const baseMaterial = (await drawDelta()).material;
    await tile('edit-asset-grid', visibleAsset);
    await pointer(x,y);
    const changed = await evaluate(storage);
    assert.equal(changed.length, 1, 'placing an asset must update exactly one scene document');
    assert.equal(await evaluate('document.querySelector("#edit-save-state").dataset.state'), 'saved');
    assert.match(await evaluate('document.querySelector("#edit-save-state").textContent'), /已保存/);
    assert.match(await evaluate('document.querySelector("#edit-toast").textContent'), /已保存/);
    const [key] = changed;
    const doc = () => evaluate('JSON.parse(localStorage.getItem(' + JSON.stringify(key) + '))');
    assert.equal((await doc()).nodes.at(-1)?.asset_key, visibleAsset.slice(6));
    await expectDraw('material', baseMaterial);
    await click('edit-undo');
    await until(count + ' === ' + baseline);
    const savedBeforeConflict = await evaluate('localStorage.getItem(' + JSON.stringify(key) + ')');
    await evaluate('localStorage.setItem(' + JSON.stringify(key) + ', "external-window-change")');
    await pointer(x,y);
    assert.equal(await evaluate('document.querySelector("#edit-save-state").dataset.state'), 'error');
    assert.match(await evaluate('document.querySelector("#edit-toast").textContent'), /其他窗口/);
    assert.equal(await evaluate('localStorage.getItem(' + JSON.stringify(key) + ')'), 'external-window-change');
    await evaluate('localStorage.setItem(' + JSON.stringify(key) + ',' + JSON.stringify(savedBeforeConflict) + ')');

    const beforeSculpt = await doc();
    const originalStamps = beforeSculpt.terrain_stamps ?? [];
    await tile('edit-brush-grid', 'ground');
    const terrainMode = mode => evaluate('(()=>{const el=document.getElementById("edit-terrain-mode");el.value='+JSON.stringify(mode)+';el.dispatchEvent(new Event("change"))})()');
    await terrainMode('raise');
    assert.deepEqual(await evaluate(`['edit-ground-radius','edit-ground-height'].map(id=>{const e=document.getElementById(id);return [e.min,e.value,e.closest('label').hidden]})`), [['0.25','1',false],['0.1','0.25',false]]);
    await evaluate(`for (const [id, value] of [['edit-ground-radius','1.5'],['edit-ground-height','0.75'],['edit-strength','0.75']]) {
        const el = document.getElementById(id); el.value = value; el.dispatchEvent(new Event('input', {bubbles:true}));
    }`);
    assert.equal(await evaluate('document.getElementById("edit-ground-height-value").textContent'), '0.75');
    const drag = async (sx, sy, tx, ty) => {
        await pointer(sx,sy,['mousePressed']);
        await pointer(tx,ty,['mouseMoved']);
        await pointer(tx,ty,['mouseReleased']);
    };
    const uploads = await evaluate('terrainUploads');
    await pointer(x,y,['mousePressed']);
    assert.ok(await evaluate('terrainUploads') > uploads, 'ground preview must upload terrain during the stroke');
    assert.deepEqual(await doc(), beforeSculpt, 'live preview must not write the save');
    await send('Input.dispatchKeyEvent', {type:'keyDown',code:'Escape',key:'Escape',windowsVirtualKeyCode:27});
    await send('Input.dispatchKeyEvent', {type:'keyUp',code:'Escape',key:'Escape',windowsVirtualKeyCode:27});
    await pointer(x,y,['mouseReleased']);
    assert.deepEqual(await doc(), beforeSculpt, 'canceled preview must leave the save untouched');
    const originalTerrain = await evaluate('terrainFingerprint');
    assert.equal(typeof originalTerrain, 'number');
    await drag(x,y,x+145,y);
    const raised = await doc();
    assert.equal(raised.version, 3);
    assert.deepEqual(raised.nodes, beforeSculpt.nodes, 'ground brush must not create a prop node');
    assert.ok(raised.terrain_stamps.length > originalStamps.length + 1, 'a fast drag must fill intermediate brush positions');
    const { center, radius, height, slope } = raised.terrain_stamps[originalStamps.length];
    assert.ok(center.every(Number.isFinite));
    assert.deepEqual({ radius, height, slope }, { radius: 1.5, height: 0.75, slope: [0, 0] });
    await click('edit-undo');
    assert.deepEqual(await doc(), beforeSculpt);
    await terrainMode('lower');
    await pointer(x,y);
    assert.equal((await doc()).terrain_stamps.at(-1).height, -0.75);
    await click('edit-undo');
    await terrainMode('flatten');
    assert.equal(await evaluate('document.getElementById("edit-ground-height-row").hidden'), true);
    assert.equal(await evaluate('document.getElementById("edit-strength-row").hidden'), false);
    await drag(x,y,x+145,y);
    const flat = (await doc()).terrain_stamps.slice(originalStamps.length);
    assert.ok(flat.length > 1);
    assert.ok(flat.every(s => s.flatten === 0.75 && s.height === 0 && s.center[1] === flat[0].center[1]));
    await click('edit-undo');
    await terrainMode('raise');
    await pointer(x,y);
    const beforeMove = await doc();
    await terrainMode('move');
    await drag(x,y,x+120,y);
    const sculpted = await doc();
    assert.equal(sculpted.terrain_stamps.length, beforeMove.terrain_stamps.length);
    const movedStamp = sculpted.terrain_stamps.at(-1);
    assert.notDeepEqual(movedStamp.center, beforeMove.terrain_stamps.at(-1).center);
    assert.deepEqual(sculpted.nodes, beforeMove.nodes);
    await click('edit-undo');
    assert.deepEqual(await doc(), beforeMove);
    await click('edit-tool-erase');
    await pointer(x,y);
    assert.deepEqual((await doc()).terrain_stamps ?? [], originalStamps, 'eraser must remove the new terrain stamp');
    await click('edit-undo');
    assert.deepEqual(await doc(), beforeMove);

    let added = await evaluate(count);
    // Paint the cloud into the sky so its volume is inside the camera frustum.
    const groundCamera = await evaluate('skyCam.get()');
    await evaluate('skyCam.set(...' + JSON.stringify([...groundCamera.slice(0, 4), 0.15]) + ')');
    for (const kind of ['cloud', 'grass', 'flower']) {
        if (kind === 'grass') await evaluate('skyCam.set(...' + JSON.stringify(groundCamera) + ')');
        const baseDraws = (await drawDelta())[kind];
        const before = await doc();
        await tile('edit-brush-grid', kind);
        if (kind === 'cloud') {
            await evaluate('document.getElementById("edit-radius").value = "4"');
            await drag(x-130,y,x+130,y);
        } else {
            await pointer(x,y);
        }
        await until(count + ' > ' + added);
        const after = await doc();
        const newNodes = after.nodes.slice(before.nodes.length);
        assert.ok(newNodes.length > 0 && newNodes.every(node => node.kind === kind), kind + ' stroke must persist new brush nodes');
        assert.deepEqual(after.terrain_stamps, beforeMove.terrain_stamps);
        if (kind === 'cloud') {
            assert.ok(newNodes.length > 1, 'drag must create a continuous cloud trail');
            for (let i=1;i<newNodes.length;i++) {
                const d = Math.hypot(...newNodes[i].position.map((v,j)=>v-newNodes[i-1].position[j]));
                assert.ok(d <= 2.61, 'cloud dabs must overlap at the default radius');
            }
        }
        await expectDraw(kind, baseDraws);
        if (kind === 'cloud') {
            await delay(300);
            const uploads = await evaluate('window.cloudVolumeUploads');
            await delay(500);
            assert.equal(await evaluate('window.cloudVolumeUploads'), uploads, 'unchanged clouds must reuse volume textures');
        }
        if (kind === 'cloud' && process.argv[3]) {
            const shot = await send('Page.captureScreenshot', { format: 'png' });
            await writeFile(process.argv[3].replace(/\.png$/, '-cloud.png'), Buffer.from(shot.data, 'base64'));
        }
        added = await evaluate(count);
    }
    const brushed = await doc();
    await click('edit-tool-erase');
    await pointer(x,y);
    await until(count + ' < ' + added);
    await click('edit-undo');
    assert.deepEqual(await doc(), brushed);
    await evaluate('document.querySelector("[data-category=portals]").click()');
    await tile('edit-asset-grid','portal');
    await pointer(x,y);
    await until(count + ' === ' + (added+1));
    const portal = (await doc()).nodes.at(-1);
    await evaluate('(()=>{const el=document.querySelector("#edit-destination");el.value="Dawn";el.dispatchEvent(new Event("change"))})()');
    assert.match((await doc()).nodes.at(-1).destination_dir, /Dawn/i);
    await click('edit-tool-select');
    await until('!document.querySelector("#edit-gizmo").hasAttribute("hidden")');
    const [ax,ay,bx,by] = await evaluate('(()=>{const e=document.querySelector("#gizmo-x");return ["x1","y1","x2","y2"].map(k=>Number(e.getAttribute(k)))})()');
    const dx=(bx-ax)/54, dy=(by-ay)/54;
    const sx=ax+dx*40, sy=ay+dy*40;
    assert.equal(await evaluate('document.elementFromPoint('+sx+','+sy+').id'), 'gizmo-x');
    await pointer(sx,sy,['mousePressed']);
    await pointer(sx+dx*28,sy+dy*28,['mouseMoved','mouseReleased']);
    const moved = (await doc()).nodes.find(n => n.id === portal.id);
    assert.notEqual(moved.position[0], portal.position[0]);
    assert.deepEqual(moved.position.slice(1),portal.position.slice(1));
    await evaluate(`(()=>{const field=document.querySelector('[data-transform="scale:1"]');field.value="1.25";field.dispatchEvent(new Event("change",{bubbles:true}));})()`);
    assert.equal((await doc()).nodes.find(n=>n.id===portal.id).scale[1],1.25);
    const beforeGround = await doc();
    const upwardPitch = 0.65;
    const [cx, cy, cz, yaw] = groundCamera;
    await evaluate('skyCam.set(...' + JSON.stringify([cx, cy, cz, yaw, upwardPitch]) + ')');
    await tile('edit-brush-grid', 'ground');
    await terrainMode('add');
    assert.equal(await evaluate('document.querySelector("#edit-terrain-mode").value'), 'add');
    const groundDistance = 18;
    await evaluate(`(() => {
        document.getElementById('edit-ground-radius').value = '1.5';
        document.getElementById('edit-ground-height').value = '0.5';
        const distance = document.getElementById('edit-ground-distance');
        distance.value = ${groundDistance};
        distance.dispatchEvent(new Event('input', { bubbles: true }));
    })()`);
    await drag(x,y,x+145,y);
    const paintedGround = await doc();
    const clay = paintedGround.clay_stamps;
    assert.ok(clay.length > 1, 'Add drag must fill intermediate clay positions');
    assert.deepEqual(paintedGround.nodes, beforeGround.nodes);
    assert.deepEqual(paintedGround.terrain_stamps, beforeGround.terrain_stamps);
    const forward = [Math.sin(yaw) * Math.cos(upwardPitch), Math.sin(upwardPitch), -Math.cos(yaw) * Math.cos(upwardPitch)];
    for (const stamp of clay) {
        assert.equal(stamp.subtract ?? false, false);
        assert.equal(stamp.grass, true, "new terrain must retain its original grass material recipe");
        assert.equal(stamp.radius, 1.5);
        assert.equal(stamp.height, 0.5);
        assert.ok(stamp.center[1] > cy);
        const depth = stamp.center.reduce((sum, v, i) => sum + (v - groundCamera[i]) * forward[i], 0);
        assert.ok(Math.abs(depth - groundDistance) < 0.01);
    }
    await terrainMode('carve');
    await evaluate(`document.getElementById('edit-ground-height').value = '0.75'`);
    await pointer(x,y);
    const expected = await doc();
    assert.equal(expected.clay_stamps.length, clay.length + 1, 'Carve must hit committed clay collision');
    assert.equal(expected.clay_stamps.at(-1).subtract, true);
    assert.equal(expected.clay_stamps.at(-1).height, 0.75);
    if (process.argv[3]) await writeFile(process.argv[3].replace(/\.png$/, "-scene.json"), JSON.stringify(expected));
    if (process.argv[3]) {
        const shot = await send('Page.captureScreenshot', {format:'png'});
        await writeFile(process.argv[3].replace(/\.png$/, '-clay.png'), Buffer.from(shot.data, 'base64'));
    }

    await resetEdits(false);
    assert.equal(await evaluate(count), expected.nodes.length);
    assert.deepEqual(await doc(), expected, 'canceling reset must preserve all edits');
    const sculptedTerrain = await evaluate('terrainFingerprint');
    assert.notEqual(sculptedTerrain, originalTerrain, 'sculpted vertices must differ from the loaded baseline');
    await resetEdits(true);
    assert.equal(await evaluate(count), 0);
    assert.equal(await evaluate('terrainFingerprint'), originalTerrain, 'reset must restore the loaded terrain vertices');
    const reset = await doc();
    assert.deepEqual(reset.nodes, []);
    assert.deepEqual(reset.terrain_stamps ?? [], [], 'confirming reset must clear terrain stamps too');
    assert.deepEqual(reset.clay_stamps ?? [], [], 'reset must clear clay stamps');
    await click('edit-undo');
    assert.equal(await evaluate(count), expected.nodes.length);
    assert.deepEqual(await doc(), expected, 'undo must restore the entire pre-reset document');
    assert.equal(await evaluate('terrainFingerprint'), sculptedTerrain, 'undo must restore the sculpted terrain vertices');

    await evaluate('skyCam.set(...' + JSON.stringify(groundCamera) + ')');
    const clock = await evaluate('performance.timeOrigin');
    await send('Page.reload', { ignoreCache:true });
    await until('location.origin === '+JSON.stringify(origin)+' && performance.timeOrigin !== '+clock+' && '+ready);
    await click('edit-toggle');
    await until(count+' === '+expected.nodes.length);
    assert.deepEqual(await doc(), expected);
    await click('edit-toggle');
    await evaluate('document.querySelector("#btn-walk").click()');
    const [px,py,pz] = moved.position;
    await evaluate('skyCam.set(...'+JSON.stringify([px,py+1.55,pz-2,Math.PI,0])+')');
    await delay(250);
    await send('Input.dispatchKeyEvent',{type:'keyDown',code:'KeyW',key:'w',windowsVirtualKeyCode:87});
    try {
        await until('localStorage.getItem("sky.lastLevel") === '+JSON.stringify(moved.destination_dir)+' && document.querySelector("#btn-walk").getAttribute("aria-pressed") === "true"');
    } finally {
        await send('Input.dispatchKeyEvent',{type:'keyUp',code:'KeyW',key:'w',windowsVirtualKeyCode:87});
    }
    assert.equal(await evaluate('document.querySelector("#btn-walk").getAttribute("aria-pressed")'), 'true');
    console.log('Editing workspace, thumbnails, material draws, terrain stamps, upward Ground painting, official vegetation, authored clouds, transforms, reset confirmation and undo, reload and walking travel passed.');
} finally {
    try {
        if (browserContextId) await command('Target.disposeBrowserContext', { browserContextId });
    } finally { ws.close(); if (disk) await disk.close(); }
}

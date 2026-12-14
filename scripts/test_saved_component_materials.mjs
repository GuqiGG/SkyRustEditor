// Verify the actual texture and tint bindings of saved components in CandleSpace.
import assert from 'node:assert/strict';
import {readFile,writeFile} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {localWeb} from './test_local_web.mjs';
const disk=process.env.SKY_TEST_DISK_WEB?await localWeb(process.argv[2]??'http://127.0.0.1:8137'):null;
const origin=disk?.origin??process.argv[2]??'http://127.0.0.1:8137';
const version=await(await fetch('http://127.0.0.1:19227/json/version')).json();
const ws=new WebSocket(version.webSocketDebuggerUrl);await new Promise((r,j)=>{ws.onopen=r;ws.onerror=j});
let id=0,sessionId,contextId;const pending=new Map(),errors=[];
ws.onmessage=({data})=>{const r=JSON.parse(data),p=pending.get(r.id);if(r.method==='Runtime.consoleAPICalled'&&r.params.args.some(a=>/fingerprint|asset materials|Placed asset/.test(a.value??'')))console.log(r.params.args.map(a=>a.value).join(' '));if(r.method==='Runtime.exceptionThrown')errors.push(r.params.exceptionDetails.text);if(r.method==='Runtime.consoleAPICalled'&&['error','warning'].includes(r.params.type)){const text=r.params.args.map(a=>a.value??a.description??'').join(' ');if(/shader|compile|link|INVALID_/i.test(text))errors.push(text)}if(p){pending.delete(r.id);r.error?p.reject(Error(r.error.message)):p.resolve(r.result)}};
const command=(method,params={},sessionId)=>new Promise((resolve,reject)=>{pending.set(++id,{resolve,reject});ws.send(JSON.stringify({id,method,params,sessionId}))});
const send=(m,p)=>command(m,p,sessionId);
const evaluate=async expression=>{const r=await send('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(r.exceptionDetails.exception?.description??r.exceptionDetails.text);return r.result.value};
const until=async expr=>{for(let i=0;i<70;i++){if(await evaluate(expr))return;await delay(200)}throw Error('Timed out: '+expr+' '+JSON.stringify(await evaluate('({draws:window.assetDraws,probe:window.assetProbe,status:document.querySelector("#status-msg")?.textContent,text:document.body.innerText.slice(0,150),storage:Object.keys(localStorage)})'))+' '+JSON.stringify(errors))};

const fixtures = await Promise.all(process.argv.slice(3).map(async path => JSON.parse(await readFile(path, 'utf8'))));
assert.ok(fixtures.length, 'Provide at least one CandleSpace scene JSON');
// Override only the synthetic test scene when the read-only server lists a different asset set.
const scene = {...fixtures[0], library:process.env.SKY_TEST_LIBRARY ?? fixtures[0].library, nodes: [], clay_stamps: [], terrain_stamps: [], original_edits: []};
const keys = [...new Set(fixtures.flatMap(f => f.nodes.map(n => n.asset_key).filter(Boolean)))].sort();
scene.nodes = keys.map((asset_key, i) => ({id:i+1, kind:'asset', asset_key, position:[i+1,5,3]}));
scene.next_id = keys.length + 1;
function trace() {
    const proto = WebGL2RenderingContext.prototype;
    const draws = window.assetDraws = {};
    window.assetProbe = {};
    const programs = new WeakSet(), sizes = new WeakMap(), uniformNames = new WeakMap();
    const contexts = new WeakMap();
    const hook = (name, observe) => {
        const native = proto[name];
        proto[name] = function (...args) {
            const result = native.apply(this, args);
            if (this.canvas.id !== 'canvas') return result;
            if (!contexts.has(this)) contexts.set(this, {unit:0, textures:[]});
            observe(contexts.get(this), args, result);
            return result;
        };
    };
    hook('getUniformLocation', (_, [program, name], location) => {
        if (name === 'u_assetGhost') programs.add(program);
        if (location) uniformNames.set(location, name);
    });
    hook('uniform3fv', (s, [location, tint]) => {
        if (programs.has(s.program) && uniformNames.get(location) === 'u_tint') s.tint = Array.from(tint).slice(0,3);
    });
    hook('useProgram', (s, [program]) => { s.program = program; });
    hook('activeTexture', (s, [unit]) => { s.unit = unit - 0x84c0; });
    hook('bindTexture', (s, [target, texture]) => { if (target === 0x0de1) s.textures[s.unit] = texture; });
    for (const name of ['texImage2D','compressedTexImage2D','texStorage2D']) {
        hook(name, (s, args) => {
            const texture = s.textures[s.unit];
            if (texture && args[0] === 0x0de1 && (args[1] === 0 || name === 'texStorage2D')) {
                sizes.set(texture, [args[3], args[4]]);
            }
        });
    }
    hook('bufferData', (s, [target, bytes, usage]) => {
        if (programs.has(s.program)) window.assetProbe.buffer = [target, bytes?.byteLength, usage];
        if (programs.has(s.program) && target === 0x8892 && usage === 0x88e0 && bytes?.byteLength === 64) {
            s.asset = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength).getFloat32(48, true);
        }
    });
    hook('drawElementsInstanced', (s, args) => {
        if (programs.has(s.program)) window.assetProbe.draw = args;
        if (programs.has(s.program) && args[4] === 1 && Number.isInteger(s.asset)) {
            draws[s.asset] = {indices:args[1], tint:s.tint, textures:s.textures.slice(0,2).map(tex => sizes.get(tex) ?? null)};
        }
    });
}
try {
    ({browserContextId:contextId} = await command('Target.createBrowserContext',{disposeOnDetach:true}));
    const {targetId} = await command('Target.createTarget',{url:'about:blank',browserContextId:contextId});
    ({sessionId} = await command('Target.attachToTarget',{targetId,flatten:true}));
    await send('Page.enable');
    await send('Runtime.enable');
    await send('Page.addScriptToEvaluateOnNewDocument',{source:'('+trace+')();localStorage.setItem('+JSON.stringify('sky.sceneEdits.'+scene.library+':'+scene.level)+','+JSON.stringify(JSON.stringify(scene))+')'});
    await send('Page.navigate',{url:origin+'/?dev=1&ae=0&level=CandleSpace'});
    await until('document.querySelector("#edit-toggle:not([disabled])") && !document.querySelector("#screen-editor")?.hidden');
    await send('Page.bringToFront');
    await until('Object.keys(assetDraws).length === '+keys.length);
    const colorOnly = key => key.endsWith("/mapshrinesymbol_01.mesh");
    const unresolved = key => /\/cshrinecivilian_01\.mesh$/.test(key);
    const hasTexture = row => row.textures?.some(size => size?.[0]>1 && size?.[1]>1);
    const hasRed = row => [0.868653, 0.05115, 0.05115].every((v,i) => Math.abs(row.tint?.[i] - v) < 0.001);
    const valid = row => colorOnly(row.key) ? hasRed(row) : unresolved(row.key) || hasTexture(row);
    let rows;
    for (let i=0;i<100;i++) {
        const draws = await evaluate('assetDraws');
        rows = keys.map((key,i) => ({key,...draws[i+1]}));
        if (rows.every(valid)) break;
        await delay(200);
    }
    console.log(JSON.stringify(rows,null,2));
    await writeFile('target/saved-component-materials.json',JSON.stringify(rows,null,2));
    for (const row of rows) assert.ok(valid(row), 'Missing expected GPU material for '+row.key);
    assert.deepEqual(errors, []);
} finally {
    if (contextId) await command('Target.disposeBrowserContext',{browserContextId:contextId});
    ws.close();
    if (disk) await disk.close();
}

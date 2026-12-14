// Actual viewport draw regression; no external scene fixtures or user storage required.
import assert from 'node:assert/strict';
import {mkdir, writeFile} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {localWeb} from './test_local_web.mjs';

const fixtures = [
    {name:'hidden cinematic donor', key:'meshes/data/meshes/bin/cinecandlespaceendcol1.mesh', tint:[1,.531036973,.217638001]},
    {name:'Avatar bell', key:'initial/data/meshes/bin/charskykid_prop_ap02bell_02_compocc.mesh', texture:0},
    {name:'Avatar clothing', key:'initial/data/meshes/bin/body_classicpants_stripanim_compocc_zippos_zipuvs_stripuv13_stripnorm.mesh', texture:0},
    {name:'Avatar camera alias', key:'initial/data/meshes/bin/charskykid_prop_camera_compocc_zippos_zipuvs_stripuv13_stripnorm.mesh', texture:0},
    {name:'boat', key:'dawn/data/meshes/bin/boatdayanimcheap_01.mesh', texture:0},
    {name:'foliage', key:'initial/data/meshes/bin/ap24foliagepinetree_01.mesh', texture:1, foliage:true, cutout:.4},
    // ChamAlpha's u_chamColor is a dissolve-edge effect, not a global red base tint.
    // This asserts the native base binding only; it does not reproduce the complete animated Cham effect.
    {name:'shrine symbol ChamAlpha base', key:'initial/data/meshes/bin/mapshrinesymbol_01.mesh', tint:[1,1,1], texture:0, secondTexture:true},
    {name:'unsuffixed Kite native dual texture', key:'meshes/data/meshes/bin/docolor_kitelighthorn_01.mesh', texture:0, secondTexture:true},
];
const upstream=process.argv[2]??'http://127.0.0.1:8137';
const disk=process.env.SKY_TEST_DISK_WEB?await localWeb(upstream):null;
const origin=disk?.origin??upstream;
const version=await(await fetch((process.env.SKY_TEST_CDP??'http://127.0.0.1:19227')+'/json/version')).json();
const ws=new WebSocket(version.webSocketDebuggerUrl);
await new Promise((resolve,reject)=>{ws.onopen=resolve;ws.onerror=reject});
let id=0,sessionId,contextId;
const pending=new Map(), errors=[];
ws.onmessage=({data})=>{
    const message=JSON.parse(data), p=pending.get(message.id);
    if(message.method==='Runtime.exceptionThrown') errors.push(message.params.exceptionDetails.exception?.description??message.params.exceptionDetails.text);
    if(message.method==='Runtime.consoleAPICalled'&&['error','warning'].includes(message.params.type)){
        const text=message.params.args.map(a=>a.value??a.description??'').join(' ');
        if(/shader|compile|link|INVALID_/i.test(text))errors.push(text);
    }
    if(p){pending.delete(message.id);message.error?p.reject(Error(message.error.message)):p.resolve(message.result)}
};
const command=(method,params={},sid)=>new Promise((resolve,reject)=>{const request=++id;pending.set(request,{resolve,reject});ws.send(JSON.stringify({id:request,method,params,...(sid?{sessionId:sid}:{})}))});
const send=(method,params={})=>command(method,params,sessionId);
async function evaluate(expression){const r=await send('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(r.exceptionDetails.exception?.description??r.exceptionDetails.text);return r.result.value}
async function until(expression,label=expression){for(let i=0;i<150;i++){if(await evaluate(expression))return;await delay(200)}throw Error(label+': '+JSON.stringify(await evaluate('({draws:window.materialDraws,status:document.querySelector("#status-msg")?.textContent,text:document.body.innerText.slice(-700)})')))}
const click=id=>evaluate(`document.getElementById(${JSON.stringify(id)}).click()`);
const ready='document.querySelector("#edit-toggle:not([disabled])") && !document.querySelector("#screen-editor")?.hidden';
// Reuse saved-component-materials' actual draw hook, retaining each part's texture sizes and material uniforms.
function trace(){
    const proto=WebGL2RenderingContext.prototype, programs=new WeakSet(), sizes=new WeakMap(), names=new WeakMap(), contexts=new WeakMap();
    window.materialDraws={};
    const hook=(name,observe)=>{const native=proto[name];proto[name]=function(...args){const result=native.apply(this,args);if(this.canvas.id==='canvas'){if(!contexts.has(this))contexts.set(this,{unit:0,textures:[],uniforms:{}});observe(contexts.get(this),args,result)}return result}};
    hook('getUniformLocation',(_, [program,name],location)=>{if(name==='u_assetGhost')programs.add(program);if(location)names.set(location,name)});
    hook('useProgram',(s,[program])=>{s.program=program});
    for(const method of ['uniform1i','uniform1f','uniform2fv','uniform3fv','uniform4fv'])hook(method,(s,[location,value])=>{if(programs.has(s.program)){const name=names.get(location);if(name)s.uniforms[name]=ArrayBuffer.isView(value)?Array.from(value):value}});
    hook('activeTexture',(s,[unit])=>{s.unit=unit-0x84c0});
    hook('bindTexture',(s,[target,texture])=>{if(target===0x0de1)s.textures[s.unit]=texture});
    for(const name of ['texImage2D','compressedTexImage2D','texStorage2D'])hook(name,(s,args)=>{const texture=s.textures[s.unit];if(texture&&args[0]===0x0de1&&(args[1]===0||name==='texStorage2D')){const source=args[5];sizes.set(texture,args.length===6&&source&&typeof source==='object'?[source.width,source.height]:[args[3],args[4]])}});
    hook('bufferData',(s,[target,bytes,usage])=>{if(programs.has(s.program)&&target===0x8892&&usage===0x88e0&&bytes?.byteLength===64)s.asset=new DataView(bytes.buffer,bytes.byteOffset,bytes.byteLength).getFloat32(48,true)});
    hook('drawElementsInstanced',(s,args)=>{
        if(programs.has(s.program)&&args[4]===1&&Number.isInteger(s.asset)&&!s.uniforms.u_assetGhost){
            const row={indices:args[1],tint:s.uniforms.u_tint,textures:s.textures.slice(0,2).map(t=>sizes.get(t)??null),foliage:s.uniforms.u_foliage,cutout:s.uniforms.u_cutout};
            const rows=window.materialDraws[s.asset]??=[];
            const signature=JSON.stringify(row);if(!rows.some(old=>JSON.stringify(old)===signature)){rows.push(row);if(rows.length>32)rows.shift()}
        }
    });
}
const textured=(row,unit)=>row.textures?.[unit]?.every(n=>Number.isFinite(n)&&n>1);
const near=(actual,expected)=>Number.isFinite(actual)&&Math.abs(actual-expected)<.001;
function valid(f,row){return row&&(!f.tint||f.tint.every((v,i)=>near(row.tint?.[i],v)))&&(f.texture===undefined||textured(row,f.texture))&&(!f.secondTexture||textured(row,1))&&(f.foliage===undefined||Boolean(row.foliage)===f.foliage)&&(f.cutout===undefined||near(row.cutout,f.cutout))}
let result=[];
try{
    ({browserContextId:contextId}=await command('Target.createBrowserContext',{disposeOnDetach:true}));
    const {targetId}=await command('Target.createTarget',{url:'about:blank',browserContextId:contextId});
    ({sessionId}=await command('Target.attachToTarget',{targetId,flatten:true}));
    await send('Page.enable');await send('Runtime.enable');
    await send('Page.addScriptToEvaluateOnNewDocument',{source:`(${trace})();`});
    await send('Emulation.setDeviceMetricsOverride',{width:1600,height:1000,deviceScaleFactor:1,mobile:false});
    await send('Page.bringToFront');
    const url=origin+'/?dev=1&ae=0&level=CandleSpace&cam=';
    await send('Page.navigate',{url:url+'-0.35,5,10.25,3.142,-0.65'});await until(ready);await click('edit-toggle');
    await until('document.querySelector("#edit-asset-grid [data-tile=block]")');
    await evaluate('document.querySelector("#edit-asset-grid [data-tile=block]").click()');
    const [x,y]=await evaluate('(()=>{const r=document.querySelector("#canvas").getBoundingClientRect();return [r.x+r.width/2,r.y+r.height/2]})()');
    await send('Input.dispatchMouseEvent',{type:'mouseMoved',x,y});
    await send('Input.dispatchMouseEvent',{type:'mousePressed',x,y,button:'left',buttons:1,clickCount:1});
    await send('Input.dispatchMouseEvent',{type:'mouseReleased',x,y,button:'left',buttons:0,clickCount:1});
    await until('Object.keys(localStorage).some(k=>k.startsWith("sky.sceneEdits."))','A real block placement discovers the library');
    const {key,scene}=await evaluate('(()=>{const key=Object.keys(localStorage).find(k=>k.startsWith("sky.sceneEdits."));return {key,scene:JSON.parse(localStorage.getItem(key))}})()');
    assert.ok(scene.library,'Use the active scene library automatically');
    const synthetic={...scene,version:2,nodes:fixtures.map((f,i)=>({id:i+1,kind:'asset',asset_key:f.key,position:[i+1,105,0]})),next_id:fixtures.length+1,clay_stamps:[],terrain_stamps:[],original_edits:[],animations:[]};
    await evaluate(`localStorage.setItem(${JSON.stringify(key)},${JSON.stringify(JSON.stringify(synthetic))})`);
    await send('Page.navigate',{url:url+'4,105,18,0,0'});await until(ready);
    for(let attempt=0;attempt<150;attempt++){
        const draws=await evaluate('materialDraws');
        result=fixtures.map((f,i)=>({...f,draws:draws[i+1]??[],pass:valid(f,draws[i+1]?.at(-1))??false}));
        if(result.every(row=>row.pass))break;
        await delay(200);
    }
    await mkdir('target',{recursive:true});
    await writeFile('target/test-edit-material-recovery-result.json',JSON.stringify({library:scene.library,level:scene.level,fixtures:result,errors},null,2));
    for(const row of result){console.log(row.pass?'PASS':'FAIL',row.name,row.key,JSON.stringify(row.draws));assert.ok(row.pass,'Expected actual GPU material for '+row.key)}
    assert.deepEqual(errors,[],'No runtime or shader errors');
}finally{
    try{if(contextId)await command('Target.disposeBrowserContext',{browserContextId:contextId})}
    finally{ws.close();if(disk)await disk.close()}
}

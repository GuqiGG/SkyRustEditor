// Real-editor model import regression. Uses an isolated browser context/origin; never writes a game.
// SKY_TEST_DISK_WEB=1 serves the current web build via test_local_web.mjs.
import assert from 'node:assert/strict';
import {mkdir, writeFile} from 'node:fs/promises';
import {deflateSync} from 'node:zlib';
import {setTimeout as delay} from 'node:timers/promises';
import {parseModelFiles} from '../web/model-import.mjs';
import {localWeb} from './test_local_web.mjs';

function pngFixture() {
    const crc=bytes=>{let c=0xffffffff;for(const b of bytes){c^=b;for(let i=0;i<8;i++)c=(c>>>1)^((c&1)?0xedb88320:0)}return (c^0xffffffff)>>>0};
    const chunk=(name,data)=>{const kind=Buffer.from(name),out=Buffer.alloc(data.length+12);out.writeUInt32BE(data.length);kind.copy(out,4);data.copy(out,8);out.writeUInt32BE(crc(Buffer.concat([kind,data])),data.length+8);return out};
    const ihdr=Buffer.alloc(13);ihdr.writeUInt32BE(2);ihdr.writeUInt32BE(2,4);ihdr[8]=8;ihdr[9]=6;
    const pixels=[23,57,149,255,217,111,39,255,10,80,210,255,254,63,127,255];
    return {pixels,bytes:Buffer.concat([Buffer.from([137,80,78,71,13,10,26,10]),chunk('IHDR',ihdr),chunk('IDAT',deflateSync(Buffer.from([0,...pixels.slice(0,8),0,...pixels.slice(8)]))),chunk('IEND',Buffer.alloc(0))])};
}
function fixture() {
    const png=pngFixture(),binary=new Uint8Array(192),view=new DataView(binary.buffer);
    const positions=[-1.1,-.65,0,-.1,-.65,0,-.6,.65,0,.1,-.65,0,1.1,-.65,0,.6,.65,0];
    positions.forEach((n,i)=>view.setFloat32(i*4,n,true));
    Array.from({length:6},()=>[0,0,1]).flat().forEach((n,i)=>view.setFloat32(72+i*4,n,true));
    [0,0,1,0,.5,1,0,0,1,0,.5,1].forEach((n,i)=>view.setFloat32(144+i*4,n,true));
    const accessors=[];for(const [type,bufferView,size] of [['VEC3',0,36],['VEC3',1,36],['VEC2',2,24]])for(let i=0;i<2;i++)accessors.push({bufferView,byteOffset:i*size,componentType:5126,count:3,type});
    const material=(base,metallic,roughness,emissive)=>({doubleSided:true,pbrMetallicRoughness:{baseColorFactor:base,metallicFactor:metallic,roughnessFactor:roughness,baseColorTexture:{index:0},metallicRoughnessTexture:{index:0}},emissiveFactor:emissive,emissiveTexture:{index:0}});
    const doc={asset:{version:'2.0'},buffers:[{uri:'mesh.bin',byteLength:binary.length}],bufferViews:[{buffer:0,byteOffset:0,byteLength:72},{buffer:0,byteOffset:72,byteLength:72},{buffer:0,byteOffset:144,byteLength:48}],accessors,images:[{uri:'checker.png'}],textures:[{source:0}],materials:[material([.8,.3,.2,1],.25,.65,[.1,.2,.3]),material([.2,.7,.4,1],.75,.2,[.3,.1,.05])],meshes:[{primitives:[{attributes:{POSITION:0,NORMAL:2,TEXCOORD_0:4},material:0},{attributes:{POSITION:1,NORMAL:3,TEXCOORD_0:5},material:1}]}],nodes:[{mesh:0,rotation:[0,0,Math.sin(.21),Math.cos(.21)],scale:[1.25,.75,1.5]}],scenes:[{nodes:[0]}]};
    const files=new Map([['Two PBR triangles.gltf',new TextEncoder().encode(JSON.stringify(doc))],['mesh.bin',binary],['checker.png',png.bytes]]);
    return {files,pixels:png.pixels};
}
const {files,pixels}=fixture(),parsed=await parseModelFiles(files);
assert.equal(parsed.primitives.length,2);assert.equal(parsed.materials.length,2);
const upstream=process.argv[2]??'http://127.0.0.1:8137';
const disk=process.env.SKY_TEST_DISK_WEB?await localWeb(upstream):null;
const origin=disk?.origin??upstream,cdp=process.env.SKY_TEST_CDP??'http://127.0.0.1:19227';
const version=await(await fetch(cdp+'/json/version')).json(),ws=new WebSocket(version.webSocketDebuggerUrl);
await new Promise((resolve,reject)=>{ws.onopen=resolve;ws.onerror=reject});
let lastId=0,sessionId,contextId,storageKey;const pending=new Map(),errors=[];
ws.onmessage=({data})=>{const message=JSON.parse(data),p=pending.get(message.id);if(message.method==='Runtime.exceptionThrown')errors.push(message.params.exceptionDetails.exception?.description??message.params.exceptionDetails.text);if(message.method==='Runtime.consoleAPICalled'&&['error','warning'].includes(message.params.type)){const text=message.params.args.map(a=>a.value??a.description??'').join(' ');if(/shader|compile|link|INVALID_/i.test(text))errors.push(text)}if(p){pending.delete(message.id);clearTimeout(p.timer);message.error?p.reject(Error(message.error.message)):p.resolve(message.result)}};
const command=(method,params={},sid)=>new Promise((resolve,reject)=>{const id=++lastId,timer=setTimeout(()=>{pending.delete(id);reject(Error('CDP timeout: '+method))},30000);pending.set(id,{resolve,reject,timer});ws.send(JSON.stringify({id,method,params,...(sid?{sessionId:sid}:{})}))});
const send=(method,params={})=>command(method,params,sessionId);
const evaluate=async expression=>{const r=await send('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(r.exceptionDetails.exception?.description??r.exceptionDetails.text);return r.result.value};
const until=async(expression,label=expression)=>{for(let i=0;i<200;i++){if(await evaluate(expression))return;await delay(150)}throw Error(label+': '+JSON.stringify(await evaluate('({status:document.querySelector("#edit-status")?.textContent,selected:document.querySelector("#edit-selected")?.textContent,draws:window.importDraws?.slice(-4),body:document.body.innerText.slice(-800)})')))};
const click=id=>evaluate(`document.getElementById(${JSON.stringify(id)}).click()`);
const doc=()=>evaluate(`JSON.parse(localStorage.getItem(${JSON.stringify(storageKey)}))`);
const raw=()=>evaluate(`localStorage.getItem(${JSON.stringify(storageKey)})`);
const blur=()=>evaluate('document.activeElement?.blur()');
const select=id=>evaluate(`document.querySelector('#edit-node-list [data-node="${id}"]').click()`);
const change=(id,value)=>evaluate(`(()=>{const e=document.getElementById(${JSON.stringify(id)});e.value=${JSON.stringify(String(value))};e.dispatchEvent(new Event('change',{bubbles:true}))})()`);
async function key(key,modifiers=0){const code=key.length===1?'Key'+key.toUpperCase():key,windowsVirtualKeyCode=key==='Enter'?13:key==='Escape'?27:key.toUpperCase().charCodeAt(0);for(const type of ['keyDown','keyUp'])await send('Input.dispatchKeyEvent',{type,key,code,modifiers,windowsVirtualKeyCode})}
// Observe the exact import shader draw, its vertex attributes, textures and PBR uniforms.
// These hooks only record completed native GL calls; they do not synthesize a draw.
function trace() {
    const p=WebGL2RenderingContext.prototype,names=new WeakMap(),programs=new WeakMap(),textures=new WeakMap(),buffers=new WeakMap(),vaos=new WeakMap(),contexts=new WeakMap();
    window.importDraws=[];window.importTraceErrors=[];
    const state=gl=>{if(!contexts.has(gl))contexts.set(gl,{unit:0,textures:[],bindings:{},uniforms:new WeakMap()});return contexts.get(gl)};
    const hook=(name,observe)=>{const native=p[name];p[name]=function(...args){const result=native.apply(this,args);if(this.canvas.id==='canvas'){try{observe(this,state(this),args,result)}catch(e){window.importTraceErrors.push(String(e))}}return result}};
    hook('getUniformLocation',(_,s,[program,name],loc)=>{if(loc)names.set(loc,name);if(name==='u_metalRough')programs.set(program,true)});
    hook('useProgram',(_,s,[program])=>{s.program=program;if(program&&!s.uniforms.has(program))s.uniforms.set(program,{})});
    for(const method of ['uniform1i','uniform1f','uniform2fv','uniform3fv','uniform4fv','uniformMatrix3fv','uniformMatrix4fv'])hook(method,(_,s,args)=>{if(!s.program)return;const name=names.get(args[0]);if(!name)return;const value=args[method.startsWith('uniformMatrix')?2:1];s.uniforms.get(s.program)[name]=ArrayBuffer.isView(value)?Array.from(value):value});
    hook('activeTexture',(_,s,[unit])=>{s.unit=unit-0x84c0});hook('bindTexture',(_,s,[target,texture])=>{if(target===0x0de1)s.textures[s.unit]=texture});
    hook('texImage2D',(_,s,args)=>{if(args[0]!==0x0de1||args[1]!==0)return;const value=args[8];textures.set(s.textures[s.unit],{internal:args[2],width:args[3],height:args[4],pixels:ArrayBuffer.isView(value)&&value.byteLength<=128?Array.from(value):null})});
    hook('bindVertexArray',(_,s,[vao])=>{s.vao=vao;if(vao&&!vaos.has(vao))vaos.set(vao,{})});
    hook('bindBuffer',(_,s,[target,buffer])=>{s.bindings[target]=buffer});
    hook('bufferData',(_,s,[target,value])=>{if(!ArrayBuffer.isView(value)||value.byteLength>4096)return;buffers.set(s.bindings[target],Array.from(new Uint8Array(value.buffer,value.byteOffset,value.byteLength)))});
    hook('vertexAttribPointer',(_,s,[index,size,type,normalized,stride,offset])=>{if(s.vao)vaos.get(s.vao)[index]={size,type,normalized,stride,offset,buffer:s.bindings[0x8892]}});
    const record=(_,s,args)=>{if(!programs.has(s.program))return;const uniforms=s.uniforms.get(s.program);if(uniforms.u_ghost)return;const attrs=vaos.get(s.vao)??{},normal=attrs[2],bytes=normal&&buffers.get(normal.buffer);let normal0=null;if(bytes){const view=new DataView(Uint8Array.from(bytes).buffer);normal0=Array.from({length:normal.size},(_,i)=>view.getFloat32(normal.offset+i*4,true))}const row={count:args[1],uniforms:{...uniforms},textures:s.textures.slice(0,3).map(t=>textures.get(t)??null),normalAttribute:normal?{...normal,buffer:undefined,normal0}:null};const signature=JSON.stringify(row);if(!window.importDraws.some(old=>JSON.stringify(old)===signature)){window.importDraws.push(row);if(window.importDraws.length>100)window.importDraws.shift()}};
    hook('drawElements',record);hook('drawElementsInstanced',record);
}
const near=(a,b)=>Number.isFinite(a)&&Math.abs(a-b)<1e-4;
function sameModel(actual,expected,path='model') {if(typeof expected==='number'){assert.ok(near(actual,expected),path+' roundtrips through Rust f32');return}if(Array.isArray(expected)){assert.ok(Array.isArray(actual),path);assert.equal(actual.length,expected.length,path+' length');expected.forEach((value,i)=>sameModel(actual[i],value,path+'['+i+']'));return}if(expected&&typeof expected==='object'){assert.deepEqual(Object.keys(actual).sort(),Object.keys(expected).sort(),path+' fields');for(const key of Object.keys(expected))sameModel(actual[key],expected[key],path+'.'+key);return}assert.equal(actual,expected,path)}
function materialDraw(rows,material,roughness=material.roughness,emissive=material.emissive){return rows.find(row=>row.count===3&&material.base_color.every((n,i)=>near(row.uniforms.u_base?.[i],n))&&near(row.uniforms.u_metalRough?.[0],material.metallic)&&near(row.uniforms.u_metalRough?.[1],roughness)&&emissive.every((n,i)=>near(row.uniforms.u_emissive?.[i],n)))}
function validateDraw(row){assert.ok(row,'actual import shader draw');assert.deepEqual(row.normalAttribute?.normal0,[0,0,1]);assert.equal(row.normalAttribute?.stride,32);assert.ok(row.uniforms.u_model?.length===16&&row.uniforms.u_normal?.length===9,'model and normal matrices sent to GPU');assert.ok(row.uniforms.u_normal.every(Number.isFinite),'normal transform is finite');const m=row.uniforms.u_model,n=row.uniforms.u_normal;const x=m.slice(0,3),y=m.slice(4,7),z=m.slice(8,11),cross=(a,b)=>[a[1]*b[2]-a[2]*b[1],a[2]*b[0]-a[0]*b[2],a[0]*b[1]-a[1]*b[0]],expected=[...cross(y,z),...cross(z,x),...cross(x,y)];const ratio=n.findIndex(v=>Math.abs(v)>1e-6),scale=n[ratio]/expected[ratio];assert.ok(scale>0&&expected.every((v,i)=>near(n[i],v*scale)),'inverse transpose normal direction under nonuniform node scale');assert.deepEqual(row.textures.map(t=>[t?.width,t?.height]),[[2,2],[2,2],[2,2]],'all PBR slots have actual nontrivial textures');assert.deepEqual(row.textures.map(t=>t.internal),[0x8c43,0x8058,0x8c43],'base/emissive are sRGB, metallic roughness linear');row.textures.forEach(t=>assert.deepEqual(t.pixels,pixels,'GPU texture channels and rows match the original PNG'))}
let evidence={};
try {
    ({browserContextId:contextId}=await command('Target.createBrowserContext',{disposeOnDetach:true}));
    const {targetId}=await command('Target.createTarget',{url:'about:blank',browserContextId:contextId});
    ({sessionId}=await command('Target.attachToTarget',{targetId,flatten:true}));
    await send('Page.enable');await send('Runtime.enable');await send('Page.addScriptToEvaluateOnNewDocument',{source:`(${trace})();`});
    await send('Emulation.setDeviceMetricsOverride',{width:1600,height:1000,deviceScaleFactor:1,mobile:false});
    const url=origin+'/?dev=1&ae=0&level=CandleSpace&cam=-0.35,5,10.25,3.142,-0.2';
    const ready='window.skyCam && document.querySelector("#screen-editor") && !document.querySelector("#screen-editor").hidden && !document.querySelector("#edit-toggle").disabled';
    await send('Page.navigate',{url});await until(ready,'editor boots');await click('edit-toggle');
    assert.equal(await evaluate('!!document.querySelector("#edit-model-import[data-testid=edit-model-import]")'),true,'model import button exists');
    assert.equal(await evaluate('document.querySelector("#edit-model-files").multiple'),true,'companion files picker allows multiple resources');
    assert.match(await evaluate('document.querySelector("#edit-model-files").accept'),/\.glf/);
    const selectFiles=async selected=>evaluate(`(()=>{const dt=new DataTransfer();for(const [name,bytes] of ${JSON.stringify(Array.from(selected,([name,bytes])=>[name,Array.from(bytes)]))})dt.items.add(new File([Uint8Array.from(bytes)],name));const picker=document.querySelector('#edit-model-files');picker.files=dt.files;picker.dispatchEvent(new Event('change',{bubbles:true}));})()`);
    await click('edit-model-import');
    assert.equal(await evaluate(`document.querySelector('#edit-model-dialog').matches(':modal')`),true);
    assert.equal(await evaluate('document.activeElement.id'),'edit-model-choose');
    assert.equal(await evaluate(`getComputedStyle(document.querySelector('#edit-model-dialog')).backdropFilter.includes('blur')`),true);
    await key('Escape');
    await until(`!document.querySelector('#edit-model-dialog').open && document.activeElement.id==='edit-model-import'`,'Escape closes the sheet and restores focus');
    await click('edit-model-import');
    await selectFiles(new Map([files.entries().next().value]));
    assert.equal(await evaluate('Number(document.querySelector("#edit-count").textContent)'),0,'choosing files does not import');
    await click('edit-model-confirm');
    await until(`document.querySelector('#edit-model-status').classList.contains('is-error')`,'missing companion shows inline error');
    assert.match(await evaluate(`document.querySelector('#edit-model-status').textContent`),/mesh\.bin/);
    assert.equal(await evaluate('Number(document.querySelector("#edit-count").textContent)'),0,'failed import does not add a model');
    await selectFiles(files);
    assert.match(await evaluate(`document.querySelector('#edit-model-status').textContent`),/Two PBR triangles\.gltf/);
    await click('edit-model-confirm');
    await until(`document.querySelector('#edit-model-status').textContent.startsWith('已导入')`,'confirmed import completes');
    await click('edit-model-cancel');
    await evaluate(`window.importFixture=${JSON.stringify(parsed)}`);
    const imported=await evaluate(`(async()=>{const {decodeImportedImages}=await import('./model-import.mjs');await decodeImportedImages(importFixture);return {key:'imported/'+importFixture.id,rgba:importFixture.images[0].rgba8,id:importFixture.id}})()`);
    assert.deepEqual(imported.rgba,pixels);assert.equal(imported.id,parsed.id);
    await until('Number(document.querySelector("#edit-count").textContent)===1');
    [storageKey]=await evaluate('Object.keys(localStorage).filter(k=>k.startsWith("sky.sceneEdits."))');assert.ok(storageKey);
    const initial=await doc(),node=initial.nodes[0];assert.equal(initial.version,7);assert.equal(node.asset_key,imported.key);sameModel(initial.imported_models[0],await evaluate('importFixture'));
    assert.equal(await evaluate(`document.querySelector('#edit-node-list [data-node="${node.id}"]').getAttribute('aria-pressed')`),'true','new node is selected');
    const tileSelector=`#edit-asset-grid button[data-tile="asset:${imported.key}"]`;
    async function catalogTile(label) {
        await evaluate(`(()=>{const search=document.querySelector('#edit-search');search.value=${JSON.stringify(parsed.name)};search.dispatchEvent(new Event('input',{bubbles:true}))})()`);
        await until(`!!document.querySelector(${JSON.stringify(tileSelector)})`,label);
        const tile=await evaluate(`(()=>{const tile=document.querySelector(${JSON.stringify(tileSelector)}),image=tile.querySelector('img');return {name:tile.querySelector('.edit-tile-name')?.textContent,imageSource:image?.src,imageComplete:image?.complete,imageWidth:image?.naturalWidth}})()`);
        assert.ok(tile.name.includes('Two PBR triangles'),'catalog displays the imported model name');
        assert.ok(tile.imageSource,'catalog has an imported model thumbnail');
        return tile;
    }
    evidence.initialCatalog=await catalogTile('new imported model is searchable in the asset library');
    await until('importDraws.length>=2','two material primitives render');
    let rows=await evaluate('importDraws');for(const material of parsed.materials)validateDraw(materialDraw(rows,material));evidence.initialDraws=rows;
    await select(node.id);
    const sliderIds=['edit-material-roughness','edit-material-smoothness','edit-material-strength'];
    assert.deepEqual(await evaluate(`${JSON.stringify(sliderIds)}.map(id=>document.getElementById(id).type)`),['range','range','range']);
    assert.equal(await evaluate(`document.querySelector('#edit-material-roughness').getAttribute('aria-valuetext')`),'原材质');
    const beforeDrag=await raw();
    const sliderRect=await evaluate(`(()=>{const slider=document.querySelector('#edit-material-roughness');slider.scrollIntoView({block:'center'});return slider.getBoundingClientRect().toJSON()})()`);
    const slideY=sliderRect.y+sliderRect.height/2;
    const slideX=ratio=>sliderRect.x+sliderRect.width*ratio;
    await send('Input.dispatchMouseEvent',{type:'mousePressed',x:slideX(.5),y:slideY,button:'left',buttons:1,clickCount:1});
    for(const ratio of [.25,.8]) await send('Input.dispatchMouseEvent',{type:'mouseMoved',x:slideX(ratio),y:slideY,button:'left',buttons:1});
    const dragging=await evaluate(`['roughness','smoothness'].map(field=>Number(document.querySelector('#edit-material-'+field+'-value').textContent))`);
    assert.ok(dragging[0]>.7 && near(dragging[0]+dragging[1],1),'both readouts track a native drag');
    assert.equal(await raw(),beforeDrag,'pointer movement never persists intermediate values');
    await send('Input.dispatchMouseEvent',{type:'mouseReleased',x:slideX(.8),y:slideY,button:'left',buttons:0,clickCount:1});
    assert.ok(near((await doc()).nodes[0].material_override.roughness,dragging[0]),'pointer release commits final value');
    await blur();await key('z',2);
    assert.equal(await raw(),beforeDrag,'one undo reverses the entire drag');
    await change('edit-material-smoothness',.63);await change('edit-material-emissive','#336699');await change('edit-material-strength',2);
    let scene=await doc();assert.ok(near(scene.nodes[0].material_override.roughness,.37));assert.deepEqual(scene.nodes[0].material_override.emissive.map(n=>Math.round(n*255)),[51,102,153]);
    await evaluate('window.importDraws=[]');await until('importDraws.length>=2','material override is drawn');rows=await evaluate('importDraws');for(const material of parsed.materials)assert.ok(materialDraw(rows,material,.37,[.4,.8,1.2]),'both primitive draws use the node PBR override');evidence.overrideDraws=rows;
    const beforeCopy=await doc();await blur();await key('c',2);await key('v',2);await until('Number(document.querySelector("#edit-count").textContent)===2','Ctrl+C / Ctrl+V clones imported model');
    scene=await doc();const clone=scene.nodes.find(n=>n.id!==node.id);assert.equal(scene.imported_models.length,1,'clone shares immutable geometry');assert.equal(clone.asset_key,node.asset_key);assert.deepEqual(clone.material_override,beforeCopy.nodes[0].material_override);
    const beforeReload=await raw(),timeOrigin=await evaluate('performance.timeOrigin');await send('Page.reload',{ignoreCache:true});await until(`performance.timeOrigin!==${timeOrigin} && ${ready}`,'reload restores project');await click('edit-toggle');assert.equal(await raw(),beforeReload,'reload preserves exact saved project');await until('importDraws.length>=2','restored imported model renders');
    rows=await evaluate('importDraws');for(const material of parsed.materials)validateDraw(materialDraw(rows,material,.37,[.4,.8,1.2]));
    await select(clone.id);const beforeMove=await raw(),baseline=(await doc()).nodes.find(n=>n.id===clone.id).position;
    const [x,y]=await evaluate('(()=>{const r=document.querySelector("#canvas").getBoundingClientRect();return [r.x+r.width*.5,r.y+r.height*.5]})()');
    await blur();await send('Input.dispatchMouseEvent',{type:'mouseMoved',x,y});await key('g');await send('Input.dispatchMouseEvent',{type:'mouseMoved',x:x+100,y:y+35});await delay(150);assert.equal(await raw(),beforeMove,'G preview does not persist before confirm');await key('Enter');
    await until(`JSON.parse(localStorage.getItem(${JSON.stringify(storageKey)})).nodes.find(n=>n.id===${clone.id}).position.some((v,i)=>Math.abs(v-${JSON.stringify(baseline)}[i])>.001)`,'G confirm moves imported node');
    evidence.movedPosition=(await doc()).nodes.find(n=>n.id===clone.id).position;await key('z',2);await until(`localStorage.getItem(${JSON.stringify(storageKey)})===${JSON.stringify(beforeMove)}`,'Ctrl+Z restores exact imported-node transform');
    evidence.reloadedCatalog=await catalogTile('reload restores the imported model catalog entry');
    const beforePlace=await doc();await evaluate(`document.querySelector(${JSON.stringify(tileSelector)}).click()`);
    assert.equal(await evaluate('document.querySelector("#edit-asset").value'),'asset:'+imported.key,'catalog tile selects imported geometry');
    await blur();await evaluate('skyCam.set(-0.35,5,10.25,3.142,-0.65)');await delay(200);
    const canvasRect=await evaluate('document.querySelector("#canvas").getBoundingClientRect().toJSON()');let placedAt=null;
    for(const ry of [.55,.65,.75,.45,.85,.35]) {
        for(const rx of [.5,.4,.6,.3,.7]) {
            const px=canvasRect.x+canvasRect.width*rx,py=canvasRect.y+canvasRect.height*ry;
            if(!await evaluate(`document.elementFromPoint(${px},${py})?.id==='canvas'`))continue;
            await send('Input.dispatchMouseEvent',{type:'mouseMoved',x:px,y:py});
            for(const type of ['mousePressed','mouseReleased'])await send('Input.dispatchMouseEvent',{type,x:px,y:py,button:'left',buttons:type==='mouseReleased'?0:1,clickCount:1});
            if(await evaluate('Number(document.querySelector("#edit-count").textContent)===3')){placedAt=[px,py];break}
        }
        if(placedAt)break;
    }
    assert.ok(placedAt,'catalog click places the imported model on an actual valid surface: '+await evaluate('document.querySelector("#edit-status").textContent'));evidence.catalogPlacementPointer=placedAt;
    const afterPlace=await doc(),placed=afterPlace.nodes.find(n=>!beforePlace.nodes.some(old=>old.id===n.id));assert.ok(placed);assert.equal(placed.kind,'asset');assert.equal(placed.asset_key,imported.key);assert.equal(afterPlace.imported_models.length,1,'catalog placement shares the same model');sameModel(afterPlace.imported_models,beforePlace.imported_models);evidence.catalogPlacement=placed;
    const beforeReject=await raw();const rejection=await evaluate(`(async()=>{const {import_model_json}=await import('./pkg/sky_editor.js');const model=JSON.parse(${JSON.stringify(JSON.stringify(initial.imported_models[0]))});model.id='model-'+ 'f'.repeat(64);model.name='Oversized integration fixture';const p=model.primitives[0],source=structuredClone(p);p.positions=[];p.normals=[];p.uvs=[];p.indices=[];for(let i=0;i<120000;i++){p.positions.push(source.positions[i%3]);p.normals.push(source.normals[i%3]);p.uvs.push(source.uvs[i%3]);p.indices.push(i)}model.primitives=[p];const json=JSON.stringify(model);try{import_model_json(json);return {bytes:new TextEncoder().encode(json).length,error:null}}catch(e){return {bytes:new TextEncoder().encode(json).length,error:String(e)}}})()`);
    assert.ok(rejection.bytes>2*1024*1024);assert.match(rejection.error??'',/2 MiB/,'valid oversized model explicitly hits the scene limit');assert.equal(await raw(),beforeReject,'oversized import leaves original project storage byte-identical');evidence.rejection=rejection;
    assert.deepEqual(await evaluate('importTraceErrors'),[]);assert.deepEqual(errors,[],'no runtime, shader or GL errors');
    await mkdir('target',{recursive:true});await writeFile('target/test-edit-imported-model-result.json',JSON.stringify({...evidence,model:parsed.id,node:node.id,clone:clone.id,projectVersion:initial.version,errors},null,2));
    await writeFile('target/test-edit-imported-model.png',Buffer.from((await send('Page.captureScreenshot',{format:'png',captureBeyondViewport:false})).data,'base64'));
    console.log('PASS: import button/Node parser/browser RGBA/bridge/V7 selection, multi-primitive actual PBR GPU draw and normal matrix, overrides/reload/CtrlCV/G confirm+undo, catalog search/reload/place shared model, atomic 2 MiB rejection');
} finally {
    try{if(contextId)await command('Target.disposeBrowserContext',{browserContextId:contextId})}finally{ws.close();for(const item of pending.values())clearTimeout(item.timer);if(disk)await disk.close()}
}

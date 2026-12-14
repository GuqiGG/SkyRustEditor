// Checks the effective GPU state, not just the saved lighting checkboxes.
import assert from 'node:assert/strict';
import {writeFile} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {localWeb} from './test_local_web.mjs';
const disk=process.env.SKY_TEST_DISK_WEB?await localWeb(process.argv[2]??'http://127.0.0.1:8137'):null;
const origin=disk?.origin??process.argv[2]??'http://127.0.0.1:8137';
const version=await(await fetch('http://127.0.0.1:19227/json/version')).json();
const ws=new WebSocket(version.webSocketDebuggerUrl);await new Promise((r,j)=>{ws.onopen=r;ws.onerror=j});
let id=0,sessionId,contextId;const pending=new Map(),errors=[];
ws.onmessage=({data})=>{const r=JSON.parse(data),p=pending.get(r.id);if(r.method==='Runtime.exceptionThrown')errors.push(r.params.exceptionDetails.text);if(r.method==='Runtime.consoleAPICalled'&&['error','warning'].includes(r.params.type)){const text=r.params.args.map(a=>a.value??a.description??'').join(' ');if(/shader|compile|link|INVALID_/i.test(text))errors.push(text)}if(p){pending.delete(r.id);r.error?p.reject(Error(r.error.message)):p.resolve(r.result)}};
const command=(method,params={},sessionId)=>new Promise((resolve,reject)=>{pending.set(++id,{resolve,reject});ws.send(JSON.stringify({id,method,params,sessionId}))});
const send=(m,p)=>command(m,p,sessionId);
const evaluate=async expression=>{const r=await send('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(r.exceptionDetails.exception?.description??r.exceptionDetails.text);return r.result.value};
const until=async expr=>{for(let i=0;i<200;i++){if(await evaluate(expr))return;await delay(200)}throw Error('Timed out: '+expr)};
function instrument(){
 const p=WebGL2RenderingContext.prototype,names=new WeakMap(),states=new WeakMap();let active;
 window.materialTrace=[];window.previewAllocations={buffers:0,vaos:0};
 wrapAllocationSetup();
 function wrapAllocationSetup(){for(const [method,key] of [["createBuffer","buffers"],["createVertexArray","vaos"]]){const native=p[method];p[method]=function(...args){const result=native.apply(this,args);if(this.canvas.id==="canvas")window.previewAllocations[key]++;return result}}}
 const wrap=(name,observe)=>{const native=p[name];p[name]=function(...args){const result=native.apply(this,args);if(this.canvas.id==='canvas')observe(this,args,result);return result}};
 wrap('getUniformLocation',(_,args,result)=>{if(result)names.set(result,args[1])});
 wrap('useProgram',(_,args)=>{active=args[0];if(active&&!states.has(active))states.set(active,{})});
 for(const method of ['uniform1i','uniform4i'])wrap(method,(_,args)=>{if(!active)return;const name=names.get(args[0]);if(name?.startsWith('u_editor'))states.get(active)[name]=args.slice(1)});
 const record=()=>{if(!active||window.materialTrace.length>=3000)return;const s=states.get(active);if(s&&Object.keys(s).length)window.materialTrace.push({...s})};
 for(const method of ['drawArrays','drawElements','drawArraysInstanced','drawElementsInstanced'])wrap(method,record);
}
try{
 ({browserContextId:contextId}=await command('Target.createBrowserContext',{disposeOnDetach:true}));
 const {targetId}=await command('Target.createTarget',{url:'about:blank',browserContextId:contextId});
 ({sessionId}=await command('Target.attachToTarget',{targetId,flatten:true}));
 await send('Page.enable');await send('Runtime.enable');await send('Emulation.setDeviceMetricsOverride',{width:1440,height:1000,deviceScaleFactor:1,mobile:false});
 await send('Page.addScriptToEvaluateOnNewDocument',{source:`(${instrument})()`});
 await send('Page.navigate',{url:origin+'/?dev=1&level=CandleSpace&cam=-0.35,5,10.25,3.142,-0.65'});
 await until('!document.querySelector("#screen-editor").hidden&&!document.querySelector("#edit-toggle").disabled');
 const settings='Array.from(document.querySelectorAll(".lighting-settings input")).map(i=>[i.id,i.checked])';
 const before=await evaluate(settings);
 await evaluate('document.querySelector("#edit-toggle").click()');
 await until('document.body.classList.contains("scene-editing")&&document.querySelector("#canvas").dataset.materialView==="false"');
 await until('Array.from(document.querySelectorAll("#edit-brush-grid img[data-preview=ready]")).length===4');
 await evaluate('window.materialTrace=[]');await delay(500);
 const editing=await evaluate('materialTrace');
 assert.ok(editing.some(s=>s.u_editorMaterialView?.[0]===0),'editing keeps scene lighting in the GPU shader');
 assert.ok(editing.filter(s=>s.u_editorDisabledEffects).every(s=>JSON.stringify(s.u_editorDisabledEffects)==='[0,0,0,0]'),'editing preserves shadows/AO/baked/materials');
 assert.ok(editing.some(s=>s.u_editorNoFog?.[0]===0),'editing preserves scene fog');
 assert.ok(editing.some(s=>s.u_editorDisabledEffects),'lighting state must be observed');
 assert.deepEqual(await evaluate(settings),before,'effective override must preserve user settings');
 await writeFile('target/material-view-edit.png',Buffer.from((await send('Page.captureScreenshot',{format:'png'})).data,'base64'));
 await evaluate(`(()=>{document.querySelector('#edit-brush-grid button[data-tile=ground]').click();const mode=document.querySelector('#edit-terrain-mode');mode.value='add';mode.dispatchEvent(new Event('change'));const cam=skyCam.get();cam[4]=0.65;skyCam.set(...cam);document.querySelector('#edit-ground-radius').value='1.5';document.querySelector('#edit-ground-distance').value='18'})()`);
 const [x,y]=await evaluate(`(()=>{const r=document.querySelector('#canvas').getBoundingClientRect();return [r.x+r.width*.5,r.y+r.height*.54]})()`);
 const allocations=()=>evaluate('({...previewAllocations})');
 const initial=await allocations();
 await send('Input.dispatchMouseEvent',{type:'mouseMoved',x,y});await delay(400);
 const hovering=await allocations();
 assert.ok(hovering.buffers>initial.buffers,'ground preview must be generated before checking cache');
 await delay(500);
 const stationary=await allocations();
 assert.deepEqual(stationary,hovering,'stationary ground hover must reuse GPU buffers and VAOs');
 await send('Input.dispatchMouseEvent',{type:'mouseMoved',x:x+40,y});await delay(400);
 assert.ok((await allocations()).buffers>hovering.buffers,'moving the brush must refresh the preview');
 await evaluate('document.querySelector("#edit-toggle").click();window.materialTrace=[]');
 await until('document.querySelector("#canvas").dataset.materialView==="false"');await delay(500);
 const normal=await evaluate('materialTrace');
 assert.ok(normal.some(s=>s.u_editorMaterialView?.[0]===0),'normal view restores shader lighting');
 assert.deepEqual(await evaluate(settings),before);
 await writeFile('target/material-view-normal.png',Buffer.from((await send('Page.captureScreenshot',{format:'png'})).data,'base64'));
 assert.deepEqual(errors,[],'shader changes must not cause compile/link/runtime errors');
 console.log(JSON.stringify({editingDraws:editing.length,normalDraws:normal.length,settingsPreserved:true,stationaryPreviewAllocations:{buffers:stationary.buffers-hovering.buffers,vaos:stationary.vaos-hovering.vaos},previewCreationAllocations:{buffers:hovering.buffers-initial.buffers,vaos:hovering.vaos-initial.vaos},editingSample:editing.find(s=>s.u_editorMaterialView?.[0]===0),shaderErrors:errors},null,2));
}finally{if(contextId)await command('Target.disposeBrowserContext',{browserContextId:contextId});ws.close();if(disk)await disk.close()}

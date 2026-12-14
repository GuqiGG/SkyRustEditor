// Real GPU occlusion, compared with the same scene forcing all queries visible.
import assert from 'node:assert/strict';
import {writeFile,mkdir} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {localWeb} from './test_local_web.mjs';
const disk=await localWeb(process.env.SKY_UPSTREAM??'http://127.0.0.1:8137');
const version=await(await fetch('http://127.0.0.1:19227/json/version')).json();
const ws=new WebSocket(version.webSocketDebuggerUrl);await new Promise((r,j)=>{ws.onopen=r;ws.onerror=j});
let id=0,sessionId,contextId;const pending=new Map(),errors=[];
ws.onmessage=({data})=>{const r=JSON.parse(data),p=pending.get(r.id);if(r.method==='Runtime.exceptionThrown')errors.push(r.params.exceptionDetails.exception?.description??r.params.exceptionDetails.text);if(r.method==='Runtime.consoleAPICalled'&&['error','warning'].includes(r.params.type)){const text=r.params.args.map(a=>a.value??a.description??'').join(' ');if(/shader|compile|link|INVALID_/i.test(text))errors.push(text)}if(p){pending.delete(r.id);r.error?p.reject(Error(r.error.message)):p.resolve(r.result)}};
const command=(method,params={},sessionId)=>new Promise((resolve,reject)=>{pending.set(++id,{resolve,reject});ws.send(JSON.stringify({id,method,params,sessionId}))});
const send=(m,p)=>command(m,p,sessionId);
const evaluate=async expression=>{const r=await send('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(r.exceptionDetails.exception?.description??r.exceptionDetails.text);return r.result.value};
function instrument(){
 const p=WebGL2RenderingContext.prototype;window.queryMode='real';window.occlusionTrace={queries:0,visible:0,hidden:0,polls:0,results:0,draws:0,uploads:0};window.occlusionTotals={queries:0,realHidden:0};const queryActive=new WeakSet(),occlusionQueries=new WeakSet();
 for(const method of ['beginQuery','endQuery','getQueryParameter','drawArrays','drawElements','drawArraysInstanced','drawElementsInstanced','bufferSubData']){const native=p[method];p[method]=function(...args){if(this.canvas.id!=='canvas')return native.apply(this,args);const t=window.occlusionTrace;
  if(method==='beginQuery'&&[this.ANY_SAMPLES_PASSED,this.ANY_SAMPLES_PASSED_CONSERVATIVE].includes(args[0])){queryActive.add(this);occlusionQueries.add(args[1]);t.queries++;window.occlusionTotals.queries++;}
  if(method==='endQuery')queryActive.delete(this);
  if(method.startsWith('draw')&&!queryActive.has(this))t.draws++;
  if(method==='bufferSubData')t.uploads++;
  if(method==='getQueryParameter'&&occlusionQueries.has(args[0])){
   if(args[1]===this.QUERY_RESULT_AVAILABLE){t.polls++;if(window.queryMode==='pending')return false;}
   if(args[1]===this.QUERY_RESULT){t.results++;const result=native.apply(this,args);if(result)t.visible++;else{t.hidden++;if(window.queryMode==='real')window.occlusionTotals.realHidden++;}return window.queryMode==='visible'?true:result;}
  }
  return native.apply(this,args);
 }}
}
try{
 ({browserContextId:contextId}=await command('Target.createBrowserContext',{disposeOnDetach:true}));
 const {targetId}=await command('Target.createTarget',{url:'about:blank',browserContextId:contextId});
 ({sessionId}=await command('Target.attachToTarget',{targetId,flatten:true}));
 await send('Page.enable');await send('Runtime.enable');await send('Emulation.setDeviceMetricsOverride',{width:1440,height:1000,deviceScaleFactor:1,mobile:false});
 await send('Page.addScriptToEvaluateOnNewDocument',{source:'('+instrument+')()'});
 const level=process.argv[2]??'MainStreet',out=process.argv[3]??'target/occlusion';await mkdir(out,{recursive:true});
 await send('Page.navigate',{url:disk.origin+'/?dev=1&ae=0&level='+encodeURIComponent(level)});
 let ready=false;for(let i=0;i<400;i++){if(await evaluate('document.querySelector("#screen-editor")?.hidden===false&&document.querySelector("#edit-toggle")?.disabled===false')){ready=true;break}await delay(200)}if(!ready)throw Error('Scene load timeout');
 await evaluate('skyCam.clockFix(12)');await delay(3500);
 const base=await evaluate('skyCam.get()'),report={level,views:[],errors};
 await evaluate('window.occlusionFrames=0;(function frame(){occlusionFrames++;requestAnimationFrame(frame)})()');
 const capture=async(label)=>{await evaluate('occlusionFrames=0;occlusionTrace={queries:0,visible:0,hidden:0,polls:0,results:0,draws:0,uploads:0}');await delay(1500);const trace=await evaluate('({...occlusionTrace,frames:occlusionFrames,drawsHud:document.querySelector("#stat-draws").textContent})');const clip=await evaluate('(()=>{const r=document.querySelector("#canvas").getBoundingClientRect();return {x:r.x,y:r.y,width:r.width,height:r.height,scale:1}})()');const {data}=await send('Page.captureScreenshot',{format:'png',clip});await writeFile(out+'/'+label+'.png',Buffer.from(data,'base64'));return trace};
 for(const [name,yaw] of [['front',0],['right',Math.PI/2],['reverse',Math.PI],['left',-Math.PI/2]]){
  const cam=[...base];cam[3]+=yaw;await evaluate('queryMode="visible";skyCam.set(...'+JSON.stringify(cam)+')');await delay(2000);const visible=await capture(name+'-visible');
  // A camera change invalidates the deliberately forced result before real queries converge.
  cam[3]+=0.0001;await evaluate('queryMode="real";skyCam.set(...'+JSON.stringify(cam)+')');await delay(2500);cam[3]-=0.0001;await evaluate('skyCam.set(...'+JSON.stringify(cam)+')');await delay(2500);const real=await capture(name+'-real');
  report.views.push({name,cam,visible,real});
 }
 const pendingCam=[...base];pendingCam[3]+=0.01;await evaluate('queryMode="pending";skyCam.set(...'+JSON.stringify(pendingCam)+')');await delay(500);report.pending=await capture('pending');
 assert.equal(report.pending.results,0,'unavailable query results must never be read');
 assert.ok(report.pending.polls>0,'pending query availability must be polled');
 assert.ok(report.pending.draws/Math.max(report.pending.frames,1)>report.views[0].visible.draws/Math.max(report.views[0].visible.frames,1)*0.9,'camera movement with unavailable results must remain conservative');
 report.totals=await evaluate('occlusionTotals');
 await writeFile(out+'/report.json',JSON.stringify(report,null,2));console.log(JSON.stringify(report,null,2));
 assert.ok(report.totals.queries>0,'must issue real occlusion queries');
 assert.ok(report.totals.realHidden>0,'GPU must confirm at least one occluded bound');
 assert.ok(report.views.some(v=>v.real.draws/Math.max(v.real.frames,1)<v.visible.draws/Math.max(v.visible.frames,1)-1),'confirmed occlusion must actually skip scene draws');
 assert.deepEqual(errors,[],'no shader or runtime errors');
 await writeFile(out+'/report.json',JSON.stringify(report,null,2));console.log(JSON.stringify(report,null,2));
}finally{if(contextId)await command('Target.disposeBrowserContext',{browserContextId:contextId});ws.close();await disk.close()}

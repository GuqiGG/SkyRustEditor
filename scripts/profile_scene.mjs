import {writeFile} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {localWeb} from './test_local_web.mjs';
const disk=await localWeb(process.env.SKY_UPSTREAM??'http://127.0.0.1:8137');
const version=await(await fetch('http://127.0.0.1:19227/json/version')).json();
const ws=new WebSocket(version.webSocketDebuggerUrl);await new Promise((r,j)=>{ws.onopen=r;ws.onerror=j});
let id=0,sessionId,contextId;const pending=new Map(), errors=[];
ws.onmessage=({data})=>{const r=JSON.parse(data),p=pending.get(r.id);if(r.method==='Runtime.exceptionThrown')errors.push(r.params.exceptionDetails.exception?.description??r.params.exceptionDetails.text);if(r.method==='Log.entryAdded'&&r.params.entry.level==='error')errors.push(r.params.entry.text+(r.params.entry.url?' '+r.params.entry.url:''));if(p){pending.delete(r.id);r.error?p.reject(Error(r.error.message)):p.resolve(r.result)}};
const command=(method,params={},sessionId)=>new Promise((resolve,reject)=>{pending.set(++id,{resolve,reject});ws.send(JSON.stringify({id,method,params,sessionId}))});
const send=(m,p)=>command(m,p,sessionId);
const evaluate=async expression=>{const r=await send('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(r.exceptionDetails.exception?.description??r.exceptionDetails.text);return r.result.value};
function instrument(){
 const p=WebGL2RenderingContext.prototype;window.perfCounts={};window.perfFrames=[];window.perfEnabled=false;
 for(const method of ['drawArrays','drawElements','drawArraysInstanced','drawElementsInstanced','getParameter','getError','bufferData','bufferSubData','texImage2D','texSubImage2D','texImage3D','readPixels','getBufferSubData','bindBufferRange','useProgram']){const native=p[method];p[method]=function(...args){if(window.perfEnabled&&this.canvas.id==='canvas')window.perfCounts[method]=(window.perfCounts[method]??0)+1;return native.apply(this,args)}}
 let last;function tick(t){if(window.perfEnabled&&last!==undefined)window.perfFrames.push(t-last);last=t;requestAnimationFrame(tick)}requestAnimationFrame(tick);
}
try{
 ({browserContextId:contextId}=await command('Target.createBrowserContext',{disposeOnDetach:true}));
 const {targetId}=await command('Target.createTarget',{url:'about:blank',browserContextId:contextId});
 ({sessionId}=await command('Target.attachToTarget',{targetId,flatten:true}));
 await send('Page.enable');await send('Runtime.enable');await send('Log.enable');await send('Emulation.setDeviceMetricsOverride',{width:1440,height:1000,deviceScaleFactor:1,mobile:false});
 await send('Page.addScriptToEvaluateOnNewDocument',{source:'('+instrument+')()'});
 const level=process.argv[2]??'MainStreet';
 await send('Page.navigate',{url:disk.origin+'/?dev=1&level='+encodeURIComponent(level)});
 let ready=false;for(let i=0;i<400;i++){if(await evaluate('document.querySelector("#screen-editor")?.hidden===false&&document.querySelector("#edit-toggle")?.disabled===false')){ready=true;break}await delay(200)}if(!ready)throw Error('Scene load timeout');
 await delay(3500);
 const capture=async label=>{await evaluate('perfCounts={};perfFrames=[];perfEnabled=true');await send('Profiler.enable');await send('Profiler.start');await delay(2500);const {profile}=await send('Profiler.stop');await evaluate('perfEnabled=false');const result=await evaluate('({counts:perfCounts,frames:perfFrames,stats:document.querySelector("#stat-fps").textContent,draws:document.querySelector("#stat-draws").textContent,tris:document.querySelector("#stat-tris").textContent,cam:skyCam.get(),canvas:[document.querySelector("#canvas").width,document.querySelector("#canvas").height],edits:document.body.classList.contains("scene-editing")})');const sorted=[...result.frames].sort((a,b)=>a-b);result.frameMedianMs=sorted[Math.floor(sorted.length*.5)];result.frameP95Ms=sorted[Math.floor(sorted.length*.95)];result.countsPerFrame=Object.fromEntries(Object.entries(result.counts).map(([k,v])=>[k,Math.round(v/result.frames.length*10)/10]));delete result.frames;const times=new Map();for(let i=0;i<(profile.samples??[]).length;i++)times.set(profile.samples[i],(times.get(profile.samples[i])??0)+(profile.timeDeltas?.[i]??0));result.cpuTop=profile.nodes.map(n=>({name:n.callFrame.functionName,url:n.callFrame.url,ms:(times.get(n.id)??0)/1000})).sort((a,b)=>b.ms-a.ms).slice(0,18);return {label,...result}};
 const baseline=await capture('spawn');
 await evaluate('(()=>{const c=skyCam.get();c[3]+=Math.PI;skyCam.set(...c)})()');await delay(500);
 const reverse=await capture('reverse');
 const output={level,baseline,reverse,errors};const path=process.argv[3]??'target/scene-profile.json';await writeFile(path,JSON.stringify(output,null,2));console.log(JSON.stringify(output,null,2));
}finally{if(contextId)await command('Target.disposeBrowserContext',{browserContextId:contextId});ws.close();await disk.close()}

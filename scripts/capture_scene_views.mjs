import {writeFile,mkdir} from 'node:fs/promises';
import {setTimeout as delay} from 'node:timers/promises';
import {localWeb} from './test_local_web.mjs';
const disk=await localWeb(process.env.SKY_UPSTREAM??'http://127.0.0.1:8137');
const version=await(await fetch('http://127.0.0.1:19227/json/version')).json();
const ws=new WebSocket(version.webSocketDebuggerUrl);await new Promise((r,j)=>{ws.onopen=r;ws.onerror=j});
let id=0,sessionId,contextId;const pending=new Map();
ws.onmessage=({data})=>{const r=JSON.parse(data),p=pending.get(r.id);if(p){pending.delete(r.id);r.error?p.reject(Error(r.error.message)):p.resolve(r.result)}};
const command=(method,params={},sessionId)=>new Promise((resolve,reject)=>{pending.set(++id,{resolve,reject});ws.send(JSON.stringify({id,method,params,sessionId}))});
const send=(m,p)=>command(m,p,sessionId);
const evaluate=async expression=>{const r=await send('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(r.exceptionDetails.exception?.description??r.exceptionDetails.text);return r.result.value};
try{
 ({browserContextId:contextId}=await command('Target.createBrowserContext',{disposeOnDetach:true}));
 const {targetId}=await command('Target.createTarget',{url:'about:blank',browserContextId:contextId});
 ({sessionId}=await command('Target.attachToTarget',{targetId,flatten:true}));
 await send('Page.enable');await send('Runtime.enable');await send('Emulation.setDeviceMetricsOverride',{width:1440,height:1000,deviceScaleFactor:1,mobile:false});
 const level=process.argv[2]??'MainStreet',out=process.argv[3]??'target/scene-views';await mkdir(out,{recursive:true});
 await send('Page.navigate',{url:disk.origin+'/?dev=1&ae=0&level='+encodeURIComponent(level)});
 let ready=false;for(let i=0;i<400;i++){if(await evaluate('!document.querySelector("#screen-editor").hidden&&!document.querySelector("#edit-toggle").disabled')){ready=true;break}await delay(200)}if(!ready)throw Error('Scene load timeout');
 await evaluate('skyCam.clockFix(12)');await delay(3500);
 const original=await evaluate('skyCam.get()');const views=[['front',0,null],['right',Math.PI/2,null],['reverse',Math.PI,null],['left',-Math.PI/2,null],['down',0,-1.45]];
 const manifest=[];
 for(const [name,yaw,pitch] of views){const cam=[...original];cam[3]+=yaw;if(pitch!==null)cam[4]=pitch;await evaluate('skyCam.set(...'+JSON.stringify(cam)+')');await delay(700);const clip=await evaluate('(()=>{const r=document.querySelector("#canvas").getBoundingClientRect();return {x:r.x,y:r.y,width:r.width,height:r.height,scale:1}})()');const {data}=await send('Page.captureScreenshot',{format:'png',clip});await writeFile(out+'/'+name+'.png',Buffer.from(data,'base64'));manifest.push({name,cam,clip,draws:await evaluate('document.querySelector("#stat-draws").textContent')});}
 await writeFile(out+'/views.json',JSON.stringify(manifest,null,2));console.log(JSON.stringify({out,views:manifest},null,2));
}finally{if(contextId)await command('Target.disposeBrowserContext',{browserContextId:contextId});ws.close();await disk.close()}

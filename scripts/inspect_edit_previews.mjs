import { writeFile } from 'node:fs/promises';
import { setTimeout as delay } from 'node:timers/promises';
const origin = process.argv[2] ?? 'http://127.0.0.1:8137';
const prefix = process.argv[3] ?? 'target/edit-preview';
const browser = await (await fetch('http://127.0.0.1:19227/json/version')).json();
const ws = new WebSocket(browser.webSocketDebuggerUrl);
await new Promise((resolve,reject)=>{ws.onopen=resolve;ws.onerror=reject});
let id=0; const pending=new Map();
ws.onmessage=({data})=>{const r=JSON.parse(data);const p=pending.get(r.id);if(p){pending.delete(r.id);r.error?p.reject(Error(r.error.message)):p.resolve(r.result)}};
const command=(method,params={},sessionId)=>new Promise((resolve,reject)=>{pending.set(++id,{resolve,reject});ws.send(JSON.stringify({id,method,params,sessionId}))});
const {targetId}=await command('Target.createTarget',{url:'about:blank'});
const {sessionId}=await command('Target.attachToTarget',{targetId,flatten:true});
const send=(m,p)=>command(m,p,sessionId);
const evaluate=async expression=>{const r=await send('Runtime.evaluate',{expression,returnByValue:true,awaitPromise:true});if(r.exceptionDetails)throw Error(r.exceptionDetails.exception?.description??r.exceptionDetails.text);return r.result.value};
try {
 await send('Page.enable');
 await send('Emulation.setDeviceMetricsOverride',{width:1440,height:1000,deviceScaleFactor:1,mobile:false});
 await send('Page.navigate',{url:origin+'/?dev=1&level=CandleSpace&cam=-0.35,5,10.25,3.142,-0.65'});
 for(let i=0;i<180;i++){if(await evaluate('!document.querySelector("#screen-editor").hidden && !document.querySelector("#edit-toggle").disabled'))break;if(i===179)throw Error('Editor not ready');await delay(500)}
 await evaluate('document.querySelector("#edit-toggle").click()');
 await delay(8000);
 const stats=await evaluate(`Array.from(document.querySelectorAll('#edit-brush-grid img')).map(img=>{ const r=img.getBoundingClientRect();if(!img.naturalWidth)return {id:img.id,status:img.dataset.preview,title:img.title,rect:{x:r.x,y:r.y,w:r.width,h:r.height}};const c=document.createElement('canvas');c.width=img.naturalWidth;c.height=img.naturalHeight;const ctx=c.getContext('2d');ctx.drawImage(img,0,0);const d=ctx.getImageData(0,0,c.width,c.height).data;let min=255,max=0,green=0,bright=0;const bg=[...d.slice(0,3)];let n=0,lo=[c.width,c.height],hi=[0,0];for(let i=0;i<d.length;i+=4){const l=(d[i]+d[i+1]+d[i+2])/3;min=Math.min(min,l);max=Math.max(max,l);if(d[i+1]>d[i]*1.15&&d[i+1]>d[i+2]*1.1)green++;if(l>150)bright++;if(Math.max(...bg.map((v,k)=>Math.abs(v-d[i+k])))>15){const x=i/4%c.width,y=Math.floor(i/4/c.width);n++;lo=[Math.min(lo[0],x),Math.min(lo[1],y)];hi=[Math.max(hi[0],x),Math.max(hi[1],y)]}}return {id:img.id,status:img.dataset.preview,title:img.title,min,max,green,bright,foreground:n,bounds:[lo,hi],rect:{x:r.x,y:r.y,w:r.width,h:r.height}}})`);
 console.log(JSON.stringify(stats,null,2));
 const silhouettes=await evaluate(`Array.from(document.querySelectorAll('#edit-brush-grid img')).filter(i=>i.naturalWidth).slice(0,2).map(img=>{const c=document.createElement('canvas');c.width=32;c.height=24;const ctx=c.getContext('2d');ctx.drawImage(img,0,0,32,24);const d=ctx.getImageData(0,0,32,24).data,bg=[...d.slice(0,3)];return {id:img.id,rows:Array.from({length:24},(_,y)=>Array.from({length:32},(_,x)=>{const i=4*(x+32*y);const delta=Math.max(...bg.map((v,k)=>Math.abs(v-d[i+k])));return delta<12?' ':delta<30?'.':delta<60?'+':delta<100?'*':'#'}).join(''))}})`);
 for(const s of silhouettes)console.log(s.id+'\\n'+s.rows.join('\\n'));
 await writeFile(prefix+'.json',JSON.stringify(stats,null,2));
 await writeFile(prefix+'.png',Buffer.from((await send('Page.captureScreenshot',{format:'png'})).data,'base64'));
 console.log('Saved screenshot '+prefix+'.png');
} finally {await command('Target.closeTarget',{targetId});ws.close()}

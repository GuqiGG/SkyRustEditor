import assert from 'node:assert/strict';
import { setTimeout as delay } from 'node:timers/promises';
import { localWeb } from './test_local_web.mjs';
const disk = await localWeb('http://127.0.0.1:8137');
const browser = await (await fetch('http://127.0.0.1:19227/json/version')).json();
const ws = new WebSocket(browser.webSocketDebuggerUrl);
await new Promise((ok, bad) => { ws.onopen = ok; ws.onerror = bad; });
let id = 0, sid; const pending = new Map();
ws.onmessage = ({data}) => { const p = JSON.parse(data), q = pending.get(p.id); if (!q) return; pending.delete(p.id); p.error ? q.reject(Error(p.error.message)) : q.resolve(p.result); };
const cmd = (method, params = {}, sessionId) => new Promise((resolve,reject) => { pending.set(++id,{resolve,reject}); ws.send(JSON.stringify({id,method,params,sessionId})); });
const send = (m,p) => cmd(m,p,sid);
async function ev(expression) { const p = await send('Runtime.evaluate',{expression,returnByValue:true}); if(p.exceptionDetails) throw Error(p.exceptionDetails.exception?.description ?? p.exceptionDetails.text); return p.result.value; }
async function until(expression) { for(let i=0;i<600;i++) { if(await ev(expression)) return; await delay(200); } throw Error(expression + ': ' + await ev('document.body.innerText.slice(-1200)')); }
const click = id => ev(`document.getElementById(${JSON.stringify(id)}).click()`);
const field = (id,value,event='change') => ev(`(()=>{const e=document.getElementById(${JSON.stringify(id)});e.value=${JSON.stringify(value)};e.dispatchEvent(new Event(${JSON.stringify(event)},{bubbles:true}));})()`);
const doc = () => ev('(()=>{const k=Object.keys(localStorage).find(k=>k.startsWith("sky.sceneEdits."));return k?JSON.parse(localStorage[k]):null})()');
let context;
try {
 context=(await cmd('Target.createBrowserContext')).browserContextId;
 const target=(await cmd('Target.createTarget',{url:'about:blank',browserContextId:context})).targetId;
 sid=(await cmd('Target.attachToTarget',{targetId:target,flatten:true})).sessionId;
 await send('Page.enable'); await send('Runtime.enable');
 await send('Emulation.setDeviceMetricsOverride',{width:1440,height:1000,deviceScaleFactor:1,mobile:false});
 await send('Page.navigate',{url:disk.origin+'/?dev=1&level=CandleSpace&cam=-0.35,5,10.25,3.142,-0.65'});
 await until('!document.querySelector("#screen-editor").hidden && !document.querySelector("#edit-toggle").disabled');
 await click('edit-toggle');
 await until('document.querySelector("#edit-brush-grid button[data-tile=ground]")');
 await ev('document.querySelector("#edit-brush-grid button[data-tile=ground]").click()');
 const [x,y] = await ev('(()=>{const r=document.querySelector("#canvas").getBoundingClientRect();return [r.x+r.width*.5,r.y+r.height*.5]})()');
 async function dab() { await send('Input.dispatchMouseEvent',{type:'mouseMoved',x,y}); await send('Input.dispatchMouseEvent',{type:'mousePressed',x,y,button:'left',buttons:1,clickCount:1}); await send('Input.dispatchMouseEvent',{type:'mouseReleased',x,y,button:'left',buttons:0,clickCount:1}); await delay(250); }
 await field('edit-ground-radius','2'); await field('edit-ground-height','1');
 await field('edit-terrain-mode','raise'); await dab();
 const raised=await doc(); assert.ok(raised?.terrain_stamps?.length,'terrain ray must create original stroke');
 await field('edit-terrain-mode','smooth');
 assert.equal(await ev('document.querySelector("#edit-ground-height").closest("label").hidden'),true);
 await field('edit-strength','0.7','input'); await dab();
 const smoothed=await doc(); assert.equal(smoothed.version,8); assert.ok(smoothed.terrain_stamps.at(-1).smooth>0); assert.equal(smoothed.terrain_stamps.at(-1).height,0);
 await click('edit-undo'); assert.deepEqual(await doc(),raised);
 await ev('skyCam.set(-0.35,5,10.25,3.142,0.65)');
 await field('edit-terrain-mode','add'); await field('edit-ground-distance','18','input');
 for(const shape of ['round','plateau','ridge','dune']) {
  await field('edit-ground-shape',shape); await dab();
  const d=await doc(); assert.equal(d.clay_stamps.at(-1).shape??'round',shape); assert.equal(d.clay_stamps.at(-1).radius,2); assert.equal(d.clay_stamps.at(-1).height,1);
 }
 const saved=await doc();
 await send('Page.reload'); await until('!document.querySelector("#edit-toggle").disabled');
 assert.deepEqual(await doc(),saved);
 console.log('PASS real terrain smooth stroke/undo, four shape strokes, V8 persistence and reload');
} finally { if(context) await cmd('Target.disposeBrowserContext',{browserContextId:context}); ws.close(); await disk.close(); }

import assert from 'node:assert/strict';
import {createServer} from 'node:http';
import {readFile} from 'node:fs/promises';
const moduleSource=await readFile(new URL('../web/model-import.mjs',import.meta.url));
const server=createServer((req,res)=>{res.setHeader('Content-Type',req.url==='/model-import.mjs'?'text/javascript':'text/html');res.end(req.url==='/model-import.mjs'?moduleSource:'<!doctype html><title>Model import byte decode test</title>');});
await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
const origin=`http://127.0.0.1:${server.address().port}`;
const version=await(await fetch(process.env.SKY_CDP??'http://127.0.0.1:19227/json/version')).json();
const ws=new WebSocket(version.webSocketDebuggerUrl);await new Promise((resolve,reject)=>{ws.onopen=resolve;ws.onerror=reject;});
let id=0,sessionId,targetId;const pending=new Map();ws.onmessage=({data})=>{const r=JSON.parse(data),p=pending.get(r.id);if(p){pending.delete(r.id);r.error?p.reject(Error(r.error.message)):p.resolve(r.result);}};
const command=(method,params={},session)=>new Promise((resolve,reject)=>{const next=++id;pending.set(next,{resolve,reject});ws.send(JSON.stringify({id:next,method,params,sessionId:session}));});
try {
  ({targetId}=await command('Target.createTarget',{url:origin}));({sessionId}=await command('Target.attachToTarget',{targetId,flatten:true}));
  await command('Runtime.enable',{},sessionId);
  const result=await command('Runtime.evaluate',{expression:`(async()=>{
    const {decodeImportedImages}=await import('${origin}/model-import.mjs');
    const canvas=new OffscreenCanvas(2,2),ctx=canvas.getContext('2d');
    const expected=new Uint8ClampedArray([23,57,149,255,217,111,39,255,10,80,210,255,254,63,127,255]);
    ctx.putImageData(new ImageData(expected,2,2),0,0);
    const blob=await canvas.convertToBlob({type:'image/png'}),bytes=Array.from(new Uint8Array(await blob.arrayBuffer()));
    const model={id:'unchanged',images:[{name:'test.png',mime_type:'image/png',bytes}]};
    await decodeImportedImages(model);
    return {width:model.images[0].width,height:model.images[0].height,rgba:model.images[0].rgba8,expected:Array.from(expected),originalUnchanged:JSON.stringify(model.images[0].bytes)===JSON.stringify(bytes),id:model.id};
  })()`,awaitPromise:true,returnByValue:true},sessionId);
  if(result.exceptionDetails)throw Error(result.exceptionDetails.exception?.description??result.exceptionDetails.text);
  const value=result.result.value;assert.equal(value.width,2);assert.equal(value.height,2);assert.deepEqual(value.rgba,value.expected);assert.equal(value.originalUnchanged,true);assert.equal(value.id,'unchanged');
  console.log('PASS browser PNG decode: exact RGBA8 channels and row orientation, preserved original bytes and ID');
} finally {
  if(targetId)await command('Target.closeTarget',{targetId});
  ws.close();server.closeAllConnections();await new Promise(resolve=>server.close(resolve));
}

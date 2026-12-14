// Real Steam-map CDP checks: authored portal travel, persistence and read-only regions.
import assert from 'node:assert/strict';
import {setTimeout as delay} from 'node:timers/promises';
import {mkdir,writeFile} from 'node:fs/promises';
import {localWeb} from './test_local_web.mjs';
const disk=await localWeb(process.argv[2]??'http://127.0.0.1:8137');
const {webSocketDebuggerUrl}=await(await fetch((process.env.SKY_TEST_CDP??'http://127.0.0.1:19227')+'/json/version')).json();
const ws=new WebSocket(webSocketDebuggerUrl);let id=0,sid,context,key;
const pending=new Map(), errors=[];
ws.onmessage=({data})=>{const v=JSON.parse(data);if(v.method==='Runtime.exceptionThrown')errors.push(v.params.exceptionDetails);if(v.method==='Runtime.consoleAPICalled'&&v.params.type==='error')errors.push(v.params.args);const p=pending.get(v.id);if(p){pending.delete(v.id);v.error?p.reject(Error(v.error.message)):p.resolve(v.result)}};
await new Promise((ok,fail)=>{ws.onopen=ok;ws.onerror=fail});
const command=(method,params={},sessionId)=>new Promise((resolve,reject)=>{const n=++id;pending.set(n,{resolve,reject});ws.send(JSON.stringify({id:n,method,params,sessionId}))});
const send=(m,p)=>command(m,p,sid);
async function ev(expression){const r=await send('Runtime.evaluate',{expression,returnByValue:true});if(r.exceptionDetails)throw Error(r.exceptionDetails.exception?.description??r.exceptionDetails.text);return r.result.value}
async function until(expression,label=expression){for(let i=0;i<650;i++){if(await ev(expression))return;await delay(200)}assert.fail(label+'\nErrors: '+JSON.stringify(errors)+'\n'+await ev('document.body.innerText.slice(-3000)'))}
const el=id=>`document.getElementById(${JSON.stringify(id)})`;
const click=id=>ev(`${el(id)}.click()`);
const ready=`${el('edit-toggle')}&&!${el('edit-toggle')}.disabled&&!${el('screen-editor')}.hidden`;
const scene=()=>ev(`JSON.parse(localStorage.getItem(${JSON.stringify(key)}))`);
const snapshot=()=>ev(`localStorage.getItem(${JSON.stringify(key)})`);
async function change(id,value){await ev(`${el(id)}.value=${JSON.stringify(value)};${el(id)}.dispatchEvent(new Event('change',{bubbles:true}))`)}
async function mouse(x,y){for(const type of ['mousePressed','mouseReleased'])await send('Input.dispatchMouseEvent',{type,x,y,button:'left',buttons:type==='mousePressed'?1:0,clickCount:1})}
async function reload(){await send('Page.reload');await until(ready);await click('edit-toggle');await until(`${el('edit-portal-panel')}`)}
try{
 ({browserContextId:context}=await command('Target.createBrowserContext',{disposeOnDetach:true}));
 const {targetId}=await command('Target.createTarget',{url:'about:blank',browserContextId:context});
 ({sessionId:sid}=await command('Target.attachToTarget',{targetId,flatten:true}));
 await send('Page.enable');await send('Runtime.enable');
 await send('Emulation.setDeviceMetricsOverride',{width:1440,height:1000,deviceScaleFactor:1,mobile:false});
 await send('Page.navigate',{url:disk.origin+'/?dev=1&level=CandleSpace&cam=-0.35,5,10.25,3.142,-0.65'});
 await until(ready);
 for (const [width,height] of [[1440,1000],[850,600],[390,500]]) {
  await send('Emulation.setDeviceMetricsOverride',{width,height,deviceScaleFactor:1,mobile:false});
  await ev(`${el('region-overlay-tools')}.querySelector('summary').click()`);
  const layout = await ev(`(() => {
   const tools = ${el('region-overlay-tools')};
   const r = tools.getBoundingClientRect();
   const badge = ${el('render-badge')}.getBoundingClientRect();
   const header = document.querySelector('.topbar').getBoundingClientRect();
   const sidebar = ${el('panel-layers')}.getBoundingClientRect();
   const style = getComputedStyle(tools);
   return {inside: r.left >= 0 && r.right <= innerWidth && r.bottom <= innerHeight,
     separated: r.top > badge.bottom && r.top > header.bottom && r.left >= sidebar.right,
     blur: style.backdropFilter, border: style.borderTopWidth};
  })()`);
  assert.ok(layout.inside && layout.separated, JSON.stringify({width,height,layout}));
  assert.match(layout.blur,/blur\(22px\)/);
  assert.equal(layout.border,'0px');
  await click('edit-toggle');
  assert.equal(await ev(`${el('region-overlay-tools')}.parentElement.id`),'edit-region-tools');
  assert.equal(await ev(`${el('region-overlay-tools')}.open`),true);
  assert.match(await ev(`getComputedStyle(${el('edit-properties')}).backdropFilter`),/blur\(22px\)/);
  assert.equal(await ev(`(() => {
   const summary = ${el('region-overlay-tools')}.querySelector('summary');
   const r = summary.getBoundingClientRect();
   return r.width > 0 && r.height > 0 && summary.contains(document.elementFromPoint(r.x + r.width/2, r.y + r.height/2));
  })()`),true,'Region entry should remain clickable inside the inspector');
  await click('edit-toggle');
  assert.equal(await ev(`${el('region-overlay-tools')}.parentElement.id`),'viewport-top-tools');
  await ev(`${el('region-overlay-tools')}.open=false`);
 }
 await send('Emulation.setDeviceMetricsOverride',{width:1440,height:1000,deviceScaleFactor:1,mobile:false});
 for (const hidden of [true,false]) {
  for (const type of ['keyDown','keyUp']) await send('Input.dispatchKeyEvent',{type,key:'F1',code:'F1',windowsVirtualKeyCode:112});
  assert.equal(await ev(`getComputedStyle(${el('viewport-top-tools')}).display==='none'`),hidden);
 }
 await click('edit-toggle');await click('edit-place-portal');
 const rect=await ev(`(()=>{const r=${el('canvas')}.getBoundingClientRect();return {x:r.x,y:r.y,w:r.width,h:r.height}})()`);
 for(let row=3;row<10&&!key;row++)for(let col=5;col<13&&!key;col++){
  const x=rect.x+rect.w*col/17,y=rect.y+rect.h*row/13;
  if(!await ev(`document.elementFromPoint(${x},${y})?.id==='canvas'`))continue;
  await mouse(x,y);
  [key]=await ev('Object.keys(localStorage).filter(k=>k.startsWith("sky.sceneEdits."))');
 }
 assert.ok(key, 'Portal placement failed: ' + JSON.stringify(await ev(`({status: ${el('edit-status')}.textContent, asset: ${el('edit-asset')}.value, editing: document.body.classList.contains('scene-editing'), keys: Object.keys(localStorage)})`)) + JSON.stringify(errors));
 let data=await scene();assert.equal(data.nodes[0].kind,'portal');
 const portal=data.nodes[0];
 await ev(`(() => {
  const gl = ${el('canvas')}.getContext('webgl2');
  const original = gl.drawArraysInstanced;
  let lastProgram, location;
  gl.drawArraysInstanced = function (...args) {
   if (!window.portalSurfaceDrawn) {
    const program = this.getParameter(this.CURRENT_PROGRAM);
    if (lastProgram !== program) {
     lastProgram = program;
     location = program && this.getUniformLocation(program, 'u_portalMaterial');
    }
    if (location && this.getUniform(program, location) === 2 &&
        this.isEnabled(this.BLEND) && !this.getParameter(this.DEPTH_WRITEMASK)) window.portalSurfaceDrawn = true;
   }
   return original.apply(this, args);
  };
 })()`);
 await until('window.portalSurfaceDrawn === true', 'Placed portal must draw its default translucent surface');
 data.nodes=[portal,{id:2,kind:'checkpoint',position:[4,3,-4]}];data.next_id=3;
 await ev(`localStorage.setItem(${JSON.stringify(key)},${JSON.stringify(JSON.stringify(data))})`);
 await reload();await ev(`${el('edit-node-list')}.querySelector('[data-node="${portal.id}"]').click()`);
 await until(`!${el('edit-portal-panel')}.hidden&&!${el('edit-portal-map')}.disabled`);
 const options=await ev(`[...${el('edit-portal-map')}.options].map(o=>({value:o.value,text:o.textContent}))`);
 assert.ok(options.length>50,'Real indexed maps must be selectable');
 const dawn=options.find(o=>/\/data\/levels\/dawn$/i.test(o.value));assert.ok(dawn);
 const current = options.find(option => option.value.toLowerCase() === data.level.toLowerCase())?.value;
 assert.ok(current, 'Current map must use the exact indexed directory spelling');
 await change('edit-portal-map',dawn.value);
 assert.equal((await scene()).nodes[0].destination_dir,dawn.value);
 const valid=await snapshot();
 await change('edit-destination','Not_A_Real_Map');
 assert.equal(await snapshot(),valid,'Invalid destination must not mutate the project');
 await change('edit-portal-map',current);
 await until(`[...${el('edit-portal-checkpoint')}.options].some(o=>o.value==='2')`);
 await change('edit-portal-checkpoint','2');
 assert.equal((await scene()).nodes[0].destination_node_id,2);
 await reload();await ev(`${el('edit-node-list')}.querySelector('[data-node="${portal.id}"]').click()`);
 assert.equal(await ev(`${el('edit-portal-checkpoint')}.value`),'2');
 await click('edit-portal-travel');
 await until('window.skyCam&&Math.abs(skyCam.get()[0]-4)<0.1&&Math.abs(skyCam.get()[1]-10.5)<0.1&&Math.abs(skyCam.get()[2]+18)<0.1','Same-map portal must use selected checkpoint');
 assert.equal(await ev('document.body.classList.contains("scene-editing")'),true);
 await change('edit-portal-map',dawn.value);await change('edit-portal-checkpoint','');
 await click('edit-portal-travel');
 await until('window.skyCam?.level()==="Dawn"','Cross-map portal must load the actual destination map');
 await until(ready);assert.equal(await ev('document.body.classList.contains("scene-editing")'),true);
 // Region selection remains read-only, and must clear editable selection.
 for(const id of ['region-portals','region-triggers','region-collision'])await ev(`${el(id)}.checked=true;${el(id)}.dispatchEvent(new Event('input',{bubbles:true}))`);
 await until(`${el('region-list')}.querySelectorAll('[data-region]').length>0`);
 await ev(`${el('region-list')}.querySelector('[data-region]').click()`);
 await until(`${el('region-detail')}.textContent.includes('原版只读')`);
 assert.equal(await ev(`${el('edit-delete')}.disabled`),true,'Read-only original region must not inherit deletable component selection');
 const before=await ev('JSON.stringify(Object.fromEntries(Object.keys(localStorage).filter(k=>k.startsWith("sky.sceneEdits.")).map(k=>[k,localStorage.getItem(k)])))');
 await send('Input.dispatchKeyEvent',{type:'keyDown',key:'Delete',code:'Delete',windowsVirtualKeyCode:46});
 await send('Input.dispatchKeyEvent',{type:'keyUp',key:'Delete',code:'Delete',windowsVirtualKeyCode:46});
 assert.equal(await ev('JSON.stringify(Object.fromEntries(Object.keys(localStorage).filter(k=>k.startsWith("sky.sceneEdits.")).map(k=>[k,localStorage.getItem(k)])))'),before);
 await until(`${el('region-list')}.querySelector('[aria-pressed="true"]')`, 'List selection must be rendered');
 const focusedKey = await ev(`${el('region-list')}.querySelector('[aria-pressed="true"]').dataset.region`);
  await ev(`${el('region-overlay-tools')}.open=true`);
  await click('region-focus');
  const selector = JSON.stringify(`.region-badge[data-region="${focusedKey}"] circle`);
  await until(`(() => {const c=${el('region-overlay')}.querySelector(${selector}); const b=c?.getBoundingClientRect(); const r=${el('canvas')}.getBoundingClientRect(); return b&&Math.abs(b.x+b.width/2-r.left-r.width/2)<3&&Math.abs(b.y+b.height/2-r.top-r.height/2)<3;})()`, 'Camera must finish focusing the selected region');
  await ev(`window.regionPool=${el('region-badges')}.firstElementChild`);
  await ev(`${el('region-overlay-tools')}.open=false`);
  await click('edit-toggle');
  assert.equal(await ev('document.body.classList.contains("scene-editing")'),false);
  await until(`${el('region-overlay')}.querySelector(${selector})`, 'Markers must remain visible in ordinary view');
  assert.equal(await ev(`window.regionPool===${el('region-badges')}.firstElementChild`),true,'Rendering should reuse SVG nodes');
  const badge = await ev(`(() => {
   const c=${el('region-overlay')}.querySelector(${selector});
   if(!c) return null;
   const b=c.getBoundingClientRect(), x=b.x+b.width/2, y=b.y+b.height/2;
   return document.elementFromPoint(x,y)?.id==='canvas' ? {x,y,key:c.parentElement.dataset.region} : null;
  })()`);
  await ev(`${el('region-list')}.querySelector('[data-region]:not([data-region="${focusedKey}"])').click(); ${el('region-search')}.value="${focusedKey.split(':')[0]}"; ${el('region-search')}.dispatchEvent(new Event('input'))`);
  await until(`${el('region-list')}.querySelector('[data-region="${focusedKey}"]')?.getAttribute('aria-pressed')==='false'`);
 assert.ok(badge,'Focused native region badge must be unobstructed');
 await mouse(badge.x,badge.y);
 await until(`${el('region-list')}.querySelector('[data-region="${badge.key}"]')?.getAttribute('aria-pressed')==='true'`,'Clicking native badge must select the corresponding original record');
 const detail=await ev(`${el('region-detail')}.textContent`);
 await mkdir('target',{recursive:true});await writeFile('target/test-edit-portals-result.json',JSON.stringify({maps:options.length,target:dawn.value,sameMapCheckpoint:[4,3,-4],sameMapCamera:[4,10.5,-18],crossMapLoaded:await ev('skyCam.level()'),regionBadge:badge,regionDetail:detail},null,2));
 console.log('PASS: real portal placement, map list, invalid destination guard, checkpoint persistence, same/cross-map preview, original region overlay and read-only selection');
}finally{if(context)await command('Target.disposeBrowserContext',{browserContextId:context});ws.close();await disk.close()}

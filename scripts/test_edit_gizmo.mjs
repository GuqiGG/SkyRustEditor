// Real-pointer gizmo regression; run after building WASM, with desktop assets + Chrome CDP.
import assert from 'node:assert/strict';
import {setTimeout as delay} from 'node:timers/promises';
import {localWeb} from './test_local_web.mjs';
const upstream = process.argv[2] ?? 'http://127.0.0.1:8137';
const disk = await localWeb(upstream);
const cdp = process.env.SKY_TEST_CDP ?? 'http://127.0.0.1:19227';
const browser = await (await fetch(cdp + '/json/version')).json();
const ws = new WebSocket(browser.webSocketDebuggerUrl);
await new Promise((resolve, reject) => { ws.onopen = resolve; ws.onerror = reject; });
let id = 0, sessionId, browserContextId;
const pending = new Map();
ws.onmessage = ({data}) => { const r=JSON.parse(data), p=pending.get(r.id); if(p){pending.delete(r.id);r.error?p.reject(Error(r.error.message)):p.resolve(r.result);} };
const command = (method, params={}, sid) => new Promise((resolve,reject) => {pending.set(++id,{resolve,reject});ws.send(JSON.stringify({id,method,params,sessionId:sid}));});
const send = (method, params={}) => command(method,params,sessionId);
async function evaluate(expression) {
    const r=await send('Runtime.evaluate',{expression,returnByValue:true});
    if(r.exceptionDetails) throw Error(r.exceptionDetails.exception?.description??r.exceptionDetails.text);
    return r.result.value;
}
async function until(expression) {for(let i=0;i<150;i++){if(await evaluate(expression))return;await delay(200);}throw Error(expression+': '+await evaluate('document.body.innerText.slice(0,1500)'));}
const click = id => evaluate('document.getElementById('+JSON.stringify(id)+').click()');
async function key(code,key=code.slice(-1).toLowerCase()) {
    await evaluate('document.getElementById("canvas").focus()');
    await send('Input.dispatchKeyEvent',{type:'keyDown',code,key});
    await send('Input.dispatchKeyEvent',{type:'keyUp',code,key});
}
const mouse = (type,[x,y],modifiers=0) => send('Input.dispatchMouseEvent',{type,x,y,button:'left',buttons:type==='mouseReleased'?0:1,clickCount:1,modifiers});
async function points(mode,axis) {
    return evaluate(`(()=>{
        const e=document.getElementById(${JSON.stringify(mode==='rotate'?'gizmo-ring-'+axis:'gizmo-'+axis)}),r=document.getElementById('edit-gizmo').getBoundingClientRect();
        if(${JSON.stringify(mode)}==='rotate') {const n=e.getTotalLength(),at=t=>{const p=e.getPointAtLength(n*(t%1));return [p.x+r.x,p.y+r.y]};const t=[.12,.24,.36,.48,.6,.72,.84].find(t=>document.elementFromPoint(...at(t))===e)??.12;return [t,t+.05,t+.1].map(at);}
        const a=[Number(e.getAttribute('x1')),Number(e.getAttribute('y1'))],b=[Number(e.getAttribute('x2')),Number(e.getAttribute('y2'))];
        return [.75,1.1,1.5].map(t=>[r.x+a[0]+(b[0]-a[0])*t,r.y+a[1]+(b[1]-a[1])*t]);
    })()`);
}
try {
    ({browserContextId}=await command('Target.createBrowserContext',{disposeOnDetach:true}));
    const {targetId}=await command('Target.createTarget',{url:'about:blank',browserContextId});
    ({sessionId}=await command('Target.attachToTarget',{targetId,flatten:true}));
    await send('Page.enable'); await send('Emulation.setDeviceMetricsOverride',{width:1440,height:1000,deviceScaleFactor:1,mobile:false});
    await send('Page.bringToFront');
    await send('Page.navigate',{url:disk.origin+'/?dev=1&level=CandleSpace&cam=-0.35,5,10.25,3.142,-0.65'});
    await until('document.querySelector("#edit-toggle") && !document.querySelector("#edit-toggle").disabled');
    await click('edit-toggle');
    await until('document.querySelector("#edit-asset-grid [data-tile=block]")');
    await evaluate('document.querySelector("#edit-asset-grid [data-tile=block]").click()');
    const placement=await evaluate('(()=>{const r=document.getElementById("canvas").getBoundingClientRect();return [r.x+r.width*.5,r.y+r.height*.5]})()');
    await mouse('mousePressed',placement); await mouse('mouseReleased',placement);
    await until('document.querySelector("#edit-node-list button")');
    await evaluate('document.querySelector("#edit-node-list button").click()');
    const storageKey=await evaluate('Object.keys(localStorage).find(k=>k.startsWith("sky.sceneEdits."))');
    assert.ok(storageKey,'placed node persists');
    const snapshot=()=>evaluate('localStorage.getItem('+JSON.stringify(storageKey)+')');
    const node=async()=>({rotation:[0,0,0],scale:[1,1,1],...JSON.parse(await snapshot()).nodes[0]});
    const baseline=await snapshot();
    for(const [mode,code,property] of [['move','KeyG','position'],['rotate','KeyR','rotation'],['scale','KeyS','scale']]) {
        await click('edit-mode-'+mode);
        await until('document.getElementById("edit-gizmo").dataset.mode==='+JSON.stringify(mode));
        assert.equal(await evaluate('document.getElementById("edit-mode-'+mode+'").getAttribute("aria-pressed")'),'true');
        if(mode==='scale') assert.equal(await evaluate('document.getElementById("gizmo-x").getAttribute("marker-end")'),'url(#edit-gizmo-square)');
        const axis=mode==='rotate'?await evaluate('["x","y","z"].find(a=>document.getElementById("gizmo-ring-"+a).getAttribute("visibility")==="visible")'):'x';
        assert.ok(axis,'there is a usable axis');
        const [start,mid,end]=await points(mode,axis);
        const before=await node();
        await mouse('mousePressed',start); await mouse('mouseMoved',mid); await mouse('mouseMoved',end);
        assert.equal(await snapshot(),baseline,'drag previews must not persist partial transforms');
        await mouse('mouseReleased',end);
        await until('localStorage.getItem('+JSON.stringify(storageKey)+')!=='+JSON.stringify(baseline));
        assert.notDeepEqual((await node())[property],before[property],mode+' changes only on commit');
        await click('edit-undo');
        assert.equal(await snapshot(),baseline,'one undo restores an entire '+mode+' drag');
        await click('edit-mode-'+mode);
        await until('document.getElementById("edit-gizmo").dataset.mode==='+JSON.stringify(mode));
        const cancelled=await points(mode,axis);
        await mouse('mousePressed',cancelled[0]); await mouse('mouseMoved',cancelled[2]);
        await key('Escape','Escape'); await mouse('mouseReleased',cancelled[2]);
        assert.equal(await snapshot(),baseline,'Esc cancels '+mode+' without saving');
        const snapped=await points(mode,axis);
        await mouse('mousePressed',snapped[0]); await mouse('mouseMoved',snapped[2],8); await mouse('mouseReleased',snapped[2],8);
        const snappedNode=await node(), index=['x','y','z'].indexOf(axis);
        const value=mode==='move'?snappedNode.position[index]-before.position[index]:mode==='rotate'?snappedNode.rotation[index]/(Math.PI/12):snappedNode.scale[index]/before.scale[index];
        const units=mode==='move'?value*4:mode==='scale'?value*10:value;
        assert.ok(Math.abs(units-Math.round(units))<0.0001,mode+' Shift snapping uses its mode-specific increment');
        await click('edit-undo');
        assert.equal(await snapshot(),baseline,'snapped '+mode+' is a single undo step');
        for(const event of ['pointercancel','blur']) {
            const aborted=await points(mode,axis);
            await mouse('mousePressed',aborted[0]); await mouse('mouseMoved',aborted[2]);
            await evaluate('window.dispatchEvent(new Event('+JSON.stringify(event)+'))');
            await mouse('mouseReleased',aborted[2]);
            assert.equal(await snapshot(),baseline,event+' cancels '+mode+' without saving');
        }
    }
    console.log('PASS: visible mode controls, move arrows, rotation rings, scale squares, pointer preview/commit, one-step undo, Shift snapping, Esc/pointercancel/blur cancellation');
} finally {
    if(browserContextId) await command('Target.disposeBrowserContext',{browserContextId});
    ws.close(); await disk.close();
}

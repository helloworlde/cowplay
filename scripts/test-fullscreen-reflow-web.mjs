// Synthetic frames and receiver state in real Chrome; no phone or vehicle.
import assert from 'node:assert/strict';
import {start} from './lib/ui-browser.mjs';
import {startFixture} from './lib/ui-fixture.mjs';
const service=await startFixture(),b=await start(),shots=[];
try {
 await b.call('Page.addScriptToEvaluateOnNewDocument',{source:`const pixels=new OffscreenCanvas(1208,720),ctx=pixels.getContext('2d');ctx.fillStyle='#182d33';ctx.fillRect(0,0,1208,720);ctx.fillStyle='#fff';ctx.font='28px sans-serif';ctx.fillText('合成画面 · 本地全屏恢复验证',300,360);window.windowReports=[];window.lastReceiverState=null;const originalFetch=window.fetch;window.fetch=async(...args)=>{const response=await originalFetch(...args);if(String(args[0]).includes('/api/state'))window.lastReceiverState=await response.clone().json();return response};const send=WebSocket.prototype.send;WebSocket.prototype.send=function(data){if(typeof data==='string'){const m=JSON.parse(data);if(m.type==='window')windowReports.push(m.window)}return send.call(this,data)};window.VideoDecoder=class{state='unconfigured';decodeQueueSize=0;constructor(i){this.i=i}configure(c){this.state='configured';this.pixels=new OffscreenCanvas(c.codedWidth,c.codedHeight);this.pixels.getContext('2d').drawImage(pixels,0,0,c.codedWidth,c.codedHeight)}decode(c){if(this.state==='configured')this.i.output(new VideoFrame(this.pixels,{timestamp:c.timestamp}))}close(){this.state='closed'}static async isConfigSupported(c){return {supported:true,config:c}}};Object.defineProperty(document,'fullscreenEnabled',{value:false});`});
 await service.fixture({mode:'session'});await b.viewport(1184,706);await b.goto(service.origin+'/car');
 await b.wait(()=>b.evaluate("document.body.dataset.view==='session'"),'painted session');
 await b.evaluate("document.querySelector('#r-full').click()");
 await b.wait(()=>b.evaluate("windowReports.at(-1)?.rw===1184"),'fullscreen report');
 assert.equal(await b.evaluate("document.querySelector('#region').clientWidth"),1184);
 await service.fixture({mode:'connecting',sessionReset:true,handoff:true});
 await b.wait(()=>b.evaluate("lastReceiverState?.hub.phone===false&&lastReceiverState?.handoff===true"),'frontend consumes planned handoff');
 await b.evaluate('new Promise(r=>setTimeout(r,6500))');
 assert.equal(await b.evaluate("document.body.classList.contains('full')&&document.body.dataset.view==='session'"),true,'planned handoff must preserve fullscreen beyond the old 6 second exit');
 await service.fixture({mode:'session',handoff:false,paused:false,resumeVideo:true,specPatch:{width:1184,height:706}});
 await b.wait(()=>b.evaluate("document.querySelector('#freeze').hidden&&document.querySelector('#stall').hidden&&document.querySelector('#cover').hidden&&document.body.classList.contains('full')&&document.querySelector('#screen').width===1184"),'resumed fullscreen drawing');
 assert.equal(await b.evaluate("(()=>{const r=document.querySelector('#screen').getBoundingClientRect();return r.width===1184&&r.height===706})()"),true,'renegotiated picture fills the fullscreen region');
 shots.push(await b.shot('fullscreen-reflow-restored-1184'));
 await b.evaluate("document.querySelector('#handle').click()");
 await b.wait(()=>b.evaluate("windowReports.at(-1)?.rw===1116"),'restored control rail report');
 await b.viewport(900,500);await b.wait(()=>b.evaluate("windowReports.at(-1)?.rw===836&&windowReports.at(-1)?.rh===500"),'resized report');
 const r=await b.evaluate("(()=>{const c=document.querySelector('#screen'),r=c.getBoundingClientRect();return {ratio:r.width/r.height,native:c.width/c.height}})()");
 assert.ok(Math.abs(r.ratio-r.native)<0.005,'canvas keeps its aspect while waiting for a fresh phone declaration');
 await service.fixture({mode:'connecting',stopped:true,handoff:true,sessionReset:true});
 await b.wait(()=>b.evaluate("document.body.dataset.view==='connect'&&!document.body.classList.contains('full')"),'manual stop still exits during handoff');
 assert.deepEqual(b.errors,[]);console.log(JSON.stringify({checks:['full viewport reported','planned reconnect keeps fullscreen','drawing resumes fullscreen','rail and viewport changes reported','existing video preserves aspect'],shots,errors:b.errors},null,2));
}finally{await b.close();await service.close();}

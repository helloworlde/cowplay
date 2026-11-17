// Readable QR instructions, phone cards, footer and access-code keypad at narrow sizes.
import assert from 'node:assert/strict';
import {start} from './lib/ui-browser.mjs';
import {startFixture} from './lib/ui-fixture.mjs';
const service=await startFixture(),b=await start(),checks=[],shots=[];
const load=async(w,h,name)=>{await b.viewport(w,h);await b.goto(service.origin+'/car?layout='+name);await b.wait(()=>b.evaluate("document.body.dataset.scene!=='loading'&&document.querySelector('#c-title')?.textContent.length>0"),'connect content');};
try{
 for(const width of [390,320]){
  await service.fixture({mode:'onboard',auth:true,phase:'closed',open:false,code:null,stopped:false});await load(width,844,'onboard-'+width);
  await b.wait(()=>b.evaluate("document.querySelectorAll('.qr-code svg').length===2"),'both QR codes');
  const qr=await b.evaluate("[...document.querySelectorAll('.qr-card')].map(e=>{const c=e.getBoundingClientRect(),t=e.querySelector('.qr-text').getBoundingClientRect(),q=e.querySelector('.qr-code').getBoundingClientRect();return {left:c.left,right:c.right,top:c.top,bottom:c.bottom,textWidth:t.width,textLeft:t.left,qrRight:q.right}})");
  assert.ok(qr[1].top>=qr[0].bottom,'both instructions have their own row');
  for(const q of qr){assert.ok(q.textWidth>=80&&q.textLeft>=q.qrRight,'QR instructions stay readable beside the code');assert.ok(q.left>=0&&q.right<=width,'QR card fits the screen');}
  assert.ok(await b.evaluate("(()=>{const c=document.querySelector('.c-foot').getBoundingClientRect();return [...document.querySelector('.c-foot').children].every(e=>{const r=e.getBoundingClientRect();return r.top>=c.top&&r.bottom<=c.bottom&&r.left>=0&&r.right<=innerWidth})&&c.bottom<=innerHeight})()"),'footer instructions are completely visible');
  shots.push(await b.shot('onboard-'+width));
  await service.fixture({mode:'connecting',stopped:true,phase:'closed',open:false});await load(width,844,'phones-'+width);
  await b.wait(()=>b.evaluate("document.body.dataset.scene==='stopped'&&document.querySelectorAll('.choice').length===4"),'phone list');
  assert.ok(await b.evaluate("[...document.querySelectorAll('.choice')].every(e=>{const c=e.getBoundingClientRect();return [...e.querySelectorAll('.name,.sub')].every(t=>{const r=t.getBoundingClientRect();return r.top>=c.top&&r.bottom<=c.bottom})})"),'phone names and status fit their cards');
  shots.push(await b.shot('phones-'+width));checks.push(width+'px: readable QR instructions, phone choices and complete footer');
 }
 await service.fixture({mode:'connecting',auth:false,phase:'closed',code:null,open:false,stopped:false});await load(640,320,'token');
 await b.wait(()=>b.evaluate("!document.querySelector('#token-layer').hidden"),'access-code keypad');
 assert.ok(await b.evaluate("document.querySelector('.token-head').getBoundingClientRect().top>=0"),'access-code heading is visible');
 await b.call('Input.dispatchMouseEvent',{type:'mouseWheel',x:320,y:240,deltaY:400,deltaX:0});
 await b.wait(()=>b.evaluate("(()=>{const e=[...document.querySelectorAll('#keys button')].find(e=>e.textContent==='0'),r=e.getBoundingClientRect();return r.top>=0&&r.bottom<=innerHeight})()"),'bottom keypad row can be scrolled into view');
 const point=await b.evaluate("(()=>{const e=[...document.querySelectorAll('#keys button')].find(e=>e.textContent==='0'),r=e.getBoundingClientRect();return {x:r.left+r.width/2,y:r.top+r.height/2}})()");
 await b.call('Input.dispatchMouseEvent',{type:'mousePressed',...point,button:'left',clickCount:1});await b.call('Input.dispatchMouseEvent',{type:'mouseReleased',...point,button:'left',clickCount:1});
 assert.equal(await b.evaluate("document.querySelectorAll('#digits .on').length"),1,'the scrolled zero key accepts input');
 shots.push(await b.shot('token-bottom-640x320'));checks.push('short screen: heading stays visible, keypad scrolls, zero key accepts input');
 assert.deepEqual(b.errors,[]);console.log(JSON.stringify({checks,shots,errors:b.errors},null,2));
}finally{await b.close();await service.close();}

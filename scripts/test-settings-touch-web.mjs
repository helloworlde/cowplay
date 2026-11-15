// Synthetic receiver, real Chrome touch activation; never connects to a vehicle.
import assert from 'node:assert/strict';
import {start} from './lib/ui-browser.mjs';
import {startFixture} from './lib/ui-fixture.mjs';
const service=await startFixture(),b=await start(),shots=[];
try {
 await service.fixture({mode:'connecting',stopped:true});
 await b.viewport(1184,706);await b.goto(service.origin+'/car#settings/pic');
 await b.wait(()=>b.evaluate("!!document.querySelector('#settings-tab-audio')"),'settings');
 await b.call('Emulation.setTouchEmulationEnabled',{enabled:true});
 for(const [tab,title] of [['audio','声音与通话'],['display','显示'],['pic','画面']]) {
  const point=await b.evaluate(`(()=>{const e=document.querySelector('#settings-tab-${tab}');e.scrollIntoView({block:'nearest'});const r=e.getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2}})()`);
  await b.call('Input.dispatchTouchEvent',{type:'touchStart',touchPoints:[point]});
  await b.call('Input.dispatchTouchEvent',{type:'touchEnd',touchPoints:[]});
  await b.wait(()=>b.evaluate(`document.querySelector('#s-pane h1')?.textContent===${JSON.stringify(title)}`),'pane changes');
  assert.equal(await b.evaluate("document.querySelector('#s-tabs [aria-current=page]').id"),`settings-tab-${tab}`,'touch selection must update with the pane, without waiting for the next poll');
 }
 shots.push(await b.shot('settings-touch-selected-1184'));
 await b.viewport(390,844);await b.evaluate("location.hash='settings/audio'");
 await b.wait(()=>b.evaluate("document.querySelector('#settings-tab-audio').getAttribute('aria-current')==='page'"),'narrow navigation');
 shots.push(await b.shot('settings-touch-selected-390'));
 assert.deepEqual(b.errors,[]);console.log(JSON.stringify({checks:['touch selection matches the pane immediately','narrow navigation stays selected'],shots,errors:b.errors},null,2));
}finally{await b.close();await service.close();}

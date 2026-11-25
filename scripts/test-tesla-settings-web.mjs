// Rendered native CarPlay settings; every vehicle, browser and reading is synthetic.
import assert from 'node:assert/strict';
import {start} from './lib/ui-browser.mjs';
import {startFixture} from './lib/ui-fixture.mjs';
const calls=[],shots=[];
const reading=value=>({value,received_ms:Date.now(),sample_received_ms:Date.now(),sampled_ms:Date.now(),sampled_time_trusted:true});
const state={configured:false,enabled:false,connected:false,phase:'unconfigured',pairing:'idle',pairing_deadline_ms:null,vin:null,vin_masked:null,key_ready:false,public_key_fingerprint:null,read_only:true,vehicle:{connected:false,phase:'unconfigured',values:{soc_pct:null,range_km:null,tires_kpa:[null,null,null,null]},telemetry:{soc_pct:null,range_km:null,tires_kpa:[null,null,null,null]}},climate:{authorized:false,key_ready:false,public_key_fingerprint:null,phase:'idle',state:null,received_ms:null,fresh:false,last_command_status:'idle'},ultra:{enabled:true,channels:[true,false],session:7,climate_control:{context:3,available:false,allowed:false}}};
function monitorReadings(){
 const climate={sampled_ms:Date.now(),hvac_on:false,inside_temp_celsius:24.5,outside_temp_celsius:-3.5,driver_temp_celsius:21,passenger_temp_celsius:22,min_temp_celsius:15,max_temp_celsius:28};
 const data={speed_kph:97.4,power_kw:-23,odometer_km:12345.6,gear:'D',climate};
 Object.assign(state.vehicle.values,data);for(const [key,value] of Object.entries(data))state.vehicle.telemetry[key]=reading(value);
}
let origin='',rejectAccess=false,holdStatus=false,heldStatus=null,pairCompletesImmediately=false;
const service=await startFixture({tesla:async(method,args,headers)=>{
 calls.push({method,args});
 assert.equal(headers.authorization,undefined,'Tesla settings reuse the browser cookie without another credential');
 if(rejectAccess)return {status:401,body:{error:'这台设备还没有被授权'}};
 if(headers.origin!==origin)return {status:403,body:{error:'合成来源拒绝'}};
 if(method==='tesla_status'&&holdStatus){holdStatus=false;const body={...structuredClone(state),test_late_status:true};return new Promise(resolve=>heldStatus=()=>resolve({body}));}
 if(method==='tesla_configure'){state.configured=state.key_ready=true;state.enabled=args.enabled;state.vin=args.vin??state.vin;state.vin_masked=state.vin.slice(0,3)+'••••••••••'+state.vin.slice(13);state.public_key_fingerprint='SYNTHETIC-PUBLIC-FINGERPRINT';state.phase=args.enabled?'not_authorized':'disabled';}
 if(method==='tesla_pair'){state.phase=pairCompletesImmediately?'reading':'pairing';state.pairing=pairCompletesImmediately?'succeeded':'pairing';state.pairing_deadline_ms=pairCompletesImmediately?null:Date.now()+90000;}
 if(method==='tesla_cancel'){state.phase='pairing_cancelled';state.pairing='cancelled';}
 if(method==='tesla_connect'){
  state.connected=state.vehicle.connected=true;state.phase=state.vehicle.phase='reading';
  state.vehicle.values={soc_pct:68,range_km:320,tires_kpa:[250,251,252,253]};state.vehicle.telemetry={soc_pct:reading(68),range_km:reading(320),tires_kpa:[250,251,252,253].map(reading)};
  monitorReadings();
 }
 if(method==='tesla_disconnect'){state.connected=state.vehicle.connected=false;state.phase='disconnected';}
 if(method==='tesla_climate_query'){Object.assign(state.climate,{key_ready:true,authorized:true,phase:'idle',fresh:true,received_ms:Date.now(),state:{sampled_ms:Date.now(),hvac_on:false,inside_temp_celsius:24,outside_temp_celsius:28,driver_temp_celsius:21,passenger_temp_celsius:22,min_temp_celsius:15,max_temp_celsius:28}});state.ultra.climate_control.available=true;}
 if(method==='tesla_climate_command'){state.climate.last_command_status='confirmed';}
 return {body:structuredClone(state)};
}});origin=service.origin;
const b=await start();
const click=async selector=>{await b.wait(()=>b.evaluate(`!!document.querySelector(${JSON.stringify(selector)})&&!document.querySelector(${JSON.stringify(selector)}).disabled`),'enabled '+selector);await b.evaluate(`document.querySelector(${JSON.stringify(selector)}).click()`);};
const input=async(selector,value)=>b.evaluate(`(()=>{const e=document.querySelector(${JSON.stringify(selector)});e.value=${JSON.stringify(value)};e.dispatchEvent(new Event('input',{bubbles:true}));e.focus()})()`);
const confirm=async()=>{await b.wait(()=>b.evaluate("!!document.querySelector('.action-confirmation[open]')"),'confirmation');await click('.confirmation-accept');await b.wait(()=>b.evaluate("!document.querySelector('.action-confirmation')"),'confirmed');};
const shot=async name=>{await b.evaluate("document.fonts.ready.then(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))))");await b.evaluate(`(()=>{let badge=document.getElementById('synthetic-review-label');if(!badge){badge=document.createElement('div');badge.id='synthetic-review-label';badge.textContent='合成演示数据 · 浏览器模拟 · 非实车';badge.style.cssText='position:fixed;top:7px;right:12px;padding:4px 9px;border-radius:6px;background:#000d;color:#ffd60a;font:11px sans-serif;z-index:99999;pointer-events:none';document.body.append(badge)}})()`);shots.push(await b.shot(name));};
try{
 const version=await b.call('Browser.getVersion');if(process.env.COWPLAY_TESLA_BROWSER==='1')assert.equal(version.product,'Chrome/136.0.7103.92');
 await b.call('Page.addScriptToEvaluateOnNewDocument',{source:`window.lateTeslaStatus=false;const original=window.fetch;window.fetch=async(...args)=>{const response=await original(...args);if(typeof args[0]==='string'&&args[0].startsWith('/api/tesla/'))void response.clone().json().then(data=>{if(data.test_late_status)lateTeslaStatus=true;if(data.test_late_unlock)lateTeslaUnlock=true});return response};`});
 await b.viewport(1254,784,1.53);await service.fixture({auth:true,mode:'connecting',stopped:true});await b.goto(origin+'/car#settings/pic');
 await b.wait(()=>b.evaluate("!!document.querySelector('#settings-tab-tesla')"),'native settings');
 await click('#settings-tab-audio');await b.wait(()=>b.evaluate("!!document.querySelector('.s-pane .row')"),'reference settings typography');
 const referenceType=await b.evaluate("(()=>{const row=getComputedStyle(document.querySelector('.s-pane .row')),foot=getComputedStyle(document.querySelector('.s-pane .foot')),button=getComputedStyle(document.querySelector('.s-back'));return {family:row.fontFamily,body:row.fontSize,weight:row.fontWeight,foot:foot.fontSize,button:button.fontSize}})()");
 await click('#settings-tab-tesla');
 assert.equal(await b.evaluate("!!document.querySelector('#tesla-unlock')"),false,'an admitted screen must not be asked for another management credential');
 await b.wait(()=>b.evaluate("!!document.querySelector('#tesla-add')"),'authorized screen opens Tesla directly');assert.equal(await b.evaluate('location.pathname'),'/car');
 const before=calls.filter(x=>x.method==='tesla_configure').length;await click('#tesla-add');await b.wait(()=>b.evaluate("document.querySelector('#tesla-settings').dataset.panel==='pair'&&!document.querySelector('#tesla-vin').disabled"),'pairing in native right pane');
 assert.equal(calls.filter(x=>x.method==='tesla_configure').length,before);
 const teslaType=await b.evaluate("(()=>{const label=getComputedStyle(document.querySelector('#tesla-vin').parentElement),input=getComputedStyle(document.querySelector('#tesla-vin')),foot=getComputedStyle(document.querySelector('#tesla-config-form .lead')),button=getComputedStyle(document.querySelector('#tesla-save'));return {family:label.fontFamily,body:label.fontSize,weight:label.fontWeight,foot:foot.fontSize,button:button.fontSize,inputFamily:input.fontFamily,inputSize:input.fontSize}})()");
 assert.deepEqual({...teslaType,inputFamily:undefined,inputSize:undefined},{...referenceType,inputFamily:undefined,inputSize:undefined},'Tesla text must match existing settings typography');assert.equal(teslaType.inputFamily,referenceType.family);assert.equal(teslaType.inputSize,referenceType.body);
 assert.equal(await b.evaluate("document.querySelector('#tesla-enabled').checked"),true);
 await input('#tesla-vin','synth000000000001');await click('#tesla-save');await confirm();await b.wait(()=>b.evaluate("!document.querySelector('#tesla-pair').disabled"),'saved VIN enables pairing');
 assert.deepEqual(calls.find(x=>x.method==='tesla_configure').args,{vin:'SYNTH000000000001',enabled:true});
 assert.equal(await b.evaluate("document.querySelector('#tesla-vin').value"),'SYNTH000000000001','saved VIN must remain filled after save');
 await click('#tesla-pair');await confirm();await b.wait(()=>b.evaluate("document.querySelector('#tesla-phase').textContent.includes('等待车内')"),'vehicle confirmation pending');await shot('01-tesla-pairing-1254x784');
 await click('#tesla-cancel');await confirm();await b.wait(()=>b.evaluate("document.querySelector('#tesla-phase').textContent.includes('已取消')"),'cancelled pairing remains visible');
 assert.equal(await b.evaluate("document.querySelector('#tesla-settings').dataset.panel"),'pair','cancellation must not finish the pairing page');
 await click('#tesla-pair');await confirm();
 const connectsBeforePairing=calls.filter(x=>x.method==='tesla_connect').length;
 state.pairing='succeeded';state.pairing_deadline_ms=null;state.connected=state.vehicle.connected=true;state.phase=state.vehicle.phase='reading';
 state.vehicle.values={soc_pct:68,range_km:320,tires_kpa:[250,251,252,253]};state.vehicle.telemetry={soc_pct:reading(68),range_km:reading(320),tires_kpa:[250,251,252,253].map(reading)};
 monitorReadings();
 await click('#tesla-refresh');
 await b.wait(()=>b.evaluate("document.querySelector('#tesla-settings').dataset.panel==='vehicle'"),'successful pairing automatically opens vehicle management without a transient success phase');
 await b.wait(()=>b.evaluate("document.querySelector('#tesla-reading-0').textContent.includes('68')"),'automatic vehicle readings rendered');
 for(const [id,value] of [[6,'12345.6'],[7,'97.4'],[8,'-23.0'],[9,'D'],[10,'24.5'],[11,'-3.5'],[12,'21.0'],[13,'22.0']])assert.ok((await b.evaluate(`document.querySelector('#tesla-reading-${id}').textContent`)).includes(value),'native core reading '+id);
 assert.equal(await b.evaluate("document.querySelector('#tesla-climate-on').disabled&&document.querySelector('#tesla-ultra-allow').disabled"),true,'Monitor temperatures never unlock control');
 for(const key of ['speed_kph','gear','power_kw'])state.vehicle.telemetry[key].sampled_ms=Date.now()-11000;
 state.vehicle.telemetry.climate.sampled_ms=null;await click('#tesla-refresh');
 await b.wait(()=>b.evaluate("document.querySelector('#tesla-reading-7').textContent.includes('过期')&&document.querySelector('#tesla-reading-10').textContent.includes('采样时间未知')"),'stale speed and unknown temperature sample retain values and times');
 assert.match(await b.evaluate("document.querySelector('#tesla-reading-7').textContent"),/97.4.*过期.*最后更新/);assert.match(await b.evaluate("document.querySelector('#tesla-reading-6').textContent"),/12345.6/,'drive fields expire independently');
 state.vehicle.values.speed_kph=0;state.vehicle.telemetry.speed_kph=reading(0);await click('#tesla-refresh');await b.wait(()=>b.evaluate("document.querySelector('#tesla-reading-7').firstChild.textContent==='0.0 km/h'"),'real zero speed is displayed');
 monitorReadings();await click('#tesla-refresh');
 assert.equal(calls.filter(x=>x.method==='tesla_connect').length,connectsBeforePairing,'pair completion must not send another Connect');
 await click('#tesla-panel-pair');await b.wait(()=>b.evaluate("document.querySelector('#tesla-pair-done').textContent==='完成，查看车辆'"),'durable pairing result keeps the completion action');
 await click('#tesla-refresh');await b.evaluate('new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))');
 assert.equal(await b.evaluate("document.querySelector('#tesla-settings').dataset.panel"),'pair','returning to pairing must remain usable');
 assert.equal(await b.evaluate("document.querySelectorAll('.tesla-chip')[1].textContent"),'已配对');
 assert.equal(await b.evaluate("document.querySelectorAll('.tesla-chip')[2].textContent"),'已连接','completed pairing must not hide the live connection step');
 state.phase='not_authorized';await click('#tesla-refresh');await b.wait(()=>b.evaluate("document.querySelectorAll('.tesla-chip')[1].textContent==='下一步'"),'current authorization failure outranks an earlier successful pairing');
 assert.equal(await b.evaluate("document.querySelector('#tesla-pair-done').textContent"),'返回车辆管理');
 state.phase='reading';await click('#tesla-refresh');
 await click('#tesla-pair');await confirm();await input('#tesla-vin','SYNTH000000000002');
 state.pairing='succeeded';state.phase='reading';state.pairing_deadline_ms=null;await click('#tesla-refresh');await b.wait(()=>b.evaluate("document.querySelector('#tesla-phase').textContent.includes('正在读取车辆数据')"),'pair completed while editing another vehicle');
 assert.equal(await b.evaluate("document.querySelector('#tesla-settings').dataset.panel"),'pair');
 assert.equal(await b.evaluate("document.querySelector('#tesla-vin').value"),'SYNTH000000000002','automatic completion must preserve a different unsaved VIN');
 await input('#tesla-vin','SYNTH000000000001');
 pairCompletesImmediately=true;await click('#tesla-pair');await confirm();await b.wait(()=>b.evaluate("document.querySelector('#tesla-settings').dataset.panel==='vehicle'"),'immediately completed Pair response also finishes the pairing page');pairCompletesImmediately=false;
 assert.equal(calls.filter(x=>x.method==='tesla_connect').length,connectsBeforePairing);
 await click('#tesla-panel-pair');
 await click('#tesla-pair-done');await b.wait(()=>b.evaluate("document.querySelector('#tesla-settings').dataset.panel==='vehicle'"),'completion opens vehicle management');await shot('02-tesla-management-1254x784');
 holdStatus=true;await click('#tesla-refresh');await b.wait(()=>!!heldStatus,'old connected status held');await click('#tesla-disconnect');await confirm();await b.wait(()=>b.evaluate("document.querySelector('.tesla-connection').textContent==='未连接'"),'disconnect updates outer vehicle summary');heldStatus();await b.wait(()=>b.evaluate('lateTeslaStatus'),'held old status delivered');await b.evaluate('new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))');assert.equal(await b.evaluate("document.querySelector('.tesla-connection').textContent"),'未连接','old status cannot roll back the outer connection badge');assert.match(await b.evaluate("document.querySelector('#tesla-phase').textContent"),/断开/);
 await click('#tesla-connect');await confirm();await b.wait(()=>b.evaluate("document.querySelector('.tesla-connection').textContent==='已连接'"),'reconnected');
 const beforeRoute=calls.filter(x=>x.method==='tesla_disconnect').length;await click('#tesla-disconnect');await b.wait(()=>b.evaluate("!!document.querySelector('.action-confirmation[open]')"),'confirmation before changing native settings');await b.evaluate("location.hash='settings/audio';document.querySelector('.confirmation-accept').click()");await b.wait(()=>b.evaluate("!document.querySelector('.action-confirmation')"),'route clears confirmation');assert.equal(calls.filter(x=>x.method==='tesla_disconnect').length,beforeRoute,'confirm accepted after changing route must issue zero writes');await click('#settings-tab-tesla');await b.wait(()=>b.evaluate("!!document.querySelector('#tesla-panel-controls')"),'return after cancelled confirmation');
 state.climate.key_ready=true;await click('#tesla-panel-controls');await click('#tesla-refresh');await b.wait(()=>b.evaluate("!document.querySelector('#tesla-climate-query').disabled"),'native climate controls');await click('#tesla-climate-query');await b.wait(()=>b.evaluate("document.querySelector('#tesla-climate-values').textContent.includes('21.0')"),'climate reading');await shot('03-tesla-controls-1254x784');
 await input('#tesla-climate-driver','22.5');await click('#tesla-refresh');await b.evaluate('new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))');assert.equal(await b.evaluate("document.querySelector('#tesla-climate-driver').value"),'22.5','poll preserves the target-temperature draft');
 await click('#tesla-climate-temperature');await confirm();
 await b.wait(()=>calls.some(call=>call.method==='tesla_climate_command'),'manual target temperatures sent');
 assert.deepEqual(calls.filter(call=>call.method==='tesla_climate_command').at(-1).args,{action:'temperature',driver_celsius:22.5,passenger_celsius:22,expected_vin:state.vin});
 assert.equal(await b.evaluate('document.documentElement.scrollWidth<=innerWidth'),true);
 await click('#settings-tab-audio');await b.wait(()=>b.evaluate("document.querySelector('.s-pane h1').textContent==='声音与通话'&&!document.querySelector('#tesla-management')"),'microphone setting beside Tesla');await shot('04-microphone-settings-reference-1254x784');
 const reads=calls.filter(x=>x.method==='tesla_status').length;await new Promise(r=>setTimeout(r,2300));assert.equal(calls.filter(x=>x.method==='tesla_status').length,reads,'leaving Tesla stops its polling');
 await click('#settings-tab-tesla');await b.wait(()=>b.evaluate("!!document.querySelector('#tesla-panel-vehicle')&&!document.querySelector('#tesla-unlock')"),'return reuses the admitted screen without another password');
 await b.viewport(390,844);await click('#tesla-panel-vehicle');assert.equal(await b.evaluate('document.documentElement.scrollWidth<=innerWidth'),true);await shot('05-tesla-settings-mobile-390');
 await b.wait(()=>b.evaluate("!document.querySelector('#tesla-climate-on').disabled"),'authorized vehicle available before status failure');
 rejectAccess=true;await click('#tesla-refresh');await b.wait(()=>b.evaluate("document.querySelector('#tesla-feedback')?.textContent.includes('还没有被授权')"),'revoked access is rejected without a new token form');assert.equal(await b.evaluate("!!document.querySelector('#tesla-unlock')"),false);
 assert.equal(await b.evaluate("[...document.querySelectorAll('#tesla-management button')].every(button=>button.disabled)"),true,'stale vehicle state cannot authorize a new command');
 assert.equal(await b.evaluate("document.querySelector('.tesla-connection').textContent"),'状态未知');
 rejectAccess=false;await click('#tesla-refresh');
 await b.wait(()=>b.evaluate("!document.querySelector('#tesla-climate-on').disabled && !document.querySelector('#tesla-feedback').textContent.includes('还没有被授权')"),'fresh status restores available actions');
 await service.fixture({clientId:'synthetic-new-screen'});await b.wait(()=>b.evaluate("!!document.querySelector('#tesla-panel-vehicle')&&!document.querySelector('#tesla-unlock')"),'new admitted browser uses its existing authorization');
 await b.call('Page.reload');await b.wait(()=>b.evaluate("!!document.querySelector('#tesla-panel-vehicle')&&!document.querySelector('#tesla-unlock')&&document.querySelector('#token-layer').getClientRects().length===0"),'reload keeps the screen authorized without a second password');assert.equal(await b.evaluate('localStorage.length+sessionStorage.length'),0);
 await click('#tesla-panel-pair');await b.wait(()=>b.evaluate("document.querySelector('#tesla-vin').value==='SYNTH000000000001'"),'reload refills the saved full VIN');
 await input('#tesla-vin','SYNTH000000000002');await click('#tesla-refresh');await b.evaluate('new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))');assert.equal(await b.evaluate("document.querySelector('#tesla-vin').value"),'SYNTH000000000002','polling preserves a different vehicle draft');
 await click('#tesla-save');await confirm();await b.wait(()=>b.evaluate("document.querySelector('#tesla-vin').value==='SYNTH000000000002'&&!document.querySelector('#tesla-save').disabled"),'replacement VIN saved and refilled');assert.match(await b.evaluate("document.querySelector('#tesla-saved-vin').textContent"),/0002$/);
 await b.call('Page.reload');await b.wait(()=>b.evaluate("document.querySelector('#tesla-vin')?.value==='SYNTH000000000002'"),'reload refills the replacement VIN');
 const typeSizes=[];
 for(const [width,height] of [[800,480],[1920,1080],[390,844]]){
  await b.viewport(width,height);await click('#settings-tab-audio');await b.wait(()=>b.evaluate("!!document.querySelector('.s-pane .row')"),'reference typography '+width);await b.evaluate('new Promise(r=>requestAnimationFrame(()=>requestAnimationFrame(r)))');
  const reference=await b.evaluate("(()=>{const row=getComputedStyle(document.querySelector('.s-pane .row')),foot=getComputedStyle(document.querySelector('.s-pane .foot')),caption=getComputedStyle(document.querySelector('.management-entry small'));return {family:row.fontFamily,body:row.fontSize,foot:foot.fontSize,action:row.fontSize,summary:row.fontSize,code:caption.fontSize}})()");
  await click('#settings-tab-tesla');await click('#tesla-panel-pair');
  const actual=await b.evaluate("(()=>{const input=getComputedStyle(document.querySelector('#tesla-vin')),foot=getComputedStyle(document.querySelector('#tesla-config-form .lead')),action=getComputedStyle(document.querySelector('#tesla-pair')),summary=getComputedStyle(document.querySelector('.tesla-details>summary')),code=getComputedStyle(document.querySelector('.tesla-row>code'));return {family:input.fontFamily,body:input.fontSize,foot:foot.fontSize,action:action.fontSize,summary:summary.fontSize,code:code.fontSize}})()");
  assert.deepEqual(actual,reference,'Tesla and existing settings share typography at '+width+'x'+height);assert.equal(await b.evaluate('document.documentElement.scrollWidth<=innerWidth'),true);typeSizes.push({width,height,...actual});await shot('06-tesla-vin-typography-'+width+'x'+height);
 }
 assert.ok(parseFloat(typeSizes[1].body)>parseFloat(typeSizes[0].body),'typography follows the existing responsive scale');
 assert.equal(await b.evaluate('location.pathname'),'/car');assert.deepEqual(b.errors,[]);assert.deepEqual(b.warnings,[]);
 console.log(JSON.stringify({pass:true,checks:['native Tesla setting beside picture/microphone','existing screen authorization, no additional password and no external navigation','VIN save and pairing in the same settings pane','vehicle readings and climate controls','poll cleanup, late status isolation, revoked access, admitted owner change, reload, cancelled cross-route confirmation and draft preservation','desktop and mobile layout'],version,typeSizes,shots,errors:b.errors,warnings:b.warnings},null,2));
}catch(error){console.log(JSON.stringify({error:String(error),dom:await b.evaluate("document.body.innerText.slice(0,2200)"),errors:b.errors,shot:await b.shot('tesla-native-settings-failure')}));throw error;}
finally{await b.close();await service.close();}

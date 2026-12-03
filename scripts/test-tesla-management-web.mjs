// Isolated Chrome and official LuCI runtime; all VINs, credentials and readings are synthetic.
import assert from 'node:assert/strict';
import fs from 'node:fs';
import http from 'node:http';
import path from 'node:path';
import {start} from './lib/ui-browser.mjs';

const root=path.resolve(import.meta.dirname,'..'),runtime=process.env.LUCI_RUNTIME_DIR;
const skipped=runtime?[]:[{surface:'luci',reason:'LUCI_RUNTIME_DIR 未设置，跳过官方 LuCI DOM 验证；/manage 仍执行。'}];
const resources=path.join(root,'luci-app-cowplay/htdocs/luci-static/resources');
const calls=[],checks=[],shots=[];
// The LuCI view and the shared web module each embed the phase wording; they must never drift apart.
const phaseTable=file=>{const m=/phases(?::[^=]+)? = (\{[\s\S]*?\});/.exec(fs.readFileSync(file,'utf8'));assert.ok(m,'phase table in '+file);return Function('return '+m[1])();};
assert.deepEqual(phaseTable(path.join(resources,'view/cowplay/tesla.js')),phaseTable(path.join(root,'web/src/shared/tesla-management.ts')),'LuCI and web Tesla phase wording are identical');
const rpcSchema=JSON.parse(fs.readFileSync(path.join(root,'luci-app-cowplay/root/usr/libexec/rpcd/cowplay'),'utf8').split('\n').find(line=>line.startsWith('{"status"')));
assert.equal(rpcSchema.tesla_ultra_control,undefined,'no separate CarPlay control RPC');
checks.push('LuCI and web Tesla phase dictionaries are identical');let stage='';let holdHostStatus=false,heldHost=[];let fail='',failMessage='合成请求失败',holdStatus=false,held=[],holdCommand=false,heldCommands=[],readonly=false;
const reading=value=>({value,received_ms:Date.now(),sample_received_ms:Date.now(),sampled_ms:Date.now(),sampled_time_trusted:true});
const state={configured:true,enabled:true,connected:true,phase:'reading',pairing:'idle',pairing_deadline_ms:null,vin:'SYNTH000000000001',vin_masked:'SYNTH••••••••0001',key_ready:true,public_key_fingerprint:'SYNTHETIC-PUBLIC-FINGERPRINT',read_only:true,climate_authorized:false,vehicle:{enabled:true,connected:true,phase:'reading',values:{soc_pct:68,range_km:320,tires_kpa:[250,251,252,253]},telemetry:{soc_pct:reading(68),range_km:reading(320),tires_kpa:[250,251,252,253].map(reading)}},climate:{authorized:false,key_ready:true,public_key_fingerprint:'SYNTHETIC-DRIVER-PUBLIC-FINGERPRINT',phase:'idle',state:null,received_ms:null,fresh:false,last_command_status:'idle'}};
state.ultra={enabled:true,channels:[true,false],session:7,climate_control:{context:3,available:false,allowed:false}};
function monitorReadings(){const data={odometer_km:12345.6,speed_kph:97.4,power_kw:-23,gear:'D',climate:{sampled_ms:Date.now(),hvac_on:false,inside_temp_celsius:24.5,outside_temp_celsius:-3.5,driver_temp_celsius:21,passenger_temp_celsius:22}};Object.assign(state.vehicle.values,data);for(const [key,value] of Object.entries(data))state.vehicle.telemetry[key]=reading(value);}
const host={version:'synthetic',build:'synthetic',policy:{max_res:'1080p',max_fps:60,auto_downgrade:false},network:{origin:'https://synthetic.invalid',cert_days:20},hub:{ultra:{enabled:true,channels:[true,false]}}};
const copy=value=>JSON.parse(JSON.stringify(value));
function vehicleStatus(){const snapshot=copy(state);snapshot.ultra.climate_control.allowed=snapshot.connected&&snapshot.climate.key_ready&&snapshot.ultra.channels.some(Boolean);return snapshot;}
function climateReading(){state.phase='reading';state.ultra.climate_control.available=true;Object.assign(state.climate,{authorized:true,phase:'idle',fresh:true,received_ms:Date.now(),state:{sampled_ms:Date.now(),hvac_on:false,inside_temp_celsius:24,outside_temp_celsius:28,driver_temp_celsius:21,passenger_temp_celsius:22,min_temp_celsius:15,max_temp_celsius:28}});}
async function invoke(method,args,transport){
 calls.push({method,args:copy(args),transport});
 if(fail===method)throw Error(failMessage);
 if(method==='status'){const snapshot=copy(host);if(holdHostStatus)return new Promise(resolve=>heldHost.push(()=>resolve(snapshot)));return snapshot;}
 if(method==='tesla_status'){const snapshot=vehicleStatus();if(holdStatus)return new Promise(resolve=>held.push(()=>resolve(snapshot)));return snapshot;}
 if(method==='tesla_configure'){if(args.vin&&!/^[A-HJ-NPR-Z0-9]{17}$/.test(args.vin)||!args.vin&&!state.configured)throw Error('合成后端拒绝无效 VIN');state.enabled=args.enabled;state.configured=true;state.key_ready=true;if(args.vin){state.vin=args.vin;state.vin_masked=args.vin.slice(0,3)+'••••••••••'+args.vin.slice(13);}state.phase=state.enabled?'not_authorized':'disabled';}
 if(method==='tesla_pair'){state.pairing='pairing';state.phase='pairing';state.pairing_deadline_ms=Date.now()+90000;}
 if(method==='tesla_cancel'){state.pairing='cancelled';state.phase='pairing_cancelled';state.climate.phase='idle';state.climate.last_command_status='cancelled';}
 if(method==='tesla_connect')state.phase='connecting';
 if(method==='tesla_disconnect'){state.connected=false;state.phase='disconnected';state.vehicle.connected=false;}
 if(method==='tesla_climate_pair')state.climate.phase='pairing';
 if(method==='tesla_climate_query')state.phase=state.climate.phase='querying';
 if(method==='tesla_climate_command'){state.phase=state.climate.phase='command_pending';state.climate.authorized=false;state.climate.last_command_status='pending';if(holdCommand){const snapshot=copy(state);return new Promise(resolve=>heldCommands.push(()=>resolve(snapshot)));}}
 return vehicleStatus();
}
const answer=(res,value,status=200)=>{res.writeHead(status,{'Content-Type':'application/json','Cache-Control':'no-store'});res.end(JSON.stringify(value));};
const html=()=>{const env={scriptname:'/cgi-bin/luci',pathinfo:'/admin/services/cowplay/tesla',requestpath:['admin','services','cowplay','tesla'],resource:'/luci-static/resources',ubuspath:'/ubus/',sessionid:'synthetic-luci-only',token:'synthetic-token',documentroot:'/www',nodespec:{satisfied:true,readonly},pollinterval:2};return `<!doctype html><html lang="zh-CN"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>CowPlay · Tesla 合成验证</title><link rel="stylesheet" href="/themes/${process.env.LUCI_THEME_CSS ? 'selected' : 'bootstrap'}.css"><style>#maincontent{padding:24px;max-width:100%}#view{min-width:0}#modal_overlay{position:fixed;inset:0}.modal{max-width:600px;margin:10vh auto;padding:24px}</style><script>window._=s=>s;window.N_=(s,p,n)=>n===1?s:p;window.cbi_init=()=>{};</script><script src="/luci-static/resources/cbi.js"></script><script src="/luci-static/resources/luci.js"></script><script>window.L=new LuCI(${JSON.stringify(env)});L.require('view.cowplay.tesla');</script></head><body><main id="maincontent"><div id="view"></div></main></body></html>`;};
const server=http.createServer(async(req,res)=>{try{
 const url=new URL(req.url,'http://localhost');
 if(url.pathname.startsWith('/api/manage/')){if(req.headers.authorization!==`Bearer ${'ab'.repeat(32)}`)return answer(res,{error:'合成管理令牌无效'},401);const args=JSON.parse(Buffer.concat(await Array.fromAsync(req)).toString()||'{}');try{return answer(res,await invoke(url.pathname.split('/').pop(),args,'manage'));}catch(e){return answer(res,{error:e.message},409);}}
 if(url.pathname.startsWith('/ubus')){const messages=JSON.parse(Buffer.concat(await Array.fromAsync(req)).toString());const rpc=async message=>{if(message.method==='list')return {jsonrpc:'2.0',id:message.id,result:{}};const [,object,method,args={}]=message.params;let value={};if(object==='session')value={access:true};if(object==='cowplay'){if(readonly&&method!=='tesla_status'&&method!=='status')return {jsonrpc:'2.0',id:message.id,result:[6]};try{value=await invoke(method,args,'luci');}catch(e){value={error:e.message};}}return {jsonrpc:'2.0',id:message.id,result:[0,value]};};return answer(res,Array.isArray(messages)?await Promise.all(messages.map(rpc)):await rpc(messages));}
 if(url.pathname==='/luci'){readonly=url.searchParams.has('readonly');res.setHeader('Content-Type','text/html');return res.end(html());}
 if(url.pathname==='/favicon.ico'){res.writeHead(204);return res.end();}
 let filename;
 if(url.pathname.startsWith('/luci-static/resources/')){const name=url.pathname.slice('/luci-static/resources/'.length);filename=name==='cowplay/rpc.js'&&process.env.COWPLAY_TESLA_RPC_JS?process.env.COWPLAY_TESLA_RPC_JS:path.join(name.startsWith('cowplay/')||name.startsWith('view/cowplay/')?resources:runtime,name);}
 else if(url.pathname==='/themes/selected.css'&&process.env.LUCI_THEME_CSS)filename=process.env.LUCI_THEME_CSS;
 else if(url.pathname.startsWith('/themes/'))filename=path.join(runtime,url.pathname.slice(1));
 else filename=path.join(root,'web/dist',url.pathname==='/manage'?'manage.html':url.pathname.slice(1));
 if(url.pathname.includes('..')||!fs.existsSync(filename)||!fs.statSync(filename).isFile()){res.writeHead(404);return res.end('missing synthetic asset');}
 res.setHeader('Content-Type',filename.endsWith('.js')?'text/javascript':filename.endsWith('.css')?'text/css':filename.endsWith('.html')?'text/html':'application/octet-stream');res.end(fs.readFileSync(filename));
 }catch(e){answer(res,{error:e.message},500);}});
const peers=new Set();server.on('connection',socket=>{peers.add(socket);socket.on('close',()=>peers.delete(socket));});await new Promise(resolve=>server.listen(0,'127.0.0.1',resolve));
const origin='http://127.0.0.1:'+server.address().port,b=await start();
const click=async selector=>{await b.wait(()=>b.evaluate(`!!document.querySelector(${JSON.stringify(selector)})&&!document.querySelector(${JSON.stringify(selector)}).disabled`),'enabled '+selector);await b.evaluate(`document.querySelector(${JSON.stringify(selector)}).click()`);};
const text=selector=>b.evaluate(`document.querySelector(${JSON.stringify(selector)}).textContent`);
const input=async(selector,value)=>b.evaluate(`(()=>{const e=document.querySelector(${JSON.stringify(selector)});e.value=${JSON.stringify(value)};e.dispatchEvent(new Event('input',{bubbles:true}));e.focus()})()`);
const writes=()=>calls.filter(call=>call.method!=='status'&&call.method!=='tesla_status').length;
async function decision(surface,accept){const selector=surface==='manage'?'.action-confirmation[open]':'.cw-operation-confirmation';await b.wait(()=>b.evaluate(`!!document.querySelector(${JSON.stringify(selector)})`),'confirmation');await click(surface==='manage'?accept?'.confirmation-accept':'.confirmation-cancel':accept?'[data-cw-confirm=accept]':'[data-cw-confirm=cancel]');await b.wait(()=>b.evaluate(surface==='manage'?`!document.querySelector(${JSON.stringify(selector)})`:"!document.body.classList.contains('modal-overlay-active')"),'confirmation closed');}
async function open(surface){await b.goto(origin+'/'+surface+(surface==='manage'?'#tesla':''));if(surface==='manage'){await b.call('Page.reload');await b.wait(()=>b.evaluate("!!document.querySelector('input[aria-label=\"管理令牌\"]')"),'management login after full reload');}}
async function refresh(){await click('#tesla-refresh');await b.evaluate('new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve)))');}
try{
 for(const surface of runtime?['manage','luci']:['manage']){
  stage=surface+' first configuration';
  Object.assign(state,{configured:false,enabled:false,key_ready:false,connected:false,phase:'unconfigured',vin:null,vin_masked:null,pairing:'idle'});state.vehicle.connected=false;
  if(surface==='luci')holdHostStatus=true;
  await open(surface);
  if(surface==='manage'){await input('input[aria-label="管理令牌"]','ab'.repeat(32));await b.evaluate("document.querySelector('form').requestSubmit()");}
  await b.wait(()=>b.evaluate("!!document.querySelector('#tesla-vin')&&!document.querySelector('#tesla-save').disabled"),'unconfigured form');
  if(surface==='luci'){await b.wait(()=>heldHost.length>0,'noncritical initial host fetch starts');assert.ok(await b.evaluate("!!document.querySelector('#tesla-vin')"),'initial Tesla UI is visible while host request is pending');checks.push('LuCI: initial Tesla form renders before unrelated host I/O');}
  const initialWrites=writes();await input('#tesla-vin','INVALID');await click('#tesla-save');await b.wait(()=>b.evaluate("document.querySelector('#tesla-feedback').textContent.includes('17 位 VIN')"),'invalid VIN stays editable');assert.equal(writes(),initialWrites);
  await input('#tesla-vin','synth000000000001');await click('#tesla-save');await decision(surface,false);assert.equal(writes(),initialWrites);assert.equal(await b.evaluate("document.querySelector('#tesla-vin').value"),'synth000000000001');
  await click('#tesla-save');await decision(surface,true);await b.wait(()=>state.configured,'VIN actually saved');await b.wait(()=>b.evaluate("document.querySelector('#tesla-vin').value==='SYNTH000000000001'"),'saved VIN remains filled');
  assert.deepEqual(calls.filter(c=>c.method==='tesla_configure').at(-1).args,{vin:'SYNTH000000000001',enabled:false});assert.match(await text('#tesla-saved-vin'),/SYN.*0001/);assert.match(await text('#tesla-feedback'),/未启用/);assert.equal(await b.evaluate("document.querySelector('#tesla-pair').disabled"),true);
  if(surface==='luci'){holdHostStatus=false;for(const release of heldHost.splice(0))release();await b.wait(()=>b.evaluate("!!document.querySelector('#tesla-independent-management')&&!document.querySelector('#tesla-independent-management').closest('p').hidden"),'host metadata recovers after a mutation retires its initial request');}
  await open(surface);if(surface==='manage'){await input('input[aria-label="管理令牌"]','ab'.repeat(32));await b.evaluate("document.querySelector('form').requestSubmit()");}await b.wait(()=>b.evaluate("document.querySelector('#tesla-saved-vin')?.textContent.includes('0001')"),'saved VIN survives page reload');assert.equal(await b.evaluate("document.querySelector('#tesla-vin').value"),'SYNTH000000000001');
  await click('#tesla-enabled');await click('#tesla-save');await decision(surface,true);await b.wait(()=>b.evaluate("!document.querySelector('#tesla-pair').disabled"),'explicit enable unlocks next step');assert.equal(calls.filter(c=>c.method==='tesla_configure').at(-1).args.enabled,true);
  const beforeFailedRead=writes();
  await click('#tesla-pair');
  const dialog=surface==='manage'?'.action-confirmation[open]':'.cw-operation-confirmation';
  await b.wait(()=>b.evaluate(`!!document.querySelector(${JSON.stringify(dialog)})`),'pair confirmation open before status loss');
  fail='tesla_status';await refresh();
  await b.wait(()=>b.evaluate("document.querySelector('#tesla-phase').textContent.includes('无法读取')"),'failed Tesla snapshot');
  assert.equal(await b.evaluate("[...document.querySelectorAll('#tesla-management button:not(#tesla-refresh)')].every(button=>button.disabled)"),true,'failed status disables vehicle actions');
  await b.wait(()=>b.evaluate(surface==='luci'?"!document.body.classList.contains('modal-overlay-active')":`!document.querySelector(${JSON.stringify(dialog)})`),'stale vehicle confirmation dismissed');
  assert.equal(await b.evaluate("document.querySelector('#tesla-connect').disabled"),true,'dismissed confirmation cannot restore stale actions');
  fail='';await refresh();
  await b.wait(()=>b.evaluate("!document.querySelector('#tesla-pair').disabled&&!document.querySelector('#tesla-feedback').textContent.includes('合成请求失败')"),'valid status restores vehicle actions');
  assert.equal(writes(),beforeFailedRead,'retiring a stale confirmation cannot send a vehicle command');
  await click('#tesla-pair');await decision(surface,true);await b.wait(()=>state.pairing==='pairing','first pairing starts');await click('#tesla-cancel');await decision(surface,true);await b.wait(()=>b.evaluate("!document.querySelector('#tesla-pair').disabled"),'cancel allows retry');
  checks.push(surface+': first VIN save, invalid/cancel zero-write, normalization, masked persistence after reload, explicit enable, pairing and cancellation');
  state.connected=true;state.phase='reading';state.vehicle.connected=true;state.pairing='idle';Object.assign(state.climate,{key_ready:false,authorized:false,phase:'idle',state:null,received_ms:null,fresh:false,last_command_status:'idle'});
  monitorReadings();
  await b.viewport(1280,720);await open(surface);
  if(surface==='manage'){await input('input[aria-label="管理令牌"]','ab'.repeat(32));await b.evaluate("document.querySelector('form').requestSubmit()");}
  await b.wait(()=>b.evaluate("!!document.querySelector('#tesla-vin')&&document.querySelector('#tesla-reading-0').textContent.includes('68')"),'Tesla '+surface+' ready');
  for(const [id,value] of [[6,'12345.6'],[7,'97.4'],[8,'-23.0'],[9,'D'],[10,'24.5'],[11,'-3.5'],[12,'21.0'],[13,'22.0']]){const actual=await text('#tesla-reading-'+id);assert.ok(actual.includes(value),surface+' core reading '+id+': '+actual);}
  assert.equal(await b.evaluate("document.querySelector('#tesla-climate-on').disabled&&!document.querySelector('#tesla-ultra-allow')"),true,'Monitor data is visible without granting control');
  const writesBeforeCore=writes();state.vehicle.telemetry.power_kw.sampled_ms=Date.now()-11000;state.vehicle.telemetry.climate.sampled_ms=null;await refresh();
  await b.wait(()=>b.evaluate("document.querySelector('#tesla-reading-8').textContent.includes('过期')&&document.querySelector('#tesla-reading-10').textContent.includes('采样时间未知')"),'core freshness');
  assert.match(await text('#tesla-reading-8'),/-23.*过期.*最后更新/);assert.equal(writes(),writesBeforeCore,'showing core data sends no commands');
  monitorReadings();await refresh();checks.push(surface+': core mileage, speed, gear, regenerative power and temperatures render read-only; stale/unknown samples retain values and original times');
  const originalVehicle=copy(state.vehicle),beforeHistoryWrites=writes(),oldSample=Date.now()-300000;
  const historical=(label,value,unit,ttl_ms)=>({...reading(value),sampled_ms:oldSample,received_ms:oldSample,sample_received_ms:oldSample,label,unit,ttl_ms});
  state.vehicle.last_readings={tires_kpa_0:historical('左前胎压',250,'kPa',120000),tires_kpa_1:historical('右前胎压',251,'kPa',120000),fan_level:historical('风量原始档位',0,'',30000),tire_hard_warning_0:historical('左前硬警告',false,'',120000),recommended_tires_kpa_0:historical('前轮推荐冷胎压',280,'kPa',120000)};
  state.vehicle.values.tires_kpa=[null,null,null,null];state.vehicle.telemetry.tires_kpa=[null,null,null,null];await refresh();
  assert.match(await text('#tesla-reading-2'),/250 kPa.*过期.*最后更新/);assert.match(await text('#tesla-extra-fan_level'),/^0.*最后更新/);assert.match(await text('#tesla-extra-tire_hard_warning_0'),/^否.*最后更新/);assert.match(await text('#tesla-extra-recommended_tires_kpa_0'),/280 kPa.*最后更新/);
  const oldTime=await b.evaluate(`new Date(${oldSample}).toLocaleString('zh-CN',{hour12:false})`);assert.ok((await text('#tesla-reading-3')).includes(oldTime));
  state.vehicle.connected=false;await refresh();assert.match(await text('#tesla-reading-2'),/250 kPa.*车辆未连接.*最后更新/);
  state.vehicle.connected=true;state.vehicle.last_readings.tires_kpa_0={...historical('左前胎压',252,'kPa',120000),...reading(252)};await refresh();
  assert.match(await text('#tesla-reading-2'),/^252 kPa/);assert.ok((await text('#tesla-reading-3')).includes(oldTime),'updating one tire must preserve another tire timestamp');
  for(const [width,height] of [[800,480],[390,844]]){await b.viewport(width,height);await b.evaluate("document.querySelector('#tesla-reading-2').scrollIntoView({block:'center'})");assert.equal(await b.evaluate('document.documentElement.scrollWidth<=innerWidth'),true);shots.push(await b.shot('tesla-'+surface+'-history-'+width+'x'+height));}await b.viewport(1280,720);
  assert.equal(writes(),beforeHistoryWrites,'historical display cannot send control commands');state.vehicle=originalVehicle;await refresh();checks.push(surface+': expired, failed and disconnected last values keep their original per-field times; partial recovery, false warnings and zero fan levels render without commands');

  assert.match(await b.evaluate('document.title'),/CowPlay/);assert.equal(await b.evaluate("!!document.querySelector('vite-error-overlay')"),false);assert.match(await text('#tesla-ultra-state'),/等待.*Driver/);
  stage=surface+' cached Tesla refresh with a stalled host request';holdHostStatus=true;state.vehicle.values.soc_pct=69;state.vehicle.telemetry.soc_pct=reading(69);
  await refresh();await b.wait(()=>b.evaluate("document.querySelector('#tesla-reading-0').textContent.includes('69')"),'Tesla readings render before unrelated host I/O finishes');
  holdHostStatus=false;for(const release of heldHost.splice(0))release();state.vehicle.values.soc_pct=68;state.vehicle.telemetry.soc_pct=reading(68);await refresh();
  checks.push(surface+': unrelated stalled host/Bluetooth status cannot delay cached Tesla rendering');
  if(surface==='luci'){fail='status';await refresh();await b.wait(()=>b.evaluate("document.querySelector('#tesla-management .cw-pill').textContent.includes('未知')"),'host failure is visibly unknown');fail='';await refresh();}

  await input('#tesla-vin','SYNTH000000000001');const focus=await b.evaluate('document.activeElement.id');await refresh();
  await b.wait(()=>b.evaluate("document.querySelector('#tesla-vin').value==='SYNTH000000000001'&&document.activeElement.id==='tesla-vin'"),'draft/focus after polling');assert.equal(focus,'tesla-vin');
  for(const selector of ['#tesla-save','#tesla-pair','#tesla-connect','#tesla-disconnect','#tesla-climate-pair']){stage=surface+selector;const before=writes();await click(selector);await decision(surface,false);assert.equal(writes(),before,selector+' cancellation has zero requests');}
  checks.push(surface+': configuration, pairing, connection, disconnect and Driver authorization cancel without requests; polling preserves VIN draft');
  const before=writes();await click('#tesla-pair');await decision(surface,true);await b.wait(()=>b.evaluate("document.querySelector('#tesla-phase').textContent.includes('等待车内')"),'pairing awaiting vehicle');assert.equal(writes(),before+1);assert.equal(await b.evaluate("document.querySelector('#tesla-pair').disabled"),true);assert.match(await text('#tesla-pairing-deadline'),/剩余/);
  await click('#tesla-cancel');await decision(surface,true);await b.wait(()=>b.evaluate("document.querySelector('#tesla-phase').textContent.includes('取消')"),'pairing cancelled');
  stage=surface+' direct control with saved Driver and no readings';
  state.climate.key_ready=true;await refresh();
  await b.wait(()=>b.evaluate("!document.querySelector('#tesla-climate-on').disabled"),'saved Driver and connected vehicle allow direct control');
  assert.match(await text('#tesla-ultra-state'),/可直接控制/);
  assert.equal(await b.evaluate("!!document.querySelector('#tesla-ultra-allow,#tesla-ultra-revoke')"),false);
  const observedVin=state.vin;state.vin=null;await refresh();
  await b.wait(()=>b.evaluate("document.querySelector('#tesla-climate-on').disabled && document.querySelector('#tesla-climate-temperature').disabled"),'missing full vehicle identity blocks manual commands');
  state.vin=observedVin;await refresh();
  const commands=calls.filter(call=>call.method==='tesla_climate_command').length;
  for (const [selector, value, target] of [
    ['#tesla-climate-driver','23',{driver_celsius:23}],
    ['#tesla-climate-passenger','24',{passenger_celsius:24}],
  ]) {
    await input(selector,value);
    const before=writes();
    await click('#tesla-climate-temperature');
    await b.wait(()=>b.evaluate("document.querySelector('#tesla-climate-status').textContent.includes('正在发送')"),'temperature sent on one click');
    assert.equal(writes(),before+1);
    assert.deepEqual(calls.filter(call=>call.method==='tesla_climate_command').at(-1).args,{action:'temperature',...target,expected_vin:observedVin});
    assert.equal(await b.evaluate("document.querySelector('#tesla-climate-driver').value+document.querySelector('#tesla-climate-passenger').value"),'','submitted draft cleared');
    state.climate.phase='idle';await refresh();
  }
  assert.equal(calls.filter(call=>call.method==='tesla_climate_command').length,commands+2);
  checks.push(surface+': connection and saved Driver enable direct per-zone writes without a prior read, confirmation modal or CarPlay-grant request');
  await click('#tesla-climate-query');await b.wait(()=>b.evaluate("document.querySelector('#tesla-climate-status').textContent.includes('正在读取')"),'optional query');
  assert.equal(await b.evaluate("document.querySelector('#tesla-climate-on').disabled"),false,'an explicit read leaves control available');
  assert.equal(await b.evaluate("document.querySelectorAll('.tesla-chip,.cw-tesla-chip')[2].textContent"),'已连接');
  climateReading();await refresh();await b.wait(()=>b.evaluate("document.querySelector('#tesla-climate-values').textContent.includes('21.0')"),'query current readings');
  await input('#tesla-climate-driver','23');await input('#tesla-climate-passenger','24');await refresh();
  assert.equal(await b.evaluate("document.querySelector('#tesla-climate-driver').value"),'23');
  holdCommand=true;const commandBefore=writes(),old=await text('#tesla-climate-values');await click('#tesla-climate-temperature');await b.wait(()=>heldCommands.length>0,'held command response');const inFlightReads=calls.filter(call=>call.method==='tesla_status').length;await refresh();assert.equal(calls.filter(call=>call.method==='tesla_status').length,inFlightReads,'polling skips in-flight mutation');holdCommand=false;heldCommands.shift()();await b.wait(()=>b.evaluate("document.querySelector('#tesla-climate-status').textContent.includes('正在发送')"),'pending command');assert.equal(writes(),commandBefore+1);assert.equal(await text('#tesla-climate-values'),old);assert.equal(await b.evaluate("document.querySelector('#tesla-climate-on').disabled"),true);
  state.climate.phase='failed';state.climate.last_command_status='unconfirmed';await refresh();await b.wait(()=>b.evaluate("document.querySelector('#tesla-climate-status').textContent.includes('结果未确认')"),'unconfirmed command before authorization');assert.equal(writes(),commandBefore+1);assert.equal(await text('#tesla-climate-values'),old);
  state.climate.last_command_status='idle';await refresh();assert.match(await text('#tesla-climate-status'),/任务失败/);state.climate.phase='cancelled';await refresh();assert.match(await text('#tesla-climate-status'),/任务已取消/);climateReading();await refresh();
  fail='tesla_climate_command';holdStatus=true;await click('#tesla-climate-on');await b.wait(()=>b.evaluate("document.querySelector('#tesla-feedback').textContent.includes('合成请求失败')"),'error displayed');assert.equal(await text('#tesla-climate-values'),old);assert.doesNotMatch(await text('#tesla-feedback'),/成功/);
  const uncertainWrites=writes();
  assert.equal(calls.filter(call=>call.method==='tesla_climate_command').at(-1).args.expected_vin,observedVin,'power targets the observed vehicle');
  const dualZone=calls.findLast(call=>call.method==='tesla_climate_command' && call.args.action==='temperature');
  assert.deepEqual(dualZone.args,{action:'temperature',driver_celsius:23,passenger_celsius:24,expected_vin:observedVin});
  assert.equal(rpcSchema.tesla_climate_command.expected_vin,'','rpcd accepts the observed VIN');
  assert.equal(await b.evaluate("document.querySelector('#tesla-climate-on').disabled"),true,'an uncertain command cannot be repeated from its old vehicle snapshot');
  await b.evaluate("document.querySelector('#tesla-climate-on').click()");
  fail='';holdStatus=false;for(const release of held.splice(0))release();await refresh();
  await b.wait(()=>b.evaluate("!document.querySelector('#tesla-climate-on').disabled"),'fresh status permits another manual command');
  assert.equal(writes(),uncertainWrites,'readback never replays the uncertain command');
  checks.push(surface+': pairing and climate tasks remain pending until observed; direct commands send once, errors and unconfirmed results preserve readings');
  await input('#tesla-climate-driver','26');
  state.vin=surface==='manage'?'SYNTH000000000002':'SYNTH000000000003';state.vin_masked=surface==='manage'?'SYNTH••••••••0002':'SYNTH••••••••0003';Object.assign(state.climate,{authorized:false,state:null,received_ms:null,fresh:false});await refresh();assert.equal(await b.evaluate("document.querySelector('#tesla-climate-driver').value"),'','new vehicle clears old temperature draft');assert.equal(await b.evaluate("document.querySelector('#tesla-climate-passenger').value"),'');climateReading();state.climate.state.driver_temp_celsius=19;state.climate.state.passenger_temp_celsius=20;await refresh();assert.match(await text('#tesla-climate-values'),/19.0.*20.0/);assert.equal(await b.evaluate("document.querySelector('#tesla-climate-driver').value"),'');checks.push(surface+': pending and unconfirmed commands stay visible before authorization; failure/cancel results and vehicle-specific temperature drafts are isolated');
  state.phase='insufficient_privileges';await refresh();assert.match(await text('#tesla-phase'),/权限或车辆状态/);assert.doesNotMatch(await text('#tesla-phase'),/公钥/);
  state.phase='vehicle_asleep';await refresh();assert.match(await text('#tesla-phase'),/休眠/);
  state.phase='reading';state.vehicle.values.soc_pct=68;state.vehicle.telemetry.soc_pct=reading(68);state.vehicle.telemetry.soc_pct.sampled_ms=null;state.vehicle.telemetry.soc_pct.sampled_time_trusted=false;await refresh();assert.match(await text('#tesla-reading-0'),/采样时间未知/);assert.match(await text('#tesla-reading-0'),/68.*最后更新/);
  Object.assign(state.climate,{phase:'reading_back',last_command_status:'confirmed',state:null,received_ms:null,fresh:false});await refresh();
  assert.match(await text('#tesla-climate-status'),/已确认命令.*正在读取/);
  assert.equal(await b.evaluate("document.querySelector('#tesla-climate-on').disabled"),false,'post-ACK readback leaves control available');
  state.climate.phase='readback_failed';await refresh();assert.match(await text('#tesla-climate-status'),/已确认命令.*读回失败/);assert.match(await text('#tesla-climate-values'),/—/);
  Object.assign(state.climate,{error_code:'vehicle_fault',vehicle_fault:25});await refresh();
  assert.match(await text('#tesla-climate-status'),/已确认命令.*车辆回复过大/);assert.doesNotMatch(await text('#tesla-climate-status'),/可能已执行/);
  Object.assign(state.climate,{phase:'query_failed',last_command_status:'unconfirmed'});await refresh();
  assert.match(await text('#tesla-climate-status'),/状态读取失败.*车辆回复过大/);assert.doesNotMatch(await text('#tesla-climate-status'),/可能已执行/);
  state.connected=state.vehicle.connected=false;await refresh();
  assert.equal(await b.evaluate("['on','query'].every(action=>document.querySelector('#tesla-climate-'+action).disabled)"),true,'neither climate query nor control reconnects a stopped vehicle');
  state.connected=state.vehicle.connected=true;
  for(const [commandStatus,code,fault,expected] of [['not_sent','ble_scan_failed',null,/命令未发送.*未发现车辆/],['rejected','vehicle_rejected',null,/明确拒绝/],['unconfirmed','vehicle_fault',25,/结果未确认.*可能已执行/],['confirmed','cleanup_failed',null,/已确认命令.*清理未确认/]]){Object.assign(state.climate,{phase:'failed',last_command_status:commandStatus,error_code:code,vehicle_fault:fault});await refresh();assert.match(await text('#tesla-climate-status'),expected);}
  Object.assign(state.climate,{error_code:null,vehicle_fault:null});checks.push(surface+': not-sent, explicit rejection, unknown response-MTU result and acknowledged cleanup failure stay distinct');
  checks.push(surface+': permission/state failure never suggests pairing, sleep is explicit, unknown sampling times retain values and show receipt times, ACK and failed readback stay distinct');
  state.vehicle.values.soc_pct=null;state.vehicle.telemetry.soc_pct=reading(68);state.vehicle.telemetry.soc_pct.sampled_ms=Date.now()-31000;state.climate.fresh=false;await refresh();await b.wait(()=>b.evaluate("document.querySelector('#tesla-reading-0').textContent.includes('过期')"),'stale reading labelled');await input('#tesla-climate-passenger','23');assert.equal(await b.evaluate("document.querySelector('#tesla-climate-temperature').disabled"),false);assert.match(await text('#tesla-climate-values'),/—/);assert.match(await text('#tesla-climate-range'),/未知/);
  state.vehicle.values.soc_pct=68;state.vehicle.telemetry.soc_pct=reading(68);climateReading();monitorReadings();await refresh();
  for(const [width,height] of [[1280,720],[800,480],[390,844]]){await b.viewport(width,height);await b.evaluate("document.querySelector('#tesla-management').scrollIntoView({block:'start'})");assert.equal(await b.evaluate('document.documentElement.scrollWidth<=innerWidth'),true,surface+' horizontal overflow at '+width);shots.push(await b.shot('tesla-'+surface+'-'+width+'x'+height));await b.evaluate("document.querySelector('#tesla-climate-status').scrollIntoView({block:'start'})");shots.push(await b.shot('tesla-'+surface+'-climate-'+width+'x'+height));}
 }
 if(runtime){await b.goto(origin+'/luci?readonly=1');await b.wait(()=>b.evaluate("!!document.querySelector('#tesla-vin')"),'readonly Tesla');assert.equal(await b.evaluate("[...document.querySelectorAll('#tesla-management button:not(#tesla-refresh)')].every(button=>button.disabled)"),true);checks.push('LuCI readonly session exposes status but disables every management/climate action');}
 await open('manage');await input('input[aria-label="管理令牌"]','ab'.repeat(32));await b.evaluate("document.querySelector('form').requestSubmit()");await b.wait(()=>b.evaluate("!!document.querySelector('#tesla-management')"),'management ready for late reply');
 holdStatus=true;await refresh();await b.wait(()=>held.length>0,'held old status');const beforeDisconnect=writes();await click('#tesla-disconnect');await decision('manage',true);await b.wait(()=>b.evaluate("document.querySelector('#tesla-phase').textContent.includes('已断开')"),'new disconnect state');holdStatus=false;for(const release of held.splice(0))release();await b.wait(()=>b.evaluate("document.querySelector('#tesla-phase').textContent.includes('已断开')"),'late status ignored');assert.equal(writes(),beforeDisconnect+1);
 await b.evaluate("[...document.querySelectorAll('nav button')].find(button=>button.textContent==='退出管理').click()");const reads=calls.filter(call=>call.method==='tesla_status').length;await new Promise(resolve=>setTimeout(resolve,2200));assert.equal(calls.filter(call=>call.method==='tesla_status').length,reads);checks.push('older status replies cannot overwrite new actions; logout stops polling without sending disconnect');
 fail='tesla_status';failMessage='此构建未启用Tesla支持';await open('manage');await input('input[aria-label="管理令牌"]','ab'.repeat(32));await b.evaluate("document.querySelector('form').requestSubmit()");await b.wait(()=>b.evaluate("document.querySelector('#tesla-feedback')?.textContent==='此构建未启用Tesla支持'"),'noTesla error');assert.equal(await b.evaluate("[...document.querySelectorAll('#tesla-management button:not(#tesla-refresh),#tesla-management input')].every(control=>control.disabled)"),true);checks.push('noTesla 409 displays the backend error and disables every management/climate write control before any valid status');
 assert.deepEqual(b.errors,[]);console.log(JSON.stringify({checks,skipped,shots,errors:b.errors,warnings:b.warnings},null,2));
}catch(error){console.log(JSON.stringify({error:String(error),stage,dom:await b.evaluate("({feedback:document.querySelector('#tesla-feedback')?.textContent,modal:document.body.className,buttons:[...document.querySelectorAll('#tesla-management button')].map(e=>[e.id,e.disabled])})"),shot:await b.shot('tesla-failure'),errors:b.errors}));throw error;}
finally{for(const release of heldHost.splice(0))release();for(const release of held.splice(0))release();for(const release of heldCommands.splice(0))release();await b.close();for(const peer of peers)peer.destroy();await new Promise(resolve=>server.close(resolve));}

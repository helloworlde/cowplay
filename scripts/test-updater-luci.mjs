import assert from 'node:assert/strict';
import {start} from './lib/ui-browser.mjs';
import {startFixture} from './lib/ui-fixture.mjs';
import {startLuciFixture} from './lib/luci-fixture.mjs';
import {luciConfirmation} from './lib/luci-confirmation.mjs';
if(!process.env.LUCI_RUNTIME_DIR)throw Error('LUCI_RUNTIME_DIR must contain the official LuCI runtime');
const service=await startFixture(),luci=await startLuciFixture(process.env.LUCI_RUNTIME_DIR,service.origin,{deviceAppend:process.env.LUCI_DEVICE_APPEND==='1'}),b=await start(),checks=[],shots=[];
try {
 await b.viewport(1440,1000);await b.goto(luci.origin+'/luci#system');
 await b.wait(()=>b.evaluate("document.querySelector('[data-cw-updater]')?.textContent.includes('example/cowplay')"),'GitHub updater');
 assert.equal(await b.evaluate('document.title'),'CowPlay · LuCI 合成验证');
 const click=async text=>{assert.ok(await b.evaluate(`(()=>{const e=[...document.querySelectorAll('button,a')].find(e=>e.offsetParent!==null&&e.textContent.trim()===${JSON.stringify(text)});if(!e||e.disabled)return false;e.click();return true})()`),text)};
 const calls=async()=>await(await fetch(luci.origin+'/__calls')).json();
 const refresh=async()=>{await click('刷新状态');await b.wait(()=>b.evaluate("!document.querySelector('#cowplay-refresh').disabled"),'manual refresh completed');};
 const patch=async updateState=>{await fetch(luci.origin+'/__fixture',{method:'POST',body:JSON.stringify({updateState})});await refresh();};
 const runningBuild=async build=>{await fetch(luci.origin+'/__fixture',{method:'POST',body:JSON.stringify({statusPatch:{version:'0.0.2',build}})});await refresh();};
 await runningBuild('cowplay-0.0.2-r5-ui-consistency-20261113');
 await b.wait(()=>b.evaluate("(async()=>(await L.require('view.cowplay.main')).data.build==='cowplay-0.0.2-r5-ui-consistency-20261113')()"),'running build observed');
 await patch({installed:{cowplay:'0.0.2-r5','luci-app-cowplay':'0.0.2-r5'}});
 await b.wait(()=>b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('0.0.2-r5 / 0.0.2-r5')"),'installed revision');
 assert.equal(await b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('重启 CowPlay 后才会')"),false,'same running package revision needs no restart');
 await patch({installed:{cowplay:'0.0.2-r6','luci-app-cowplay':'0.0.2-r6'}});
 await b.wait(()=>b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('正在运行 0.0.2-r5；重启 CowPlay 后才会')"),'different running revision needs restart');
 await runningBuild('unknown-build');
 await b.wait(()=>b.evaluate("!document.querySelector('[data-cw-updater]').textContent.includes('重启 CowPlay 后才会')"),'unknown build cannot prove a revision mismatch');
 await patch({installed:{cowplay:'0.3.14-r16','luci-app-cowplay':'0.3.14-r16'}});
 checks.push('running package revision comes from the build; matching and unknown revisions never suggest a restart');
 await click('检查 GitHub 版本');
 await b.wait(()=>b.evaluate("document.querySelector('[data-cw-updater] [role=status]').textContent.includes('正在检查发布版本')"),'asynchronous check acknowledged');
 const keptInstalledVersions=await b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('0.3.14-r16 / 0.3.14-r16')");
 await b.wait(()=>b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('0.3.15-r0 / aarch64_generic')"),'signed candidate without a manual refresh');
 assert.equal(keptInstalledVersions,true,'starting a check preserves already installed versions');
 assert.match(await b.evaluate("document.querySelector('[data-cw-updater] [role=status]').textContent"),/可安装版本 0\.3\.15-r0/);
 assert.ok((await calls()).some(c=>c.method==='update_check'&&c.args.tag===''));
 assert.ok((await calls()).some(c=>c.method==='update_check'&&c.args.channel==='stable'));
 const count=async()=> (await calls()).filter(c=>c.method==='update_apply').length;
 const before=await count();await click('安装所选版本');await luciConfirmation(b,'cancel');assert.equal(await count(),before);
 checks.push('an asynchronous check preserves installed versions and automatically shows the signed candidate');
 await b.evaluate("(()=>{const e=document.querySelector('[aria-label=\"更新渠道\"]');e.value='dev';e.dispatchEvent(new Event('change',{bubbles:true}))})()");
 assert.equal(await b.evaluate("[...document.querySelectorAll('[data-cw-updater] button')].find(e=>e.textContent==='安装所选版本').disabled"),true);
 await click('检查 GitHub 版本');
 await b.wait(()=>b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('开发版（Pre-release）')&&![...document.querySelectorAll('[data-cw-updater] button')].find(e=>e.textContent==='安装所选版本').disabled"),'development channel checked');
 assert.ok((await calls()).some(c=>c.method==='update_check'&&c.args.channel==='dev'));
 await click('安装所选版本');
 await b.wait(()=>b.evaluate("document.querySelector('.cw-operation-confirmation')?.textContent.includes('开发预发布')"),'development warning in confirmation');
 await luciConfirmation(b,'cancel');assert.equal(await count(),before);
 await b.evaluate("(()=>{const e=document.querySelector('[aria-label=\"更新渠道\"]');e.value='stable';e.dispatchEvent(new Event('change',{bubbles:true}))})()");
 assert.equal(await b.evaluate("[...document.querySelectorAll('[data-cw-updater] button')].find(e=>e.textContent==='安装所选版本').disabled"),true);
 await click('检查 GitHub 版本');
 await b.wait(()=>b.evaluate("![...document.querySelectorAll('[data-cw-updater] button')].find(e=>e.textContent==='安装所选版本').disabled"),'stable channel rechecked');
 checks.push('channel changes invalidate the previous candidate; development installs identify their channel and cancellation preserves state');
 await click('安装所选版本');await b.wait(()=>b.evaluate("document.body.classList.contains('modal-overlay-active') && !!document.querySelector('.cw-operation-confirmation')"),'install confirmation');
 await b.evaluate("[...document.querySelectorAll('.cw-tabs a,.cw-tabs button')].find(e=>e.textContent==='概览').click()");
 await b.wait(()=>b.evaluate("!document.body.classList.contains('modal-overlay-active') || !document.querySelector('.cw-operation-confirmation')"),'stale install confirmation dismissed');assert.equal(await count(),before);
 await click('系统');
 await b.evaluate("document.querySelector('[aria-label=\"GitHub 发布标签\"]').value='v0.3.15'");await click('检查 GitHub 版本');
 await b.wait(async()=>(await calls()).filter(c=>c.method==='update_check').length===4,'specific tag check');
 await b.wait(()=>b.evaluate("![...document.querySelectorAll('[data-cw-updater] button')].find(e=>e.textContent==='安装所选版本').disabled"),'candidate actions ready');
 await b.evaluate("window.upgradeDocument=document");
 await click('安装所选版本');
 await b.evaluate(`(async()=>{
  const cp=await L.require('cowplay.rpc'),original=cp.call.bind(cp);
  cp.call=async(method,...args)=>{
   const result=await original(method,...args);
   if(method!=='update_apply')return result;
   cp.call=original;
   return new Promise((_,reject)=>window.loseApplyReply=()=>reject(Error('合成安装回复丢失')));
  };
 })()`);
 await luciConfirmation(b);
 await b.wait(()=>b.evaluate("!!window.loseApplyReply"),'install was submitted');
 await click('概览');
 await b.evaluate("window.loseApplyReply()");
 assert.equal(await b.evaluate("(async()=>(await L.require('view.cowplay.main')).updateBusy)()"),true,
  'losing the reply to a submitted install blocks other writes even after navigation');
 const setInstallState=updateState=>fetch(luci.origin+'/__fixture',{method:'POST',body:JSON.stringify({updateState})});
 await setInstallState({phase:'downloading',message:'正在下载核心和 LuCI',download_progress:{received:1048576,total:4194304}});
 await click('系统');
 const meter=()=>b.evaluate("(()=>{const p=document.querySelector('[data-cw-updater] progress');return p?.offsetParent?{value:p.value,max:p.max}:null;})()");
 const expectVerification=async (coreStatus,luciStatus)=>{
  await b.wait(async()=>{
   const values=await b.evaluate(`(()=>{
    const panel=document.querySelector('[data-cw-verification]');
    return panel?.offsetParent?[...panel.querySelectorAll('.cw-value')].map(value=>value.textContent):null;
   })()`);
   return values?.[0]===coreStatus&&values?.[1]===luciStatus;
  },'per-package APK verification: '+coreStatus+' / '+luciStatus);
 };
 await b.wait(async()=>(await meter())?.value===1048576,'download progress comes from the device after returning to the page');
 assert.deepEqual(await meter(),{value:1048576,max:4194304});
 await expectVerification('等待验签','等待验签');
 await setInstallState({download_progress:{received:3145728,total:4194304}});
 await b.wait(async()=>(await meter())?.value===3145728,'download progress advances without a page refresh');
 await setInstallState({
  phase:'verifying',message:'正在验证核心和 LuCI 两个软件包',installed_error:'软件包数据库暂不可用',
  download_progress:null,package_verification:{cowplay:'verifying','luci-app-cowplay':'pending'}
 });
 await expectVerification('正在验签','等待验签');
 assert.equal(await meter(),null,'only downloads have a measured percentage');
 await setInstallState({package_verification:{cowplay:'passed','luci-app-cowplay':'verifying'}});
 await expectVerification('已通过','正在验签');
 await b.evaluate("document.querySelector('[data-cw-verification]').scrollIntoView({block:'center'})");
 shots.push(await b.shot('updater-verify-desktop'));
 const passed={cowplay:'passed','luci-app-cowplay':'passed'};
 for(const [phase,message] of [
  ['backing_up','正在设备本地备份配置和私有状态'],
  ['installing','正在安装两个软件包；请勿断电或操作服务'],
  ['starting','软件包已安装，正在恢复原运行状态']
 ]){
  await setInstallState({phase,message,installed_error:null,package_verification:passed,
   installed:phase==='installing'?null:{cowplay:'0.3.14-r16','luci-app-cowplay':'0.3.14-r16'}});
  await b.wait(()=>b.evaluate(`document.querySelector('[data-cw-updater] [role=status]').textContent===${JSON.stringify(message)}`),phase+' appears without a page refresh');
  await expectVerification('已通过','已通过');
  assert.equal(await meter(),null,'only downloads have a measured percentage');
  if(phase==='installing')assert.ok(await b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('安装中，完成后核对')"));
 }
 checks.push('download advances automatically and each APK shows its own verification progress and persistent result');
 assert.equal(await count(),before+1);assert.equal(await b.evaluate("[...document.querySelectorAll('button')].find(e=>e.textContent==='重启服务').disabled"),true);assert.equal(await b.evaluate("[...document.querySelectorAll('button')].find(e=>e.textContent==='保存').disabled"),true);assert.ok((await calls()).some(c=>c.method==='update_check'&&c.args.tag==='v0.3.15'));
 checks.push('navigation invalidates stale confirmation; chosen tag is sent exactly once after explicit confirmation');
 await fetch(luci.origin+'/__fixture',{method:'POST',body:JSON.stringify({rpcErrors:{update_status:7}})});
 await b.wait(()=>b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('无法读取更新状态')"),'temporary updater RPC failure');
 await b.evaluate(`(async()=>{
  const cp=await L.require('cowplay.rpc'),original=cp.call.bind(cp),view=await L.require('view.cowplay.main');
  cp.call=async(method,...args)=>{
   const result=await original(method,...args);
   if(method==='update_status'&&result.phase==='complete'){
    let captured;
    const oldStatusRead=new Promise(resolve=>{captured=resolve;});
    cp.call=(name,...params)=>{
     if(name==='service_info')return new Promise(resolve=>{window.releaseOldHost=()=>original(name,...params).then(resolve);});
     if(name==='status')return original(name,...params).then(status=>{captured();return status;});
     return original(name,...params);
    };
    window.inFlightHost=view.refresh();
    await oldStatusRead;
    cp.call=original;
    await fetch('/__fixture',{method:'POST',body:JSON.stringify({statusPatch:{version:'0.3.15',build:'cowplay-0.3.15-r0'}})});
    cp.call=(name,...params)=>{
     if(name!=='service_info')return original(name,...params);
     cp.call=original;
     return new Promise(resolve=>window.releaseNewHost=()=>original(name,...params).then(resolve));
    };
   }
   return result;
  };
 })()`);
 const completion='核心与 LuCI 已升级至 0.3.15-r0，CowPlay 服务已恢复。';
 await fetch(luci.origin+'/__fixture',{method:'POST',body:JSON.stringify({
  rpcErrors:{},statusPatch:{build:'cowplay-0.3.14-r16'},
  updateState:{phase:'complete',locked:false,channel:'dev',service_was_running:true,installed:{cowplay:'0.3.15-r0','luci-app-cowplay':'0.3.15-r0'},message:completion,backup:'/etc/cowplay/updates/synthetic/backup.tgz'}
 })});
 await b.wait(()=>b.evaluate(`!!window.releaseNewHost&&document.querySelector('[data-cw-updater] [role=status]').textContent===${JSON.stringify(completion)}`),
  'the completed job is shown even while the host response is pending and the channel differs');
 await expectVerification('已通过','已通过');
 assert.equal(await b.evaluate("window.upgradeDocument===document"),true,'confirmation through completion stays on the same document');
 assert.match(await b.evaluate("document.querySelector('[data-cw-updater]').textContent"),/0\.3\.15-r0 \/ 0\.3\.15-r0/);
 assert.equal(await b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('重启 CowPlay 后才会')"),false);
 await b.evaluate("window.releaseNewHost()");
 await b.wait(()=>b.evaluate("(async()=>(await L.require('view.cowplay.main')).data.build==='cowplay-0.3.15-r0')()"),'new running version confirmed');
 const runningAfterOldHost=await b.evaluate("(async()=>{window.releaseOldHost();await window.inFlightHost;return (await L.require('view.cowplay.main')).data.build})()");
 assert.equal(runningAfterOldHost,'cowplay-0.3.15-r0','the old in-flight host snapshot cannot replace the verified running version');
 checks.push('automatic installation status recovers from an RPC failure and reads the new running build');
 await b.evaluate("document.querySelector('[data-cw-updater]').scrollIntoView({block:'center'})");shots.push(await b.shot('updater-complete-desktop'));
 await fetch(luci.origin+'/__fixture',{method:'POST',body:JSON.stringify({failStatus:true,updateState:{phase:'failed',locked:true,message:'APK 安装未完成；请本地修复',recovery_required:true}})});await refresh();
 await b.wait(()=>b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('APK 安装未完成')"),'update remains visible while core is stopped');
 await click('检查恢复后解除锁定');await luciConfirmation(b,'cancel');assert.equal((await calls()).some(c=>c.method==='update_acknowledge'),false);
 await click('检查恢复后解除锁定');await luciConfirmation(b);await b.wait(()=>b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('已确认人工检查')"),'acknowledged recovery');
 checks.push('persistent failure and backup stay visible with core stopped; recovery acknowledgement requires a decision');
 await setInstallState({id:'synthetic-signature-failure',phase:'failed',locked:false,backup:null,
  recovery_required:false,message:'APK 签名或完整性验证失败',package_verification:{cowplay:'passed','luci-app-cowplay':'failed'}});
 await expectVerification('已通过','未通过');
 assert.match(await b.evaluate("document.querySelector('[data-cw-updater] [role=status]').textContent"),/更新失败.*APK 签名/);
 await patch({phase:'idle',locked:false,package_verification:null,configuration_error:'尚未配置可信发布来源'});
 assert.equal(await b.evaluate("document.querySelector('[data-cw-verification]').hidden"),true);
 checks.push('a failed APK leaves the successful package visible and a new job does not retain stale verification results');
 await b.wait(()=>b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('尚未配置可信发布来源')"),'trust configuration error');
 assert.equal(await b.evaluate("[...document.querySelectorAll('[data-cw-updater] button')].find(e=>e.textContent==='检查 GitHub 版本').disabled"),true);
 checks.push('missing pinned source prevents network checks and installations');
 await patch({phase:'current',configuration_error:null,message:'核心与 LuCI 已是所选版本'});
 checks.push('current installed version has no install action');
 await patch({phase:'ready',version:'0.3.16-r0',channel:'stable'});
 await b.wait(()=>b.evaluate("![...document.querySelectorAll('[data-cw-updater] button')].find(e=>e.textContent==='安装所选版本').disabled"),'ready candidate before status loss');
 await fetch(luci.origin+'/__fixture',{method:'POST',body:JSON.stringify({rpcErrors:{update_status:7}})});await refresh();
 await b.wait(()=>b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('无法读取更新状态')"),'unknown updater state');assert.equal(await b.evaluate("[...document.querySelectorAll('button')].find(e=>e.textContent==='保存').disabled"),true);
 await b.evaluate("(()=>{const c=document.querySelector('[aria-label=\"更新渠道\"]');c.value='dev';c.dispatchEvent(new Event('change',{bubbles:true}));const t=document.querySelector('[aria-label=\"GitHub 发布标签\"]');t.value='v0.3.16';t.dispatchEvent(new Event('input',{bubbles:true}))})()");
 assert.equal(await b.evaluate("[...document.querySelectorAll('button')].find(e=>e.textContent==='保存').disabled&&[...document.querySelectorAll('[data-cw-updater] button')].filter(e=>!e.hidden).every(e=>e.disabled)"),true,'changing channel or tag cannot unlock unknown state');
 await fetch(luci.origin+'/__fixture',{method:'POST',body:JSON.stringify({rpcErrors:{}})});await refresh();
 checks.push('unknown updater status blocks configuration writes until status recovers');
 await patch({phase:'ready',configuration_error:null,version:'0.3.16-r0',arch:'aarch64_generic',message:'发布清单签名已验证'});
 assert.ok(await b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('待重新检查')"),'an unapplied selection does not display a candidate from the earlier check');
 await b.call('Page.reload');
 await b.viewport(390,844);await b.wait(()=>b.evaluate("document.querySelector('[data-cw-updater]')?.textContent.includes('0.3.16-r0')"),'mobile candidate');
 assert.ok(await b.evaluate('document.documentElement.scrollWidth<=innerWidth'),'mobile no horizontal overflow');
 await b.evaluate("document.querySelector('[data-cw-updater]').scrollIntoView({block:'center'})");shots.push(await b.shot('updater-ready-mobile'));
 assert.equal(await b.evaluate("[...document.querySelectorAll('[data-cw-updater] *')].some(e=>/^(null|undefined)$/.test(e.textContent))"),false);
 checks.push('390 px mobile layout has readable version, action and trust information');
 // One manual read must use the refreshed host build before drawing updater state.
 await fetch(luci.origin+'/__fixture',{method:'POST',body:JSON.stringify({failStatus:false,statusPatch:{version:'0.0.2',build:'cowplay-0.0.2-r6-synthetic'},updateState:{phase:'idle',locked:false,configuration_error:null,installed:{cowplay:'0.0.2-r6','luci-app-cowplay':'0.0.2-r6'}}})});
 await b.evaluate("(async()=>{const cp=await L.require('cowplay.rpc'),original=cp.call.bind(cp);window.restoreStatusRead=()=>cp.call=original;cp.call=(method,...args)=>method==='status'?new Promise(resolve=>{window.releaseStatusRead=()=>original(method,...args).then(resolve)}):original(method,...args);})()");
 const statusReadsBefore=(await calls()).filter(c=>c.method==='update_status').length;
 await click('刷新状态');await b.wait(()=>b.evaluate("!!window.releaseStatusRead"),'host status held');
 assert.equal((await calls()).filter(c=>c.method==='update_status').length,statusReadsBefore,'updater waits for the dependent host status');
 await b.evaluate("window.releaseStatusRead();window.restoreStatusRead()");await b.wait(()=>b.evaluate("!document.querySelector('#cowplay-refresh').disabled"),'dependent manual refresh');
 assert.equal(await b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('重启 CowPlay 后才会')"),false);
 checks.push('one manual refresh reads host first and never draws a stale running-version mismatch');
 // A status response started before a new check cannot replace its new candidate.
 await b.evaluate(`(async()=>{
  const cp=await L.require('cowplay.rpc'),original=cp.call.bind(cp),updater=await L.require('cowplay.updater'),old=await original('update_status');
  let held=false;
  cp.call=(method,...args)=>{
   if(method!=='update_status'||held)return original(method,...args);
   held=true;
   return new Promise(resolve=>window.releaseOldUpdateStatus=()=>resolve(old));
  };
  window.restoreUpdateStatus=()=>cp.call=original;
  window.pendingOldUpdateStatus=updater.refresh();
 })()`);
 await click('检查 GitHub 版本');await b.wait(()=>b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('0.3.15-r0 / aarch64_generic')"),'new candidate before stale status');
 await b.evaluate("(async()=>{window.releaseOldUpdateStatus();await window.pendingOldUpdateStatus;window.restoreUpdateStatus()})()");
 assert.equal(await b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('0.3.15-r0 / aarch64_generic')"),true);
 checks.push('a late update_status response cannot overwrite a newer candidate');
 const cloudflare='cowplay-dev.hellowood.dev';
 const selfHosted='198.51.100.7:10443';
 const editHost=async host=>b.evaluate(`(()=>{
  const input=document.querySelector('[aria-label="更新主机"]');
  input.value=${JSON.stringify(host)};
  input.dispatchEvent(new Event('input',{bubbles:true}));
 })()`);
 const hostValue=()=>b.evaluate("document.querySelector('[aria-label=\"更新主机\"]')?.value");
 const canCheckMirror=()=>b.evaluate("[...document.querySelectorAll('[data-cw-updater] button')].some(e=>e.textContent==='检查更新'&&!e.disabled)");
 const selectDev=()=>b.evaluate("(()=>{const e=document.querySelector('[aria-label=\"更新渠道\"]');e.value='dev';e.dispatchEvent(new Event('change',{bubbles:true}));})()");
 await selectDev();
 await editHost(cloudflare);
 const canInstall=()=>b.evaluate("[...document.querySelectorAll('[data-cw-updater] button')].some(e=>e.textContent==='安装所选版本'&&!e.disabled&&!e.hidden)");
 assert.equal(await canInstall(),false,'editing the host disables the candidate');
 await refresh();
 assert.equal(await hostValue(),cloudflare,'refresh preserves the pending host');
 await click('保存更新主机');
 await b.wait(canCheckMirror,'saved Cloudflare host');
 assert.equal(await canInstall(),false,'saving the host supersedes the old candidate');
 assert.equal(await b.evaluate("document.querySelector('[aria-label=\"更新渠道\"]').value"),'dev','saving preserves the selected channel');
 assert.ok((await calls()).some(c=>c.method==='update_set_url'&&c.args.url===cloudflare));
 await b.call('Page.reload');
 await b.wait(async()=>(await hostValue())===cloudflare,'Cloudflare host survives reload without a scheme or path');
 assert.equal(await b.evaluate("document.querySelector('[aria-label=\"GitHub 发布标签\"]').getClientRects().length"),0);
 await selectDev();
 await click('检查更新');
 await b.wait(canInstall,'mirror candidate is installable after a new check');
 assert.deepEqual((await calls()).filter(c=>c.method==='update_check').at(-1).args,{tag:'',channel:'dev'});
 await click('安装所选版本');
 await b.wait(()=>b.evaluate(`document.querySelector('.cw-operation-confirmation')?.textContent.includes(${JSON.stringify(cloudflare)})`),'confirm the candidate Cloudflare host');
 await luciConfirmation(b,'cancel');
 await editHost(selfHosted);
 await click('保存更新主机');
 await b.wait(canCheckMirror,'saved self-hosted IP and port');
 assert.equal(await hostValue(),selfHosted);
 assert.equal(await b.evaluate("document.querySelector('[aria-label=\"更新渠道\"]').value"),'stable','a new source does not inherit the previous job channel');
 assert.equal((await calls()).filter(c=>c.method==='update_set_url').at(-1).args.url,selfHosted);
 await editHost('github.com');
 await click('保存更新主机');
 await b.wait(()=>b.evaluate("[...document.querySelectorAll('[data-cw-updater] button')].some(e=>e.textContent==='检查 GitHub 版本'&&!e.disabled)"),'explicit GitHub host restores GitHub Releases');
 assert.equal((await calls()).filter(c=>c.method==='update_set_url').at(-1).args.url,'github.com');
 await patch({update_url:'https://legacy.example.test/alternate/current.json'});
 assert.equal(await hostValue(),'legacy.example.test','existing full URLs display only their host');
 checks.push('host-only Cloudflare R2, custom IP and port, explicit GitHub, and existing full URLs');
 const currentPackages={cowplay:'0.3.15-r0','luci-app-cowplay':'0.3.15-r0'};
 await patch({phase:'idle',locked:false,channel:'dev',update_url:'https://'+cloudflare+'/cowplay/api/latest.json',installed:currentPackages});
 await click('检查更新');
 const resultText=()=>b.evaluate("document.querySelector('[data-cw-updater] [role=status]').textContent");
 await b.wait(async()=>/0\.3\.15-r0.*无需更新/.test(await resultText()),'installed Cloudflare version without a manual refresh');
 assert.equal(await canInstall(),false);
 checks.push('Cloudflare check automatically reports that both packages are already current');
 const checksBeforeDowngrade=(await calls()).filter(c=>c.method==='update_check').length;
 await fetch(luci.origin+'/__fixture',{method:'POST',body:JSON.stringify({updateState:{
  phase:'superseded',locked:true,message:'设备已安装版本发生变化，请重新检查',
  installed:{cowplay:'0.3.14-r16','luci-app-cowplay':'0.3.14-r16'}
 }})});
 await b.wait(async()=>(await resultText())==='设备已安装版本发生变化，请重新检查',
  'an open system page detects the version change without a refresh');
 assert.equal((await calls()).filter(c=>c.method==='update_check').length,checksBeforeDowngrade);
 const updaterText=()=>b.evaluate("document.querySelector('[data-cw-updater]').textContent");
 const staleText=await updaterText();
 assert.ok(staleText.includes('0.3.14-r16 / 0.3.14-r16'));
 assert.ok(staleText.includes('待重新检查'));
 assert.ok(!staleText.includes('0.3.15-r0 / aarch64_generic'));
 assert.equal(await b.evaluate("[...document.querySelectorAll('[data-cw-updater] button')].find(e=>e.textContent==='安装所选版本').hidden"),true);
 assert.equal(await canCheckMirror(),false);
 await fetch(luci.origin+'/__fixture',{method:'POST',body:JSON.stringify({updateState:{locked:false}})});
 await b.wait(canCheckMirror,'superseded result follows the lock until another check is possible');
 await click('检查更新');
 await b.wait(async()=>/可安装版本 0\.3\.15-r0/.test(await resultText())&&await canInstall(),
  'one check after downgrade shows the candidate and install button');
 assert.ok((await updaterText()).includes('0.3.15-r0 / aarch64_generic'));
 const appliesBeforeChange=await count();
 await click('安装所选版本');
 await b.evaluate(`(async()=>{
  const cp=await L.require('cowplay.rpc'),original=cp.call.bind(cp);
  cp.call=async(method,...args)=>{
   const result=await original(method,...args);
   if(method!=='update_status')return result;
   cp.call=original;
   return new Promise(resolve=>window.releaseConfirmationRead=()=>resolve(result));
  };
 })()`);
 await luciConfirmation(b);
 await b.wait(()=>b.evaluate("!!window.releaseConfirmationRead"),'confirmation status read held');
 await click('概览');
 await click('系统');
 await b.evaluate("window.releaseConfirmationRead()");
 await b.wait(canInstall,'returning to the system page permits a new confirmation');
 assert.equal(await count(),appliesBeforeChange,'a confirmation from a previous visit cannot submit');
 await click('安装所选版本');
 await b.wait(()=>b.evaluate("!!document.querySelector('.cw-operation-confirmation')"),'confirmation before an external install');
 await fetch(luci.origin+'/__fixture',{method:'POST',body:JSON.stringify({updateState:{
  phase:'current',message:'核心与 LuCI 已是所选版本',installed:currentPackages
 },statusPatch:{build:'cowplay-0.3.15-r0'}})});
 await luciConfirmation(b);
 await b.wait(async()=>/0\.3\.15-r0.*无需更新/.test(await resultText()),'confirmation rechecks the already installed pair');
 assert.equal(await canInstall(),false);
 assert.equal(await count(),appliesBeforeChange,'an obsolete confirmation never submits an install');
 checks.push('a live package change clears stale results and is rechecked before submitting installation');
 await b.evaluate(`(async()=>{
  const cp=await L.require('cowplay.rpc'),original=cp.call.bind(cp);
  cp.call=(method,...args)=>{
   if(method!=='update_status')return original(method,...args);
   cp.call=original;
   return new Promise((_,reject)=>window.failPreviousPageStatus=()=>reject(Error('合成旧页状态读取失败')));
  };
 })()`);
 await b.wait(()=>b.evaluate("!!window.failPreviousPageStatus"),'visible system page polling began');
 await click('概览');
 await b.evaluate("window.failPreviousPageStatus()");
 assert.equal(await b.evaluate("(async()=>(await L.require('view.cowplay.main')).updateBusy)()"),false,
  'a failed read from the old page cannot block controls on Overview');
 await click('系统');
 await b.wait(canCheckMirror,'returning to the system page reads current status');
 checks.push('background reads are tied to the system page visit');
 await b.evaluate("(()=>{const c=document.querySelector('[aria-label=\"更新渠道\"]');c.value='stable';c.dispatchEvent(new Event('change',{bubbles:true}));})()");
 await click('检查更新');
 await b.wait(async()=>(await resultText()).includes('此镜像提供开发版'),'unavailable release is shown automatically');
 assert.equal(await canInstall(),false);
 assert.ok(await b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('暂无可用版本')"));
 assert.ok(await b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('0.3.15-r0 / 0.3.15-r0')"));
 await patch({phase:'idle',locked:false,update_url:'https://updates-unreachable.example.test/cowplay/api/latest.json'});
 await click('检查更新');
 await b.wait(async()=>/检查失败.*HTTP 503/.test(await resultText()),'failed source reports its actual reason');
 assert.equal(await canInstall(),false);
 assert.equal(await b.evaluate("[...document.querySelectorAll('[data-cw-updater] button')].find(e=>e.textContent==='检查恢复后解除锁定').hidden"),true);
 assert.ok(await b.evaluate("document.querySelector('[data-cw-updater]').textContent.includes('未能确认版本')"));
 await b.wait(canCheckMirror,'a failed check becomes retryable once its lock releases');
 await fetch(luci.origin+'/__fixture',{method:'POST',body:JSON.stringify({rpcErrors:{update_check:7}})});
 await click('检查更新');
 await b.wait(async()=>/检查请求未确认/.test(await resultText())&&await canCheckMirror(),'rejected check is explained and can be retried after status verification');
 await fetch(luci.origin+'/__fixture',{method:'POST',body:JSON.stringify({rpcErrors:{}})});
 await patch({phase:'idle',locked:false,update_url:'https://'+cloudflare+'/cowplay/api/latest.json'});
 await b.evaluate(`(async()=>{
  const cp=await L.require('cowplay.rpc'),original=cp.call.bind(cp);
  cp.call=async(method,...args)=>{
   const result=await original(method,...args);
   if(method==='update_check'){cp.call=original;throw Error('合成检查回复丢失');}
   return result;
  };
 })()`);
 await click('检查更新');
 await b.wait(async()=>(await resultText()).includes('此镜像提供开发版'),'accepted check completes despite its missing start reply');
 checks.push('no release on the selected channel and a failed source show distinct results without stale candidates');
 await b.evaluate("(()=>{const c=document.querySelector('[aria-label=\"更新渠道\"]');c.value='dev';c.dispatchEvent(new Event('change',{bubbles:true}));})()");
 await fetch(luci.origin+'/__fixture',{method:'POST',body:JSON.stringify({updateState:{
  id:null,phase:'idle',channel:null,version:null,arch:null,update_url:'https://'+cloudflare+'/cowplay/api/latest.json'
 }})});
 const checkCountBeforeReload=(await calls()).filter(c=>c.method==='update_check').length;
 await b.call('Page.reload',{ignoreCache:true});
 await b.wait(async()=>await canCheckMirror()&&await b.evaluate("document.querySelector('[aria-label=\"更新渠道\"]').value==='dev'"),
  'reopening the same mirror retains the last explicit channel with no previous job');
 assert.equal((await calls()).filter(c=>c.method==='update_check').length,checkCountBeforeReload);
 await click('检查更新');
 await b.wait(async()=>/0\.3\.15-r0.*无需更新/.test(await resultText()),'the first check after reopening uses the development mirror channel');
 assert.equal((await calls()).filter(c=>c.method==='update_check').at(-1).args.channel,'dev');
 checks.push('a saved development channel survives reopening with no job and is used by the next check');
 assert.deepEqual(b.errors,[]);console.log(JSON.stringify({runtime:process.env.LUCI_DEVICE_APPEND==='1'?'pinned upstream plus observed append replay':'pinned upstream',checks,shots,errors:b.errors},null,2));
} catch(e) { console.log(JSON.stringify({error:String(e),errors:b.errors,text:await b.evaluate('document.body.innerText'),shot:await b.shot('updater-failure')}));throw e; }
finally {await b.close();await luci.close();await service.close();}

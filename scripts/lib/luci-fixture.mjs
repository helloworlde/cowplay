// Real upstream LuCI JS against synthetic ubus. Never accesses a router.
import fs from 'node:fs';import http from 'node:http';import path from 'node:path';

export async function startLuciFixture(runtime,uiOrigin,{deviceAppend=false,readOnly=false,darkMode=false}={}) {
for(const name of ['luci.js','cbi.js','rpc.js','ui.js','uci.js','form.js','validation.js','fs.js','themes/bootstrap.css'])if(!fs.existsSync(path.join(runtime,name)))throw Error('Missing official LuCI runtime: '+name);
// Replay the F50 dom.append behavior observed on 2026-11-09; this is not a device runtime dump.
// The pinned upstream version checks children[i], while that device checked the array itself.
let deviceLuci;
if(deviceAppend){const source=fs.readFileSync(path.join(runtime,'luci.js'),'utf8'),check='else if (children[i] !== null && children[i] !== undefined)';if(source.split(check).length!==2)throw Error('Device append replay requires the documented pinned upstream LuCI source');deviceLuci=source.replace(check,'else if (children !== null && children !== undefined)');}
const resources=runtime,app=path.resolve(import.meta.dirname,'../../luci-app-cowplay/htdocs/luci-static/resources');
const acl=JSON.parse(fs.readFileSync(path.resolve(import.meta.dirname,'../../luci-app-cowplay/root/usr/share/rpcd/acl.d/luci-app-cowplay.json'),'utf8'))['luci-app-cowplay'];
const config={cowplay:{main:{'.name':'main','.type':'cowplay','.anonymous':false,'.index':0,enabled:'1',port:'18443',max_res:'1080p',max_fps:'60',bitrate:'auto',stall_ms:'2000',retries:'3',stall_card:'1',token_required:'1',token_remember:'forever',ask_when_multi:'1',ask_timeout:'5',wifi_iface:'default_radio1',domain:'car.example.test',ddns_enabled:'0',ddns_provider:'cloudflare',ddns_interval:'10',ddns_staging:'1',log_level:'info',log_store:'ram',log_syslog:'1'},screen:{'.name':'screen','.type':'defaults','.anonymous':false,'.index':1,quality:'auto',call:'bt',rail_side:'left'}},wireless:{radio1:{'.name':'radio1','.type':'wifi-device','.anonymous':false,'.index':0,type:'mac80211',channel:'149',htmode:'VHT80'},default_radio1:{'.name':'default_radio1','.type':'wifi-iface','.anonymous':false,'.index':1,device:'radio1',mode:'ap',ssid:'CowPlay-Test',key:'synthetic-only-password',encryption:'psk2'}},luci:{main:{'.name':'main','.type':'core',lang:'zh_cn'}}};
config.cowplay.main.log_keep='7';config.cowplay.main.auto_downgrade='0';
config.cowplay.main.log_usb_path='/mnt/synthetic/cowplay-logs';
config.wireless.default_radio1.network='lan';
config.network={lan:{'.name':'lan','.type':'interface',ipaddr:'192.0.2.1',netmask:'255.255.255.0'}};
let processPid=1234,reloadRequiresRestart=false,accessCode='123456';
let statusPatch={},statsPatch={};
let rpcErrors={}, emptyReplies={}, connectionCheck=null, portBusy=false, networkOrigin=null, builtinDdns=false, wifiStatus=null,backgroundViewer=false,legacyMetricGroups=false;
let updateState={phase:'idle',repository:'example/cowplay',installed:{cowplay:'0.3.14-r16','luci-app-cowplay':'0.3.14-r16'}},updateSequence=0,pendingUpdateStates=[];
let takeoverJob=null,takeoverNumber=0,takeoverOutcome='complete',takeoverCommitError=null;
let calls=[],failStatus=false,serviceEnabled=false,retentionSupport=true,autoFpsSupport=true,automaticFpsLimit=null,identityPending=false;config.wireless.other_ap={'.name':'other_ap','.type':'wifi-iface','.anonymous':false,'.index':2,device:'radio1',mode:'ap',ssid:'Other-Test',key:'synthetic-other-password',encryption:'psk2'};
const fetchApi=async path=>fetch(uiOrigin+'/api/'+path).then(r=>r.json());
async function rpc(m){if(m.method==='list')return {jsonrpc:'2.0',id:m.id,result:{}};const [,object,method,args={}]=m.params;calls.push({object,method,args});let r={};
 if(readOnly&&object==='cowplay'&&!acl.read.ubus.cowplay.includes(method))return {jsonrpc:'2.0',id:m.id,result:[6]};
 if(readOnly&&object==='uci'&&method==='get'&&args.config!=='luci'&&!acl.read.uci.includes(args.config))return {jsonrpc:'2.0',id:m.id,result:[6]};
 if(object==='session')r={access:!readOnly||args.function!=='write'};
 if(object==='luci'&&method==='getFeatures')r={};
 if(object==='file'&&method==='list')r={entries:[]};
 if(object==='uci'){if(method==='get')r={values:config[args.config]??{}};if(method==='changes')r={changes:{}};if(method==='set'){Object.assign(config[args.config][args.section],args.values);r={};}if(method==='apply'||method==='confirm')r=0;}
 if(object==='cowplay'){if(rpcErrors[method])return {jsonrpc:'2.0',id:m.id,result:[rpcErrors[method]]};if(emptyReplies[method])return {jsonrpc:'2.0',id:m.id,result:[0,{}]};if(failStatus&&method==='status')return {jsonrpc:'2.0',id:m.id,result:[0,{error:'合成服务已停止'}]};
 const s=await fetchApi('state'),context={session:s.session?.id??null,viewer:s.viewer?.id??null,phone:s.current_phone??null,epoch:0};
 if(method==='tesla_status')r={configured:false,enabled:false,key_ready:false,phase:'unconfigured',pairing:'idle',vehicle:{connected:false,values:{},telemetry:{}},climate:{},ultra:{}};
 if(method==='update_status'){
  r={...updateState};
  if(pendingUpdateStates.length)updateState=pendingUpdateStates.shift();
 }
 if(method==='update_set_url'){
  if(updateState.locked)r={error:'已有更新任务'};
  else{
   const host=args.url.trim();
   const endpoint=host?new URL(host.includes('://')?host:'https://'+host):null;
   let updateUrl=null;
   if(endpoint&&(!['github.com','www.github.com','api.github.com'].includes(endpoint.host)||endpoint.pathname!=='/')){
    if(endpoint.pathname==='/')endpoint.pathname='/cowplay/api/latest.json';
    updateUrl=endpoint.href;
   }
   updateState={...updateState,update_url:updateUrl,source_changed:true,phase:'superseded',message:'更新主机已修改，请重新检查版本'};
   r={...updateState};
  }
 }
 if(method==='update_check'){
  const version='0.3.15-r0';
  const current=['cowplay','luci-app-cowplay'].every(name=>updateState.installed?.[name]===version);
  updateState={...updateState,id:'synthetic-release-'+(++updateSequence),phase:'checking',version:null,arch:null,tag:args.tag,channel:args.channel||'stable',source_changed:false,candidate_url:args.tag?null:updateState.update_url,message:'正在检查发布版本和清单签名',locked:true};
  r={...updateState,installed:{}};
  pendingUpdateStates=[{...updateState,phase:current?'current':'ready',version,arch:'aarch64_generic',tag:args.tag||'v0.3.15',message:current?'核心与 LuCI 已是所选版本':'发布清单签名已验证；安装前仍须下载并验证两个 APK',locked:false}];
  if(updateState.update_url==='https://cowplay-dev.hellowood.dev/cowplay/api/latest.json'&&args.channel==='stable'){
   pendingUpdateStates=[{...updateState,phase:'unavailable',message:'此镜像提供开发版，请选择开发版后重新检查',locked:false}];
  }
  if(updateState.update_url==='https://updates-unreachable.example.test/cowplay/api/latest.json'){
   const failed={...updateState,phase:'failed',message:'更新源 HTTP 503；请检查地址和发布状态'};
   pendingUpdateStates=[failed,{...failed,locked:false}];
  }
 }
 if(method==='update_apply'){if(args.id!==updateState.id)r={error:'任务已变化'};else{updateState={...updateState,phase:'installing',locked:true,message:'正在安装两个软件包；请勿断电或操作服务'};r={...updateState};}}
 if(method==='update_prepare'){updateState={...updateState,phase:'complete',locked:false,message:'已准备系统升级恢复缓存',system_upgrade:{prepared:true,blocked:false}};r={...updateState};}
 if(method==='update_acknowledge'){updateState={...updateState,phase:'acknowledged',locked:false,message:'已确认人工检查；备份和任务记录保留'};r={...updateState};}
 if(method==='service_info')r={enabled:serviceEnabled};if(method==='service'){if(args.action==='enable')serviceEnabled=true;if(args.action==='disable')serviceEnabled=false;r={ok:true};}if(method==='cert')r={days:s.network.cert_days??81,chain:2,subject:['car.example.test'],rollback:false,domain:'car.example.test',dns_provider:'cloudflare',token_set:false,task:{}};if(method==='status')r={...s,identity_backed_up:false,stats:await fetchApi('stats'),phone:s.phones?.find(p=>p.current)??null,verdict:(await fetchApi('diag')).verdict,problems:0,sessions:s.session?[s.session]:[],pid:processPid};
 if(method==='status'){r.identity={loaded:true,pending_restart:identityPending};r.network={...r.network,ddns:{...r.network.ddns,enabled:builtinDdns}};if(networkOrigin)r.network.origin=networkOrigin;r.context=context;r.log_retention_supported=retentionSupport;r.auto_fps_supported=autoFpsSupport;r.automatic_fps_limit=automaticFpsLimit;if(automaticFpsLimit===30){r.spec={...r.spec,fps:30};if(r.display_limits)r.display_limits.requested=r.spec;}}
 const certMetadata={subject:'CN=car.example.test',issuer:'CN=Synthetic Test CA',serial:'01:02:03',sha256:Array(32).fill('11').join(':'),not_before_ms:Date.now()-86400000,not_after_ms:Date.now()+81*86400000,date_valid:true,chain_count:2,dns_names:['car.example.test'],source:'running_certificate_snapshot'};
 if(method==='cert'){r.details=certMetadata;r.carplay={...certMetadata,subject:'CN=Synthetic CarPlay Accessory',sha256:Array(32).fill('22').join(':'),chain_count:1};r.pending_carplay=identityPending?{...r.carplay,subject:'CN=Synthetic Pending Accessory',sha256:Array(32).fill('33').join(':'),source:'saved_pending_restart'}:null;}
 if(method==='certificate_export')r={name:args.kind==='tls'?'cowplay-tls-public.pem':'cowplay-carplay-public.pem',pem:'-----BEGIN CERTIFICATE-----\nSYNTHETIC-PUBLIC-CERTIFICATE-ONLY\n-----END CERTIFICATE-----\n',contains_private_key:false};
 if(method==='config_import'){const fps=/option max_fps ['"]?(30|60)/.exec(args.text??'');if(fps)config.cowplay.main.max_fps=fps[1];r={ok:true};}
 if(method==='config_export')r={text:Object.values(config.cowplay).map(s=>'config '+s['.type']+' '+s['.name']+'\n'+Object.entries(s).filter(([k])=>!k.startsWith('.')).map(([k,v])=>' option '+k+' '+JSON.stringify(v)).join('\n')).join('\n')};
 if(method==='factory_reset'){config.cowplay.main.max_fps='60';r={ok:true};}
 if(method==='phones')r={phones:s.phones,preferred:s.phones?.find(p=>p.preferred)?.id,ask_when_multi:true,ask_timeout:5,pairing:s.pairing};
 if(method==='screens')r={screens:s.screens};
 if(method==='network_info')r={ssid:'CowPlay-Test',channel:'149',htmode:'VHT80',interfaces:[{name:'lan',addresses:['192.0.2.1'],netmask:'255.255.255.0'}]};
 if(method==='diag'){r={diag:await fetchApi('diag'),stats:await fetchApi('stats'),context};if(wifiStatus){r.stats.phone={...r.stats.phone,wifi_status:wifiStatus};r.diag.checks=r.diag.checks.map(c=>c.group==='F50 ⟷ iPhone'?{...c,known:false,value:null,text:'—'}:c);}}
 if(method==='diag'&&backgroundViewer){r.stats.car={...r.stats.car,visible:false};r.diag.checks=r.diag.checks.map(c=>c.group==='车机 ⟷ F50'?{...c,known:false,value:null,text:'—'}:c);}
 if(method==='diag'&&!legacyMetricGroups)r.diag.checks=r.diag.checks.map(c=>({...c,group:({'车机 ⟷ F50':'车机 ⟷ 接收端','F50 ⟷ iPhone':'接收端 ⟷ iPhone','F50':'接收端'})[c.group]||c.group}));
 if(method==='proc')r={process:{pid:1234,binary:'/usr/bin/cowplay'},config:'config cowplay main\n option port 18443',system:{openwrt:'OpenWrt 测试',kernel:'5.4 · 合成',arch:'aarch64',bluez:'BlueZ 5.83'}};
 if(method==='proc'){r.process.ports=[{port:'192.0.2.1:18443',use:'网页与查看通道',transport:'TCP / HTTPS / WebSocket',activity:'查看通道已连接'},{port:'192.0.2.1:7000',use:'iPhone 控制通道',transport:'TCP / CarPlay',activity:'手机控制会话已连接'},{port:'5353',use:'局域网发现声明',transport:'UDP / mDNS',activity:'实际发现可达性未测量'}];}
 if(method==='timeline')r={scope:args.scope||'current',session:s.session,events:s.session||args.scope==='all'?[{kind:'info',msg:'合成连接测试',detail:'仅验证时间线呈现',ts_ms:Date.now()}]:[],context};
 if(method==='logs'){const entries=[{seq:2,ts_ms:Date.now(),level:'WARN',module:'bt',msg:'合成蓝牙警告'},{seq:1,ts_ms:Date.now()-1000,level:'INFO',module:'web',msg:'合成日志 · 仅验证 LuCI UI'}].filter(e=>(!args.module||e.module===args.module)&&(!args.level||args.level==='info'||args.level==='warn'&&e.level==='WARN'||args.level==='error'&&e.level==='ERROR'));r={entries,lines:entries.map(e=>e.level+' '+e.module+' '+e.msg+'\n'),total:2,matched:entries.length};}
 if(method==='logs'){r.memory={bytes:123456,cap_bytes:4194304,evicted:3};r.storage={active:true,file_limit_bytes:33554432,archive_limit_bytes:134217728,queue_capacity_lines:4096,queue_dropped:1,failures:0};r.retention_days=7;r.persistent_enabled=true;r.source='current_process_ram';r.limit=150;}
 if(method==='logs_export')r={text:'CowPlay 运行日志\n=== 当前进程内存日志 ===\n00:00:01.000 WARN bt synthetic reconnect failed\n=== 已保留磁盘日志 ===\n00:00:00.000 ERROR video synthetic header timeout\n本次仅包含最近记录，较早日志已截断。\n'};
 if(method==='token')r={token:accessCode,mode:accessCode?'code':'open'};
 if(method==='token_set'){if(/^\d{6}$/.test(args.token)){accessCode=args.token;r={ok:true};}else r={error:'请输入六位数字访问码'};}
 if(method==='token_disable'){accessCode='';r={ok:true};}
 if(method==='token_reset'){accessCode='654321';r={token:accessCode,mode:accessCode?'code':'open'};}
 if(method==='reload'){builtinDdns=config.cowplay.main.ddns_enabled==='1'&&config.cowplay.main.ddns_mode!=='luci';r={ok:true,restart_required:reloadRequiresRestart};}
 if(method==='selftest'){r={...await fetchApi('selftest/segments'),context,context_current:true,ts_ms:Date.now()};r.steps=r.steps.map(v=>({...v,state:v.ok?'ok':'unknown'}));connectionCheck=r;}
 if(method==='bundle')r={kind:'cowplay-diagnostics',generated_ms:Date.now(),metrics:await fetchApi('stats'),context,connection_check:connectionCheck,logs:'synthetic only'};
 if(method==='network_check')r={ok:true,port:args.port,available:!(portBusy&&args.port===443),owners:portBusy&&args.port===443?[{pid:4242,process:'uhttpd',service:'uhttpd',addresses:['0.0.0.0:443']}]:[],can_takeover:true,management_port:8443,fingerprint:'synthetic-port-owner-v1'};
 if(method==='network_prepare'){
  if(args.fingerprint!=='synthetic-port-owner-v1')r={error:'占用情况已变化，请重新确认'};
  else{takeoverJob={id:'takeover-synthetic-'+(++takeoverNumber),phase:'prepared',message:'等待应用配置',port:args.port,management_scheme:args.management_scheme,management_port:args.management_scheme==='https'&&args.management_port===args.port?8443:args.management_port,original_management_port:args.management_port};r={...takeoverJob};}
 }
 if(method==='network_commit'){if(takeoverCommitError)r={error:takeoverCommitError};else{takeoverJob.phase='await_management';takeoverJob.message='等待浏览器确认管理入口';r={...takeoverJob};}}
 if(method==='network_status'){
  if(!takeoverJob||!args.id&&['complete','rolled_back','cancelled'].includes(takeoverJob.phase))r={phase:'idle'};
  else{if(takeoverJob.phase==='starting'){takeoverJob.phase=takeoverOutcome;takeoverJob.message=takeoverOutcome==='complete'?'CowPlay 已接管 443，HTTPS 验证通过':'合成接管失败；已恢复原配置与服务';if(takeoverOutcome!=='complete')config.cowplay.main.port='18443';else portBusy=false;}r={...takeoverJob};}
 }
 if(method==='network_confirm'){if(args.management_scheme!==takeoverJob.management_scheme||args.management_port!==takeoverJob.management_port)r={error:'请从新的管理入口确认'};else{takeoverJob.phase='starting';takeoverJob.message='正在验证 CowPlay HTTPS';r={ok:true};}}
 if(method==='network_cancel'||method==='network_recover'){takeoverJob.phase=method==='network_cancel'?'cancelled':'rolled_back';takeoverJob.message='已撤销未完成的端口配置';config.cowplay.main.port='18443';r={...takeoverJob};}
 if(method==='mfi_upload'){identityPending=true;r={ok:true,restart_required:true};}
 if(method==='cert_upload'||method==='ddns_token')r={ok:true};
 if(method==='cert_renew')r={accepted:true};
 if(method==='cmd'||method==='client_remove')r={ok:true};
 }
 if(object==='cowplay'&&(method==='status'||method==='diag'))r.stats={...r.stats,...statsPatch};
 if(object==='cowplay'&&method==='status')Object.assign(r,statusPatch);
 return {jsonrpc:'2.0',id:m.id,result:[0,r]};}
const env={scriptname:'/cgi-bin/luci',pathinfo:'/admin/services/cowplay',requestpath:['admin','services','cowplay'],resource:'/luci-static/resources',ubuspath:'/ubus/',sessionid:'a'.repeat(32),token:'synthetic-token',documentroot:'/www',nodespec:{satisfied:true,readonly:readOnly},apply_rollback:90,apply_holdoff:1,apply_timeout:5,apply_display:1,pollinterval:5};
const html=(tesla=false)=>`<!doctype html><html lang="zh-CN" data-darkmode="${darkMode}"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>CowPlay · LuCI 合成验证</title><link id="luci-theme" rel="stylesheet" href="/themes/${process.env.LUCI_THEME_CSS ? 'selected' : 'bootstrap'}.css"><style>.hostbar{display:flex;align-items:center;gap:1.5em;padding:1em 2em;flex-wrap:wrap}#maincontent{padding:1.5em;max-width:100%}#view{min-width:0}#modal_overlay{position:fixed;inset:0}.modal{max-width:600px;margin:10vh auto;padding:24px}#view>.cbi-page-actions{margin-top:1.5em}</style><script>window._=s=>s;window.N_=(s,p,n)=>n===1?s:p;window.cbi_init=()=>{};</script><script src="/luci-static/resources/cbi.js"></script><script src="/luci-static/resources/luci.js"></script><script>window.L=new LuCI(${JSON.stringify(tesla ? {...env,pathinfo:'/admin/services/cowplay/tesla',requestpath:['admin','services','cowplay','tesla']} : env)});L.require('view.cowplay.${tesla ? 'tesla' : 'main'}');</script></head><body><div class="hostbar"><strong>OpenWrt</strong><span>LuCI 主题兼容验证</span><span style="flex:1"></span><span>合成环境 · 未连接 F50</span></div><main id="maincontent"><div id="view"></div></main></body></html>`;
const server=http.createServer(async(req,res)=>{try{const u=new URL(req.url,'http://localhost');if(u.pathname==='/cgi-bin/cowplay-key-download'){const body=Buffer.concat(await Array.fromAsync(req)).toString(),form=new URLSearchParams(body),kind=form.get('kind');if(req.method!=='POST'||req.headers.origin!=='http://'+req.headers.host||form.get('sessionid')!=='a'.repeat(32)||readOnly){res.writeHead(403,{'Content-Type':'text/plain'});return res.end('synthetic session or origin rejected');}calls.push({object:'private-key-cgi',method:'download',args:{kind},cookiePresent:!!req.headers.cookie});res.writeHead(200,{'Content-Type':'application/octet-stream','Cache-Control':'no-store','Content-Disposition':'attachment; filename="'+(kind==='tls'?'cowplay-tls-private.pem':'cowplay-carplay-private.pk8')+'"'});return res.end('SYNTHETIC-PRIVATE-KEY-'+kind);}if(u.pathname==='/__fixture'){const b=JSON.parse(Buffer.concat(await Array.fromAsync(req)).toString());if(b.statusPatch)statusPatch=b.statusPatch;if(b.statsPatch)statsPatch=b.statsPatch;if(b.updateState!==undefined)updateState={...updateState,...b.updateState};if(b.takeoverReset)takeoverJob=null;if(b.takeoverOutcome!==undefined)takeoverOutcome=b.takeoverOutcome;if(b.takeoverCommitError!==undefined)takeoverCommitError=b.takeoverCommitError;if(b.wifiStatus!==undefined)wifiStatus=b.wifiStatus;if(b.backgroundViewer!==undefined)backgroundViewer=b.backgroundViewer;if(b.legacyMetricGroups!==undefined)legacyMetricGroups=b.legacyMetricGroups;if(b.processPid!==undefined)processPid=b.processPid;if(b.reloadRequiresRestart!==undefined)reloadRequiresRestart=b.reloadRequiresRestart;if(b.maxFps!==undefined)config.cowplay.main.max_fps=b.maxFps;if(b.maxRes!==undefined)config.cowplay.main.max_res=b.maxRes;if(b.builtinDdns!==undefined){builtinDdns=b.builtinDdns;config.cowplay.main.ddns_enabled=b.builtinDdns?'1':'0';config.cowplay.main.ddns_mode=b.builtinDdns?'builtin':'luci';}if(b.networkOrigin!==undefined)networkOrigin=b.networkOrigin;if(b.rpcErrors!==undefined)rpcErrors=b.rpcErrors;if(b.emptyReplies!==undefined)emptyReplies=b.emptyReplies;if(b.domain!==undefined)config.cowplay.main.domain=b.domain;if(b.portBusy!==undefined)portBusy=b.portBusy;if(b.failStatus!==undefined)failStatus=b.failStatus;if(b.retentionSupport!==undefined)retentionSupport=b.retentionSupport;if(b.autoFpsSupport!==undefined)autoFpsSupport=b.autoFpsSupport;if(b.automaticFpsLimit!==undefined)automaticFpsLimit=b.automaticFpsLimit;res.setHeader('Content-Type','application/json');return res.end('{}');}if(u.pathname==='/__calls'){res.setHeader('Content-Type','application/json');return res.end(JSON.stringify(calls));}if(u.pathname.startsWith('/ubus')||u.pathname.endsWith('/admin/ubus')){const parts=await Array.fromAsync(req);const b=JSON.parse(Buffer.concat(parts).toString());const r=Array.isArray(b)?await Promise.all(b.map(rpc)):await rpc(b);res.setHeader('Content-Type','application/json');return res.end(JSON.stringify(r));}
 if(u.pathname==='/themes/selected.css'&&process.env.LUCI_THEME_CSS){res.setHeader('Content-Type','text/css');return res.end(fs.readFileSync(process.env.LUCI_THEME_CSS));}if(u.pathname.startsWith('/themes/')){const rel=u.pathname.slice('/themes/'.length),file=path.join(resources,'themes',rel);if(!rel.includes('..')&&fs.existsSync(file)){res.setHeader('Content-Type',rel.endsWith('.svg')?'image/svg+xml':'text/css');return res.end(fs.readFileSync(file));}res.writeHead(404);return res.end('theme asset missing');}if(u.pathname.startsWith('/luci-static/resources/')){const rel=u.pathname.slice('/luci-static/resources/'.length),file=path.join(rel.startsWith('cowplay/')||rel.startsWith('view/cowplay/')?app:resources,rel);if(!rel.includes('..')&&fs.existsSync(file)){res.setHeader('Content-Type',rel.endsWith('.css')?'text/css':'text/javascript');return res.end(rel==='luci.js'&&deviceAppend?deviceLuci:fs.readFileSync(file));}res.writeHead(404);return res.end(rel);}
 if(u.pathname==='/favicon.ico'){res.writeHead(204);return res.end();}res.setHeader('Set-Cookie','sysauth_http='+ 'a'.repeat(32) + '; Path=/cgi-bin/luci; HttpOnly; SameSite=Strict');res.setHeader('Content-Type','text/html');res.end(html(u.pathname.endsWith('/cowplay/tesla')));}catch(e){console.error(e.message);res.writeHead(500);res.end('error');}});const peers=new Set();server.on('connection',s=>{peers.add(s);s.on('close',()=>peers.delete(s));});await new Promise(r=>server.listen(0,'127.0.0.1',r));return {origin:'http://127.0.0.1:'+server.address().port,close:async()=>{for(const p of peers)p.destroy();await new Promise(r=>server.close(r));}};

}

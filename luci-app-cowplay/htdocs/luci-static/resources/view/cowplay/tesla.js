'use strict';
'require view';
'require cowplay.rpc as cp';
'require cowplay.confirmation as confirmation';
'require cowplay.shell as shell';

var phases = {
  unconfigured: '尚未配置车辆', configuration_error: '配置或本机密钥不可用', disabled: '车辆连接已停用',
  connecting: '正在寻找并连接车辆', authorizing: '正在验证车辆授权', reading: '已连接，正在读取车辆数据',
  not_authorized: '车辆尚未授权本机公钥', authorization_failed: '车辆授权验证失败',
  pairing: '等待车内确认授权', pairing_succeeded: '车辆已确认配对，正在开始读取',
  pairing_failed: '配对失败，请检查车内提示后重试', pairing_timeout: '配对超时，请检查车内提示后重试', querying: '正在读取空调状态', command_pending: '正在发送空调命令', pairing_cancelled: '配对已取消',
  disconnected: '已断开，自动重连已停止', stopped: '读取已停止',
  private_bus_unavailable: '蓝牙服务不可用', ble_scan_failed: '未发现车辆或蓝牙扫描失败',
  ble_connect_failed: '车辆蓝牙连接失败', ble_gatt_failed: '车辆数据通道不可用',
  charge_read_failed: '电量与续航读取失败', tire_read_failed: '胎压读取失败',
  drive_read_failed: '行驶数据读取失败', climate_read_failed: '温度读取失败',
  cleanup_failed: '数据通道释放未确认，已停止重试', read_attempts_exhausted: '读取次数已耗尽，请重试',
  charge_paused: '电量与续航暂时失败，退避后自动重试', tires_paused: '胎压暂时失败，退避后自动重试', reads_paused: '车辆数据暂时失败，退避后自动重试',
  drive_paused: '行驶数据暂时失败，退避后自动重试', climate_read_paused: '温度暂时失败，退避后自动重试', reads_degraded: '部分车辆数据暂不可用，退避后自动重试',
  vehicle_asleep: '车辆休眠中，降低频率探测', ble_discovery_busy: '蓝牙扫描占用中，等待释放后重试', insufficient_privileges: '当前权限或车辆状态不允许读取，请核对车辆条件',
};
function note(text) { return E('p', {class:'cw-foot'}, text); }
function row(label, value) { return E('div', {class:'cw-row'}, [E('span', {class:'cw-key'}, label), value]); }
function field(label, input) { return E('label', {class:'cw-row cw-tesla-field'}, [E('span', {class:'cw-key'}, label), input]); }
function numeric(value, unit, digits) { return value != null && Number.isFinite(value) ? value.toFixed(digits == null ? unit === '°C' ? 1 : 0 : digits) + ' ' + unit : '—'; }
function metric(value, reading, unit, connected, ttl, digits) {
    if (!reading) return ['—','暂无读数'];
    if(value==null && typeof reading.value!=='object')value=reading.value;
    if(!(typeof value==='string'||typeof value==='boolean'||value!=null&&Number.isFinite(value)))return ['—','暂无读数'];
    var now=Date.now(), state=!connected?'车辆未连接；历史读数':reading.sampled_ms==null?'采样时间未知':!reading.sampled_time_trusted||reading.sampled_ms>now+5000||Math.max(now-reading.received_ms,now-reading.sampled_ms)>ttl?'已过期或采样时钟未确认':'';
    var time=function(at){return new Date(at).toLocaleString('zh-CN',{hour12:false});};
    var updated=reading.sampled_ms==null?'车辆采样时间未知':'车辆采样：'+time(reading.sampled_ms)+(reading.sampled_time_trusted?'':'（时钟未确认）');
    var shown=typeof value==='boolean'?value?'是':'否':typeof value==='string'?value:numeric(value,unit,digits);
    return [shown,(state?state+' · ':'')+'最后更新：'+updated+' · 最后接收：'+time(reading.received_ms)];
}
// Same step chips and freshness wording as web/src/shared/tesla-management.ts.
function steps(s) {
    var needsPairing=['not_authorized','authorization_failed','pairing_failed','pairing_timeout','pairing_cancelled'].indexOf(s.phase)>=0, v=s.vehicle||{};
    var setup=!s.configured||!s.key_ready||!s.enabled?'下一步':'', pair=setup?'':s.pairing==='pairing'?'进行中':needsPairing?'下一步':'';
    var link=setup||pair?'':v.connected?'已连接':s.enabled?'下一步':'';
    return [setup,pair,link,(s.climate||{}).authorized?'已授权':''];
}
function validVin(value) { return typeof value==='string'&&/^[A-HJ-NPR-Z0-9]{17}$/.test(value); }
function freshnessSummary(connected,reasons) {
    if(!connected)return '车辆未连接，保留最后读数及更新时间。';
    var stale=reasons.filter(function(r){return r.indexOf('已过期')===0;}).length,missing=reasons.filter(function(r){return r==='暂无读数';}).length;
    if(reasons.some(function(r){return r.indexOf('采样时间未知')>=0;}))return '保留最后读数；车辆采样时间未知的字段单独标明接收时间。';
    if(stale)return stale+' 项读数已过期或采样时钟未确认，保留最后值和时间，等待车辆新数据。';
    if(missing===reasons.length)return '已连接，尚未收到车辆读数。';
    return '车速、挡位与功率为 10 秒内采样，电量、续航、里程与温度为 30 秒内采样，胎压为 2 分钟内采样。';
}
return view.extend({
    load: function() { return cp.call('tesla_status').catch(function(e) { return {error:e.message}; }).then(function(data){return [data,{loading:true}];}); },
    context: function() { var s=this.data||{};return JSON.stringify([s.vin||s.vin_masked,s.public_key_fingerprint,s.enabled]); },
    commandBusy: function() { var phase=(this.data.climate||{}).phase;return this.data.pairing==='pairing'||phase==='pairing'||phase==='command_pending'; },
    busy: function() { return this.commandBusy()||(this.data.climate||{}).phase==='querying'; },
    canControl: function() { return !!this.data.connected && !!(this.data.climate||{}).key_ready && validVin(this.data.vin) && !this.commandBusy(); },
    climateFresh: function() { var climate=this.data.climate||{},data=climate.state;return !!this.data.connected&&!!climate.fresh&&climate.received_ms!=null&&data&&data.sampled_ms!=null&&Math.max(Date.now()-climate.received_ms,Date.now()-data.sampled_ms)<=30000&&data.sampled_ms<=Date.now()+5000; },
    dispose: function() { this.disposed=true;this.epoch++;confirmation.cancel('tesla'); },
    sync: function() {
        var self=this;
        this.buttons.forEach(function(v) { v.button.disabled=self.pending||self.disposed||!L.hasViewPermission()||!v.available(); });
        this.vin.disabled=this.enabled.disabled=this.pending||!L.hasViewPermission()||typeof this.data.configured!=='boolean'||!this.data.vehicle;
        this.driver.disabled=this.passenger.disabled=this.pending||!L.hasViewPermission()||!this.canControl();
    },
    update: function() {
        var s=this.data, v=s.vehicle||{}, values=v.values||{}, telemetry=v.telemetry||{}, self=this;
        this.version.textContent='无线 CarPlay 接收端 · '+(this.host.version||'—');
        this.pill.textContent=this.host.error?'服务状态未知':this.host.loading?'主机状态读取中':'运行中 · '+Math.floor((this.host.uptime_s||0)/60)+' 分钟';
        var origin=(this.host.network||{}).origin;this.managementEntry.hidden=!origin;if(origin)this.managementLink.href=origin+'/car#settings/tesla';
        if (!s.vehicle) {
            this.phase.textContent='无法读取 Tesla 当前状态';
            this.feedback.textContent=s.uncertain||s.error||'Tesla 状态不完整，请核对核心版本。';
            this.freshness.textContent='当前状态不可用，以下保留上次读取结果。';
            this.chips.forEach(function(chip){chip.hidden=true;});
            this.sync();return;
        }
        var vehicleContext=JSON.stringify([s.vin||s.vin_masked,s.public_key_fingerprint,(s.climate||{}).public_key_fingerprint]);
        if(this.temperatureVehicle!==vehicleContext){this.temperatureVehicle=vehicleContext;this.driver.value=this.passenger.value='';}
        this.phase.textContent=phases[s.phase]||'车辆状态：'+(s.phase||'未知');
        this.savedVin.textContent=s.vin_masked||'未配置';this.key.textContent=s.key_ready?'本机密钥已就绪（保留在主机）':'尚未准备';this.fingerprint.textContent=s.public_key_fingerprint||'—';
        this.permission.textContent='Vehicle Monitor · 只读车辆数据';
        this.deadline.textContent=s.pairing==='pairing'?'请在车内确认本机公钥'+(s.pairing_deadline_ms?'，窗口剩余 '+Math.max(0,Math.ceil((s.pairing_deadline_ms-Date.now())/1000))+' 秒':'')+'。':'';
        if (!this.dirty) { this.vin.value=s.vin||'';this.enabled.checked=s.enabled; }
        var texts=[metric(values.soc_pct,telemetry.soc_pct,'%',v.connected,30000),metric(values.range_km,telemetry.range_km,'km',v.connected,30000)].concat([0,1,2,3].map(function(i) { return metric((values.tires_kpa||[])[i],(telemetry.tires_kpa||[])[i],'kPa',v.connected,120000); }));
        texts=texts.concat([metric(values.odometer_km,telemetry.odometer_km,'km',v.connected,30000,1),metric(values.speed_kph,telemetry.speed_kph,'km/h',v.connected,10000,1),metric(values.power_kw,telemetry.power_kw,'kW',v.connected,10000,1),metric(values.gear,telemetry.gear,'',v.connected,10000)]);
        ['inside_temp_celsius','outside_temp_celsius','driver_temp_celsius','passenger_temp_celsius'].forEach(function(key){texts.push(metric((values.climate||{})[key],telemetry.climate,'°C',v.connected,30000));});
        var keys=['soc_pct','range_km','tires_kpa_0','tires_kpa_1','tires_kpa_2','tires_kpa_3','odometer_km','speed_kph','power_kw','gear','inside_temp_celsius','outside_temp_celsius','driver_temp_celsius','passenger_temp_celsius'];
        keys.forEach(function(key,i){var r=(v.last_readings||{})[key];if(r)texts[i]=metric(r.value,r,r.unit,v.connected,r.ttl_ms,['°C','km','km/h','kW'].indexOf(r.unit)>=0?1:0);});
        this.extraReadings.replaceChildren.apply(this.extraReadings,Object.keys(v.last_readings||{}).filter(function(key){return keys.indexOf(key)<0;}).map(function(key){var r=v.last_readings[key],t=metric(r.value,r,r.unit,v.connected,r.ttl_ms,r.unit==='°C'?1:0);return E('div',{},[E('dt',{},r.label),E('dd',{id:'tesla-extra-'+key},[t[0],E('small',{},t[1])])]);}));
        this.readings.forEach(function(node,i) { node.replaceChildren(texts[i][0]); if (texts[i][1]) node.appendChild(E('small',{},texts[i][1])); });this.freshness.textContent=freshnessSummary(!!v.connected,texts.map(function(t){return t[1];}));steps(s).forEach(function(chip,i){self.chips[i].textContent=chip;self.chips[i].hidden=!chip;});
        var climate=s.climate||{}, data=climate.state, current=data&&this.climateFresh();this.driverKey.textContent=climate.key_ready?climate.authorized?'控制身份已通过车辆认证，空调权限以命令回执为准':'本机 Driver 身份已就绪，车辆授权待验证':'尚未准备独立 Driver 身份';this.driverFingerprint.textContent=climate.public_key_fingerprint||'—';
        this.climateValues.textContent=current?'空调：'+(data.hvac_on==null?'未知':data.hvac_on?'开启':'关闭')+' · 车内 '+numeric(data.inside_temp_celsius,'°C')+' · 车外 '+numeric(data.outside_temp_celsius,'°C')+' · 目标：驾驶位 '+numeric(data.driver_temp_celsius,'°C')+' / 副驾 '+numeric(data.passenger_temp_celsius,'°C'):'空调与温度：— · 尚无当前读数或读数已过期';
        var commands={idle:'尚未发送控制命令',pending:'正在发送单次命令…',not_sent:'命令未发送，请检查连接、授权或车辆状态',rejected:'车辆已明确拒绝本次命令，不会自动重试',confirmed:'车辆已确认命令，当前状态以车辆读回为准',unconfirmed:'命令结果未确认，请读取状态后判断，不会自动重试',cancelled:'命令已取消，车辆结果需重新读取'};
        this.climateStatus.textContent=climate.phase==='readback_failed'?'车辆已确认命令，状态读回失败，请刷新核对':climate.phase==='insufficient_privileges'?'当前权限或车辆状态不允许空调操作，请核对车辆条件':climate.phase==='query_failed'?'空调状态读取失败':climate.phase==='reading_back'?'车辆已确认命令，正在读取空调状态…':climate.phase==='querying'?'正在读取空调状态…':climate.phase==='pairing'?'正在申请 Driver 授权，请在车内确认…':climate.phase==='command_pending'?commands.pending:['not_sent','rejected','unconfirmed','confirmed'].indexOf(climate.last_command_status)>=0?commands[climate.last_command_status]:climate.phase==='failed'?'空调任务失败，请检查车辆连接与授权后重试。':climate.phase==='cancelled'?'空调任务已取消；已发送命令的结果仍需重新读取。':climate.authorized?(commands[climate.last_command_status]||'空调状态未知'):climate.key_ready?'将在发送命令时验证 Driver 授权':'首次控制需在车内确认 Driver 授权。';
        var reasons={not_authorized:'车辆未授权当前控制身份',authentication_failed:'车辆回复认证失败',vehicle_disconnected:'车辆连接已断开', invalid_temperature:'目标温度无效', malformed_response:'车辆回复结构无效',vehicle_rejected:'车辆拒绝操作',session_resync:'车辆会话需要重新同步',timeout:'等待车辆回复超时',ble_scan_failed:'未发现车辆或蓝牙扫描不可用',ble_discovery_busy:'蓝牙扫描占用',ble_connect_failed:'车辆蓝牙连接失败',ble_gatt_failed:'车辆数据通道不可用',cleanup_failed:'连接清理未确认',dbus_failed:'蓝牙服务调用失败',transport_or_cancelled:'车辆连接中断或任务已取消'};
        if(climate.error_code)this.climateStatus.textContent+=' · '+(climate.vehicle_fault===25?(climate.phase!=='query_failed'&&climate.last_command_status==='unconfirmed'?'车辆回复过大，命令可能已执行':'车辆回复过大'):climate.vehicle_fault!=null?'车辆协议错误 '+climate.vehicle_fault:reasons[climate.error_code]||'车辆协议处理失败');
        this.climateAge.textContent='接收时间：'+(climate.received_ms!=null?Math.max(0,Math.floor((Date.now()-climate.received_ms)/1000))+' 秒前':'未知')+' · 车辆采样时间：'+(data&&data.sampled_ms!=null?Math.max(0,Math.floor((Date.now()-data.sampled_ms)/1000))+' 秒前':'未知');
        if(climate.key_ready&&!validVin(s.vin))this.climateStatus.textContent+=' · 缺少完整车辆 VIN，请刷新状态后操作';
        this.climateRange.textContent='车辆允许的温度范围：'+(current&&data.min_temp_celsius!=null&&data.max_temp_celsius!=null?data.min_temp_celsius+'–'+data.max_temp_celsius+' °C':'未知');
        [this.driver,this.passenger].forEach(function(input) { ['min','max'].forEach(function(bound) { var value=current&&data[bound+'_temp_celsius'];if(current&&value!=null)input.setAttribute(bound,value);else input.removeAttribute(bound); }); });
        var ultra=this.data.ultra||((this.host||{}).hub||{}).ultra||{};
        this.ultra.textContent='CarPlay 原生空调：'+((ultra.climate_control||{}).allowed?'可直接控制':ultra.enabled?'等待 CarPlay 和车辆连接及 Driver 授权':'未启用');
        self.sync();
    },
    refresh: async function() {
        if (this.disposed) return;
        this.update();if(this.mutating)return;var epoch=this.epoch,read=++this.readEpoch;
        try {
            var result=await cp.call('tesla_status');
            if(this.disposed||epoch!==this.epoch||read!==this.readEpoch)return;
            if(typeof result.configured!=='boolean'||!result.vehicle)throw Error('Tesla 状态不完整，请核对核心版本。');
            if(!this.data.vehicle&&!this.data.uncertain)this.feedback.textContent='';
            this.data=result;this.update();this.refreshHost(epoch,read);
        } catch(e) {
            if(this.disposed||epoch!==this.epoch||read!==this.readEpoch)return;
            this.data={error:e.message,uncertain:this.data.uncertain};this.update();
        }
    },
    refreshHost: function(epoch,read) {
        var key=epoch+':'+read;if(this.hostRequest===key)return;this.hostRequest=key;
        var self=this;cp.call('status').then(function(host){if(!self.disposed&&epoch===self.epoch&&read===self.readEpoch){self.host=host;self.update();}}).catch(function(e){if(!self.disposed&&epoch===self.epoch&&read===self.readEpoch){self.host=Object.assign({},self.host,{error:e.message});self.update();}});
    },
    action: function(id,label,method,prompt,available,args) {
        var self=this,button=E('button',{id:id,type:'button',class:'btn cbi-button cw-btn',click:async function() {
            if(self.pending||self.disposed||!L.hasViewPermission()||!available())return;
            var before=self.context(),draft=JSON.stringify([self.vin.value,self.enabled.checked,self.driver.value,self.passenger.value]);
            var current=function() { return !self.disposed&&L.hasViewPermission()&&available()&&before===self.context()&&draft===JSON.stringify([self.vin.value,self.enabled.checked,self.driver.value,self.passenger.value]); };
            self.pending=true;self.sync();
            try {
                var values=args?args():[];
                if(prompt&&(!await confirmation.ask({key:'tesla',title:prompt.title,description:typeof prompt.description==='function'?prompt.description():prompt.description,confirm:prompt.confirm,current:current})||!current()))return;
                var epoch=++self.epoch;self.mutating=true;self.feedback.textContent='正在发送请求…';var result=await cp.call.apply(cp,[method].concat(values));
                if(self.disposed||epoch!==self.epoch)return;
                if(typeof result.configured!=='boolean'||!result.vehicle)throw Error('未收到完整操作状态，请刷新核对后再重试。');
                self.data=result;
                if(method==='tesla_configure')self.dirty=false;
                if(id==='tesla-climate-temperature')self.driver.value=self.passenger.value='';
                self.feedback.textContent=method==='tesla_configure'?(result.enabled?'配置已保存。请在第 2 步开始车内配对；已有授权可在第 3 步连接。':'VIN 与本机密钥已保存，连接未启用。请勾选“启用 Tesla 连接”并保存，再开始车内配对。'):method==='tesla_climate_command'?'已提交空调命令，结果以车辆回执为准。':'请求已返回，结果以车辆实时状态为准。';self.update();
            } catch(e) {
                if(!self.disposed){
                    if(self.mutating){self.data={uncertain:'操作结果未确认：'+e.message+'。请核对实时状态后重试。'};self.update();}
                    else self.feedback.textContent=e.message;
                }
            }
            finally { self.mutating=false;if(!self.disposed){self.pending=false;self.sync();if(self.host.loading)self.refreshHost(self.epoch,self.readEpoch);} }
        }},label);this.buttons.push({button:button,available:available});return button;
    },
    render: function(result) {
        var self=this;this.data=result[0];this.host=result[1];this.epoch=0;this.readEpoch=0;this.hostRequest=null;this.pending=false;this.mutating=false;this.disposed=false;this.buttons=[];this.dirty=false;
        this.vin=E('input',{id:'tesla-vin',type:'text',autocomplete:'off',autocapitalize:'characters',spellcheck:'false',maxlength:17,placeholder:'输入完整的 17 位 VIN','aria-label':'Tesla VIN'});
        this.enabled=E('input',{id:'tesla-enabled',type:'checkbox','aria-label':'启用 Tesla 连接'});
        this.vin.addEventListener('input',function(){self.dirty=true;});this.enabled.addEventListener('change',function(){self.dirty=true;});
        this.driver=E('input',{id:'tesla-climate-driver',type:'number',step:'any','aria-label':'驾驶位目标温度',placeholder:'留空保持当前温度'});this.passenger=E('input',{id:'tesla-climate-passenger',type:'number',step:'any','aria-label':'副驾目标温度',placeholder:'留空保持当前温度'});
        [this.driver,this.passenger].forEach(function(input){input.addEventListener('input',function(){self.sync();});});
        this.phase=E('p',{id:'tesla-phase',role:'status'});this.feedback=E('p',{id:'tesla-feedback',class:'cw-foot',role:'status'});this.savedVin=E('span',{id:'tesla-saved-vin'});this.key=E('span',{id:'tesla-key'});this.fingerprint=E('code',{id:'tesla-fingerprint'});this.permission=E('span',{id:'tesla-permission'});this.deadline=note('');this.deadline.id='tesla-pairing-deadline';
        this.driverKey=E('span',{id:'tesla-driver-key'});this.driverFingerprint=E('code',{id:'tesla-driver-fingerprint'});this.climateStatus=E('p',{id:'tesla-climate-status',class:'cw-foot',role:'status'});this.climateValues=E('p',{id:'tesla-climate-values',class:'cw-foot'});this.climateRange=E('p',{id:'tesla-climate-range',class:'cw-foot'});this.climateAge=E('p',{id:'tesla-climate-age',class:'cw-foot'});this.ultra=E('p',{id:'tesla-ultra-state',class:'cw-foot'});
        var configured=function(){return !!self.data.configured&&!!self.data.enabled&&!!self.data.key_ready&&!self.busy();};
        var save=this.action('tesla-save','保存 VIN 并准备本机密钥','tesla_configure',{title:'保存 Tesla 配置？',description:'将保存车辆 VIN，并在主机生成或复用本机密钥。已有车辆连接会重新读取配置；私钥保留在主机。',confirm:'保存配置'},function(){return typeof self.data.configured==='boolean'&&!!self.data.vehicle&&!self.busy();},function(){var vin=self.vin.value.trim().toUpperCase();if(vin&&!validVin(vin)||!vin&&!self.data.configured)throw Error('请输入 17 位 VIN，不包含 I、O、Q');return [vin||null,self.enabled.checked];});
        var pair=this.action('tesla-pair','开始车内配对','tesla_pair',{title:'开始 Tesla 车内授权？',description:'请将车辆停稳，在车内按车辆提示确认本机公钥。当前申请 Vehicle Monitor 只读车辆数据授权，不代表空调控制权限。配对窗口有时间限制，可以取消。',confirm:'开始配对'},configured);
        var cancel=this.action('tesla-cancel','取消当前任务','tesla_cancel',{title:'取消当前 Tesla 任务？',description:'将关闭本次配对或空调任务并清理连接。已有车辆授权和本机密钥保留；按原连接设置恢复只读数据监测。已发送命令的车辆结果仍需重新读取。',confirm:'取消当前任务'},function(){return self.busy();});
        var connect=this.action('tesla-connect','连接 / 重试','tesla_connect',{title:'连接 Tesla？',description:'将尝试连接已配置车辆并验证本机公钥授权。连接与读取结果见实时状态，失败后可手动重试。',confirm:'连接车辆'},configured);
        var disconnect=this.action('tesla-disconnect','断开车辆','tesla_disconnect',{title:'断开 Tesla 连接？',description:'将停止车辆数据读取、当前任务和自动重连，已有车辆授权与本机密钥保留。之后可手动连接。',confirm:'断开车辆'},function(){return !!self.data.configured;});
        var upgrade=this.action('tesla-climate-pair','申请 Driver 授权','tesla_climate_pair',{title:'申请 Driver 车辆控制授权？',description:'现有 Vehicle Monitor 授权只读。此次需在车内确认 Driver 角色，车辆授予的能力范围广于空调；CowPlay 通过此身份发送空调命令。',confirm:'申请并在车内确认'},configured);
        var query=this.action('tesla-climate-query','读取空调状态','tesla_climate_query',null,function(){return configured()&&!!self.data.connected&&!!(self.data.climate||{}).key_ready;});
        var power=function(on){return self.action('tesla-climate-'+(on?'on':'off'),on?'开启空调':'关闭空调','tesla_climate_command',null,function(){return self.canControl();},function(){return ['power',on,undefined,undefined,self.data.vin];});};
        var temperature=this.action('tesla-climate-temperature','设置目标温度','tesla_climate_command',null,function(){return self.canControl()&&!!(self.driver.value||self.passenger.value);},function(){return ['temperature',undefined,self.driver.value?self.driver.valueAsNumber:undefined,self.passenger.value?self.passenger.valueAsNumber:undefined,self.data.vin];});
        this.extraReadings=E('dl',{class:'cw-tesla-readings',id:'tesla-extra-readings'});this.readings=[];var readings=E('dl',{class:'cw-tesla-readings'},['电量','额定续航','左前胎压','右前胎压','左后胎压','右后胎压','总里程','车速','驱动功率','挡位','车内温度','车外温度','驾驶位目标温度','副驾目标温度'].map(function(label,i){var dd=E('dd',{id:'tesla-reading-'+i},'—');self.readings.push(dd);return E('div',{},[E('dt',{},label),dd]);}));
        var readingNodes=Array.from(readings.children);[0,1,6,9,7,8,10,11,12,13,2,3,4,5].forEach(function(i){readings.appendChild(readingNodes[i]);});
        var form=E('form',{id:'tesla-config-form'},[field('车辆 VIN',this.vin),note('已保存的 VIN 会自动填入；更换车辆时直接修改。'),field('启用 Tesla 连接',this.enabled),note('车内配对前须勾选启用并保存；未启用时只保存车辆与本机密钥。'),E('div',{class:'cw-actions'},[save])]);form.addEventListener('submit',function(ev){ev.preventDefault();save.click();});
        var on=power(true),off=power(false);
        // One primary action per step; others are neutral or negative.
        [[save,'action'],[pair,'action'],[connect,'action'],[query,'action'],[disconnect,'negative']].forEach(function(r){r[0].classList.add('cbi-button-'+r[1]);});
        [cancel,upgrade,on,off,temperature].forEach(function(b){b.classList.add('cbi-button-neutral');});
        this.chips=[0,1,2,3].map(function(){return E('span',{class:'cw-tesla-chip',hidden:true});});
        var step=function(n,title,children){return E('section',{class:'cbi-section cw-section cw-tesla-step'},[E('h3',{},[E('span',{class:'cw-tesla-no','aria-hidden':'true'},String(n)),E('span',{class:'cw-grow'},title),self.chips[n-1]]),E('div',{class:'cbi-section-node'},children)]);};
        this.freshness=E('p',{id:'tesla-freshness',class:'cw-foot',role:'status'});
        this.version=E('small');this.pill=E('span',{class:'cw-pill'});
        this.managementLink=E('a',{id:'tesla-independent-management',class:'btn cbi-button cbi-button-action cw-btn'},'在车机设置中管理 Tesla');
        this.managementEntry=E('p',{class:'cw-intro',hidden:true},[this.managementLink,E('span',{},' 与画面、声音等设置位于同一界面，已授权屏幕可直接管理。')]);
        this.root=E('div',{class:'cw cw-tesla',id:'tesla-management'},shell.styles(this.host,true).concat([shell.header(this.version,E('div',{class:'cw-actions'},[this.pill,E('button',{id:'tesla-refresh',type:'button',class:'btn cbi-button cbi-button-neutral cw-btn',click:function(){self.refresh();}},'刷新状态')])),shell.navigation('tesla'),E('p',{class:'cw-intro'},'按步骤完成配置、车内配对和连接。离开此页后车辆连接保留。'),this.managementEntry,this.phase,this.feedback,!L.hasViewPermission()?note('当前 LuCI 会话只有读取权限，车辆管理与空调命令不可用。'):null,
            step(1,'车辆',[E('div',{class:'cw-card'},[row('已保存的车辆',this.savedVin)]),form]),
            step(2,'车内配对',[note('车辆停稳后开始，在车内屏幕确认本机公钥。只申请读取车辆数据的权限；失败不会清除已有授权。'),this.deadline,E('div',{class:'cw-actions'},[pair,cancel])]),
            step(3,'连接与读数',[E('div',{class:'cw-actions'},[connect,disconnect]),this.freshness,readings,this.extraReadings]),
            step(4,'空调控制（可选）',[this.climateStatus,this.climateValues,this.climateAge,E('div',{class:'cw-actions'},[query,upgrade]),this.ultra,E('div',{class:'cw-actions'},[on,off]),this.climateRange,field('驾驶位目标温度（°C）',this.driver),field('副驾目标温度（°C）',this.passenger),E('div',{class:'cw-actions'},[temperature])]),
            E('details',{class:'cw-tesla-details'},[E('summary',{},'技术详情'),row('只读身份密钥',this.key),row('只读公钥指纹',this.fingerprint),row('只读车辆授权',this.permission),row('独立控制身份',this.driverKey),row('控制公钥指纹',this.driverFingerprint)])].filter(Boolean)));
        this.update();this.refreshHost(this.epoch,this.readEpoch);window.addEventListener('pagehide',function(){self.dispose();},{once:true});return this.root;
    },
    handleSaveApply:null,handleSave:null,handleReset:null
});

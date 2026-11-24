//! Ultra live vehicle state. All numeric readings originate from the shared authenticated feed.
//! COWPLAY_ULTRA_PROBE=0 retains the existing runtime disable behavior.
mod livi;
mod trace;
pub use crate::vehicle as feed;
use feed::{ClimateReply, ClimateResponse};

use f50_core::{bplist, crypto::{derive, ControlCipher}};
use livi::vehicle_state::{Lane, VehicleState};
use std::{collections::BTreeMap, future::{Future, poll_fn}, io, net::IpAddr, pin::Pin, sync::{Arc, Mutex, atomic::{AtomicU64, AtomicUsize, Ordering}}, task::Poll, time::Duration};
use tokio::{io::{AsyncReadExt, AsyncWriteExt}, net::{TcpListener, TcpStream}, sync::{mpsc, watch}};
use f50_core::vehicle::ClimateCommand;

pub const FEATURE: &str = "vehicleStateProtocol";
const MAX_PACKAGE: usize = 262_144;
const ASYNC: u32 = 0x6173_796e;
const SYNC: u32 = 0x7379_6e63;
const REPLY: u32 = 0x7270_6c79;
const COMMAND: u32 = 0x636d_6e64;

pub fn enabled() -> bool {
    std::env::var_os("COWPLAY_ULTRA_PROBE").as_deref() != Some(std::ffi::OsStr::new("0"))
}

fn failure(message: impl std::fmt::Debug) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, format!("{message:?}"))
}

fn live_vehicle() -> VehicleState {
    VehicleState::new(false,"CowPlay Tesla BLE",env!("CARGO_PKG_VERSION")).live_profile()
}

pub struct Probe {
    state: Mutex<VehicleState>,
    trace: trace::Trace,
    display_context: AtomicU64,
    outgoing: Mutex<BTreeMap<u8, mpsc::Sender<Vec<u8>>>>,
    feed:Arc<feed::Feed>,
    native: watch::Sender<Option<u64>>,
    native_scope: Mutex<NativeScope>,
    native_busy: Arc<AtomicUsize>,
    native_read_busy: Arc<AtomicUsize>,
    native_replies: Arc<Mutex<BTreeMap<i64, NativeTransaction>>>,
    climate_feedback: Mutex<(u64, u64, &'static str)>,
}
#[derive(Default)]
struct NativeScope {
    authorization_epoch: u64,
    max_defrost: bool,
}
struct NativeTransaction {
    context: u64,
    body: Vec<u8>,
    grant: watch::Receiver<Option<u64>>,
    original_lane: u8,
    response: Option<Vec<u8>>,
    waiters: [Option<mpsc::Sender<Vec<u8>>>; 2],
}
struct NativePending {
    request: Option<i64>,
    replies: Arc<Mutex<BTreeMap<i64, NativeTransaction>>>,
    result: ClimateResponse,
    acknowledged: bool,
    context: u64,
    deadline: tokio::time::Instant,
    grant: watch::Receiver<Option<u64>>,
    busy: Arc<AtomicUsize>,
}
impl NativePending {
    fn current(&self, context: u64) -> bool {
        self.context == context && *self.grant.borrow() == Some(context) && !self.grant.has_changed().unwrap_or(true)
    }

    fn missing_reply(&self) -> ClimateReply {
        if self.request.is_none() { ClimateReply::Read(false) }
        else if self.result.sent.load(Ordering::Acquire) { ClimateReply::Unconfirmed }
        else { ClimateReply::NotSent }
    }
}
impl Drop for NativePending {
    fn drop(&mut self) {
        if let Some(id) = self.request {
            if let Some(transaction) = self.replies.lock().unwrap().get_mut(&id).filter(|transaction| transaction.response.is_none()) {
                let response = VehicleState::live_climate_response(&transaction.body, false);
                transaction.response = Some(response.clone());
                for (lane, waiter) in std::mem::take(&mut transaction.waiters).into_iter().enumerate() {
                    if let Some(waiter) = waiter.filter(|_| lane != usize::from(transaction.original_lane)) {
                        let _ = waiter.try_send(response.clone());
                    }
                }
            }
        }
        self.busy.fetch_sub(1, Ordering::AcqRel);
    }
}

struct Registration {
    probe: Arc<Probe>,
    lane: u8,
    sender: mpsc::Sender<Vec<u8>>,
}
impl Drop for Registration {
    fn drop(&mut self) {
        let mut registered = self.probe.outgoing.lock().unwrap();
        if registered.get(&self.lane).is_some_and(|current| current.same_channel(&self.sender)) {
            registered.remove(&self.lane);
            self.probe.revoke_climate_control();
        }
    }
}

impl Probe {
    pub fn connected_channels(&self) -> [bool; 2] {
        let outgoing = self.outgoing.lock().unwrap();
        [outgoing.contains_key(&0), outgoing.contains_key(&1)]
    }
    pub fn new() -> Arc<Self> {
        Self::with_feed(feed::Feed::new())
    }
    pub fn with_feed(feed:Arc<feed::Feed>)->Arc<Self>{
        let mut state=live_vehicle();
        let snapshot = feed.snapshot();
        let displayed=snapshot.carplay_values();
        state.set_live_values(&displayed,snapshot.values.tires_kpa.map(|v|v.is_some()));
        state.set_live_climate(displayed.climate.as_ref(),true);
        state.set_live_readings(&snapshot);
        let (native, _) = watch::channel(None);
        Arc::new(Self {state:Mutex::new(state),trace:trace::Trace::default(),display_context:AtomicU64::new(snapshot.display_context),outgoing:Mutex::new(BTreeMap::new()),feed,native,native_scope:Mutex::default(),native_busy:Arc::default(),native_read_busy:Arc::default(),native_replies:Arc::default(),climate_feedback:Mutex::new((0,0,""))})
    }
    pub fn climate_control(&self) -> serde_json::Value {
        let snapshot = self.feed.climate();
        let (sequence, at_ms, message) = *self.climate_feedback.lock().unwrap();
        let scope = self.native_scope.lock().unwrap();
        let allowed = snapshot.authorized && scope.authorization_epoch == snapshot.authorization_epoch && *self.native.borrow() == Some(snapshot.context);
        serde_json::json!({"context":snapshot.context,"available":snapshot.current().is_some(),"allowed":allowed,"max_defrost_allowed":allowed&&scope.max_defrost,"feedback":{"sequence":sequence,"at_ms":at_ms,"age_ms":feed::now_ms().saturating_sub(at_ms),"message":message}})
    }
    fn climate_notice(&self, message: &'static str) {
        let mut feedback = self.climate_feedback.lock().unwrap();
        *feedback = (feedback.0.wrapping_add(1), feed::now_ms(), message);
    }
    pub fn revoke_climate_control(&self) { let mut scope=self.native_scope.lock().unwrap();self.native.send_replace(None);scope.max_defrost=false; }
    pub fn set_climate_control(&self, enabled: bool, context: u64) -> Result<(), &'static str> {
        self.set_climate_scope(enabled,context,false)
    }
    pub fn set_climate_scope(&self, enabled: bool, context: u64, max_defrost: bool) -> Result<(), &'static str> {
        let snapshot = self.feed.climate();
        if context != snapshot.context { return Err("车辆上下文已变化，请刷新后重新确认"); }
        if enabled && (snapshot.current().is_none() || self.outgoing.lock().unwrap().is_empty()) {
            return Err("请先建立 Ultra 通道，并读取新鲜的车辆空调状态");
        }
        // Reauthorization first retires every queued grant receiver, including
        // a pending maximum-defrost request. Old clients keep their old scope.
        let mut scope=self.native_scope.lock().unwrap();
        self.native.send_replace(None);
        scope.authorization_epoch = snapshot.authorization_epoch;
        scope.max_defrost=enabled&&max_defrost;
        if enabled {self.native.send_replace(Some(snapshot.context));}
        Ok(())
    }
    fn refresh(&self)->io::Result<()> {
        let mut state=self.state.lock().unwrap();let snapshot=self.feed.snapshot();let displayed=snapshot.carplay_values();let mut updates=state.set_live_values(&displayed,snapshot.values.tires_kpa.map(|v|v.is_some()));
        {
            let mut scope = self.native_scope.lock().unwrap();
            let climate = self.feed.climate();
            let revoke = self.native.borrow().is_some_and(|context| context != climate.context
                || scope.authorization_epoch != climate.authorization_epoch && self.native_busy.load(Ordering::Acquire) == 0);
            if revoke {
                self.native.send_replace(None);
                scope.max_defrost = false;
            }
        }
        let new_vehicle=self.display_context.swap(snapshot.display_context,Ordering::AcqRel)!=snapshot.display_context;
        updates.extend(state.set_live_climate(displayed.climate.as_ref(),new_vehicle));
        updates.extend(state.set_live_readings(&snapshot));
        let valid=usize::from(snapshot.values.soc_pct.is_some())+usize::from(snapshot.values.range_km.is_some())+snapshot.values.tires_kpa.iter().filter(|v|v.is_some()).count()+usize::from(snapshot.values.odometer_km.is_some())+usize::from(snapshot.values.power_kw.is_some());
        let phase=match snapshot.phase {"connecting"=>"寻找车辆","authorizing"=>"验证车辆授权","not_authorized"=>"车辆尚未授权本机公钥","configuration_error"=>"配置或密钥不可用","private_bus_unavailable"=>"私有蓝牙服务不可用","ble_scan_failed"=>"未发现车辆或扫描不可用","ble_connect_failed"=>"车辆蓝牙连接失败","ble_gatt_failed"=>"车辆数据通道不可用","authorization_failed"=>"车辆授权验证失败","charge_read_failed"=>"电量与续航读取失败","tire_read_failed"=>"胎压读取失败","cleanup_failed"=>"数据通道释放未确认，已停止重试","read_attempts_exhausted"=>"读取次数已耗尽，请重试","stopped"=>"读取已停止",_=>"车辆未连接"};
        let status=if !snapshot.connected {format!("{phase}；保留最后读数，更新时间见各项车辆信息")}else{format!("已连接车辆；新鲜仪表读数 {valid}/8；保留过期值，更新时间见各项车辆信息；舱温来自共用传感器")};
        updates.extend(state.set_data_status(&status));
        let outgoing=self.outgoing.lock().unwrap();
        for (lane,message) in updates {if let Some(sender)=outgoing.get(&if lane==Lane::High {0}else{1}).or_else(||outgoing.get(&1)).or_else(||outgoing.get(&0)) {sender.try_send(message).map_err(failure)?;}}
        Ok(())
    }

    pub fn lane(uuid: &str) -> Option<u8> {
        if uuid.eq_ignore_ascii_case(livi::vehicle_state::HIGH_PRIORITY_DATASTREAM_UUID) { Some(0) }
        else if uuid.eq_ignore_ascii_case(livi::vehicle_state::DATASTREAM_UUID) { Some(1) }
        else { None }
    }

    pub fn augment_info(&self, bytes: &[u8]) -> f50_core::Result<Vec<u8>> {
        let (name, description) = self.state.lock().unwrap().info_entry();
        let mut info = bplist::decode(bytes)?;
        info.as_dictionary_mut().ok_or(f50_core::Error::Malformed)?.insert(name, description);
        // LIVI's display-panel declaration, including the synthetic local-instrument panel.
        // No physical Tesla display or native instrument cluster is claimed by this probe.
        if let Some(display) = info.as_dictionary().and_then(|d| d.get("displays")).and_then(bplist::Value::as_array).and_then(|a| a.first()).cloned() {
            let d = display.as_dictionary().ok_or(f50_core::Error::Malformed)?;
            let uuid = d.get("uuid").and_then(bplist::Value::as_string).ok_or(f50_core::Error::Malformed)?;
            let panel = |uid: String, instruments: bool| {
                let mut p = bplist::dict([
                    ("uid", bplist::Value::String(uid)),
                    ("widthPixels", d["widthPixels"].clone()), ("heightPixels", d["heightPixels"].clone()),
                    ("widthPhysical", d["widthPhysical"].clone()), ("heightPhysical", d["heightPhysical"].clone()),
                    ("properties", bplist::Value::Array(if instruments { vec![bplist::Value::String("showsInstruments".into())] } else { vec![] })),
                    ("initialVideoStreams", bplist::Value::Array(if instruments { vec![] } else { vec![bplist::dict([
                        ("uuid", bplist::Value::String(uuid.into())), ("originXPixels", bplist::number(0)), ("originYPixels", bplist::number(0)), ("zIndex", bplist::number(0))
                    ])] })),
                ]);
                if instruments { p.as_dictionary_mut().unwrap().insert("displayPlugins".into(), bplist::Value::Array(vec![bplist::dict([
                    ("uid", bplist::Value::String("CowPlay-probe-cluster-plugin".into())), ("videoStreams", bplist::Value::Array(vec![]))
                ])])); }
                p
            };
            let panels = vec![panel(format!("{uuid}-panel"), false), panel("CowPlay-probe-cluster-panel".into(), true)];
            info.as_dictionary_mut().unwrap().insert("displayPanels".into(), bplist::Value::Array(panels));
        }
        bplist::encode(&info)
    }

    fn handle(&self, lane: u8, body: &[u8]) -> io::Result<()> {
        if body.len() > MAX_PACKAGE || livi::opack::decode(body).is_none() {
            return Err(failure("invalid Ultra OPACK message"));
        }
        let mut state=self.state.lock().unwrap();
        let answers = state.handle(if lane == 0 { Lane::High } else { Lane::Normal }, body);
        let senders = self.outgoing.lock().unwrap();
        for (target, message) in answers {
            let target = if target == Lane::High { 0 } else { 1 };
            let sender = senders.get(&target).or_else(|| senders.get(&lane))
                .ok_or_else(|| failure("Ultra reply channel missing"))?;
            sender.try_send(message).map_err(failure)?;
        }
        Ok(())
    }
    fn send(&self, lane: u8, message: Vec<u8>) -> io::Result<()> {
        self.outgoing.lock().unwrap().get(&lane).ok_or_else(||failure("Ultra reply channel missing"))?.try_send(message).map_err(failure)
    }
    fn start_native(&self, context: u64, grant: watch::Receiver<Option<u64>>, command: Option<ClimateCommand>, request: Option<i64>, temperature_zones: [bool; 2]) -> Option<NativePending> {
        let climate = self.feed.climate();
        if climate.context != context || self.native_scope.lock().unwrap().authorization_epoch != climate.authorization_epoch { return None; }
        let (busy, limit) = match command {
            Some(ClimateCommand::SetTemperature { .. }) => (&self.native_busy, 2),
            Some(_) => (&self.native_busy, 1),
            None => {
                if self.native_busy.load(Ordering::Acquire) != 0 { return None; }
                (&self.native_read_busy, 1)
            }
        };
        busy.try_update(Ordering::AcqRel, Ordering::Acquire, |count| (count < limit).then_some(count + 1)).ok()?;
        match self.feed.request_climate(&climate,command,grant.clone(),temperature_zones) {
            Some(result) => Some(NativePending { request,replies:self.native_replies.clone(),result,acknowledged:false,context,deadline:tokio::time::Instant::now()+Duration::from_secs(45),grant,busy:busy.clone() }),
            None => { busy.fetch_sub(1,Ordering::AcqRel); None }
        }
    }
    fn native_write(&self, lane: u8, body: &[u8]) -> io::Result<Option<Option<NativePending>>> {
        let grant = self.native.subscribe();
        let climate = self.feed.climate();
        let snapshot = self.feed.snapshot();
        // A Monitor measurement may be newer than the Driver readback. Use the
        // same snapshot that is shown when preserving an unchanged zone, while
        // still requiring fresh Driver authorization before constructing control.
        let current = climate.current().and_then(|_| climate.displayed(&snapshot));
        let Some((transaction, command, defrost_requested, zones)) = VehicleState::live_climate_write(body,current) else { return Ok(None); };
        let (defrost_denied, authorized) = {
            let scope = self.native_scope.lock().unwrap();
            (defrost_requested && !scope.max_defrost, climate.authorized && scope.authorization_epoch == climate.authorization_epoch)
        };
        if !defrost_denied && *grant.borrow() == Some(climate.context) && !grant.has_changed().unwrap_or(true) {
            if let Some(id) = transaction {
                let mut cache = self.native_replies.lock().unwrap();
                let sender = self.outgoing.lock().unwrap().get(&lane).cloned().ok_or_else(|| failure("Ultra reply channel missing"))?;
                if let Some(transaction) = cache.get_mut(&id) {
                    let response = if transaction.context != climate.context || transaction.body != body
                        || transaction.grant.has_changed().unwrap_or(true)
                    {
                        VehicleState::live_climate_response(body, false)
                    } else if let Some(response) = &transaction.response {
                        if authorized { response.clone() } else { VehicleState::live_climate_response(body, false) }
                    } else {
                        transaction.waiters[usize::from(lane)] = Some(sender);
                        return Ok(Some(None));
                    };
                    drop(cache);
                    sender.try_send(response).map_err(failure)?;
                    return Ok(Some(None));
                }
                if let (Ok(command),true) = (command,cache.len() < 256) {
                    if let Some(pending) = self.start_native(climate.context,grant.clone(),Some(command),Some(id),zones) {
                        let mut waiters = [None, None];
                        waiters[usize::from(lane)] = Some(sender);
                        cache.insert(id, NativeTransaction { context: climate.context, body: body.to_vec(), grant, original_lane: lane, response: None, waiters });
                        return Ok(Some(Some(pending)));
                    }
                }
            }
        }
        self.climate_notice(if defrost_denied && *self.native.borrow()==Some(climate.context) {
            "最大除霜未授权，请在车辆管理中重新允许本次会话"
        } else if climate.current().is_none() {
            if self.feed.snapshot().connected { "温控状态不可用，请读取车辆状态后重试" }
            else { "车辆未连接，操作未发送；当前为温控预设" }
        } else if !authorized || *self.native.borrow() != Some(climate.context) {
            "温控未授权，请在车辆管理中允许本次会话"
        } else if self.native_replies.lock().unwrap().len() >= 256 {
            "本次会话温控事务已达上限，请重新连接 CarPlay 后授权"
        } else {
            "温控操作未执行，请检查车辆状态或等待当前操作完成"
        });
        self.send(lane,VehicleState::live_climate_response(body,false))?;
        Ok(Some(None))
    }
    async fn wait_native(&self, lane: u8, mut pending: NativePending) -> io::Result<()> {
        let mut deadline = pending.deadline;
        if let (Some(id), Some(ack)) = (pending.request, pending.result.acknowledged.take()) {
            tokio::select! { biased;
                ack = ack => {
                    if ack.is_ok() && pending.current(self.feed.climate().context) {
                        self.send_native_response(lane, id, true)?;
                        pending.acknowledged = true;
                        self.climate_notice("车辆已确认温控命令，正在读取车辆状态");
                        deadline = tokio::time::Instant::now() + Duration::from_secs(25);
                    }
                }
                reply = tokio::time::timeout_at(deadline, &mut pending.result.reply) => {
                    let reply = reply.ok().and_then(Result::ok).unwrap_or_else(|| pending.missing_reply());
                    return self.native_finished(lane, pending, reply);
                }
            }
        }
        let reply = tokio::time::timeout_at(deadline, &mut pending.result.reply).await
            .ok().and_then(Result::ok).unwrap_or_else(|| pending.missing_reply());
        self.native_finished(lane, pending, reply)
    }

    fn send_native_response(&self, lane: u8, id: i64, confirmed: bool) -> io::Result<()> {
        let (response, waiters) = {
            let mut cache = self.native_replies.lock().unwrap();
            let transaction = cache.get_mut(&id).ok_or_else(|| failure("Ultra climate transaction missing"))?;
            if transaction.response.is_some() { return Ok(()); }
            let response = VehicleState::live_climate_response(&transaction.body, confirmed);
            transaction.response = Some(response.clone());
            (response, std::mem::take(&mut transaction.waiters))
        };
        let mut origin = Ok(());
        for (target, waiter) in waiters.into_iter().enumerate() {
            if let Some(waiter) = waiter {
                let sent = waiter.try_send(response.clone());
                if target == usize::from(lane) { origin = sent.map_err(failure); }
            }
        }
        origin
    }

    fn native_finished(&self, lane: u8, mut pending: NativePending, reply: ClimateReply) -> io::Result<()> {
        if let Some(id) = pending.request {
            let current = pending.current(self.feed.climate().context);
            let reply = if current || reply == ClimateReply::NotSent { reply } else { ClimateReply::Unconfirmed };
            let (confirmed, message) = match reply {
                ClimateReply::Confirmed { readback: true } => (true, "车辆已确认温控命令，已读取车辆状态"),
                ClimateReply::Confirmed { readback: false } => (true, "车辆已确认温控命令，状态读回失败，请刷新核对"),
                _ if pending.acknowledged => (true, "车辆已确认温控命令，状态读回未完成，请刷新核对"),
                ClimateReply::NotSent => (false, "温控命令未发送，请检查连接、授权或车辆状态"),
                ClimateReply::Rejected => (false, "车辆已明确拒绝本次温控命令"),
                _ => (false, "本次温控流程未完成；命令可能已生效，请在车辆管理中核对确认与读回状态"),
            };
            if !pending.acknowledged {
                self.send_native_response(lane, id, confirmed)?;
            }
            if current || !pending.acknowledged {
                self.climate_notice(message);
            }
            pending.request = None;
        }
        drop(pending);
        self.refresh()
    }
}

pub fn augment_info(bytes: Vec<u8>) -> Vec<u8> {
    if enabled() { Probe::new().augment_info(&bytes).expect("static Ultra description") } else { bytes }
}

fn package(kind: u32, message_type: u32, token: u64, body: &[u8]) -> io::Result<Vec<u8>> {
    if body.len() > MAX_PACKAGE - 32 { return Err(failure("Ultra package limit")); }
    let mut packet = vec![0; 32];
    packet[..4].copy_from_slice(&((body.len() + 32) as u32).to_be_bytes());
    packet[4..8].copy_from_slice(&kind.to_be_bytes());
    packet[16..20].copy_from_slice(&message_type.to_be_bytes());
    packet[20..28].copy_from_slice(&token.to_be_bytes());
    packet.extend_from_slice(body);
    Ok(packet)
}

pub async fn stream(listener: TcpListener, peer: IpAddr, shared: [u8;32], seed: u64, probe: Arc<Probe>, lane: u8) -> io::Result<()> {
    if lane > 1 { return Err(failure("invalid Ultra lane")); }
    let salt = format!("DataStream-Salt{seed}");
    let read = derive(&shared, salt.as_bytes(), b"DataStream-Output-Encryption-Key").map_err(failure)?;
    let write = derive(&shared, salt.as_bytes(), b"DataStream-Input-Encryption-Key").map_err(failure)?;
    let (socket, address) = tokio::time::timeout(Duration::from_secs(30), listener.accept()).await??;
    if address.ip() != peer { return Err(failure("Ultra peer mismatch")); }
    socket.set_nodelay(true)?;
    let (tx, rx) = mpsc::channel(16);
    {
        let mut outgoing = probe.outgoing.lock().unwrap();
        if outgoing.contains_key(&lane) { probe.revoke_climate_control(); }
        outgoing.insert(lane, tx.clone());
    }
    let _registration = Registration { probe: probe.clone(), lane, sender: tx };
    crate::diag::diag().event("ok", "ultra", format!("车辆状态通道 {lane} 已连接；有效值来自Tesla BLE"));
    duplex(socket, ControlCipher::new(read, write), probe.clone(), lane, rx).await
}

async fn duplex(socket: TcpStream, mut cipher: ControlCipher, probe: Arc<Probe>, lane: u8, mut outgoing: mpsc::Receiver<Vec<u8>>) -> io::Result<()> {
    let (mut rd, mut wr) = socket.into_split();
    let mut sealed = Vec::new();
    let mut plain = Vec::new();
    let mut read = [0;16384];
    let mut vehicle_updates=probe.feed.subscribe();
    let mut climate_updates=probe.feed.subscribe_climate();
    let mut refresh = tokio::time::interval(Duration::from_secs(5));
    refresh.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut pending: Vec<Pin<Box<dyn Future<Output = io::Result<()>> + Send + '_>>> = Vec::with_capacity(3);
    probe.refresh()?;
    loop {
        tokio::select! {
            updated=vehicle_updates.changed()=>{updated.map_err(failure)?;probe.refresh()?;}
            updated=climate_updates.changed()=>{updated.map_err(failure)?;probe.refresh()?;}
            _=refresh.tick()=>{
                probe.refresh()?;
                let climate=probe.feed.climate();
                if pending.is_empty() && *probe.native.borrow() == Some(climate.context) && climate.received_ms.is_none_or(|at| feed::now_ms().saturating_sub(at)>=10_000) {
                    if let Some(reading) = probe.start_native(climate.context,probe.native.subscribe(),None,None,[false;2]) {
                        pending.push(Box::pin(probe.wait_native(lane, reading)));
                    }
                }
            }
            (index, result) = poll_fn(|cx| {
                for (index, task) in pending.iter_mut().enumerate() {
                    if let Poll::Ready(result) = task.as_mut().poll(cx) {
                        return Poll::Ready((index, result));
                    }
                }
                Poll::Pending
            }), if !pending.is_empty() => {
                drop(pending.swap_remove(index));
                result?;
            }
            received = rd.read(&mut read) => {
                let n = received?;
                if n == 0 { return Ok(()); }
                if sealed.len() + n > MAX_PACKAGE { return Err(failure("Ultra encrypted buffer limit")); }
                sealed.extend_from_slice(&read[..n]);
                let (decrypted, used) = cipher.decrypt(&sealed).map_err(failure)?;
                sealed.drain(..used);
                if plain.len() + decrypted.len() > MAX_PACKAGE { return Err(failure("Ultra plaintext buffer limit")); }
                plain.extend(decrypted);
                while plain.len() >= 32 {
                    let size = u32::from_be_bytes(plain[..4].try_into().unwrap()) as usize;
                    if !(32..=MAX_PACKAGE).contains(&size) { return Err(failure("Ultra package size")); }
                    if plain.len() < size { break; }
                    // A TCP read may contain many legal requests. Drain queued
                    // output between packages instead of filling our own bounded
                    // reply channel before returning to select!.
                    while let Ok(message)=outgoing.try_recv() {
                        let bytes=cipher.encrypt(&package(ASYNC,COMMAND,0,&message)?).map_err(failure)?;
                        tokio::time::timeout(Duration::from_secs(3),wr.write_all(&bytes)).await??;
                        probe.trace.observe(false,lane,&message);
                    }
                    let kind = u32::from_be_bytes(plain[4..8].try_into().unwrap());
                    if kind == SYNC {
                        let token = u64::from_be_bytes(plain[20..28].try_into().unwrap());
                        let ack = cipher.encrypt(&package(REPLY, 0, token, &[])?).map_err(failure)?;
                        tokio::time::timeout(Duration::from_secs(3), wr.write_all(&ack)).await??;
                    }
                    if kind != REPLY {
                        probe.trace.observe(true,lane,&plain[32..size]);
                        match probe.native_write(lane,&plain[32..size])? {
                            Some(Some(request)) => pending.push(Box::pin(probe.wait_native(lane, request))),
                            Some(None) => {},
                            None => probe.handle(lane,&plain[32..size])?,
                        }
                    }
                    plain.drain(..size);
                    // A TCP read may contain many legal requests. Drain queued
                    // output between packages instead of filling our own bounded
                    // reply channel before returning to select!.
                    while let Ok(message)=outgoing.try_recv() {
                        let bytes=cipher.encrypt(&package(ASYNC,COMMAND,0,&message)?).map_err(failure)?;
                        tokio::time::timeout(Duration::from_secs(3),wr.write_all(&bytes)).await??;
                        probe.trace.observe(false,lane,&message);
                    }
                }
            }
            message = outgoing.recv() => {
                let Some(message) = message else { return Ok(()); };
                let bytes = cipher.encrypt(&package(ASYNC, COMMAND, 0, &message)?).map_err(failure)?;
                tokio::time::timeout(Duration::from_secs(3), wr.write_all(&bytes)).await??;
                probe.trace.observe(false,lane,&message);
            }
        }
    }
}

#[cfg(test)]
mod tests;

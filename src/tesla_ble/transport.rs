//! A single owned Tesla GATT connection on the existing private BlueZ bus.
use super::*;
use std::collections::VecDeque;
use zbus::export::futures_core::Stream;
#[derive(Debug)]
pub(super) struct Failure {
    pub(super) stage: &'static str,
    pub(super) cleanup_uncertain: bool,
}
impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Tesla BLE {}", self.stage)
    }
}
impl std::error::Error for Failure {}

pub struct Link {
    bus: Connection,
    owner: String,
    adapter: String,
    device: String,
    rx: String,
    tx: String,
    signals: zbus::MessageStream,
    frames: Frames,
    ready: VecDeque<Vec<u8>>,
    connected: bool,
    connect_pending: bool,
    notifying: bool,
    stage: &'static str,
    write_complete: std::sync::atomic::AtomicBool,
    closed: bool,
}
async fn next(stream: &mut zbus::MessageStream) -> Option<zbus::Result<zbus::Message>> {
    std::future::poll_fn(|cx| std::pin::Pin::new(&mut *stream).poll_next(cx)).await
}
async fn objects(bus: &Connection, owner: &str) -> Result<Objects> {
    Ok(
        Proxy::new(bus, owner, "/", "org.freedesktop.DBus.ObjectManager")
            .await?
            .call("GetManagedObjects", &())
            .await?,
    )
}
impl Link {
    /// Discovery is finite and matches Tesla's VIN-derived local name, not a generic UUID.
    pub async fn open(address: &str, name: &str, stop: watch::Receiver<bool>) -> Result<Self> {
        Self::open_on(address, name, stop, 0).await
    }
    pub async fn open_on(address: &str, name: &str, mut stop: watch::Receiver<bool>, adapter: u16) -> Result<Self> {
        if name.len() != 18
            || !name.starts_with('S')
            || !name.ends_with('C')
            || !name.as_bytes()[1..17].iter().all(|b| b.is_ascii_hexdigit())
        {
            return Err("invalid Tesla local name".into());
        }
        if *stop.borrow() {
            return Err("Tesla BLE cancelled before connection".into());
        }
        let mut link = Self::begin_on(address, stop.clone(), adapter).await?;
        link.prepare_checked(name, &mut stop).await?;
        Ok(link)
    }
    pub(super) async fn begin_on(address: &str, mut stop: watch::Receiver<bool>, adapter: u16) -> Result<Self> {
        let bus = tokio::select! {biased;_=stop.changed()=>return Err("Tesla BLE cancelled".into()),r=connect(address,Duration::from_secs(3))=>r?};
        let owner = zbus::fdo::DBusProxy::new(&bus).await?.get_name_owner(zbus::names::BusName::try_from("org.bluez")?).await?.to_string();
        Self::unprepared(bus, owner, adapter).await
    }
    async fn unprepared(bus: Connection, owner: String, adapter: u16) -> Result<Self> {
        let rule = zbus::MatchRule::builder().msg_type(zbus::message::Type::Signal).sender(owner.as_str())?.build();
        let signals = zbus::MessageStream::for_match_rule(rule, &bus, Some(128)).await?;
        Ok(Self { bus, owner, adapter: format!("/org/bluez/hci{adapter}"), device: String::new(), rx: String::new(), tx: String::new(), signals,
            frames: Frames::default(), ready: VecDeque::new(), connected: false, connect_pending: false, notifying: false, stage: "ble_scan_failed",
            write_complete: std::sync::atomic::AtomicBool::new(true), closed: false })
    }
    #[cfg(test)]
    pub(in crate::tesla_ble) async fn using_bus(bus: Connection, owner: String, name: &str, stop: &mut watch::Receiver<bool>) -> Result<Self> {
        let mut link = Self::unprepared(bus, owner, 0).await?;
        link.prepare_checked(name, stop).await?;
        Ok(link)
    }
    pub(super) async fn prepare_checked(&mut self, name: &str, stop: &mut watch::Receiver<bool>) -> Result<()> {
        if let Err(error) = self.prepare(name, stop).await {
            // Log only fixed causes, never VIN-derived names, addresses or payloads.
            let reason = match error.to_string().as_str() {
                "Tesla BLE requires powered adapter without another discovery" => "adapter_not_ready_or_busy",
                "Tesla BLE target not found" => "target_not_found",
                "Tesla BLE discovery cancelled" | "Tesla BLE cancelled before scan" | "Tesla BLE cancelled before connect" => "cancelled",
                _ => if error.downcast_ref::<zbus::Error>().is_some() {"dbus_call_failed"} else {"transport_failed"},
            };
            f50_server::diag_log!(Warn,"tesla","Tesla BLE setup failed stage={} reason={reason}",self.stage);
            if self.close().await.is_err() {
                return Err(Box::new(Failure { stage: "cleanup_failed", cleanup_uncertain: true }));
            }
            return Err(Box::new(Failure { stage: self.stage, cleanup_uncertain: false }));
        }
        Ok(())
    }
    async fn proxy<'a>(&'a self, path: &'a str, interface: &'a str) -> zbus::Result<Proxy<'a>> {
        Proxy::new(&self.bus, self.owner.as_str(), path, interface).await
    }
    async fn prepare(&mut self, name: &str, stop: &mut watch::Receiver<bool>) -> Result<()> {
        let adapter = Proxy::new(&self.bus, self.owner.as_str(), self.adapter.as_str(), "org.bluez.Adapter1").await?;
        if !adapter.get_property::<bool>("Powered").await? { return Err("Tesla BLE adapter is not powered".into()); }
        let until = tokio::time::Instant::now() + Duration::from_secs(15);
        while adapter.get_property::<bool>("Discovering").await? {
            self.stage = "ble_discovery_busy";
            if *stop.borrow() { return Err("Tesla BLE discovery wait cancelled".into()); }
            tokio::select! { biased;
                _ = stop.changed() => return Err("Tesla BLE discovery wait cancelled".into()),
                _ = tokio::time::sleep_until(until) => return Err("Tesla BLE discovery is occupied".into()),
                _ = tokio::time::sleep(Duration::from_millis(100)) => {}
            }
        }
        self.stage = "ble_scan_failed";
        adapter
            .call::<_, _, ()>(
                "SetDiscoveryFilter",
                &(HashMap::from([
                    ("Transport", Value::from("le")),
                    ("Pattern", Value::from(name)),
                ]),),
            )
            .await?;
        if *stop.borrow() {
            return Err("Tesla BLE cancelled before scan".into());
        }
        adapter.call::<_, _, ()>("StartDiscovery", &()).await?;
        drop(adapter);
        let scan=async {
            // The pattern filter reduces radio traffic. BlueZ merges filters, so still verify names.
            let until=tokio::time::Instant::now()+Duration::from_secs(15);
            loop {
                let message=tokio::select!{biased;_=stop.changed()=>return Err::<String,Box<dyn std::error::Error+Send+Sync>>("Tesla BLE discovery cancelled".into()),_=tokio::time::sleep_until(until)=>return Err("Tesla BLE target not found".into()),m=next(&mut self.signals)=>m};
                let message=message.ok_or("Tesla BLE discovery stream ended")??;
                let header=message.header();
                let path=match (header.interface().map(|s|s.as_str()),header.member().map(|s|s.as_str())){
                    (Some("org.freedesktop.DBus.ObjectManager"),Some("InterfacesAdded"))=>message.body().deserialize::<(OwnedObjectPath,Interfaces)>().ok().filter(|(_,i)|i.contains_key("org.bluez.Device1")).map(|(p,_)|p.to_string()),
                    (Some("org.freedesktop.DBus.Properties"),Some("PropertiesChanged"))=>message.body().deserialize::<(String,Properties,Vec<String>)>().ok().filter(|(i,p,_)|i=="org.bluez.Device1"&&p.keys().any(|k|matches!(k.as_str(),"RSSI"|"Name"|"ManufacturerData"|"ServiceData"))).and_then(|_|header.path().map(ToString::to_string)),
                    _=>None,
                };
                if let Some(path)=path.filter(|p|p.starts_with(&format!("{}/dev_",self.adapter))&&f50_server::phones::device_component(p).is_ok()){
                    let device=Proxy::new(&self.bus,self.owner.as_str(),path.as_str(),"org.bluez.Device1").await?;
                    if device.get_property::<String>("Name").await.ok().as_deref()==Some(name){return Ok(path);}
                }
            }
        }.await;
        let cleanup = self
            .proxy(&self.adapter, "org.bluez.Adapter1")
            .await?
            .call::<_, _, ()>("StopDiscovery", &())
            .await;
        self.device = scan?;
        cleanup?;
        self.stage = "ble_connect_failed";
        let target = Proxy::new(&self.bus, self.owner.as_str(), self.device.as_str(), "org.bluez.Device1").await?;
        if target.get_property::<bool>("Connected").await? {
            return Err("Tesla BLE target already owned by another connection".into());
        }
        if *stop.borrow() || stop.has_changed().is_err() {
            return Err("Tesla BLE cancelled before connect".into());
        }
        let connect_deadline = tokio::time::Instant::now() + Duration::from_secs(10);
        let setup_deadline = connect_deadline + Duration::from_secs(10);
        self.connected = true;
        self.connect_pending = true;
        let reply = {
            let connect = tokio::time::timeout_at(connect_deadline,
                target.call_with_flags::<_, _, ()>("Connect", Default::default(), &()));
            tokio::pin!(connect);
            tokio::select! { biased;
                result = &mut connect => result,
                // Allow an in-flight ownership conflict to arrive before cleanup.
                // Cancellation keeps the shorter D-Bus query budget and the original deadline.
                _ = stop.changed() => tokio::time::timeout(
                    self.bus.method_timeout().unwrap_or(Duration::from_secs(3)), connect).await?,
            }
        };
        match reply {
            Ok(Ok(Some(()))) => self.connect_pending = false,
            Ok(Ok(None)) => return Err(zbus::Error::InvalidReply.into()),
            Ok(Err(error)) => {
                drop(target);
                if matches!(error, zbus::Error::MethodError(..)) {
                    self.connect_pending = false;
                    if super::gatt::connection_owned_elsewhere(&error) {
                        self.connected = false;
                    }
                }
                return Err(error.into());
            }
            Err(error) => {
                // A lost reply does not invalidate an established link whose services are still resolving.
                if *stop.borrow() { return Err(error.into()); }
                let connected = tokio::select! { biased;
                    _ = stop.changed() => return Err("Tesla BLE connect cancelled".into()),
                    connected = target.get_property::<bool>("Connected") => connected.unwrap_or(false),
                };
                if !connected { return Err(error.into()); }
            }
        }
        drop(target);
        if *stop.borrow() { return Err("Tesla BLE connect cancelled".into()); }
        self.stage = "ble_gatt_failed";
        let gatt_deadline = setup_deadline.min(tokio::time::Instant::now() + Duration::from_secs(10));
        tokio::time::timeout_at(gatt_deadline,async{
            loop {
                tokio::select! { biased;
                    _ = stop.changed() => return Err::<(), Box<dyn std::error::Error + Send + Sync>>("Tesla BLE services cancelled".into()),
                    ready = async {
                        let device = self.proxy(&self.device, "org.bluez.Device1").await?;
                        let resolved = device.get_property::<bool>("ServicesResolved").await?;
                        let connected = device.get_property::<bool>("Connected").await?;
                        Ok::<_, zbus::Error>(connected && resolved)
                    } => if ready? { return Ok(()); },
                }
                tokio::select! { biased;
                    _ = stop.changed() => return Err("Tesla BLE services cancelled".into()),
                    _ = tokio::time::sleep(Duration::from_millis(50)) => {},
                }
            }
        }).await??;
        self.connect_pending = false;
        let paths =
            super::gatt::characteristics(&objects(&self.bus, &self.owner).await?, &self.device)?;
        self.rx = paths.rx;
        self.tx = paths.tx;
        let rule = zbus::MatchRule::builder()
            .msg_type(zbus::message::Type::Signal)
            .sender(self.owner.as_str())?
            .interface("org.freedesktop.DBus.Properties")?
            .member("PropertiesChanged")?
            .path_namespace(self.device.as_str())?
            .build();
        self.signals = zbus::MessageStream::for_match_rule(rule, &self.bus, Some(64)).await?;
        if *stop.borrow() {
            return Err("Tesla BLE cancelled before subscription".into());
        }
        self.notifying = true;
        self.proxy(&self.rx, "org.bluez.GattCharacteristic1")
            .await?
            .call::<_, _, ()>("StartNotify", &())
            .await?;
        Ok(())
    }
    pub(super) fn can_reuse(&self) -> bool {
        self.connected && self.notifying && self.write_complete.load(std::sync::atomic::Ordering::Acquire) && self.frames.is_idle()
    }
    pub(super) async fn alive(&self) -> bool {
        self.can_reuse() && match self.proxy(&self.device, "org.bluez.Device1").await {
            Ok(device) => device.get_property::<bool>("Connected").await.unwrap_or(false), Err(_) => false,
        }
    }
    pub async fn send(&self, message: &[u8], stop: &mut watch::Receiver<bool>) -> Result<()> {
        self.send_checked(message, stop, &|| Ok(()), &|| {}).await
    }
    pub(super) async fn send_checked(&self, message: &[u8], stop: &mut watch::Receiver<bool>, before_write: &(impl Fn() -> Result<()> + Sync), sending: &(impl Fn() + Sync)) -> Result<()> {
        let tx = self
            .proxy(&self.tx, "org.bluez.GattCharacteristic1")
            .await?;
        let chunks = Frames::chunks(message, 20)?;
        if *stop.borrow() { return Err("Tesla BLE write cancelled".into()); }
        if !self.can_reuse() { return Err("Tesla BLE incomplete frame before write".into()); }
        for (index, bytes) in chunks.into_iter().enumerate() {
            if *stop.borrow() {
                return Err("Tesla BLE write cancelled".into());
            }
            let options = HashMap::from([("type", Value::from("request"))]);
            let args = (bytes, options);
            tokio::select! { biased;
                _ = stop.changed() => return Err("Tesla BLE write cancelled".into()),
                result = async {
                    before_write()?;
                    if index == 0 {
                        self.write_complete.store(false, std::sync::atomic::Ordering::Release);
                    }
                    sending();
                    tx.call::<_, _, ()>("WriteValue", &args).await?;
                    Ok::<_, Box<dyn std::error::Error + Send + Sync>>(())
                } => result?,
            }
        }
        self.write_complete.store(true, std::sync::atomic::Ordering::Release);
        Ok(())
    }
    pub async fn receive(&mut self, stop: &mut watch::Receiver<bool>) -> Result<Vec<u8>> {
        self.receive_until_paused(stop, || false).await?
            .ok_or_else(|| "Tesla BLE read cancelled".into())
    }
    pub(super) async fn receive_until_paused(
        &mut self,
        stop: &mut watch::Receiver<bool>,
        handoff: impl Fn() -> bool,
    ) -> Result<Option<Vec<u8>>> {
        loop {
            let stopped = *stop.borrow() || stop.has_changed().is_err();
            if stopped {
                if !handoff() || self.frames.is_idle() { return Ok(None); }
            } else if let Some(packet) = self.ready.pop_front() {
                return Ok(Some(packet));
            }
            let message = tokio::select! { biased;
                _ = stop.changed(), if !stopped => continue,
                message = next(&mut self.signals) => message,
            };
            let message = message.ok_or("Tesla BLE stream ended")??;
            let header = message.header();
            if header.interface().map(|s| s.as_str()) != Some("org.freedesktop.DBus.Properties")
                || header.member().map(|s| s.as_str()) != Some("PropertiesChanged")
            {
                continue;
            }
            let (interface, mut changed, invalidated): (String, Properties, Vec<String>) =
                message.body().deserialize()?;
            if header.path().map(|p| p.as_str()) == Some(&self.device)
                && interface == "org.bluez.Device1"
            {
                if changed
                    .get("Connected")
                    .and_then(|v| bool::try_from(v).ok())
                    == Some(false)
                    || invalidated.iter().any(|s| s == "Connected")
                {
                    return Err("Tesla BLE target disconnected".into());
                }
            }
            if header.path().map(|p| p.as_str()) == Some(&self.rx)
                && interface == "org.bluez.GattCharacteristic1"
            {
                if let Some(value) = changed.remove("Value") {
                    let chunk: Vec<u8> = value.try_into()?;
                    let packets = self.frames.receive(&chunk, Instant::now())?;
                    if self.ready.len() + packets.len() > 16 {
                        return Err("Tesla BLE receive queue full".into());
                    }
                    self.ready.extend(packets);
                }
            }
        }
    }
    async fn disconnected(&self) -> bool {
        match self.proxy(&self.device, "org.bluez.Device1").await {
            Ok(device) => device.get_property::<bool>("Connected").await.ok() == Some(false),
            Err(_) => false,
        }
    }
    pub async fn close(&mut self) -> Result<()> {
        if self.closed { return Ok(()); }
        let mut failed = false;
        let disconnected = self.connected && self.disconnected().await;
        if self.notifying && !disconnected {
            failed = async { self.proxy(&self.rx, "org.bluez.GattCharacteristic1").await?.call::<_,_,()>("StopNotify", &()).await }.await.is_err();
        }
        if self.connected && (!disconnected || self.connect_pending) {
            let result = async { self.proxy(&self.device, "org.bluez.Device1").await?.call::<_,_,()>("Disconnect", &()).await }.await;
            if result.is_ok() {
                self.connect_pending = false;
            }
            failed |= result.is_err();
        }
        if failed && !self.connect_pending && self.disconnected().await { failed = false; }
        failed |= self.bus.clone().close().await.is_err();
        if failed { return Err(Box::new(Failure { stage: "cleanup_failed", cleanup_uncertain: true })); }
        self.notifying = false;
        self.connected = false;
        self.closed = true;
        Ok(())
    }

}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;
    #[tokio::test]
    async fn retirement_stops_remaining_command_fragments() {
        let (_server, bus, remote) = super::super::gatt::tests::fixture().await;
        let (_stop, mut stop) = watch::channel(false);
        let mut link = Link::using_bus(bus, ":1.42".into(), "S0000000000000000C", &mut stop)
            .await.unwrap();
        let (phone, generation) = watch::channel(true);
        let result = link.send_checked(&[7; 67], &mut stop, &|| {
            if f50_server::vehicle::current_phone(&generation) { Ok(()) }
            else { Err("test phone retired".into()) }
        }, &|| { phone.send_replace(false); }).await;
        assert_eq!(result.unwrap_err().to_string(), "test phone retired");
        assert_eq!(remote.writes.lock().unwrap().len(), 1);
        assert!(!link.can_reuse(), "a partially sent command requires cleanup");
        link.close().await.unwrap();
    }

    #[tokio::test]
    async fn actual_gatt_transport_discovers_writes_receives_and_releases_its_target() {
        let (_server, bus, remote) = super::super::gatt::tests::fixture().await;
        let (_stop, mut rx) = watch::channel(false);
        let mut link = Link::using_bus(bus, ":1.42".into(), "S0000000000000000C", &mut rx)
            .await
            .unwrap();
        let started = std::sync::atomic::AtomicUsize::new(0);
        link.send_checked(&[7; 67], &mut rx, &|| Ok(()), &|| { started.fetch_add(1, Ordering::SeqCst); }).await.unwrap();
        let writes = remote.writes.lock().unwrap().clone();
        assert_eq!(started.load(Ordering::SeqCst), writes.len());
        assert!(writes.iter().all(|w| w.len() <= 20));
        assert_eq!(
            writes.concat(),
            Frames::chunks(&[7; 67], 20).unwrap().concat()
        );
        assert_eq!(link.receive(&mut rx).await.unwrap(), vec![8, 9]);
        assert_eq!(link.receive(&mut rx).await.unwrap(), vec![7]);
        link.close().await.unwrap();
        assert!(!remote.connected.load(Ordering::SeqCst));
        assert_eq!(remote.unsubscribes.load(Ordering::SeqCst), 1);
        assert_eq!(remote.disconnects.load(Ordering::SeqCst), 1);
    }
}

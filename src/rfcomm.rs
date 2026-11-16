//! Nonblocking RFCOMM ownership; a session closes its FD before acknowledging release.
use crate::{
    bluetooth::{Channel, Manager},
};
use f50_core::{bootstrap::Bootstrap, mfi::Identity, wireless::Endpoint};
use std::{
    os::fd::{AsRawFd, OwnedFd},
    sync::Arc,
    time::{Duration, Instant},
};
use tokio::io::unix::AsyncFd;
/// BlueZ keeps a descriptor for the socket passed through Profile1.NewConnection.
/// Closing our duplicate alone leaves that transport connected in the daemon.
pub struct Socket(OwnedFd);
impl Socket {
    pub fn new(fd: OwnedFd) -> crate::RuntimeResult<Self> {
        validate(&fd)?;
        Ok(Self(fd))
    }
    #[cfg(test)]
    pub(crate) fn test_unix(fd: std::os::unix::net::UnixStream) -> Self { Self(fd.into()) }
}
impl AsRawFd for Socket {
    fn as_raw_fd(&self) -> std::os::fd::RawFd { self.0.as_raw_fd() }
}
impl Drop for Socket {
    fn drop(&mut self) {
        // SAFETY: this owns a live, validated RFCOMM socket. Shutdown affects the
        // shared transport before OwnedFd closes our copy, including cancellation.
        let _ = unsafe { libc::shutdown(self.as_raw_fd(), libc::SHUT_RDWR) };
    }
}
pub fn validate(fd: &OwnedFd) -> crate::RuntimeResult<()> {
    #[cfg(target_os = "linux")]
    {
        let mut domain: libc::c_int = 0;
        let mut len = std::mem::size_of_val(&domain) as libc::socklen_t;
        // SAFETY: domain and len are valid writable buffers; fd is owned and live.
        if unsafe {
            libc::getsockopt(
                fd.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_DOMAIN,
                (&mut domain as *mut libc::c_int).cast(),
                &mut len,
            )
        } != 0
            || domain != libc::AF_BLUETOOTH
        {
            return Err("BlueZ did not supply a Bluetooth socket".into());
        }
        let mut protocol: libc::c_int = 0;
        if unsafe {
            libc::getsockopt(
                fd.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_PROTOCOL,
                (&mut protocol as *mut libc::c_int).cast(),
                &mut len,
            )
        } != 0
            || protocol != 3
        {
            return Err("BlueZ did not supply RFCOMM".into());
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = fd;
        return Err("RFCOMM requires Linux".into());
    }
    #[allow(unreachable_code)]
    Ok(())
}
async fn read(fd: &AsyncFd<Socket>, buffer: &mut [u8]) -> std::io::Result<usize> {
    loop {
        let mut ready = fd.readable().await?;
        match ready.try_io(|inner| {
            // SAFETY: buffer has the stated writable length and fd is live.
            let n = unsafe {
                libc::read(
                    inner.get_ref().as_raw_fd(),
                    buffer.as_mut_ptr().cast(),
                    buffer.len(),
                )
            };
            if n < 0 {
                Err(std::io::Error::last_os_error())
            } else {
                Ok(n as usize)
            }
        }) {
            Ok(value) => return value,
            Err(_) => continue,
        }
    }
}
async fn write(fd: &AsyncFd<Socket>, bytes: &[u8]) -> std::io::Result<()> {
    let mut offset = 0;
    while offset < bytes.len() {
        let mut ready = fd.writable().await?;
        match ready.try_io(|inner| {
            // SAFETY: bytes is readable for its length; MSG_NOSIGNAL prevents peer EOF terminating the process.
            #[cfg(target_os = "linux")]
            let n = unsafe {
                libc::send(
                    inner.get_ref().as_raw_fd(),
                    bytes[offset..].as_ptr().cast(),
                    bytes.len() - offset,
                    libc::MSG_NOSIGNAL,
                )
            };
            #[cfg(not(target_os = "linux"))]
            let n = unsafe {
                libc::write(
                    inner.get_ref().as_raw_fd(),
                    bytes[offset..].as_ptr().cast(),
                    bytes.len() - offset,
                )
            };
            if n < 0 {
                Err(std::io::Error::last_os_error())
            } else if n == 0 {
                Err(std::io::ErrorKind::WriteZero.into())
            } else {
                Ok(n as usize)
            }
        }) {
            Ok(n) => offset += n?,
            Err(_) => continue,
        }
    }
    Ok(())
}
pub async fn run(
    channel: Channel,
    manager: Arc<Manager>,
    endpoint: Arc<Endpoint>,
    identity: Arc<dyn Identity>,
    hub: Arc<f50_server::Hub>,
) -> crate::RuntimeResult<()> {
    let epoch = channel.epoch;
    let result = session(channel, endpoint, identity, &hub).await;
    // session() has returned and dropped its only FD before clearing this exact generation.
    manager.complete(epoch);
    result
}
async fn session(
    channel: Channel,
    endpoint: Arc<Endpoint>,
    identity: Arc<dyn Identity>,
    hub: &f50_server::Hub,
) -> crate::RuntimeResult<()> {
    let selection=channel.selection;
    let device=channel.device;
    let mut stop = channel.stop;
    if *stop.borrow() || !hub.phones.is_current(selection) {
        return Ok(());
    }
    let raw = channel.fd.as_raw_fd();
    // SAFETY: fcntl acts on this owned FD; all flags are preserved except nonblocking enablement.
    let flags = unsafe { libc::fcntl(raw, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(raw, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    let d = f50_server::diag::diag();
    d.session_begin("rfcomm");
    d.event("ok", "bt", "蓝牙 RFCOMM 通道已连接");
    d.link_step("bluetooth", "active", "蓝牙已连接，iAP2 握手中");
    let result = drive(channel.fd, &mut stop, &endpoint, identity.as_ref(), hub, selection, &device).await;
    if !hub.phones.is_current(selection) {return result;}
    let handed_off = d.link().bluetooth == "ok";
    match &result {
        Ok(()) => {
            d.event("info", "bt", "蓝牙 RFCOMM 通道已关闭");
            if !handed_off && d.link().bluetooth != "fail" {
                d.link_fail("bluetooth", "蓝牙通道在认证完成前关闭", "让 iPhone 靠近接收端并保持解锁，点“连接 iPhone”重试。");
            }
        }
        Err(e) => {
            d.event("warn", "bt", format!("蓝牙 RFCOMM 通道异常结束：{e}"));
            if !handed_off {
                d.link_fail("bluetooth", format!("蓝牙通道异常：{e}"), "点“连接 iPhone”重试；反复失败可在诊断页重置蓝牙适配器。");
            }
        }
    }
    d.session_end_without_control("蓝牙通道结束，未建立 CarPlay 控制连接");
    result
}
async fn drive(
    fd: Socket,
    stop: &mut tokio::sync::watch::Receiver<bool>,
    endpoint: &Arc<Endpoint>,
    identity: &dyn Identity,
    hub: &f50_server::Hub,
    selection: u64,
    device: &str,
) -> crate::RuntimeResult<()> {
    let mut phone_changes=hub.phones.subscribe();
    let d = f50_server::diag::diag();
    let fd = AsyncFd::new(fd)?;
    let mut bootstrap = Bootstrap::new(false, 0).map_err(|e| format!("iAP2 start: {e:?}"))?;
    let mut vehicle_updates=hub.vehicle.subscribe();
    let vehicle=hub.vehicle.snapshot();
    bootstrap.set_vehicle(vehicle.enabled || !vehicle.last_readings.is_empty(),vehicle.carplay_values(),0).map_err(|e|format!("iAP2 vehicle: {e:?}"))?;
    let mut stage = bootstrap.stage();
    let mut carplay_available = None;
    f50_server::diag_echo!(Info, "iap2", "IAP2_STAGE {stage}");
    let started = Instant::now();
    let mut buffer = [0u8; 16384];
    loop {
        if *stop.borrow() || !hub.phones.is_current(selection) { break; }
        if bootstrap.ready() && bootstrap.stage() != stage {
            // The phone may already be on Wi-Fi and connect as soon as it reads our
            // invitation. Publish authenticated admission before the socket write yields.
            if !hub.phones.handoff(selection, device) { break; }
            hub.open_pair_setup();
        }
        let output = bootstrap.output();
        if !output.is_empty() {
            tokio::select! {
                biased;
                _=stop.changed()=>break,
                _=hub.phones.changed_since(selection)=>break,
                r=tokio::time::timeout(Duration::from_secs(3),write(&fd,&output))=>{r??;}
            }
        }
        if *stop.borrow() || !hub.phones.is_current(selection) { break; }
        if bootstrap.carplay_available() != carplay_available {
            carplay_available = bootstrap.carplay_available();
            if let Some(available) = carplay_available {
                f50_server::diag_log!(Info, "iap2", "IAP2_WIRELESS_CARPLAY available={available}");
            }
        }
        if bootstrap.stage() != stage {
            stage = bootstrap.stage();
            f50_server::diag_echo!(Info, "iap2", "IAP2_STAGE {stage}");
            match stage {
                "ACCESSORY_IDENTIFYING" => d.link_step("bluetooth", "active", "配件识别中"),
                "ACCESSORY_AUTHENTICATING" => d.link_step("bluetooth", "active", "MFi 配件认证中"),
                "WIFI_HANDOFF_PENDING" | "WIFI_CONFIGURATION_SENT" | "CARPLAY_INVITATION_SENT" => {
                    // The TCP task can advance while the invitation write is pending.
                    if !hub.has_phone_session() {
                        d.link_step("bluetooth", "ok", "MFi 认证完成");
                        let text = match stage {
                            "WIFI_CONFIGURATION_SENT" => "已发送热点配置，等待 iPhone 加入热点",
                            "CARPLAY_INVITATION_SENT" => "已发送 CarPlay 会话邀请，等待 Wi-Fi 控制连接",
                            _ => "等待 iPhone 请求热点信息",
                        };
                        d.link_step("wifi", "active", text);
                    }
                }
                "ACCESSORY_AUTH_FAILED" => d.link_fail("bluetooth", "iAP2 配件认证失败", "检查自检中的“配件身份”；导出诊断包以便排查。"),
                _ => {}
            }
            if let Some((kind, text)) = iap2_event(stage) {
                d.event(kind, "iap2", text);
            }
        }
        tokio::select! {
            _=stop.changed()=>break,
            result=vehicle_updates.changed()=>{
                if result.is_err(){break;}
                let vehicle=vehicle_updates.borrow_and_update().clone();
                bootstrap.set_vehicle(vehicle.enabled || !vehicle.last_readings.is_empty(),vehicle.carplay_values(),started.elapsed().as_millis() as u64).map_err(|e|format!("iAP2 vehicle: {e:?}"))?;
            },
            _=phone_changes.changed()=>{if !hub.phones.is_current(selection){break}},
            result=read(&fd,&mut buffer)=>{let n=result?;if n==0{break}bootstrap.feed(&buffer[..n],endpoint,identity,started.elapsed().as_millis() as u64).map_err(|e|format!("iAP2: {e:?}"))?;},
            _=tokio::time::sleep(Duration::from_millis(100))=>{bootstrap.advance(started.elapsed().as_millis() as u64).map_err(|e|format!("iAP2 deadline: {e:?}"))?;}
        }

    }
    bootstrap.stop();
    Ok(())
}
fn iap2_event(stage: &str) -> Option<(&'static str, &'static str)> {
    Some(match stage {
        "ACCESSORY_IDENTIFYING" => ("info", "iAP2 链路建立，配件识别中"),
        "ACCESSORY_AUTHENTICATING" => ("info", "iAP2 配件认证中"),
        "WIFI_HANDOFF_PENDING" => ("ok", "iAP2 鉴权通过，等待热点配置请求"),
        "WIFI_CONFIGURATION_SENT" => ("info", "已发送 Wi-Fi 热点配置"),
        "CARPLAY_INVITATION_SENT" => ("info", "已发送 CarPlay 会话邀请"),
        "ACCESSORY_AUTH_FAILED" => ("error", "iAP2 配件认证失败"),
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use f50_core::{framing::{Csm, CsmDecoder}, link::{Event, Link, State}, mfi::parameter};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    struct Synthetic;
    impl Identity for Synthetic {
        fn certificate(&self) -> &[u8] { b"SYNTHETIC" }
        fn sign_digest(&self, _: &[u8; 32]) -> f50_core::Result<[u8; 64]> { Ok([0; 64]) }
    }
    fn endpoint() -> Arc<Endpoint> {
        Arc::new(Endpoint {
            name: "synthetic".into(), model: "synthetic".into(), manufacturer: "test".into(),
            serial: "synthetic".into(), bluetooth_mac: [2; 6], ssid: "synthetic".into(),
            device_id: "02:10:20:30:40:50".into(),
            password: zeroize::Zeroizing::new("not-a-real-password".into()), channel: 36, security: 2,
            addresses: vec!["192.0.2.1".parse().unwrap()], airplay_port: 7000,
            pairing_public_key: [3; 32], source_version: "366.0".into(),
        })
    }
    async fn shared_socket_closes(cancel: bool) {
        let (receiver, phone) = std::os::unix::net::UnixStream::pair().unwrap();
        receiver.set_nonblocking(true).unwrap();
        phone.set_nonblocking(true).unwrap();
        // BlueZ retains conn->io after passing the same socket through NewConnection.
        let bluez_copy = receiver.try_clone().unwrap();
        let (hub, _) = f50_server::Hub::new("synthetic".into(), "https://test.invalid".into());
        let device = "/org/bluez/hci0/dev_02_00_00_00_00_01";
        hub.phones.initialize(Some(device)).unwrap();
        let selection = hub.phones.epoch();
        let (stop, mut stopped) = tokio::sync::watch::channel(false);
        let task = tokio::spawn(async move {
            drive(Socket(receiver.into()), &mut stopped, &endpoint(), &Synthetic, &hub, selection, device).await
        });
        let mut peer = tokio::net::UnixStream::from_std(phone).unwrap();
        let mut bytes = [0; 256];
        assert!(tokio::time::timeout(Duration::from_secs(1), peer.read(&mut bytes)).await.unwrap().unwrap() > 0);
        if cancel {
            task.abort();
            assert!(task.await.unwrap_err().is_cancelled());
        } else {
            stop.send(true).unwrap();
            tokio::time::timeout(Duration::from_secs(1), task).await.unwrap().unwrap().unwrap();
        }
        let closed = tokio::time::timeout(Duration::from_secs(1), peer.read_to_end(&mut Vec::new())).await;
        assert!(closed.is_ok(), "stopping RFCOMM must close the transport even while BlueZ retains its descriptor");
        closed.unwrap().unwrap();
        drop(bluez_copy);
    }
    #[tokio::test]
    async fn stopping_rfcomm_closes_the_socket_retained_by_bluez() { shared_socket_closes(false).await; }
    #[tokio::test]
    async fn cancelling_rfcomm_closes_the_socket_retained_by_bluez() { shared_socket_closes(true).await; }
    #[tokio::test]
    async fn discarded_channel_closes_the_socket_before_session_start() {
        let (receiver, phone) = std::os::unix::net::UnixStream::pair().unwrap();
        phone.set_nonblocking(true).unwrap();
        let bluez_copy = receiver.try_clone().unwrap();
        let (_, stop) = tokio::sync::watch::channel(false);
        drop(Channel {
            fd: Socket(receiver.into()), epoch: 1, selection: 1,
            device: "/org/bluez/hci0/dev_02_00_00_00_00_01".into(), stop,
        });
        let mut phone = tokio::net::UnixStream::from_std(phone).unwrap();
        assert_eq!(tokio::time::timeout(Duration::from_secs(1), phone.read(&mut [0; 1])).await.unwrap().unwrap(), 0);
        drop(bluez_copy);
    }
    struct Peer {
        socket: tokio::net::UnixStream,
        link: Link,
        csm: CsmDecoder,
    }
    impl Peer {
        async fn flush(&mut self) {
            self.socket.write_all(&self.link.take_output()).await.unwrap();
        }
        async fn receive(&mut self) -> Vec<Csm> {
            let mut bytes = [0; 16384];
            let n = tokio::time::timeout(Duration::from_secs(1), self.socket.read(&mut bytes)).await.unwrap().unwrap();
            assert!(n > 0);
            self.link.feed(&bytes[..n], 0).unwrap();
            let mut messages = Vec::new();
            while let Some(event) = self.link.event() {
                if let Event::Control(bytes) = event {
                    self.csm.feed(&bytes, |m| messages.push(m)).unwrap();
                }
            }
            self.flush().await;
            messages
        }
        async fn send(&mut self, messages: &[Csm]) {
            let bytes = messages.iter().flat_map(|m| m.encode().unwrap()).collect::<Vec<_>>();
            self.link.send_control(&bytes, 0).unwrap();
            self.flush().await;
        }
        async fn expect(&mut self, id: u16) {
            tokio::time::timeout(Duration::from_secs(1), async {
                loop { if self.receive().await.iter().any(|m| m.id == id) { break; } }
            }).await.unwrap();
        }
    }
    #[tokio::test]
    async fn authenticated_handoff_is_admitted_before_the_invitation_write_can_block() {
        let (receiver, phone) = std::os::unix::net::UnixStream::pair().unwrap();
        receiver.set_nonblocking(true).unwrap();
        phone.set_nonblocking(true).unwrap();
        let mut backpressure = receiver.try_clone().unwrap();
        let endpoint = endpoint();
        let (hub, _) = f50_server::Hub::new("synthetic".into(), "https://test.invalid".into());
        let device = "/org/bluez/hci0/dev_02_00_00_00_00_01";
        hub.phones.initialize(Some(device)).unwrap();
        let selection = hub.pause_phone().unwrap();
        hub.set_pair_setup_length(Duration::from_secs(120));
        let (stop, mut stopped) = tokio::sync::watch::channel(false);
        let task = tokio::spawn({
            let hub = hub.clone();
            async move { drive(Socket(receiver.into()), &mut stopped, &endpoint, &Synthetic, &hub, selection, device).await }
        });
        let mut peer = Peer { socket: tokio::net::UnixStream::from_std(phone).unwrap(), link: Link::default(), csm: CsmDecoder::default() };
        peer.link.start(0).unwrap();
        peer.flush().await;
        while peer.link.state != State::Ready { peer.receive().await; }
        peer.send(&[Csm { id: 0x1d00, body: vec![] }]).await;
        peer.expect(0x1d01).await;
        peer.send(&[Csm { id: 0x1d02, body: vec![] }, Csm { id: 0xaa00, body: vec![] }]).await;
        peer.expect(0xaa01).await;
        peer.send(&[Csm { id: 0xaa02, body: parameter(0, &[0; 32]).unwrap() }]).await;
        peer.expect(0xaa03).await;
        assert!(!hub.phones.snapshot().admission, "unauthenticated peers cannot open admission");
        assert!(hub.pair_setup_remaining().is_zero());

        // Force the real output write to yield, exactly where an already associated phone
        // can reach the TCP listener before the RFCOMM driver gets scheduled again.
        loop {
            match std::io::Write::write(&mut backpressure, &[0; 8192]) {
                Ok(n) => assert!(n > 0),
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => break,
                Err(e) => panic!("synthetic socket: {e}"),
            }
        }
        peer.send(&[Csm { id: 0xaa05, body: vec![] }, Csm { id: 0x4300, body: vec![] }]).await;
        let admitted = tokio::time::timeout(Duration::from_secs(1), async {
            while !hub.phones.snapshot().admission { tokio::task::yield_now().await; }
        }).await.is_ok();
        let pairing_open = !hub.pair_setup_remaining().is_zero();
        stop.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(1), task).await.unwrap().unwrap().unwrap();
        assert!(admitted && pairing_open, "authenticated admission and pair-setup must precede the yielding invitation write");
    }
}

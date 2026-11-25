use super::*;
use crate::bluetooth::recovery_tests::{Remote, phones_fixture};
use f50_server::{
    Hub,
    receiver::{Credentials, InfoBase, Receiver},
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

const A: &str = "/org/bluez/hci0/dev_00_11_22_33_44_55";
const B: &str = "/org/bluez/hci0/dev_00_11_22_33_44_66";
struct NoIdentity;
impl f50_core::mfi::Identity for NoIdentity {
    fn certificate(&self) -> &[u8] {
        &[]
    }
    fn sign_digest(&self, _: &[u8; 32]) -> f50_core::Result<[u8; 64]> {
        Err(f50_core::Error::Authentication)
    }
}
struct Fixture {
    admin: Arc<Admin>,
    a: Arc<Remote>,
    b: Arc<Remote>,
    _bus: zbus::Connection,
    _dir: tempfile::TempDir,
    web: tokio::task::JoinHandle<()>,
    receiver: tokio::task::JoinHandle<std::io::Result<()>>,
    address: std::net::SocketAddr,
    control: std::net::SocketAddr,
    stop: watch::Sender<bool>,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        self.web.abort();
        self.receiver.abort();
    }
}
async fn wait(mut condition: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(1), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
    })
    .await
    .expect("synthetic state transition");
}
impl Fixture {
    async fn new() -> Self {
        Self::with_profile_timeout(Duration::from_millis(80)).await
    }
    async fn with_profile_timeout(timeout: Duration) -> Self {
        let (mut manager, bus, a, b, old, dir) = phones_fixture().await;
        crate::bluetooth::recovery_tests::set_profile_timeout(&mut manager, timeout);
        let (hub, commands) = Hub::with_phones(
            "123456".into(),
            "https://test.invalid".into(),
            old.phones.clone(),
        );
        assert!(hub.phones.handoff(0, A));
        a.fail_connect.store(true, Ordering::Release);
        b.fail_connect.store(true, Ordering::Release);
        let web = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = web.local_addr().unwrap();
        let router = f50_server::router(hub.clone());
        let web = tokio::spawn(async move {
            axum::serve(web, router).await.unwrap();
        });
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let control = listener.local_addr().unwrap();
        let credentials = Arc::new(Credentials {
            pairing_store: None,
            endpoint: None,
            pairing_id: b"synthetic-accessory".to_vec(),
            signing_seed: zeroize::Zeroizing::new([0; 32]),
            mfi: Arc::new(NoIdentity),
            info: Vec::new(),
            info_base: InfoBase {
                name: "synthetic".into(),
                model: "synthetic".into(),
                manufacturer: "synthetic".into(),
                device_id: "02:00:00:00:00:01".into(),
                bluetooth_mac: "02:00:00:00:00:01".into(),
            },
            width: 800,
            height: 480,
        });
        let (stop, stopped) = watch::channel(false);
        let receiver = tokio::spawn(
            Receiver {
                credentials,
                hub: hub.clone(),
                pairing_window: Duration::from_secs(120),
            }
            .run(listener, commands, stopped),
        );
        let admin = Admin::new(
            manager,
            hub,
            "https://test.invalid".into(),
            dir.path().join("cowplay.uci"),
            dir.path().join("config"),
            dir.path().to_owned(),
            "cert".into(),
            "key".into(),
            address,
            control,
            None,
            (800, 480),
        )
        .unwrap();
        Self {
            admin,
            a,
            b,
            _bus: bus,
            _dir: dir,
            web,
            receiver,
            address,
            control,
            stop,
        }
    }
    async fn screen(&self) -> reqwest::Upgraded {
        let hub = &self.admin.hub;
        let client = hub
            .clients
            .admit_token(&hub.clients.token(), "screen", "synthetic-screen", "", "")
            .unwrap();
        let response = reqwest::Client::new()
            .get(format!("http://{}/ws", self.address))
            .header("Origin", "https://test.invalid")
            .header(
                "Cookie",
                format!("{}={}", f50_server::clients::COOKIE, client.id),
            )
            .header("Connection", "Upgrade")
            .header("Upgrade", "websocket")
            .header("Sec-WebSocket-Version", "13")
            .header("Sec-WebSocket-Key", "dGhlIHNhbXBsZSBub25jZQ==")
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), 101);
        let mut socket = response.upgrade().await.unwrap();
        let hello = serde_json::json!({"takeover": false}).to_string();
        let mask = [1u8, 2, 3, 4];
        let mut frame = vec![0x81];
        if hello.len() < 126 {
            frame.push(0x80 | hello.len() as u8);
        } else {
            frame.push(0xfe);
            frame.extend_from_slice(&(hello.len() as u16).to_be_bytes());
        }
        frame.extend_from_slice(&mask);
        frame.extend(hello.bytes().enumerate().map(|(i, b)| b ^ mask[i % 4]));
        socket.write_all(&frame).await.unwrap();
        wait(|| hub.viewer_active()).await;
        socket
    }
    async fn phone(&self) -> TcpStream {
        let socket = TcpStream::connect(self.control).await.unwrap();
        wait(|| self.admin.hub.has_phone_session()).await;
        socket
    }
    async fn cmd(&self, cmd: &str, id: Option<&str>) {
        crate::console::run_cmd(
            &self.admin,
            crate::console::Cmd {
                cmd: cmd.into(),
                id: id.map(str::to_owned),
                generation: None,
            },
        )
        .await
        .unwrap();
    }
}

#[tokio::test]
async fn sixty_seconds_releases_phone_once_and_web_stays_available() {
    let f = Fixture::new().await;
    let mut phone = f.phone().await;
    let screen = f.screen().await;
    let now = Instant::now();
    f.admin.standby_step(now).await;
    drop(screen);
    wait(|| !f.admin.hub.viewer_active()).await;
    let now = f.admin.hub.viewer_offline_since();
    f.admin.standby_step(now).await;
    for i in 1..=5 {
        f.cmd("connect", None).await;
        f.admin
            .standby_step(now + Duration::from_secs(i * 10))
            .await;
    }
    f.admin.standby_step(now + Duration::from_secs(59)).await;
    assert!(f.admin.hub.has_phone_session());
    assert_eq!(f.a.disconnects.load(Ordering::Acquire), 0);
    f.admin.standby_step(now + IDLE).await;
    assert!(!f.admin.hub.has_phone_session());
    assert!(!f.admin.user_stopped());
    let count = f.a.disconnects.load(Ordering::Acquire);
    assert!(count > 0);
    let mut byte = [0];
    assert!(matches!(phone.read(&mut byte).await, Ok(0) | Err(_)));
    for i in 2..=4 {
        f.admin.standby_step(now + IDLE * i).await;
    }
    assert_eq!(
        f.a.disconnects.load(Ordering::Acquire),
        count,
        "one completed idle transition"
    );
    assert_eq!(
        f.a.calls.load(Ordering::Acquire),
        0,
        "HTTP requests cannot call an absent screen's phone"
    );
    assert!(
        reqwest::get(format!("http://{}/health", f.address))
            .await
            .unwrap()
            .status()
            .is_success()
    );
    assert!(
        f.admin
            .manager
            .saved_phones()
            .await
            .unwrap()
            .iter()
            .any(|p| p.id == A)
    );
    let _screen = f.screen().await;
    f.admin
        .standby_step(now + IDLE * 4 + Duration::from_secs(1))
        .await;
    assert_eq!(
        f.a.calls.load(Ordering::Acquire),
        1,
        "returning screen resumes the saved phone invitation"
    );
    assert!(
        !f.admin.hub.phones.snapshot().admission,
        "only a fresh iAP2 handoff may admit the phone"
    );
}

#[tokio::test]
async fn short_screen_loss_preserves_phone_and_selection() {
    let f = Fixture::new().await;
    let _phone = f.phone().await;
    let screen = f.screen().await;
    let now = Instant::now();
    f.admin.standby_step(now).await;
    let epoch = f.admin.hub.phones.epoch();
    drop(screen);
    wait(|| !f.admin.hub.viewer_active()).await;
    let now = f.admin.hub.viewer_offline_since();
    f.admin.standby_step(now).await;
    f.admin.standby_step(now + Duration::from_secs(59)).await;
    let _screen = f.screen().await;
    f.admin.standby_step(now + Duration::from_secs(61)).await;
    assert!(f.admin.hub.has_phone_session());
    assert_eq!(f.admin.hub.phones.epoch(), epoch);
    assert_eq!(f.a.disconnects.load(Ordering::Acquire), 0);
}

#[tokio::test]
async fn phone_command_saved_bond_can_resume_first_handoff_after_startup() {
    let f = Fixture::new().await;
    // Service startup restores the Bluetooth selection before any AirPlay pairing record exists.
    let phones = &f.admin.hub.phones;
    phones.initialize(Some(A)).unwrap();
    f.admin.update_policy(|p| p.preferred = B.into()).unwrap();
    assert_eq!(phones.epoch(), 0);
    assert!(!phones.snapshot().admission);
    let _screen = f.screen().await;
    f.cmd("connect", None).await;
    wait(|| f.admin.automatic.state.lock().unwrap().armed).await;
    f.admin.standby_step(Instant::now()).await;
    assert_eq!(f.a.calls.load(Ordering::Acquire), 1, "the saved phone must receive a Bluetooth invitation");
    assert_eq!(f.b.calls.load(Ordering::Acquire), 0, "another preferred phone must not take over an unfinished first handoff");
    assert!(!phones.snapshot().admission, "network admission still waits for the iAP2 handoff");
}

#[tokio::test]
async fn phone_command_disconnect_supersedes_a_just_accepted_switch() {
    let f = Fixture::new().await;
    f.cmd("switchPhone", Some(B)).await;
    f.cmd("disconnect", None).await;
    wait(|| f.admin.automatic.manual.load(Ordering::Acquire) == 0).await;
    assert!(f.admin.user_stopped());
    assert_eq!(f.b.calls.load(Ordering::Acquire), 0);
    assert!(!f.admin.hub.phones.snapshot().admission);
}

#[tokio::test]
async fn phone_command_rejected_target_preserves_the_user_stop() {
    let f = Fixture::new().await;
    for command in ["switchPhone", "connect", "reconnect"] {
        for device in ["old-list-entry", "/org/bluez/hci0/dev_00_11_22_33_44_99"] {
            f.cmd("disconnect", None).await;
            let epoch = f.admin.hub.phones.epoch();
            let _ = crate::console::run_cmd(&f.admin, crate::console::Cmd {
                cmd: command.into(), id: Some(device.into()), generation: None,
            }).await;
            wait(|| f.admin.automatic.manual.load(Ordering::Acquire) == 0).await;
            assert!(f.admin.user_stopped(), "{command} rejected {device} but cleared the stop");
            assert_eq!(f.admin.hub.phones.epoch(), epoch);
        }
    }
}

#[tokio::test]
async fn phone_command_earlier_disconnect_error_cannot_undo_a_later_stop() {
    let f = Fixture::new().await;
    f.a.disconnect_delay_ms.store(100, Ordering::Release);
    let first = tokio::spawn({
        let admin = f.admin.clone();
        async move { admin.disconnect().await }
    });
    wait(|| f.a.disconnects.load(Ordering::Acquire) > 0).await;
    f.cmd("disconnect", None).await;
    assert!(first.await.unwrap().is_err(), "the second stop superseded the first");
    assert!(f.admin.user_stopped(), "late cleanup cannot restore an older intent");
}

#[tokio::test]
async fn diagnostics_cannot_interrupt_a_live_handoff_before_its_deadline() {
    if std::env::var_os("COWPLAY_HANDOFF_DEADLINE_ISOLATED").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "admin::standby::tests::diagnostics_cannot_interrupt_a_live_handoff_before_its_deadline", "--nocapture"])
            .env("COWPLAY_HANDOFF_DEADLINE_ISOLATED", "1").output().unwrap();
        assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        return;
    }
    let f = Fixture::new().await;
    let _screen = f.screen().await;
    let channel = crate::bluetooth::recovery_tests::retain_channel(&f.admin.manager);
    let epoch = f.admin.hub.phones.epoch();
    f.admin.automatic.request(&f.admin, A.into(), epoch);
    diag().link_step("bluetooth", "ok", "MFi 认证完成");
    diag().link_step("wifi", "active", "已发送 CarPlay 会话邀请");
    let started = diag().link().updated_ms;

    // Replay the real sample -> standby path, while the iPhone may still be at its prompt.
    for elapsed in [30_001, 60_000, 119_999] {
        f.admin.check_handoff_timeout(started + elapsed);
        f.admin.standby_step(Instant::now() + Duration::from_millis(elapsed)).await;
        assert_eq!(f.admin.hub.phones.epoch(), epoch, "diagnostics revoked the live invitation after {elapsed} ms");
        assert_eq!(f.a.calls.load(Ordering::Acquire), 0);
        assert!(diag().link().error.is_none());
    }
    f.admin.check_handoff_timeout(started + 120_001);
    assert_eq!(diag().link().error.as_ref().unwrap().step, "carplay");
    assert!(!crate::console::handoff_now(&f.admin), "an expired invitation must permit recovery");
    f.admin.manager.complete(channel);
    f.admin.standby_step(Instant::now() + Duration::from_secs(121)).await;
    assert_eq!(f.a.calls.load(Ordering::Acquire), 1, "the saved phone can recover after the bounded handoff");
    assert!(f.admin.manager.status().paired);

    let selection = f.admin.hub.phones.snapshot();
    assert!(f.admin.hub.phones.handoff(selection.epoch, A));
    let _phone = f.phone().await;
    diag().link_step("wifi", "active", "late iAP2 progress");
    f.admin.check_handoff_timeout(diag().link().updated_ms + 120_001);
    assert!(diag().link().error.is_none(), "a real control connection outranks a stale handoff timer");
}

#[tokio::test]
async fn missing_phone_retries_with_backoff_despite_repeated_page_requests() {
    let f = Fixture::new().await;
    let phone = f.phone().await;
    let _screen = f.screen().await;
    let now = Instant::now();
    f.admin.standby_step(now).await;
    drop(phone);
    wait(|| !f.admin.hub.has_phone_session()).await;
    f.admin.standby_step(now).await;
    assert_eq!(f.a.calls.load(Ordering::Acquire), 1);
    // Backoff starts after the failed attempt and remote cleanup have completed.
    let now = Instant::now();
    for _ in 0..4 {
        f.cmd("connect", None).await;
    }
    f.admin.standby_step(now + Duration::from_secs(14)).await;
    assert_eq!(f.a.calls.load(Ordering::Acquire), 1);
    f.admin.standby_step(now + Duration::from_secs(16)).await;
    assert_eq!(f.a.calls.load(Ordering::Acquire), 2);
    f.admin.standby_step(now + Duration::from_secs(45)).await;
    assert_eq!(f.a.calls.load(Ordering::Acquire), 2);
    f.admin.standby_step(now + Duration::from_secs(47)).await;
    assert_eq!(f.a.calls.load(Ordering::Acquire), 3);
    f.admin.standby_step(now + Duration::from_secs(106)).await;
    assert_eq!(f.a.calls.load(Ordering::Acquire), 3);
    f.a.fail_connect.store(false, Ordering::Release);
    f.admin.standby_step(now + Duration::from_secs(108)).await;
    assert_eq!(
        f.a.calls.load(Ordering::Acquire),
        4,
        "returning phone is invited without a page reload or cleared pairing"
    );
    assert!(f.admin.manager.status().paired);
}

#[tokio::test]
async fn invalid_manual_target_cannot_abort_another_phones_live_handoff() {
    if std::env::var_os("COWPLAY_INVALID_HANDOFF_TARGET_ISOLATED").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "admin::standby::tests::invalid_manual_target_cannot_abort_another_phones_live_handoff", "--nocapture"])
            .env("COWPLAY_INVALID_HANDOFF_TARGET_ISOLATED", "1").output().unwrap();
        assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        return;
    }
    let f = Fixture::new().await;
    let _screen = f.screen().await;
    let channel = crate::bluetooth::recovery_tests::retain_channel(&f.admin.manager);
    let epoch = f.admin.hub.phones.epoch();
    f.admin.automatic.request(&f.admin, A.into(), epoch);
    diag().link_begin();
    diag().link_step("bluetooth", "ok", "MFi complete");
    diag().link_step("wifi", "active", "invitation sent");
    let progress = diag().link().updated_ms;
    assert!(crate::console::handoff_now(&f.admin));
    let error = crate::phone_flow::connect(&f.admin.manager, &f.admin.hub, Some("/org/bluez/hci0/dev_00_11_22_33_44_99")).await.unwrap_err();
    assert!(error.to_string().contains("所选手机未配对"));
    assert!(diag().link().error.unwrap().title.contains("所选手机未配对"), "the rejected user action stays visible");
    f.admin.standby_step(Instant::now() + Duration::from_secs(16)).await;
    assert_eq!(f.admin.hub.phones.epoch(), epoch, "an invalid target must not revoke the existing invitation");
    assert_eq!(f.a.calls.load(Ordering::Acquire), 0);
    assert_eq!(diag().link().updated_ms, progress, "a rejected action must not extend the existing handoff deadline");
    assert!(crate::console::handoff_now(&f.admin));
    f.admin.manager.complete(channel);
}

#[tokio::test]
async fn permanent_trust_failure_keeps_its_error_and_requires_an_explicit_new_selection() {
    let f=Fixture::new().await;
    let screen=f.screen().await;
    let selected=f.admin.hub.phones.snapshot();
    f.admin.hub.phones.block_automatic_retry(&selected);
    diag().link_fail("carplay","合成配对验证失败","在 iPhone 中忽略此车后重新配对");
    for i in 0..4 {
        f.cmd("connect",None).await;
        f.admin.standby_step(Instant::now()+IDLE*(i+1)).await;
    }
    assert_eq!(f.a.calls.load(Ordering::SeqCst),0);
    assert_eq!(f.admin.hub.phones.epoch(),selected.epoch,"background requests must not reset the failed generation");
    assert!(!f.admin.user_stopped(),"a trust failure is not a user disconnect");
    assert!(!f.admin.hub.phones.automatic_retry_allowed());
    drop(screen);
    wait(||!f.admin.hub.viewer_active()).await;
    f.admin.standby_step(f.admin.hub.viewer_offline_since()+IDLE).await;
    assert!(f.admin.hub.phones.epoch()>selected.epoch,"standby must still release the old admission");
    assert!(!f.admin.hub.phones.automatic_retry_allowed(),"automatic standby must preserve the trust failure");
    let _returned=f.screen().await;
    f.admin.standby_step(Instant::now()+IDLE*5).await;
    assert_eq!(f.a.calls.load(Ordering::SeqCst),0,"returning viewer cannot restart a permanently failed phone");
    let next=f.admin.hub.pause_phone().unwrap();
    assert!(next>selected.epoch);
    assert!(f.admin.hub.phones.automatic_retry_allowed(),"a new user choice can try again");
}

#[tokio::test]
async fn corrupt_unverified_control_packet_cannot_disable_automatic_recovery() {
    let f=Fixture::new().await;
    let mut phone=f.phone().await;
    let mut public=[0u8;32];public[0]=9;
    let first=f50_core::framing::tlv8_encode(&[(6,&[1]),(3,&public)]).unwrap();
    phone.write_all(format!("POST /pair-verify HTTP/1.1\r\nCSeq: 1\r\nContent-Length: {}\r\n\r\n",first.len()).as_bytes()).await.unwrap();
    phone.write_all(&first).await.unwrap();
    let mut header=Vec::new();
    while !header.ends_with(b"\r\n\r\n") {header.push(phone.read_u8().await.unwrap());assert!(header.len()<4096);}
    let header=String::from_utf8(header).unwrap();
    assert!(header.starts_with("HTTP/1.1 200")||header.starts_with("RTSP/1.0 200"));
    let length:usize=header.lines().find_map(|l|l.split_once(':').filter(|(k,_)|k.eq_ignore_ascii_case("content-length")).map(|(_,v)|v.trim().parse().unwrap())).unwrap();
    let mut reply=vec![0;length];phone.read_exact(&mut reply).await.unwrap();
    let invalid=f50_core::framing::tlv8_encode(&[(6,&[3]),(5,&[0;16])]).unwrap();
    phone.write_all(format!("POST /pair-verify HTTP/1.1\r\nCSeq: 2\r\nContent-Length: {}\r\n\r\n",invalid.len()).as_bytes()).await.unwrap();
    phone.write_all(&invalid).await.unwrap();
    wait(||!f.admin.hub.has_phone_session()).await;
    assert!(f.admin.hub.phones.automatic_retry_allowed(),"failed decryption is not evidence that the selected phone lost its pairing");
}

#[tokio::test]
async fn first_pair_failure_reaches_existing_recovery_without_another_page_command() {
    let f = Fixture::new().await;
    let _screen = f.screen().await;
    let epoch = f.admin.hub.pause_phone().unwrap();
    f.admin.manager.quiesce(epoch).await.unwrap();
    let candidate = f.admin.hub.phones.prepare(B).unwrap();
    f.admin.hub.phones.select(candidate, epoch, || f.admin.manager.select_phone(B, epoch)).unwrap();
    f.admin.manager.set_fresh_for_test(B);
    assert!(f.admin.manager.connect().await.is_err());
    assert_eq!(f.b.calls.load(Ordering::SeqCst), 1);
    f.admin.manager.finish_new_pairing(B, epoch);
    // A temporary manual operation may fail validation without changing this selection.
    let manual = f.admin.automatic.manual();
    f.admin.standby_step(Instant::now()).await;
    drop(manual);
    f.admin.standby_step(Instant::now()).await;
    f.admin.standby_step(Instant::now() + Duration::from_secs(16)).await;
    assert_eq!(f.b.calls.load(Ordering::SeqCst), 2,
        "the saved new phone must retry without a second connect command, even after manual busy");
    assert_eq!(f.a.calls.load(Ordering::SeqCst), 0);
    f.cmd("disconnect", None).await;
    f.admin.standby_step(Instant::now() + IDLE * 5).await;
    assert_eq!(f.b.calls.load(Ordering::SeqCst), 2, "manual stop must end recovery");
    assert!(f.admin.manager.status().paired);
}

#[tokio::test]
async fn old_pair_completion_cannot_replace_a_later_manual_phone_choice() {
    let f = Fixture::new().await;
    let _screen = f.screen().await;
    let epoch = f.admin.hub.phones.epoch();
    f.admin.manager.set_fresh_for_test(A);
    f.admin.manager.finish_new_pairing(A, epoch);
    f.cmd("switchPhone", Some(B)).await;
    wait(|| {
        f.b.calls.load(Ordering::Acquire) == 1
            && f.admin.automatic.manual.load(Ordering::Acquire) == 0
    }).await;
    f.admin.standby_step(Instant::now() + Duration::from_secs(16)).await;
    assert_eq!(f.admin.manager.selected_phone().as_deref(), Some(B));
    assert_eq!(f.a.calls.load(Ordering::Acquire), 0,
        "an unconsumed pairing completion cannot resurrect the old phone");
    assert_eq!(f.b.calls.load(Ordering::Acquire), 2);
}

#[tokio::test]
async fn outer_attempt_timeout_preserves_a_channel_with_a_lost_profile_reply() {
    async fn running(mut condition: impl FnMut() -> bool) {
        let until=std::time::Instant::now()+Duration::from_secs(1);
        while !condition() {
            assert!(std::time::Instant::now()<until,"the paused-clock D-Bus operation did not reach its next boundary");
            tokio::task::yield_now().await;
        }
    }
    if std::env::var_os("COWPLAY_STANDBY_PROFILE_REPLY_ISOLATED").is_none() {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "admin::standby::tests::outer_attempt_timeout_preserves_a_channel_with_a_lost_profile_reply", "--nocapture"])
            .env("COWPLAY_STANDBY_PROFILE_REPLY_ISOLATED", "1").output().unwrap();
        assert!(output.status.success(), "{}{}", String::from_utf8_lossy(&output.stdout), String::from_utf8_lossy(&output.stderr));
        return;
    }
    let f = Fixture::with_profile_timeout(crate::phone_flow::CONNECT_ATTEMPT).await;
    let _screen = f.screen().await;
    f.a.fail_connect.store(false, Ordering::Release);
    f.a.hold_connect_reply.store(true, Ordering::Release);
    // Cleanup is inside the outer 35s attempt, before ConnectProfile's own 35s deadline.
    f.a.disconnect_delay_ms.store(100, Ordering::Release);
    f.admin.automatic.request(&f.admin, A.into(), f.admin.hub.phones.epoch());
    tokio::time::pause();
    let started = Instant::now();
    let attempt = tokio::spawn({let a=f.admin.clone();async move {a.standby_step(started).await}});
    running(||f.a.disconnects.load(Ordering::Acquire)>0).await;
    tokio::time::advance(Duration::from_millis(110)).await;
    running(||f.a.calls.load(Ordering::Acquire)>0).await;
    let profile_started = Instant::now();
    assert!(profile_started.duration_since(started)>=Duration::from_millis(100));
    // The validated channel arrives just before the outer limit; MFi may still be running.
    tokio::time::advance((started+crate::phone_flow::CONNECT_ATTEMPT-Duration::from_millis(50)).saturating_duration_since(Instant::now())).await;
    let channel=crate::bluetooth::recovery_tests::retain_channel(&f.admin.manager);
    diag().link_begin();
    diag().link_step("bluetooth","active","MFi 配件认证中");
    let epoch=f.admin.hub.phones.epoch();
    let disconnects=f.a.disconnects.load(Ordering::Acquire);
    tokio::time::advance(Duration::from_millis(60)).await;
    tokio::time::resume();
    tokio::time::timeout(Duration::from_secs(1),attempt).await.unwrap().unwrap();
    assert!(Instant::now()<profile_started+crate::phone_flow::CONNECT_ATTEMPT,
        "the outer deadline must fire while the inner RPC deadline is still pending");
    assert!(f.admin.manager.status().rfcomm);
    assert_eq!(diag().link().bluetooth,"active","an RPC deadline must not replace a real channel's handshake progress");
    assert!(crate::console::handoff_now(&f.admin));
    f.admin.standby_step(Instant::now()+Duration::from_secs(16)).await;
    assert_eq!(f.admin.hub.phones.epoch(),epoch,"backoff must not restart the live handoff");
    assert_eq!(f.a.calls.load(Ordering::Acquire),1);
    assert_eq!(f.a.disconnects.load(Ordering::Acquire),disconnects);
    f.admin.manager.complete(channel);
}

#[tokio::test]
async fn manual_disconnect_cancels_pending_invite_and_blocks_all_automatic_wakes() {
    let f = Fixture::new().await;
    let screen = f.screen().await;
    f.a.fail_connect.store(false, Ordering::Release);
    f.a.hold_connect_reply.store(true, Ordering::Release);
    f.admin
        .automatic
        .request(&f.admin, A.into(), f.admin.hub.phones.epoch());
    let attempt = tokio::spawn({
        let a = f.admin.clone();
        async move { a.standby_step(Instant::now()).await }
    });
    f.a.connecting.notified().await;
    assert!(!attempt.is_finished());
    f.cmd("disconnect", None).await;
    attempt.await.unwrap();
    let epoch = f.admin.hub.phones.epoch();
    let calls = f.a.calls.load(Ordering::Acquire);
    drop(screen);
    wait(|| !f.admin.hub.viewer_active()).await;
    let _screen = f.screen().await;
    f.cmd("connect", None).await;
    f.cmd("reconnect", None).await;
    f.admin.standby_step(Instant::now() + IDLE * 5).await;
    assert!(f.admin.user_stopped());
    assert_eq!(f.admin.hub.phones.epoch(), epoch);
    assert_eq!(f.a.calls.load(Ordering::Acquire), calls);
    assert!(
        f.a.disconnects.load(Ordering::Acquire) > 0,
        "pending remote operation was cancelled"
    );
    assert!(f.admin.manager.status().paired);
}

#[tokio::test]
async fn manual_switch_wins_and_future_retries_keep_b_even_when_a_is_preferred() {
    let f = Fixture::new().await;
    let _screen = f.screen().await;
    f.admin.update_policy(|p| p.preferred = A.into()).unwrap();
    f.a.fail_connect.store(false, Ordering::Release);
    f.a.hold_connect_reply.store(true, Ordering::Release);
    f.admin
        .automatic
        .request(&f.admin, A.into(), f.admin.hub.phones.epoch());
    let attempt = tokio::spawn({
        let a = f.admin.clone();
        async move { a.standby_step(Instant::now()).await }
    });
    f.a.connecting.notified().await;
    assert!(!attempt.is_finished());
    f.cmd("switchPhone", Some(B)).await;
    attempt.await.unwrap();
    wait(|| {
        f.b.calls.load(Ordering::Acquire) == 1
            && f.admin.automatic.manual.load(Ordering::Acquire) == 0
    })
    .await;
    let calls = f.a.calls.load(Ordering::Acquire);
    let now = Instant::now() + IDLE;
    f.cmd("connect", None).await;
    f.admin.standby_step(now).await;
    f.admin.standby_step(now + Duration::from_secs(16)).await;
    assert_eq!(f.admin.manager.selected_phone().as_deref(), Some(B));
    assert_eq!(
        f.a.calls.load(Ordering::Acquire),
        calls,
        "preferred A must not replace explicitly selected B"
    );
    assert!(f.b.calls.load(Ordering::Acquire) > 1);
}

#[tokio::test]
async fn fast_manual_switch_failure_gets_full_backoff_before_first_worker_event() {
    let f = Fixture::new().await;
    let _screen = f.screen().await;
    // No coordinator step has consumed this screen's first presence event.
    f.cmd("switchPhone", Some(B)).await;
    wait(|| {
        f.b.calls.load(Ordering::Acquire) == 1
            && f.admin.automatic.manual.load(Ordering::Acquire) == 0
    })
    .await;
    let now = Instant::now();
    let epoch = f.admin.hub.phones.epoch();
    f.cmd("connect", None).await;
    f.admin.standby_step(now + Duration::from_secs(14)).await;
    assert_eq!(f.b.calls.load(Ordering::Acquire), 1);
    assert_eq!(f.admin.hub.phones.epoch(), epoch);
    f.admin.standby_step(now + Duration::from_secs(16)).await;
    assert_eq!(f.b.calls.load(Ordering::Acquire), 2);
    assert_eq!(f.a.calls.load(Ordering::Acquire), 0);
}

#[tokio::test]
async fn pairing_cancel_and_manual_barrier_prevent_idle_or_retry_from_taking_over() {
    let f = Fixture::new().await;
    let now = Instant::now();
    f.admin.standby_step(now).await;
    let manual = f.admin.automatic.manual();
    let epoch = f.admin.hub.phones.epoch();
    f.admin.standby_step(now + IDLE).await;
    assert_eq!(
        f.admin.hub.phones.epoch(),
        epoch,
        "user action validating a phone wins over an old idle timer"
    );
    drop(manual);
    f.cmd("openPairWindow", None).await;
    let generation = f.admin.manager.status().generation;
    crate::console::run_cmd(
        &f.admin,
        crate::console::Cmd {
            cmd: "closePairWindow".into(),
            id: None,
            generation: Some(generation),
        },
    )
    .await
    .unwrap();
    assert!(f.admin.user_stopped());
    let epoch = f.admin.hub.phones.epoch();
    let _screen = f.screen().await;
    f.cmd("connect", None).await;
    f.admin.standby_step(now + IDLE * 10).await;
    assert_eq!(f.admin.hub.phones.epoch(), epoch);
    assert_eq!(f.a.calls.load(Ordering::Acquire), 0);
}

#[tokio::test]
async fn failed_idle_cleanup_backs_off_and_recovers_without_losing_pairing() {
    let f = Fixture::new().await;
    let channel = crate::bluetooth::recovery_tests::retain_channel(&f.admin.manager);
    let now = Instant::now();
    f.admin.standby_step(now).await;
    f.a.fail_disconnect.store(true, Ordering::Release);
    f.admin.standby_step(now + IDLE).await;
    let calls = f.a.disconnects.load(Ordering::Acquire);
    let epoch = f.admin.hub.phones.epoch();
    assert!(calls > 0);
    assert!(
        f.admin.manager.status().rfcomm,
        "failed cleanup retains the old channel"
    );
    f.admin.standby_step(now + Duration::from_secs(119)).await;
    assert_eq!(f.a.disconnects.load(Ordering::Acquire), calls);
    assert_eq!(f.admin.hub.phones.epoch(), epoch);
    f.admin.manager.complete(channel);
    f.a.fail_disconnect.store(false, Ordering::Release);
    f.admin.standby_step(now + Duration::from_secs(121)).await;
    let done = f.a.disconnects.load(Ordering::Acquire);
    assert!(done > calls);
    f.admin.standby_step(now + IDLE * 10).await;
    assert_eq!(f.a.disconnects.load(Ordering::Acquire), done);
    assert!(f.admin.manager.status().paired);
}

#[tokio::test]
async fn losing_screen_cancels_remote_invite_and_does_not_retry_until_screen_returns() {
    let f = Fixture::new().await;
    let screen = f.screen().await;
    f.a.fail_connect.store(false, Ordering::Release);
    f.a.hold_connect_reply.store(true, Ordering::Release);
    f.admin
        .automatic
        .request(&f.admin, A.into(), f.admin.hub.phones.epoch());
    let attempt = tokio::spawn({
        let a = f.admin.clone();
        async move { a.standby_step(Instant::now()).await }
    });
    f.a.connecting.notified().await;
    assert!(!attempt.is_finished());
    drop(screen);
    tokio::time::timeout(Duration::from_secs(1), attempt)
        .await
        .unwrap()
        .unwrap();
    let calls = f.a.calls.load(Ordering::Acquire);
    let now = Instant::now();
    f.admin.standby_step(now).await;
    f.admin.standby_step(now + IDLE * 3).await;
    assert_eq!(f.a.calls.load(Ordering::Acquire), calls);
    assert!(f.a.disconnects.load(Ordering::Acquire) > 0);
    assert!(f.admin.manager.status().paired);
}

#[tokio::test]
async fn service_stop_cancels_coordinator_before_manager_shutdown() {
    let f = Fixture::new().await;
    let _screen = f.screen().await;
    f.a.fail_connect.store(false, Ordering::Release);
    f.a.hold_connect_reply.store(true, Ordering::Release);
    f.admin
        .automatic
        .request(&f.admin, A.into(), f.admin.hub.phones.epoch());
    let running = tokio::spawn(f.admin.clone().run_standby(f.stop.subscribe()));
    f.a.connecting.notified().await;
    f.stop.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(1), running)
        .await
        .unwrap()
        .unwrap();
    f.admin.manager.stop().await;
    assert!(f.a.disconnects.load(Ordering::Acquire) > 0);
    assert!(f.admin.manager.status().paired);
}

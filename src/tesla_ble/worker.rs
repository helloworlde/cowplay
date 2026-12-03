//! Service-owned authenticated, strictly read-only Tesla poller. Separate from phone lifecycle.
use super::{Result, transport::Link};
use f50_core::tesla::{Category, Client, Identity, Update, Error as ProtocolError};
use f50_server::vehicle::{Feed, now_ms};
use std::{
    path::{Path, PathBuf},
    sync::Arc,
    time::Duration,
};
use tokio::sync::watch;
#[derive(Clone, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub vin: String,
    pub private_key: PathBuf,
}
pub async fn supervise(
    settings_path: PathBuf,
    feed: Arc<Feed>,
    service_stop: watch::Receiver<bool>,
) {
    supervise_on(settings_path, feed, service_stop, crate::board::BUS.into(), 0).await
}
pub async fn supervise_on(settings_path: PathBuf, feed: Arc<Feed>, mut service_stop: watch::Receiver<bool>, bus: String, adapter: u16) {
    let mut retry = feed.retries();
    let mut last_config = None;
    loop {
        if *service_stop.borrow() {
            break;
        }
        let config = settings_path
            .to_str()
            .ok_or("invalid Tesla configuration path")
            .map_err(|e| e.to_owned())
            .and_then(|path| match f50_server::settings::read(path, 4096) {
                Ok(bytes) => super::management::monitor_configuration(&bytes)
                    .map(Some)
                    .map_err(|_| "invalid Tesla BLE configuration".to_owned()),
                Err(_) if !settings_path.exists() => Ok(None),
                Err(_) => Err("Tesla BLE configuration unreadable".into()),
            });
        let config = match config {
            Ok(Some((config, true))) => {
                let identity=(config.vin.clone(),config.private_key.clone());
                if last_config.as_ref()==Some(&identity) {feed.invalidate();} else {feed.reset();}
                last_config=Some(identity);
                feed.status(true, false, "connecting");
                config
            }
            Ok(Some((config, false))) => {
                let identity=(config.vin.clone(),config.private_key.clone());
                if last_config.as_ref()!=Some(&identity) {feed.reset();} else {feed.invalidate();}
                last_config=Some(identity);
                feed.status(false, false, "disabled");
                tokio::select! {_=service_stop.changed()=>break,_=retry.changed()=>continue}
            }
            other => {
                if other.is_err() {
                    feed.status(true, false, "configuration_error");
                } else {
                    feed.status(false, false, "unconfigured");
                }
                tokio::select! {_=service_stop.changed()=>break,_=retry.changed()=>continue}
            }
        };
        let (cancel, rx) = watch::channel(false);
        let reading = run_on(config.clone(), feed.clone(), rx, &bus, adapter);
        tokio::pin!(reading);
        let mut completed = false;
        let stopping = tokio::select! {
            _=service_stop.changed()=>true,
            _=retry.changed()=>false,
            result=&mut reading=>{
                completed=true;
                if result.is_err(){if feed.snapshot().phase=="connecting"{feed.status(true,false,"configuration_error");}f50_server::diag_log!(Warn,"tesla","Tesla BLE读取停止；保留密钥与配对，修正现场条件后可执行tesla_retry");}
                tokio::select!{_=service_stop.changed()=>true,_=retry.changed()=>false}
            }
        };
        let _ = cancel.send(true);
        if !completed {
            let _ = reading.await;
        }
        if stopping {
            feed.status(true, false, "stopped");
            break;
        }
    }
    feed.status(feed.snapshot().enabled, false, "stopped");
}
pub fn keygen(path: &Path) -> Result<Vec<u8>> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let identity = Identity::generate();
    // create_new prevents replacement of a vehicle-authorized identity, including symlinks.
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)?;
    file.write_all(&identity.pkcs8()?)?;
    file.sync_all()?;
    Ok(identity.public_key())
}
pub async fn enroll(config: Config, stop: watch::Receiver<bool>) -> Result<()> {
    enroll_on(config, stop, crate::board::BUS, 0).await
}
pub async fn enroll_on(config: Config, stop: watch::Receiver<bool>, bus: &str, adapter: u16) -> Result<()> {
    enroll_with_progress(config, stop, bus, adapter, |phase| match phase {
        "awaiting_confirmation" => println!("已发送只读Vehicle Monitor公钥授权请求。请在车内刷NFC钥匙卡并确认，等待车辆验证；私钥不离开本机。"),
        "authorized" => println!("Tesla已验证本机公钥授权；未发送车辆控制命令。"),
        _ => {},
    }).await
}
pub(super) async fn enroll_with_progress(config: Config, stop: watch::Receiver<bool>, bus: &str, adapter: u16, progress: impl Fn(&'static str) + Send) -> Result<()> {
    enroll_for(config, stop, bus, adapter, f50_core::tesla::EnrollmentPermission::VehicleMonitor, progress).await
}
pub(super) async fn enroll_for(config: Config, stop: watch::Receiver<bool>, bus: &str, adapter: u16, permission: f50_core::tesla::EnrollmentPermission, progress: impl Fn(&'static str) + Send) -> Result<()> {
    enroll_shared(config, stop, bus, adapter, permission, progress, Arc::new(super::session::Store::default())).await
}
pub(super) async fn enroll_shared(config: Config, mut stop: watch::Receiver<bool>, bus: &str, adapter: u16, permission: f50_core::tesla::EnrollmentPermission, progress: impl Fn(&'static str) + Send, store: Arc<super::session::Store>) -> Result<()> {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(90);
    let bytes = f50_server::settings::read(
        config
            .private_key
            .to_str()
            .ok_or("invalid Tesla key path")?,
        4096,
    )?;
    let identity = Identity::from_pkcs8(&bytes)?;
    let request = identity.enrollment_request_for(permission);
    let mut client = Client::new(&config.vin, identity)?;
    let mut session = match store.take_retained(&config.vin).await? {
        Some(session) => session,
        None => store.connect(&config, bus, adapter, &mut stop).await?,
    };
    let result=async{
        let link = &mut session.link;
        link.send(&request,&mut stop).await?;
        progress("awaiting_confirmation");
        let mut source = EnrollmentHello { link, client: &mut client };
        wait_for_authorization(&mut source, &mut stop, deadline, Duration::from_secs(2)).await?;
        progress("authorized");
        Ok(())
    }.await;
    session.finish(None, false).await?;
    result
}
trait EnrollmentSource {
    fn reusable(&self) -> bool { true }
    fn confirm(&mut self, stop: &mut watch::Receiver<bool>) -> impl std::future::Future<Output = Result<()>> + Send;
}
struct EnrollmentHello<'a> { link: &'a mut Link, client: &'a mut Client }
impl EnrollmentSource for EnrollmentHello<'_> {
    fn reusable(&self) -> bool { self.link.can_reuse() }
    async fn confirm(&mut self, stop: &mut watch::Receiver<bool>) -> Result<()> {
        self.link.send(&self.client.hello(), stop).await?;
        loop { if self.client.accept_hello(&self.link.receive(stop).await?)? { return Ok(()); } }
    }
}
async fn wait_for_authorization(source: &mut impl EnrollmentSource, stop: &mut watch::Receiver<bool>, deadline: tokio::time::Instant, retry_delay: Duration) -> Result<()> {
    while tokio::time::Instant::now() < deadline {
        if *stop.borrow() { return Err("Tesla enrollment cancelled".into()); }
        if !source.reusable() { return Err("Tesla enrollment incomplete frame; reconnect required".into()); }
        let until = deadline.min(tokio::time::Instant::now() + Duration::from_secs(4));
        if matches!(tokio::time::timeout_at(until, source.confirm(stop)).await, Ok(Ok(()))) { return Ok(()); }
        if !source.reusable() { return Err("Tesla enrollment incomplete frame; reconnect required".into()); }
        tokio::select! { biased;
            _=stop.changed()=>return Err("Tesla enrollment cancelled".into()),
            _=tokio::time::sleep_until(deadline.min(tokio::time::Instant::now()+retry_delay))=>{}
        }
    }
    Err("Tesla公钥授权未在窗口内完成；保留密钥，确认车辆权限后重试".into())
}
pub async fn run(config: Config, feed: Arc<Feed>, stop: watch::Receiver<bool>) -> Result<()> {
    run_on(config, feed, stop, crate::board::BUS, 0).await
}
pub(super) async fn run_on(config: Config, feed: Arc<Feed>, stop: watch::Receiver<bool>, bus: &str, adapter: u16) -> Result<()> {
    run_shared_on(config, feed, stop, bus, adapter, None).await
}
pub(super) async fn run_shared_on(config: Config, feed: Arc<Feed>, mut stop: watch::Receiver<bool>, bus: &str, adapter: u16, retained: Option<Arc<super::session::Store>>) -> Result<()> {
    // Validate local configuration once; an invalid identity is not a radio retry.
    super::session::load_identity(&config)?;
    let local = Arc::new(super::session::Store::default());
    let store = retained.as_ref().unwrap_or(&local);
    let mut failures = 0u32;
    loop {
        if *stop.borrow() { return Ok(()); }
        let connection = async {
            if let Some(session) = store.take_retained(&config.vin).await? {
                return Ok(session);
            }
            feed.status(true, false, "connecting");
            store.connect(&config, bus, adapter, &mut stop).await
        }.await;
        let mut session = match connection {
            Ok(session) => session,
            Err(error) => {
                let failure = error.downcast_ref::<super::transport::Failure>();
                if failure.is_some_and(|e| e.cleanup_uncertain) { return Err(error); }
                if *stop.borrow() { return Ok(()); }
                feed.status(true, false, failure.map_or("private_bus_unavailable", |e| e.stage));
                if failure.is_some_and(|e| e.cleanup_uncertain) { return Err(error); }
                failures = failures.saturating_add(1);
                tokio::select! { biased; _=stop.changed()=>return Ok(()), _=tokio::time::sleep(reconnect_delay(failures))=>{} }
                continue;
            }
        };
        let mut phase = "authorization_failed";
        let reading = {
        let mut control_stop = stop.clone();
        let (io_cancel, mut io_stop) = watch::channel(false);
        let reading = read_session(&mut session, &config, &feed, &mut control_stop, &mut io_stop, &mut failures, &mut phase);
        tokio::pin!(reading);
        tokio::select! { biased;
            _=stop.changed()=>{
                // Let an in-flight frame complete during a climate handoff.
                // Explicit disconnect/service stop still cancels transport immediately.
                if !store.handoff() { let _=io_cancel.send(true); }
                reading.await
            },
            result=&mut reading=>result,
        }
        };
        if *stop.borrow() {
            // A handoff may keep only complete frames. Explicit stop/disconnect closes
            // the service-scoped store in Manager after this inline task has exited.
            session.finish(retained.as_ref(), true).await?;
            return Ok(());
        }
        session.finish(None, false).await?;
        feed.status(true, false, phase);
        if reading.as_ref().err().is_some_and(|e| e.downcast_ref::<ProtocolError>() == Some(&ProtocolError::VehicleFault(7))) {
            feed.status(true, false, "insufficient_privileges");
            return reading;
        }
        if reading.as_ref().err().is_some_and(|e| e.downcast_ref::<ProtocolError>() == Some(&ProtocolError::NotAuthorized)) {
            feed.status(true, false, "not_authorized");
            return reading;
        }
        failures = failures.saturating_add(1);
        tokio::select! { biased; _=stop.changed()=>return Ok(()), _=tokio::time::sleep(reconnect_delay(failures))=>{} }
    }
}
async fn read_session(session: &mut super::session::Session, config: &Config, feed: &Feed, stop: &mut watch::Receiver<bool>, io_stop: &mut watch::Receiver<bool>, failures: &mut u32, phase: &mut &'static str) -> Result<()> {
    loop {
        if *stop.borrow() { return Ok(()); }
        if tokio::time::Instant::now() >= session.sleep_check {
            // Optional read-only VCSEC support must not gate Infotainment on older firmware.
            session.asleep = sleep_state(session, config, stop, io_stop).await.unwrap_or(None);
            if !session.link.can_reuse() { return Err("Tesla BLE incomplete sleep-state frame".into()); }
            session.sleep_check = tokio::time::Instant::now() + Duration::from_secs(30);
        }
        if session.asleep == Some(true) {
                session.health.silent_reads = 0;
                feed.status(true, true, "vehicle_asleep");
                tokio::select! { biased; _=stop.changed()=>return Ok(()), _=tokio::time::sleep_until(session.sleep_check)=>{} }
                continue;
        }
        if *stop.borrow() { return Ok(()); }
        if tokio::time::Instant::now() < session.next_poll {
            tokio::select! { biased; _=stop.changed()=>return Ok(()), _=tokio::time::sleep_until(session.next_poll)=>{} }
            continue;
        }
        let Some(index) = session.authenticate(config, false, stop, io_stop).await? else { return Ok(()); };
        if *stop.borrow() { return Ok(()); }
        feed.status(true, true, "reading");
        let (link, client, health) = session.parts(index);
        let mut source = AuthenticatedReads { link, client, io_stop };
        if poll_round(&mut source, feed, stop, phase, health).await? { *failures = 0; }
        session.next_poll = tokio::time::Instant::now()+Duration::from_secs(5);
        if *stop.borrow() { return Ok(()); }
    }
}
async fn sleep_state(session: &mut super::session::Session, config: &Config, control_stop: &mut watch::Receiver<bool>, stop: &mut watch::Receiver<bool>) -> Result<Option<bool>> {
    let Some(index) = session.authenticate(config, true, control_stop, stop).await? else { return Ok(None); };
    if *control_stop.borrow() { return Ok(None); }
    let (link, client, _) = session.parts(index);
    let result = tokio::time::timeout(Duration::from_secs(5), async {
        link.send(&client.sleep_query()?, stop).await?;
        while let Some(packet) = link.receive_until_paused(control_stop, || !*stop.borrow()).await? {
            if let Some(asleep) = client.accept_sleep_response(&packet)? {
                return Ok::<_, Box<dyn std::error::Error + Send + Sync>>(asleep);
            }
        }
        Ok(None)
    }).await;
    client.cancel_query();
    result?
}

trait ReadSource {
    fn query(&mut self, category: Category, stop: &mut watch::Receiver<bool>)
        -> impl std::future::Future<Output = Result<Update>> + Send;
}
struct AuthenticatedReads<'a> { link: &'a mut Link, client: &'a mut Client, io_stop: &'a mut watch::Receiver<bool> }
impl ReadSource for AuthenticatedReads<'_> {
    async fn query(&mut self, category: Category, control_stop: &mut watch::Receiver<bool>) -> Result<Update> {
        let stop = &mut *self.io_stop;
        for attempt in 0..2 {
            if *control_stop.borrow() { self.client.cancel_query(); return Err("Tesla read handoff".into()); }
            if !self.link.can_reuse() { return Err("Tesla BLE incomplete frame before read".into()); }
            let outcome = tokio::time::timeout(Duration::from_secs(5), async {
                self.link.send(&self.client.query(category)?, stop).await?;
                while let Some(packet) = self.link.receive_until_paused(control_stop, || !*stop.borrow()).await? {
                    if let Some(update) = self.client.accept_response(&packet, now_ms())? {
                        return Ok::<_, Box<dyn std::error::Error + Send + Sync>>(update);
                    }
                }
                Err("Tesla read handoff".into())
            }).await;
            let outcome = match outcome { Ok(result) => result, Err(error) => Err(error.into()) };
            if outcome.as_ref().err().is_some_and(|e| e.downcast_ref::<ProtocolError>() == Some(&ProtocolError::Resync)) && attempt == 0 {
                continue;
            }
            // A timeout or bare fault can leave a request pending. Retire its UUID
            // before another category is sent, preserving this authenticated session.
            if outcome.is_err() { self.client.cancel_query(); }
            if outcome.is_err() && !self.link.can_reuse() { return Err("Tesla BLE incomplete frame; reconnect required".into()); }
            return outcome;
        }
        unreachable!()
    }
}
#[derive(Default)]
pub(super) struct ReadHealth {
    pub(super) failures: [u8; 4],
    pub(super) retry_at: [Option<tokio::time::Instant>; 4],
    silent_reads: usize,
}
fn reconnect_delay(failures: u32) -> Duration { Duration::from_secs((2u64 << failures.saturating_sub(1).min(9)).min(900)) }
fn category_delay(failures: u8) -> Duration { Duration::from_secs((5u64 << failures.saturating_sub(3).min(6)).min(300)) }
pub(super) fn temporary_read_error(error: &(dyn std::error::Error + Send + Sync + 'static)) -> bool {
    matches!(error.downcast_ref::<ProtocolError>(), Some(ProtocolError::Expired | ProtocolError::VehicleFault(1 | 2 | 11)))
        || read_timed_out(error)
}
pub(super) fn vehicle_declined_operation(error: &(dyn std::error::Error + Send + Sync + 'static)) -> bool {
    matches!(error.downcast_ref::<ProtocolError>(), Some(ProtocolError::Rejected | ProtocolError::VehicleFault(7 | 8 | 9)))
}
fn read_timed_out(error: &(dyn std::error::Error + Send + Sync + 'static)) -> bool {
    error.is::<tokio::time::error::Elapsed>()
        || error.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::TimedOut)
}
async fn poll_round(source: &mut impl ReadSource, feed: &Feed, stop: &mut watch::Receiver<bool>, phase: &mut &'static str, health: &mut ReadHealth) -> Result<bool> {
    poll_round_at(source, feed, stop, phase, health, tokio::time::Instant::now()).await
}
async fn poll_round_at(source: &mut impl ReadSource, feed: &Feed, stop: &mut watch::Receiver<bool>, phase: &mut &'static str, health: &mut ReadHealth, now: tokio::time::Instant) -> Result<bool> {
    let mut answered = false;
    for (index, category) in Category::ALL.into_iter().enumerate() {
        if *stop.borrow() { break; }
        if health.retry_at[index].is_some_and(|at| at > now) { continue; }
        *phase = match category { Category::Charge => "charge_read_failed", Category::Tires => "tire_read_failed", Category::Drive => "drive_read_failed", Category::Climate => "climate_read_failed" };
        match source.query(category, stop).await {
            Ok(update) => {
                answered = true;
                health.silent_reads = 0;
                health.failures[index] = 0;
                health.retry_at[index] = None;
                feed.apply(update);
            }
            // An unsupported/new read category or its access restriction must not
            // tear down otherwise useful Monitor telemetry on older firmware.
            Err(error) if temporary_read_error(error.as_ref()) || matches!(category, Category::Drive | Category::Climate) && vehicle_declined_operation(error.as_ref()) => {
                if read_timed_out(error.as_ref()) {
                    health.silent_reads = health.silent_reads.saturating_add(1);
                } else {
                    answered = true;
                    health.silent_reads = 0;
                }
                health.failures[index] = health.failures[index].saturating_add(1);
                let paused = health.failures[index] >= 3;
                feed.read_failed(category, paused);
                health.retry_at[index] = paused.then(|| now + category_delay(health.failures[index]));
                if health.silent_reads >= Category::ALL.len() {
                    *phase = "ble_gatt_failed";
                    return Err("Tesla BLE data channel stopped responding".into());
                }
            }
            Err(error) => return Err(error),
        }
    }
    Ok(answered)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn key_generation_is_private_and_never_overwrites_authorized_identity() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("synthetic-identity.pk8");
        let public = keygen(&path).unwrap();
        assert_eq!(public.len(), 65);
        assert_eq!(public[0], 4);
        assert_eq!(
            std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
            0o600
        );
        let before = zeroize::Zeroizing::new(std::fs::read(&path).unwrap());
        assert!(keygen(&path).is_err());
        assert_eq!(&*before, &std::fs::read(&path).unwrap());
    }
    #[tokio::test]
    async fn configuration_failure_waits_for_explicit_retry_and_stops_without_bluez() {
        let feed = Feed::new();
        feed.status(true, false, "connecting");
        let (stop, rx) = watch::channel(false);
        let dir = tempfile::tempdir().unwrap();
        let settings = dir.path().join("tesla-ble.json");
        f50_server::settings::write_private(
            &settings,
            br#"{"vin":"5YJ30123456789ABC","private_key":"/synthetic/nonexistent-tesla-key"}"#,
        )
        .unwrap();
        let task = tokio::spawn(supervise(settings.clone(), feed.clone(), rx));
        let mut changes = feed.subscribe();
        tokio::time::timeout(Duration::from_secs(1), async {
            while feed.snapshot().phase != "configuration_error" {
                changes.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        assert!(!task.is_finished());
        std::fs::remove_file(&settings).unwrap();
        assert!(feed.request_retry());
        tokio::time::timeout(Duration::from_secs(1), async {
            while feed.snapshot().phase != "unconfigured" {
                changes.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        assert!(!feed.snapshot().enabled);
        f50_server::settings::write_private(
            &settings,
            br#"{"vin":"5YJ30123456789ABC","private_key":"/synthetic/nonexistent-tesla-key"}"#,
        )
        .unwrap();
        assert!(feed.request_retry());
        tokio::time::timeout(Duration::from_secs(1), async {
            while feed.snapshot().phase != "configuration_error" {
                changes.changed().await.unwrap();
            }
        })
        .await
        .unwrap();
        stop.send(true).unwrap();
        task.await.unwrap();
        assert_eq!(feed.snapshot().phase, "stopped");
    }
}

#[cfg(test)] mod recovery_tests {
    use super::*;
    use f50_core::tesla::Reading;
    use std::collections::VecDeque;
    #[derive(Default)] struct Script { calls: Vec<Category>, charge_busy: bool }
    impl ReadSource for Script {
        async fn query(&mut self, category: Category, _: &mut watch::Receiver<bool>) -> Result<Update> {
            self.calls.push(category);
            if category == Category::Charge && self.charge_busy { return Err(ProtocolError::VehicleFault(1).into()); }
            Ok(update(category))
        }
    }
    #[tokio::test] async fn charge_busy_does_not_block_tire_reads() {
        let mut source = Script { charge_busy: true, ..Default::default() };
        let feed=Feed::new(); feed.status(true,true,"reading");
        let (_cancel,mut stop)=watch::channel(false); let mut phase="reading";
        poll_round(&mut source,&feed,&mut stop,&mut phase,&mut ReadHealth::default()).await.unwrap();
        assert_eq!(source.calls, Category::ALL);
    }

    #[tokio::test]
    async fn consecutive_timeouts_reopen_silent_gatt_but_a_vehicle_reply_breaks_the_streak() {
        for responds in [false, true] {
            let mut source = Replies::default();
            for replies in &mut source.replies {
                replies.push_back(Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into()));
            }
            if responds {
                source.replies[Category::Tires.index()][0] = Err(ProtocolError::VehicleFault(1).into());
            }
            let feed = Feed::new();
            let (_cancel, mut stop) = watch::channel(false);
            let mut phase = "reading";
            let mut health = ReadHealth::default();
            let result = poll_round(&mut source, &feed, &mut stop, &mut phase, &mut health).await;
            assert_eq!(source.calls, Category::ALL);
            if responds {
                assert!(result.unwrap());
                assert_eq!(health.silent_reads, 2);
            } else {
                assert_eq!(result.unwrap_err().to_string(), "Tesla BLE data channel stopped responding");
                assert_eq!(phase, "ble_gatt_failed");
            }
        }
    }

    #[derive(Default)] struct Replies { replies: [VecDeque<Result<Update>>;4], calls: Vec<Category> }
    fn value(n: f64) -> Reading { let now=now_ms(); Reading { value:n,received_ms:now,sample_received_ms:now,sampled_ms:Some(now),sampled_time_trusted:true } }
    fn update(category: Category) -> Update { match category {
        Category::Charge=>Update::Charge { soc_pct:Some(value(0.0)),range_km:Some(value(300.0)),charging:None },
        Category::Tires=>Update::Tires(f50_core::vehicle::TireReadings{pressures:[Some(value(250.0));4],..Default::default()}),
        Category::Drive=>Update::Drive { speed_kph:Some(value(0.0)),power_kw:Some(value(-10.0)),odometer_km:Some(value(12345.0)),gear:None },
        Category::Climate=> { let now=now_ms(); Update::Climate(Reading { value:f50_core::vehicle::ClimateState { sampled_ms:Some(now),inside_temp_celsius:Some(24.0),..Default::default() },received_ms:now,sample_received_ms:now,sampled_ms:Some(now),sampled_time_trusted:true }) },
    } }
    impl ReadSource for Replies {
        async fn query(&mut self, category: Category, _: &mut watch::Receiver<bool>) -> Result<Update> {
            self.calls.push(category);
            self.replies[category.index()].pop_front().unwrap_or_else(||Ok(update(category)))
        }
    }
    #[tokio::test] async fn each_category_has_its_own_bounded_budget_and_pause_remains_visible() {
        for failed in Category::ALL {
            let index=failed.index(); let mut source=Replies::default();
            source.replies[index]=(0..3).map(|_|Err(ProtocolError::VehicleFault(1).into())).collect();
            let feed=Feed::new(); feed.status(true,true,"reading");
            feed.apply(update(Category::Charge));feed.apply(update(Category::Tires));
            let (_cancel,mut stop)=watch::channel(false);let mut phase="reading";let mut health=ReadHealth::default();
            for _ in 0..4 { poll_round(&mut source,&feed,&mut stop,&mut phase,&mut health).await.unwrap(); }
            assert_eq!(source.calls.iter().filter(|c|**c==failed).count(),3);
            for other in Category::ALL.into_iter().filter(|c| *c != failed) { assert_eq!(source.calls.iter().filter(|c|**c==other).count(),4); }
            let snapshot=feed.snapshot();
            assert_eq!(snapshot.phase,["charge_paused","tires_paused","drive_paused","climate_read_paused"][index]);
            assert_eq!(snapshot.values.soc_pct,if failed==Category::Charge {None}else{Some(0.0)});
            assert_eq!(snapshot.values.tires_kpa,if failed==Category::Tires {[None;4]}else{[Some(250.0);4]});
            assert_eq!(snapshot.values.power_kw,if failed==Category::Drive {None}else{Some(-10.0)});
            assert_eq!(snapshot.values.climate.is_none(),failed==Category::Climate);
        }
    }
    #[tokio::test] async fn category_success_resets_only_its_own_consecutive_failures() {
        let mut source=Replies::default();
        source.replies[0]=VecDeque::from([Err(ProtocolError::VehicleFault(2).into()),Ok(update(Category::Charge)),Err(ProtocolError::VehicleFault(11).into())]);
        let feed=Feed::new();feed.status(true,true,"reading");let (_cancel,mut stop)=watch::channel(false);
        let mut health=ReadHealth::default();let mut phase="reading";
        for expected in [1,0,1] { poll_round(&mut source,&feed,&mut stop,&mut phase,&mut health).await.unwrap();assert_eq!(health.failures,[expected,0,0,0]); }
        poll_round(&mut source,&feed,&mut stop,&mut phase,&mut health).await.unwrap();
        assert_eq!(feed.snapshot().values.soc_pct,Some(0.0));
    }
    #[tokio::test] async fn all_categories_back_off_and_automatically_probe_without_reconnect_or_reload() {
        let mut source=Replies::default();for replies in &mut source.replies { *replies=(0..3).map(|_|Err(ProtocolError::VehicleFault(1).into())).collect(); }
        let feed=Feed::new();feed.status(true,true,"reading");let (_cancel,mut stop)=watch::channel(false);
        let mut health=ReadHealth::default();let mut phase="reading";let now=tokio::time::Instant::now();
        for _ in 0..3 { poll_round_at(&mut source,&feed,&mut stop,&mut phase,&mut health,now).await.unwrap(); }
        assert_eq!(feed.snapshot().phase,"reads_paused");
        let count=source.calls.len();
        poll_round_at(&mut source,&feed,&mut stop,&mut phase,&mut health,now+Duration::from_secs(4)).await.unwrap();
        assert_eq!(source.calls.len(),count,"no busy retry before backoff");
        poll_round_at(&mut source,&feed,&mut stop,&mut phase,&mut health,now+Duration::from_secs(5)).await.unwrap();
        assert_eq!(source.calls.len(),count+4,"each category automatically probes at its deadline");
        assert_eq!(health.failures,[0,0,0,0]);assert_eq!(feed.snapshot().phase,"reading");
        assert_eq!(feed.snapshot().values.soc_pct,Some(0.0));assert_eq!(feed.snapshot().values.tires_kpa,[Some(250.0);4]);
    }
    #[tokio::test] async fn authentication_and_transport_errors_still_end_the_current_connection() {
        for error in [ProtocolError::Authentication,ProtocolError::NotAuthorized,ProtocolError::Malformed,ProtocolError::Rejected,ProtocolError::VehicleFault(5)] {
            let mut source=Replies::default();source.replies[0].push_back(Err(error.into()));
            let feed=Feed::new();feed.status(true,true,"reading");let (_cancel,mut stop)=watch::channel(false);
            assert!(poll_round(&mut source,&feed,&mut stop,&mut "reading",&mut ReadHealth::default()).await.is_err());assert_eq!(source.calls,[Category::Charge]);
        }
    }
    #[tokio::test] async fn complete_request_read_timeout_does_not_block_other_categories() {
        let mut source=Replies::default();source.replies[0].push_back(Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into()));
        let feed=Feed::new();feed.status(true,true,"reading");let (_cancel,mut stop)=watch::channel(false);
        let mut health=ReadHealth::default();
        poll_round(&mut source,&feed,&mut stop,&mut "reading",&mut health).await.unwrap();
        assert_eq!(source.calls,Category::ALL);assert_eq!(health.failures,[1,0,0,0]);
        assert_eq!(feed.snapshot().values.soc_pct,None);assert_eq!(feed.snapshot().values.tires_kpa,[Some(250.0);4]);
    }
    #[test] fn reconnect_delays_remain_bounded_beyond_three_failures() {
        assert_eq!((1..=5).map(reconnect_delay).collect::<Vec<_>>(), [2,4,8,16,32].map(Duration::from_secs));
        assert_eq!(reconnect_delay(u32::MAX),Duration::from_secs(900));
    }
    #[tokio::test] async fn optional_read_rejection_does_not_interrupt_existing_monitor_data_or_authorize_control() {
        let mut source=Replies::default();
        for c in [Category::Drive,Category::Climate] {
            source.replies[c.index()]=(0..3).map(|_|Err(if c==Category::Drive {ProtocolError::Rejected}else{ProtocolError::VehicleFault(7)}.into())).collect();
        }
        let feed=Feed::new();feed.status(true,true,"reading");let (_cancel,mut stop)=watch::channel(false);
        let mut health=ReadHealth::default();
        for _ in 0..3 {poll_round(&mut source,&feed,&mut stop,&mut "reading",&mut health).await.unwrap();}
        let s=feed.snapshot();assert_eq!(s.phase,"reads_degraded");assert_eq!(s.values.soc_pct,Some(0.0));assert_eq!(s.values.tires_kpa,[Some(250.0);4]);assert_eq!(s.values.power_kw,None);assert_eq!(s.values.climate,None);
        assert!(!feed.climate().driver_ready);assert!(feed.climate().current().is_none());
    }
    #[tokio::test] async fn unsupported_firmware_read_category_does_not_reconnect_or_hide_healthy_data() {
        for category in [Category::Drive,Category::Climate] {
            for code in [8,9] {
                let mut source=Replies::default();source.replies[category.index()].push_back(Err(ProtocolError::VehicleFault(code).into()));
                let feed=Feed::new();feed.status(true,true,"reading");let (_cancel,mut stop)=watch::channel(false);
                poll_round(&mut source,&feed,&mut stop,&mut "reading",&mut ReadHealth::default()).await.unwrap();
                assert_eq!(source.calls,Category::ALL);assert_eq!(feed.snapshot().values.soc_pct,Some(0.0));assert_eq!(feed.snapshot().values.tires_kpa,[Some(250.0);4]);
            }
        }
    }
    #[tokio::test] async fn cancellation_prevents_the_next_category() {
        let mut source=Replies::default();let feed=Feed::new();let (cancel,mut stop)=watch::channel(true);
        poll_round(&mut source,&feed,&mut stop,&mut "reading",&mut ReadHealth::default()).await.unwrap();assert!(source.calls.is_empty());drop(cancel);
    }
}

#[cfg(test)]
mod window_tests {
    use super::*;
    struct Replies { calls: usize, authorized_at: Option<usize> }
    impl EnrollmentSource for Replies {
        async fn confirm(&mut self, _: &mut watch::Receiver<bool>) -> Result<()> {
            self.calls+=1;
            if self.authorized_at==Some(self.calls) { Ok(()) } else { Err(ProtocolError::NotAuthorized.into()) }
        }
    }
    #[tokio::test] async fn fast_not_authorized_replies_do_not_exhaust_the_confirmation_window() {
        let mut source=Replies{calls:0,authorized_at:Some(14)};let (_stop,mut cancelled)=watch::channel(false);
        wait_for_authorization(&mut source,&mut cancelled,tokio::time::Instant::now()+Duration::from_millis(100),Duration::ZERO).await.unwrap();
        assert_eq!(source.calls,14,"authorization after twelve refusals is still accepted within the same absolute window");
    }
    #[tokio::test] async fn expiry_and_pre_cancellation_do_not_extend_the_window() {
        let mut source=Replies{calls:0,authorized_at:None};let (_stop,mut cancelled)=watch::channel(false);
        let until=tokio::time::Instant::now()+Duration::from_millis(20);
        assert!(wait_for_authorization(&mut source,&mut cancelled,until,Duration::from_secs(2)).await.is_err());assert_eq!(source.calls,1);
        let (_stop,mut cancelled)=watch::channel(true);let calls=source.calls;
        assert!(wait_for_authorization(&mut source,&mut cancelled,tokio::time::Instant::now()+Duration::from_secs(90),Duration::ZERO).await.is_err());assert_eq!(source.calls,calls);
    }
    #[tokio::test] async fn passive_bus_failures_continue_beyond_three_attempts_and_stop_is_cancellable() {
        use std::sync::atomic::{AtomicUsize,Ordering};
        let dir=tempfile::tempdir().unwrap();let key=dir.path().join("synthetic.pk8");keygen(&key).unwrap();
        let socket=dir.path().join("synthetic-bus");let listener=tokio::net::UnixListener::bind(&socket).unwrap();
        let accepted=Arc::new(AtomicUsize::new(0));let count=accepted.clone();
        let server=tokio::spawn(async move { loop { let (stream,_)=listener.accept().await.unwrap();count.fetch_add(1,Ordering::SeqCst);drop(stream); } });
        let (stop,cancelled)=watch::channel(false);let address=format!("unix:path={}",socket.display());
        let worker=tokio::spawn(async move { run_on(Config{vin:"SYNTH000000000001".into(),private_key:key},Feed::new(),cancelled,&address,0).await });
        tokio::time::timeout(Duration::from_secs(16),async { while accepted.load(Ordering::SeqCst)<4 { tokio::time::sleep(Duration::from_millis(10)).await; } }).await.unwrap();
        assert!(!worker.is_finished());stop.send(true).unwrap();
        tokio::time::timeout(Duration::from_secs(1),worker).await.unwrap().unwrap().unwrap();server.abort();let _=server.await;
    }
    #[tokio::test] async fn enrollment_never_retries_after_a_partial_frame() {
        struct Partial {calls:usize}
        impl EnrollmentSource for Partial {
            fn reusable(&self)->bool {self.calls==0}
            async fn confirm(&mut self,_:&mut watch::Receiver<bool>)->Result<()> {self.calls+=1;Err("synthetic partial frame".into())}
        }
        let mut source=Partial{calls:0};let (_stop,mut cancelled)=watch::channel(false);
        let error=wait_for_authorization(&mut source,&mut cancelled,tokio::time::Instant::now()+Duration::from_secs(90),Duration::ZERO).await.unwrap_err();
        assert!(error.to_string().contains("incomplete frame"));assert_eq!(source.calls,1);
    }

}

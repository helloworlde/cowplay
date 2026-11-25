use super::*;
use crate::tesla_ble::transport::Link;
use std::sync::atomic::{AtomicUsize, Ordering};

#[derive(Default)]
struct Observed {
    started: AtomicUsize,
    active: AtomicUsize,
    closed: AtomicUsize,
}
fn runner(
    observed: Arc<Observed>,
) -> impl Fn(Operation, Config, Arc<Feed>, watch::Receiver<bool>, Option<ClimateDispatch>) -> Job {
    move |_, _, feed, mut stop, _| {
        let observed = observed.clone();
        Box::pin(async move {
            let (_server, bus, remote) = crate::tesla_ble::gatt::tests::fixture().await;
            let mut link =
                Link::using_bus(bus, ":1.42".into(), "S0000000000000000C", &mut stop).await?;
            assert_eq!(
                observed.active.fetch_add(1, Ordering::SeqCst),
                0,
                "only one target GATT owner"
            );
            observed.started.fetch_add(1, Ordering::SeqCst);
            if !*stop.borrow() {
                let _ = stop.changed().await;
            }
            tokio::time::sleep(Duration::from_millis(30)).await;
            feed.status(true, true, "reading");
            let now = now_ms();
            feed.apply(f50_core::vehicle::Update::Charge {
                soc_pct: Some(f50_core::vehicle::Reading {
                    value: 77.0,
                    received_ms: now,
                    sample_received_ms: now,
                    sampled_ms: Some(now),
                    sampled_time_trusted: true,
                }),
                range_km: None,
                charging: None,
            });
            link.close().await?;
            assert_eq!(remote.disconnects.load(Ordering::SeqCst), 1);
            assert_eq!(remote.unsubscribes.load(Ordering::SeqCst), 1);
            observed.active.fetch_sub(1, Ordering::SeqCst);
            observed.closed.fetch_add(1, Ordering::SeqCst);
            Ok(Outcome::Done)
        })
    }
}
async fn started(observed: &Observed, expected: usize) {
    tokio::time::timeout(Duration::from_secs(2), async {
        while observed.started.load(Ordering::SeqCst) != expected {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}
fn configure(vin: &str, enabled: bool) -> Command {
    Command::Configure {
        vin: Some(vin.into()),
        enabled,
    }
}

#[tokio::test]
async fn runtime_rebuild_preserves_vehicle_disconnect_and_uncertain_cleanup() {
    for cleanup_failed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let manager = Manager::new(dir.path(), Feed::new());
        let observed = Arc::new(Observed::default());
        let (stop, rx) = watch::channel(false);
        let actor = tokio::spawn(manager.clone().run_with(rx, runner(observed.clone())));
        manager.command(configure("5YJ30123456789ABC", true)).await.unwrap();
        started(&observed, 1).await;
        manager.command(Command::Disconnect).await.unwrap();
        if cleanup_failed { assert!(manager.cleanup_error().is_err()); }
        stop.send(true).unwrap();
        actor.await.unwrap();
        let intent = manager.recovery_intent();
        let next = Manager::new(dir.path(), Feed::new());
        next.restore_recovery_intent(intent);
        let (stop, rx) = watch::channel(false);
        let actor = tokio::spawn(next.clone().run_with(rx, runner(observed.clone())));
        let result = next.command(Command::Cancel).await;
        assert_eq!(result.is_err(), cleanup_failed);
        next.feed.request_retry();
        tokio::time::sleep(Duration::from_millis(50)).await;
        assert_eq!(observed.started.load(Ordering::SeqCst), 1, "runtime rebuild and feed retry must not revoke the carried stop/block");
        assert_eq!(next.status().phase, if cleanup_failed { "cleanup_failed" } else { "disconnected" });
        let result = next.command(Command::Connect).await;
        assert_eq!(result.is_err(), cleanup_failed);
        if !cleanup_failed { started(&observed, 2).await; }
        else { assert_eq!(observed.started.load(Ordering::SeqCst), 1, "uncertain cleanup blocks explicit retries too"); }
        stop.send(true).unwrap();
        actor.await.unwrap();
    }
}

#[tokio::test]
async fn successful_vehicle_pairing_resumes_reading_without_a_service_restart() {
    let dir=tempfile::tempdir().unwrap();
    let manager=Manager::new(dir.path(),Feed::new());
    let (stop,rx)=watch::channel(false);
    let (paired,gate)=watch::channel(false);
    let reads=Arc::new(AtomicUsize::new(0));
    let reading=reads.clone();
    let actor=tokio::spawn(manager.clone().run_with(rx,move|operation,_,feed,mut cancel, _|{
        let mut gate=gate.clone();let reads=reading.clone();
        Box::pin(async move {
            if operation==Operation::Pair {
                if !*gate.borrow(){let _=gate.changed().await;}
            }else{
                reads.fetch_add(1,Ordering::SeqCst);
                feed.status(true,true,"reading");
                let _=cancel.changed().await;
            }
            Ok(Outcome::Done)
        })
    }));
    manager.command(configure("5YJ30123456789ABC",true)).await.unwrap();
    manager.command(Command::Pair).await.unwrap();
    let previous=reads.load(Ordering::SeqCst);
    paired.send(true).unwrap();
    tokio::time::timeout(Duration::from_secs(1),async{
        while reads.load(Ordering::SeqCst)<=previous||manager.status().phase!="reading" {tokio::task::yield_now().await;}
    }).await.expect("vehicle authorization must continue to an authenticated read");
    assert!(manager.status().connected);
    stop.send(true).unwrap();actor.await.unwrap();
}

#[tokio::test]
async fn pair_cancel_waits_for_gatt_cleanup_and_disconnect_requires_explicit_connect() {
    let dir = tempfile::tempdir().unwrap();
    let manager = Manager::new(dir.path(), Feed::new());
    let observed = Arc::new(Observed::default());
    let (stop, rx) = watch::channel(false);
    let actor = tokio::spawn(manager.clone().run_with(rx, runner(observed.clone())));
    manager
        .command(configure("5YJ30123456789ABC", true))
        .await
        .unwrap();
    started(&observed, 1).await;
    let pair = manager.command(Command::Pair).await.unwrap();
    assert_eq!(pair.pairing, "pairing");
    assert!(pair.pairing_deadline_ms.unwrap() > now_ms());
    assert_eq!(observed.closed.load(Ordering::SeqCst), 1);
    started(&observed, 2).await;
    let cancelled = manager.command(Command::Cancel).await.unwrap();
    assert_eq!(cancelled.pairing, "cancelled");
    assert_eq!(cancelled.phase, "pairing_cancelled");
    assert_eq!(observed.closed.load(Ordering::SeqCst), 2);
    assert_eq!(observed.active.load(Ordering::SeqCst), 0);
    assert!(!cancelled.connected);
    assert_eq!(cancelled.vehicle.values.soc_pct, None);
    manager.feed.request_retry();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(observed.started.load(Ordering::SeqCst), 2);
    manager.command(Command::Connect).await.unwrap();
    started(&observed, 3).await;
    manager.command(Command::Disconnect).await.unwrap();
    assert_eq!(observed.closed.load(Ordering::SeqCst), 3);
    manager.feed.request_retry();
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(observed.started.load(Ordering::SeqCst), 3);
    stop.send(true).unwrap();
    actor.await.unwrap();
}

#[tokio::test]
async fn new_configuration_isolates_late_reads_and_preserves_keys_and_private_atomic_state() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let manager = Manager::new(dir.path(), Feed::new());
    let observed = Arc::new(Observed::default());
    let (stop, rx) = watch::channel(false);
    let actor = tokio::spawn(manager.clone().run_with(rx, runner(observed.clone())));
    manager
        .command(configure("5YJ30123456789ABC", true))
        .await
        .unwrap();
    started(&observed, 1).await;
    let old = manager
        .state
        .lock()
        .unwrap()
        .saved
        .clone()
        .unwrap()
        .private_key;
    let old_key = std::fs::read(&old).unwrap();
    let configured = manager
        .command(configure("5YJ30123456789ABD", false))
        .await
        .unwrap();
    assert!(!configured.enabled);
    assert_eq!(configured.phase, "disabled");
    assert_eq!(
        configured.vehicle.telemetry,
        f50_core::vehicle::Telemetry::default()
    );
    assert_eq!(configured.vehicle.values.soc_pct, None);
    assert_eq!(observed.active.load(Ordering::SeqCst), 0);
    assert_eq!(std::fs::read(&old).unwrap(), old_key);
    assert_eq!(
        std::fs::metadata(manager.directory.join("config.json"))
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o600
    );
    assert_eq!(
        std::fs::metadata(&manager.directory)
            .unwrap()
            .permissions()
            .mode()
            & 0o777,
        0o700
    );
    let rendered = serde_json::to_string(&configured).unwrap();
    assert!(!rendered.contains("5YJ30123456789ABD"));
    assert!(!rendered.contains(&old.to_string_lossy().to_string()));
    assert!(!rendered.contains("private_key"));
    assert!(configured.key_ready);
    let reloaded = Manager::new(dir.path(), Feed::new()).status();
    assert_eq!(reloaded.vin, configured.vin);
    assert_eq!(reloaded.vin.as_deref(), Some("5YJ30123456789ABD"));
    assert_eq!(reloaded.vin_masked, configured.vin_masked);
    assert!(!reloaded.enabled);
    manager
        .command(Command::Configure {
            vin: None,
            enabled: true,
        })
        .await
        .unwrap();
    started(&observed, 2).await;
    stop.send(true).unwrap();
    actor.await.unwrap();
    assert_eq!(observed.closed.load(Ordering::SeqCst), 2);
}

#[tokio::test]
async fn legacy_identity_is_reused_and_configuration_never_accepts_a_key_path() {
    let dir = tempfile::tempdir().unwrap();
    let key = dir.path().join("legacy-monitor.pk8");
    worker::keygen(&key).unwrap();
    let original = std::fs::read(&key).unwrap();
    f50_server::settings::write_private(
        &dir.path().join("tesla-ble.json"),
        &serde_json::to_vec(&serde_json::json!({"vin":"5YJ30123456789ABC","private_key":key}))
            .unwrap(),
    )
    .unwrap();
    let manager = Manager::new(dir.path(), Feed::new());
    assert!(manager.status().key_ready);
    assert!(manager.status().enabled);
    let (stop, rx) = watch::channel(false);
    let actor = tokio::spawn(manager.clone().run_with(rx, |_, _, _, mut stop, _| {
        Box::pin(async move {
            let _ = stop.changed().await;
            Ok(Outcome::Done)
        })
    }));
    manager
        .command(Command::Configure {
            vin: None,
            enabled: false,
        })
        .await
        .unwrap();
    assert_eq!(
        manager
            .state
            .lock()
            .unwrap()
            .saved
            .as_ref()
            .unwrap()
            .private_key,
        key
    );
    assert_eq!(std::fs::read(&key).unwrap(), original);
    assert!(manager.command(configure("INVALID", true)).await.is_err());
    assert!(!manager.status().enabled);
    stop.send(true).unwrap();
    actor.await.unwrap();
}

#[tokio::test]
async fn uncertain_cleanup_blocks_pairing_and_followup_connections() {
    let dir = tempfile::tempdir().unwrap();
    let manager = Manager::new(dir.path(), Feed::new());
    let (stop, rx) = watch::channel(false);
    let actor = tokio::spawn(manager.clone().run_with(rx, |_, _, feed, mut stop, _| {
        Box::pin(async move {
            let _ = stop.changed().await;
            feed.status(true, false, "cleanup_failed");
            Err("synthetic uncertain disconnect".into())
        })
    }));
    manager
        .command(configure("5YJ30123456789ABC", true))
        .await
        .unwrap();
    assert!(manager.command(Command::Pair).await.is_err());
    assert_eq!(manager.status().phase, "cleanup_failed");
    assert!(manager.command(Command::Connect).await.is_err());
    stop.send(true).unwrap();
    actor.await.unwrap();
}

async fn climate_ready(manager: &Manager) {
    tokio::time::timeout(Duration::from_secs(1), async {
        while !matches!(manager.status().climate.phase, "ready" | "readback_failed") {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn manual_climate_checks_the_queued_vehicle_before_handing_off_the_monitor() {
    const FIRST: &str = "SYNTH000000000001";
    const SECOND: &str = "SYNTH000000000002";
    let dir = tempfile::tempdir().unwrap();
    let manager = Manager::new(dir.path(), Feed::new());
    let writes = Arc::new(Mutex::new(Vec::new()));
    let poll_stops = Arc::new(AtomicUsize::new(0));
    let (stop, rx) = watch::channel(false);
    let actor = tokio::spawn(manager.clone().run_with(rx, {
        let writes = writes.clone();
        let poll_stops = poll_stops.clone();
        move |operation, config, _, mut cancel, _| {
            let writes = writes.clone();
            let poll_stops = poll_stops.clone();
            Box::pin(async move {
                match operation {
                    Operation::Poll => {
                        let _ = cancel.changed().await;
                        poll_stops.fetch_add(1, Ordering::SeqCst);
                        Ok(Outcome::Done)
                    }
                    Operation::ClimatePair => Ok(Outcome::Done),
                    Operation::ClimateCommand(command) => {
                        writes.lock().unwrap().push((config.vin, command));
                        Ok(Outcome::Climate(None))
                    }
                    _ => unreachable!(),
                }
            })
        }
    }));
    manager.command(configure(FIRST, true)).await.unwrap();
    let on = ClimateCommand::Power { on: true };
    let off = ClimateCommand::Power { on: false };
    // Both requests enter the FIFO while the submitting task still sees the first vehicle.
    let (configured, stale) = tokio::join!(
        biased;
        manager.command(configure(SECOND, true)),
        manager.climate_command(on, Some(FIRST.to_owned()))
    );
    assert_eq!(configured.unwrap().vin.as_deref(), Some(SECOND));
    let queued_rejection = stale.err().unwrap();

    manager.command(Command::ClimatePair).await.unwrap();
    climate_ready(&manager).await;
    let stops_before = poll_stops.load(Ordering::SeqCst);
    let status_before = manager.status().climate;
    let stale = manager.climate_command(on, Some(FIRST.to_owned())).await;
    assert!(stale.is_err(), "a delayed write must not run on the newly authorized vehicle");
    let reason = stale.err().unwrap();
    assert_eq!(reason, queued_rejection, "the actor checks the target before Driver authorization");
    assert!(!reason.contains(FIRST) && !reason.contains(SECOND));
    assert_eq!(poll_stops.load(Ordering::SeqCst), stops_before);
    let after = manager.status().climate;
    assert_eq!(after.phase, status_before.phase);
    assert_eq!(after.last_command_status, status_before.last_command_status);
    assert!(writes.lock().unwrap().is_empty());

    manager.climate_command(on, Some(SECOND.to_owned())).await.unwrap();
    climate_ready(&manager).await;
    manager.climate_command(off, None).await.unwrap();
    climate_ready(&manager).await;
    assert_eq!(*writes.lock().unwrap(), [(SECOND.to_owned(), on), (SECOND.to_owned(), off)]);
    stop.send(true).unwrap();
    actor.await.unwrap();
}

#[tokio::test]
async fn native_commands_recheck_revocation_after_cleanup_and_cancel_without_retries() {
    use std::sync::atomic::AtomicBool;
    let dir=tempfile::tempdir().unwrap();let feed=Feed::new();let manager=Manager::new(dir.path(),feed.clone());
    let commands=Arc::new(AtomicUsize::new(0));let closed=Arc::new(AtomicUsize::new(0));
    let revoke_poll=Arc::new(AtomicBool::new(false));let (grant,_)=watch::channel(None);
    let (stop,rx)=watch::channel(false);
    let actor=tokio::spawn(manager.clone().run_with(rx,{
        let commands=commands.clone();let closed=closed.clone();let revoke_poll=revoke_poll.clone();let grant=grant.clone();let manager=manager.clone();
        move |operation,_,feed,mut cancel, _| {
            let commands=commands.clone();let closed=closed.clone();let revoke_poll=revoke_poll.clone();let grant=grant.clone();let manager=manager.clone();
            Box::pin(async move { match operation {
                Operation::Poll=>{let _=cancel.changed().await;if revoke_poll.swap(false,Ordering::SeqCst){grant.send_replace(None);grant.send_replace(Some(feed.climate().context));}Ok(Outcome::Done)},
                Operation::ClimatePair=>Ok(Outcome::Done),
                Operation::ClimateQuery=>Ok(Outcome::Climate(Some(ClimateState{hvac_on:Some(false),driver_temp_celsius:Some(21.0),passenger_temp_celsius:Some(22.0),min_temp_celsius:Some(15.0),max_temp_celsius:Some(28.0),sampled_ms:Some(now_ms()),..Default::default()}))),
                Operation::ClimateCommand(_)=>{
                    manager.state.lock().unwrap().climate.last_command_status="pending";
                    let n=commands.fetch_add(1,Ordering::SeqCst);
                    if n>0 {let _=cancel.changed().await;closed.fetch_add(1,Ordering::SeqCst);return Err("synthetic cancelled command".into());}
                    Ok(Outcome::Climate(None))
                },
                Operation::Pair=>unreachable!(),
            }})
        }
    }));
    manager.command(configure("5YJ30123456789ABC",true)).await.unwrap();manager.command(Command::ClimatePair).await.unwrap();climate_ready(&manager).await;
    manager.command(Command::ClimateQuery).await.unwrap();climate_ready(&manager).await;
    let context=feed.climate().context;grant.send_replace(Some(context));
    revoke_poll.store(true,Ordering::SeqCst);
    let denied=feed.request_climate(&feed.climate(),Some(ClimateCommand::Power{on:true}),grant.subscribe(),[true;2]).unwrap().reply;
    assert_eq!(tokio::time::timeout(Duration::from_secs(1),denied).await.unwrap().unwrap(),ClimateReply::NotSent);assert_eq!(commands.load(Ordering::SeqCst),0,"revocation during Poll cleanup forbids sending");
    let reply=feed.request_climate(&feed.climate(),Some(ClimateCommand::Power{on:true}),grant.subscribe(),[true;2]).unwrap().reply;
    assert_eq!(tokio::time::timeout(Duration::from_secs(1),reply).await.unwrap().unwrap(),ClimateReply::Confirmed { readback: false });assert_eq!(commands.load(Ordering::SeqCst),1);
    assert_eq!(manager.status().climate.last_command_status,"confirmed");assert!(feed.climate().current().is_none(),"ACK cannot fabricate current state");
    let query=feed.request_climate(&feed.climate(),None,grant.subscribe(),[true;2]).unwrap().reply;assert_eq!(tokio::time::timeout(Duration::from_secs(1),query).await.unwrap().unwrap(),ClimateReply::Read(true));
    assert_eq!(feed.climate().current().unwrap().driver_temp_celsius,Some(21.0));
    let reply=feed.request_climate(&feed.climate(),Some(ClimateCommand::Power{on:false}),grant.subscribe(),[true;2]).unwrap().reply;
    tokio::time::timeout(Duration::from_secs(1),async{while commands.load(Ordering::SeqCst)!=2{tokio::task::yield_now().await;}}).await.unwrap();
    drop(reply);
    tokio::time::timeout(Duration::from_secs(1),async{while closed.load(Ordering::SeqCst)!=1{tokio::task::yield_now().await;}}).await.unwrap();
    assert_eq!(commands.load(Ordering::SeqCst),2);assert_eq!(manager.status().climate.last_command_status,"unconfirmed");
    assert_eq!(manager.status().climate.phase,"cancelled");
    manager.command(Command::ClimateQuery).await.unwrap();climate_ready(&manager).await;
    assert!(manager.status().climate.fresh,"a cancelled native command can be recovered with an explicit read");
    manager.command(Command::Disconnect).await.unwrap();assert_ne!(feed.climate().context,context);assert!(feed.climate().current().is_none());
    stop.send(true).unwrap();actor.await.unwrap();
}

#[tokio::test]
async fn driver_authorization_is_separate_and_ack_never_changes_measured_temperatures() {
    let dir = tempfile::tempdir().unwrap();
    let manager = Manager::new(dir.path(), Feed::new());
    let commands = Arc::new(AtomicUsize::new(0));
    let observed = commands.clone();
    let (stop, rx) = watch::channel(false);
    let actor = tokio::spawn(
        manager
            .clone()
            .run_with(rx, move |operation, _, _, mut stop, _| {
                let commands = observed.clone();
                Box::pin(async move {
                    match operation {
                        Operation::Poll => {
                            let _ = stop.changed().await;
                            Ok(Outcome::Done)
                        }
                        Operation::ClimatePair => Ok(Outcome::Done),
                        Operation::ClimateQuery => Ok(Outcome::Climate(Some(ClimateState {
                            hvac_on: Some(true),
                            driver_temp_celsius: Some(21.0),
                            passenger_temp_celsius: Some(22.0),
                            min_temp_celsius: Some(15.0),
                            max_temp_celsius: Some(28.0),
                            sampled_ms: Some(now_ms()),
                            ..Default::default()
                        }))),
                        Operation::ClimateCommand(_) => {
                            commands.fetch_add(1, Ordering::SeqCst);
                            Ok(Outcome::Climate(None))
                        }
                        Operation::Pair => unreachable!(),
                    }
                })
            }),
    );
    manager
        .command(configure("5YJ30123456789ABC", true))
        .await
        .unwrap();
    let monitor = manager
        .state
        .lock()
        .unwrap()
        .saved
        .as_ref()
        .unwrap()
        .private_key
        .clone();
    let monitor_bytes = std::fs::read(&monitor).unwrap();
    assert!(!manager.status().climate.authorized);
    assert!(
        manager
            .command(Command::ClimateCommand(ClimateCommand::Power { on: true }))
            .await
            .is_err()
    );
    manager.command(Command::ClimatePair).await.unwrap();
    climate_ready(&manager).await;
    assert!(manager.status().climate.authorized);
    let driver = manager
        .state
        .lock()
        .unwrap()
        .saved
        .as_ref()
        .unwrap()
        .control_private_key
        .clone()
        .unwrap();
    assert_ne!(driver, monitor);
    assert_eq!(std::fs::read(&monitor).unwrap(), monitor_bytes);
    manager.command(Command::ClimateQuery).await.unwrap();
    climate_ready(&manager).await;
    let before = manager.status().climate.state.clone();
    assert!(manager.status().climate.fresh);
    manager
        .command(Command::ClimateCommand(ClimateCommand::SetTemperature {
            driver_celsius: 24.0,
            passenger_celsius: 24.5,
        }))
        .await
        .unwrap();
    climate_ready(&manager).await;
    assert_eq!(commands.load(Ordering::SeqCst), 1);
    assert_eq!(manager.status().climate.last_command_status, "confirmed");
    assert!(before.is_some());
    assert!(manager.status().climate.state.is_none(), "failed readback must not present old measurements as the new control result");
    assert_eq!(manager.status().climate.phase, "readback_failed");
    manager.command(Command::ClimateQuery).await.unwrap();
    climate_ready(&manager).await;
    assert!(
        manager
            .command(Command::ClimateCommand(ClimateCommand::SetTemperature {
                driver_celsius: 35.0,
                passenger_celsius: 24.5
            }))
            .await
            .is_err()
    );
    manager
        .state
        .lock()
        .unwrap()
        .climate
        .state
        .as_mut()
        .unwrap()
        .sampled_ms = Some(now_ms().saturating_sub(31_000));
    assert!(!manager.status().climate.fresh);
    assert!(
        manager
            .command(Command::ClimateCommand(ClimateCommand::SetTemperature {
                driver_celsius: 24.0,
                passenger_celsius: 24.5
            }))
            .await
            .is_err()
    );
    assert_eq!(commands.load(Ordering::SeqCst), 1);
    manager.command(Command::Disconnect).await.unwrap();
    assert!(manager.status().climate.state.is_none());
    assert!(manager.status().climate.received_ms.is_none());
    stop.send(true).unwrap();
    actor.await.unwrap();
    assert!(driver.exists());
    assert!(monitor.exists());
}

#[tokio::test]
async fn driver_pair_cancel_resumes_monitor_but_explicit_disconnect_does_not() {
    let dir = tempfile::tempdir().unwrap();
    let manager = Manager::new(dir.path(), Feed::new());
    let observed = Arc::new(Observed::default());
    let (stop, rx) = watch::channel(false);
    let actor = tokio::spawn(manager.clone().run_with(rx, runner(observed.clone())));
    manager
        .command(configure("5YJ30123456789ABC", true))
        .await
        .unwrap();
    started(&observed, 1).await;
    manager.command(Command::ClimatePair).await.unwrap();
    started(&observed, 2).await;
    assert!(!manager.status().climate.authorized);
    assert!(
        manager.command(Command::ClimateQuery).await.is_err(),
        "cannot replace an active grant request"
    );
    manager.command(Command::Cancel).await.unwrap();
    started(&observed, 3).await;
    assert_eq!(manager.status().climate.phase, "cancelled");
    assert_eq!(observed.closed.load(Ordering::SeqCst), 2);
    manager.command(Command::ClimateQuery).await.unwrap();
    started(&observed, 4).await;
    manager.command(Command::Disconnect).await.unwrap();
    assert_eq!(observed.closed.load(Ordering::SeqCst), 4);
    assert_eq!(observed.active.load(Ordering::SeqCst), 0);
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(observed.started.load(Ordering::SeqCst), 4);
    stop.send(true).unwrap();
    actor.await.unwrap();
}

#[tokio::test]
async fn aborting_service_actor_cannot_detach_a_noncooperative_child_or_write_late_readings() {
    struct Dropped(Arc<AtomicUsize>);
    impl Drop for Dropped {
        fn drop(&mut self) {
            self.0.fetch_add(1, Ordering::SeqCst);
        }
    }
    let dir = tempfile::tempdir().unwrap();
    let manager = Manager::new(dir.path(), Feed::new());
    let started = Arc::new(AtomicUsize::new(0));
    let dropped = Arc::new(AtomicUsize::new(0));
    let observed_start = started.clone();
    let observed_drop = dropped.clone();
    let (_stop, rx) = watch::channel(false);
    let actor = tokio::spawn(manager.clone().run_with(rx, move |_, _, feed, _, _| {
        let started = observed_start.clone();
        let dropped = observed_drop.clone();
        Box::pin(async move {
            let _drop = Dropped(dropped);
            started.fetch_add(1, Ordering::SeqCst);
            tokio::time::sleep(Duration::from_millis(150)).await;
            feed.status(true, true, "reading");
            std::future::pending().await
        })
    }));
    manager
        .command(configure("5YJ30123456789ABC", true))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(1), async {
        while started.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    actor.abort();
    assert!(actor.await.unwrap_err().is_cancelled());
    assert_eq!(
        dropped.load(Ordering::SeqCst),
        1,
        "actor join synchronously drops its inline child"
    );
    tokio::time::sleep(Duration::from_millis(180)).await;
    assert!(!manager.feed.snapshot().connected);
    assert_eq!(started.load(Ordering::SeqCst), 1);
    assert_eq!(dropped.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn external_reload_cannot_carry_driver_authority_or_freshness_to_a_different_vehicle() {
    let dir = tempfile::tempdir().unwrap();
    let manager = Manager::new(dir.path(), Feed::new());
    let (stop, rx) = watch::channel(false);
    let actor = tokio::spawn(manager.clone().run_with(rx, |_, _, _, mut stop, _| {
        Box::pin(async move {
            if !*stop.borrow() {
                let _ = stop.changed().await;
            }
            Ok(Outcome::Done)
        })
    }));
    manager
        .command(configure("5YJ30123456789ABC", true))
        .await
        .unwrap();
    {
        let mut s = manager.state.lock().unwrap();
        s.climate.authorized = true;
        s.climate.key_ready = true;
        s.climate.state = Some(ClimateState {
            sampled_ms: Some(now_ms()),
            min_temp_celsius: Some(15.0),
            max_temp_celsius: Some(28.0),
            ..Default::default()
        });
        s.climate.received_ms = Some(now_ms());
    }
    let mut external = manager.state.lock().unwrap().saved.clone().unwrap();
    external.vin = "5YJ30123456789ABD".into();
    external.control_private_key = None;
    f50_server::settings::write_private(
        &manager.directory.join("config.json"),
        &serde_json::to_vec(&external).unwrap(),
    )
    .unwrap();
    manager.command(Command::Connect).await.unwrap();
    let status = manager.status();
    assert!(!status.climate.authorized);
    assert!(!status.climate.key_ready);
    assert!(status.climate.state.is_none());
    assert!(manager.command(Command::ClimateQuery).await.is_err());
    assert!(
        manager
            .command(Command::ClimateCommand(ClimateCommand::Power { on: true }))
            .await
            .is_err()
    );
    f50_server::settings::write_private(
        &manager.directory.join("config.json"),
        b"{invalid configuration}",
    )
    .unwrap();
    assert!(manager.command(Command::Connect).await.is_err());
    assert!(!manager.status().configured);
    assert_eq!(manager.status().phase, "configuration_error");
    stop.send(true).unwrap();
    actor.await.unwrap();
}

#[tokio::test]
async fn command_timeout_resync_and_missing_ack_remain_unconfirmed_without_resend() {
    let dir = tempfile::tempdir().unwrap();
    let manager = Manager::new(dir.path(), Feed::new());
    let commands = Arc::new(AtomicUsize::new(0));
    let polls = Arc::new(AtomicUsize::new(0));
    let observed_commands = commands.clone();
    let observed_polls = polls.clone();
    let observed_manager = manager.clone();
    let (stop, rx) = watch::channel(false);
    let actor = tokio::spawn(
        manager
            .clone()
            .run_with(rx, move |operation, _, _, mut stop, _| {
                let commands = observed_commands.clone();
                let polls = observed_polls.clone();
                let manager = observed_manager.clone();
                Box::pin(async move {
                    match operation {
                        Operation::Poll => {
                            polls.fetch_add(1, Ordering::SeqCst);
                            if !*stop.borrow() {
                                let _ = stop.changed().await;
                            }
                            Ok(Outcome::Done)
                        }
                        Operation::ClimatePair => Ok(Outcome::Done),
                        Operation::ClimateQuery => Ok(Outcome::Climate(Some(ClimateState {
                            hvac_on: Some(false),
                            driver_temp_celsius: Some(21.0),
                            passenger_temp_celsius: Some(22.0),
                            min_temp_celsius: Some(15.0),
                            max_temp_celsius: Some(28.0),
                            sampled_ms: Some(now_ms()),
                            ..Default::default()
                        }))),
                        Operation::ClimateCommand(_) => {
                            manager.state.lock().unwrap().climate.last_command_status = "pending";
                            match commands.fetch_add(1, Ordering::SeqCst) {
                                0 => Err(f50_core::tesla::Error::Resync.into()),
                                1 => Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into()),
                                2 => Err(f50_core::tesla::Error::Malformed.into()),
                                _ => {
                                    if !*stop.borrow() {
                                        let _ = stop.changed().await;
                                    }
                                    Err("synthetic command wait cancelled".into())
                                }
                            }
                        }
                        Operation::Pair => unreachable!(),
                    }
                })
            }),
    );
    manager
        .command(configure("5YJ30123456789ABC", true))
        .await
        .unwrap();
    manager.command(Command::ClimatePair).await.unwrap();
    climate_ready(&manager).await;
    for expected in 1..=3 {
        manager.command(Command::ClimateQuery).await.unwrap();
        climate_ready(&manager).await;
        let measured = manager.status().climate.state.clone();
        let polls_before = polls.load(Ordering::SeqCst);
        manager
            .command(Command::ClimateCommand(ClimateCommand::Power { on: true }))
            .await
            .unwrap();
        tokio::time::timeout(Duration::from_secs(1), async {
            while manager.status().climate.phase != "failed"
                || polls.load(Ordering::SeqCst) <= polls_before
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert_eq!(manager.status().climate.last_command_status, "unconfirmed");
        assert!(manager.status().climate.state.is_none());
        assert!(manager.status().climate.received_ms.is_none());
        assert!(manager.feed.climate().current().is_none());
        assert_eq!(manager.feed.snapshot().last_readings["driver_temp_celsius"].reading.value.as_f64(),measured.and_then(|m|m.driver_temp_celsius).map(f64::from));
        tokio::time::sleep(Duration::from_millis(20)).await;
        assert_eq!(
            commands.load(Ordering::SeqCst),
            expected,
            "only the explicit command is attempted"
        );
    }
    manager.command(Command::ClimateQuery).await.unwrap();
    climate_ready(&manager).await;
    manager
        .command(Command::ClimateCommand(ClimateCommand::Power { on: true }))
        .await
        .unwrap();
    tokio::time::timeout(Duration::from_secs(1), async {
        while commands.load(Ordering::SeqCst) != 4 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    manager.command(Command::Cancel).await.unwrap();
    assert_eq!(manager.status().climate.last_command_status, "unconfirmed");
    assert_eq!(manager.status().climate.phase, "cancelled");
    assert!(manager.status().climate.state.is_none());
    assert!(manager.feed.climate().current().is_none());
    assert_eq!(commands.load(Ordering::SeqCst), 4);
    stop.send(true).unwrap();
    actor.await.unwrap();
}

#[tokio::test]
async fn managed_settings_keep_cli_monitor_identity_and_legacy_supervisor_honors_disabled() {
    let dir = tempfile::tempdir().unwrap();
    let monitor = dir.path().join("monitor.pk8");
    let driver = dir.path().join("driver.pk8");
    worker::keygen(&monitor).unwrap();
    worker::keygen(&driver).unwrap();
    let path = dir.path().join("managed.json");
    let saved = Saved {
        vin: "5YJ30123456789ABC".into(),
        private_key: monitor.clone(),
        enabled: false,
        control_private_key: Some(driver.clone()),
    };
    f50_server::settings::write_private(&path, &serde_json::to_vec(&saved).unwrap()).unwrap();
    let config = load_monitor_config(&path).unwrap();
    assert_eq!(config.private_key, monitor);
    assert_ne!(config.private_key, driver);
    assert_eq!(config.vin, saved.vin);
    let feed = Feed::new();
    let mut changed = feed.subscribe();
    let (stop, rx) = watch::channel(false);
    let supervisor = tokio::spawn(worker::supervise_on(
        path.clone(),
        feed.clone(),
        rx,
        "synthetic-invalid-bus-address".into(),
        0,
    ));
    tokio::time::timeout(Duration::from_secs(1), async {
        while feed.snapshot().phase != "disabled" {
            changed.changed().await.unwrap();
        }
    })
    .await
    .unwrap();
    assert!(!feed.snapshot().enabled);
    assert!(!feed.snapshot().connected);
    stop.send(true).unwrap();
    supervisor.await.unwrap();
    f50_server::settings::write_private(
        &path,
        &serde_json::to_vec(&serde_json::json!({"vin":saved.vin,"private_key":monitor})).unwrap(),
    )
    .unwrap();
    assert_eq!(load_monitor_config(&path).unwrap().private_key, monitor);
}

#[tokio::test]
async fn successful_pairing_starts_reading_and_repeated_connect_is_single_flight() {
    let dir=tempfile::tempdir().unwrap();let manager=Manager::new(dir.path(),Feed::new());
    let polls=Arc::new(AtomicUsize::new(0));let p=polls.clone();let (stop,rx)=watch::channel(false);
    let actor=tokio::spawn(manager.clone().run_with(rx,move |operation,_,feed,mut cancelled, _|{
        let polls=p.clone();Box::pin(async move {
            if operation==Operation::Pair { return Ok(Outcome::Done); }
            assert!(operation==Operation::Poll);polls.fetch_add(1,Ordering::SeqCst);feed.status(true,true,"reading");
            let _=cancelled.changed().await;Ok(Outcome::Done)
        })
    }));
    manager.command(configure("SYNTH000000000001",true)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(1),async { while polls.load(Ordering::SeqCst)!=1 { tokio::task::yield_now().await; } }).await.unwrap();
    for _ in 0..3 { manager.command(Command::Connect).await.unwrap(); }
    assert_eq!(polls.load(Ordering::SeqCst),1);
    // Unsupported categories can pause independently while BLE still serves the others.
    use f50_core::vehicle::Category::{Climate, Drive};
    for (category, paused) in [(Drive, true), (Climate, true), (Drive, false)] {
        manager.feed.read_failed(category, paused);
        let before = manager.status().phase;
        let connected = manager.command(Command::Connect).await.unwrap();
        assert_eq!(connected.phase, before);
        assert!(connected.connected);
        assert_eq!(polls.load(Ordering::SeqCst), 1);
    }
    manager.command(Command::Pair).await.unwrap();
    tokio::time::timeout(Duration::from_secs(1),async { while polls.load(Ordering::SeqCst)!=2 { tokio::task::yield_now().await; } }).await.unwrap();
    assert!(manager.status().connected);assert_eq!(manager.status().pairing,"succeeded");
    manager.command(Command::Connect).await.unwrap();assert_eq!(polls.load(Ordering::SeqCst),2);
    stop.send(true).unwrap();actor.await.unwrap();
}

#[tokio::test]
async fn connect_retires_the_pairing_or_climate_operation_it_supersedes() {
    let dir = tempfile::tempdir().unwrap();
    let manager = Manager::new(dir.path(), Feed::new());
    let (stop, rx) = watch::channel(false);
    let actor = tokio::spawn(manager.clone().run_with(rx, |_, _, _, mut cancel, _| {
        Box::pin(async move {
            let _ = cancel.changed().await;
            Ok(Outcome::Done)
        })
    }));
    manager.command(configure("SYNTH000000000001", true)).await.unwrap();
    for (command, climate) in [(Command::Pair, false), (Command::ClimatePair, true), (Command::ClimateQuery, true)] {
        manager.command(command).await.unwrap();
        let status = manager.command(Command::Connect).await.unwrap();
        assert_eq!(status.pairing_deadline_ms, None);
        assert_ne!(status.pairing, "pairing");
        if climate { assert_eq!(status.climate.phase, "cancelled"); }
    }
    stop.send(true).unwrap();
    actor.await.unwrap();
}

#[tokio::test]
async fn rejected_configuration_leaves_the_original_vehicle_monitored() {
    let dir = tempfile::tempdir().unwrap();
    let manager = Manager::new(dir.path(), Feed::new());
    let polls = Arc::new(AtomicUsize::new(0));
    let running = polls.clone();
    let (stop, rx) = watch::channel(false);
    let actor = tokio::spawn(manager.clone().run_with(rx, move |_, config, feed, mut cancel, _| {
        let running = running.clone();
        Box::pin(async move {
            assert_eq!(config.vin, "SYNTH000000000001");
            running.fetch_add(1, Ordering::SeqCst);
            feed.status(true, true, "reading");
            let _ = cancel.changed().await;
            running.fetch_sub(1, Ordering::SeqCst);
            Ok(Outcome::Done)
        })
    }));
    manager.command(configure("SYNTH000000000001", true)).await.unwrap();
    let replacement = "SYNTH000000000002";
    let invalid_key = manager.directory.join(format!("{}.pk8", hex(&Sha256::digest(replacement))));
    std::fs::create_dir(invalid_key).unwrap();
    assert!(manager.command(configure(replacement, true)).await.is_err());
    // The actor has serviced another request, so an admitted restoration could run.
    manager.command(Command::Cancel).await.unwrap();
    assert_eq!(manager.status().vin.as_deref(), Some("SYNTH000000000001"));
    assert_eq!(polls.load(Ordering::SeqCst), 1);
    stop.send(true).unwrap();
    actor.await.unwrap();
}

#[tokio::test]
async fn explicit_retry_interrupts_passive_failure_backoff() {
    let dir=tempfile::tempdir().unwrap();let manager=Manager::new(dir.path(),Feed::new());
    let polls=Arc::new(AtomicUsize::new(0));let p=polls.clone();let (stop,rx)=watch::channel(false);
    let actor=tokio::spawn(manager.clone().run_with(rx,move |_,_,feed,mut cancelled, _|{
        let polls=p.clone();Box::pin(async move { polls.fetch_add(1,Ordering::SeqCst);feed.status(true,false,"ble_scan_failed");let _=cancelled.changed().await;Ok(Outcome::Done) })
    }));
    manager.command(configure("SYNTH000000000001",true)).await.unwrap();
    tokio::time::timeout(Duration::from_secs(1),async { while polls.load(Ordering::SeqCst)!=1 { tokio::task::yield_now().await; } }).await.unwrap();
    manager.command(Command::Connect).await.unwrap();
    tokio::time::timeout(Duration::from_secs(1),async { while polls.load(Ordering::SeqCst)!=2 { tokio::task::yield_now().await; } }).await.unwrap();
    stop.send(true).unwrap();actor.await.unwrap();
}

#[tokio::test]
async fn acknowledged_command_stays_confirmed_when_readback_is_cancelled() {
    let dir=tempfile::tempdir().unwrap();let manager=Manager::new(dir.path(),Feed::new());
    let observer=manager.clone();let (stop,rx)=watch::channel(false);
    let actor=tokio::spawn(manager.clone().run_with(rx,move |operation,_,_,mut cancelled, _|{
        let manager=observer.clone();Box::pin(async move { match operation {
            Operation::ClimatePair=>Ok(Outcome::Done),
            Operation::ClimateQuery=>Ok(Outcome::Climate(Some(ClimateState{sampled_ms:Some(now_ms()),..Default::default()}))),
            Operation::ClimateCommand(_)=>{ manager.state.lock().unwrap().climate.last_command_status="confirmed";let _=cancelled.changed().await;Ok(Outcome::Climate(None)) },
            _=>{let _=cancelled.changed().await;Ok(Outcome::Done)}
        } })
    }));
    manager.command(configure("SYNTH000000000001",true)).await.unwrap();manager.command(Command::ClimatePair).await.unwrap();climate_ready(&manager).await;
    let replacement = "SYNTH000000000002";
    std::fs::create_dir(manager.directory.join(format!("{}.pk8", hex(&Sha256::digest(replacement))))).unwrap();
    for (interruption, rejected) in [(Command::Cancel, false), (configure(replacement, true), true)] {
        manager.command(Command::ClimateCommand(ClimateCommand::Power { on: true })).await.unwrap();
        tokio::time::timeout(Duration::from_secs(1), async {
            while manager.status().climate.last_command_status != "confirmed" { tokio::task::yield_now().await; }
        }).await.unwrap();
        assert_eq!(manager.command(interruption).await.is_err(), rejected);
        let status = manager.status();
        assert_eq!(status.vin.as_deref(), Some("SYNTH000000000001"));
        assert_eq!(status.climate.last_command_status, "confirmed");
        assert!(status.climate.state.is_none());
    }
    stop.send(true).unwrap();actor.await.unwrap();
}

#[tokio::test]
async fn native_write_waits_for_read_cleanup_and_rechecks_queued_revocation() {
    for (zones,revoke,max) in [([true,false],false,28.0),([false,true],false,28.0),([true,true],false,28.0),([true,false],true,28.0),([true,false],false,22.0)] {
        let dir=tempfile::tempdir().unwrap();let feed=Feed::new();let manager=Manager::new(dir.path(),feed.clone());
        let queries=Arc::new(AtomicUsize::new(0));let writes=Arc::new(AtomicUsize::new(0));
        let started=Arc::new(tokio::sync::Notify::new());let release=Arc::new(tokio::sync::Notify::new());
        let cleaned=Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (stop,rx)=watch::channel(false);
        let actor=tokio::spawn(manager.clone().run_with(rx,{
            let queries=queries.clone();let writes=writes.clone();let started=started.clone();let release=release.clone();let cleaned=cleaned.clone();
            move |operation,_,_,mut cancelled, _| {
                let queries=queries.clone();let writes=writes.clone();let started=started.clone();let release=release.clone();let cleaned=cleaned.clone();
                Box::pin(async move {match operation {
                    Operation::ClimatePair=>Ok(Outcome::Done),
                    Operation::ClimateQuery=>{
                        let refreshed=queries.fetch_add(1,Ordering::SeqCst)>0;
                        if refreshed {started.notify_one();release.notified().await;cleaned.store(true,Ordering::SeqCst);}
                        Ok(Outcome::Climate(Some(ClimateState{hvac_on:Some(false),driver_temp_celsius:Some(if refreshed {24.0} else {21.0}),passenger_temp_celsius:Some(if refreshed {25.0} else {22.0}),min_temp_celsius:Some(15.0),max_temp_celsius:Some(if refreshed {max} else {28.0}),sampled_ms:Some(now_ms()),..Default::default()})))
                    },
                    Operation::ClimateCommand(command)=>{
                        assert!(cleaned.load(Ordering::SeqCst),"write cannot start before read cleanup");
                        assert_eq!(command,ClimateCommand::SetTemperature{driver_celsius:if zones[0] {23.0} else {24.0},passenger_celsius:if zones[1] {22.0} else {25.0}},"unwritten zones must use the read completed after the request was queued");
                        writes.fetch_add(1,Ordering::SeqCst);Ok(Outcome::Climate(None))
                    },
                    _=>{let _=cancelled.changed().await;Ok(Outcome::Done)}
                }})
            }
        }));
        manager.command(configure("SYNTH000000000001",true)).await.unwrap();
        manager.command(Command::ClimatePair).await.unwrap();climate_ready(&manager).await;
        manager.command(Command::ClimateQuery).await.unwrap();climate_ready(&manager).await;
        let context=feed.climate().context;let (grant,_)=watch::channel(Some(context));
        let read=feed.request_climate(&feed.climate(),None,grant.subscribe(),[true;2]).unwrap().reply;
        tokio::time::timeout(Duration::from_secs(1),started.notified()).await.unwrap();
        let write=feed.request_climate(&feed.climate(),Some(ClimateCommand::SetTemperature{driver_celsius:23.0,passenger_celsius:22.0}),grant.subscribe(),zones).unwrap().reply;
        assert_eq!(writes.load(Ordering::SeqCst),0);
        if revoke {grant.send_replace(None);}
        release.notify_one();
        let _=tokio::time::timeout(Duration::from_secs(1),read).await.unwrap();
        assert_eq!(tokio::time::timeout(Duration::from_secs(1),write).await.unwrap().unwrap(),
            if !revoke && max == 28.0 { ClimateReply::Confirmed { readback: false } } else { ClimateReply::NotSent });
        assert_eq!(writes.load(Ordering::SeqCst),usize::from(!revoke && max==28.0),"revoked queued writes cannot run or retry");
        stop.send(true).unwrap();actor.await.unwrap();
    }
}

#[tokio::test]
async fn native_temperature_rechecks_the_other_zone_after_monitor_handoff() {
    use f50_core::vehicle::{Reading,Update};
    for zones in [[true,false],[false,true]] {
        let dir=tempfile::tempdir().unwrap();let feed=Feed::new();let manager=Manager::new(dir.path(),feed.clone());
        let updating=Arc::new(std::sync::atomic::AtomicBool::new(false));
        let writes=Arc::new(AtomicUsize::new(0));let (stop,rx)=watch::channel(false);
        let actor=tokio::spawn(manager.clone().run_with(rx,{
            let updating=updating.clone();let writes=writes.clone();
            move |operation,_,feed,mut cancelled, _| {
                let updating=updating.clone();let writes=writes.clone();
                Box::pin(async move {match operation {
                    Operation::ClimatePair=>Ok(Outcome::Done),
                    Operation::ClimateQuery=>Ok(Outcome::Climate(Some(ClimateState{driver_temp_celsius:Some(21.0),passenger_temp_celsius:Some(22.0),min_temp_celsius:Some(15.0),max_temp_celsius:Some(28.0),sampled_ms:Some(now_ms()-5000),..Default::default()}))),
                    Operation::Poll=>{
                        feed.status(true,true,"reading");let _=cancelled.changed().await;
                        if updating.load(Ordering::SeqCst) {
                            let now=now_ms();
                            feed.apply(Update::Climate(Reading{value:ClimateState{driver_temp_celsius:Some(24.0),passenger_temp_celsius:Some(25.0),min_temp_celsius:Some(15.0),max_temp_celsius:Some(28.0),sampled_ms:Some(now),..Default::default()},received_ms:now,sample_received_ms:now,sampled_ms:Some(now),sampled_time_trusted:true}));
                        }
                        Ok(Outcome::Done)
                    },
                    Operation::ClimateCommand(command)=>{
                        assert_eq!(command,ClimateCommand::SetTemperature{driver_celsius:if zones[0] {23.0} else {24.0},passenger_celsius:if zones[1] {23.0} else {25.0}},"Monitor readings completed during handoff must preserve the other zone");
                        writes.fetch_add(1,Ordering::SeqCst);Ok(Outcome::Climate(None))
                    },
                    _=>unreachable!(),
                }})
            }
        }));
        manager.command(configure("SYNTH000000000001",true)).await.unwrap();
        manager.command(Command::ClimatePair).await.unwrap();climate_ready(&manager).await;
        manager.command(Command::ClimateQuery).await.unwrap();climate_ready(&manager).await;
        tokio::time::timeout(Duration::from_secs(1),async {while !feed.snapshot().connected {tokio::task::yield_now().await;}}).await.unwrap();
        updating.store(true,Ordering::SeqCst);
        let context=feed.climate().context;let (grant,_)=watch::channel(Some(context));
        let reply=feed.request_climate(&feed.climate(),Some(ClimateCommand::SetTemperature{driver_celsius:23.0,passenger_celsius:23.0}),grant.subscribe(),zones).unwrap().reply;
        assert_eq!(tokio::time::timeout(Duration::from_secs(1),reply).await.unwrap().unwrap(),ClimateReply::Confirmed { readback: false });
        assert_eq!(writes.load(Ordering::SeqCst),1);
        stop.send(true).unwrap();actor.await.unwrap();
    }
}

#[tokio::test]
async fn uncertain_temperature_requires_readback_before_next_single_zone_write() {
    let dir=tempfile::tempdir().unwrap();let feed=Feed::new();let manager=Manager::new(dir.path(),feed.clone());
    let physical=Arc::new(Mutex::new((21.0f32,22.0f32)));let writes=Arc::new(AtomicUsize::new(0));
    let (stop,rx)=watch::channel(false);
    let actor=tokio::spawn(manager.clone().run_with(rx,{
        let physical=physical.clone();let writes=writes.clone();let manager=manager.clone();
        move |operation,_,_,mut cancelled, _| {
            let physical=physical.clone();let writes=writes.clone();let manager=manager.clone();
            Box::pin(async move {match operation {
                Operation::ClimatePair=>Ok(Outcome::Done),
                Operation::ClimateQuery=>{let (driver,passenger)=*physical.lock().unwrap();Ok(Outcome::Climate(Some(ClimateState{driver_temp_celsius:Some(driver),passenger_temp_celsius:Some(passenger),min_temp_celsius:Some(15.0),max_temp_celsius:Some(28.0),sampled_ms:Some(now_ms()),..Default::default()})))},
                Operation::ClimateCommand(ClimateCommand::SetTemperature{driver_celsius,passenger_celsius})=>{
                    manager.state.lock().unwrap().climate.last_command_status="pending";
                    *physical.lock().unwrap()=(driver_celsius,passenger_celsius);
                    if writes.fetch_add(1,Ordering::SeqCst)==0 {Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into())}
                    else {Ok(Outcome::Climate(Some(ClimateState{driver_temp_celsius:Some(driver_celsius),passenger_temp_celsius:Some(passenger_celsius),min_temp_celsius:Some(15.0),max_temp_celsius:Some(28.0),sampled_ms:Some(now_ms()),..Default::default()})))}
                },
                _=>{let _=cancelled.changed().await;Ok(Outcome::Done)}
            }})
        }
    }));
    manager.command(configure("SYNTH000000000001",true)).await.unwrap();
    manager.command(Command::ClimatePair).await.unwrap();climate_ready(&manager).await;
    manager.command(Command::ClimateQuery).await.unwrap();climate_ready(&manager).await;
    let context=feed.climate().context;let (grant,_)=watch::channel(Some(context));
    let first=feed.request_climate(&feed.climate(),Some(ClimateCommand::SetTemperature{driver_celsius:23.0,passenger_celsius:22.0}),grant.subscribe(),[true,false]).unwrap().reply;
    assert_eq!(tokio::time::timeout(Duration::from_secs(1),first).await.unwrap().unwrap(),ClimateReply::Unconfirmed);
    assert_eq!(*physical.lock().unwrap(),(23.0,22.0));
    assert_eq!(manager.status().climate.last_command_status,"unconfirmed");
    assert!(feed.climate().current().is_none());
    let second=feed.request_climate(&feed.climate(),Some(ClimateCommand::SetTemperature{driver_celsius:21.0,passenger_celsius:24.0}),grant.subscribe(),[false,true]);
    assert!(second.is_none(),"an uncertain command must invalidate control measurements");
    assert_eq!(writes.load(Ordering::SeqCst),1);
    manager.command(Command::ClimateQuery).await.unwrap();climate_ready(&manager).await;
    let recovered=feed.request_climate(&feed.climate(),Some(ClimateCommand::SetTemperature{driver_celsius:21.0,passenger_celsius:24.0}),grant.subscribe(),[false,true]).unwrap().reply;
    assert_eq!(tokio::time::timeout(Duration::from_secs(1),recovered).await.unwrap().unwrap(),ClimateReply::Confirmed { readback: true });
    assert_eq!(*physical.lock().unwrap(),(23.0,24.0));
    assert_eq!(writes.load(Ordering::SeqCst),2);
    stop.send(true).unwrap();actor.await.unwrap();
}

#[test]
fn control_outcomes_preserve_send_evidence_and_official_possible_success_fault() {
    use f50_core::tesla::Error;
    let dir = tempfile::tempdir().unwrap();
    let manager = Manager::new(dir.path(), Feed::new());
    for (before, error, expected) in [
        ("not_sent", Error::NotAuthorized, "not_sent"),
        ("pending", Error::Rejected, "rejected"),
        ("pending", Error::VehicleFault(7), "rejected"),
        ("pending", Error::VehicleFault(25), "unconfirmed"),
        ("pending", Error::Authentication, "unconfirmed"),
        ("pending", Error::Expired, "unconfirmed"),
        ("confirmed", Error::Malformed, "confirmed"),
    ] {
        manager.state.lock().unwrap().climate.last_command_status = before;
        manager.completed(Operation::ClimateCommand(ClimateCommand::Power { on: true }), Err(error.into())).unwrap();
        let status = manager.status().climate;
        assert_eq!(status.last_command_status, expected, "{error:?}");
        assert!(status.error_code.is_some());
        assert_eq!(status.vehicle_fault, match error { Error::VehicleFault(code) => Some(code), _ => None });
        assert!(status.state.is_none());
    }
}

#[test]
fn cleanup_failure_invalidates_current_measurements_and_preserves_ack_and_history() {
    for status in ["pending","confirmed"] {
        let dir=tempfile::tempdir().unwrap();let feed=Feed::new();let manager=Manager::new(dir.path(),feed.clone());let now=now_ms();
        let measured=ClimateState{driver_temp_celsius:Some(21.0),sampled_ms:Some(now),..Default::default()};
        feed.publish_climate(true,Some(measured),Some(now));let history=feed.snapshot().last_readings;
        let snapshot = feed.climate();
        let (grant, _) = watch::channel(Some(snapshot.context));
        let mut requests = feed.take_climate_requests().unwrap();
        let command = ClimateCommand::Power { on: true };
        let mut response = feed.request_climate(&snapshot, Some(command), grant.subscribe(), [false; 2]).unwrap().reply;
        let request = requests.try_recv().unwrap();
        {
            let mut s=manager.state.lock().unwrap();s.climate.authorized=true;s.climate.state=Some(measured);s.climate.received_ms=Some(now);s.climate.phase="command_pending";s.climate.last_command_status=status;
        }
        assert!(manager.cleanup_error().is_err());
        manager.reply_native(request);
        assert_eq!(response.try_recv().unwrap(), if status == "confirmed" {
            ClimateReply::Confirmed { readback: false }
        } else { ClimateReply::Unconfirmed });
        assert!(feed.request_climate(&snapshot, Some(command), grant.subscribe(), [false; 2]).is_none());
        let climate=manager.status().climate;
        assert!(climate.state.is_none());assert!(climate.received_ms.is_none());assert!(!climate.fresh);assert_eq!(climate.phase,"failed");
        assert_eq!(climate.last_command_status,if status=="confirmed" {"confirmed"} else {"unconfirmed"});
        assert_eq!(feed.snapshot().last_readings,history);assert!(feed.climate().current().is_none());
    }
}

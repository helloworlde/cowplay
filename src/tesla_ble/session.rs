//! A single service-scoped GATT owner. Identities and domains have separate protocol clients.
use super::{
    Result,
    transport::Link,
    worker::{Config, ReadHealth},
};
use f50_core::tesla::{Client, Identity};
use std::{
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};
use tokio::sync::{Mutex, watch};

#[derive(Default)]
pub(super) struct Store {
    slot: Mutex<Option<Session>>,
    retained: AtomicBool,
    handoff: AtomicBool,
    owned: std::sync::Mutex<Option<Arc<Mutex<Link>>>>,
}
pub(super) struct Session {
    pub(super) link: tokio::sync::OwnedMutexGuard<Link>,
    vin: String,
    clients: Vec<(PathBuf, bool, Client)>,
    pub(super) health: ReadHealth,
    pub(super) asleep: Option<bool>,
    pub(super) sleep_check: tokio::time::Instant,
    pub(super) next_poll: tokio::time::Instant,
}
impl Store {
    pub(super) fn handoff(&self) -> bool {
        self.handoff.load(Ordering::Acquire)
    }
    pub(super) fn set_handoff(&self, value: bool) {
        self.handoff.store(value, Ordering::Release);
    }
    pub(super) fn retained(&self) -> bool {
        self.retained.load(Ordering::Acquire)
    }
    pub(super) async fn connect(
        &self,
        config: &Config,
        bus: &str,
        adapter: u16,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<Session> {
        let client = Client::new(&config.vin, load_identity(config)?)?;
        let link = Link::begin_on(bus, stop.clone(), adapter).await?;
        let owned = Arc::new(Mutex::new(link));
        *self.owned.lock().unwrap() = Some(owned.clone());
        let mut link = owned.lock_owned().await;
        link.prepare_checked(&client.local_name(), stop).await?;
        Ok(Session {
            link,
            vin: config.vin.clone(),
            clients: Vec::new(),
            health: ReadHealth::default(),
            asleep: None,
            sleep_check: tokio::time::Instant::now(),
            next_poll: tokio::time::Instant::now(),
        })
    }
    pub(super) async fn take_retained(&self, vin: &str) -> Result<Option<Session>> {
        let cached = self.slot.lock().await.take();
        self.retained.store(false, Ordering::Release);
        if let Some(mut session) = cached {
            if session.vin == vin && session.link.alive().await {
                return Ok(Some(session));
            }
            session.link.close().await?;
        }
        Ok(None)
    }
    pub(super) async fn keep(&self, session: Session) {
        let mut slot = self.slot.lock().await;
        debug_assert!(slot.is_none(), "one inline owner per vehicle");
        *slot = Some(session);
        self.retained.store(true, Ordering::Release);
    }
    pub(super) async fn close(&self) -> Result<()> {
        let session = self.slot.lock().await.take();
        self.retained.store(false, Ordering::Release);
        if let Some(mut session) = session {
            session.link.close().await?;
            self.owned.lock().unwrap().take();
        } else {
            let owned = self.owned.lock().unwrap().take();
            if let Some(owned) = owned {
                owned.lock().await.close().await?;
            }
        }
        Ok(())
    }
}
pub(super) fn load_identity(config: &Config) -> Result<Identity> {
    let bytes = f50_server::settings::read(
        config
            .private_key
            .to_str()
            .ok_or("invalid Tesla identity path")?,
        4096,
    )?;
    Ok(Identity::from_pkcs8(&bytes)?)
}
impl Session {
    pub(super) async fn authenticate(
        &mut self,
        config: &Config,
        security: bool,
        control_stop: &mut watch::Receiver<bool>,
        stop: &mut watch::Receiver<bool>,
    ) -> Result<Option<usize>> {
        if *control_stop.borrow() { return Ok(None); }
        if let Some(index) = self
            .clients
            .iter()
            .position(|(key, domain, _)| key == &config.private_key && *domain == security)
        {
            return Ok(Some(index));
        }
        let identity = load_identity(config)?;
        let mut client = if security {
            Client::security(&config.vin, identity)?
        } else {
            Client::new(&config.vin, identity)?
        };
        let confirmed = tokio::time::timeout(Duration::from_secs(4), async {
            self.link.send(&client.hello(), stop).await?;
            while let Some(packet) = self.link.receive_until_paused(control_stop, || !*stop.borrow()).await? {
                if client.accept_hello(&packet)? {
                    return Ok::<_, Box<dyn std::error::Error + Send + Sync>>(true);
                }
            }
            Ok(false)
        })
        .await??;
        if !confirmed { return Ok(None); }
        self.clients
            .push((config.private_key.clone(), security, client));
        Ok(Some(self.clients.len() - 1))
    }
    pub(super) fn forget_driver(&mut self, config: &Config) {
        self.clients.retain(|(key, security, _)| *security || key != &config.private_key);
    }
    pub(super) fn parts(&mut self, index: usize) -> (&mut Link, &mut Client, &mut ReadHealth) {
        (&mut self.link, &mut self.clients[index].2, &mut self.health)
    }
    pub(super) async fn finish(mut self, store: Option<&Arc<Store>>, retain: bool) -> Result<()> {
        if retain && self.link.can_reuse() {
            if let Some(store) = store {
                store.keep(self).await;
                return Ok(());
            }
        }
        self.link.close().await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::Ordering;
    async fn fixture() -> (
        zbus::Connection,
        Arc<Store>,
        Config,
        watch::Sender<bool>,
        Session,
        Arc<super::super::gatt::tests::Remote>,
    ) {
        let (server, bus, remote) = super::super::gatt::tests::fixture().await;
        let (stop, mut cancelled) = watch::channel(false);
        let mut link = Link::using_bus(bus, ":1.42".into(), "S0000000000000000C", &mut cancelled)
            .await
            .unwrap();
        link.receive(&mut cancelled).await.unwrap();
        link.receive(&mut cancelled).await.unwrap();
        let store = Arc::new(Store::default());
        let owned = Arc::new(Mutex::new(link));
        *store.owned.lock().unwrap() = Some(owned.clone());
        let config = Config {
            vin: "SYNTH000000000001".into(),
            private_key: PathBuf::from("unused-synthetic-key"),
        };
        let session = Session {
            link: owned.lock_owned().await,
            vin: config.vin.clone(),
            clients: vec![],
            health: ReadHealth::default(),
            asleep: None,
            sleep_check: tokio::time::Instant::now(),
            next_poll: tokio::time::Instant::now(),
        };
        (server, store, config, stop, session, remote)
    }
    #[tokio::test]
    async fn handoff_keeps_one_gatt_owner_and_preserves_category_backoff() {
        let (_server, store, config, stop, mut session, remote) = fixture().await;
        session.health.failures = [3, 1, 2, 1];
        let deadline = tokio::time::Instant::now() + Duration::from_secs(20);
        session.health.retry_at = [Some(deadline), None, Some(deadline), None];
        for marker in [1u8, 2, 3] {
            session
                .link
                .send(&[marker], &mut stop.subscribe())
                .await
                .unwrap();
            session.finish(Some(&store), true).await.unwrap();
            assert!(store.retained());
            assert_eq!(remote.disconnects.load(Ordering::SeqCst), 0);
            session = store
                .take_retained(&config.vin)
                .await
                .unwrap()
                .unwrap();
            assert_eq!(session.health.failures, [3, 1, 2, 1]);
            assert_eq!(session.health.retry_at[0], Some(deadline));
        }
        assert_eq!(remote.subscribes.load(Ordering::SeqCst), 1);
        session.finish(Some(&store), true).await.unwrap();
        store.close().await.unwrap();
        assert_eq!(remote.disconnects.load(Ordering::SeqCst), 1);
        assert_eq!(remote.unsubscribes.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn optional_sleep_handshake_yields_after_its_frame_without_a_reply() {
        let (_server, store, mut config, io, mut session, remote) = fixture().await;
        let dir = tempfile::tempdir().unwrap();
        config.private_key = dir.path().join("synthetic-monitor.pk8");
        super::super::worker::keygen(&config.private_key).unwrap();
        let (handoff, mut control_stop) = watch::channel(false);
        let mut io_stop = io.subscribe();
        let authentication = session.authenticate(&config, true, &mut control_stop, &mut io_stop);
        let cancel_after_frame = async {
            loop {
                let frame = remote.writes.lock().unwrap().concat();
                if frame.len() >= 2 && frame.len() == usize::from(u16::from_be_bytes([frame[0], frame[1]])) + 2 {
                    handoff.send_replace(true);
                    break;
                }
                tokio::task::yield_now().await;
            }
        };
        let (result, _) = tokio::time::timeout(Duration::from_secs(1), async {
            tokio::join!(authentication, cancel_after_frame)
        }).await.unwrap();
        assert!(result.unwrap().is_none());
        assert!(session.link.can_reuse());
        session.finish(Some(&store), true).await.unwrap();
        assert!(store.retained());
        assert_eq!(remote.disconnects.load(Ordering::SeqCst), 0);
        store.close().await.unwrap();
    }
    #[tokio::test]
    async fn actor_abort_leaves_an_explicit_service_cleanup_owner() {
        let (_server, store, _config, _stop, session, remote) = fixture().await;
        let (entered, ready) = tokio::sync::oneshot::channel();
        let task = tokio::spawn(async move {
            let _session = session;
            let _ = entered.send(());
            std::future::pending::<()>().await;
        });
        ready.await.unwrap();
        task.abort();
        let _ = task.await;
        assert!(
            remote.connected.load(Ordering::SeqCst),
            "dropping a task alone is not a physical disconnect"
        );
        store.close().await.unwrap();
        assert!(!remote.connected.load(Ordering::SeqCst));
        assert_eq!(remote.disconnects.load(Ordering::SeqCst), 1);
    }
    #[tokio::test]
    async fn partial_receive_and_cancelled_write_are_never_retained() {
        let (server, store, _config, stop, mut session, remote) = fixture().await;
        server
            .emit_signal(
                None::<&str>,
                "/org/bluez/hci0/dev_00_11_22_33_44_66/service001/char001",
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
                &(
                    "org.bluez.GattCharacteristic1",
                    std::collections::HashMap::from([(
                        "Value",
                        zbus::zvariant::Value::from(vec![0u8, 8, 1]),
                    )]),
                    Vec::<String>::new(),
                ),
            )
            .await
            .unwrap();
        assert!(
            tokio::time::timeout(
                Duration::from_millis(30),
                session.link.receive(&mut stop.subscribe())
            )
            .await
            .is_err()
        );
        assert!(!session.link.can_reuse());
        session.finish(Some(&store), true).await.unwrap();
        assert!(!store.retained());
        assert_eq!(remote.disconnects.load(Ordering::SeqCst), 1);
        let (_server, store, _config, stop, session, remote) = fixture().await;
        let mut cancelled = stop.subscribe();
        let cancel = async {
            while remote.writes.lock().unwrap().is_empty() {
                tokio::task::yield_now().await;
            }
            stop.send(true).unwrap();
        };
        let (result, ()) = tokio::join!(session.link.send(&[1; 600], &mut cancelled), cancel);
        assert!(result.is_err());
        assert!(!remote.writes.lock().unwrap().is_empty());
        assert!(
            remote.writes.lock().unwrap().len()
                < super::super::Frames::chunks(&[1; 600], 20).unwrap().len()
        );
        session.finish(Some(&store), true).await.unwrap();
        assert!(!store.retained());
        assert_eq!(remote.disconnects.load(Ordering::SeqCst), 1);
    }
    #[tokio::test]
    async fn broken_bus_cleanup_always_reports_uncertain_ownership() {
        let (server, store, _config, _stop, mut session, _remote) = fixture().await;
        server.close().await.unwrap();
        let error = session.link.close().await.unwrap_err();
        assert!(
            error
                .downcast_ref::<super::super::transport::Failure>()
                .unwrap()
                .cleanup_uncertain
        );
        drop(session);
        let _ = store.close().await;
    }
    #[tokio::test]
    async fn both_enrollment_permissions_remain_owned_during_confirmation_and_abort() {
        for permission in [
            f50_core::tesla::EnrollmentPermission::VehicleMonitor,
            f50_core::tesla::EnrollmentPermission::Driver,
        ] {
            let (_server, store, mut config, stop, session, remote) = fixture().await;
            let dir = tempfile::tempdir().unwrap();
            config.private_key = dir.path().join("synthetic-enrollment.pk8");
            super::super::worker::keygen(&config.private_key).unwrap();
            store.keep(session).await;
            let progress = Arc::new(AtomicBool::new(false));
            let seen = progress.clone();
            let owned = store.clone();
            let task = tokio::spawn(async move {
                super::super::worker::enroll_shared(
                    config,
                    stop.subscribe(),
                    "unused",
                    0,
                    permission,
                    move |phase| {
                        if phase == "awaiting_confirmation" {
                            seen.store(true, Ordering::SeqCst);
                        }
                    },
                    owned,
                )
                .await
            });
            tokio::time::timeout(Duration::from_secs(1), async {
                while !progress.load(Ordering::SeqCst) {
                    tokio::task::yield_now().await;
                }
            })
            .await
            .unwrap();
            task.abort();
            let _ = task.await;
            assert!(remote.connected.load(Ordering::SeqCst));
            store.close().await.unwrap();
            assert!(!remote.connected.load(Ordering::SeqCst));
            assert_eq!(remote.disconnects.load(Ordering::SeqCst), 1);
        }
    }

    #[tokio::test]
    async fn service_cleanup_after_a_nonretained_session_is_idempotent() {
        let (_server, store, _config, _stop, session, remote) = fixture().await;
        session.finish(None, false).await.unwrap();
        assert_eq!(remote.disconnects.load(Ordering::SeqCst), 1);
        store.close().await.unwrap();
        assert_eq!(remote.disconnects.load(Ordering::SeqCst), 1);
    }
    #[tokio::test]
    async fn complete_message_with_partial_tail_cannot_start_a_new_request() {
        let (server, store, _config, stop, mut session, remote) = fixture().await;
        server
            .emit_signal(
                None::<&str>,
                "/org/bluez/hci0/dev_00_11_22_33_44_66/service001/char001",
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
                &(
                    "org.bluez.GattCharacteristic1",
                    std::collections::HashMap::from([(
                        "Value",
                        zbus::zvariant::Value::from(vec![0u8, 2, 8, 9, 0, 8, 1]),
                    )]),
                    Vec::<String>::new(),
                ),
            )
            .await
            .unwrap();
        assert_eq!(
            session.link.receive(&mut stop.subscribe()).await.unwrap(),
            vec![8, 9]
        );
        assert!(!session.link.can_reuse());
        assert!(
            session
                .link
                .send(&[1, 2, 3], &mut stop.subscribe())
                .await
                .is_err()
        );
        assert!(
            remote.writes.lock().unwrap().is_empty(),
            "including a resync retry, no request may follow an incomplete notification frame"
        );
        session.finish(Some(&store), true).await.unwrap();
        store.close().await.unwrap();
        assert_eq!(remote.disconnects.load(Ordering::SeqCst), 1);
    }
}

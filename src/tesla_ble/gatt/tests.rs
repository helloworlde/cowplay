use super::*;
use std::sync::{
    Arc,
    atomic::{AtomicBool, AtomicUsize, Ordering},
};
const OWNER: &str = ":1.42";
const DEVICE: &str = "/org/bluez/hci0/dev_00_11_22_33_44_66";
const SERVICE_PATH: &str = "/org/bluez/hci0/dev_00_11_22_33_44_66/service001";
const RX: &str = "/org/bluez/hci0/dev_00_11_22_33_44_66/service001/char001";
const TX: &str = "/org/bluez/hci0/dev_00_11_22_33_44_66/service001/char002";
#[derive(Default)]
pub(in crate::tesla_ble) struct Remote {
    pub(in crate::tesla_ble) connected: AtomicBool,
    pub(in crate::tesla_ble) disconnects: AtomicUsize,
    pub(in crate::tesla_ble) subscribes: AtomicUsize,
    pub(in crate::tesla_ble) unsubscribes: AtomicUsize,
    fail_subscribe: AtomicBool,
    fail_connect: AtomicBool,
    competing_connection: std::sync::Mutex<Option<ConnectError>>,
    hold_competing_reply: AtomicBool,
    competing_request: tokio::sync::Notify,
    release_competing_reply: tokio::sync::Notify,
    fail_cleanup: AtomicBool,
    hang_connect: AtomicBool,
    drop_during_cleanup: AtomicBool,
    delay_services: AtomicBool,
    pub(in crate::tesla_ble) writes: std::sync::Mutex<Vec<Vec<u8>>>,
}
struct Device(Arc<Remote>);
#[derive(Debug, zbus::DBusError)]
#[zbus(prefix = "org.bluez.Error")]
enum ConnectError {
    AlreadyConnected(String),
    InProgress(String),
    Failed(String),
}
#[zbus::interface(name = "org.bluez.Device1")]
impl Device {
    #[zbus(property)]
    fn name(&self) -> &str {
        "S0000000000000000C"
    }
    async fn connect(&self, #[zbus(connection)] c: &Connection) -> std::result::Result<(), ConnectError> {
        self.0.connected.store(true, Ordering::SeqCst);
        let conflict = self.0.competing_connection.lock().unwrap().take();
        if let Some(error) = conflict {
            if self.0.hold_competing_reply.load(Ordering::SeqCst) {
                self.0.competing_request.notify_one();
                self.0.release_competing_reply.notified().await;
            }
            return Err(error);
        }
        c.emit_signal(
            None::<&str>,
            DEVICE,
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            &(
                "org.bluez.Device1",
                HashMap::from([
                    ("Connected", Value::from(true)),
                    ("ServicesResolved", Value::from(!self.0.delay_services.load(Ordering::SeqCst))),
                ]),
                Vec::<String>::new(),
            ),
        )
        .await.map_err(|e| ConnectError::Failed(e.to_string()))?;
        if self.0.hang_connect.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(300)).await;
        }
        if self.0.delay_services.load(Ordering::SeqCst) {
            tokio::time::sleep(Duration::from_millis(10_300)).await;
            self.0.delay_services.store(false, Ordering::SeqCst);
        }
        if self.0.fail_connect.load(Ordering::SeqCst) {
            return Err(ConnectError::Failed(
                "synthetic failed Connect after side effect".into(),
            ));
        }
        Ok(())
    }
    fn disconnect(&self) -> zbus::fdo::Result<()> {
        self.0.disconnects.fetch_add(1, Ordering::SeqCst);
        if self.0.drop_during_cleanup.load(Ordering::SeqCst) && !self.0.connected.load(Ordering::SeqCst) {
            return Err(zbus::fdo::Error::Failed("synthetic link already disconnected".into()));
        }
        if self.0.fail_cleanup.load(Ordering::SeqCst) {
            return Err(zbus::fdo::Error::Failed(
                "synthetic disconnect failure".into(),
            ));
        }
        self.0.connected.store(false, Ordering::SeqCst);
        Ok(())
    }
    #[zbus(property)]
    fn connected(&self) -> bool {
        self.0.connected.load(Ordering::SeqCst)
    }
    #[zbus(property)]
    fn services_resolved(&self) -> bool {
        self.0.connected.load(Ordering::SeqCst) && !self.0.delay_services.load(Ordering::SeqCst)
    }
    #[zbus(property, name = "UUIDs")]
    fn uuids(&self) -> Vec<String> {
        vec![SERVICE.into()]
    }
}
struct Service;
#[zbus::interface(name = "org.bluez.GattService1")]
impl Service {
    #[zbus(property, name = "UUID")]
    fn uuid(&self) -> &str {
        SERVICE
    }
    #[zbus(property)]
    fn device(&self) -> ObjectPath<'_> {
        ObjectPath::try_from(DEVICE).unwrap()
    }
}
struct Characteristic(Arc<Remote>, bool);
#[zbus::interface(name = "org.bluez.GattCharacteristic1")]
impl Characteristic {
    fn write_value(
        &self,
        bytes: Vec<u8>,
        options: HashMap<String, OwnedValue>,
    ) -> zbus::fdo::Result<()> {
        if options.get("type").and_then(|v| <&str>::try_from(v).ok()) != Some("request") {
            return Err(zbus::fdo::Error::Failed(
                "expected acknowledged GATT write".into(),
            ));
        }
        self.0.writes.lock().unwrap().push(bytes);
        Ok(())
    }
    #[zbus(property, name = "UUID")]
    fn uuid(&self) -> &str {
        if self.1 { FROM_VEHICLE } else { TO_VEHICLE }
    }
    #[zbus(property)]
    fn service(&self) -> ObjectPath<'_> {
        ObjectPath::try_from(SERVICE_PATH).unwrap()
    }
    #[zbus(property)]
    fn flags(&self) -> Vec<String> {
        vec![if self.1 {
            "notify".into()
        } else {
            "write".into()
        }]
    }
    async fn start_notify(&self, #[zbus(connection)] c: &Connection) -> zbus::fdo::Result<()> {
        self.0.subscribes.fetch_add(1, Ordering::SeqCst);
        if self.0.fail_subscribe.load(Ordering::SeqCst) {
            return Err(zbus::fdo::Error::Failed(
                "synthetic subscribe failure".into(),
            ));
        }
        for bytes in [vec![0u8], vec![2, 8, 9, 0, 1, 7]] {
            let changed = HashMap::from([("Value", Value::from(bytes))]);
            c.emit_signal(
                None::<&str>,
                RX,
                "org.freedesktop.DBus.Properties",
                "PropertiesChanged",
                &(
                    "org.bluez.GattCharacteristic1",
                    changed,
                    Vec::<String>::new(),
                ),
            )
            .await?;
        }
        Ok(())
    }
    fn stop_notify(&self) -> zbus::fdo::Result<()> {
        self.0.unsubscribes.fetch_add(1, Ordering::SeqCst);
        if self.0.drop_during_cleanup.load(Ordering::SeqCst) {
            self.0.connected.store(false, Ordering::SeqCst);
            return Err(zbus::fdo::Error::Failed("synthetic link dropped before unsubscribe".into()));
        }
        Ok(())
    }
}
pub(in crate::tesla_ble) async fn fixture() -> (Connection, Connection, Arc<Remote>) {
    let remote = Arc::new(Remote::default());
    let (a, b) = tokio::net::UnixStream::pair().unwrap();
    let server = zbus::connection::Builder::unix_stream(a)
        .server("0123456789abcdef0123456789abcdef")
        .unwrap()
        .p2p()
        .unique_name(OWNER)
        .unwrap()
        .serve_at("/", zbus::fdo::ObjectManager)
        .unwrap()
        .serve_at(ADAPTER, Adapter::default())
        .unwrap()
        .serve_at(DEVICE, Device(remote.clone()))
        .unwrap()
        .serve_at(SERVICE_PATH, Service)
        .unwrap()
        .serve_at(RX, Characteristic(remote.clone(), true))
        .unwrap()
        .serve_at(TX, Characteristic(remote.clone(), false))
        .unwrap()
        .build();
    let client = zbus::connection::Builder::unix_stream(b)
        .p2p()
        .unique_name(":1.43")
        .unwrap()
        .method_timeout(Duration::from_millis(100))
        .build();
    let (server, client) = tokio::try_join!(server, client).unwrap();
    (server, client, remote)
}

#[tokio::test]
async fn production_connect_outlives_the_property_query_deadline() {
    let (_server, bus, remote) = fixture().await;
    let (_stop, mut cancelled) = watch::channel(false);
    remote.hang_connect.store(true, Ordering::SeqCst);
    let mut link = super::super::transport::Link::using_bus(bus, OWNER.into(), "S0000000000000000C", &mut cancelled).await.unwrap();
    assert!(remote.connected.load(Ordering::SeqCst));
    assert_eq!(remote.subscribes.load(Ordering::SeqCst), 1);
    assert_eq!(remote.disconnects.load(Ordering::SeqCst), 0);
    link.close().await.unwrap();
}

#[tokio::test]
async fn established_link_waits_for_services_after_connect_reply_deadline() {
    let (_server, bus, remote) = fixture().await;
    let (_stop, mut cancelled) = watch::channel(false);
    remote.delay_services.store(true, Ordering::SeqCst);
    let mut link = super::super::transport::Link::using_bus(bus, OWNER.into(), "S0000000000000000C", &mut cancelled).await.unwrap();
    assert!(remote.connected.load(Ordering::SeqCst));
    assert_eq!(remote.subscribes.load(Ordering::SeqCst), 1);
    assert_eq!(remote.disconnects.load(Ordering::SeqCst), 0);
    link.close().await.unwrap();
}

#[tokio::test]
async fn production_cleanup_rechecks_whether_the_link_dropped() {
    for dropped in [true, false] {
        let (_server, bus, remote) = fixture().await;
        let (_stop, mut cancelled) = watch::channel(false);
        let mut link = super::super::transport::Link::using_bus(bus, OWNER.into(), "S0000000000000000C", &mut cancelled).await.unwrap();
        remote.drop_during_cleanup.store(dropped, Ordering::SeqCst);
        remote.fail_cleanup.store(true, Ordering::SeqCst);
        let result = link.close().await;
        if dropped {
            assert!(!remote.connected.load(Ordering::SeqCst));
            result.unwrap();
        } else {
            assert!(remote.connected.load(Ordering::SeqCst));
            assert_eq!(result.unwrap_err().to_string(), "Tesla BLE cleanup_failed");
        }
        assert_eq!(remote.unsubscribes.load(Ordering::SeqCst), 1);
        assert_eq!(remote.disconnects.load(Ordering::SeqCst), 1);
    }
}
#[tokio::test]
async fn gatt_discovers_subscribes_reassembles_and_cleans_up() {
    let (_s, c, r) = fixture().await;
    let (_stop, rx) = watch::channel(false);
    let report = observe_on(&c, OWNER, DEVICE, Duration::from_millis(30), rx)
        .await
        .unwrap();
    assert_eq!(report.notifications, 2);
    assert_eq!(report.complete_messages, 2);
    assert!(!report.cancelled);
    assert!(!r.connected.load(Ordering::SeqCst));
    assert_eq!(r.subscribes.load(Ordering::SeqCst), 1);
    assert_eq!(r.unsubscribes.load(Ordering::SeqCst), 1);
    assert_eq!(r.disconnects.load(Ordering::SeqCst), 1);
    assert!(!serde_json::to_string(&report).unwrap().contains(DEVICE));
}
#[tokio::test]
async fn partial_connect_and_subscription_failures_are_cleaned_up() {
    for fail_connect in [true, false] {
        let (_s, c, r) = fixture().await;
        let (_stop, rx) = watch::channel(false);
        r.fail_connect.store(fail_connect, Ordering::SeqCst);
        r.fail_subscribe.store(!fail_connect, Ordering::SeqCst);
        assert!(
            observe_on(&c, OWNER, DEVICE, Duration::from_millis(30), rx)
                .await
                .is_err()
        );
        assert!(!r.connected.load(Ordering::SeqCst));
        assert_eq!(r.disconnects.load(Ordering::SeqCst), 1);
        assert_eq!(
            r.unsubscribes.load(Ordering::SeqCst),
            usize::from(!fail_connect)
        );
    }
}
#[tokio::test]
async fn connected_target_is_never_disconnected_by_probe() {
    let (_s, c, r) = fixture().await;
    let (_stop, rx) = watch::channel(false);
    r.connected.store(true, Ordering::SeqCst);
    assert!(
        observe_on(&c, OWNER, DEVICE, Duration::from_millis(30), rx)
            .await
            .is_err()
    );
    assert_eq!(r.disconnects.load(Ordering::SeqCst), 0);
    assert_eq!(r.subscribes.load(Ordering::SeqCst), 0);
}
#[tokio::test]
async fn probe_preserves_a_connection_taken_between_the_property_read_and_connect() {
    for conflict in [ConnectError::AlreadyConnected("connected".into()), ConnectError::InProgress("connecting".into())] {
        let (_server, bus, remote) = fixture().await;
        let (_stop, rx) = watch::channel(false);
        *remote.competing_connection.lock().unwrap() = Some(conflict);
        assert!(observe_on(&bus, OWNER, DEVICE, Duration::from_millis(30), rx).await.is_err());
        assert_eq!(remote.disconnects.load(Ordering::SeqCst), 0);
        assert!(remote.connected.load(Ordering::SeqCst));
        assert_eq!(remote.subscribes.load(Ordering::SeqCst), 0);
    }
}
#[tokio::test]
async fn cancellation_keeps_a_competing_connection_when_its_reply_is_in_flight() {
    let mut disconnects = Vec::new();
    for production in [false, true] {
        let (_server, bus, remote) = fixture().await;
        let (stop, mut rx) = watch::channel(false);
        *remote.competing_connection.lock().unwrap() = Some(ConnectError::InProgress("connecting".into()));
        remote.hold_competing_reply.store(true, Ordering::SeqCst);
        let connect = async {
            if production {
                super::super::transport::Link::using_bus(bus, OWNER.into(), "S0000000000000000C", &mut rx).await.is_err()
            } else {
                observe_on(&bus, OWNER, DEVICE, Duration::from_millis(30), rx).await.is_err()
            }
        };
        let cancel = async {
            remote.competing_request.notified().await;
            stop.send(true).unwrap();
            tokio::task::yield_now().await;
            remote.release_competing_reply.notify_one();
        };
        let (failed, ()) = tokio::join!(biased; connect, cancel);
        assert!(failed);
        assert_eq!(remote.subscribes.load(Ordering::SeqCst), 0);
        disconnects.push(remote.disconnects.load(Ordering::SeqCst));
    }
    assert_eq!(disconnects, [0, 0], "the probe and the production link must preserve the other owner");
}
#[tokio::test]
async fn cancellation_releases_subscription_and_connection() {
    let (_s, c, r) = fixture().await;
    let (stop, rx) = watch::channel(false);
    let cancel = async {
        tokio::time::sleep(Duration::from_millis(20)).await;
        stop.send(true).unwrap();
    };
    let (report, ()) = tokio::join!(
        observe_on(&c, OWNER, DEVICE, Duration::from_secs(60), rx),
        cancel
    );
    assert!(report.unwrap().cancelled);
    assert_eq!(r.unsubscribes.load(Ordering::SeqCst), 1);
    assert_eq!(r.disconnects.load(Ordering::SeqCst), 1);
    assert!(!r.connected.load(Ordering::SeqCst));
}
#[tokio::test]
async fn cleanup_failure_cannot_be_a_successful_probe() {
    let (_s, c, r) = fixture().await;
    let (_stop, rx) = watch::channel(false);
    r.fail_cleanup.store(true, Ordering::SeqCst);
    let error = observe_on(&c, OWNER, DEVICE, Duration::from_millis(10), rx)
        .await
        .unwrap_err();
    assert!(error.to_string().contains("cleanup failed"));
}
#[tokio::test]
async fn timed_out_and_cancelled_connect_attempts_are_disconnected() {
    for cancel in [false, true] {
        let (_s, c, r) = fixture().await;
        let (stop, rx) = watch::channel(false);
        r.hang_connect.store(true, Ordering::SeqCst);
        let trigger = async {
            if cancel {
                tokio::time::sleep(Duration::from_millis(20)).await;
                stop.send(true).unwrap();
            }
        };
        let (result, ()) = tokio::join!(
            observe_on(&c, OWNER, DEVICE, Duration::from_secs(60), rx),
            trigger
        );
        assert!(result.is_err());
        assert_eq!(r.disconnects.load(Ordering::SeqCst), 1);
        assert!(!r.connected.load(Ordering::SeqCst));
        assert_eq!(r.subscribes.load(Ordering::SeqCst), 0);
    }
}
#[tokio::test]
async fn primary_phase_is_preserved_when_cleanup_also_fails() {
    let (_s, c, r) = fixture().await;
    let (_stop, rx) = watch::channel(false);
    r.fail_subscribe.store(true, Ordering::SeqCst);
    r.fail_cleanup.store(true, Ordering::SeqCst);
    let error = observe_on(&c, OWNER, DEVICE, Duration::from_millis(10), rx)
        .await
        .unwrap_err()
        .to_string();
    assert!(error.contains("phase=subscription, primary_failed=true"));
    assert!(error.contains("unsubscribe_ok=true, disconnect_ok=false"));
}
#[tokio::test]
async fn characteristics_must_belong_to_one_service_of_exact_target() {
    let (_s, c, _r) = fixture().await;
    let objects: Objects = Proxy::new(&c, OWNER, "/", "org.freedesktop.DBus.ObjectManager")
        .await
        .unwrap()
        .call("GetManagedObjects", &())
        .await
        .unwrap();
    assert_eq!(characteristics(&objects, DEVICE).unwrap().rx, RX);
    assert!(characteristics(&objects, "/org/bluez/hci0/dev_00_11_22_33_44_77").is_err());
    let mut moved = objects
        .iter()
        .map(|(path, interfaces)| {
            (
                path.clone(),
                interfaces
                    .iter()
                    .map(|(i, p)| {
                        (
                            i.clone(),
                            p.iter()
                                .map(|(k, v)| (k.clone(), v.try_clone().unwrap()))
                                .collect(),
                        )
                    })
                    .collect(),
            )
        })
        .collect::<Objects>();
    let impostor = moved
        .remove(&OwnedObjectPath::try_from(TX).unwrap())
        .unwrap();
    moved.insert(
        OwnedObjectPath::try_from("/org/bluez/hci0/dev_00_11_22_33_44_77/service001/char002")
            .unwrap(),
        impostor,
    );
    assert!(
        characteristics(&moved, DEVICE).is_err(),
        "unrelated device's TX cannot complete target service"
    );
    let mut duplicate = objects;
    let properties = duplicate
        .get(&OwnedObjectPath::try_from(RX).unwrap())
        .unwrap()
        .iter()
        .map(|(i, p)| {
            (
                i.clone(),
                p.iter()
                    .map(|(k, v)| (k.clone(), v.try_clone().unwrap()))
                    .collect(),
            )
        })
        .collect();
    duplicate.insert(
        OwnedObjectPath::try_from(format!("{SERVICE_PATH}/char003")).unwrap(),
        properties,
    );
    assert!(
        characteristics(&duplicate, DEVICE).is_err(),
        "ambiguous RX must be rejected"
    );
}

#[derive(Default)]
struct Adapter {
    discovering: AtomicBool,
    starts: AtomicUsize,
    stops: AtomicUsize,
}
#[zbus::interface(name = "org.bluez.Adapter1")]
impl Adapter {
    #[zbus(property)]
    fn powered(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn discovering(&self) -> bool {
        self.discovering.load(Ordering::SeqCst)
    }
    fn set_discovery_filter(&self, _filter: HashMap<String, OwnedValue>) {}
    async fn start_discovery(&self, #[zbus(connection)] c: &Connection) -> zbus::fdo::Result<()> {
        self.starts.fetch_add(1, Ordering::SeqCst);
        self.discovering.store(true, Ordering::SeqCst);
        c.emit_signal(
            None::<&str>,
            DEVICE,
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            &(
                "org.bluez.Device1",
                HashMap::from([("RSSI", Value::from(-50i16))]),
                Vec::<String>::new(),
            ),
        )
        .await?;
        Ok(())
    }
    fn stop_discovery(&self) {
        self.stops.fetch_add(1, Ordering::SeqCst);
        self.discovering.store(false, Ordering::SeqCst);
    }
}

#[tokio::test]
async fn vehicle_waits_for_an_existing_discovery_and_never_stops_its_owner() {
    let (server,bus,remote)=fixture().await;
    let adapter=server.object_server().interface::<_,Adapter>(ADAPTER).await.unwrap();
    adapter.get().await.discovering.store(true,Ordering::SeqCst);
    let (stop,mut cancelled)=watch::channel(false);
    let open=tokio::spawn(async move { super::super::transport::Link::using_bus(bus,OWNER.into(),"S0000000000000000C",&mut cancelled).await });
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(adapter.get().await.starts.load(Ordering::SeqCst),0);assert_eq!(adapter.get().await.stops.load(Ordering::SeqCst),0);
    adapter.get().await.discovering.store(false,Ordering::SeqCst);
    server.emit_signal(None::<&str>,ADAPTER,"org.freedesktop.DBus.Properties","PropertiesChanged",&("org.bluez.Adapter1",HashMap::from([("Discovering",Value::from(false))]),Vec::<String>::new())).await.unwrap();
    let mut link=tokio::time::timeout(Duration::from_secs(1),open).await.unwrap().unwrap().unwrap();
    assert_eq!(adapter.get().await.starts.load(Ordering::SeqCst),1);assert_eq!(adapter.get().await.stops.load(Ordering::SeqCst),1);
    link.close().await.unwrap();assert_eq!(remote.disconnects.load(Ordering::SeqCst),1);drop(stop);
    let (server,bus,_remote)=fixture().await;
    let adapter=server.object_server().interface::<_,Adapter>(ADAPTER).await.unwrap();adapter.get().await.discovering.store(true,Ordering::SeqCst);
    let (stop,mut cancelled)=watch::channel(false);
    let open=tokio::spawn(async move { super::super::transport::Link::using_bus(bus,OWNER.into(),"S0000000000000000C",&mut cancelled).await });
    tokio::time::sleep(Duration::from_millis(20)).await;stop.send(true).unwrap();assert!(open.await.unwrap().is_err());
    assert!(adapter.get().await.discovering.load(Ordering::SeqCst));assert_eq!(adapter.get().await.starts.load(Ordering::SeqCst),0);assert_eq!(adapter.get().await.stops.load(Ordering::SeqCst),0);
}

//! Synthetic Tesla/BlueZ peer for the real Manager/worker/crypto/GATT production path.
//! Only fixed synthetic vehicle identities and freshly generated disposable client keys are used.
use cowplay::tesla_ble::{
    Frames,
    management::{Command, Manager},
};
use f50_core::tesla::{Client, Identity};
use f50_server::vehicle::ClimateReply;
use p256::{PublicKey, SecretKey};
use ring::{aead, hmac};
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::{Duration, Instant},
};
use zbus::{
    Connection,
    zvariant::{ObjectPath, OwnedValue, Value},
};
const VIN: &str = "SYNTH000000000001";
const ADAPTER: &str = "/org/bluez/hci0";
const DEVICE: &str = "/org/bluez/hci0/dev_00_11_22_33_44_66";
const SERVICE: &str = "/org/bluez/hci0/dev_00_11_22_33_44_66/service001";
const RX: &str = "/org/bluez/hci0/dev_00_11_22_33_44_66/service001/char001";
const TX: &str = "/org/bluez/hci0/dev_00_11_22_33_44_66/service001/char002";
fn var(mut n: u64) -> Vec<u8> {
    let mut b = vec![];
    while n >= 128 {
        b.push(n as u8 | 128);
        n >>= 7;
    }
    b.push(n as u8);
    b
}
fn b(n: u32, v: &[u8]) -> Vec<u8> {
    let mut o = var(u64::from(n) * 8 + 2);
    o.extend(var(v.len() as u64));
    o.extend(v);
    o
}
fn i(n: u32, v: u64) -> Vec<u8> {
    let mut o = var(u64::from(n) * 8);
    o.extend(var(v));
    o
}
fn f(n: u32, v: u32) -> Vec<u8> {
    let mut o = var(u64::from(n) * 8 + 5);
    o.extend(v.to_le_bytes());
    o
}
fn join(parts: Vec<Vec<u8>>) -> Vec<u8> {
    parts.concat()
}
#[derive(Clone)]
enum Field {
    Int(u64),
    Bytes(Vec<u8>),
    Fixed(u32),
}
struct Pb(Vec<(u32, Field)>);
impl Pb {
    fn parse(mut v: &[u8]) -> Self {
        fn get(v: &mut &[u8]) -> u64 {
            let mut n = 0;
            let mut shift = 0;
            loop {
                let x = v[0];
                *v = &v[1..];
                n |= u64::from(x & 127) << shift;
                if x < 128 {
                    return n;
                }
                shift += 7;
            }
        }
        let mut out = vec![];
        while !v.is_empty() {
            let tag = get(&mut v);
            let x = match tag & 7 {
                0 => Field::Int(get(&mut v)),
                2 => {
                    let n = get(&mut v) as usize;
                    let x = Field::Bytes(v[..n].to_vec());
                    v = &v[n..];
                    x
                }
                5 => {
                    let x = Field::Fixed(u32::from_le_bytes(v[..4].try_into().unwrap()));
                    v = &v[4..];
                    x
                }
                _ => panic!("unexpected synthetic wire type"),
            };
            out.push(((tag >> 3) as u32, x));
        }
        Self(out)
    }
    fn bytes(&self, n: u32) -> &[u8] {
        self.0
            .iter()
            .find_map(|(k, v)| {
                if *k == n {
                    if let Field::Bytes(x) = v {
                        Some(x.as_slice())
                    } else {
                        None
                    }
                } else {
                    None
                }
            })
            .unwrap_or(&[])
    }
    fn int(&self, n: u32) -> u64 {
        self.0
            .iter()
            .find_map(|(k, v)| {
                if *k == n {
                    if let Field::Int(x) = v {
                        Some(*x)
                    } else {
                        None
                    }
                } else {
                    None
                }
            })
            .unwrap_or(0)
    }
    fn fixed(&self, n: u32) -> u32 {
        self.0
            .iter()
            .find_map(|(k, v)| {
                if *k == n {
                    if let Field::Fixed(x) = v {
                        Some(*x)
                    } else {
                        None
                    }
                } else {
                    None
                }
            })
            .unwrap_or(0)
    }
    fn nested(&self, n: u32) -> Self {
        Self::parse(self.bytes(n))
    }
    fn has(&self, n: u32) -> bool {
        self.0.iter().any(|(k, _)| *k == n)
    }
}
fn metadata(parts: &[(u8, &[u8])]) -> Vec<u8> {
    let mut o = vec![];
    for (k, v) in parts {
        o.extend([*k, v.len() as u8]);
        o.extend(*v);
    }
    o.push(255);
    o
}
fn key(public: &[u8]) -> [u8; 16] {
    let remote = SecretKey::from_slice(&[7; 32]).unwrap();
    let public = PublicKey::from_sec1_bytes(public).unwrap();
    let shared = p256::ecdh::diffie_hellman(remote.to_nonzero_scalar(), public.as_affine());
    sha1::Sha1::digest(shared.raw_secret_bytes())[..16]
        .try_into()
        .unwrap()
}
fn cipher(key: &[u8]) -> aead::LessSafeKey {
    aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_128_GCM, key).unwrap())
}
fn stamp() -> Vec<u8> {
    i(1, f50_server::vehicle::now_ms() / 1000)
}
#[derive(Default)]
struct Peer {
    connected: AtomicBool,
    discovering: AtomicBool,
    connects: AtomicUsize,
    disconnects: AtomicUsize,
    subscribes: AtomicUsize,
    charge: AtomicUsize,
    tires: AtomicUsize,
    drive: AtomicUsize,
    monitor_climate: AtomicUsize,
    climate: AtomicUsize,
    controls: AtomicUsize,
    frames: Mutex<Frames>,
    roles: Mutex<HashMap<Vec<u8>, u64>>,
    sessions: Mutex<HashSet<(Vec<u8>, u8)>>,
    hvac: AtomicBool,
    temperatures: Mutex<(f32, f32)>,
    max_defrost: AtomicBool,
    hold_charge: AtomicBool,
    charge_held: AtomicBool,
    release_charge: tokio::sync::Notify,
    hold_driver_read: AtomicBool,
    driver_read_held: AtomicBool,
    release_driver_read: tokio::sync::Notify,
    reject_control: AtomicBool,
    fail_driver_read: AtomicBool,
    drop_control_ack: AtomicBool,
    drop_during_cleanup: AtomicBool,
}
impl Peer {
    fn response(&self, wire: &[u8]) -> Option<Vec<u8>> {
        let m = Pb::parse(wire);
        if !m.has(6) {
            // The synthetic owner approves precisely the requested role; this is not
            // physical NFC acceptance. No implicit Owner or Driver upgrade is allowed.
            let permission = m.nested(1).nested(2).nested(16).nested(5);
            let public = permission.nested(1).bytes(1).to_vec();
            let role = permission.int(4);
            assert!(!public.is_empty());
            assert!(matches!(role, 3 | 5));
            self.roles.lock().unwrap().insert(public, role);
            return None;
        }
        let domain = m.nested(6).int(1) as u8;
        let route = m.nested(7).bytes(2).to_vec();
        let uuid = m.bytes(51);
        let envelope = || {
            join(vec![
                b(6, &b(2, &route)),
                b(7, &i(1, u64::from(domain))),
                b(50, uuid),
            ])
        };
        if m.has(14) {
            let public = m.nested(14).bytes(1).to_vec();
            if !self.roles.lock().unwrap().contains_key(&public) {
                return Some(join(vec![envelope(), b(12, &join(vec![i(1, 2), i(2, 3)]))]));
            }
            self.sessions
                .lock()
                .unwrap()
                .insert((public.clone(), domain));
            let key = key(&public);
            use p256::elliptic_curve::sec1::ToEncodedPoint;
            let remote = SecretKey::from_slice(&[7; 32])
                .unwrap()
                .public_key()
                .to_encoded_point(false);
            let info = join(vec![
                i(1, 6),
                b(2, remote.as_bytes()),
                b(3, &[8; 16]),
                f(4, 1000),
            ]);
            let sub = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, &key), b"session info");
            let mut data = metadata(&[(0, &[6]), (2, VIN.as_bytes()), (6, uuid)]);
            data.extend(&info);
            let tag = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, sub.as_ref()), &data);
            return Some(join(vec![
                envelope(),
                b(15, &info),
                b(13, &b(6, &b(1, tag.as_ref()))),
            ]));
        }
        let signature = m.nested(13);
        let public = signature.nested(1).bytes(1).to_vec();
        assert!(
            self.sessions
                .lock()
                .unwrap()
                .contains(&(public.clone(), domain)),
            "signed request requires its own identity/domain handshake"
        );
        let role = *self.roles.lock().unwrap().get(&public).unwrap();
        let key = key(&public);
        let auth = signature.nested(5);
        let count = (auth.int(3) as u32).to_be_bytes();
        let expiry = auth.fixed(4).to_be_bytes();
        let flags = (m.int(52) as u32).to_be_bytes();
        let aad = Sha256::digest(metadata(&[
            (0, &[5]),
            (1, &[domain]),
            (2, VIN.as_bytes()),
            (3, auth.bytes(1)),
            (4, &expiry),
            (5, &count),
            (7, &flags),
        ]));
        let mut plain = m.bytes(10).to_vec();
        plain.extend(auth.bytes(5));
        let plaintext = cipher(&key)
            .open_in_place(
                aead::Nonce::try_assume_unique_for_key(auth.bytes(2)).unwrap(),
                aead::Aad::from(aad.as_slice()),
                &mut plain,
            )
            .unwrap()
            .to_vec();
        let request = Pb::parse(&plaintext);
        let body = if domain == 2 {
            assert_eq!(plaintext, b(1, &[]), "VCSEC remains read-only GET_STATUS");
            b(1, &i(3, 1))
        } else {
            let action = request.nested(2);
            let get = action.nested(1);
            if [10, 12, 14].iter().any(|field| action.has(*field)) && self.reject_control.swap(false, Ordering::SeqCst) {
                b(1, &i(1, 1))
            } else if get.has(2) {
                assert_eq!(role, 5, "monitor reads keep the read-only identity");
                if self.hold_charge.swap(false, Ordering::SeqCst) {
                    self.charge_held.store(true, Ordering::SeqCst);
                }
                self.charge.fetch_add(1, Ordering::SeqCst);
                join(vec![
                    b(1, &[]),
                    b(
                        2,
                        &b(
                            3,
                            &join(vec![i(114, 68), f(111, 200f32.to_bits()), b(1,&b(5,&[])),b(28,&b(5,&[])),b(44, &stamp())]),
                        ),
                    ),
                ])
            } else if get.has(14) {
                assert_eq!(role, 5, "tire reads keep the read-only identity");
                self.tires.fetch_add(1, Ordering::SeqCst);
                let mut state = b(1,&stamp());
                for wheel in 0..4 {
                    state.extend(f(2 + wheel, 2.5f32.to_bits()));
                    state.extend(b(6 + wheel, &stamp()));
                    state.extend(i(10+wheel,u64::from(wheel==0)));
                    state.extend(i(14+wheel,0));
                }
                state.extend(f(18,2.8f32.to_bits()));state.extend(f(19,2.9f32.to_bits()));
                join(vec![b(1, &[]), b(2, &b(19, &state))])
            } else if get.has(4) {
                assert_eq!(role,5,"drive reads use the Monitor identity");
                self.drive.fetch_add(1,Ordering::SeqCst);
                join(vec![b(1,&[]),b(2,&b(5,&join(vec![b(1,&b(5,&[])),f(106,60.5f32.to_bits()),i(103,(-23i64) as u64),i(105,1_234_500),b(4,&stamp())])))])
            } else if get.has(3) {
                assert!(role==3||role==5,"climate reads use Monitor or explicitly enrolled Driver");
                if role==5 {self.monitor_climate.fetch_add(1,Ordering::SeqCst);} else {
                    self.climate.fetch_add(1,Ordering::SeqCst);
                    if self.hold_driver_read.swap(false, Ordering::SeqCst) {
                        self.driver_read_held.store(true, Ordering::SeqCst);
                    }
                }
                if role==3 && self.fail_driver_read.swap(false,Ordering::SeqCst) { b(1,&i(1,1)) } else {
                let (driver, passenger) = *self.temperatures.lock().unwrap();
                join(vec![
                    b(
                        2,
                        &b(
                            4,
                            &join(vec![
                                i(110, u64::from(self.hvac.load(Ordering::SeqCst))),
                                f(101, 24f32.to_bits()),
                                f(102, 28f32.to_bits()),
                                f(103, driver.to_bits()),
                                f(104, passenger.to_bits()),
                                f(111, 15f32.to_bits()),
                                f(112, 28f32.to_bits()),
                                b(33, &stamp()),
                                b(35,&b(if self.max_defrost.load(Ordering::SeqCst){3}else{1},&[])),
                                i(109,3),i(136,1),i(107,0),i(108,0),
                            ]),
                        ),
                    ),
                ])
                }
            } else if action.has(10) {
                assert_eq!(role, 3, "read-only identities cannot control the vehicle");
                self.controls.fetch_add(1, Ordering::SeqCst);
                self.hvac
                    .store(action.nested(10).int(1) != 0, Ordering::SeqCst);
                Vec::new()
            } else if action.has(14) {
                assert_eq!(role, 3, "Monitor cannot change temperature");
                let temperature = action.nested(14);
                assert!(temperature.nested(5).has(3), "pinned official temperature level");
                let (driver, passenger) = (f32::from_bits(temperature.fixed(6)), f32::from_bits(temperature.fixed(7)));
                assert!((15.0..=28.0).contains(&driver) && (15.0..=28.0).contains(&passenger));
                self.controls.fetch_add(1, Ordering::SeqCst);
                *self.temperatures.lock().unwrap() = (driver, passenger);
                Vec::new()
            } else if action.has(12) {
                assert_eq!(role,3,"Monitor cannot control maximum defrost");
                assert_eq!(action.nested(12).int(2),0,"no manual override");
                self.controls.fetch_add(1,Ordering::SeqCst);
                self.max_defrost.store(action.nested(12).int(1)!=0,Ordering::SeqCst);
                Vec::new()
            } else {
                panic!("unexpected synthetic command")
            }
        };
        if domain==3 && [10,12,14].iter().any(|field|request.nested(2).has(*field)) && self.drop_control_ack.swap(false,Ordering::SeqCst) { return None; }
        let counter = 1u32.to_be_bytes();
        let response_flags = 0u32.to_be_bytes();
        let fault = 0u32.to_be_bytes();
        let mut request_id = vec![5];
        request_id.extend(auth.bytes(5));
        let aad = Sha256::digest(metadata(&[
            (0, &[9]),
            (1, &[domain]),
            (2, VIN.as_bytes()),
            (5, &counter),
            (7, &response_flags),
            (8, &request_id),
            (9, &fault),
        ]));
        let mut encrypted = body;
        let tag = cipher(&key)
            .seal_in_place_separate_tag(
                aead::Nonce::assume_unique_for_key([9; 12]),
                aead::Aad::from(aad.as_slice()),
                &mut encrypted,
            )
            .unwrap();
        Some(join(vec![
            envelope(),
            b(10, &encrypted),
            b(
                13,
                &b(9, &join(vec![b(1, &[9; 12]), i(2, 1), b(3, tag.as_ref())])),
            ),
        ]))
    }
}
struct Bus(Arc<AtomicBool>, Arc<AtomicBool>);
#[zbus::interface(name = "org.freedesktop.DBus")]
impl Bus {
    fn hello(&self) -> &str {
        ":1.43"
    }
    async fn get_name_owner(&self, _name: &str) -> &str {
        self.0.store(true, Ordering::SeqCst);
        while !self.1.load(Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
        ":1.42"
    }
    fn add_match(&self, _rule: &str) {}
    fn remove_match(&self, _rule: &str) {}
}
struct Adapter(Arc<Peer>);
#[zbus::interface(name = "org.bluez.Adapter1")]
impl Adapter {
    #[zbus(property)]
    fn powered(&self) -> bool {
        true
    }
    #[zbus(property)]
    fn discovering(&self) -> bool {
        self.0.discovering.load(Ordering::SeqCst)
    }
    fn set_discovery_filter(&self, _filter: HashMap<String, OwnedValue>) {}
    async fn start_discovery(&self, #[zbus(connection)] c: &Connection) -> zbus::fdo::Result<()> {
        self.0.discovering.store(true, Ordering::SeqCst);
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
        self.0.discovering.store(false, Ordering::SeqCst);
    }
}
struct Device(Arc<Peer>, String);
#[zbus::interface(name = "org.bluez.Device1")]
impl Device {
    #[zbus(property)]
    fn name(&self) -> &str {
        &self.1
    }
    #[zbus(property)]
    fn connected(&self) -> bool {
        self.0.connected.load(Ordering::SeqCst)
    }
    #[zbus(property)]
    fn services_resolved(&self) -> bool {
        self.0.connected.load(Ordering::SeqCst)
    }
    fn connect(&self) {
        *self.0.frames.lock().unwrap() = Frames::default();
        self.0.connected.store(true, Ordering::SeqCst);
        self.0.connects.fetch_add(1, Ordering::SeqCst);
    }
    fn disconnect(&self) -> zbus::fdo::Result<()> {
        if self.0.drop_during_cleanup.load(Ordering::SeqCst) && !self.0.connected.load(Ordering::SeqCst) {
            return Err(zbus::fdo::Error::Failed("synthetic link already disconnected".into()));
        }
        self.0.connected.store(false, Ordering::SeqCst);
        self.0.disconnects.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}
struct Service;
#[zbus::interface(name = "org.bluez.GattService1")]
impl Service {
    #[zbus(property, name = "UUID")]
    fn uuid(&self) -> &str {
        cowplay::tesla_ble::SERVICE
    }
    #[zbus(property)]
    fn device(&self) -> ObjectPath<'_> {
        ObjectPath::try_from(DEVICE).unwrap()
    }
}
struct Characteristic(Arc<Peer>, bool);
#[zbus::interface(name = "org.bluez.GattCharacteristic1")]
impl Characteristic {
    #[zbus(property, name = "UUID")]
    fn uuid(&self) -> &str {
        if self.1 {
            cowplay::tesla_ble::FROM_VEHICLE
        } else {
            cowplay::tesla_ble::TO_VEHICLE
        }
    }
    #[zbus(property)]
    fn service(&self) -> ObjectPath<'_> {
        ObjectPath::try_from(SERVICE).unwrap()
    }
    #[zbus(property)]
    fn flags(&self) -> Vec<String> {
        vec![if self.1 {
            "notify".into()
        } else {
            "write".into()
        }]
    }
    fn start_notify(&self) {
        self.0.subscribes.fetch_add(1, Ordering::SeqCst);
    }
    fn stop_notify(&self) -> zbus::fdo::Result<()> {
        if self.0.drop_during_cleanup.load(Ordering::SeqCst) {
            self.0.connected.store(false, Ordering::SeqCst);
            return Err(zbus::fdo::Error::Failed("synthetic link dropped before unsubscribe".into()));
        }
        Ok(())
    }
    async fn write_value(
        &self,
        bytes: Vec<u8>,
        _options: HashMap<String, OwnedValue>,
        #[zbus(connection)] c: &Connection,
    ) -> zbus::fdo::Result<()> {
        let packets = self
            .0
            .frames
            .lock()
            .unwrap()
            .receive(&bytes, Instant::now())
            .unwrap();
        for packet in packets {
            if let Some(response) = self.0.response(&packet) {
                if self.0.charge_held.load(Ordering::SeqCst) {
                    self.0.release_charge.notified().await;
                    self.0.charge_held.store(false, Ordering::SeqCst);
                }
                if self.0.driver_read_held.load(Ordering::SeqCst) {
                    self.0.release_driver_read.notified().await;
                    self.0.driver_read_held.store(false, Ordering::SeqCst);
                }
                for chunk in Frames::chunks(&response, 20).unwrap() {
                    c.emit_signal(
                        None::<&str>,
                        RX,
                        "org.freedesktop.DBus.Properties",
                        "PropertiesChanged",
                        &(
                            "org.bluez.GattCharacteristic1",
                            HashMap::from([("Value", Value::from(chunk))]),
                            Vec::<String>::new(),
                        ),
                    )
                    .await?;
                }
            }
        }
        Ok(())
    }
}
async fn wait(label: &str, condition: impl Fn() -> bool) {
    tokio::time::timeout(Duration::from_secs(8), async {
        while !condition() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap_or_else(|_| panic!("timeout: {label}"));
}
#[tokio::main]
async fn main() {
    let dir = tempfile::tempdir().unwrap();
    let socket = dir.path().join("synthetic-bus");
    let listener = tokio::net::UnixListener::bind(&socket).unwrap();
    let peer = Arc::new(Peer::default());
    *peer.temperatures.lock().unwrap() = (21.0, 22.0);
    let remote = peer.clone();
    let name = Client::new(VIN, Identity::generate()).unwrap().local_name();
    let server = tokio::spawn(async move {
        let mut connections = tokio::task::JoinSet::new();
        loop {
            let (stream, _) = tokio::select! {
                accepted = listener.accept() => accepted.unwrap(),
                completed = connections.join_next(), if !connections.is_empty() => { completed.unwrap().unwrap(); continue; }
            };
            let p = remote.clone();
            let n = name.clone();
            connections.spawn(async move {
                // The real client pipelines Hello during SASL. Register only the bus interface
                // until Hello is complete; initial InterfacesAdded signals must not precede it.
                let requested = Arc::new(AtomicBool::new(false));
                let ready = Arc::new(AtomicBool::new(false));
                let bus = zbus::connection::Builder::unix_stream(stream)
                    .server("0123456789abcdef0123456789abcdef")
                    .unwrap()
                    .p2p()
                    .serve_at(
                        "/org/freedesktop/DBus",
                        Bus(requested.clone(), ready.clone()),
                    )
                    .unwrap()
                    .build()
                    .await;
                let bus = match bus {
                    Ok(bus) => bus,
                    Err(zbus::Error::InputOutput(error)) if error.kind()==std::io::ErrorKind::BrokenPipe => return,
                    Err(error) => panic!("synthetic bus handshake failed: {error}"),
                };
                while !requested.load(Ordering::SeqCst) {
                    tokio::task::yield_now().await;
                }
                bus.set_unique_name(":1.42").unwrap();
                let objects = bus.object_server();
                objects.at("/", zbus::fdo::ObjectManager).await.unwrap();
                objects.at(ADAPTER, Adapter(p.clone())).await.unwrap();
                objects.at(DEVICE, Device(p.clone(), n)).await.unwrap();
                objects.at(SERVICE, Service).await.unwrap();
                objects
                    .at(RX, Characteristic(p.clone(), true))
                    .await
                    .unwrap();
                objects.at(TX, Characteristic(p, false)).await.unwrap();
                ready.store(true, Ordering::SeqCst);
                let _bus = bus;
                std::future::pending::<()>().await;
            });
        }
    });

    let feed = f50_server::vehicle::Feed::new();
    let manager = Manager::new(dir.path(), feed.clone());
    let (stop, cancelled) = tokio::sync::watch::channel(false);
    let actor = tokio::spawn(manager.clone().run(
        format!("unix:path={}", socket.display()),
        0,
        cancelled,
    ));

    manager
        .command(Command::Configure {
            vin: Some(VIN.into()),
            enabled: true,
        })
        .await
        .unwrap();
    wait("unknown key is not authorized", || {
        manager.status().phase == "not_authorized"
    })
    .await;
    manager.command(Command::Pair).await.unwrap();
    wait("monitor data", || {
        feed.snapshot().values.soc_pct == Some(68.0)
            && feed.snapshot().values.tires_kpa == [Some(250.0); 4]
            && feed.snapshot().values.power_kw == Some(-23.0)
            && feed.snapshot().values.gear == Some(f50_core::vehicle::Gear::D)
            && feed.snapshot().values.climate.is_some_and(|s|s.inside_temp_celsius==Some(24.0))
    })
    .await;
    assert!(peer.drive.load(Ordering::SeqCst)>0&&peer.monitor_climate.load(Ordering::SeqCst)>0);
    let observed=feed.snapshot();
    assert_eq!(observed.last_readings["tire_hard_warning_0"].reading.value.as_bool(),Some(true));
    assert_eq!(observed.last_readings["tire_soft_warning_0"].reading.value.as_bool(),Some(false));
    assert!((observed.last_readings["recommended_tires_kpa_0"].reading.value.as_f64().unwrap()-280.0).abs()<0.001);
    assert!(!manager.status().climate.authorized,"Monitor readings do not grant Driver control");
    manager.command(Command::ClimatePair).await.unwrap();
    wait("Driver enrollment", || manager.status().climate.authorized).await;
    wait("monitor after enrollment", || {
        feed.snapshot().values.soc_pct == Some(68.0)
            && feed.snapshot().values.tires_kpa == [Some(250.0); 4]
    })
    .await;
    let baseline = (
        peer.connects.load(Ordering::SeqCst),
        peer.disconnects.load(Ordering::SeqCst),
        peer.subscribes.load(Ordering::SeqCst),
    );
    peer.hold_charge.store(true, Ordering::SeqCst);
    wait("monitor request is in flight", || {
        peer.charge_held.load(Ordering::SeqCst)
    })
    .await;
    let handoff_manager = manager.clone();
    let query = tokio::spawn(async move { handoff_manager.command(Command::ClimateQuery).await });
    tokio::time::sleep(Duration::from_millis(20)).await;
    assert_eq!(
        (
            peer.connects.load(Ordering::SeqCst),
            peer.disconnects.load(Ordering::SeqCst),
            peer.subscribes.load(Ordering::SeqCst)
        ),
        baseline,
        "handoff drains the bounded in-flight read without disconnecting"
    );
    peer.release_charge.notify_one();
    let started = query.await.unwrap().unwrap();
    assert_eq!(started.vehicle.values.soc_pct, Some(68.0));
    assert_eq!(started.vehicle.values.tires_kpa, [Some(250.0); 4]);
    wait("Driver climate read", || manager.status().climate.fresh).await;
    assert_eq!(feed.snapshot().values.soc_pct, Some(68.0));
    assert_eq!(feed.snapshot().values.tires_kpa, [Some(250.0); 4]);
    let started = manager
        .command(Command::ClimateCommand(
            f50_core::tesla::ClimateCommand::Power { on: true },
        ))
        .await
        .unwrap();
    assert_eq!(started.vehicle.values.soc_pct, Some(68.0));
    assert_eq!(started.vehicle.values.tires_kpa, [Some(250.0); 4]);
    assert_eq!(
        peer.roles.lock().unwrap().len(),
        2,
        "monitor and Driver have distinct enrolled public keys"
    );
    wait("ACK plus actual readback", || {
        let s = manager.status();
        s.climate.last_command_status == "confirmed"
            && s.climate
                .state
                .as_ref()
                .is_some_and(|s| s.hvac_on == Some(true))
            && s.climate.fresh
    })
    .await;
    assert_eq!(peer.controls.load(Ordering::SeqCst), 1);
    manager.command(Command::ClimateCommand(f50_core::tesla::ClimateCommand::MaxDefrost{on:true})).await.unwrap();
    wait("maximum defrost ACK and real readback",||{let s=manager.status();s.climate.last_command_status=="confirmed"&&s.climate.state.as_ref().is_some_and(|s|s.defrost_mode==Some(f50_core::vehicle::DefrostMode::Max))}).await;
    assert_eq!(peer.controls.load(Ordering::SeqCst),2,"each requested control is sent once");
    let context = feed.climate().context;
    let (grant, _) = tokio::sync::watch::channel(Some(context));
    for (zones, requested, expected) in [
        ([true, false], (23.5, 22.0), (23.5, 22.0)),
        ([false, true], (21.0, 24.5), (23.5, 24.5)),
        ([true, true], (15.0, 28.0), (15.0, 28.0)),
    ] {
        let before = peer.controls.load(Ordering::SeqCst);
        let reply = feed.request_climate(&feed.climate(), Some(f50_core::tesla::ClimateCommand::SetTemperature {
            driver_celsius: requested.0, passenger_celsius: requested.1,
        }), grant.subscribe(), zones).unwrap().reply;
        assert_eq!(tokio::time::timeout(Duration::from_secs(8), reply).await.unwrap().unwrap(), ClimateReply::Confirmed { readback: true });
        let state = manager.status().climate;
        assert_eq!(state.last_command_status, "confirmed");
        assert!(state.fresh);
        let measured = state.state.unwrap();
        assert_eq!((measured.driver_temp_celsius, measured.passenger_temp_celsius), (Some(expected.0), Some(expected.1)));
        assert_eq!(*peer.temperatures.lock().unwrap(), expected);
        assert_eq!(peer.controls.load(Ordering::SeqCst), before + 1, "a temperature command is transmitted once");
    }
    let before = peer.controls.load(Ordering::SeqCst);
    peer.hold_driver_read.store(true, Ordering::SeqCst);
    let snapshot = feed.climate();
    let mut first = feed.request_climate(&snapshot, Some(f50_core::tesla::ClimateCommand::SetTemperature {
        driver_celsius: 23.5, passenger_celsius: 28.0,
    }), grant.subscribe(), [true, false]).unwrap();
    tokio::time::timeout(Duration::from_secs(8), first.acknowledged.take().unwrap()).await.unwrap().unwrap();
    wait("Driver readback paused after ACK", || peer.driver_read_held.load(Ordering::SeqCst)).await;
    assert!(matches!(first.reply.try_recv(), Err(tokio::sync::oneshot::error::TryRecvError::Empty)));
    let second = feed.request_climate(&snapshot, Some(f50_core::tesla::ClimateCommand::SetTemperature {
        driver_celsius: 15.0, passenger_celsius: 24.5,
    }), grant.subscribe(), [false, true]).unwrap();
    assert!(!second.sent.load(Ordering::Acquire), "queued command must wait for the previous readback");
    assert_eq!(peer.controls.load(Ordering::SeqCst), before + 1);
    peer.release_driver_read.notify_one();
    for reply in [first.reply, second.reply] {
        assert_eq!(tokio::time::timeout(Duration::from_secs(8), reply).await.unwrap().unwrap(), ClimateReply::Confirmed { readback: true });
    }
    assert_eq!(*peer.temperatures.lock().unwrap(), (23.5, 24.5));
    assert_eq!(peer.controls.load(Ordering::SeqCst), before + 2, "two distinct requests each send once");

    let before = peer.controls.load(Ordering::SeqCst);
    let invalid = feed.request_climate(&feed.climate(), Some(f50_core::tesla::ClimateCommand::SetTemperature {
        driver_celsius: 14.5, passenger_celsius: 22.0,
    }), grant.subscribe(), [true; 2]).unwrap().reply;
    assert_eq!(tokio::time::timeout(Duration::from_secs(8), invalid).await.unwrap().unwrap(), ClimateReply::NotSent);
    assert_eq!(peer.controls.load(Ordering::SeqCst), before, "out-of-range temperature never reaches GATT");
    assert!(peer.climate.load(Ordering::SeqCst) >= 2);
    let charge = peer.charge.load(Ordering::SeqCst);
    wait("monitor continues", || {
        peer.charge.load(Ordering::SeqCst) > charge
    })
    .await;
    assert_eq!(
        (
            peer.connects.load(Ordering::SeqCst),
            peer.disconnects.load(Ordering::SeqCst),
            peer.subscribes.load(Ordering::SeqCst)
        ),
        baseline,
        "no reconnect during monitor/Driver/readback handoff"
    );
    let writes = peer.controls.load(Ordering::SeqCst);
    peer.reject_control.store(true,Ordering::SeqCst);
    manager.command(Command::ClimateCommand(f50_core::tesla::ClimateCommand::Power{on:false})).await.unwrap();
    wait("explicit vehicle rejection",|| manager.status().climate.last_command_status=="rejected").await;
    assert_eq!(peer.controls.load(Ordering::SeqCst),writes);
    manager.command(Command::ClimateQuery).await.unwrap();
    wait("fresh Driver state after rejection",||manager.status().climate.fresh).await;
    peer.fail_driver_read.store(true,Ordering::SeqCst);
    manager.command(Command::ClimateCommand(f50_core::tesla::ClimateCommand::Power{on:false})).await.unwrap();
    wait("confirmed ACK without readback",||manager.status().climate.phase=="readback_failed").await;
    assert_eq!(manager.status().climate.last_command_status,"confirmed");
    assert!(manager.status().climate.state.is_none());
    assert_eq!(peer.controls.load(Ordering::SeqCst),writes+1);
    manager.command(Command::ClimateQuery).await.unwrap();
    wait("fresh Driver state before lost ACK",||manager.status().climate.fresh).await;
    peer.drop_control_ack.store(true,Ordering::SeqCst);
    manager.command(Command::ClimateCommand(f50_core::tesla::ClimateCommand::Power{on:true})).await.unwrap();
    wait("lost ACK remains unknown",||manager.status().climate.last_command_status=="unconfirmed").await;
    assert!(peer.hvac.load(Ordering::SeqCst),"a lost ACK can follow a successfully applied command");
    assert_eq!(manager.status().climate.error_code,Some("timeout"));
    assert!(manager.status().climate.state.is_none());
    assert_eq!(peer.controls.load(Ordering::SeqCst),writes+2);
    manager.command(Command::Disconnect).await.unwrap();
    manager.command(Command::Connect).await.unwrap();
    wait("monitor reconnect",||feed.snapshot().values.soc_pct==Some(68.0)).await;
    manager.command(Command::ClimateQuery).await.unwrap();
    wait("Driver read after reconnect",||manager.status().climate.fresh).await;
    assert_eq!(peer.controls.load(Ordering::SeqCst),writes+2,"reconnect and readback never replay a control");

    wait("current Driver state published after reconnect", || feed.climate().current().is_some()).await;
    let snapshot = feed.climate();
    let (grant, _) = tokio::sync::watch::channel(Some(snapshot.context));
    let connects = peer.connects.load(Ordering::SeqCst);
    peer.fail_driver_read.store(true, Ordering::SeqCst);
    peer.drop_during_cleanup.store(true, Ordering::SeqCst);
    let reply = feed.request_climate(&snapshot, Some(f50_core::tesla::ClimateCommand::SetTemperature {
        driver_celsius: 23.5, passenger_celsius: 24.0,
    }), grant.subscribe(), [true; 2]).unwrap().reply;
    assert_eq!(tokio::time::timeout(Duration::from_secs(8), reply).await.unwrap().unwrap(), ClimateReply::Confirmed { readback: false });
    peer.drop_during_cleanup.store(false, Ordering::SeqCst);
    assert_eq!(*peer.temperatures.lock().unwrap(), (23.5, 24.0));
    assert_eq!(peer.controls.load(Ordering::SeqCst), writes+3);
    wait("dropped link during cleanup permits monitor recovery", || {
        peer.connects.load(Ordering::SeqCst) > connects && feed.snapshot().values.soc_pct == Some(68.0)
    }).await;

    manager.command(Command::ClimateQuery).await.unwrap();
    wait("fresh Driver state before queued write recovery", || feed.climate().current().is_some()).await;
    let snapshot = feed.climate();
    let controls_before = peer.controls.load(Ordering::SeqCst);
    let reads_before = peer.climate.load(Ordering::SeqCst);
    peer.hold_driver_read.store(true, Ordering::SeqCst);
    peer.fail_driver_read.store(true, Ordering::SeqCst);
    let mut first = feed.request_climate(&snapshot, Some(f50_core::tesla::ClimateCommand::SetTemperature {
        driver_celsius: 21.5, passenger_celsius: 24.0,
    }), grant.subscribe(), [true, false]).unwrap();
    tokio::time::timeout(Duration::from_secs(8), first.acknowledged.take().unwrap()).await.unwrap().unwrap();
    wait("failed readback is in flight", || peer.driver_read_held.load(Ordering::SeqCst)).await;
    let second = feed.request_climate(&snapshot, Some(f50_core::tesla::ClimateCommand::SetTemperature {
        driver_celsius: 23.5, passenger_celsius: 25.0,
    }), grant.subscribe(), [false, true]).unwrap();
    assert!(!second.sent.load(Ordering::Acquire));
    peer.release_driver_read.notify_one();
    assert_eq!(tokio::time::timeout(Duration::from_secs(8), first.reply).await.unwrap().unwrap(), ClimateReply::Confirmed { readback: false });
    assert_eq!(tokio::time::timeout(Duration::from_secs(8), second.reply).await.unwrap().unwrap(), ClimateReply::Confirmed { readback: true });
    assert_eq!(peer.climate.load(Ordering::SeqCst), reads_before + 3, "failed readback, one preflight query, then second readback");
    assert_eq!(peer.controls.load(Ordering::SeqCst), controls_before + 2);
    assert_eq!(*peer.temperatures.lock().unwrap(), (21.5, 25.0));

    let disconnects=peer.disconnects.load(Ordering::SeqCst);
    stop.send(true).unwrap();
    actor.await.unwrap();
    assert_eq!(
        manager.status().phase,
        "stopped",
        "complete service cleanup must not report uncertainty"
    );
    assert!(!peer.connected.load(Ordering::SeqCst));
    assert_eq!(peer.disconnects.load(Ordering::SeqCst), disconnects + 1);
    server.abort();
    assert!(server.await.unwrap_err().is_cancelled(),"unexpected synthetic peer failures must fail the integration test");
    println!(
        "PRODUCTION_TESLA_SESSION_PASSED monitor, Driver authorization, early ACK, queued temperature uses fresh state after failed readback, explicit rejection, lost ACK, reconnect without replay, shared GATT handoff, and recovery after link drops during cleanup"
    );
}

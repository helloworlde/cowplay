//! Shared vehicle readings, freshness and availability for iAP2 and Ultra transports.
use f50_core::vehicle::{Category, ClimateCommand, ClimateState, Telemetry, Update, Values};
use std::sync::{Arc, Mutex, atomic::AtomicBool};
use tokio::sync::{mpsc, oneshot, watch};
mod readings;
pub use readings::{DisplayReading,FIELDS,GROUPS};

#[derive(Clone, Default, Debug, PartialEq)]
pub struct ClimateSnapshot {
    pub context: u64,
    pub authorization_epoch: u64,
    pub authorized: bool,
    pub state: Option<ClimateState>,
    pub received_ms: Option<u64>,
}
impl ClimateSnapshot {
    pub fn current(&self) -> Option<&ClimateState> {
        self.state.as_ref().filter(|s| self.authorized && self.received_ms.is_some_and(|at| s.fresh(at, now_ms())))
    }
    pub fn displayed<'a>(&'a self, snapshot: &'a Snapshot) -> Option<&'a ClimateState> {
        match (snapshot.values.climate.as_ref(), self.current()) {
            (Some(a), Some(b)) => Some(if a.sampled_ms > b.sampled_ms || a.sampled_ms==b.sampled_ms && snapshot.telemetry.climate.is_some_and(|r|Some(r.received_ms)>self.received_ms) { a } else { b }),
            (a, b) => a.or(b),
        }
    }
}
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClimateReply {
    Read(bool),
    NotSent,
    Rejected,
    Unconfirmed,
    Confirmed { readback: bool },
}
pub struct ClimateDispatch {
    pub sent: Arc<AtomicBool>,
    pub acknowledged: oneshot::Sender<()>,
}
pub struct ClimateResponse {
    pub reply: oneshot::Receiver<ClimateReply>,
    pub sent: Arc<AtomicBool>,
    pub acknowledged: Option<oneshot::Receiver<()>>,
}
pub struct ClimateRequest {
    pub context: u64,
    authorization_epoch: u64,
    pub command: Option<ClimateCommand>,
    pub temperature_zones: [bool; 2],
    pub grant: watch::Receiver<Option<u64>>,
    pub reply: oneshot::Sender<ClimateReply>,
    pub dispatch: Option<ClimateDispatch>,
}
impl ClimateRequest {
    pub fn valid(&self, context: u64) -> bool {
        self.context == context && *self.grant.borrow() == Some(self.context) && !self.grant.has_changed().unwrap_or(true) && !self.reply.is_closed()
    }
    pub fn authorized_for(&self, climate: &ClimateSnapshot) -> bool {
        climate.authorized && self.authorization_epoch == climate.authorization_epoch && self.valid(climate.context)
    }
    pub fn not_started(self) {
        let reply = if self.command.is_some() { ClimateReply::NotSent } else { ClimateReply::Read(false) };
        let _ = self.reply.send(reply);
    }
}
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct Snapshot {
    pub enabled: bool,
    pub connected: bool,
    pub phase: &'static str,
    pub telemetry: Telemetry,
    pub values: Values,
    #[serde(skip)]
    pub display_context: u64,
    pub last_readings: std::collections::BTreeMap<String,DisplayReading>,
    #[serde(skip)]
    last_charging: Option<f50_core::vehicle::Reading<f50_core::vehicle::ChargingState>>,
    pub updated_ms: u64,
}
struct State {
    snapshot: Snapshot,
    current: [bool; 4],
    paused: [bool; 4],
}
pub struct Feed {
    state: Mutex<State>,
    changed: watch::Sender<Snapshot>,
    retry: watch::Sender<u64>,
    climate: watch::Sender<ClimateSnapshot>,
    climate_requests: mpsc::Sender<ClimateRequest>,
    climate_receiver: Mutex<Option<mpsc::Receiver<ClimateRequest>>>,
}
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}
impl Feed {
    pub fn new() -> Arc<Self> {
        let snapshot = Snapshot {
            enabled: false,
            connected: false,
            phase: "unconfigured",
            telemetry: Telemetry::default(),
            values: Values::default(),
            display_context: 0,
            last_readings: Default::default(),
            last_charging: None,
            updated_ms: now_ms(),
        };
        let (changed, _) = watch::channel(snapshot.clone());
        let (retry, _) = watch::channel(0);
        let (climate, _) = watch::channel(ClimateSnapshot::default());
        // One background read and up to two writes can be admitted before the actor polls.
        let (climate_requests, climate_receiver) = mpsc::channel(3);
        Arc::new(Self {
            state: Mutex::new(State {
                snapshot,
                current: [false; 4],
                paused: [false; 4],
            }),
            changed,
            retry,
            climate,
            climate_requests,
            climate_receiver: Mutex::new(Some(climate_receiver)),
        })
    }
    pub fn climate(&self) -> ClimateSnapshot { self.climate.borrow().clone() }
    pub fn subscribe_climate(&self) -> watch::Receiver<ClimateSnapshot> { self.climate.subscribe() }
    pub fn publish_climate(&self, authorized: bool, state: Option<ClimateState>, received_ms: Option<u64>) {
        self.climate.send_if_modified(|s| {
            if s.authorized == authorized && s.state == state && s.received_ms == received_ms { return false; }
            if s.authorized && !authorized { s.authorization_epoch = s.authorization_epoch.wrapping_add(1); }
            s.authorized = authorized; s.state = state; s.received_ms = received_ms; true
        });
        if let Some((value,at))=state.zip(received_ms) {
            self.modify(|s|s.snapshot.remember_climate(f50_core::vehicle::Reading {value,received_ms:at,sample_received_ms:at,sampled_ms:value.sampled_ms,sampled_time_trusted:value.sampled_ms.is_some()}));
        }
    }
    pub fn reset_climate(&self) {
        self.climate.send_modify(|s| *s = ClimateSnapshot { context: s.context.wrapping_add(1), ..Default::default() });
    }
    pub fn take_climate_requests(&self) -> Option<mpsc::Receiver<ClimateRequest>> { self.climate_receiver.lock().unwrap().take() }
    pub fn request_climate(&self, expected: &ClimateSnapshot, command: Option<ClimateCommand>, grant: watch::Receiver<Option<u64>>, temperature_zones: [bool; 2]) -> Option<ClimateResponse> {
        let snapshot = self.climate();
        if snapshot.context != expected.context || snapshot.authorization_epoch != expected.authorization_epoch
            || *grant.borrow() != Some(snapshot.context) || grant.has_changed().unwrap_or(true)
            || !snapshot.authorized || (command.is_some() && snapshot.current().is_none()) { return None; }
        let (reply, receiver) = oneshot::channel();
        let (acknowledged, ack) = oneshot::channel();
        let sent = Arc::new(AtomicBool::new(false));
        let dispatch = command.map(|_| ClimateDispatch { sent: sent.clone(), acknowledged });
        self.climate_requests.try_send(ClimateRequest { context: snapshot.context, authorization_epoch: snapshot.authorization_epoch, command, temperature_zones, grant, reply, dispatch }).ok()?;
        Some(ClimateResponse { reply: receiver, sent, acknowledged: command.map(|_| ack) })
    }
    pub fn snapshot(&self) -> Snapshot {
        self.tick();
        self.state.lock().unwrap().snapshot.clone()
    }
    pub fn subscribe(&self) -> watch::Receiver<Snapshot> {
        self.changed.subscribe()
    }
    pub fn retries(&self) -> watch::Receiver<u64> {
        self.retry.subscribe()
    }
    pub fn request_retry(&self) -> bool {
        self.retry.send_modify(|n| *n = n.wrapping_add(1));
        true
    }
    /// A configuration reload starts a new vehicle context. Never borrow another VIN's readings.
    pub fn reset(&self) {
        self.modify(|s| {
            s.snapshot.telemetry = Telemetry::default();
            s.snapshot.last_readings.clear();
            s.snapshot.display_context=s.snapshot.display_context.wrapping_add(1);
            s.snapshot.last_charging=None;
            s.paused = [false; 4];
            s.current = [false; 4];
        });
    }
    pub fn invalidate(&self) {
        self.modify(|s| {s.snapshot.telemetry=Telemetry::default();s.paused=[false;4];s.current=[false;4];});
    }
    pub fn status(&self, enabled: bool, connected: bool, phase: &'static str) {
        self.modify(|s| {
            if !connected || !enabled {
                s.current = [false; 4];
            }
            s.snapshot.enabled = enabled;
            s.snapshot.connected = connected;
            s.snapshot.phase = phase;
        });
    }
    pub fn apply(&self, update: Update) {
        self.modify(|s| {
            let index = update.category().index();
            s.current[index] = s.snapshot.connected;
            s.paused[index] = false;
            s.snapshot.telemetry.apply(update);
            let telemetry=s.snapshot.telemetry.clone();
            s.snapshot.remember(&telemetry);
            s.snapshot.phase = "reading";
        });
    }
    /// Failed categories must not retain values while another category is still healthy.
    pub fn read_failed(&self, category: Category, paused: bool) {
        self.modify(|s| {
            s.current[category.index()] = false;
            s.paused[category.index()] = paused;
            match category {
                Category::Charge => { s.snapshot.telemetry.soc_pct = None; s.snapshot.telemetry.range_km = None; s.snapshot.telemetry.charging = None; }
                Category::Tires => { s.snapshot.telemetry.tires_kpa = [None;4];s.snapshot.telemetry.tire_hard_warning=[None;4];s.snapshot.telemetry.tire_soft_warning=[None;4];s.snapshot.telemetry.recommended_tires_kpa=[None;2]; }
                Category::Drive => { s.snapshot.telemetry.speed_kph = None; s.snapshot.telemetry.power_kw = None; s.snapshot.telemetry.odometer_km = None; s.snapshot.telemetry.gear = None; }
                Category::Climate => { s.snapshot.telemetry.climate = None; }
            }
        });
    }
    pub fn tick(&self) {
        self.modify(|_| {});
    }
    fn modify(&self, change: impl FnOnce(&mut State)) {
        let mut state = self.state.lock().unwrap();
        let before = state.snapshot.clone();
        change(&mut state);
        let reading = matches!(state.snapshot.phase, "reading" | "charge_paused" | "tires_paused" | "drive_paused" | "climate_read_paused" | "reads_degraded" | "reads_paused");
        if reading {
            state.snapshot.phase = match state.paused.iter().filter(|p| **p).count() {
                0 => "reading", 4 => "reads_paused",
                1 => ["charge_paused", "tires_paused", "drive_paused", "climate_read_paused"][state.paused.iter().position(|p| *p).unwrap()],
                _ => "reads_degraded",
            };
        }
        let mut values = if state.snapshot.connected && reading {
            state.snapshot.telemetry.fresh(now_ms())
        } else {
            Values::default()
        };
        if !state.current[Category::Charge.index()] {
            values.soc_pct = None;
            values.range_km = None;
            values.charging = None;
        }
        if !state.current[Category::Tires.index()] {
            values.tires_kpa = [None; 4];
        }
        if !state.current[Category::Drive.index()] {
            values.speed_kph = None; values.power_kw = None; values.odometer_km = None; values.gear = None;
        }
        if !state.current[Category::Climate.index()] { values.climate = None; }
        state.snapshot.values = values;
        if state.snapshot.enabled != before.enabled
            || state.snapshot.connected != before.connected
            || state.snapshot.phase != before.phase
            || state.snapshot.values != before.values
            || state.snapshot.telemetry != before.telemetry
            || state.snapshot.last_readings != before.last_readings
            || state.snapshot.display_context != before.display_context
        {
            state.snapshot.updated_ms = now_ms();
            self.changed.send_replace(state.snapshot.clone());
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use f50_core::vehicle::Reading;
    fn reading<T>(value: T) -> Reading<T> {
        let now = now_ms();
        Reading {
            value,
            received_ms: now,
            sample_received_ms: now,
            sampled_ms: Some(now),
            sampled_time_trusted: true,
        }
    }
    #[test]
    fn reconnect_requires_new_read_for_each_category_and_reload_cannot_borrow_another_vehicle() {
        let feed = Feed::new();
        feed.status(true, true, "reading");
        feed.apply(Update::Charge {
            soc_pct: Some(reading(68.0)),
            range_km: Some(reading(320.0)),
            charging: None,
        });
        feed.apply(Update::Tires(f50_core::vehicle::TireReadings{pressures:[Some(reading(250.0));4],..Default::default()}));
        let drive = || Update::Drive {speed_kph:Some(reading(0.0)),power_kw:Some(reading(-10.0)),odometer_km:Some(reading(12345.0)),gear:Some(reading(f50_core::vehicle::Gear::P))};
        // A typed gear reading shares the same timestamp policy as numeric readings.
        feed.apply(drive());
        let now=now_ms();
        let climate = f50_core::vehicle::ClimateState {inside_temp_celsius:Some(24.0),sampled_ms:Some(now),..Default::default()};
        feed.apply(Update::Climate(f50_core::vehicle::Reading { value:climate,received_ms:now,sample_received_ms:now,sampled_ms:Some(now),sampled_time_trusted:true }));
        assert!(feed.snapshot().values.climate.is_some());assert!(!feed.climate().authorized);
        assert_eq!(feed.snapshot().values.soc_pct, Some(68.0));
        feed.status(true, false, "disconnected");
        feed.status(true, true, "authorizing");
        feed.status(true, true, "reading");
        assert_eq!(feed.snapshot().values, Values::default());
        feed.apply(Update::Charge {
            soc_pct: Some(reading(69.0)),
            range_km: Some(reading(321.0)),
            charging: None,
        });
        assert_eq!(feed.snapshot().values.soc_pct, Some(69.0));
        assert_eq!(feed.snapshot().values.tires_kpa, [None; 4]);
        assert_eq!(feed.snapshot().values.power_kw,None);assert_eq!(feed.snapshot().values.gear,None);assert_eq!(feed.snapshot().values.climate,None);
        feed.apply(drive());assert_eq!(feed.snapshot().values.power_kw,Some(-10.0));
        feed.read_failed(Category::Drive,true);
        assert_eq!(feed.snapshot().values.odometer_km,None);assert_eq!(feed.snapshot().values.soc_pct,Some(69.0));
        feed.apply(Update::Tires(f50_core::vehicle::TireReadings{pressures:[Some(reading(251.0));4],..Default::default()}));
        assert_eq!(feed.snapshot().values.tires_kpa, [Some(251.0); 4]);
        feed.reset();
        assert_eq!(feed.snapshot().telemetry, Telemetry::default());
        assert_eq!(feed.snapshot().values, Values::default());
    }
}

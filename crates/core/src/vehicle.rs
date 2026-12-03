//! Vehicle readings shared by protocol adapters and presentation transports.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum ClimateCommand {
    Power { on: bool },
    SetTemperature { driver_celsius: Option<f32>, passenger_celsius: Option<f32> },
    MaxDefrost { on: bool },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum DefrostMode { Off, Normal, Max }

#[derive(Debug, Clone, Copy, Default, PartialEq, serde::Serialize)]
pub struct ClimateState {
    pub hvac_on: Option<bool>,
    pub inside_temp_celsius: Option<f32>,
    pub outside_temp_celsius: Option<f32>,
    pub driver_temp_celsius: Option<f32>,
    pub passenger_temp_celsius: Option<f32>,
    pub min_temp_celsius: Option<f32>,
    pub max_temp_celsius: Option<f32>,
    pub fan_level: Option<u8>,
    pub auto_on: Option<bool>,
    pub front_defroster_on: Option<bool>,
    pub rear_defroster_on: Option<bool>,
    pub defrost_mode: Option<DefrostMode>,
    pub sampled_ms: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum ChargePhase { Disconnected, NoPower, Starting, Charging, Complete, Stopped, Calibrating }
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum ChargingConnector { J1772, Type2, Chademo, GbtAc, GbtDc }
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize)]
pub struct ChargingState {
    pub phase: Option<ChargePhase>,
    pub connector: Option<ChargingConnector>,
}
impl ChargingState {
    pub fn is_charging(&self) -> Option<bool> { self.phase.map(|s| s == ChargePhase::Charging) }
}
impl ClimateState {
    pub fn fresh(&self, received_ms: u64, now: u64) -> bool {
        now.saturating_sub(received_ms) <= 30_000 && self.sampled_ms.is_some_and(|t| t <= now.saturating_add(5000) && now.saturating_sub(t) <= 30_000)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Category {
    Charge,
    Tires,
    Drive,
    Climate,
}
impl Category {
    pub const ALL: [Self; 4] = [Self::Charge, Self::Tires, Self::Drive, Self::Climate];
    pub const fn index(self) -> usize {
        match self { Self::Charge => 0, Self::Tires => 1, Self::Drive => 2, Self::Climate => 3 }
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub enum Gear { P, R, N, D }
#[derive(Debug, Clone, Copy, PartialEq, serde::Serialize)]
pub struct Reading<T = f64> {
    pub value: T,
    pub received_ms: u64,
    pub sample_received_ms: u64,
    pub sampled_ms: Option<u64>,
    pub sampled_time_trusted: bool,
}
impl<T> Reading<T> {
    pub fn age_ms(&self, now: u64) -> u64 {
        now.saturating_sub(self.received_ms)
            .max(if self.sampled_time_trusted {
                self.sampled_ms.map_or(0, |t| now.saturating_sub(t))
            } else {
                now.saturating_sub(self.sample_received_ms)
            })
    }
    pub fn fresh(&self, now: u64, ttl: u64) -> bool {
        self.sampled_time_trusted
            && self.sampled_ms.is_some()
            && self.age_ms(now) <= ttl
            && self
                .sampled_ms
                .is_none_or(|t| t <= now.saturating_add(5000))
    }
}
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct Telemetry {
    pub soc_pct: Option<Reading>,
    pub range_km: Option<Reading>,
    pub charging: Option<Reading<ChargingState>>,
    pub tires_kpa: [Option<Reading>; 4],
    pub tire_hard_warning: [Option<Reading<bool>>; 4],
    pub tire_soft_warning: [Option<Reading<bool>>; 4],
    pub recommended_tires_kpa: [Option<Reading>; 2],
    pub speed_kph: Option<Reading>,
    pub power_kw: Option<Reading>,
    pub odometer_km: Option<Reading>,
    pub gear: Option<Reading<Gear>>,
    pub climate: Option<Reading<ClimateState>>,
}
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct Values {
    pub soc_pct: Option<f64>,
    pub range_km: Option<f64>,
    pub charging: Option<ChargingState>,
    pub tires_kpa: [Option<f64>; 4],
    pub speed_kph: Option<f64>,
    pub power_kw: Option<f64>,
    pub odometer_km: Option<f64>,
    pub gear: Option<Gear>,
    pub climate: Option<ClimateState>,
}
impl Telemetry {
    pub fn fresh(&self, now: u64) -> Values {
        let value = |r: Option<Reading>, ttl| r.filter(|r| r.fresh(now, ttl)).map(|r| r.value);
        Values {
            soc_pct: value(self.soc_pct, 30_000),
            range_km: value(self.range_km, 30_000),
            charging: self.charging.filter(|r| r.fresh(now, 30_000)).map(|r| r.value),
            tires_kpa: self.tires_kpa.map(|r| value(r, 120_000)),
            speed_kph: value(self.speed_kph, 10_000),
            power_kw: value(self.power_kw, 10_000),
            odometer_km: value(self.odometer_km, 30_000),
            gear: self.gear.filter(|r| r.fresh(now, 10_000)).map(|r| r.value),
            climate: self.climate.filter(|r| r.fresh(now, 30_000)).map(|r| r.value),
        }
    }
    pub fn apply(&mut self, update: Update) {
        match update {
            Update::Charge { soc_pct, range_km, charging } => {
                self.soc_pct = soc_pct;
                self.range_km = range_km;
                self.charging = charging;
            }
            Update::Drive { speed_kph, power_kw, odometer_km, gear } => {
                self.speed_kph = speed_kph;
                self.power_kw = power_kw;
                self.odometer_km = odometer_km;
                self.gear = gear;
            }
            Update::Climate(climate) => self.climate = Some(climate),
            Update::Tires(mut tires) => {
                for (new, old) in tires.pressures.iter_mut().zip(self.tires_kpa) {
                    if let (Some(new), Some(old)) = (new, old) {
                        if new.value == old.value && new.sampled_ms == old.sampled_ms {
                            new.sample_received_ms = old.sample_received_ms;
                        }
                    }
                }
                self.tires_kpa = tires.pressures;
                self.tire_hard_warning = tires.hard_warning;
                self.tire_soft_warning = tires.soft_warning;
                self.recommended_tires_kpa = tires.recommended_kpa;
            }
        }
    }
}
#[derive(Debug, Clone, Default, PartialEq)]
pub struct TireReadings {
    pub pressures: [Option<Reading>; 4],
    pub hard_warning: [Option<Reading<bool>>; 4],
    pub soft_warning: [Option<Reading<bool>>; 4],
    pub recommended_kpa: [Option<Reading>; 2],
}
#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    Charge {
        soc_pct: Option<Reading>,
        range_km: Option<Reading>,
        charging: Option<Reading<ChargingState>>,
    },
    Tires(TireReadings),
    Drive {
        speed_kph: Option<Reading>,
        power_kw: Option<Reading>,
        odometer_km: Option<Reading>,
        gear: Option<Reading<Gear>>,
    },
    Climate(Reading<ClimateState>),
}
impl Update {
    pub fn category(&self) -> Category {
        match self { Self::Charge { .. } => Category::Charge, Self::Tires(_) => Category::Tires, Self::Drive { .. } => Category::Drive, Self::Climate(_) => Category::Climate }
    }
}

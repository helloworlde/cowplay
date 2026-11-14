//! Tesla vehicle-command telemetry and limited HVAC. Sources pinned in research/tesla-ble-lock.json.
//! P-256/ring perform cryptography; vehicle commands are restricted to HVAC power and temperature.
mod climate;
mod proto;
mod session;
pub use climate::{ClimateCommand, ClimateState};
use proto::Message;
pub use session::{Client, EnrollmentPermission, Identity};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Error {
    Malformed,
    Authentication,
    NotAuthorized,
    VehicleFault(u32),
    Expired,
    State,
    Exhausted,
    Resync,
    Rejected,
}
impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Tesla protocol: {self:?}")
    }
}
impl std::error::Error for Error {}
pub type Result<T> = std::result::Result<T, Error>;
pub use crate::vehicle::{Category, Gear, Reading, Telemetry, Update, Values};

impl Category {
    pub fn payload(self) -> Vec<u8> {
        proto::nested(
            2,
            &proto::nested(
                1,
                &proto::nested(
                    match self {
                        Self::Charge => 2,
                        Self::Tires => 14,
                        Self::Drive => 4,
                        Self::Climate => 3,
                    },
                    &[],
                ),
            ),
        )
    }
}
fn timestamp(m: Option<Message<'_>>) -> Result<Option<u64>> {
    let Some(m) = m else { return Ok(None) };
    let seconds = m.int(1)?.unwrap_or(0);
    let nanos = m.int(2)?.unwrap_or(0);
    if seconds > i64::MAX as u64 || nanos >= 1_000_000_000 {
        return Err(Error::Malformed);
    }
    Ok(Some(
        seconds
            .checked_mul(1000)
            .and_then(|s| s.checked_add(nanos / 1_000_000))
            .ok_or(Error::Malformed)?,
    ))
}
pub fn decode_state(category: Category, payload: &[u8], received_ms: u64) -> Result<Update> {
    let response = Message::parse(payload)?;
    if response
        .nested(1)?
        .and_then(|s| s.int(1).transpose())
        .transpose()?
        .unwrap_or(0)
        != 0
    {
        return Err(Error::Rejected);
    }
    let vehicle = response.nested(2)?.ok_or(Error::Malformed)?;
    let reading = |value: Option<f64>, sampled_ms, sampled_time_trusted| {
        value.map(|value| Reading {
            value,
            received_ms,
            sample_received_ms: received_ms,
            sampled_ms,
            sampled_time_trusted,
        })
    };
    match category {
        Category::Drive => {
            let state = vehicle.nested(5)?.ok_or(Error::Malformed)?;
            let at = timestamp(state.nested(4)?)?;
            // Prefer the fractional mph field. An explicitly invalid float is not
            // replaced by an older integer field from the same reply.
            let mph = match state.fixed(106)? {
                Some(bits) => Some(f64::from(f32::from_bits(bits))),
                None => state.int(102)?.filter(|v| *v <= u32::MAX as u64).map(|v| v as f64),
            }.filter(|v| v.is_finite() && (0.0..=400.0).contains(v));
            // protobuf int32 uses sign-extended varints, not zigzag encoding.
            let int32 = |field| -> Result<Option<i32>> {
                state.int(field)?.map(|v| {
                    let n = v as i32;
                    if v <= u32::MAX as u64 || v == n as i64 as u64 { Ok(n) } else { Err(Error::Malformed) }
                }).transpose()
            };
            let power = int32(103)?.filter(|v| (-1000..=1000).contains(v));
            let odometer = int32(105)?.filter(|v| *v >= 0);
            let gear = if let Some(shift) = state.nested(1)? {
                let mut gear = None;
                let mut count = 0;
                for (field, value) in [(1, None), (2, Some(Gear::P)), (3, Some(Gear::R)), (4, Some(Gear::N)), (5, Some(Gear::D)), (6, None)] {
                    if shift.nested(field)?.is_some() { count += 1; gear = value; }
                }
                if count > 1 { return Err(Error::Malformed); }
                gear
            } else { None };
            Ok(Update::Drive {
                speed_kph: reading(mph.map(|v| v * 1.609344), at, at.is_some()),
                power_kw: reading(power.map(f64::from), at, at.is_some()),
                odometer_km: reading(odometer.map(|v| f64::from(v) / 100.0 * 1.609344), at, at.is_some()),
                gear: gear.map(|value| Reading { value, received_ms, sample_received_ms: received_ms, sampled_ms: at, sampled_time_trusted: at.is_some() }),
            })
        }
        Category::Climate => {
            let state = climate::decode_fields(vehicle.nested(4)?.ok_or(Error::Malformed)?)?;
            Ok(Update::Climate(Reading { value: state, received_ms, sample_received_ms: received_ms, sampled_ms: state.sampled_ms, sampled_time_trusted: state.sampled_ms.is_some() }))
        }
        Category::Charge => {
            let state = vehicle.nested(3)?.ok_or(Error::Malformed)?;
            let at = timestamp(state.nested(44)?)?;
            let soc = state.int(114)?.filter(|v| *v <= 100).map(|v| v as f64);
            // Tesla BLE battery_range is rated miles; preserve this semantic, not estimated range.
            let range = state
                .fixed(111)?
                .map(f32::from_bits)
                .filter(|v| v.is_finite() && *v >= 0.0 && *v <= 2000.0)
                .map(|v| f64::from(v) * 1.609344);
            Ok(Update::Charge {
                soc_pct: reading(soc, at, at.is_some()),
                range_km: reading(range, at, at.is_some()),
            })
        }
        Category::Tires => {
            let state = vehicle.nested(19)?.ok_or(Error::Malformed)?;
            let mut tires = [None; 4];
            for (n, tire) in tires.iter_mut().enumerate() {
                let value = state
                    .fixed(n as u32 + 2)?
                    .map(f32::from_bits)
                    .filter(|v| v.is_finite() && *v > 0.0 && *v <= 10.0)
                    .map(|v| f64::from(v) * 100.0);
                // Keep each sensor's original last-seen time, never relabel an old sample as new.
                // Tesla documents timezone errors in TPMS last-seen timestamps. Preserve raw
                // values and label their clock untrusted, without inventing a timezone fix.
                let sampled = timestamp(state.nested(n as u32 + 6)?)?;
                let clock_consistent =
                    sampled.is_some_and(|t| t <= received_ms && received_ms - t <= 120_000);
                *tire = reading(value, sampled, clock_consistent);
            }
            Ok(Update::Tires(tires))
        }
    }
}

#[cfg(test)]
mod tests;

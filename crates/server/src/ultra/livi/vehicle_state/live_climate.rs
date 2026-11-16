use super::*;
use f50_core::vehicle::{ClimateCommand, ClimateState};

impl VehicleState {
    pub(super) fn with_live_climate(mut self) -> Self {
        // Native Climate builds its view from the complete service graph. Keep
        // the pinned upstream shape, including unavailable capabilities; only
        // the controls backed by Tesla commands are writable.
        let mut accessories=vec![climate(),seats()];
        for c in accessories.iter_mut().flat_map(|a|&mut a.services).flat_map(|s|&mut s.characteristics) {
            if [HVAC_ON,MAX_DEFROST,520,534].contains(&c.iid) {
                c.initial=Some(match c.iid {HVAC_ON|MAX_DEFROST=>Value::Bool(false),_=>Value::Real(21.0)});
            } else if [519,533].contains(&c.iid) {
                c.owner=Owner::Car;c.mutable=false;c.initial=Some(Value::Bool(true));
            } else if [521,524,525,AUTO_CLIMATE,541,545].contains(&c.iid) {
                c.owner=Owner::Car;c.initial=None;c.invalidable=true;
            } else if c.owner!=Owner::Car || c.iid==535 {
                c.owner=Owner::Car;c.initial=None;c.invalidable=true;c.disabled=true;
            }
        }
        self.values.extend(initial_values(&accessories));
        let before=self.accessories.iter().position(|a|a.iid==VEHICLE_RESOURCES).unwrap_or(self.accessories.len());
        self.accessories.splice(before..before,accessories);
        self
    }
    pub fn set_live_climate(&mut self, state: Option<&ClimateState>, new_vehicle: bool) -> Vec<(Lane, Vec<u8>)> {
        let fields = [
            (521, state.and_then(|s| s.inside_temp_celsius).filter(|v| v.is_finite()).map(|v| Value::Real(f64::from(v)))),
            (MAX_DEFROST,state.and_then(|s|s.defrost_mode).map(|m|Value::Bool(m==f50_core::vehicle::DefrostMode::Max))),
            (AUTO_CLIMATE,state.and_then(|s|s.auto_on).map(Value::Bool)),
            (524,state.and_then(|s|s.fan_level).map(|n|Value::Bool(n>0))),
            (525,state.and_then(|s|s.fan_level).map(|n|Value::Int(i64::from(n)))),
            (541,state.and_then(|s|s.front_defroster_on).map(|on|Value::Int(i64::from(on)))),
            (545,state.and_then(|s|s.rear_defroster_on).map(|on|Value::Int(i64::from(on)))),
            (HVAC_ON, state.and_then(|s| s.hvac_on).map(Value::Bool)),
            (519, Some(Value::Bool(true))),
            (533, Some(Value::Bool(true))),
            (
                520,
                state
                    .and_then(|s| s.driver_temp_celsius)
                    .filter(|v| v.is_finite())
                    .map(|v| Value::Real(f64::from(v))),
            ),
            (
                534,
                state
                    .and_then(|s| s.passenger_temp_celsius)
                    .filter(|v| v.is_finite())
                    .map(|v| Value::Real(f64::from(v))),
            ),
        ];
        let range = state
            .and_then(|s| s.min_temp_celsius.zip(s.max_temp_celsius))
            .filter(|(a, b)| a.is_finite() && b.is_finite() && *a >= 0.0 && *b <= 50.0 && a < b);
        let mut changed = Vec::new();
        for (iid, value) in fields {
            // Retain the control's selection when telemetry expires. Actual climate
            // remains unknown in the Feed; live_climate_write still requires it.
            let value = if [HVAC_ON,MAX_DEFROST,519,533,520,534].contains(&iid) {
                value.or_else(|| if new_vehicle {Some(match iid {HVAC_ON|MAX_DEFROST=>Value::Bool(false),519|533=>Value::Bool(true),_=>Value::Real(21.0)})} else {self.values.get(&iid).cloned()})
            } else { value };
            for c in self
                .accessories
                .iter_mut()
                .flat_map(|a| &mut a.services)
                .flat_map(|s| &mut s.characteristics)
                .filter(|c| c.iid == iid)
            {
                c.initial = value.clone();
                if [520, 534].contains(&iid) {
                    if let Some((a, b)) = range {
                        c.range = Some((f64::from(a), f64::from(b), 0.5));
                    } else if new_vehicle { c.range=Some((TEMPERATURE_LO,TEMPERATURE_HI,0.5)); }
                    // The phone constructs a numeric control from this metadata even
                    // offline. Keep its template/last valid range when readings expire;
                    // it is not a measured temperature or permission to send a command.
                }
            }
            if let Some(value) = value {
                self.car_sets(iid, value, &mut changed);
            } else if self.values.remove(&iid).is_some() && self.followed.contains(&iid) {
                changed.push((Value::Int(iid), Value::Null));
            }
        }
        update_notify(changed).into_iter().collect()
    }
    pub fn live_climate_write(
        message: &[u8],
        current: Option<&ClimateState>,
    ) -> Option<(Option<i64>, Result<ClimateCommand, ()>, bool, [bool; 2])> {
        let request = live_request(message)?;
        if request.get("command").and_then(Value::as_str) != Some("writeRequest") {
            return None;
        }
        let written = request.get("values")?.as_dict()?;
        if !written
            .iter()
            .any(|(k, _)| k.as_int().is_some_and(|i| [HVAC_ON, MAX_DEFROST, 520, 534].contains(&i)))
        {
            return None;
        }
        let transaction = request.get("transactionID").and_then(Value::as_int);
        let command = (|| {
            if transaction.is_none()
                || message.len() > 2048
                || written.is_empty()
                || written.len() > 2
            {
                return Err(());
            }
            let current = current.ok_or(())?;
            if written.len() == 1 && written[0].0.as_int() == Some(HVAC_ON) {
                let Value::Bool(on) = written[0].1 else {
                    return Err(());
                };
                return Ok(ClimateCommand::Power { on });
            }
            if written.len() == 1 && written[0].0.as_int() == Some(MAX_DEFROST) {
                let Value::Bool(on) = written[0].1 else { return Err(()) };
                current.defrost_mode.ok_or(())?;
                return Ok(ClimateCommand::MaxDefrost { on });
            }
            let (min, max) = current
                .min_temp_celsius
                .zip(current.max_temp_celsius)
                .filter(|(a, b)| {
                    a.is_finite() && b.is_finite() && *a >= 0.0 && *b <= 50.0 && a <= b
                })
                .ok_or(())?;
            let (mut driver, mut passenger) =
                (current.driver_temp_celsius, current.passenger_temp_celsius);
            let mut seen = BTreeSet::new();
            for (key, value) in written {
                let iid = key.as_int().filter(|i| [520, 534].contains(i)).ok_or(())?;
                if !seen.insert(iid) {
                    return Err(());
                }
                let value = match value {
                    Value::Int(v) => *v as f64,
                    Value::Real(v) => *v,
                    _ => return Err(()),
                };
                if !value.is_finite() || value < f64::from(min) || value > f64::from(max) {
                    return Err(());
                }
                let value = value as f32;
                if iid == 520 {
                    driver = Some(value);
                } else {
                    passenger = Some(value);
                }
            }
            let (driver_celsius, passenger_celsius) = driver
                .zip(passenger)
                .filter(|(a, b)| {
                    [*a, *b]
                        .iter()
                        .all(|v| v.is_finite() && *v >= min && *v <= max)
                })
                .ok_or(())?;
            Ok(ClimateCommand::SetTemperature {
                driver_celsius,
                passenger_celsius,
            })
        })();
        // Scope follows the requested characteristic even when its current
        // measurement is absent and command construction fails.
        let zones = [520, 534].map(|zone| written.iter().any(|(id, _)| id.as_int() == Some(zone)));
        Some((transaction, command, written.iter().any(|(id,_)| id.as_int()==Some(MAX_DEFROST)), zones))
    }
    pub fn live_climate_response(message: &[u8], success: bool) -> Vec<u8> {
        let request = live_request(message).unwrap();
        let results = request
            .get("values")
            .and_then(Value::as_dict)
            .unwrap_or(&[])
            .iter()
            .filter_map(|(k, _)| {
                Some((
                    Value::Int(k.as_int()?),
                    Value::Int(if success { WRITTEN } else { NO_VALUE }),
                ))
            })
            .collect();
        wrap(&dict([
            ("command", Value::str("writeResponse")),
            (
                "transactionID",
                request.get("transactionID").cloned().unwrap_or(Value::Null),
            ),
            ("errors", Value::Dict(results)),
        ]))
    }
}
fn live_request(message: &[u8]) -> Option<Value> {
    let outer = opack::decode(message)?;
    if outer.get("pluginID").and_then(Value::as_int) != Some(PLUGIN_ID) {
        return None;
    }
    opack::decode(outer.get("pluginData")?.as_data()?)
}

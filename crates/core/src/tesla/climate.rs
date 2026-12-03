use super::{
    proto::{self, Message},
    timestamp, oneof_tag, Error, Result,
};

pub use crate::vehicle::{ClimateCommand, ClimateState};

impl ClimateCommand {
    pub(super) fn payload(self) -> Result<Vec<u8>> {
        let (field, value) = match self {
            Self::Power { on } => {
                let mut value = Vec::new();
                if on {
                    proto::int(1, 1, &mut value);
                }
                (10, value)
            }
            Self::MaxDefrost { on } => {
                let mut value=Vec::new();
                if on { proto::int(1,1,&mut value); }
                // Official HvacSetPreconditioningMaxAction, without manual override.
                (12,value)
            }
            Self::SetTemperature {
                driver_celsius,
                passenger_celsius,
            } => {
                if driver_celsius.is_none() && passenger_celsius.is_none() {
                    return Err(Error::InvalidTemperature);
                }
                let mut value = proto::nested(5, &proto::nested(3, &[]));
                // Tesla's set_temps proxy leaves unspecified zones at the
                // protobuf default, so their float fields are absent on the wire.
                for (field, target) in [(6, driver_celsius), (7, passenger_celsius)] {
                    if let Some(t) = target {
                        if !(t > 0.0 && t <= 50.0) {
                            return Err(Error::InvalidTemperature);
                        }
                        proto::fixed(field, t.to_bits(), &mut value);
                    }
                }
                (14, value)
            }
        };
        Ok(proto::nested(2, &proto::nested(field, &value)))
    }
}

pub(super) fn query() -> Vec<u8> {
    proto::nested(2, &proto::nested(1, &proto::nested(3, &[])))
}

fn response(payload: &[u8]) -> Result<Message<'_>> {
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
    Ok(response)
}

pub(super) fn decode(payload: &[u8]) -> Result<ClimateState> {
    let state = response(payload)?
        .nested(2)?
        .ok_or(Error::Malformed)?
        .nested(4)?
        .ok_or(Error::Malformed)?;
    decode_fields(state)
}

pub(super) fn decode_fields(state: Message<'_>) -> Result<ClimateState> {
    let temperature = |field| -> Result<Option<f32>> {
        Ok(state
            .fixed(field)?
            .map(f32::from_bits)
            .filter(|t| t.is_finite()))
    };
    Ok(ClimateState {
        hvac_on: state.int(110)?.map(|on| on != 0),
        inside_temp_celsius: temperature(101)?,
        outside_temp_celsius: temperature(102)?,
        driver_temp_celsius: temperature(103)?,
        passenger_temp_celsius: temperature(104)?,
        min_temp_celsius: temperature(111)?,
        max_temp_celsius: temperature(112)?,
        fan_level: state.int(109)?.filter(|v| *v <= 7).map(|v|v as u8),
        auto_on: state.int(136)?.map(|v|v!=0),
        front_defroster_on: state.int(107)?.map(|v|v!=0),
        rear_defroster_on: state.int(108)?.map(|v|v!=0),
        defrost_mode: match oneof_tag(state.nested(35)?,3)? {Some(1)=>Some(crate::vehicle::DefrostMode::Off),Some(2)=>Some(crate::vehicle::DefrostMode::Normal),Some(3)=>Some(crate::vehicle::DefrostMode::Max),_=>None},
        sampled_ms: timestamp(state.nested(33)?)?,
    })
}

pub(super) fn ack(payload: &[u8]) -> Result<()> {
    response(payload)?;
    Ok(())
}

use super::*;
use f50_core::vehicle::{ClimateState, Reading, DefrostMode};
use serde_json::Value;

pub const FIELDS: &[(&str, &str, &str, u64)] = &[
    ("soc_pct","电量","%",30000),("range_km","额定续航","km",30000),
    ("tires_kpa_0","左前胎压","kPa",120000),("tires_kpa_1","右前胎压","kPa",120000),
    ("tires_kpa_2","左后胎压","kPa",120000),("tires_kpa_3","右后胎压","kPa",120000),
    ("odometer_km","总里程","km",30000),("speed_kph","车速","km/h",10000),
    ("power_kw","驱动功率","kW",10000),("gear","挡位","",10000),
    ("inside_temp_celsius","共用舱温","°C",30000),("outside_temp_celsius","车外温度","°C",30000),
    ("driver_temp_celsius","驾驶位目标温度","°C",30000),("passenger_temp_celsius","副驾目标温度","°C",30000),
    ("hvac_on","空调开关","",30000),("min_temp_celsius","最低设温","°C",30000),("max_temp_celsius","最高设温","°C",30000),
    ("fan_level","风量原始档位","",30000),("auto_on","自动温控","",30000),
    ("front_defroster_on","前窗除霜","",30000),("rear_defroster_on","后窗除霜","",30000),("defrost_mode","除霜模式","",30000),
    ("charging_phase","充电阶段","",30000),("charging_connector","充电接口","",30000),
    ("tire_hard_warning_0","左前硬警告","",120000),("tire_hard_warning_1","右前硬警告","",120000),
    ("tire_hard_warning_2","左后硬警告","",120000),("tire_hard_warning_3","右后硬警告","",120000),
    ("tire_soft_warning_0","左前软警告","",120000),("tire_soft_warning_1","右前软警告","",120000),
    ("tire_soft_warning_2","左后软警告","",120000),("tire_soft_warning_3","右后软警告","",120000),
    ("recommended_tires_kpa_0","前轮推荐冷胎压","kPa",120000),("recommended_tires_kpa_1","后轮推荐冷胎压","kPa",120000),
];
pub const GROUPS: &[(&str,usize,usize)] = &[
    ("电量与额定续航",0,2),("四轮胎压",2,6),("行驶读数",6,10),("车辆温度",10,14),
    ("空调与除霜",14,22),("充电读数",22,24),("胎压原始硬警告",24,28),("胎压原始软警告",28,32),("推荐冷胎压",32,34),
];

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct DisplayReading {
    pub label: &'static str,
    pub unit: &'static str,
    pub ttl_ms: u64,
    #[serde(flatten)]
    pub reading: Reading<Value>,
}
impl DisplayReading {
    pub fn text(&self, connected: bool, now: u64) -> String {
        let value = match &self.reading.value {
            Value::Bool(v) => if *v {"是"} else {"否"}.to_owned(),
            Value::String(v) => v.clone(),
            Value::Number(v) => if self.unit=="°C" || self.unit=="km" || self.unit=="km/h" || self.unit=="kW" {format!("{:.1}",v.as_f64().unwrap())} else {format!("{:.0}",v.as_f64().unwrap())},
            _ => "—".into(),
        };
        let time = self.reading.sampled_ms.filter(|_| self.reading.sampled_time_trusted);
        let age = now.saturating_sub(time.unwrap_or(self.reading.sample_received_ms))/1000;
        let state = if !connected {"车辆未连接；历史读数"} else if !self.reading.fresh(now,self.ttl_ms) {"已过期或采样时钟未确认"} else {""};
        format!("{value} {} · {} {age} 秒前{}{}",self.unit,if time.is_some(){"最后更新"}else{"采样时间未确认；首次接收"},if state.is_empty(){""}else{" · "},state)
    }
}

fn may_replace<A,B>(old:&Reading<A>,new:&Reading<B>)->bool {
    let comparable=old.sampled_ms.zip(new.sampled_ms).filter(|(a,b)|old.sampled_time_trusted && new.sampled_time_trusted && *a<=old.received_ms.saturating_add(5000) && *b<=new.received_ms.saturating_add(5000));
    match comparable {Some((a,b))=>b>a || b==a && new.received_ms>=old.received_ms,None=>new.received_ms>=old.received_ms}
}

impl Snapshot {
    pub fn carplay_values(&self) -> Values {
        let number = |key| self.last_readings.get(key).and_then(|r|r.reading.value.as_f64());
        let boolean = |key| self.last_readings.get(key).and_then(|r|r.reading.value.as_bool());
        let text = |key| self.last_readings.get(key).and_then(|r|r.reading.value.as_str());
        let temperature = |key| number(key).map(|v|v as f32);
        let climate=ClimateState {
            hvac_on:boolean("hvac_on"),inside_temp_celsius:temperature("inside_temp_celsius"),outside_temp_celsius:temperature("outside_temp_celsius"),
            driver_temp_celsius:temperature("driver_temp_celsius"),passenger_temp_celsius:temperature("passenger_temp_celsius"),
            min_temp_celsius:temperature("min_temp_celsius"),max_temp_celsius:temperature("max_temp_celsius"),fan_level:number("fan_level").map(|v|v as u8),
            auto_on:boolean("auto_on"),front_defroster_on:boolean("front_defroster_on"),rear_defroster_on:boolean("rear_defroster_on"),
            defrost_mode:match text("defrost_mode") {Some("Off")=>Some(DefrostMode::Off),Some("Normal")=>Some(DefrostMode::Normal),Some("Max")=>Some(DefrostMode::Max),_=>None},sampled_ms:None,
        };
        Values {
            soc_pct:number("soc_pct"),range_km:number("range_km"),tires_kpa:std::array::from_fn(|n|number(FIELDS[n+2].0)),
            speed_kph:number("speed_kph"),power_kw:number("power_kw"),odometer_km:number("odometer_km"),
            gear:match text("gear") {Some("P")=>Some(f50_core::vehicle::Gear::P),Some("R")=>Some(f50_core::vehicle::Gear::R),Some("N")=>Some(f50_core::vehicle::Gear::N),Some("D")=>Some(f50_core::vehicle::Gear::D),_=>None},
            climate:(climate!=ClimateState::default()).then_some(climate),
            charging:self.last_charging.map(|r|r.value),
        }
    }
    pub(super) fn remember(&mut self, telemetry: &Telemetry) {
        for (key,reading) in [("soc_pct",telemetry.soc_pct),("range_km",telemetry.range_km),("odometer_km",telemetry.odometer_km),("speed_kph",telemetry.speed_kph),("power_kw",telemetry.power_kw)] {self.remember_field(key,reading);}
        self.remember_field("gear",telemetry.gear);
        for n in 0..4 {
            self.remember_field(FIELDS[n+2].0,telemetry.tires_kpa[n]);
            self.remember_field(FIELDS[n+24].0,telemetry.tire_hard_warning[n]);
            self.remember_field(FIELDS[n+28].0,telemetry.tire_soft_warning[n]);
        }
        for n in 0..2 {self.remember_field(FIELDS[n+32].0,telemetry.recommended_tires_kpa[n]);}
        if let Some(r)=telemetry.charging {
            if self.last_charging.as_ref().is_none_or(|old|may_replace(old,&r)) {self.last_charging=Some(r);}
            self.remember_field("charging_phase",r.value.phase.map(|value|Reading{value,received_ms:r.received_ms,sample_received_ms:r.sample_received_ms,sampled_ms:r.sampled_ms,sampled_time_trusted:r.sampled_time_trusted}));
            self.remember_field("charging_connector",r.value.connector.map(|value|Reading{value,received_ms:r.received_ms,sample_received_ms:r.sample_received_ms,sampled_ms:r.sampled_ms,sampled_time_trusted:r.sampled_time_trusted}));
        }
        if let Some(r)=telemetry.climate {self.remember_climate(r);}
    }
    pub(super) fn remember_climate(&mut self, r: Reading<ClimateState>) {
        let c=r.value;
        for (key,value) in [("inside_temp_celsius",c.inside_temp_celsius),("outside_temp_celsius",c.outside_temp_celsius),("driver_temp_celsius",c.driver_temp_celsius),("passenger_temp_celsius",c.passenger_temp_celsius),("min_temp_celsius",c.min_temp_celsius),("max_temp_celsius",c.max_temp_celsius)] {
            self.remember_field(key,value.map(|value|Reading{value,received_ms:r.received_ms,sample_received_ms:r.sample_received_ms,sampled_ms:r.sampled_ms,sampled_time_trusted:r.sampled_time_trusted}));
        }
        for (key,value) in [("hvac_on",c.hvac_on),("auto_on",c.auto_on),("front_defroster_on",c.front_defroster_on),("rear_defroster_on",c.rear_defroster_on)] {self.remember_field(key,value.map(|value|Reading{value,received_ms:r.received_ms,sample_received_ms:r.sample_received_ms,sampled_ms:r.sampled_ms,sampled_time_trusted:r.sampled_time_trusted}));}
        self.remember_field("fan_level",c.fan_level.map(|value|Reading{value,received_ms:r.received_ms,sample_received_ms:r.sample_received_ms,sampled_ms:r.sampled_ms,sampled_time_trusted:r.sampled_time_trusted}));
        self.remember_field("defrost_mode",c.defrost_mode.map(|value|Reading{value,received_ms:r.received_ms,sample_received_ms:r.sample_received_ms,sampled_ms:r.sampled_ms,sampled_time_trusted:r.sampled_time_trusted}));
    }
    fn remember_field<T: serde::Serialize>(&mut self,key: &'static str,reading: Option<Reading<T>>) {
        let Some(r)=reading else {return;};
        let Ok(value)=serde_json::to_value(&r.value) else {return;};
        if value.is_null() {return;}
        let prior=self.last_readings.get(key);
        if prior.is_some_and(|old|!may_replace(&old.reading,&r)) {return;}
        let sample_received_ms=prior.filter(|old|old.reading.value==value && old.reading.sampled_ms==r.sampled_ms).map_or(r.sample_received_ms,|old|old.reading.sample_received_ms);
        let (_,label,unit,ttl_ms)=FIELDS.iter().find(|f|f.0==key).unwrap();
        self.last_readings.insert(key.into(),DisplayReading {label,unit,ttl_ms:*ttl_ms,reading:Reading{value,received_ms:r.received_ms,sample_received_ms,sampled_ms:r.sampled_ms,sampled_time_trusted:r.sampled_time_trusted}});
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn sample<T>(value:T,at:u64)->Reading<T> {Reading{value,received_ms:at,sample_received_ms:at,sampled_ms:Some(at),sampled_time_trusted:true}}
    #[test]
    fn partial_replies_expiry_failure_and_reconnect_keep_each_original_field_time() {
        let feed=Feed::new();feed.status(true,true,"reading");let old=now_ms()-300000;
        feed.apply(Update::Tires(f50_core::vehicle::TireReadings{pressures:[Some(sample(250.0,old));4],..Default::default()}));
        feed.apply(Update::Climate(sample(ClimateState{inside_temp_celsius:Some(24.0),sampled_ms:Some(old),..Default::default()},old)));
        let before=feed.snapshot();assert_eq!(before.values.tires_kpa,[None;4]);
        feed.apply(Update::Tires(f50_core::vehicle::TireReadings{pressures:[Some(sample(251.0,now_ms())),None,None,None],..Default::default()}));
        feed.apply(Update::Climate(sample(ClimateState{fan_level:Some(3),sampled_ms:Some(now_ms()),..Default::default()},now_ms())));
        feed.read_failed(Category::Tires,true);feed.read_failed(Category::Climate,true);
        feed.status(true,false,"disconnected");feed.invalidate();feed.status(true,true,"reading");
        let snapshot=feed.snapshot();
        assert_eq!(snapshot.last_readings["tires_kpa_1"],before.last_readings["tires_kpa_1"]);
        assert_eq!(snapshot.last_readings["inside_temp_celsius"],before.last_readings["inside_temp_celsius"]);
        assert_eq!(snapshot.carplay_values().tires_kpa,[Some(251.0),Some(250.0),Some(250.0),Some(250.0)]);
        assert_eq!(snapshot.carplay_values().climate.unwrap().inside_temp_celsius,Some(24.0));
        assert_eq!(snapshot.values,Values::default());assert!(feed.climate().current().is_none());
        assert!(snapshot.last_readings["tires_kpa_1"].text(true,now_ms()).contains("已过期"));
        feed.reset();assert!(feed.snapshot().last_readings.is_empty());assert_eq!(feed.snapshot().carplay_values(),Values::default());
    }
    #[test]
    fn driver_ack_or_revocation_cannot_refresh_measurement_history() {
        let feed=Feed::new();let at=now_ms()-1000;
        feed.publish_climate(true,Some(ClimateState{driver_temp_celsius:Some(21.5),sampled_ms:Some(at),..Default::default()}),Some(at));
        let before=feed.snapshot().last_readings;
        feed.publish_climate(true,None,None);feed.reset_climate();
        assert_eq!(feed.snapshot().last_readings,before);
        assert!(feed.climate().current().is_none());
    }
    #[test]
    fn an_untrusted_or_future_clock_cannot_block_a_later_valid_measurement() {
        for trusted in [false,true] {
            let feed=Feed::new();feed.status(true,true,"reading");let now=now_ms();
            let mut future=sample(250.0,now);future.sampled_ms=Some(now+3600000);future.sampled_time_trusted=trusted;
            feed.apply(Update::Tires(f50_core::vehicle::TireReadings{pressures:[Some(future);4],..Default::default()}));
            feed.apply(Update::Tires(f50_core::vehicle::TireReadings{pressures:[Some(sample(251.0,now));4],..Default::default()}));
            assert_eq!(feed.snapshot().last_readings["tires_kpa_0"].reading.value,serde_json::json!(251.0));
        }
    }
    #[test]
    fn an_old_connector_is_visible_but_not_joined_to_a_new_charging_sample() {
        use f50_core::vehicle::{ChargePhase,ChargingConnector,ChargingState};
        let feed=Feed::new();feed.status(true,true,"reading");let now=now_ms();
        feed.apply(Update::Charge{soc_pct:None,range_km:None,charging:Some(sample(ChargingState{phase:Some(ChargePhase::Charging),connector:Some(ChargingConnector::Type2)},now-1000))});
        feed.apply(Update::Charge{soc_pct:None,range_km:None,charging:Some(sample(ChargingState{phase:Some(ChargePhase::Charging),connector:None},now))});
        let s=feed.snapshot();assert!(s.last_readings.contains_key("charging_connector"));assert_eq!(s.carplay_values().charging.unwrap().connector,None);
    }
    #[test]
    fn same_second_old_driver_publications_cannot_replace_a_later_monitor_read() {
        let feed=Feed::new();feed.status(true,true,"reading");let now=now_ms();let at=now-1000;
        let driver=ClimateState{driver_temp_celsius:Some(21.0),sampled_ms:Some(at),..Default::default()};
        feed.publish_climate(true,Some(driver),Some(now-500));
        feed.apply(Update::Climate(Reading{value:ClimateState{driver_temp_celsius:Some(22.0),..driver},received_ms:now,sample_received_ms:now,sampled_ms:Some(at),sampled_time_trusted:true}));
        feed.publish_climate(true,Some(driver),Some(now-500));
        let s=feed.snapshot();assert_eq!(s.last_readings["driver_temp_celsius"].reading.value,serde_json::json!(22.0));assert_eq!(s.last_readings["driver_temp_celsius"].reading.received_ms,now);
        assert_eq!(feed.climate().displayed(&s).unwrap().driver_temp_celsius,Some(22.0));
    }
    #[test]
    fn csm_never_reuses_an_old_connector_for_a_new_unknown_charging_connection() {
        use f50_core::{vehicle::{ChargingState,ChargePhase,ChargingConnector},vehicle_status::VehicleStatus,framing::{Csm,params}};
        let feed=Feed::new();feed.status(true,true,"reading");let now=now_ms();let mut csm=VehicleStatus::default();csm.handle(&Csm{id:0xa100,body:vec![]}).unwrap();
        for (phase,connector) in [(ChargePhase::Charging,Some(ChargingConnector::Type2)),(ChargePhase::Disconnected,None),(ChargePhase::Charging,None)] {
            feed.apply(Update::Charge{soc_pct:None,range_km:None,charging:Some(sample(ChargingState{phase:Some(phase),connector},now))});
            let message=csm.set(feed.snapshot().carplay_values()).unwrap().unwrap();let fields=params(&message.body).unwrap();
            assert_eq!(fields.iter().find(|(id,_)|*id==25).unwrap().1,&[u8::from(phase==ChargePhase::Charging)]);
            assert_eq!(fields.iter().find(|(id,_)|*id==28).map(|(_,v)|*v),connector.map(|_|&[4u8][..]));
        }
    }
    #[test]
    fn unknown_sample_times_still_keep_receipt_order() {
        let feed=Feed::new();let now=now_ms();
        for (value,received_ms) in [(22.0,now),(21.0,now-1000)] {
            feed.publish_climate(true,Some(ClimateState{driver_temp_celsius:Some(value),..Default::default()}),Some(received_ms));
        }
        assert_eq!(feed.snapshot().last_readings["driver_temp_celsius"].reading.value,serde_json::json!(22.0));
    }
}

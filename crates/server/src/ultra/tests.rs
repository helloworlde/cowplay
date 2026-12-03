use super::*;
use f50_core::vehicle::ClimateCommand;
use livi::opack::{self, dict, Value};

fn request(command: &str, values: Value) -> Vec<u8> {
    request_id(command,values,42)
}
fn request_id(command: &str, values: Value, transaction: i64) -> Vec<u8> {
    opack::encode(&dict([
        ("pluginID", Value::Int(0)),
        ("pluginData", Value::Data(opack::encode(&dict([
            ("command", Value::str(command)),
            ("transactionID", Value::Int(transaction)),
            ("values", values),
        ])))),
    ]))
}

fn write_climate(probe: &Probe, lane: u8, body: &[u8]) -> io::Result<Option<Option<NativePending>>> {
    let channel = probe.outgoing.lock().unwrap()[&lane].clone();
    probe.native_write(lane, &channel, body)
}

fn opened(bytes: &[u8]) -> Value {
    let outer = opack::decode(bytes).unwrap();
    opack::decode(outer.get("pluginData").and_then(Value::as_data).unwrap()).unwrap()
}
fn iid(values: &Value, id: i64) -> Option<&Value> { values.as_dict()?.iter().find(|(key,_)| key.as_int()==Some(id)).map(|(_,v)|v) }

#[test]
fn unavailable_declared_measurements_are_invalid_not_unknown_characteristics() {
    let probe=Probe::new();
    for command in ["readRequest","registerRequest"] {
        let response=probe.state.lock().unwrap().handle(Lane::High,&request(command,Value::Array([2306,4117,262,99999].map(Value::Int).to_vec())));
        let response=opened(&response[0].1);
        for id in [2306,4117] {assert_eq!(response.get("values").and_then(|v|iid(v,id)),Some(&Value::Null),"known unavailable measurement {id} must match updateNotify invalidation");}
        assert_eq!(iid(response.get("errors").unwrap(),99999),Some(&Value::Int(-6727)),"a genuinely unknown characteristic stays an error");
        assert_eq!(iid(response.get("errors").unwrap(),262),Some(&Value::Int(-6727)),"phone-owned navigation semantics are unchanged");
    }
}

#[tokio::test]
async fn core_monitor_readings_keep_history_and_times_without_granting_control() {
    use f50_core::vehicle::{ClimateState, Gear, Reading, Update};
    fn reading<T>(value:T)->Reading<T> {let now=feed::now_ms();Reading{value,received_ms:now,sample_received_ms:now,sampled_ms:Some(now),sampled_time_trusted:true}}
    let feed=feed::Feed::new();feed.status(true,true,"reading");
    let probe=Probe::with_feed(feed.clone());
    let ids=[1798,1799,2818,521];
    let read=||request("readRequest",Value::Array(ids.map(Value::Int).to_vec()));
    let missing=opened(&probe.state.lock().unwrap().handle(Lane::High,&read())[0].1);
    for id in ids {assert_eq!(iid(missing.get("values").unwrap(),id),Some(&Value::Null),"no template measurement for {id}");}
    feed.apply(Update::Drive{speed_kph:Some(reading(0.0)),power_kw:Some(reading(-23.0)),odometer_km:Some(reading(160.9344)),gear:Some(reading(Gear::P))});
    feed.apply(Update::Climate(reading(ClimateState{inside_temp_celsius:Some(24.5),outside_temp_celsius:Some(-3.5),sampled_ms:Some(feed::now_ms()),..Default::default()})));
    probe.refresh().unwrap();
    let (sender,mut outgoing)=mpsc::channel(16);probe.outgoing.lock().unwrap().insert(0,sender);
    let s=opened(&probe.state.lock().unwrap().handle(Lane::High,&read())[0].1);
    for (id,value) in [(1798,Value::Int(161)),(1799,Value::Int(100)),(2818,Value::Real(-23.0)),(521,Value::Real(24.5))] {assert_eq!(iid(s.get("values").unwrap(),id),Some(&value));}
    let description=climate_description(&probe);
    assert_eq!(climate_characteristic(&description,521).get("writable"),Some(&Value::Bool(false)));
    assert_eq!(climate_characteristic(&description,535).get("disabled"),Some(&Value::Bool(true)),"the complete zone schema keeps an unavailable second sensor, never another measurement");
    assert!(climate_characteristic(&description,535).get("initialValue").is_none());
    for id in ids {
        let written=opened(&probe.state.lock().unwrap().handle(Lane::High,&request("writeRequest",Value::Dict(vec![(Value::Int(id),Value::Int(1))])))[0].1);
        assert_eq!(iid(written.get("errors").unwrap(),id),Some(&Value::Int(-6727)));
    }
    assert!(!feed.climate().driver_ready);
    assert_eq!(probe.climate_control()["allowed"], false);
    probe.state.lock().unwrap().handle(Lane::High,&request("registerRequest",Value::Array(ids.map(Value::Int).to_vec())));
    feed.read_failed(f50_core::vehicle::Category::Drive,true);feed.read_failed(f50_core::vehicle::Category::Climate,true);probe.refresh().unwrap();
    let mut invalidated=Vec::new();while let Ok(message)=outgoing.try_recv(){let value=opened(&message);if let Some(v)=value.get("values").and_then(Value::as_dict){invalidated.extend(v.iter().cloned());}}
    for id in ids {assert!(!invalidated.contains(&(Value::Int(id),Value::Null)),"last measurement {id} must remain displayed");}
    let retained=opened(&probe.state.lock().unwrap().handle(Lane::High,&read())[0].1);
    for (id,value) in [(1798,Value::Int(161)),(1799,Value::Int(100)),(2818,Value::Real(-23.0)),(521,Value::Real(24.5))] {assert_eq!(iid(retained.get("values").unwrap(),id),Some(&value));}
    let info=opened(&probe.state.lock().unwrap().handle(Lane::High,&request("readRequest",Value::Array(vec![Value::Int(8211),Value::Int(8219)])))[0].1);
    for id in [8211,8219] {assert!(iid(info.get("values").unwrap(),id).unwrap().as_str().unwrap().contains("最后更新"));}
    assert!(feed.snapshot().values.speed_kph.is_none());assert!(feed.snapshot().values.climate.is_none());
}

fn climate_reading(feed: &feed::Feed) {
    feed.status(true, true, "reading");
    let now = feed::now_ms();
    feed.publish_climate(true, Some(f50_core::vehicle::ClimateState {
        hvac_on: Some(false), driver_temp_celsius: Some(21.0), passenger_temp_celsius: Some(22.0),
        min_temp_celsius: Some(15.0), max_temp_celsius: Some(28.0), sampled_ms: Some(now), ..Default::default()
    }), Some(now));
}

#[tokio::test]
async fn changing_vehicle_resets_native_presets_but_same_vehicle_disconnect_keeps_history() {
    use f50_core::vehicle::{ClimateState,DefrostMode};
    let feed=feed::Feed::new();feed.status(true,true,"reading");let now=feed::now_ms();
    feed.publish_climate(true,Some(ClimateState{hvac_on:Some(true),defrost_mode:Some(DefrostMode::Max),driver_temp_celsius:Some(26.0),passenger_temp_celsius:Some(27.0),min_temp_celsius:Some(17.0),max_temp_celsius:Some(29.0),sampled_ms:Some(now),..Default::default()}),Some(now));
    let probe=Probe::with_feed(feed.clone());let (sender,mut outgoing)=mpsc::channel(16);probe.outgoing.lock().unwrap().insert(0,sender);
    probe.state.lock().unwrap().handle(Lane::High,&request("registerRequest",Value::Array([514,517,520,534].map(Value::Int).to_vec())));
    let read=||request("readRequest",Value::Array([514,517,520,534].map(Value::Int).to_vec()));
    feed.reset_climate();feed.invalidate();feed.status(true,false,"disconnected");probe.refresh().unwrap();
    let retained=opened(&probe.state.lock().unwrap().handle(Lane::High,&read())[0].1);
    assert_eq!(iid(retained.get("values").unwrap(),520),Some(&Value::Real(26.0)));
    assert_eq!(iid(retained.get("values").unwrap(),534),Some(&Value::Real(27.0)));
    while outgoing.try_recv().is_ok() {}
    feed.reset();probe.refresh().unwrap();
    assert!(feed.snapshot().last_readings.is_empty());assert!(feed.climate().current().is_none());
    let reset=opened(&probe.state.lock().unwrap().handle(Lane::High,&read())[0].1);
    for (id,value) in [(514,Value::Bool(false)),(517,Value::Bool(false)),(520,Value::Real(21.0)),(534,Value::Real(21.0))] {assert_eq!(iid(reset.get("values").unwrap(),id),Some(&value));}
    let mut notified=Vec::new();while let Ok(message)=outgoing.try_recv() {if let Some(values)=opened(&message).get("values").and_then(Value::as_dict) {notified.extend(values.to_vec());}}
    for (id,value) in [(514,Value::Bool(false)),(517,Value::Bool(false)),(520,Value::Real(21.0)),(534,Value::Real(21.0))] {assert!(notified.contains(&(Value::Int(id),value)),"the phone's existing subscriptions must receive reset values");}
    let description=climate_description(&probe);
    for id in [520,534] {
        let characteristic=climate_characteristic(&description,id);
        assert_eq!(characteristic.get("minimumValue"),Some(&Value::Real(16.0)));
        assert_eq!(characteristic.get("maximumValue"),Some(&Value::Real(28.0)));
    }
}

#[tokio::test]
async fn stale_tire_pressure_remains_readable_without_false_active_sensor_notifications() {
    use f50_core::vehicle::{Reading,TireReadings,Update};
    let feed=feed::Feed::new();feed.status(true,true,"reading");let old=feed::now_ms()-300000;
    feed.apply(Update::Tires(TireReadings{pressures:[Some(Reading{value:250.0,received_ms:old,sample_received_ms:old,sampled_ms:Some(old),sampled_time_trusted:true});4],..Default::default()}));
    let probe=Probe::with_feed(feed.clone());let (sender,mut outgoing)=mpsc::channel(16);probe.outgoing.lock().unwrap().insert(0,sender);
    let ids=[2050,2053,2055,2058,2060,2063,2065,2068,8203];
    let registered=opened(&probe.state.lock().unwrap().handle(Lane::High,&request("registerRequest",Value::Array(ids.map(Value::Int).to_vec())))[0].1);
    for n in 0..4 {
        assert_eq!(iid(registered.get("values").unwrap(),2050+5*n),Some(&Value::Int(250)));
        assert_eq!(iid(registered.get("values").unwrap(),2053+5*n),Some(&Value::Int(3)));
    }
    let text=iid(registered.get("values").unwrap(),8203).unwrap().as_str().unwrap();assert!(text.contains("最后更新")&&text.contains("已过期"));
    feed.read_failed(f50_core::vehicle::Category::Tires,true);feed.status(true,false,"disconnected");
    for _ in 0..2 {
        probe.refresh().unwrap();
        while let Ok(message)=outgoing.try_recv() {
            let value=opened(&message);
            for n in 0..4 {assert_ne!(value.get("values").and_then(|v|iid(v,2053+5*n)),Some(&Value::Int(1)),"historical pressure cannot briefly advertise an active sensor");}
        }
    }
    assert_eq!(feed.snapshot().last_readings["tires_kpa_0"].reading.sampled_ms,Some(old));
}

#[tokio::test]
async fn native_single_zone_write_leaves_the_other_zone_unspecified() {
    use f50_core::vehicle::{ClimateCommand,ClimateState,Reading,Update};
    let feed=feed::Feed::new();feed.status(true,true,"reading");
    let now=feed::now_ms();
    let driver=ClimateState{driver_temp_celsius:Some(21.0),passenger_temp_celsius:Some(22.0),min_temp_celsius:Some(15.0),max_temp_celsius:Some(28.0),sampled_ms:Some(now-5000),..Default::default()};
    feed.publish_climate(true,Some(driver),Some(now-5000));
    let monitor=ClimateState{passenger_temp_celsius:Some(25.0),sampled_ms:Some(now),..driver};
    feed.apply(Update::Climate(Reading{value:monitor,received_ms:now,sample_received_ms:now,sampled_ms:Some(now),sampled_time_trusted:true}));
    let mut requests=feed.take_climate_requests().unwrap();let probe=Probe::with_feed(feed.clone());
    let (sender,_outgoing)=mpsc::channel(16);probe.outgoing.lock().unwrap().insert(0,sender);
    let response=opened(&probe.state.lock().unwrap().handle(Lane::High,&request("readRequest",Value::Array(vec![Value::Int(534)])))[0].1);
    assert_eq!(iid(response.get("values").unwrap(),534),Some(&Value::Real(25.0)));
    let pending=write_climate(&probe, 0,&request("writeRequest",Value::Dict(vec![(Value::Int(520),Value::Real(23.0))]))).unwrap().unwrap().unwrap();
    let command=requests.try_recv().unwrap();
    assert_eq!(command.command,ClimateCommand::SetTemperature{driver_celsius:Some(23.0),passenger_celsius:None},"the write must leave the unwritten zone to the vehicle");
    drop(pending);
}

fn climate_description(probe: &Probe) -> Value {
    let answers = probe.state.lock().unwrap().handle(
        Lane::High, &request("configRequest", Value::Null),
    );
    let response = opened(&answers[0].1);
    response.get("values").unwrap().get("accessories").unwrap().as_array().unwrap()
        .iter().find(|a| a.get("iid").and_then(Value::as_int) == Some(512)).unwrap().clone()
}

fn climate_characteristic(description: &Value, id: i64) -> &Value {
    description.get("services").unwrap().as_array().unwrap().iter()
        .flat_map(|s| s.get("characteristics").unwrap().as_array().unwrap())
        .find(|c| c.get("iid").and_then(Value::as_int) == Some(id))
        .unwrap_or_else(|| panic!("missing climate characteristic {id}"))
}

#[tokio::test]
async fn native_maximum_defrost_uses_official_control_while_fan_auto_and_windows_stay_read_only() {
    use f50_core::vehicle::{ClimateState,ClimateCommand,DefrostMode};
    for (mode,on) in [(Some(DefrostMode::Normal),true),(Some(DefrostMode::Max),false),(None,true)] {
        let feed=feed::Feed::new();feed.status(true,true,"reading");let now=feed::now_ms();
        let measured=ClimateState{sampled_ms:Some(now),fan_level:Some(3),auto_on:Some(true),front_defroster_on:Some(true),rear_defroster_on:Some(false),defrost_mode:mode,..Default::default()};
        feed.publish_climate(true,Some(measured),Some(now));let mut requests=feed.take_climate_requests().unwrap();
        let probe=Probe::with_feed(feed.clone());let (sender,mut outgoing)=mpsc::channel(16);probe.outgoing.lock().unwrap().insert(0,sender);
        let description=climate_description(&probe);
        for id in [524,525,530,541,545] {assert_eq!(climate_characteristic(&description,id).get("writable"),Some(&Value::Bool(false)));}
        assert_eq!(climate_characteristic(&description,517).get("writable"),Some(&Value::Bool(true)));
        let read=opened(&probe.state.lock().unwrap().handle(Lane::High,&request("readRequest",Value::Array([517,525,530,541,545].map(Value::Int).to_vec())))[0].1);
        for (id,value) in [(525,Value::Int(3)),(530,Value::Bool(true)),(541,Value::Int(1)),(545,Value::Int(0))] {assert_eq!(iid(read.get("values").unwrap(),id),Some(&value));}
        if mode==Some(DefrostMode::Normal) {assert_eq!(iid(read.get("values").unwrap(),517),Some(&Value::Bool(false)),"normal defrost is not maximum");}
        probe.state.lock().unwrap().handle(Lane::High,&request("registerRequest",Value::Array([524,525,530,541,545].map(Value::Int).to_vec())));
        for id in [525,530,541,545] {
            let replies=probe.state.lock().unwrap().handle(Lane::High,&request("writeRequest",Value::Dict(vec![(Value::Int(id),Value::Int(1))])));
            assert_eq!(replies.len(),1,"refused writes cannot generate measurement notifications");
            let result=opened(&replies[0].1);
            assert_eq!(iid(result.get("errors").unwrap(),id),Some(&Value::Int(-6727)));assert!(requests.try_recv().is_err());
            let unchanged=opened(&probe.state.lock().unwrap().handle(Lane::High,&request("readRequest",Value::Array([525,530].map(Value::Int).to_vec())))[0].1);
            assert_eq!(iid(unchanged.get("values").unwrap(),525),Some(&Value::Int(3)));
            assert_eq!(iid(unchanged.get("values").unwrap(),530),Some(&Value::Bool(true)),"rejected fan writes must not disable the measured auto state");
        }
        let pending=write_climate(&probe, 0,&request("writeRequest",Value::Dict(vec![(Value::Int(517),Value::Bool(on))]))).unwrap().unwrap();
        assert!(pending.is_some());
        assert_eq!(requests.try_recv().unwrap().command, ClimateCommand::MaxDefrost { on });
        drop(pending);
        while outgoing.try_recv().is_ok() {}
        probe.state.lock().unwrap().handle(Lane::High,&request("registerRequest",Value::Array([525,530,541,545].map(Value::Int).to_vec())));
        feed.publish_climate(true,None,None);probe.refresh().unwrap();
        let mut lost=vec![];while let Ok(v)=outgoing.try_recv(){if let Some(v)=opened(&v).get("values").and_then(Value::as_dict){lost.extend(v.to_vec());}}
        for id in [525,530,541,545] {assert!(!lost.contains(&(Value::Int(id),Value::Null)),"historical field {id} keeps its real reading");}
        let retained=opened(&probe.state.lock().unwrap().handle(Lane::High,&request("readRequest",Value::Array([525,530,541,545].map(Value::Int).to_vec())))[0].1);
        for (id,value) in [(525,Value::Int(3)),(530,Value::Bool(true)),(541,Value::Int(1)),(545,Value::Int(0))] {assert_eq!(iid(retained.get("values").unwrap(),id),Some(&value));}
    }
}


#[tokio::test]
async fn retired_transport_cannot_write_on_the_replacement_lane() {
    let feed = feed::Feed::new();
    climate_reading(&feed);
    let mut requests = feed.take_climate_requests().unwrap();
    let probe = Probe::with_feed(feed);
    let (old, _old_replies) = mpsc::channel(16);
    let (new, _new_replies) = mpsc::channel(16);
    probe.outgoing.lock().unwrap().insert(0, new);
    let body = request("writeRequest", Value::Dict(vec![(Value::Int(517), Value::Bool(true))]));
    assert!(probe.native_write(0, &old, &body).is_err());
    assert!(requests.try_recv().is_err());
    let pending = write_climate(&probe, 0, &body).unwrap().unwrap().unwrap();
    assert_eq!(requests.try_recv().unwrap().command, ClimateCommand::MaxDefrost { on: true });
    drop(pending);
}

#[tokio::test]
async fn losing_one_lane_does_not_cancel_the_other_lanes_temperature_write() {
    let feed = feed::Feed::new();
    climate_reading(&feed);
    let mut requests = feed.take_climate_requests().unwrap();
    let probe = Probe::with_feed(feed.clone());
    let (first, _first_replies) = mpsc::channel(16);
    let (second, mut second_replies) = mpsc::channel(16);
    probe.outgoing.lock().unwrap().extend([(0, first.clone()), (1, second)]);
    let first_lane = Registration { probe: probe.clone(), lane: 0, sender: first };
    let body = request("writeRequest", Value::Dict(vec![(Value::Int(520), Value::Real(23.5))]));
    let pending = write_climate(&probe, 1, &body).unwrap().unwrap().unwrap();
    let sent = requests.try_recv().unwrap();
    drop(first_lane);
    assert!(sent.valid(feed.climate().context));
    let result = ClimateReply::Confirmed;
    sent.reply.send(result).unwrap();
    probe.native_finished(1, pending, result).unwrap();
    assert_eq!(iid(opened(&second_replies.recv().await.unwrap()).get("errors").unwrap(), 520), Some(&Value::Int(0)));
}

#[test]
fn native_application_contract_keeps_core_climate_and_empty_media_models() {
    let probe=Probe::new();let description=climate_description(&probe);
    for id in [514,515,516,517,519,520,521,522,524,525,526,528,530,533,534,535,536,538,541,545,549,554,559] {
        assert!(description.get("services").unwrap().as_array().unwrap().iter().flat_map(|s|s.get("characteristics").unwrap().as_array().unwrap()).any(|c|c.get("iid").and_then(Value::as_int)==Some(id)),"native climate schema missing {id}");
    }
    for id in [515,516,526,528,535,538,549,554,559] {
        let c=climate_characteristic(&description,id);
        assert_eq!(c.get("writable"),Some(&Value::Bool(false)));assert_eq!(c.get("disabled"),Some(&Value::Bool(true)));
        assert_eq!(c.get("supportsInvalid"),Some(&Value::Bool(true)));assert!(c.get("initialValue").is_none(),"no invented measurement for {id}");
    }
    let answers=probe.state.lock().unwrap().handle(Lane::High,&request("configRequest",Value::Null));
    let config=opened(&answers[0].1);let accessories=config.get("values").unwrap().get("accessories").unwrap().as_array().unwrap();
    for id in [2304,4096,4352] {assert!(accessories.iter().any(|a|a.get("iid").and_then(Value::as_int)==Some(id)),"native media schema missing {id}");}
    let now=accessories.iter().find(|a|a.get("iid").and_then(Value::as_int)==Some(4352)).unwrap();
    assert_eq!(now.get("services").unwrap().as_array().unwrap()[0].get("controls").unwrap().as_array().unwrap().len(),7,"native Radio retains its complete command contract");
    let response=probe.state.lock().unwrap().handle(Lane::High,&request("controlRequest",Value::Dict(vec![(Value::Int(4360),dict([]))])));
    assert_eq!(iid(opened(&response[0].1).get("errors").unwrap(),4360),Some(&Value::Int(-6735)));
    assert!(probe.state.lock().unwrap().take_radio_commands().is_empty(),"no unconnected radio operation can be queued");
    let position=|id|accessories.iter().position(|a|a.get("iid").and_then(Value::as_int)==Some(id)).unwrap();
    assert!(position(512)<position(768));assert!(position(1024)<position(768),"keep native climate/seats order before resources");
    let audio=accessories.iter().find(|a|a.get("iid").and_then(Value::as_int)==Some(2304)).unwrap();
    for c in audio.get("services").unwrap().as_array().unwrap().iter().flat_map(|s|s.get("characteristics").unwrap().as_array().unwrap()) {
        assert_ne!(c.get("writable"),Some(&Value::Bool(true)),"no unconnected audio control");
    }

}

#[test]
fn offline_climate_panel_has_operable_control_values_without_vehicle_commands() {
    let probe = Probe::new();
    let description = climate_description(&probe);
    for id in [514, 517, 519, 520, 533, 534] {
        assert!(climate_characteristic(&description, id).get("initialValue").is_some(),
            "the native control {id} must remain constructible offline");
    }
    let reply = opened(&probe.state.lock().unwrap().handle(Lane::High,
        &request("readRequest", Value::Array([514,519,520,533,534].map(Value::Int).to_vec())))[0].1);
    for id in [519,533] { assert_eq!(iid(reply.get("values").unwrap(),id),Some(&Value::Bool(true))); }
    assert!(probe.feed.climate().current().is_none(), "UI selections are never telemetry");
}

#[tokio::test]
async fn connected_native_temperature_needs_no_manual_grant_or_climate_read() {
    let feed = feed::Feed::new();
    feed.status(true, true, "reading");
    feed.publish_climate(true, None, None);
    let mut requests = feed.take_climate_requests().unwrap();
    let probe = Probe::with_feed(feed);
    let (sender, _replies) = mpsc::channel(16);
    probe.outgoing.lock().unwrap().insert(0, sender);
    let body = request("writeRequest", Value::Dict(vec![(Value::Int(520), Value::Real(23.5))]));
    let pending = write_climate(&probe, 0, &body).unwrap().unwrap();
    assert!(pending.is_some(), "connected vehicle with a Driver identity accepts a direct temperature adjustment");
    assert!(requests.try_recv().is_ok());
}


#[tokio::test]
async fn climate_feedback_distinguishes_disconnection_from_missing_driver_identity() {
    let feed = feed::Feed::new();
    let mut commands = feed.take_climate_requests().unwrap();
    let probe = Probe::with_feed(feed.clone());
    let (sender, mut replies) = mpsc::channel(16);
    probe.outgoing.lock().unwrap().insert(0, sender);
    assert_eq!(probe.climate_control()["feedback"]["sequence"], 0);
    let body = request("writeRequest", Value::Dict(vec![(Value::Int(514), Value::Bool(true))]));
    assert!(write_climate(&probe, 0, &body).unwrap().unwrap().is_none());
    let response = opened(&replies.recv().await.unwrap());
    assert_ne!(iid(response.get("errors").unwrap(), 514), Some(&Value::Int(0)));
    assert!(probe.climate_control()["feedback"]["message"].as_str().unwrap().contains("车辆未连接"));
    assert!(commands.try_recv().is_err());

    feed.status(true, true, "reading");
    let needs_key = request_id("writeRequest", Value::Dict(vec![(Value::Int(514), Value::Bool(true))]), 43);
    assert!(write_climate(&probe, 0, &needs_key).unwrap().unwrap().is_none());
    replies.recv().await.unwrap();
    assert!(probe.climate_control()["feedback"]["message"].as_str().unwrap().contains("Driver 授权"));
    assert!(commands.try_recv().is_err());
    assert_eq!(probe.climate_control()["feedback"]["sequence"], 2);

    feed.reset_climate();
    climate_reading(&feed);
    assert!(write_climate(&probe, 0, &body).unwrap().unwrap().is_none());
    assert_ne!(iid(opened(&replies.recv().await.unwrap()).get("errors").unwrap(), 514), Some(&Value::Int(0)));
    assert!(commands.try_recv().is_err(), "an old failed command cannot write on a different vehicle");
}

#[test]
fn live_climate_disconnected_temperature_controls_keep_valid_ranges() {
    let feed = feed::Feed::new();
    let probe = Probe::with_feed(feed.clone());
    for stage in 0..3 {
        if stage == 1 { climate_reading(&feed); }
        if stage == 2 { feed.reset_climate(); }
        probe.refresh().unwrap();
        let description = climate_description(&probe);
        for id in [520, 534] {
            let c = climate_characteristic(&description, id);
            let real = |name| match c.get(name) {
                Some(Value::Real(v)) if v.is_finite() => *v,
                other => panic!("stage {stage}: temperature {id} needs {name}, got {other:?}"),
            };
            assert!(real("minimumValue") < real("maximumValue"));
            assert!(real("stepValue") > 0.0);
            if stage != 1 {
                assert!(matches!(c.get("initialValue"), Some(Value::Real(v)) if v.is_finite()), "offline target is an editable preset");
                assert!(probe.feed.climate().current().is_none(), "preset is not a vehicle reading");
            }
        }
    }
}

#[test]
fn live_climate_temperature_zones_keep_read_only_on_state() {
    let feed = feed::Feed::new();
    let probe = Probe::with_feed(feed.clone());
    for stage in 0..3 {
        if stage == 1 { climate_reading(&feed); }
        if stage == 2 { feed.reset_climate(); }
        probe.refresh().unwrap();
        let description = climate_description(&probe);
        for id in [519, 533] {
            let c = climate_characteristic(&description, id);
            assert_eq!(c.get("writable"), Some(&Value::Bool(false)), "zone state is not a new control");
            assert_eq!(c.get("type"), Some(&Value::Int(0x3000_0002)));
            let reply = opened(&probe.state.lock().unwrap().handle(Lane::High,
                &request("readRequest", Value::Array(vec![Value::Int(id)])))[0].1);
            assert_eq!(iid(reply.get("values").unwrap(), id), Some(&Value::Bool(true)),
                "temperature selection stays enabled even with HVAC off or vehicle offline");
            let reply = opened(&probe.state.lock().unwrap().handle(Lane::High,
                &request("writeRequest", Value::Dict(vec![(Value::Int(id), Value::Bool(true))])))[0].1);
            assert_eq!(iid(reply.get("errors").unwrap(), id), Some(&Value::Int(-6727)));
        }
    }
}


#[test]
fn native_climate_parses_explicit_zones_and_rejects_unsupported_or_mixed_controls() {
    let write = |values| request("writeRequest", Value::Dict(values));
    for (values, driver_celsius, passenger_celsius) in [
        (vec![(Value::Int(520), Value::Int(15))], Some(15.0), None),
        (vec![(Value::Int(534), Value::Real(28.0))], None, Some(28.0)),
        (vec![(Value::Int(520), Value::Real(15.5)), (Value::Int(534), Value::Real(27.5))], Some(15.5), Some(27.5)),
    ] {
        assert_eq!(
            VehicleState::live_climate_write(&write(values)).unwrap().1,
            Ok(ClimateCommand::SetTemperature { driver_celsius, passenger_celsius })
        );
    }
    for values in [
        vec![(Value::Int(520), Value::str("23"))],
        vec![(Value::Int(520), Value::Real(23.0)), (Value::Int(520), Value::Real(24.0))],
        vec![(Value::Int(514), Value::Bool(true)), (Value::Int(520), Value::Real(23.0))],
        vec![(Value::Int(520), Value::Real(23.0)), (Value::Int(525), Value::Int(5))],
    ] { assert!(VehicleState::live_climate_write(&write(values)).unwrap().1.is_err()); }
    assert!(VehicleState::live_climate_write(&write(vec![(Value::Int(525), Value::Int(5))])).is_none());
}


#[tokio::test]
async fn native_writes_follow_the_current_phone_and_vehicle_without_resending_transactions() {
    let (hub, _commands) = crate::Hub::new("synthetic-token".into(), "https://car.example.test".into());
    let feed = hub.vehicle.clone();
    climate_reading(&feed);
    let mut requests = feed.take_climate_requests().unwrap();
    let probe = Probe::with_feed(feed.clone());
    let (tx, mut replies) = mpsc::channel(16);
    probe.outgoing.lock().unwrap().insert(0, tx);
    hub.set_ultra_probe(Some(&probe));

    let body = |id| request_id("writeRequest", Value::Dict(vec![(Value::Int(514), Value::Bool(true))]), id);
    let abandoned = write_climate(&probe, 0, &body(41)).unwrap().unwrap().unwrap();
    let sent = requests.recv().await.unwrap();
    assert!(sent.valid(feed.climate().context));
    drop(abandoned);
    assert!(sent.reply.is_closed());
    assert!(write_climate(&probe, 0, &body(41)).unwrap().unwrap().is_none());
    assert_ne!(iid(opened(&replies.recv().await.unwrap()).get("errors").unwrap(), 514), Some(&Value::Int(0)));
    assert!(requests.try_recv().is_err(), "a cancelled transaction cannot execute twice");

    let pending = write_climate(&probe, 0, &body(42)).unwrap().unwrap().unwrap();
    let result = ClimateReply::Confirmed;
    requests.recv().await.unwrap().reply.send(result).unwrap();
    probe.native_finished(0, pending, result).unwrap();
    assert_eq!(iid(opened(&replies.recv().await.unwrap()).get("errors").unwrap(), 514), Some(&Value::Int(0)));
    assert_eq!(feed.climate().current().unwrap().hvac_on, Some(false), "ACK does not invent a measurement");
    feed.publish_climate(true, None, None);
    assert!(write_climate(&probe, 0, &body(42)).unwrap().unwrap().is_none());
    assert_eq!(iid(opened(&replies.recv().await.unwrap()).get("errors").unwrap(), 514), Some(&Value::Int(0)));

    feed.reset_climate();
    climate_reading(&feed);
    assert!(write_climate(&probe, 0, &body(42)).unwrap().unwrap().is_none());
    assert_ne!(iid(opened(&replies.recv().await.unwrap()).get("errors").unwrap(), 514), Some(&Value::Int(0)));
    let pending = write_climate(&probe, 0, &body(43)).unwrap().unwrap().unwrap();
    let sent = requests.recv().await.unwrap();
    hub.pause_phone().unwrap();
    assert!(!sent.valid(feed.climate().context));
    assert_eq!(probe.climate_control()["allowed"], false);
    sent.reply.send(result).unwrap();
    probe.native_finished(0, pending, result).unwrap();
    assert!(replies.try_recv().is_err(), "a retired phone receives no late reply");
    assert!(write_climate(&probe, 0, &body(44)).unwrap().unwrap().is_none());
    assert!(requests.try_recv().is_err(), "the old phone cannot start another write");
}

#[tokio::test]
async fn native_temperature_ack_without_readback_reports_unknown_measurements() {
    let feed=feed::Feed::new();climate_reading(&feed);
    let mut requests=feed.take_climate_requests().unwrap();
    let probe=Probe::with_feed(feed.clone());let (tx,mut replies)=mpsc::channel(16);
    probe.outgoing.lock().unwrap().insert(0,tx);
    let body=request("writeRequest",Value::Dict(vec![(Value::Int(520),Value::Real(23.5))]));
    let pending=write_climate(&probe, 0,&body).unwrap().unwrap().unwrap();
    let sent=requests.recv().await.unwrap();
    feed.publish_climate(true,None,None);
    sent.reply.send(ClimateReply::Confirmed).unwrap();
    probe.native_finished(0,pending,ClimateReply::Confirmed).unwrap();
    let response=opened(&replies.recv().await.unwrap());
    assert_eq!(iid(response.get("errors").unwrap(),520),Some(&Value::Int(0)),"the ACK remains confirmed");
    assert!(feed.climate().current().is_none(),"the requested temperature is not a measurement");
    assert_eq!(probe.climate_control()["feedback"]["message"].as_str(), Some("车辆已确认温控命令"));
    assert!(requests.try_recv().is_err(),"missing readback never retries a control command");
}

#[tokio::test]
async fn native_reports_an_unconfirmed_write_without_retrying() {
    let feed=feed::Feed::new();climate_reading(&feed);
    let mut requests=feed.take_climate_requests().unwrap();
    let probe=Probe::with_feed(feed.clone());let (tx,mut replies)=mpsc::channel(16);
    probe.outgoing.lock().unwrap().insert(0,tx);
    let body=request("writeRequest",Value::Dict(vec![(Value::Int(520),Value::Real(23.5))]));
    let pending=write_climate(&probe, 0,&body).unwrap().unwrap().unwrap();
    let sent=requests.recv().await.unwrap();
    sent.reply.send(ClimateReply::Unconfirmed).unwrap();
    probe.native_finished(0,pending,ClimateReply::Unconfirmed).unwrap();
    let response=opened(&replies.recv().await.unwrap());
    assert_ne!(iid(response.get("errors").unwrap(),520),Some(&Value::Int(0)));
    let message=probe.climate_control()["feedback"]["message"].as_str().unwrap().to_owned();
    assert!(message.contains("命令可能已生效"));
    assert!(!message.contains("车辆未确认"));
    assert!(requests.try_recv().is_err());
}

#[tokio::test]
async fn repeated_temperature_waits_for_one_final_reply_per_lane() {
    let feed = feed::Feed::new();
    climate_reading(&feed);
    let mut requests = feed.take_climate_requests().unwrap();
    let probe = Probe::with_feed(feed.clone());
    let (high, mut high_replies) = mpsc::channel(16);
    let (normal, mut normal_replies) = mpsc::channel(16);
    probe.outgoing.lock().unwrap().extend([(0, high), (1, normal)]);
    let body = request("writeRequest", Value::Dict(vec![(Value::Int(520), Value::Real(23.5))]));
    let pending = write_climate(&probe, 0, &body).unwrap().unwrap().unwrap();
    let sent = requests.try_recv().unwrap();
    for lane in [0, 1, 0] {
        assert!(write_climate(&probe, lane, &body).unwrap().unwrap().is_none());
    }
    assert!(high_replies.try_recv().is_err());
    assert!(normal_replies.try_recv().is_err());
    let reply = ClimateReply::Confirmed;
    sent.reply.send(reply).unwrap();
    probe.native_finished(0, pending, reply).unwrap();
    for replies in [&mut high_replies, &mut normal_replies] {
        let response = opened(&replies.try_recv().unwrap());
        assert_eq!(iid(response.get("errors").unwrap(), 520), Some(&Value::Int(0)));
        assert!(replies.try_recv().is_err());
    }
    assert!(requests.try_recv().is_err());
}

#[tokio::test]
async fn a_replaced_duplicate_lane_does_not_receive_the_old_reply() {
    let feed = feed::Feed::new();
    climate_reading(&feed);
    let mut requests = feed.take_climate_requests().unwrap();
    let probe = Probe::with_feed(feed);
    let (high, mut high_replies) = mpsc::channel(16);
    let (normal, mut old_replies) = mpsc::channel(16);
    probe.outgoing.lock().unwrap().extend([(0, high), (1, normal.clone())]);
    let body = request("writeRequest", Value::Dict(vec![(Value::Int(520), Value::Real(23.5))]));
    let pending = write_climate(&probe, 0, &body).unwrap().unwrap().unwrap();
    let sent = requests.try_recv().unwrap();
    assert!(write_climate(&probe, 1, &body).unwrap().unwrap().is_none());

    let (new_lane, mut new_replies) = mpsc::channel(16);
    {
        let mut outgoing = probe.outgoing.lock().unwrap();
        outgoing.insert(1, new_lane);
        probe.lanes[1].send_replace(true);
    }
    let reply = ClimateReply::Confirmed;
    sent.reply.send(reply).unwrap();
    probe.native_finished(0, pending, reply).unwrap();
    let response = opened(&high_replies.try_recv().unwrap());
    assert_eq!(iid(response.get("errors").unwrap(), 520), Some(&Value::Int(0)));
    assert!(old_replies.try_recv().is_err());
    assert!(new_replies.try_recv().is_err());

    assert!(write_climate(&probe, 1, &body).unwrap().unwrap().is_none());
    let response = opened(&new_replies.try_recv().unwrap());
    assert_eq!(iid(response.get("errors").unwrap(), 520), Some(&Value::Int(0)));
    assert!(requests.try_recv().is_err(), "the duplicate never reaches the vehicle again");
}


#[tokio::test]
async fn new_temperature_commands_outlive_reply_history_without_replaying_old_writes() {
    let feed = feed::Feed::new();
    climate_reading(&feed);
    let mut requests = feed.take_climate_requests().unwrap();
    let probe = Probe::with_feed(feed);
    let (tx, mut replies) = mpsc::channel(16);
    probe.outgoing.lock().unwrap().insert(0, tx);
    let body = |id| request_id("writeRequest", Value::Dict(vec![(Value::Int(520), Value::Real(23.5))]), id);
    let result = ClimateReply::Confirmed;
    for id in 0..=CLIMATE_REPLY_HISTORY as i64 {
        let pending = write_climate(&probe, 0, &body(id)).unwrap().unwrap().unwrap();
        requests.try_recv().unwrap().reply.send(result).unwrap();
        probe.native_finished(0, pending, result).unwrap();
        assert_eq!(iid(opened(&replies.recv().await.unwrap()).get("errors").unwrap(), 520), Some(&Value::Int(0)));
    }
    assert!(write_climate(&probe, 0, &body(0)).unwrap().unwrap().is_none());
    assert_ne!(iid(opened(&replies.recv().await.unwrap()).get("errors").unwrap(), 520), Some(&Value::Int(0)));
    assert!(write_climate(&probe, 0, &body(CLIMATE_REPLY_HISTORY as i64)).unwrap().unwrap().is_none());
    assert_eq!(iid(opened(&replies.recv().await.unwrap()).get("errors").unwrap(), 520), Some(&Value::Int(0)));
    assert!(requests.try_recv().is_err(), "cached and evicted IDs cannot send again");
}

#[tokio::test]
async fn native_pending_keeps_same_lane_readable_and_eof_closes_the_vehicle_request() {
    let feed=feed::Feed::new();climate_reading(&feed);let mut requests=feed.take_climate_requests().unwrap();
    let probe=Probe::with_feed(feed.clone());
    let listener=TcpListener::bind("127.0.0.1:0").await.unwrap();let address=listener.local_addr().unwrap();
    let shared=[23;32];let seed=9;let salt=format!("DataStream-Salt{seed}");
    let mut cipher=ControlCipher::new(derive(&shared,salt.as_bytes(),b"DataStream-Input-Encryption-Key").unwrap(),derive(&shared,salt.as_bytes(),b"DataStream-Output-Encryption-Key").unwrap());
    let task=tokio::spawn(stream(listener,address.ip(),shared,seed,probe.clone(),0));let mut socket=TcpStream::connect(address).await.unwrap();
    tokio::time::timeout(Duration::from_secs(1),async{while !probe.connected_channels()[0]{tokio::task::yield_now().await;}}).await.unwrap();
    let write=request("writeRequest",Value::Dict(vec![(Value::Int(514),Value::Bool(true))]));
    socket.write_all(&cipher.encrypt(&package(ASYNC,COMMAND,0,&write).unwrap()).unwrap()).await.unwrap();
    let mut pending=tokio::time::timeout(Duration::from_secs(1),requests.recv()).await.unwrap().unwrap();
    socket.write_all(&cipher.encrypt(&package(ASYNC,COMMAND,0,&request("readRequest",Value::Array(vec![Value::Int(514)]))).unwrap()).unwrap()).await.unwrap();
    let response=receive(&mut socket,&mut cipher).await;assert_eq!(opened(&response[32..]).get("command").and_then(Value::as_str),Some("readResponse"));
    drop(socket);tokio::time::timeout(Duration::from_secs(1),task).await.unwrap().unwrap().unwrap();
    tokio::time::timeout(Duration::from_secs(1),pending.reply.closed()).await.unwrap();assert!(!pending.valid(feed.climate().context));
}

#[tokio::test]
async fn consecutive_temperature_writes_get_one_reply_each_without_a_readback() {
    let feed = feed::Feed::new();
    climate_reading(&feed);
    let mut requests = feed.take_climate_requests().unwrap();
    let probe = Probe::with_feed(feed.clone());
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let shared = [23; 32];
    let salt = b"DataStream-Salt9";
    let mut cipher = ControlCipher::new(
        derive(&shared, salt, b"DataStream-Input-Encryption-Key").unwrap(),
        derive(&shared, salt, b"DataStream-Output-Encryption-Key").unwrap(),
    );
    let task = tokio::spawn(stream(listener, address.ip(), shared, 9, probe.clone(), 0));
    let mut socket = TcpStream::connect(address).await.unwrap();
    tokio::time::timeout(Duration::from_secs(1), async {
        while !probe.connected_channels()[0] { tokio::task::yield_now().await; }
    }).await.unwrap();
    let write = |transaction, target| {
        request_id("writeRequest", Value::Dict(vec![(Value::Int(520), Value::Real(target))]), transaction)
    };
    let writes = (0..=feed::CLIMATE_QUEUE_CAPACITY).map(|index| (41 + index as i64, 21.5 + index as f64 * 0.5));
    for (id, target) in writes.clone() {
        socket.write_all(&cipher.encrypt(&package(ASYNC, COMMAND, 0, &write(id, target)).unwrap()).unwrap()).await.unwrap();
    }
    let full = opened(&receive(&mut socket, &mut cipher).await[32..]);
    assert_eq!(full.get("transactionID"), Some(&Value::Int(41 + feed::CLIMATE_QUEUE_CAPACITY as i64)));
    assert_eq!(iid(full.get("errors").unwrap(), 520), Some(&Value::Int(-6727)));
    feed.publish_climate(true, None, None);
    for (id, target) in writes.take(feed::CLIMATE_QUEUE_CAPACITY) {
        let request = requests.try_recv().unwrap();
        assert_eq!(request.command, ClimateCommand::SetTemperature { driver_celsius: Some(target as f32), passenger_celsius: None });
        request.reply.send(ClimateReply::Confirmed).unwrap();
        let message = opened(&receive(&mut socket, &mut cipher).await[32..]);
        assert_eq!(message.get("transactionID"), Some(&Value::Int(id)));
        assert_eq!(iid(message.get("errors").unwrap(), 520), Some(&Value::Int(0)));
    }
    let read = request("readRequest", Value::Array(vec![Value::Int(520)]));
    socket.write_all(&cipher.encrypt(&package(ASYNC, COMMAND, 0, &read).unwrap()).unwrap()).await.unwrap();
    let message = opened(&receive(&mut socket, &mut cipher).await[32..]);
    assert_eq!(message.get("command").and_then(Value::as_str), Some("readResponse"));
    assert!(requests.try_recv().is_err());
    drop(socket);
    task.await.unwrap().unwrap();
}


async fn receive(socket: &mut TcpStream, cipher: &mut ControlCipher) -> Vec<u8> {
    tokio::time::timeout(Duration::from_secs(2), async {
        let mut sealed = Vec::new();
        let mut complete = Vec::new();
        loop {
            let mut byte = [0];
            socket.read_exact(&mut byte).await.unwrap();
            sealed.push(byte[0]);
            let (plain, used) = cipher.decrypt(&sealed).unwrap();
            if used > 0 {
                sealed.drain(..used);
                complete.extend(plain);
                if complete.len() >= 4 {
                    let size = u32::from_be_bytes(complete[..4].try_into().unwrap()) as usize;
                    if complete.len() >= size { return complete; }
                }
            }
        }
    }).await.expect("encrypted Ultra response")
}

fn ordinary_info() -> Vec<u8> {
    f50_core::info::build(&f50_core::info::DisplayInfo {
        name: "cowplay-rasp", model: "F50", manufacturer: "CowPlay",
        device_id: "02:00:00:00:00:01", bluetooth_mac: "02:00:00:00:00:01",
        width: 1280, height: 720, fps: 30, width_mm: 180, hevc: false, microphone: false, right_hand_drive: false,
    }).unwrap()
}

#[test]
fn default_and_explicit_runtime_modes_control_info_declaration() {
    let Ok(mode) = std::env::var("COWPLAY_ULTRA_MODE_TEST") else {
        for (mode, value) in [("default", None), ("enabled", Some("1")), ("disabled", Some("0"))] {
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact", "ultra::tests::default_and_explicit_runtime_modes_control_info_declaration"])
                .env("COWPLAY_ULTRA_MODE_TEST", mode).env_remove("COWPLAY_ULTRA_PROBE");
            if let Some(value) = value { child.env("COWPLAY_ULTRA_PROBE", value); }
            let result = child.output().unwrap();
            assert!(result.status.success(), "{mode}: {}{}", String::from_utf8_lossy(&result.stdout), String::from_utf8_lossy(&result.stderr));
        }
        return;
    };
    let expected = mode != "disabled";
    assert_eq!(enabled(), expected, "{mode} runtime mode");
    let ordinary = ordinary_info();
    let actual = augment_info(ordinary.clone());
    if expected {
        let info = bplist::decode(&actual).unwrap();
        let fields = info.as_dictionary().unwrap();
        assert_eq!(fields["name"].as_string(), Some("cowplay-rasp"), "Ultra must preserve the receiver name");
        assert!(fields.contains_key("vehicleStateProtocolInfo"));
        assert_eq!(fields["displayPanels"].as_array().unwrap().len(), 2);
    } else {
        assert_eq!(actual, ordinary, "explicit disable must preserve ordinary CarPlay info");
    }
}

#[test]
fn live_profile_separates_control_presets_from_vehicle_readings() {
    let bytes = ordinary_info();
    let changed = Probe::new().augment_info(&bytes).unwrap();
    let changed = bplist::decode(&changed).unwrap();
    let fields = changed.as_dictionary().unwrap();
    assert_eq!(fields["name"].as_string(), Some("cowplay-rasp"), "Ultra must preserve the receiver name");
    assert_eq!(fields["displayPanels"].as_array().unwrap().len(), 2);
    let protocol = fields["vehicleStateProtocolInfo"].as_dictionary().unwrap();
    assert_eq!(protocol["protocolVersion"].as_string(), Some("1.0"));
    let probe = Probe::new();
    let description = climate_description(&probe);
    for id in [514, 519, 520, 533, 534] {
        assert!(climate_characteristic(&description, id).get("initialValue").is_some(),
            "native control {id} needs a UI preset");
    }
    assert!(probe.feed.climate().current().is_none());
    let services = description.get("services").unwrap().as_array().unwrap();
    let service_ids:std::collections::BTreeSet<_>=services.iter().map(|s|s.get("iid").and_then(Value::as_int).unwrap()).collect();
    assert_eq!(service_ids,[513,518,523,527,529,532,537,540,544,548,553,558].into_iter().collect(),"native Climate receives the complete pinned service graph");
    let writable:std::collections::BTreeSet<_>=services.iter().flat_map(|s|s.get("characteristics").unwrap().as_array().unwrap()).filter(|c|c.get("writable")==Some(&Value::Bool(true))).map(|c|c.get("iid").and_then(Value::as_int).unwrap()).collect();
    assert_eq!(writable,[514,517,520,534].into_iter().collect(),"only power, maximum defrost and dual temperatures can request commands");
    assert!(bplist::decode(&bytes).unwrap().as_dictionary().unwrap().get("vehicleStateProtocolInfo").is_none());
}

#[tokio::test]
async fn coalesced_native_reads_cannot_overflow_their_own_reply_queue() {
    let probe=Probe::new();let shared=[29u8;32];let seed=73u64;
    let listener=TcpListener::bind("127.0.0.1:0").await.unwrap();let address=listener.local_addr().unwrap();
    let task=tokio::spawn(stream(listener,address.ip(),shared,seed,probe,0));
    let mut socket=TcpStream::connect(address).await.unwrap();
    let salt=format!("DataStream-Salt{seed}");
    let mut cipher=ControlCipher::new(derive(&shared,salt.as_bytes(),b"DataStream-Input-Encryption-Key").unwrap(),derive(&shared,salt.as_bytes(),b"DataStream-Output-Encryption-Key").unwrap());
    let mut batch=Vec::new();
    for id in 0..17 {batch.extend(package(ASYNC,COMMAND,0,&request_id("readRequest",Value::Array(vec![Value::Int(1292)]),id)).unwrap());}
    socket.write_all(&cipher.encrypt(&batch).unwrap()).await.unwrap();
    let mut sealed=Vec::new();let mut plain=Vec::new();let mut ids=Vec::new();let mut buffer=[0;16384];
    while ids.len()<17 {
        let n=tokio::time::timeout(Duration::from_secs(2),socket.read(&mut buffer)).await.expect("each native response must remain bounded").unwrap();
        assert!(n>0,"VSP closed while {} of 17 replies were received",ids.len());sealed.extend_from_slice(&buffer[..n]);
        let (part,used)=cipher.decrypt(&sealed).unwrap();sealed.drain(..used);plain.extend(part);
        while plain.len()>=32 {
            let size=u32::from_be_bytes(plain[..4].try_into().unwrap()) as usize;if plain.len()<size{break}
            let response=opened(&plain[32..size]);
            assert_eq!(response.get("command").and_then(Value::as_str),Some("readResponse"));
            ids.push(response.get("transactionID").and_then(Value::as_int).unwrap());plain.drain(..size);
        }
    }
    assert_eq!(ids,(0..17).collect::<Vec<_>>());
    let followup=package(ASYNC,COMMAND,0,&request_id("readRequest",Value::Array(vec![Value::Int(1292)]),17)).unwrap();
    socket.write_all(&cipher.encrypt(&followup).unwrap()).await.unwrap();
    while plain.len()<32 || plain.len()<(u32::from_be_bytes(plain[..4].try_into().unwrap()) as usize) {
        let n=tokio::time::timeout(Duration::from_secs(2),socket.read(&mut buffer)).await.unwrap().unwrap();assert!(n>0);sealed.extend_from_slice(&buffer[..n]);let (part,used)=cipher.decrypt(&sealed).unwrap();sealed.drain(..used);plain.extend(part);
    }
    let size=u32::from_be_bytes(plain[..4].try_into().unwrap()) as usize;
    assert_eq!(opened(&plain[32..size]).get("transactionID").and_then(Value::as_int),Some(17),"channel survives the burst");
    drop(socket);assert!(task.await.unwrap().is_ok());
}

#[tokio::test]
async fn encrypted_phone_reads_read_only_state_and_receives_live_cross_lane_updates() {
    let feed=feed::Feed::new();
    feed.status(true,true,"reading");
    let probe = Probe::with_feed(feed.clone());
    let (hub, _commands) = crate::Hub::new("synthetic-token".into(), "https://car.example.test".into());
    hub.set_ultra_probe(Some(&probe));
    let shared = [23u8; 32];
    let seed = 123456u64;
    let salt = format!("DataStream-Salt{seed}");
    let phone_read = derive(&shared, salt.as_bytes(), b"DataStream-Input-Encryption-Key").unwrap();
    let phone_write = derive(&shared, salt.as_bytes(), b"DataStream-Output-Encryption-Key").unwrap();
    let mut sockets = Vec::new();
    let mut tasks = tokio::task::JoinSet::new();
    for lane in 0..2 {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap();
        tasks.spawn(stream(listener, address.ip(), shared, seed, probe.clone(), lane));
        sockets.push(TcpStream::connect(address).await.unwrap());
    }
    let mut high = sockets.remove(0);
    let mut normal = sockets.remove(0);
    let mut high_cipher = ControlCipher::new(phone_read, phone_write);
    let mut normal_cipher = ControlCipher::new(phone_read, phone_write);
    let config = package(SYNC, COMMAND, 7, &request("configRequest", Value::Null)).unwrap();
    let encrypted = high_cipher.encrypt(&config).unwrap();
    for part in encrypted.chunks(3) { high.write_all(part).await.unwrap(); }
    let ack = receive(&mut high, &mut high_cipher).await;
    assert_eq!(&ack[4..8], &REPLY.to_be_bytes());
    assert_eq!(&ack[20..28], &7u64.to_be_bytes());
    let response = receive(&mut high, &mut high_cipher).await;
    let config = opened(&response[32..]);
    assert_eq!(config.get("command").and_then(Value::as_str), Some("configResponse"));
    let description = config.get("values").unwrap().get("accessories").unwrap().as_array().unwrap();
    assert!(description.len() > 2, "the phone must receive the actual vehicle service graph");

    let detail_ids:Vec<_>=(0..9).map(|n|8195+8*n).collect();
    let registration=Value::Array(std::iter::once(1538).chain(detail_ids.iter().copied()).map(Value::Int).collect());
    high.write_all(&high_cipher.encrypt(&package(ASYNC, COMMAND, 0, &request("registerRequest", registration)).unwrap()).unwrap()).await.unwrap();
    let registered = receive(&mut high, &mut high_cipher).await;
    assert_eq!(opened(&registered[32..]).get("command").and_then(Value::as_str), Some("registerResponse"));
    let registered=opened(&registered[32..]);
    for id in detail_ids {assert!(iid(registered.get("values").unwrap(),id).and_then(Value::as_str).is_some(),"each native detail must receive its initial String on the encrypted lane");}
    assert!(registered.get("errors").is_none(),"all ten requested native values are available");
    normal.write_all(&normal_cipher.encrypt(&package(ASYNC, COMMAND, 0, &request("writeRequest", Value::Dict(vec![(Value::Int(1538), Value::Int(99))]))).unwrap()).unwrap()).await.unwrap();
    let written = receive(&mut normal, &mut normal_cipher).await;
    assert_eq!(opened(&written[32..]).get("command").and_then(Value::as_str), Some("writeResponse"));
    let written=opened(&written[32..]);
    assert!(written.get("errors").unwrap().as_dict().unwrap().contains(&(Value::Int(1538),Value::Int(-6727))),"phone cannot write a sensor reading");
    let now=feed::now_ms();
    feed.apply(f50_core::vehicle::Update::Charge{soc_pct:Some(f50_core::vehicle::Reading{value:68.0,received_ms:now,sample_received_ms:now,sampled_ms:Some(now),sampled_time_trusted:true}),range_km:None,charging:None});
    let updated = receive(&mut high, &mut high_cipher).await;
    let updated = opened(&updated[32..]);
    assert_eq!(updated.get("command").and_then(Value::as_str), Some("updateNotify"));
    assert!(updated.get("values").unwrap().as_dict().unwrap().contains(&(Value::Int(1538), Value::Int(68))));
    feed.status(true,false,"disconnected");
    loop {
        let history=opened(&receive(&mut high,&mut high_cipher).await[32..]);
        if history.get("values").and_then(|v|iid(v,8195)).and_then(Value::as_str).is_some_and(|s|s.contains("车辆未连接")) {break;}
    }
    high.write_all(&high_cipher.encrypt(&package(ASYNC, COMMAND, 0, &request("readRequest",Value::Array(vec![Value::Int(1538)]))).unwrap()).unwrap()).await.unwrap();
    let retained=receive(&mut high,&mut high_cipher).await;
    assert_eq!(iid(opened(&retained[32..]).get("values").unwrap(),1538),Some(&Value::Int(68)));
    // Opening and revisiting climate without a vehicle must preserve both encrypted
    // channels, reject writes, and recover from an unavailable -> fresh -> lost feed.
    let climate_ids = [514, 519, 520, 533, 534];
    for command in ["registerRequest", "readRequest"] {
        let body = request(command, Value::Array(climate_ids.map(Value::Int).to_vec()));
        high.write_all(&high_cipher.encrypt(&package(ASYNC, COMMAND, 0, &body).unwrap()).unwrap()).await.unwrap();
        let reply = opened(&receive(&mut high, &mut high_cipher).await[32..]);
        for id in climate_ids { assert!(iid(reply.get("values").unwrap(), id).is_some(), "control {id} remains usable offline"); }
    }
    normal.write_all(&normal_cipher.encrypt(&package(ASYNC, COMMAND, 0,
        &request("writeRequest", Value::Dict(vec![(Value::Int(514), Value::Bool(true))]))).unwrap()).unwrap()).await.unwrap();
    let refused = opened(&receive(&mut normal, &mut normal_cipher).await[32..]);
    assert_eq!(iid(refused.get("errors").unwrap(), 514), Some(&Value::Int(-6727)));
    for fresh in [true, false, true] {
        if fresh { climate_reading(&feed); } else { feed.reset_climate(); }
        probe.refresh().unwrap();
        let body = request("readRequest",Value::Array(climate_ids.map(Value::Int).to_vec()));
        high.write_all(&high_cipher.encrypt(&package(ASYNC,COMMAND,0,&body).unwrap()).unwrap()).await.unwrap();
        let update = loop {
            let reply=opened(&receive(&mut high,&mut high_cipher).await[32..]);
            if reply.get("command").and_then(Value::as_str)==Some("readResponse") {break reply;}
        };
        assert_eq!(iid(update.get("values").unwrap(), 520), Some(&Value::Real(21.0)));
        for id in [519, 533] {
            assert_eq!(iid(update.get("values").unwrap(), id), Some(&Value::Bool(true)));
        }
        assert_eq!(feed.climate().current().is_some(),fresh);
    }
    assert_eq!(hub.ultra_observation()["channels"], serde_json::json!([true, true]));
    hub.reset();
    assert_eq!(hub.ultra_observation()["channels"], serde_json::json!([false, false]), "a stopped phone session cannot retain its Ultra channels");
    let next = Probe::new();
    hub.set_ultra_probe(Some(&next));
    tasks.abort_all();
    tokio::time::timeout(Duration::from_secs(2), async { while let Some(result) = tasks.join_next().await { assert!(result.unwrap_err().is_cancelled()); } }).await.unwrap();
    assert!(probe.outgoing.lock().unwrap().is_empty(), "cancelled channels must be released even while the phone sockets remain open");
    assert_eq!(hub.ultra_observation()["channels"], serde_json::json!([false, false]), "late cleanup belongs to the old phone session");
    drop(high); drop(normal);
}

#[tokio::test]
async fn normal_only_lane_keeps_values_and_reports_disconnection_and_recovery(){
    let feed=feed::Feed::new();feed.status(true,true,"reading");let probe=Probe::with_feed(feed.clone());
    let shared=[31;32];let seed=44;let salt=format!("DataStream-Salt{seed}");
    let read=derive(&shared,salt.as_bytes(),b"DataStream-Input-Encryption-Key").unwrap();
    let write=derive(&shared,salt.as_bytes(),b"DataStream-Output-Encryption-Key").unwrap();
    let listener=TcpListener::bind("127.0.0.1:0").await.unwrap();let addr=listener.local_addr().unwrap();
    let task=tokio::spawn(stream(listener,addr.ip(),shared,seed,probe.clone(),1));let mut socket=TcpStream::connect(addr).await.unwrap();let mut cipher=ControlCipher::new(read,write);
    socket.write_all(&cipher.encrypt(&package(ASYNC,COMMAND,0,&request("registerRequest",Value::Array(vec![Value::Int(1538),Value::Int(8195)]))).unwrap()).unwrap()).await.unwrap();
    let registered=receive(&mut socket,&mut cipher).await;assert_eq!(opened(&registered[32..]).get("command").and_then(Value::as_str),Some("registerResponse"));
    for (connected,pct) in [(true,Some(68.0)),(false,None),(true,Some(69.0))]{
        feed.status(true,connected,if connected {"reading"}else{"disconnected"});
        if let Some(value)=pct {let now=feed::now_ms();feed.apply(f50_core::vehicle::Update::Charge{soc_pct:Some(f50_core::vehicle::Reading{value,received_ms:now,sample_received_ms:now,sampled_ms:Some(now),sampled_time_trusted:true}),range_km:None,charging:None});}
        loop {
            let update=opened(&receive(&mut socket,&mut cipher).await[32..]);
            let values=update.get("values").unwrap();
            if let Some(pct)=pct {
                if let Some(value)=iid(values,1538) {assert_eq!(value,&Value::Int(pct as i64));break;}
            } else if iid(values,8195).and_then(Value::as_str).is_some_and(|s|s.contains("车辆未连接")) {break;}
        }
    }
    task.abort();assert!(task.await.unwrap_err().is_cancelled());
}


#[tokio::test]
async fn native_write_on_other_lane_works_with_stale_readings_and_replies_on_its_lane() {
    let feed=feed::Feed::new();climate_reading(&feed);let mut requests=feed.take_climate_requests().unwrap();
    let probe=Probe::with_feed(feed.clone());let shared=[23;32];
    let cipher=|seed|{let salt=format!("DataStream-Salt{seed}");ControlCipher::new(derive(&shared,salt.as_bytes(),b"DataStream-Input-Encryption-Key").unwrap(),derive(&shared,salt.as_bytes(),b"DataStream-Output-Encryption-Key").unwrap())};
    let listener=TcpListener::bind("127.0.0.1:0").await.unwrap();let address=listener.local_addr().unwrap();
    let write_task=tokio::spawn(stream(listener,address.ip(),shared,10,probe.clone(),1));let mut write_socket=TcpStream::connect(address).await.unwrap();let mut write_cipher=cipher(10);
    tokio::time::timeout(Duration::from_secs(1),async{while !probe.connected_channels()[1]{tokio::task::yield_now().await;}}).await.unwrap();
    let snapshot=feed.climate();feed.publish_climate(true,snapshot.state,Some(feed::now_ms()-11_000));
    let listener=TcpListener::bind("127.0.0.1:0").await.unwrap();let address=listener.local_addr().unwrap();
    let read_task=tokio::spawn(stream(listener,address.ip(),shared,9,probe.clone(),0));let mut read_socket=TcpStream::connect(address).await.unwrap();
    let mut read_cipher=cipher(9);
    let read=request("readRequest", Value::Array(vec![Value::Int(520)]));
    read_socket.write_all(&read_cipher.encrypt(&package(ASYNC,COMMAND,0,&read).unwrap()).unwrap()).await.unwrap();
    assert_eq!(opened(&receive(&mut read_socket, &mut read_cipher).await[32..]).get("command").and_then(Value::as_str), Some("readResponse"));
    let body=request("writeRequest",Value::Dict(vec![(Value::Int(520),Value::Real(23.0))]));
    write_socket.write_all(&write_cipher.encrypt(&package(ASYNC,COMMAND,0,&body).unwrap()).unwrap()).await.unwrap();
    let write=tokio::time::timeout(Duration::from_secs(1),requests.recv()).await.unwrap().unwrap();
    assert_eq!(write.command,ClimateCommand::SetTemperature{driver_celsius:Some(23.0),passenger_celsius:None});
    write.reply.send(ClimateReply::Confirmed).unwrap();
    let response=receive(&mut write_socket,&mut write_cipher).await;let response=opened(&response[32..]);
    assert_eq!(response.get("command").and_then(Value::as_str),Some("writeResponse"));
    assert_eq!(iid(response.get("errors").unwrap(),520),Some(&Value::Int(0)));
    drop(write_socket);drop(read_socket);read_task.await.unwrap().unwrap();write_task.await.unwrap().unwrap();
}

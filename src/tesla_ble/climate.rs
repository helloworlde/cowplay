use super::{Result, session::Store, worker::Config};
use f50_core::tesla::{ClimateCommand, ClimateState, Error as ProtocolError};
use std::{io, sync::Arc, time::Duration};
use tokio::sync::watch;

pub(super) struct Report {
    pub(super) result: Result<Option<ClimateState>>,
    pub(super) cleanup_failed: bool,
}
pub(super) async fn run_shared(
    config: Config,
    mut stop: watch::Receiver<bool>,
    command: Option<ClimateCommand>,
    authorized: impl Fn() + Send,
    before_command: impl Fn() -> Result<()> + Send + Sync,
    sending: impl Fn() + Send + Sync,
    acknowledged: impl FnOnce() + Send,
    store: Arc<Store>,
) -> Result<Report> {
    if *stop.borrow() { return Err(io::Error::from(io::ErrorKind::Interrupted).into()); }
    let mut session = store.take_retained(&config.vin).await?.ok_or(super::transport::Failure {
            stage: "vehicle_disconnected",
            cleanup_uncertain: false,
        })?;
    let result = if let Some(command) = command {
        async {
            let mut control_stop = stop.clone();
            let Some(index) = session.authenticate(&config, false, &mut control_stop, &mut stop).await? else {
                return Err(io::Error::from(io::ErrorKind::Interrupted).into());
            };
            authorized();
            let (link, client, _) = session.parts(index);
            send_control(link, client, command, &mut stop, &before_command, &sending).await?;
            acknowledged();
            Ok(None)
        }
        .await
    } else {
        read_state(&mut session, &config, &mut stop, &store, authorized).await
    };
    if matches!(&result, Err(error) if error.downcast_ref::<ProtocolError>() == Some(&ProtocolError::NotAuthorized)) {
        session.forget_driver(&config);
    }
    let retain = *stop.borrow() || match &result {
        Ok(_) => true,
        Err(error) => matches!(error.downcast_ref::<ProtocolError>(),
            Some(ProtocolError::InvalidTemperature | ProtocolError::NotAuthorized | ProtocolError::Resync | ProtocolError::VehicleFault(13 | 25)))
            || error.downcast_ref::<io::Error>().is_some_and(|error| error.kind() == io::ErrorKind::Interrupted)
            || super::worker::vehicle_declined_operation(error.as_ref())
            || super::worker::temporary_read_error(error.as_ref()),
    };
    let cleanup_failed = session.finish(Some(&store), retain).await.is_err();
    Ok(Report { result, cleanup_failed })
}

async fn read_state(
    session: &mut super::session::Session,
    config: &Config,
    stop: &mut watch::Receiver<bool>,
    store: &Store,
    authorized: impl Fn(),
) -> Result<Option<ClimateState>> {
    let mut read_stop = stop.clone();
    let (cancel_io, mut io_stop) = watch::channel(false);
    let read = async {
        if *read_stop.borrow() { return Ok(None); }
        let Some(index) = session.authenticate(config, false, &mut read_stop, &mut io_stop).await? else { return Ok(None); };
        authorized();
        let (link, client, _) = session.parts(index);
        for attempt in 0..2 {
            if *read_stop.borrow() { return Ok(None); }
            if !link.can_reuse() {
                return Err("Tesla BLE incomplete frame before climate read".into());
            }
            let result = tokio::time::timeout(Duration::from_secs(5), async {
                link.send(&client.climate_query()?, &mut io_stop).await?;
                while let Some(packet) = link.receive_until_paused(&mut read_stop, || store.handoff()).await? {
                    if let Some(state) = client.accept_climate_response(&packet)? {
                        return Ok::<_, Box<dyn std::error::Error + Send + Sync>>(Some(state));
                    }
                }
                Ok(None)
            }).await;
            // An Infotainment response carries its request UUID. Retire this read
            // before the next write so a late packet cannot become the write's ACK.
            client.cancel_query();
            let result = result?;
            if attempt == 0 && result.as_ref().err().is_some_and(|error| {
                error.downcast_ref::<ProtocolError>() == Some(&ProtocolError::Resync)
            }) {
                continue;
            }
            return result;
        }
        unreachable!()
    };
    tokio::pin!(read);
    tokio::select! { biased;
        _ = stop.changed() => {
            // A handoff finishes an already-started BLE frame. An explicit stop
            // still cancels I/O immediately and the manager closes the connection.
            if !store.handoff() { let _ = cancel_io.send(true); }
            read.await
        },
        outcome = &mut read => outcome,
    }
}

async fn send_control(
    link: &mut super::transport::Link,
    client: &mut f50_core::tesla::Client,
    command: ClimateCommand,
    stop: &mut watch::Receiver<bool>,
    before_command: &(impl Fn() -> Result<()> + Sync),
    sending: &(impl Fn() + Sync),
) -> Result<()> {
    if *stop.borrow() {
        return Err("Tesla climate cancelled before command".into());
    }
    let message = client.climate_command(command)?;
    let result = async {
        // A control operation is transmitted exactly once, including on resync.
        link.send_checked(&message, stop, before_command, sending).await?;
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                if client.accept_climate_ack(&link.receive(stop).await?)? {
                    return Ok::<_, Box<dyn std::error::Error + Send + Sync>>(());
                }
            }
        }).await?
    }.await;
    client.cancel_query();
    result
}

pub(super) fn failure_reason(error: &(dyn std::error::Error + Send + Sync + 'static)) -> (&'static str, Option<u32>) {
    if let Some(error) = error.downcast_ref::<ProtocolError>() {
        return match error {
            ProtocolError::VehicleFault(code) => ("vehicle_fault", Some(*code)),
            ProtocolError::NotAuthorized => ("not_authorized", None),
            ProtocolError::Authentication => ("authentication_failed", None),
            ProtocolError::Malformed => ("malformed_response", None),
            ProtocolError::InvalidTemperature => ("invalid_temperature", None),
            ProtocolError::Rejected => ("vehicle_rejected", None),
            ProtocolError::Resync => ("session_resync", None),
            ProtocolError::Expired => ("timeout", None),
            _ => ("protocol_error", None),
        };
    }
    if let Some(error) = error.downcast_ref::<super::transport::Failure>() { return (error.stage, None); }
    if error.is::<tokio::time::error::Elapsed>() || error.downcast_ref::<std::io::Error>().is_some_and(|e| e.kind() == std::io::ErrorKind::TimedOut) { return ("timeout", None); }
    if error.is::<zbus::Error>() { return ("dbus_failed", None); }
    ("transport_or_cancelled", None)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn retired_phone_is_checked_before_any_control_fragment_is_written() {
        let (_server, bus, remote) = super::super::gatt::tests::fixture().await;
        let (_stop, mut cancelled) = watch::channel(false);
        let mut link = super::super::transport::Link::using_bus(
            bus, ":1.42".into(), "S0000000000000000C", &mut cancelled,
        ).await.unwrap();
        let (phone, session) = watch::channel(true);
        phone.send_replace(false);
        let guard = || {
            if !f50_server::vehicle::current_phone(&session) {
                return Err("CarPlay 会话已结束".into());
            }
            Ok(())
        };
        let error = link.send_checked(&[1, 2, 3], &mut cancelled, &guard, &|| {
            panic!("retired phone must not start transmission");
        }).await.unwrap_err();
        assert_eq!(error.to_string(), "CarPlay 会话已结束");
        assert!(remote.writes.lock().unwrap().is_empty());
        link.close().await.unwrap();
    }

    #[tokio::test]
    async fn control_without_a_retained_link_does_not_start_discovery() {
        let (_stop, cancelled) = watch::channel(false);
        let config = Config { vin: "SYNTH000000000001".into(), private_key: "unused-test-key".into() };
        let result = run_shared(
            config, cancelled, Some(ClimateCommand::Power { on: true }),
            || panic!("missing link must not authenticate"), || Ok(()),
            || panic!("missing link must not send"), || {}, Arc::new(Store::default()),
        ).await;
        let Err(error) = result else { panic!("missing connection accepted a control"); };
        assert_eq!(failure_reason(error.as_ref()), ("vehicle_disconnected", None));
    }
}

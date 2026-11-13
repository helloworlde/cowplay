use super::{Result, session::Store, worker::Config};
use f50_core::tesla::{ClimateCommand, ClimateState, Error as ProtocolError};
use std::{sync::Arc, time::Duration};
use tokio::sync::watch;

pub(super) struct Reading {
    pub(super) state: Option<ClimateState>,
    pub(super) authorization_lost: bool,
    reusable: bool,
}
pub(super) async fn run_shared(
    config: Config,
    mut stop: watch::Receiver<bool>,
    bus: &str,
    adapter: u16,
    command: Option<ClimateCommand>,
    authorized: impl Fn() + Send,
    before_command: impl Fn() -> Result<()> + Send + Sync,
    acknowledged: impl Fn() + Send,
    authorization_lost: impl Fn() + Send,
    store: Arc<Store>,
) -> Result<Reading> {
    let mut session = store.take(&config, bus, adapter, &mut stop).await?;
    let result = async {
        let index = session.authenticate(&config, false, &mut stop).await?;
        if *stop.borrow() {
            return Err("Tesla climate cancelled before command".into());
        }
        authorized();
        let (link, client, _) = session.parts(index);
        if let Some(command) = command {
            send_control(link, client, command, &mut stop, &before_command).await?;
            acknowledged();
        }
        // A successful ACK is not a measurement. Independently fetch actual state;
        // failed readback keeps the confirmed ACK but leaves the measurement unknown.
        let measured = async {
            for attempt in 0..2 {
                if !link.can_reuse() {
                    return Err("Tesla BLE incomplete frame before climate read".into());
                }
                let result = tokio::time::timeout(Duration::from_secs(5), async {
                    link.send(&client.climate_query()?, &mut stop).await?;
                    loop {
                        if let Some(state) =
                            client.accept_climate_response(&link.receive(&mut stop).await?)?
                        {
                            return Ok::<_, Box<dyn std::error::Error + Send + Sync>>(state);
                        }
                    }
                })
                .await;
                let result = match result {
                    Ok(result) => result,
                    Err(error) => Err(error.into()),
                };
                client.cancel_query();
                if attempt == 0
                    && result.as_ref().err().is_some_and(|e| {
                        e.downcast_ref::<ProtocolError>() == Some(&ProtocolError::Resync)
                    })
                {
                    continue;
                }
                return result;
            }
            unreachable!()
        }
        .await;
        match measured {
            Ok(state) => Ok(Reading {
                state: Some(state),
                authorization_lost: false,
                reusable: true,
            }),
            Err(error) if command.is_some() => {
                let lost = matches!(
                    error.downcast_ref::<ProtocolError>(),
                    Some(ProtocolError::NotAuthorized | ProtocolError::Authentication)
                );
                let reusable = super::worker::temporary_read_error(error.as_ref());
                if lost {
                    authorization_lost();
                }
                Ok(Reading {
                    state: None,
                    authorization_lost: lost,
                    reusable,
                })
            }
            Err(error) => Err(error),
        }
    }
    .await;
    // Failed control/authentication or partial traffic is never a retained session.
    let retain = result.as_ref().is_ok_and(|r| r.reusable);
    session.finish(Some(&store), retain).await?;
    result
}

async fn send_control(
    link: &mut super::transport::Link,
    client: &mut f50_core::tesla::Client,
    command: ClimateCommand,
    stop: &mut watch::Receiver<bool>,
    before_command: &(impl Fn() -> Result<()> + Sync),
) -> Result<()> {
    if *stop.borrow() {
        return Err("Tesla climate cancelled before command".into());
    }
    before_command()?;
    // A control operation is transmitted exactly once, including on resync.
    link.send_checked(&client.climate_command(command)?, stop, before_command)
        .await?;
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if client.accept_climate_ack(&link.receive(stop).await?)? {
                return Ok::<_, Box<dyn std::error::Error + Send + Sync>>(());
            }
        }
    })
    .await?
}
#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn expired_measurement_is_rechecked_before_any_control_fragment_is_written() {
        let (_server, bus, remote) = super::super::gatt::tests::fixture().await;
        let (_stop, mut cancelled) = watch::channel(false);
        let mut link = super::super::transport::Link::using_bus(
            bus,
            ":1.42".into(),
            "S0000000000000000C",
            &mut cancelled,
        )
        .await
        .unwrap();
        let mut client = f50_core::tesla::Client::new(
            "SYNTH000000000001",
            f50_core::tesla::Identity::generate(),
        )
        .unwrap();
        let sampled = f50_server::vehicle::now_ms().saturating_sub(31_000);
        let state = ClimateState {
            sampled_ms: Some(sampled),
            min_temp_celsius: Some(15.0),
            max_temp_celsius: Some(28.0),
            ..Default::default()
        };
        let guard = || {
            if state.fresh(sampled, f50_server::vehicle::now_ms()) {
                Ok(())
            } else {
                Err("measurement expired during connection handoff".into())
            }
        };
        let error = send_control(
            &mut link,
            &mut client,
            ClimateCommand::SetTemperature {
                driver_celsius: 21.0,
                passenger_celsius: 22.0,
            },
            &mut cancelled,
            &guard,
        )
        .await
        .unwrap_err();
        assert!(
            error
                .to_string()
                .contains("expired during connection handoff")
        );
        assert!(remote.writes.lock().unwrap().is_empty());
        link.close().await.unwrap();
    }
}

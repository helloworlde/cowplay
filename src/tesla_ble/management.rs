use super::{
    Result,
    worker::{self, Config},
};
use f50_core::tesla::{ClimateCommand, ClimateState, EnrollmentPermission, Identity};
use f50_server::vehicle::{ClimateDispatch, ClimateReply, ClimateRequest, Feed, Snapshot, current_phone, now_ms};
use sha2::{Digest, Sha256};
use std::{
    future::Future,
    path::{Path, PathBuf},
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::sync::{mpsc, oneshot, watch};

const PAIR_WINDOW: Duration = Duration::from_secs(90);
type Job = Pin<Box<dyn Future<Output = Result<Outcome>> + Send>>;
enum Outcome {
    Done,
    #[cfg(test)]
    Climate(Option<ClimateState>),
    ClimateReport(super::climate::Report),
}

#[derive(Clone, PartialEq, Eq, serde::Deserialize, serde::Serialize)]
#[serde(deny_unknown_fields)]
struct Saved {
    vin: String,
    private_key: PathBuf,
    #[serde(default = "enabled_by_default")]
    enabled: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    control_private_key: Option<PathBuf>,
}
fn enabled_by_default() -> bool {
    true
}
impl Saved {
    fn config(&self) -> Config {
        Config {
            vin: self.vin.clone(),
            private_key: self.private_key.clone(),
        }
    }
}

#[derive(Clone, serde::Serialize)]
pub struct Status {
    pub configured: bool,
    pub enabled: bool,
    pub connected: bool,
    pub phase: &'static str,
    pub pairing: &'static str,
    pub pairing_deadline_ms: Option<u64>,
    // Only authenticated vehicle settings explicitly expose this snapshot field.
    #[serde(skip_serializing)]
    pub(crate) vin: Option<String>,
    pub vin_masked: Option<String>,
    pub key_ready: bool,
    pub public_key_fingerprint: Option<String>,
    pub read_only: bool,
    pub permission: &'static str,
    pub climate_authorized: bool,
    pub vehicle: Snapshot,
    pub climate: ClimateStatus,
}
#[derive(Clone, serde::Serialize)]
pub struct ClimateStatus {
    pub authorized: bool,
    pub permission: &'static str,
    pub key_ready: bool,
    pub public_key_fingerprint: Option<String>,
    pub phase: &'static str,
    pub state: Option<ClimateState>,
    pub received_ms: Option<u64>,
    pub fresh: bool,
    pub last_command_status: &'static str,
    pub error_code: Option<&'static str>,
    pub vehicle_fault: Option<u32>,
}
impl Default for ClimateStatus {
    fn default() -> Self {
        Self {
            authorized: false,
            permission: "driver",
            key_ready: false,
            public_key_fingerprint: None,
            phase: "unconfigured",
            state: None,
            received_ms: None,
            fresh: false,
            last_command_status: "idle",
            error_code: None,
            vehicle_fault: None,
        }
    }
}
impl ClimateStatus {
    fn fresh(&self, now: u64) -> bool {
        self.state.as_ref().zip(self.received_ms).is_some_and(|(state, at)| state.fresh(at, now))
    }
    fn clear_reading(&mut self) {
        self.state = None;
        self.received_ms = None;
        self.fresh = false;
    }
}
struct State {
    saved: Option<Saved>,
    phase: Option<&'static str>,
    pairing: &'static str,
    deadline: Option<u64>,
    fingerprint: Option<String>,
    disconnected: bool,
    cleanup_failed: bool,
    climate: ClimateStatus,
}
#[derive(Clone, Copy, Default)]
pub(crate) struct RecoveryIntent {
    disconnected: bool,
    cleanup_failed: bool,
}

pub enum Command {
    Configure { vin: Option<String>, enabled: bool },
    Connect,
    Disconnect,
    Pair,
    Cancel,
    ClimatePair,
    ClimateQuery,
    ClimateCommand(ClimateCommand),
}
struct Request {
    command: Command,
    expected_vin: Option<String>,
    reply: oneshot::Sender<std::result::Result<Status, String>>,
}
#[derive(Clone, Copy, PartialEq)]
enum Operation {
    Poll,
    Pair,
    ClimatePair,
    ClimateQuery,
    ClimateReadback,
    ClimateCommand(ClimateCommand),
}
impl Operation {
    fn uses_driver(self) -> bool {
        matches!(self, Self::ClimatePair | Self::ClimateQuery | Self::ClimateReadback | Self::ClimateCommand(_))
    }

    fn background(self) -> bool {
        matches!(self, Self::Poll | Self::ClimateReadback)
    }

    fn yields_to_write(self) -> bool {
        self.background() || self == Self::ClimateQuery
    }
}
struct Active {
    operation: Operation,
    cancel: watch::Sender<bool>,
    task: Job,
    deadline: Option<tokio::time::Instant>,
}
impl Drop for Active {
    fn drop(&mut self) {
        let _ = self.cancel.send(true);
    }
}

pub struct Manager {
    directory: PathBuf,
    legacy: PathBuf,
    feed: Arc<Feed>,
    state: Mutex<State>,
    sender: mpsc::Sender<Request>,
    receiver: Mutex<Option<mpsc::Receiver<Request>>>,
    sessions: Arc<super::session::Store>,
}
impl Manager {
    pub(crate) fn recovery_intent(&self) -> RecoveryIntent {
        let state = self.state.lock().unwrap();
        RecoveryIntent { disconnected: state.disconnected, cleanup_failed: state.cleanup_failed }
    }
    pub(crate) fn restore_recovery_intent(&self, intent: RecoveryIntent) {
        {
            let mut state = self.state.lock().unwrap();
            state.disconnected = intent.disconnected;
            state.cleanup_failed = intent.cleanup_failed;
        }
        if intent.cleanup_failed { let _ = self.cleanup_error(); }
        else if intent.disconnected { self.phase("disconnected", "idle"); }
    }
    pub fn new(state_dir: &Path, feed: Arc<Feed>) -> Arc<Self> {
        let directory = state_dir.join("tesla");
        let legacy = state_dir.join("tesla-ble.json");
        let loaded = load(&directory.join("config.json"), &legacy);
        let phase = if loaded.is_err() {
            Some("configuration_error")
        } else {
            None
        };
        let saved = loaded.ok().flatten();
        let fingerprint = saved
            .as_ref()
            .and_then(|s| fingerprint(&s.private_key).ok());
        let climate = climate_status(saved.as_ref());
        let (sender, receiver) = mpsc::channel(8);
        Arc::new(Self {
            directory,
            legacy,
            feed,
            state: Mutex::new(State {
                saved,
                phase,
                pairing: "idle",
                deadline: None,
                fingerprint,
                disconnected: false,
                cleanup_failed: false,
                climate,
            }),
            sender,
            receiver: Mutex::new(Some(receiver)),
            sessions: Arc::new(super::session::Store::default()),
        })
    }
    pub fn status(&self) -> Status {
        let s = self.state.lock().unwrap();
        let vehicle = self.feed.snapshot();
        let enabled = s.saved.as_ref().is_some_and(|c| c.enabled);
        let mut climate = s.climate.clone();
        climate.fresh = vehicle.connected && climate.fresh(now_ms());
        if !climate.fresh && climate.state.is_some() && climate.phase == "ready" {
            climate.phase = "stale";
        }
        Status {
            configured: s.saved.is_some(),
            enabled,
            connected: vehicle.connected,
            phase: s.phase.unwrap_or(vehicle.phase),
            pairing: s.pairing,
            pairing_deadline_ms: s.deadline,
            vin: s.saved.as_ref().map(|c| c.vin.clone()),
            vin_masked: s
                .saved
                .as_ref()
                .map(|c| format!("{}••••••••••{}", &c.vin[..3], &c.vin[13..])),
            key_ready: s.fingerprint.is_some(),
            public_key_fingerprint: s.fingerprint.clone(),
            read_only: !climate.authorized,
            permission: "vehicle_monitor",
            climate_authorized: climate.authorized,
            vehicle,
            climate,
        }
    }
    pub async fn command(&self, command: Command) -> std::result::Result<Status, String> {
        self.submit(command, None).await
    }
    pub(crate) async fn climate_command(
        &self,
        command: ClimateCommand,
        expected_vin: Option<String>,
    ) -> std::result::Result<Status, String> {
        self.submit(Command::ClimateCommand(command), expected_vin).await
    }
    async fn submit(
        &self,
        command: Command,
        expected_vin: Option<String>,
    ) -> std::result::Result<Status, String> {
        if let Command::Configure { vin: Some(vin), .. } = &command {
            validate_vin(vin)?;
        }
        let (reply, result) = oneshot::channel();
        self.sender
            .try_send(Request { command, expected_vin, reply })
            .map_err(|_| "Tesla管理任务繁忙或服务已停止".to_owned())?;
        result.await.map_err(|_| "Tesla管理服务已停止".to_owned())?
    }
    pub async fn run(self: Arc<Self>, bus: String, adapter: u16, stop: watch::Receiver<bool>) {
        let manager = self.clone();
        let sessions = self.sessions.clone();
        self.run_with(stop, move |operation, config, feed, cancel, dispatch| {
            let bus = bus.clone();
            let manager = manager.clone();
            let sessions = sessions.clone();
            Box::pin(async move {
                match operation {
                    Operation::Poll => worker::run_shared_on(config, feed, cancel, &bus, adapter, Some(sessions))
                        .await
                        .map(|_| Outcome::Done),
                    Operation::Pair => {
                        worker::enroll_shared(config, cancel, &bus, adapter, EnrollmentPermission::VehicleMonitor, |_| {}, sessions)
                            .await
                            .map(|_| Outcome::Done)
                    }
                    Operation::ClimatePair => worker::enroll_shared(
                        config,
                        cancel,
                        &bus,
                        adapter,
                        EnrollmentPermission::Driver,
                        |_| {},
                        sessions,
                    )
                    .await
                    .map(|_| Outcome::Done),
                    Operation::ClimateQuery | Operation::ClimateReadback | Operation::ClimateCommand(_) => {
                        let command = match operation {
                            Operation::ClimateCommand(c) => Some(c),
                            _ => None,
                        };
                        super::climate::run_shared(config, cancel, command, || {
                            manager.state.lock().unwrap().climate.authorized = true;
                        }, || {
                            if dispatch.as_ref().is_some_and(|dispatch| !current_phone(&dispatch.phone)) {
                                return Err(std::io::Error::from(std::io::ErrorKind::Interrupted).into());
                            }
                            Ok(())
                        }, || {
                            manager.state.lock().unwrap().climate.last_command_status = "pending";
                            if let Some(dispatch) = &dispatch { dispatch.sent.store(true, std::sync::atomic::Ordering::Release); }
                        }, || {
                            manager.state.lock().unwrap().climate.last_command_status = "confirmed";
                        }, sessions)
                        .await
                        .map(Outcome::ClimateReport)
                    }
                }
            })
        })
        .await;
    }
    async fn run_with(
        self: Arc<Self>,
        mut stop: watch::Receiver<bool>,
        runner: impl Fn(Operation, Config, Arc<Feed>, watch::Receiver<bool>, Option<ClimateDispatch>) -> Job,
    ) {
        let Some(mut requests) = self.receiver.lock().unwrap().take() else {
            return;
        };
        let mut retries = self.feed.retries();
        let Some(mut climate_requests) = self.feed.take_climate_requests() else { return; };
        let mut native: Option<ClimateRequest> = None;
        let mut active = None;
        if !*stop.borrow() { self.resume(&mut active, &runner); }
        loop {
            self.publish_climate();
            if *stop.borrow() {
                break;
            }
            let deadline = active.as_ref().and_then(|a| a.deadline);
            tokio::select! { biased;
                _ = stop.changed() => break,
                request = requests.recv() => {
                    let Some(request) = request else { break };
                    if request.reply.is_closed() { continue; }
                    if let Some(expected) = request.expected_vin {
                        let state = self.state.lock().unwrap();
                        if state.saved.as_ref().is_none_or(|vehicle| vehicle.vin != expected) {
                            let _ = request.reply.send(Err("车辆已变更，请刷新状态后重新确认空调操作".into()));
                            continue;
                        }
                    }
                    let interrupts = matches!(request.command, Command::Configure { .. } | Command::Connect | Command::Disconnect | Command::Pair | Command::Cancel);
                    let was_active = active.is_some();
                    let result = self.apply(request.command, &mut active, &runner).await;
                    if result.is_err() && was_active && active.is_none() {
                        // A rejected change may have already stopped the previous task.
                        // Resume only the configured monitor, respecting manual stop and cleanup failure.
                        native.take();
                        self.resume(&mut active, &runner);
                    } else if result.is_ok() && interrupts { native.take(); }
                    let _ = request.reply.send(result.map(|_| self.status()));
                }
                request = climate_requests.recv(), if active.as_ref().is_none_or(|a| a.operation.yields_to_write()) => {
                    let Some(mut request) = request else { break };
                    if !request.valid(self.feed.climate().context)
                        || self.validate_command(&Command::ClimateCommand(request.command)).is_err() {
                        request.not_started();
                        continue;
                    }
                    if self.handoff_active(&mut active).await.is_err() { request.not_started(); continue; }
                    if !request.valid(self.feed.climate().context) {
                        request.not_started();
                        self.resume(&mut active, &runner);
                        continue;
                    }
                    self.start(Operation::ClimateCommand(request.command), &mut active, &runner, request.dispatch.take());
                    if active.is_some() { native = Some(request); } else { request.not_started(); }
                }
                _ = async { match native.as_mut() {
                    Some(request) => { tokio::select! { _ = request.reply.closed() => {}, _ = request.phone.changed() => {} } },
                    None => std::future::pending().await,
                }} => {
                    native.take();
                    let command_pending = active.as_ref().is_some_and(|a| matches!(a.operation, Operation::ClimateCommand(_)));
                    if self.stop_active(&mut active).await.is_ok() {
                        let mut s = self.state.lock().unwrap();
                        if command_pending && s.climate.last_command_status == "pending" { s.climate.last_command_status = "unconfirmed"; }
                        s.climate.phase = "cancelled";
                        s.climate.clear_reading();
                        drop(s); self.resume(&mut active, &runner);
                    }
                }
                _ = retries.changed() => {
                    let allowed = { let s = self.state.lock().unwrap(); !s.disconnected && !s.cleanup_failed && active.as_ref().is_none_or(|a| a.operation == Operation::Poll) };
                    if allowed && self.stop_active(&mut active).await.is_ok() {
                        if self.close_session().await.is_err() { continue; }
                        self.reload();
                        self.start(Operation::Poll, &mut active, &runner, None);
                    }
                }
                _ = async { match deadline { Some(d) => tokio::time::sleep_until(d).await, None => std::future::pending().await } } => {
                    let operation = active.as_ref().unwrap().operation;
                    if self.stop_active(&mut active).await.is_ok() {
                        if matches!(operation, Operation::Pair) { self.phase("pairing_timeout", "failed"); }
                        else {
                            self.climate_finished(operation, Err(std::io::Error::from(std::io::ErrorKind::TimedOut).into()));
                            self.resume(&mut active, &runner);
                        }
                    }
                    if let Some(request) = native.take() {
                        self.reply_native(request);
                    }
                }
                result = async { match active.as_mut() { Some(a) => (&mut a.task).await, None => std::future::pending().await } } => {
                    let operation = active.take().unwrap().operation;
                    let confirmed = result.is_ok();
                    let completed = self.completed(operation, result);
                    let readback = matches!(operation, Operation::ClimateCommand(_)) && completed.is_ok()
                        && self.state.lock().unwrap().climate.phase == "reading_back";
                    if let Some(request) = native.take() {
                        self.reply_native(request);
                    }
                    if readback && completed.is_ok() && self.sessions.retained() {
                        self.start(Operation::ClimateReadback, &mut active, &runner, None);
                    } else if (operation == Operation::Pair && confirmed) || operation.uses_driver() {
                        if readback {
                            let mut s = self.state.lock().unwrap();
                            s.climate.phase = "readback_failed";
                            s.climate.error_code = Some("vehicle_disconnected");
                        }
                        self.resume(&mut active, &runner);
                    }
                }
            }
        }
        native.take();
        let _ = self.stop_active(&mut active).await;
        let _ = self.close_session().await;
        self.feed.reset_climate();
        if !self.state.lock().unwrap().cleanup_failed {
            self.phase("stopped", "idle");
        }
    }
    fn publish_climate(&self) {
        let s = self.state.lock().unwrap();
        let driver_ready = s.saved.as_ref().is_some_and(|c| c.enabled) && !s.disconnected && !s.cleanup_failed && s.climate.key_ready;
        self.feed.publish_climate(driver_ready, s.climate.state, s.climate.received_ms);
    }
    fn reply_native(&self, request: ClimateRequest) {
        self.publish_climate();
        let climate = self.feed.climate();
        let reply = if request.valid(climate.context) {
            match self.state.lock().unwrap().climate.last_command_status {
                "not_sent" => ClimateReply::NotSent,
                "rejected" => ClimateReply::Rejected,
                "confirmed" => ClimateReply::Confirmed,
                _ => ClimateReply::Unconfirmed,
            }
        } else {
            ClimateReply::Unconfirmed
        };
        let _ = request.reply.send(reply);
    }
    fn reload(&self) {
        match load(&self.directory.join("config.json"), &self.legacy) {
            Ok(saved) => {
                let fingerprint = saved
                    .as_ref()
                    .and_then(|s| fingerprint(&s.private_key).ok());
                let climate = climate_status(saved.as_ref());
                let mut s = self.state.lock().unwrap();
                let changed = match (&s.saved, &saved) {
                    (Some(old), Some(new)) => {
                        old.vin != new.vin
                            || old.private_key != new.private_key
                            || old.control_private_key != new.control_private_key
                    }
                    _ => true,
                };
                if changed
                    || s.climate.public_key_fingerprint != climate.public_key_fingerprint
                    || !saved.as_ref().is_some_and(|c| c.enabled)
                {
                    s.climate = climate;
                    self.feed.reset_climate();
                    if changed { self.feed.reset(); }
                }
                s.saved = saved;
                s.fingerprint = fingerprint;
                s.phase = None;
            }
            Err(_) => {
                self.feed.reset_climate();
                {
                    let mut s = self.state.lock().unwrap();
                    s.saved = None;
                    s.fingerprint = None;
                    s.climate = ClimateStatus::default();
                }
                self.feed.reset();
                self.phase("configuration_error", "idle");
            }
        }
    }
    fn start(
        &self,
        operation: Operation,
        active: &mut Option<Active>,
        runner: &impl Fn(Operation, Config, Arc<Feed>, watch::Receiver<bool>, Option<ClimateDispatch>) -> Job,
        dispatch: Option<ClimateDispatch>,
    ) {
        let mut s = self.state.lock().unwrap();
        if s.cleanup_failed {
            return;
        }
        let Some(saved) = s.saved.clone() else {
            s.phase = Some(if s.phase == Some("configuration_error") {
                "configuration_error"
            } else {
                "unconfigured"
            });
            self.feed.status(false, false, s.phase.unwrap());
            return;
        };
        if !saved.enabled {
            s.phase = Some("disabled");
            self.feed.status(false, false, "disabled");
            return;
        }
        let climate = operation.uses_driver();
        if if climate {
            !s.climate.key_ready
        } else {
            s.fingerprint.is_none()
        } {
            s.phase = Some("configuration_error");
            self.feed.status(true, false, "configuration_error");
            return;
        }
        let retained = self.sessions.retained();
        if !retained { self.feed.invalidate(); }
        let pairing = matches!(operation, Operation::Pair | Operation::ClimatePair);
        s.phase = pairing.then_some("pairing");
        s.deadline = pairing.then(|| now_ms().saturating_add(PAIR_WINDOW.as_millis() as u64));
        if pairing {
            s.pairing = "pairing";
        }
        if climate {
            s.climate.error_code = None;
            s.climate.vehicle_fault = None;
            s.climate.phase = match operation {
                Operation::ClimatePair => "pairing",
                Operation::ClimateQuery => "querying",
                Operation::ClimateReadback => "reading_back",
                _ => "command_pending",
            };
            if operation != Operation::ClimateReadback { s.phase = Some(s.climate.phase); }
            if operation == Operation::ClimatePair { s.climate.authorized = false; }
            if matches!(operation, Operation::ClimateCommand(_)) {
                s.climate.last_command_status = "not_sent";
            }
        }
        if !retained { self.feed.status(true, false, if pairing { "pairing" } else { "connecting" }); }
        let (cancel, receiver) = watch::channel(false);
        let mut config = saved.config();
        if climate {
            config.private_key = saved.control_private_key.unwrap();
        }
        let deadline = if pairing {
            Some(PAIR_WINDOW)
        } else if climate {
            Some(Duration::from_secs(40))
        } else {
            None
        };
        *active = Some(Active {
            operation,
            cancel,
            task: runner(operation, config, self.feed.clone(), receiver, dispatch),
            deadline: deadline.map(|d| tokio::time::Instant::now() + d),
        });
    }
    pub(crate) async fn close_session(&self) -> std::result::Result<(), String> {
        if self.sessions.close().await.is_err() { return self.cleanup_error(); }
        Ok(())
    }
    async fn handoff_active(&self, active: &mut Option<Active>) -> std::result::Result<(), String> {
        self.sessions.set_handoff(true);
        let result = self.stop_active(active).await;
        self.sessions.set_handoff(false);
        result
    }
    async fn stop_active(&self, active: &mut Option<Active>) -> std::result::Result<(), String> {
        if let Some(mut active) = active.take() {
            let _ = active.cancel.send(true);
            let result = (&mut active.task).await;
            if self.uncertain(&result) {
                return self.cleanup_error();
            }
            if matches!(&result, Ok(Outcome::ClimateReport(report)) if report.cleanup_failed) {
                return self.completed(active.operation, result);
            }
        }
        Ok(())
    }
    fn uncertain(&self, result: &Result<Outcome>) -> bool {
        self.feed.snapshot().phase == "cleanup_failed"
            || result
                .as_ref()
                .err()
                .and_then(|e| e.downcast_ref::<super::transport::Failure>())
                .is_some_and(|e| e.cleanup_uncertain)
    }
    pub(crate) fn cleanup_error(&self) -> std::result::Result<(), String> {
        {
            let mut s=self.state.lock().unwrap();
            s.cleanup_failed=true;
            s.climate.authorized=false;
            s.climate.error_code=Some("cleanup_failed");
            s.climate.clear_reading();
            s.climate.phase="failed";
            if s.climate.last_command_status=="pending" {s.climate.last_command_status="unconfirmed";}
        }
        self.publish_climate();
        self.phase("cleanup_failed", "failed");
        Err("Tesla连接清理未确认；已停止后续连接，请检查服务状态".into())
    }
    fn completed(&self, operation: Operation, result: Result<Outcome>) -> std::result::Result<(), String> {
        if self.uncertain(&result) {
            return self.cleanup_error();
        }
        if operation == Operation::Pair {
            if result.is_ok() {
                self.phase("pairing_succeeded", "succeeded");
            } else {
                self.phase("pairing_failed", "failed");
            }
        } else if operation.uses_driver() {
            let (result, cleanup_failed) = match result {
                Ok(Outcome::ClimateReport(report)) => (report.result, report.cleanup_failed),
                #[cfg(test)]
                Ok(Outcome::Climate(state)) => (Ok(state), false),
                Ok(Outcome::Done) => (Ok(None), false),
                Err(error) => (Err(error), false),
            };
            self.climate_finished(operation, result);
            if cleanup_failed { return self.cleanup_error(); }
        } else if self.feed.snapshot().phase == "connecting" {
            self.phase("configuration_error", "idle");
        }
        Ok(())
    }
    fn climate_finished(&self, operation: Operation, result: Result<Option<ClimateState>>) {
        use f50_core::tesla::Error as ProtocolError;
        let mut s = self.state.lock().unwrap();
        s.deadline = None;
        let success = result.is_ok();
        s.climate.phase = if success { "ready" } else { "failed" };
        if let Err(error) = &result {
            let (code, fault) = super::climate::failure_reason(error.as_ref());
            s.climate.error_code = Some(code);
            s.climate.vehicle_fault = fault;
            let protocol = error.downcast_ref::<ProtocolError>();
            if matches!(protocol, Some(ProtocolError::NotAuthorized | ProtocolError::Authentication)) {
                s.climate.authorized = false;
            }
            if operation == Operation::ClimateReadback {
                s.climate.phase = "readback_failed";
            } else if fault == Some(7) {
                s.climate.phase = "insufficient_privileges";
            } else if operation == Operation::ClimateQuery {
                s.climate.phase = "query_failed";
            }
            let rejected = matches!(protocol, Some(ProtocolError::Rejected | ProtocolError::NotAuthorized))
                || fault.is_some_and(|n| n != 0 && n != 25);
            if matches!(operation, Operation::ClimateCommand(_)) && rejected && s.climate.last_command_status == "pending" {
                s.climate.last_command_status = "rejected";
            }
        } else {
            s.climate.authorized = true;
            s.climate.error_code = None;
            s.climate.vehicle_fault = None;
        }
        match operation {
            Operation::ClimatePair => {
                s.climate.authorized = success;
                s.pairing = if success { "succeeded" } else { "failed" };
            }
            Operation::ClimateCommand(_) => {
                s.climate.last_command_status = if success || s.climate.last_command_status == "confirmed" { "confirmed" }
                    else if matches!(s.climate.last_command_status, "not_sent" | "rejected") { s.climate.last_command_status }
                    else { "unconfirmed" };
            }
            Operation::ClimateQuery | Operation::ClimateReadback => {}
            _ => return,
        }
        if let Ok(Some(state)) = result {
            s.climate.state = Some(state);
            s.climate.received_ms = Some(now_ms());
        } else if operation != Operation::ClimatePair {
            s.climate.clear_reading();
            if success && matches!(operation, Operation::ClimateCommand(_)) {
                s.climate.phase = "reading_back";
            }
        }
    }
    fn resume(
        &self,
        active: &mut Option<Active>,
        runner: &impl Fn(Operation, Config, Arc<Feed>, watch::Receiver<bool>, Option<ClimateDispatch>) -> Job,
    ) {
        let s = self.state.lock().unwrap();
        let resume = !s.disconnected && !s.cleanup_failed;
        drop(s);
        if resume {
            self.start(Operation::Poll, active, runner, None);
        } else if !self.state.lock().unwrap().cleanup_failed {
            self.phase("disconnected", "idle");
        }
    }
    fn phase(&self, phase: &'static str, pairing: &'static str) {
        let enabled = {
            let mut s = self.state.lock().unwrap();
            s.phase = Some(phase);
            s.pairing = pairing;
            s.deadline = None;
            s.saved.as_ref().is_some_and(|c| c.enabled)
        };
        self.feed.status(enabled, false, phase);
    }
    async fn apply(
        &self,
        command: Command,
        active: &mut Option<Active>,
        runner: &impl Fn(Operation, Config, Arc<Feed>, watch::Receiver<bool>, Option<ClimateDispatch>) -> Job,
    ) -> std::result::Result<(), String> {
        if self.state.lock().unwrap().cleanup_failed {
            return Err("Tesla连接清理未确认；请检查服务状态".into());
        }
        let operation = active.as_ref().map(|a| a.operation);
        let same_configuration = if matches!(command, Command::Connect) {
            let current = self.state.lock().unwrap();
            load(&self.directory.join("config.json"), &self.legacy).ok().flatten().as_ref() == current.saved.as_ref()
                && current.saved.as_ref().is_some_and(|s| fingerprint(&s.private_key).ok() == current.fingerprint)
                && climate_status(current.saved.as_ref()).public_key_fingerprint == current.climate.public_key_fingerprint
        } else { false };
        if same_configuration && operation.is_some_and(Operation::background) {
            let vehicle = self.feed.snapshot();
            if vehicle.connected || matches!(vehicle.phase, "connecting" | "authorizing") { return Ok(()); }
        }
        if matches!(command, Command::Cancel) && !operation.is_some_and(|o| o != Operation::Poll) {
            return Ok(());
        }
        let writing = matches!(command, Command::ClimateCommand(_));
        let uses_link = writing || matches!(command, Command::ClimateQuery);
        if (uses_link || matches!(command, Command::ClimatePair))
            && operation.is_some_and(|op| !(op.background() || writing && op.yields_to_write())) {
            return Err("Tesla任务正在进行；请等待完成或先取消".into());
        }
        self.validate_command(&command)?;
        if uses_link {
            self.handoff_active(active).await?;
        } else {
            self.stop_active(active).await?;
            self.close_session().await?;
        }
        if matches!(command, Command::Configure { .. } | Command::Connect | Command::Disconnect | Command::Pair | Command::Cancel | Command::ClimatePair) {
            self.feed.reset_climate();
        }
        if let Some(previous) = operation.filter(|o| *o != Operation::Poll) {
            let mut s = self.state.lock().unwrap();
            if matches!(previous, Operation::Pair | Operation::ClimatePair) {
                s.pairing = "cancelled";
                s.deadline = None;
            }
            if previous != Operation::Pair { s.climate.phase = "cancelled"; }
            if matches!(previous, Operation::ClimateCommand(_)) {
                if s.climate.last_command_status == "pending" { s.climate.last_command_status = "unconfirmed"; }
                s.climate.clear_reading();
            }
        }
        match command {
            Command::Configure { vin, enabled } => {
                let vin = vin
                    .or_else(|| {
                        self.state
                            .lock()
                            .unwrap()
                            .saved
                            .as_ref()
                            .map(|s| s.vin.clone())
                    })
                    .ok_or("首次配置Tesla车辆需要完整VIN")?;
                validate_vin(&vin)?;
                private_directory(&self.directory)?;
                let current = self.state.lock().unwrap().saved.clone();
                let same_vehicle = current.as_ref().is_some_and(|s|s.vin==vin);
                let previous = current.filter(|s| s.vin == vin).map(|s| s.private_key);
                let key = previous.clone().unwrap_or_else(|| {
                    self.directory
                        .join(format!("{}.pk8", hex(&Sha256::digest(vin.as_bytes()))))
                });
                if previous.is_none() && !key.exists() {
                    worker::keygen(&key)
                        .map_err(|_| "Tesla身份保存失败；已有身份未改动".to_owned())?;
                }
                let fingerprint = fingerprint(&key)
                    .map_err(|_| "Tesla身份无效或权限不安全；已有身份未改动".to_owned())?;
                let control_key = self
                    .state
                    .lock()
                    .unwrap()
                    .saved
                    .as_ref()
                    .filter(|s| s.vin == vin)
                    .and_then(|s| s.control_private_key.clone())
                    .or_else(|| {
                        let path = self.directory.join(format!(
                            "{}.driver.pk8",
                            hex(&Sha256::digest(vin.as_bytes()))
                        ));
                        path.exists().then_some(path)
                    });
                let saved = Saved {
                    vin,
                    private_key: key,
                    enabled,
                    control_private_key: control_key,
                };
                let bytes =
                    serde_json::to_vec(&saved).map_err(|_| "Tesla配置编码失败".to_owned())?;
                f50_server::settings::write_private(&self.directory.join("config.json"), &bytes)
                    .map_err(|_| "Tesla配置保存失败".to_owned())?;
                {
                    let mut s = self.state.lock().unwrap();
                    s.climate = climate_status(Some(&saved));
                    s.saved = Some(saved);
                    s.fingerprint = Some(fingerprint);
                    s.disconnected = false;
                    s.phase = None;
                    s.pairing = "idle";
                    s.deadline = None;
                }
                if same_vehicle { self.feed.invalidate(); } else { self.feed.reset(); }
                self.start(Operation::Poll, active, runner, None);
            }
            Command::Connect => {
                self.reload();
                {
                    let mut s = self.state.lock().unwrap();
                    if !s.saved.as_ref().is_some_and(|c| c.enabled) {
                        return Err("请先配置并启用Tesla车辆".into());
                    }
                    s.disconnected = false;
                }
                self.start(Operation::Poll, active, runner, None);
            }
            Command::Disconnect => {
                let mut s = self.state.lock().unwrap();
                s.disconnected = true;
                s.climate.clear_reading();
                s.climate.phase = "disconnected";
                drop(s);
                self.phase("disconnected", "idle");
            }
            Command::Pair => {
                if !self
                    .state
                    .lock()
                    .unwrap()
                    .saved
                    .as_ref()
                    .is_some_and(|c| c.enabled)
                {
                    return Err("请先配置并启用Tesla车辆".into());
                }
                self.state.lock().unwrap().disconnected = false;
                self.start(Operation::Pair, active, runner, None);
            }
            Command::Cancel => {
                if operation == Some(Operation::Pair) {
                    self.state.lock().unwrap().disconnected = true;
                    self.phase("pairing_cancelled", "cancelled");
                } else {
                    self.resume(active, runner);
                }
            }
            Command::ClimatePair => {
                private_directory(&self.directory)?;
                let mut saved = self
                    .state
                    .lock()
                    .unwrap()
                    .saved
                    .clone()
                    .ok_or("请先配置Tesla车辆")?;
                let key = saved.control_private_key.clone().unwrap_or_else(|| {
                    self.directory.join(format!(
                        "{}.driver.pk8",
                        hex(&Sha256::digest(saved.vin.as_bytes()))
                    ))
                });
                if saved.control_private_key.is_none() && !key.exists() {
                    worker::keygen(&key).map_err(|_| "Tesla空调身份保存失败")?;
                }
                fingerprint(&key).map_err(|_| "Tesla空调身份无效或权限不安全")?;
                saved.control_private_key = Some(key);
                f50_server::settings::write_private(
                    &self.directory.join("config.json"),
                    &serde_json::to_vec(&saved).map_err(|_| "Tesla配置编码失败")?,
                )
                .map_err(|_| "Tesla空调配置保存失败")?;
                {
                    let mut s = self.state.lock().unwrap();
                    s.climate = climate_status(Some(&saved));
                    s.saved = Some(saved);
                }
                self.start(Operation::ClimatePair, active, runner, None);
            }
            Command::ClimateQuery => self.start(Operation::ClimateQuery, active, runner, None),
            Command::ClimateCommand(command) => {
                self.start(Operation::ClimateCommand(command), active, runner, None)
            }
        }
        Ok(())
    }
    fn validate_command(&self, command: &Command) -> std::result::Result<(), String> {
        if !matches!(
            command,
            Command::ClimatePair | Command::ClimateQuery | Command::ClimateCommand(_)
        ) {
            return Ok(());
        }
        let s = self.state.lock().unwrap();
        if s.cleanup_failed {
            return Err("Tesla连接清理未确认；请检查服务状态".into());
        }
        if !s.saved.as_ref().is_some_and(|c| c.enabled) {
            return Err("请先配置并启用Tesla车辆".into());
        }
        if !matches!(command, Command::ClimatePair) && !s.climate.key_ready {
            return Err("请先显式申请空调所需的Driver权限".into());
        }
        if !matches!(command, Command::ClimatePair) && (s.disconnected || !self.feed.snapshot().connected) {
            return Err(match command {
                Command::ClimateQuery => "车辆未连接，无法读取空调状态",
                _ => "车辆未连接，空调命令未发送",
            }.into());
        }
        Ok(())
    }
}
fn climate_status(saved: Option<&Saved>) -> ClimateStatus {
    let fingerprint = saved
        .and_then(|s| s.control_private_key.as_ref())
        .and_then(|p| fingerprint(p).ok());
    ClimateStatus {
        key_ready: fingerprint.is_some(),
        public_key_fingerprint: fingerprint.clone(),
        phase: if fingerprint.is_some() {
            "authorization_unknown"
        } else {
            "unconfigured"
        },
        ..Default::default()
    }
}
fn validate_vin(vin: &str) -> std::result::Result<(), String> {
    if vin.len() != 17
        || !vin
            .bytes()
            .all(|c| c.is_ascii_digit() || (c.is_ascii_uppercase() && !b"IOQ".contains(&c)))
    {
        return Err("VIN须为17位字母或数字，不含I、O、Q".into());
    }
    Ok(())
}
pub fn load_monitor_config(path: &Path) -> Result<Config> {
    let bytes = f50_server::settings::read(
        path.to_str().ok_or("invalid Tesla configuration path")?,
        4096,
    )?;
    Ok(monitor_configuration(&bytes)?.0)
}
pub(super) fn monitor_configuration(bytes: &[u8]) -> Result<(Config, bool)> {
    let saved: Saved = serde_json::from_slice(bytes)?;
    validate_vin(&saved.vin).map_err(|_| "invalid Tesla VIN")?;
    Ok((saved.config(), saved.enabled))
}
fn load(managed: &Path, legacy: &Path) -> Result<Option<Saved>> {
    let path = if managed.exists() { managed } else { legacy };
    let bytes = match f50_server::settings::read(
        path.to_str().ok_or("invalid configuration path")?,
        4096,
    ) {
        Ok(b) => b,
        Err(_) if !path.exists() => return Ok(None),
        Err(_) => return Err("Tesla configuration unreadable".into()),
    };
    let saved: Saved = serde_json::from_slice(&bytes)?;
    validate_vin(&saved.vin).map_err(|_| "invalid Tesla VIN")?;
    Ok(Some(saved))
}
fn private_directory(path: &Path) -> std::result::Result<(), String> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    match std::fs::DirBuilder::new().mode(0o700).create(path) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return Err("Tesla私有目录创建失败".into()),
    }
    let meta = std::fs::symlink_metadata(path).map_err(|_| "Tesla私有目录不可读取")?;
    if !meta.is_dir() || meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
        return Err("Tesla目录必须为服务用户所有、仅所有者可访问的真实目录".into());
    }
    Ok(())
}
fn fingerprint(path: &Path) -> Result<String> {
    use std::{
        io::Read,
        os::unix::fs::{MetadataExt, OpenOptionsExt},
    };
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() || meta.mode() & 0o077 != 0 || meta.uid() != unsafe { libc::geteuid() } {
        return Err("unsafe Tesla identity permissions".into());
    }
    let mut bytes = zeroize::Zeroizing::new(Vec::new());
    file.take(4097).read_to_end(&mut bytes)?;
    if bytes.len() > 4096 {
        return Err("Tesla identity too large".into());
    }
    Ok(hex(&Sha256::digest(
        Identity::from_pkcs8(&bytes)?.public_key(),
    )))
}
fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests;
#[cfg(test)]
mod browser_tests;

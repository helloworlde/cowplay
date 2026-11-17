//! Temporary, bounded VSP initialization observations. Never log payload values.
use super::livi::opack::{self, Value};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Default)]
pub(super) struct Trace {
    received: AtomicU64,
    sent: AtomicU64,
}

fn detail_bit(value: &Value) -> u64 {
    match value.as_int() {
        Some(id) if (8195..=8259).contains(&id) && (id - 8195) % 8 == 0 => 1 << ((id - 8195) / 8),
        _ => 0,
    }
}

impl Trace {
    pub(super) fn observe(&self, received: bool, lane: u8, bytes: &[u8]) {
        let Some(inner) = opack::decode(bytes).and_then(|v| {
            v.get("pluginData").and_then(Value::as_data).and_then(opack::decode)
        }) else { return; };
        let values = inner.get("values");
        let requested = values.and_then(Value::as_array).unwrap_or(&[]).iter()
            .fold(0, |mask, id| mask | detail_bit(id));
        let entries = values.and_then(Value::as_dict).unwrap_or(&[]);
        let present = entries.iter().fold(0, |mask, (id, _)| mask | detail_bit(id));
        let strings = entries.iter().filter(|(_, v)| v.as_str().is_some())
            .fold(0, |mask, (id, _)| mask | detail_bit(id));
        let errors = inner.get("errors").and_then(Value::as_dict).unwrap_or(&[]).iter()
            .fold(0, |mask, (id, _)| mask | detail_bit(id));
        let fields = requested | present | errors;
        let (command, signature) = match inner.get("command").and_then(Value::as_str) {
            Some("configRequest") => ("configRequest", 1),
            Some("configResponse") => ("configResponse", 1),
            Some("registerRequest") => ("registerRequest", fields << 1),
            Some("registerResponse") => ("registerResponse", fields << 1),
            Some("readRequest") => ("readRequest", fields << 10),
            Some("readResponse") => ("readResponse", fields << 10),
            Some("updateNotify") => ("updateNotify", fields << 19),
            Some("writeRequest") => ("writeRequest", 1 << 28),
            Some("writeResponse") => ("writeResponse", 1 << 28),
            _ => ("other", 1 << 29),
        };
        // Each stage/detail bit is emitted at most once in each direction;
        // first errors remain observable even after a successful registration.
        let signature = signature | (errors << 32);
        let seen = if received { &self.received } else { &self.sent };
        if signature == 0 || seen.fetch_or(signature, Ordering::Relaxed) & signature == signature { return; }
        let count = values.and_then(Value::as_array).map_or(entries.len(), |v| v.len());
        let direction = if received { "rx" } else { "tx" };
        crate::diag_echo!(Info,"ultra","[DEBUG-r40-vsp-20261117] {direction} lane={lane} command={command} bytes={} count={count} detail_requested={requested:03x} detail_values={present:03x} detail_strings={strings:03x} detail_errors={errors:03x}",bytes.len());
    }
}

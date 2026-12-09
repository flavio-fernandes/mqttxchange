//! Application-only diagnostics; dependency packet dumps never reach the sink.
use crate::{cli::CliError, config::plan::Session, mqtt::transport::Message};
use std::sync::atomic::{AtomicUsize, Ordering};
use tracing_subscriber::EnvFilter;

static PAYLOAD_LIMIT: AtomicUsize = AtomicUsize::new(256);

/// Admit application events only, never dependency packet or TLS internals.
#[must_use]
pub fn application_target(meta: &tracing::Metadata<'_>) -> bool {
    meta.target() == "mqttxchange" || meta.target().starts_with("mqttxchange::")
}

/// Construct the CLI filter. Message convenience mode leaves other targets at info.
/// # Errors
/// Invalid filter syntax.
pub fn filter(level: &str, messages: bool) -> Result<EnvFilter, CliError> {
    let text = if messages {
        "info,mqttxchange::messages=debug"
    } else {
        level
    };
    EnvFilter::try_new(text).map_err(|_| CliError::Logging)
}

/// Set the byte cap for explicitly enabled payload tracing (zero hides content).
pub fn set_payload_limit(limit: usize) {
    PAYLOAD_LIMIT.store(limit, Ordering::Relaxed);
}

pub(crate) fn message(session: &Session, rules: &[usize], dir: &str, message: &Message) {
    let event = if dir == "in" {
        "message received; matching rules selected"
    } else {
        "publish accepted by transport"
    };
    if tracing::enabled!(target: "mqttxchange::messages", tracing::Level::TRACE) {
        let end = message
            .payload
            .len()
            .min(PAYLOAD_LIMIT.load(Ordering::Relaxed));
        // Debug formatting escapes newlines/control bytes: one event, one line.
        tracing::trace!(target: "mqttxchange::messages", broker = %session.broker,
            session = %session.key, dir, topic = ?message.topic, bytes = message.payload.len(),
            qos = ?message.qos, retain = message.retain, rules = ?rules,
            payload = ?String::from_utf8_lossy(&message.payload[..end]),
            truncated = end < message.payload.len(), "{event}");
    } else {
        tracing::debug!(target: "mqttxchange::messages", broker = %session.broker,
            session = %session.key, dir, topic = ?message.topic, bytes = message.payload.len(),
            qos = ?message.qos, retain = message.retain, rules = ?rules, "{event}");
    }
}

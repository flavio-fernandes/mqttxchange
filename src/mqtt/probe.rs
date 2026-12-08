//! `--probe`: one CONNECT to every broker entry, classified and timed. The
//! answer to "is my password right?", which offline `--check` cannot give.
use super::{
    failure::{Failure, classify},
    session::{SessionError, connect_options},
};
use crate::config::Snapshot;
use rumqttc::v5::{
    AsyncClient, Event,
    mqttbytes::v5::{ConnectReturnCode, Packet},
};
use std::{fmt::Write as _, time::Duration};
use tokio::time::Instant;

/// Per-broker wait for an accepted CONNACK.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Probe failures that are not a broker's answer.
#[derive(Debug, thiserror::Error)]
pub enum ProbeError {
    /// Invalid local TLS material.
    #[error(transparent)]
    Session(#[from] SessionError),
    /// A probe task panicked or was cancelled.
    #[error("probe task ended unexpectedly")]
    Task,
}

/// Result of one broker's probe. Holds no credential.
#[derive(Debug)]
pub struct Report {
    /// Broker entry name.
    pub broker: String,
    /// `host:port` that was contacted.
    pub endpoint: String,
    /// `Ok` for an accepted CONNACK.
    pub outcome: Result<(), Failure>,
    /// Time from the start of the attempt to its outcome.
    pub latency: Duration,
}

/// Connect to every broker concurrently, each bounded by `timeout`.
///
/// # Errors
/// Local TLS material that cannot be loaded; broker failures are reports.
pub async fn probe(snapshot: &Snapshot, timeout: Duration) -> Result<Vec<Report>, ProbeError> {
    let mut tasks = Vec::new();
    for (index, broker) in snapshot.brokers.iter().enumerate() {
        let endpoint = broker.endpoint();
        let client_id = format!("mqttxprobe-{}-{index}", std::process::id());
        let options = connect_options(broker, &client_id, &endpoint)?;
        let insecure = super::session::insecure(broker);
        let tls = broker.tls.is_some();
        let name = broker.name.clone();
        let endpoint = format!("{}:{}", endpoint.0, endpoint.1);
        tasks.push(tokio::spawn(async move {
            let started = Instant::now();
            let (_client, mut eventloop) = AsyncClient::new(options, 1);
            let outcome = tokio::time::timeout(timeout, async {
                loop {
                    match eventloop.poll().await {
                        Ok(Event::Incoming(Packet::ConnAck(ack))) => {
                            return if ack.code == ConnectReturnCode::Success {
                                Ok(())
                            } else {
                                Err(Failure::Refused)
                            };
                        }
                        Ok(_) => {}
                        Err(error) => return Err(classify(&error, tls)),
                    }
                }
            })
            .await
            .unwrap_or(Err(Failure::Timeout));
            let latency = started.elapsed();
            if insecure && outcome.is_ok() {
                tracing::warn!(broker = %name, "TLS peer verification disabled (insecure_skip_verify); the broker was not authenticated");
            }
            tracing::debug!(broker = %name, result = outcome.err().map_or("success", Failure::label), "probe finished");
            Report {
                broker: name,
                endpoint,
                outcome,
                latency,
            }
        }));
    }
    let mut reports = Vec::with_capacity(tasks.len());
    for task in tasks {
        reports.push(task.await.map_err(|_| ProbeError::Task)?);
    }
    Ok(reports)
}

/// One line per broker plus a summary; never a credential.
#[must_use]
pub fn render(reports: &[Report]) -> String {
    let mut out = String::new();
    for report in reports {
        let result = report.outcome.err().map_or("success", Failure::label);
        let _ = write!(
            out,
            "probe broker={} endpoint={} result={result}",
            report.broker, report.endpoint
        );
        if let Some(reason) = report.outcome.err().and_then(Failure::reason) {
            let _ = write!(out, " reason={reason}");
        }
        let _ = writeln!(out, " latency_ms={}", report.latency.as_millis());
    }
    let ok = reports.iter().filter(|r| r.outcome.is_ok()).count();
    let _ = writeln!(out, "probe: {ok}/{} brokers reachable", reports.len());
    out
}

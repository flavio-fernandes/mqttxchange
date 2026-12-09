//! Capture real routing and session events with one permanent, reloadable filter.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use mqttxchange::{
    config::Snapshot,
    mqtt::{fake::FakeEgress, session::MqttSession, transport::{Egress, Message, Qos}},
    route::router::Router,
};
use std::{io::Write, sync::{Arc, Mutex}, task::{Context, Waker}};
use tracing_subscriber::{layer::SubscriberExt, util::SubscriberInitExt, EnvFilter};

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);
impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> { Ok(()) }
}

#[test]
fn message_levels_and_file_credentials_are_safe() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let secret = format!("generated-{:032x}", rand::random::<u128>());
    let credential = dir.path().join("credential");
    std::fs::write(&credential, &secret).unwrap();
    std::fs::set_permissions(&credential, std::fs::Permissions::from_mode(0o600)).unwrap();
    let brokers = dir.path().join("brokers.yaml");
    let rules = dir.path().join("rules.yaml");
    std::fs::write(&brokers, format!("- name: a\n  host: a.invalid\n  username: '${{MQTTX_USER}}'\n  password: 'file:{}'\n- name: b\n  host: b.invalid\n", credential.display())).unwrap();
    std::fs::write(&rules, "- in: a\n  out: b\n  topic: sensor/#\n").unwrap();
    let config = Snapshot::load_with_env(&brokers, &rules, &|_| Some(secret.clone())).unwrap();
    let capture = Capture::default();
    let writer = capture.clone();
    let (filter, reload) = tracing_subscriber::reload::Layer::new(EnvFilter::new("info"));
    tracing_subscriber::registry().with(filter).with(tracing_subscriber::fmt::layer()
        .with_writer(move || writer.clone()).with_ansi(false).without_time()).init();
    for level in ["off", "error", "warn", "info", "debug", "trace"] {
        reload.reload(mqttxchange::logging::filter(level, false).unwrap()).unwrap();
        capture.0.lock().unwrap().clear();
        let mut router = Router::new(&config, "test", None).unwrap();
        for (i, session) in router.plan().sessions.iter().enumerate() {
            let _session = MqttSession::new(&config.brokers[i], session).unwrap();
        }
        router.connected(0).unwrap();
        router.connected(1).unwrap();
        let message = Message { topic: "sensor/x".into(), payload: b"visible-payload".to_vec(), qos: Qos::AtLeastOnce, retain: false };
        router.receive(0, 1, message).unwrap();
        let mut a = FakeEgress::recording();
        let mut b = FakeEgress::recording();
        router.drive(&mut [&mut a as &mut dyn Egress, &mut b], &mut Context::from_waker(Waker::noop())).unwrap();
        router.dump_stats();
        tracing::debug!(target: "mqttxchange::internal", "internal debug probe");
        let output = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
        assert!(!output.contains(&secret), "credential escaped at {level}");
        assert_eq!(output.contains("message received"), matches!(level, "debug" | "trace"));
        assert_eq!(output.contains("publish accepted"), matches!(level, "debug" | "trace"));
        assert_eq!(output.contains("visible-payload"), level == "trace", "payload contract at {level}");
        for line in output.lines().filter(|l| l.contains("mqttxchange::messages")) {
            for field in ["broker=", "session=", "dir=", "topic=", "bytes=", "qos=", "retain="] {
                assert!(line.contains(field), "missing {field}: {line}");
            }
        }
    }
    reload.reload(mqttxchange::logging::filter("trace", true).unwrap()).unwrap();
    capture.0.lock().unwrap().clear();
    tracing::debug!(target: "mqttxchange::messages", "message-only probe");
    tracing::debug!(target: "mqttxchange::internal", "internal-only probe");
    tracing::info!(target: "mqttxchange::internal", "lifecycle probe");
    tracing::trace!(target: "mqttxchange::messages", "trace-only probe");
    let output = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(output.contains("message-only probe") && output.contains("lifecycle probe"));
    assert!(!output.contains("internal-only probe") && !output.contains("trace-only probe"));
}

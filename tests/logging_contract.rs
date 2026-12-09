//! Capture real routing and session events with one permanent, reloadable filter.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use mqttxchange::{
    config::Snapshot,
    mqtt::{
        fake::FakeEgress,
        session::MqttSession,
        transport::{Egress, Ingress, Message, Qos, TransportError},
    },
    route::router::Router,
};
use std::{
    io::Write,
    sync::{Arc, Mutex},
    task::{Context, Waker},
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tracing_subscriber::{EnvFilter, layer::SubscriberExt, util::SubscriberInitExt};

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);
impl Write for Capture {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(bytes);
        Ok(bytes.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

fn configuration(dir: &std::path::Path, secret: &str) -> Snapshot {
    use std::os::unix::fs::PermissionsExt;
    let credential = dir.join("credential");
    std::fs::write(&credential, secret).unwrap();
    std::fs::set_permissions(&credential, std::fs::Permissions::from_mode(0o600)).unwrap();
    let brokers = dir.join("brokers.yaml");
    let rules = dir.join("rules.yaml");
    std::fs::write(&brokers, format!("- name: a\n  host: a.invalid\n  username: '${{MQTTX_USER}}'\n  password: 'file:{}'\n- name: b\n  host: b.invalid\n", credential.display())).unwrap();
    std::fs::write(&rules, "- in: a\n  out: b\n  topic: sensor/#\n").unwrap();
    Snapshot::load_with_env(&brokers, &rules, &|_| Some(secret.to_owned())).unwrap()
}

fn route(config: &Snapshot, payload: &[u8]) {
    let mut router = Router::new(config, "test", None).unwrap();
    for (i, session) in router.plan().sessions.iter().enumerate() {
        let _session = MqttSession::new(&config.brokers[i], session).unwrap();
    }
    router.connected(0).unwrap();
    router.connected(1).unwrap();
    let message = Message {
        topic: "sensor/x".into(),
        payload: payload.to_vec(),
        qos: Qos::AtLeastOnce,
        retain: false,
    };
    router.receive(0, 1, message).unwrap();
    let mut a = FakeEgress::recording();
    let mut b = FakeEgress::recording();
    router
        .drive(
            &mut [&mut a as &mut dyn Egress, &mut b],
            &mut Context::from_waker(Waker::noop()),
        )
        .unwrap();
    router.dump_stats();
}

async fn reject_wrong_password(config: &Snapshot) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut broker = config.brokers[0].clone();
    broker.host = "127.0.0.1".into();
    let plan = mqttxchange::config::plan::Plan::build(config, "test").unwrap();
    let mut session = plan.sessions[0].clone();
    session.endpoint = (broker.host.clone(), listener.local_addr().unwrap().port());
    let mut transport = MqttSession::new(&broker, &session).unwrap();
    let reject = async {
        let (mut stream, _) = listener.accept().await.unwrap();
        assert_eq!(stream.read_u8().await.unwrap(), 0x10); // MQTT CONNECT
        let mut length = 0usize;
        let mut multiplier = 1;
        loop {
            let byte = stream.read_u8().await.unwrap();
            length += usize::from(byte & 127) * multiplier;
            if byte & 128 == 0 {
                break;
            }
            multiplier *= 128;
        }
        assert!(length < 4096);
        let mut bytes = vec![0; length];
        stream.read_exact(&mut bytes).await.unwrap();
        // Reject deliberately incorrect credentials without logging CONNECT bytes.
        stream
            .write_all(&[0x20, 0x03, 0x00, 0x86, 0x00])
            .await
            .unwrap();
    };
    tokio::time::timeout(std::time::Duration::from_secs(3), async {
        let ((), result) = tokio::join!(
            reject,
            std::future::poll_fn(|cx| transport.poll_receive(cx))
        );
        assert!(matches!(result, Err(TransportError::Disconnected)));
    })
    .await
    .unwrap();
}

#[test]
fn message_levels_and_file_credentials_are_safe() {
    let dir = tempfile::tempdir().unwrap();
    let secret = format!("generated-{:032x}", rand::random::<u128>());
    let config = configuration(dir.path(), &secret);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap();
    let capture = Capture::default();
    let writer = capture.clone();
    let (filter, reload) = tracing_subscriber::reload::Layer::new(EnvFilter::new("info"));
    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::filter::filter_fn(
            mqttxchange::logging::application_target,
        ))
        .with(
            tracing_subscriber::fmt::layer()
                .with_writer(move || writer.clone())
                .with_ansi(false)
                .without_time(),
        )
        .init();
    for level in ["off", "error", "warn", "info", "debug", "trace"] {
        reload
            .reload(mqttxchange::logging::filter(level, false).unwrap())
            .unwrap();
        capture.0.lock().unwrap().clear();
        route(&config, b"visible-payload");
        runtime.block_on(reject_wrong_password(&config));
        tracing::trace!(target: "rumqttc::packet", raw = %secret, "dependency packet");
        let output = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
        assert!(!output.contains(&secret), "credential escaped at {level}");
        assert_eq!(output.contains("MQTT rejected"), level != "off");
        assert_eq!(
            output.contains("message received"),
            matches!(level, "debug" | "trace")
        );
        assert_eq!(
            output.contains("publish accepted"),
            matches!(level, "debug" | "trace")
        );
        assert_eq!(
            output.contains("visible-payload"),
            level == "trace",
            "payload contract at {level}"
        );
        let lines: Vec<_> = output
            .lines()
            .filter(|l| l.contains("mqttxchange::messages"))
            .collect();
        let expected = usize::from(matches!(level, "debug" | "trace")) * 2;
        assert_eq!(lines.len(), expected);
        for line in lines {
            for field in [
                "broker=", "session=", "dir=", "topic=", "bytes=", "qos=", "retain=", "rules=",
            ] {
                assert!(line.contains(field), "missing {field}: {line}");
            }
        }
        assert!(
            !output
                .lines()
                .any(|l| l.starts_with("RULE ") || l.starts_with("TOTAL "))
        );
    }
    mqttxchange::logging::set_payload_limit(3);
    capture.0.lock().unwrap().clear();
    route(&config, b"abc\nnever-log-this-tail");
    let output = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(output.contains("payload=\"abc\"") && output.contains("truncated=true"));
    assert!(!output.contains("never-log-this-tail"));
    reload
        .reload(mqttxchange::logging::filter("trace", true).unwrap())
        .unwrap();
    capture.0.lock().unwrap().clear();
    tracing::debug!(target: "mqttxchange::messages", "message-only probe");
    tracing::debug!(target: "mqttxchange::internal", "internal-only probe");
    tracing::info!(target: "mqttxchange::internal", "lifecycle probe");
    tracing::trace!(target: "mqttxchange::messages", "trace-only probe");
    let output = String::from_utf8(capture.0.lock().unwrap().clone()).unwrap();
    assert!(output.contains("message-only probe") && output.contains("lifecycle probe"));
    assert!(!output.contains("internal-only probe") && !output.contains("trace-only probe"));
}

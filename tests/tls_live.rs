//! TLS against a real `eclipse-mosquitto:2`, with a CA, server and client
//! certificates generated at test time. Opt in with `MQTTX_REQUIRE_LIVE=1`
//! (scripts/live-smoke.sh); otherwise skip without probing a container engine.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use mqttxchange::{
    config::{Snapshot, plan::Plan},
    mqtt::{
        failure::Failure,
        probe::{probe, render},
        runtime::Runtime,
        session::MqttSession,
        transport::{Egress, Ingress, Message, Qos},
    },
};
use std::{
    future::poll_fn,
    path::PathBuf,
    process::{Command, Stdio},
    task::{Context, Poll, Waker},
    time::Duration,
};
use tokio::time::Instant;

#[path = "support/live.rs"]
mod live;
#[path = "support/log_capture.rs"]
mod log_capture;
#[path = "support/pki.rs"]
mod pki;

/// One Mosquitto with a server-TLS listener and a client-certificate listener.
struct Broker {
    engine: String,
    name: String,
    dir: tempfile::TempDir,
    tls_port: u16,
    mtls_port: u16,
    ca: PathBuf,
    wrong_ca: PathBuf,
    client_cert: PathBuf,
    client_key: PathBuf,
}
impl Drop for Broker {
    fn drop(&mut self) {
        let _ = Command::new(&self.engine)
            .args(["stop", "-t", "1", &self.name])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn free_port() -> u16 {
    let reservation = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    reservation.local_addr().unwrap().port()
}

fn broker(test: &str) -> Option<Broker> {
    let engine = live::engine(test)?;
    let dir = tempfile::tempdir().unwrap();
    {
        use std::os::unix::fs::PermissionsExt;
        // Mosquitto drops to its own uid inside the container.
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    let ca = pki::Ca::new("mqttxchange test CA");
    let wrong = pki::Ca::new("mqttxchange unrelated CA");
    let (server_cert, server_key) = ca.leaf("localhost", true);
    let (client_cert, client_key) = ca.leaf("mqttxchange-test-client", false);
    let path = dir.path();
    pki::write(path, "server.pem", &server_cert, 0o644);
    pki::write(path, "server-key.pem", &server_key, 0o644);
    let (tls_port, mtls_port) = (free_port(), free_port());
    let tls = |port: u16, extra: &str| {
        format!(
            "listener {port} 127.0.0.1\ncafile /certs/ca.pem\ncertfile /certs/server.pem\nkeyfile /certs/server-key.pem\n{extra}"
        )
    };
    pki::write(
        path,
        "mosquitto.conf",
        &format!(
            "allow_anonymous true\n{}{}",
            tls(tls_port, ""),
            tls(
                mtls_port,
                "require_certificate true\nuse_identity_as_username true\n"
            )
        ),
        0o644,
    );
    let name = format!("mqttx-tls-{}-{test}", std::process::id());
    let broker = Broker {
        engine: engine.into(),
        name,
        ca: pki::write(path, "ca.pem", &ca.pem, 0o644),
        wrong_ca: pki::write(path, "wrong-ca.pem", &wrong.pem, 0o600),
        client_cert: pki::write(path, "client.pem", &client_cert, 0o600),
        client_key: pki::write(path, "client-key.pem", &client_key, 0o600),
        dir,
        tls_port,
        mtls_port,
    };
    let volume = format!("{}:/certs:Z", broker.dir.path().display());
    let status = Command::new(&broker.engine)
        .args([
            "run",
            "--rm",
            "-d",
            "--name",
            &broker.name,
            "--network",
            "host",
            "-v",
            &volume,
        ])
        .args([
            "docker.io/library/eclipse-mosquitto:2",
            "mosquitto",
            "-c",
            "/certs/mosquitto.conf",
        ])
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert!(status.success(), "could not start mosquitto");
    for port in [tls_port, mtls_port] {
        let started = std::time::Instant::now();
        while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
            assert!(
                started.elapsed() < Duration::from_secs(20),
                "mosquitto TLS listener {port} never opened"
            );
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    Some(broker)
}

/// Two broker entries (same endpoint) and a rule `in/#` -> `hop/in/#`.
fn snapshot(dir: &std::path::Path, source_tls: &str, destination_tls: &str, port: u16) -> Snapshot {
    let brokers = dir.join("brokers.yaml");
    let rules = dir.join("rules.yaml");
    std::fs::write(
        &brokers,
        format!(
            "brokers:\n- name: source\n  host: localhost\n  port: {port}\n  tls: {source_tls}\n\
             - name: destination\n  host: localhost\n  port: {port}\n  tls: {destination_tls}\n"
        ),
    )
    .unwrap();
    std::fs::write(
        &rules,
        "rules:\n- in: source\n  out: destination\n  topic: in/#\n  topic_prefix: hop/\n",
    )
    .unwrap();
    Snapshot::load(&brokers, &rules).unwrap()
}

fn options(ca: &std::path::Path) -> String {
    format!("{{ca_file: {}}}", ca.display())
}

async fn until(session: &mut MqttSession, condition: impl Fn(&MqttSession) -> bool) {
    tokio::time::timeout(
        Duration::from_secs(15),
        poll_fn(|cx| {
            let _ = session.poll_receive(cx);
            if condition(session) {
                Poll::Ready(())
            } else {
                cx.waker().wake_by_ref();
                Poll::Pending
            }
        }),
    )
    .await
    .unwrap();
}

fn session(config: &Snapshot, instance: &str, broker: &str, extra: Option<&str>) -> MqttSession {
    let mut plan = Plan::build(config, instance).unwrap();
    let index = config
        .brokers
        .iter()
        .position(|b| b.name == broker)
        .unwrap();
    let planned = plan
        .sessions
        .iter_mut()
        .find(|s| s.broker == broker)
        .unwrap();
    if let Some(filter) = extra {
        planned.filters.insert(filter.parse().unwrap());
    }
    MqttSession::new(&config.brokers[index], planned).unwrap()
}

#[tokio::test]
async fn server_tls_message_survives_the_hop() {
    let Some(broker) = broker("server") else {
        return;
    };
    let tls = options(&broker.ca);
    let config = snapshot(broker.dir.path(), &tls, &tls, broker.tls_port);
    let mut receiver = session(&config, "sink", "destination", Some("hop/#"));
    let mut publisher = session(&config, "pub", "source", None);
    let mut bridge = Runtime::new(&config, "bridge").unwrap();
    let bridge_task = tokio::spawn(async move { bridge.run().await.unwrap() });
    until(&mut receiver, MqttSession::ready).await;
    until(&mut publisher, MqttSession::ready).await;
    // Retained first: it reaches the bridge however late its subscription lands.
    for (payload, retain) in [("seed", true), ("live", false)] {
        let outgoing = Message {
            topic: "in/value".into(),
            payload: payload.as_bytes().to_vec(),
            qos: Qos::AtLeastOnce,
            retain,
        };
        let mut cx = Context::from_waker(Waker::noop());
        assert_eq!(
            publisher.poll_publish(&mut cx, &outgoing),
            Poll::Ready(Ok(()))
        );
        let incoming = tokio::time::timeout(
            Duration::from_secs(20),
            poll_fn(|cx| {
                let _ = publisher.poll_receive(cx);
                match receiver.poll_receive(cx) {
                    Poll::Ready(Ok(Some(message))) => Poll::Ready(message),
                    _ => Poll::Pending,
                }
            }),
        )
        .await
        .unwrap();
        assert_eq!(incoming.topic, "hop/in/value");
        assert_eq!(incoming.payload, payload.as_bytes());
        println!(
            "tls server: arrived over TLS topic={} payload={payload} retain={retain}",
            incoming.topic
        );
    }
    bridge_task.abort();
    let reports = probe(&config, Duration::from_secs(10)).await.unwrap();
    print!("{}", render(&reports));
    assert!(reports.iter().all(|r| r.outcome.is_ok()));
    println!("tls server: PASS ca_file trust, message crossed TLS -> bridge -> TLS");
}

#[tokio::test]
async fn mutual_tls_accepts_the_configured_identity() {
    let Some(broker) = broker("mutual") else {
        return;
    };
    let with_identity = format!(
        "{{ca_file: {}, client_cert: {}, client_key: {}}}",
        broker.ca.display(),
        broker.client_cert.display(),
        broker.client_key.display()
    );
    let without = options(&broker.ca);
    let config = snapshot(
        broker.dir.path(),
        &with_identity,
        &without,
        broker.mtls_port,
    );
    let mut source = session(&config, "mtls", "source", None);
    until(&mut source, MqttSession::ready).await;
    println!(
        "tls mutual: session with client certificate connected and subscriptions acknowledged"
    );
    let reports = probe(&config, Duration::from_secs(10)).await.unwrap();
    print!("{}", render(&reports));
    assert_eq!(reports[0].outcome, Ok(()));
    // Proof the listener really requires the certificate: the same CA without it is
    // rejected at once. The server's alert is often lost to the reset that follows
    // it, so the client may only see the connection drop (see ARCHITECTURE.md).
    // That drop surfaces at whichever layer notices first, and all three are the
    // same refusal: a TLS alert we did read (Tls), the reset itself (Network), or
    // the truncated MQTT handshake left behind by the reset (Protocol). Measured
    // against mosquitto with `require_certificate true`, Protocol is what rumqttc
    // reports. Assert the refusal and its speed, not which layer saw it.
    assert!(
        matches!(
            reports[1].outcome,
            Err(Failure::Tls(_) | Failure::Network | Failure::Protocol)
        ),
        "{:?}",
        reports[1].outcome
    );
    assert!(reports[1].latency < Duration::from_secs(5));
    println!(
        "tls mutual: PASS identity accepted; no-certificate client rejected without a timeout"
    );
}

#[tokio::test]
async fn wrong_ca_fails_fast_with_a_named_tls_error() {
    let (capture, _guard) = log_capture::Capture::install();
    let Some(broker) = broker("wrongca") else {
        return;
    };
    let wrong = options(&broker.wrong_ca);
    let config = snapshot(broker.dir.path(), &wrong, &wrong, broker.tls_port);
    let mut source = session(&config, "wrong", "source", None);
    let started = Instant::now();
    until(&mut source, |s| s.bookkeeping().resets >= 1).await;
    let elapsed = started.elapsed();
    assert!(!source.ready());
    assert!(
        elapsed < Duration::from_secs(5),
        "took {elapsed:?}: looks like a timeout"
    );
    // A TLS failure is a *rejection*: src/mqtt/session.rs logs "tls-failure" at error
    // level as "MQTT rejected; ...". "MQTT unavailable" is the info-level line for a
    // first non-rejection failure and is never emitted on this path.
    let lines = capture.lines("MQTT rejected");
    assert_eq!(lines.len(), 1, "{lines:?}");
    println!(
        "tls wrong-ca: {} (after {} ms)",
        lines[0],
        elapsed.as_millis()
    );
    assert!(lines[0].contains("state=\"tls-failure\""), "{}", lines[0]);
    assert!(
        lines[0].contains("reason=\"certificate-unknown-issuer\""),
        "{}",
        lines[0]
    );
    assert!(!lines[0].contains("timeout"));
    let reports = probe(&config, Duration::from_secs(10)).await.unwrap();
    print!("{}", render(&reports));
    assert_eq!(
        reports[0].outcome,
        Err(Failure::Tls("certificate-unknown-issuer"))
    );
    println!("tls wrong-ca: PASS rejected as TLS (unknown issuer), not a timeout");
}

#[tokio::test]
async fn insecure_skip_verify_connects_and_warns_on_every_reconnect() {
    let (capture, _guard) = log_capture::Capture::install();
    let Some(broker) = broker("insecure") else {
        return;
    };
    // Trusted by nothing: only skipping verification can connect.
    let insecure = "{insecure_skip_verify: true}";
    let config = snapshot(broker.dir.path(), insecure, insecure, broker.tls_port);
    let mut source = session(&config, "insecure", "source", None);
    for connect in 1..=3 {
        until(&mut source, MqttSession::ready).await;
        let warnings = capture.lines("TLS peer verification disabled");
        assert_eq!(warnings.len(), connect, "{warnings:?}");
        println!("tls insecure: connect {connect}: {}", warnings[connect - 1]);
        source.reset();
        assert!(!source.ready());
    }
    println!("tls insecure: PASS untrusted broker accepted; WARN logged on each of 3 connects");
}

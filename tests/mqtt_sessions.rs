#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use mqttxchange::{
    config::{Snapshot, plan::Plan},
    mqtt::{
        runtime::Runtime,
        session::MqttSession,
        transport::{Egress, Ingress, Message, Qos},
    },
};
use std::{
    future::poll_fn,
    process::{Command, Stdio},
    task::{Context, Poll, Waker},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

fn snapshot(a: u16, b: u16) -> Snapshot {
    let directory = tempfile::tempdir().unwrap();
    let brokers = directory.path().join("brokers.yaml");
    let rules = directory.path().join("rules.yaml");
    std::fs::write(&brokers, format!("brokers:\n- name: source\n  host: 127.0.0.1\n  port: {a}\n- name: destination\n  host: 127.0.0.1\n  port: {b}\n")).unwrap();
    std::fs::write(
        &rules,
        "rules:\n- in: source\n  out: destination\n  topic: test/#\n",
    )
    .unwrap();
    Snapshot::load(&brokers, &rules).unwrap()
}
fn message(qos: Qos, retain: bool) -> Message {
    Message {
        topic: "test/value".into(),
        payload: b"live-message".to_vec(),
        qos,
        retain,
    }
}
async fn packet(stream: &mut TcpStream) -> (u8, Vec<u8>) {
    let header = stream.read_u8().await.unwrap();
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
    let mut payload = vec![0; length];
    stream.read_exact(&mut payload).await.unwrap();
    (header, payload)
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

fn assert_subscription_union(subscribe: &[u8]) {
    assert_eq!(subscribe[2], 0, "no subscription properties");
    let mut rest = &subscribe[3..];
    let mut paths = Vec::new();
    while !rest.is_empty() {
        let length = usize::from(u16::from_be_bytes([rest[0], rest[1]]));
        paths.push(std::str::from_utf8(&rest[2..2 + length]).unwrap());
        assert_eq!(rest[2 + length], 0x0a, "QoS2 plus retain-as-published");
        rest = &rest[3 + length..];
    }
    assert_eq!(paths, ["other/+", "test/#"]);
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // One end-to-end assertion sequence across 50 generations.
async fn fifty_reconnects_clear_populated_real_client_and_subscribe_before_drain() {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let config = snapshot(port, port.wrapping_add(1));
    let mut plan = Plan::build(&config, "reconnect").unwrap();
    let source = plan
        .sessions
        .iter_mut()
        .find(|s| s.broker == "source")
        .unwrap();
    source.filters.insert("other/+".parse().unwrap());
    let mut session = MqttSession::new(&config.brokers[source.broker_index], source).unwrap();
    let (release_tx, mut release_rx) = tokio::sync::mpsc::channel::<()>(1);
    let server = tokio::spawn(async move {
        for cycle in 0..=50 {
            let (mut socket, _) = listener.accept().await.unwrap();
            assert_eq!(packet(&mut socket).await.0, 0x10);
            socket.write_all(&[0x20, 3, 0, 0, 0]).await.unwrap();
            let (header, subscribe) = packet(&mut socket).await;
            assert_eq!(
                header, 0x82,
                "first request must be SUBSCRIBE on cycle {cycle}"
            );
            assert_subscription_union(&subscribe);
            // Hold SUBACK. Caller attempts admission in this phase; any publish
            // appearing here is an ordering regression, not merely a log order.
            release_rx.recv().await.unwrap();
            let mut byte = [0];
            assert!(socket.try_read(&mut byte).is_err(), "publish before SUBACK");
            socket
                .write_all(&[0x90, 5, subscribe[0], subscribe[1], 0, 2, 2])
                .await
                .unwrap();
            if cycle < 50 {
                for _ in 0..16 {
                    assert_eq!(packet(&mut socket).await.0 >> 4, 3);
                }
                // Withhold PUBACK/PUBREC: every outgoing slot is occupied.
                release_rx.recv().await.unwrap();
                if cycle % 2 == 0 {
                    assert_eq!(
                        socket.read(&mut byte).await.unwrap(),
                        0,
                        "reset must close old socket"
                    );
                }
                // Odd cycles drop the peer socket with occupied client state.
            } else {
                let (header, publish) = packet(&mut socket).await;
                assert_eq!((header >> 1) & 3, 1);
                let topic_len = usize::from(u16::from_be_bytes([publish[0], publish[1]]));
                let id = &publish[2 + topic_len..4 + topic_len];
                socket.write_all(&[0x40, 2, id[0], id[1]]).await.unwrap();
                release_rx.recv().await.unwrap();
            }
        }
    });
    for cycle in 0..=50 {
        // Drive until subscribe has actually left the real client. The server
        // waits for our release before acknowledging it.
        for _ in 0..50 {
            let mut cx = Context::from_waker(Waker::noop());
            let _ = session.poll_receive(&mut cx);
            assert!(
                session
                    .poll_publish(&mut cx, &message(Qos::AtLeastOnce, false))
                    .is_pending()
            );
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        release_tx.send(()).await.unwrap();
        until(&mut session, MqttSession::ready).await;
        let fresh = session.bookkeeping();
        assert_eq!(
            (fresh.in_flight, fresh.pending, fresh.admitted),
            (0, 0, 0),
            "fresh rumqttc state after SUBACK, cycle {cycle}"
        );
        let count = if cycle < 50 { 16 } else { 1 };
        for index in 0..count {
            let qos = if index % 2 == 0 {
                Qos::AtLeastOnce
            } else {
                Qos::ExactlyOnce
            };
            let mut cx = Context::from_waker(Waker::noop());
            assert_eq!(
                session.poll_publish(&mut cx, &message(qos, false)),
                Poll::Ready(Ok(()))
            );
        }
        if cycle < 50 {
            until(&mut session, |s| s.bookkeeping().in_flight == 16).await;
            assert_eq!(session.bookkeeping().admitted, 16);
            let mut cx = Context::from_waker(Waker::noop());
            assert!(
                session
                    .poll_publish(&mut cx, &message(Qos::AtLeastOnce, false))
                    .is_pending()
            );
            if cycle % 2 == 0 {
                session.reset();
                release_tx.send(()).await.unwrap();
            } else {
                release_tx.send(()).await.unwrap();
                until(&mut session, |s| s.bookkeeping().resets == cycle + 1).await;
            }
            let state = session.bookkeeping();
            assert_eq!((state.in_flight, state.pending, state.admitted), (0, 0, 0));
            assert_eq!(state.resets, cycle + 1);
            // Advance only retry time; keep socket IO on the real clock.
            tokio::time::pause();
            tokio::time::advance(Duration::from_secs(61)).await;
            tokio::time::resume();
        } else {
            until(&mut session, |s| s.bookkeeping().admitted == 0).await;
            assert_eq!(session.bookkeeping().in_flight, 0);
            release_tx.send(()).await.unwrap();
        }
    }
    server.await.unwrap();
    println!(
        "reconnect: 50 populated windows (16 QoS1/2 each), 50 socket closures; every reset inflight=0 pending=0 admitted=0; final publish ACKed; SUBSCRIBE/SUBACK before every drain"
    );
}

#[path = "support/log_capture.rs"]
mod log_capture;

#[tokio::test]
async fn all_brokers_down_is_not_a_startup_failure() {
    let first = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let second = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let config = snapshot(
        first.local_addr().unwrap().port(),
        second.local_addr().unwrap().port(),
    );
    drop((first, second));
    let mut runtime = Runtime::new(&config, "down").unwrap();
    assert!(
        tokio::time::timeout(Duration::from_millis(150), runtime.run())
            .await
            .is_err()
    );
    assert!(
        runtime
            .router()
            .stats()
            .sessions
            .iter()
            .all(|s| s.connects == 0)
    );
}

#[tokio::test]
async fn authentication_failures_are_redacted_and_rate_limited() {
    use mqttxchange::config::secret::Secret;
    let (capture, _guard) = log_capture::Capture::install();
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let mut config = snapshot(port, port.wrapping_add(1));
    let username = format!("u-{:032x}", rand::random::<u128>());
    let password = format!("p-{:032x}", rand::random::<u128>());
    config.brokers[0].username = Some(Secret::new(username.clone()));
    config.brokers[0].password = Some(Secret::new(password.clone()));
    let plan = Plan::build(&config, "auth").unwrap();
    let source = plan.sessions.iter().find(|s| s.broker == "source").unwrap();
    let mut session = MqttSession::new(&config.brokers[0], source).unwrap();
    let server = tokio::spawn(async move {
        for _ in 0..4 {
            let (mut socket, _) = listener.accept().await.unwrap();
            assert_eq!(packet(&mut socket).await.0, 0x10);
            socket.write_all(&[0x20, 3, 0, 0x86, 0]).await.unwrap();
        }
    });
    for attempts in 1..=4 {
        until(&mut session, |s| s.bookkeeping().resets == attempts).await;
        assert!(!session.ready());
        tokio::time::pause();
        tokio::time::advance(Duration::from_secs(5)).await;
        tokio::time::resume();
    }
    server.await.unwrap();
    assert_eq!(capture.lines("MQTT unavailable").len(), 1);
    let lines = capture.lines("").join("\n");
    assert!(lines.contains("auth=\"user:<redacted>\""));
    assert!(!lines.contains(&username));
    assert!(!lines.contains(&password));
    println!("authentication: 4 real CONNACK rejections, 1 warning, credentials absent at TRACE");
}

struct Brokers {
    engine: String,
    names: Vec<String>,
}
impl Drop for Brokers {
    fn drop(&mut self) {
        for name in &self.names {
            let _ = Command::new(&self.engine)
                .args(["stop", name])
                .stdout(Stdio::null())
                .stderr(Stdio::null())
                .status();
        }
    }
}
fn brokers() -> Option<(Brokers, u16, u16)> {
    let engine = ["podman", "docker"].into_iter().find(|e| {
        Command::new(e)
            .arg("info")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success())
    });
    let Some(engine) = engine else {
        assert!(
            std::env::var_os("MQTTX_REQUIRE_LIVE").is_none(),
            "live smoke required but no container engine"
        );
        println!(
            "SKIP live_two_brokers: no usable podman/docker engine; run scripts/live-smoke.sh on a container host"
        );
        return None;
    };
    let mut guard = Brokers {
        engine: engine.into(),
        names: Vec::new(),
    };
    let mut ports = Vec::new();
    for index in 0..2 {
        let reservation = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = reservation.local_addr().unwrap().port();
        drop(reservation);
        let name = format!("mqttx-smoke-{}-{index}", std::process::id());
        let status = Command::new(engine)
            .args([
                "run",
                "--rm",
                "-d",
                "--name",
                &name,
                "--network",
                "host",
                "docker.io/library/eclipse-mosquitto:2",
                "mosquitto",
                "-p",
                &port.to_string(),
            ])
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
        guard.names.push(name);
        ports.push(port);
    }
    Some((guard, ports[0], ports[1]))
}

#[tokio::test]
async fn live_two_brokers() {
    let Some((_brokers, a, b)) = brokers() else {
        return;
    };
    let config = snapshot(a, b);
    let plan = Plan::build(&config, "observer").unwrap();
    let src = plan.sessions.iter().find(|s| s.broker == "source").unwrap();
    let dst = plan
        .sessions
        .iter()
        .find(|s| s.broker == "destination")
        .unwrap();
    let mut observer_plan = Plan::build(&config, "sink").unwrap();
    let observer = observer_plan
        .sessions
        .iter_mut()
        .find(|s| s.broker == "destination")
        .unwrap();
    observer.filters.insert("test/#".parse().unwrap());
    let mut receiver = MqttSession::new(&config.brokers[dst.broker_index], observer).unwrap();
    let mut publisher = MqttSession::new(&config.brokers[src.broker_index], src).unwrap();
    let mut bridge = Runtime::new(&config, "bridge").unwrap();
    let bridge_task = tokio::spawn(async move {
        bridge.run().await.unwrap();
    });
    until(&mut receiver, MqttSession::ready).await;
    until(&mut publisher, MqttSession::ready).await;
    // A retained seed synchronizes source subscription startup without timing assumptions.
    for qos in [Qos::AtMostOnce, Qos::AtLeastOnce, Qos::ExactlyOnce] {
        for retain in [true, false] {
            let outgoing = message(qos, retain);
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
            assert_eq!(incoming, outgoing);
            println!(
                "smoke arrived topic={} payload={} qos={qos:?} retain={retain}",
                incoming.topic,
                String::from_utf8_lossy(&incoming.payload)
            );
        }
    }
    bridge_task.abort();
    println!(
        "smoke: PASS two real Mosquitto brokers, real router, QoS 0/1/2 and retain true/false"
    );
}

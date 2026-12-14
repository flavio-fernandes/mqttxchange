//! Wire-level readiness barriers: the peer deliberately withholds SUBACK.
#![cfg(feature = "http-metrics")]
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use mqttxchange::{
    config::{Snapshot, brokers::Broker, rules::Rule},
    mqtt::runtime::Runtime,
    status::{Report, http::Server},
};
use std::{future::Future, future::poll_fn, sync::Arc, task::Poll, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
};

fn config(source: u16, destination: u16) -> Snapshot {
    Snapshot {
        brokers: [("source", source), ("destination", destination)]
            .into_iter()
            .map(|(name, port)| {
                yaml_serde::from_str::<Broker>(&format!(
                    "name: {name}\nhost: 127.0.0.1\nport: {port}\n"
                ))
                .unwrap()
            })
            .collect(),
        rules: vec![Rule {
            input: "source".into(),
            output: "destination".into(),
            topic: "test/#".into(),
            prefix: String::new(),
            topic_prefix: String::new(),
        }],
        warnings: vec![],
        provenance: vec![],
    }
}

async fn packet(socket: &mut TcpStream) -> (u8, Vec<u8>) {
    let header = socket.read_u8().await.unwrap();
    let mut length = 0;
    let mut multiplier = 1;
    loop {
        let byte = socket.read_u8().await.unwrap();
        length += usize::from(byte & 127) * multiplier;
        if byte & 128 == 0 {
            break;
        }
        multiplier *= 128;
    }
    let mut body = vec![0; length];
    socket.read_exact(&mut body).await.unwrap();
    (header, body)
}

async fn drive<F: Future>(runtime: &mut Runtime, future: F) -> F::Output {
    // The peer's observed packet, not a sleep, proves protocol progress.
    tokio::time::timeout(Duration::from_secs(15), async {
        tokio::select! {
            output = future => output,
            result = runtime.run() => panic!("runtime unexpectedly stopped: {result:?}"),
        }
    })
    .await
    .expect("deadline waiting for peer-observed MQTT packet")
}

async fn until(runtime: &mut Runtime, condition: impl Fn(&Runtime) -> bool) {
    tokio::time::timeout(
        Duration::from_secs(15),
        poll_fn(|cx| {
            runtime.poll(cx).unwrap();
            if condition(runtime) {
                Poll::Ready(())
            } else {
                Poll::Pending
            }
        }),
    )
    .await
    .expect("deadline waiting for runtime state transition");
}

async fn connect(runtime: &mut Runtime, listener: &TcpListener) -> TcpStream {
    let (mut socket, _) = drive(runtime, listener.accept()).await.unwrap();
    assert_eq!(drive(runtime, packet(&mut socket)).await.0, 0x10);
    socket.write_all(&[0x20, 3, 0, 0, 0]).await.unwrap();
    socket
}

async fn subscribe(runtime: &mut Runtime, socket: &mut TcpStream) -> Vec<u8> {
    let (header, body) = drive(runtime, packet(socket)).await;
    assert_eq!(header, 0x82, "expected SUBSCRIBE before readiness");
    body
}

async fn acknowledge(socket: &mut TcpStream, subscribe: &[u8], grants: &[u8]) {
    let mut ack = vec![0x90, u8::try_from(3 + grants.len()).unwrap()];
    ack.extend_from_slice(&[subscribe[0], subscribe[1], 0]);
    ack.extend_from_slice(grants);
    socket.write_all(&ack).await.unwrap();
}

async fn query(server: &mut Server, path: &str, report: Report) -> String {
    let address = server.address();
    tokio::time::timeout(Duration::from_secs(4), async {
        let (response, ()) = tokio::join!(
            async {
                let mut socket = TcpStream::connect(address).await.unwrap();
                socket
                    .write_all(
                        format!("GET {path} HTTP/1.1\r\nHost: test.invalid\r\n\r\n").as_bytes(),
                    )
                    .await
                    .unwrap();
                socket.shutdown().await.unwrap();
                let mut bytes = Vec::new();
                socket.read_to_end(&mut bytes).await.unwrap();
                String::from_utf8(bytes).unwrap()
            },
            async { server.next().await.unwrap().send(report).unwrap() }
        );
        response
    })
    .await
    .expect("deadline waiting for HTTP probe")
}

async fn probes(runtime: &Runtime, server: &mut Server, ready: bool, reason: &str) {
    let report = runtime.router().status_report();
    let health = query(server, "/healthz", report.clone()).await;
    assert!(health.starts_with("HTTP/1.1 200 OK"), "{health}");
    let response = query(server, "/readyz", report).await;
    let expected = if ready {
        "200 OK"
    } else {
        "503 Service Unavailable"
    };
    assert!(
        response.starts_with(&format!("HTTP/1.1 {expected}")),
        "{response}"
    );
    assert!(response.contains(reason), "missing {reason:?}: {response}");
    if !ready && reason.contains("not subscribed") {
        assert!(response.contains("source/shared"));
        assert!(
            !response.contains("destination/shared"),
            "egress is ready at CONNACK"
        );
    }
    println!(
        "/healthz=200 /readyz={expected}: {}",
        response.split_once("\r\n\r\n").unwrap().1.trim()
    );
}

async fn setup() -> (Snapshot, Runtime, TcpListener, TcpListener, Server) {
    let source = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let destination = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let snapshot = config(
        source.local_addr().unwrap().port(),
        destination.local_addr().unwrap().port(),
    );
    let runtime = Runtime::new(&snapshot, "readiness").unwrap();
    let http = Server::bind("127.0.0.1:0".parse().unwrap()).await.unwrap();
    (snapshot, runtime, source, destination, http)
}

#[tokio::test]
async fn readiness_waits_for_suback_on_startup_and_reconnect() {
    let (_, mut runtime, source, destination, mut http) = setup().await;
    probes(&runtime, &mut http, false, "disconnected").await;
    let mut input = connect(&mut runtime, &source).await;
    let subscription = subscribe(&mut runtime, &mut input).await;
    let _output = connect(&mut runtime, &destination).await;
    until(&mut runtime, |r| r.broker_status().0 == 1).await;
    probes(&runtime, &mut http, false, "connected but not subscribed").await;
    acknowledge(&mut input, &subscription, &[2]).await;
    until(&mut runtime, |r| r.broker_status().0 == 2).await;
    probes(&runtime, &mut http, true, "ready").await;
    drop(input);
    until(&mut runtime, |r| {
        r.router()
            .stats()
            .sessions
            .iter()
            .any(|s| s.disconnects == 1)
    })
    .await;
    probes(&runtime, &mut http, false, "disconnected").await;
    let mut input = connect(&mut runtime, &source).await;
    let subscription = subscribe(&mut runtime, &mut input).await;
    probes(&runtime, &mut http, false, "connected but not subscribed").await;
    acknowledge(&mut input, &subscription, &[2]).await;
    until(&mut runtime, |r| r.broker_status().0 == 2).await;
    probes(&runtime, &mut http, true, "ready").await;
    runtime.reset_stats();
    probes(&runtime, &mut http, true, "ready").await;
    let report = runtime.router().status_report();
    let metrics = mqttxchange::status::http::metrics(&report).unwrap();
    assert!(metrics.contains("# TYPE mqttxchange_session_ready gauge"));
    assert!(metrics.contains("mqttxchange_session_ready{session=\"source/shared\"} 1"));
    let fresh = Runtime::new(runtime.snapshot(), "fresh").unwrap();
    let mut restored = fresh;
    restored.restore_history(report);
    probes(&restored, &mut http, false, "disconnected").await;
    let metrics = mqttxchange::status::http::metrics(&restored.router().status_report()).unwrap();
    assert!(metrics.contains("mqttxchange_session_ready{session=\"source/shared\"} 0"));
}

#[tokio::test]
async fn readiness_invalidates_immediately_on_filter_reload() {
    let (mut snapshot, mut runtime, source, destination, mut http) = setup().await;
    let mut input = connect(&mut runtime, &source).await;
    let subscription = subscribe(&mut runtime, &mut input).await;
    acknowledge(&mut input, &subscription, &[2]).await;
    let _output = connect(&mut runtime, &destination).await;
    until(&mut runtime, |r| r.broker_status().0 == 2).await;
    probes(&runtime, &mut http, true, "ready").await;
    let mut extra = snapshot.rules[0].clone();
    extra.topic = "other/#".into();
    snapshot.rules.push(extra);
    runtime
        .reload(Arc::new(snapshot), Duration::ZERO)
        .await
        .unwrap();
    probes(&runtime, &mut http, false, "connected but not subscribed").await;
    let subscription = subscribe(&mut runtime, &mut input).await;
    probes(&runtime, &mut http, false, "connected but not subscribed").await;
    acknowledge(&mut input, &subscription, &[2, 2]).await;
    until(&mut runtime, |r| r.broker_status().0 == 2).await;
    probes(&runtime, &mut http, true, "ready").await;
    assert!(
        runtime
            .router()
            .stats()
            .sessions
            .iter()
            .all(|s| s.connects == 1 && s.disconnects == 0)
    );
}

#[tokio::test]
async fn egress_only_is_ready_on_connack() {
    let (mut snapshot, _, source, destination, mut http) = setup().await;
    snapshot.rules.clear();
    let mut runtime = Runtime::new(&snapshot, "egress").unwrap();
    probes(&runtime, &mut http, false, "disconnected").await;
    let _first = connect(&mut runtime, &source).await;
    let _second = connect(&mut runtime, &destination).await;
    until(&mut runtime, |r| r.broker_status().0 == 2).await;
    probes(&runtime, &mut http, true, "ready").await;
}

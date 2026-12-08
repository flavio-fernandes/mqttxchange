//! `--probe` classification against loopback fixtures: no containers, no network.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
use mqttxchange::{
    config::Snapshot,
    mqtt::{
        failure::Failure,
        probe::{probe, render},
    },
};
use std::time::Duration;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

#[path = "support/pki.rs"]
mod pki;

/// Accept connections forever; answer each first read with `reply` (or never).
async fn fixture(reply: Option<&'static [u8]>) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    tokio::spawn(async move {
        loop {
            let (mut socket, _) = listener.accept().await.unwrap();
            tokio::spawn(async move {
                let mut buffer = [0u8; 512];
                let _ = socket.read(&mut buffer).await;
                if let Some(reply) = reply {
                    let _ = socket.write_all(reply).await;
                }
                tokio::time::sleep(Duration::from_secs(30)).await;
            });
        }
    });
    port
}

#[tokio::test]
async fn probe_distinguishes_success_auth_tls_timeout_and_unreachable() {
    let directory = tempfile::tempdir().unwrap();
    let ca = pki::Ca::new("probe test CA");
    let ca_file = pki::write(directory.path(), "ca.pem", &ca.pem, 0o600);
    let success = fixture(Some(&[0x20, 3, 0, 0, 0])).await;
    let auth = fixture(Some(&[0x20, 3, 0, 0x86, 0])).await;
    // A plaintext MQTT server answering a TLS ClientHello.
    let tls = fixture(Some(&[0x20, 3, 0, 0, 0])).await;
    let silent = fixture(None).await;
    let closed = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let unreachable = closed.local_addr().unwrap().port();
    drop(closed);
    let password = format!("p-{:032x}", rand::random::<u128>());
    let brokers = directory.path().join("brokers.yaml");
    let rules = directory.path().join("rules.yaml");
    std::fs::write(
        &brokers,
        format!(
            "brokers:\n\
             - {{name: ok, host: 127.0.0.1, port: {success}}}\n\
             - {{name: auth, host: 127.0.0.1, port: {auth}, username: u, password: '{password}'}}\n\
             - {{name: tls, host: localhost, port: {tls}, tls: {{ca_file: {}}}}}\n\
             - {{name: silent, host: 127.0.0.1, port: {silent}}}\n\
             - {{name: down, host: 127.0.0.1, port: {unreachable}}}\n",
            ca_file.display()
        ),
    )
    .unwrap();
    std::fs::write(&rules, "rules: []\n").unwrap();
    let snapshot = Snapshot::load(&brokers, &rules).unwrap();
    let reports = probe(&snapshot, Duration::from_millis(1500)).await.unwrap();
    let outcomes: Vec<_> = reports.iter().map(|r| r.outcome).collect();
    assert_eq!(
        outcomes,
        [
            Ok(()),
            Err(Failure::Authentication),
            Err(Failure::Tls("peer-not-speaking-tls")),
            Err(Failure::Timeout),
            Err(Failure::Network),
        ]
    );
    assert!(reports[3].latency >= Duration::from_millis(1500));
    assert!(
        reports[2].latency < Duration::from_millis(1500),
        "TLS failure must not wait for the timeout"
    );
    let text = render(&reports);
    assert!(!text.contains(&password));
    print!("{text}");
    assert!(text.contains("probe broker=ok endpoint=127.0.0.1:"));
    assert!(text.contains("result=tls-failure reason=peer-not-speaking-tls"));
    assert!(text.ends_with("probe: 1/5 brokers reachable\n"));
}

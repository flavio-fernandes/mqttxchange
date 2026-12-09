//! Exercise the actual CLI, signal owner, persistence and Unix transport together.
#![cfg(unix)]
#![allow(clippy::unwrap_used, clippy::expect_used)]
use mqttxchange::{
    config::{Snapshot, brokers::Broker, rules::Rule, secret::Secret},
    mqtt::{
        fake::FakeEgress,
        transport::{Egress, Message, Qos},
    },
    route::router::Router,
    status::{self, Report},
};
use std::{
    path::{Path, PathBuf},
    process::{Child, Command, Stdio},
    task::{Context, Waker},
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

struct Service(Child);
impl Drop for Service {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}
fn seed(path: &Path, secret: &str) {
    let mut broker: Broker = yaml_serde::from_str("name: a\nhost: a.invalid\n").unwrap();
    broker.password = Some(Secret::new(secret.to_owned()));
    let mut other = broker.clone();
    other.name = "b".into();
    let snapshot = Snapshot {
        brokers: vec![broker, other],
        rules: vec![Rule {
            input: "a".into(),
            output: "b".into(),
            topic: "test/#".into(),
            prefix: secret.to_owned(),
            topic_prefix: String::new(),
        }],
        warnings: vec![],
        provenance: vec![],
    };
    let mut router = Router::new(&snapshot, "proof", None).unwrap();
    for i in 0..2 {
        router.connected(i).unwrap();
    }
    router
        .receive(
            0,
            0,
            Message {
                topic: "test/x".into(),
                payload: secret.as_bytes().to_vec(),
                qos: Qos::AtMostOnce,
                retain: false,
            },
        )
        .unwrap();
    let mut a = FakeEgress::recording();
    let mut b = FakeEgress::recording();
    let mut transports: Vec<&mut dyn Egress> = vec![&mut a, &mut b];
    router
        .drive(&mut transports, &mut Context::from_waker(Waker::noop()))
        .unwrap();
    status::save(path, &router.status_report()).unwrap();
    assert!(!std::fs::read_to_string(path).unwrap().contains(secret));
}
fn start(dir: &Path) -> Service {
    Service(
        Command::new(env!("CARGO_BIN_EXE_mqttxchange"))
            .args([
                "--brokers",
                dir.join("brokers.yaml").to_str().unwrap(),
                "--rules",
                dir.join("rules.yaml").to_str().unwrap(),
                "--status-socket",
                dir.join("status.sock").to_str().unwrap(),
                "--status-file",
                dir.join("status.yaml").to_str().unwrap(),
                "--status-interval",
                "50ms",
                "--stats-interval",
                "50ms",
                "--drain-timeout",
                "1ms",
                "--client-id-prefix",
                "proof",
                "--log-level",
                "debug",
            ])
            .env_remove("NOTIFY_SOCKET")
            .env_remove("RUST_LOG")
            .stdout(Stdio::null())
            .stderr(std::fs::File::create(dir.join("service.log")).unwrap())
            .spawn()
            .unwrap(),
    )
}
async fn ready(path: &Path) -> Report {
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Ok(report) = status::socket::fetch(path).await {
                return report;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap()
}
async fn stop(service: &mut Service) {
    assert!(
        Command::new("kill")
            .args(["-TERM", &service.0.id().to_string()])
            .status()
            .unwrap()
            .success()
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(exit) = service.0.try_wait().unwrap() {
                assert!(exit.success());
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}
fn cli(dir: &Path, args: &[&str]) -> String {
    let output = Command::new(env!("CARGO_BIN_EXE_mqttxchange"))
        .args([
            "status",
            "--status-socket",
            dir.join("status.sock").to_str().unwrap(),
            "--status-file",
            dir.join("status.yaml").to_str().unwrap(),
        ])
        .args(args)
        .current_dir(dir)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout).unwrap()
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // One ordered process lifecycle, with cleanup guards.
async fn real_cli_snapshot_restart_watch_and_read_only_proof() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    // Bound loopback listeners keep these ports unavailable to unrelated brokers.
    let a = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let b = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    std::fs::write(dir.join("brokers.yaml"), format!("brokers:\n- name: a\n  host: 127.0.0.1\n  port: {}\n- name: b\n  host: 127.0.0.1\n  port: {}\n", a.local_addr().unwrap().port(), b.local_addr().unwrap().port())).unwrap();
    std::fs::write(
        dir.join("rules.yaml"),
        "rules:\n- in: a\n  out: b\n  topic: test/#\n",
    )
    .unwrap();
    let secret = format!("{:032x}", rand::random::<u128>());
    seed(&dir.join("status.yaml"), &secret);
    let path = dir.join("status.sock");
    let mut service = start(dir);
    let report = ready(&path).await;
    assert_eq!(report.totals().0.forwarded, 0);
    assert_eq!(report.totals().1.forwarded, 1);
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o660);
    println!("actual service socket permissions: {mode:04o}");
    for request in ["reload\n".to_owned(), format!("{}\n", "x".repeat(129))] {
        let mut socket = tokio::net::UnixStream::connect(&path).await.unwrap();
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut reply = String::new();
        let _ = socket.read_to_string(&mut reply).await;
        assert!(reply.starts_with("ERR "));
        println!("{reply}");
    }
    for by in ["rule", "broker", "session"] {
        let text = cli(dir, &["--by", by]);
        assert!(!text.contains(&secret));
        assert!(text.contains("TOTAL  0/1  0/1"));
        println!("$ mqttxchange status --by {by}\n{text}");
        let json = cli(dir, &["--by", by, "--json"]);
        assert!(!json.contains(&secret));
        let parsed: yaml_serde::Value = yaml_serde::from_str(&json).unwrap();
        let sum: u64 = parsed["rows"]
            .as_sequence()
            .unwrap()
            .iter()
            .map(|r| r["all_time"]["forwarded"].as_u64().unwrap())
            .sum();
        assert_eq!(sum, parsed["total_all_time"]["forwarded"].as_u64().unwrap());
    }
    let totals = cli(dir, &["--totals-only"]);
    assert!(!totals.contains("[0]"));
    let watch_file: PathBuf = dir.join("watch.log");
    let mut watch = Service(
        Command::new(env!("CARGO_BIN_EXE_mqttxchange"))
            .args([
                "status",
                "--status-socket",
                path.to_str().unwrap(),
                "--watch",
                "20ms",
                "--totals-only",
            ])
            .stdout(std::fs::File::create(&watch_file).unwrap())
            .stderr(Stdio::null())
            .spawn()
            .unwrap(),
    );
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if std::fs::read_to_string(&watch_file)
                .unwrap()
                .matches("TOTAL")
                .count()
                >= 2
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
    watch.0.kill().unwrap();
    watch.0.wait().unwrap();
    stop(&mut service).await;
    assert!(!path.exists());
    let fallback = cli(dir, &[]);
    assert!(fallback.contains("SNAPSHOT (socket unreachable; not live)"));
    assert!(fallback.contains("age:"));
    println!("$ mqttxchange status (stopped)\n{fallback}");
    let logs = std::fs::read_to_string(dir.join("service.log")).unwrap();
    assert!(!logs.contains(&secret));
    assert!(logs.contains("status socket peer checked"));
    assert!(logs.contains("status summary"));
    assert_eq!(
        status::load(&dir.join("status.yaml"))
            .unwrap()
            .unwrap()
            .totals()
            .1
            .forwarded,
        1
    );
    let mut restarted = start(dir);
    let report = ready(&path).await;
    assert_eq!(report.totals().0.forwarded, 0);
    assert_eq!(report.totals().1.forwarded, 1);
    stop(&mut restarted).await;
    println!(
        "restart preserved all-time forwarded=1; since-boot forwarded=0; watch refreshed; no credential/payload in outputs"
    );
}

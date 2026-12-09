//! Read-only status, accounting and durable history contracts.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use clap::Parser;
use mqttxchange::{
    cli::Cli,
    config::{Snapshot, brokers::Broker, rules::Rule},
    mqtt::{
        fake::FakeEgress,
        transport::{Egress, Message, Qos},
    },
    route::router::{Router, RuleStats},
    status::{self, By},
};
use std::{
    task::{Context, Waker},
    time::Duration,
};
fn config() -> Snapshot {
    Snapshot {
        brokers: ["a", "b", "c"]
            .into_iter()
            .map(|name| {
                yaml_serde::from_str::<Broker>(&format!("name: {name}\nhost: {name}.invalid\n"))
                    .unwrap()
            })
            .collect(),
        rules: ["b", "c"]
            .into_iter()
            .map(|output| Rule {
                input: "a".into(),
                output: output.into(),
                topic: "sensor/+".into(),
                prefix: String::new(),
                topic_prefix: String::new(),
            })
            .collect(),
        warnings: vec![],
        provenance: vec![],
    }
}
fn traffic() -> Router {
    let mut router = Router::new(&config(), "status-test", None).unwrap();
    let mut transports: Vec<_> = (0..3)
        .map(|i| {
            router.connected(i).unwrap();
            FakeEgress::recording()
        })
        .collect();
    router.connected(0).unwrap(); // repeated ready notification is not a connect
    router
        .receive(
            0,
            1,
            Message {
                topic: "sensor/x".into(),
                payload: vec![],
                qos: Qos::AtMostOnce,
                retain: false,
            },
        )
        .unwrap();
    assert_eq!(router.stats().sessions[0].current_queue_depth, 1);
    let mut refs: Vec<&mut dyn Egress> = transports
        .iter_mut()
        .map(|t| t as &mut dyn Egress)
        .collect();
    router
        .drive(&mut refs, &mut Context::from_waker(Waker::noop()))
        .unwrap();
    router
        .drive(&mut refs, &mut Context::from_waker(Waker::noop()))
        .unwrap();
    router.disconnected(0, &mut transports[0]).unwrap();
    router.disconnected(0, &mut transports[0]).unwrap();
    router
}
#[test]
fn exact_actions_grouped_totals_json_and_saturating_arithmetic() {
    let router = traffic();
    let report = router.status_report();
    assert_eq!(router.stats().sessions[0].received, 1);
    assert_eq!(router.stats().sessions[0].connects, 1);
    assert_eq!(router.stats().sessions[0].disconnects, 1);
    assert_eq!(router.stats().sessions[0].current_queue_depth, 0);
    assert!(router.stats().sessions[0].connected_since.is_none());
    for s in &router.stats().sessions[1..] {
        assert_eq!(s.published, 1);
    }
    for r in &report.rules {
        assert_eq!(r.since_boot.matched, 1);
        assert_eq!(r.since_boot.forwarded, 1);
    }
    for by in [By::Rule, By::Broker, By::Session] {
        let total = report
            .grouped(by)
            .iter()
            .fold(RuleStats::default(), |a, r| a.plus(&r.all_time));
        assert_eq!(total, report.totals().1);
        let text = report.render(by, false, false, false).unwrap();
        assert!(text.contains("TOTAL  2/2  2/2"));
        let json: yaml_serde::Value =
            yaml_serde::from_str(&report.render(by, false, true, false).unwrap()).unwrap();
        assert_eq!(json["total_all_time"]["forwarded"].as_u64(), Some(2));
        let text = report.render(by, true, false, false).unwrap();
        assert!(!text.contains("[0]"));
        assert!(text.contains("TOTAL"));
    }
    let max = RuleStats {
        matched: u64::MAX,
        ..RuleStats::default()
    };
    assert_eq!(max.plus(&report.rules[0].all_time).matched, u64::MAX);
}
#[test]
fn snapshots_restart_reset_and_corruption() {
    let mut router = traffic();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("status.yaml");
    let report = router.status_report();
    status::save(&path, &report).unwrap();
    assert_eq!(status::load(&path).unwrap(), Some(report.clone()));
    let mut restarted = Router::new(&config(), "status-test", None).unwrap();
    restarted.restore_history(status::load(&path).unwrap().unwrap());
    assert_eq!(restarted.status_report().totals().0.forwarded, 0);
    assert_eq!(restarted.status_report().totals().1.forwarded, 2);
    assert!(
        restarted
            .status_report()
            .sessions
            .iter()
            .all(|s| s.all_time.connected_since.is_none())
    );
    router.reset_stats();
    router.reset_stats();
    assert_eq!(router.status_report().totals().0.forwarded, 0);
    assert_eq!(router.status_report().totals().1.forwarded, 2);
    for bytes in [
        b"schema: 1\n".as_slice(),
        b"bad: [",
        b"",
        b"schema: 999\ncomplete: true\n",
    ] {
        std::fs::write(&path, bytes).unwrap();
        assert!(status::load(&path).unwrap().is_none());
    }
    status::save(&path, &report).unwrap();
    let text = std::fs::read_to_string(&path).unwrap();
    std::fs::write(&path, text.split("complete:").next().unwrap()).unwrap();
    assert!(status::load(&path).unwrap().is_none());
}
#[cfg(unix)]
#[tokio::test]
async fn socket_permissions_read_only_rejections_stale_and_live() {
    use std::os::unix::fs::PermissionsExt;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::UnixStream,
    };
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("status.sock");
    let cli = Cli::parse_from(["mqttxchange", "--status-socket", path.to_str().unwrap()]);
    let mut server = status::socket::Server::bind(&cli.status).await.unwrap();
    assert_eq!(
        std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
        0o660
    );
    assert!(status::socket::Server::bind(&cli.status).await.is_err());
    for (request, expected) in [
        (
            "reset\n".to_owned(),
            "ERR read-only protocol: unknown verb\n",
        ),
        (format!("{}\n", "x".repeat(129)), "ERR request too large\n"),
    ] {
        let mut socket = UnixStream::connect(&path).await.unwrap();
        socket.write_all(request.as_bytes()).await.unwrap();
        let mut reply = String::new();
        // Oversized requests may leave unread bytes and produce reset after reply.
        let _ = socket.read_to_string(&mut reply).await;
        assert_eq!(reply, expected);
        println!("{reply}");
    }
    let report = traffic().status_report();
    let expected = report.clone();
    let (fetched, ()) = tokio::join!(status::socket::fetch(&path), async {
        server.next().await.unwrap().answer(report);
    });
    assert_eq!(fetched.unwrap(), expected);
    println!("socket permissions: 0660");
    println!(
        "{}",
        expected.render(By::Rule, false, false, false).unwrap()
    );
    drop(server);
    assert!(!path.exists());
    let stale = std::os::unix::net::UnixListener::bind(&path).unwrap();
    drop(stale);
    let server = status::socket::Server::bind(&cli.status).await.unwrap();
    drop(server);
    std::fs::write(&path, "not a socket").unwrap();
    assert!(status::socket::Server::bind(&cli.status).await.is_err());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "not a socket");
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o777)).unwrap();
    assert!(status::socket::Server::bind(&cli.status).await.is_err());
}
#[tokio::test]
async fn reload_history_keeps_identity_and_marks_added_removed() {
    let original = config();
    let mut runtime = mqttxchange::mqtt::runtime::Runtime::new(&original, "status-test").unwrap();
    runtime.restore_history(traffic().status_report());
    let mut next = original.clone();
    next.rules.remove(0);
    let mut added = next.rules[0].clone();
    added.topic = "other/#".into();
    next.rules.push(added);
    runtime
        .reload(std::sync::Arc::new(next), Duration::ZERO)
        .await
        .unwrap();
    let report = runtime.router().status_report();
    assert_eq!(report.rules.len(), 3);
    assert_eq!(report.totals().1.forwarded, 2);
    assert_eq!(
        report
            .rules
            .iter()
            .filter(|r| r.label.state == "removed")
            .count(),
        1
    );
    assert_eq!(
        report
            .rules
            .iter()
            .filter(|r| r.label.state == "added")
            .count(),
        1
    );
    runtime
        .reload(std::sync::Arc::new(original), Duration::ZERO)
        .await
        .unwrap();
    assert_eq!(runtime.router().status_report().totals().1.forwarded, 2);
}

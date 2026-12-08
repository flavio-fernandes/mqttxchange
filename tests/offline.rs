//! `explain` and `simulate`: golden output byte for byte, determinism, no
//! credential in any format, and the C3 drop-selection table through the router.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use mqttxchange::{
    config::{Snapshot, brokers::Broker, rules::Rule},
    mqtt::transport::{Message, Qos},
    offline::{
        input::{InputMessage, parse},
        simulate::{Options, Reason, run},
    },
};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Path, PathBuf},
    process::Command,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

fn golden_dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden")
}

/// A disposable value for one run; never printed.
fn generated(tag: &str) -> String {
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    format!("{tag}{nanos:x}{:x}", std::process::id())
}

/// Run the binary on the golden config with generated credentials; assert
/// success and that neither credential appears on stdout or stderr.
fn run_cli(args: &[&str]) -> String {
    let (user, password) = (generated("u"), generated("p"));
    // Each invocation owns its fixtures: no writes to the checkout, no shared
    // generated files, and no absolute temporary paths in command output.
    let dir = tempfile::tempdir().unwrap();
    for name in ["brokers.golden.yaml", "rules.golden.yaml", "sim-input.txt"] {
        fs::copy(golden_dir().join(name), dir.path().join(name)).unwrap();
    }
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    let mut credential = options.open(dir.path().join("cloud.pw")).unwrap();
    writeln!(credential, "{password}").unwrap();
    fs::write(dir.path().join("cloud.host"), "cloud.invalid\n").unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let metadata = credential.metadata().unwrap();
        assert_eq!(metadata.mode() & 0o7777, 0o600);
        assert_eq!(metadata.uid(), rustix::process::geteuid().as_raw());
        // Non-credentials must not inherit the stricter credential mode check.
        fs::set_permissions(
            dir.path().join("cloud.host"),
            fs::Permissions::from_mode(0o644),
        )
        .unwrap();
    }
    let output = Command::new(env!("CARGO_BIN_EXE_mqttxchange"))
        .arg("--brokers")
        .arg("brokers.golden.yaml")
        .arg("--rules")
        .arg("rules.golden.yaml")
        .args(args)
        .current_dir(dir.path())
        .env_remove("RUST_LOG")
        .env("MQTTX_GOLDEN_USER", &user)
        .output()
        .unwrap();
    let stdout = String::from_utf8(output.stdout).unwrap();
    let stderr = String::from_utf8(output.stderr).unwrap();
    for secret in [&user, &password] {
        assert!(
            !stdout.contains(secret.as_str()) && !stderr.contains(secret.as_str()),
            "a generated credential appeared in the output of {args:?} (output withheld)"
        );
    }
    assert!(output.status.success(), "{args:?} failed: {stderr}");
    stdout
}

/// Compare with `tests/golden/NAME`. With `MQTTX_GOLDEN_OUT=DIR`, the actual
/// output is written to `DIR/NAME` for review and the comparison is skipped.
fn golden(name: &str, args: &[&str]) -> String {
    let actual = run_cli(args);
    if let Some(dir) = std::env::var_os("MQTTX_GOLDEN_OUT") {
        std::fs::write(Path::new(&dir).join(name), &actual).unwrap();
        return actual;
    }
    let path = golden_dir().join(name);
    let expected = std::fs::read_to_string(&path).unwrap();
    assert!(
        actual == expected,
        "{name}: output differs from the golden file\n--- expected\n{expected}--- actual\n{actual}"
    );
    actual
}

#[test]
fn golden_config_covers_all_sources_and_both_file_permission_classes() {
    let output = golden("check.txt", &["--check", "--log-level", "off"]);
    for source in [
        "brokers[0].host: literal",
        "brokers[2].username: env:MQTTX_GOLDEN_USER",
        "brokers[2].host: file:cloud.host",
        "brokers[2].password: file:cloud.pw",
    ] {
        assert!(output.contains(source), "missing source: {source}");
    }
}

const FANOUT: &[&str] = &[
    "explain",
    "--topic",
    "home/kitchen/temp",
    "--payload",
    "21.5",
];
const NO_MATCH: &[&str] = &["explain", "--topic", "garage/door", "--payload", "open"];
const DELETE: &[&str] = &["explain", "--topic", "home/kitchen/temp", "--retain"];
const TOO_LONG: &[&str] = &[
    "explain",
    "--topic",
    "sensors/basement/humidity",
    "--payload",
    "40",
    "--max-topic-bytes",
    "40",
];
const SIMULATE: &[&str] = &[
    "simulate",
    "--input",
    "sim-input.txt",
    "--max-topic-bytes",
    "40",
];

fn with<'a>(base: &[&'a str], extra: &[&'a str]) -> Vec<&'a str> {
    base.iter().chain(extra).copied().collect()
}

#[test]
fn explain_match_fanout_topic_prefix_and_nonmatch() {
    let text = golden("explain-fanout.txt", FANOUT);
    assert!(text.contains("MATCH    rule[0]  edge -> hub"));
    assert!(text.contains("out topic    site1/home/kitchen/temp"));
    assert!(text.contains("NO MATCH rule[2]"));
    assert!(text.ends_with("3 rules, 2 matches, 2 destinations\n"));
    golden("explain-fanout.json", &with(FANOUT, &["--format", "json"]));
}

#[test]
fn explain_no_match() {
    let text = golden("explain-nomatch.txt", NO_MATCH);
    assert!(text.ends_with("3 rules, 0 matches, 0 destinations\n"));
    golden(
        "explain-nomatch.json",
        &with(NO_MATCH, &["--format", "json"]),
    );
}

#[test]
fn explain_retained_delete_suppresses_prefix_and_stays_empty() {
    let text = golden("explain-retained-delete.txt", DELETE);
    assert!(text.contains("out topic    site1/home/kitchen/temp"));
    assert!(text.contains("out payload  <empty>  (0 bytes, retained delete)"));
    assert!(text.contains("prefix       SUPPRESSED: retained delete"));
    assert!(text.contains("prefix suppressed on 1 (retained delete)"));
    let json = golden(
        "explain-retained-delete.json",
        &with(DELETE, &["--format", "json"]),
    );
    assert!(json.contains("\"prefix_suppressed\": true"));
    assert!(json.contains("\"out_payload\": \"\""));
}

#[test]
fn explain_topic_too_long() {
    let text = golden("explain-topic-too-long.txt", TOO_LONG);
    assert!(text.contains("DROPPED: 47 bytes after topic_prefix, limit 40"));
}

#[test]
fn simulate_golden_both_formats_and_window() {
    let text = golden("simulate.txt", SIMULATE);
    assert!(text.contains("queue full at hub out"));
    assert!(text.contains("no matching rule"));
    assert!(text.contains("topic too long"));
    golden("simulate.json", &with(SIMULATE, &["--format", "json"]));
    let cut = golden("simulate-for.txt", &with(SIMULATE, &["--for", "800ms"]));
    assert!(cut.contains("throttled out: still queued at hub out"));
    assert!(cut.contains("after the --for window"));
}

#[test]
fn output_is_deterministic_and_credential_free_at_trace() {
    for args in [FANOUT, DELETE, SIMULATE] {
        for format in ["text", "json"] {
            let args = with(args, &["--format", format, "--log-level", "trace"]);
            assert_eq!(run_cli(&args), run_cli(&args), "{args:?}");
        }
    }
}

#[test]
fn input_format_errors_name_the_line() {
    let error = parse("@0 a/b 1\n@1s a/+ x\n", "in.txt").unwrap_err();
    assert_eq!(
        error.to_string(),
        "in.txt:2: expected a concrete, non-empty topic without + or # wildcards"
    );
    let error = parse("@1s a 1\n@0 a 2\n", "in.txt").unwrap_err();
    assert_eq!(
        error.to_string(),
        "in.txt:2: time goes backwards; expected lines in time order"
    );
    let error = parse("a/b two words\n", "in.txt").unwrap_err();
    assert!(error.to_string().starts_with("in.txt:1: expected qos="));
    let parsed = parse(
        "# c\n\n@1.5s from=edge a/b \"x \\\"y\\\"\" qos=2 retain\n+250ms a/c retain\nd/e\n",
        "f",
    )
    .unwrap();
    assert_eq!(parsed.len(), 3);
    assert_eq!(parsed[0].line, 3);
    assert_eq!(parsed[0].at, Duration::from_millis(1500));
    assert_eq!(parsed[0].from.as_deref(), Some("edge"));
    assert_eq!(parsed[0].message.payload, b"x \"y\"");
    assert_eq!(parsed[0].message.qos, Qos::ExactlyOnce);
    assert!(parsed[0].message.retain);
    assert_eq!(parsed[1].at, Duration::from_millis(1750));
    assert!(parsed[1].message.payload.is_empty() && parsed[1].message.retain);
    assert_eq!(parsed[2].at, Duration::from_millis(1750));
}

struct Case {
    name: &'static str,
    throttle: &'static str,
    queue: &'static str,
    arrivals: &'static [u64],
    delivered: &'static [(u64, u64)],
    dropped: &'static [u64],
}

/// The drop-selection contract, copied verbatim from `tests/rate_gates.rs`
/// (message ids, delivery milliseconds, dropped ids).
const CASES: &[Case] = &[
    Case {
        name: "no limits pass everything",
        throttle: "unlimited",
        queue: "unlimited",
        arrivals: &[0, 0, 0, 5],
        delivered: &[(1, 0), (2, 0), (3, 0), (4, 5)],
        dropped: &[],
    },
    Case {
        name: "burst into a small queue keeps the newest",
        throttle: "unlimited",
        queue: "3",
        arrivals: &[0, 0, 0, 0, 0],
        delivered: &[(3, 0), (4, 0), (5, 0)],
        dropped: &[1, 2],
    },
    Case {
        name: "10/6s burst is capped by queue 5, not by tokens",
        throttle: "10/6s",
        queue: "5",
        arrivals: &[0; 20],
        delivered: &[(16, 0), (17, 0), (18, 0), (19, 0), (20, 0)],
        dropped: &[1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15],
    },
    Case {
        name: "1/1s with queue 2 paces the two newest",
        throttle: "1/1s",
        queue: "2",
        arrivals: &[0, 0, 0, 0],
        delivered: &[(3, 0), (4, 1000)],
        dropped: &[1, 2],
    },
    Case {
        name: "2/1s spends the burst then paces at 500 ms",
        throttle: "2/1s",
        queue: "2",
        arrivals: &[0, 0, 0, 100, 200, 700],
        delivered: &[(2, 0), (3, 0), (4, 500), (5, 1000), (6, 1500)],
        dropped: &[1],
    },
    Case {
        name: "steady 4x overload sheds the oldest waiting",
        throttle: "1/100ms",
        queue: "3",
        arrivals: &[0, 25, 50, 75, 100, 125, 150, 175, 200, 225, 250, 275],
        delivered: &[(1, 0), (3, 100), (7, 200), (10, 300), (11, 400), (12, 500)],
        dropped: &[2, 4, 5, 6, 8, 9],
    },
    Case {
        name: "queue 1 replaces the waiting message",
        throttle: "1/1s",
        queue: "1",
        arrivals: &[0, 10, 20, 1500],
        delivered: &[(1, 0), (3, 1000), (4, 2000)],
        dropped: &[2],
    },
    Case {
        name: "unlimited queue only delays",
        throttle: "1/1s",
        queue: "unlimited",
        arrivals: &[0, 0, 0, 0, 0],
        delivered: &[(1, 0), (2, 1000), (3, 2000), (4, 3000), (5, 4000)],
        dropped: &[],
    },
];

fn table_snapshot(source: &str, destination: &str) -> Snapshot {
    let broker = |name: &str, policy: &str| {
        yaml_serde::from_str::<Broker>(&format!("name: {name}\nhost: {name}.invalid\n{policy}"))
            .unwrap()
    };
    Snapshot {
        brokers: vec![broker("a", source), broker("b", destination)],
        rules: vec![Rule {
            input: "a".into(),
            output: "b".into(),
            topic: "sensor/+".into(),
            prefix: String::new(),
            topic_prefix: String::new(),
        }],
        warnings: vec![],
        provenance: vec![],
    }
}

#[test]
fn simulate_reproduces_the_c3_drop_selection_table_at_either_gate() {
    for case in CASES {
        let policy = format!("throttle: {}\nqueue: {}\n", case.throttle, case.queue);
        let inputs: Vec<InputMessage> = case
            .arrivals
            .iter()
            .enumerate()
            .map(|(index, &ms)| InputMessage {
                line: index + 1,
                at: Duration::from_millis(ms),
                from: None,
                message: Message {
                    topic: "sensor/x".into(),
                    payload: (index + 1).to_string().into_bytes(),
                    qos: Qos::AtMostOnce,
                    retain: false,
                },
            })
            .collect();
        for (gate, snapshot) in [
            ("egress", table_snapshot("", &policy)),
            ("ingress", table_snapshot(&policy, "")),
        ] {
            let report = run(&snapshot, &inputs, Options::default(), "table").unwrap();
            let delivered: Vec<(u64, u64)> = report
                .delivered
                .iter()
                .map(|d| (d.id, u64::try_from(d.at.as_millis()).unwrap()))
                .collect();
            let dropped: Vec<u64> = report
                .discarded
                .iter()
                .inspect(|d| assert_eq!(d.reason, Reason::QueueFull, "{}", case.name))
                .map(|d| d.id)
                .collect();
            assert_eq!(delivered, case.delivered, "{} ({gate})", case.name);
            assert_eq!(dropped, case.dropped, "{} ({gate})", case.name);
            for d in &report.delivered {
                assert_eq!(d.message.payload, d.id.to_string().into_bytes());
            }
        }
    }
}

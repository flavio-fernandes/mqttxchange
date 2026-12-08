//! Strictness, provenance and CLI tests exercise the public loader, with no network.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use mqttxchange::{cli::discover, config::Snapshot};
use std::{fs, path::Path, process::Command};
use tempfile::TempDir;

const BROKERS: &str = "brokers:\n  - name: edge\n    host: broker-a.invalid\n  - name: hub\n    host: hub.example.invalid\n";
const RULES: &str = "rules:\n  - in: edge\n    out: hub\n    topic: home/+/temperature\n";

struct Fixture {
    dir: TempDir,
}
impl Fixture {
    fn new(brokers: &str, rules: &str) -> Self {
        let fixture = Self {
            dir: tempfile::tempdir().unwrap(),
        };
        fs::write(fixture.dir.path().join("brokers.yaml"), brokers).unwrap();
        fs::write(fixture.dir.path().join("rules.yaml"), rules).unwrap();
        fixture
    }
    fn load(&self) -> Result<Snapshot, mqttxchange::config::ConfigError> {
        self.env(&|_| None)
    }
    fn env(
        &self,
        env: &impl Fn(&str) -> Option<String>,
    ) -> Result<Snapshot, mqttxchange::config::ConfigError> {
        Snapshot::load_with_env(
            &self.dir.path().join("brokers.yaml"),
            &self.dir.path().join("rules.yaml"),
            env,
        )
    }
    fn error(&self) -> String {
        self.load().unwrap_err().to_string()
    }
}

#[test]
#[allow(clippy::too_many_lines)] // One table tracks every hard-error category.
fn all_hard_error_categories() {
    let broker_cases = [
        ("    typo: true\n", "unknown field"),
        ("    unique: 'true'\n", "boolean"),
        ("    port: '1883'\n", "integer port"),
        ("    port: 0\n", "1..=65535"),
        ("    port: 65536\n", "1..=65535"),
        ("    port: -1\n", "1..=65535"),
        ("    throttle: 0/6s\n", "positive throttle"),
        ("    throttle: 1/0s\n", "positive duration"),
        ("    throttle: 1/6d\n", "accepted units"),
        ("    queue: 0\n", "positive integer"),
        ("    queue: true\n", "positive integer"),
        ("    tls: false\n", "TLS options"),
        ("    tls: {typo: true}\n", "unknown field"),
        (
            "    tls: {client_cert: /not-present/cert.pem}\n",
            "provided together",
        ),
        (
            "    tls: {client_key: /not-present/key.pem}\n",
            "provided together",
        ),
        (
            "    tls: {ca_file: /not-present/ca.pem}\n",
            "missing, unreadable",
        ),
        (
            "    tls: {client_cert: /not-present/cert.pem, client_key: /not-present/key.pem}\n",
            "missing, unreadable",
        ),
        (
            "    tls: {insecure_skip_verify: true, ca_file: /not-present/ca.pem}\n",
            "contradictory",
        ),
        ("    username: 123\n", "no silent type coercions"),
        ("    password: null\n", "no silent type coercions"),
    ];
    for (addition, expected) in broker_cases {
        let fixture = Fixture::new(&format!("{BROKERS}{addition}"), RULES);
        let error = fixture.error();
        assert!(
            error.contains("brokers.yaml:") && error.contains(expected),
            "{addition}: {error}"
        );
    }
    for (from, to, expected) in [
        ("name: edge", "name: hub", "duplicate broker"),
        ("name: edge", "name: -bad", "expected name"),
        ("name: edge", "other: edge", "missing required field name"),
        (
            "host: broker-a.invalid",
            "other: broker-a.invalid",
            "missing required field host",
        ),
        ("host: broker-a.invalid", "host: ''", "must not be empty"),
        (
            "host: broker-a.invalid",
            "host: mqtt://broker-a.invalid",
            "give the host only",
        ),
        ("host: broker-a.invalid", "host: 123", "string"),
    ] {
        let error = Fixture::new(&BROKERS.replace(from, to), RULES).error();
        assert!(
            error.contains("brokers.yaml:") && error.contains(expected),
            "{error}"
        );
    }
    for (from, to, expected) in [
        ("in: edge", "in: edg", "did you mean edge?"),
        ("out: hub", "out: hu", "did you mean hub?"),
        ("in: edge", "other: edge", "missing required field in"),
        ("out: hub", "other: hub", "missing required field out"),
        (
            "topic: home/+/temperature",
            "other: home/x",
            "missing required field topic",
        ),
        ("topic: home/+/temperature", "topic: ''", "non-empty"),
        (
            "topic: home/+/temperature",
            "topic: a/#/b",
            "alone and last",
        ),
        ("topic: home/+/temperature", "topic: a/a#", "alone and last"),
        ("topic: home/+/temperature", "topic: a/b+", "alone"),
        (
            "topic: home/+/temperature",
            "topic: \"a\\0b\"",
            "without NUL",
        ),
    ] {
        let error = Fixture::new(BROKERS, &RULES.replace(from, to)).error();
        assert!(
            error.contains("rules.yaml:") && error.contains(expected),
            "{error}"
        );
    }
    for (extra, expected) in [
        ("    topic_prefix: site\n", "append /"),
        ("    topic_prefix: '+/'\n", "wildcards"),
        ("    typo: x\n", "unknown field"),
        ("    prefix: false\n", "string"),
    ] {
        let error = Fixture::new(BROKERS, &format!("{RULES}{extra}")).error();
        assert!(
            error.contains("rules.yaml:") && error.contains(expected),
            "{error}"
        );
    }
    let duplicate = format!(
        "{RULES}  - in: edge\n    out: hub\n    topic: home/+/temperature\n    prefix: different\n"
    );
    assert!(
        Fixture::new(BROKERS, &duplicate)
            .error()
            .contains("duplicate rule")
    );
    let aliases = BROKERS.replace("hub.example.invalid", "BROKER-A.INVALID");
    assert!(
        Fixture::new(&aliases, RULES)
            .error()
            .contains("immediate self-loop")
    );
    assert!(
        Fixture::new(&aliases, &format!("{RULES}    topic_prefix: site/\n"))
            .load()
            .is_ok()
    );
}

#[test]
fn roots_positions_flow_aliases_and_utf8() {
    for bad in [
        "{}",
        "null",
        "42",
        "brokers: []\nextra: []",
        "brokers: {}",
        "[]\n---\n[]",
        "brokers: [",
    ] {
        let error = Fixture::new(bad, RULES).error();
        assert!(
            error.contains("brokers.yaml:") && !error.contains(":0:"),
            "{error}"
        );
    }
    let fixture = Fixture::new(
        "[{name: edge, host: broker-a.invalid}, {name: hub, host: hub.example.invalid}]",
        "[{in: edge, out: hub, topic: 'a/?'}]",
    );
    assert!(fixture.load().is_ok());
    let error = Fixture::new(
        "brokers:\n  - name: edge\n    host: broker-a.invalid\n    port: '${BAD}'\n",
        "[]",
    )
    .env(&|_| Some("invalid".to_owned()))
    .unwrap_err()
    .to_string();
    assert!(
        error.contains("brokers.yaml:4:11")
            && error.contains("brokers[0].port")
            && error.contains("env:BAD"),
        "{error}"
    );
    let flow = Fixture::new("[{name: edge, host: broker-a.invalid, port: 0}]", "[]").error();
    assert!(flow.contains("brokers.yaml:1:45"), "{flow}");
    let alias = Fixture::new(
        "- name: edge\n  host: &host broker-a.invalid\n- name: hub\n  host: *host\n",
        "[]",
    );
    assert!(alias.load().is_ok());
    let fixture = Fixture::new(BROKERS, RULES);
    fs::write(fixture.dir.path().join("rules.yaml"), [0xff]).unwrap();
    assert!(fixture.error().contains("UTF-8"));
}

#[test]
fn every_warning_is_positioned_and_nonfatal() {
    for (extra, expected) in [
        ("    username: ${GENERATED}\n", "username without"),
        ("    password: ${GENERATED}\n", "password without"),
        ("    queue: 20\n", "queue set while"),
        ("    tls: true\n    port: 1883\n", "port/TLS"),
        ("    port: 8883\n", "port/TLS"),
        ("    tls: {insecure_skip_verify: true}\n", "DISABLED"),
    ] {
        let fixture = Fixture::new(&format!("{BROKERS}{extra}"), RULES);
        let value = format!("generated-{}", fixture.dir.path().display());
        let snapshot = fixture.env(&|_| Some(value.clone())).unwrap();
        assert!(
            snapshot
                .warnings
                .iter()
                .any(|w| w.contains("brokers.yaml:") && w.contains(expected)),
            "{:?}",
            snapshot.warnings
        );
        assert!(!snapshot.check_report().contains(&value));
    }
    let unused = Fixture::new(
        &format!("{BROKERS}  - name: spare\n    host: spare.invalid\n    unique: true\n"),
        RULES,
    )
    .load()
    .unwrap();
    assert!(unused.warnings.iter().any(|w| w.contains("not referenced")));
    let case = Fixture::new(
        &format!("{BROKERS}  - name: EDGE\n    host: spare.invalid\n"),
        RULES,
    )
    .load()
    .unwrap();
    assert!(case.warnings.iter().any(|w| w.contains("only by case")));
}

#[test]
fn resolution_uniformly_covers_fields_without_recursive_expansion() {
    let fixture = Fixture::new(
        "brokers:\n  - name: ${NAME}\n    host: ${HOST}\n    port: ${PORT}\n    unique: ${UNIQUE}\n    username: ${USER}\n    password: ${PW}\n    throttle: ${RATE}\n    queue: ${QUEUE}\n    tls:\n      ca_file: ${CA}\n      insecure_skip_verify: ${SKIP}\n  - name: hub\n    host: hub.example.invalid\n",
        "rules:\n  - in: ${NAME}\n    out: ${OUT}\n    topic: ${TOPIC}\n    prefix: ${PREFIX}\n    topic_prefix: ${TP}\n",
    );
    let ca = fixture.dir.path().join("ca");
    fs::write(&ca, "").unwrap();
    let generated = format!("generated-{}", fixture.dir.path().display());
    let snapshot = fixture
        .env(&|name| {
            Some(match name {
                "NAME" => "edge".into(),
                "HOST" => "broker-a.invalid".into(),
                "PORT" => "8883".into(),
                "UNIQUE" => "true".into(),
                "USER" | "PW" => generated.clone(),
                "RATE" => "10 per 6s".into(),
                "QUEUE" => "20".into(),
                "CA" => ca.display().to_string(),
                "SKIP" => "false".into(),
                "OUT" => "hub".into(),
                "TOPIC" => "home/?".into(),
                "PREFIX" => "${NOT_RECURSIVE}".into(),
                "TP" => "site/".into(),
                _ => return None,
            })
        })
        .unwrap();
    assert_eq!(snapshot.brokers[0].effective_port(), 8883);
    assert!(snapshot.brokers[0].unique);
    assert_eq!(snapshot.rules[0].prefix, "${NOT_RECURSIVE}");
    let report = snapshot.check_report();
    for field in [
        "NAME", "HOST", "PORT", "UNIQUE", "USER", "PW", "RATE", "QUEUE", "CA", "SKIP", "OUT",
        "TOPIC", "PREFIX", "TP",
    ] {
        assert!(report.contains(&format!("env:{field}")), "{report}");
    }
    assert!(!report.contains(&generated));
    assert!(!format!("{snapshot:?}").contains(&generated));
    let tls = Fixture::new(&format!("{BROKERS}    tls: ${{TLS}}\n"), RULES)
        .env(&|_| Some("true".into()))
        .unwrap();
    assert_eq!(tls.brokers[1].effective_port(), 8883);
}

#[test]
fn resolution_errors_preserve_source_and_field_and_never_values() {
    for (input, expected) in [
        ("${MISSING}", "environment variable MISSING is unset"),
        ("pre${X}post", "partial interpolation"),
        ("${X}${Y}", "partial interpolation"),
        ("file:/not-present/value", "cannot read file:"),
    ] {
        let error = Fixture::new(&BROKERS.replace("broker-a.invalid", input), RULES).error();
        assert!(
            error.contains(expected)
                && error.contains("brokers[0].host")
                && error.contains("brokers.yaml:3:"),
            "{error}"
        );
    }
    for (field, input, expected) in [
        ("port", "banana", "integer port"),
        ("queue", "0", "positive integer"),
        ("unique", "banana", "boolean"),
        ("throttle", "0/6s", "positive throttle"),
        ("tls", "false", "TLS options"),
    ] {
        let fixture = Fixture::new(&format!("{BROKERS}    {field}: ${{INVALID}}\n"), RULES);
        let error = fixture
            .env(&|_| Some(input.into()))
            .unwrap_err()
            .to_string();
        assert!(
            error.contains("env:INVALID") && error.contains(field) && error.contains(expected),
            "{error}"
        );
        if input == "banana" {
            assert!(!error.contains(input), "{error}");
        }
    }
}

#[cfg(unix)]
#[test]
fn file_permissions_and_literal_credential_warning() {
    use std::os::unix::fs::PermissionsExt;
    let fixture = Fixture::new(BROKERS, RULES);
    let target = fixture.dir.path().join("indirect");
    let generated = format!("generated-{}", fixture.dir.path().display());
    fs::write(&target, format!("{generated}\n\n")).unwrap();
    for (mode, field, accepted, message) in [
        (0o666, "host", false, "world-writable"),
        (0o644, "password", false, "0600 or 0400"),
        (0o640, "username", false, "0600 or 0400"),
        (0o600, "password", true, ""),
        (0o400, "username", true, ""),
    ] {
        fs::set_permissions(&target, fs::Permissions::from_mode(mode)).unwrap();
        let config = if field == "host" {
            BROKERS.replace("broker-a.invalid", &format!("file:{}", target.display()))
        } else {
            format!("{BROKERS}    {field}: file:{}\n", target.display())
        };
        fs::write(fixture.dir.path().join("brokers.yaml"), config).unwrap();
        let result = fixture.load();
        if accepted {
            let snapshot = result.unwrap();
            let secret = if field == "password" {
                snapshot.brokers[1].password.as_ref()
            } else {
                snapshot.brokers[1].username.as_ref()
            }
            .unwrap();
            assert_eq!(secret.expose(), format!("{generated}\n"));
            assert!(!snapshot.check_report().contains(&generated));
            assert!(snapshot.check_report().contains("file:"));
        } else {
            let error = result.unwrap_err().to_string();
            assert!(
                error.contains(message)
                    && error.contains("brokers.yaml:")
                    && error.contains("file:"),
                "{error}"
            );
        }
    }
    fs::set_permissions(&target, fs::Permissions::from_mode(0o600)).unwrap();
    // All non-credential scalar fields use the same file resolution path.
    for (field, value) in [
        ("port", "1883"),
        ("unique", "true"),
        ("throttle", "2/1s"),
        ("queue", "10"),
        ("tls", "true"),
    ] {
        fs::write(&target, value).unwrap();
        fs::write(
            fixture.dir.path().join("brokers.yaml"),
            format!("{BROKERS}    {field}: file:{}\n", target.display()),
        )
        .unwrap();
        assert!(fixture.load().is_ok(), "{field}");
    }
    fs::write(&target, "broker-a.invalid\n").unwrap();
    fs::write(
        fixture.dir.path().join("brokers.yaml"),
        BROKERS.replace("broker-a.invalid", &format!("file:{}", target.display())),
    )
    .unwrap();
    assert!(fixture.load().is_ok());
    fs::write(
        fixture.dir.path().join("brokers.yaml"),
        format!("{BROKERS}    password: {generated}\n"),
    )
    .unwrap();
    fs::set_permissions(
        fixture.dir.path().join("brokers.yaml"),
        fs::Permissions::from_mode(0o644),
    )
    .unwrap();
    let snapshot = fixture.load().unwrap();
    assert!(
        snapshot
            .warnings
            .iter()
            .any(|w| w.contains("literal password") && w.contains("brokers.yaml:"))
    );
    assert!(!snapshot.check_report().contains(&generated));
}

#[test]
fn search_order_does_not_fall_back_from_explicit_paths() {
    let env = |name: &str| match name {
        "MQTTXCHANGE_BROKERS" => Some("env.yaml".into()),
        "XDG_CONFIG_HOME" => Some("xdg".into()),
        _ => None,
    };
    assert_eq!(
        discover(Some("flag.yaml".into()), "brokers", &env, &|_| false).unwrap(),
        Path::new("flag.yaml")
    );
    assert_eq!(
        discover(None, "brokers", &env, &|_| false).unwrap(),
        Path::new("env.yaml")
    );
    assert_eq!(
        discover(None, "rules", &env, &|_| true).unwrap(),
        Path::new("rules.yaml")
    );
    assert_eq!(
        discover(None, "rules", &env, &|p| p != Path::new("rules.yaml")).unwrap(),
        Path::new("xdg/mqttxchange/rules.yaml")
    );
    assert_eq!(
        discover(None, "rules", &|_| None, &|p| p.is_absolute()).unwrap(),
        Path::new("/etc/mqttxchange/rules.yaml")
    );
    assert!(discover(None, "rules", &|_| None, &|_| false).is_err());
}

#[test]
fn cli_check_success_failure_and_redaction_at_every_level() {
    let fixture = Fixture::new(
        &format!("{BROKERS}    username: ${{GENERATED}}\n    password: ${{GENERATED}}\n"),
        RULES,
    );
    let generated = format!("generated-{}", fixture.dir.path().display());
    for level in ["off", "error", "warn", "info", "debug", "trace"] {
        let output = Command::new(env!("CARGO_BIN_EXE_mqttxchange"))
            .current_dir(fixture.dir.path())
            .env("GENERATED", &generated)
            .args(["--check", "--log-level", level])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(
            stdout.contains("config OK: 2 brokers, 1 rules") && stdout.contains("env:GENERATED")
        );
        assert!(!stdout.contains(&generated) && !stderr.contains(&generated));
        if level == "info" {
            assert!(stderr.contains("configuration validated") && stderr.contains("broker="));
        }
    }
    fs::write(
        fixture.dir.path().join("rules.yaml"),
        RULES.replace("out: hub", "out: missing"),
    )
    .unwrap();
    let output = Command::new(env!("CARGO_BIN_EXE_mqttxchange"))
        .current_dir(fixture.dir.path())
        .env("GENERATED", &generated)
        .arg("--check")
        .output()
        .unwrap();
    assert_eq!(output.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&output.stderr).contains("did you mean"));
}

//! Additional file-source and redaction boundary coverage.
#![allow(clippy::unwrap_used)]
use mqttxchange::config::Snapshot;
use std::{fmt::Write, fs};

#[cfg(unix)]
#[test]
fn file_sources_cover_tls_paths_and_every_rule_field() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().unwrap();
    let brokers = dir.path().join("brokers.yaml");
    let rules = dir.path().join("rules.yaml");
    let ca = dir.path().join("trust");
    let indirect = dir.path().join("path");
    fs::write(&ca, "").unwrap();
    fs::write(&indirect, format!("{}\n", ca.display())).unwrap();
    fs::set_permissions(&indirect, fs::Permissions::from_mode(0o644)).unwrap();
    fs::write(
        &brokers,
        format!(
            "- name: edge\n  host: broker-a.invalid\n  tls:\n    ca_file: file:{}\n    client_cert: file:{}\n    client_key: file:{}\n- name: hub\n  host: hub.example.invalid\n",
            indirect.display(), indirect.display(), indirect.display()
        ),
    ).unwrap();
    let mut yaml = String::from("rules:\n  - ");
    for (index, (field, value)) in [
        ("in", "edge"),
        ("out", "hub"),
        ("topic", "home/+/temp"),
        ("prefix", "edge:"),
        ("topic_prefix", "site/"),
    ]
    .iter()
    .enumerate()
    {
        let target = dir.path().join(field);
        fs::write(&target, format!("{value}\r\n")).unwrap();
        fs::set_permissions(&target, fs::Permissions::from_mode(0o644)).unwrap();
        if index != 0 {
            yaml.push_str("    ");
        }
        writeln!(yaml, "{field}: file:{}", target.display()).unwrap();
    }
    fs::write(&rules, yaml).unwrap();
    let snapshot = Snapshot::load_with_env(&brokers, &rules, &|_| None).unwrap();
    assert_eq!(snapshot.rules[0].input, "edge");
    assert_eq!(snapshot.rules[0].output, "hub");
    assert_eq!(snapshot.rules[0].topic, "home/+/temp");
    assert_eq!(snapshot.rules[0].prefix, "edge:");
    assert_eq!(snapshot.rules[0].topic_prefix, "site/");
    assert_eq!(snapshot.brokers[0].effective_port(), 8883);
    assert_eq!(snapshot.brokers[1].effective_port(), 1883);
    assert_eq!(snapshot.check_report().matches(": file:").count(), 8);
}

#[test]
fn parser_errors_and_wrong_credential_types_do_not_echo_values() {
    let dir = tempfile::tempdir().unwrap();
    let brokers = dir.path().join("brokers.yaml");
    let rules = dir.path().join("rules.yaml");
    let generated = format!("generated-{}", dir.path().display());
    fs::write(&rules, "[]").unwrap();
    for input in [
        format!("- name: edge\n  host: broker-a.invalid\n  password: [{generated}]\n"),
        format!("- name: edge\n  host: broker-a.invalid\n  password: [\"{generated}\"\n"),
        format!(
            "- name: edge\n  host: broker-a.invalid\n  password:\n    {generated}: ${{UNSET}}\n"
        ),
    ] {
        fs::write(&brokers, input).unwrap();
        let error = Snapshot::load_with_env(&brokers, &rules, &|_| None)
            .unwrap_err()
            .to_string();
        assert!(error.contains("brokers.yaml:"));
        assert!(!error.contains(&generated));
    }
}

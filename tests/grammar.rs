//! Table-driven grammar and YAML backend contract tests.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use mqttxchange::config::{
    brokers::Broker,
    duration::Window,
    secret::Secret,
    throttle::{Queue, Throttle},
};
use std::{str::FromStr, time::Duration};

#[test]
fn every_duration_spelling_and_malformed_case() {
    for (units, millis) in [
        (
            vec![
                "ms",
                "msec",
                "msecs",
                "milli",
                "millis",
                "millisecond",
                "milliseconds",
            ],
            1,
        ),
        (vec!["s", "sec", "secs", "second", "seconds"], 1000),
        (vec!["m", "min", "mins", "minute", "minutes"], 60_000),
        (vec!["h", "hr", "hrs", "hour", "hours"], 3_600_000),
    ] {
        for unit in units {
            for spelling in [
                format!("6{unit}"),
                format!("6 {unit}"),
                format!("6 {}", unit.to_uppercase()),
            ] {
                assert_eq!(
                    Window::from_str(&spelling).unwrap().0,
                    Duration::from_millis(6 * millis),
                    "{spelling}"
                );
            }
        }
    }
    assert_eq!(
        "0.5s".parse::<Window>().unwrap().0,
        Duration::from_millis(500)
    );
    for bad in [
        "",
        "s",
        "0s",
        "-1s",
        "1d",
        "NaNs",
        "infh",
        "1e3s",
        "1.2.3s",
        "2",
        "1 s extra",
        "1.s",
        "0.0000000001s",
        "999999999999999999999999999999999999999999h",
    ] {
        let error = bad.parse::<Window>().unwrap_err().to_string();
        assert!(error.contains("accepted units"), "{bad}: {error}");
    }
}

#[test]
fn throttle_and_queue_tables() {
    for text in ["10/6s", "10 / 6 seconds", "10 per 6s", "10 PER 6 S"] {
        assert_eq!(
            text.parse::<Throttle>().unwrap(),
            Throttle::Limited {
                count: 10,
                window: Window(Duration::from_secs(6))
            }
        );
    }
    assert_eq!(
        "6s".parse::<Throttle>().unwrap(),
        "1/6s".parse::<Throttle>().unwrap()
    );
    for text in ["none", "unlimited", "NONE"] {
        assert_eq!(text.parse::<Throttle>().unwrap(), Throttle::Unlimited);
        assert_eq!(text.parse::<Queue>().unwrap(), Queue::Unlimited);
    }
    for bad in [
        "0/6s",
        "-1/6s",
        "1.5/6s",
        "10//6s",
        "10/0s",
        "0s",
        "1/6d",
        "1 per",
        "18446744073709551616/1s",
    ] {
        assert!(bad.parse::<Throttle>().is_err(), "{bad}");
    }
    assert_eq!("23".parse::<Queue>().unwrap(), Queue::Limited(23));
    for bad in ["0", "-1", "1.5", "", "1s", "18446744073709551616"] {
        assert!(bad.parse::<Queue>().is_err(), "{bad}");
    }
}

#[test]
fn yaml_backend_honours_deny_unknown_fields_and_positions() {
    let error = yaml_serde::from_str::<Broker>("name: edge\nhost: broker-a.invalid\nextra: 1\n")
        .unwrap_err();
    assert!(error.to_string().contains("unknown field"));
    let position = error.location().unwrap();
    assert_eq!((position.line(), position.column()), (3, 1));
    let syntax =
        yaml_serde::from_str::<yaml_serde::Value>("brokers: [\n  name: edge\n").unwrap_err();
    let position = syntax.location().unwrap();
    assert!(position.line() >= 2 && position.column() >= 1);
}

#[test]
fn secret_redacts_and_refuses_serialization() {
    let value = format!(
        "generated-{}",
        tempfile::tempdir().unwrap().path().display()
    );
    let secret = Secret::new(value.clone());
    assert_eq!(format!("{secret:?}"), "<redacted>");
    assert_eq!(format!("{secret}"), "<redacted>");
    assert_eq!(secret.expose(), value);
    let error = yaml_serde::to_string(&secret).unwrap_err().to_string();
    assert!(!error.contains(&value));
    assert!(error.contains("forbidden"));
}

//! Explicit opt-in shared by the real-broker tests, before any engine probe.
use std::{
    ffi::OsStr,
    process::{Command, Stdio},
};

fn select_engine(
    test: &str,
    setting: Option<&OsStr>,
    probe: impl FnOnce() -> Option<&'static str>,
) -> Option<&'static str> {
    if setting != Some(OsStr::new("1")) {
        println!(
            "SKIP {test}: MQTTX_REQUIRE_LIVE=1 not set; run scripts/live-smoke.sh on a container host"
        );
        return None;
    }
    Some(probe().expect("live test required but no usable podman/docker engine"))
}

pub fn engine(test: &str) -> Option<&'static str> {
    select_engine(
        test,
        std::env::var_os("MQTTX_REQUIRE_LIVE").as_deref(),
        || {
            ["podman", "docker"].into_iter().find(|engine| {
                Command::new(engine)
                    .arg("info")
                    .stdout(Stdio::null())
                    .stderr(Stdio::null())
                    .status()
                    .is_ok_and(|status| status.success())
            })
        },
    )
}

#[test]
fn disabled_never_probes_even_an_available_engine() {
    for setting in [None, Some(""), Some("0"), Some("true")] {
        assert_eq!(
            select_engine("gate", setting.map(OsStr::new), || {
                panic!("disabled live test probed the engine")
            }),
            None
        );
    }
}

#[test]
fn enabled_uses_the_engine() {
    assert_eq!(
        select_engine("gate", Some(OsStr::new("1")), || Some("podman")),
        Some("podman")
    );
}

#[test]
#[should_panic(expected = "live test required but no usable podman/docker engine")]
fn enabled_without_an_engine_fails_instead_of_skipping() {
    select_engine("gate", Some(OsStr::new("1")), || None);
}

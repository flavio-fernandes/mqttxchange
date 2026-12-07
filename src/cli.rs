//! CLI and deterministic configuration discovery for offline checking.
use crate::config::Snapshot;
use clap::Parser;
use std::{io::IsTerminal, path::PathBuf};

/// Validate an MQTT exchange configuration without contacting any broker.
#[derive(Debug, Parser)]
#[command(version, about)]
pub struct Cli {
    /// Broker YAML path (overrides `MQTTXCHANGE_BROKERS` and search paths).
    #[arg(long)]
    pub brokers: Option<PathBuf>,
    /// Rules YAML path (overrides `MQTTXCHANGE_RULES` and search paths).
    #[arg(long)]
    pub rules: Option<PathBuf>,
    /// Validate both files, print provenance and exit without networking.
    #[arg(long)]
    pub check: bool,
    /// Logging threshold; `RUST_LOG` applies when this is omitted.
    #[arg(long, value_parser = ["error", "warn", "info", "debug", "trace", "off"])]
    pub log_level: Option<String>,
}

/// Startup errors, without untrusted configuration values.
#[derive(Debug, thiserror::Error)]
pub enum CliError {
    /// No configuration was found in the documented search paths.
    #[error("{0}:1:1: configuration not found; set an explicit path or MQTTXCHANGE variable")]
    NotFound(String),
    /// A located configuration did not validate.
    #[error(transparent)]
    Config(#[from] crate::config::ConfigError),
    /// This phase intentionally does not contain a network runtime.
    #[error("runtime is not implemented yet; use --check for offline validation")]
    RuntimeUnavailable,
    /// Invalid filter or already initialized logging.
    #[error("cannot initialize logging; expected a valid RUST_LOG filter")]
    Logging,
}

/// Discover a file with injectable environment and filesystem predicates.
///
/// # Errors
/// Returns `NotFound` if no default exists. Explicit and environment paths never fall back.
pub fn discover(
    explicit: Option<PathBuf>,
    kind: &str,
    env: &impl Fn(&str) -> Option<String>,
    exists: &impl Fn(&std::path::Path) -> bool,
) -> Result<PathBuf, CliError> {
    if let Some(path) = explicit {
        return Ok(path);
    }
    if let Some(path) = env(&format!("MQTTXCHANGE_{}", kind.to_ascii_uppercase())) {
        return Ok(PathBuf::from(path));
    }
    let filename = format!("{kind}.yaml");
    let mut candidates = vec![PathBuf::from(&filename)];
    if let Some(xdg) = env("XDG_CONFIG_HOME") {
        candidates.push(PathBuf::from(xdg).join("mqttxchange").join(&filename));
    }
    candidates.push(PathBuf::from("/etc/mqttxchange").join(&filename));
    candidates
        .into_iter()
        .find(|path| exists(path))
        .ok_or(CliError::NotFound(filename))
}

/// Run the currently supported offline command, emitting one-shot lifecycle diagnostics.
///
/// # Errors
/// Returns configuration, discovery or startup errors for the main shim to map to exit 1.
pub fn run(cli: Cli) -> Result<(), CliError> {
    let filter = match cli.log_level {
        Some(level) => tracing_subscriber::EnvFilter::try_new(level),
        None => tracing_subscriber::EnvFilter::try_new(
            std::env::var("RUST_LOG").unwrap_or_else(|_| "info".to_owned()),
        ),
    }
    .map_err(|_| CliError::Logging)?;
    tracing_subscriber::fmt()
        .with_env_filter(filter)
        .with_writer(std::io::stderr)
        .with_ansi(std::io::stderr().is_terminal())
        .without_time()
        .try_init()
        .map_err(|_| CliError::Logging)?;
    if !cli.check {
        return Err(CliError::RuntimeUnavailable);
    }
    let env = |name: &str| std::env::var(name).ok();
    let brokers = discover(cli.brokers, "brokers", &env, &|p| p.is_file())?;
    let rules = discover(cli.rules, "rules", &env, &|p| p.is_file())?;
    let snapshot = Snapshot::load(&brokers, &rules)?;
    tracing::info!(
        broker = "",
        session = "",
        rule = "",
        topic = "",
        bytes = 0,
        dir = "",
        brokers = snapshot.brokers.len(),
        rules = snapshot.rules.len(),
        "configuration validated; offline check complete"
    );
    for warning in &snapshot.warnings {
        tracing::warn!(broker = "", session = "", rule = "", topic = "", bytes = 0, dir = "", diagnostic = %warning, "configuration warning; startup permitted");
    }
    print!("{}", snapshot.check_report());
    Ok(())
}

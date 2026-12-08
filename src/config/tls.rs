//! TLS configuration only; certificate loading for transport comes later.
use serde::Deserialize;
use std::path::PathBuf;

/// System roots (`true`) or explicit TLS options.
#[derive(Debug, Deserialize, PartialEq, Eq, Clone)]
#[serde(untagged, deny_unknown_fields)]
pub enum Tls {
    /// Only `true` is accepted by configuration validation.
    System(bool),
    /// Additional trust and mutual-authentication settings.
    Options(TlsOptions),
}

/// Optional files are checked for readability during offline validation.
#[derive(Debug, Deserialize, Default, PartialEq, Eq, Clone)]
#[serde(deny_unknown_fields)]
pub struct TlsOptions {
    /// Custom trust store path.
    pub ca_file: Option<PathBuf>,
    /// Client certificate path, paired with `client_key`.
    pub client_cert: Option<PathBuf>,
    /// Client private key path, paired with `client_cert`.
    pub client_key: Option<PathBuf>,
    /// Disable peer verification; intentionally warned about.
    #[serde(default)]
    pub insecure_skip_verify: bool,
}

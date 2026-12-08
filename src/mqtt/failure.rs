//! One classification of connection failures, shared by sessions and `--probe`,
//! so a TLS rejection can never be reported as a timeout or a network error.
use rumqttc::{
    TlsError,
    v5::{ConnectionError, mqttbytes::v5::ConnectReturnCode},
};
use rustls::{AlertDescription, CertificateError};

/// Why a connection attempt did not reach an accepted CONNACK.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// CONNACK refused the credentials or the client's authorization.
    Authentication,
    /// CONNACK refused for a reason other than authentication.
    Refused,
    /// TLS handshake or certificate failure, with a stable reason label.
    Tls(&'static str),
    /// No answer within the connection timeout.
    Timeout,
    /// Name resolution, TCP connect, reset or protocol failure.
    Network,
}

impl Failure {
    /// Stable label used as `state=` in logs and `result=` in probe output.
    #[must_use]
    pub fn label(self) -> &'static str {
        match self {
            Self::Authentication => "auth-failure",
            Self::Refused => "refused",
            Self::Tls(_) => "tls-failure",
            Self::Timeout => "timeout",
            Self::Network => "unreachable",
        }
    }
    /// TLS reason label, when this is a TLS failure.
    #[must_use]
    pub fn reason(self) -> Option<&'static str> {
        match self {
            Self::Tls(reason) => Some(reason),
            _ => None,
        }
    }
}

/// Classify a rumqttc error without formatting it (raw errors are never logged).
#[must_use]
pub fn classify(error: &ConnectionError) -> Failure {
    match error {
        ConnectionError::ConnectionRefused(
            ConnectReturnCode::BadUserNamePassword
            | ConnectReturnCode::NotAuthorized
            | ConnectReturnCode::BadAuthenticationMethod
            | ConnectReturnCode::Banned,
        ) => Failure::Authentication,
        ConnectionError::ConnectionRefused(_) => Failure::Refused,
        ConnectionError::Timeout(_) => Failure::Timeout,
        ConnectionError::Tls(TlsError::TLS(error)) => Failure::Tls(reason(error)),
        ConnectionError::Tls(TlsError::Io(error)) => {
            Failure::Tls(inner(error).map_or("handshake-failed", reason))
        }
        ConnectionError::Tls(_) => Failure::Tls("handshake-failed"),
        // A TLS 1.3 server rejects a client certificate after the client's side
        // of the handshake finished, so the alert arrives on the first read.
        ConnectionError::Io(error) => inner(error).map_or(
            if error.kind() == std::io::ErrorKind::TimedOut {
                Failure::Timeout
            } else {
                Failure::Network
            },
            |error| Failure::Tls(reason(error)),
        ),
        _ => Failure::Network,
    }
}

fn inner(error: &std::io::Error) -> Option<&rustls::Error> {
    error.get_ref()?.downcast_ref::<rustls::Error>()
}

fn reason(error: &rustls::Error) -> &'static str {
    use rustls::Error;
    match error {
        Error::InvalidCertificate(CertificateError::UnknownIssuer) => "certificate-unknown-issuer",
        Error::InvalidCertificate(
            CertificateError::NotValidForName | CertificateError::NotValidForNameContext { .. },
        ) => "certificate-name-mismatch",
        Error::InvalidCertificate(
            CertificateError::Expired | CertificateError::ExpiredContext { .. },
        ) => "certificate-expired",
        Error::InvalidCertificate(_) => "certificate-invalid",
        Error::AlertReceived(AlertDescription::CertificateRequired) => {
            "client-certificate-required"
        }
        Error::AlertReceived(
            AlertDescription::BadCertificate
            | AlertDescription::UnknownCA
            | AlertDescription::CertificateUnknown
            | AlertDescription::UnsupportedCertificate
            | AlertDescription::AccessDenied,
        ) => "client-certificate-rejected",
        Error::AlertReceived(_) => "alert-received",
        Error::InvalidMessage(_) | Error::InappropriateMessage { .. } => "peer-not-speaking-tls",
        Error::PeerIncompatible(_) => "peer-incompatible",
        _ => "handshake-failed",
    }
}

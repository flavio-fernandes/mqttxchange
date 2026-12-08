//! rustls client configuration for the `tls:` broker option. The schema is
//! unchanged from the native-tls backend: `true` is the system trust store;
//! `ca_file` adds PEM anchors to it; `client_cert`/`client_key` are a PEM chain
//! and a PKCS#8 PEM key; `insecure_skip_verify` accepts any server certificate.
use crate::config::tls::Tls;
use rustls::{
    ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, aws_lc_rs, verify_tls12_signature, verify_tls13_signature},
    pki_types::{
        CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, ServerName, UnixTime, pem::PemObject,
    },
};
use std::{path::Path, sync::Arc};

/// Local TLS material that cannot be used. Names the `tls.` field, never a
/// path, file content or raw library error.
#[derive(Debug, thiserror::Error)]
pub enum TlsSetupError {
    /// The file could not be read at connect-configuration time.
    #[error("tls.{0}: cannot read file; expected a readable PEM file")]
    Read(&'static str),
    /// The file holds no usable PEM item of the expected kind.
    #[error("tls.{0}: no valid PEM {1} found")]
    Pem(&'static str, &'static str),
    /// rustls rejected the certificate/key pair (for example, they do not match).
    #[error("tls.client_cert/client_key: certificate and key do not form a usable identity")]
    Identity,
    /// The crypto provider offered no supported protocol version.
    #[error("TLS backend has no supported protocol version")]
    Protocol,
}

/// Build the rustls client configuration for one broker entry.
///
/// # Errors
/// Unreadable or malformed CA, certificate or key files.
pub fn client_config(tls: &Tls) -> Result<Arc<ClientConfig>, TlsSetupError> {
    let provider = Arc::new(aws_lc_rs::default_provider());
    let builder = ClientConfig::builder_with_provider(provider.clone())
        .with_safe_default_protocol_versions()
        .map_err(|_| TlsSetupError::Protocol)?;
    let options = match tls {
        Tls::Options(options) => Some(options),
        Tls::System(_) => None,
    };
    let builder = if options.is_some_and(|o| o.insecure_skip_verify) {
        builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AcceptAnyServer(provider)))
    } else {
        let mut roots = RootCertStore::empty();
        // Unreadable system bundles are skipped, as OpenSSL does; an empty
        // store makes every handshake fail with a named certificate error.
        let system = rustls_native_certs::load_native_certs();
        roots.add_parsable_certificates(system.certs);
        if let Some(path) = options.and_then(|o| o.ca_file.as_deref()) {
            for cert in certificates(path, "ca_file")? {
                roots
                    .add(cert)
                    .map_err(|_| TlsSetupError::Pem("ca_file", "CA certificate"))?;
            }
        }
        builder.with_root_certificates(roots)
    };
    let identity = options.and_then(|o| o.client_cert.as_deref().zip(o.client_key.as_deref()));
    let config = match identity {
        Some((cert, key)) => {
            let chain = certificates(cert, "client_cert")?;
            let pem = zeroize::Zeroizing::new(
                std::fs::read(key).map_err(|_| TlsSetupError::Read("client_key"))?,
            );
            let key = PrivatePkcs8KeyDer::from_pem_slice(&pem)
                .map_err(|_| TlsSetupError::Pem("client_key", "PKCS#8 private key"))?;
            builder
                .with_client_auth_cert(chain, PrivateKeyDer::Pkcs8(key))
                .map_err(|_| TlsSetupError::Identity)?
        }
        None => builder.with_no_client_auth(),
    };
    Ok(Arc::new(config))
}

fn certificates(
    path: &Path,
    field: &'static str,
) -> Result<Vec<CertificateDer<'static>>, TlsSetupError> {
    let pem = std::fs::read(path).map_err(|_| TlsSetupError::Read(field))?;
    let certs = CertificateDer::pem_slice_iter(&pem)
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| TlsSetupError::Pem(field, "certificate"))?;
    if certs.is_empty() {
        return Err(TlsSetupError::Pem(field, "certificate"));
    }
    Ok(certs)
}

/// `insecure_skip_verify: true`: any certificate and any name are accepted.
/// Handshake signatures are still checked, so the session key is the peer's.
#[derive(Debug)]
struct AcceptAnyServer(Arc<CryptoProvider>);

impl ServerCertVerifier for AcceptAnyServer {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

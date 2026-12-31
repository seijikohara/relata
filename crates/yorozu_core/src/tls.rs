//! The encryption of the connections, and the check of the certificates.

use std::{
    io,
    path::Path,
    sync::{Arc, OnceLock},
};

use rustls::{
    ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, aws_lc_rs, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, ServerName, UnixTime, pem::PemObject as _},
};

use crate::{Error, Tls};

/// Selects the cryptography for all libraries of this crate. Another crate of
/// the app can enable a second implementation, so rustls cannot select one.
pub(crate) fn prepare() {
    // The call fails only if the app already selected an implementation.
    let _ = CryptoProvider::install_default(aws_lc_rs::default_provider());
}

/// Returns the settings of rustls, or `None` without encryption.
pub(crate) fn client_config(tls: &Tls) -> Result<Option<ClientConfig>, Error> {
    let builder = ClientConfig::builder_with_provider(Arc::new(aws_lc_rs::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|error| Error::Tls(error.to_string()))?;
    let builder = match tls {
        Tls::Off => return Ok(None),
        Tls::Unverified => builder
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCertificate)),
        Tls::Verified { ca_file } => {
            let mut roots = RootCertStore::empty();
            roots.add_parsable_certificates(authorities(ca_file.as_deref())?);
            builder.with_root_certificates(roots)
        }
    };
    Ok(Some(builder.with_no_client_auth()))
}

/// Returns the trusted certificate authorities of the file, or of macOS.
pub(crate) fn authorities(ca_file: Option<&Path>) -> Result<Vec<CertificateDer<'static>>, Error> {
    static SYSTEM: OnceLock<Vec<CertificateDer<'static>>> = OnceLock::new();
    let Some(ca_file) = ca_file else {
        return Ok(SYSTEM
            .get_or_init(|| {
                let result = rustls_native_certs::load_native_certs();
                for error in &result.errors {
                    log::warn!("Cannot read a certificate of macOS: {error}");
                }
                usable(result.certs)
            })
            .clone());
    };
    let failed = |reason: String| Error::Tls(format!("{}: {reason}", ca_file.display()));
    let certificates = CertificateDer::pem_file_iter(ca_file)
        .and_then(Iterator::collect::<Result<Vec<_>, _>>)
        .map(usable)
        .map_err(|error| failed(error.to_string()))?;
    if certificates.is_empty() {
        return Err(failed("the file contains no PEM certificate.".to_owned()));
    }
    Ok(certificates)
}

/// Returns whether the encryption caused the error, not the network.
pub(crate) fn is_cause(error: &io::Error) -> bool {
    error
        .get_ref()
        .is_some_and(|source| source.is::<rustls::Error>())
}

/// Removes the certificates that rustls cannot use, for example very old ones.
fn usable(mut certificates: Vec<CertificateDer<'static>>) -> Vec<CertificateDer<'static>> {
    certificates.retain(|certificate| RootCertStore::empty().add(certificate.clone()).is_ok());
    certificates
}

/// Accepts every certificate. The handshake must still prove that the server
/// owns the private key.
#[derive(Debug)]
struct AnyCertificate;

impl ServerCertVerifier for AnyCertificate {
    fn verify_server_cert(
        &self,
        _: &CertificateDer<'_>,
        _: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        _: &[u8],
        _: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        Ok(ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = aws_lc_rs::default_provider().signature_verification_algorithms;
        verify_tls12_signature(message, certificate, signature, &algorithms)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        let algorithms = aws_lc_rs::default_provider().signature_verification_algorithms;
        verify_tls13_signature(message, certificate, signature, &algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        aws_lc_rs::default_provider()
            .signature_verification_algorithms
            .supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn macos_supplies_authorities() {
        prepare();
        assert!(!authorities(None).unwrap().is_empty());
        let tls = Tls::Verified { ca_file: None };
        assert!(client_config(&tls).unwrap().is_some());
        assert!(client_config(&Tls::Off).unwrap().is_none());
    }

    #[test]
    fn a_file_without_certificates_is_an_error() {
        let file = tempfile::NamedTempFile::new().unwrap();
        for path in [file.path(), Path::new("/nonexistent.pem")] {
            let error = authorities(Some(path)).unwrap_err();
            assert!(error.to_string().contains(&*path.to_string_lossy()));
        }
    }
}

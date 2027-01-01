//! The encryption of the connections, and the check of the certificates.

use std::{
    io,
    path::Path,
    sync::{Arc, OnceLock},
};

use rustls::{
    ClientConfig, DigitallySignedStruct, RootCertStore, SignatureScheme,
    client::{
        WebPkiServerVerifier,
        danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    },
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

/// Returns the settings of rustls for a library that knows only the address of the server, or
/// `None` without encryption. The certificate must belong to `host`, the name that the user
/// wrote.
pub(crate) fn client_config_for(tls: &Tls, host: &str) -> Result<Option<ClientConfig>, Error> {
    let mut config = client_config(tls)?;
    if let (Some(config), Tls::Verified { ca_file }) = (&mut config, tls) {
        let verifier = NamedServer::new(ca_file.as_deref(), host)?;
        config
            .dangerous()
            .set_certificate_verifier(Arc::new(verifier));
    }
    Ok(config)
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

/// Compares the certificate with the name that the user wrote, not with the address that a
/// library uses for the connection.
#[derive(Debug)]
struct NamedServer {
    host: ServerName<'static>,
    /// Performs the same checks as the default of rustls.
    verifier: Arc<WebPkiServerVerifier>,
}

impl NamedServer {
    fn new(ca_file: Option<&Path>, host: &str) -> Result<Self, Error> {
        let name = ServerName::try_from(host.to_owned())
            .map_err(|_| Error::Tls(format!("{host} is not the name of a server.")))?;
        let mut roots = RootCertStore::empty();
        roots.add_parsable_certificates(authorities(ca_file)?);
        let provider = Arc::new(aws_lc_rs::default_provider());
        let verifier = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider)
            .build()
            .map_err(|error| Error::Tls(error.to_string()))?;
        Ok(Self {
            host: name,
            verifier,
        })
    }
}

impl ServerCertVerifier for NamedServer {
    fn verify_server_cert(
        &self,
        certificate: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        _: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        self.verifier
            .verify_server_cert(certificate, intermediates, &self.host, ocsp_response, now)
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.verifier
            .verify_tls12_signature(message, certificate, signature)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        certificate: &CertificateDer<'_>,
        signature: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.verifier
            .verify_tls13_signature(message, certificate, signature)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.verifier.supported_verify_schemes()
    }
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
    use std::{fs, net::IpAddr, time::Duration};

    use super::*;

    /// An authority for the tests, until the year 2126. Nobody has its private key.
    const AUTHORITY: &str = "\
-----BEGIN CERTIFICATE-----
MIIBaDCCAQ6gAwIBAgIUCfaE8IhdnL0nDKm+j3j9Mx9jfUowCgYIKoZIzj0EAwIw
GTEXMBUGA1UEAwwOWW9yb3p1IFRlc3QgQ0EwIBcNMjcwMTAxMDcyNzU3WhgPMjEy
NjEyMDgwNzI3NTdaMBkxFzAVBgNVBAMMDllvcm96dSBUZXN0IENBMFkwEwYHKoZI
zj0CAQYIKoZIzj0DAQcDQgAEh0DZ1hnLDYn437ZOZtyWC6uhTVsJKbAP45ZeLKKt
idKdxg10GvXttZNgL0uF4X3ZfUJcOJvTviV14fC2NHT9saMyMDAwHQYDVR0OBBYE
FIlmioiQujeXWZJ5SKQ05Q392BZ3MA8GA1UdEwEB/wQFMAMBAf8wCgYIKoZIzj0E
AwIDSAAwRQIhANNthp8QIkymhRN44IKy047qthCrDMigup64dOOyK1OuAiBr2TRz
P2/hWaIxzaU7uP8GmG8muLbpGsIdxuVmYkN0Nw==
-----END CERTIFICATE-----";
    /// The certificate of the authority for `cassandra.example.com`.
    const CERTIFICATE: &str = "\
-----BEGIN CERTIFICATE-----
MIIBcDCCARWgAwIBAgIUSmVYHEdlbyQjMYO1pmELqvOys3owCgYIKoZIzj0EAwIw
GTEXMBUGA1UEAwwOWW9yb3p1IFRlc3QgQ0EwIBcNMjcwMTAxMDcyNzU3WhgPMjEy
NjEyMDgwNzI3NTdaMCAxHjAcBgNVBAMMFWNhc3NhbmRyYS5leGFtcGxlLmNvbTBZ
MBMGByqGSM49AgEGCCqGSM49AwEHA0IABOzvDI3Q6D8V3fKBfGnhy8ZVn4JktIGn
lHt87Kyykxi2tJVcxEmqhd1RFLXYmEiaMFlhRVAOtSqFk6L4e/Iv9vqjMjAwMCAG
A1UdEQQZMBeCFWNhc3NhbmRyYS5leGFtcGxlLmNvbTAMBgNVHRMBAf8EAjAAMAoG
CCqGSM49BAMCA0kAMEYCIQDvQ74F5j3NAsG+tZS50eQjSI4rwzk2rOnzuy8hevpG
3gIhAPROKDKujGxqH6+pIAgCTzHP3Up1KwSQXnYheSLrYrIS
-----END CERTIFICATE-----";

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

    #[test]
    fn a_certificate_has_the_name_that_the_user_wrote() {
        let file = tempfile::NamedTempFile::new().unwrap();
        fs::write(file.path(), AUTHORITY).unwrap();
        let certificate = CertificateDer::from_pem_slice(CERTIFICATE.as_bytes()).unwrap();
        let now = UnixTime::since_unix_epoch(Duration::from_secs(1_830_000_000));
        // The library passes the address of the connection, for example of an SSH tunnel.
        let address = ServerName::from(IpAddr::from([127, 0, 0, 1]));
        let check = |ca_file: Option<&Path>, host: &str| {
            let verifier = NamedServer::new(ca_file, host).unwrap();
            let result = verifier.verify_server_cert(&certificate, &[], &address, &[], now);
            result.map(|_| ()).map_err(|error| error.to_string())
        };
        assert_eq!(check(Some(file.path()), "cassandra.example.com"), Ok(()));
        for host in ["example.com", "cassandra.example.org", "127.0.0.1"] {
            let error = check(Some(file.path()), host).unwrap_err();
            assert!(error.contains("not valid for name"), "{error}");
        }
        let error = check(None, "cassandra.example.com").unwrap_err();
        assert!(error.contains("UnknownIssuer"), "{error}");
        assert!(NamedServer::new(Some(file.path()), "a b").is_err());
    }
}

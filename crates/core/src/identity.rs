//! This device's key pair and self-signed certificate, and TLS that trusts peers by fingerprint.

use std::{
    fmt, fs, io,
    net::IpAddr,
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime},
};

use quinn::{
    Connection,
    crypto::rustls::{QuicClientConfig, QuicServerConfig},
};
use rustls::{
    DigitallySignedStruct, DistinguishedName, SignatureScheme,
    client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier},
    crypto::{CryptoProvider, WebPkiSupportedAlgorithms, verify_tls12_signature, verify_tls13_signature},
    pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime},
    server::danger::{ClientCertVerified, ClientCertVerifier},
};
use sha2::{Digest, Sha256};

use crate::{Result, store::write_atomic};

pub(crate) const ALPN_SESSION: &[u8] = b"mdesk";
pub(crate) const ALPN_PAIR: &[u8] = b"mdesk-pair";

/// Decides, by fingerprint, which peer certificates a TLS handshake accepts.
pub(crate) type Allow = Arc<dyn Fn(&str) -> bool + Send + Sync>;

pub(crate) struct Identity {
    cert: CertificateDer<'static>,
    key: PrivatePkcs8KeyDer<'static>,
    pub(crate) fingerprint: String,
}

impl Identity {
    /// Loads the key and certificate from `dir`, creating them on first run.
    pub(crate) fn load_or_create(dir: &Path) -> Result<Self> {
        fs::create_dir_all(dir)?;
        let path = dir.join("identity.bin");
        // One file holds both, so a crash can't leave a key that doesn't match its certificate.
        let (cert, key): (Vec<u8>, Vec<u8>) = match fs::read(&path) {
            Ok(bytes) => postcard::from_bytes(&bytes)?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let made = rcgen::generate_simple_self_signed(vec!["mdesk".to_owned()])?;
                let pair = (made.cert.der().to_vec(), made.signing_key.serialize_der());
                write_atomic(&path, &postcard::to_stdvec(&pair)?)?;
                pair
            }
            Err(e) => return Err(e.into()),
        };
        Ok(Self { fingerprint: fingerprint(&cert), cert: cert.into(), key: key.into() })
    }

    pub(crate) fn server_config(&self, allow: Allow) -> Result<quinn::ServerConfig> {
        let mut tls = rustls::ServerConfig::builder_with_provider(provider().into())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .with_client_cert_verifier(Arc::new(PeerVerifier::new(allow)))
            .with_single_cert(vec![self.cert.clone()], self.key.clone_key().into())?;
        tls.alpn_protocols = vec![ALPN_SESSION.into(), ALPN_PAIR.into()];
        let tls = QuicServerConfig::try_from(tls).expect("ring provides TLS13_AES_128_GCM_SHA256");
        Ok(quinn::ServerConfig::with_crypto(Arc::new(tls)))
    }

    pub(crate) fn client_config(&self, alpn: &[u8], allow: Allow) -> Result<quinn::ClientConfig> {
        let mut tls = rustls::ClientConfig::builder_with_provider(provider().into())
            .with_protocol_versions(&[&rustls::version::TLS13])?
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(PeerVerifier::new(allow)))
            .with_client_auth_cert(vec![self.cert.clone()], self.key.clone_key().into())?;
        tls.alpn_protocols = vec![alpn.into()];
        let tls = QuicClientConfig::try_from(tls).expect("ring provides TLS13_AES_128_GCM_SHA256");
        Ok(quinn::ClientConfig::new(Arc::new(tls)))
    }
}

/// For the page that phones open at `https://{ip}`. Each address has its own certificate in `dir`,
/// because a phone remembers which one it accepted where. It is not this device's identity.
pub fn web_tls(dir: &Path, ip: IpAddr) -> Result<Arc<rustls::ServerConfig>> {
    const DAY: Duration = Duration::from_secs(24 * 60 * 60);
    // A browser's first connections come together, and must all see the same certificate.
    static MAKING: Mutex<()> = Mutex::new(());
    let _making = MAKING.lock().unwrap();
    let path = dir.join(format!("web-{ip}.bin"));
    let young = fs::metadata(&path).and_then(|m| m.modified()).is_ok_and(|t| t.elapsed().is_ok_and(|age| age < 800 * DAY));
    let (cert, key): (Vec<u8>, Vec<u8>) = if young {
        postcard::from_bytes(&fs::read(&path)?)?
    } else {
        // What Apple asks of a web certificate: the address, what it is for, and at most 825 days.
        let mut params = rcgen::CertificateParams::new(vec![ip.to_string()])?;
        params.extended_key_usages = vec![rcgen::ExtendedKeyUsagePurpose::ServerAuth];
        params.distinguished_name.push(rcgen::DnType::CommonName, "mDesk");
        params.not_before = (SystemTime::now() - DAY).into();
        params.not_after = (SystemTime::now() + 820 * DAY).into();
        let key = rcgen::KeyPair::generate()?;
        let made = (params.self_signed(&key)?.der().to_vec(), key.serialize_der());
        write_atomic(&path, &postcard::to_stdvec(&made)?)?;
        made
    };
    let mut tls = rustls::ServerConfig::builder_with_provider(provider().into())
        .with_protocol_versions(&[&rustls::version::TLS13])?
        .with_no_client_auth()
        .with_single_cert(vec![cert.into()], PrivatePkcs8KeyDer::from(key).into())?;
    tls.alpn_protocols = vec![b"http/1.1".into()];
    Ok(Arc::new(tls))
}

// shortcut: ring has no post-quantum key exchange (hence rustls' deprecation); switch to
// aws-lc-rs if recorded LAN traffic must resist future quantum attacks, at ~2 MB and a C build.
#[allow(deprecated)]
fn provider() -> CryptoProvider {
    rustls::crypto::ring::default_provider()
}

/// SHA-256 of a certificate's DER, lowercase hex.
pub(crate) fn fingerprint(cert_der: &[u8]) -> String {
    format!("{:x}", Sha256::digest(cert_der))
}

pub(crate) fn peer_fingerprint(conn: &Connection) -> Option<String> {
    let certs = conn.peer_identity()?.downcast::<Vec<CertificateDer<'static>>>().ok()?;
    Some(fingerprint(certs.first()?))
}

/// Self-signed certificates have no chain to check: a peer is trusted only if `allow` knows its
/// fingerprint. The handshake signature is still verified, which proves the peer holds the key.
struct PeerVerifier {
    allow: Allow,
    algs: WebPkiSupportedAlgorithms,
}

impl PeerVerifier {
    fn new(allow: Allow) -> Self {
        Self { allow, algs: provider().signature_verification_algorithms }
    }

    fn check(&self, cert: &CertificateDer<'_>) -> Result<(), rustls::Error> {
        if (self.allow)(&fingerprint(cert)) {
            Ok(())
        } else {
            Err(rustls::Error::InvalidCertificate(rustls::CertificateError::ApplicationVerificationFailure))
        }
    }
}

impl fmt::Debug for PeerVerifier {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("PeerVerifier")
    }
}

impl ServerCertVerifier for PeerVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, rustls::Error> {
        self.check(end_entity).map(|()| ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

impl ClientCertVerifier for PeerVerifier {
    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> Result<ClientCertVerified, rustls::Error> {
        self.check(end_entity).map(|()| ClientCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls12_signature(message, cert, dss, &self.algs)
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algs)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algs.supported_schemes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_util::test_dir;

    #[test]
    fn identity_survives_restart() {
        let dir = test_dir();
        let first = Identity::load_or_create(&dir).unwrap();
        let again = Identity::load_or_create(&dir).unwrap();
        assert_eq!(first.fingerprint, again.fingerprint);
        assert_eq!(first.fingerprint, fingerprint(&again.cert));
        assert_eq!(first.fingerprint.len(), 64);
        assert_ne!(first.fingerprint, Identity::load_or_create(&test_dir()).unwrap().fingerprint);
    }
}

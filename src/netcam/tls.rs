//! HTTPS to recorders. Out of the box they use a certificate they made themselves, which no authority
//! vouches for. The person agrees to it once, by its fingerprint; from then on only that very
//! certificate is taken from that address, so nobody can stand in between.
use super::hex;
use crate::video::lock;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::client::WebPkiServerVerifier;
use rustls::crypto::{ring, verify_tls12_signature, verify_tls13_signature, CryptoProvider};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{CertificateError, ClientConfig, DigitallySignedStruct, Error, RootCertStore, SignatureScheme};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::sync::{Arc, Mutex, OnceLock};

#[derive(Default)]
struct Known {
    trusted: BTreeMap<String, String>,
    /// Certificates turned away, by address.
    offered: HashMap<String, String>,
}

fn known() -> &'static Mutex<Known> {
    static KNOWN: OnceLock<Mutex<Known>> = OnceLock::new();
    KNOWN.get_or_init(Default::default)
}

pub fn set_trusted(list: &BTreeMap<String, String>) {
    lock(known()).trusted = list.clone();
}

pub fn trust(host: &str, fingerprint: &str) {
    let mut k = lock(known());
    k.offered.remove(&host.to_ascii_lowercase());
    k.trusted.insert(host.to_ascii_lowercase(), fingerprint.into());
}

/// The certificate this address showed and that nobody agreed to yet.
pub fn offered(host: &str) -> Option<String> {
    lock(known()).offered.get(&host.to_ascii_lowercase()).cloned()
}

/// Why the last connection failed, if the certificate was the reason.
pub fn refusal(host: &str) -> Option<String> {
    let host = host.to_ascii_lowercase();
    let k = lock(known());
    k.offered.get(&host)?;
    Some(if k.trusted.contains_key(&host) {
        "Device connection exception: the recorder shows another certificate than before. Trust it only if the recorder was replaced or reset.".into()
    } else {
        "Device connection exception: the recorder made its own certificate. Trust it in the Vigil window to go on.".into()
    })
}

#[derive(Debug)]
struct Verifier {
    usual: Arc<WebPkiServerVerifier>,
    provider: Arc<CryptoProvider>,
}

impl ServerCertVerifier for Verifier {
    fn verify_server_cert(&self, cert: &CertificateDer<'_>, chain: &[CertificateDer<'_>], name: &ServerName<'_>, ocsp: &[u8], now: UnixTime) -> Result<ServerCertVerified, Error> {
        let host = name.to_str().to_ascii_lowercase();
        let usual = self.usual.verify_server_cert(cert, chain, name, ocsp, now);
        let print = hex(&Sha256::digest(cert.as_ref()));
        let mut k = lock(known());
        if usual.is_ok() || k.trusted.get(&host) == Some(&print) {
            k.offered.remove(&host);
            return Ok(ServerCertVerified::assertion());
        }
        k.offered.insert(host, print);
        Err(Error::InvalidCertificate(CertificateError::ApplicationVerificationFailure))
    }

    // The recorder still has to prove that the certificate is its own.
    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
        verify_tls12_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, Error> {
        verify_tls13_signature(message, cert, dss, &self.provider.signature_verification_algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.provider.signature_verification_algorithms.supported_schemes()
    }
}

/// The same as ureq uses. Its lack of post-quantum key exchange does not matter to a recorder in the shop.
#[allow(deprecated)]
fn provider() -> CryptoProvider {
    ring::default_provider()
}

pub(super) fn config() -> Arc<ClientConfig> {
    static CONFIG: OnceLock<Arc<ClientConfig>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            let provider = Arc::new(provider());
            let roots = RootCertStore { roots: webpki_roots::TLS_SERVER_ROOTS.to_vec() };
            let usual = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone()).build().expect("the built-in roots are valid");
            let mut config = ClientConfig::builder_with_provider(provider.clone())
                .with_safe_default_protocol_versions()
                .expect("ring knows the usual TLS versions")
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(Verifier { usual, provider }))
                .with_no_client_auth();
            // A resumed connection would skip the look at the certificate.
            config.resumption = rustls::client::Resumption::disabled();
            Arc::new(config)
        })
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::netcam::Session;
    use std::io::{Read, Write};
    use std::time::Duration;

    /// A pretend recorder with a new certificate of its own.
    fn recorder(connections: usize) -> u16 {
        let c = rcgen::generate_simple_self_signed(vec!["recorder".to_string()]).unwrap();
        let key = rustls::pki_types::PrivatePkcs8KeyDer::from(c.key_pair.serialize_der());
        let config = rustls::ServerConfig::builder_with_provider(Arc::new(provider()))
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(vec![c.cert.der().clone()], key.into())
            .unwrap();
        let config = Arc::new(config);
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for s in l.incoming().take(connections).flatten() {
                let mut t = rustls::StreamOwned::new(rustls::ServerConnection::new(config.clone()).unwrap(), s);
                let mut buf = [0u8; 2048];
                if t.read(&mut buf).is_ok_and(|n| n > 0) {
                    let _ = t.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
                    let _ = t.flush();
                }
            }
        });
        port
    }

    /// One test: the list of trusted certificates belongs to the whole program.
    #[test]
    fn a_certificate_is_taken_only_after_the_person_agreed() {
        let get = |port: u16| Session::new(Duration::from_secs(3), Duration::from_secs(5), "u", "p").get(&format!("https://127.0.0.1:{port}/x"));
        let first = recorder(8);
        let e = get(first).unwrap_err();
        assert!(e.contains("made its own certificate"), "{e}");
        let print = offered("127.0.0.1").expect("the fingerprint to agree to");
        assert_eq!(print.len(), 64);
        trust("127.0.0.1", &print);
        assert_eq!(get(first).unwrap(), b"ok");
        assert!(offered("127.0.0.1").is_none());

        // Something else at the same address is turned away.
        let e = get(recorder(8)).unwrap_err();
        assert!(e.contains("another certificate"), "{e}");
        assert_eq!(get(first).unwrap(), b"ok");
        set_trusted(&BTreeMap::new());
        assert!(get(first).is_err());
    }
}

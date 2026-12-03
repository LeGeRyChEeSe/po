//! The certificates of FTPS and WebDAV (HTTPS) servers that no authority signed - a NAS, a server
//! of one's own - accepted as SSH accepts a machine's key: checked the usual way first; if that
//! fails, the certificate's SHA-256 is shown for the user to accept once, then kept in Po's
//! `known_certs`. A certificate that changes afterwards is refused.

use std::sync::{Arc, Mutex};

use rustls::DigitallySignedStruct;
use rustls::client::WebPkiServerVerifier;
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use sha2::Digest;

/// What a refused certificate was.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Seen {
    /// Never met: its fingerprint, to accept.
    Unknown(String),
    /// Not the one accepted before for that server.
    Changed(String),
}

fn file() -> Option<std::path::PathBuf> {
    std::env::var_os("PO_KNOWN_CERTS").map(Into::into).or_else(|| dirs::config_dir().map(|d| d.join("po").join("known_certs")))
}

fn known(server: &str) -> Option<String> {
    let text = std::fs::read_to_string(file()?).ok()?;
    text.lines().find_map(|l| l.split_once(' ').filter(|(s, _)| *s == server).map(|(_, f)| f.trim().to_owned()))
}

fn remember(server: &str, fingerprint: &str) {
    let Some(path) = file() else { return };
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let mut lines: Vec<String> = text.lines().filter(|l| !l.starts_with(&format!("{server} "))).map(str::to_owned).collect();
    lines.push(format!("{server} {fingerprint}"));
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(path, lines.join("\n") + "\n");
}

/// Forgets the certificate accepted for `host:port`.
pub fn forget(host: &str, port: u16) {
    let Some(path) = file() else { return };
    let server = format!("{host}:{port}");
    let text = std::fs::read_to_string(&path).unwrap_or_default();
    let kept: Vec<&str> = text.lines().filter(|l| !l.starts_with(&format!("{server} "))).collect();
    let _ = std::fs::write(path, kept.join("\n") + if kept.is_empty() { "" } else { "\n" });
}

/// `SHA256:` and the certificate's hash, as base64 without padding (as SSH writes them).
pub fn fingerprint(cert: &[u8]) -> String {
    use base64::Engine;
    format!("SHA256:{}", base64::engine::general_purpose::STANDARD_NO_PAD.encode(sha2::Sha256::digest(cert)))
}

#[derive(Debug)]
struct Pinned {
    usual: Arc<WebPkiServerVerifier>,
    server: String,
    trust: Option<String>,
    seen: Arc<Mutex<Option<Seen>>>,
}

impl ServerCertVerifier for Pinned {
    fn verify_server_cert(&self, end: &CertificateDer<'_>, others: &[CertificateDer<'_>], name: &ServerName<'_>, ocsp: &[u8], now: UnixTime) -> Result<ServerCertVerified, rustls::Error> {
        if self.usual.verify_server_cert(end, others, name, ocsp, now).is_ok() {
            return Ok(ServerCertVerified::assertion());
        }
        let print = fingerprint(end.as_ref());
        match known(&self.server) {
            Some(kept) if kept == print => return Ok(ServerCertVerified::assertion()),
            Some(_) => {
                *self.seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(Seen::Changed(print));
                return Err(rustls::Error::General("certificate changed".into()));
            }
            None => {}
        }
        if self.trust.as_deref() == Some(print.as_str()) {
            remember(&self.server, &print);
            return Ok(ServerCertVerified::assertion());
        }
        *self.seen.lock().unwrap_or_else(|e| e.into_inner()) = Some(Seen::Unknown(print));
        Err(rustls::Error::General("certificate not accepted yet".into()))
    }

    fn verify_tls12_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.usual.verify_tls12_signature(message, cert, dss)
    }

    fn verify_tls13_signature(&self, message: &[u8], cert: &CertificateDer<'_>, dss: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, rustls::Error> {
        self.usual.verify_tls13_signature(message, cert, dss)
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.usual.supported_verify_schemes()
    }
}

/// A TLS configuration for `host:port`: the authorities as usual, else the certificate the user
/// accepted (`trust`, its fingerprint); what was refused lands in the returned slot.
pub fn config(host: &str, port: u16, trust: Option<String>) -> (rustls::ClientConfig, Arc<Mutex<Option<Seen>>>) {
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = rustls::RootCertStore::empty();
    roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
    let usual = WebPkiServerVerifier::builder_with_provider(Arc::new(roots), provider.clone()).build().expect("roots");
    let seen = Arc::new(Mutex::new(None));
    let verifier = Pinned { usual, server: format!("{host}:{port}"), trust, seen: seen.clone() };
    let config = rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("TLS versions")
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(verifier))
        .with_no_client_auth();
    (config, seen)
}

/// What to tell the user of a refusal: a certificate to accept, one that changed, or nothing.
pub fn verdict(host: &str, seen: &Mutex<Option<Seen>>) -> Option<crate::ConnectError> {
    match seen.lock().unwrap_or_else(|e| e.into_inner()).take()? {
        Seen::Unknown(fingerprint) => Some(crate::ConnectError::UnknownKey { host: host.to_owned(), algorithm: "TLS certificate".into(), fingerprint }),
        Seen::Changed(fingerprint) => Some(crate::ConnectError::ChangedKey { host: host.to_owned(), fingerprint }),
    }
}

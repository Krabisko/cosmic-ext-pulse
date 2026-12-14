//! HTTP for service connectors. https uses the system's certificate check first; only when that fails does the
//! remembered-certificate (trust on first use) check take over, for self-signed appliances. Redirects are never followed,
//! so a token cannot be sent to a different host, and replies are capped at 1 MiB.
use crate::connectors::ConnError;
use crate::db::Db;
use reqwest::{Method, Url};
use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
use rustls::crypto::{CryptoProvider, WebPkiSupportedAlgorithms, aws_lc_rs};
use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use rustls::{DigitallySignedStruct, Error as TlsError, SignatureScheme};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::error::Error as _;
use std::sync::{Arc, Mutex};
use std::time::Duration;

const MAX_BODY: usize = 1 << 20;
const PIN_KIND: &str = "tls";

/// Accepts a certificate only when it is the one remembered for this `host:port` (remembering it the first time).
#[derive(Debug)]
struct PinVerifier {
    db: Arc<Db>,
    key: String,
    algs: WebPkiSupportedAlgorithms,
}

impl ServerCertVerifier for PinVerifier {
    fn verify_server_cert(&self, end_entity: &CertificateDer<'_>, _: &[CertificateDer<'_>], _: &ServerName<'_>, _: &[u8], _: UnixTime) -> Result<ServerCertVerified, TlsError> {
        let fp = hex::encode(Sha256::digest(end_entity.as_ref()));
        match self.db.pin_get(PIN_KIND, &self.key).map_err(|e| TlsError::General(e.to_string()))? {
            None => {
                self.db.pin_put(PIN_KIND, &self.key, &fp).map_err(|e| TlsError::General(e.to_string()))?;
                Ok(ServerCertVerified::assertion())
            }
            Some(p) if p == fp => Ok(ServerCertVerified::assertion()),
            Some(_) => Err(TlsError::General("the certificate changed".into())),
        }
    }
    fn verify_tls12_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls12_signature(m, c, d, &self.algs)
    }
    fn verify_tls13_signature(&self, m: &[u8], c: &CertificateDer<'_>, d: &DigitallySignedStruct) -> Result<HandshakeSignatureValid, TlsError> {
        rustls::crypto::verify_tls13_signature(m, c, d, &self.algs)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> { self.algs.supported_schemes() }
}

/// A rustls client config whose only trust rule is the remembered certificate for `key` (`host:port`).
pub fn pinned_tls_config(db: Arc<Db>, key: String) -> rustls::ClientConfig {
    let provider: Arc<CryptoProvider> = Arc::new(aws_lc_rs::default_provider());
    let algs = provider.signature_verification_algorithms;
    rustls::ClientConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions().expect("protocol versions")
        .dangerous().with_custom_certificate_verifier(Arc::new(PinVerifier { db, key, algs }))
        .with_no_client_auth()
}

pub fn host_port(url: &Url) -> String {
    format!("{}:{}", url.host_str().unwrap_or(""), url.port_or_known_default().unwrap_or(0))
}

fn is_cert_error(e: &reqwest::Error) -> bool {
    let mut cur: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(c) = cur {
        let m = c.to_string().to_lowercase();
        if m.contains("certificate") || m.contains("unknownissuer") || m.contains("invalid peer") { return true; }
        cur = c.source();
    }
    false
}

fn net_err(e: reqwest::Error) -> ConnError {
    let mut msg = e.to_string();
    if let Some(s) = e.source() { msg = format!("{msg}: {s}"); }
    ConnError::Network(msg)
}

pub struct Http {
    db: Arc<Db>,
    normal: reqwest::Client,
    self_signed: Mutex<HashSet<String>>,
}

impl Http {
    pub fn new(db: Arc<Db>) -> Http {
        let normal = base_builder().build().expect("http client");
        Http { db, normal, self_signed: Mutex::new(HashSet::new()) }
    }

    pub fn db(&self) -> Arc<Db> { self.db.clone() }

    pub async fn get(&self, url: &str, headers: &[(&str, &str)]) -> Result<String, ConnError> {
        self.request(Method::GET, url, headers, None).await
    }

    pub async fn post(&self, url: &str, body: &str, headers: &[(&str, &str)]) -> Result<String, ConnError> {
        self.request(Method::POST, url, headers, Some(body.to_string())).await
    }

    /// Forget the remembered certificate for this URL's host:port; the next request checks normally again.
    pub fn forget_certificate(&self, url: &str) {
        if let Ok(u) = Url::parse(url) {
            let k = host_port(&u);
            let _ = self.db.pin_delete(PIN_KIND, &k);
            self.self_signed.lock().unwrap().remove(&k);
        }
    }

    pub async fn request(&self, method: Method, url: &str, headers: &[(&str, &str)], body: Option<String>) -> Result<String, ConnError> {
        let u = Url::parse(url).map_err(|_| ConnError::Parse)?;
        let key = host_port(&u);
        if u.scheme() == "https" && !self.self_signed.lock().unwrap().contains(&key) {
            match self.send(&self.normal, method.clone(), u.clone(), headers, body.clone()).await {
                Err(Failure::Req(e)) if is_cert_error(&e) => { self.self_signed.lock().unwrap().insert(key.clone()); }
                other => return other.map_err(Failure::into_conn),
            }
        }
        if u.scheme() == "https" {
            let client = base_builder().use_preconfigured_tls(pinned_tls_config(self.db.clone(), key)).build().map_err(net_err)?;
            return self.send(&client, method, u, headers, body).await.map_err(Failure::into_conn);
        }
        self.send(&self.normal, method, u, headers, body).await.map_err(Failure::into_conn)
    }

    async fn send(&self, c: &reqwest::Client, method: Method, url: Url, headers: &[(&str, &str)], body: Option<String>) -> Result<String, Failure> {
        let mut r = c.request(method, url);
        for (k, v) in headers { r = r.header(*k, *v); }
        if let Some(b) = body { r = r.header("Content-Type", "application/json").body(b); }
        let mut resp = r.send().await.map_err(Failure::Req)?;
        let code = resp.status().as_u16();
        if !(200..300).contains(&code) { return Err(Failure::Conn(ConnError::Http(code))); }
        let mut buf = Vec::new();
        while let Some(chunk) = resp.chunk().await.map_err(Failure::Req)? {
            if buf.len() + chunk.len() > MAX_BODY { return Err(Failure::Conn(ConnError::Parse)); }
            buf.extend_from_slice(&chunk);
        }
        Ok(String::from_utf8_lossy(&buf).into_owned())
    }
}

/// One GET of a page at any status: what a LAN scan needs to name a host.
#[derive(Debug, Default)]
pub struct Probe { pub status: u16, pub body: String, pub www_authenticate: Option<String>, pub server: Option<String> }

impl Http {
    /// GET `url`, following at most one redirect that stays on the same host. The body is cut at 8 KiB. https works like `request`.
    pub async fn probe(&self, url: &str) -> Result<Probe, ConnError> {
        let mut u = Url::parse(url).map_err(|_| ConnError::Parse)?;
        for hop in 0..2 {
            let key = host_port(&u);
            let self_signed = self.self_signed.lock().unwrap().contains(&key);
            let first = if u.scheme() == "https" && !self_signed { Some(self.normal.clone()) } else { None };
            let client = match first {
                Some(c) => c,
                None if u.scheme() == "https" => base_builder().use_preconfigured_tls(pinned_tls_config(self.db.clone(), key.clone())).build().map_err(net_err)?,
                None => self.normal.clone(),
            };
            let resp = match client.get(u.clone()).send().await {
                Err(e) if u.scheme() == "https" && !self_signed && is_cert_error(&e) => {
                    self.self_signed.lock().unwrap().insert(key);
                    base_builder().use_preconfigured_tls(pinned_tls_config(self.db.clone(), host_port(&u))).build().map_err(net_err)?.get(u.clone()).send().await.map_err(net_err)?
                }
                other => other.map_err(net_err)?,
            };
            let status = resp.status().as_u16();
            let hdr = |n: &str| resp.headers().get(n).and_then(|v| v.to_str().ok()).map(str::to_string);
            if (301..=308).contains(&status) && hop == 0 && let Some(next) = hdr("location").and_then(|l| u.join(&l).ok()) && next.host_str() == u.host_str() {
                u = next;
                continue;
            }
            let (www_authenticate, server) = (hdr("www-authenticate"), hdr("server"));
            let mut resp = resp;
            let mut buf = Vec::new();
            while let Some(c) = resp.chunk().await.map_err(net_err)? {
                buf.extend_from_slice(&c);
                if buf.len() >= 8192 { buf.truncate(8192); break; }
            }
            return Ok(Probe { status, body: String::from_utf8_lossy(&buf).into_owned(), www_authenticate, server });
        }
        Err(ConnError::Parse)
    }
}

enum Failure { Req(reqwest::Error), Conn(ConnError) }

impl Failure {
    fn into_conn(self) -> ConnError { match self { Failure::Req(e) => net_err(e), Failure::Conn(c) => c } }
}

fn base_builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).connect_timeout(Duration::from_millis(2500)).timeout(Duration::from_secs(4)).no_proxy()
}

//! Tiny HTTP/1.1 test servers (plain and TLS) with a canned-response closure.
#![allow(dead_code)]
use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::TcpListener;

#[derive(Clone, Debug)]
pub struct Req {
    pub method: String,
    pub path: String,
    pub headers: HashMap<String, String>,
    pub body: String,
}

pub struct Resp {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Resp {
    pub fn ok(body: &str) -> Resp { Resp { status: 200, headers: vec![], body: body.into() } }
    pub fn status(code: u16) -> Resp { Resp { status: code, headers: vec![], body: String::new() } }
}

pub type Handler = Arc<dyn Fn(&Req) -> Resp + Send + Sync>;

pub struct Server {
    pub port: u16,
    pub seen: Arc<Mutex<Vec<Req>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Server {
    fn drop(&mut self) { self.task.abort(); }
}

async fn handle<S: AsyncRead + AsyncWrite + Unpin>(mut s: S, h: Handler, seen: Arc<Mutex<Vec<Req>>>) {
    let mut buf = Vec::new();
    let mut tmp = [0u8; 4096];
    let head_end = loop {
        match s.read(&mut tmp).await { Ok(0) | Err(_) => return, Ok(n) => buf.extend_from_slice(&tmp[..n]) }
        if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") { break i + 4; }
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let mut lines = head.lines();
    let mut first = lines.next().unwrap_or("").split(' ');
    let (method, path) = (first.next().unwrap_or("").to_string(), first.next().unwrap_or("").to_string());
    let headers: HashMap<String, String> = lines.filter_map(|l| l.split_once(':')).map(|(k, v)| (k.trim().to_lowercase(), v.trim().to_string())).collect();
    let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
    while buf.len() < head_end + len {
        match s.read(&mut tmp).await { Ok(0) | Err(_) => break, Ok(n) => buf.extend_from_slice(&tmp[..n]) }
    }
    let req = Req { method, path, headers, body: String::from_utf8_lossy(&buf[head_end..]).to_string() };
    seen.lock().unwrap().push(req.clone());
    let r = h(&req);
    let mut out = format!("HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n", r.status, r.body.len());
    for (k, v) in &r.headers { out += &format!("{k}: {v}\r\n"); }
    out += "\r\n";
    let _ = s.write_all(out.as_bytes()).await;
    let _ = s.write_all(r.body.as_bytes()).await;
    let _ = s.shutdown().await;
}

pub async fn serve_http(h: impl Fn(&Req) -> Resp + Send + Sync + 'static) -> Server {
    let l = TcpListener::bind("127.0.0.1:0").await.unwrap();
    spawn(l, Arc::new(h), None)
}

/// TLS with a fresh self-signed certificate for `localhost`/127.0.0.1. Pass `Some(port)` to bind a specific port.
pub async fn serve_tls(h: impl Fn(&Req) -> Resp + Send + Sync + 'static, port: Option<u16>) -> Server {
    let ck = rcgen::generate_simple_self_signed(vec!["localhost".to_string(), "127.0.0.1".to_string()]).unwrap();
    let cert = rustls::pki_types::CertificateDer::from(ck.cert.der().to_vec());
    let key = rustls::pki_types::PrivateKeyDer::try_from(ck.signing_key.serialize_der()).unwrap();
    let cfg = rustls::ServerConfig::builder_with_provider(std::sync::Arc::new(rustls::crypto::aws_lc_rs::default_provider())).with_safe_default_protocol_versions().unwrap().with_no_client_auth().with_single_cert(vec![cert], key).unwrap();
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(cfg));
    let l = TcpListener::bind(("127.0.0.1", port.unwrap_or(0))).await.unwrap();
    spawn(l, Arc::new(h), Some(acceptor))
}

fn spawn(l: TcpListener, h: Handler, tls: Option<tokio_rustls::TlsAcceptor>) -> Server {
    let port = l.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let seen2 = seen.clone();
    let task = tokio::spawn(async move {
        loop {
            let Ok((sock, _)) = l.accept().await else { return };
            let (h, seen, tls) = (h.clone(), seen2.clone(), tls.clone());
            tokio::spawn(async move {
                match tls {
                    Some(a) => { if let Ok(s) = a.accept(sock).await { handle(s, h, seen).await } }
                    None => handle(sock, h, seen).await,
                }
            });
        }
    });
    Server { port, seen, task }
}

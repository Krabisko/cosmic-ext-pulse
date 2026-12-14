mod common;
use common::http::{Resp, serve_http, serve_tls};
use pulse_core::connectors::ConnError;
use pulse_core::db::Db;
use pulse_core::http::Http;
use std::sync::Arc;

fn client() -> Http { Http::new(Arc::new(Db::open_memory().unwrap())) }

#[tokio::test]
async fn plain_get_sends_headers_and_returns_body() {
    let s = serve_http(|_| Resp::ok("hello")).await;
    let body = client().get(&format!("http://127.0.0.1:{}/x", s.port), &[("X-Api-Key", "k1")]).await.unwrap();
    assert_eq!(body, "hello");
    assert_eq!(s.seen.lock().unwrap()[0].headers["x-api-key"], "k1");
}

#[tokio::test]
async fn non_2xx_is_an_http_error_with_the_code() {
    let s = serve_http(|_| Resp::status(401)).await;
    assert_eq!(client().get(&format!("http://127.0.0.1:{}/", s.port), &[]).await, Err(ConnError::Http(401)));
}

#[tokio::test]
async fn redirects_are_never_followed_so_tokens_cannot_leak_to_another_host() {
    let target = serve_http(|_| Resp::ok("stolen")).await;
    let tport = target.port;
    let s = serve_http(move |_| Resp { status: 302, headers: vec![("Location".into(), format!("http://127.0.0.1:{tport}/"))], body: String::new() }).await;
    assert_eq!(client().get(&format!("http://127.0.0.1:{}/", s.port), &[("Authorization", "Bearer t")]).await, Err(ConnError::Http(302)));
    assert!(target.seen.lock().unwrap().is_empty());
}

#[tokio::test]
async fn oversized_body_is_refused() {
    let big = "x".repeat(2 * 1024 * 1024);
    let s = serve_http(move |_| Resp::ok(&big)).await;
    assert_eq!(client().get(&format!("http://127.0.0.1:{}/", s.port), &[]).await, Err(ConnError::Parse));
}

#[tokio::test]
async fn nothing_listening_is_a_network_error() {
    assert!(matches!(client().get("http://127.0.0.1:1/", &[]).await, Err(ConnError::Network(_))));
}

#[tokio::test]
async fn self_signed_https_is_pinned_on_first_use_and_a_different_certificate_is_refused() {
    let http = client();
    let s1 = serve_tls(|_| Resp::ok("one"), None).await;
    let port = s1.port;
    let url = format!("https://127.0.0.1:{port}/");
    assert_eq!(http.get(&url, &[]).await.unwrap(), "one");
    assert_eq!(http.get(&url, &[]).await.unwrap(), "one");
    drop(s1);
    tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    let _s2 = serve_tls(|_| Resp::ok("two"), Some(port)).await;
    assert!(matches!(http.get(&url, &[]).await, Err(ConnError::Network(_))), "a new certificate on a pinned host must be refused");
    http.forget_certificate(&url);
    assert_eq!(http.get(&url, &[]).await.unwrap(), "two");
}

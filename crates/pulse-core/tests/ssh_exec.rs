mod common;
use common::{Sshd, sshd_available};
use pulse_core::db::Db;
use pulse_core::secrets::MemoryStore;
use pulse_core::ssh::exec::{SshError, exec};
use pulse_core::ssh::keys::{KeyRole, private_key, public_line};
use std::sync::Arc;
use std::time::Duration;

const T: Duration = Duration::from_secs(5);

fn setup(name: &str, forced: &str) -> (Sshd, MemoryStore, Arc<Db>) {
    let store = MemoryStore::default();
    let pubkey = public_line(&store, KeyRole::Stats).unwrap();
    let ak = format!("restrict,command=\"{forced}\" {pubkey}\n");
    (Sshd::start(name, &ak), store, Arc::new(Db::open_memory().unwrap()))
}

#[tokio::test]
async fn forced_command_output_and_exit_code_come_back() {
    if !sshd_available() { return; }
    let (sshd, store, db) = setup("exec", "printf 'cpu=1.0 mem_used=1 mem_total=2 rx=0 tx=0\\nspecs=t\\n'; echo \\\"$SSH_ORIGINAL_COMMAND\\\" >&2; exit 3");
    let key = private_key(&store, KeyRole::Stats).unwrap();
    let out = exec(db, "127.0.0.1", sshd.port, &Sshd::user(), &key, "AA:BB", T).await.unwrap();
    assert_eq!(out.stdout, "cpu=1.0 mem_used=1 mem_total=2 rx=0 tx=0\nspecs=t\n");
    assert_eq!(out.code, Some(3));
    assert_eq!(out.stderr.trim(), "AA:BB");
}

#[tokio::test]
async fn host_key_is_trusted_once_then_a_changed_key_is_refused_with_its_fingerprint() {
    if !sshd_available() { return; }
    let (sshd, store, db) = setup("tofu", "true");
    let key = private_key(&store, KeyRole::Stats).unwrap();
    let ak = format!("restrict,command=\"true\" {}\n", public_line(&store, KeyRole::Stats).unwrap());
    exec(db.clone(), "127.0.0.1", sshd.port, &Sshd::user(), &key, "x", T).await.unwrap();
    let port = sshd.port;
    let sshd = sshd.restart_with_new_host_key(&ak);
    assert_eq!(sshd.port, port);
    match exec(db.clone(), "127.0.0.1", port, &Sshd::user(), &key, "x", T).await {
        Err(SshError::HostKeyChanged { fingerprint }) => assert!(fingerprint.starts_with("SHA256:")),
        other => panic!("expected HostKeyChanged, got {other:?}"),
    }
    pulse_core::ssh::known_hosts::reset_pin(&db, &format!("127.0.0.1:{port}"));
    exec(db, "127.0.0.1", port, &Sshd::user(), &key, "x", T).await.unwrap();
    drop(sshd);
}

#[tokio::test]
async fn an_unauthorised_key_is_auth_failed() {
    if !sshd_available() { return; }
    let (sshd, _store, db) = setup("auth", "true");
    let other = private_key(&MemoryStore::default(), KeyRole::Stats).unwrap();
    let r = exec(db, "127.0.0.1", sshd.port, &Sshd::user(), &other, "x", T).await;
    assert!(matches!(r, Err(SshError::AuthFailed)), "{r:?}");
}

#[tokio::test]
async fn a_closed_port_fails_fast_as_connect_error() {
    let db = Arc::new(Db::open_memory().unwrap());
    let key = private_key(&MemoryStore::default(), KeyRole::Stats).unwrap();
    let r = exec(db, "127.0.0.1", 1, "x", &key, "x", Duration::from_secs(2)).await;
    assert!(matches!(r, Err(SshError::Connect(_)) | Err(SshError::Timeout)), "{r:?}");
}

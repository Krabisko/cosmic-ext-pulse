mod common;
use common::{Sshd, sshd_available};
use pulse_core::db::Db;
use pulse_core::secrets::MemoryStore;
use pulse_core::ssh::keys::{KeyRole, private_key, public_line};
use pulse_core::ssh::session::UserSession;
use std::sync::Arc;
use std::time::Duration;

const T: Duration = Duration::from_secs(5);

async fn rig(name: &str) -> Option<(Sshd, UserSession, std::path::PathBuf)> {
    if !sshd_available() { return None; }
    let store = MemoryStore::default();
    let key = private_key(&store, KeyRole::Stats).unwrap();
    let sshd = Sshd::start(name, &format!("{}\n", public_line(&store, KeyRole::Stats).unwrap()));
    let s = UserSession::connect_with_keys(Arc::new(Db::open_memory().unwrap()), "127.0.0.1", sshd.port, &Sshd::user(), vec![key], T).await.unwrap();
    let dir = std::env::temp_dir().join(format!("pulse-sftp-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Some((sshd, s, dir))
}

#[tokio::test]
async fn an_interactive_shell_runs_commands_and_accepts_a_resize() {
    let Some((_sshd, s, dir)) = rig("shell").await else { return };
    let mut sh = s.open_shell(100, 30).await.unwrap();
    sh.write(b"echo hello-$((6*7))\n").await.unwrap();
    sh.resize(120, 40).await.unwrap();
    let mut seen = String::new();
    let end = tokio::time::Instant::now() + T;
    while tokio::time::Instant::now() < end && !seen.contains("hello-42") {
        if let Ok(Some(b)) = tokio::time::timeout(Duration::from_millis(500), sh.read()).await { seen.push_str(&String::from_utf8_lossy(&b)); }
    }
    assert!(seen.contains("hello-42"), "output was {seen:?}");
    std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn sftp_lists_makes_renames_and_removes() {
    let Some((_sshd, s, dir)) = rig("sftp1").await else { return };
    let f = s.sftp().await.unwrap();
    let base = dir.to_string_lossy().to_string();
    f.mkdir(&format!("{base}/sub")).await.unwrap();
    std::fs::write(dir.join("b.txt"), "bee").unwrap();
    std::fs::write(dir.join("a.txt"), "ay").unwrap();
    let names: Vec<(String, bool)> = f.list(&base).await.unwrap().into_iter().map(|e| (e.name, e.is_dir)).collect();
    assert_eq!(names, vec![("sub".to_string(), true), ("a.txt".to_string(), false), ("b.txt".to_string(), false)], "folders first, then by name");
    f.rename(&format!("{base}/a.txt"), &format!("{base}/c.txt")).await.unwrap();
    assert!(dir.join("c.txt").exists() && !dir.join("a.txt").exists());
    f.remove_file(&format!("{base}/c.txt")).await.unwrap();
    f.remove_dir(&format!("{base}/sub")).await.unwrap();
    assert!(!dir.join("sub").exists());
    std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn sftp_refuses_to_remove_a_folder_that_is_not_empty() {
    let Some((_sshd, s, dir)) = rig("sftp2").await else { return };
    let f = s.sftp().await.unwrap();
    std::fs::create_dir(dir.join("full")).unwrap();
    std::fs::write(dir.join("full/x"), "x").unwrap();
    assert!(f.remove_dir(&dir.join("full").to_string_lossy()).await.is_err());
    assert!(dir.join("full/x").exists());
    std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn upload_and_download_round_trip_a_big_file_unchanged_and_report_progress() {
    use sha2::{Digest, Sha256};
    let Some((_sshd, s, dir)) = rig("sftp3").await else { return };
    let f = s.sftp().await.unwrap();
    let src = dir.join("src.bin");
    let data: Vec<u8> = (0..1_500_000u32).map(|i| (i.wrapping_mul(2654435761) >> 13) as u8).collect();
    std::fs::write(&src, &data).unwrap();
    let remote = dir.join("remote.bin").to_string_lossy().to_string();
    let mut last = 0u64;
    f.upload(&src, &remote, |done, total| { assert!(done >= last && done <= total); last = done; }).await.unwrap();
    assert_eq!(last, data.len() as u64);
    let back = dir.join("back.bin");
    f.download(&remote, &back, |_, _| {}).await.unwrap();
    assert_eq!(Sha256::digest(std::fs::read(&back).unwrap()), Sha256::digest(&data));
    std::fs::remove_dir_all(dir).ok();
}

#[tokio::test]
async fn a_changed_host_key_is_refused_for_user_sessions_too() {
    if !sshd_available() { return; }
    let store = MemoryStore::default();
    let key = private_key(&store, KeyRole::Stats).unwrap();
    let ak = format!("{}\n", public_line(&store, KeyRole::Stats).unwrap());
    let sshd = Sshd::start("hk", &ak);
    let db = Arc::new(Db::open_memory().unwrap());
    UserSession::connect_with_keys(db.clone(), "127.0.0.1", sshd.port, &Sshd::user(), vec![key.clone()], T).await.unwrap();
    let port = sshd.port;
    let _sshd = sshd.restart_with_new_host_key(&ak);
    let r = UserSession::connect_with_keys(db, "127.0.0.1", port, &Sshd::user(), vec![key], T).await;
    assert!(matches!(r, Err(pulse_core::ssh::exec::SshError::HostKeyChanged { .. })), "{:?}", r.err());
}

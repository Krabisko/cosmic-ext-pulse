//! Interactive SSH for the terminal and file browser. Unlike the forced-command keys, these use the user's own SSH keys
//! (ssh-agent first, then unencrypted key files in `~/.ssh`). Host keys are trusted on first use like everywhere else.
use super::exec::{Pinned, SshError};
use crate::db::Db;
use russh::client::{self, Handle};
use russh::keys::{PrivateKey, PrivateKeyWithHashAlg, load_secret_key};
use russh::{Channel, ChannelMsg};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub struct UserSession {
    handle: Handle<Pinned>,
}

/// Unencrypted private keys from `~/.ssh` (encrypted ones are left to the agent).
pub fn default_key_files() -> Vec<PrivateKey> {
    let Some(home) = std::env::var_os("HOME") else { return vec![] };
    ["id_ed25519", "id_ecdsa", "id_rsa"].iter().filter_map(|n| load_secret_key(Path::new(&home).join(".ssh").join(n), None).ok()).collect()
}

fn other(e: impl std::fmt::Display) -> SshError { SshError::Other(e.to_string()) }

impl UserSession {
    /// Connects with the agent's keys, then the key files. `AuthFailed` when none is accepted.
    pub async fn connect(db: Arc<Db>, host: &str, port: u16, user: &str, timeout: Duration) -> Result<UserSession, SshError> {
        Self::inner(db, host, port, user, default_key_files(), true, timeout).await
    }

    /// Connects with exactly these keys (no agent): for tests and for a key the user picks.
    pub async fn connect_with_keys(db: Arc<Db>, host: &str, port: u16, user: &str, keys: Vec<PrivateKey>, timeout: Duration) -> Result<UserSession, SshError> {
        Self::inner(db, host, port, user, keys, false, timeout).await
    }

    async fn inner(db: Arc<Db>, host: &str, port: u16, user: &str, keys: Vec<PrivateKey>, agent: bool, timeout: Duration) -> Result<UserSession, SshError> {
        let changed = Arc::new(Mutex::new(None));
        let handler = Pinned { db, host_port: format!("{host}:{port}"), changed: changed.clone() };
        let config = Arc::new(client::Config { inactivity_timeout: None, keepalive_interval: Some(Duration::from_secs(30)), ..Default::default() });
        let attempt = async {
            let mut h = client::connect(config, (host, port), handler).await.map_err(|e| SshError::Connect(e.to_string()))?;
            if agent && let Ok(mut a) = russh::keys::agent::client::AgentClient::connect_env().await && let Ok(ids) = a.request_identities().await {
                for id in ids {
                    let russh::keys::agent::AgentIdentity::PublicKey { key, .. } = id else { continue };
                    if let Ok(r) = h.authenticate_publickey_with(user, key, h.best_supported_rsa_hash().await.ok().flatten().flatten(), &mut a).await && r.success() { return Ok(h); }
                }
            }
            for k in keys {
                let hash = h.best_supported_rsa_hash().await.ok().flatten().flatten();
                if h.authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(k), hash)).await.map_err(other)?.success() { return Ok(h); }
            }
            Err(SshError::AuthFailed)
        };
        let r = tokio::time::timeout(timeout, attempt).await.unwrap_or(Err(SshError::Timeout));
        if let Some(fingerprint) = changed.lock().unwrap().take() { return Err(SshError::HostKeyChanged { fingerprint }); }
        r.map(|handle| UserSession { handle })
    }

    pub async fn open_shell(&self, cols: u32, rows: u32) -> Result<Shell, SshError> {
        let ch = self.handle.channel_open_session().await.map_err(other)?;
        ch.request_pty(true, "xterm-256color", cols, rows, 0, 0, &[]).await.map_err(other)?;
        ch.request_shell(true).await.map_err(other)?;
        Ok(Shell { ch })
    }

    pub async fn sftp(&self) -> Result<Sftp, SshError> {
        let ch = self.handle.channel_open_session().await.map_err(other)?;
        let start = async {
            ch.request_subsystem(true, "sftp").await.map_err(other)?;
            russh_sftp::client::SftpSession::new(ch.into_stream()).await.map_err(other)
        };
        match tokio::time::timeout(Duration::from_secs(8), start).await {
            Ok(r) => r.map(|s| Sftp { s }),
            Err(_) => Err(SshError::Other("the machine did not start its SFTP service (is the sftp subsystem enabled in sshd?)".into())),
        }
    }
}

pub struct Shell { ch: Channel<client::Msg> }

impl Shell {
    pub async fn write(&mut self, bytes: &[u8]) -> Result<(), SshError> { self.ch.data_bytes(bytes.to_vec()).await.map_err(other) }
    pub async fn resize(&mut self, cols: u32, rows: u32) -> Result<(), SshError> { self.ch.window_change(cols, rows, 0, 0).await.map_err(other) }
    /// Next chunk of output, or None when the shell has ended.
    pub async fn read(&mut self) -> Option<Vec<u8>> {
        loop {
            match self.ch.wait().await? {
                ChannelMsg::Data { data } => return Some(data.to_vec()),
                ChannelMsg::ExtendedData { data, .. } => return Some(data.to_vec()),
                ChannelMsg::Eof | ChannelMsg::Close | ChannelMsg::ExitStatus { .. } => return None,
                _ => {}
            }
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Entry { pub name: String, pub is_dir: bool, pub size: u64, pub modified: Option<u64> }

pub struct Sftp { s: russh_sftp::client::SftpSession }

impl Sftp {
    /// Folders first, then by name. `.` and `..` are left out.
    pub async fn list(&self, path: &str) -> Result<Vec<Entry>, SshError> {
        let mut v: Vec<Entry> = self.s.read_dir(path).await.map_err(other)?
            .filter(|e| e.file_name() != "." && e.file_name() != "..")
            .map(|e| { let m = e.metadata(); Entry { name: e.file_name(), is_dir: e.file_type().is_dir(), size: m.len(), modified: m.mtime.map(u64::from) } })
            .collect();
        v.sort_by(|a, b| b.is_dir.cmp(&a.is_dir).then_with(|| a.name.cmp(&b.name)));
        Ok(v)
    }
    pub async fn realpath(&self, path: &str) -> Result<String, SshError> { self.s.canonicalize(path).await.map_err(other) }
    pub async fn mkdir(&self, path: &str) -> Result<(), SshError> { self.s.create_dir(path).await.map_err(other) }
    pub async fn rename(&self, from: &str, to: &str) -> Result<(), SshError> { self.s.rename(from, to).await.map_err(other) }
    pub async fn remove_file(&self, path: &str) -> Result<(), SshError> { self.s.remove_file(path).await.map_err(other) }
    /// Only an empty folder: the server refuses otherwise.
    pub async fn remove_dir(&self, path: &str) -> Result<(), SshError> { self.s.remove_dir(path).await.map_err(other) }

    /// Copies a remote file to `local`, calling `progress(done, total)`. The local file is written whole or removed.
    pub async fn download(&self, remote: &str, local: &Path, mut progress: impl FnMut(u64, u64)) -> Result<(), SshError> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let total = self.s.metadata(remote).await.map_err(other)?.len();
        let mut src = self.s.open(remote).await.map_err(other)?;
        let part = local.with_extension("pulse-part");
        let mut dst = tokio::fs::File::create(&part).await.map_err(other)?;
        let (mut buf, mut done) = (vec![0u8; 64 * 1024], 0u64);
        let result: Result<(), SshError> = async {
            loop {
                let n = src.read(&mut buf).await.map_err(other)?;
                if n == 0 { break; }
                dst.write_all(&buf[..n]).await.map_err(other)?;
                done += n as u64;
                progress(done, total.max(done));
            }
            dst.flush().await.map_err(other)
        }.await;
        drop(dst);
        match result {
            Ok(()) => tokio::fs::rename(&part, local).await.map_err(other),
            Err(e) => { let _ = tokio::fs::remove_file(&part).await; Err(e) }
        }
    }

    pub async fn upload(&self, local: &Path, remote: &str, mut progress: impl FnMut(u64, u64)) -> Result<(), SshError> {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut src = tokio::fs::File::open(local).await.map_err(other)?;
        let total = src.metadata().await.map_err(other)?.len();
        let mut dst = self.s.create(remote).await.map_err(other)?;
        let (mut buf, mut done) = (vec![0u8; 32 * 1024], 0u64);
        loop {
            let n = src.read(&mut buf).await.map_err(other)?;
            if n == 0 { break; }
            dst.write_all(&buf[..n]).await.map_err(other)?;
            done += n as u64;
            progress(done, total);
        }
        dst.shutdown().await.map_err(other)
    }
}

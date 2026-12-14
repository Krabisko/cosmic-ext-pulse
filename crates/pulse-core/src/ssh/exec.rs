//! Runs one command over SSH with host-key trust on first use.
use super::known_hosts::{PinCheck, check_pin};
use crate::db::Db;
use russh::client::{self, Handler};
use russh::keys::{PrivateKey, PrivateKeyWithHashAlg, PublicKeyOrCertificate};
use russh::{ChannelMsg, Disconnect};
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct ExecOut {
    pub stdout: String,
    pub stderr: String,
    pub code: Option<u32>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum SshError {
    #[error("the host key changed (new fingerprint {fingerprint})")]
    HostKeyChanged { fingerprint: String },
    #[error("the server refused the key")]
    AuthFailed,
    #[error("timed out")]
    Timeout,
    #[error("could not connect: {0}")]
    Connect(String),
    #[error("ssh error: {0}")]
    Other(String),
}

/// Cap on captured output so a hostile or broken server cannot exhaust memory.
const MAX_OUT: usize = 1 << 20;

pub(crate) struct Pinned {
    pub(crate) db: Arc<Db>,
    pub(crate) host_port: String,
    pub(crate) changed: Arc<Mutex<Option<String>>>,
}

impl Handler for Pinned {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> Result<bool, Self::Error> {
        let PublicKeyOrCertificate::PublicKey { key, .. } = key else { return Ok(false) };
        let fp = key.fingerprint(Default::default()).to_string();
        match check_pin(&self.db, &self.host_port, &fp) {
            PinCheck::NewlyTrusted | PinCheck::Match => Ok(true),
            PinCheck::Changed => {
                *self.changed.lock().unwrap() = Some(fp);
                Ok(false)
            }
        }
    }
}

fn push_capped(buf: &mut String, data: &[u8]) {
    if buf.len() < MAX_OUT {
        buf.push_str(&String::from_utf8_lossy(&data[..data.len().min(MAX_OUT - buf.len())]));
    }
}

/// Connects with `key`, runs `command` (a forced command on the server sees it as `SSH_ORIGINAL_COMMAND`) and collects output.
pub async fn exec(db: Arc<Db>, host: &str, port: u16, user: &str, key: &PrivateKey, command: &str, timeout: Duration) -> Result<ExecOut, SshError> {
    let changed = Arc::new(Mutex::new(None));
    let handler = Pinned { db, host_port: format!("{host}:{port}"), changed: changed.clone() };
    let run = async {
        let config = Arc::new(client::Config { inactivity_timeout: Some(timeout), ..Default::default() });
        let mut s = client::connect(config, (host, port), handler).await.map_err(|e| e.to_string());
        let mut s = match s.as_mut() { Ok(_) => s.unwrap(), Err(e) => return Err(SshError::Connect(e.clone())) };
        let auth = s.authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key.clone()), None)).await.map_err(|e| SshError::Other(e.to_string()))?;
        if !auth.success() { return Err(SshError::AuthFailed); }
        let mut ch = s.channel_open_session().await.map_err(|e| SshError::Other(e.to_string()))?;
        ch.exec(true, command).await.map_err(|e| SshError::Other(e.to_string()))?;
        let mut out = ExecOut::default();
        while let Some(m) = ch.wait().await {
            match m {
                ChannelMsg::Data { data } => push_capped(&mut out.stdout, &data),
                ChannelMsg::ExtendedData { data, .. } => push_capped(&mut out.stderr, &data),
                ChannelMsg::ExitStatus { exit_status } => out.code = Some(exit_status),
                _ => {}
            }
        }
        let _ = s.disconnect(Disconnect::ByApplication, "", "en").await;
        Ok(out)
    };
    let result = match tokio::time::timeout(timeout, run).await {
        Ok(r) => r,
        Err(_) => Err(SshError::Timeout),
    };
    if let Some(fingerprint) = changed.lock().unwrap().take() {
        return Err(SshError::HostKeyChanged { fingerprint });
    }
    result
}

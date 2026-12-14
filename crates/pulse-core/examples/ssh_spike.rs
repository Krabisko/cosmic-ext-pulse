//! Spike B: exec a forced command with russh and surface the host key for TOFU.
use russh::client;
use russh::keys::{PrivateKeyWithHashAlg, load_secret_key};
use russh::{ChannelMsg, Disconnect};
use std::sync::Arc;

struct H;
impl client::Handler for H {
    type Error = russh::Error;
    async fn check_server_key(
        &mut self,
        key: &russh::keys::PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        if let russh::keys::PublicKeyOrCertificate::PublicKey { key, .. } = key {
            println!("host key: {}", key.fingerprint(Default::default()));
        }
        Ok(true)
    }
}

#[tokio::main]
async fn main() -> anyhow_lite::R {
    let port: u16 = std::env::var("PULSE_SSH_E2E_PORT")?.parse()?;
    let dir = std::env::var("PULSE_SSH_E2E_DIR")?;
    let key = load_secret_key(format!("{dir}/client_key"), None)?;
    let mut s = client::connect(Arc::new(client::Config::default()), ("127.0.0.1", port), H).await?;
    let user = std::env::var("USER")?;
    let ok = s
        .authenticate_publickey(user, PrivateKeyWithHashAlg::new(Arc::new(key), None))
        .await?;
    println!("auth success: {}", ok.success());
    let mut ch = s.channel_open_session().await?;
    ch.exec(true, "ignored-by-forced-command").await?;
    while let Some(m) = ch.wait().await {
        match m {
            ChannelMsg::Data { data } => print!("{}", String::from_utf8_lossy(&data)),
            ChannelMsg::ExitStatus { exit_status } => println!("exit {exit_status}"),
            _ => {}
        }
    }
    s.disconnect(Disconnect::ByApplication, "", "en").await?;
    Ok(())
}

mod anyhow_lite {
    pub type R = Result<(), Box<dyn std::error::Error>>;
}

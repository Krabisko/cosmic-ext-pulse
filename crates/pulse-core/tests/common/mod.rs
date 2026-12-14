//! Throwaway user-level sshd for end-to-end tests.
#![allow(dead_code)]
pub mod http;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};

pub struct Sshd {
    pub port: u16,
    pub dir: PathBuf,
    child: Child,
}

pub fn sshd_available() -> bool {
    std::path::Path::new("/usr/bin/sshd").exists() && Command::new("ssh-keygen").arg("-V").output().is_ok()
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

impl Sshd {
    /// `authorized_keys` content is written as given (forced-command lines included).
    pub fn start(name: &str, authorized_keys: &str) -> Sshd {
        let dir = std::env::temp_dir().join(format!("pulse-sshd-{}-{}", std::process::id(), name));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        Self::start_in(dir, authorized_keys, free_port(), true)
    }

    fn start_in(dir: PathBuf, authorized_keys: &str, port: u16, new_host_key: bool) -> Sshd {
        let hk = dir.join("host_key");
        if new_host_key {
            let _ = std::fs::remove_file(&hk);
            let _ = std::fs::remove_file(dir.join("host_key.pub"));
            assert!(Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-f"]).arg(&hk).status().unwrap().success());
        }
        std::fs::write(dir.join("authorized_keys"), authorized_keys).unwrap();
        std::fs::write(
            dir.join("sshd_config"),
            format!(
                "Port {port}\nListenAddress 127.0.0.1\nHostKey {}\nAuthorizedKeysFile {}\nPidFile {}\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nUsePAM no\nStrictModes no\nSubsystem sftp internal-sftp\n",
                hk.display(), dir.join("authorized_keys").display(), dir.join("sshd.pid").display()
            ).replace("\\\n", "\n"),
        ).unwrap();
        let child = Command::new("/usr/bin/sshd").arg("-D").arg("-f").arg(dir.join("sshd_config")).stdout(Stdio::null()).stderr(Stdio::null()).spawn().unwrap();
        for _ in 0..50 {
            if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() { break; }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        Sshd { port, dir, child }
    }

    /// Stops the server and starts a new one on the same port with a fresh host key.
    pub fn restart_with_new_host_key(mut self, authorized_keys: &str) -> Sshd {
        let (dir, port) = (std::mem::take(&mut self.dir), self.port);
        drop(self); // kills the old server; its emptied dir path removes nothing
        std::thread::sleep(std::time::Duration::from_millis(200));
        Self::start_in(dir, authorized_keys, port, true)
    }

    pub fn user() -> String {
        std::env::var("USER").unwrap_or_else(|_| "user".into())
    }
}

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

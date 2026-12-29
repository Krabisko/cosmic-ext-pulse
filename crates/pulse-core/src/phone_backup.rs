//! Phone backup: copies new and changed files from the phone's shared storage over `adb`. Nothing is ever deleted
//! from the PC copy; a file that changed on the phone overwrites the old PC copy.
use crate::db::Db;
use crate::secrets::SecretStore;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::task::AbortHandle;

pub const PHONE_PORT: &str = "tcp:27474";
const ROOT: &str = "/storage/emulated/0/";
const MARKER: &str = ".pulse-phone-backup";
const PART: &str = ".pulse-phone.part";
const DIR_KEY: &str = "phone_backup.dir";
const TOKEN_KEY: &str = "phone_backup_token";
const ACTIVITY: &str = "app.pulse.homelab/app.pulse.homelab.ui.PhoneBackupActivity";
const UNPLUGGED: &str = "Phone unplugged. Start again to continue.";
const FIND: &str = "find /storage/emulated/0/ \\( -path /storage/emulated/0/Android/data -o -path /storage/emulated/0/Android/obb \
-o -name .thumbnails -o -name '.trashed-*' -o -name '.pending-*' \\) -prune -o -type f -printf '%s %T@ %P\\0' 2>/dev/null; printf 'end %s\\0' $?";

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    /// `no_phone`, `unauthorized` or `ready`.
    pub phone: String,
    /// `idle`, `scanning`, `copying`, `done`, `stopped` or `failed`.
    pub state: String,
    pub files_done: u64,
    pub files_total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub errors: u64,
    pub message: String,
}

impl Status {
    pub fn running(&self) -> bool { matches!(self.state.as_str(), "scanning" | "copying") }
}

#[derive(Debug, PartialEq)]
struct Entry { size: u64, mtime: i64, rel: PathBuf }

/// Parses `find` output. Returns the files and whether some folders could not be read.
fn parse_list(out: &[u8]) -> Result<(Vec<Entry>, bool), String> {
    let bad = || "The phone's file list was incomplete".to_string();
    let mut records: Vec<&[u8]> = out.split(|b| *b == 0).filter(|r| !r.is_empty()).collect();
    let end = records.pop().and_then(|r| r.strip_prefix(b"end ")).ok_or_else(bad)?;
    let partial = end != b"0";
    let mut files = Vec::new();
    for r in records {
        let mut f = r.splitn(3, |b| *b == b' ');
        let (Some(size), Some(time), Some(path)) = (f.next(), f.next(), f.next()) else { return Err(bad()) };
        let num = |s: &[u8]| std::str::from_utf8(s).ok().and_then(|s| s.split('.').next()?.parse::<i64>().ok()).ok_or_else(bad);
        let rel = PathBuf::from(OsStr::from_bytes(path));
        // A path from the phone must stay inside the backup folder and must not replace our own two files.
        if rel.as_os_str().is_empty() || !rel.components().all(|c| matches!(c, Component::Normal(_))) || rel == Path::new(MARKER) || rel == Path::new(PART) { continue; }
        files.push(Entry { size: num(size)? as u64, mtime: num(time)?, rel });
    }
    if files.is_empty() && partial { return Err("The phone's files could not be read. Unlock the phone and try again.".into()); }
    Ok((files, partial))
}

fn up_to_date(dest: &Path, e: &Entry) -> bool {
    dest.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == e.size && m.mtime() == e.mtime)
}

/// Removes our own temporary file (a folder if a phone file turned into one mid-run). Nothing else is ever deleted.
fn clear_part(dir: &Path) {
    let part = dir.join(PART);
    if std::fs::remove_file(&part).is_err() { let _ = std::fs::remove_dir_all(&part); }
}

pub struct PhoneBackup {
    adb: PathBuf,
    db: Arc<Db>,
    secrets: Arc<dyn SecretStore>,
    status: Mutex<Status>,
    job: Mutex<Option<AbortHandle>>,
}

impl PhoneBackup {
    pub fn new(adb: impl Into<PathBuf>, db: Arc<Db>, secrets: Arc<dyn SecretStore>) -> Arc<PhoneBackup> {
        let status = Status { phone: "no_phone".into(), state: "idle".into(), ..Status::default() };
        Arc::new(PhoneBackup { adb: adb.into(), db, secrets, status: Mutex::new(status), job: Mutex::new(None) })
    }

    /// While copying, the bytes include the file in flight, so progress and speed move during large files.
    pub fn status(&self) -> Status {
        let mut s = self.status.lock().unwrap().clone();
        if s.state == "copying" { s.bytes_done += std::fs::metadata(Path::new(&self.dir()).join(PART)).map_or(0, |m| m.len()); }
        s
    }
    fn update(&self, f: impl FnOnce(&mut Status)) { f(&mut self.status.lock().unwrap()) }

    pub fn dir(&self) -> String { self.db.setting(DIR_KEY).ok().flatten().unwrap_or_default() }

    /// An empty path turns the feature off.
    pub fn set_dir(&self, dir: &str) -> Result<(), String> {
        let status = self.status.lock().unwrap();
        if status.running() { return Err("A backup is running".into()); }
        if !dir.is_empty() {
            let p = Path::new(dir);
            if !p.is_absolute() || !p.is_dir() { return Err("Choose an existing folder".into()); }
            std::fs::OpenOptions::new().append(true).create(true).open(p.join(MARKER)).map_err(|_| "Cannot write in that folder".to_string())?;
        }
        self.db.set_setting(DIR_KEY, dir).map_err(|e| e.to_string())
    }

    async fn run_adb(&self, args: &[&OsStr], limit: Duration) -> Result<std::process::Output, String> {
        let out = Command::new(&self.adb).args(args).kill_on_drop(true).output();
        match tokio::time::timeout(limit, out).await {
            Err(_) => Err("The phone did not answer in time".into()),
            Ok(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => Err("adb is not installed (package android-tools)".into()),
            Ok(Err(_)) => Err("Could not run adb".into()),
            Ok(Ok(o)) => Ok(o),
        }
    }

    async fn adb(&self, args: &[&str]) -> Result<std::process::Output, String> {
        let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
        self.run_adb(&args, Duration::from_secs(20)).await
    }

    /// The serial of the one USB phone.
    async fn device(&self) -> Result<String, (&'static str, String)> {
        let out = self.adb(&["devices", "-l"]).await.map_err(|e| ("no_phone", e))?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let usb: Vec<(&str, &str)> = text.lines().filter(|l| l.split_whitespace().any(|w| w.starts_with("usb:")))
            .filter_map(|l| { let mut w = l.split_whitespace(); Some((w.next()?, w.next()?)) }).collect();
        match usb[..] {
            [(serial, "device")] => Ok(serial.to_string()),
            [(_, "unauthorized")] => Err(("unauthorized", "Tap Allow on the phone".into())),
            [] | [_] => Err(("no_phone", "No phone connected".into())),
            _ => Err(("no_phone", "Connect only one phone".into())),
        }
    }

    pub fn start(self: &Arc<Self>) -> Result<(), String> {
        {
            let mut s = self.status.lock().unwrap();
            if s.running() { return Err("A backup is already running".into()); }
            *s = Status { phone: s.phone.clone(), state: "scanning".into(), ..Status::default() };
        }
        let me = self.clone();
        let task = tokio::spawn(async move {
            let r = me.run().await;
            me.update(|s| match r {
                Ok(message) => { s.state = "done".into(); s.message = message; }
                Err(message) => { s.state = "failed".into(); s.message = message; }
            });
        });
        *self.job.lock().unwrap() = Some(task.abort_handle());
        Ok(())
    }

    /// Aborting ends the running `adb`. A finished copy is moved into place without an await, so it is never cut in half.
    pub fn stop(&self) {
        if !self.status().running() { return; }
        if let Some(job) = self.job.lock().unwrap().take() { job.abort(); }
        self.update(|s| { s.state = "stopped".into(); s.message = "Stopped".into(); });
    }

    async fn run(&self) -> Result<String, String> {
        let dir = PathBuf::from(self.dir());
        if dir.as_os_str().is_empty() { return Err("Choose a backup folder on the PC first".into()); }
        // The marker proves the drive is mounted. Never create the folder here.
        let marker = dir.join(MARKER);
        let owner = std::fs::read_to_string(&marker).map_err(|_| "The backup folder is missing. Is the drive mounted?".to_string())?;
        let serial = self.device().await.map_err(|(_, m)| m)?;
        match owner.trim() {
            "" => std::fs::write(&marker, &serial).map_err(|_| "Cannot write in the backup folder".to_string())?,
            o if o == serial => {}
            _ => return Err("This folder holds another phone's backup. Choose a different folder.".into()),
        }
        clear_part(&dir); // left behind by a stopped or failed run
        let args = ["-s", &serial, "exec-out", FIND].map(OsStr::new);
        let out = self.run_adb(&args, Duration::from_secs(600)).await?;
        let (files, partial) = parse_list(&out.stdout)?;
        let todo: Vec<Entry> = files.into_iter().filter(|e| !up_to_date(&dir.join(&e.rel), e)).collect();
        let need: u64 = todo.iter().map(|e| e.size).sum();
        let df = Command::new("df").args(["--output=avail", "-B1", "--"]).arg(&dir).output().await.map_err(|_| "Could not check free space".to_string())?;
        let free: u64 = String::from_utf8_lossy(&df.stdout).lines().nth(1).and_then(|l| l.trim().parse().ok()).ok_or("Could not check free space")?;
        if need > free { return Err("Not enough free space in the backup folder".into()); }
        self.update(|s| { s.state = "copying".into(); s.files_total = todo.len() as u64; s.bytes_total = need; });
        for e in &todo {
            if let Err(m) = self.copy(&serial, &dir, e).await {
                if m == "full" { return Err("The backup drive is full".into()); }
                if !marker.exists() { return Err("The backup folder disappeared".into()); }
                if !self.adb(&["-s", &serial, "get-state"]).await.is_ok_and(|o| o.stdout.starts_with(b"device")) { return Err(UNPLUGGED.into()); }
                self.update(|s| s.errors += 1);
            }
            self.update(|s| { s.files_done += 1; s.bytes_done += e.size; });
        }
        clear_part(&dir);
        let s = self.status();
        let mut message = format!("{} files copied", s.files_done - s.errors);
        if s.errors > 0 { message += &format!(", {} failed", s.errors); }
        if partial { message += ". Some folders could not be read"; }
        Ok(message)
    }

    async fn copy(&self, serial: &str, dir: &Path, e: &Entry) -> Result<(), String> {
        let part = dir.join(PART);
        clear_part(dir);
        let mut remote = OsString::from(ROOT);
        remote.push(&e.rel);
        let args = [OsStr::new("-s"), OsStr::new(serial), OsStr::new("pull"), OsStr::new("-a"), &remote, part.as_os_str()];
        let limit = Duration::from_secs(60 + e.size / 1_000_000);
        let out = self.run_adb(&args, limit).await?;
        if !out.status.success() {
            let text = [out.stdout, out.stderr].concat();
            return Err(if String::from_utf8_lossy(&text).contains("No space left") { "full" } else { "pull failed" }.into());
        }
        if part.metadata().map(|m| m.len()).ok() != Some(e.size) { return Err("changed while copying".into()); }
        let dest = dir.join(&e.rel);
        let io = |x: std::io::Error| if x.kind() == std::io::ErrorKind::StorageFull { "full".to_string() } else { "write failed".to_string() };
        std::fs::File::open(&part).and_then(|f| f.sync_all()).map_err(io)?;
        if let Some(p) = dest.parent() { std::fs::create_dir_all(p).map_err(io)?; }
        std::fs::rename(&part, &dest).map_err(io)
    }

    /// The secret the phone must send with every request.
    fn token(&self) -> Result<String, String> {
        if let Some(t) = self.secrets.get(TOKEN_KEY).map_err(|e| e.to_string())? {
            return String::from_utf8(t).map_err(|_| "The pairing token is damaged".into());
        }
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
        let token = hex::encode(bytes);
        self.secrets.put(TOKEN_KEY, token.as_bytes()).map_err(|e| e.to_string())?;
        Ok(token)
    }

    /// Opens the backup screen on the phone and hands it the pairing token.
    pub async fn open_on_phone(&self) -> Result<(), String> {
        let serial = self.device().await.map_err(|(_, m)| m)?;
        let token = self.token()?;
        let o = self.adb(&["-s", &serial, "shell", "am", "start", "--activity-clear-top", "-n", ACTIVITY, "--es", "token", &token]).await?;
        let text = String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned();
        if !o.status.success() || text.contains("Error") || text.contains("Exception") { return Err("Could not open the screen. Is Homelab Pulse up to date on the phone?".into()); }
        Ok(())
    }

    async fn reply(self: &Arc<Self>, line: &[u8]) -> String {
        #[derive(Deserialize)]
        struct Request { token: String, cmd: String }
        let ok = serde_json::from_slice::<Request>(line).ok().filter(|r| {
            self.secrets.get(TOKEN_KEY).ok().flatten().is_some_and(|t| Sha256::digest(&t) == Sha256::digest(r.token.as_bytes()))
        });
        let Some(r) = ok else { return r#"{"error":"unauthorized"}"#.into() };
        match r.cmd.as_str() {
            "start" => { let _ = self.start(); }
            "stop" => self.stop(),
            _ => {}
        }
        serde_json::to_string(&self.status()).unwrap_or_default()
    }

    /// Serves the phone on a Unix socket; `adb reverse` connects the phone's localhost to it.
    pub async fn serve(self: Arc<Self>, socket: PathBuf) -> std::io::Result<()> {
        let _ = std::fs::remove_file(&socket);
        let listener = tokio::net::UnixListener::bind(&socket)?;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600))?;
        let slots = Arc::new(tokio::sync::Semaphore::new(8));
        loop {
            let Ok((stream, _)) = listener.accept().await else { tokio::time::sleep(Duration::from_secs(1)).await; continue };
            let Ok(slot) = slots.clone().try_acquire_owned() else { continue };
            let me = self.clone();
            tokio::spawn(async move {
                let _slot = slot;
                let _ = tokio::time::timeout(Duration::from_secs(2), async move {
                    let (read, mut write) = stream.into_split();
                    let mut line = Vec::new();
                    BufReader::new(read.take(4096)).read_until(b'\n', &mut line).await?;
                    let answer = me.reply(&line).await + "\n";
                    write.write_all(answer.as_bytes()).await
                }).await;
            });
        }
    }

    /// Keeps the phone state fresh and the `adb reverse` rule in place while a folder is set.
    pub async fn watch(self: Arc<Self>, socket: PathBuf) {
        let target = format!("localfilesystem:{}", socket.display());
        loop {
            if !self.dir().is_empty() {
                let device = self.device().await;
                if let Ok(serial) = &device {
                    let listed = self.adb(&["-s", serial, "reverse", "--list"]).await.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.ends_with(&format!("{PHONE_PORT} {target}"))));
                    if !listed { let _ = self.adb(&["-s", serial, "reverse", PHONE_PORT, &target]).await; }
                }
                let phone = match device { Ok(_) => "ready", Err((p, _)) => p };
                self.update(|s| s.phone = phone.into());
            }
            tokio::time::sleep(Duration::from_secs(5)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemoryStore;

    #[test]
    fn list_parsing_truncates_times_and_refuses_bad_input() {
        let (f, partial) = parse_list(b"3 100.915 DCIM/a b.jpg\x001 5.0 ../evil\x001 5.0 .pulse-phone-backup\x00end 0\x00").unwrap();
        assert_eq!((f, partial), (vec![Entry { size: 3, mtime: 100, rel: "DCIM/a b.jpg".into() }], false));
        assert!(parse_list(b"3 100.0 a\x00").is_err(), "no end marker");
        assert!(parse_list(b"end 1\x00").is_err(), "nothing readable is a failure, not up to date");
    }

    /// A fake `adb` whose phone is a local folder; the real `find` command runs against it.
    fn rig() -> (PathBuf, Arc<PhoneBackup>) {
        static N: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
        let t = std::env::temp_dir().join(format!("pulse-phone-{}-{}", std::process::id(), N.fetch_add(1, std::sync::atomic::Ordering::SeqCst)));
        let _ = std::fs::remove_dir_all(&t);
        for d in ["phone/DCIM", "phone/Android/data", "pc"] { std::fs::create_dir_all(t.join(d)).unwrap(); }
        let script = format!(r#"#!/bin/sh
P='{}'
case "$1 $3" in
  "devices ") echo "S1 device usb:1-1 product:x" ;;
  "-s get-state") echo device ;;
  "-s exec-out") [ -e "$P/slow" ] && exec sleep 5; sh -c "$(printf '%s' "$4" | sed "s|/storage/emulated/0|$P|g")" ;;
  "-s pull") [ -e "$P/unplug" ] && exit 1; cp -p "$P/${{5#/storage/emulated/0/}}" "$6" ;;
esac
"#, t.join("phone").display());
        let adb = t.join("adb");
        std::fs::write(&adb, script).unwrap();
        std::fs::set_permissions(&adb, std::fs::Permissions::from_mode(0o755)).unwrap();
        let b = PhoneBackup::new(adb, Arc::new(Db::open_memory().unwrap()), Arc::new(MemoryStore::default()));
        b.set_dir(t.join("pc").to_str().unwrap()).unwrap();
        (t, b)
    }

    async fn back_up(b: &Arc<PhoneBackup>) -> Status {
        b.start().unwrap();
        while b.status().running() { tokio::time::sleep(Duration::from_millis(10)).await; }
        b.status()
    }

    #[tokio::test]
    async fn copies_new_and_changed_files_and_never_deletes() {
        let (t, b) = rig();
        std::fs::write(t.join("phone/DCIM/it's #1 é.jpg"), "one").unwrap();
        std::fs::write(t.join("phone/Android/data/cache"), "no").unwrap();
        let s = back_up(&b).await;
        assert_eq!((s.state.as_str(), s.files_done, s.errors), ("done", 1, 0), "{}", s.message);
        assert!(!t.join("pc/Android/data").exists());
        assert_eq!(back_up(&b).await.files_total, 0, "second run copies nothing");
        std::fs::write(t.join("phone/DCIM/it's #1 é.jpg"), "changed").unwrap();
        assert_eq!(back_up(&b).await.files_done, 1);
        assert_eq!(std::fs::read(t.join("pc/DCIM/it's #1 é.jpg")).unwrap(), b"changed");
        std::fs::remove_file(t.join("phone/DCIM/it's #1 é.jpg")).unwrap();
        back_up(&b).await;
        assert!(t.join("pc/DCIM/it's #1 é.jpg").exists(), "deleting on the phone keeps the PC copy");
        std::fs::write(t.join("phone/DCIM/b"), "b").unwrap();
        std::fs::write(t.join("phone/unplug"), "").unwrap();
        assert_eq!(back_up(&b).await.errors, 2, "failed pulls are counted, not fatal");
        std::fs::write(t.join("pc/.pulse-phone-backup"), "OTHER").unwrap();
        assert_eq!(back_up(&b).await.state, "failed", "another phone's folder is refused");
        std::fs::remove_dir_all(t).unwrap();
    }

    #[tokio::test]
    async fn stop_ends_a_scan_at_once() {
        let (t, b) = rig();
        std::fs::write(t.join("phone/slow"), "").unwrap();
        b.start().unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;
        b.stop();
        tokio::time::sleep(Duration::from_millis(200)).await;
        assert_eq!(b.status().state, "stopped");
        std::fs::remove_dir_all(t).unwrap();
    }

    #[test]
    fn progress_counts_the_file_in_flight() {
        let (t, b) = rig();
        b.update(|s| { s.state = "copying".into(); s.bytes_done = 10; });
        std::fs::write(t.join("pc").join(PART), "abc").unwrap();
        assert_eq!(b.status().bytes_done, 13);
        std::fs::remove_dir_all(t).unwrap();
    }

    #[tokio::test]
    async fn socket_requests_need_the_token() {
        let (t, b) = rig();
        assert!(b.reply(br#"{"token":"x","cmd":"start"}"#).await.contains("unauthorized"));
        assert_eq!(b.status().state, "idle");
        assert!(b.secrets.get(TOKEN_KEY).unwrap().is_none(), "a request never creates the token");
        let token = b.token().unwrap();
        let answer = b.reply(format!(r#"{{"token":"{token}","cmd":"status"}}"#).as_bytes()).await;
        assert!(answer.contains(r#""state":"idle""#) && !answer.contains(t.to_str().unwrap()), "{answer}");
        std::fs::remove_dir_all(t).unwrap();
    }
}

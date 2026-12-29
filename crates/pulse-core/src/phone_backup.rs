//! Phone backup: copies new and changed files from the phone's shared storage over `adb`. Nothing is ever deleted
//! from the PC copy; a file that changed on the phone overwrites the old PC copy, unless the old one was deleted
//! from the phone through here. `files` holds what happens after a backup: verify, delete from the phone, restore.
use crate::db::Db;
use crate::secrets::SecretStore;
use serde::{Deserialize, Serialize};
use hmac::{Hmac, KeyInit, Mac};
use sha2::Sha256;
use std::ffi::{OsStr, OsString};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt, BufReader};
use tokio::process::Command;
use tokio::task::AbortHandle;

pub const PHONE_PORT: &str = "tcp:27474";
const ROOT: &str = "/storage/emulated/0/";
const MARKER: &str = ".pulse-phone-backup";
const PART: &str = ".pulse-phone.part";
/// Paths deleted from the phone through here: their PC copy is the only one, so it is never overwritten.
const DELETED: &str = ".pulse-phone-deleted";
const DIR_KEY: &str = "phone_backup.dir";
const TOKEN_KEY: &str = "phone_backup_token";
const HISTORY_KEY: &str = "phone_backup.history";
const ACTIVITY: &str = "app.pulse.homelab/app.pulse.homelab.ui.PhoneBackupActivity";
const UNPLUGGED: &str = "Phone unplugged. Start again to continue.";
/// `find` over shared storage without what is never backed up. Listing and checksums must skip the same files.
macro_rules! phone_files {
    () => { "cd /storage/emulated/0 && find . \\( -path ./Android/data -o -path ./Android/obb -o -name .thumbnails -o -name '.trashed-*' \
-o -name '.pending-*' -o -name .pulse-restore.part \\) -prune -o -type f " };
}
const FIND: &str = concat!(phone_files!(), "-printf '%s %T@ %P\\0' 2>/dev/null; printf 'end %s\\0' $?");

// After the macro, which it uses.
mod files;
pub use files::Row;

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Status {
    /// `no_phone`, `unauthorized`, `no_link` (the PC can reach the phone, not the other way) or `ready`.
    pub phone: String,
    /// `idle`, `scanning`, `copying`, `verifying`, `deleting`, `restoring`, `done`, `stopped` or `failed`.
    pub state: String,
    /// The last or current job: `backup`, `verify`, `restore_list`, `delete` or `restore`.
    pub task: String,
    /// Which list can be browsed: `delete` (verified files), `restore` (files missing on the phone) or empty.
    pub listing: String,
    pub selected_files: u64,
    pub selected_bytes: u64,
    /// Estimated seconds left; 0 when unknown.
    pub eta_secs: u64,
    pub files_done: u64,
    pub files_total: u64,
    pub bytes_done: u64,
    pub bytes_total: u64,
    pub errors: u64,
    pub message: String,
}

impl Status {
    pub fn running(&self) -> bool { matches!(self.state.as_str(), "scanning" | "copying" | "verifying" | "deleting" | "restoring") }
}

/// One backup, and what happened to it afterwards.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Run {
    pub at_ms: i64,
    pub copied: u64,
    pub bytes: u64,
    pub failed: u64,
    /// `done`, `failed` or `stopped`.
    pub result: String,
    /// Files that matched by checksum, if a verify ran after this backup.
    pub verified: Option<u64>,
    pub unverified: u64,
    /// Files deleted from the phone after this backup.
    pub deleted: u64,
}

#[derive(Clone, Debug, PartialEq)]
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
        if rel.as_os_str().is_empty() || !rel.components().all(|c| matches!(c, Component::Normal(_))) || is_ours(&rel) { continue; }
        files.push(Entry { size: num(size)? as u64, mtime: num(time)?, rel });
    }
    if files.is_empty() && partial { return Err("The phone's files could not be read. Unlock the phone and try again.".into()); }
    Ok((files, partial))
}

/// Our own files in the root of the backup folder.
fn is_ours(rel: &Path) -> bool { [MARKER, PART, DELETED].iter().any(|n| rel == Path::new(n)) }

fn hmac(key: &[u8], parts: &[&str]) -> Hmac<Sha256> {
    let mut mac = Hmac::<Sha256>::new_from_slice(key).expect("any key length works");
    for p in parts { mac.update(p.as_bytes()); }
    mac
}

/// Seconds left, from how much is done. Each file also counts as `per_file` bytes, because many small files
/// take longer than their size says.
fn eta(elapsed: f64, s: &Status, per_file: u64) -> u64 {
    let done = (s.bytes_done + s.files_done * per_file) as f64;
    let total = (s.bytes_total + s.files_total * per_file) as f64;
    if elapsed < 3.0 || done <= 0.0 || total <= done { return 0; }
    (elapsed * (total - done) / done).ceil() as u64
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
    started: Mutex<Instant>,
    pick: Mutex<Option<files::Pick>>,
    pending: Mutex<Option<files::Pending>>,
}

impl PhoneBackup {
    pub fn new(adb: impl Into<PathBuf>, db: Arc<Db>, secrets: Arc<dyn SecretStore>) -> Arc<PhoneBackup> {
        let status = Status { phone: "no_phone".into(), state: "idle".into(), ..Status::default() };
        Arc::new(PhoneBackup { adb: adb.into(), db, secrets, status: Mutex::new(status), job: Mutex::new(None), started: Mutex::new(Instant::now()), pick: Mutex::new(None), pending: Mutex::new(None) })
    }

    /// While copying, the bytes include the file in flight, so progress and speed move during large files.
    pub fn status(&self) -> Status {
        let mut s = self.status.lock().unwrap().clone();
        if s.state == "copying" { s.bytes_done += std::fs::metadata(Path::new(&self.dir()).join(PART)).map_or(0, |m| m.len()); }
        if s.running() {
            let per_file = if s.state == "verifying" { 200_000 } else { 1_000_000 };
            s.eta_secs = eta(self.started.lock().unwrap().elapsed().as_secs_f64(), &s, per_file);
        }
        if let Some(p) = self.pick.lock().unwrap().as_ref() {
            s.listing = p.kind.into();
            (s.selected_files, s.selected_bytes) = p.selected_totals();
        }
        s
    }
    fn update(&self, f: impl FnOnce(&mut Status)) { f(&mut self.status.lock().unwrap()) }

    /// The last 30 backups, newest first.
    pub fn history(&self) -> Vec<Run> {
        self.db.setting(HISTORY_KEY).ok().flatten().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
    }

    fn edit_history(&self, f: impl FnOnce(&mut Vec<Run>)) {
        let mut runs = self.history();
        f(&mut runs);
        runs.truncate(30);
        if let Ok(s) = serde_json::to_string(&runs) { let _ = self.db.set_setting(HISTORY_KEY, &s); }
    }

    /// Adds the backup that just ended to the history; other jobs add nothing.
    fn record_backup(&self) {
        let s = self.status.lock().unwrap().clone();
        if s.task != "backup" { return; }
        let at_ms = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_millis() as i64);
        let run = Run { at_ms, copied: s.files_done.saturating_sub(s.errors), bytes: s.bytes_done, failed: s.errors, result: s.state, ..Run::default() };
        self.edit_history(|runs| runs.insert(0, run));
    }

    pub fn dir(&self) -> String { self.db.setting(DIR_KEY).ok().flatten().unwrap_or_default() }

    /// An empty path turns the feature off.
    pub fn set_dir(&self, dir: &str) -> Result<(), String> {
        let status = self.status.lock().unwrap();
        if status.running() { return Err("A backup is running".into()); }
        self.forget_pick();
        if !dir.is_empty() {
            let p = Path::new(dir);
            if !p.is_absolute() || !p.is_dir() { return Err("Choose an existing folder".into()); }
            // A backup overwrites same-named files, so never adopt a folder that holds something else.
            if !p.join(MARKER).exists() && std::fs::read_dir(p).map_err(|_| "Cannot read that folder".to_string())?.next().is_some() {
                return Err("Choose an empty folder, or one used for this backup before".into());
            }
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
        self.spawn("backup", "scanning", |me| async move { me.run().await })
    }

    /// Runs one job at a time and records how it ended.
    fn spawn<F, Fut>(self: &Arc<Self>, task: &str, state: &str, job: F) -> Result<(), String>
    where F: FnOnce(Arc<Self>) -> Fut + Send + 'static, Fut: std::future::Future<Output = Result<String, String>> + Send + 'static {
        let mut slot = self.job.lock().unwrap();
        {
            let mut s = self.status.lock().unwrap();
            if s.running() { return Err("Something is already running".into()); }
            *s = Status { phone: s.phone.clone(), task: task.into(), state: state.into(), ..Status::default() };
        }
        self.forget_pick();
        *self.started.lock().unwrap() = Instant::now();
        let me = self.clone();
        let handle = tokio::spawn(async move {
            let r = job(me.clone()).await;
            me.update(|s| match r {
                Ok(message) => { s.state = "done".into(); s.message = message; }
                Err(message) => { s.state = "failed".into(); s.message = message; }
            });
            me.record_backup();
        });
        *slot = Some(handle.abort_handle());
        Ok(())
    }

    fn forget_pick(&self) {
        *self.pick.lock().unwrap() = None;
        *self.pending.lock().unwrap() = None;
    }

    /// Starts the clock for the time estimate once the real work begins.
    fn working(&self, state: &str, files: u64, bytes: u64) {
        *self.started.lock().unwrap() = Instant::now();
        self.update(|s| { s.state = state.into(); s.files_total = files; s.bytes_total = bytes; });
    }

    /// The backup folder and the phone it belongs to.
    async fn open_folder(&self) -> Result<(PathBuf, String), String> {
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
        Ok((dir, serial))
    }

    async fn scan(&self, serial: &str) -> Result<(Vec<Entry>, bool), String> {
        let args = ["-s", serial, "exec-out", FIND].map(OsStr::new);
        parse_list(&self.run_adb(&args, Duration::from_secs(600)).await?.stdout)
    }

    /// Aborting ends the running `adb`. A finished copy is moved into place without an await, so it is never cut in half.
    pub fn stop(&self) {
        if !self.status().running() { return; }
        if let Some(job) = self.job.lock().unwrap().take() { job.abort(); }
        self.update(|s| { s.state = "stopped".into(); s.message = "Stopped".into(); });
        self.record_backup();
    }

    async fn run(&self) -> Result<String, String> {
        let (dir, serial) = self.open_folder().await?;
        let marker = dir.join(MARKER);
        clear_part(&dir); // left behind by a stopped or failed run
        let (files, partial) = self.scan(&serial).await?;
        let deleted = files::read_deleted(&dir)?;
        let todo: Vec<Entry> = files.into_iter().filter(|e| !up_to_date(&dir.join(&e.rel), e)).collect();
        let need: u64 = todo.iter().map(|e| e.size).sum();
        let df = Command::new("df").args(["--output=avail", "-B1", "--"]).arg(&dir).output().await.map_err(|_| "Could not check free space".to_string())?;
        let free: u64 = String::from_utf8_lossy(&df.stdout).lines().nth(1).and_then(|l| l.trim().parse().ok()).ok_or("Could not check free space")?;
        if need > free { return Err("Not enough free space in the backup folder".into()); }
        self.working("copying", todo.len() as u64, need);
        for e in &todo {
            if let Err(m) = self.copy(&serial, &dir, e, deleted.contains(&e.rel)).await {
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

    async fn copy(&self, serial: &str, dir: &Path, e: &Entry, keep_old: bool) -> Result<(), String> {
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
        if keep_old && dest.is_file() { files::set_aside(&dest).map_err(io)?; }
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

    /// Answers one request. The phone proves it knows the token with an HMAC over our one-time `nonce` and its
    /// request, so the token itself never crosses the socket.
    async fn reply(self: &Arc<Self>, nonce: &str, line: &[u8]) -> String {
        #[derive(Deserialize)]
        struct Signed { mac: String, body: String }
        #[derive(Deserialize)]
        struct Request { cmd: String, #[serde(default)] path: String, #[serde(default)] code: String }
        let token = self.secrets.get(TOKEN_KEY).ok().flatten().unwrap_or_default();
        let signed = serde_json::from_slice::<Signed>(line).ok().filter(|r| {
            !token.is_empty() && hex::decode(&r.mac).is_ok_and(|m| hmac(&token, &[nonce, &r.body]).verify_slice(&m).is_ok())
        });
        let Some(r) = signed.and_then(|s| serde_json::from_str::<Request>(&s.body).ok()) else { return r#"{"error":"unauthorized"}"#.into() };
        let mut rows = None;
        let done = match r.cmd.as_str() {
            "start" => self.start(),
            "stop" => { self.stop(); Ok(()) }
            "verify" => self.verify(),
            "restore_list" => self.restore_list(),
            "browse" => { rows = Some(self.browse(&r.path)); Ok(()) }
            "toggle" => { self.toggle(&r.path); rows = Some(self.browse(files::parent(&r.path))); Ok(()) }
            "delete" => self.request_delete().await,
            "approve" => self.approve(&r.code),
            "restore" => self.restore(),
            _ => Ok(()),
        };
        let mut answer = serde_json::to_value(self.status()).unwrap_or_default();
        if let Some(rows) = rows { answer["rows"] = serde_json::to_value(rows).unwrap_or_default(); }
        if let Err(m) = done { answer["message"] = m.into(); }
        if !self.status().running() { answer["history"] = serde_json::to_value(self.history()).unwrap_or_default(); }
        // Signed too, so another app on the phone cannot pose as this PC.
        let body = answer.to_string();
        let mac = hex::encode(hmac(&token, &[nonce, "reply", &body]).finalize().into_bytes());
        serde_json::json!({ "mac": mac, "body": body }).to_string()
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
                let (read, mut write) = stream.into_split();
                let mut bytes = [0u8; 16];
                if getrandom::fill(&mut bytes).is_err() { return; }
                let nonce = hex::encode(bytes);
                let mut line = Vec::new();
                let ask = async {
                    write.write_all(format!("{nonce}\n").as_bytes()).await?;
                    BufReader::new(read.take(4096)).read_until(b'\n', &mut line).await
                };
                if !matches!(tokio::time::timeout(Duration::from_secs(5), ask).await, Ok(Ok(_))) { return; }
                let answer = me.reply(&nonce, &line).await + "\n";
                let _ = tokio::time::timeout(Duration::from_secs(20), write.write_all(answer.as_bytes())).await;
            });
        }
    }

    /// Keeps the phone state fresh and the `adb reverse` rule in place while a folder is set.
    pub async fn watch(self: Arc<Self>, socket: PathBuf) {
        let target = format!("localfilesystem:{}", socket.display());
        loop {
            if !self.dir().is_empty() {
                let device = self.device().await;
                let mut linked = true;
                if let Ok(serial) = &device {
                    let listed = self.adb(&["-s", serial, "reverse", "--list"]).await.is_ok_and(|o| String::from_utf8_lossy(&o.stdout).lines().any(|l| l.ends_with(&format!("{PHONE_PORT} {target}"))));
                    if !listed { linked = self.adb(&["-s", serial, "reverse", PHONE_PORT, &target]).await.is_ok_and(|o| o.status.success()); }
                }
                let phone = match device { Ok(_) if linked => "ready", Ok(_) => "no_link", Err((p, _)) => p };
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
  "-s shell") shift 3; case "$1" in
      am) eval "echo \"\${{$#}}\"" >/dev/null; printf '%s ' "$@" >"$P/../am" ;;
      *) sh -c "$(printf '%s' "$1" | sed "s|/storage/emulated/0|$P|g")" ;; esac ;;
  "-s push") [ -e "$P/unplug" ] && exit 1; cp -p "$4" "$P/${{5#/storage/emulated/0/}}" ;;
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

    async fn wait(b: &Arc<PhoneBackup>) -> Status {
        while b.status().running() { tokio::time::sleep(Duration::from_millis(10)).await; }
        b.status()
    }

    /// The code the PC sent to the phone's approval screen.
    fn sent_code(t: &Path) -> String {
        let am = std::fs::read_to_string(t.join("am")).unwrap();
        am.split("--es code ").nth(1).unwrap().split(' ').next().unwrap().to_string()
    }

    #[tokio::test]
    async fn only_verified_unchanged_files_are_deleted_and_only_with_the_code() {
        let (t, b) = rig();
        let (phone, pc) = (t.join("phone/DCIM"), t.join("pc/DCIM"));
        let odd = "it's $(touch hacked) .jpg";
        for n in [odd, "keep.jpg", "bad.jpg", "late.jpg"] { std::fs::write(phone.join(n), n).unwrap(); }
        back_up(&b).await;
        // Same size and time, different content: only a checksum can see it.
        let time = std::fs::metadata(pc.join("bad.jpg")).unwrap().modified().unwrap();
        std::fs::write(pc.join("bad.jpg"), "BAD.jpg").unwrap();
        std::fs::File::options().write(true).open(pc.join("bad.jpg")).unwrap().set_modified(time).unwrap();
        b.verify().unwrap();
        let s = wait(&b).await;
        assert_eq!((s.listing.as_str(), s.errors), ("delete", 1), "{}", s.message);
        assert_eq!(b.browse("").iter().map(|r| (r.name.clone(), r.files)).collect::<Vec<_>>(), vec![("DCIM".to_string(), 3)]);
        assert!(b.request_delete().await.is_err(), "nothing is ticked at first");
        b.toggle("DCIM/");
        b.toggle("DCIM/keep.jpg");
        assert_eq!(b.status().selected_files, 2);
        b.request_delete().await.unwrap();
        std::fs::write(phone.join("late.jpg"), "edited after the check").unwrap();
        assert!(b.approve("nope").is_err());
        assert!(phone.join(odd).exists(), "nothing goes without the code");
        let code = sent_code(&t);
        b.approve(&code).unwrap();
        let s = wait(&b).await;
        assert!(!phone.join(odd).exists(), "{}", s.message);
        assert!(phone.join("keep.jpg").exists() && phone.join("bad.jpg").exists() && phone.join("late.jpg").exists());
        assert!(!t.join("hacked").exists() && !phone.join("hacked").exists());
        assert!(pc.join(odd).exists(), "the PC copy stays");
        assert!(b.approve(&code).is_err(), "a code works once");

        // A new file under a deleted name must not destroy the only copy of the old one.
        std::fs::write(phone.join(odd), "a different picture").unwrap();
        back_up(&b).await;
        assert_eq!(std::fs::read_to_string(pc.join(odd)).unwrap(), "a different picture");
        assert_eq!(std::fs::read_to_string(pc.join("it's $(touch hacked)  (deleted from phone 1).jpg")).unwrap(), odd);
        std::fs::remove_dir_all(t).unwrap();
    }

    #[tokio::test]
    async fn delete_rechecks_contents_and_old_approvals_die_with_the_ticks() {
        let (t, b) = rig();
        let phone = t.join("phone/DCIM");
        std::fs::write(phone.join("a.jpg"), "aaa").unwrap();
        std::fs::write(phone.join("b.jpg"), "bbb").unwrap();
        back_up(&b).await;
        b.verify().unwrap();
        wait(&b).await;
        b.toggle("DCIM/");
        b.request_delete().await.unwrap();
        let old = sent_code(&t);
        b.toggle("DCIM/b.jpg");
        assert!(b.approve(&old).is_err(), "changing the ticks cancels the approval");
        b.toggle("DCIM/b.jpg");
        b.request_delete().await.unwrap();
        // Edited after the check, but with the same size and time.
        let time = std::fs::metadata(phone.join("a.jpg")).unwrap().modified().unwrap();
        std::fs::write(phone.join("a.jpg"), "AAA").unwrap();
        std::fs::File::options().write(true).open(phone.join("a.jpg")).unwrap().set_modified(time).unwrap();
        b.approve(&sent_code(&t)).unwrap();
        wait(&b).await;
        assert!(phone.join("a.jpg").exists() && !phone.join("b.jpg").exists());
        // If the list of deleted files cannot be read, a backup must not overwrite anything.
        std::fs::remove_file(t.join("pc/.pulse-phone-deleted")).unwrap();
        std::fs::create_dir(t.join("pc/.pulse-phone-deleted")).unwrap();
        assert_eq!(back_up(&b).await.state, "failed");
        std::fs::remove_dir_all(t).unwrap();
    }

    #[test]
    fn a_folder_with_other_files_is_refused() {
        let (t, b) = rig();
        std::fs::create_dir(t.join("mine")).unwrap();
        std::fs::write(t.join("mine/cv.pdf"), "x").unwrap();
        assert!(b.set_dir(t.join("mine").to_str().unwrap()).is_err());
        assert!(b.set_dir(t.join("pc").to_str().unwrap()).is_ok(), "a folder used before is fine");
        std::fs::remove_dir_all(t).unwrap();
    }

    #[tokio::test]
    async fn a_signed_request_over_the_socket_gets_a_signed_reply() {
        let (t, b) = rig();
        let (token, path) = (b.token().unwrap(), t.join("sock"));
        tokio::spawn(b.clone().serve(path.clone()));
        while !path.exists() { tokio::time::sleep(Duration::from_millis(10)).await; }
        let (read, mut write) = tokio::net::UnixStream::connect(&path).await.unwrap().into_split();
        let mut read = BufReader::new(read);
        let (mut nonce, mut reply) = (String::new(), String::new());
        read.read_line(&mut nonce).await.unwrap();
        let mut request = signed(&token, nonce.trim(), r#"{"cmd":"status"}"#);
        request.push(b'\n');
        write.write_all(&request).await.unwrap();
        read.read_line(&mut reply).await.unwrap();
        assert!(opened(&token, nonce.trim(), &reply).contains(r#""state":"idle""#));
        std::fs::remove_dir_all(t).unwrap();
    }

    /// The body of a reply, after checking its signature.
    fn opened(token: &str, nonce: &str, reply: &str) -> String {
        let v: serde_json::Value = serde_json::from_str(reply).unwrap();
        let body = v["body"].as_str().unwrap().to_string();
        assert!(hmac(token.as_bytes(), &[nonce, "reply", &body]).verify_slice(&hex::decode(v["mac"].as_str().unwrap()).unwrap()).is_ok());
        body
    }

    #[tokio::test]
    async fn history_shows_each_backup_and_what_happened_to_it() {
        let (t, b) = rig();
        std::fs::write(t.join("phone/DCIM/a.jpg"), "a").unwrap();
        back_up(&b).await;
        b.verify().unwrap();
        wait(&b).await;
        b.toggle("DCIM/");
        b.request_delete().await.unwrap();
        b.approve(&sent_code(&t)).unwrap();
        wait(&b).await;
        back_up(&b).await;
        let h = b.history();
        assert_eq!(h.len(), 2, "verify and delete add no entry");
        assert_eq!((h[1].copied, h[1].verified, h[1].unverified, h[1].deleted), (1, Some(1), 0, 1));
        assert_eq!((h[0].copied, h[0].verified, h[0].deleted, h[0].result.as_str()), (0, None, 0, "done"));
        std::fs::remove_dir_all(t).unwrap();
    }

    #[tokio::test]
    async fn restore_adds_only_missing_files() {
        let (t, b) = rig();
        let phone = t.join("phone/DCIM");
        std::fs::write(phone.join("gone.jpg"), "gone").unwrap();
        std::fs::write(phone.join("here.jpg"), "old").unwrap();
        back_up(&b).await;
        std::fs::remove_file(phone.join("gone.jpg")).unwrap();
        std::fs::write(phone.join("here.jpg"), "newer on the phone").unwrap();
        std::fs::write(t.join("pc/DCIM/x (deleted from phone 1).jpg"), "old").unwrap();
        b.restore_list().unwrap();
        assert_eq!(wait(&b).await.listing, "restore");
        b.toggle("DCIM/");
        assert_eq!(b.status().selected_files, 1);
        std::fs::write(t.join("phone/unplug"), "").unwrap();
        b.restore().unwrap();
        wait(&b).await;
        assert!(!phone.join("gone.jpg").exists(), "a failed push leaves nothing under the real name");
        std::fs::remove_file(t.join("phone/unplug")).unwrap();
        b.restore_list().unwrap();
        wait(&b).await;
        b.toggle("DCIM/gone.jpg");
        b.restore().unwrap();
        wait(&b).await;
        assert_eq!(std::fs::read_to_string(phone.join("gone.jpg")).unwrap(), "gone");
        assert_eq!(std::fs::read_to_string(phone.join("here.jpg")).unwrap(), "newer on the phone");
        std::fs::remove_dir_all(t).unwrap();
    }

    #[test]
    fn time_left_counts_small_files_too() {
        let s = Status { files_done: 1, files_total: 3, bytes_done: 0, bytes_total: 0, ..Status::default() };
        assert_eq!(eta(10.0, &s, 1_000), 20);
        assert_eq!(eta(1.0, &s, 1_000), 0, "too early to guess");
    }

    fn signed(token: &str, nonce: &str, body: &str) -> Vec<u8> {
        let mut mac = Hmac::<Sha256>::new_from_slice(token.as_bytes()).unwrap();
        mac.update(nonce.as_bytes());
        mac.update(body.as_bytes());
        serde_json::json!({ "mac": hex::encode(mac.finalize().into_bytes()), "body": body }).to_string().into_bytes()
    }

    #[tokio::test]
    async fn socket_requests_need_a_fresh_signature() {
        let (t, b) = rig();
        let start = r#"{"cmd":"start"}"#;
        assert!(b.reply("n1", &signed("x", "n1", start)).await.contains("unauthorized"));
        assert!(b.secrets.get(TOKEN_KEY).unwrap().is_none(), "a request never creates the token");
        let token = b.token().unwrap();
        assert!(b.reply("n2", &signed(&token, "n1", start)).await.contains("unauthorized"), "an old request cannot be replayed");
        assert_eq!(b.status().state, "idle");
        let answer = opened(&token, "n3", &b.reply("n3", &signed(&token, "n3", r#"{"cmd":"status"}"#)).await);
        assert!(answer.contains(r#""state":"idle""#) && !answer.contains(t.to_str().unwrap()), "{answer}");
        std::fs::remove_dir_all(t).unwrap();
    }
}

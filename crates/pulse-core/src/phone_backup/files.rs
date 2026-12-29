//! After a backup: verify it by checksum, delete verified files from the phone, or put files back.
use super::*;
use sha2::Digest;
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::Write;

const RESTORE_PART: &str = "/storage/emulated/0/.pulse-restore.part";
const HASH: &str = concat!(phone_files!(), "-print0 | xargs -0 sha256sum 2>/dev/null");
/// How long a delete waits for the fingerprint on the phone.
const APPROVAL: Duration = Duration::from_secs(120);

/// A list of files the user ticks from. It lives in the daemon, so both screens show the same ticks.
pub(super) struct Pick {
    pub(super) kind: &'static str,
    serial: String,
    files: Vec<Entry>,
    selected: BTreeSet<usize>,
}

impl Pick {
    pub(super) fn selected_totals(&self) -> (u64, u64) { (self.selected.len() as u64, self.selected.iter().map(|i| self.files[*i].size).sum()) }

    /// Files at `path`: a folder ends in `/`, the empty path is everything.
    fn under(&self, path: &str) -> Vec<usize> {
        (0..self.files.len()).filter(|i| {
            let rel = self.files[*i].rel.to_str().unwrap_or_default();
            if path.is_empty() || path.ends_with('/') { rel.starts_with(path) } else { rel == path }
        }).collect()
    }
}

/// A delete that waits for approval. The code only travels to the phone's approval screen.
pub(super) struct Pending { code: String, serial: String, files: Vec<Entry>, at: Instant }

/// One line of the chooser.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Row { pub name: String, pub path: String, pub dir: bool, pub files: u64, pub bytes: u64, pub picked: u64 }

/// The folder holding `path`, as `browse` takes it.
pub(super) fn parent(path: &str) -> &str {
    let p = path.strip_suffix('/').unwrap_or(path);
    p.rfind('/').map_or("", |i| &p[..=i])
}

/// Failing to read the list is an error: without it a backup could overwrite the only copy of a deleted file.
pub(super) fn read_deleted(dir: &Path) -> Result<HashSet<PathBuf>, String> {
    match std::fs::read(dir.join(DELETED)) {
        Ok(list) => Ok(list.split(|b| *b == 0).filter(|r| !r.is_empty()).map(|r| PathBuf::from(OsStr::from_bytes(r))).collect()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(HashSet::new()),
        Err(_) => Err("Could not read the list of files deleted from the phone".into()),
    }
}

/// Renames a PC copy out of the way of a new file with the same name.
pub(super) fn set_aside(file: &Path) -> std::io::Result<()> {
    let stem = file.file_stem().unwrap_or_default().to_string_lossy();
    let ext = file.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    let free = (1..).map(|n| file.with_file_name(format!("{stem} (deleted from phone {n}){ext}"))).find(|p| p.symlink_metadata().is_err()).expect("a free name");
    std::fs::rename(file, free)
}

/// A `sha256sum` line: hash, two spaces, name.
fn hash_line(line: &[u8]) -> Option<(&[u8], &[u8])> {
    let line = line.strip_suffix(b"\n").unwrap_or(line);
    (line.get(64..66)? == b"  ").then(|| (&line[..64], &line[66..]))
}

/// Names that `sha256sum` cannot print unambiguously are never verified.
fn plain(rel: &Path) -> bool { rel.to_str().is_some_and(|r| !r.contains(['\n', '\r', '\\'])) }

/// Single-quoted for the phone's shell.
fn quote(s: &str) -> String { format!("'{}'", s.replace('\'', r"'\''")) }

fn remote(rel: &str) -> String { format!("{ROOT}{rel}") }

/// Every file in the backup folder, without following links.
fn pc_files(dir: &Path, rel: &Path, out: &mut Vec<Entry>) -> std::io::Result<()> {
    for item in std::fs::read_dir(dir.join(rel))? {
        let item = item?;
        let rel = rel.join(item.file_name());
        let meta = item.metadata()?;
        if meta.is_dir() { pc_files(dir, &rel, out)?; }
        else if meta.is_file() && !is_ours(&rel) && rel.to_str().is_some() { out.push(Entry { size: meta.len(), mtime: meta.mtime(), rel }); }
    }
    Ok(())
}

fn sha256(file: &Path) -> Option<String> {
    let mut f = std::fs::File::open(file).ok()?;
    // Drop the cached copy first, so a bad write to the disk cannot pass the check.
    f.sync_data().ok()?;
    // SAFETY: advice about an open descriptor; no memory is passed.
    unsafe { libc::posix_fadvise(std::os::fd::AsRawFd::as_raw_fd(&f), 0, 0, libc::POSIX_FADV_DONTNEED) };
    let mut hash = Sha256::new();
    let mut buf = vec![0u8; 1 << 20];
    loop {
        match std::io::Read::read(&mut f, &mut buf).ok()? { 0 => break, n => hash.update(&buf[..n]) }
    }
    Some(hex::encode(hash.finalize()))
}

impl PhoneBackup {
    pub fn verify(self: &Arc<Self>) -> Result<(), String> {
        self.spawn("verify", "scanning", |me| async move { me.run_verify().await })
    }

    async fn run_verify(&self) -> Result<String, String> {
        let (dir, serial) = self.open_folder().await?;
        let (files, partial) = self.scan(&serial).await?;
        let total = files.len() as u64;
        self.working("verifying", total, files.iter().map(|e| e.size).sum());
        let mut left: HashMap<Vec<u8>, Entry> = files.into_iter().filter(|e| plain(&e.rel)).map(|e| (e.rel.as_os_str().as_bytes().to_vec(), e)).collect();
        let mut child = Command::new(&self.adb).args(["-s", &serial, "exec-out", HASH]).stdout(std::process::Stdio::piped()).kill_on_drop(true)
            .spawn().map_err(|_| "Could not run adb".to_string())?;
        let mut out = BufReader::new(child.stdout.take().ok_or("Could not run adb")?);
        let mut good = Vec::new();
        let mut line = Vec::new();
        loop {
            line.clear();
            let read = tokio::time::timeout(Duration::from_secs(900), out.read_until(b'\n', &mut line)).await;
            if read.map_err(|_| "The phone stopped answering".to_string())?.map_err(|_| "Lost the phone".to_string())? == 0 { break; }
            let Some((hash, path)) = hash_line(&line) else { continue };
            // Names that do not match exactly (odd characters) stay unverified, so they cannot be deleted.
            let Some(e) = left.remove(path.strip_prefix(b"./").unwrap_or(path)) else { continue };
            let dest = dir.join(&e.rel);
            let same = up_to_date(&dest, &e) && {
                let pc = tokio::task::spawn_blocking(move || sha256(&dest)).await.ok().flatten();
                pc.is_some_and(|pc| pc.as_bytes() == hash)
            };
            self.update(|s| { s.files_done += 1; s.bytes_done += e.size; });
            if same { good.push(e); }
        }
        if !self.adb(&["-s", &serial, "get-state"]).await.is_ok_and(|o| o.stdout.starts_with(b"device")) { return Err(UNPLUGGED.into()); }
        let bad = total - good.len() as u64;
        self.update(|s| s.errors = bad);
        self.edit_history(|runs| if let Some(r) = runs.first_mut() { (r.verified, r.unverified) = (Some(good.len() as u64), bad); });
        let message = if bad == 0 { format!("All {total} files are on the PC, checked by content") }
            else { format!("{} files verified, {bad} are new, changed or could not be checked. Back up again to copy them", good.len()) };
        let message = if partial { format!("{message}. Some folders on the phone could not be read") } else { message };
        *self.pick.lock().unwrap() = Some(Pick { kind: "delete", serial, files: good, selected: BTreeSet::new() });
        Ok(message)
    }

    /// Lists the files that are on the PC but not on the phone.
    pub fn restore_list(self: &Arc<Self>) -> Result<(), String> {
        self.spawn("restore_list", "scanning", |me| async move {
            let (dir, serial) = me.open_folder().await?;
            let (phone, partial) = me.scan(&serial).await?;
            if partial { return Err("Some folders on the phone could not be read. Unlock it and try again.".into()); }
            let have: HashSet<PathBuf> = phone.into_iter().map(|e| e.rel).collect();
            let mut files = Vec::new();
            pc_files(&dir, Path::new(""), &mut files).map_err(|_| "Could not read the backup folder".to_string())?;
            files.retain(|e| !have.contains(&e.rel) && !e.rel.to_string_lossy().contains(" (deleted from phone "));
            let message = format!("{} files are on the PC but not on the phone", files.len());
            *me.pick.lock().unwrap() = Some(Pick { kind: "restore", serial, files, selected: BTreeSet::new() });
            Ok(message)
        })
    }

    /// The folders and files directly inside `folder` (empty for the top).
    pub fn browse(&self, folder: &str) -> Vec<Row> {
        let pick = self.pick.lock().unwrap();
        let Some(p) = pick.as_ref() else { return Vec::new() };
        let mut rows: BTreeMap<(bool, String), Row> = BTreeMap::new();
        for i in p.under(folder) {
            let Some(rest) = p.files[i].rel.to_str().and_then(|r| r.get(folder.len()..)) else { continue };
            let (name, dir) = match rest.split_once('/') { Some((n, _)) => (n, true), None => (rest, false) };
            let path = format!("{folder}{name}{}", if dir { "/" } else { "" });
            let row = rows.entry((!dir, name.to_string())).or_insert(Row { name: name.into(), path, dir, files: 0, bytes: 0, picked: 0 });
            row.files += 1;
            row.bytes += p.files[i].size;
            row.picked += p.selected.contains(&i) as u64;
        }
        rows.into_values().collect()
    }

    /// Ticks everything at `path`, or unticks it if all of it was ticked.
    pub fn toggle(&self, path: &str) {
        *self.pending.lock().unwrap() = None; // an approval is only for the ticks it was asked about
        if let Some(p) = self.pick.lock().unwrap().as_mut() {
            let under = p.under(path);
            if under.iter().all(|i| p.selected.contains(i)) { for i in under { p.selected.remove(&i); } } else { p.selected.extend(under); }
        }
    }

    fn selected(&self, kind: &str) -> Result<(String, Vec<Entry>), String> {
        if self.status.lock().unwrap().running() { return Err("Something is already running".into()); }
        let pick = self.pick.lock().unwrap();
        let p = pick.as_ref().filter(|p| p.kind == kind).ok_or("Make the list first")?;
        if p.selected.is_empty() { return Err("Nothing is ticked".into()); }
        Ok((p.serial.clone(), p.selected.iter().map(|i| p.files[*i].clone()).collect()))
    }

    /// Asks for a fingerprint on the phone. Nothing is deleted until the phone returns the code.
    pub async fn request_delete(&self) -> Result<(), String> {
        let (serial, files) = self.selected("delete")?;
        let mut bytes = [0u8; 16];
        getrandom::fill(&mut bytes).map_err(|e| e.to_string())?;
        let (code, count, size, token) = (hex::encode(bytes), files.len().to_string(), files.iter().map(|e| e.size).sum::<u64>().to_string(), self.token()?);
        *self.pending.lock().unwrap() = Some(Pending { code: code.clone(), serial: serial.clone(), files, at: Instant::now() });
        let asked = self.adb(&["-s", &serial, "shell", "am", "start", "--activity-clear-top", "-n", ACTIVITY, "--es", "token", &token,
            "--es", "code", &code, "--es", "count", &count, "--es", "bytes", &size]).await;
        let shown = asked.is_ok_and(|o| {
            let text = String::from_utf8_lossy(&[o.stdout, o.stderr].concat()).into_owned();
            o.status.success() && !text.contains("Error") && !text.contains("Exception")
        });
        if !shown {
            *self.pending.lock().unwrap() = None;
            return Err("Could not ask on the phone. Unlock it and try again.".into());
        }
        self.update(|s| s.message = "Confirm with your fingerprint on the phone".into());
        Ok(())
    }

    /// The phone approved: delete exactly what was ticked when the code was made.
    pub fn approve(self: &Arc<Self>, code: &str) -> Result<(), String> {
        let pending = {
            let mut p = self.pending.lock().unwrap();
            if !p.as_ref().is_some_and(|p| p.code == code && p.at.elapsed() < APPROVAL) { return Err("This approval has expired. Press Delete again.".into()); }
            p.take().ok_or("Press Delete again")?
        };
        self.spawn("delete", "scanning", |me| async move { me.run_delete(pending).await })
    }

    async fn run_delete(&self, p: Pending) -> Result<String, String> {
        let (dir, serial) = self.open_folder().await?;
        if serial != p.serial { return Err("A different phone is connected".into()); }
        // Only what is still exactly as it was verified, on both sides.
        let now: HashMap<PathBuf, Entry> = self.scan(&serial).await?.0.into_iter().map(|e| (e.rel.clone(), e)).collect();
        let asked = p.files.len();
        let files: Vec<Entry> = p.files.into_iter().filter(|e| now.get(&e.rel) == Some(e) && up_to_date(&dir.join(&e.rel), e)).collect();
        // Remember them before deleting, so a later backup never overwrites what becomes the only copy.
        let mut log = std::fs::OpenOptions::new().append(true).create(true).open(dir.join(DELETED)).map_err(|_| "Cannot write in the backup folder".to_string())?;
        for e in &files { log.write_all(&[b"\0", e.rel.as_os_str().as_bytes(), b"\0"].concat()).map_err(|_| "Cannot write in the backup folder".to_string())?; }
        log.sync_all().map_err(|_| "Cannot write in the backup folder".to_string())?;
        self.working("deleting", files.len() as u64, files.iter().map(|e| e.size).sum());
        for chunk in files.chunks(50) {
            // Compare the contents again right before deleting: size and time alone can miss an edit.
            let sure = self.still_identical(&serial, &dir, chunk).await?;
            if !sure.is_empty() {
                let names: Vec<String> = sure.iter().map(|r| quote(&remote(r))).collect();
                let script = format!("rm -f -- {}", names.join(" "));
                let args = ["-s", &serial, "shell", &script].map(OsStr::new);
                if !self.run_adb(&args, Duration::from_secs(120)).await?.status.success() { return Err("The phone refused to delete some files".into()); }
                // Counted per batch, so a stopped delete still shows what is gone.
                self.edit_history(|runs| if let Some(r) = runs.first_mut() { r.deleted += sure.len() as u64; });
            }
            self.update(|s| { s.files_done += chunk.len() as u64; s.bytes_done += chunk.iter().map(|e| e.size).sum::<u64>(); });
        }
        let left: HashSet<PathBuf> = self.scan(&serial).await?.0.into_iter().map(|e| e.rel).collect();
        let gone = files.iter().filter(|e| !left.contains(&e.rel)).count();
        let mut message = format!("{gone} files deleted from the phone");
        if gone < asked { message += &format!(", {} kept because they changed or could not be deleted", asked - gone); }
        Ok(message)
    }

    /// The files of `chunk` whose phone and PC contents are the same right now.
    async fn still_identical(&self, serial: &str, dir: &Path, chunk: &[Entry]) -> Result<Vec<String>, String> {
        let names: Vec<&str> = chunk.iter().filter_map(|e| e.rel.to_str()).collect();
        let script = format!("cd /storage/emulated/0 && sha256sum -- {} 2>/dev/null", names.iter().map(|r| quote(&format!("./{r}"))).collect::<Vec<_>>().join(" "));
        let limit = Duration::from_secs(120 + chunk.iter().map(|e| e.size).sum::<u64>() / 10_000_000);
        let out = self.run_adb(&["-s", serial, "shell", &script].map(OsStr::new), limit).await?;
        let phone: HashMap<&[u8], &[u8]> = out.stdout.split(|b| *b == b'\n').filter_map(hash_line).map(|(h, p)| (p, h)).collect();
        let mut same = Vec::new();
        for name in names {
            let Some(&hash) = phone.get(format!("./{name}").as_bytes()) else { continue };
            let file = dir.join(name);
            if tokio::task::spawn_blocking(move || sha256(&file)).await.ok().flatten().is_some_and(|pc| pc.as_bytes() == hash) { same.push(name.to_string()); }
        }
        Ok(same)
    }

    /// Puts the ticked files back on the phone. An existing phone file is never overwritten.
    pub fn restore(self: &Arc<Self>) -> Result<(), String> {
        let (wanted, files) = self.selected("restore")?;
        self.spawn("restore", "scanning", |me| async move {
            let (dir, serial) = me.open_folder().await?;
            if serial != wanted { return Err("A different phone is connected".into()); }
            let need: u64 = files.iter().map(|e| e.size).sum();
            let df = me.adb(&["-s", &serial, "shell", "df -k /storage/emulated/0"]).await?;
            let free = String::from_utf8_lossy(&df.stdout).lines().nth(1).and_then(|l| l.split_whitespace().nth(3)?.parse::<u64>().ok()).ok_or("Could not check the phone's free space")?;
            if need / 1024 >= free { return Err("Not enough free space on the phone".into()); }
            me.working("restoring", files.len() as u64, need);
            for e in &files {
                if !me.push(&serial, &dir, e).await {
                    if !me.adb(&["-s", &serial, "get-state"]).await.is_ok_and(|o| o.stdout.starts_with(b"device")) { return Err(UNPLUGGED.into()); }
                    me.update(|s| s.errors += 1);
                }
                me.update(|s| { s.files_done += 1; s.bytes_done += e.size; });
            }
            let _ = me.adb(&["-s", &serial, "shell", &format!("rm -f -- {}", quote(RESTORE_PART))]).await;
            let s = me.status.lock().unwrap().clone();
            let mut message = format!("{} files copied to the phone", s.files_done - s.errors);
            if s.errors > 0 { message += &format!(", {} failed", s.errors); }
            Ok(message)
        })
    }

    /// Copies under a temporary name and renames only a complete file, so a cut cable cannot leave half a file.
    async fn push(&self, serial: &str, dir: &Path, e: &Entry) -> bool {
        let Some(rel) = e.rel.to_str() else { return false };
        let local = dir.join(&e.rel);
        let args = [OsStr::new("-s"), OsStr::new(serial), OsStr::new("push"), local.as_os_str(), OsStr::new(RESTORE_PART)];
        if !self.run_adb(&args, Duration::from_secs(60 + e.size / 1_000_000)).await.is_ok_and(|o| o.status.success()) { return false; }
        let dest = remote(rel);
        let folder = &dest[..dest.rfind('/').unwrap_or(0)];
        let (tmp, to, folder) = (quote(RESTORE_PART), quote(&dest), quote(folder));
        let script = format!("[ \"$(stat -c %s {tmp})\" = {} ] && mkdir -p {folder} && [ ! -e {to} ] && mv -n {tmp} {to}", e.size);
        self.adb(&["-s", serial, "shell", &script]).await.is_ok_and(|o| o.status.success())
    }
}

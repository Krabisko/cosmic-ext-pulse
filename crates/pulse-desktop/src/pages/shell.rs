//! The Terminal and Files tabs of a machine: an interactive SSH shell and an SFTP browser, using the user's own SSH keys.
use crate::app::{App, Message};
use crate::pages::machine::DetailMsg;
use crate::ui::GAP;
use cosmic::app::Task;
use cosmic::iced::{Alignment, Length};
use cosmic::prelude::*;
use cosmic::widget;
use pulse_core::db::Db;
use pulse_core::ssh::session::{Entry, Sftp, UserSession};
use pulse_ui::term_buffer::TermBuffer;
use pulse_ui::terminal::TerminalView;
use pulse_ui::tonal::Tonal;
use pulse_ui::widgets::{self, Tone, pill};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::{UnboundedSender, unbounded_channel};

#[derive(Debug)]
pub enum TermCmd { Input(Vec<u8>), Resize(u32, u32), Close }

#[derive(Clone, Debug)]
pub enum TermEvent { Ready(UnboundedSender<TermCmdBox>), Out(Vec<u8>), Ended(String) }

/// `TermCmd` made cloneable for messages (the sender is shared, commands are not).
#[derive(Debug)]
pub struct TermCmdBox(pub TermCmd);

#[derive(Clone, Debug)]
pub enum ShellMsg {
    OpenTerm,
    Term(TermEvent),
    Input(Vec<u8>),
    Scroll(i32),
    Resize(usize, usize),
    Paste,
    Pasted(Option<String>),
    CloseTerm,
    FilesConnect,
    FilesConnected(Result<Files, String>),
    Cd(String),
    Up,
    Listed(String, Result<Vec<Entry>, String>),
    Download(String),
    UploadPath(String),
    Upload,
    LocalDir(String),
    NewFolder(String),
    MakeFolder,
    Remove(String),
    ConfirmRemove(bool),
    DeleteDirs(Vec<String>),
    AllowDelete(bool),
    Done(Result<String, String>),
}

#[derive(Clone)]
pub struct Files {
    /// Held only to keep the SSH connection alive for as long as the file browser is open.
    #[allow(dead_code)]
    pub session: Arc<UserSession>, pub sftp: Arc<Sftp>, pub home: String }

impl std::fmt::Debug for Files { fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { write!(f, "Files({})", self.home) } }

pub struct ShellState {
    /// The machine this terminal and file browser belong to.
    pub owner: i64,
    pub buffer: TermBuffer,
    pub tx: Option<UnboundedSender<TermCmdBox>>,
    pub status: String,
    pub open: bool,
    pub files: Option<Files>,
    pub path: String,
    pub entries: Vec<Entry>,
    pub upload_path: String,
    pub local_dir: String,
    pub folder_name: String,
    pub pending_remove: Option<String>,
    /// Folders on this machine where delete is switched on (saved in the `ui.delete_dirs.<id>` setting). Empty by default.
    pub delete_dirs: Vec<String>,
    pub note: Option<String>,
}

impl ShellState {
    /// Makes this state belong to machine `id`. Another machine's shell is closed and its files forgotten; returns whether that happened.
    pub fn switch_to(&mut self, id: i64) -> bool {
        if self.owner == id { return false; }
        if let Some(tx) = self.tx.take() { let _ = tx.send(TermCmdBox(TermCmd::Close)); }
        *self = ShellState::default();
        self.owner = id;
        true
    }
}

impl Default for ShellState {
    fn default() -> Self {
        let home = std::env::var("HOME").unwrap_or_default();
        ShellState { owner: 0, buffer: TermBuffer::new(100, 28), tx: None, status: String::new(), open: false, files: None, path: String::new(), entries: vec![], upload_path: String::new(), local_dir: format!("{home}/Downloads"), folder_name: String::new(), pending_remove: None, delete_dirs: vec![], note: None }
    }
}

fn data_db() -> Option<Arc<Db>> {
    let base = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".local/share")))?;
    Db::open(&base.join("homelab-pulse-desktop").join("pulse.db")).ok().map(Arc::new)
}

/// Delete buttons show only inside folders the user switched delete on for. `..` and the root never qualify.
pub fn delete_allowed(allowed: &[String], path: &str) -> bool {
    if path.split('/').any(|c| c == "..") { return false; }
    let p = path.trim_end_matches('/');
    allowed.iter().map(|a| a.trim_end_matches('/')).filter(|a| !a.is_empty()).any(|a| p == a || p.starts_with(&format!("{a}/")))
}

fn join(dir: &str, name: &str) -> String { if dir.ends_with('/') { format!("{dir}{name}") } else { format!("{dir}/{name}") } }
fn parent(dir: &str) -> String { match dir.trim_end_matches('/').rsplit_once('/') { Some(("", _)) | None => "/".into(), Some((p, _)) => p.to_string() } }

impl App {
    /// Where to connect: the machine as it is saved, never an edited draft that was not saved.
    fn target(&self) -> Option<(String, u16, String)> {
        let d = self.detail.as_ref()?;
        let m = self.machines.iter().find(|m| m.id == d.id)?;
        if m.term_user.is_empty() { return None; }
        Some((m.host.clone(), m.ssh_port, m.term_user.clone()))
    }

    pub fn update_shell(&mut self, msg: ShellMsg) -> Task<Message> {
        let wrap = |m: ShellMsg| Message::Detail(DetailMsg::Shell(m));
        match msg {
            ShellMsg::OpenTerm => {
                let Some((host, port, user)) = self.target() else { self.shell.note = Some("Set a terminal login on the Edit tab first".into()); return Task::none() };
                let (cols, rows) = (self.shell.buffer.columns() as u32, self.shell.buffer.lines() as u32);
                self.shell.open = true;
                self.shell.status = "Connecting…".into();
                return cosmic::task::stream(cosmic::iced::stream::channel(64, async move |mut out: cosmic::iced::futures::channel::mpsc::Sender<Message>| {
                    use cosmic::iced::futures::SinkExt;
                    let Some(db) = data_db() else { let _ = out.send(wrap(ShellMsg::Term(TermEvent::Ended("Could not open the Pulse database".into())))).await; return };
                    let session = match UserSession::connect(db, &host, port, &user, Duration::from_secs(10)).await {
                        Ok(s) => s,
                        Err(e) => { let _ = out.send(wrap(ShellMsg::Term(TermEvent::Ended(e.to_string())))).await; return }
                    };
                    let mut sh = match session.open_shell(cols, rows).await {
                        Ok(s) => s,
                        Err(e) => { let _ = out.send(wrap(ShellMsg::Term(TermEvent::Ended(e.to_string())))).await; return }
                    };
                    let (tx, mut rx) = unbounded_channel::<TermCmdBox>();
                    let _ = out.send(wrap(ShellMsg::Term(TermEvent::Ready(tx)))).await;
                    loop {
                        tokio::select! {
                            o = sh.read() => match o {
                                Some(b) => { if out.send(wrap(ShellMsg::Term(TermEvent::Out(b)))).await.is_err() { return } }
                                None => { let _ = out.send(wrap(ShellMsg::Term(TermEvent::Ended("The shell ended".into())))).await; return }
                            },
                            c = rx.recv() => match c.map(|b| b.0) {
                                Some(TermCmd::Input(b)) => { let _ = sh.write(&b).await; }
                                Some(TermCmd::Resize(c, r)) => { let _ = sh.resize(c, r).await; }
                                Some(TermCmd::Close) | None => return,
                            },
                        }
                    }
                }));
            }
            ShellMsg::Term(TermEvent::Ready(tx)) => { self.shell.tx = Some(tx); self.shell.status = "Connected".into(); }
            ShellMsg::Term(TermEvent::Out(b)) => self.shell.buffer.feed(&b),
            ShellMsg::Term(TermEvent::Ended(why)) => { self.shell.tx = None; self.shell.open = false; self.shell.status = why; }
            ShellMsg::Input(b) => if let Some(tx) = &self.shell.tx { let _ = tx.send(TermCmdBox(TermCmd::Input(b))); },
            ShellMsg::Scroll(n) => self.shell.buffer.scroll(n),
            ShellMsg::Resize(c, r) => {
                self.shell.buffer.resize(c, r);
                if let Some(tx) = &self.shell.tx { let _ = tx.send(TermCmdBox(TermCmd::Resize(c as u32, r as u32))); }
            }
            ShellMsg::Paste => return cosmic::iced::clipboard::read().map(move |t| cosmic::Action::App(wrap(ShellMsg::Pasted(t)))),
            ShellMsg::Pasted(t) => if let (Some(t), Some(tx)) = (t, &self.shell.tx) { let _ = tx.send(TermCmdBox(TermCmd::Input(t.replace("\r\n", "\n").replace('\n', "\r").into_bytes()))); },
            ShellMsg::CloseTerm => { if let Some(tx) = self.shell.tx.take() { let _ = tx.send(TermCmdBox(TermCmd::Close)); } self.shell.open = false; self.shell.status = "Closed".into(); self.shell.buffer = TermBuffer::new(100, 28); }
            ShellMsg::FilesConnect => {
                let Some((host, port, user)) = self.target() else { self.shell.note = Some("Set a terminal login on the Edit tab first".into()); return Task::none() };
                self.shell.note = Some("Connecting…".into());
                return cosmic::task::future(async move {
                    let r = async {
                        let db = data_db().ok_or("Could not open the Pulse database")?;
                        let session = Arc::new(UserSession::connect(db, &host, port, &user, Duration::from_secs(10)).await.map_err(|e| e.to_string())?);
                        let sftp = Arc::new(session.sftp().await.map_err(|e| e.to_string())?);
                        let home = sftp.realpath(".").await.map_err(|e| e.to_string())?;
                        Ok::<Files, String>(Files { session, sftp, home })
                    }.await;
                    wrap(ShellMsg::FilesConnected(r))
                });
            }
            ShellMsg::FilesConnected(Ok(f)) => {
                self.shell.note = None;
                let home = f.home.clone();
                self.shell.files = Some(f);
                let id = self.shell.owner;
                let load = match self.client.clone() {
                    Some(c) => cosmic::task::future(async move { wrap(ShellMsg::DeleteDirs(c.setting(&format!("ui.delete_dirs.{id}")).await.ok().and_then(|j| serde_json::from_str(&j).ok()).unwrap_or_default())) }),
                    None => Task::none(),
                };
                return Task::batch([load, self.update_shell(ShellMsg::Cd(home))]);
            }
            ShellMsg::FilesConnected(Err(e)) => self.shell.note = Some(e),
            ShellMsg::Cd(p) => {
                let Some(f) = self.shell.files.clone() else { return Task::none() };
                return cosmic::task::future(async move { wrap(ShellMsg::Listed(p.clone(), f.sftp.list(&p).await.map_err(|e| e.to_string()))) });
            }
            ShellMsg::Up => { let p = parent(&self.shell.path); return self.update_shell(ShellMsg::Cd(p)); }
            ShellMsg::Listed(p, Ok(e)) => { self.shell.path = p; self.shell.entries = e; self.shell.note = None; }
            ShellMsg::Listed(_, Err(e)) => self.shell.note = Some(e),
            ShellMsg::Download(name) => {
                let Some(f) = self.shell.files.clone() else { return Task::none() };
                let remote = join(&self.shell.path, &name);
                let local = PathBuf::from(&self.shell.local_dir).join(&name);
                self.shell.note = Some(format!("Downloading {name}…"));
                return cosmic::task::future(async move { wrap(ShellMsg::Done(f.sftp.download(&remote, &local, |_, _| {}).await.map(|_| format!("Saved {}", local.display())).map_err(|e| e.to_string()))) });
            }
            ShellMsg::UploadPath(p) => self.shell.upload_path = p,
            ShellMsg::LocalDir(p) => self.shell.local_dir = p,
            ShellMsg::Upload => {
                let Some(f) = self.shell.files.clone() else { return Task::none() };
                let local = PathBuf::from(self.shell.upload_path.trim());
                let Some(name) = local.file_name().map(|n| n.to_string_lossy().to_string()) else { self.shell.note = Some("Type the path of the file to upload".into()); return Task::none() };
                let remote = join(&self.shell.path, &name);
                let dir = self.shell.path.clone();
                self.shell.note = Some(format!("Uploading {name}…"));
                return cosmic::task::future(async move {
                    let r = f.sftp.upload(&local, &remote, |_, _| {}).await.map(|_| format!("Uploaded {name}")).map_err(|e| e.to_string());
                    let _ = dir;
                    wrap(ShellMsg::Done(r))
                });
            }
            ShellMsg::NewFolder(n) => self.shell.folder_name = n,
            ShellMsg::MakeFolder => {
                let Some(f) = self.shell.files.clone() else { return Task::none() };
                let name = self.shell.folder_name.trim().to_string();
                if name.is_empty() || name.contains('/') { self.shell.note = Some("Type a folder name without slashes".into()); return Task::none(); }
                let path = join(&self.shell.path, &name);
                self.shell.folder_name.clear();
                return cosmic::task::future(async move { wrap(ShellMsg::Done(f.sftp.mkdir(&path).await.map(|_| format!("Created {name}")).map_err(|e| e.to_string()))) });
            }
            ShellMsg::DeleteDirs(d) => self.shell.delete_dirs = d,
            ShellMsg::AllowDelete(on) => {
                let path = self.shell.path.trim_end_matches('/').to_string();
                if path.is_empty() { self.shell.note = Some("Delete cannot be switched on for the root folder".into()); return Task::none(); }
                self.shell.delete_dirs.retain(|d| d.trim_end_matches('/') != path);
                if on { self.shell.delete_dirs.push(path); }
                self.shell.pending_remove = None;
                let (id, json) = (self.shell.owner, serde_json::to_string(&self.shell.delete_dirs).unwrap_or_default());
                return match self.client.clone() { Some(c) => cosmic::task::future(async move { let _ = c.set_setting(&format!("ui.delete_dirs.{id}"), &json).await; wrap(ShellMsg::Done(Ok(if on { "Delete is on in this folder".into() } else { "Delete is off".into() }))) }), None => Task::none() };
            }
            ShellMsg::Remove(name) => { if delete_allowed(&self.shell.delete_dirs, &self.shell.path) { self.shell.pending_remove = Some(name) } else { self.shell.note = Some("Delete is off in this folder".into()) } }
            ShellMsg::ConfirmRemove(false) => self.shell.pending_remove = None,
            ShellMsg::ConfirmRemove(true) => {
                let Some(name) = self.shell.pending_remove.take() else { return Task::none() };
                if !delete_allowed(&self.shell.delete_dirs, &self.shell.path) { return Task::none(); }
                let Some(f) = self.shell.files.clone() else { return Task::none() };
                let is_dir = self.shell.entries.iter().find(|e| e.name == name).is_some_and(|e| e.is_dir);
                let path = join(&self.shell.path, &name);
                return cosmic::task::future(async move {
                    let r = if is_dir { f.sftp.remove_dir(&path).await } else { f.sftp.remove_file(&path).await };
                    wrap(ShellMsg::Done(r.map(|_| format!("Removed {name}")).map_err(|e| format!("Could not remove {name}: {e} (folders must be empty)"))))
                });
            }
            ShellMsg::Done(r) => {
                self.shell.note = Some(match r { Ok(s) | Err(s) => s });
                let p = self.shell.path.clone();
                return self.update_shell(ShellMsg::Cd(p));
            }
        }
        Task::none()
    }
}

fn human(n: u64) -> String {
    if n >= 1 << 30 { format!("{:.1} GB", n as f64 / (1u64 << 30) as f64) } else if n >= 1 << 20 { format!("{:.1} MB", n as f64 / (1u64 << 20) as f64) } else if n >= 1 << 10 { format!("{:.0} kB", n as f64 / 1024.0) } else { format!("{n} B") }
}

pub fn terminal_tab(app: &App) -> Element<'_, Message> {
    let tn = Tonal::from_theme(&cosmic::theme::active());
    let s = &app.shell;
    let w = |m: ShellMsg| Message::Detail(DetailMsg::Shell(m));
    let mut col = widget::Column::new().spacing(GAP);
    let mut bar = widget::Row::new().spacing(8).align_y(Alignment::Center);
    if s.open { bar = bar.push(widget::button::destructive("Close").on_press(w(ShellMsg::CloseTerm))); } else { bar = bar.push(widget::button::suggested("Open terminal").on_press(w(ShellMsg::OpenTerm))); }
    bar = bar.push(widget::text::caption(s.status.clone()));
    if let Some(n) = &s.note { bar = bar.push(pill(n.clone(), Tone::Accent)); }
    col = col.push(bar);
    if s.open || !s.status.is_empty() {
        let view = TerminalView { buffer: &s.buffer, tonal: tn, on_input: Box::new(move |b| w(ShellMsg::Input(b))), on_scroll: Box::new(move |n| w(ShellMsg::Scroll(n))), on_paste: w(ShellMsg::Paste), on_resize: Box::new(move |c, r| w(ShellMsg::Resize(c, r))), focused: s.tx.is_some() };
        col = col.push(widgets::card(cosmic::iced::widget::canvas(view).width(Length::Fill).height(Length::Fixed(520.0)), tn.radius.m).padding(8).width(Length::Fill));
        col = col.push(widget::text::caption("Ctrl+Shift+V pastes. The wheel scrolls back. Selecting and copying text is not available yet."));
    } else {
        col = col.push(widget::text::body("Opens a shell with your own SSH keys (ssh-agent or ~/.ssh), not the Pulse keys. Set the terminal login on the Edit tab."));
    }
    col.into()
}

pub fn files_tab(app: &App) -> Element<'_, Message> {
    let tn = Tonal::from_theme(&cosmic::theme::active());
    let s = &app.shell;
    let w = |m: ShellMsg| Message::Detail(DetailMsg::Shell(m));
    let mut col = widget::Column::new().spacing(GAP);
    if s.files.is_none() {
        col = col.push(widget::button::suggested("Connect").on_press(w(ShellMsg::FilesConnect)));
        if let Some(n) = &s.note { col = col.push(pill(n.clone(), Tone::Accent)); }
        return col.push(widget::text::body("Browse files over SFTP with your own SSH keys. Set the terminal login on the Edit tab.")).into();
    }
    col = col.push(widget::Row::new().spacing(8).align_y(Alignment::Center)
        .push(widget::button::standard("Up").on_press(w(ShellMsg::Up)))
        .push(widget::text::heading(s.path.clone()).width(Length::Fill))
        .push(widget::button::standard("Refresh").on_press(w(ShellMsg::Cd(s.path.clone())))));
    if let Some(n) = &s.note { col = col.push(pill(n.clone(), Tone::Accent)); }
    if let Some(n) = &s.pending_remove {
        let is_dir = s.entries.iter().find(|e| &e.name == n).is_some_and(|e| e.is_dir);
        col = col.push(widgets::card(widget::Row::new().spacing(8).align_y(Alignment::Center)
            .push(widget::text::body(format!("Delete {}{} from {}? This cannot be undone.", n, if is_dir { " (an empty folder)" } else { "" }, s.path)).width(Length::Fill))
            .push(widget::button::standard("Cancel").on_press(w(ShellMsg::ConfirmRemove(false))))
            .push(widget::button::destructive("Delete").on_press(w(ShellMsg::ConfirmRemove(true)))), tn.radius.l).padding(14).width(Length::Fill));
    }
    let can_delete = delete_allowed(&s.delete_dirs, &s.path);
    col = col.push(widget::settings::item("Allow delete in this folder (off by default)", widget::toggler(can_delete).on_toggle(move |b| w(ShellMsg::AllowDelete(b)))));
    let mut list = widget::Column::new().spacing(4);
    for e in &s.entries {
        let name = e.name.clone();
        let mut r = widget::Row::new().spacing(8).align_y(Alignment::Center)
            .push(widget::icon::from_name(if e.is_dir { "folder-symbolic" } else { "text-x-generic-symbolic" }).size(16))
            .push({
                let el: Element<'_, Message> = if e.is_dir { widget::button::link(e.name.clone()).on_press(w(ShellMsg::Cd(join(&s.path, &e.name)))).into() } else { widget::text::body(e.name.clone()).into() };
                el
            })
            .push(widget::Space::new().width(Length::Fill));
        if !e.is_dir { r = r.push(widget::text::caption(human(e.size))).push(widget::button::standard("Download").on_press(w(ShellMsg::Download(name.clone())))); }
        if can_delete { r = r.push(widget::button::destructive("Delete").on_press(w(ShellMsg::Remove(name)))); }
        list = list.push(r);
    }
    col = col.push(widgets::card(widget::scrollable(list).height(Length::Fixed(360.0)), tn.radius.l).padding(14).width(Length::Fill));
    col = col.push(widget::Row::new().spacing(8).align_y(Alignment::Center)
        .push(widget::text_input("New folder name", s.folder_name.clone()).on_input(move |v| w(ShellMsg::NewFolder(v))).width(Length::Fill))
        .push(widget::button::standard("Create folder").on_press(w(ShellMsg::MakeFolder))));
    col = col.push(widget::Row::new().spacing(8).align_y(Alignment::Center)
        .push(widget::text_input("Local file to upload (full path)", s.upload_path.clone()).on_input(move |v| w(ShellMsg::UploadPath(v))).width(Length::Fill))
        .push(widget::button::standard("Upload here").on_press(w(ShellMsg::Upload))));
    col = col.push(widget::text_input("Downloads go to this folder", s.local_dir.clone()).on_input(move |v| w(ShellMsg::LocalDir(v))));
    col.into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn switching_machines_closes_the_old_shell_and_clears_its_screen_and_files() {
        let mut s = ShellState::default();
        s.switch_to(1);
        let (tx, mut rx) = unbounded_channel::<TermCmdBox>();
        s.tx = Some(tx);
        s.open = true;
        s.buffer.feed(b"secret from machine one");
        s.path = "/home/one".into();
        assert!(!s.switch_to(1), "same machine keeps its session");
        assert!(s.open && s.tx.is_some());
        assert!(s.switch_to(2));
        assert!(matches!(rx.try_recv().map(|b| b.0), Ok(TermCmd::Close)), "the old shell was told to close");
        assert!(!s.open && s.tx.is_none() && s.path.is_empty());
        assert_eq!(s.buffer.line_text(0), "");
        assert_eq!(s.owner, 2);
    }

    #[test]
    fn delete_is_off_unless_the_folder_or_a_parent_is_allowed() {
        let none: Vec<String> = vec![];
        assert!(!delete_allowed(&none, "/home/u/tmp"));
        let a = vec!["/home/u/tmp".to_string()];
        assert!(delete_allowed(&a, "/home/u/tmp"));
        assert!(delete_allowed(&a, "/home/u/tmp/sub/deeper"));
        assert!(delete_allowed(&a, "/home/u/tmp/"));
        assert!(!delete_allowed(&a, "/home/u/tmp2"), "a sibling with the same prefix is not inside");
        assert!(!delete_allowed(&a, "/home/u"));
        assert!(!delete_allowed(&a, "/home/u/tmp/../secret"), "no walking out with ..");
        assert!(!delete_allowed(&["/".to_string()], "/etc"), "the root is never a delete folder");
        assert!(!delete_allowed(&["".to_string()], "/etc"));
    }

    #[test]
    fn paths_join_and_go_up() {
        assert_eq!(join("/a", "b"), "/a/b");
        assert_eq!(join("/", "b"), "/b");
        assert_eq!(parent("/a/b"), "/a");
        assert_eq!(parent("/a"), "/");
        assert_eq!(parent("/"), "/");
    }
}

//! Phone backup: choose the folder, run and watch a backup, verify it, delete from the phone or restore. The daemon does the work.
use crate::app::{App, Message};
use crate::ui::{GAP, PAD};
use cosmic::app::Task;
use cosmic::iced::{Alignment, Length};
use cosmic::prelude::*;
use cosmic::widget;
use pulse_core::client::Client;
use pulse_core::phone_backup::{Row, Run, Status};
use std::sync::Arc;
use std::time::Instant;

#[derive(Clone, Debug)]
pub enum PhoneMsg { Poll, Got(Box<Status>, String, Vec<Row>, Vec<Run>), Choose, Chosen(Option<String>), Start, Stop, Open, Verify, RestoreList, Into(String), Toggle(String), Delete, Restore, More }

#[derive(Default)]
pub struct Phone {
    pub status: Status,
    pub dir: String,
    /// The folder of the chooser being shown; empty is the top.
    folder: String,
    rows: Vec<Row>,
    history: Vec<Run>,
    /// Extra pages of rows asked for with "Show more".
    more: usize,
    /// Recent (time, bytes done) polls for the speed.
    samples: Vec<(Instant, u64)>,
}

impl Phone {
    fn speed(&self) -> u64 {
        match (self.samples.first(), self.samples.last()) {
            (Some(a), Some(b)) if b.0 > a.0 => (b.1.saturating_sub(a.1) as f64 / (b.0 - a.0).as_secs_f64()) as u64,
            _ => 0,
        }
    }
}

fn size(bytes: u64) -> String {
    if bytes >= 1_000_000_000 { format!("{:.1} GB", bytes as f64 / 1e9) } else { format!("{:.1} MB", bytes as f64 / 1e6) }
}

fn left(secs: u64) -> String {
    if secs >= 60 { format!("about {} min left", secs.div_ceil(60)) } else { format!("about {secs} s left") }
}

impl App {
    pub fn update_phone(&mut self, m: PhoneMsg) -> Task<Message> {
        match m {
            PhoneMsg::Poll => return self.poll_phone(),
            PhoneMsg::Got(status, dir, rows, history) => {
                self.phone.history = history;
                let p = &mut self.phone;
                if status.state != p.status.state || status.bytes_done < p.status.bytes_done { p.samples.clear(); }
                if status.running() { p.samples.push((Instant::now(), status.bytes_done)); }
                if p.samples.len() > 5 { p.samples.remove(0); }
                if status.listing.is_empty() { p.folder.clear(); }
                (p.status, p.dir, p.rows) = (*status, dir, rows);
            }
            PhoneMsg::Choose => {
                return cosmic::task::future(async {
                    let picked = cosmic::dialog::file_chooser::open::Dialog::new().open_folder().await;
                    let path = picked.ok().and_then(|r| r.url().to_file_path().ok()).and_then(|p| p.into_os_string().into_string().ok());
                    Message::Phone(PhoneMsg::Chosen(path))
                });
            }
            PhoneMsg::Chosen(Some(path)) => return self.command(move |c| async move { c.phone_backup_set_dir(&path).await.map(|_| "Backup folder saved".into()) }),
            PhoneMsg::Chosen(None) => {}
            PhoneMsg::Start => return self.command(|c| async move { c.phone_backup_start().await.map(|_| "Backup started".into()) }),
            PhoneMsg::Stop => return self.command(|c| async move { c.phone_backup_stop().await.map(|_| "Stopping".into()) }),
            PhoneMsg::Open => return self.command(|c| async move { c.phone_backup_open().await.map(|_| "Opened on the phone".into()) }),
            PhoneMsg::Verify => return self.command(|c| async move { c.phone_backup_verify().await.map(|_| "Checking every file".into()) }),
            PhoneMsg::RestoreList => return self.command(|c| async move { c.phone_backup_restore_list().await.map(|_| "Comparing".into()) }),
            PhoneMsg::Delete => return self.command(|c| async move { c.phone_backup_delete().await.map(|_| "Confirm on the phone".into()) }),
            PhoneMsg::Restore => return self.command(|c| async move { c.phone_backup_restore().await.map(|_| "Copying to the phone".into()) }),
            PhoneMsg::Into(folder) => { self.phone.folder = folder; self.phone.more = 0; return self.poll_phone(); }
            PhoneMsg::More => self.phone.more += 1,
            PhoneMsg::Toggle(path) => {
                let Some(c) = self.client.clone() else { return Task::none() };
                return cosmic::task::future(async move {
                    match c.phone_backup_toggle(&path).await { Ok(()) => Message::Phone(PhoneMsg::Poll), Err(e) => Message::CommandDone(Err(e.to_string())) }
                });
            }
        }
        Task::none()
    }

    fn poll_phone(&self) -> Task<Message> {
        let Some(c) = self.client.clone() else { return Task::none() };
        let folder = self.phone.folder.clone();
        async fn get(c: Arc<Client>, folder: String) -> Result<PhoneMsg, pulse_core::client::ClientError> {
            let s = c.phone_backup_status().await?;
            let rows = if s.listing.is_empty() { Vec::new() } else { c.phone_backup_browse(&folder).await? };
            Ok(PhoneMsg::Got(Box::new(s), c.phone_backup_dir().await?, rows, c.phone_backup_history().await?))
        }
        cosmic::task::future(async move {
            match get(c, folder).await { Ok(m) => Message::Phone(m), Err(e) => Message::CommandDone(Err(e.to_string())) }
        })
    }
}

fn button<'a>(label: &'a str, m: Option<PhoneMsg>) -> Element<'a, Message> {
    widget::button::standard(label).on_press_maybe(m.map(Message::Phone)).into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let p = &app.phone;
    let (s, dir) = (&p.status, &p.dir);
    let running = s.running();
    let linked = matches!(s.phone.as_str(), "ready" | "no_link");
    let ready = linked && !running;
    let phone = match s.phone.as_str() { "ready" => "Phone connected", "unauthorized" => "Tap Allow on the phone", "no_link" => "Connected, but the phone cannot reach this PC. Replug the cable to start from the phone.", _ => "No phone connected" };
    let folder = if dir.is_empty() { "No backup folder chosen".to_string() } else { dir.clone() };
    let mut col = widget::Column::new().spacing(GAP).padding(PAD)
        .push(widget::text::title3("Phone backup"))
        .push(widget::text::body(folder))
        .push(button("Choose folder", (!running).then_some(PhoneMsg::Choose)));
    if dir.is_empty() { return col.into(); }
    col = col.push(widget::text::body(phone)).push(widget::Row::new().spacing(GAP)
        .push(if running { Element::from(widget::button::destructive("Stop").on_press(Message::Phone(PhoneMsg::Stop))) }
              else { widget::button::suggested("Back up now").on_press_maybe(ready.then_some(Message::Phone(PhoneMsg::Start))).into() })
        .push(button("Open on phone", linked.then_some(PhoneMsg::Open))));

    if s.state == "scanning" { col = col.push(widget::text::body("Looking through the files…")); }
    if matches!(s.state.as_str(), "copying" | "verifying" | "deleting" | "restoring") {
        let what = match s.state.as_str() { "verifying" => "Checking", "deleting" => "Deleting", "restoring" => "Copying to the phone", _ => "Backing up" };
        let done = if s.bytes_total == 0 { 1.0 } else { s.bytes_done as f32 / s.bytes_total as f32 };
        let mut line = format!("{what}: {} of {} files, {} of {}", s.files_done, s.files_total, size(s.bytes_done), size(s.bytes_total));
        let speed = p.speed();
        if speed > 0 && s.state != "deleting" { line += &format!(", {}/s", size(speed)); }
        if s.eta_secs > 0 { line += &format!(", {}", left(s.eta_secs)); }
        col = col.push(cosmic::iced::widget::progress_bar(0.0..=1.0, done)).push(widget::text::body(line));
    }
    if !running && !s.message.is_empty() { col = col.push(widget::text::body(s.message.clone())); }

    if !running {
        let finished_backup = s.state == "done" && s.task == "backup";
        if finished_backup { col = col.push(widget::text::heading("Backup finished. Check that every file arrived?")); }
        col = col.push(widget::Row::new().spacing(GAP)
            .push(button(if finished_backup { "Verify files" } else { "Verify backup" }, ready.then_some(PhoneMsg::Verify)))
            // Only verified files can be deleted, so this starts with the check.
            .push_maybe((finished_backup && s.listing.is_empty()).then(|| button("Delete backed-up files…", ready.then_some(PhoneMsg::Verify))))
            .push(button("Copy from PC to phone…", ready.then_some(PhoneMsg::RestoreList))));
    }

    if !running && !s.listing.is_empty() {
        let deleting = s.listing == "delete";
        col = col.push(widget::text::heading(if deleting { "Tick what to delete from the phone. The PC copies stay." } else { "Tick what to copy back to the phone." }));
        if !p.folder.is_empty() {
            let up = p.folder.trim_end_matches('/').rfind('/').map_or(String::new(), |i| p.folder[..=i].to_string());
            col = col.push(widget::Row::new().spacing(GAP).align_y(Alignment::Center).push(button("Back", Some(PhoneMsg::Into(up)))).push(widget::text::body(p.folder.clone())));
        }
        let mut list = widget::Column::new().spacing(4);
        // Thousands of rows with buttons make the window stutter.
        let shown = 200 * (p.more + 1);
        for r in p.rows.iter().take(shown) {
            let mark = if r.picked == 0 { "Tick" } else if r.picked == r.files { "✓ Ticked" } else { "– Some" };
            let detail = if r.dir { format!("{}/  ·  {} files, {}", r.name, r.files, size(r.bytes)) } else { format!("{}  ·  {}", r.name, size(r.bytes)) };
            list = list.push(widget::Row::new().spacing(GAP).align_y(Alignment::Center)
                .push(button(mark, Some(PhoneMsg::Toggle(r.path.clone()))))
                .push(widget::text::body(detail).width(Length::Fill))
                .push_maybe(r.dir.then(|| button("Open", Some(PhoneMsg::Into(r.path.clone()))))));
        }
        if p.rows.len() > shown { list = list.push(button("Show more", Some(PhoneMsg::More))); }
        let label = format!("{} {} files, {}", if deleting { "Delete" } else { "Copy" }, s.selected_files, size(s.selected_bytes));
        let act = (s.selected_files > 0 && ready).then_some(Message::Phone(if deleting { PhoneMsg::Delete } else { PhoneMsg::Restore }));
        col = col.push(widget::scrollable(list).height(Length::Fill)).push(
            if deleting { widget::button::destructive(label).on_press_maybe(act) } else { widget::button::suggested(label).on_press_maybe(act) });
    }
    // The chooser needs the room when it is open.
    if s.listing.is_empty() && !p.history.is_empty() {
        let mut list = widget::Column::new().spacing(8).push(widget::text::heading("History"));
        for r in &p.history { list = list.push(widget::text::body(describe(r))); }
        col = col.push(widget::scrollable(list).height(Length::Fill));
    }
    col.into()
}

fn describe(r: &Run) -> String {
    let mut line = format!("{}  ·  {} files, {}", crate::pages::machine::chrono_like(r.at_ms), r.copied, size(r.bytes));
    if r.result != "done" { line += &format!("  ·  {}", r.result); }
    if r.failed > 0 { line += &format!("  ·  {} failed", r.failed); }
    line += &match r.verified {
        None => "  ·  not verified".into(),
        Some(_) if r.unverified == 0 => "  ·  verified".to_string(),
        Some(_) => format!("  ·  {} not verified", r.unverified),
    };
    if r.deleted > 0 { line += &format!("  ·  {} deleted from phone", r.deleted); }
    line
}

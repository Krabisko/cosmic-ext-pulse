//! Phone backup: choose the folder, start and watch a backup. The daemon does the work.
use crate::app::{App, Message};
use crate::ui::{GAP, PAD};
use cosmic::app::Task;
use cosmic::prelude::*;
use cosmic::widget;
use pulse_core::phone_backup::Status;

#[derive(Clone, Debug)]
pub enum PhoneMsg { Poll, Got(Status, String), Choose, Chosen(Option<String>), Start, Stop, Open }

#[derive(Default)]
pub struct Phone { pub status: Status, pub dir: String }

impl App {
    pub fn update_phone(&mut self, m: PhoneMsg) -> Task<Message> {
        match m {
            PhoneMsg::Poll => {
                let Some(c) = self.client.clone() else { return Task::none() };
                return cosmic::task::future(async move {
                    match (c.phone_backup_status().await, c.phone_backup_dir().await) {
                        (Ok(s), Ok(d)) => Message::Phone(PhoneMsg::Got(s, d)),
                        (Err(e), _) | (_, Err(e)) => Message::CommandDone(Err(e.to_string())),
                    }
                });
            }
            PhoneMsg::Got(status, dir) => self.phone = Phone { status, dir },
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
        }
        Task::none()
    }
}

pub fn view(app: &App) -> Element<'_, Message> {
    let (s, dir) = (&app.phone.status, &app.phone.dir);
    let running = s.running();
    let on = |m: PhoneMsg| Message::Phone(m);
    let phone = match s.phone.as_str() { "ready" => "Phone connected", "unauthorized" => "Tap Allow on the phone", _ => "No phone connected" };
    let folder = if dir.is_empty() { "No backup folder chosen".to_string() } else { dir.clone() };
    let mut col = widget::Column::new().spacing(GAP).padding(PAD)
        .push(widget::text::title3("Phone backup"))
        .push(widget::text::body(folder))
        .push(widget::button::standard("Choose folder").on_press_maybe((!running).then(|| on(PhoneMsg::Choose))));
    if !dir.is_empty() {
        col = col.push(widget::text::body(phone)).push(widget::Row::new().spacing(GAP)
            .push(if running { widget::button::destructive("Stop").on_press(on(PhoneMsg::Stop)) }
                  else { widget::button::suggested("Back up now").on_press_maybe((s.phone == "ready").then(|| on(PhoneMsg::Start))) })
            .push(widget::button::standard("Open on phone").on_press_maybe((s.phone == "ready").then(|| on(PhoneMsg::Open)))));
    }
    if s.state == "scanning" { col = col.push(widget::text::body("Looking for new and changed files…")); }
    if s.state == "copying" {
        let done = if s.bytes_total == 0 { 1.0 } else { s.bytes_done as f32 / s.bytes_total as f32 };
        col = col.push(cosmic::iced::widget::progress_bar(0.0..=1.0, done))
            .push(widget::text::body(format!("{} of {} files", s.files_done, s.files_total)));
    }
    if !running && !s.message.is_empty() { col = col.push(widget::text::body(s.message.clone())); }
    col.into()
}

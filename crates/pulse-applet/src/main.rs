//! Pulse panel applet: an aggregate status icon in the COSMIC panel and a popup with every machine, Wake, Suspend and Pi-hole pause.
use cosmic::app::{Core, Task};
use cosmic::iced::core::window;
use cosmic::iced::window::Id;
use cosmic::iced::{Alignment, Length, Rectangle, Subscription};
use cosmic::prelude::*;
use cosmic::surface::action::{app_popup, destroy_popup};
use cosmic::widget;
use pulse_core::client::Client;
use pulse_core::ipc::MachineStatus;
use pulse_core::model::Machine;
use pulse_ui::tonal::Tonal;
use pulse_ui::widgets::{self, Tone, dot};
use std::collections::HashMap;
use std::sync::Arc;

const ID: &str = "com.krabisko.PulseApplet";

type Job = Box<dyn FnOnce(Arc<Client>) -> std::pin::Pin<Box<dyn std::future::Future<Output = String> + Send>> + Send>;

/// What the panel icon should say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Summary { NoService, AllUp, SomeDown, Empty }

pub fn summarize(connected: bool, machines: &[Machine], statuses: &HashMap<i64, MachineStatus>) -> Summary {
    if !connected { return Summary::NoService; }
    if machines.is_empty() { return Summary::Empty; }
    let down = machines.iter().any(|m| statuses.get(&m.id).is_some_and(|s| !s.up));
    if down { Summary::SomeDown } else { Summary::AllUp }
}

fn icon_for(s: Summary) -> &'static str {
    match s { Summary::NoService => "network-offline-symbolic", Summary::AllUp => "network-server-symbolic", Summary::SomeDown => "network-error-symbolic", Summary::Empty => "network-server-symbolic" }
}

struct Applet {
    core: Core,
    popup: Option<Id>,
    client: Option<Arc<Client>>,
    machines: Vec<Machine>,
    statuses: HashMap<i64, MachineStatus>,
    note: Option<String>,
}

#[derive(Clone, Debug)]
enum Message {
    PopupClosed(Id),
    Surface(cosmic::surface::Action<Message>),
    Connected(Option<Arc<Client>>),
    Data(Vec<Machine>, Vec<MachineStatus>),
    Changed,
    Wake(i64),
    Suspend(i64),
    Pause(u32),
    Done(String),
    OpenApp,
}

async fn connect() -> Option<Arc<Client>> {
    for _ in 0..10 {
        if let Ok(c) = Client::session().await && c.active_lab().await.is_ok() { return Some(Arc::new(c)); }
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
    None
}

impl Applet {
    fn reload(&self) -> Task<Message> {
        match self.client.clone() {
            Some(c) => cosmic::task::future(async move {
                match (c.machines().await, c.status().await) { (Ok(m), Ok(s)) => Message::Data(m, s), _ => Message::Connected(None) }
            }),
            None => Task::none(),
        }
    }
}

impl cosmic::Application for Applet {
    type Executor = cosmic::SingleThreadExecutor;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = ID;

    fn core(&self) -> &Core { &self.core }
    fn core_mut(&mut self) -> &mut Core { &mut self.core }

    fn init(core: Core, _: ()) -> (Self, Task<Message>) {
        (Applet { core, popup: None, client: None, machines: vec![], statuses: HashMap::new(), note: None }, cosmic::task::future(async { Message::Connected(connect().await) }))
    }

    fn on_close_requested(&self, id: window::Id) -> Option<Message> { Some(Message::PopupClosed(id)) }

    fn subscription(&self) -> Subscription<Message> {
        Subscription::run(|| cosmic::iced::stream::channel(8, async |mut tx: cosmic::iced::futures::channel::mpsc::Sender<Message>| {
            use futures_util::{SinkExt, StreamExt};
            loop {
                if let Ok(c) = Client::session().await && let Ok(mut s) = c.proxy.receive_status_changed().await {
                    while s.next().await.is_some() { if tx.send(Message::Changed).await.is_err() { return; } }
                }
                tokio::time::sleep(std::time::Duration::from_secs(3)).await;
            }
        }))
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        let call = |c: Option<Arc<Client>>, f: Job| match c {
            Some(c) => cosmic::task::future(async move { Message::Done(f(c).await) }),
            None => Task::none(),
        };
        match message {
            Message::PopupClosed(id) => if self.popup == Some(id) { self.popup = None },
            Message::Surface(a) => return cosmic::task::message(cosmic::Action::Surface(a)),
            Message::Connected(c) => { self.client = c; return self.reload(); }
            Message::Data(m, s) => { self.machines = m; self.statuses = s.into_iter().map(|s| (s.id, s)).collect(); }
            Message::Changed => return self.reload(),
            Message::Wake(id) => return call(self.client.clone(), Box::new(move |c| Box::pin(async move { c.wake(id).await.unwrap_or_else(|e| e.to_string()) }))),
            Message::Suspend(id) => return call(self.client.clone(), Box::new(move |c| Box::pin(async move { c.suspend(id).await.unwrap_or_else(|e| e.to_string()) }))),
            Message::Pause(s) => return call(self.client.clone(), Box::new(move |c| Box::pin(async move { match c.pause_dns(Some(s).filter(|s| *s > 0)).await { Ok(v) if v.is_empty() => "No Pi-hole is set up".into(), Ok(v) => v.join(" · "), Err(e) => e.to_string() } }))),
            Message::Done(n) => { self.note = Some(n); return self.reload(); }
            Message::OpenApp => { let _ = std::process::Command::new("pulse-desktop").spawn(); }
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let summary = summarize(self.client.is_some(), &self.machines, &self.statuses);
        let have_popup = self.popup;
        let btn = self.core.applet.icon_button(icon_for(summary)).on_press_with_rectangle(move |offset, bounds| {
            if let Some(id) = have_popup {
                Message::Surface(destroy_popup(id))
            } else {
                Message::Surface(app_popup::<Applet>(
                    |_| Default::default(),
                    move |state: &mut Applet| {
                        let new_id = Id::unique();
                        state.popup = Some(new_id);
                        let mut s = state.core.applet.get_popup_settings(state.core.main_window_id().unwrap(), new_id, None, None, None);
                        s.positioner.anchor_rect = Rectangle { x: (bounds.x - offset.x) as i32, y: (bounds.y - offset.y) as i32, width: bounds.width as i32, height: bounds.height as i32 };
                        s
                    },
                    Some(Box::new(move |state: &Applet| Element::from(state.core.applet.popup_container(state.popup_view())).map(cosmic::Action::App))),
                ))
            }
        });
        let up = self.machines.iter().filter(|m| self.statuses.get(&m.id).is_some_and(|s| s.up)).count();
        let tip = match summary { Summary::NoService => "Pulse service not running".to_string(), Summary::Empty => "No machines yet".into(), _ => format!("{up}/{} machines up", self.machines.len()) };
        Element::from(self.core.applet.applet_tooltip::<Message>(btn, tip, self.popup.is_some(), Message::Surface, None))
    }

    fn view_window(&self, _id: Id) -> Element<'_, Message> { "".into() }

    fn style(&self) -> Option<cosmic::iced::theme::Style> { Some(cosmic::applet::style()) }
}

impl Applet {
    fn popup_view(&self) -> Element<'_, Message> {
        let tn = Tonal::from_theme(&cosmic::theme::active());
        let mut col = widget::Column::new().spacing(8).padding(12).width(Length::Fixed(340.0));
        if self.client.is_none() {
            return col.push(widget::text::body("The Pulse service is not running.")).push(widget::button::standard("Open Pulse").on_press(Message::OpenApp)).into();
        }
        for m in &self.machines {
            let st = self.statuses.get(&m.id);
            let up = st.is_some_and(|s| s.up);
            let tone = match st { Some(s) if s.up => Tone::Ok, Some(_) => Tone::Bad, None => Tone::Neutral };
            let mut row = widget::Row::new().spacing(8).align_y(Alignment::Center).push(dot(10.0, tone)).push(widget::text::body(&m.name).width(Length::Fill));
            if let Some(l) = st.and_then(|s| s.latency_ms).filter(|_| up) { row = row.push(widget::text::caption(format!("{l} ms"))); }
            if m.can_wake() && !up { row = row.push(widget::button::suggested("Wake").on_press(Message::Wake(m.id))); }
            if m.can_suspend() && up { row = row.push(widget::button::standard("Sleep").on_press(Message::Suspend(m.id))); }
            col = col.push(row);
        }
        if self.machines.iter().any(|m| m.connector == "PIHOLE") {
            col = col.push(widgets::card(widget::Row::new().spacing(6).align_y(Alignment::Center)
                .push(widget::text::caption("Pi-hole").width(Length::Fill))
                .push(widget::button::standard("5 min").on_press(Message::Pause(300)))
                .push(widget::button::standard("30 min").on_press(Message::Pause(1800)))
                .push(widget::button::standard("Resume").on_press(Message::Pause(0))), tn.radius.m).padding(8));
        }
        if let Some(n) = &self.note { col = col.push(widget::text::caption(n.clone())); }
        col.push(widget::button::standard("Open Pulse").on_press(Message::OpenApp)).into()
    }
}

fn main() -> cosmic::iced::Result { cosmic::applet::run::<Applet>(()) }

#[cfg(test)]
mod tests {
    use super::*;

    fn st(id: i64, up: bool) -> MachineStatus {
        MachineStatus { id, name: String::new(), up, latency_ms: None, method: None, stats: None, service: None, via_away: false, checked_at: 0, error: None }
    }
    fn m(id: i64) -> Machine { Machine { id, name: format!("m{id}"), host: "h".into(), ..Machine::default() } }

    #[test]
    fn summary_reflects_connection_emptiness_and_any_machine_down() {
        let s: HashMap<i64, MachineStatus> = [(1, st(1, true)), (2, st(2, true))].into();
        assert_eq!(summarize(false, &[m(1)], &s), Summary::NoService);
        assert_eq!(summarize(true, &[], &s), Summary::Empty);
        assert_eq!(summarize(true, &[m(1), m(2)], &s), Summary::AllUp);
        let s2: HashMap<i64, MachineStatus> = [(1, st(1, true)), (2, st(2, false))].into();
        assert_eq!(summarize(true, &[m(1), m(2)], &s2), Summary::SomeDown);
    }

    #[test]
    fn a_machine_with_no_status_yet_does_not_count_as_down() {
        assert_eq!(summarize(true, &[m(1)], &HashMap::new()), Summary::AllUp);
    }
}

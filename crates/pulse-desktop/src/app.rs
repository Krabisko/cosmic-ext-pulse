use crate::conn::{self, Snapshot};
use crate::metrics;
use crate::pages::machine::{Detail, DetailMsg};
use crate::pages::other::{Other, PageMsg};
use crate::pages::phone::{Phone, PhoneMsg};
use crate::pages::shell::ShellState;
use crate::pages::{self, Page};
use cosmic::app::{Core, Task};
use cosmic::iced::{Length, Subscription};
use cosmic::prelude::*;
use cosmic::widget::{self, nav_bar};
use pulse_core::client::Client;
use pulse_ui::motion::{Spring, SpringState};
use pulse_core::ipc::MachineStatus;
use pulse_core::model::{Homelab, Machine};
use std::collections::HashMap;
use std::sync::Arc;

pub struct App {
    core: Core,
    pub client: Option<Arc<Client>>,
    pub error: Option<String>,
    pub machines: Vec<Machine>,
    pub homelabs: Vec<Homelab>,
    pub active_lab: i64,
    pub statuses: HashMap<i64, MachineStatus>,
    pub page: Page,
    pub toast: Option<String>,
    pub layout: metrics::Layout,
    pub edit_metrics: bool,
    pub tree_view: bool,
    pub search: String,
    pub detail: Option<Detail>,
    /// 0 to 1 with a little overshoot: the dashboard's rings sweep in with this spring (Material 3 Expressive motion).
    pub ring: SpringState,
    last_tick: Option<std::time::Instant>,
    animated_once: bool,
    pub other: Other,
    pub phone: Phone,
    pub shell: ShellState,
    start: Option<String>,
    nav: nav_bar::Model,
}

#[derive(Clone, Debug)]
pub enum Message {
    Connected(Result<Arc<Client>, String>),
    Snapshot(Result<Snapshot, String>),
    StatusChanged,
    Refresh,
    Wake(i64),
    Suspend(i64),
    CommandDone(Result<String, String>),
    DismissToast,
    Open(i64),
    Back,
    Layout(metrics::Layout),
    ToggleEditMetrics,
    ToggleTree,
    Search(String),
    SwitchLab(i64),
    Detail(DetailMsg),
    Page(PageMsg),
    Phone(PhoneMsg),
    Tick(std::time::Instant),
}

fn nav_item(m: &mut nav_bar::Model, text: &str, icon: &str, page: Page) {
    m.insert().text(text.to_string()).icon(widget::icon::from_name(icon.to_string())).data(page);
}

impl cosmic::Application for App {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Message;
    const APP_ID: &'static str = "com.krabisko.PulseDesktop";

    fn core(&self) -> &Core { &self.core }
    fn core_mut(&mut self) -> &mut Core { &mut self.core }

    fn init(core: Core, _: ()) -> (Self, Task<Message>) {
        let mut nav = nav_bar::Model::default();
        nav_item(&mut nav, "Dashboard", "view-grid-symbolic", Page::Dashboard);
        nav_item(&mut nav, "Alerts", "preferences-system-notifications-symbolic", Page::Alerts);
        nav_item(&mut nav, "Analytics", "utilities-system-monitor-symbolic", Page::Analytics);
        nav_item(&mut nav, "Scan network", "system-search-symbolic", Page::Scan);
        nav_item(&mut nav, "Phone backup", "phone-symbolic", Page::Phone);
        nav_item(&mut nav, "Settings", "preferences-system-symbolic", Page::Settings);
        nav_item(&mut nav, "Help", "help-about-symbolic", Page::Help);
        nav.activate_position(0);
        let mut app = App {
            core, client: None, error: None, machines: vec![], homelabs: vec![], active_lab: 1, statuses: HashMap::new(),
            page: Page::Dashboard, toast: None, layout: metrics::Layout::default(), edit_metrics: false, tree_view: false, search: String::new(), detail: None, ring: SpringState::at(1.0, Spring::EXPRESSIVE), last_tick: None, animated_once: false, other: Other::default(), phone: Phone::default(), shell: ShellState::default(), start: std::env::var("PULSE_START").ok(), nav,
        };
        let id = app.core.main_window_id().unwrap();
        let title = app.set_window_title("Pulse".into(), id);
        let mode = Task::none();
        (app, Task::batch([title, mode, cosmic::task::future(async { Message::Connected(conn::connect().await) })]))
    }

    fn nav_model(&self) -> Option<&nav_bar::Model> { Some(&self.nav) }

    fn on_nav_select(&mut self, id: nav_bar::Id) -> Task<Message> {
        self.nav.activate(id);
        if let Some(p) = self.nav.active_data::<Page>() { self.page = p.clone(); }
        if self.page == Page::Dashboard { self.ring = SpringState::at(0.001, Spring::EXPRESSIVE); self.last_tick = None; }
        self.enter_page()
    }

    fn subscription(&self) -> Subscription<Message> {
        let anim = if self.ring.settled(1.0) { Subscription::none() } else { cosmic::iced::time::every(std::time::Duration::from_millis(16)).map(Message::Tick) };
        let poll = if self.page == Page::Phone { cosmic::iced::time::every(std::time::Duration::from_secs(1)).map(|_| Message::Phone(PhoneMsg::Poll)) } else { Subscription::none() };
        Subscription::batch([anim, poll, Subscription::run(|| cosmic::iced::stream::channel(16, async |mut tx: cosmic::iced::futures::channel::mpsc::Sender<Message>| {
            use futures_util::{SinkExt, StreamExt};
            loop {
                if let Ok(c) = Client::session().await && let Ok(mut s) = c.proxy.receive_status_changed().await {
                    while s.next().await.is_some() { if tx.send(Message::StatusChanged).await.is_err() { return; } }
                }
                tokio::time::sleep(std::time::Duration::from_secs(2)).await;
            }
        }))])
    }

    fn update(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::Connected(Ok(c)) => {
                self.error = None;
                self.client = Some(c.clone());
                return self.reload();
            }
            Message::Connected(Err(e)) => self.error = Some(e),
            Message::Snapshot(Ok(s)) => {
                self.machines = s.machines;
                self.homelabs = s.homelabs;
                self.active_lab = s.active_lab;
                self.statuses = s.statuses.into_iter().map(|s| (s.id, s)).collect();
                if !self.animated_once && self.statuses.values().any(|s| s.stats.is_some()) { self.animated_once = true; self.last_tick = None; self.ring = SpringState::at(0.001, Spring::EXPRESSIVE); }
                self.layout = metrics::Layout::parse(&s.metrics_json);
                self.tree_view = s.tree;
                // PULSE_START=machine:NAME[:tab] or a page name opens that view once (for screenshots).
                if !self.machines.is_empty() && let Some(start) = self.start.take() { return self.start_at(&start); }
            }
            Message::Snapshot(Err(e)) => self.error = Some(e),
            Message::StatusChanged => return self.reload(),
            Message::Refresh => {
                if let Some(c) = self.client.clone() { return cosmic::task::future(async move { let _ = c.refresh().await; Message::StatusChanged }); }
            }
            Message::Wake(id) => return self.command(move |c| async move { c.wake(id).await }),
            Message::Suspend(id) => return self.command(move |c| async move { c.suspend(id).await }),
            Message::CommandDone(r) => {
                self.toast = Some(match r { Ok(m) | Err(m) => m });
                return Task::batch([self.reload(), cosmic::task::future(async { tokio::time::sleep(std::time::Duration::from_secs(5)).await; Message::DismissToast })]);
            }
            Message::DismissToast => self.toast = None,
            Message::Open(id) => return self.open_detail(id),
            Message::Tick(now) => {
                let dt = self.last_tick.map_or(1.0 / 60.0, |t| now.duration_since(t).as_secs_f32());
                self.last_tick = Some(now);
                self.ring.step(1.0, dt);
                if self.ring.settled(1.0) { self.ring.value = 1.0; self.last_tick = None; }
            }
            Message::Detail(m) => return self.update_detail(m),
            Message::Page(m) => return self.update_page(m),
            Message::Phone(m) => return self.update_phone(m),
            Message::Layout(l) => {
                self.layout = l.clone();
                return self.save_setting("ui.metrics", l.to_json());
            }
            Message::ToggleEditMetrics => self.edit_metrics = !self.edit_metrics,
            Message::ToggleTree => {
                self.tree_view = !self.tree_view;
                return self.save_setting("ui.tree", if self.tree_view { "1" } else { "0" }.into());
            }
            Message::Search(t) => self.search = t,
            Message::SwitchLab(id) => {
                if let Some(c) = self.client.clone() { return cosmic::task::future(async move { let _ = c.set_active_lab(id).await; Message::StatusChanged }); }
            }
            Message::Back => self.page = self.nav.active_data::<Page>().cloned().unwrap_or(Page::Dashboard),
        }
        Task::none()
    }

    fn view(&self) -> Element<'_, Message> {
        let body: Element<'_, Message> = if let Some(e) = &self.error {
            pages::error_view(e)
        } else if self.client.is_none() {
            widget::container(widget::text::title3("Connecting to the Pulse service…")).center(Length::Fill).into()
        } else {
            match &self.page {
                Page::Dashboard => pages::dashboard::view(self),
                Page::Machine(_) => pages::machine::view(self),
                Page::Alerts => pages::other::alerts(self),
                Page::Analytics => pages::other::analytics(self),
                Page::Scan => pages::other::scan(self),
                Page::Settings => pages::other::settings(self),
                Page::Help => pages::other::help(self),
                Page::Phone => pages::phone::view(self),
            }
        };
        let toast: Element<'_, Message> = match &self.toast {
            Some(t) => widget::container(pulse_ui::widgets::pill(t.clone(), pulse_ui::widgets::Tone::Accent)).padding(12).center_x(Length::Fill).into(),
            None => widget::Space::new().into(),
        };
        let mut col = widget::Column::new();
        if std::env::var_os("PULSE_MARK").is_some() {
            // Screenshot marker: a magenta square in the window's top-left corner shows where this window is on a multi-monitor screenshot.
            col = col.push(widget::container(widget::Space::new().width(Length::Fixed(10.0)).height(Length::Fixed(10.0))).class(cosmic::style::Container::custom(|_| cosmic::iced::widget::container::Style { background: Some(cosmic::iced::Background::Color(cosmic::iced::Color::from_rgb(1.0, 0.0, 1.0))), ..Default::default() })));
        }
        col.push(body).push(toast).into()
    }
}

impl App {
    fn reload(&self) -> Task<Message> {
        match self.client.clone() {
            Some(c) => cosmic::task::future(async move { Message::Snapshot(conn::snapshot(c).await) }),
            None => Task::none(),
        }
    }

    fn start_at(&mut self, spec: &str) -> Task<Message> {
        let mut it = spec.split(':');
        match it.next() {
            Some("machine") => {
                let name = it.next().unwrap_or("");
                let Some(id) = self.machines.iter().find(|m| m.name.eq_ignore_ascii_case(name)).map(|m| m.id) else { return Task::none() };
                let t = self.open_detail(id);
                let tab = match it.next() { Some("edit") => Some(pages::machine::Tab::Edit), Some("history") => Some(pages::machine::Tab::History), Some("actions") => Some(pages::machine::Tab::Actions), Some("guests") => Some(pages::machine::Tab::Guests), Some("terminal") => Some(pages::machine::Tab::Terminal), Some("files") => Some(pages::machine::Tab::Files), _ => None };
                match tab {
                    Some(tab) => {
                        let mut v = vec![t, self.update_detail(pages::machine::DetailMsg::Tab(tab))];
                        if std::env::var_os("PULSE_AUTOTERM").is_some() { v.push(self.update_shell(match tab { pages::machine::Tab::Files => pages::shell::ShellMsg::FilesConnect, _ => pages::shell::ShellMsg::OpenTerm })); }
                        Task::batch(v)
                    }
                    None => t,
                }
            }
            Some(p) => {
                let page = match p { "alerts" => Page::Alerts, "analytics" => Page::Analytics, "scan" => Page::Scan, "settings" => Page::Settings, "help" => Page::Help, "phone" => Page::Phone, _ => Page::Dashboard };
                let pos = self.nav.iter().position(|id| self.nav.data::<Page>(id) == Some(&page));
                if let Some(pos) = pos { self.nav.activate_position(pos as u16); }
                self.page = page;
                self.enter_page()
            }
            None => Task::none(),
        }
    }

    fn save_setting(&self, key: &'static str, value: String) -> Task<Message> {
        match self.client.clone() {
            Some(c) => cosmic::task::future(async move { let _ = c.set_setting(key, &value).await; Message::DismissToast }),
            None => Task::none(),
        }
    }

    pub(crate) fn command<F, Fut>(&self, f: F) -> Task<Message>
    where F: FnOnce(Arc<Client>) -> Fut + Send + 'static, Fut: std::future::Future<Output = Result<String, pulse_core::client::ClientError>> + Send + 'static {
        match self.client.clone() {
            Some(c) => cosmic::task::future(async move { Message::CommandDone(f(c).await.map_err(|e| e.to_string())) }),
            None => Task::none(),
        }
    }
}

//! One machine: overview, editor (with service token), actions, Proxmox guests and uptime history.
use crate::app::{App, Message};
use crate::pages::Page;
use crate::timeline;
use crate::ui::{GAP, PAD};
use cosmic::app::Task;
use cosmic::iced::{Alignment, Length};
use cosmic::prelude::*;
use cosmic::widget;
use pulse_core::actions::{Action, ActionResult};
use pulse_core::api::HistoryView;
use pulse_core::client::Client;
use pulse_core::connectors::{Connector, Guest};
use pulse_core::model::{Machine, MachineKind};
use pulse_core::scripts;
use pulse_ui::tonal::Tonal;
use pulse_ui::widgets::{self, Tone, dot, inset, pill};
use std::sync::Arc;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tab { Overview, Edit, Actions, Guests, History, Terminal, Files }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field { Name, Host, AltHost, Mac, SshUser, SshPort, CheckPort, WebUrl, Specs, ConnectorUrl, TermUser }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Flag { Alert, Actions }

#[derive(Clone, Debug)]
pub enum Confirm { RunAction(String), Guest(Guest, &'static str), Delete }

pub struct Detail {
    pub id: i64,
    pub tab: Tab,
    pub draft: Machine,
    pub token: String,
    pub has_token: bool,
    pub days: u32,
    pub history: Option<HistoryView>,
    pub actions: Option<Vec<Action>>,
    pub guests: Option<Vec<Guest>>,
    pub output: Option<String>,
    pub confirm: Option<Confirm>,
    pub note: Option<String>,
    pub kind_labels: Vec<String>,
    pub connector_labels: Vec<String>,
    pub parent_labels: Vec<String>,
    pub parent_ids: Vec<Option<i64>>,
}

#[derive(Clone, Debug)]
pub enum DetailMsg {
    Tab(Tab),
    Edit(Field, String),
    Toggle(Flag, bool),
    Kind(usize),
    Connector(usize),
    Parent(usize),
    Save,
    Saved(Result<i64, String>),
    AskDelete,
    Token(String),
    SaveToken,
    RemoveToken,
    HasToken(bool),
    ResetHostKey,
    ForgetCert,
    Done(Result<String, String>),
    Days(u32),
    History(Result<HistoryView, String>),
    Actions(Result<Vec<Action>, String>),
    Show(String),
    Shown(Result<String, String>),
    AskRun(String),
    RunResult(Result<ActionResult, String>),
    Guests(Result<Vec<Guest>, String>),
    AskGuest(Guest, &'static str),
    Yes,
    No,
    OpenWeb,
    Shell(crate::pages::shell::ShellMsg),
}

fn now_ms() -> i64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0) }

fn connectors() -> Vec<Option<Connector>> { std::iter::once(None).chain(Connector::ALL.into_iter().map(Some)).collect() }

impl App {
    fn call<T, F, Fut>(&self, f: F, wrap: fn(Result<T, String>) -> DetailMsg) -> Task<Message>
    where T: Send + 'static, F: FnOnce(Arc<Client>) -> Fut + Send + 'static, Fut: std::future::Future<Output = Result<T, pulse_core::client::ClientError>> + Send + 'static {
        match self.client.clone() {
            Some(c) => cosmic::task::future(async move { Message::Detail(wrap(f(c).await.map_err(|e| e.to_string()))) }),
            None => Task::none(),
        }
    }

    pub fn open_detail(&mut self, id: i64) -> Task<Message> {
        let Some(m) = self.machines.iter().find(|m| m.id == id).cloned() else { return Task::none() };
        let mut parent_ids = vec![None];
        let mut parent_labels = vec!["None".to_string()];
        for p in self.machines.iter().filter(|p| p.id != id) { parent_ids.push(Some(p.id)); parent_labels.push(p.name.clone()); }
        self.detail = Some(Detail {
            id, tab: Tab::Overview, draft: m, token: String::new(), has_token: false, days: 7, history: None, actions: None, guests: None, output: None, confirm: None, note: None,
            kind_labels: MachineKind::ALL.iter().map(|k| k.label().to_string()).collect(),
            connector_labels: std::iter::once("None".to_string()).chain(Connector::ALL.iter().map(|c| c.label().to_string())).collect(),
            parent_labels, parent_ids,
        });
        self.page = Page::Machine(id);
        Task::batch([self.call(move |c| async move { c.has_token(id).await }, |r| DetailMsg::HasToken(r.unwrap_or(false)))])
    }

    fn load_tab(&mut self, tab: Tab) -> Task<Message> {
        let Some(d) = &self.detail else { return Task::none() };
        let (id, days) = (d.id, d.days);
        match tab {
            Tab::History => { let since = now_ms() - days as i64 * 86_400_000; self.call(move |c| async move { c.history(id, since).await }, DetailMsg::History) }
            Tab::Actions => self.call(move |c| async move { c.list_actions(id).await }, DetailMsg::Actions),
            Tab::Guests => self.call(move |c| async move { c.guests(id).await }, DetailMsg::Guests),
            _ => Task::none(),
        }
    }

    pub fn update_detail(&mut self, msg: DetailMsg) -> Task<Message> {
        let Some(d) = self.detail.as_mut() else { return Task::none() };
        let id = d.id;
        match msg {
            DetailMsg::Tab(t) => { d.tab = t; d.note = None; d.output = None; return self.load_tab(t); }
            DetailMsg::Edit(f, v) => {
                let m = &mut d.draft;
                match f {
                    Field::Name => m.name = v, Field::Host => m.host = v, Field::AltHost => m.alt_host = v, Field::Mac => m.mac = v, Field::SshUser => m.ssh_user = v,
                    Field::SshPort => if let Ok(p) = v.parse() { m.ssh_port = p }, Field::CheckPort => if let Ok(p) = v.parse() { m.check_port = p },
                    Field::WebUrl => m.web_url = v, Field::Specs => m.specs = v, Field::ConnectorUrl => m.connector_url = v, Field::TermUser => m.term_user = v,
                }
            }
            DetailMsg::Toggle(Flag::Alert, b) => d.draft.alert = b,
            DetailMsg::Toggle(Flag::Actions, b) => d.draft.actions = b,
            DetailMsg::Kind(i) => { if let Some(k) = MachineKind::ALL.get(i) { d.draft.kind = *k; if d.draft.check_port == 0 { d.draft.check_port = k.default_port(); } } }
            DetailMsg::Connector(i) => d.draft.connector = connectors().get(i).copied().flatten().map(|c| c.name().to_string()).unwrap_or_default(),
            DetailMsg::Parent(i) => d.draft.parent_id = d.parent_ids.get(i).copied().flatten(),
            DetailMsg::Save => {
                let m = d.draft.clone();
                return self.call(move |c| async move { c.put_machine(&m).await }, DetailMsg::Saved);
            }
            DetailMsg::Saved(r) => { d.note = Some(match r { Ok(_) => "Saved".into(), Err(e) => e }); return self.refresh_all(); }
            DetailMsg::AskDelete => d.confirm = Some(Confirm::Delete),
            DetailMsg::Token(t) => d.token = t,
            DetailMsg::SaveToken => {
                let t = d.token.clone();
                d.token.clear();
                return self.call(move |c| async move { c.set_token(id, &t).await.map(|_| "Token saved".to_string()) }, DetailMsg::Done);
            }
            DetailMsg::RemoveToken => return self.call(move |c| async move { c.set_token(id, "").await.map(|_| "Token removed".to_string()) }, DetailMsg::Done),
            DetailMsg::HasToken(b) => d.has_token = b,
            DetailMsg::ResetHostKey => return self.call(move |c| async move { c.reset_host_key(id).await.map(|_| "The remembered SSH host key was forgotten".to_string()) }, DetailMsg::Done),
            DetailMsg::ForgetCert => return self.call(move |c| async move { c.forget_certificate(id).await.map(|_| "The remembered certificate was forgotten".to_string()) }, DetailMsg::Done),
            DetailMsg::Done(r) => {
                d.note = Some(match r { Ok(s) | Err(s) => s });
                return Task::batch([self.call(move |c| async move { c.has_token(id).await }, |r| DetailMsg::HasToken(r.unwrap_or(false))), self.refresh_all()]);
            }
            DetailMsg::Days(n) => { d.days = n; return self.load_tab(Tab::History); }
            DetailMsg::History(r) => match r { Ok(h) => d.history = Some(h), Err(e) => d.note = Some(e) },
            DetailMsg::Actions(r) => match r { Ok(a) => d.actions = Some(a), Err(e) => { d.actions = Some(vec![]); d.note = Some(e) } },
            DetailMsg::Show(n) => return self.call(move |c| async move { c.show_action(id, &n).await }, DetailMsg::Shown),
            DetailMsg::Shown(r) => d.output = Some(match r { Ok(s) | Err(s) => s }),
            DetailMsg::AskRun(n) => d.confirm = Some(Confirm::RunAction(n)),
            DetailMsg::RunResult(r) => d.output = Some(match r { Ok(a) => format!("{}\n\n{}", a.output, match a.exit { Some(0) => "Done.".to_string(), Some(c) => format!("Exit status {c}"), None => "Finished without an exit status".into() }), Err(e) => e }),
            DetailMsg::Guests(r) => match r { Ok(g) => d.guests = Some(g), Err(e) => { d.guests = Some(vec![]); d.note = Some(e) } },
            DetailMsg::AskGuest(g, op) => d.confirm = Some(Confirm::Guest(g, op)),
            DetailMsg::No => d.confirm = None,
            DetailMsg::Yes => {
                match d.confirm.take() {
                    Some(Confirm::RunAction(n)) => return self.call(move |c| async move { c.run_action(id, &n).await }, DetailMsg::RunResult),
                    Some(Confirm::Guest(g, op)) => return self.call(move |c| async move { c.guest_power(id, &g, op).await.map(|_| format!("Sent {op} to {}", g.name)) }, DetailMsg::Done),
                    Some(Confirm::Delete) => {
                        self.detail = None;
                        self.page = Page::Dashboard;
                        return match self.client.clone() {
                            Some(c) => cosmic::task::future(async move { let _ = c.delete_machine(id).await; Message::StatusChanged }),
                            None => Task::none(),
                        };
                    }
                    None => {}
                }
            }
            DetailMsg::Shell(m) => return self.update_shell(m),
            DetailMsg::OpenWeb => {
                let url = d.draft.web_url.trim().to_string();
                if url.starts_with("http://") || url.starts_with("https://") { let _ = std::process::Command::new("xdg-open").arg(url).spawn(); }
            }
        }
        Task::none()
    }

    fn refresh_all(&self) -> Task<Message> {
        match self.client.clone() { Some(c) => cosmic::task::future(async move { let _ = c.refresh().await; Message::StatusChanged }), None => Task::none() }
    }
}

fn labeled<'a>(label: &'a str, input: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    widget::Column::new().spacing(4).push(widget::text::caption(label)).push(input).into()
}

fn text<'a>(label: &'a str, value: &str, f: Field) -> Element<'a, Message> {
    labeled(label, widget::text_input("", value.to_string()).on_input(move |v| Message::Detail(DetailMsg::Edit(f, v))))
}

fn tabs<'a>(d: &Detail, m: &Machine) -> Element<'a, Message> {
    let mut list = vec![(Tab::Overview, "Overview"), (Tab::Edit, "Edit")];
    if m.actions { list.push((Tab::Actions, "Actions")); }
    if m.connector == "PROXMOX" { list.push((Tab::Guests, "Guests")); }
    list.push((Tab::History, "History"));
    if !m.term_user.is_empty() { list.push((Tab::Terminal, "Terminal")); list.push((Tab::Files, "Files")); }
    let mut row = widget::Row::new().spacing(8);
    for (t, label) in list {
        let b = if d.tab == t { widget::button::suggested(label) } else { widget::button::standard(label) };
        row = row.push(b.on_press(Message::Detail(DetailMsg::Tab(t))));
    }
    row.into()
}

fn confirm_bar<'a>(tn: &Tonal, d: &'a Detail, name: &'a str) -> Option<Element<'a, Message>> {
    let c = d.confirm.as_ref()?;
    let (q, extra): (String, Option<Element<'a, Message>>) = match c {
        Confirm::RunAction(n) => (format!("Run {n} on {name}? It runs as root."), Some(widget::button::text("Show the script").on_press(Message::Detail(DetailMsg::Show(n.clone()))).into())),
        Confirm::Guest(g, op) => (format!("{} {} ({})?", op_label(op), g.name, g.vmid), None),
        Confirm::Delete => (format!("Delete {name}? Its token and history are deleted too."), None),
    };
    let mut row = widget::Row::new().spacing(8).align_y(Alignment::Center).push(widget::text::body(q)).push(widget::Space::new().width(Length::Fill));
    if let Some(e) = extra { row = row.push(e); }
    row = row.push(widget::button::standard("Cancel").on_press(Message::Detail(DetailMsg::No))).push(widget::button::destructive("Yes").on_press(Message::Detail(DetailMsg::Yes)));
    Some(widgets::card(row, tn.radius.l).padding(14).width(Length::Fill).into())
}

fn op_label(op: &str) -> &'static str { match op { "start" => "Start", "shutdown" => "Shut down", "reboot" => "Reboot", _ => "Stop (force)" } }

fn overview<'a>(app: &'a App, tn: &Tonal, m: &'a Machine) -> Element<'a, Message> {
    let st = app.statuses.get(&m.id);
    let (tone, label) = match st { Some(s) if s.up => (Tone::Ok, format!("Up · {} ms", s.latency_ms.unwrap_or(0))), Some(_) => (Tone::Bad, "Down".into()), None => (Tone::Neutral, "Checking…".into()) };
    let mut col = widget::Column::new().spacing(12)
        .push(widget::Row::new().spacing(10).align_y(Alignment::Center).push(dot(14.0, tone)).push(widget::text::title2(&m.name)).push(pill(label, tone)));
    col = col.push(widget::text::body(format!("{} · {}{}", m.kind.label(), m.host, if m.alt_host.is_empty() { String::new() } else { format!(" (away: {})", m.alt_host) })));
    if !m.specs.is_empty() { col = col.push(widget::text::caption(m.specs.clone())); }
    if let Some(stats) = st.and_then(|s| s.stats.as_ref()) { col = col.push(inset(widget::text::body(stats.line()), tn.radius.m).padding([10, 14]).width(Length::Fill)); }
    if let Some(l) = st.and_then(|s| s.service.clone()) { col = col.push(inset(widget::text::body(l), tn.radius.m).padding([10, 14]).width(Length::Fill)); }
    if let Some(e) = st.and_then(|s| s.error.clone()) { col = col.push(widget::text::caption(format!("Stats: {e}"))); }
    let up = st.is_some_and(|s| s.up);
    let mut row = widget::Row::new().spacing(8);
    if m.can_wake() && !up { row = row.push(widget::button::suggested("Wake").on_press(Message::Wake(m.id))); }
    if m.can_suspend() && up { row = row.push(widget::button::standard("Suspend").on_press(Message::Suspend(m.id))); }
    if m.web_url.starts_with("http") { row = row.push(widget::button::standard("Open web page").on_press(Message::Detail(DetailMsg::OpenWeb))); }
    widgets::card(col.push(row), tn.radius.xl).padding(20).width(Length::Fill).into()
}

fn editor<'a>(d: &'a Detail, tn: &Tonal) -> Element<'a, Message> {
    let m = &d.draft;
    let kind_i = MachineKind::ALL.iter().position(|k| *k == m.kind);
    let conn_i = connectors().iter().position(|c| c.map(|c| c.name()).unwrap_or("") == m.connector);
    let parent_i = d.parent_ids.iter().position(|p| *p == m.parent_id);
    let c = Connector::from_name(&m.connector);
    let mut col = widget::Column::new().spacing(GAP)
        .push(text("Name", &m.name, Field::Name))
        .push(labeled("Type", widget::dropdown(&d.kind_labels, kind_i, |i| Message::Detail(DetailMsg::Kind(i)))))
        .push(text("Address (home)", &m.host, Field::Host))
        .push(text("Away address (e.g. the WireGuard IP)", &m.alt_host, Field::AltHost))
        .push(text("Check port (used when ping is blocked)", &m.check_port.to_string(), Field::CheckPort))
        .push(text("Web page address", &m.web_url, Field::WebUrl))
        .push(text("MAC address (for Wake)", &m.mac, Field::Mac))
        .push(text("SSH user (pulsesleep on a PC, pulsewake on the relay)", &m.ssh_user, Field::SshUser))
        .push(text("SSH port", &m.ssh_port.to_string(), Field::SshPort))
        .push(text("Terminal login (your own user, for the Terminal tab)", &m.term_user, Field::TermUser))
        .push(labeled("Runs on", widget::dropdown(&d.parent_labels, parent_i, |i| Message::Detail(DetailMsg::Parent(i)))))
        .push(text("Hardware (blank fills in from the machine)", &m.specs, Field::Specs))
        .push(widget::settings::item("Alert me when it is down", widget::toggler(m.alert).on_toggle(|b| Message::Detail(DetailMsg::Toggle(Flag::Alert, b)))))
        .push(widget::settings::item("One-tap actions are set up on this machine", widget::toggler(m.actions).on_toggle(|b| Message::Detail(DetailMsg::Toggle(Flag::Actions, b)))))
        .push(labeled("Service status", widget::dropdown(&d.connector_labels, conn_i, |i| Message::Detail(DetailMsg::Connector(i)))));
    if let Some(c) = c {
        col = col.push(text("Service address (blank: use the machine's address and the service's usual port)", &m.connector_url, Field::ConnectorUrl));
        if c.needs_token() {
            let hint = c.token_hint();
            let problem = c.token_problem(&d.token);
            let mut t = widget::Column::new().spacing(4)
                .push(widget::text::caption(if d.has_token { "A token is saved. Type a new one to replace it." } else { "No token yet." }))
                .push(widget::secure_input("Token", d.token.clone(), None, true).on_input(|v| Message::Detail(DetailMsg::Token(v))))
                .push(widget::text::caption(hint));
            if let Some(p) = problem { t = t.push(widget::text::caption(p)); }
            let mut r = widget::Row::new().spacing(8);
            let ok = !d.token.trim().is_empty() && problem.is_none();
            r = r.push(widget::button::standard("Save token").on_press_maybe(ok.then_some(Message::Detail(DetailMsg::SaveToken))));
            if d.has_token { r = r.push(widget::button::destructive("Remove token").on_press(Message::Detail(DetailMsg::RemoveToken))); }
            col = col.push(t.push(r));
        }
        if c.https() { col = col.push(widget::button::standard("Forget remembered certificate").on_press(Message::Detail(DetailMsg::ForgetCert))); }
    }
    col = col.push(widget::button::standard("Forget remembered SSH host key").on_press(Message::Detail(DetailMsg::ResetHostKey)));
    let valid = scripts::valid_user(&m.ssh_user) || m.ssh_user.is_empty();
    col = col.push(widget::Row::new().spacing(8)
        .push(widget::button::suggested("Save").on_press_maybe((valid && !m.name.trim().is_empty()).then_some(Message::Detail(DetailMsg::Save))))
        .push(widget::button::destructive("Delete").on_press(Message::Detail(DetailMsg::AskDelete))));
    widgets::card(col, tn.radius.xl).padding(20).width(Length::Fill).into()
}

fn actions_tab<'a>(d: &'a Detail, tn: &Tonal) -> Element<'a, Message> {
    let mut col = widget::Column::new().spacing(10);
    match &d.actions {
        None => col = col.push(widget::text::body("Loading…")),
        Some(a) if a.is_empty() => col = col.push(widget::text::body("No actions found. Add executable files to /etc/homelab-pulse/actions on the machine.")),
        Some(list) => for a in list {
            col = col.push(widget::Row::new().spacing(10).align_y(Alignment::Center)
                .push(widget::Column::new().push(widget::text::heading(&a.name)).push(widget::text::caption(a.description.clone())).width(Length::Fill))
                .push(widget::button::standard("Show").on_press(Message::Detail(DetailMsg::Show(a.name.clone()))))
                .push(widget::button::suggested("Run").on_press(Message::Detail(DetailMsg::AskRun(a.name.clone())))));
        },
    }
    widgets::card(col, tn.radius.xl).padding(20).width(Length::Fill).into()
}

fn guests_tab<'a>(d: &'a Detail, tn: &Tonal) -> Element<'a, Message> {
    let mut col = widget::Column::new().spacing(10);
    match &d.guests {
        None => col = col.push(widget::text::body("Loading…")),
        Some(g) if g.is_empty() => col = col.push(widget::text::body("No guests found. Check the Proxmox token in Edit.")),
        Some(list) => for g in list {
            let mut r = widget::Row::new().spacing(8).align_y(Alignment::Center)
                .push(dot(10.0, if g.running { Tone::Ok } else { Tone::Neutral }))
                .push(widget::text::heading(format!("{} · {} ({})", g.vmid, g.name, g.kind)).width(Length::Fill));
            for (op, label) in [("start", "Start"), ("shutdown", "Shut down"), ("reboot", "Reboot"), ("stop", "Stop")] {
                if (op == "start") == !g.running || (op == "stop" || op == "reboot" || op == "shutdown") && g.running {
                    r = r.push(widget::button::standard(label).on_press(Message::Detail(DetailMsg::AskGuest(g.clone(), op))));
                }
            }
            col = col.push(r);
        },
    }
    widgets::card(col, tn.radius.xl).padding(20).width(Length::Fill).into()
}

fn history_tab<'a>(d: &'a Detail, tn: &Tonal) -> Element<'a, Message> {
    let mut col = widget::Column::new().spacing(12);
    let mut r = widget::Row::new().spacing(8);
    for (n, l) in [(1u32, "24 hours"), (7, "7 days"), (30, "30 days")] {
        let b = if d.days == n { widget::button::suggested(l) } else { widget::button::standard(l) };
        r = r.push(b.on_press(Message::Detail(DetailMsg::Days(n))));
    }
    col = col.push(r);
    match &d.history {
        None => col = col.push(widget::text::body("Loading…")),
        Some(h) => {
            col = col.push(widget::text::title3(h.uptime_pct.map_or("No samples yet".into(), |p| format!("{p:.1}% up"))));
            let now = now_ms();
            let b = timeline::buckets(&h.checks, now - d.days as i64 * 86_400_000, now, 60);
            let mut bar = widget::Row::new().spacing(2).height(Length::Fixed(28.0));
            for x in b {
                let tone = match x { Some(true) => Tone::Ok, Some(false) => Tone::Bad, None => Tone::Neutral };
                bar = bar.push(widget::container(widget::Space::new().width(Length::Fill).height(Length::Fill)).width(Length::Fill).height(Length::Fill).class(cosmic::style::Container::custom(move |t| {
                    let tn = Tonal::from_theme(t);
                    let c = match tone { Tone::Ok => tn.ok, Tone::Bad => tn.bad, _ => cosmic::iced::Color { a: 0.18, ..tn.on_container } };
                    widgets::surface_style(c, c, 3.0)
                })));
            }
            col = col.push(bar);
            if h.incidents.is_empty() { col = col.push(widget::text::caption("No downtime in this period.")); }
            for i in h.incidents.iter().rev().take(12) {
                let fmt = |ms: i64| chrono_like(ms);
                col = col.push(widget::text::body(match i.end { Some(e) => format!("Down {} to {}", fmt(i.start), fmt(e)), None => format!("Down since {}", fmt(i.start)) }));
            }
        }
    }
    widgets::card(col, tn.radius.xl).padding(20).width(Length::Fill).into()
}

pub fn format_time(ms: i64) -> String { chrono_like(ms) }

/// `2026-12-14 16:05` in local time without a date library: via `date`'s formatting rules done by hand in UTC offset-free local seconds.
fn chrono_like(ms: i64) -> String {
    let secs = ms / 1000;
    let offset = local_offset_secs();
    let t = secs + offset;
    let days = t.div_euclid(86_400);
    let rem = t.rem_euclid(86_400);
    let (y, mo, d) = civil_from_days(days);
    format!("{y}-{mo:02}-{d:02} {:02}:{:02}", rem / 3600, (rem % 3600) / 60)
}

fn local_offset_secs() -> i64 {
    std::process::Command::new("date").arg("+%z").output().ok().and_then(|o| {
        let s = String::from_utf8_lossy(&o.stdout).trim().to_string();
        let sign = if s.starts_with('-') { -1 } else { 1 };
        let n: i64 = s.get(1..)?.parse().ok()?;
        Some(sign * ((n / 100) * 3600 + (n % 100) * 60))
    }).unwrap_or(0)
}

/// Days since 1970-01-01 to (year, month, day), proleptic Gregorian.
pub fn civil_from_days(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (if m <= 2 { y + 1 } else { y }, m, d)
}

pub fn view(app: &App) -> Element<'_, Message> {
    let tn = Tonal::from_theme(&cosmic::theme::active());
    let Some(d) = &app.detail else { return widget::Space::new().into() };
    let Some(m) = app.machines.iter().find(|m| m.id == d.id) else { return widget::text::body("This machine no longer exists.").into() };
    let mut col = widget::Column::new().spacing(GAP).padding(PAD)
        .push(widget::Row::new().push(widget::button::text("← Back").on_press(Message::Back)))
        .push(tabs(d, m));
    if let Some(c) = confirm_bar(&tn, d, &m.name) { col = col.push(c); }
    if let Some(n) = &d.note { if !n.is_empty() { col = col.push(pill(n.clone(), Tone::Accent)); } }
    col = col.push(match d.tab {
        Tab::Overview => overview(app, &tn, m),
        Tab::Edit => editor(d, &tn),
        Tab::Actions => actions_tab(d, &tn),
        Tab::Guests => guests_tab(d, &tn),
        Tab::History => history_tab(d, &tn),
        Tab::Terminal => crate::pages::shell::terminal_tab(app),
        Tab::Files => crate::pages::shell::files_tab(app),
    });
    if let Some(o) = &d.output { col = col.push(widgets::card(widget::text::monotext(o.clone()), tn.radius.l).padding(14).width(Length::Fill)); }
    widget::scrollable(col).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn civil_dates_match_known_days() {
        assert_eq!(civil_from_days(0), (1970, 1, 1));
        assert_eq!(civil_from_days(20_436), (2026, 1, 1));
        assert_eq!(civil_from_days(20_436 + 31 + 28 + 31 + 30 + 31 + 30 + 31 + 31 + 30 + 31 + 30 + 13), (2026, 12, 14));
        assert_eq!(civil_from_days(-1), (1969, 12, 31));
        assert_eq!(civil_from_days(19_782), (2024, 2, 29));
    }
}

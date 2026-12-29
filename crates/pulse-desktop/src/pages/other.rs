//! Alerts, analytics, network scan, settings and help: the pages that are not about one machine.
use crate::app::{App, Message};
use crate::timeline;
use crate::ui::{GAP, PAD};
use cosmic::app::Task;
use cosmic::iced::{Alignment, Length};
use cosmic::prelude::*;
use cosmic::widget;
use pulse_core::api::{HistoryView, ScriptKind};
use pulse_core::backup::ImportReport;
use pulse_core::discover::Found;
use pulse_core::history::Incident;
use pulse_core::model::{Homelab, Machine};
use pulse_ui::tonal::Tonal;
use pulse_ui::widgets::{self, Tone, dot, pill};
use std::collections::HashMap;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LabField { Name, Broadcast, WolPort, RelayHost, RelayUser, RelayPort, RelayNic }

/// Something destructive that waits for a yes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pending { DeleteLab(i64, String), Regenerate(&'static str), Import }

#[derive(Clone, Debug)]
pub enum PageMsg {
    Ask(Pending),
    Yes,
    No,
    SilenceFor(u32),
    ToggleAlert(i64, bool),
    Incidents(Vec<(String, Incident)>),
    Analytics(HashMap<i64, HistoryView>),
    Scan,
    Scanned(Result<Vec<Found>, String>),
    AddFound(usize),
    LabField(LabField, String),
    LabMethod(usize),
    SaveLab,
    NewLab,
    DeleteLab(i64),
    Note(String),
    ImportPath(String),
    Import,
    Imported(Result<ImportReport, String>),
    ExportPath(String),
    Export,
    Keys(Result<HashMap<String, String>, String>),
    Regenerate(&'static str),
    ScriptKind(ScriptKind),
    ScriptUser(String),
    ScriptNic(String),
    MakeScript,
    Script(Result<String, String>),
    CopyScript,
    Pause(u32),
}

#[derive(Default)]
pub struct Other {
    pub incidents: Vec<(String, Incident)>,
    pub analytics: HashMap<i64, HistoryView>,
    pub scanning: bool,
    pub found: Vec<Found>,
    pub scan_error: Option<String>,
    pub lab: Homelab,
    pub lab_ports: (String, String),
    pub note: Option<String>,
    pub import_path: String,
    pub export_path: String,
    pub keys: HashMap<String, String>,
    pub script_kind: Option<ScriptKind>,
    pub script_user: String,
    pub script_nic: String,
    pub script: String,
    pub wake_methods: Vec<String>,
    pub pending: Option<Pending>,
}

pub fn wake_method_names() -> Vec<String> { vec!["Automatic".into(), "Direct broadcast".into(), "Through the relay (SSH)".into()] }
fn method_code(i: usize) -> &'static str { match i { 1 => "DIRECT", 2 => "PROXMOX_SSH", _ => "AUTO" } }
fn method_index(s: &str) -> usize { match s { "DIRECT" => 1, "PROXMOX_SSH" => 2, _ => 0 } }

fn now_ms() -> i64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as i64).unwrap_or(0) }
fn home() -> String { std::env::var("HOME").unwrap_or_default() }

impl App {
    /// Called when a page is shown, to fetch what it needs.
    pub fn enter_page(&mut self) -> Task<Message> {
        let Some(c) = self.client.clone() else { return Task::none() };
        let machines = self.machines.clone();
        match self.page {
            crate::pages::Page::Alerts => cosmic::task::future(async move {
                let since = now_ms() - 7 * 86_400_000;
                let mut v = Vec::new();
                for m in &machines { if let Ok(h) = c.history(m.id, since).await { v.extend(h.incidents.into_iter().map(|i| (m.name.clone(), i))); } }
                v.sort_by_key(|(_, i)| std::cmp::Reverse(i.start));
                Message::Page(PageMsg::Incidents(v))
            }),
            crate::pages::Page::Analytics => cosmic::task::future(async move {
                let since = now_ms() - 7 * 86_400_000;
                let mut h = HashMap::new();
                for m in &machines { if let Ok(x) = c.history(m.id, since).await { h.insert(m.id, x); } }
                Message::Page(PageMsg::Analytics(h))
            }),
            crate::pages::Page::Settings | crate::pages::Page::Help => {
                if let Some(l) = self.homelabs.iter().find(|h| h.id == self.active_lab) {
                    self.other.lab = l.clone();
                    self.other.lab_ports = (l.wol_port.to_string(), l.relay_port.to_string());
                }
                if self.other.export_path.is_empty() { self.other.export_path = format!("{}/pulse-backup.json", home()); }
                if self.other.import_path.is_empty() { self.other.import_path = format!("{}/Downloads/pulse-backup.json", home()); }
                if self.other.wake_methods.is_empty() { self.other.wake_methods = wake_method_names(); }
                cosmic::task::future(async move { Message::Page(PageMsg::Keys(c.public_keys().await.map_err(|e| e.to_string()))) })
            }
            crate::pages::Page::Phone => self.update_phone(crate::pages::phone::PhoneMsg::Poll),
            _ => Task::none(),
        }
    }

    pub fn update_page(&mut self, msg: PageMsg) -> Task<Message> {
        let client = self.client.clone();
        let o = &mut self.other;
        match msg {
            PageMsg::Ask(p) => o.pending = Some(p),
            PageMsg::No => o.pending = None,
            PageMsg::Yes => {
                let Some(p) = o.pending.take() else { return Task::none() };
                return self.update_page(match p { Pending::DeleteLab(id, _) => PageMsg::DeleteLab(id), Pending::Regenerate(r) => PageMsg::Regenerate(r), Pending::Import => PageMsg::Import });
            }
            PageMsg::SilenceFor(h) => {
                if let Some(c) = client { return cosmic::task::future(async move { let _ = c.silence_for_hours(h).await; Message::Page(PageMsg::Note(if h == 0 { "Alerts are on".into() } else { format!("Alerts are silenced for {h} hour{}", if h == 1 { "" } else { "s" }) })) }); }
            }
            PageMsg::ToggleAlert(id, on) => {
                if let (Some(c), Some(mut m)) = (client, self.machines.iter().find(|m| m.id == id).cloned()) {
                    m.alert = on;
                    return cosmic::task::future(async move { let _ = c.put_machine(&m).await; Message::StatusChanged });
                }
            }
            PageMsg::Incidents(v) => o.incidents = v,
            PageMsg::Analytics(h) => o.analytics = h,
            PageMsg::Scan => {
                o.scanning = true;
                o.scan_error = None;
                if let Some(c) = client { return cosmic::task::future(async move { Message::Page(PageMsg::Scanned(c.scan().await.map_err(|e| e.to_string()))) }); }
            }
            PageMsg::Scanned(r) => {
                o.scanning = false;
                match r { Ok(f) => o.found = f, Err(e) => o.scan_error = Some(e) }
            }
            PageMsg::AddFound(i) => {
                if let (Some(c), Some(f)) = (client, o.found.get(i).cloned()) {
                    let kind = f.kind();
                    let m = Machine { name: f.name(), host: f.ip.clone(), kind, check_port: kind.default_port(), web_url: kind.default_web_url(&f.ip, kind.default_port()).unwrap_or_default(), ..Machine::default() };
                    return cosmic::task::future(async move { let r = c.put_machine(&m).await; if r.is_ok() { let _ = c.refresh().await; } Message::Page(PageMsg::Note(match r { Ok(_) => format!("Added {}", m.name), Err(e) => e.to_string() })) });
                }
            }
            PageMsg::LabField(f, v) => match f {
                LabField::Name => o.lab.name = v,
                LabField::Broadcast => o.lab.wol_broadcast = v,
                LabField::RelayHost => o.lab.relay_host = v,
                LabField::RelayUser => o.lab.relay_user = v,
                LabField::RelayNic => o.lab.relay_nic = v,
                LabField::WolPort => { o.lab_ports.0 = v.clone(); if let Ok(p) = v.parse() { o.lab.wol_port = p } }
                LabField::RelayPort => { o.lab_ports.1 = v.clone(); if let Ok(p) = v.parse() { o.lab.relay_port = p } }
            },
            PageMsg::LabMethod(i) => o.lab.wake_method = method_code(i).into(),
            PageMsg::SaveLab => {
                if let Some(c) = client {
                    let l = o.lab.clone();
                    return cosmic::task::future(async move { let r = c.put_homelab(&l).await; Message::Page(PageMsg::Note(match r { Ok(_) => "Saved".into(), Err(e) => e.to_string() })) });
                }
            }
            PageMsg::NewLab => {
                if let Some(c) = client { return cosmic::task::future(async move { let r = c.put_homelab(&Homelab { name: "New homelab".into(), ..Homelab::default() }).await; if let Ok(id) = r { let _ = c.set_active_lab(id).await; } Message::Page(PageMsg::Note("Homelab added. Rename it below.".into())) }); }
            }
            PageMsg::DeleteLab(id) => {
                if let Some(c) = client { return cosmic::task::future(async move { let r = c.delete_homelab(id).await; Message::Page(PageMsg::Note(match r { Ok(_) => "Homelab deleted".into(), Err(e) => e.to_string() })) }); }
            }
            PageMsg::Note(n) => { o.note = Some(n); return match self.client.clone() { Some(c) => cosmic::task::future(async move { let _ = c.refresh().await; Message::StatusChanged }), None => Task::none() }; }
            PageMsg::ImportPath(p) => o.import_path = p,
            PageMsg::ExportPath(p) => o.export_path = p,
            PageMsg::Import => {
                if let Some(c) = client {
                    let path = o.import_path.clone();
                    return cosmic::task::future(async move {
                        let r = match std::fs::read_to_string(&path) { Ok(t) => c.import_backup(&t).await.map_err(|e| e.to_string()), Err(e) => Err(format!("{path}: {e}")) };
                        Message::Page(PageMsg::Imported(r))
                    });
                }
            }
            PageMsg::Imported(r) => {
                o.note = Some(match r { Ok(rep) => format!("Imported {} machine(s) and {} homelab(s){}", rep.machines, rep.homelabs, if rep.skipped.is_empty() { String::new() } else { format!("; skipped: {}", rep.skipped.join("; ")) }), Err(e) => e });
                return match self.client.clone() { Some(c) => cosmic::task::future(async move { let _ = c.refresh().await; Message::StatusChanged }), None => Task::none() };
            }
            PageMsg::Export => {
                if let Some(c) = client {
                    let path = o.export_path.clone();
                    return cosmic::task::future(async move {
                        let r = match c.export_backup().await { Ok(t) => std::fs::write(&path, t).map(|_| format!("Saved {path}")).map_err(|e| format!("{path}: {e}")), Err(e) => Err(e.to_string()) };
                        Message::Page(PageMsg::Note(match r { Ok(s) | Err(s) => s }))
                    });
                }
            }
            PageMsg::Keys(r) => if let Ok(k) = r { o.keys = k },
            PageMsg::Regenerate(role) => {
                if let Some(c) = client {
                    return cosmic::task::future(async move {
                        let r = c.regenerate_key(role).await;
                        Message::Page(PageMsg::Note(match r { Ok(_) => format!("New {role} key made. Run the setup scripts again so the machines accept it."), Err(e) => e.to_string() }))
                    });
                }
            }
            PageMsg::ScriptKind(k) => { o.script_kind = Some(k); o.script.clear(); o.script_user = match k { ScriptKind::Relay => "pulsewake", _ => "pulsesleep" }.into(); o.script_nic = "vmbr0".into(); }
            PageMsg::ScriptUser(u) => o.script_user = u,
            PageMsg::ScriptNic(n) => o.script_nic = n,
            PageMsg::MakeScript => {
                if let (Some(c), Some(k)) = (client, o.script_kind) {
                    let (u, n) = (o.script_user.clone(), o.script_nic.clone());
                    return cosmic::task::future(async move { Message::Page(PageMsg::Script(c.setup_script(k, &u, &n).await.map_err(|e| e.to_string()))) });
                }
            }
            PageMsg::Script(r) => match r { Ok(s) => o.script = s, Err(e) => o.note = Some(e) },
            PageMsg::CopyScript => { o.note = Some("Copied. Paste it into a terminal on that machine.".into()); return cosmic::iced::clipboard::write(o.script.clone()); }
            PageMsg::Pause(s) => {
                if let Some(c) = client {
                    return cosmic::task::future(async move { let r = c.pause_dns(Some(s).filter(|s| *s > 0)).await; Message::Page(PageMsg::Note(match r { Ok(v) if v.is_empty() => "No Pi-hole is set up".into(), Ok(v) => v.join(" · "), Err(e) => e.to_string() })) });
                }
            }
        }
        Task::none()
    }
}

/// What the confirm bar asks. Every destructive settings action says what it will cost.
pub fn question(p: &Pending, import_path: &str) -> String {
    match p {
        Pending::DeleteLab(_, name) => format!("Delete the homelab {name}? Its machines, their tokens and history are deleted too. This cannot be undone."),
        Pending::Regenerate(role) => format!("Make a new {role} key? The old one stops working: every machine rejects it until you run its setup script again."),
        Pending::Import => format!("Import {import_path}? Machines with the same id are overwritten."),
    }
}

fn page<'a>(title: &'a str, o: &'a Other, content: Element<'a, Message>) -> Element<'a, Message> {
    let mut col = widget::Column::new().spacing(GAP).padding(PAD).push(widget::text::title1(title));
    if let Some(n) = &o.note { col = col.push(pill(n.clone(), Tone::Accent)); }
    if let Some(p) = &o.pending {
        let tn = Tonal::from_theme(&cosmic::theme::active());
        let q = question(p, &o.import_path);
        col = col.push(widgets::card(widget::Row::new().spacing(8).align_y(Alignment::Center)
            .push(widget::text::body(q).width(Length::Fill))
            .push(widget::button::standard("Cancel").on_press(Message::Page(PageMsg::No)))
            .push(widget::button::destructive("Yes").on_press(Message::Page(PageMsg::Yes))), tn.radius.l).padding(14).width(Length::Fill));
    }
    widget::scrollable(col.push(content)).into()
}

fn section<'a>(tn: &Tonal, title: &'a str, body: impl Into<Element<'a, Message>>) -> Element<'a, Message> {
    widgets::card(widget::Column::new().spacing(10).push(widget::text::title4(title)).push(body), tn.radius.xl).padding(20).width(Length::Fill).into()
}

fn tf<'a>(label: &'a str, value: &str, f: impl Fn(String) -> Message + 'a) -> Element<'a, Message> {
    widget::Column::new().spacing(4).push(widget::text::caption(label)).push(widget::text_input("", value.to_string()).on_input(f)).into()
}

// ---------------------------------------------------------------- alerts
pub fn alerts(app: &App) -> Element<'_, Message> {
    let tn = Tonal::from_theme(&cosmic::theme::active());
    let silence = widget::Row::new().spacing(8)
        .push(widget::button::standard("Silence 1 hour").on_press(Message::Page(PageMsg::SilenceFor(1))))
        .push(widget::button::standard("4 hours").on_press(Message::Page(PageMsg::SilenceFor(4))))
        .push(widget::button::standard("24 hours").on_press(Message::Page(PageMsg::SilenceFor(24))))
        .push(widget::button::text("Turn alerts back on").on_press(Message::Page(PageMsg::SilenceFor(0))));
    let mut list = widget::Column::new().spacing(8);
    for m in &app.machines {
        let up = app.statuses.get(&m.id).map(|s| s.up);
        list = list.push(widget::Row::new().spacing(10).align_y(Alignment::Center)
            .push(dot(10.0, match up { Some(true) => Tone::Ok, Some(false) => Tone::Bad, None => Tone::Neutral }))
            .push(widget::text::body(&m.name).width(Length::Fill))
            .push(widget::toggler(m.alert).on_toggle({ let id = m.id; move |b| Message::Page(PageMsg::ToggleAlert(id, b)) })));
    }
    let mut inc = widget::Column::new().spacing(6);
    if app.other.incidents.is_empty() { inc = inc.push(widget::text::body("No downtime in the last 7 days.")); }
    for (name, i) in app.other.incidents.iter().take(30) {
        let f = |ms| crate::pages::machine::format_time(ms);
        inc = inc.push(widget::text::body(match i.end { Some(e) => format!("{name}: down {} to {}", f(i.start), f(e)), None => format!("{name}: down since {}", f(i.start)) }));
    }
    let body = widget::Column::new().spacing(GAP)
        .push(section(&tn, "Silence", widget::Column::new().spacing(8).push(widget::text::caption("A machine still down when the silence ends alerts on the next check.")).push(silence)))
        .push(section(&tn, "Alert me when these are down", list))
        .push(section(&tn, "Recent incidents", inc));
    page("Alerts", &app.other, body.into())
}

// ---------------------------------------------------------------- analytics
pub fn analytics(app: &App) -> Element<'_, Message> {
    let tn = Tonal::from_theme(&cosmic::theme::active());
    let slowest = app.statuses.values().filter_map(|s| s.latency_ms).max().unwrap_or(1).max(1) as f32;
    let now = now_ms();
    let mut col = widget::Column::new().spacing(GAP);
    for m in &app.machines {
        let h = app.other.analytics.get(&m.id);
        let st = app.statuses.get(&m.id);
        let pct = h.and_then(|h| h.uptime_pct);
        let mut bar = widget::Row::new().spacing(2).height(Length::Fixed(20.0));
        for x in timeline::buckets(h.map(|h| h.checks.as_slice()).unwrap_or(&[]), now - 7 * 86_400_000, now, 56) {
            let tone = match x { Some(true) => Tone::Ok, Some(false) => Tone::Bad, None => Tone::Neutral };
            bar = bar.push(widget::container(widget::Space::new().width(Length::Fill).height(Length::Fill)).width(Length::Fill).height(Length::Fill).class(cosmic::style::Container::custom(move |t| {
                let tn = Tonal::from_theme(t);
                let c = match tone { Tone::Ok => tn.ok, Tone::Bad => tn.bad, _ => cosmic::iced::Color { a: 0.18, ..tn.on_container } };
                widgets::surface_style(c, c, 3.0)
            })));
        }
        let lat = st.and_then(|s| s.latency_ms);
        let resp = widget::Row::new().spacing(8).align_y(Alignment::Center)
            .push(widget::text::caption(lat.map_or("–".into(), |l| format!("{l} ms"))).width(Length::Fixed(60.0)))
            .push(widget::progress_bar::linear::Linear::new().girth(8.0).progress(lat.map_or(0.0, |l| l as f32 / slowest)).width(Length::Fill));
        col = col.push(widgets::card(widget::Column::new().spacing(8)
            .push(widget::Row::new().push(widget::text::heading(&m.name).width(Length::Fill)).push(widget::text::body(pct.map_or("no samples".into(), |p| format!("{p:.1}% up in 7 days")))))
            .push(bar).push(resp), tn.radius.l).padding(16).width(Length::Fill));
    }
    if app.machines.is_empty() { col = col.push(widget::text::body("Add machines first.")); }
    page("Analytics", &app.other, widget::column::with_children(vec![widget::text::caption("Green and red bars are the last 7 days of checks. The blue bar is the response time against the slowest machine.").into(), col.into()]).spacing(GAP).into())
}

// ---------------------------------------------------------------- scan
pub fn scan(app: &App) -> Element<'_, Message> {
    let tn = Tonal::from_theme(&cosmic::theme::active());
    let o = &app.other;
    let mut col = widget::Column::new().spacing(GAP)
        .push(widget::text::body("Looks for devices on your network that answer on common ports (SSH, web, Proxmox, Home Assistant, Jellyfin)."))
        .push(widget::button::suggested(if o.scanning { "Scanning…" } else { "Scan this network" }).on_press_maybe((!o.scanning).then_some(Message::Page(PageMsg::Scan))));
    if let Some(e) = &o.scan_error { col = col.push(widget::text::body(e.clone())); }
    for (i, f) in o.found.iter().enumerate() {
        let have = app.machines.iter().any(|m| m.host == f.ip);
        col = col.push(widgets::card(widget::Row::new().spacing(12).align_y(Alignment::Center)
            .push(widget::Column::new().push(widget::text::heading(f.name())).push(widget::text::caption(format!("{} · {} · ports {}", f.ip, f.kind().label(), f.ports.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(", ")))).width(Length::Fill))
            .push(widget::button::standard(if have { "Added" } else { "Add" }).on_press_maybe((!have).then_some(Message::Page(PageMsg::AddFound(i))))), tn.radius.l).padding(14).width(Length::Fill));
    }
    page("Scan network", o, col.into())
}

// ---------------------------------------------------------------- settings
pub fn settings(app: &App) -> Element<'_, Message> {
    let tn = Tonal::from_theme(&cosmic::theme::active());
    let o = &app.other;
    let mut labs = widget::Column::new().spacing(8);
    for h in &app.homelabs {
        let active = h.id == app.active_lab;
        labs = labs.push(widget::Row::new().spacing(8).align_y(Alignment::Center)
            .push(widget::text::body(format!("{}{}", h.name, if active { " (active)" } else { "" })).width(Length::Fill))
            .push(widget::button::standard("Use").on_press_maybe((!active).then_some(Message::SwitchLab(h.id))))
            .push(widget::button::destructive("Delete").on_press_maybe((app.homelabs.len() > 1).then_some(Message::Page(PageMsg::Ask(Pending::DeleteLab(h.id, h.name.clone())))))));
    }
    labs = labs.push(widget::button::standard("Add homelab").on_press(Message::Page(PageMsg::NewLab)));
    let method = method_index(&o.lab.wake_method);
    let relay = widget::Column::new().spacing(10)
        .push(tf("Name", &o.lab.name, |v| Message::Page(PageMsg::LabField(LabField::Name, v))))
        .push(widget::Column::new().spacing(4).push(widget::text::caption("Wake method")).push(widget::dropdown(&o.wake_methods, Some(method), |i| Message::Page(PageMsg::LabMethod(i)))))
        .push(tf("Broadcast address (blank: automatic)", &o.lab.wol_broadcast, |v| Message::Page(PageMsg::LabField(LabField::Broadcast, v))))
        .push(tf("Wake port", &o.lab_ports.0, |v| Message::Page(PageMsg::LabField(LabField::WolPort, v))))
        .push(tf("Relay address (usually Proxmox)", &o.lab.relay_host, |v| Message::Page(PageMsg::LabField(LabField::RelayHost, v))))
        .push(tf("Relay SSH user", &o.lab.relay_user, |v| Message::Page(PageMsg::LabField(LabField::RelayUser, v))))
        .push(tf("Relay SSH port", &o.lab_ports.1, |v| Message::Page(PageMsg::LabField(LabField::RelayPort, v))))
        .push(tf("Relay network card", &o.lab.relay_nic, |v| Message::Page(PageMsg::LabField(LabField::RelayNic, v))))
        .push(widget::button::suggested("Save").on_press(Message::Page(PageMsg::SaveLab)));
    let backup = widget::Column::new().spacing(10)
        .push(widget::text::caption("Import reads a backup file from the phone app (or from here). Keys and tokens are never in a backup."))
        .push(tf("Import from", &o.import_path, |v| Message::Page(PageMsg::ImportPath(v))))
        .push(widget::button::standard("Import").on_press(Message::Page(PageMsg::Ask(Pending::Import))))
        .push(tf("Export to", &o.export_path, |v| Message::Page(PageMsg::ExportPath(v))))
        .push(widget::button::standard("Export").on_press(Message::Page(PageMsg::Export)));
    let mut keys = widget::Column::new().spacing(8).push(widget::text::caption("This computer's own keys. Each can run exactly one command on a machine, once you run its setup script there."));
    for role in ["wake", "suspend", "stats", "actions"] {
        keys = keys.push(widget::Row::new().spacing(8).align_y(Alignment::Center)
            .push(widget::Column::new().push(widget::text::heading(role)).push(widget::text::caption(o.keys.get(role).cloned().unwrap_or_default())).width(Length::Fill))
            .push(widget::button::standard("Make a new one").on_press(Message::Page(PageMsg::Ask(Pending::Regenerate(match role { "wake" => "wake", "suspend" => "suspend", "stats" => "stats", _ => "actions" }))))));
    }
    let body = widget::Column::new().spacing(GAP)
        .push(section(&tn, "Homelabs", labs))
        .push(section(&tn, "Wake and relay (active homelab)", relay))
        .push(section(&tn, "Backup", backup))
        .push(section(&tn, "Keys", keys))
        .push(section(&tn, "Pi-hole", widget::Row::new().spacing(8)
            .push(widget::button::standard("Pause 5 min").on_press(Message::Page(PageMsg::Pause(300))))
            .push(widget::button::standard("Pause 30 min").on_press(Message::Page(PageMsg::Pause(1800))))
            .push(widget::button::standard("Resume").on_press(Message::Page(PageMsg::Pause(0))))));
    page("Settings", o, body.into())
}

// ---------------------------------------------------------------- help
const GUIDE: &str = "Pulse never stores a password. It makes four keys on this computer (wake, suspend, stats, actions). On each machine every key is locked to one forced command, so a stolen key can only wake PCs, suspend a PC, read its stats, or run an action you wrote on that machine.\n\n1. Each PC: choose “PC setup script” below, copy it, and paste it into a bash terminal on that PC. It asks for your password once (sudo) and is safe to run again.\n2. Wake relay (optional): an always-on Debian or Ubuntu box, usually Proxmox, sends the wake packet when you are away. Run the relay script in its shell, then enter its address in Settings.\n3. Actions: the actions script installs pulse-run; put executable files in /etc/homelab-pulse/actions on the machine. Actions run as root.\n4. Then add the machine here with its address, MAC and SSH user (pulsesleep on a PC, pulsewake on the relay). Turn on Wake on LAN in the BIOS.\n\nThe first time Pulse connects to a machine it remembers its SSH host key. If the key changes, Pulse refuses to connect; use “Forget remembered SSH host key” on the machine's Edit tab if you expected it.";

pub fn help(app: &App) -> Element<'_, Message> {
    let tn = Tonal::from_theme(&cosmic::theme::active());
    let o = &app.other;
    let mut scripts = widget::Row::new().spacing(8);
    for (k, l) in [(ScriptKind::Pc, "PC setup script"), (ScriptKind::Relay, "Relay setup script"), (ScriptKind::Actions, "Actions setup script")] {
        let b = if o.script_kind == Some(k) { widget::button::suggested(l) } else { widget::button::standard(l) };
        scripts = scripts.push(b.on_press(Message::Page(PageMsg::ScriptKind(k))));
    }
    let mut scr = widget::Column::new().spacing(10).push(scripts);
    if let Some(k) = o.script_kind {
        scr = scr.push(tf("User on that machine", &o.script_user, |v| Message::Page(PageMsg::ScriptUser(v))));
        if k == ScriptKind::Relay { scr = scr.push(tf("Network card of the relay", &o.script_nic, |v| Message::Page(PageMsg::ScriptNic(v)))); }
        scr = scr.push(widget::button::suggested("Make the script").on_press(Message::Page(PageMsg::MakeScript)));
        if !o.script.is_empty() {
            scr = scr.push(widget::button::standard("Copy").on_press(Message::Page(PageMsg::CopyScript)))
                .push(widgets::inset(widget::text::monotext(o.script.chars().take(1400).collect::<String>() + if o.script.len() > 1400 { "\n…" } else { "" }), tn.radius.m).padding(12).width(Length::Fill));
        }
    }
    let body = widget::Column::new().spacing(GAP)
        .push(section(&tn, "How it works", widget::text::body(GUIDE)))
        .push(section(&tn, "Setup scripts", scr));
    page("Setup and help", o, body.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_destructive_question_says_what_it_costs() {
        assert!(question(&Pending::DeleteLab(2, "Cabin".into()), "").contains("Cabin") && question(&Pending::DeleteLab(2, "Cabin".into()), "").contains("cannot be undone"));
        assert!(question(&Pending::Regenerate("wake"), "").contains("setup script again"));
        assert!(question(&Pending::Import, "/tmp/b.json").contains("/tmp/b.json"));
    }

    #[test]
    fn wake_method_codes_round_trip() {
        for i in 0..3 { assert_eq!(method_index(method_code(i)), i); }
        assert_eq!(method_index("garbage"), 0);
    }
}

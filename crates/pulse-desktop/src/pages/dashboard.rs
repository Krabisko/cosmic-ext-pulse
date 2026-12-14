use crate::app::{App, Message};
use crate::metrics::{self};
use crate::ui::{GAP, PAD, series_color};
use cosmic::iced::{Alignment, Length};
use cosmic::prelude::*;
use cosmic::widget;
use pulse_core::ipc::MachineStatus;
use pulse_core::model::{Category, Machine};
use pulse_core::stats::rate;
use pulse_ui::donut::{Arc, Donut, arcs};
use pulse_ui::tonal::Tonal;
use pulse_ui::widgets::{self, Tone, dot, inset, pill};
use std::f32::consts::{FRAC_PI_2, TAU};

fn status_line(app: &App, m: &Machine) -> (Tone, String) {
    match app.statuses.get(&m.id) {
        Some(s) if s.up => (Tone::Ok, match (s.latency_ms, s.via_away) { (Some(ms), true) => format!("Up · {ms} ms · away address"), (Some(ms), false) => format!("Up · {ms} ms"), _ => "Up".into() }),
        Some(_) => (Tone::Bad, "Down".into()),
        None => (Tone::Neutral, "Checking…".into()),
    }
}

fn computer_card<'a>(app: &'a App, tn: &Tonal, m: &'a Machine) -> Element<'a, Message> {
    let (tone, text) = status_line(app, m);
    let st = app.statuses.get(&m.id);
    let mut col = widget::Column::new().spacing(10)
        .push(widget::Row::new().spacing(10).align_y(Alignment::Center).push(dot(12.0, tone)).push(widget::text::title4(&m.name)).push(widget::Space::new().width(Length::Fill)).push(pill(text, tone)));
    let specs = if !m.specs.is_empty() { Some(m.specs.clone()) } else { st.and_then(|s| s.stats.as_ref()).and_then(|s| s.specs.clone()) };
    if let Some(sp) = specs { col = col.push(widget::text::caption(sp)); }
    if let Some(stats) = st.and_then(|s| s.stats.as_ref()) { col = col.push(inset(widget::text::body(stats.line()), tn.radius.m).padding([8, 12]).width(Length::Fill)); }
    if let Some(e) = st.and_then(|s| s.error.clone()) {
        let hint = if e.contains("refused the key") { "No stats yet: this machine does not accept Pulse Desktop's key. Run the PC setup script on it (Setup and help).".to_string() } else { format!("No stats: {e}") };
        col = col.push(widget::text::caption(hint));
    }
    if let Some(line) = st.and_then(|s| s.service.clone()) { col = col.push(inset(widget::text::body(line), tn.radius.m).padding([8, 12]).width(Length::Fill)); }
    let up = st.is_some_and(|s| s.up);
    let mut actions = widget::Row::new().spacing(8);
    if m.can_wake() && !up { actions = actions.push(widget::button::suggested("Wake").on_press(Message::Wake(m.id))); }
    if m.can_suspend() && up { actions = actions.push(widget::button::standard("Suspend").on_press(Message::Suspend(m.id))); }
    actions = actions.push(widget::button::standard("Details").on_press(Message::Open(m.id)));
    widgets::card(col.push(actions), tn.radius.xl).padding(20).width(Length::Fill).into()
}

fn tile<'a>(app: &'a App, tn: &Tonal, m: &'a Machine) -> Element<'a, Message> {
    let (tone, text) = status_line(app, m);
    let mut col = widget::Column::new().spacing(6)
        .push(widget::Row::new().spacing(8).align_y(Alignment::Center).push(dot(10.0, tone)).push(widget::text::heading(&m.name)))
        .push(widget::text::caption(text));
    if let Some(line) = app.statuses.get(&m.id).and_then(|s| s.service.clone()) { col = col.push(widget::text::caption(line)); }
    widget::mouse_area(widgets::card(col, tn.radius.l).padding(16).width(Length::Fixed(260.0))).on_press(Message::Open(m.id)).into()
}

fn donut<'a>(tn: &Tonal, arcs: Vec<(Arc, cosmic::iced::Color)>) -> Element<'a, Message> {
    let track = cosmic::iced::Color { a: 0.25, ..tn.on_container };
    cosmic::iced::widget::canvas(Donut { arcs, track, width: 10.0 }).width(Length::Fixed(84.0)).height(Length::Fixed(84.0)).into()
}

fn fmt_pct(v: Option<f64>) -> String { v.map_or("–".into(), |v| format!("{:.0}%", v)) }

/// One metric tile. `up` are the statuses of machines in the active homelab, in dashboard order.
fn metric_tile<'a>(tn: &Tonal, id: &str, up: &[&MachineStatus], ring: f32) -> Element<'a, Message> {
    let (body, value): (Element<'a, Message>, String) = match id {
        "cpu" => {
            let with: Vec<(usize, f64)> = up.iter().enumerate().filter_map(|(i, s)| s.stats.as_ref().map(|st| (i, st.cpu_pct))).collect();
            let n = with.len().max(1) as f32;
            let a: Vec<(Arc, cosmic::iced::Color)> = with.iter().enumerate().map(|(slot, (i, cpu))| {
                let sweep = (slot as f32 + 0.0) / n;
                let slot_sweep = TAU / n;
                (Arc { start: -FRAC_PI_2 + sweep * TAU + 0.05, sweep: (((*cpu as f32 / 100.0) * slot_sweep - 0.1).max(0.0) * ring).min(slot_sweep), tag: *i }, series_color(tn, *i))
            }).collect();
            (donut(tn, a), fmt_pct(metrics::avg_cpu(up)))
        }
        "mem" => {
            let sl = metrics::memory_slices(up);
            let total: u64 = sl.iter().map(|(_, _, t)| *t).sum();
            let a = arcs(&sl.iter().map(|(i, u, _)| (*u as f32, *i)).collect::<Vec<_>>(), total as f32, 0.06);
            let used: u64 = sl.iter().map(|(_, u, _)| *u).sum();
            let col: Vec<(Arc, cosmic::iced::Color)> = a.into_iter().map(|x| (Arc { sweep: (x.sweep * ring).min(TAU), ..x }, series_color(tn, x.tag))).collect();
            (donut(tn, col), if total > 0 { format!("{:.0}%", 100.0 * used as f64 / total as f64) } else { "–".into() })
        }
        "hottest" => (widget::Space::new().into(), metrics::hottest(up).map_or("–".into(), |(n, t)| format!("{t} °C · {n}"))),
        "response" => (widget::Space::new().into(), metrics::avg_response(up).map_or("–".into(), |v| format!("{v:.0} ms"))),
        "down" => (widget::Space::new().into(), rate(metrics::traffic(up).0)),
        _ => (widget::Space::new().into(), rate(metrics::traffic(up).1)),
    };
    let col = widget::Column::new().spacing(6).push(widget::text::caption(metrics::title(id))).push(body).push(widget::text::title3(value));
    widgets::card(col, tn.radius.l).padding(16).width(Length::Fixed(190.0)).into()
}

fn metrics_row<'a>(app: &'a App, tn: &Tonal) -> Element<'a, Message> {
    let list: Vec<&MachineStatus> = app.machines.iter().filter_map(|m| app.statuses.get(&m.id)).collect();
    let mut tiles: Vec<Element<'a, Message>> = Vec::new();
    for id in app.layout.order.iter().filter(|i| app.edit_metrics || !app.layout.hidden.contains(i)) {
        let hidden = app.layout.hidden.contains(id);
        let base = metric_tile(tn, id, &list, app.ring.value.max(0.0));
        if app.edit_metrics {
            let (mut l1, mut l2) = (app.layout.clone(), app.layout.clone());
            l1.shift(id, -1);
            l2.shift(id, 1);
            let mut l3 = app.layout.clone();
            if hidden { l3.show(id) } else { l3.hide(id) }
            let controls = widget::Row::new().spacing(4)
                .push(widget::button::icon(widget::icon::from_name("go-previous-symbolic")).on_press(Message::Layout(l1)))
                .push(widget::button::icon(widget::icon::from_name("go-next-symbolic")).on_press(Message::Layout(l2)))
                .push(widget::button::text(if hidden { "Show" } else { "Hide" }).on_press(Message::Layout(l3)));
            tiles.push(widget::Column::new().spacing(4).push(if hidden { widget::container(base).class(cosmic::style::Container::custom(|_| cosmic::iced::widget::container::Style { ..Default::default() })).into() } else { base }).push(controls).into());
        } else {
            tiles.push(base);
        }
    }
    widget::flex_row(tiles).row_spacing(GAP).column_spacing(GAP).into()
}

fn matches(app: &App, m: &Machine) -> bool {
    let q = app.search.trim().to_lowercase();
    if q.is_empty() { return true; }
    let svc = app.statuses.get(&m.id).and_then(|s| s.service.clone()).unwrap_or_default();
    [&m.name, &m.host, &m.specs, &svc].iter().any(|f| f.to_lowercase().contains(&q))
}

pub fn view(app: &App) -> Element<'_, Message> {
    let tn = Tonal::from_theme(&cosmic::theme::active());
    let lab = app.homelabs.iter().find(|h| h.id == app.active_lab).map(|h| h.name.as_str()).unwrap_or("Homelab");
    let mut header = widget::Row::new().spacing(8).align_y(Alignment::Center)
        .push(widget::text::title1(lab.to_string()))
        .push(widget::Space::new().width(Length::Fill));
    if app.homelabs.len() > 1 {
        for h in app.homelabs.iter().filter(|h| h.id != app.active_lab) { header = header.push(widget::button::standard(format!("Switch to {}", h.name)).on_press(Message::SwitchLab(h.id))); }
    }
    header = header
        .push(widget::button::icon(widget::icon::from_name(if app.tree_view { "view-grid-symbolic" } else { "view-list-symbolic" })).on_press(Message::ToggleTree))
        .push(widget::button::icon(widget::icon::from_name("document-edit-symbolic")).on_press(Message::ToggleEditMetrics))
        .push(widget::button::icon(widget::icon::from_name("view-refresh-symbolic")).on_press(Message::Refresh));
    let mut col = widget::Column::new().spacing(GAP).padding(PAD).push(header).push(metrics_row(app, &tn));
    if app.machines.len() > 4 {
        col = col.push(widget::search_input("Search machines", &app.search).on_input(Message::Search).on_clear(Message::Search(String::new())));
    }
    if app.machines.is_empty() {
        col = col.push(widgets::card(widget::Column::new().spacing(8).push(widget::text::title3("No machines yet")).push(widget::text::body("Add one in Settings, scan the network, or import your phone's backup.")), tn.radius.xl).padding(24).width(Length::Fill));
    }
    let shown: Vec<&Machine> = app.machines.iter().filter(|m| matches(app, m)).collect();
    if app.tree_view {
        // Hosts first; each shows the machines that run on it.
        for h in shown.iter().filter(|m| m.parent_id.is_none_or(|p| !shown.iter().any(|x| x.id == p))) {
            let kids: Vec<&&Machine> = shown.iter().filter(|m| m.parent_id == Some(h.id)).collect();
            col = col.push(if h.kind.category() == Category::Computer { computer_card(app, &tn, h) } else { tile(app, &tn, h) });
            if !kids.is_empty() {
                col = col.push(widget::Row::new().padding([0, 0, 0, 32]).push(widget::flex_row(kids.into_iter().map(|m| tile(app, &tn, m)).collect()).row_spacing(GAP).column_spacing(GAP)));
            }
        }
    } else {
        for (cat, title) in [(Category::Computer, "Computers"), (Category::Node, "Nodes"), (Category::Server, "Servers"), (Category::Virtual, "VMs and containers"), (Category::Network, "Network")] {
            let items: Vec<&Machine> = shown.iter().copied().filter(|m| m.kind.category() == cat).collect();
            if items.is_empty() { continue; }
            col = col.push(widget::text::title3(title));
            if cat == Category::Computer {
                for m in items { col = col.push(computer_card(app, &tn, m)); }
            } else {
                col = col.push(widget::flex_row(items.into_iter().map(|m| tile(app, &tn, m)).collect()).row_spacing(GAP).column_spacing(GAP));
            }
        }
    }
    widget::scrollable(col).into()
}

use crate::app::{App, Message};
use crate::ui::{GAP, PAD};
use cosmic::iced::Length;
use cosmic::prelude::*;
use cosmic::widget;
use pulse_core::model::{Category, Machine};
use pulse_ui::tonal::Tonal;
use pulse_ui::widgets::{self, Tone, dot, inset, pill};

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
        .push(widget::Row::new().spacing(10).align_y(cosmic::iced::Alignment::Center).push(dot(12.0, tone)).push(widget::text::title4(&m.name)).push(widget::Space::new().width(Length::Fill)).push(pill(text, tone)));
    let specs = if !m.specs.is_empty() { Some(m.specs.clone()) } else { st.and_then(|s| s.stats.as_ref()).and_then(|s| s.specs.clone()) };
    if let Some(sp) = specs { col = col.push(widget::text::caption(sp)); }
    if let Some(stats) = st.and_then(|s| s.stats.as_ref()) { col = col.push(inset(widget::text::body(stats.line()), tn.radius.m).padding([8, 12]).width(Length::Fill)); }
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
        .push(widget::Row::new().spacing(8).align_y(cosmic::iced::Alignment::Center).push(dot(10.0, tone)).push(widget::text::heading(&m.name)))
        .push(widget::text::caption(text));
    if let Some(line) = app.statuses.get(&m.id).and_then(|s| s.service.clone()) { col = col.push(widget::text::caption(line)); }
    widget::mouse_area(widgets::card(col, tn.radius.l).padding(16).width(Length::Fixed(260.0))).on_press(Message::Open(m.id)).into()
}

pub fn view(app: &App) -> Element<'_, Message> {
    let tn = Tonal::from_theme(&cosmic::theme::active());
    let lab = app.homelabs.iter().find(|h| h.id == app.active_lab).map(|h| h.name.as_str()).unwrap_or("Homelab");
    let header = widget::Row::new().align_y(cosmic::iced::Alignment::Center)
        .push(widget::text::title1(lab.to_string()))
        .push(widget::Space::new().width(Length::Fill))
        .push(widget::button::standard("Refresh").on_press(Message::Refresh));
    let mut col = widget::Column::new().spacing(GAP).padding(PAD).push(header);
    if app.machines.is_empty() {
        col = col.push(widgets::card(widget::Column::new().spacing(8).push(widget::text::title3("No machines yet")).push(widget::text::body("Add one in Settings, scan the network, or import your phone's backup.")), tn.radius.xl).padding(24).width(Length::Fill));
    }
    for (cat, title) in [(Category::Computer, "Computers"), (Category::Node, "Nodes"), (Category::Server, "Servers"), (Category::Virtual, "VMs and containers"), (Category::Network, "Network")] {
        let items: Vec<&Machine> = app.machines.iter().filter(|m| m.kind.category() == cat).collect();
        if items.is_empty() { continue; }
        col = col.push(widget::text::title3(title));
        if cat == Category::Computer {
            for m in items { col = col.push(computer_card(app, &tn, m)); }
        } else {
            col = col.push(widget::flex_row(items.into_iter().map(|m| tile(app, &tn, m)).collect()).row_spacing(GAP).column_spacing(GAP));
        }
    }
    widget::scrollable(col).into()
}

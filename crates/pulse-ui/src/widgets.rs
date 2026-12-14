//! Small styled building blocks (cards, tiles, pills, dots) drawn from `Tonal`, so everything follows the COSMIC theme.
use crate::tonal::Tonal;
use cosmic::iced::widget::container;
use cosmic::iced::{Background, Border, Color, Length, Shadow};
use cosmic::widget;
use cosmic::Element;

/// How a pill or dot should read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Tone { Neutral, Accent, Ok, Warn, Bad }

pub fn tone_colors(tn: &Tonal, tone: Tone) -> (Color, Color) {
    match tone {
        Tone::Neutral => (tn.container_high, tn.on_container_high),
        Tone::Accent => (tn.accent_container, tn.on_accent_container),
        Tone::Ok => (Color { a: 0.22, ..tn.ok }, tn.on_container),
        Tone::Warn => (Color { a: 0.22, ..tn.warn }, tn.on_container),
        Tone::Bad => (Color { a: 0.22, ..tn.bad }, tn.on_container),
    }
}

pub fn dot_color(tn: &Tonal, tone: Tone) -> Color {
    match tone { Tone::Neutral => tn.on_container_high, Tone::Accent => tn.accent, Tone::Ok => tn.ok, Tone::Warn => tn.warn, Tone::Bad => tn.bad }
}

/// A rounded surface. `fg` becomes the default text and icon colour inside.
pub fn surface_style(bg: Color, fg: Color, radius: f32) -> container::Style {
    container::Style {
        icon_color: Some(fg),
        text_color: Some(fg),
        background: Some(Background::Color(bg)),
        border: Border { radius: radius.into(), width: 0.0, color: Color::TRANSPARENT },
        shadow: Shadow::default(),
        snap: false,
    }
}

/// Big expressive card on the window surface.
pub fn card<'a, M: 'a>(content: impl Into<Element<'a, M>>, radius: f32) -> widget::Container<'a, M, cosmic::Theme, cosmic::Renderer> {
    widget::container(content).class(cosmic::style::Container::custom(move |t| {
        let tn = Tonal::from_theme(t);
        surface_style(tn.container, tn.on_container, radius)
    }))
}

/// A tonal block inside a card (stats, service line).
pub fn inset<'a, M: 'a>(content: impl Into<Element<'a, M>>, radius: f32) -> widget::Container<'a, M, cosmic::Theme, cosmic::Renderer> {
    widget::container(content).class(cosmic::style::Container::custom(move |t| {
        let tn = Tonal::from_theme(t);
        surface_style(tn.container_high, tn.on_container_high, radius)
    }))
}

/// A coloured capsule with text.
pub fn pill<'a, M: 'a>(text: impl Into<String>, tone: Tone) -> widget::Container<'a, M, cosmic::Theme, cosmic::Renderer> {
    widget::container(widget::text::caption(text.into())).padding([2, 10]).class(cosmic::style::Container::custom(move |t| {
        let tn = Tonal::from_theme(t);
        let (bg, fg) = tone_colors(&tn, tone);
        surface_style(bg, fg, tn.radius.pill)
    }))
}

/// A small filled circle.
pub fn dot<'a, M: 'a>(size: f32, tone: Tone) -> widget::Container<'a, M, cosmic::Theme, cosmic::Renderer> {
    widget::container(widget::Space::new().width(Length::Fixed(size)).height(Length::Fixed(size))).class(cosmic::style::Container::custom(move |t| {
        let tn = Tonal::from_theme(t);
        surface_style(dot_color(&tn, tone), Color::TRANSPARENT, size / 2.0)
    }))
}

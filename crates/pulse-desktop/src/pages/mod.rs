pub mod dashboard;
pub mod machine;
pub mod other;
pub mod shell;

use crate::app::Message;
use cosmic::prelude::*;
use cosmic::widget;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Page { Dashboard, Alerts, Analytics, Scan, Settings, Help, Machine(i64) }

pub fn error_view(e: &str) -> Element<'_, Message> {
    widget::container(widget::Column::new().spacing(12).push(widget::text::title3("Pulse could not start")).push(widget::text::body(e.to_string())).push(widget::button::suggested("Try again").on_press(Message::Refresh)))
        .center(cosmic::iced::Length::Fill).into()
}

pub fn placeholder(p: &Page) -> Element<'_, Message> {
    widget::container(widget::text::title3(format!("{p:?} is coming next"))).center(cosmic::iced::Length::Fill).into()
}

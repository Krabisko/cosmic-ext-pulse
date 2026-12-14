mod app;
mod conn;
mod metrics;
mod pages;
mod timeline;
mod ui;

use cosmic::app::Settings;
use cosmic::iced::Size;

fn main() -> cosmic::iced::Result {
    let mut settings = Settings::default().size(Size::new(1280., 820.));
    // PULSE_OPAQUE=1 draws an opaque window, for screenshots that must not show what is behind the window.
    if std::env::var_os("PULSE_OPAQUE").is_some() { settings = settings.transparent(false); }
    cosmic::app::run::<app::App>(settings, ())
}

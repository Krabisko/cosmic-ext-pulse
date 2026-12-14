//! Spike A (throwaway): themed, translucent window.
use cosmic::app::{Core, Settings, Task};
use cosmic::iced::Size;
use cosmic::prelude::*;
use cosmic::widget;

struct App {
    core: Core,
}

#[derive(Clone, Debug)]
enum Msg {}

impl cosmic::Application for App {
    type Executor = cosmic::executor::Default;
    type Flags = ();
    type Message = Msg;
    const APP_ID: &'static str = "com.krabisko.PulseDesktop";

    fn core(&self) -> &Core {
        &self.core
    }
    fn core_mut(&mut self) -> &mut Core {
        &mut self.core
    }
    fn init(core: Core, _: ()) -> (Self, Task<Msg>) {
        (App { core }, Task::none())
    }
    fn view(&self) -> Element<'_, Msg> {
        let t = cosmic::theme::active();
        let c = t.cosmic();
        let info = format!(
            "dark={} accent={:?} radius_m={:?} frosted_windows={} bg_alpha={}",
            c.is_dark,
            c.accent_color(),
            c.corner_radii.radius_m,
            c.frosted_windows,
            c.background(true).base.alpha
        );
        eprintln!("{info}");
        widget::container(widget::text::body(info)).padding(24).into()
    }
}

fn main() -> cosmic::iced::Result {
    cosmic::app::run::<App>(Settings::default().size(Size::new(900., 500.)), ())
}

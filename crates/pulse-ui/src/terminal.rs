//! A terminal screen as a canvas: draws a `TermBuffer`, turns key presses into bytes and wheel turns into scrolling.
use crate::term_buffer::{TermBuffer, TermColor};
use crate::term_keys::encode;
use crate::tonal::Tonal;
use cosmic::iced::keyboard::{self, Key};
use cosmic::iced::widget::canvas::{self, Action, Frame, Geometry, Path, Text};
use cosmic::iced::{Color, Event, Pixels, Point, Rectangle, Size, mouse};

pub const FONT_PX: f32 = 14.0;
pub const CELL_W: f32 = 8.4;
pub const CELL_H: f32 = 18.0;

/// Columns and rows that fit a pixel area.
pub fn grid_for(width: f32, height: f32) -> (usize, usize) {
    (((width / CELL_W).floor() as usize).max(20), ((height / CELL_H).floor() as usize).max(5))
}

/// The 16 ANSI colours, then the 6x6x6 cube and the grey ramp, as in xterm.
pub fn palette(tn: &Tonal, c: TermColor, is_bg: bool) -> Color {
    const ANSI: [(u8, u8, u8); 16] = [
        (0x1d, 0x1f, 0x21), (0xcc, 0x66, 0x66), (0xb5, 0xbd, 0x68), (0xf0, 0xc6, 0x74), (0x81, 0xa2, 0xbe), (0xb2, 0x94, 0xbb), (0x8a, 0xbe, 0xb7), (0xc5, 0xc8, 0xc6),
        (0x66, 0x69, 0x6b), (0xd5, 0x4e, 0x53), (0xb9, 0xca, 0x4a), (0xe7, 0xc5, 0x47), (0x7a, 0xa6, 0xda), (0xc3, 0x97, 0xd8), (0x70, 0xc0, 0xb1), (0xea, 0xea, 0xea),
    ];
    let rgb = |r: u8, g: u8, b: u8| Color::from_rgb8(r, g, b);
    match c {
        TermColor::Default => if is_bg { Color::TRANSPARENT } else { tn.on_surface },
        TermColor::Rgb(r, g, b) => rgb(r, g, b),
        TermColor::Indexed(i) if i < 16 => { let (r, g, b) = ANSI[i as usize]; rgb(r, g, b) }
        TermColor::Indexed(i) if i < 232 => {
            let n = i - 16;
            let lv = |v: u8| if v == 0 { 0 } else { 55 + v * 40 };
            rgb(lv(n / 36), lv((n / 6) % 6), lv(n % 6))
        }
        TermColor::Indexed(i) => { let v = 8 + (i - 232) * 10; rgb(v, v, v) }
    }
}

pub struct TerminalView<'a, M> {
    pub buffer: &'a TermBuffer,
    pub tonal: Tonal,
    pub on_input: Box<dyn Fn(Vec<u8>) -> M + 'a>,
    pub on_scroll: Box<dyn Fn(i32) -> M + 'a>,
    pub on_paste: M,
    pub on_resize: Box<dyn Fn(usize, usize) -> M + 'a>,
    pub focused: bool,
}

impl<M: Clone> canvas::Program<M, cosmic::Theme> for TerminalView<'_, M> {
    type State = ();

    fn update(&self, _: &mut (), event: &Event, bounds: Rectangle, cursor: mouse::Cursor) -> Option<Action<M>> {
        match event {
            Event::Window(cosmic::iced::window::Event::RedrawRequested(_)) => {
                let (c, r) = grid_for(bounds.width, bounds.height);
                (c != self.buffer.columns() || r != self.buffer.lines()).then(|| Action::publish((self.on_resize)(c, r)))
            }
            Event::Keyboard(keyboard::Event::KeyPressed { key, modifiers, text, .. }) if self.focused => {
                if modifiers.control() && modifiers.shift() {
                    if let Key::Character(c) = key && c.eq_ignore_ascii_case("v") { return Some(Action::publish(self.on_paste.clone()).and_capture()); }
                }
                let bytes = encode(key, *modifiers, text.as_deref())?;
                Some(Action::publish((self.on_input)(bytes)).and_capture())
            }
            Event::Mouse(mouse::Event::WheelScrolled { delta }) if cursor.is_over(bounds) => {
                let lines = match delta { mouse::ScrollDelta::Lines { y, .. } => (*y * 3.0) as i32, mouse::ScrollDelta::Pixels { y, .. } => (*y / CELL_H) as i32 };
                (lines != 0).then(|| Action::publish((self.on_scroll)(lines)).and_capture())
            }
            _ => None,
        }
    }

    fn draw(&self, _: &(), renderer: &cosmic::Renderer, _: &cosmic::Theme, bounds: Rectangle, _: mouse::Cursor) -> Vec<Geometry> {
        let mut f = Frame::new(renderer, bounds.size());
        let tn = &self.tonal;
        let (rows, cols) = (self.buffer.lines().min((bounds.height / CELL_H) as usize), self.buffer.columns().min((bounds.width / CELL_W) as usize));
        for line in 0..rows {
            let y = line as f32 * CELL_H;
            let mut run = String::new();
            let mut run_start = 0usize;
            let mut run_fg = tn.on_surface;
            let mut flush = |f: &mut Frame, run: &mut String, start: usize, fg: Color| {
                if !run.trim().is_empty() {
                    f.fill_text(Text { content: std::mem::take(run), position: Point::new(start as f32 * CELL_W, y + 1.0), color: fg, size: Pixels(FONT_PX), font: cosmic::font::mono(), ..Text::default() });
                }
                run.clear();
            };
            for col in 0..cols {
                let c = self.buffer.cell(line, col);
                let (mut fg, mut bg) = (palette(tn, c.fg, false), palette(tn, c.bg, true));
                if c.inverse {
                    let (nf, nb) = (if c.bg == TermColor::Default { tn.surface } else { bg }, if c.fg == TermColor::Default { tn.on_surface } else { fg });
                    (fg, bg) = (Color { a: 1.0, ..nf }, nb);
                }
                if bg.a > 0.0 { f.fill_rectangle(Point::new(col as f32 * CELL_W, y), Size::new(CELL_W + 0.5, CELL_H), bg); }
                if c.underline { f.fill_rectangle(Point::new(col as f32 * CELL_W, y + CELL_H - 2.0), Size::new(CELL_W, 1.0), fg); }
                if run.is_empty() { run_start = col; run_fg = fg; }
                if fg != run_fg { flush(&mut f, &mut run, run_start, run_fg); run_start = col; run_fg = fg; }
                run.push(if c.ch == '\0' { ' ' } else { c.ch });
            }
            flush(&mut f, &mut run, run_start, run_fg);
        }
        if self.buffer.scrolled() == 0 {
            let (cl, cc) = self.buffer.cursor();
            f.fill(&Path::rectangle(Point::new(cc as f32 * CELL_W, cl as f32 * CELL_H), Size::new(CELL_W, CELL_H)), Color { a: if self.focused { 0.7 } else { 0.3 }, ..tn.accent });
        }
        vec![f.into_geometry()]
    }
}

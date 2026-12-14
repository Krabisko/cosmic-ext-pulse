//! A terminal screen fed with raw bytes (from SSH, not a local PTY).
use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::{Color, NamedColor, Processor};
use alacritty_terminal::grid::Scroll;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TermColor { Default, Indexed(u8), Rgb(u8, u8, u8) }

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cell { pub ch: char, pub fg: TermColor, pub bg: TermColor, pub bold: bool, pub italic: bool, pub underline: bool, pub inverse: bool }

fn map_color(c: Color, is_bg: bool) -> TermColor {
    match c {
        Color::Spec(rgb) => TermColor::Rgb(rgb.r, rgb.g, rgb.b),
        Color::Indexed(i) => TermColor::Indexed(i),
        Color::Named(n) => match n {
            NamedColor::Foreground | NamedColor::BrightForeground | NamedColor::DimForeground if !is_bg => TermColor::Default,
            NamedColor::Background if is_bg => TermColor::Default,
            NamedColor::Black | NamedColor::DimBlack => TermColor::Indexed(0),
            NamedColor::Red | NamedColor::DimRed => TermColor::Indexed(1),
            NamedColor::Green | NamedColor::DimGreen => TermColor::Indexed(2),
            NamedColor::Yellow | NamedColor::DimYellow => TermColor::Indexed(3),
            NamedColor::Blue | NamedColor::DimBlue => TermColor::Indexed(4),
            NamedColor::Magenta | NamedColor::DimMagenta => TermColor::Indexed(5),
            NamedColor::Cyan | NamedColor::DimCyan => TermColor::Indexed(6),
            NamedColor::White | NamedColor::DimWhite => TermColor::Indexed(7),
            NamedColor::BrightBlack => TermColor::Indexed(8),
            NamedColor::BrightRed => TermColor::Indexed(9),
            NamedColor::BrightGreen => TermColor::Indexed(10),
            NamedColor::BrightYellow => TermColor::Indexed(11),
            NamedColor::BrightBlue => TermColor::Indexed(12),
            NamedColor::BrightMagenta => TermColor::Indexed(13),
            NamedColor::BrightCyan => TermColor::Indexed(14),
            NamedColor::BrightWhite => TermColor::Indexed(15),
            _ => TermColor::Default,
        },
    }
}

struct Size {
    cols: usize,
    lines: usize,
}

impl Dimensions for Size {
    fn total_lines(&self) -> usize {
        self.lines
    }
    fn screen_lines(&self) -> usize {
        self.lines
    }
    fn columns(&self) -> usize {
        self.cols
    }
}

pub struct TermBuffer {
    term: Term<VoidListener>,
    parser: Processor,
}

impl TermBuffer {
    pub fn new(cols: usize, lines: usize) -> Self {
        let term = Term::new(Config::default(), &Size { cols, lines }, VoidListener);
        Self { term, parser: Processor::new() }
    }

    pub fn feed(&mut self, bytes: &[u8]) {
        self.term.scroll_display(Scroll::Bottom);
        self.parser.advance(&mut self.term, bytes);
    }

    pub fn resize(&mut self, cols: usize, lines: usize) {
        self.term.resize(Size { cols, lines });
    }

    pub fn columns(&self) -> usize {
        self.term.columns()
    }

    pub fn lines(&self) -> usize { self.term.screen_lines() }

    /// One cell of the visible screen (scrollback included when scrolled up).
    pub fn cell(&self, line: usize, col: usize) -> Cell {
        let off = self.term.grid().display_offset() as i32;
        let c = &self.term.grid()[Point::new(Line(line as i32 - off), Column(col))];
        Cell {
            ch: c.c, fg: map_color(c.fg, false), bg: map_color(c.bg, true),
            bold: c.flags.contains(Flags::BOLD), italic: c.flags.contains(Flags::ITALIC),
            underline: c.flags.intersects(Flags::UNDERLINE | Flags::DOUBLE_UNDERLINE), inverse: c.flags.contains(Flags::INVERSE),
        }
    }

    /// `(line, column)` of the cursor on the visible screen.
    pub fn cursor(&self) -> (usize, usize) {
        let p = self.term.grid().cursor.point;
        (p.line.0.max(0) as usize, p.column.0)
    }

    /// Positive scrolls back into history, negative forward.
    pub fn scroll(&mut self, lines: i32) { self.term.scroll_display(Scroll::Delta(lines)); }
    pub fn scrolled(&self) -> usize { self.term.grid().display_offset() }

    /// Text of one screen line with trailing blanks trimmed.
    pub fn line_text(&self, line: usize) -> String {
        let grid = self.term.grid();
        let off = grid.display_offset() as i32;
        let s: String = (0..grid.columns())
            .map(|c| grid[Point::new(Line(line as i32 - off), Column(c))].c)
            .collect();
        s.trim_end().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bytes_fed_in_appear_on_the_grid_with_cursor_movement() {
        let mut t = TermBuffer::new(20, 4);
        t.feed(b"hello\r\nworld");
        assert_eq!(t.line_text(0), "hello");
        assert_eq!(t.line_text(1), "world");
    }

    #[test]
    fn ansi_clear_and_carriage_return_overwrite() {
        let mut t = TermBuffer::new(20, 4);
        t.feed(b"abcdef\rXY");
        assert_eq!(t.line_text(0), "XYcdef");
        t.feed(b"\x1b[2J\x1b[Hnew");
        assert_eq!(t.line_text(0), "new");
    }

    #[test]
    fn cells_carry_colours_bold_and_the_cursor_follows_the_text() {
        let mut t = TermBuffer::new(20, 4);
        t.feed(b"\x1b[1;31mX\x1b[0mab");
        let c = t.cell(0, 0);
        assert_eq!((c.ch, c.fg, c.bold), ('X', TermColor::Indexed(1), true));
        let d = t.cell(0, 1);
        assert_eq!((d.ch, d.fg, d.bold), ('a', TermColor::Default, false));
        assert_eq!(t.cursor(), (0, 3));
        t.feed(b"\x1b[38;2;10;20;30mR");
        assert_eq!(t.cell(0, 3).fg, TermColor::Rgb(10, 20, 30));
    }

    #[test]
    fn scrolling_back_shows_older_lines_and_new_output_returns_to_the_bottom() {
        let mut t = TermBuffer::new(10, 3);
        for i in 0..20 { t.feed(format!("line{i}\r\n").as_bytes()); }
        assert_eq!(t.line_text(0), "line18");
        t.scroll(5);
        assert_eq!(t.line_text(0), "line13");
        t.scroll(-100);
        assert_eq!(t.line_text(0), "line18");
        t.scroll(5);
        t.feed(b"x");
        assert_eq!(t.scrolled(), 0, "output snaps back to the bottom");
    }

    #[test]
    fn resize_keeps_content_and_changes_columns() {
        let mut t = TermBuffer::new(20, 4);
        t.feed(b"keep");
        t.resize(40, 10);
        assert_eq!(t.columns(), 40);
        assert_eq!(t.line_text(0), "keep");
    }
}

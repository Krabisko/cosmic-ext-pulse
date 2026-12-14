//! A terminal screen fed with raw bytes (from SSH, not a local PTY).
use alacritty_terminal::event::VoidListener;
use alacritty_terminal::grid::Dimensions;
use alacritty_terminal::index::{Column, Line, Point};
use alacritty_terminal::term::{Config, Term};
use alacritty_terminal::vte::ansi::Processor;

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
        self.parser.advance(&mut self.term, bytes);
    }

    pub fn resize(&mut self, cols: usize, lines: usize) {
        self.term.resize(Size { cols, lines });
    }

    pub fn columns(&self) -> usize {
        self.term.columns()
    }

    /// Text of one screen line with trailing blanks trimmed.
    pub fn line_text(&self, line: usize) -> String {
        let grid = self.term.grid();
        let s: String = (0..grid.columns())
            .map(|c| grid[Point::new(Line(line as i32), Column(c))].c)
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
    fn resize_keeps_content_and_changes_columns() {
        let mut t = TermBuffer::new(20, 4);
        t.feed(b"keep");
        t.resize(40, 10);
        assert_eq!(t.columns(), 40);
        assert_eq!(t.line_text(0), "keep");
    }
}

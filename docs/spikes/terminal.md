# Spike C: terminal

- `alacritty_terminal 0.26.0` + its re-exported `vte`. SSH has no local PTY, so bytes from the SSH channel go straight into `Term` via `vte::ansi::Processor::advance`. `pulse_ui::term_buffer::TermBuffer` wraps this: `feed(&[u8])`, `resize(cols, lines)`, `line_text(n)`. Tested: newline cursor movement, `\r` overwrite, `ESC[2J`, resize.
- Rendering: custom iced widget drawing the grid cells (colors from COSMIC theme) is the next step (Task 17). No `cosmic-term` checkout is cached; write a minimal widget (own cell renderer + key encoder), not a copy of cosmic-term.

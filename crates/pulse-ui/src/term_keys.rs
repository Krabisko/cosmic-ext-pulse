//! Keyboard input to the bytes a terminal program expects (xterm style).
use cosmic::iced::keyboard::{Key, Modifiers, key::Named};

fn csi(final_byte: char, mods: Modifiers) -> Vec<u8> {
    let m = 1 + mods.shift() as u8 + 2 * mods.alt() as u8 + 4 * mods.control() as u8;
    if m == 1 { format!("\x1b[{final_byte}").into_bytes() } else { format!("\x1b[1;{m}{final_byte}").into_bytes() }
}

fn tilde(n: u8, mods: Modifiers) -> Vec<u8> {
    let m = 1 + mods.shift() as u8 + 2 * mods.alt() as u8 + 4 * mods.control() as u8;
    if m == 1 { format!("\x1b[{n}~").into_bytes() } else { format!("\x1b[{n};{m}~").into_bytes() }
}

/// `None` for keys that send nothing (modifiers alone).
pub fn encode(key: &Key, mods: Modifiers, text: Option<&str>) -> Option<Vec<u8>> {
    match key {
        Key::Named(n) => Some(match n {
            Named::Enter => b"\r".to_vec(),
            Named::Backspace => vec![0x7f],
            Named::Tab if mods.shift() => b"\x1b[Z".to_vec(),
            Named::Tab => b"\t".to_vec(),
            Named::Escape => vec![0x1b],
            Named::ArrowUp => csi('A', mods),
            Named::ArrowDown => csi('B', mods),
            Named::ArrowRight => csi('C', mods),
            Named::ArrowLeft => csi('D', mods),
            Named::Home => csi('H', mods),
            Named::End => csi('F', mods),
            Named::Insert => tilde(2, mods),
            Named::Delete => tilde(3, mods),
            Named::PageUp => tilde(5, mods),
            Named::PageDown => tilde(6, mods),
            Named::F1 => b"\x1bOP".to_vec(),
            Named::F2 => b"\x1bOQ".to_vec(),
            Named::F3 => b"\x1bOR".to_vec(),
            Named::F4 => b"\x1bOS".to_vec(),
            Named::F5 => tilde(15, mods),
            Named::F6 => tilde(17, mods),
            Named::F7 => tilde(18, mods),
            Named::F8 => tilde(19, mods),
            Named::F9 => tilde(20, mods),
            Named::F10 => tilde(21, mods),
            Named::F11 => tilde(23, mods),
            Named::F12 => tilde(24, mods),
            _ => return None,
        }),
        Key::Character(c) => {
            let ch = c.chars().next()?;
            if mods.control() && ch.is_ascii() {
                let b = ch.to_ascii_lowercase() as u8;
                let code = match b { b'a'..=b'z' => b - b'a' + 1, b'[' => 27, b'\\' => 28, b']' => 29, b'^' => 30, b'_' => 31, b' ' | b'@' => 0, _ => return text.map(|t| t.as_bytes().to_vec()) };
                return Some(if mods.alt() { vec![27, code] } else { vec![code] });
            }
            let body = text.filter(|t| !t.is_empty()).unwrap_or(c.as_str());
            let mut out = Vec::new();
            if mods.alt() { out.push(27); }
            out.extend_from_slice(body.as_bytes());
            Some(out)
        }
        Key::Unidentified => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use cosmic::iced::keyboard::{Key, Modifiers, key::Named};

    fn enc(k: Key, m: Modifiers, text: Option<&str>) -> Option<Vec<u8>> { encode(&k, m, text) }
    fn ch(s: &str) -> Key { Key::Character(s.into()) }

    #[test]
    fn plain_text_is_sent_as_typed_including_unicode() {
        assert_eq!(enc(ch("a"), Modifiers::empty(), Some("a")), Some(b"a".to_vec()));
        assert_eq!(enc(ch("é"), Modifiers::empty(), Some("é")), Some("é".as_bytes().to_vec()));
        assert_eq!(enc(ch("A"), Modifiers::SHIFT, Some("A")), Some(b"A".to_vec()));
    }

    #[test]
    fn control_letters_become_control_codes_and_alt_prefixes_escape() {
        assert_eq!(enc(ch("c"), Modifiers::CTRL, Some("c")), Some(vec![3]));
        assert_eq!(enc(ch("d"), Modifiers::CTRL, None), Some(vec![4]));
        assert_eq!(enc(ch("z"), Modifiers::CTRL, None), Some(vec![26]));
        assert_eq!(enc(ch("["), Modifiers::CTRL, None), Some(vec![27]));
        assert_eq!(enc(ch("b"), Modifiers::ALT, Some("b")), Some(b"\x1bb".to_vec()));
    }

    #[test]
    fn named_keys_use_the_usual_xterm_sequences() {
        let n = |k| enc(Key::Named(k), Modifiers::empty(), None);
        assert_eq!(n(Named::Enter), Some(b"\r".to_vec()));
        assert_eq!(n(Named::Backspace), Some(vec![0x7f]));
        assert_eq!(n(Named::Tab), Some(b"\t".to_vec()));
        assert_eq!(n(Named::Escape), Some(vec![0x1b]));
        assert_eq!(n(Named::ArrowUp), Some(b"\x1b[A".to_vec()));
        assert_eq!(n(Named::ArrowLeft), Some(b"\x1b[D".to_vec()));
        assert_eq!(n(Named::Home), Some(b"\x1b[H".to_vec()));
        assert_eq!(n(Named::End), Some(b"\x1b[F".to_vec()));
        assert_eq!(n(Named::Delete), Some(b"\x1b[3~".to_vec()));
        assert_eq!(n(Named::PageUp), Some(b"\x1b[5~".to_vec()));
        assert_eq!(n(Named::F1), Some(b"\x1bOP".to_vec()));
        assert_eq!(n(Named::F5), Some(b"\x1b[15~".to_vec()));
        assert_eq!(enc(Key::Named(Named::Tab), Modifiers::SHIFT, None), Some(b"\x1b[Z".to_vec()));
        assert_eq!(enc(Key::Named(Named::ArrowUp), Modifiers::CTRL, None), Some(b"\x1b[1;5A".to_vec()));
    }

    #[test]
    fn space_and_unprintable_keys() {
        assert_eq!(enc(ch(" "), Modifiers::empty(), Some(" ")), Some(b" ".to_vec()));
        assert_eq!(enc(ch(" "), Modifiers::CTRL, None), Some(vec![0]));
        assert_eq!(enc(Key::Named(Named::Shift), Modifiers::SHIFT, None), None);
        assert_eq!(enc(Key::Named(Named::Control), Modifiers::CTRL, None), None);
        assert_eq!(enc(Key::Unidentified, Modifiers::empty(), None), None);
    }
}

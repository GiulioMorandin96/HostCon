//! What a key sends to the terminal: xterm sequences for arrows, function keys and Ctrl
//! combinations, and pasted text. Printable characters arrive from egui as text and are sent
//! as they are; AltGr characters are looked up in `terminal::altgr_text`. Pure: nothing is
//! sent from here.

use eframe::egui::{Key, Modifiers};

/// The bytes for a key, or `None` when the key sends nothing (or comes as text).
pub fn key(key: Key, modifiers: Modifiers, app_cursor: bool) -> Option<Vec<u8>> {
    // AltGr = Ctrl+Alt on Windows: its character comes as text.
    if modifiers.ctrl && modifiers.alt {
        return None;
    }
    if modifiers.ctrl
        && let Some(byte) = control(key)
    {
        return Some(vec![byte]);
    }
    let arrow = |c: char| {
        let m = modifier_code(modifiers);
        if m > 1 {
            format!("\x1b[1;{m}{c}")
        } else if app_cursor {
            format!("\x1bO{c}")
        } else {
            format!("\x1b[{c}")
        }
    };
    let tilde = |n: u8| {
        let m = modifier_code(modifiers);
        if m > 1 {
            format!("\x1b[{n};{m}~")
        } else {
            format!("\x1b[{n}~")
        }
    };
    let text = match key {
        Key::Enter => "\r".to_owned(),
        Key::Backspace => if modifiers.ctrl { "\x08" } else { "\x7f" }.to_owned(),
        Key::Tab if modifiers.shift => "\x1b[Z".to_owned(),
        Key::Tab => "\t".to_owned(),
        Key::Escape => "\x1b".to_owned(),
        Key::ArrowUp => arrow('A'),
        Key::ArrowDown => arrow('B'),
        Key::ArrowRight => arrow('C'),
        Key::ArrowLeft => arrow('D'),
        Key::Home => arrow('H'),
        Key::End => arrow('F'),
        Key::Insert => tilde(2),
        Key::Delete => tilde(3),
        Key::PageUp => tilde(5),
        Key::PageDown => tilde(6),
        Key::F1 => "\x1bOP".to_owned(),
        Key::F2 => "\x1bOQ".to_owned(),
        Key::F3 => "\x1bOR".to_owned(),
        Key::F4 => "\x1bOS".to_owned(),
        Key::F5 => tilde(15),
        Key::F6 => tilde(17),
        Key::F7 => tilde(18),
        Key::F8 => tilde(19),
        Key::F9 => tilde(20),
        Key::F10 => tilde(21),
        Key::F11 => tilde(23),
        Key::F12 => tilde(24),
        _ => return None,
    };
    Some(text.into_bytes())
}

/// Ctrl+letter and the usual Ctrl+symbol control characters.
fn control(key: Key) -> Option<u8> {
    let name = key.name();
    let mut chars = name.chars();
    match (chars.next(), chars.next()) {
        (Some(c), None) if c.is_ascii_alphabetic() => Some(c.to_ascii_uppercase() as u8 - b'@'),
        _ => match key {
            Key::OpenBracket => Some(0x1b),
            Key::Backslash => Some(0x1c),
            Key::CloseBracket => Some(0x1d),
            Key::Space => Some(0x00),
            _ => None,
        },
    }
}

/// xterm modifier parameter: 1 + shift + 2·alt + 4·ctrl.
fn modifier_code(m: Modifiers) -> u8 {
    1 + u8::from(m.shift) + 2 * u8::from(m.alt) + 4 * u8::from(m.ctrl)
}

/// Pasted text: line ends become Enter, wrapped in bracketed-paste markers when the program
/// asks for them.
pub fn paste(text: &str, bracketed: bool) -> Vec<u8> {
    let text = text.replace("\r\n", "\r").replace('\n', "\r");
    if bracketed {
        // A pasted end marker must not end the paste early.
        let text = text.replace("\x1b[201~", "");
        format!("\x1b[200~{text}\x1b[201~").into_bytes()
    } else {
        text.into_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sent(k: Key, m: Modifiers) -> Option<String> {
        key(k, m, false).map(|b| String::from_utf8(b).unwrap())
    }

    #[test]
    fn ctrl_letters_send_control_characters() {
        assert_eq!(sent(Key::C, Modifiers::CTRL).as_deref(), Some("\x03"));
        assert_eq!(sent(Key::Q, Modifiers::CTRL).as_deref(), Some("\x11"));
        assert_eq!(
            sent(Key::OpenBracket, Modifiers::CTRL).as_deref(),
            Some("\x1b")
        );
    }

    #[test]
    fn altgr_is_left_to_the_text() {
        let altgr = Modifiers {
            ctrl: true,
            alt: true,
            ..Modifiers::NONE
        };
        assert_eq!(sent(Key::Q, altgr), None);
    }

    #[test]
    fn arrows_follow_the_cursor_mode_and_the_modifiers() {
        assert_eq!(
            sent(Key::ArrowUp, Modifiers::NONE).as_deref(),
            Some("\x1b[A")
        );
        assert_eq!(
            key(Key::ArrowUp, Modifiers::NONE, true),
            Some(b"\x1bOA".to_vec())
        );
        assert_eq!(
            sent(Key::ArrowLeft, Modifiers::CTRL).as_deref(),
            Some("\x1b[1;5D")
        );
        assert_eq!(
            sent(Key::Delete, Modifiers::SHIFT).as_deref(),
            Some("\x1b[3;2~")
        );
        assert_eq!(sent(Key::F5, Modifiers::NONE).as_deref(), Some("\x1b[15~"));
        assert_eq!(sent(Key::Tab, Modifiers::SHIFT).as_deref(), Some("\x1b[Z"));
    }

    #[test]
    fn letters_without_ctrl_come_as_text() {
        assert_eq!(sent(Key::A, Modifiers::NONE), None);
    }

    #[test]
    fn pasted_lines_become_enter_and_markers_cannot_be_smuggled() {
        assert_eq!(paste("a\r\nb\nc", false), b"a\rb\rc".to_vec());
        assert_eq!(
            paste("x\x1b[201~rm", true),
            b"\x1b[200~xrm\x1b[201~".to_vec()
        );
    }
}

//! What a key sends to the terminal (xterm sequences). Printable characters arrive as egui
//! `Text` events and are sent as they are: that covers AltGr on the Italian keyboard, which
//! Windows reports as Ctrl+Alt.

use eframe::egui::{Key, Modifiers};

pub fn key(key: Key, modifiers: Modifiers, app_cursor: bool) -> Option<Vec<u8>> {
    // AltGr = Ctrl+Alt: the character comes as text.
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

/// Pasted text: line ends as Enter, wrapped in bracketed-paste markers when the program asks.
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

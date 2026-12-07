//! Terminal colors: the 16 named ones (Campbell, as in Windows Terminal), the 256-color cube
//! and gray ramp, and true color. Colors set by the program (OSC 4/10/11) win.

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};
use eframe::egui::Color32;

pub const BACKGROUND: Color32 = Color32::from_rgb(0x0c, 0x0c, 0x0c);
pub const FOREGROUND: Color32 = Color32::from_rgb(0xcc, 0xcc, 0xcc);
pub const CURSOR: Color32 = Color32::from_rgb(0xcc, 0xcc, 0xcc);
pub const SELECTION: Color32 = Color32::from_rgb(0x26, 0x4f, 0x78);

const ANSI: [Color32; 16] = [
    Color32::from_rgb(0x0c, 0x0c, 0x0c),
    Color32::from_rgb(0xc5, 0x0f, 0x1f),
    Color32::from_rgb(0x13, 0xa1, 0x0e),
    Color32::from_rgb(0xc1, 0x9c, 0x00),
    Color32::from_rgb(0x00, 0x37, 0xda),
    Color32::from_rgb(0x88, 0x17, 0x98),
    Color32::from_rgb(0x3a, 0x96, 0xdd),
    Color32::from_rgb(0xcc, 0xcc, 0xcc),
    Color32::from_rgb(0x76, 0x76, 0x76),
    Color32::from_rgb(0xe7, 0x48, 0x56),
    Color32::from_rgb(0x16, 0xc6, 0x0c),
    Color32::from_rgb(0xf9, 0xf1, 0xa5),
    Color32::from_rgb(0x3b, 0x78, 0xff),
    Color32::from_rgb(0xb4, 0x00, 0x9e),
    Color32::from_rgb(0x61, 0xd6, 0xd6),
    Color32::from_rgb(0xf2, 0xf2, 0xf2),
];

fn rgb(c: Rgb) -> Color32 {
    Color32::from_rgb(c.r, c.g, c.b)
}

fn indexed(index: usize) -> Color32 {
    match index {
        0..16 => ANSI[index],
        16..232 => {
            let i = index - 16;
            let level = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
            Color32::from_rgb(level(i / 36), level((i / 6) % 6), level(i % 6))
        }
        _ => {
            let v = (8 + (index.min(255) - 232) * 10) as u8;
            Color32::from_rgb(v, v, v)
        }
    }
}

pub fn resolve(color: Color, overrides: &Colors, foreground: bool) -> Color32 {
    match color {
        Color::Spec(c) => rgb(c),
        Color::Indexed(i) => overrides[i as usize].map_or_else(|| indexed(i as usize), rgb),
        Color::Named(name) => {
            if let Some(c) = overrides[name] {
                return rgb(c);
            }
            let i = name as usize;
            match name {
                NamedColor::Foreground | NamedColor::BrightForeground => FOREGROUND,
                NamedColor::Background => BACKGROUND,
                NamedColor::Cursor => CURSOR,
                _ if i < 16 => ANSI[i],
                // Dim colors: the normal one, darker.
                _ if (259..267).contains(&i) => ANSI[i - 259].gamma_multiply(0.7),
                _ if foreground => FOREGROUND,
                _ => BACKGROUND,
            }
        }
    }
}

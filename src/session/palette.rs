//! Terminal colors: the 16 named ones (Campbell, as in Windows Terminal), the 256-color cube
//! and gray ramp, and true color. Colors the program sets (OSC 4/10/11) win. Pure: it only
//! turns a cell's color into red, green and blue; drawing is elsewhere.

use alacritty_terminal::term::color::Colors;
use alacritty_terminal::vte::ansi::{Color, NamedColor, Rgb};

pub const BACKGROUND: Rgb = Rgb {
    r: 0x0c,
    g: 0x0c,
    b: 0x0c,
};
pub const FOREGROUND: Rgb = Rgb {
    r: 0xcc,
    g: 0xcc,
    b: 0xcc,
};
pub const SELECTION: Rgb = Rgb {
    r: 0x26,
    g: 0x4f,
    b: 0x78,
};

const fn rgb(value: u32) -> Rgb {
    Rgb {
        r: (value >> 16) as u8,
        g: (value >> 8) as u8,
        b: value as u8,
    }
}

const ANSI: [Rgb; 16] = [
    rgb(0x0c0c0c),
    rgb(0xc50f1f),
    rgb(0x13a10e),
    rgb(0xc19c00),
    rgb(0x0037da),
    rgb(0x881798),
    rgb(0x3a96dd),
    rgb(0xcccccc),
    rgb(0x767676),
    rgb(0xe74856),
    rgb(0x16c60c),
    rgb(0xf9f1a5),
    rgb(0x3b78ff),
    rgb(0xb4009e),
    rgb(0x61d6d6),
    rgb(0xf2f2f2),
];

/// Color number `index` of the 256-color palette, before any change by the program.
pub fn indexed(index: usize) -> Rgb {
    match index {
        0..16 => ANSI[index],
        16..232 => {
            let i = index - 16;
            let level = |v: usize| if v == 0 { 0 } else { (55 + v * 40) as u8 };
            Rgb {
                r: level(i / 36),
                g: level((i / 6) % 6),
                b: level(i % 6),
            }
        }
        _ => {
            let v = (8 + (index.min(255) - 232) * 10) as u8;
            Rgb { r: v, g: v, b: v }
        }
    }
}

/// The color of a cell. `bold` turns the eight normal colors into their bright versions,
/// as Windows Terminal does: the font has no bold face.
pub fn resolve(color: Color, overrides: &Colors, foreground: bool, bold: bool) -> Rgb {
    match color {
        Color::Spec(c) => c,
        Color::Indexed(i) => {
            let i = if bold && i < 8 { i + 8 } else { i };
            overrides[i as usize].unwrap_or_else(|| indexed(i as usize))
        }
        Color::Named(name) => {
            let name = if bold { name.to_bright() } else { name };
            if let Some(c) = overrides[name] {
                return c;
            }
            let i = name as usize;
            match name {
                NamedColor::Foreground | NamedColor::BrightForeground => FOREGROUND,
                NamedColor::Background => BACKGROUND,
                NamedColor::Cursor => FOREGROUND,
                _ if i < 16 => ANSI[i],
                // Dim colors: the normal one, darker.
                _ if (259..267).contains(&i) => darker(ANSI[i - 259]),
                _ if foreground => FOREGROUND,
                _ => BACKGROUND,
            }
        }
    }
}

/// What a program asking for color `index` (OSC 4/10/11/12) is told.
pub fn reported(index: usize, overrides: &Colors) -> Rgb {
    overrides[index].unwrap_or_else(|| match index {
        0..256 => indexed(index),
        i if i == NamedColor::Background as usize => BACKGROUND,
        _ => FOREGROUND,
    })
}

fn darker(c: Rgb) -> Rgb {
    let scale = |v: u8| (u16::from(v) * 7 / 10) as u8;
    Rgb {
        r: scale(c.r),
        g: scale(c.g),
        b: scale(c.b),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_256_palette_has_the_named_colors_the_cube_and_the_grays() {
        assert_eq!(indexed(1), rgb(0xc50f1f));
        assert_eq!(indexed(16), rgb(0x000000));
        assert_eq!(indexed(196), rgb(0xff0000));
        assert_eq!(indexed(231), rgb(0xffffff));
        assert_eq!(indexed(232), rgb(0x080808));
        assert_eq!(indexed(255), rgb(0xeeeeee));
    }

    #[test]
    fn bold_brightens_the_eight_normal_colors_only() {
        let colors = Colors::default();
        let red = Color::Named(NamedColor::Red);
        assert_eq!(resolve(red, &colors, true, false), ANSI[1]);
        assert_eq!(resolve(red, &colors, true, true), ANSI[9]);
        assert_eq!(resolve(Color::Indexed(2), &colors, true, true), ANSI[10]);
        assert_eq!(
            resolve(Color::Indexed(100), &colors, true, true),
            indexed(100)
        );
        let fg = Color::Named(NamedColor::Foreground);
        assert_eq!(resolve(fg, &colors, true, true), FOREGROUND);
    }

    #[test]
    fn colors_set_by_the_program_win() {
        let mut colors = Colors::default();
        colors[NamedColor::Background] = Some(rgb(0x102030));
        let bg = Color::Named(NamedColor::Background);
        assert_eq!(resolve(bg, &colors, false, false), rgb(0x102030));
        assert_eq!(
            reported(NamedColor::Background as usize, &colors),
            rgb(0x102030)
        );
        assert_eq!(
            reported(NamedColor::Background as usize, &Colors::default()),
            BACKGROUND
        );
    }
}

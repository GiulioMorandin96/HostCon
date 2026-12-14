//! The app's own settings, kept in `settings.toml` next to the connections: the reachability
//! check, the theme and its accent colour, the previews of the remote desktops, the VNC viewer
//! and the group shown at start. Pure data with defaults: reading and writing the file
//! is in `store`. No secrets here, as in `connections.toml`.

use serde::{Deserialize, Serialize};

use crate::model::Id;

/// The group of hosts the side list shows when HostCon starts.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StartView {
    #[default]
    All,
    Favorites,
    /// A folder of `connections.toml`, by its id.
    Folder(Id),
}

impl StartView {
    fn is_default(&self) -> bool {
        *self == StartView::default()
    }
}

/// Version of the settings file written by this build.
pub const SETTINGS_VERSION: u32 = 1;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    /// Light or dark as Windows is.
    #[default]
    System,
    Dark,
    Light,
}

/// The colour of the tab in front, of the selection and of the links. A few fixed choices:
/// the themes darken or lighten each one as they need.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Accent {
    /// egui's own blue: the look is left as it comes.
    #[default]
    Blue,
    Green,
    Purple,
    Orange,
    Red,
    Pink,
    Gray,
}

impl Accent {
    pub const ALL: [Accent; 7] = [
        Accent::Blue,
        Accent::Green,
        Accent::Purple,
        Accent::Orange,
        Accent::Red,
        Accent::Pink,
        Accent::Gray,
    ];

    /// The full colour, as sRGB.
    pub fn rgb(self) -> [u8; 3] {
        match self {
            Accent::Blue => [0x00, 0x9b, 0xff],
            Accent::Green => [0x2e, 0xa0, 0x4f],
            Accent::Purple => [0x8a, 0x5c, 0xd6],
            Accent::Orange => [0xe0, 0x7a, 0x1f],
            Accent::Red => [0xd6, 0x3a, 0x3a],
            Accent::Pink => [0xd6, 0x4f, 0x9a],
            Accent::Gray => [0x80, 0x88, 0x90],
        }
    }

    fn is_default(&self) -> bool {
        *self == Accent::default()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    version: u32,
    /// Checks now and then whether each host answers on its port, to show a dot on its card.
    pub reachability: bool,
    pub theme: Theme,
    /// Left out of the file while it is the default, so that older builds still read it.
    #[serde(skip_serializing_if = "Accent::is_default")]
    pub accent: Accent,
    /// Takes a picture of each remote desktop in a tab, to show it on its card.
    pub previews: bool,
    /// The VNC viewer program; `None` looks for a known one where it is usually installed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vnc_viewer: Option<String>,
    /// Left out of the file while it is the default, so that older builds still read it.
    #[serde(skip_serializing_if = "StartView::is_default")]
    pub start_view: StartView,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            reachability: true,
            theme: Theme::System,
            accent: Accent::Blue,
            previews: true,
            vnc_viewer: None,
            start_view: StartView::All,
        }
    }
}

impl Settings {
    pub fn version(&self) -> u32 {
        self.version
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_value_takes_its_default() {
        let settings: Settings = toml::from_str("version = 1\ntheme = \"dark\"\n").unwrap();
        assert!(settings.reachability);
        assert_eq!(settings.theme, Theme::Dark);
        let empty: Settings = toml::from_str("").unwrap();
        assert_eq!(empty, Settings::default());
    }

    #[test]
    fn the_file_is_short_and_readable() {
        let text = toml::to_string_pretty(&Settings::default()).unwrap();
        assert_eq!(
            text,
            "version = 1\nreachability = true\ntheme = \"system\"\npreviews = true\n"
        );
    }

    #[test]
    fn a_chosen_accent_is_kept() {
        let settings = Settings {
            accent: Accent::Purple,
            ..Settings::default()
        };
        let text = toml::to_string_pretty(&settings).unwrap();
        assert!(text.contains("accent = \"purple\"\n"));
        let back: Settings = toml::from_str(&text).unwrap();
        assert_eq!(back.accent, Accent::Purple);
    }

    #[test]
    fn a_chosen_start_view_is_kept() {
        for start_view in [StartView::Favorites, StartView::Folder(7)] {
            let settings = Settings {
                start_view,
                ..Settings::default()
            };
            let text = toml::to_string_pretty(&settings).unwrap();
            let back: Settings = toml::from_str(&text).unwrap();
            assert_eq!(back.start_view, start_view, "{text}");
        }
    }
}

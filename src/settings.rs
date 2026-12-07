//! The app's own settings, kept in `settings.toml` next to the connections: the reachability
//! check, the theme, the previews of the remote desktops and the VNC viewer. Pure data with defaults: reading and writing the file
//! is in `store`. No secrets here, as in `connections.toml`.

use serde::{Deserialize, Serialize};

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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Settings {
    version: u32,
    /// Checks now and then whether each host answers on its port, to show a dot on its card.
    pub reachability: bool,
    pub theme: Theme,
    /// Takes a picture of each remote desktop in a tab, to show it on its card.
    pub previews: bool,
    /// The VNC viewer program; `None` looks for a known one where it is usually installed.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vnc_viewer: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: SETTINGS_VERSION,
            reachability: true,
            theme: Theme::System,
            previews: true,
            vnc_viewer: None,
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
}

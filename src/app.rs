//! Application state and the per-frame drawing loop.
//! For now it loads the saved connections and shows how many there are; the real
//! interface (Dashboard, tabs, search) comes with issue #3.

use eframe::egui;

use crate::model::Catalog;
use crate::store;

pub const APP_NAME: &str = "HostCon";

/// Window title shown to the user, e.g. "HostCon 0.1.0".
pub fn title_with_version() -> String {
    format!("{APP_NAME} {}", env!("CARGO_PKG_VERSION"))
}

pub struct HostConApp {
    catalog: Catalog,
    /// Why the saved connections could not be read, if they could not.
    load_error: Option<String>,
}

impl HostConApp {
    /// Reads the saved connections. On failure starts empty and keeps the reason to show it:
    /// the file on disk is left untouched.
    pub fn load() -> Self {
        match store::default_path().and_then(|path| store::load(&path)) {
            Ok(catalog) => Self {
                catalog,
                load_error: None,
            },
            Err(error) => Self {
                catalog: Catalog::default(),
                load_error: Some(error.to_string()),
            },
        }
    }

    fn summary(&self) -> String {
        match (&self.load_error, self.catalog.hosts().len()) {
            (Some(error), _) => format!("Impossibile leggere le connessioni salvate.\n{error}"),
            (None, 0) => "Nessuna connessione salvata, per ora.".to_owned(),
            (None, 1) => "1 connessione salvata.".to_owned(),
            (None, n) => format!("{n} connessioni salvate."),
        }
    }
}

impl eframe::App for HostConApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.centered_and_justified(|ui| {
                ui.label(format!("{}\n{}", title_with_version(), self.summary()));
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{Host, Protocol};

    #[test]
    fn title_names_the_app_and_its_version() {
        let title = title_with_version();
        assert!(title.starts_with(APP_NAME));
        assert!(title.ends_with(env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn summary_counts_connections_or_reports_the_error() {
        let mut app = HostConApp {
            catalog: Catalog::default(),
            load_error: None,
        };
        assert!(app.summary().starts_with("Nessuna"));
        app.catalog
            .add_host(Host::new("a", "h", Protocol::Rdp))
            .unwrap();
        assert_eq!(app.summary(), "1 connessione salvata.");
        app.load_error = Some("boom".to_owned());
        assert!(app.summary().ends_with("boom"));
    }
}

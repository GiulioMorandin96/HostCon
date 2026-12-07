//! Application state and the per-frame drawing loop.
//! For now it only draws an empty placeholder window: no connections, no sessions.

use eframe::egui;

pub const APP_NAME: &str = "HostCon";

/// Window title shown to the user, e.g. "HostCon 0.1.0".
pub fn title_with_version() -> String {
    format!("{APP_NAME} {}", env!("CARGO_PKG_VERSION"))
}

#[derive(Default)]
pub struct HostConApp;

impl eframe::App for HostConApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        egui::CentralPanel::default().show(ui, |ui| {
            ui.centered_and_justified(|ui| {
                ui.label(format!(
                    "{}\nNessuna connessione, per ora.",
                    title_with_version()
                ));
            });
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn title_names_the_app_and_its_version() {
        let title = title_with_version();
        assert!(title.starts_with(APP_NAME));
        assert!(title.ends_with(env!("CARGO_PKG_VERSION")));
    }
}

//! HostCon entry point: opens the main window, or answers `ssh` when started as its
//! askpass helper (see `askpass`).
//! Does not hold any application logic; that lives in the library.

// No console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use hostcon::{app, askpass};

fn main() -> eframe::Result {
    if let Some((profile, prompt)) = askpass::request() {
        std::process::exit(askpass::run(&profile, &prompt));
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(app::APP_NAME)
            .with_inner_size([1100.0, 700.0])
            .with_min_inner_size([640.0, 400.0]),
        ..Default::default()
    };

    eframe::run_native(
        app::APP_NAME,
        options,
        Box::new(|cc| {
            let parent = main_window(cc);
            Ok(Box::new(app::HostConApp::load().with_parent_window(parent)))
        }),
    )
}

/// Handle of the main window: RDP sessions open inside it.
fn main_window(cc: &eframe::CreationContext<'_>) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match cc.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

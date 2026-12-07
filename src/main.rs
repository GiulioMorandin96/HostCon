//! HostCon entry point: opens the main window, answers `ssh` when started as its
//! askpass helper (see `askpass`), or removes the credential profiles for the uninstaller.
//! Does not hold any application logic; that lives in the library.

// No console window behind the app in release builds.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use eframe::egui;
use hostcon::{app, askpass, secrets};

/// Removes every HostCon credential profile and exits (see `packaging/windows/hostcon.nsi`).
const FORGET_PROFILES: &str = "--forget-profiles";

fn main() -> eframe::Result {
    if let Some((profile, prompt)) = askpass::request() {
        std::process::exit(askpass::run(&profile, &prompt));
    }
    // The uninstaller, when the user chooses to remove their data too.
    if std::env::args().nth(1).as_deref() == Some(FORGET_PROFILES) {
        let removed = secrets::delete_all(&mut secrets::WindowsVault);
        std::process::exit(if removed.is_ok() { 0 } else { 1 });
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title(app::APP_NAME)
            .with_inner_size([1100.0, 700.0])
            .with_min_inner_size([640.0, 400.0])
            .with_icon(window_icon()),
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

/// The icon of the window and its taskbar button, 64×64 RGBA drawn by `assets/icona.ps1`
/// (the `.exe` gets the same icon as a resource, see `build.rs`).
fn window_icon() -> egui::IconData {
    const SIZE: u32 = 64;
    egui::IconData {
        rgba: include_bytes!("../assets/icon-64.rgba").to_vec(),
        width: SIZE,
        height: SIZE,
    }
}

/// Handle of the main window: RDP sessions open inside it.
fn main_window(cc: &eframe::CreationContext<'_>) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match cc.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(handle) => Some(handle.hwnd.get()),
        _ => None,
    }
}

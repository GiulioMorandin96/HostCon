//! Spike for issue #7: an egui window with an RDP session embedded below a small toolbar.
//!
//! Usage: `cargo run -- [host] [user]`. With a host on the command line it connects at start.
//! The password is typed in the window (or left empty: the control then asks for it).

mod rdp;

use std::time::Duration;

use eframe::egui;
use raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::Win32::Foundation::HWND;

fn main() -> eframe::Result {
    let mut args = std::env::args().skip(1);
    let host = args.next().unwrap_or_default();
    let user = args.next().unwrap_or_default();

    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Spike RDP incorporato")
            .with_inner_size([1100.0, 760.0]),
        ..Default::default()
    };
    eframe::run_native(
        "spike-rdp-embedded",
        options,
        Box::new(move |cc| Ok(Box::new(Spike::new(cc, host, user)))),
    )
}

struct Spike {
    control: Result<rdp::RdpControl, String>,
    host: String,
    user: String,
    password: String,
    visible: bool,
    autoconnect: bool,
    last_bounds: (i32, i32, i32, i32),
    log: String,
}

impl Spike {
    fn new(cc: &eframe::CreationContext<'_>, host: String, user: String) -> Self {
        let control = parent_hwnd(cc)
            .and_then(|hwnd| rdp::RdpControl::create(hwnd).map_err(|e| e.to_string()));
        let log = match &control {
            Ok(c) => format!("Controllo creato, versione {}", c.version()),
            Err(e) => format!("Controllo NON creato: {e}"),
        };
        println!("{log}");
        Self {
            control,
            autoconnect: !host.is_empty(),
            host,
            user,
            password: String::new(),
            visible: true,
            last_bounds: (0, 0, 0, 0),
            log,
        }
    }

    fn connect(&mut self) {
        if let Ok(control) = &self.control {
            let size = (self.last_bounds.2.max(800), self.last_bounds.3.max(600));
            self.log = match control.connect(&self.host, &self.user, &self.password, size) {
                Ok(()) => format!("Connessione a {} avviata", self.host),
                Err(e) => format!("Connect fallita: {e}"),
            };
            println!("{}", self.log);
            self.password.clear();
        }
    }
}

fn parent_hwnd(cc: &eframe::CreationContext<'_>) -> Result<HWND, String> {
    match cc.window_handle().map_err(|e| e.to_string())?.as_raw() {
        RawWindowHandle::Win32(handle) => Ok(HWND(handle.hwnd.get() as *mut _)),
        other => Err(format!("unexpected window handle: {other:?}")),
    }
}

impl eframe::App for Spike {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let mut connect = std::mem::take(&mut self.autoconnect);
        let mut disconnect = false;

        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label("Host");
                ui.add(egui::TextEdit::singleline(&mut self.host).desired_width(170.0));
                ui.label("Utente");
                ui.add(egui::TextEdit::singleline(&mut self.user).desired_width(150.0));
                ui.label("Password");
                ui.add(
                    egui::TextEdit::singleline(&mut self.password)
                        .password(true)
                        .desired_width(130.0),
                );
                connect |= ui.button("Connetti").clicked();
                disconnect = ui.button("Disconnetti").clicked();
                ui.checkbox(&mut self.visible, "Mostra sessione");
            });
            let state = match &self.control {
                Ok(c) => format!(
                    "{:?} (motivo ultima disconnessione: {})",
                    c.state(),
                    c.extended_disconnect_reason()
                ),
                Err(_) => "nessun controllo".to_owned(),
            };
            ui.label(format!("{} — stato: {state}", self.log));
        });

        // The session covers the central area; egui only reserves the space.
        let rect = egui::CentralPanel::default()
            .show(ui, |ui| {
                ui.centered_and_justified(|ui| {
                    ui.label("Sessione nascosta (come un'altra scheda)")
                });
                ui.max_rect()
            })
            .response
            .rect;

        if let Ok(control) = &self.control {
            let scale = ui.ctx().pixels_per_point();
            let bounds = (
                (rect.left() * scale).round() as i32,
                (rect.top() * scale).round() as i32,
                (rect.width() * scale).round() as i32,
                (rect.height() * scale).round() as i32,
            );
            if bounds != self.last_bounds {
                control.set_bounds(bounds.0, bounds.1, bounds.2, bounds.3);
                self.last_bounds = bounds;
            }
            control.set_visible(self.visible);
            if disconnect {
                self.log = format!("Disconnect: {:?}", control.disconnect());
            }
        }
        if connect {
            self.connect();
        }

        if let Ok(control) = &self.control {
            for event in control.take_events() {
                let detail = match (event.name, event.code) {
                    ("OnDisconnected", Some(code)) => {
                        format!(" -> {}", control.error_description(code))
                    }
                    _ => String::new(),
                };
                self.log = format!(
                    "evento {} {} {:?}{detail}",
                    event.id, event.name, event.args
                );
                println!("{}", self.log);
            }
        }

        // Events do not wake egui in the spike: repaint twice a second to show them.
        ui.ctx().request_repaint_after(Duration::from_millis(500));
    }
}

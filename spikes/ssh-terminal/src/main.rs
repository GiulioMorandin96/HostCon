//! Spike for issue #9: a program (by default `ssh.exe`, or `cmd.exe` for a local try) in a
//! ConPTY, parsed by `alacritty_terminal` and drawn with egui.
//! Usage: `spike-ssh-terminal [program] [args...]`, e.g. `spike-ssh-terminal ssh -- host`.
//! Spike quality: one terminal, no tabs, simple colors, no bold font.

mod keys;
mod palette;

use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;

use alacritty_terminal::event::{Event as TermEvent, EventListener, WindowSize};
use alacritty_terminal::event_loop::{EventLoop, EventLoopSender, Msg};
use alacritty_terminal::grid::{Dimensions, Scroll};
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::sync::FairMutex;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::term::test::TermSize;
use alacritty_terminal::term::{Config, Term, TermMode};
use alacritty_terminal::tty::{self, Options, Shell};
use eframe::egui::{self, Color32, FontId, Rect, Sense, pos2, text::LayoutJob, vec2};

const FONT_SIZE: f32 = 14.0;

/// Receives what the terminal has to say, from the PTY reader thread.
#[derive(Clone)]
struct Proxy {
    ctx: egui::Context,
    /// Set right after the event loop starts: answers the terminal must send back.
    writer: Arc<OnceLock<EventLoopSender>>,
    shared: Arc<Mutex<Shared>>,
}

#[derive(Default)]
struct Shared {
    title: Option<String>,
    exited: Option<String>,
    clipboard: Option<String>,
    wakeups: u64,
}

impl EventListener for Proxy {
    fn send_event(&self, event: TermEvent) {
        let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
        match event {
            TermEvent::Wakeup => shared.wakeups += 1,
            TermEvent::Title(title) => shared.title = Some(title),
            TermEvent::ResetTitle => shared.title = None,
            TermEvent::PtyWrite(text) => {
                if let Some(writer) = self.writer.get() {
                    let _ = writer.send(Msg::Input(text.into_bytes().into()));
                }
            }
            TermEvent::ClipboardStore(_, text) => shared.clipboard = Some(text),
            TermEvent::ChildExit(status) => shared.exited = Some(format!("{status}")),
            TermEvent::Exit if shared.exited.is_none() => shared.exited = Some(String::new()),
            _ => {}
        }
        drop(shared);
        // The only wake-up of the interface: nothing is redrawn while nothing happens.
        self.ctx.request_repaint();
    }
}

struct App {
    term: Arc<FairMutex<Term<Proxy>>>,
    writer: EventLoopSender,
    shared: Arc<Mutex<Shared>>,
    size: (usize, usize),
    frames: u64,
    last_frame_ms: f32,
    selecting: bool,
}

impl App {
    fn new(ctx: &egui::Context, program: String, args: Vec<String>) -> std::io::Result<Self> {
        let shared = Arc::new(Mutex::new(Shared::default()));
        let writer_cell = Arc::new(OnceLock::new());
        let proxy = Proxy {
            ctx: ctx.clone(),
            writer: writer_cell.clone(),
            shared: shared.clone(),
        };
        let size = (80, 24);
        let config = Config {
            scrolling_history: 10_000,
            ..Config::default()
        };
        let term = Term::new(config, &TermSize::new(size.0, size.1), proxy.clone());
        let term = Arc::new(FairMutex::new(term));
        let options = Options {
            shell: Some(Shell::new(program, args)),
            drain_on_exit: true,
            escape_args: true,
            ..Options::default()
        };
        let pty = tty::new(&options, window_size(size, (8.0, 16.0)), 0)?;
        let event_loop = EventLoop::new(term.clone(), proxy, pty, true, false)?;
        let writer = event_loop.channel();
        let _ = writer_cell.set(writer.clone());
        event_loop.spawn();
        Ok(Self {
            term,
            writer,
            shared,
            size,
            frames: 0,
            last_frame_ms: 0.0,
            selecting: false,
        })
    }

    fn send(&self, bytes: Vec<u8>) {
        if !bytes.is_empty() {
            let _ = self.writer.send(Msg::Input(bytes.into()));
        }
    }
}

fn window_size(size: (usize, usize), cell: (f32, f32)) -> WindowSize {
    WindowSize {
        num_cols: size.0 as u16,
        num_lines: size.1 as u16,
        cell_width: cell.0 as u16,
        cell_height: cell.1 as u16,
    }
}

impl eframe::App for App {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let started = Instant::now();
        self.frames += 1;
        let (title, exited, clipboard, wakeups) = {
            let mut shared = self.shared.lock().unwrap_or_else(|e| e.into_inner());
            (
                shared.title.clone(),
                shared.exited.clone(),
                shared.clipboard.take(),
                shared.wakeups,
            )
        };
        if let Some(text) = clipboard {
            root.ctx().copy_text(text);
        }

        egui::Panel::bottom("status").show(root, |ui| {
            ui.horizontal(|ui| {
                ui.monospace(format!(
                    "{}×{}  frame {}  wakeups {}  ultimo frame {:.1} ms{}{}",
                    self.size.0,
                    self.size.1,
                    self.frames,
                    wakeups,
                    self.last_frame_ms,
                    title.map(|t| format!("  titolo: {t}")).unwrap_or_default(),
                    exited
                        .map(|e| format!("  [processo terminato {e}]"))
                        .unwrap_or_default(),
                ));
            });
        });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE.fill(palette::BACKGROUND))
            .show(root, |ui| self.terminal(ui));
        self.last_frame_ms = started.elapsed().as_secs_f32() * 1000.0;
    }
}

impl App {
    fn terminal(&mut self, ui: &mut egui::Ui) {
        let font = FontId::monospace(FONT_SIZE);
        let (cell_w, cell_h) = ui.fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)));
        let area = ui.available_rect_before_wrap();
        let response = ui.allocate_rect(area, Sense::click_and_drag());
        let id = response.id;
        if response.clicked() || response.drag_started() {
            response.request_focus();
        }
        // Keep Tab, arrows and Esc for the terminal instead of egui's focus moves.
        ui.memory_mut(|m| {
            if m.focused().is_none() {
                m.request_focus(id);
            }
            m.set_focus_lock_filter(
                id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            );
        });

        // Size in cells follows the area.
        let cols = ((area.width() / cell_w).floor() as usize).max(2);
        let rows = ((area.height() / cell_h).floor() as usize).max(1);
        if (cols, rows) != self.size {
            self.size = (cols, rows);
            self.term.lock().resize(TermSize::new(cols, rows));
            let _ = self
                .writer
                .send(Msg::Resize(window_size(self.size, (cell_w, cell_h))));
        }

        let to_point = |pos: egui::Pos2, display_offset: usize| {
            let col = (((pos.x - area.min.x) / cell_w).floor().max(0.0) as usize).min(cols - 1);
            let row = (((pos.y - area.min.y) / cell_h).floor().max(0.0) as usize).min(rows - 1);
            let side = if (pos.x - area.min.x) % cell_w < cell_w / 2.0 {
                Side::Left
            } else {
                Side::Right
            };
            (
                Point::new(Line(row as i32 - display_offset as i32), Column(col)),
                side,
            )
        };

        // Input.
        if response.has_focus() {
            let events = ui.input(|i| i.events.clone());
            let mode = *self.term.lock().mode();
            for event in events {
                match event {
                    egui::Event::Copy | egui::Event::Cut => {
                        let mut term = self.term.lock();
                        match term.selection_to_string() {
                            Some(text) if !text.is_empty() => {
                                ui.ctx().copy_text(text);
                                term.selection = None;
                            }
                            // Ctrl+C with nothing selected is an interrupt.
                            _ => {
                                drop(term);
                                self.send(vec![0x03]);
                            }
                        }
                    }
                    egui::Event::Paste(text) => {
                        self.term.lock().scroll_display(Scroll::Bottom);
                        self.send(keys::paste(&text, mode.contains(TermMode::BRACKETED_PASTE)));
                    }
                    egui::Event::Text(text) => {
                        self.term.lock().scroll_display(Scroll::Bottom);
                        self.send(text.into_bytes());
                    }
                    egui::Event::Key {
                        key,
                        physical_key,
                        pressed: true,
                        modifiers,
                        ..
                    } => {
                        let altgr = (modifiers.ctrl && modifiers.alt)
                            .then(|| keys::altgr_text(physical_key.unwrap_or(key), modifiers.shift))
                            .flatten();
                        if let Some(text) = altgr {
                            self.term.lock().scroll_display(Scroll::Bottom);
                            self.send(text.into_bytes());
                        } else if modifiers.shift
                            && matches!(key, egui::Key::PageUp | egui::Key::PageDown)
                        {
                            let page = rows as i32;
                            let delta = if key == egui::Key::PageUp {
                                page
                            } else {
                                -page
                            };
                            self.term.lock().scroll_display(Scroll::Delta(delta));
                        } else if let Some(bytes) =
                            keys::key(key, modifiers, mode.contains(TermMode::APP_CURSOR))
                        {
                            self.term.lock().scroll_display(Scroll::Bottom);
                            self.send(bytes);
                        }
                    }
                    _ => {}
                }
            }
        }

        // Scrolling back with the wheel.
        if response.hovered() {
            let lines: f32 = ui.input(|i| {
                i.events
                    .iter()
                    .filter_map(|e| match e {
                        egui::Event::MouseWheel { unit, delta, .. } => Some(match unit {
                            egui::MouseWheelUnit::Point => delta.y / cell_h,
                            egui::MouseWheelUnit::Line => delta.y,
                            egui::MouseWheelUnit::Page => delta.y * rows as f32,
                        }),
                        _ => None,
                    })
                    .sum()
            });
            if lines != 0.0 {
                let lines = if lines.abs() < 1.0 {
                    lines.signum()
                } else {
                    lines.round()
                };
                self.term
                    .lock()
                    .scroll_display(Scroll::Delta(lines as i32 * 3));
            }
        }

        // Selection with the mouse.
        let display_offset = self.term.lock().grid().display_offset();
        if response.drag_started() {
            // Where the button went down: the drag is only reported after the mouse moved.
            if let Some(pos) = ui.input(|i| i.pointer.press_origin()) {
                let (point, side) = to_point(pos, display_offset);
                self.term.lock().selection =
                    Some(Selection::new(SelectionType::Simple, point, side));
                self.selecting = true;
            }
        } else if response.dragged() && self.selecting {
            if let Some(pos) = response.interact_pointer_pos() {
                let (point, side) = to_point(pos, display_offset);
                if let Some(selection) = self.term.lock().selection.as_mut() {
                    selection.update(point, side);
                }
            }
        } else if response.drag_stopped() {
            self.selecting = false;
        } else if response.clicked() {
            self.term.lock().selection = None;
        }

        self.paint(ui, area, (cell_w, cell_h), &font, response.has_focus());
    }

    fn paint(&self, ui: &egui::Ui, area: Rect, size: (f32, f32), font: &FontId, focused: bool) {
        let painter = ui.painter_at(area);
        let term = self.term.lock();
        let content = term.renderable_content();
        let offset = content.display_offset as i32;
        let colors = content.colors;
        let selection = content.selection;
        let cursor = content.cursor;
        let show_cursor = content.mode.contains(TermMode::SHOW_CURSOR) && offset == 0;

        let mut rows: Vec<LayoutJob> = (0..self.size.1).map(|_| LayoutJob::default()).collect();
        for indexed in content.display_iter {
            let cell = indexed.cell;
            let row = indexed.point.line.0 + offset;
            if row < 0 || row as usize >= rows.len() {
                continue;
            }
            if cell.flags.contains(Flags::WIDE_CHAR_SPACER) {
                continue;
            }
            let mut fg = palette::resolve(cell.fg, colors, true);
            let mut bg = palette::resolve(cell.bg, colors, false);
            if cell.flags.contains(Flags::INVERSE) {
                std::mem::swap(&mut fg, &mut bg);
            }
            if selection.is_some_and(|s| s.contains(indexed.point)) {
                bg = palette::SELECTION;
            }
            let x = area.min.x + indexed.point.column.0 as f32 * size.0;
            let y = area.min.y + row as f32 * size.1;
            let width = if cell.flags.contains(Flags::WIDE_CHAR) {
                2.0
            } else {
                1.0
            };
            if bg != palette::BACKGROUND {
                painter.rect_filled(
                    Rect::from_min_size(pos2(x, y), vec2(size.0 * width, size.1)),
                    0.0,
                    bg,
                );
            }
            if cell.flags.contains(Flags::HIDDEN) {
                fg = bg;
            }
            let format = egui::TextFormat {
                font_id: font.clone(),
                color: fg,
                italics: cell.flags.contains(Flags::ITALIC),
                underline: if cell.flags.intersects(Flags::ALL_UNDERLINES) {
                    egui::Stroke::new(1.0, fg)
                } else {
                    egui::Stroke::NONE
                },
                ..Default::default()
            };
            // Each cell is placed at its column: a run of text could drift with wide glyphs.
            let job = &mut rows[row as usize];
            let mut text = [0u8; 4];
            job.append(cell.c.encode_utf8(&mut text), 0.0, format);
        }
        for (row, job) in rows.into_iter().enumerate() {
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            painter.galley(
                pos2(area.min.x, area.min.y + row as f32 * size.1),
                galley,
                Color32::WHITE,
            );
        }

        if show_cursor {
            let row = cursor.point.line.0 + offset;
            let rect = Rect::from_min_size(
                pos2(
                    area.min.x + cursor.point.column.0 as f32 * size.0,
                    area.min.y + row as f32 * size.1,
                ),
                vec2(size.0, size.1),
            );
            if focused {
                painter.rect_filled(rect, 0.0, palette::CURSOR);
            } else {
                painter.rect_stroke(
                    rect,
                    0.0,
                    egui::Stroke::new(1.0, palette::CURSOR),
                    egui::StrokeKind::Inside,
                );
            }
        }
        let _ = term.columns();
    }
}

/// Without a window: runs the program in the PTY, then prints the screen as the terminal sees it,
/// how many wake-ups came, and how long a long output took to parse.
fn check(program: String, args: Vec<String>) {
    let ctx = egui::Context::default();
    let started = Instant::now();
    let app = App::new(&ctx, program, args).expect("pty");
    let mut last = 0;
    // Wait until the program has ended (or 20 s).
    while started.elapsed().as_secs() < 20 {
        std::thread::sleep(std::time::Duration::from_millis(100));
        let shared = app.shared.lock().unwrap();
        if shared.exited.is_some() {
            drop(shared);
            // The reader may still be parsing the last output.
            std::thread::sleep(std::time::Duration::from_millis(500));
            break;
        }
        last = shared.wakeups;
    }
    let term = app.term.lock();
    let mut lines = vec![String::new(); term.screen_lines()];
    let mut colored = 0;
    for indexed in term.grid().display_iter() {
        let row = indexed.point.line.0;
        if row >= 0 && (row as usize) < lines.len() {
            lines[row as usize].push(indexed.cell.c);
            if !matches!(
                indexed.cell.fg,
                alacritty_terminal::vte::ansi::Color::Named(
                    alacritty_terminal::vte::ansi::NamedColor::Foreground
                )
            ) {
                colored += 1;
            }
        }
    }
    for line in lines {
        println!("|{}", line.trim_end());
    }
    let shared = app.shared.lock().unwrap();
    println!(
        "--- {} s, wakeups {} (last seen {}), history {} lines, colored cells {}, exit {:?}, title {:?}",
        started.elapsed().as_secs_f32(),
        shared.wakeups,
        last,
        term.grid().history_size(),
        colored,
        shared.exited,
        shared.title,
    );
}

fn main() -> eframe::Result {
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let checking = args.first().is_some_and(|a| a == "--check");
    if checking {
        args.remove(0);
    }
    let program = if args.is_empty() {
        "cmd.exe".to_owned()
    } else {
        let first = args.remove(0);
        if first == "ssh" {
            let root = std::env::var("SystemRoot").unwrap_or_else(|_| "C:\\Windows".into());
            format!("{root}\\System32\\OpenSSH\\ssh.exe")
        } else {
            first
        }
    };
    if checking {
        check(program, args);
        return Ok(());
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Spike terminale — HostCon")
            .with_inner_size([900.0, 560.0]),
        ..Default::default()
    };
    eframe::run_native(
        "spike-ssh-terminal",
        options,
        Box::new(move |cc| {
            // egui closes the app on Ctrl+Q and zooms on Ctrl+plus/minus: in a terminal those
            // keys belong to the program.
            cc.egui_ctx.options_mut(|o| {
                o.quit_shortcuts.clear();
                o.zoom_with_keyboard = false;
            });
            let app = App::new(&cc.egui_ctx, program, args)?;
            Ok(Box::new(app))
        }),
    )
}

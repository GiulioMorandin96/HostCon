//! Draws a terminal in a tab and hands it the keyboard and the mouse: keys and pasted text go
//! to the program, the wheel scrolls back, dragging selects, Ctrl+C copies the selection (or
//! interrupts when nothing is selected). It does not start or end programs: see
//! `session::terminal`. Mouse reporting to the program (clicks in `htop`, `mc`) is not done.

use alacritty_terminal::grid::Scroll;
use alacritty_terminal::index::{Column, Line, Point, Side};
use alacritty_terminal::selection::{Selection, SelectionType};
use alacritty_terminal::term::TermMode;
use alacritty_terminal::term::cell::Flags;
use alacritty_terminal::vte::ansi::Rgb;
use eframe::egui::{
    self, Color32, FontId, Key, Pos2, Rect, Sense, Stroke, StrokeKind, pos2, text::LayoutJob, vec2,
};

use crate::session::palette;
use crate::session::terminal::{GridSize, Terminal, altgr_text};
use crate::session::terminal_keys;

const FONT_SIZE: f32 = 14.0;
/// Lines scrolled by one notch of the wheel.
const WHEEL_LINES: i32 = 3;

pub const BACKGROUND: Color32 = color(palette::BACKGROUND);

const fn color(c: Rgb) -> Color32 {
    Color32::from_rgb(c.r, c.g, c.b)
}

/// What the view remembers between frames.
#[derive(Debug, Default)]
pub struct TerminalView {
    /// A selection is being dragged.
    selecting: bool,
}

fn font() -> FontId {
    FontId::monospace(FONT_SIZE)
}

/// Width and height of a cell, in points.
fn cell_size(ui: &egui::Ui) -> (f32, f32) {
    let font = font();
    ui.fonts_mut(|f| (f.glyph_width(&font, 'M'), f.row_height(&font)))
}

/// How many cells fit in `area`.
pub fn grid_size(ui: &egui::Ui, area: Rect) -> GridSize {
    let (width, height) = cell_size(ui);
    let fit = |length: f32, cell: f32, min: u16| {
        let cells = (length / cell).floor();
        if cells.is_finite() {
            (cells.clamp(0.0, f32::from(u16::MAX)) as u16).max(min)
        } else {
            min
        }
    };
    let ppp = ui.ctx().pixels_per_point();
    GridSize {
        columns: fit(area.width(), width, 2),
        lines: fit(area.height(), height, 1),
        cell_width: (width * ppp).round() as u16,
        cell_height: (height * ppp).round() as u16,
    }
}

/// Draws `terminal` over the space left in `ui`. With `keyboard` the terminal takes the
/// keys, Tab, arrows and Esc included.
pub fn show(ui: &mut egui::Ui, terminal: &Terminal, view: &mut TerminalView, keyboard: Keyboard) {
    let area = ui.available_rect_before_wrap();
    let response = ui.allocate_rect(area, Sense::click_and_drag());
    let size = grid_size(ui, area);
    terminal.resize(size);
    let cell = cell_size(ui);

    if keyboard == Keyboard::CopyOnly {
        copy(ui, terminal);
    }
    let keyboard = keyboard == Keyboard::Program;
    if keyboard {
        response.request_focus();
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    tab: true,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: true,
                },
            );
        });
    }
    let focused = keyboard && response.has_focus();
    if focused {
        keys(ui, terminal, size);
    }
    if response.hovered() {
        wheel(ui, terminal, cell.1, size.lines);
    }
    select(ui, terminal, view, &response, area, cell, size);
    paint(ui, terminal, area, cell, focused);
}

/// Who gets the keys while the terminal is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Keyboard {
    /// The program: all keys.
    Program,
    /// The program has ended: Ctrl+C still copies the selection.
    CopyOnly,
    /// Something else (a dialog).
    None,
}

/// Copies the selection, if any; `true` when something was copied.
fn copy_selection(ui: &egui::Ui, terminal: &Terminal) -> bool {
    let selected = {
        let mut grid = terminal.grid();
        let text = grid.selection_to_string().filter(|t| !t.is_empty());
        if text.is_some() {
            grid.selection = None;
        }
        text
    };
    selected.map(|text| ui.ctx().copy_text(text)).is_some()
}

fn copy(ui: &egui::Ui, terminal: &Terminal) {
    if ui.input(|i| i.events.iter().any(|e| matches!(e, egui::Event::Copy))) {
        copy_selection(ui, terminal);
    }
}

fn keys(ui: &egui::Ui, terminal: &Terminal, size: GridSize) {
    let events = ui.input(|i| i.events.clone());
    let mode = *terminal.grid().mode();
    let send = |bytes: Vec<u8>| {
        terminal.grid().scroll_display(Scroll::Bottom);
        terminal.write(bytes);
    };
    for event in events {
        match event {
            egui::Event::Copy | egui::Event::Cut => {
                // Nothing selected: the key is the program's (interrupt, or cut in nano).
                if !copy_selection(ui, terminal) {
                    let control = if event == egui::Event::Copy {
                        0x03
                    } else {
                        0x18
                    };
                    send(vec![control]);
                }
            }
            egui::Event::Paste(text) => {
                send(terminal_keys::paste(
                    &text,
                    mode.contains(TermMode::BRACKETED_PASTE),
                ));
            }
            egui::Event::Text(text) => send(text.into_bytes()),
            egui::Event::Key {
                key,
                physical_key,
                pressed: true,
                modifiers,
                ..
            } => {
                let altgr = (modifiers.ctrl && modifiers.alt)
                    .then(|| altgr_text(physical_key.unwrap_or(key), modifiers.shift))
                    .flatten();
                if let Some(text) = altgr {
                    send(text.into_bytes());
                } else if modifiers.shift && matches!(key, Key::PageUp | Key::PageDown) {
                    let page = i32::from(size.lines);
                    let delta = if key == Key::PageUp { page } else { -page };
                    terminal.grid().scroll_display(Scroll::Delta(delta));
                } else if let Some(bytes) =
                    terminal_keys::key(key, modifiers, mode.contains(TermMode::APP_CURSOR))
                {
                    send(bytes);
                }
            }
            _ => {}
        }
    }
}

/// The wheel scrolls back through the history.
fn wheel(ui: &egui::Ui, terminal: &Terminal, cell_height: f32, lines: u16) {
    let notches: f32 = ui.input(|i| {
        i.events
            .iter()
            .filter_map(|e| match e {
                egui::Event::MouseWheel { unit, delta, .. } => Some(match unit {
                    egui::MouseWheelUnit::Point => delta.y / cell_height,
                    egui::MouseWheelUnit::Line => delta.y,
                    egui::MouseWheelUnit::Page => delta.y * f32::from(lines),
                }),
                _ => None,
            })
            .sum()
    });
    if notches != 0.0 {
        let notches = if notches.abs() < 1.0 {
            notches.signum()
        } else {
            notches.round()
        };
        terminal
            .grid()
            .scroll_display(Scroll::Delta(notches as i32 * WHEEL_LINES));
    }
}

/// The cell under `pos`, and which half of it.
fn cell_at(
    pos: Pos2,
    area: Rect,
    cell: (f32, f32),
    size: GridSize,
    offset: usize,
) -> (Point, Side) {
    let column = ((pos.x - area.min.x) / cell.0).floor().max(0.0) as usize;
    let line = ((pos.y - area.min.y) / cell.1).floor().max(0.0) as usize;
    let column = column.min(usize::from(size.columns) - 1);
    let line = line.min(usize::from(size.lines) - 1);
    let side = if (pos.x - area.min.x) % cell.0 < cell.0 / 2.0 {
        Side::Left
    } else {
        Side::Right
    };
    let line = i32::try_from(line).unwrap_or(0) - i32::try_from(offset).unwrap_or(0);
    (Point::new(Line(line), Column(column)), side)
}

/// Dragging selects text; a click clears the selection.
fn select(
    ui: &egui::Ui,
    terminal: &Terminal,
    view: &mut TerminalView,
    response: &egui::Response,
    area: Rect,
    cell: (f32, f32),
    size: GridSize,
) {
    let offset = terminal.grid().grid().display_offset();
    if response.drag_started() {
        // Where the button went down: the drag is reported only after the mouse moved.
        if let Some(pos) = ui.input(|i| i.pointer.press_origin()) {
            let (point, side) = cell_at(pos, area, cell, size, offset);
            terminal.grid().selection = Some(Selection::new(SelectionType::Simple, point, side));
            view.selecting = true;
        }
    } else if response.dragged() && view.selecting {
        if let Some(pos) = response.interact_pointer_pos() {
            let (point, side) = cell_at(pos, area, cell, size, offset);
            if let Some(selection) = terminal.grid().selection.as_mut() {
                selection.update(point, side);
            }
        }
    } else if response.drag_stopped() {
        view.selecting = false;
    } else if response.clicked() {
        terminal.grid().selection = None;
    }
}

fn paint(ui: &egui::Ui, terminal: &Terminal, area: Rect, cell: (f32, f32), focused: bool) {
    let painter = ui.painter_at(area);
    let font = font();
    let grid = terminal.grid();
    let content = grid.renderable_content();
    let offset = i32::try_from(content.display_offset).unwrap_or(0);
    let colors = content.colors;
    let selection = content.selection;
    let cursor = content.cursor.point;
    let show_cursor = content.mode.contains(TermMode::SHOW_CURSOR) && offset == 0;
    let lines = usize::from(terminal.size().lines);

    let mut rows: Vec<LayoutJob> = (0..lines).map(|_| LayoutJob::default()).collect();
    for indexed in content.display_iter {
        let item = indexed.cell;
        let Ok(row) = usize::try_from(indexed.point.line.0 + offset) else {
            continue;
        };
        if row >= rows.len() || item.flags.contains(Flags::WIDE_CHAR_SPACER) {
            continue;
        }
        let bold = item.flags.contains(Flags::BOLD);
        let mut fg = color(palette::resolve(item.fg, colors, true, bold));
        let mut bg = color(palette::resolve(item.bg, colors, false, false));
        if item.flags.contains(Flags::INVERSE) {
            std::mem::swap(&mut fg, &mut bg);
        }
        if selection.is_some_and(|s| s.contains(indexed.point)) {
            bg = color(palette::SELECTION);
        }
        // A block cursor in negative: the character under it stays readable.
        if focused && show_cursor && indexed.point == cursor {
            bg = color(palette::FOREGROUND);
            fg = BACKGROUND;
        }
        let x = area.min.x + indexed.point.column.0 as f32 * cell.0;
        let y = area.min.y + row as f32 * cell.1;
        let width = if item.flags.contains(Flags::WIDE_CHAR) {
            2.0
        } else {
            1.0
        };
        if bg != BACKGROUND {
            painter.rect_filled(
                Rect::from_min_size(pos2(x, y), vec2(cell.0 * width, cell.1)),
                0.0,
                bg,
            );
        }
        if item.flags.contains(Flags::HIDDEN) {
            fg = bg;
        }
        let format = egui::TextFormat {
            font_id: font.clone(),
            color: fg,
            italics: item.flags.contains(Flags::ITALIC),
            underline: if item.flags.intersects(Flags::ALL_UNDERLINES) {
                Stroke::new(1.0, fg)
            } else {
                Stroke::NONE
            },
            strikethrough: if item.flags.contains(Flags::STRIKEOUT) {
                Stroke::new(1.0, fg)
            } else {
                Stroke::NONE
            },
            ..Default::default()
        };
        let mut text = [0u8; 4];
        rows[row].append(item.c.encode_utf8(&mut text), 0.0, format);
    }
    drop(grid);
    for (row, job) in rows.into_iter().enumerate() {
        let galley = ui.fonts_mut(|f| f.layout_job(job));
        painter.galley(
            pos2(area.min.x, area.min.y + row as f32 * cell.1),
            galley,
            Color32::WHITE,
        );
    }
    if show_cursor
        && !focused
        && let Ok(row) = usize::try_from(cursor.line.0)
    {
        let rect = Rect::from_min_size(
            pos2(
                area.min.x + cursor.column.0 as f32 * cell.0,
                area.min.y + row as f32 * cell.1,
            ),
            vec2(cell.0, cell.1),
        );
        painter.rect_stroke(
            rect,
            0.0,
            Stroke::new(1.0, color(palette::FOREGROUND)),
            StrokeKind::Inside,
        );
    }
}

//! Draws the window: tab strip, Dashboard (side list + connection cards), what lies under a
//! session window, and dialogs. It never changes the catalog: it returns `Action`s for `app`.
//! The session windows themselves are placed by `app`, over the area left free here.

use eframe::egui::{
    self, Align, Color32, CornerRadius, Key, Layout, Modifiers, RichText, Sense, StrokeKind,
    UiBuilder, vec2,
};

use crate::app::{
    Action, Dialog, ExportForm, FolderForm, HostConApp, HostForm, MessageKind, ProfileForm,
    QuickProfileForm, SettingsForm, UnlockForm, UpdateState, title_with_version,
};
use crate::export::{self, Backup};
use crate::import::{Plan, Source};
use crate::model::{Catalog, FolderIcon, Host, Id, Protocol};
use crate::reachability::Reach;
use crate::secrets::Profile;
use crate::settings::{Accent, StartView, Theme};
use crate::terminal_view::{self, Keyboard};
use crate::text;
use crate::view::{self, Filter};

/// A 16:9 preview on top (133 points), the text below (74).
const CARD_SIZE: egui::Vec2 = vec2(236.0, 207.0);
const SIDE_WIDTH: f32 = 190.0;
/// The dot of a host that answered.
const REACH_UP: Color32 = Color32::from_rgb(0x3a, 0xb0, 0x5c);
/// The gold of the star on the cards of favorite hosts.
const FAVORITE_STAR: Color32 = Color32::from_rgb(0xf5, 0xb8, 0x2e);

pub fn draw(app: &mut HostConApp, root: &mut egui::Ui) -> Vec<Action> {
    let mut actions = Vec::new();

    shortcuts(app, root, &mut actions);

    // Files dropped on the window are imported (mRemoteNG or `.rdp`).
    if app.dialog.is_none() && !app.importing() {
        let dropped: Vec<std::path::PathBuf> = root.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .map(|f| f.path().to_path_buf())
                .filter(|p| !p.as_os_str().is_empty())
                .collect()
        });
        if !dropped.is_empty() {
            actions.push(Action::ImportFiles(dropped));
        }
    }

    egui::Panel::top("tabs").show(root, |ui| tab_strip(app, ui, &mut actions));

    if let Some(message) = &app.message {
        egui::Panel::bottom("problem").show(root, |ui| {
            ui.horizontal(|ui| {
                if ui.small_button("×").on_hover_text(text::CLOSE).clicked() {
                    actions.push(Action::DismissNotice);
                }
                let color = match message.kind {
                    MessageKind::Error => ui.visuals().error_fg_color,
                    MessageKind::Info => ui.visuals().text_color(),
                };
                ui.add(egui::Label::new(RichText::new(&message.text).color(color)));
            });
        });
    }

    // What is left is the session area: the session window of the tab in front goes there.
    app.session_area = root.available_rect_before_wrap();
    app.terminal_grid = terminal_view::grid_size(root, app.session_area);
    let keyboard = app.terminal_has_keyboard();
    match app.active.filter(|index| *index < app.tabs.len()) {
        Some(index) if app.tabs[index].is_terminal() => {
            let tab = &mut app.tabs[index];
            if let Some(reason) = &tab.ended {
                egui::Panel::bottom("ended").show(root, |ui| {
                    ui.horizontal(|ui| {
                        ui.label(reason);
                        ended_buttons(ui, index, &mut actions);
                    });
                });
            }
            egui::CentralPanel::default()
                .frame(egui::Frame::NONE.fill(terminal_view::BACKGROUND))
                .show(root, |ui| {
                    if let Some(terminal) = &tab.terminal {
                        // After the end only the screen is left: it can still be copied.
                        let keyboard = match (keyboard, tab.ended.is_none()) {
                            (false, _) => Keyboard::None,
                            (true, true) => Keyboard::Program,
                            (true, false) => Keyboard::CopyOnly,
                        };
                        terminal_view::show(ui, terminal, &mut tab.view, keyboard);
                    }
                });
        }
        Some(index) => {
            let tab = &app.tabs[index];
            egui::CentralPanel::default().show(root, |ui| {
                session_view(ui, index, tab.ended.as_deref(), &mut actions)
            });
        }
        None => dashboard(app, root, &mut actions),
    }

    dialog(app, root.ctx(), &mut actions);
    actions
}

/// The keyboard shortcuts (listed in `text::SHORTCUT_LIST`). Taken before anything is drawn,
/// so that the terminal does not get them. None while a dialog is open.
fn shortcuts(app: &mut HostConApp, root: &mut egui::Ui, actions: &mut Vec<Action>) {
    if app.dialog.is_some() {
        return;
    }
    let pressed =
        |modifiers: Modifiers, key: Key| root.input_mut(|i| i.consume_key(modifiers, key));
    // Shift first: without it, Ctrl+Tab would also match Ctrl+Maiusc+Tab.
    if pressed(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab) {
        actions.push(Action::PreviousTab);
    } else if pressed(Modifiers::CTRL, Key::Tab) {
        actions.push(Action::NextTab);
    }
    if pressed(Modifiers::CTRL, Key::F4)
        && let Some(index) = app.active
    {
        actions.push(Action::CloseTab(index));
    }
    // In a terminal these keys belong to the program (Ctrl+K cuts the line, Ctrl+N is the
    // next command in the history).
    if app.terminal_has_keyboard() {
        return;
    }
    if pressed(Modifiers::CTRL, Key::K) {
        actions.push(Action::ShowDashboard);
        app.focus_search = true;
    }
    if pressed(Modifiers::CTRL, Key::N) {
        actions.push(Action::NewHost);
    }
    if pressed(Modifiers::CTRL, Key::Comma) {
        actions.push(Action::ShowSettings);
    }
}

/// On the left the tabs (Dashboard and the sessions), on the right the commands: what can be
/// done with the session in front, then those of the whole app. Tabs and commands look
/// different: a tab is a box (the one in front is lit and underlined), a command is bare text
/// that shows its frame only under the mouse. No tooltips while a session is in front: they
/// would open under the session window. The commands open dialogs, which hide the session
/// window.
fn tab_strip(app: &HostConApp, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        if tab(ui, text::DASHBOARD, app.active.is_none(), false).select {
            actions.push(Action::ShowDashboard);
        }
        for (index, session) in app.tabs.iter().enumerate() {
            let clicked = tab(ui, &session.title, app.active == Some(index), true);
            if clicked.select {
                actions.push(Action::SelectTab(index));
            }
            if clicked.close {
                actions.push(Action::CloseTab(index));
            }
        }
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            if ui.add(command(text::SETTINGS)).clicked() {
                actions.push(Action::ShowSettings);
            }
            let import = ui.add_enabled(!app.importing(), command(text::IMPORT));
            let import = if app.active.is_none() {
                import.on_disabled_hover_text(text::IMPORT_READING)
            } else {
                import
            };
            if import.clicked() {
                actions.push(Action::Import);
            }
            if ui.add(command(text::PROFILES)).clicked() {
                actions.push(Action::ShowProfiles);
            }
            let Some(index) = app.active.filter(|index| *index < app.tabs.len()) else {
                return;
            };
            ui.separator();
            if ui.add(command(text::OPEN_EXTERNAL)).clicked() {
                actions.push(Action::MoveOutside(index));
            }
            let session = &app.tabs[index];
            if session.ended.is_none()
                && !session.is_terminal()
                && ui.add(command(text::FULL_SCREEN)).clicked()
            {
                actions.push(Action::FullScreen(index));
            }
        });
    });
}

/// A command of the tab strip: text only, framed under the mouse.
fn command(label: &str) -> egui::Button<'_> {
    egui::Button::new(label).frame_when_inactive(false)
}

/// What was clicked on a tab.
struct TabClick {
    select: bool,
    /// × or a middle click.
    close: bool,
}

/// A tab of the strip: a box with the title and, when `closable`, a × inside it. The tab in
/// front is filled and underlined with the accent colour.
fn tab(ui: &mut egui::Ui, title: &str, selected: bool, closable: bool) -> TabClick {
    const PADDING: f32 = 10.0;
    const CLOSE_SIZE: f32 = 16.0;
    let visuals = ui.visuals().clone();
    let text_color = if selected {
        visuals.strong_text_color()
    } else {
        visuals.text_color()
    };
    let font = egui::TextStyle::Button.resolve(ui.style());
    let galley = ui
        .painter()
        .layout_no_wrap(title.to_owned(), font, text_color);
    let close_width = if closable { CLOSE_SIZE + 2.0 } else { 0.0 };
    let size = vec2(
        PADDING * 2.0 + galley.size().x + close_width,
        ui.spacing().interact_size.y + 6.0,
    );
    let (rect, response) = ui.allocate_exact_size(size, Sense::click());
    response.widget_info(|| egui::WidgetInfo::selected(egui::Role::Tab, true, selected, title));

    let radius = CornerRadius::same(5);
    if selected {
        ui.painter()
            .rect_filled(rect, radius, visuals.widgets.inactive.weak_bg_fill);
        let line =
            egui::Rect::from_min_max(rect.left_bottom() - vec2(0.0, 2.0), rect.right_bottom());
        ui.painter().rect_filled(
            line.shrink2(vec2(4.0, 0.0)),
            CornerRadius::same(1),
            visuals.selection.bg_fill,
        );
    } else {
        let fill = if response.hovered() {
            visuals.widgets.hovered.weak_bg_fill
        } else {
            Color32::TRANSPARENT
        };
        ui.painter().rect(
            rect,
            radius,
            fill,
            visuals.widgets.noninteractive.bg_stroke,
            StrokeKind::Inside,
        );
    }
    let text_pos = egui::pos2(
        rect.left() + PADDING,
        rect.center().y - galley.size().y / 2.0,
    );
    ui.painter().galley(text_pos, galley, text_color);

    let mut close = response.middle_clicked();
    if closable {
        let center = egui::pos2(
            rect.right() - PADDING / 2.0 - CLOSE_SIZE / 2.0,
            rect.center().y,
        );
        let close_rect = egui::Rect::from_center_size(center, vec2(CLOSE_SIZE, CLOSE_SIZE));
        let button = ui.interact(close_rect, response.id.with("close"), Sense::click());
        button.widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, "×"));
        let color = if button.hovered() {
            ui.painter().circle_filled(
                center,
                CLOSE_SIZE / 2.0,
                visuals.widgets.active.weak_bg_fill,
            );
            visuals.strong_text_color()
        } else {
            visuals.weak_text_color()
        };
        ui.painter().text(
            center,
            egui::Align2::CENTER_CENTER,
            "×",
            egui::FontId::proportional(14.0),
            color,
        );
        close |= button.clicked();
    }
    TabClick {
        select: response.clicked() && !close,
        close,
    }
}

/// Under the session window: seen while connecting, and when the session has ended.
fn session_view(ui: &mut egui::Ui, index: usize, ended: Option<&str>, actions: &mut Vec<Action>) {
    let Some(reason) = ended else {
        ui.centered_and_justified(|ui| ui.weak(text::CONNECTING));
        return;
    };
    ui.vertical_centered(|ui| {
        ui.add_space(ui.available_height() / 3.0);
        ui.label(reason);
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            // Centre the three buttons in the row.
            let width = 330.0_f32.min(ui.available_width());
            ui.add_space((ui.available_width() - width) / 2.0);
            ended_buttons(ui, index, actions);
        });
    });
}

/// What can be done with a tab whose session has ended.
fn ended_buttons(ui: &mut egui::Ui, index: usize, actions: &mut Vec<Action>) {
    if ui.button(text::RECONNECT).clicked() {
        actions.push(Action::Reconnect(index));
    }
    if ui.button(text::OPEN_EXTERNAL).clicked() {
        actions.push(Action::MoveOutside(index));
    }
    if ui.button(text::CLOSE).clicked() {
        actions.push(Action::CloseTab(index));
    }
}

fn dashboard(app: &mut HostConApp, root: &mut egui::Ui, actions: &mut Vec<Action>) {
    egui::Panel::left("groups")
        .resizable(false)
        .exact_size(SIDE_WIDTH)
        .show(root, |ui| side_list(app, ui, actions));

    egui::CentralPanel::default().show(root, |ui| {
        ui.horizontal(|ui| {
            let search = ui.add(
                egui::TextEdit::singleline(&mut app.search)
                    .hint_text(text::SEARCH_HINT)
                    .desired_width(280.0),
            );
            if std::mem::take(&mut app.focus_search) {
                search.request_focus();
            }
            let enter = search.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
            // `rdp 10.0.0.5`, `ssh root@host`: Enter connects to it rather than to a result.
            if enter {
                if let Some(host) = view::quick_connect(&app.search) {
                    actions.push(Action::QuickConnect(Box::new(host)));
                } else if let Some(first) =
                    view::visible_hosts(&app.catalog, app.filter, &app.search).first()
                {
                    actions.push(Action::OpenHost(first.id));
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if ui.button(text::NEW_HOST).clicked() {
                    actions.push(Action::NewHost);
                }
            });
        });
        ui.add_space(6.0);

        let quick = view::quick_connect(&app.search);
        let has_quick = quick.is_some();
        if let Some(host) = quick {
            if ui.button(text::quick_connect(&host.name)).clicked() {
                actions.push(Action::QuickConnect(Box::new(host)));
            }
            ui.add_space(6.0);
        }

        let hosts = view::visible_hosts(&app.catalog, app.filter, &app.search);
        if hosts.is_empty() && has_quick {
            return;
        }
        if hosts.is_empty() {
            let message = if app.catalog.hosts().is_empty() {
                format!("{}\n\n{}", title_with_version(), text::EMPTY_CATALOG)
            } else if !app.search.trim().is_empty() {
                text::EMPTY_SEARCH.to_owned()
            } else {
                text::EMPTY_GROUP.to_owned()
            };
            ui.centered_and_justified(|ui| ui.weak(message));
            return;
        }
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing = vec2(8.0, 8.0);
                    for host in hosts {
                        let preview = app.previews.get(&host.id);
                        card(ui, &app.catalog, host, app.reach(host.id), preview, actions);
                    }
                });
            });
    });
}

fn side_list(app: &HostConApp, ui: &mut egui::Ui, actions: &mut Vec<Action>) {
    let searching = !app.search.trim().is_empty();
    let mut group = |ui: &mut egui::Ui, filter: Filter, label: egui::WidgetText| {
        let selected = !searching && app.filter == filter;
        let response = ui.selectable_label(selected, label);
        if response.clicked() {
            actions.push(Action::SelectFilter(filter));
        }
        response
    };

    ui.add_space(4.0);
    let all = app.catalog.hosts().len();
    group(ui, Filter::All, format!("{} ({all})", text::ALL).into());
    let favorites = app.catalog.favorites().count();
    group(
        ui,
        Filter::Favorites,
        format!("{} ({favorites})", text::FAVORITES).into(),
    );

    ui.add_space(8.0);
    let mut folder_actions = Vec::new();
    ui.horizontal(|ui| {
        ui.weak(text::FOLDERS);
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui
                .small_button(text::NEW_FOLDER)
                .on_hover_text(text::NEW_FOLDER_HINT)
                .clicked()
            {
                folder_actions.push(Action::NewFolder(None));
            }
        });
    });
    egui::ScrollArea::vertical().show(ui, |ui| {
        for (id, depth) in view::folder_tree(&app.catalog) {
            let Some(folder) = app.catalog.folder(id) else {
                continue;
            };
            ui.horizontal(|ui| {
                ui.add_space(12.0 * depth as f32);
                let label = icon_text(ui, folder.icon, folder.icon_color, &folder.name, None);
                let response = group(ui, Filter::Folder(id), label);
                response.context_menu(|ui| {
                    if ui.button(text::NEW_SUBFOLDER).clicked() {
                        folder_actions.push(Action::NewFolder(Some(id)));
                        ui.close();
                    }
                    if ui.button(text::EDIT).clicked() {
                        folder_actions.push(Action::EditFolder(id));
                        ui.close();
                    }
                    if ui.button(text::DELETE).clicked() {
                        folder_actions.push(Action::AskDeleteFolder(id));
                        ui.close();
                    }
                });
            });
        }
    });
    actions.extend(folder_actions);
}

/// The part of a picture that fills a frame of another shape: the middle, cut on two sides.
fn cover_uv(picture: f32, frame: f32) -> egui::Rect {
    if !(picture > 0.0 && frame > 0.0) {
        return egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0));
    }
    let (width, height) = if picture > frame {
        (frame / picture, 1.0)
    } else {
        (1.0, picture / frame)
    };
    egui::Rect::from_center_size(egui::pos2(0.5, 0.5), vec2(width, height))
}

/// One connection: the preview of its remote desktop, protocol, name, address, and how it
/// answered the last check (a dot at the bottom right). Double click connects, right click
/// opens the menu.
fn card(
    ui: &mut egui::Ui,
    catalog: &Catalog,
    host: &Host,
    reach: Option<Reach>,
    preview: Option<&egui::TextureHandle>,
    actions: &mut Vec<Action>,
) {
    let (rect, mut response) = ui.allocate_exact_size(CARD_SIZE, Sense::click());
    let visuals = ui.visuals();
    let fill = if response.hovered() {
        visuals.widgets.hovered.weak_bg_fill
    } else {
        visuals.faint_bg_color
    };
    ui.painter().rect(
        rect,
        CornerRadius::same(6),
        fill,
        visuals.widgets.noninteractive.bg_stroke,
        StrokeKind::Inside,
    );
    response
        .widget_info(|| egui::WidgetInfo::labeled(egui::Role::Button, true, host.name.as_str()));
    // The remote desktop as last seen, or an empty frame with the protocol: all cards alike.
    let (picture, text_rect) =
        rect.split_top_bottom_at_y(rect.top() + (CARD_SIZE.x * 9.0 / 16.0).round());
    let picture = picture.shrink(1.0);
    let top = CornerRadius {
        nw: 5,
        ne: 5,
        sw: 0,
        se: 0,
    };
    match preview {
        Some(texture) => {
            egui::Image::new(texture)
                .uv(cover_uv(texture.aspect_ratio(), picture.aspect_ratio()))
                .corner_radius(top)
                .paint_at(ui, picture);
        }
        None => {
            ui.painter()
                .rect_filled(picture, top, ui.visuals().extreme_bg_color);
            ui.painter().text(
                picture.center(),
                egui::Align2::CENTER_CENTER,
                text::protocol(host.protocol),
                egui::FontId::proportional(13.0),
                ui.visuals().weak_text_color(),
            );
        }
    }
    if host.favorite {
        // A dark disc under the star keeps it readable over any remote desktop.
        let center = picture.right_top() + vec2(-14.0, 14.0);
        ui.painter()
            .circle_filled(center, 10.0, Color32::from_black_alpha(110));
        paint_star(ui.painter(), center, 7.5, FAVORITE_STAR);
    }
    let rect = text_rect;
    if let Some(reach) = reach {
        let center = rect.right_bottom() + vec2(-12.0, -12.0);
        match reach {
            Reach::Up => ui.painter().circle_filled(center, 4.0, REACH_UP),
            Reach::Down => ui.painter().circle_stroke(
                center,
                3.5,
                egui::Stroke::new(1.2, ui.visuals().weak_text_color()),
            ),
        };
        response = response.on_hover_text(text::reach(reach, host.effective_port()));
    }

    let mut content = ui.new_child(
        UiBuilder::new()
            .max_rect(rect.shrink(10.0))
            .layout(Layout::top_down(Align::Min)),
    );
    // Text inside the card must not catch the mouse: a double click anywhere on it connects.
    content.style_mut().interaction.selectable_labels = false;
    content.horizontal(|ui| {
        ui.label(
            RichText::new(text::protocol(host.protocol))
                .small()
                .strong()
                .color(protocol_color(host.protocol)),
        );
        ui.add(egui::Label::new(RichText::new(&host.name).strong()).truncate());
    });
    let address = match host.port {
        Some(port) => format!("{}:{port}", host.address),
        None => host.address.clone(),
    };
    content.add(egui::Label::new(RichText::new(address).weak()).truncate());
    let place = view::folder_path(catalog, host.folder);
    content.add(egui::Label::new(RichText::new(place).small().weak()).truncate());

    if response.double_clicked() {
        actions.push(Action::OpenHost(host.id));
    }
    response.context_menu(|ui| host_menu(ui, catalog, host, actions));
}

/// A filled five-pointed star: the pentagon in the middle and a triangle for each point, as
/// egui fills only convex shapes.
fn paint_star(painter: &egui::Painter, center: egui::Pos2, radius: f32, color: Color32) {
    let inner = radius * 0.382;
    let point = |r: f32, step: usize| {
        let angle = -std::f32::consts::FRAC_PI_2 + step as f32 * std::f32::consts::PI / 5.0;
        center + vec2(angle.cos(), angle.sin()) * r
    };
    let middle: Vec<_> = (0..5).map(|i| point(inner, 2 * i + 1)).collect();
    for i in 0..5 {
        let triangle = vec![middle[(i + 4) % 5], point(radius, 2 * i), middle[i]];
        painter.add(egui::Shape::convex_polygon(
            triangle,
            color,
            egui::Stroke::NONE,
        ));
    }
    painter.add(egui::Shape::convex_polygon(
        middle,
        color,
        egui::Stroke::NONE,
    ));
}

fn host_menu(ui: &mut egui::Ui, catalog: &Catalog, host: &Host, actions: &mut Vec<Action>) {
    let mut pick = |ui: &mut egui::Ui, label: egui::WidgetText, action: Action| {
        if ui.button(label).clicked() {
            actions.push(action);
            ui.close();
        }
    };
    pick(ui, text::CONNECT.into(), Action::OpenHost(host.id));
    pick(
        ui,
        text::OPEN_EXTERNAL.into(),
        Action::OpenExternal(host.id),
    );
    pick(ui, text::EDIT.into(), Action::EditHost(host.id));
    pick(ui, text::DUPLICATE.into(), Action::DuplicateHost(host.id));
    let favorite = if host.favorite {
        text::REMOVE_FAVORITE
    } else {
        text::ADD_FAVORITE
    };
    pick(ui, favorite.into(), Action::ToggleFavorite(host.id));
    ui.menu_button(text::MOVE_TO, |ui| {
        for (folder, label) in folder_choices(ui, catalog) {
            if folder != host.folder {
                pick(ui, label, Action::MoveHost(host.id, folder));
            }
        }
    });
    ui.separator();
    pick(ui, text::DELETE.into(), Action::AskDeleteHost(host.id));
}

fn protocol_color(protocol: Protocol) -> Color32 {
    match protocol {
        Protocol::Rdp => Color32::from_rgb(0x3b, 0x82, 0xc4),
        Protocol::Ssh => Color32::from_rgb(0x3a, 0x9a, 0x5c),
        Protocol::Web => Color32::from_rgb(0xc2, 0x7c, 0x2a),
        Protocol::Telnet => Color32::from_rgb(0x7a, 0x6a, 0xa8),
        Protocol::Vnc => Color32::from_rgb(0x2a, 0x9a, 0xa0),
    }
}

/// How a folder icon is drawn: emoji from the Windows fonts, the Windows logo from the font
/// bundled with egui (it is not an emoji).
fn folder_glyph(icon: FolderIcon) -> char {
    match icon {
        FolderIcon::Windows => egui::special_emojis::OS_WINDOWS,
        FolderIcon::Linux => egui::special_emojis::OS_LINUX,
        FolderIcon::Ssh => '🔑',
        FolderIcon::Server => '🖥',
        FolderIcon::Network => '📡',
        FolderIcon::Web => '🌐',
        FolderIcon::Cloud => '☁',
        FolderIcon::Database => '🗄',
        FolderIcon::Security => '🛡',
        FolderIcon::Office => '🏢',
        FolderIcon::Home => '🏠',
        FolderIcon::Star => '⭐',
    }
}

/// The blue of the Windows logo, for the logo among colour icons (it is not an emoji).
const WINDOWS_BLUE: Color32 = Color32::from_rgb(0x00, 0x78, 0xd4);

/// Colour folder icons: only where the system has a colour emoji font egui can draw.
pub const COLOR_ICONS: bool = cfg!(windows);

/// A folder icon followed by `name` (empty for the icon alone), in a button's font. In black
/// and white the icon takes the colour of the text; in colour the emoji keep their own colours
/// (`emoji` loads them) and the Windows logo turns blue. `glyph_size` defaults to the text size.
fn icon_text(
    ui: &egui::Ui,
    icon: Option<FolderIcon>,
    color: bool,
    name: &str,
    glyph_size: Option<f32>,
) -> egui::WidgetText {
    let Some(icon) = icon else {
        return name.into();
    };
    // macOS has no COLR emoji font to read: the icons stay black and white (ADR-0009).
    let color = color && COLOR_ICONS;
    let body = egui::TextStyle::Button.resolve(ui.style());
    let family = if color && icon != FolderIcon::Windows {
        crate::emoji::family()
    } else {
        body.family.clone()
    };
    let tint = if color && icon == FolderIcon::Windows {
        WINDOWS_BLUE
    } else {
        Color32::PLACEHOLDER
    };
    let format = |font_id, color| egui::TextFormat {
        font_id,
        color,
        valign: Align::Center,
        ..Default::default()
    };
    let mut job = egui::text::LayoutJob::default();
    let glyph_font = egui::FontId::new(glyph_size.unwrap_or(body.size), family);
    job.append(
        &folder_glyph(icon).to_string(),
        0.0,
        format(glyph_font, tint),
    );
    if !name.is_empty() {
        job.append(&format!(" {name}"), 0.0, format(body, Color32::PLACEHOLDER));
    }
    job.into()
}

/// "(no folder)" followed by every folder as its full path, after the icon of the folder.
fn folder_choices(ui: &egui::Ui, catalog: &Catalog) -> Vec<(Option<Id>, egui::WidgetText)> {
    let mut choices = vec![(None, text::NO_FOLDER.into())];
    for (id, _) in view::folder_tree(catalog) {
        let path = view::folder_path(catalog, Some(id));
        let (icon, color) = catalog
            .folder(id)
            .map_or((None, false), |f| (f.icon, f.icon_color));
        choices.push((Some(id), icon_text(ui, icon, color, &path, None)));
    }
    choices
}

fn dialog(app: &mut HostConApp, ctx: &egui::Context, actions: &mut Vec<Action>) {
    let Some(dialog) = &mut app.dialog else {
        return;
    };
    let catalog = &app.catalog;
    let profiles = &app.profiles;
    let modal = egui::Modal::new(egui::Id::unique("dialog")).show(ctx, |ui| {
        ui.set_width(380.0);
        // `None`: nothing to confirm, the dialog only closes.
        let confirm_label = match dialog {
            Dialog::Host(form) => {
                host_form(ui, catalog, profiles, form);
                Some(text::SAVE)
            }
            Dialog::Folder(form) => {
                folder_form(ui, profiles, form);
                Some(text::SAVE)
            }
            Dialog::Profiles => {
                profile_list(ui, profiles, actions);
                None
            }
            Dialog::Profile(form) => {
                profile_form(ui, form);
                Some(text::SAVE)
            }
            Dialog::QuickProfile(form) => {
                let name = catalog
                    .host(form.host)
                    .map(|h| h.name.as_str())
                    .unwrap_or("");
                quick_profile_form(ui, name, form);
                Some(text::SAVE)
            }
            Dialog::DeleteProfile(name) => {
                let (folders, hosts) = catalog.credential_users(name);
                ui.label(text::confirm_delete_profile(name, folders, hosts));
                Some(text::DELETE)
            }
            Dialog::DeleteHost(id) => {
                let name = catalog.host(*id).map(|h| h.name.as_str()).unwrap_or("");
                ui.label(text::confirm_delete_host(name));
                Some(text::DELETE)
            }
            Dialog::DeleteFolder(id) => {
                let name = catalog.folder(*id).map(|f| f.name.as_str()).unwrap_or("");
                let inside = catalog.subtree(*id);
                let hosts = catalog
                    .hosts()
                    .iter()
                    .filter(|h| h.folder.is_some_and(|f| inside.contains(&f)))
                    .count();
                ui.label(text::confirm_delete_folder(name, inside.len() - 1, hosts));
                Some(text::DELETE)
            }
            Dialog::Settings(form) => {
                let update = Updates {
                    state: &app.update,
                    can_install: app.can_install,
                    sessions: app.tabs.len(),
                };
                settings_form(ui, catalog, form, &update, actions);
                Some(text::SAVE)
            }
            Dialog::Import(plan) => {
                import_preview(ui, plan);
                // Nothing that HostCon can open: only the reasons are left to read.
                (!plan.hosts.is_empty()).then_some(text::IMPORT_CONFIRM)
            }
            Dialog::Export(form) => {
                export_form(ui, catalog, form);
                Some(text::EXPORT_CONFIRM)
            }
            Dialog::Unlock(form) => {
                unlock_form(ui, form);
                Some(text::UNLOCK_CONFIRM)
            }
            Dialog::Restore(backup) => {
                let empty_here = catalog.hosts().is_empty() && catalog.folders().is_empty();
                restore_preview(ui, backup, empty_here);
                Some(text::IMPORT_CONFIRM)
            }
        };
        ui.add_space(10.0);
        // `Align::Min`: a centred cross axis would take the whole height of the
        // screen and leave the buttons in the middle of an empty dialog.
        ui.with_layout(Layout::right_to_left(Align::Min), |ui| {
            if let Some(label) = confirm_label
                && ui.button(label).clicked()
            {
                actions.push(Action::ConfirmDialog);
            }
            let leave = match (confirm_label, &*dialog) {
                (_, Dialog::QuickProfile(_)) => text::NOT_NOW,
                (Some(_), _) => text::CANCEL,
                (None, _) => text::CLOSE,
            };
            if ui.button(leave).clicked() {
                actions.push(Action::CancelDialog);
            }
        });
    });
    if modal.should_close() && actions.is_empty() {
        actions.push(Action::CancelDialog);
    }
}

/// The few settings, and the list of shortcuts.
fn settings_form(
    ui: &mut egui::Ui,
    catalog: &Catalog,
    form: &mut SettingsForm,
    update: &Updates,
    actions: &mut Vec<Action>,
) {
    ui.heading(text::SETTINGS);
    ui.add_space(6.0);
    // On a low screen the choices scroll, and the buttons below stay in sight.
    let room = (ui.ctx().content_rect().height() - 220.0).max(160.0);
    egui::ScrollArea::vertical()
        .max_height(room)
        .auto_shrink([false, true])
        .show(ui, |ui| settings_choices(ui, catalog, form));
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        if ui.button(text::EXPORT).clicked() {
            actions.push(Action::Export);
        }
        ui.add(egui::Label::new(RichText::new(text::EXPORT_HINT).weak()).wrap());
    });
    ui.add_space(10.0);
    update_row(ui, update, actions);
    if let Some(error) = &form.error {
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
}

/// The settings themselves and the list of shortcuts.
fn settings_choices(ui: &mut egui::Ui, catalog: &Catalog, form: &mut SettingsForm) {
    ui.checkbox(&mut form.reachability, text::SETTING_REACHABILITY);
    ui.weak(text::SETTING_REACHABILITY_HINT);
    ui.add_space(8.0);
    ui.checkbox(&mut form.previews, text::SETTING_PREVIEWS);
    ui.weak(text::SETTING_PREVIEWS_HINT);
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let label = ui.label(text::SETTING_THEME);
        egui::ComboBox::from_id_salt("theme")
            .selected_text(text::theme(form.theme))
            .show_ui(ui, |ui| {
                for theme in [Theme::System, Theme::Dark, Theme::Light] {
                    ui.selectable_value(&mut form.theme, theme, text::theme(theme));
                }
            })
            .response
            .labelled_by(label.id);
        ui.add_space(12.0);
        ui.label(text::SETTING_ACCENT);
        for accent in Accent::ALL {
            if accent_swatch(ui, accent, form.accent == accent).clicked() {
                form.accent = accent;
            }
        }
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let label = ui.label(text::SETTING_START_VIEW);
        let mut choices: Vec<(StartView, egui::WidgetText)> = vec![
            (StartView::All, text::ALL.into()),
            (StartView::Favorites, text::FAVORITES.into()),
        ];
        choices.extend(
            folder_choices(ui, catalog)
                .into_iter()
                .filter_map(|(id, label)| id.map(|id| (StartView::Folder(id), label))),
        );
        // A folder that is gone shows as «Tutte», which is where HostCon starts then.
        if !choices.iter().any(|(view, _)| *view == form.start_view) {
            form.start_view = StartView::All;
        }
        let current = choices
            .iter()
            .find(|(view, _)| *view == form.start_view)
            .map(|(_, label)| label.clone())
            .unwrap_or_default();
        egui::ComboBox::from_id_salt("start_view")
            .selected_text(current)
            .width(240.0)
            .show_ui(ui, |ui| {
                for (view, label) in choices {
                    ui.selectable_value(&mut form.start_view, view, label);
                }
            })
            .response
            .labelled_by(label.id);
    });
    ui.add_space(8.0);
    ui.horizontal(|ui| {
        let label = ui.label(text::SETTING_VNC_VIEWER);
        ui.add(
            egui::TextEdit::singleline(&mut form.vnc_viewer)
                .hint_text(text::SETTING_VNC_VIEWER_HINT)
                .desired_width(320.0),
        )
        .labelled_by(label.id);
    });
    ui.add_space(10.0);
    ui.strong(text::SHORTCUTS);
    egui::Grid::new("shortcuts")
        .num_columns(2)
        .spacing(vec2(12.0, 4.0))
        .show(ui, |ui| {
            for (keys, what) in text::SHORTCUT_LIST {
                ui.monospace(keys);
                ui.label(what);
                ui.end_row();
            }
        });
    ui.weak(text::SHORTCUTS_NOTE);
}

/// What the settings need to know about updates.
struct Updates<'a> {
    state: &'a UpdateState,
    can_install: bool,
    /// Open session tabs, which close with HostCon when it updates.
    sessions: usize,
}

/// The installed version and, only when asked for, whether there is a newer one (ADR-0011).
fn update_row(ui: &mut egui::Ui, update: &Updates, actions: &mut Vec<Action>) {
    ui.horizontal(|ui| {
        ui.label(title_with_version());
        match update.state {
            UpdateState::Idle | UpdateState::UpToDate => {
                if ui
                    .link(text::CHECK_UPDATES)
                    .on_hover_text(text::CHECK_UPDATES_HINT)
                    .clicked()
                {
                    actions.push(Action::CheckUpdates);
                }
                if *update.state == UpdateState::UpToDate {
                    ui.weak(text::UPDATE_NONE);
                }
            }
            UpdateState::Checking => {
                ui.spinner();
                ui.weak(text::UPDATE_CHECKING);
            }
            UpdateState::Available(release) => {
                ui.strong(text::update_available(&release.version.to_string()));
                if ui.link(text::UPDATE_NEWS).clicked() {
                    actions.push(Action::OpenReleases);
                }
            }
            UpdateState::Downloading(_) => {
                ui.spinner();
                ui.weak(text::UPDATE_DOWNLOADING);
            }
        }
    });
    if let UpdateState::Available(_) = update.state {
        ui.horizontal(|ui| {
            let (label, hint) = if update.can_install {
                (text::UPDATE_INSTALL, text::UPDATE_INSTALL_HINT)
            } else {
                (text::UPDATE_DOWNLOAD, text::UPDATE_DOWNLOAD_HINT)
            };
            if ui.button(label).on_hover_text(hint).clicked() {
                actions.push(Action::InstallUpdate);
            }
            if update.can_install && update.sessions > 0 {
                ui.weak(text::UPDATE_SESSIONS_CLOSE);
            }
        });
    }
}

/// A round button in the accent's colour; the chosen one has a ring around it.
fn accent_swatch(ui: &mut egui::Ui, accent: Accent, selected: bool) -> egui::Response {
    let size = ui.spacing().interact_size.y;
    let (rect, response) = ui.allocate_exact_size(vec2(size, size), Sense::click());
    let name = text::accent(accent);
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, selected, name));
    let [r, g, b] = accent.rgb();
    let center = rect.center();
    let radius = size * 0.32;
    ui.painter()
        .circle_filled(center, radius, Color32::from_rgb(r, g, b));
    if selected || response.hovered() {
        let stroke_color = if selected {
            ui.visuals().strong_text_color()
        } else {
            ui.visuals().weak_text_color()
        };
        ui.painter()
            .circle_stroke(center, radius + 3.0, egui::Stroke::new(1.5, stroke_color));
    }
    response.on_hover_text(name)
}

/// Gives the visuals of one theme the accent's colour: the selection (tab in front, chosen
/// items, focused fields) and the links. Blue keeps egui's own colours.
pub fn paint_accent(visuals: &mut egui::Visuals, accent: Accent) {
    let stock = if visuals.dark_mode {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    visuals.selection = stock.selection;
    visuals.hyperlink_color = stock.hyperlink_color;
    if accent == Accent::Blue {
        return;
    }
    let [r, g, b] = accent.rgb();
    let base = Color32::from_rgb(r, g, b);
    if visuals.dark_mode {
        visuals.selection.bg_fill = base.lerp_to_gamma(Color32::BLACK, 0.4);
        visuals.selection.stroke.color = base.lerp_to_gamma(Color32::WHITE, 0.75);
        visuals.hyperlink_color = base.lerp_to_gamma(Color32::WHITE, 0.35);
    } else {
        visuals.selection.bg_fill = base.lerp_to_gamma(Color32::WHITE, 0.55);
        visuals.selection.stroke.color = base.lerp_to_gamma(Color32::BLACK, 0.5);
        visuals.hyperlink_color = base.lerp_to_gamma(Color32::BLACK, 0.15);
    }
}

/// What an import will add: counts first, the list of connections under «Dettagli».
fn import_preview(ui: &mut egui::Ui, plan: &Plan) {
    let mremoteng = plan.source == Source::MRemoteNg;
    ui.heading(text::import_title(mremoteng));
    ui.add_space(6.0);
    let counts: Vec<_> = Protocol::ALL
        .into_iter()
        .map(|p| (p, plan.count(p)))
        .collect();
    ui.label(text::import_hosts(&counts));
    ui.label(text::import_folders(
        plan.folders.len(),
        mremoteng.then_some(text::IMPORT_FOLDER),
    ));
    let logins = plan.logins();
    if logins > 0 {
        ui.label(text::import_profiles(logins));
    }
    let warn = ui.visuals().warn_fg_color;
    if plan.protected {
        ui.label(RichText::new(text::IMPORT_PROTECTED).color(warn));
    }
    let without = plan.users_without_password();
    if without > 0 {
        ui.label(RichText::new(text::import_users_without_password(without)).color(warn));
    }
    if !plan.skipped.is_empty() {
        ui.label(RichText::new(text::import_skipped(plan.skipped.len())).weak());
    }
    ui.add_space(4.0);
    egui::CollapsingHeader::new(text::IMPORT_DETAILS)
        .default_open(false)
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .max_height(220.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for planned in &plan.hosts {
                        let host = &planned.host;
                        let place = planned_path(plan, planned.folder);
                        let line = if place.is_empty() {
                            format!(
                                "{} {} — {}",
                                text::protocol(host.protocol),
                                host.name,
                                host.address
                            )
                        } else {
                            format!(
                                "{} {} — {}  ({place})",
                                text::protocol(host.protocol),
                                host.name,
                                host.address
                            )
                        };
                        ui.add(egui::Label::new(line).truncate());
                    }
                    for skipped in &plan.skipped {
                        let line = format!(
                            "{} — {}",
                            skipped.name,
                            text::import_skip_reason(&skipped.reason)
                        );
                        ui.add(egui::Label::new(RichText::new(line).weak()).truncate());
                    }
                });
        });
}

/// The folders of an import above `folder`, outermost first.
fn planned_path(plan: &Plan, mut folder: Option<usize>) -> String {
    let mut names = Vec::new();
    // A malformed plan could loop: never walk more steps than there are folders.
    for _ in 0..plan.folders.len() {
        let Some(index) = folder else { break };
        let Some(planned) = plan.folders.get(index) else {
            break;
        };
        names.push(planned.name.as_str());
        folder = planned.parent;
    }
    names.reverse();
    names.join(" / ")
}

fn host_form(ui: &mut egui::Ui, catalog: &Catalog, profiles: &[Profile], form: &mut HostForm) {
    let title = if form.id.is_some() {
        text::HOST_EDIT_TITLE
    } else {
        text::HOST_NEW_TITLE
    };
    ui.heading(title);
    ui.add_space(6.0);
    egui::Grid::new("host_form")
        .num_columns(2)
        .spacing(vec2(12.0, 8.0))
        .show(ui, |ui| {
            let label = ui.label(text::FIELD_NAME);
            ui.add(egui::TextEdit::singleline(&mut form.name).desired_width(f32::INFINITY))
                .labelled_by(label.id);
            ui.end_row();

            let label = ui.label(text::FIELD_ADDRESS);
            ui.add(
                egui::TextEdit::singleline(&mut form.address)
                    .hint_text(if form.protocol == Protocol::Web {
                        text::WEB_ADDRESS_HINT
                    } else {
                        text::ADDRESS_HINT
                    })
                    .desired_width(f32::INFINITY),
            )
            .labelled_by(label.id);
            ui.end_row();

            ui.label(text::FIELD_PROTOCOL);
            ui.horizontal(|ui| {
                for protocol in Protocol::ALL {
                    ui.selectable_value(&mut form.protocol, protocol, text::protocol(protocol));
                }
            });
            ui.end_row();

            let label = ui.label(text::FIELD_FOLDER);
            let choices = folder_choices(ui, catalog);
            let current = choices
                .iter()
                .find(|(id, _)| *id == form.folder)
                .map(|(_, label)| label.clone())
                .unwrap_or_default();
            egui::ComboBox::from_id_salt("host_folder")
                .selected_text(current)
                .width(240.0)
                .show_ui(ui, |ui| {
                    for (id, label) in choices {
                        ui.selectable_value(&mut form.folder, id, label);
                    }
                })
                .response
                .labelled_by(label.id);
            ui.end_row();
        });

    ui.add_space(4.0);
    ui.collapsing(text::ADVANCED, |ui| {
        egui::Grid::new("host_form_advanced")
            .num_columns(2)
            .spacing(vec2(12.0, 8.0))
            .show(ui, |ui| {
                let label = ui.label(text::FIELD_PORT);
                let port_hint = text::default_port_hint(form.default_port());
                ui.add(
                    egui::TextEdit::singleline(&mut form.port)
                        .hint_text(port_hint)
                        .desired_width(110.0),
                )
                .labelled_by(label.id);
                ui.end_row();

                // A web page signs in through the browser, Telnet on the remote side.
                if form.protocol.uses_profile() {
                    let label = ui.label(text::FIELD_CREDENTIAL);
                    credential_choice(
                        ui,
                        "host_credential",
                        label.id,
                        profiles,
                        &mut form.credential,
                        text::INHERIT_CREDENTIAL,
                    );
                    ui.end_row();
                }

                ui.label(text::FIELD_NOTES);
                ui.add(
                    egui::TextEdit::multiline(&mut form.notes)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY),
                );
                ui.end_row();

                ui.label("");
                ui.checkbox(&mut form.favorite, text::FIELD_FAVORITE);
                ui.end_row();

                if form.protocol == Protocol::Rdp {
                    ui.label("");
                    ui.vertical(|ui| {
                        ui.checkbox(&mut form.rdp.windowed, text::RDP_WINDOWED);
                        ui.add_enabled(
                            !form.rdp.windowed,
                            egui::Checkbox::new(&mut form.rdp.all_screens, text::RDP_ALL_SCREENS),
                        );
                        ui.checkbox(&mut form.rdp.clipboard, text::RDP_CLIPBOARD);
                        // Only `mstsc` takes the password from HostCon (ADR-0009).
                        if crate::session::RDP_PASSWORD {
                            ui.checkbox(&mut form.rdp.replace_saved, text::RDP_REPLACE_SAVED)
                                .on_hover_text(text::RDP_REPLACE_SAVED_HINT);
                        }
                    });
                    ui.end_row();

                    let label = ui.label(text::FIELD_GATEWAY);
                    ui.add(
                        egui::TextEdit::singleline(&mut form.gateway)
                            .hint_text(text::GATEWAY_HINT)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(label.id);
                    ui.end_row();
                }

                if form.protocol == Protocol::Ssh {
                    let label = ui.label(text::FIELD_SSH_USER);
                    ui.add(
                        egui::TextEdit::singleline(&mut form.ssh_user)
                            .hint_text(text::SSH_USER_HINT)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(label.id);
                    ui.end_row();

                    let label = ui.label(text::FIELD_SSH_KEY);
                    ui.add(
                        egui::TextEdit::singleline(&mut form.ssh_key)
                            .hint_text(text::SSH_KEY_HINT)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(label.id);
                    ui.end_row();
                }

                if form.protocol == Protocol::Web {
                    let label = ui.label(text::FIELD_WEB_PATH);
                    ui.add(
                        egui::TextEdit::singleline(&mut form.web_path)
                            .hint_text(text::WEB_PATH_HINT)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(label.id);
                    ui.end_row();

                    ui.label("");
                    ui.checkbox(&mut form.web_http, text::WEB_HTTP);
                    ui.end_row();
                }
            });
    });
    form_error(ui, form.error.as_deref());
}

fn folder_form(ui: &mut egui::Ui, profiles: &[Profile], form: &mut FolderForm) {
    let title = if form.id.is_some() {
        text::FOLDER_EDIT_TITLE
    } else {
        text::FOLDER_NEW_TITLE
    };
    ui.heading(title);
    ui.add_space(6.0);
    egui::Grid::new("folder_form")
        .num_columns(2)
        .spacing(vec2(12.0, 8.0))
        .show(ui, |ui| {
            let label = ui.label(text::FIELD_NAME);
            let name = ui
                .add(egui::TextEdit::singleline(&mut form.name).desired_width(f32::INFINITY))
                .labelled_by(label.id);
            if form.name.is_empty() {
                name.request_focus();
            }
            ui.end_row();

            let label = ui.label(text::FIELD_CREDENTIAL);
            credential_choice(
                ui,
                "folder_credential",
                label.id,
                profiles,
                &mut form.credential,
                text::NO_CREDENTIAL,
            );
            ui.end_row();

            ui.label(text::FIELD_ICON);
            // One cell for the icons and the colour choice: a grid sizes its rows
            // from a single line, so a wrapped row of icons would run into the
            // next row of the grid.
            ui.vertical(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = 2.0;
                    if ui
                        .selectable_label(form.icon.is_none(), text::NO_ICON)
                        .clicked()
                    {
                        form.icon = None;
                    }
                    for icon in FolderIcon::ALL {
                        let glyph = icon_text(ui, Some(icon), form.icon_color, "", Some(16.0));
                        let response = ui
                            .selectable_label(form.icon == Some(icon), glyph)
                            .on_hover_text(text::folder_icon(icon));
                        if response.clicked() {
                            form.icon = Some(icon);
                        }
                    }
                });
                if COLOR_ICONS {
                    ui.add_space(4.0);
                    ui.horizontal(|ui| {
                        ui.selectable_value(&mut form.icon_color, false, text::ICON_MONO);
                        ui.selectable_value(&mut form.icon_color, true, text::ICON_COLOR);
                    });
                }
            });
            ui.end_row();
        });
    form_error(ui, form.error.as_deref());
}

/// Picks a credential profile by name; an empty `value` means "none of its own".
fn credential_choice(
    ui: &mut egui::Ui,
    salt: &str,
    label: egui::Id,
    profiles: &[Profile],
    value: &mut String,
    none_label: &str,
) {
    let known = |name: &str| {
        profiles
            .iter()
            .any(|p| p.name.to_lowercase() == name.to_lowercase())
    };
    let selected = match value.as_str() {
        "" => none_label.to_owned(),
        name if known(name) => name.to_owned(),
        name => text::missing_profile(name),
    };
    egui::ComboBox::from_id_salt(salt)
        .selected_text(selected)
        .width(240.0)
        .show_ui(ui, |ui| {
            ui.selectable_value(value, String::new(), none_label);
            for profile in profiles {
                ui.selectable_value(value, profile.name.clone(), &profile.name);
            }
        })
        .response
        .labelled_by(label);
}

fn profile_list(ui: &mut egui::Ui, profiles: &[Profile], actions: &mut Vec<Action>) {
    ui.heading(text::PROFILES);
    ui.weak(text::PROFILES_INTRO);
    ui.add_space(6.0);
    if profiles.is_empty() {
        ui.weak(text::NO_PROFILES);
    }
    egui::ScrollArea::vertical()
        .max_height(260.0)
        .show(ui, |ui| {
            egui::Grid::new("profiles")
                .num_columns(3)
                .spacing(vec2(12.0, 6.0))
                .show(ui, |ui| {
                    for profile in profiles {
                        ui.strong(&profile.name);
                        ui.weak(&profile.user);
                        ui.horizontal(|ui| {
                            if ui.small_button(text::EDIT).clicked() {
                                actions.push(Action::EditProfile(profile.name.clone()));
                            }
                            if ui.small_button(text::DELETE).clicked() {
                                actions.push(Action::AskDeleteProfile(profile.name.clone()));
                            }
                        });
                        ui.end_row();
                    }
                });
        });
    ui.add_space(6.0);
    if ui.button(text::NEW_PROFILE).clicked() {
        actions.push(Action::NewProfile);
    }
}

/// Right after a new connection: user and password, nothing else.
fn quick_profile_form(ui: &mut egui::Ui, host: &str, form: &mut QuickProfileForm) {
    ui.heading(text::quick_profile_title(host));
    ui.weak(text::QUICK_PROFILE_INTRO);
    ui.add_space(6.0);
    egui::Grid::new("quick_profile")
        .num_columns(2)
        .spacing(vec2(12.0, 8.0))
        .show(ui, |ui| {
            let label = ui.label(text::FIELD_USER);
            let user = ui
                .add(
                    egui::TextEdit::singleline(&mut form.user)
                        .hint_text(text::USER_HINT)
                        .desired_width(f32::INFINITY),
                )
                .labelled_by(label.id);
            if form.user.is_empty() && form.error.is_none() {
                user.request_focus();
            }
            ui.end_row();

            let label = ui.label(text::FIELD_PASSWORD);
            ui.add(
                egui::TextEdit::singleline(&mut form.password)
                    .password(true)
                    .desired_width(f32::INFINITY),
            )
            .labelled_by(label.id);
            ui.end_row();
        });
    form_error(ui, form.error.as_deref());
}

fn profile_form(ui: &mut egui::Ui, form: &mut ProfileForm) {
    let editing = form.original.is_some();
    ui.heading(if form.refresh.is_some() {
        text::PROFILE_REFRESH_TITLE
    } else if editing {
        text::PROFILE_EDIT_TITLE
    } else {
        text::PROFILE_NEW_TITLE
    });
    ui.add_space(6.0);
    let refreshing = form.refresh.is_some();
    if let Some(refresh) = &form.refresh {
        ui.label(text::profile_refresh_intro(&refresh.host));
        ui.add_space(6.0);
    }
    egui::Grid::new("profile_form")
        .num_columns(2)
        .spacing(vec2(12.0, 8.0))
        .show(ui, |ui| {
            let label = ui.label(text::FIELD_NAME);
            ui.add(egui::TextEdit::singleline(&mut form.name).desired_width(f32::INFINITY))
                .labelled_by(label.id);
            ui.end_row();

            let label = ui.label(text::FIELD_USER);
            ui.add(
                egui::TextEdit::singleline(&mut form.user)
                    .hint_text(text::USER_HINT)
                    .desired_width(f32::INFINITY),
            )
            .labelled_by(label.id);
            ui.end_row();

            let label = ui.label(text::FIELD_PASSWORD);
            let mut password = egui::TextEdit::singleline(&mut form.password)
                .password(true)
                .desired_width(f32::INFINITY);
            if editing && !refreshing {
                password = password.hint_text(text::PASSWORD_KEEP_HINT);
            }
            ui.add(password).labelled_by(label.id);
            ui.end_row();
        });
    form_error(ui, form.error.as_deref());
}

fn form_error(ui: &mut egui::Ui, error: Option<&str>) {
    if let Some(error) = error {
        ui.add_space(4.0);
        ui.colored_label(ui.visuals().error_fg_color, error);
    }
}

/// What goes in an export (everything, unless chosen otherwise) and the password that will
/// protect it, typed twice.
fn export_form(ui: &mut egui::Ui, catalog: &Catalog, form: &mut ExportForm) {
    ui.heading(text::EXPORT_TITLE);
    ui.add_space(6.0);
    ui.label(text::EXPORT_EXPLAIN);
    ui.add_space(6.0);
    let selection = &mut form.selection;
    let total = catalog.hosts().len();
    let chosen = catalog
        .hosts()
        .iter()
        .filter(|h| selection.hosts.contains(&h.id))
        .count();
    let all = selection.is_all(catalog);
    // Closed at first: whoever exports everything has nothing to look at.
    egui::CollapsingHeader::new(text::export_what(chosen, total, all))
        .id_salt("export_what")
        .show(ui, |ui| {
            ui.weak(text::EXPORT_PART_NOTE);
            ui.add_space(4.0);
            egui::ScrollArea::vertical()
                .max_height(260.0)
                .auto_shrink([false, true])
                .show(ui, |ui| export_branch(ui, catalog, selection, None, 0));
        });
    ui.add_space(6.0);
    egui::Grid::new("export_form")
        .num_columns(2)
        .spacing(vec2(12.0, 8.0))
        .show(ui, |ui| {
            let label = ui.label(text::FIELD_PASSWORD);
            ui.add(
                egui::TextEdit::singleline(&mut form.password)
                    .password(true)
                    .desired_width(f32::INFINITY),
            )
            .labelled_by(label.id);
            ui.end_row();

            let label = ui.label(text::EXPORT_PASSWORD_AGAIN);
            ui.add(
                egui::TextEdit::singleline(&mut form.again)
                    .password(true)
                    .desired_width(f32::INFINITY),
            )
            .labelled_by(label.id);
            ui.end_row();
        });
    form_error(ui, form.error.as_deref());
}

/// The folders inside `parent`, each with what it holds below it, then its hosts: one
/// checkbox each, sorted by name. A folder chosen only in part shows it.
fn export_branch(
    ui: &mut egui::Ui,
    catalog: &Catalog,
    selection: &mut export::Selection,
    parent: Option<Id>,
    depth: usize,
) {
    // Bounded: even a corrupted parent chain cannot recurse forever.
    if depth > catalog.folders().len() {
        return;
    }
    let mut folders: Vec<_> = catalog.folders_in(parent).collect();
    folders.sort_by_key(|f| f.name.to_lowercase());
    for folder in folders {
        let state = selection.folder_state(catalog, folder.id);
        // A click on a folder chosen in part chooses all of it.
        let mut checked = state == Some(true);
        let label = icon_text(ui, folder.icon, folder.icon_color, &folder.name, None);
        let checkbox = egui::Checkbox::new(&mut checked, label).indeterminate(state.is_none());
        if ui.add(checkbox).changed() {
            selection.set_folder(catalog, folder.id, checked);
        }
        ui.indent(("export_folder", folder.id), |ui| {
            export_branch(ui, catalog, selection, Some(folder.id), depth + 1);
        });
    }
    let mut hosts: Vec<_> = catalog.hosts_in(parent).collect();
    hosts.sort_by_key(|h| h.name.to_lowercase());
    for host in hosts {
        let mut checked = selection.hosts.contains(&host.id);
        if ui.checkbox(&mut checked, &host.name).changed() {
            selection.set_host(host.id, checked);
        }
    }
}

/// The password of a HostCon export picked for import.
fn unlock_form(ui: &mut egui::Ui, form: &mut UnlockForm) {
    ui.heading(text::UNLOCK_TITLE);
    ui.add_space(6.0);
    ui.label(text::unlock_explain(&form.file));
    ui.add_space(6.0);
    ui.horizontal(|ui| {
        let label = ui.label(text::FIELD_PASSWORD);
        ui.add(
            egui::TextEdit::singleline(&mut form.password)
                .password(true)
                .desired_width(f32::INFINITY),
        )
        .labelled_by(label.id);
    });
    form_error(ui, form.error.as_deref());
}

/// What a HostCon export will add, and where.
fn restore_preview(ui: &mut egui::Ui, backup: &Backup, empty_here: bool) {
    ui.heading(text::UNLOCK_TITLE);
    ui.add_space(6.0);
    let counts: Vec<_> = Protocol::ALL
        .into_iter()
        .map(|p| {
            let n = backup
                .catalog
                .hosts()
                .iter()
                .filter(|h| h.protocol == p)
                .count();
            (p, n)
        })
        .collect();
    ui.label(text::import_hosts(&counts));
    ui.label(text::restore_folders(backup.catalog.folders().len()));
    if !backup.profiles.is_empty() {
        ui.label(text::restore_profiles(backup.profiles.len()));
    }
    ui.add_space(4.0);
    if empty_here {
        ui.weak(text::RESTORE_INTO_EMPTY);
    } else {
        ui.weak(text::restore_into_folder(text::RESTORE_FOLDER));
    }
}

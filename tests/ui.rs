//! Drives the real interface without a window: clicks, typing and shortcuts go through egui
//! exactly as from a user, and the checks look at the resulting application state.

use eframe::egui::{self, Key, Modifiers, Role};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use hostcon::app::{Dialog, HostConApp, MessageKind};
use hostcon::model::{Catalog, FolderIcon, Host, Protocol};
use hostcon::reachability::Reach;
use hostcon::session::{Job, Recorder};
use hostcon::settings::{Accent, Settings, StartView};
use hostcon::text;
use hostcon::update::{Check, Release, Version};
use hostcon::view::Filter;

fn harness(catalog: Catalog) -> Harness<'static, HostConApp> {
    harness_recording(catalog).0
}

/// A harness whose connections are recorded instead of opened.
fn harness_recording(catalog: Catalog) -> (Harness<'static, HostConApp>, Recorder) {
    let recorder = Recorder::default();
    let app = HostConApp::with_catalog(catalog, None).with_launcher(Box::new(recorder.clone()));
    let mut harness = Harness::builder()
        .with_step_dt(0.05)
        .with_size(egui::vec2(1000.0, 640.0))
        .build_ui_state(|root, app: &mut HostConApp| app.frame(root), app);
    harness.run();
    (harness, recorder)
}

/// Names of the hosts opened so far, in order.
fn opened(recorder: &Recorder) -> Vec<String> {
    recorder
        .jobs
        .lock()
        .unwrap()
        .iter()
        .map(|job| match job {
            Job::Rdp(job) | Job::EmbeddedRdp(job) => job.host.name.clone(),
            Job::Ssh(job) | Job::EmbeddedSsh(job) => job.host.name.clone(),
            Job::Web(job) => job.host.name.clone(),
            Job::Vnc(job) => job.host.name.clone(),
            Job::Page(job) => job.url.clone(),
        })
        .collect()
}

fn sample() -> Catalog {
    let mut catalog = Catalog::default();
    let clients = catalog.add_folder("Clienti", None).unwrap();
    let mut dc = Host::new("srv-dc01", "10.0.0.5", Protocol::Rdp);
    dc.folder = Some(clients);
    catalog.add_host(dc).unwrap();
    catalog
        .add_host(Host::new("web-01", "web.example.test", Protocol::Ssh))
        .unwrap();
    catalog
}

#[test]
fn an_empty_dashboard_explains_how_to_start() {
    let harness = harness(Catalog::default());
    harness.get_by_label_contains("Nessuna connessione salvata");
    harness.get_by_label(text::NEW_HOST);
}

#[test]
fn a_connection_is_created_from_the_dialog() {
    let mut harness = harness(Catalog::default());
    harness.get_by_label(text::NEW_HOST).click();
    harness.run();

    for (field, typed) in [
        (text::FIELD_NAME, "srv-nuovo"),
        (text::FIELD_ADDRESS, "192.0.2.10"),
    ] {
        harness
            .get_by_role_and_label(Role::TextInput, field)
            .click();
        harness.run();
        harness
            .get_by_role_and_label(Role::TextInput, field)
            .type_text(typed);
        harness.run();
    }
    harness.get_by_label(text::SAVE).click();
    harness.run();

    // No profile yet: the small credentials window comes up; skipping it is allowed.
    harness.get_by_label_contains("Credenziali per «srv-nuovo»");
    harness.get_by_label(text::NOT_NOW).click();
    harness.run();

    let app = harness.state();
    assert!(app.dialog.is_none());
    assert_eq!(app.catalog.hosts()[0].credential, None);
    let host = &app.catalog.hosts()[0];
    assert_eq!(
        (host.name.as_str(), host.address.as_str()),
        ("srv-nuovo", "192.0.2.10")
    );
    assert_eq!(host.protocol, Protocol::Rdp);
    // The new connection is on the Dashboard.
    harness.get_by_role_and_label(Role::Button, "srv-nuovo");
}

#[test]
fn an_incomplete_dialog_stays_open_and_says_why() {
    let mut harness = harness(Catalog::default());
    harness.get_by_label(text::NEW_HOST).click();
    harness.run();
    harness.get_by_label(text::SAVE).click();
    harness.run();

    assert!(harness.state().dialog.is_some());
    harness.get_by_label("Il nome è obbligatorio.");

    harness.get_by_label(text::CANCEL).click();
    harness.run();
    assert!(harness.state().dialog.is_none());
    assert!(harness.state().catalog.hosts().is_empty());
}

#[test]
fn a_folder_is_created_and_filters_the_cards() {
    let mut harness = harness(sample());
    harness.get_by_label(text::NEW_FOLDER).click();
    harness.run();
    harness
        .get_by_role_and_label(Role::TextInput, text::FIELD_NAME)
        .type_text("Laboratorio");
    harness.run();
    harness.get_by_label(text::SAVE).click();
    harness.run();
    assert_eq!(harness.state().catalog.folders().len(), 2);

    harness
        .get_by_role_and_label(Role::Button, "Clienti")
        .click();
    harness.run();
    assert!(matches!(harness.state().filter, Filter::Folder(_)));
    harness.get_by_role_and_label(Role::Button, "srv-dc01");
    assert!(
        harness
            .query_by_role_and_label(Role::Button, "web-01")
            .is_none()
    );
}

#[test]
fn a_folder_gets_an_icon_shown_before_its_name() {
    let mut harness = harness(sample());
    harness.get_by_label(text::NEW_FOLDER).click();
    harness.run();
    harness
        .get_by_role_and_label(Role::TextInput, text::FIELD_NAME)
        .type_text("Server Linux");
    harness.run();
    harness.get_by_label("🐧").click();
    harness.run();
    // In colour the icons come from Windows' own emoji font; elsewhere there is no choice.
    if hostcon::ui::COLOR_ICONS {
        harness.get_by_label(text::ICON_COLOR).click();
        harness.run();
    } else {
        assert!(harness.query_by_label(text::ICON_COLOR).is_none());
    }
    harness.get_by_label(text::SAVE).click();
    harness.run();
    let folder = harness.state().catalog.folders().last().cloned().unwrap();
    assert_eq!(folder.icon, Some(FolderIcon::Linux));
    assert_eq!(folder.icon_color, hostcon::ui::COLOR_ICONS);
    harness.get_by_role_and_label(Role::Button, "🐧 Server Linux");

    // Back to no icon.
    harness
        .get_by_role_and_label(Role::Button, "🐧 Server Linux")
        .click_secondary();
    harness.run();
    harness.get_by_label(text::EDIT).click();
    harness.run();
    harness.get_by_label(text::NO_ICON).click();
    harness.run();
    harness.get_by_label(text::SAVE).click();
    harness.run();
    assert_eq!(
        harness.state().catalog.folder(folder.id).unwrap().icon,
        None
    );
    harness.get_by_role_and_label(Role::Button, "Server Linux");
}

#[test]
fn double_click_on_ssh_opens_a_terminal_tab_that_takes_the_keys() {
    let (mut harness, recorder) = harness_recording(sample());
    for _ in 0..2 {
        harness
            .get_by_role_and_label(Role::Button, "web-01")
            .click();
        harness.step();
    }
    harness.run();
    assert!(matches!(
        recorder.jobs.lock().unwrap().as_slice(),
        [Job::EmbeddedSsh(_)]
    ));
    assert_eq!(harness.state().active, Some(0));
    assert!(harness.query_by_label(text::FULL_SCREEN).is_none());

    // Text, Enter, and Ctrl+K (cut the line in the shell) all go to the program.
    harness
        .input_mut()
        .events
        .push(egui::Event::Text("ls".into()));
    harness.key_press(Key::Enter);
    harness.key_press_modifiers(Modifiers::CTRL, Key::K);
    harness.run();
    let terminal = harness.state().tabs[0].terminal.as_ref().unwrap();
    assert_eq!(terminal.written(), b"ls\r\x0b");
    assert_eq!(harness.state().active, Some(0));

    harness.get_by_label(text::OPEN_EXTERNAL).click();
    harness.run();
    assert!(harness.state().tabs.is_empty());
    assert!(matches!(
        recorder.jobs.lock().unwrap().as_slice(),
        [Job::EmbeddedSsh(_), Job::Ssh(_)]
    ));
}

#[test]
fn a_terminal_that_failed_keeps_its_output_and_offers_to_reconnect() {
    let (mut harness, recorder) = harness_recording(sample());
    harness
        .get_by_role_and_label(Role::Button, "web-01")
        .click_secondary();
    harness.run();
    harness.get_by_label(text::CONNECT).click();
    harness.run();
    {
        let terminal = harness.state().tabs[0].terminal.as_ref().unwrap();
        terminal.feed(b"ssh: Could not resolve hostname web.example.test");
        terminal.finish(Some(255));
    }
    harness.run();
    harness.get_by_label(&text::terminal_ended("web-01", Some(255)));
    harness.get_by_label(text::RECONNECT).click();
    harness.run();
    assert!(harness.state().tabs[0].ended.is_none());
    assert_eq!(opened(&recorder), ["web-01", "web-01"]);

    // A program that ends well closes its tab.
    harness.state().tabs[0]
        .terminal
        .as_ref()
        .unwrap()
        .finish(Some(0));
    harness.run();
    assert!(harness.state().tabs.is_empty());
}

#[test]
fn the_card_menu_opens_ssh_outside() {
    let (mut harness, recorder) = harness_recording(sample());
    harness
        .get_by_role_and_label(Role::Button, "web-01")
        .click_secondary();
    harness.run();
    harness.get_by_label(text::OPEN_EXTERNAL).click();
    harness.run();
    assert!(matches!(
        recorder.jobs.lock().unwrap().as_slice(),
        [Job::Ssh(_)]
    ));
    assert!(harness.state().tabs.is_empty());
}

#[test]
fn double_click_on_rdp_opens_a_tab_that_can_move_outside() {
    let (mut harness, recorder) = harness_recording(sample());
    for _ in 0..2 {
        harness
            .get_by_role_and_label(Role::Button, "srv-dc01")
            .click();
        harness.step();
    }
    harness.run();
    assert!(matches!(
        recorder.jobs.lock().unwrap().as_slice(),
        [Job::EmbeddedRdp(_)]
    ));
    assert_eq!(harness.state().active, Some(0));
    harness.get_by_label(text::CONNECTING);
    harness.get_by_label(text::FULL_SCREEN);

    harness.get_by_label(text::OPEN_EXTERNAL).click();
    harness.run();
    assert!(harness.state().tabs.is_empty());
    assert!(matches!(
        recorder.jobs.lock().unwrap().as_slice(),
        [Job::EmbeddedRdp(_), Job::Rdp(_)]
    ));
}

#[test]
fn the_card_menu_opens_rdp_outside() {
    let (mut harness, recorder) = harness_recording(sample());
    harness
        .get_by_role_and_label(Role::Button, "srv-dc01")
        .click_secondary();
    harness.run();
    harness.get_by_label(text::OPEN_EXTERNAL).click();
    harness.run();
    assert!(matches!(
        recorder.jobs.lock().unwrap().as_slice(),
        [Job::Rdp(_)]
    ));
    assert!(harness.state().tabs.is_empty());
}

#[test]
fn right_click_menu_edits_and_deletes() {
    let mut harness = harness(sample());
    harness
        .get_by_role_and_label(Role::Button, "web-01")
        .click_secondary();
    harness.run();
    harness.get_by_label(text::DELETE).click();
    harness.run();
    harness.get_by_label_contains("Eliminare la connessione «web-01»?");
    harness.get_by_label(text::DELETE).click();
    harness.run();

    let names: Vec<_> = harness
        .state()
        .catalog
        .hosts()
        .iter()
        .map(|h| h.name.clone())
        .collect();
    assert_eq!(names, ["srv-dc01"]);
}

#[test]
fn ctrl_k_searches_and_enter_opens_the_first_result() {
    let (mut harness, recorder) = harness_recording(sample());
    harness.key_press_modifiers(Modifiers::CTRL, Key::K);
    harness.run();
    harness.get_by_role(Role::TextInput).type_text("web");
    harness.run();
    assert_eq!(harness.state().search, "web");
    assert!(
        harness
            .query_by_role_and_label(Role::Button, "srv-dc01")
            .is_none()
    );

    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(opened(&recorder), ["web-01"]);
}

#[test]
fn a_credential_profile_is_created_and_the_password_is_never_shown() {
    let mut harness = harness(Catalog::default());
    harness.get_by_label(text::PROFILES).click();
    harness.run();
    harness.get_by_label(text::NO_PROFILES);
    harness.get_by_label(text::NEW_PROFILE).click();
    harness.run();

    for (role, field, typed) in [
        (Role::TextInput, text::FIELD_NAME, "Admin lab"),
        (Role::TextInput, text::FIELD_USER, r"LAB\admin"),
        (Role::PasswordInput, text::FIELD_PASSWORD, "segreto-123"),
    ] {
        harness.get_by_role_and_label(role, field).click();
        harness.run();
        harness.get_by_role_and_label(role, field).type_text(typed);
        harness.run();
    }
    assert!(harness.query_by_label_contains("segreto-123").is_none());
    harness.get_by_label(text::SAVE).click();
    harness.run();

    // Back on the list, with the new profile and its user.
    harness.get_by_label("Admin lab");
    harness.get_by_label(r"LAB\admin");
    assert_eq!(harness.state().profiles.len(), 1);

    harness.get_by_label(text::DELETE).click();
    harness.run();
    harness.get_by_label_contains("Eliminare il profilo «Admin lab»?");
    harness.get_by_label(text::DELETE).click();
    harness.run();
    assert!(harness.state().profiles.is_empty());

    harness.get_by_label(text::CLOSE).click();
    harness.run();
    assert!(harness.state().dialog.is_none());
}

#[test]
fn the_small_credentials_window_saves_a_profile_for_the_new_connection() {
    let mut harness = harness(Catalog::default());
    harness.get_by_label(text::NEW_HOST).click();
    harness.run();
    for (field, typed) in [
        (text::FIELD_NAME, "nas"),
        (text::FIELD_ADDRESS, "nas.lab.test"),
    ] {
        harness
            .get_by_role_and_label(Role::TextInput, field)
            .click();
        harness.run();
        harness
            .get_by_role_and_label(Role::TextInput, field)
            .type_text(typed);
        harness.run();
    }
    harness.get_by_label(text::SAVE).click();
    harness.run();

    for (role, field, typed) in [
        (Role::TextInput, text::FIELD_USER, "root"),
        (Role::PasswordInput, text::FIELD_PASSWORD, "segreto-456"),
    ] {
        harness.get_by_role_and_label(role, field).click();
        harness.run();
        harness.get_by_role_and_label(role, field).type_text(typed);
        harness.run();
    }
    assert!(harness.query_by_label_contains("segreto-456").is_none());
    harness.get_by_label(text::SAVE).click();
    harness.run();

    let app = harness.state();
    assert!(app.dialog.is_none());
    assert_eq!(app.catalog.hosts()[0].credential.as_deref(), Some("nas"));
    assert_eq!(app.profiles.len(), 1);
    assert_eq!(app.profiles[0].user, "root");
}

#[test]
fn the_import_preview_says_what_comes_in_and_imports_on_confirm() {
    let dir = std::env::temp_dir().join(format!("hostcon-ui-import-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let mut files = Vec::new();
    for (name, address) in [
        ("Ufficio", "pc.lab.test"),
        ("Magazzino", "mag.lab.test:3390"),
    ] {
        let path = dir.join(format!("{name}.rdp"));
        std::fs::write(
            &path,
            format!("full address:s:{address}\r\nusername:s:mario\r\n"),
        )
        .unwrap();
        files.push(path);
    }
    let plan = hostcon::import::read_files(&files).unwrap();
    let _ = std::fs::remove_dir_all(&dir);

    let mut harness = harness(Catalog::default());
    harness.state_mut().dialog = Some(Dialog::Import(plan));
    harness.run();
    harness.get_by_label(text::import_title(false));
    harness.get_by_label("Connessioni: 2 (2 RDP, 0 SSH)");
    harness.get_by_label(&text::import_users_without_password(2));

    harness.get_by_label(text::IMPORT_CONFIRM).click();
    harness.run();
    let app = harness.state();
    assert!(app.dialog.is_none());
    let names: Vec<&str> = app
        .catalog
        .hosts()
        .iter()
        .map(|h| h.name.as_str())
        .collect();
    assert_eq!(names, ["Ufficio", "Magazzino"]);
    assert_eq!(app.catalog.hosts()[1].port, Some(3390));
    assert!(app.catalog.folders().is_empty());
    // The outcome is news, not a problem: not in the error color, and × closes it.
    assert_eq!(app.message.as_ref().unwrap().kind, MessageKind::Info);
    harness.get_by_label_contains("Importate 2");
    harness.get_by_label("×").click();
    harness.run();
    assert!(harness.state().message.is_none());
}

#[test]
fn ssh_typed_in_the_search_connects_without_saving() {
    let (mut harness, recorder) = harness_recording(sample());
    harness.key_press_modifiers(Modifiers::CTRL, Key::K);
    harness.run();
    harness
        .get_by_role(Role::TextInput)
        .type_text("ssh root@nas.lab.test");
    harness.run();
    harness.get_by_label(&text::quick_connect("ssh root@nas.lab.test"));

    harness.key_press(Key::Enter);
    harness.run();
    assert_eq!(opened(&recorder), ["ssh root@nas.lab.test"]);
    let app = harness.state();
    assert_eq!(app.tabs.len(), 1);
    assert_eq!(app.catalog.hosts().len(), 2);
}

#[test]
fn shortcuts_open_a_new_connection_the_settings_and_move_between_tabs() {
    let mut harness = harness(sample());
    // The SSH host opens a terminal tab: from there Ctrl+Tab still moves, Ctrl+N does not
    // open anything (it belongs to the program), Ctrl+F4 closes the tab.
    for _ in 0..2 {
        harness
            .get_by_role_and_label(Role::Button, "web-01")
            .click();
        harness.step();
    }
    harness.run();
    assert_eq!(harness.state().active, Some(0));
    harness.key_press_modifiers(Modifiers::CTRL, Key::N);
    harness.run();
    assert!(harness.state().dialog.is_none());
    harness.key_press_modifiers(Modifiers::CTRL, Key::Tab);
    harness.run();
    assert_eq!(harness.state().active, None);
    harness.key_press_modifiers(Modifiers::CTRL | Modifiers::SHIFT, Key::Tab);
    harness.run();
    assert_eq!(harness.state().active, Some(0));
    harness.key_press_modifiers(Modifiers::CTRL, Key::F4);
    harness.run();
    assert!(harness.state().tabs.is_empty());

    // On the Dashboard Ctrl+N and Ctrl+, open their dialogs.
    harness.key_press_modifiers(Modifiers::CTRL, Key::N);
    harness.run();
    harness.get_by_label(text::HOST_NEW_TITLE);
    harness.get_by_label(text::CANCEL).click();
    harness.run();
    harness.key_press_modifiers(Modifiers::CTRL, Key::Comma);
    harness.run();
    assert!(matches!(harness.state().dialog, Some(Dialog::Settings(_))));
    harness.get_by_label(text::CANCEL).click();
    harness.run();
    assert!(harness.state().dialog.is_none());
}

#[test]
fn a_host_that_answers_gets_a_dot_and_none_when_checks_are_off() {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mut catalog = Catalog::default();
    let mut host = Host::new("locale", "127.0.0.1", Protocol::Ssh);
    host.port = Some(listener.local_addr().unwrap().port());
    let id = catalog.add_host(host).unwrap();

    let app = HostConApp::with_catalog(catalog, None)
        .with_launcher(Box::new(Recorder::default()))
        .with_settings(Settings::default(), None);
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1000.0, 640.0))
        .build_ui_state(|root, app: &mut HostConApp| app.frame(root), app);
    let start = std::time::Instant::now();
    while harness.state().reach(id).is_none() && start.elapsed().as_secs() < 10 {
        harness.step();
        std::thread::sleep(std::time::Duration::from_millis(10));
    }
    assert_eq!(harness.state().reach(id), Some(Reach::Up));

    harness.get_by_label(text::SETTINGS).click();
    harness.run();
    harness.get_by_label(text::SETTING_REACHABILITY).click();
    harness.run();
    harness.get_by_label(text::SAVE).click();
    harness.run();
    assert!(!harness.state().settings.reachability);
    assert_eq!(harness.state().reach(id), None);
}

#[test]
fn the_settings_check_for_updates_only_when_asked() {
    let (mut harness, _) = harness_recording(Catalog::default());
    harness.get_by_label(text::SETTINGS).click();
    harness.run();
    harness.get_by_label(&hostcon::app::title_with_version());
    assert!(harness.query_by_label(text::UPDATE_NONE).is_none());
    harness.get_by_label(text::CHECK_UPDATES).click();
    run_until(&mut harness, |h| {
        h.query_by_label(text::UPDATE_NONE).is_some()
    });
    // Still there, to ask again.
    harness.get_by_label(text::CHECK_UPDATES);
}

#[test]
fn a_newer_version_is_offered_with_its_page() {
    let recorder = Recorder::default();
    let app = HostConApp::with_catalog(Catalog::default(), None)
        .with_launcher(Box::new(recorder.clone()))
        .with_update_check(|| {
            Ok(Check::Available(Release {
                version: Version(9, 0, 0),
                file: "HostCon-9.0.0-Setup.exe".into(),
                sha256: [0; 32],
            }))
        });
    let mut harness = Harness::builder()
        .with_size(egui::vec2(1000.0, 640.0))
        .build_ui_state(|root, app: &mut HostConApp| app.frame(root), app);
    harness.run();
    harness.get_by_label(text::SETTINGS).click();
    harness.run();
    harness.get_by_label(text::CHECK_UPDATES).click();
    let available = text::update_available("9.0.0");
    run_until(&mut harness, |h| h.query_by_label(&available).is_some());
    // One more frame: the dialog has grown by a row, and settles where it is clicked.
    harness.run();
    // This copy is not installed (tests): the button opens the page of the new version.
    harness.get_by_label(text::UPDATE_DOWNLOAD).click();
    harness.run();
    assert_eq!(
        opened(&recorder),
        ["https://github.com/GiulioMorandin96/HostCon-releases/releases/tag/v9.0.0"]
    );
}

/// Runs frames until `done`: the update check answers from a thread of its own.
fn run_until(
    harness: &mut Harness<'static, HostConApp>,
    done: impl Fn(&Harness<'static, HostConApp>) -> bool,
) {
    for _ in 0..100 {
        harness.step();
        if done(harness) {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(20));
    }
    panic!("never happened: {:?}", harness.state().update);
}

#[test]
fn a_chosen_accent_colours_both_themes() {
    let mut harness = harness(Catalog::default());
    let stock = egui::Visuals::dark().selection.bg_fill;
    assert_eq!(
        harness
            .ctx
            .style_of(egui::Theme::Dark)
            .visuals
            .selection
            .bg_fill,
        stock
    );
    harness.get_by_label(text::SETTINGS).click();
    harness.run();
    harness.get_by_label(text::accent(Accent::Green)).click();
    harness.run();
    harness.get_by_label(text::SAVE).click();
    harness.run();
    assert_eq!(harness.state().settings.accent, Accent::Green);
    let dark = harness
        .ctx
        .style_of(egui::Theme::Dark)
        .visuals
        .selection
        .bg_fill;
    let light = harness
        .ctx
        .style_of(egui::Theme::Light)
        .visuals
        .selection
        .bg_fill;
    assert_ne!(dark, stock);
    assert_ne!(light, egui::Visuals::light().selection.bg_fill);
    // Green: the green channel leads in both shades.
    assert!(dark.g() > dark.r() && dark.g() > dark.b());
    assert!(light.g() > light.r() && light.g() > light.b());
}

#[test]
fn a_web_page_is_saved_from_a_pasted_address_and_opens_in_the_browser() {
    let (mut harness, recorder) = harness_recording(Catalog::default());
    harness.get_by_label(text::NEW_HOST).click();
    harness.run();
    for (field, typed) in [
        (text::FIELD_NAME, "nas"),
        (text::FIELD_ADDRESS, "http://admin:pw@nas.lab.test:5000/ui"),
    ] {
        harness
            .get_by_role_and_label(Role::TextInput, field)
            .click();
        harness.run();
        harness
            .get_by_role_and_label(Role::TextInput, field)
            .type_text(typed);
        harness.run();
    }
    harness.get_by_label(text::protocol(Protocol::Web)).click();
    harness.run();
    harness.get_by_label(text::SAVE).click();
    harness.run();

    // The browser keeps the page's credentials: no small credentials window.
    assert!(harness.state().dialog.is_none());
    let host = harness.state().catalog.hosts()[0].clone();
    assert_eq!(host.web_url(), "http://nas.lab.test:5000/ui");
    assert!(!format!("{host:?}").contains("pw@"));

    harness
        .get_by_role_and_label(Role::Button, "nas")
        .click_secondary();
    harness.run();
    harness.get_by_label(text::CONNECT).click();
    harness.run();
    assert!(matches!(
        recorder.jobs.lock().unwrap().as_slice(),
        [Job::Web(job)] if job.host.web_url() == "http://nas.lab.test:5000/ui"
    ));
    assert!(harness.state().tabs.is_empty());
}

#[test]
fn ctrl_q_never_quits_and_zoom_keys_go_to_the_terminal_in_front() {
    let (mut harness, _recorder) = harness_recording(sample());
    let options = |harness: &Harness<'static, HostConApp>| {
        harness
            .ctx
            .options(|o| (o.quit_shortcuts.is_empty(), o.zoom_with_keyboard))
    };
    // On the Dashboard: no quit key, zoom as usual.
    assert_eq!(options(&harness), (true, true));
    harness.key_press_modifiers(Modifiers::CTRL, Key::Q);
    harness.run();
    assert!(!harness.ctx.input(|i| i.viewport().close_requested()));

    for _ in 0..2 {
        harness
            .get_by_role_and_label(Role::Button, "web-01")
            .click();
        harness.step();
    }
    harness.run();
    assert_eq!(harness.state().active, Some(0));
    // A terminal in front: Ctrl+Q and the zoom keys reach the program.
    assert_eq!(options(&harness), (true, false));
    harness.key_press_modifiers(Modifiers::CTRL, Key::Q);
    harness.run();
    let terminal = harness.state().tabs[0].terminal.as_ref().unwrap();
    assert_eq!(terminal.written(), b"\x11");
}

#[test]
fn the_settings_open_the_export_of_everything() {
    let mut harness = harness(Catalog::default());
    harness.get_by_label(text::SETTINGS).click();
    harness.run();
    harness.get_by_label(text::EXPORT).click();
    harness.run();
    assert!(matches!(harness.state().dialog, Some(Dialog::Export(_))));
    harness.get_by_label(text::EXPORT_TITLE);
    harness.get_by_label(text::CANCEL).click();
    harness.run();
    assert!(harness.state().dialog.is_none());
}

#[test]
fn the_export_lets_a_folder_be_left_out() {
    let mut catalog = Catalog::default();
    let archive = catalog.add_folder("Archivio", None).unwrap();
    let mut old = Host::new("vecchio", "old.lab.test", Protocol::Rdp);
    old.folder = Some(archive);
    catalog.add_host(old).unwrap();
    let kept = catalog
        .add_host(Host::new("nuovo", "new.lab.test", Protocol::Ssh))
        .unwrap();
    let mut harness = harness(catalog);
    harness.get_by_label(text::SETTINGS).click();
    harness.run();
    harness.get_by_label(text::EXPORT).click();
    harness.run();
    // Closed at first, saying that everything goes.
    harness.get_by_label(&text::export_what(2, 2, true)).click();
    harness.run();
    harness
        .get_by_role_and_label(Role::CheckBox, "Archivio")
        .click();
    harness.run();
    harness.get_by_label(&text::export_what(1, 2, false));
    let Some(Dialog::Export(form)) = &harness.state().dialog else {
        panic!("export dialog closed");
    };
    assert!(form.selection.folders.is_empty());
    assert_eq!(form.selection.hosts, [kept].into());
}

#[test]
fn the_side_list_starts_on_the_group_chosen_in_the_settings() {
    let catalog = sample();
    let clients = catalog.folders()[0].id;
    let mut harness = harness(catalog.clone());
    harness.get_by_label(text::SETTINGS).click();
    harness.run();
    harness
        .get_by_role_and_label(Role::ComboBox, text::SETTING_START_VIEW)
        .click();
    harness.run();
    // The side list has its own «Clienti»: the choice is the one in the open list.
    harness
        .query_all_by_label("Clienti")
        .last()
        .expect("no folder among the choices")
        .click();
    harness.run();
    harness.get_by_label(text::SAVE).click();
    harness.run();
    let settings = harness.state().settings.clone();
    assert_eq!(settings.start_view, StartView::Folder(clients));
    // Already open, HostCon stays where it is; the next start opens on the folder.
    assert_eq!(harness.state().filter, Filter::All);
    let next = HostConApp::with_catalog(catalog, None).with_settings(settings, None);
    assert_eq!(next.filter, Filter::Folder(clients));
}

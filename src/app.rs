//! Application state and the actions that change it.
//! Drawing lives in `ui`: it reads this state and returns `Action`s, applied here.
//! Hosts open in external windows (`mstsc`, Windows Terminal); tabs wait for the embedded
//! sessions.

use std::path::PathBuf;

use eframe::egui;

use crate::model::{Catalog, Host, Id, Protocol, RdpOptions, SshOptions};
use crate::secrets::{self, MemoryVault, Profile, Vault, WindowsVault};
use crate::session::{ExternalLauncher, Launcher, Login, Notice, RdpJob, Recorder, SshJob};
use crate::view::Filter;
use crate::{store, text, ui};

pub const APP_NAME: &str = "HostCon";

/// Window title shown to the user, e.g. "HostCon 0.1.0".
pub fn title_with_version() -> String {
    format!("{APP_NAME} {}", env!("CARGO_PKG_VERSION"))
}

/// An open session tab (a placeholder until real sessions exist).
pub struct SessionTab {
    pub host: Id,
    pub title: String,
}

/// The fields of the "new / edit connection" dialog, as typed.
pub struct HostForm {
    /// `None` while creating a new host.
    pub id: Option<Id>,
    pub name: String,
    pub address: String,
    pub protocol: Protocol,
    pub folder: Option<Id>,
    pub port: String,
    pub credential: String,
    pub notes: String,
    pub favorite: bool,
    /// Used only when the protocol is RDP; kept while switching protocol in the form.
    pub rdp: RdpOptions,
    pub gateway: String,
    /// Used only when the protocol is SSH.
    pub ssh_user: String,
    pub ssh_key: String,
    pub error: Option<String>,
}

impl HostForm {
    fn new(folder: Option<Id>) -> Self {
        Self::from_host(&Host::new("", "", Protocol::Rdp), None, folder)
    }

    fn from_host(host: &Host, id: Option<Id>, folder: Option<Id>) -> Self {
        Self {
            id,
            name: host.name.clone(),
            address: host.address.clone(),
            protocol: host.protocol,
            folder,
            port: host.port.map(|p| p.to_string()).unwrap_or_default(),
            credential: host.credential.clone().unwrap_or_default(),
            notes: host.notes.clone(),
            favorite: host.favorite,
            rdp: host.rdp.clone(),
            gateway: host.rdp.gateway.clone().unwrap_or_default(),
            ssh_user: host.ssh.user.clone().unwrap_or_default(),
            ssh_key: host.ssh.key.clone().unwrap_or_default(),
            error: None,
        }
    }

    /// The host described by the form, or the message to show under it.
    fn to_host(&self) -> Result<Host, String> {
        let port = match self.port.trim() {
            "" => None,
            typed => match typed.parse::<u16>() {
                Ok(port) if port > 0 => Some(port),
                _ => return Err(text::INVALID_PORT.to_owned()),
            },
        };
        let mut host = Host::new(self.name.clone(), self.address.clone(), self.protocol);
        host.id = self.id.unwrap_or(0);
        host.port = port;
        host.folder = self.folder;
        host.credential = Some(self.credential.trim().to_owned()).filter(|c| !c.is_empty());
        host.notes = self.notes.trim().to_owned();
        host.favorite = self.favorite;
        if self.protocol == Protocol::Rdp {
            host.rdp = RdpOptions {
                gateway: Some(self.gateway.clone()),
                ..self.rdp.clone()
            };
        }
        if self.protocol == Protocol::Ssh {
            host.ssh = SshOptions {
                user: Some(self.ssh_user.clone()),
                key: Some(self.ssh_key.clone()),
            };
        }
        Ok(host)
    }
}

/// The fields of the "new / rename folder" dialog.
pub struct FolderForm {
    /// `Some` while renaming an existing folder.
    pub id: Option<Id>,
    pub parent: Option<Id>,
    pub name: String,
    /// Profile inherited by the hosts below; empty for none.
    pub credential: String,
    pub error: Option<String>,
}

/// The fields of the "new / edit credential profile" dialog. The password stays here only
/// while the dialog is open.
pub struct ProfileForm {
    /// Name of the profile being edited; `None` while creating one.
    pub original: Option<String>,
    pub name: String,
    pub user: String,
    pub password: String,
    pub error: Option<String>,
}

/// User and password for a connection just created without any profile: saved as a new
/// profile named after the host and given to it.
pub struct QuickProfileForm {
    pub host: Id,
    pub user: String,
    pub password: String,
    pub error: Option<String>,
}

pub enum Dialog {
    Host(HostForm),
    Folder(FolderForm),
    DeleteHost(Id),
    DeleteFolder(Id),
    /// The list of credential profiles.
    Profiles,
    Profile(ProfileForm),
    DeleteProfile(String),
    QuickProfile(QuickProfileForm),
}

/// Something the user asked for while a frame was drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    ShowDashboard,
    SelectTab(usize),
    CloseTab(usize),
    SelectFilter(Filter),
    OpenHost(Id),
    NewHost,
    EditHost(Id),
    DuplicateHost(Id),
    ToggleFavorite(Id),
    MoveHost(Id, Option<Id>),
    AskDeleteHost(Id),
    NewFolder(Option<Id>),
    EditFolder(Id),
    AskDeleteFolder(Id),
    ShowProfiles,
    NewProfile,
    EditProfile(String),
    AskDeleteProfile(String),
    DismissNotice,
    ConfirmDialog,
    CancelDialog,
}

pub struct HostConApp {
    pub catalog: Catalog,
    /// Where the catalog is saved; `None` when it must not be written (load failed, tests).
    path: Option<PathBuf>,
    /// A problem or a notice to show at the bottom of the window.
    pub error: Option<String>,
    pub filter: Filter,
    pub search: String,
    /// Set by Ctrl+K: the search box takes the keyboard on the next frame.
    pub focus_search: bool,
    pub tabs: Vec<SessionTab>,
    /// The session tab in front; `None` shows the Dashboard.
    pub active: Option<usize>,
    pub dialog: Option<Dialog>,
    vault: Box<dyn Vault>,
    /// Credential profiles as last read from the vault (never the passwords).
    pub profiles: Vec<Profile>,
    launcher: Box<dyn Launcher>,
    /// Whether the launcher already knows how to wake the interface.
    waker_set: bool,
}

impl HostConApp {
    /// Reads the saved connections. On failure starts empty, says why, and never writes:
    /// the file on disk is left untouched.
    pub fn load() -> Self {
        match store::default_path().and_then(|path| store::load(&path).map(|c| (c, path))) {
            Ok((catalog, path)) => Self::with_catalog(catalog, Some(path)).on_this_pc(),
            Err(error) => {
                let mut app = Self::with_catalog(Catalog::default(), None).on_this_pc();
                app.error = Some(text::load_failed(&error.to_string()));
                app
            }
        }
    }

    /// The real credential store and real `mstsc`.
    fn on_this_pc(self) -> Self {
        self.with_vault(Box::new(WindowsVault))
            .with_launcher(Box::new(ExternalLauncher::default()))
    }

    /// Opens sessions with the given launcher instead of only recording them.
    pub fn with_launcher(mut self, launcher: Box<dyn Launcher>) -> Self {
        self.launcher = launcher;
        self.waker_set = false;
        self
    }

    /// Uses the given credential store instead of the in-memory one.
    pub fn with_vault(mut self, vault: Box<dyn Vault>) -> Self {
        self.vault = vault;
        self.refresh_profiles();
        self
    }

    fn refresh_profiles(&mut self) {
        match self.vault.list() {
            Ok(profiles) => self.profiles = profiles,
            Err(error) => {
                self.error = Some(text::profiles_failed(&text::secrets_error(&error)));
            }
        }
    }

    /// Starts with credential profiles kept in memory only and sessions only recorded;
    /// see `with_vault` and `with_launcher`.
    pub fn with_catalog(catalog: Catalog, path: Option<PathBuf>) -> Self {
        Self {
            catalog,
            path,
            error: None,
            filter: Filter::All,
            search: String::new(),
            focus_search: false,
            tabs: Vec::new(),
            active: None,
            dialog: None,
            vault: Box::new(MemoryVault::default()),
            profiles: Vec::new(),
            launcher: Box::new(Recorder::default()),
            waker_set: false,
        }
    }

    pub fn apply(&mut self, action: Action) {
        match action {
            Action::ShowDashboard => self.active = None,
            Action::SelectTab(index) if index < self.tabs.len() => self.active = Some(index),
            Action::SelectTab(_) => {}
            Action::CloseTab(index) => self.close_tab(index),
            Action::SelectFilter(filter) => {
                self.filter = filter;
                self.search.clear();
            }
            Action::OpenHost(id) => self.open_host(id),
            Action::NewHost => {
                let folder = match self.filter {
                    Filter::Folder(id) => Some(id),
                    _ => None,
                };
                let mut form = HostForm::new(folder);
                form.favorite = self.filter == Filter::Favorites;
                self.dialog = Some(Dialog::Host(form));
            }
            Action::EditHost(id) => {
                if let Some(host) = self.catalog.host(id) {
                    let form = HostForm::from_host(host, Some(id), host.folder);
                    self.dialog = Some(Dialog::Host(form));
                }
            }
            Action::DuplicateHost(id) => {
                if let Some(mut copy) = self.catalog.host(id).cloned() {
                    copy.name = text::copy_of(&copy.name);
                    copy.favorite = false;
                    if self.catalog.add_host(copy).is_ok() {
                        self.persist();
                    }
                }
            }
            Action::ToggleFavorite(id) => {
                if let Some(mut host) = self.catalog.host(id).cloned() {
                    host.favorite = !host.favorite;
                    if self.catalog.update_host(host).is_ok() {
                        self.persist();
                    }
                }
            }
            Action::MoveHost(id, folder) => {
                if self.catalog.move_host(id, folder).is_ok() {
                    self.persist();
                }
            }
            Action::AskDeleteHost(id) => self.dialog = Some(Dialog::DeleteHost(id)),
            Action::NewFolder(parent) => {
                self.dialog = Some(Dialog::Folder(FolderForm {
                    id: None,
                    parent,
                    name: String::new(),
                    credential: String::new(),
                    error: None,
                }));
            }
            Action::EditFolder(id) => {
                if let Some(folder) = self.catalog.folder(id) {
                    self.dialog = Some(Dialog::Folder(FolderForm {
                        id: Some(id),
                        parent: folder.parent,
                        name: folder.name.clone(),
                        credential: folder.credential.clone().unwrap_or_default(),
                        error: None,
                    }));
                }
            }
            Action::AskDeleteFolder(id) => self.dialog = Some(Dialog::DeleteFolder(id)),
            Action::ConfirmDialog => self.confirm_dialog(),
            Action::ShowProfiles => self.dialog = Some(Dialog::Profiles),
            Action::NewProfile => {
                self.dialog = Some(Dialog::Profile(ProfileForm {
                    original: None,
                    name: String::new(),
                    user: String::new(),
                    password: String::new(),
                    error: None,
                }));
            }
            Action::EditProfile(name) => {
                if let Some(profile) = self.profiles.iter().find(|p| p.name == name) {
                    self.dialog = Some(Dialog::Profile(ProfileForm {
                        original: Some(profile.name.clone()),
                        name: profile.name.clone(),
                        user: profile.user.clone(),
                        password: String::new(),
                        error: None,
                    }));
                }
            }
            Action::AskDeleteProfile(name) => self.dialog = Some(Dialog::DeleteProfile(name)),
            Action::DismissNotice => self.error = None,
            // Leaving a profile dialog goes back to the list of profiles.
            Action::CancelDialog => {
                self.dialog = match self.dialog.take() {
                    Some(Dialog::Profile(_) | Dialog::DeleteProfile(_)) => Some(Dialog::Profiles),
                    _ => None,
                };
            }
        }
    }

    fn open_host(&mut self, id: Id) {
        let Some(host) = self.catalog.host(id).cloned() else {
            return;
        };
        match host.protocol {
            Protocol::Rdp => self.open_rdp_external(host),
            Protocol::Ssh => self.open_ssh_external(host),
        }
    }

    /// Opens `ssh.exe` in a terminal as the host's own user, else its profile's user.
    /// When `ssh` asks for the password, HostCon answers with the profile's (see `askpass`).
    fn open_ssh_external(&mut self, host: Host) {
        let mut profile = None;
        if let Some(name) = self.catalog.effective_credential(host.id) {
            profile = self
                .profiles
                .iter()
                .find(|p| p.name.to_lowercase() == name.to_lowercase())
                .cloned();
            if profile.is_none() {
                self.error = Some(text::profile_not_here_ssh(name));
            }
        }
        let user = host
            .ssh
            .user
            .clone()
            .or_else(|| profile.as_ref().map(|p| p.user.clone()));
        self.launcher.open_ssh(SshJob {
            host,
            user,
            password_profile: profile.map(|p| p.name),
        });
    }

    /// Shows a session tab for the host, reusing its tab if open. Nothing opens tabs until
    /// sessions are embedded (#8, #10); the tab strip and its tests stay ready for them.
    #[allow(dead_code)]
    fn open_tab(&mut self, id: Id) {
        if let Some(index) = self.tabs.iter().position(|t| t.host == id) {
            self.active = Some(index);
        } else if let Some(host) = self.catalog.host(id) {
            self.tabs.push(SessionTab {
                host: id,
                title: host.name.clone(),
            });
            self.active = Some(self.tabs.len() - 1);
        }
    }

    /// Hands the host to `mstsc` with the user and password of its profile, if it has one.
    fn open_rdp_external(&mut self, host: Host) {
        let mut login = None;
        if let Some(name) = self.catalog.effective_credential(host.id) {
            let profile = self
                .profiles
                .iter()
                .find(|p| p.name.to_lowercase() == name.to_lowercase());
            match profile.map(|p| (p, self.vault.password(&p.name))) {
                Some((profile, Ok(password))) => {
                    login = Some(Login {
                        user: profile.user.clone(),
                        password,
                    });
                }
                // mstsc still opens and asks for the credentials itself.
                Some((_, Err(error))) => {
                    self.error = Some(text::profiles_failed(&text::secrets_error(&error)));
                }
                None => self.error = Some(text::profile_not_here(name)),
            }
        }
        self.launcher.open_rdp(RdpJob { host, login });
    }

    /// Picks up what the session threads had to say.
    fn collect_notices(&mut self) {
        for notice in self.launcher.notices() {
            self.error = Some(match notice {
                Notice::Failed { host, error } => text::session_failed(&host, &error),
                Notice::AlreadySaved { host } => text::credentials_already_saved(&host),
            });
        }
    }

    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        self.tabs.remove(index);
        self.active = match self.active {
            Some(active) if active == index => None,
            Some(active) if active > index => Some(active - 1),
            other => other,
        };
    }

    fn close_tabs_of_missing_hosts(&mut self) {
        for index in (0..self.tabs.len()).rev() {
            if self.catalog.host(self.tabs[index].host).is_none() {
                self.close_tab(index);
            }
        }
    }

    /// Carries out the open dialog. On a validation error the dialog stays, with the reason.
    fn confirm_dialog(&mut self) {
        let Some(dialog) = self.dialog.take() else {
            return;
        };
        match dialog {
            Dialog::Host(mut form) => {
                let result = form.to_host().and_then(|host| {
                    let title = host.name.trim().to_owned();
                    let saved = match form.id {
                        Some(id) => self.catalog.update_host(host).map(|()| id),
                        None => self.catalog.add_host(host),
                    };
                    saved
                        .map(|id| (id, title))
                        .map_err(|e| text::model_error(&e))
                });
                match result {
                    Ok((id, title)) => {
                        for tab in self.tabs.iter_mut().filter(|t| t.host == id) {
                            tab.title = title.clone();
                        }
                        self.persist();
                        // A new connection with no profile, not even from its folder: offer
                        // to save user and password for it right away.
                        if form.id.is_none() && self.catalog.effective_credential(id).is_none() {
                            self.dialog = Some(Dialog::QuickProfile(QuickProfileForm {
                                host: id,
                                user: String::new(),
                                password: String::new(),
                                error: None,
                            }));
                        }
                    }
                    Err(reason) => {
                        form.error = Some(reason);
                        self.dialog = Some(Dialog::Host(form));
                    }
                }
            }
            Dialog::Folder(mut form) => {
                let saved = match form.id {
                    Some(id) => self
                        .catalog
                        .rename_folder(id, form.name.clone())
                        .map(|()| id),
                    None => self.catalog.add_folder(form.name.clone(), form.parent),
                };
                let result = saved.and_then(|id| {
                    self.catalog
                        .set_folder_credential(id, Some(form.credential.clone()))
                });
                match result {
                    Ok(()) => self.persist(),
                    Err(error) => {
                        form.error = Some(text::model_error(&error));
                        self.dialog = Some(Dialog::Folder(form));
                    }
                }
            }
            Dialog::DeleteHost(id) => {
                if self.catalog.remove_host(id).is_ok() {
                    self.close_tabs_of_missing_hosts();
                    self.persist();
                }
            }
            Dialog::DeleteFolder(id) => {
                if self.catalog.remove_folder(id).is_ok() {
                    if let Filter::Folder(shown) = self.filter
                        && self.catalog.folder(shown).is_none()
                    {
                        self.filter = Filter::All;
                    }
                    self.close_tabs_of_missing_hosts();
                    self.persist();
                }
            }
            Dialog::Profiles => {}
            Dialog::QuickProfile(mut form) => match self.save_quick_profile(&form) {
                Ok(()) => {}
                Err(reason) => {
                    form.error = Some(reason);
                    self.dialog = Some(Dialog::QuickProfile(form));
                }
            },
            Dialog::Profile(mut form) => {
                let profile = Profile {
                    name: form.name.trim().to_owned(),
                    user: form.user.clone(),
                };
                let result = match &form.original {
                    Some(old) => {
                        secrets::update(self.vault.as_mut(), old, &profile, Some(&form.password))
                    }
                    None => secrets::create(self.vault.as_mut(), &profile, &form.password),
                };
                match result {
                    Ok(()) => {
                        // Hosts and folders follow a renamed profile.
                        if let Some(old) = &form.original
                            && self.catalog.replace_credential(old, Some(&profile.name))
                        {
                            self.persist();
                        }
                        self.refresh_profiles();
                        self.dialog = Some(Dialog::Profiles);
                    }
                    Err(error) => {
                        form.error = Some(text::secrets_error(&error));
                        self.dialog = Some(Dialog::Profile(form));
                    }
                }
            }
            Dialog::DeleteProfile(name) => {
                match self.vault.delete(&name) {
                    Ok(()) => {
                        if self.catalog.replace_credential(&name, None) {
                            self.persist();
                        }
                    }
                    Err(error) => self.error = Some(text::secrets_error(&error)),
                }
                self.refresh_profiles();
                self.dialog = Some(Dialog::Profiles);
            }
        }
    }

    /// Creates a profile named after the host (made unique if needed) and gives it to the host.
    fn save_quick_profile(&mut self, form: &QuickProfileForm) -> Result<(), String> {
        let Some(host) = self.catalog.host(form.host).cloned() else {
            return Ok(());
        };
        let taken = |name: &str| {
            self.profiles
                .iter()
                .any(|p| p.name.to_lowercase() == name.to_lowercase())
        };
        let mut name = host.name.clone();
        let mut n = 2;
        while taken(&name) {
            name = format!("{} ({n})", host.name);
            n += 1;
        }
        let profile = Profile {
            name: name.clone(),
            user: form.user.clone(),
        };
        secrets::create(self.vault.as_mut(), &profile, &form.password)
            .map_err(|e| text::secrets_error(&e))?;
        self.refresh_profiles();
        let mut host = host;
        host.credential = Some(name);
        self.catalog
            .update_host(host)
            .map_err(|e| text::model_error(&e))?;
        self.persist();
        Ok(())
    }

    /// Writes the catalog to disk, if there is a place to write it.
    fn persist(&mut self) {
        if let Some(path) = &self.path {
            match store::save(path, &self.catalog) {
                Ok(()) => self.error = None,
                Err(error) => self.error = Some(text::save_failed(&error.to_string())),
            }
        }
    }
}

impl eframe::App for HostConApp {
    fn ui(&mut self, root: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.frame(root);
    }
}

impl HostConApp {
    /// One frame: news from the sessions, then drawing, then the user's actions.
    pub fn frame(&mut self, root: &mut egui::Ui) {
        if !self.waker_set {
            let ctx = root.ctx().clone();
            self.launcher
                .set_waker(Box::new(move || ctx.request_repaint()));
            self.waker_set = true;
        }
        self.collect_notices();
        for action in ui::draw(self, root) {
            self.apply(action);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Job;

    fn app() -> HostConApp {
        HostConApp::with_catalog(Catalog::default(), None)
    }

    fn add_host(app: &mut HostConApp, name: &str, address: &str) -> Id {
        app.apply(Action::NewHost);
        let Some(Dialog::Host(form)) = &mut app.dialog else {
            panic!("no host dialog");
        };
        form.name = name.to_owned();
        form.address = address.to_owned();
        form.protocol = Protocol::Ssh;
        app.apply(Action::ConfirmDialog);
        // A host without a profile is offered one at once; these tests skip it.
        if matches!(app.dialog, Some(Dialog::QuickProfile(_))) {
            app.apply(Action::CancelDialog);
        }
        assert!(app.dialog.is_none(), "dialog still open");
        app.catalog.hosts().last().unwrap().id
    }

    #[test]
    fn title_names_the_app_and_its_version() {
        let title = title_with_version();
        assert!(title.starts_with(APP_NAME));
        assert!(title.ends_with(env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn a_new_host_lands_in_the_shown_folder() {
        let mut app = app();
        let folder = app.catalog.add_folder("Clienti", None).unwrap();
        app.apply(Action::SelectFilter(Filter::Folder(folder)));
        let id = add_host(&mut app, "srv", "10.0.0.1");
        assert_eq!(app.catalog.host(id).unwrap().folder, Some(folder));
    }

    #[test]
    fn an_invalid_form_keeps_the_dialog_open_with_the_reason() {
        let mut app = app();
        app.apply(Action::NewHost);
        app.apply(Action::ConfirmDialog);
        let Some(Dialog::Host(form)) = &mut app.dialog else {
            panic!("dialog closed");
        };
        assert!(form.error.is_some());

        form.name = "srv".into();
        form.address = "h".into();
        form.port = "70000".into();
        app.apply(Action::ConfirmDialog);
        let Some(Dialog::Host(form)) = &app.dialog else {
            panic!("dialog closed");
        };
        assert_eq!(form.error.as_deref(), Some(text::INVALID_PORT));
        assert!(app.catalog.hosts().is_empty());
    }

    #[test]
    fn editing_renames_the_open_tab() {
        let mut app = app();
        let id = add_host(&mut app, "srv", "h");
        app.open_tab(id);
        app.apply(Action::EditHost(id));
        let Some(Dialog::Host(form)) = &mut app.dialog else {
            panic!("no dialog");
        };
        form.name = "srv-nuovo".into();
        form.port = "3390".into();
        app.apply(Action::ConfirmDialog);
        assert_eq!(app.tabs[0].title, "srv-nuovo");
        assert_eq!(app.catalog.host(id).unwrap().port, Some(3390));
    }

    #[test]
    fn opening_twice_reuses_the_tab_and_closing_returns_to_the_dashboard() {
        let mut app = app();
        let a = add_host(&mut app, "a", "h");
        let b = add_host(&mut app, "b", "h");
        app.open_tab(a);
        app.open_tab(b);
        app.open_tab(a);
        assert_eq!((app.tabs.len(), app.active), (2, Some(0)));

        app.apply(Action::SelectTab(1));
        app.apply(Action::CloseTab(0));
        assert_eq!((app.tabs.len(), app.active), (1, Some(0)));
        app.apply(Action::CloseTab(0));
        assert_eq!(app.active, None);
    }

    #[test]
    fn duplicate_favorite_move_and_delete() {
        let mut app = app();
        let folder = app.catalog.add_folder("Lab", None).unwrap();
        let id = add_host(&mut app, "srv", "h");
        app.apply(Action::ToggleFavorite(id));
        app.apply(Action::DuplicateHost(id));
        app.apply(Action::MoveHost(id, Some(folder)));

        let copy = app.catalog.hosts().last().unwrap();
        assert_eq!((copy.name.as_str(), copy.favorite), ("srv (copia)", false));
        let original = app.catalog.host(id).unwrap();
        assert_eq!((original.favorite, original.folder), (true, Some(folder)));

        app.open_tab(id);
        app.apply(Action::AskDeleteHost(id));
        app.apply(Action::ConfirmDialog);
        assert!(app.catalog.host(id).is_none());
        assert!(app.tabs.is_empty() && app.active.is_none());
    }

    fn recorded_rdp(recorder: &Recorder) -> RdpJob {
        match recorder.jobs.lock().unwrap().remove(0) {
            Job::Rdp(job) => job,
            other => panic!("not RDP: {other:?}"),
        }
    }

    fn recorded_ssh(recorder: &Recorder) -> SshJob {
        match recorder.jobs.lock().unwrap().remove(0) {
            Job::Ssh(job) => job,
            other => panic!("not SSH: {other:?}"),
        }
    }

    fn save_profile(app: &mut HostConApp, name: &str, user: &str, password: &str) {
        let Some(Dialog::Profile(form)) = &mut app.dialog else {
            panic!("no profile dialog");
        };
        form.name = name.to_owned();
        form.user = user.to_owned();
        form.password = password.to_owned();
        app.apply(Action::ConfirmDialog);
    }

    #[test]
    fn a_profile_is_created_renamed_and_deleted_and_hosts_follow() {
        let mut app = app();
        app.apply(Action::ShowProfiles);
        app.apply(Action::NewProfile);
        save_profile(&mut app, "Admin", r"LAB\admin", "pw-1");
        assert!(matches!(app.dialog, Some(Dialog::Profiles)));
        assert_eq!(app.profiles.len(), 1);
        assert_eq!(app.vault.password("Admin").unwrap(), "pw-1");
        app.apply(Action::CancelDialog);

        let id = add_host(&mut app, "srv", "h");
        app.apply(Action::EditHost(id));
        let Some(Dialog::Host(form)) = &mut app.dialog else {
            panic!("no dialog");
        };
        form.credential = "Admin".into();
        app.apply(Action::ConfirmDialog);

        // Renaming without typing a password keeps the saved one; the host follows the name.
        app.apply(Action::EditProfile("Admin".into()));
        save_profile(&mut app, "Dominio", r"LAB\admin", "");
        assert_eq!(app.vault.password("Dominio").unwrap(), "pw-1");
        assert_eq!(app.catalog.effective_credential(id), Some("Dominio"));

        app.apply(Action::AskDeleteProfile("Dominio".into()));
        app.apply(Action::CancelDialog);
        assert_eq!(app.profiles.len(), 1);
        app.apply(Action::AskDeleteProfile("Dominio".into()));
        app.apply(Action::ConfirmDialog);
        assert!(app.profiles.is_empty());
        assert_eq!(app.catalog.effective_credential(id), None);
    }

    #[test]
    fn an_incomplete_or_duplicate_profile_keeps_the_dialog_open() {
        let mut app = app();
        app.apply(Action::NewProfile);
        save_profile(&mut app, "Admin", "admin", "");
        let Some(Dialog::Profile(form)) = &app.dialog else {
            panic!("dialog closed");
        };
        assert_eq!(form.error.as_deref(), Some("La password è obbligatoria."));
        save_profile(&mut app, "Admin", "admin", "pw");

        app.apply(Action::NewProfile);
        save_profile(&mut app, "admin", "altro", "pw");
        assert!(matches!(&app.dialog, Some(Dialog::Profile(f)) if f.error.is_some()));
        assert_eq!(app.profiles.len(), 1);
    }

    #[test]
    fn a_folder_gives_its_profile_to_the_hosts_inside() {
        let mut app = app();
        app.apply(Action::NewFolder(None));
        let Some(Dialog::Folder(form)) = &mut app.dialog else {
            panic!("no dialog");
        };
        form.name = "Clienti".into();
        form.credential = "Admin".into();
        app.apply(Action::ConfirmDialog);
        let folder = app.catalog.folders()[0].id;

        app.apply(Action::SelectFilter(Filter::Folder(folder)));
        let host = add_host(&mut app, "srv", "h");
        assert_eq!(app.catalog.effective_credential(host), Some("Admin"));

        app.apply(Action::EditFolder(folder));
        let Some(Dialog::Folder(form)) = &mut app.dialog else {
            panic!("no dialog");
        };
        form.credential.clear();
        app.apply(Action::ConfirmDialog);
        assert_eq!(app.catalog.effective_credential(host), None);
    }

    #[test]
    fn an_rdp_host_goes_to_mstsc_with_the_login_of_its_folder_profile() {
        let recorder = Recorder::default();
        let mut app = app().with_launcher(Box::new(recorder.clone()));
        app.apply(Action::NewProfile);
        save_profile(&mut app, "Admin", r"LAB\admin", "pw-1");
        app.apply(Action::CancelDialog);

        let folder = app.catalog.add_folder("Clienti", None).unwrap();
        app.catalog
            .set_folder_credential(folder, Some("Admin".into()))
            .unwrap();
        let mut host = Host::new("srv", "srv.lab.test", Protocol::Rdp);
        host.folder = Some(folder);
        let id = app.catalog.add_host(host).unwrap();

        app.apply(Action::OpenHost(id));
        // No tab: the session is in its own window.
        assert!(app.tabs.is_empty() && app.active.is_none());
        let job = recorded_rdp(&recorder);
        let login = job.login.as_ref().unwrap();
        assert_eq!(job.host.address, "srv.lab.test");
        assert_eq!(
            (login.user.as_str(), login.password.as_str()),
            (r"LAB\admin", "pw-1")
        );
    }

    #[test]
    fn a_profile_missing_on_this_pc_still_opens_mstsc_and_says_so() {
        let recorder = Recorder::default();
        let mut app = app().with_launcher(Box::new(recorder.clone()));
        let mut host = Host::new("srv", "h", Protocol::Rdp);
        host.credential = Some("Altro PC".into());
        let id = app.catalog.add_host(host).unwrap();

        app.apply(Action::OpenHost(id));
        assert!(recorded_rdp(&recorder).login.is_none());
        assert!(app.error.as_deref().unwrap().contains("Altro PC"));
        app.apply(Action::DismissNotice);
        assert!(app.error.is_none());
    }

    #[test]
    fn rdp_options_go_through_the_form() {
        let mut app = app();
        app.apply(Action::NewHost);
        let Some(Dialog::Host(form)) = &mut app.dialog else {
            panic!("no dialog");
        };
        form.name = "srv".into();
        form.address = "h".into();
        form.rdp.windowed = true;
        form.rdp.replace_saved = true;
        form.gateway = " gw.lab.test ".into();
        app.apply(Action::ConfirmDialog);
        let rdp = &app.catalog.hosts()[0].rdp;
        assert!(rdp.windowed && rdp.clipboard && rdp.replace_saved);
        assert_eq!(rdp.gateway.as_deref(), Some("gw.lab.test"));
    }

    #[test]
    fn an_ssh_host_opens_a_terminal_as_its_own_user_else_the_profile_user() {
        let recorder = Recorder::default();
        let mut app = app().with_launcher(Box::new(recorder.clone()));
        app.apply(Action::NewProfile);
        save_profile(&mut app, "Root lab", "root", "pw");
        app.apply(Action::CancelDialog);

        let mut host = Host::new("nas", "nas.lab.test", Protocol::Ssh);
        host.credential = Some("Root lab".into());
        let id = app.catalog.add_host(host).unwrap();
        app.apply(Action::OpenHost(id));
        let job = recorded_ssh(&recorder);
        assert_eq!(job.user.as_deref(), Some("root"));
        // Only the profile name travels; ssh asks HostCon for the password.
        assert_eq!(job.password_profile.as_deref(), Some("Root lab"));
        assert!(app.tabs.is_empty());

        app.apply(Action::EditHost(id));
        let Some(Dialog::Host(form)) = &mut app.dialog else {
            panic!("no dialog");
        };
        form.ssh_user = " admin ".into();
        form.ssh_key = r"C:\chiavi\nas".into();
        app.apply(Action::ConfirmDialog);
        app.apply(Action::OpenHost(id));
        let job = recorded_ssh(&recorder);
        assert_eq!(job.user.as_deref(), Some("admin"));
        assert_eq!(job.host.ssh.key.as_deref(), Some(r"C:\chiavi\nas"));
    }

    #[test]
    fn a_new_host_without_profile_gets_one_from_the_quick_dialog() {
        let mut app = app();
        // Another profile already named like the host: the new one gets a free name.
        app.apply(Action::NewProfile);
        save_profile(&mut app, "srv", "altro", "pw");
        app.apply(Action::CancelDialog);

        app.apply(Action::NewHost);
        let Some(Dialog::Host(form)) = &mut app.dialog else {
            panic!("no dialog");
        };
        form.name = "srv".into();
        form.address = "h".into();
        app.apply(Action::ConfirmDialog);
        let Some(Dialog::QuickProfile(form)) = &mut app.dialog else {
            panic!("no quick dialog");
        };
        form.user = r"LAB\admin".into();
        app.apply(Action::ConfirmDialog);
        // No password: the dialog stays and says why.
        let Some(Dialog::QuickProfile(form)) = &mut app.dialog else {
            panic!("quick dialog closed");
        };
        assert!(form.error.is_some());
        form.password = "pw-1".into();
        app.apply(Action::ConfirmDialog);

        assert!(app.dialog.is_none());
        let id = app.catalog.hosts()[0].id;
        assert_eq!(app.catalog.effective_credential(id), Some("srv (2)"));
        assert_eq!(app.vault.password("srv (2)").unwrap(), "pw-1");
    }

    #[test]
    fn no_quick_dialog_when_the_host_has_a_profile_or_is_edited() {
        let mut app = app();
        let folder = app.catalog.add_folder("Clienti", None).unwrap();
        app.catalog
            .set_folder_credential(folder, Some("Admin".into()))
            .unwrap();
        app.apply(Action::SelectFilter(Filter::Folder(folder)));
        app.apply(Action::NewHost);
        let Some(Dialog::Host(form)) = &mut app.dialog else {
            panic!("no dialog");
        };
        form.name = "srv".into();
        form.address = "h".into();
        app.apply(Action::ConfirmDialog);
        assert!(app.dialog.is_none());

        let id = app.catalog.hosts()[0].id;
        app.catalog.move_host(id, None).unwrap();
        app.apply(Action::EditHost(id));
        app.apply(Action::ConfirmDialog);
        assert!(app.dialog.is_none());
    }

    #[test]
    fn deleting_the_shown_folder_goes_back_to_all() {
        let mut app = app();
        app.apply(Action::NewFolder(None));
        let Some(Dialog::Folder(form)) = &mut app.dialog else {
            panic!("no dialog");
        };
        form.name = "Clienti".into();
        app.apply(Action::ConfirmDialog);
        let folder = app.catalog.folders()[0].id;

        app.apply(Action::SelectFilter(Filter::Folder(folder)));
        let host = add_host(&mut app, "srv", "h");
        app.open_tab(host);
        app.apply(Action::AskDeleteFolder(folder));
        app.apply(Action::CancelDialog);
        assert_eq!(app.catalog.folders().len(), 1);

        app.apply(Action::AskDeleteFolder(folder));
        app.apply(Action::ConfirmDialog);
        assert!(app.catalog.folders().is_empty() && app.catalog.hosts().is_empty());
        assert_eq!(app.filter, Filter::All);
        assert!(app.tabs.is_empty());
    }
}

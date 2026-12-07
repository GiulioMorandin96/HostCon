//! Application state and the actions that change it.
//! Drawing lives in `ui`: it reads this state and returns `Action`s, applied here.
//! Sessions are placeholders for now: real connections come with the next milestones.

use std::path::PathBuf;

use eframe::egui;

use crate::model::{Catalog, Host, Id, Protocol};
use crate::secrets::{self, MemoryVault, Profile, Vault, WindowsVault};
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

pub enum Dialog {
    Host(HostForm),
    Folder(FolderForm),
    DeleteHost(Id),
    DeleteFolder(Id),
    /// The list of credential profiles.
    Profiles,
    Profile(ProfileForm),
    DeleteProfile(String),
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
    ConfirmDialog,
    CancelDialog,
}

pub struct HostConApp {
    pub catalog: Catalog,
    /// Where the catalog is saved; `None` when it must not be written (load failed, tests).
    path: Option<PathBuf>,
    /// A problem to show at the bottom of the window.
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
}

impl HostConApp {
    /// Reads the saved connections. On failure starts empty, says why, and never writes:
    /// the file on disk is left untouched.
    pub fn load() -> Self {
        match store::default_path().and_then(|path| store::load(&path).map(|c| (c, path))) {
            Ok((catalog, path)) => {
                Self::with_catalog(catalog, Some(path)).with_vault(Box::new(WindowsVault))
            }
            Err(error) => {
                let mut app =
                    Self::with_catalog(Catalog::default(), None).with_vault(Box::new(WindowsVault));
                app.error = Some(text::load_failed(&error.to_string()));
                app
            }
        }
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

    /// Starts with credential profiles kept in memory only; see `with_vault`.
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
        for action in ui::draw(self, root) {
            self.apply(action);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        app.apply(Action::ConfirmDialog);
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
        app.apply(Action::OpenHost(id));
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
        app.apply(Action::OpenHost(a));
        app.apply(Action::OpenHost(b));
        app.apply(Action::OpenHost(a));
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

        app.apply(Action::OpenHost(id));
        app.apply(Action::AskDeleteHost(id));
        app.apply(Action::ConfirmDialog);
        assert!(app.catalog.host(id).is_none());
        assert!(app.tabs.is_empty() && app.active.is_none());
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
        app.apply(Action::OpenHost(host));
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

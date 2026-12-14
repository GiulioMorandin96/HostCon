//! Application state and the actions that change it.
//! Drawing lives in `ui`: it reads this state and returns `Action`s, applied here.
//! RDP and SSH hosts open in tabs, inside the window (the RDP control, or a terminal).
//! «Apri in finestra esterna» opens them in `mstsc` or in Windows Terminal.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use eframe::egui;

use crate::export::{self, Backup, ExportError};
use crate::import::{self, ImportError, Plan};
use crate::reachability::{Reach, Reachability, Target};
use crate::settings::{Accent, Settings, StartView, Theme};

use crate::model::{Catalog, FolderIcon, Host, Id, Protocol, RdpOptions, SshOptions, WebOptions};
use crate::preview::Thumbnail;
use crate::secrets::{self, MemoryVault, Profile, RdpEntry, SystemVault, Vault};
use crate::session::embedded::{
    DesktopSize, EmbeddedSession, PixelRect, RdpEvent, desktop_size, ended_by_user,
};
use crate::session::terminal::{GridSize, Terminal};
use crate::session::{
    ExternalLauncher, Launcher, Login, Notice, PageJob, Placement, RdpJob, Recorder, SessionError,
    SshJob, VncJob, WebJob,
};
use crate::terminal_view::TerminalView;
use crate::update::{self, Check, Release, UpdateError};
use crate::view::{self, Filter};
use crate::{store, text, ui};

pub const APP_NAME: &str = "HostCon";

/// Where an update the user asked for stands (ADR-0011); shown in the settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum UpdateState {
    Idle,
    Checking,
    UpToDate,
    Available(Release),
    /// Being downloaded and checked; then the install starts and HostCon closes.
    Downloading(Release),
}

/// What the update thread has to say.
#[derive(Debug)]
pub enum UpdateNews {
    Checked(Result<Check, UpdateError>),
    /// The install has started, and waits for HostCon to close.
    Installing(Result<(), UpdateError>),
}

/// How long the tab must keep its size before the remote desktop follows it.
const RESIZE_DELAY: Duration = Duration::from_millis(400);

/// How long after sign-in the preview is taken: the remote desktop has drawn itself by then.
/// [DA VERIFICARE] on a slow server.
const SNAPSHOT_DELAY: Duration = Duration::from_secs(8);
/// Leaving a tab takes a new preview only if the last one is older than this.
const SNAPSHOT_AGAIN: Duration = Duration::from_secs(20);
/// How many more times a blank picture is taken again, `SNAPSHOT_DELAY` apart.
const SNAPSHOT_TRIES: u32 = 3;

/// Window title shown to the user, e.g. "HostCon 0.1.0".
pub fn title_with_version() -> String {
    format!("{APP_NAME} {}", env!("CARGO_PKG_VERSION"))
}

/// An RDP session just started inside the window.
struct Embedded {
    session: Box<dyn EmbeddedSession>,
    /// See `SessionTab::rdp_before`.
    rdp_before: Option<Option<RdpEntry>>,
}

/// An open session tab: an RDP session inside the window, or a terminal.
pub struct SessionTab {
    pub host: Id,
    pub title: String,
    /// The RDP session; `None` for a terminal, and once the session has ended with a problem.
    session: Option<Box<dyn EmbeddedSession>>,
    /// The terminal of an SSH tab. It stays after the program ended, to show its last words.
    pub terminal: Option<Terminal>,
    pub view: TerminalView,
    /// Why the session ended; the tab then offers to reconnect.
    pub ended: Option<String>,
    /// Signed in: the remote desktop can follow the size of the tab.
    signed_in: bool,
    /// The remote desktop size last asked for.
    desktop: Option<DesktopSize>,
    /// A new size waiting for the tab to stop changing.
    pending: Option<(DesktopSize, Instant)>,
    /// Detached to the whole screen.
    full_screen: bool,
    /// When to take the preview of the remote desktop, a moment after sign-in.
    snap_at: Option<Instant>,
    /// When the last preview was taken.
    snapped: Option<Instant>,
    /// Pictures that came out blank since sign-in.
    snap_tries: u32,
    /// On screen at the last frame.
    shown: bool,
    /// With a profile, the `TERMSRV/<host>` entry as it was when the session started: at
    /// sign-in, a different one means Windows saved other credentials.
    rdp_before: Option<Option<RdpEntry>>,
}

impl SessionTab {
    fn new(host: &Host, started: Embedded) -> Self {
        Self {
            session: Some(started.session),
            rdp_before: started.rdp_before,
            ..Self::empty(host)
        }
    }

    fn with_terminal(host: &Host, terminal: Terminal) -> Self {
        Self {
            terminal: Some(terminal),
            ..Self::empty(host)
        }
    }

    fn empty(host: &Host) -> Self {
        Self {
            host: host.id,
            title: host.name.clone(),
            session: None,
            terminal: None,
            view: TerminalView::default(),
            ended: None,
            signed_in: false,
            desktop: None,
            pending: None,
            full_screen: false,
            snap_at: None,
            snapped: None,
            snap_tries: 0,
            shown: false,
            rdp_before: None,
        }
    }

    /// Takes the preview, if the session shows its desktop. A tab left or closed again
    /// soon after the last picture keeps that one.
    fn snapshot(&mut self, now: Instant, again_after: Duration) -> Option<Thumbnail> {
        if !self.signed_in || self.full_screen {
            return None;
        }
        if self
            .snapped
            .is_some_and(|at| now.saturating_duration_since(at) < again_after)
        {
            return None;
        }
        match self.session.as_ref()?.snapshot() {
            Some(thumbnail) => {
                self.snapped = Some(now);
                self.snap_at = None;
                Some(thumbnail)
            }
            // Nothing drawn yet (or a blank screen): a few more tries, then none.
            None => {
                self.snap_tries += 1;
                self.snap_at = (self.snap_tries <= SNAPSHOT_TRIES).then(|| now + SNAPSHOT_DELAY);
                None
            }
        }
    }

    /// A terminal tab (SSH), as opposed to an RDP one.
    pub fn is_terminal(&self) -> bool {
        self.terminal.is_some()
    }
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
    /// Used only when the protocol is web.
    pub web_http: bool,
    pub web_path: String,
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
            web_http: host.web.http,
            web_path: host.web.path.clone().unwrap_or_default(),
            error: None,
        }
    }

    /// The port used when the field is empty.
    pub fn default_port(&self) -> u16 {
        if self.protocol == Protocol::Web && self.web_http {
            crate::model::HTTP_PORT
        } else {
            self.protocol.default_port()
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
        // Dropped by the catalog when the protocol takes no profile (web, Telnet).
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
        if self.protocol == Protocol::Web {
            host.web = WebOptions {
                http: self.web_http,
                path: Some(self.web_path.clone()),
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
    pub icon: Option<FolderIcon>,
    /// The icon in colour instead of black and white.
    pub icon_color: bool,
    pub error: Option<String>,
}

/// The password that will protect an export, typed twice, and what goes in it. The password
/// stays here only while the dialog is open.
pub struct ExportForm {
    pub selection: export::Selection,
    pub password: String,
    pub again: String,
    pub error: Option<String>,
}

/// A HostCon export picked for import, waiting for its password.
pub struct UnlockForm {
    /// Name of the file, to show.
    pub file: String,
    bytes: Vec<u8>,
    pub password: String,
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
    /// Opened because Windows saved other credentials for a host: the new password must be
    /// typed again (Windows does not give it), and the saved copy goes once the profile has it.
    pub refresh: Option<ProfileRefresh>,
}

/// The host whose credentials Windows saved, and the entry it saved them in.
pub struct ProfileRefresh {
    /// Name of the host, to show.
    pub host: String,
    pub address: String,
    pub entry: RdpEntry,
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
    /// What an import will add, before it is confirmed.
    Import(Plan),
    Settings(SettingsForm),
    Export(ExportForm),
    Unlock(UnlockForm),
    /// What a HostCon export will add, before it is confirmed.
    Restore(Backup),
}

/// Something the user asked for while a frame was drawn.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    ShowDashboard,
    SelectTab(usize),
    CloseTab(usize),
    SelectFilter(Filter),
    OpenHost(Id),
    /// RDP in `mstsc` instead of a tab.
    OpenExternal(Id),
    /// Closes the tab and opens its host in `mstsc`.
    MoveOutside(usize),
    Reconnect(usize),
    FullScreen(usize),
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
    /// Picks files to import with the «Apri» dialog.
    Import,
    /// Imports these files (dropped on the window).
    ImportFiles(Vec<PathBuf>),
    /// Asks the password for an export of everything.
    Export,
    /// Opens a connection typed in the search box, without saving it.
    QuickConnect(Box<Host>),
    ShowSettings,
    /// Asks for the latest version: only on the user's click, never by itself (ADR-0011).
    CheckUpdates,
    /// Downloads the version found, installs it and restarts HostCon; where this copy cannot
    /// replace itself (portable), opens its page instead.
    InstallUpdate,
    /// Opens the page of the version found, or of every release, in the browser.
    OpenReleases,
    /// The next tab to the right, after the last one the Dashboard (Ctrl+Tab).
    NextTab,
    /// The next tab to the left (Ctrl+Maiusc+Tab).
    PreviousTab,
    DismissNotice,
    ConfirmDialog,
    CancelDialog,
}

pub struct HostConApp {
    pub catalog: Catalog,
    /// Where the catalog is saved; `None` when it must not be written (load failed, tests).
    path: Option<PathBuf>,
    /// A problem or a notice to show at the bottom of the window.
    pub message: Option<Message>,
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
    /// Credentials Windows saved for a host during a session (host, address, entry): each
    /// opens its profile, one at a time, when no other dialog is open.
    refreshes: Vec<(Id, String, RdpEntry)>,
    launcher: Box<dyn Launcher>,
    /// Whether the launcher already knows how to wake the interface.
    waker_set: bool,
    /// Whether the colour emoji font family is declared (see `emoji`).
    fonts_set: bool,
    /// Handle of the main window, which hosts the RDP sessions.
    parent: Option<isize>,
    /// Where a session tab shows its session, in points; set by `ui` on every frame.
    pub session_area: egui::Rect,
    pixels_per_point: f32,
    /// How many cells a terminal gets in the session area; set by `ui` on every frame.
    pub terminal_grid: GridSize,
    /// Whether egui's zoom keys (Ctrl +/−) were last turned off, because a terminal was in
    /// front and those keys belong to the program; `None` before the first frame. Ctrl+Q
    /// never quits: closing HostCon closes every session, so only the window's X does it.
    shortcuts_off: Option<bool>,
    /// An import or an export under way, on a thread of its own: files being picked, read,
    /// decrypted or written. `None` from the thread means the user picked nothing.
    import: Option<Receiver<Option<Work>>>,
    /// Wakes the interface when the import thread is done; set on the first frame.
    repaint: Option<egui::Context>,
    pub settings: Settings,
    /// Where the settings are saved; `None` in tests.
    settings_path: Option<PathBuf>,
    /// The theme and accent last given to egui; `None` before the first frame.
    theme_applied: Option<(Theme, Accent)>,
    reachability: Reachability,
    /// Hosts opened from the search box: they live only as long as their tab.
    quick_hosts: Vec<Host>,
    /// Id of the next of them, counted down from the top so it never meets a catalog id.
    next_quick_id: Id,
    /// The previews of the remote desktops, ready to draw on the cards.
    pub previews: HashMap<Id, egui::TextureHandle>,
    /// Previews taken or read from disk, not yet turned into textures.
    fresh_previews: Vec<(Id, Thumbnail)>,
    /// Where the previews are kept; `None` when they must not be written (tests).
    previews_folder: Option<PathBuf>,
    /// The previews being read from disk, on a thread of their own.
    previews_reading: Option<Receiver<Vec<(Id, Thumbnail)>>>,
    /// Whether the previews on disk were read (or asked for) since they were turned on.
    previews_read: bool,
    /// Whether RDP opens in a tab: on this system only where the control exists (Windows);
    /// the tests keep it on to drive the tabs with a recorder on any system.
    rdp_in_tab: bool,
    /// Whether the RDP client gets the profile's password: not on macOS, where Windows App asks
    /// for it itself (the Keychain is then never read for RDP). On in the tests.
    rdp_password: bool,
    pub update: UpdateState,
    /// The check or the download under way, on a thread of its own.
    update_job: Option<Receiver<UpdateNews>>,
    /// Whether this copy of HostCon can install an update itself; off in the tests, so that
    /// they never start an installer.
    pub can_install: bool,
    /// Asks for the latest version: GitHub on this PC, a stand-in in the tests, which never
    /// go to the network.
    check_update: fn() -> Result<Check, UpdateError>,
    /// Set when the update's install has started: the window closes at the end of the frame.
    pub quitting: bool,
}

/// What the bar at the bottom of the window says.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MessageKind {
    /// Something went wrong or needs the user: shown in the error color.
    Error,
    /// The outcome of something that went well: shown in the normal color.
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Message {
    pub kind: MessageKind,
    pub text: String,
}

/// The settings being edited.
pub struct SettingsForm {
    pub reachability: bool,
    pub theme: Theme,
    pub accent: Accent,
    pub previews: bool,
    /// Path of the VNC viewer; empty looks for a known one.
    pub vnc_viewer: String,
    /// The group shown at start.
    pub start_view: StartView,
    pub error: Option<String>,
}

/// What the reachability check looks at: every saved host, except RDP behind a gateway,
/// which cannot be reached directly.
fn reach_targets(catalog: &Catalog) -> Vec<Target> {
    catalog
        .hosts()
        .iter()
        .filter(|h| !(h.protocol == Protocol::Rdp && h.rdp.gateway.is_some()))
        .map(|h| Target {
            id: h.id,
            address: h.address.clone(),
            port: h.effective_port(),
        })
        .collect()
}

/// Type of the files offered by «Importa…».
const IMPORT_PATTERNS: &str = "*.hostcon;*.xml;*.rdp";

/// What the import thread brings back.
enum Work {
    /// mRemoteNG or `.rdp` files, read.
    Plan(Result<Plan, ImportError>),
    /// A HostCon export: its password is asked next.
    Locked { file: String, bytes: Vec<u8> },
    /// The export, decrypted with the password of `form`, or why not.
    Opened {
        form: UnlockForm,
        result: Result<Backup, ExportError>,
    },
    /// Where the export was written, with how many hosts and profiles; or why it failed.
    Exported(Result<(PathBuf, usize, usize), String>),
}

/// The files picked or dropped, read: a HostCon export alone, or files for `import`.
fn read_picked(paths: &[PathBuf]) -> Option<Work> {
    let [path] = paths else {
        return (!paths.is_empty()).then(|| Work::Plan(import::read_files(paths)));
    };
    let is_export = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(export::EXTENSION));
    if !is_export {
        return Some(Work::Plan(import::read_files(paths)));
    }
    let file = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    Some(match std::fs::read(path) {
        Ok(bytes) if export::is_export(&bytes) => Work::Locked { file, bytes },
        Ok(_) => Work::Plan(Err(ImportError::NotHostCon { file })),
        Err(error) => Work::Plan(Err(ImportError::Read { file, error })),
    })
}

impl HostConApp {
    /// Shows a problem in the bar at the bottom, in the error color.
    pub fn show_error(&mut self, text: String) {
        self.message = Some(Message {
            kind: MessageKind::Error,
            text,
        });
    }

    /// Shows the outcome of something that went well, in the normal color.
    pub fn show_info(&mut self, text: String) {
        self.message = Some(Message {
            kind: MessageKind::Info,
            text,
        });
    }

    /// The text in the bar at the bottom, if any.
    pub fn message_text(&self) -> Option<&str> {
        self.message.as_ref().map(|m| m.text.as_str())
    }

    /// Reads the saved connections. On failure starts empty, says why, and never writes:
    /// the file on disk is left untouched.
    pub fn load() -> Self {
        let mut app =
            match store::default_path().and_then(|path| store::load(&path).map(|c| (c, path))) {
                Ok((catalog, path)) => Self::with_catalog(catalog, Some(path)).on_this_pc(),
                Err(error) => {
                    let mut app = Self::with_catalog(Catalog::default(), None).on_this_pc();
                    app.show_error(text::load_failed(&error.to_string()));
                    app
                }
            };
        // Settings that cannot be read give the defaults, and the file is left as it is
        // until the user saves new ones.
        match store::settings_path().and_then(|path| store::load_settings(&path).map(|s| (s, path)))
        {
            Ok((settings, path)) => app = app.with_settings(settings, Some(path)),
            Err(error) => {
                app = app.with_settings(Settings::default(), None);
                app.show_error(text::settings_load_failed(&error.to_string()));
            }
        }
        app.with_previews_folder(store::previews_folder().ok())
    }

    /// Uses these settings; with a path, changes to them are saved there. The side list
    /// starts on the group they choose.
    pub fn with_settings(mut self, settings: Settings, path: Option<PathBuf>) -> Self {
        self.filter = view::start_filter(&self.catalog, settings.start_view);
        self.settings = settings;
        self.settings_path = path;
        self
    }

    /// The real credential store and real `mstsc`.
    fn on_this_pc(self) -> Self {
        self.with_vault(Box::new(SystemVault))
            .with_launcher(Box::new(ExternalLauncher::default()))
            .with_rdp_in_tab(crate::session::RDP_IN_TAB)
            .with_rdp_password(crate::session::RDP_PASSWORD)
            .with_can_install(update::can_install())
            .with_update_check(update::check)
    }

    /// Where «Cerca aggiornamenti» asks for the latest version.
    pub fn with_update_check(mut self, check: fn() -> Result<Check, UpdateError>) -> Self {
        self.check_update = check;
        self
    }

    /// Whether «Aggiorna e riavvia» installs the update or only opens its page.
    pub fn with_can_install(mut self, can_install: bool) -> Self {
        self.can_install = can_install;
        self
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
                self.show_error(text::profiles_failed(&text::secrets_error(&error)));
            }
        }
    }

    /// Starts with credential profiles kept in memory only and sessions only recorded;
    /// see `with_vault` and `with_launcher`.
    pub fn with_catalog(catalog: Catalog, path: Option<PathBuf>) -> Self {
        Self {
            catalog,
            path,
            message: None,
            filter: Filter::All,
            search: String::new(),
            focus_search: false,
            tabs: Vec::new(),
            active: None,
            dialog: None,
            vault: Box::new(MemoryVault::default()),
            profiles: Vec::new(),
            refreshes: Vec::new(),
            launcher: Box::new(Recorder::default()),
            waker_set: false,
            fonts_set: false,
            parent: None,
            session_area: egui::Rect::NOTHING,
            pixels_per_point: 1.0,
            terminal_grid: GridSize::DEFAULT,
            shortcuts_off: None,
            import: None,
            repaint: None,
            // No checks over the network unless the settings ask for them (see `load`).
            settings: {
                let mut settings = Settings::default();
                settings.reachability = false;
                settings
            },
            settings_path: None,
            theme_applied: None,
            reachability: Reachability::default(),
            quick_hosts: Vec::new(),
            next_quick_id: Id::MAX,
            previews: HashMap::new(),
            fresh_previews: Vec::new(),
            previews_folder: None,
            previews_reading: None,
            previews_read: false,
            rdp_in_tab: true,
            rdp_password: true,
            update: UpdateState::Idle,
            update_job: None,
            can_install: false,
            // No request over the network unless `load` sets the real one.
            check_update: || Ok(Check::UpToDate),
            quitting: false,
        }
    }

    /// Keeps the previews in this folder (read at the first frame, written when taken).
    pub fn with_previews_folder(mut self, folder: Option<PathBuf>) -> Self {
        self.previews_folder = folder;
        self.previews_read = false;
        self
    }

    /// Whether the RDP client gets the password of the profile, or only its user.
    pub fn with_rdp_password(mut self, password: bool) -> Self {
        self.rdp_password = password;
        self
    }

    /// RDP in a tab (`true`) or always in the external client.
    pub fn with_rdp_in_tab(mut self, in_tab: bool) -> Self {
        self.rdp_in_tab = in_tab;
        self
    }

    /// The main window, given by its handle: RDP sessions open inside it.
    pub fn with_parent_window(mut self, parent: Option<isize>) -> Self {
        self.parent = parent;
        self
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
            Action::OpenExternal(id) => {
                if let Some(host) = self.find_host(id).cloned() {
                    self.open_external(host);
                }
            }
            Action::MoveOutside(index) => {
                // Taken before the tab closes: a host from the search box goes with its tab.
                if let Some(host) = self
                    .tabs
                    .get(index)
                    .and_then(|tab| self.find_host(tab.host))
                    .cloned()
                {
                    self.close_tab(index);
                    self.open_external(host);
                }
            }
            Action::QuickConnect(mut host) => {
                host.id = self.next_quick_id;
                self.next_quick_id -= 1;
                let id = host.id;
                self.quick_hosts.push(*host);
                self.open_host(id);
                // Nothing opened in a tab (e.g. `mstsc` outside): nothing to keep.
                self.forget_quick_hosts();
            }
            Action::ShowSettings => {
                self.dialog = Some(Dialog::Settings(SettingsForm {
                    reachability: self.settings.reachability,
                    theme: self.settings.theme,
                    accent: self.settings.accent,
                    previews: self.settings.previews,
                    vnc_viewer: self.settings.vnc_viewer.clone().unwrap_or_default(),
                    start_view: self.settings.start_view,
                    error: None,
                }));
            }
            Action::NextTab => self.step_tab(true),
            Action::PreviousTab => self.step_tab(false),
            Action::Reconnect(index) => self.reconnect(index),
            Action::FullScreen(index) => {
                if let Some(session) = self.tabs.get_mut(index).and_then(|t| t.session.as_mut()) {
                    session.full_screen();
                }
            }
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
                    icon: None,
                    icon_color: false,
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
                        icon: folder.icon,
                        icon_color: folder.icon_color,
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
                    refresh: None,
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
                        refresh: None,
                    }));
                }
            }
            Action::AskDeleteProfile(name) => self.dialog = Some(Dialog::DeleteProfile(name)),
            Action::Import => {
                let owner = self.parent;
                self.start_import(move || {
                    // mRemoteNG keeps its file here; elsewhere the dialog starts where it was.
                    let start = std::env::var_os("APPDATA")
                        .map(|d| PathBuf::from(d).join("mRemoteNG"))
                        .filter(|d| d.is_dir());
                    crate::file_dialog::pick_files(
                        owner,
                        text::IMPORT_PICK_TITLE,
                        text::IMPORT_FILTER,
                        IMPORT_PATTERNS,
                        start.as_deref(),
                    )
                });
            }
            Action::ImportFiles(paths) => self.start_import(move || paths),
            Action::Export => {
                self.dialog = Some(Dialog::Export(ExportForm {
                    selection: export::Selection::all(&self.catalog),
                    password: String::new(),
                    again: String::new(),
                    error: None,
                }));
            }
            Action::DismissNotice => self.message = None,
            Action::CheckUpdates => {
                let check = self.check_update;
                self.start_update(UpdateState::Checking, move || UpdateNews::Checked(check()));
            }
            Action::InstallUpdate => {
                if let UpdateState::Available(release) = &self.update {
                    let release = release.clone();
                    if self.can_install {
                        self.start_update(UpdateState::Downloading(release.clone()), move || {
                            UpdateNews::Installing(update::download_and_install(&release))
                        });
                    } else {
                        self.apply(Action::OpenReleases);
                    }
                }
            }
            Action::OpenReleases => {
                let version = match &self.update {
                    UpdateState::Available(r) | UpdateState::Downloading(r) => Some(r.version),
                    _ => None,
                };
                self.launcher.open_page(PageJob {
                    name: text::CHECK_UPDATES.to_owned(),
                    url: update::releases_page(version),
                });
            }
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
        let Some(host) = self.find_host(id).cloned() else {
            return;
        };
        match host.protocol {
            Protocol::Rdp if self.rdp_in_tab => self.open_rdp_tab(host),
            Protocol::Rdp => self.open_rdp_external(host),
            Protocol::Ssh | Protocol::Telnet => self.open_ssh_tab(host),
            Protocol::Web => self.open_web(host),
            Protocol::Vnc => self.open_vnc(host),
        }
    }

    /// RDP in `mstsc`, SSH and Telnet in Windows Terminal; web and VNC open outside anyway.
    fn open_external(&mut self, host: Host) {
        match host.protocol {
            Protocol::Rdp => self.open_rdp_external(host),
            Protocol::Ssh | Protocol::Telnet => self.open_ssh_external(host),
            Protocol::Web => self.open_web(host),
            Protocol::Vnc => self.open_vnc(host),
        }
    }

    /// A saved host, or one opened from the search box.
    pub fn find_host(&self, id: Id) -> Option<&Host> {
        self.catalog
            .host(id)
            .or_else(|| self.quick_hosts.iter().find(|h| h.id == id))
    }

    /// Hosts from the search box whose tab is gone.
    fn forget_quick_hosts(&mut self) {
        let tabs = &self.tabs;
        self.quick_hosts
            .retain(|host| tabs.iter().any(|tab| tab.host == host.id));
    }

    /// Ctrl+Tab and Ctrl+Maiusc+Tab: the Dashboard, then each tab in turn, and round again.
    fn step_tab(&mut self, forward: bool) {
        // Position 0 is the Dashboard, tab `i` is position `i + 1`.
        let count = self.tabs.len() + 1;
        let now = self.active.map_or(0, |index| index + 1);
        let next = if forward {
            (now + 1) % count
        } else {
            (now + count - 1) % count
        };
        self.active = next.checked_sub(1);
    }

    /// How the host answered the last check; `None` when it was not checked (or checks are off).
    pub fn reach(&self, id: Id) -> Option<Reach> {
        if self.settings.reachability {
            self.reachability.status(id)
        } else {
            None
        }
    }

    /// Shows the host's tab, or opens a new one with `ssh` (or `telnet`) in a terminal. When
    /// the terminal cannot start, the session opens in Windows Terminal and the notice says why.
    fn open_ssh_tab(&mut self, host: Host) {
        if let Some(index) = self.tabs.iter().position(|t| t.host == host.id) {
            self.active = Some(index);
            return;
        }
        let job = self.ssh_job(host.clone());
        match self.launcher.open_terminal(job, self.terminal_grid) {
            Ok(terminal) => {
                self.tabs.push(SessionTab::with_terminal(&host, terminal));
                self.active = Some(self.tabs.len() - 1);
            }
            Err(error @ SessionError::StartTerminal(_)) => {
                let name = host.name.clone();
                self.open_ssh_external(host);
                self.show_error(text::embedded_unavailable(&name, &error));
            }
            // Windows Terminal would fail the same way.
            Err(error) => self.show_error(text::session_failed(&host.name, &error)),
        }
    }

    /// Shows the host's tab, or opens a new one with the session inside. When the window
    /// cannot host it, the session opens in `mstsc` and the notice says why.
    fn open_rdp_tab(&mut self, host: Host) {
        if let Some(index) = self.tabs.iter().position(|t| t.host == host.id) {
            self.active = Some(index);
            return;
        }
        match self.start_embedded(&host) {
            Ok(started) => {
                self.tabs.push(SessionTab::new(&host, started));
                self.active = Some(self.tabs.len() - 1);
            }
            Err(error) => {
                let name = host.name.clone();
                self.open_rdp_external(host);
                self.show_error(text::embedded_unavailable(&name, &error));
            }
        }
    }

    fn start_embedded(&mut self, host: &Host) -> Result<Embedded, SessionError> {
        let login = self.rdp_login(host);
        // Before the control can show the Windows dialog that saves credentials.
        let rdp_before = login
            .is_some()
            .then(|| self.vault.rdp_entry(&host.address).ok())
            .flatten();
        let placement = Placement {
            parent: self.parent,
            area: self.session_pixels(),
            pixels_per_point: self.pixels_per_point,
        };
        let session = self.launcher.embed_rdp(
            RdpJob {
                host: host.clone(),
                login,
            },
            placement,
        )?;
        Ok(Embedded {
            session,
            rdp_before,
        })
    }

    /// A new session in the tab of an ended one.
    fn reconnect(&mut self, index: usize) {
        let Some(host) = self
            .tabs
            .get(index)
            .and_then(|tab| self.find_host(tab.host))
            .cloned()
        else {
            return;
        };
        if self.tabs[index].is_terminal() {
            let job = self.ssh_job(host.clone());
            let started = self.launcher.open_terminal(job, self.terminal_grid);
            let tab = &mut self.tabs[index];
            match started {
                Ok(terminal) => {
                    tab.terminal = Some(terminal);
                    tab.view = TerminalView::default();
                    tab.ended = None;
                }
                Err(error) => tab.ended = Some(text::session_failed(&host.name, &error)),
            }
            return;
        }
        let started = self.start_embedded(&host);
        let tab = &mut self.tabs[index];
        tab.signed_in = false;
        tab.full_screen = false;
        tab.desktop = None;
        tab.pending = None;
        match started {
            Ok(started) => {
                tab.session = Some(started.session);
                tab.rdp_before = started.rdp_before;
                tab.ended = None;
            }
            Err(error) => tab.ended = Some(text::session_failed(&host.name, &error)),
        }
    }

    fn session_pixels(&self) -> PixelRect {
        let area = self.session_area;
        PixelRect::from_points(
            (area.min.x, area.min.y),
            (area.max.x, area.max.y),
            self.pixels_per_point,
        )
    }

    /// Takes what the sessions reported: sign-in, and the end of the session. A session the
    /// user ended closes its tab; one ended by a problem leaves the tab with the reason.
    fn collect_session_events(&mut self) {
        let mut finished = Vec::new();
        let mut signed_in = Vec::new();
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            // A program that ended well (`exit` on the host) closes its tab, as in Windows
            // Terminal; otherwise the tab keeps its last output and says how it ended.
            if tab.ended.is_none()
                && let Some(exit) = tab.terminal.as_ref().and_then(Terminal::exit)
            {
                if exit.code == Some(0) {
                    finished.push(index);
                } else {
                    tab.ended = Some(text::terminal_ended(&tab.title, exit.code));
                }
            }
            let Some(session) = &mut tab.session else {
                continue;
            };
            for event in session.take_events() {
                match event {
                    RdpEvent::LoginComplete => {
                        tab.signed_in = true;
                        tab.desktop = None;
                        tab.snap_at = Some(Instant::now() + SNAPSHOT_DELAY);
                        tab.snapped = None;
                        tab.snap_tries = 0;
                        if let Some(before) = tab.rdp_before.take() {
                            signed_in.push((tab.host, before));
                        }
                    }
                    RdpEvent::Disconnected { reason, extended } => {
                        tab.signed_in = false;
                        if ended_by_user(reason, extended) {
                            finished.push(index);
                        } else {
                            let why = session.disconnect_text(reason);
                            tab.ended = Some(text::session_ended(&tab.title, &why));
                        }
                    }
                    RdpEvent::FatalError { code } => {
                        tab.ended =
                            Some(text::session_ended(&tab.title, &text::control_error(code)));
                    }
                    RdpEvent::FullScreen(on) => tab.full_screen = on,
                    RdpEvent::Connecting | RdpEvent::Connected | RdpEvent::Other => {}
                }
            }
            if tab.ended.is_some() {
                tab.session = None;
            }
        }
        for index in finished.into_iter().rev() {
            self.close_tab(index);
        }
        // Signed in: any credentials typed in the Windows dialog worked, and are saved now
        // if the user asked.
        for (host, before) in signed_in {
            let Some(address) = self.find_host(host).map(|h| h.address.clone()) else {
                continue;
            };
            if let Ok(after) = self.vault.rdp_entry(&address)
                && let Some(entry) = secrets::saved_by_windows(before.as_ref(), after)
            {
                self.refreshes.push((host, address, entry));
            }
        }
    }

    /// Shows the session of the tab in front, over the tab's area, and hides the others. A
    /// dialog hides it too: the session window would cover it. Once the tab keeps its size
    /// for a moment, the remote desktop takes that size.
    fn place_sessions(&mut self, ctx: &egui::Context) {
        let area = self.session_pixels();
        let shown = if self.dialog.is_none() {
            self.active
        } else {
            None
        };
        let in_tab = desktop_size(area, self.pixels_per_point);
        let now = Instant::now();
        let mut taken = Vec::new();
        for (index, tab) in self.tabs.iter_mut().enumerate() {
            if tab.session.is_none() {
                tab.shown = false;
                continue;
            }
            let visible = shown == Some(index);
            // Only saved hosts get a preview: one from the search box has no card.
            let previews = self.settings.previews && self.catalog.host(tab.host).is_some();
            if previews {
                // Leaving the tab: the desktop as the user last saw it, before it hides.
                let due = tab.snap_at.is_some_and(|at| now >= at);
                let picture = if tab.shown && !visible {
                    tab.snapshot(now, SNAPSHOT_AGAIN)
                } else if tab.shown && visible && due {
                    tab.snapshot(now, Duration::ZERO)
                } else {
                    None
                };
                if let Some(picture) = picture {
                    taken.push((tab.host, picture));
                }
                if visible && let Some(at) = tab.snap_at {
                    ctx.request_repaint_after(at.saturating_duration_since(now));
                }
            }
            tab.shown = visible;
            let Some(session) = &mut tab.session else {
                continue;
            };
            session.place(visible.then_some(area));
            // On the whole screen the control does not scale: the desktop takes the monitor's size.
            let wanted = match (tab.full_screen, session.screen()) {
                (true, Some(screen)) => desktop_size(screen, self.pixels_per_point),
                _ => in_tab,
            };
            let visible = visible || tab.full_screen;
            if !visible || !tab.signed_in || tab.desktop == Some(wanted) {
                continue;
            }
            match tab.pending {
                Some((size, since)) if size == wanted => {
                    let waited = now.saturating_duration_since(since);
                    if waited >= RESIZE_DELAY {
                        // A server that refuses keeps the size it has; the control scales it.
                        session.resize_desktop(wanted);
                        tab.desktop = Some(wanted);
                        tab.pending = None;
                    } else {
                        ctx.request_repaint_after(RESIZE_DELAY - waited);
                    }
                }
                _ => {
                    tab.pending = Some((wanted, now));
                    ctx.request_repaint_after(RESIZE_DELAY);
                }
            }
        }
        for (host, picture) in taken {
            self.keep_preview(host, picture);
        }
    }

    /// A preview just taken: shown on the card from the next frame, and written to disk on a
    /// thread of its own.
    fn keep_preview(&mut self, host: Id, picture: Thumbnail) {
        if let Some(folder) = self.previews_folder.clone() {
            let copy = picture.clone();
            // A preview that cannot be written is simply missing next time: not worth a
            // message. The same for a thread that cannot start.
            let _ = std::thread::Builder::new()
                .name("preview".into())
                .spawn(move || store::save_preview(&folder, host, &copy));
        }
        self.fresh_previews.retain(|(id, _)| *id != host);
        self.fresh_previews.push((host, picture));
    }

    /// Reads the previews on disk once they are on, and turns the new ones into textures.
    fn collect_previews(&mut self, ctx: &egui::Context) {
        if !self.settings.previews {
            return;
        }
        if !self.previews_read {
            self.previews_read = true;
            if let Some(folder) = self.previews_folder.clone() {
                let hosts: Vec<Id> = self
                    .catalog
                    .hosts()
                    .iter()
                    .filter(|h| h.protocol == Protocol::Rdp)
                    .map(|h| h.id)
                    .collect();
                let (sender, receiver) = channel();
                let waker = ctx.clone();
                let started =
                    std::thread::Builder::new()
                        .name("previews".into())
                        .spawn(move || {
                            // Pictures of hosts gone meanwhile (the file edited by hand, say)
                            // would end up on a new host with the same id.
                            let _ = store::prune_previews(&folder, &hosts);
                            let _ = sender.send(store::load_previews(&folder, &hosts));
                            waker.request_repaint();
                        });
                if started.is_ok() {
                    self.previews_reading = Some(receiver);
                }
            }
        }
        if let Some(receiver) = &self.previews_reading {
            match receiver.try_recv() {
                Ok(read) => {
                    self.previews_reading = None;
                    // One taken meanwhile is newer than the one on disk.
                    for (host, picture) in read {
                        if !self.fresh_previews.iter().any(|(id, _)| *id == host)
                            && !self.previews.contains_key(&host)
                        {
                            self.fresh_previews.push((host, picture));
                        }
                    }
                }
                Err(TryRecvError::Disconnected) => self.previews_reading = None,
                Err(TryRecvError::Empty) => {}
            }
        }
        for (host, picture) in self.fresh_previews.drain(..) {
            let image = egui::ColorImage::from_rgba_unmultiplied(
                [picture.width as usize, picture.height as usize],
                &picture.rgba,
            );
            let texture = ctx.load_texture(
                format!("preview-{host}"),
                image,
                egui::TextureOptions::LINEAR,
            );
            self.previews.insert(host, texture);
        }
    }

    /// Forgets the previews of these hosts, on disk too: a host deleted, or now pointing
    /// somewhere else. Ids are given again to new hosts, so the files must not stay.
    fn forget_previews(&mut self, gone: Vec<Id>) {
        if gone.is_empty() {
            return;
        }
        self.fresh_previews.retain(|(id, _)| !gone.contains(id));
        for id in &gone {
            self.previews.remove(id);
        }
        if let Some(folder) = self.previews_folder.clone() {
            let _ = std::thread::Builder::new()
                .name("preview".into())
                .spawn(move || {
                    for id in gone {
                        let _ = store::delete_preview(&folder, id);
                    }
                });
        }
    }

    /// Previews turned off: none is shown or kept any more, the files go too.
    fn drop_all_previews(&mut self) {
        self.previews.clear();
        self.fresh_previews.clear();
        self.previews_reading = None;
        self.previews_read = false;
        if let Some(folder) = self.previews_folder.clone() {
            let _ = std::thread::Builder::new()
                .name("preview".into())
                .spawn(move || store::delete_previews(&folder));
        }
    }

    /// Opens `ssh.exe` in Windows Terminal.
    fn open_ssh_external(&mut self, host: Host) {
        let job = self.ssh_job(host);
        self.launcher.open_ssh(job);
    }

    /// `ssh` as the host's own user, else its profile's user. When `ssh` asks for the
    /// password, HostCon answers with the profile's (see `askpass`).
    fn ssh_job(&mut self, host: Host) -> SshJob {
        let mut profile = None;
        if let Some(name) = self.catalog.effective_credential(host.id) {
            profile = self
                .profiles
                .iter()
                .find(|p| p.name.to_lowercase() == name.to_lowercase())
                .cloned();
            if profile.is_none() {
                self.show_error(text::profile_not_here_ssh(name));
            }
        }
        let user = host
            .ssh
            .user
            .clone()
            .or_else(|| profile.as_ref().map(|p| p.user.clone()))
            .filter(|_| host.protocol == Protocol::Ssh);
        SshJob {
            host,
            user,
            password_profile: profile.map(|p| p.name),
        }
    }

    /// Opens the host in the VNC viewer set in the settings, or a known one installed.
    fn open_vnc(&mut self, host: Host) {
        let viewer = self.settings.vnc_viewer.clone();
        self.launcher.open_vnc(VncJob { host, viewer });
    }

    /// Opens the host's page in the default browser: web hosts never get a tab.
    fn open_web(&mut self, host: Host) {
        self.launcher.open_web(WebJob { host });
    }

    /// Hands the host to `mstsc` with the user and password of its profile, if it has one.
    fn open_rdp_external(&mut self, host: Host) {
        let login = self.rdp_login(&host);
        self.launcher.open_rdp(RdpJob { host, login });
    }

    /// User and password of the host's profile. Without them Desktop remoto asks for the
    /// credentials itself; a profile that cannot be read is reported.
    fn rdp_login(&mut self, host: &Host) -> Option<Login> {
        let name = self.catalog.effective_credential(host.id)?;
        let profile = self
            .profiles
            .iter()
            .find(|p| p.name.to_lowercase() == name.to_lowercase());
        if let Some(profile) = profile.filter(|_| !self.rdp_password) {
            return Some(Login {
                user: profile.user.clone(),
                password: String::new(),
            });
        }
        match profile.map(|p| (p, self.vault.password(&p.name))) {
            Some((profile, Ok(password))) => Some(Login {
                user: profile.user.clone(),
                password,
            }),
            Some((_, Err(error))) => {
                self.show_error(text::profiles_failed(&text::secrets_error(&error)));
                None
            }
            None => {
                self.show_error(text::profile_not_here(name));
                None
            }
        }
    }

    /// Picks up what the session threads had to say.
    fn collect_notices(&mut self) {
        for notice in self.launcher.notices() {
            match notice {
                Notice::Failed { host, error } => {
                    self.show_error(text::session_failed(&host, &error));
                }
                Notice::AlreadySaved { host } => {
                    self.show_error(text::credentials_already_saved(&host));
                }
                Notice::SavedByWindows {
                    host,
                    address,
                    entry,
                } => self.refreshes.push((host, address, entry)),
            }
        }
    }

    /// Opens the profile of a host whose credentials Windows saved, to bring it up to date:
    /// the new user is already there, the password must be typed again. Waits for any other
    /// dialog to close.
    fn offer_refresh(&mut self) {
        while self.dialog.is_none() && !self.refreshes.is_empty() {
            let (host, address, entry) = self.refreshes.remove(0);
            let Some(name) = self.find_host(host).map(|h| h.name.clone()) else {
                continue;
            };
            let Some(profile) = self.catalog.effective_credential(host).and_then(|wanted| {
                self.profiles
                    .iter()
                    .find(|p| p.name.to_lowercase() == wanted.to_lowercase())
            }) else {
                continue;
            };
            let saved = secrets::profile_user(&entry.user);
            self.dialog = Some(Dialog::Profile(ProfileForm {
                original: Some(profile.name.clone()),
                name: profile.name.clone(),
                user: if saved.is_empty() {
                    profile.user.clone()
                } else {
                    saved
                },
                password: String::new(),
                error: None,
                refresh: Some(ProfileRefresh {
                    host: name,
                    address,
                    entry,
                }),
            }));
        }
    }

    fn close_tab(&mut self, index: usize) {
        if index >= self.tabs.len() {
            return;
        }
        let mut tab = self.tabs.remove(index);
        // Closed while on screen: the desktop as the user last saw it.
        if tab.shown
            && self.settings.previews
            && self.catalog.host(tab.host).is_some()
            && let Some(picture) = tab.snapshot(Instant::now(), SNAPSHOT_AGAIN)
        {
            self.keep_preview(tab.host, picture);
        }
        drop(tab);
        self.active = match self.active {
            Some(active) if active == index => None,
            Some(active) if active > index => Some(active - 1),
            other => other,
        };
        self.forget_quick_hosts();
    }

    fn close_tabs_of_missing_hosts(&mut self) {
        for index in (0..self.tabs.len()).rev() {
            if self.find_host(self.tabs[index].host).is_none() {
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
                // Where the host pointed before: another machine makes its preview wrong.
                let before = form
                    .id
                    .and_then(|id| self.catalog.host(id))
                    .map(|h| (h.address.clone(), h.protocol));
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
                        let now = self
                            .catalog
                            .host(id)
                            .map(|h| (h.address.clone(), h.protocol));
                        if before.is_some() && before != now {
                            self.forget_previews(vec![id]);
                        }
                        self.persist();
                        // A new connection with no profile, not even from its folder: offer
                        // to save user and password for it right away. Not for a protocol
                        // that takes no profile (web, Telnet).
                        if form.id.is_none()
                            && form.protocol.uses_profile()
                            && self.catalog.effective_credential(id).is_none()
                        {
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
                        .set_folder_credential(id, Some(form.credential.clone()))?;
                    self.catalog.set_folder_icon(id, form.icon, form.icon_color)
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
                    self.forget_previews(vec![id]);
                    self.persist();
                }
            }
            Dialog::DeleteFolder(id) => {
                let before: Vec<Id> = self.catalog.hosts().iter().map(|h| h.id).collect();
                if self.catalog.remove_folder(id).is_ok() {
                    let gone = before
                        .into_iter()
                        .filter(|id| self.catalog.host(*id).is_none())
                        .collect();
                    self.forget_previews(gone);
                    if let Filter::Folder(shown) = self.filter
                        && self.catalog.folder(shown).is_none()
                    {
                        self.filter = Filter::All;
                    }
                    // A start folder that is gone goes back to «Tutte», so that a folder
                    // made later with the same id does not take its place by chance.
                    if let StartView::Folder(start) = self.settings.start_view
                        && self.catalog.folder(start).is_none()
                    {
                        let mut settings = self.settings.clone();
                        settings.start_view = StartView::All;
                        if let Err(why) = self.take_settings(settings) {
                            self.show_error(text::settings_save_failed(&why));
                        }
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
                // Keeping the old password would keep the credentials that no longer work.
                if form.refresh.is_some() && form.password.is_empty() {
                    form.error = Some(text::PROFILE_REFRESH_PASSWORD.to_owned());
                    self.dialog = Some(Dialog::Profile(form));
                    return;
                }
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
                        match form.refresh {
                            // The profile has the credentials now: Windows' copy would only
                            // get old the next time they change.
                            Some(refresh) => {
                                match self
                                    .vault
                                    .forget_rdp_entry(&refresh.address, &refresh.entry)
                                {
                                    Ok(()) => self.show_info(text::profile_refreshed(
                                        &profile.name,
                                        &refresh.host,
                                    )),
                                    Err(error) => self.show_error(text::secrets_error(&error)),
                                }
                            }
                            None => self.dialog = Some(Dialog::Profiles),
                        }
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
                    Err(error) => self.show_error(text::secrets_error(&error)),
                }
                self.refresh_profiles();
                self.dialog = Some(Dialog::Profiles);
            }
            Dialog::Import(plan) => self.confirm_import(plan),
            Dialog::Export(form) => self.start_export(form),
            Dialog::Unlock(form) => self.start_unlock(form),
            Dialog::Restore(backup) => self.confirm_restore(backup),
            Dialog::Settings(mut form) => {
                let mut settings = self.settings.clone();
                settings.reachability = form.reachability;
                settings.theme = form.theme;
                settings.accent = form.accent;
                settings.previews = form.previews;
                settings.vnc_viewer =
                    Some(form.vnc_viewer.trim().to_owned()).filter(|v| !v.is_empty());
                settings.start_view = form.start_view;
                if let Err(why) = self.take_settings(settings) {
                    form.error = Some(text::settings_save_failed(&why));
                    self.dialog = Some(Dialog::Settings(form));
                }
            }
        }
    }

    /// Saves `settings` and makes them the ones in use; on failure the old ones stay.
    fn take_settings(&mut self, settings: Settings) -> Result<(), String> {
        if let Some(path) = &self.settings_path {
            store::save_settings(path, &settings).map_err(|e| e.to_string())?;
        }
        if !settings.reachability {
            self.reachability.stop();
        }
        if self.settings.previews && !settings.previews {
            self.drop_all_previews();
        }
        self.settings = settings;
        Ok(())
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

    /// Whether an import or an export is picking, reading or writing its file.
    pub fn importing(&self) -> bool {
        self.import.is_some()
    }

    /// Picks the files with `pick` and reads them, on a thread of their own: the dialog and
    /// the disk never hold up the interface. The plan comes back in `collect_import`.
    fn start_import(&mut self, pick: impl FnOnce() -> Vec<PathBuf> + Send + 'static) {
        self.start_work("import", move || read_picked(&pick()));
    }

    /// Runs `work` on a thread of its own; what it brings back is taken in `collect_import`.
    /// One at a time: a second one while the first runs is ignored.
    fn start_work(&mut self, name: &str, work: impl FnOnce() -> Option<Work> + Send + 'static) {
        if self.import.is_some() {
            return;
        }
        let (sender, receiver) = channel();
        let repaint = self.repaint.clone();
        let started = std::thread::Builder::new()
            .name(name.into())
            .spawn(move || {
                // The interface may have gone away meanwhile: nothing to tell then.
                let _ = sender.send(work());
                if let Some(repaint) = repaint {
                    repaint.request_repaint();
                }
            });
        match started {
            Ok(_) => self.import = Some(receiver),
            Err(error) => self.show_error(text::import_failed(&ImportError::Thread(error))),
        }
    }

    /// Runs a step of the update on a thread of its own: the network never holds up the
    /// interface. Its news comes back in `collect_update`.
    fn start_update(
        &mut self,
        state: UpdateState,
        job: impl FnOnce() -> UpdateNews + Send + 'static,
    ) {
        if self.update_job.is_some() {
            return;
        }
        let (sender, receiver) = channel();
        let repaint = self.repaint.clone();
        let started = std::thread::Builder::new()
            .name("update".into())
            .spawn(move || {
                // The interface may have gone away meanwhile: nothing to tell then.
                let _ = sender.send(job());
                if let Some(repaint) = repaint {
                    repaint.request_repaint();
                }
            });
        match started {
            Ok(_) => {
                self.update = state;
                self.update_job = Some(receiver);
            }
            Err(error) => self.show_error(text::update_failed(&UpdateError::Thread(error))),
        }
    }

    fn collect_update(&mut self) {
        let Some(receiver) = &self.update_job else {
            return;
        };
        let news = match receiver.try_recv() {
            Ok(news) => news,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                UpdateNews::Checked(Err(UpdateError::Download("stopped".into())))
            }
        };
        self.update_job = None;
        self.finish_update(news);
    }

    /// What the check found, or the install started: then HostCon closes, for the installer
    /// to replace it.
    pub fn finish_update(&mut self, news: UpdateNews) {
        match news {
            UpdateNews::Checked(Ok(Check::UpToDate)) => self.update = UpdateState::UpToDate,
            UpdateNews::Checked(Ok(Check::Available(release))) => {
                self.update = UpdateState::Available(release);
            }
            UpdateNews::Installing(Ok(())) => self.quitting = true,
            UpdateNews::Checked(Err(error)) | UpdateNews::Installing(Err(error)) => {
                // After a failed download the version is still there, to try again.
                self.update = match std::mem::replace(&mut self.update, UpdateState::Idle) {
                    UpdateState::Downloading(release) => UpdateState::Available(release),
                    _ => UpdateState::Idle,
                };
                self.show_error(text::update_failed(&error));
            }
        }
    }

    /// What the thread brought back: a plan or an export to confirm, a password to ask, or
    /// the outcome of an export.
    fn collect_import(&mut self) {
        let Some(receiver) = &self.import else {
            return;
        };
        let read = match receiver.try_recv() {
            Ok(read) => read,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => None,
        };
        self.import = None;
        match read {
            Some(Work::Plan(Ok(plan))) => self.dialog = Some(Dialog::Import(plan)),
            Some(Work::Plan(Err(error))) => self.show_error(text::import_failed(&error)),
            Some(Work::Locked { file, bytes }) => {
                self.dialog = Some(Dialog::Unlock(UnlockForm {
                    file,
                    bytes,
                    password: String::new(),
                    error: None,
                }));
            }
            Some(Work::Opened {
                result: Ok(backup), ..
            }) => {
                self.dialog = Some(Dialog::Restore(backup));
            }
            Some(Work::Opened {
                mut form,
                result: Err(error),
            }) => {
                form.password.clear();
                form.error = Some(text::unlock_error(&error));
                self.dialog = Some(Dialog::Unlock(form));
            }
            Some(Work::Exported(Ok((path, hosts, profiles)))) => {
                self.show_info(text::export_done(&path, hosts, profiles));
            }
            Some(Work::Exported(Err(why))) => self.show_error(text::export_failed(&why)),
            None => {}
        }
    }

    /// Checks the choice and the password, reads the profiles from the credential store, then
    /// asks where to write and encrypts on a thread of its own (the key derivation is slow on
    /// purpose).
    fn start_export(&mut self, mut form: ExportForm) {
        if form.selection.is_empty() {
            form.error = Some(text::EXPORT_NOTHING.to_owned());
            self.dialog = Some(Dialog::Export(form));
            return;
        }
        if let Err(problem) = export::check_password(&form.password, &form.again) {
            form.error = Some(text::export_password_problem(problem));
            self.dialog = Some(Dialog::Export(form));
            return;
        }
        let backup = match export::collect(
            &self.catalog,
            &self.settings,
            self.vault.as_ref(),
            &form.selection,
        ) {
            Ok(backup) => backup,
            Err(error) => {
                form.error = Some(text::secrets_error(&error));
                self.dialog = Some(Dialog::Export(form));
                return;
            }
        };
        let owner = self.parent;
        let password = std::mem::take(&mut form.password);
        self.start_work("export", move || {
            let name = format!("{}.{}", text::EXPORT_FILE_NAME, export::EXTENSION);
            let path = crate::file_dialog::save_file(
                owner,
                text::EXPORT_PICK_TITLE,
                text::EXPORT_FILTER,
                export::EXTENSION,
                &name,
            )?;
            let written = export::seal(&backup, &password, export::ITERATIONS)
                .map_err(|e| text::export_error(&e))
                .and_then(|bytes| {
                    std::fs::write(&path, bytes)
                        .map_err(|e| format!("impossibile scrivere {} ({e}).", path.display()))
                });
            Some(Work::Exported(written.map(|()| {
                (path, backup.catalog.hosts().len(), backup.profiles.len())
            })))
        });
    }

    /// Decrypts the export picked with the password typed, on a thread of its own.
    fn start_unlock(&mut self, form: UnlockForm) {
        self.start_work("unlock", move || {
            let result = export::open(&form.bytes, &form.password);
            Some(Work::Opened { form, result })
        });
    }

    /// Adds the export to a copy of the catalog, kept only if all of it went in; on a new
    /// computer (no connections yet) its settings are taken too.
    fn confirm_restore(&mut self, backup: Backup) {
        let mut catalog = self.catalog.clone();
        let result = export::restore(backup, &mut catalog, self.vault.as_mut());
        self.refresh_profiles();
        match result {
            Ok(restored) => {
                self.catalog = catalog;
                self.message = None;
                self.persist();
                if let Some(settings) = restored.settings.clone()
                    && let Err(why) = self.take_settings(settings)
                {
                    self.show_error(text::settings_save_failed(&why));
                }
                if self.message.is_none() {
                    self.show_info(text::restore_done(&restored));
                }
            }
            Err(error) => self.show_error(text::import_apply_failed(&error)),
        }
    }

    /// Adds the plan to a copy of the catalog, kept only if all of it went in.
    fn confirm_import(&mut self, plan: Plan) {
        let mut catalog = self.catalog.clone();
        let result = import::apply(plan, &mut catalog, self.vault.as_mut());
        // Profiles already made stay, even when a later step failed: they are listed anyway.
        self.refresh_profiles();
        match result {
            Ok(summary) => {
                self.catalog = catalog;
                self.message = None;
                self.persist();
                if self.message.is_none() {
                    self.show_info(text::import_done(&summary));
                }
            }
            Err(error) => self.show_error(text::import_apply_failed(&error)),
        }
    }

    /// Writes the catalog to disk, if there is a place to write it.
    fn persist(&mut self) {
        if let Some(path) = &self.path {
            match store::save(path, &self.catalog) {
                Ok(()) => self.message = None,
                Err(error) => self.show_error(text::save_failed(&error.to_string())),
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
    /// One frame: news from the sessions, then drawing, then the user's actions, then the
    /// session windows put where the drawing left room for them.
    pub fn frame(&mut self, root: &mut egui::Ui) {
        let ctx = root.ctx().clone();
        if !self.fonts_set {
            crate::emoji::install(&ctx);
            self.fonts_set = true;
        }
        if !self.waker_set {
            let waker = ctx.clone();
            self.launcher
                .set_waker(Box::new(move || waker.request_repaint()));
            self.waker_set = true;
        }
        if self.repaint.is_none() {
            self.repaint = Some(ctx.clone());
        }
        self.pixels_per_point = ctx.pixels_per_point();
        self.collect_import();
        self.collect_update();
        self.collect_notices();
        self.collect_session_events();
        self.offer_refresh();
        for action in ui::draw(self, root) {
            self.apply(action);
        }
        self.place_sessions(&ctx);
        self.collect_previews(&ctx);
        self.terminal_shortcuts(&ctx);
        self.apply_theme(&ctx);
        self.check_reachability(&ctx);
        if self.quitting {
            // Like the window's X: every session closes with HostCon.
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
    }

    fn apply_theme(&mut self, ctx: &egui::Context) {
        let wanted = (self.settings.theme, self.settings.accent);
        if self.theme_applied == Some(wanted) {
            return;
        }
        self.theme_applied = Some(wanted);
        ctx.set_theme(match self.settings.theme {
            Theme::System => egui::ThemePreference::System,
            Theme::Dark => egui::ThemePreference::Dark,
            Theme::Light => egui::ThemePreference::Light,
        });
        // Both themes get the accent, so that it holds when Windows switches light and dark.
        for theme in [egui::Theme::Dark, egui::Theme::Light] {
            ctx.style_mut_of(theme, |style| {
                ui::paint_accent(&mut style.visuals, self.settings.accent);
            });
        }
    }

    /// While the Dashboard is in front and the setting is on, checks the hosts now and then;
    /// otherwise nothing runs and nothing is sent.
    fn check_reachability(&mut self, ctx: &egui::Context) {
        if !self.settings.reachability || self.active.is_some() {
            return;
        }
        let catalog = &self.catalog;
        let waker = ctx.clone();
        let wait = self.reachability.tick(
            Instant::now(),
            || reach_targets(catalog),
            std::sync::Arc::new(move || waker.request_repaint()),
        );
        ctx.request_repaint_after(wait);
    }

    /// Whether the keyboard goes to a terminal: its tab is in front and no dialog is open.
    pub fn terminal_has_keyboard(&self) -> bool {
        self.dialog.is_none()
            && self
                .active
                .and_then(|index| self.tabs.get(index))
                .is_some_and(SessionTab::is_terminal)
    }

    /// Ctrl+Q never quits (egui would close HostCon and every session at once); Ctrl +/−
    /// zoom the interface, except with a terminal in front, where they go to the program.
    fn terminal_shortcuts(&mut self, ctx: &egui::Context) {
        let off = self.terminal_has_keyboard();
        if self.shortcuts_off == Some(off) {
            return;
        }
        self.shortcuts_off = Some(off);
        let normal = egui::Options::default();
        ctx.options_mut(|o| {
            o.quit_shortcuts.clear();
            o.zoom_with_keyboard = !off && normal.zoom_with_keyboard;
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::Job;
    use crate::view;
    use std::sync::{Arc, Mutex};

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

    /// Makes the host an RDP one and opens it: it gets a tab.
    fn open_in_tab(app: &mut HostConApp, id: Id) {
        let mut host = app.catalog.host(id).unwrap().clone();
        host.protocol = Protocol::Rdp;
        app.catalog.update_host(host).unwrap();
        app.apply(Action::OpenHost(id));
    }

    /// A session driven by the test: it reports the events pushed into `events` and
    /// remembers where it was placed and which sizes it was asked for.
    #[derive(Clone, Default)]
    struct Scripted {
        events: Arc<Mutex<Vec<RdpEvent>>>,
        placed: Arc<Mutex<Vec<Option<PixelRect>>>>,
        resized: Arc<Mutex<Vec<DesktopSize>>>,
        opened: Arc<Mutex<usize>>,
        /// What `snapshot` gives, and how many times it was asked.
        picture: Arc<Mutex<Option<Thumbnail>>>,
        snapshots: Arc<Mutex<usize>>,
    }

    impl EmbeddedSession for Scripted {
        fn take_events(&mut self) -> Vec<RdpEvent> {
            std::mem::take(&mut *self.events.lock().unwrap())
        }
        fn place(&mut self, bounds: Option<PixelRect>) {
            self.placed.lock().unwrap().push(bounds);
        }
        fn resize_desktop(&mut self, size: DesktopSize) -> bool {
            self.resized.lock().unwrap().push(size);
            true
        }
        fn full_screen(&mut self) {}
        fn screen(&self) -> Option<PixelRect> {
            Some(PixelRect {
                x: 0,
                y: 0,
                width: 1920,
                height: 1080,
            })
        }
        fn disconnect_text(&self, reason: i32) -> String {
            format!("motivo {reason}")
        }
        fn snapshot(&self) -> Option<Thumbnail> {
            *self.snapshots.lock().unwrap() += 1;
            self.picture.lock().unwrap().clone()
        }
    }

    impl Launcher for Scripted {
        fn open_rdp(&mut self, _job: RdpJob) {}
        fn open_ssh(&mut self, _job: SshJob) {}
        fn open_web(&mut self, _job: WebJob) {}
        fn open_page(&mut self, _job: PageJob) {}
        fn open_vnc(&mut self, _job: VncJob) {}
        fn embed_rdp(
            &mut self,
            _job: RdpJob,
            _placement: Placement,
        ) -> Result<Box<dyn EmbeddedSession>, SessionError> {
            *self.opened.lock().unwrap() += 1;
            Ok(Box::new(self.clone()))
        }
        fn open_terminal(
            &mut self,
            _job: SshJob,
            size: GridSize,
        ) -> Result<Terminal, SessionError> {
            *self.opened.lock().unwrap() += 1;
            Ok(Terminal::detached(size))
        }
        fn notices(&mut self) -> Vec<Notice> {
            Vec::new()
        }
    }

    impl Scripted {
        fn send(&self, event: RdpEvent) {
            self.events.lock().unwrap().push(event);
        }
        fn last_place(&self) -> Option<PixelRect> {
            *self.placed.lock().unwrap().last().unwrap()
        }
    }

    /// An app whose sessions are `Scripted`, with one RDP host open in a tab.
    fn app_with_session() -> (HostConApp, Scripted, Id) {
        let scripted = Scripted::default();
        let mut app = app().with_launcher(Box::new(scripted.clone()));
        let id = app
            .catalog
            .add_host(Host::new("srv", "srv.lab.test", Protocol::Rdp))
            .unwrap();
        app.session_area =
            egui::Rect::from_min_max(egui::pos2(0.0, 30.0), egui::pos2(800.0, 630.0));
        app.apply(Action::OpenHost(id));
        (app, scripted, id)
    }

    /// What `frame` does around the drawing.
    fn tick(app: &mut HostConApp) {
        app.collect_session_events();
        app.place_sessions(&egui::Context::default());
    }

    /// A `MemoryVault` the test can still reach once the app has it.
    #[derive(Clone, Default)]
    struct SharedVault(Arc<Mutex<MemoryVault>>);

    impl Vault for SharedVault {
        fn list(&self) -> Result<Vec<Profile>, secrets::SecretsError> {
            self.0.lock().unwrap().list()
        }
        fn password(&self, name: &str) -> Result<String, secrets::SecretsError> {
            self.0.lock().unwrap().password(name)
        }
        fn write(
            &mut self,
            profile: &Profile,
            password: &str,
        ) -> Result<(), secrets::SecretsError> {
            self.0.lock().unwrap().write(profile, password)
        }
        fn delete(&mut self, name: &str) -> Result<(), secrets::SecretsError> {
            self.0.lock().unwrap().delete(name)
        }
        fn rdp_entry(&self, address: &str) -> Result<Option<RdpEntry>, secrets::SecretsError> {
            self.0.lock().unwrap().rdp_entry(address)
        }
        fn forget_rdp_entry(
            &mut self,
            address: &str,
            seen: &RdpEntry,
        ) -> Result<(), secrets::SecretsError> {
            self.0.lock().unwrap().forget_rdp_entry(address, seen)
        }
    }

    #[test]
    fn credentials_saved_by_windows_update_the_profile_once_the_password_is_typed() {
        let vault = SharedVault::default();
        let admin = Profile {
            name: "Admin".into(),
            user: "vecchio".into(),
        };
        secrets::create(&mut vault.clone(), &admin, "scaduta").unwrap();
        let scripted = Scripted::default();
        let mut app = app()
            .with_vault(Box::new(vault.clone()))
            .with_launcher(Box::new(scripted.clone()));
        let mut host = Host::new("srv", "srv.lab.test", Protocol::Rdp);
        host.credential = Some("Admin".into());
        let id = app.catalog.add_host(host).unwrap();
        app.apply(Action::OpenHost(id));

        // The old password fails; the user types new credentials in the Windows dialog and
        // chooses «Memorizza credenziali».
        let saved = RdpEntry {
            user: r"MicrosoftAccount\nuovo@lab.test".into(),
            written: 7,
            hostcon: false,
        };
        let rdp = |vault: &SharedVault| vault.0.lock().unwrap().rdp.clone();
        vault
            .0
            .lock()
            .unwrap()
            .rdp
            .insert("srv.lab.test".into(), saved.clone());
        scripted.send(RdpEvent::LoginComplete);
        tick(&mut app);
        app.offer_refresh();

        let Some(Dialog::Profile(form)) = &app.dialog else {
            panic!("no profile dialog");
        };
        assert_eq!(form.original.as_deref(), Some("Admin"));
        assert_eq!(form.user, "nuovo@lab.test");
        assert_eq!(form.refresh.as_ref().unwrap().host, "srv");

        // The old password cannot stay.
        app.apply(Action::ConfirmDialog);
        let Some(Dialog::Profile(form)) = &mut app.dialog else {
            panic!("the dialog closed without a password");
        };
        assert!(form.error.is_some());
        form.password = "nuova".into();
        app.apply(Action::ConfirmDialog);

        assert!(app.dialog.is_none());
        assert_eq!(vault.password("Admin").unwrap(), "nuova");
        assert_eq!(app.profiles[0].user, "nuovo@lab.test");
        // The profile has them now: Windows' copy is gone.
        assert!(rdp(&vault).is_empty());

        // Signing in again with nothing new saved asks nothing.
        scripted.send(RdpEvent::Disconnected {
            reason: 264,
            extended: 0,
        });
        tick(&mut app);
        app.apply(Action::Reconnect(0));
        scripted.send(RdpEvent::LoginComplete);
        tick(&mut app);
        app.offer_refresh();
        assert!(app.dialog.is_none());
    }

    #[test]
    fn credentials_saved_by_windows_wait_for_an_open_dialog_and_a_cancel_keeps_them() {
        let vault = SharedVault::default();
        let admin = Profile {
            name: "Admin".into(),
            user: "vecchio".into(),
        };
        secrets::create(&mut vault.clone(), &admin, "scaduta").unwrap();
        let mut app = app().with_vault(Box::new(vault.clone()));
        let mut host = Host::new("srv", "srv.lab.test", Protocol::Rdp);
        host.credential = Some("Admin".into());
        let id = app.catalog.add_host(host).unwrap();
        let saved = RdpEntry {
            user: "nuovo".into(),
            written: 7,
            hostcon: false,
        };
        vault
            .0
            .lock()
            .unwrap()
            .rdp
            .insert("srv.lab.test".into(), saved.clone());

        app.apply(Action::ShowProfiles);
        app.refreshes
            .push((id, "srv.lab.test".into(), saved.clone()));
        app.offer_refresh();
        assert!(matches!(app.dialog, Some(Dialog::Profiles)));
        app.apply(Action::CancelDialog);
        app.offer_refresh();
        assert!(matches!(&app.dialog, Some(Dialog::Profile(f)) if f.refresh.is_some()));

        app.apply(Action::CancelDialog);
        assert_eq!(vault.password("Admin").unwrap(), "scaduta");
        assert_eq!(
            vault.0.lock().unwrap().rdp.get("srv.lab.test"),
            Some(&saved)
        );
    }

    #[test]
    fn the_session_covers_the_tab_and_hides_for_the_dashboard_and_dialogs() {
        let (mut app, scripted, _) = app_with_session();
        tick(&mut app);
        let area = PixelRect {
            x: 0,
            y: 30,
            width: 800,
            height: 600,
        };
        assert_eq!(scripted.last_place(), Some(area));

        app.apply(Action::NewFolder(None));
        tick(&mut app);
        assert_eq!(scripted.last_place(), None);
        app.apply(Action::CancelDialog);
        app.apply(Action::ShowDashboard);
        tick(&mut app);
        assert_eq!(scripted.last_place(), None);
        app.apply(Action::SelectTab(0));
        tick(&mut app);
        assert_eq!(scripted.last_place(), Some(area));
    }

    fn picture() -> Thumbnail {
        Thumbnail::from_bgra(2, 1, &[1, 2, 3, 0, 4, 5, 6, 0]).unwrap()
    }

    /// `tick`, then the previews turned into textures, as `frame` does.
    fn tick_previews(app: &mut HostConApp) {
        let ctx = egui::Context::default();
        app.collect_session_events();
        app.place_sessions(&ctx);
        app.collect_previews(&ctx);
    }

    /// Signed in, on screen, with the moment of the preview already come.
    fn signed_in_and_due(app: &mut HostConApp, scripted: &Scripted) {
        *scripted.picture.lock().unwrap() = Some(picture());
        scripted.send(RdpEvent::LoginComplete);
        tick_previews(app);
        assert!(app.previews.is_empty(), "taken before the desktop is drawn");
        app.tabs[0].snap_at = Some(Instant::now() - Duration::from_millis(1));
    }

    #[test]
    fn a_moment_after_sign_in_the_desktop_goes_on_the_card() {
        let (mut app, scripted, id) = app_with_session();
        signed_in_and_due(&mut app, &scripted);
        tick_previews(&mut app);
        assert!(app.previews.contains_key(&id));
        // Once only, until the tab is left.
        tick_previews(&mut app);
        assert_eq!(*scripted.snapshots.lock().unwrap(), 1);
        assert!(app.tabs[0].snap_at.is_none());
    }

    #[test]
    fn a_blank_desktop_is_tried_again_a_few_times_then_left() {
        let (mut app, scripted, id) = app_with_session();
        signed_in_and_due(&mut app, &scripted);
        *scripted.picture.lock().unwrap() = None;
        for _ in 0..=SNAPSHOT_TRIES {
            app.tabs[0].snap_at = Some(Instant::now() - Duration::from_millis(1));
            tick_previews(&mut app);
        }
        assert!(app.tabs[0].snap_at.is_none());
        assert!(!app.previews.contains_key(&id));
        tick_previews(&mut app);
        assert_eq!(
            *scripted.snapshots.lock().unwrap(),
            1 + SNAPSHOT_TRIES as usize
        );
    }

    #[test]
    fn leaving_or_closing_the_tab_takes_the_desktop_as_last_seen() {
        let (mut app, scripted, id) = app_with_session();
        *scripted.picture.lock().unwrap() = Some(picture());
        scripted.send(RdpEvent::LoginComplete);
        tick_previews(&mut app);
        app.apply(Action::ShowDashboard);
        tick_previews(&mut app);
        assert!(app.previews.contains_key(&id));

        // Back and away again at once: the picture just taken is enough.
        app.apply(Action::SelectTab(0));
        tick_previews(&mut app);
        app.apply(Action::ShowDashboard);
        tick_previews(&mut app);
        assert_eq!(*scripted.snapshots.lock().unwrap(), 1);

        app.apply(Action::SelectTab(0));
        tick_previews(&mut app);
        app.tabs[0].snapped = Some(Instant::now() - SNAPSHOT_AGAIN);
        app.previews.clear();
        app.apply(Action::CloseTab(0));
        tick_previews(&mut app);
        assert!(app.previews.contains_key(&id));
    }

    #[test]
    fn no_preview_when_turned_off_and_turning_off_forgets_them() {
        let (mut app, scripted, id) = app_with_session();
        signed_in_and_due(&mut app, &scripted);
        tick_previews(&mut app);
        assert!(app.previews.contains_key(&id));

        app.apply(Action::ShowSettings);
        let Some(Dialog::Settings(form)) = &mut app.dialog else {
            panic!("no settings");
        };
        form.previews = false;
        app.apply(Action::ConfirmDialog);
        assert!(app.previews.is_empty());

        app.apply(Action::CloseTab(0));
        app.apply(Action::OpenHost(id));
        signed_in_and_due(&mut app, &scripted);
        tick_previews(&mut app);
        assert!(app.previews.is_empty());
    }

    #[test]
    fn a_host_from_the_search_box_gets_no_preview() {
        let scripted = Scripted::default();
        let mut app = app().with_launcher(Box::new(scripted.clone()));
        app.session_area =
            egui::Rect::from_min_max(egui::pos2(0.0, 30.0), egui::pos2(800.0, 630.0));
        app.apply(Action::QuickConnect(Box::new(Host::new(
            "x",
            "x.lab.test",
            Protocol::Rdp,
        ))));
        signed_in_and_due(&mut app, &scripted);
        tick_previews(&mut app);
        assert!(app.previews.is_empty());
        assert_eq!(*scripted.snapshots.lock().unwrap(), 0);
    }

    #[test]
    fn deleting_or_moving_the_host_elsewhere_forgets_its_preview() {
        let (mut app, scripted, id) = app_with_session();
        signed_in_and_due(&mut app, &scripted);
        tick_previews(&mut app);
        app.apply(Action::CloseTab(0));

        // Renamed only: the same machine, the same picture.
        app.apply(Action::EditHost(id));
        let Some(Dialog::Host(form)) = &mut app.dialog else {
            panic!("no host dialog");
        };
        form.name = "srv nuovo".into();
        app.apply(Action::ConfirmDialog);
        assert!(app.previews.contains_key(&id));

        app.apply(Action::EditHost(id));
        let Some(Dialog::Host(form)) = &mut app.dialog else {
            panic!("no host dialog");
        };
        form.address = "altro.lab.test".into();
        app.apply(Action::ConfirmDialog);
        assert!(!app.previews.contains_key(&id));

        let other = app
            .catalog
            .add_host(Host::new("b", "b.lab.test", Protocol::Rdp))
            .unwrap();
        app.keep_preview(other, picture());
        tick_previews(&mut app);
        app.apply(Action::AskDeleteHost(other));
        app.apply(Action::ConfirmDialog);
        assert!(app.previews.is_empty());
    }

    #[test]
    fn after_sign_in_the_remote_desktop_follows_the_tab_once_it_settles() {
        let (mut app, scripted, _) = app_with_session();
        tick(&mut app);
        // Not signed in yet: nothing to resize.
        assert!(app.tabs[0].pending.is_none());

        scripted.send(RdpEvent::LoginComplete);
        tick(&mut app);
        tick(&mut app);
        assert!(scripted.resized.lock().unwrap().is_empty());

        // The size has been the same for long enough.
        let (size, _) = app.tabs[0].pending.unwrap();
        app.tabs[0].pending = Some((size, Instant::now() - RESIZE_DELAY));
        tick(&mut app);
        assert_eq!(
            *scripted.resized.lock().unwrap(),
            [DesktopSize {
                width: 800,
                height: 600,
                scale: 100
            }]
        );
        tick(&mut app);
        assert_eq!(scripted.resized.lock().unwrap().len(), 1);

        // On the whole screen the desktop takes the monitor's size, and back in the tab its own.
        let settle = |app: &mut HostConApp| {
            tick(app);
            let (size, _) = app.tabs[0].pending.unwrap();
            app.tabs[0].pending = Some((size, Instant::now() - RESIZE_DELAY));
            tick(app);
        };
        scripted.send(RdpEvent::FullScreen(true));
        settle(&mut app);
        scripted.send(RdpEvent::FullScreen(false));
        settle(&mut app);
        let sizes: Vec<_> = scripted
            .resized
            .lock()
            .unwrap()
            .iter()
            .map(|s| (s.width, s.height))
            .collect();
        assert_eq!(sizes, [(800, 600), (1920, 1080), (800, 600)]);
    }

    #[test]
    fn a_session_ended_by_a_problem_keeps_its_tab_and_reconnects() {
        let (mut app, scripted, _) = app_with_session();
        scripted.send(RdpEvent::Disconnected {
            reason: 264,
            extended: 0,
        });
        tick(&mut app);
        assert_eq!(app.tabs.len(), 1);
        assert!(app.tabs[0].ended.as_deref().unwrap().contains("motivo 264"));
        assert!(app.tabs[0].session.is_none());

        app.apply(Action::Reconnect(0));
        assert!(app.tabs[0].ended.is_none() && app.tabs[0].session.is_some());
        assert_eq!(*scripted.opened.lock().unwrap(), 2);
    }

    #[test]
    fn a_session_the_user_ends_closes_its_tab() {
        let (mut app, scripted, id) = app_with_session();
        scripted.send(RdpEvent::Disconnected {
            reason: 3,
            extended: 12,
        });
        tick(&mut app);
        assert!(app.tabs.is_empty() && app.active.is_none());

        // Opening it again makes a new tab with a new session.
        app.apply(Action::OpenHost(id));
        assert_eq!((app.tabs.len(), *scripted.opened.lock().unwrap()), (1, 2));
    }

    #[test]
    fn an_rdp_host_opens_in_a_tab_with_its_profile_and_moves_outside_on_request() {
        let recorder = Recorder::default();
        let mut app = app().with_launcher(Box::new(recorder.clone()));
        app.apply(Action::NewProfile);
        save_profile(&mut app, "Admin", r"LAB\admin", "pw-1");
        app.apply(Action::CancelDialog);
        let mut host = Host::new("srv", "srv.lab.test", Protocol::Rdp);
        host.credential = Some("Admin".into());
        let id = app.catalog.add_host(host).unwrap();

        app.apply(Action::OpenHost(id));
        assert_eq!((app.tabs.len(), app.active), (1, Some(0)));
        let job = match recorder.jobs.lock().unwrap().remove(0) {
            Job::EmbeddedRdp(job) => job,
            other => panic!("not in a tab: {other:?}"),
        };
        assert_eq!(job.login.unwrap().password, "pw-1");

        app.apply(Action::MoveOutside(0));
        assert!(app.tabs.is_empty());
        assert_eq!(recorded_rdp(&recorder).host.name, "srv");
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
        open_in_tab(&mut app, id);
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
        open_in_tab(&mut app, a);
        open_in_tab(&mut app, b);
        open_in_tab(&mut app, a);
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

        open_in_tab(&mut app, id);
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
            Job::Ssh(job) | Job::EmbeddedSsh(job) => job,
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

        app.apply(Action::OpenExternal(id));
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

        app.apply(Action::OpenExternal(id));
        assert!(recorded_rdp(&recorder).login.is_none());
        assert!(app.message_text().unwrap().contains("Altro PC"));
        app.apply(Action::DismissNotice);
        assert!(app.message.is_none());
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
        assert!(app.tabs[0].is_terminal());
        // Opening it again shows the same tab.
        app.apply(Action::ShowDashboard);
        app.apply(Action::OpenHost(id));
        assert_eq!((app.tabs.len(), app.active), (1, Some(0)));
        assert!(recorder.jobs.lock().unwrap().is_empty());
        app.apply(Action::CloseTab(0));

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
        // Chosen as the start view: a new start opens on it.
        let mut settings = Settings::default();
        settings.start_view = StartView::Folder(folder);
        let mut app = app.with_settings(settings, None);
        assert_eq!(app.filter, Filter::Folder(folder));

        app.apply(Action::SelectFilter(Filter::Folder(folder)));
        let host = add_host(&mut app, "srv", "h");
        open_in_tab(&mut app, host);
        app.apply(Action::AskDeleteFolder(folder));
        app.apply(Action::CancelDialog);
        assert_eq!(app.catalog.folders().len(), 1);

        app.apply(Action::AskDeleteFolder(folder));
        app.apply(Action::ConfirmDialog);
        assert!(app.catalog.folders().is_empty() && app.catalog.hosts().is_empty());
        assert_eq!(app.filter, Filter::All);
        assert_eq!(app.settings.start_view, StartView::All);
        assert!(app.tabs.is_empty());
    }

    /// Waits for the import thread, as the next frames would.
    fn wait_import(app: &mut HostConApp) {
        let start = Instant::now();
        while app.importing() && start.elapsed() < Duration::from_secs(10) {
            app.collect_import();
            std::thread::sleep(Duration::from_millis(5));
        }
        assert!(!app.importing(), "import still running");
    }

    /// A folder with a made-up mRemoteNG file and a `.rdp` file (no real hosts or accounts).
    fn sample_files(test: &str) -> (PathBuf, Vec<PathBuf>) {
        // Encrypted by mRemoteNG with its default password (public sample).
        const PASSWORD: &str = "aEWNFV5uGcjUHF0uS17QTdT9kVqtKCPeoC0Nw5dmaPFjNQ2kt/zO5xDqE4HdVmHAowVRdC7emf7lWWA10dQKiw==";
        let dir = std::env::temp_dir().join(format!("hostcon-app-{test}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let xml = dir.join("confCons.xml");
        std::fs::write(
            &xml,
            format!(
                r#"<?xml version="1.0" encoding="utf-8"?>
<mrng:Connections xmlns:mrng="http://mremoteng.org" Name="Connections" EncryptionEngine="AES"
    BlockCipherMode="GCM" KdfIterations="1000" FullFileEncryption="false" ConfVersion="2.6">
  <Node Name="Clienti" Type="Container" Username="admin" Password="{PASSWORD}">
    <Node Name="dc01" Type="Connection" Hostname="dc01.lab.test" Protocol="RDP"
        InheritUsername="true" InheritPassword="true" />
    <Node Name="web" Type="Connection" Hostname="web.lab.test" Protocol="SSH2" Username="root" />
  </Node>
  <Node Name="raw" Type="Connection" Hostname="raw.lab.test" Protocol="RAW" />
</mrng:Connections>"#
            ),
        )
        .unwrap();
        let rdp = dir.join("Ufficio.rdp");
        std::fs::write(&rdp, "full address:s:pc.lab.test\r\n").unwrap();
        (dir, vec![xml, rdp])
    }

    #[test]
    fn the_export_password_must_be_long_and_typed_twice() {
        let mut app = app();
        app.apply(Action::Export);
        let Some(Dialog::Export(form)) = &mut app.dialog else {
            panic!("no export dialog");
        };
        form.password = "corta".into();
        form.again = "corta".into();
        app.apply(Action::ConfirmDialog);
        let Some(Dialog::Export(form)) = &app.dialog else {
            panic!("export dialog closed");
        };
        assert!(form.error.is_some());
        assert!(!app.importing());
    }

    #[test]
    fn an_export_with_nothing_chosen_does_not_start() {
        let mut app = app();
        app.catalog
            .add_host(Host::new("srv", "srv.lab.test", Protocol::Ssh))
            .unwrap();
        app.apply(Action::Export);
        let Some(Dialog::Export(form)) = &mut app.dialog else {
            panic!("no export dialog");
        };
        assert!(form.selection.is_all(&app.catalog));
        form.selection.hosts.clear();
        form.password = "password lunga".into();
        form.again = "password lunga".into();
        app.apply(Action::ConfirmDialog);
        let Some(Dialog::Export(form)) = &app.dialog else {
            panic!("export dialog closed");
        };
        assert_eq!(form.error.as_deref(), Some(text::EXPORT_NOTHING));
        assert!(!app.importing());
    }

    #[test]
    fn a_dropped_export_asks_its_password_then_restores_everything() {
        // An export made on "another computer": one profile, one host that uses it.
        let mut other = Catalog::default();
        let mut host = Host::new("srv", "srv.lab.test", Protocol::Ssh);
        host.credential = Some("Admin".into());
        other.add_host(host).unwrap();
        let mut other_vault = MemoryVault::default();
        let admin = Profile {
            name: "Admin".into(),
            user: "admin".into(),
        };
        secrets::create(&mut other_vault, &admin, "pw-admin").unwrap();
        let mut settings = Settings::default();
        settings.theme = Theme::Light;
        let backup = export::collect(
            &other,
            &settings,
            &other_vault,
            &export::Selection::all(&other),
        )
        .unwrap();
        let bytes = export::seal(&backup, "password lunga", 1_000).unwrap();
        let dir = std::env::temp_dir().join(format!("hostcon-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("tutto.hostcon");
        std::fs::write(&file, bytes).unwrap();

        let mut app = app();
        app.apply(Action::ImportFiles(vec![file.clone()]));
        wait_import(&mut app);
        let Some(Dialog::Unlock(form)) = &mut app.dialog else {
            panic!("no password asked");
        };
        assert_eq!(form.file, "tutto.hostcon");
        form.password = "sbagliata".into();
        app.apply(Action::ConfirmDialog);
        wait_import(&mut app);
        let Some(Dialog::Unlock(form)) = &mut app.dialog else {
            panic!("a wrong password must ask again");
        };
        assert!(form.error.is_some() && form.password.is_empty());
        form.password = "password lunga".into();
        app.apply(Action::ConfirmDialog);
        wait_import(&mut app);
        assert!(matches!(app.dialog, Some(Dialog::Restore(_))));
        app.apply(Action::ConfirmDialog);

        assert!(app.dialog.is_none());
        assert_eq!(app.catalog, other);
        assert_eq!(app.vault.password("Admin").unwrap(), "pw-admin");
        assert_eq!(app.profiles, [admin]);
        assert_eq!(app.settings.theme, Theme::Light);
        assert_eq!(
            app.message.as_ref().map(|m| m.kind),
            Some(MessageKind::Info)
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn dropped_files_are_shown_first_then_imported() {
        let (dir, files) = sample_files("import");
        let mut app = app();

        app.apply(Action::ImportFiles(files.clone()));
        wait_import(&mut app);
        let Some(Dialog::Import(plan)) = &app.dialog else {
            panic!("no preview");
        };
        assert_eq!(
            (plan.count(Protocol::Rdp), plan.count(Protocol::Ssh)),
            (2, 1)
        );
        assert_eq!((plan.logins(), plan.skipped.len()), (1, 1));
        // Leaving the preview changes nothing.
        app.apply(Action::CancelDialog);
        assert!(app.catalog.hosts().is_empty() && app.profiles.is_empty());

        app.apply(Action::ImportFiles(files.clone()));
        wait_import(&mut app);
        app.apply(Action::ConfirmDialog);
        assert!(app.dialog.is_none());
        assert_eq!(app.catalog.hosts().len(), 3);
        assert_eq!(app.profiles.len(), 1);
        assert_eq!(app.profiles[0].user, "admin");
        assert!(app.message_text().unwrap().starts_with("Importate 3"));
        // A good outcome, not a problem: shown in the normal color.
        assert_eq!(app.message.as_ref().unwrap().kind, MessageKind::Info);
        let dc01 = app
            .catalog
            .hosts()
            .iter()
            .find(|h| h.name == "dc01")
            .unwrap();
        assert_eq!(dc01.credential.as_deref(), Some("admin"));

        // The same file again: a second folder, the same profile.
        app.apply(Action::ImportFiles(files));
        wait_import(&mut app);
        app.apply(Action::ConfirmDialog);
        assert_eq!(app.catalog.hosts().len(), 6);
        assert_eq!(app.catalog.folders_in(None).count(), 2);
        assert_eq!(app.profiles.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_file_that_cannot_be_read_is_reported() {
        let mut app = app();
        let missing = std::env::temp_dir().join("hostcon-app-missing.rdp");
        app.apply(Action::ImportFiles(vec![missing]));
        wait_import(&mut app);
        assert!(app.dialog.is_none() && app.catalog.hosts().is_empty());
        assert!(
            app.message_text()
                .unwrap()
                .starts_with("Importazione non riuscita")
        );
        assert_eq!(app.message.as_ref().unwrap().kind, MessageKind::Error);
    }

    #[test]
    fn a_telnet_host_opens_a_terminal_tab_without_user_or_profile() {
        let recorder = Recorder::default();
        let mut app = app().with_launcher(Box::new(recorder.clone()));
        app.apply(Action::NewProfile);
        save_profile(&mut app, "Rete", "admin", "pw");
        app.apply(Action::CancelDialog);
        let folder = app.catalog.add_folder("Switch", None).unwrap();
        app.catalog
            .set_folder_credential(folder, Some("Rete".into()))
            .unwrap();
        let mut host = Host::new("sw", "sw.lab.test", Protocol::Telnet);
        host.folder = Some(folder);
        host.ssh.user = Some("root".into());
        let id = app.catalog.add_host(host).unwrap();

        app.apply(Action::OpenHost(id));
        let job = recorded_ssh(&recorder);
        assert_eq!(job.host.protocol, Protocol::Telnet);
        assert_eq!((job.user, job.password_profile), (None, None));
        assert_eq!((app.tabs.len(), app.active), (1, Some(0)));
        assert!(app.tabs[0].is_terminal() && app.message.is_none());

        app.apply(Action::OpenExternal(id));
        assert!(recorded_ssh(&recorder).user.is_none());
    }

    fn release() -> Release {
        Release {
            version: update::Version(9, 0, 0),
            file: "HostCon-9.0.0-Setup.exe".into(),
            sha256: [0; 32],
        }
    }

    fn recorded_page(recorder: &Recorder) -> String {
        let jobs = recorder.jobs.lock().unwrap();
        let [Job::Page(job)] = jobs.as_slice() else {
            panic!("not one page: {jobs:?}");
        };
        job.url.clone()
    }

    #[test]
    fn the_releases_page_is_the_public_one() {
        let recorder = Recorder::default();
        let mut app = app().with_launcher(Box::new(recorder.clone()));
        app.apply(Action::ShowSettings);
        app.apply(Action::OpenReleases);
        assert_eq!(recorded_page(&recorder), update::releases_page(None));
        assert!(recorded_page(&recorder).starts_with("https://github.com/"));
        // The settings stay open, with what was being changed.
        assert!(matches!(app.dialog, Some(Dialog::Settings(_))));
    }

    #[test]
    fn a_check_shows_what_it_found() {
        let mut app = app();
        assert_eq!(app.update, UpdateState::Idle);
        app.finish_update(UpdateNews::Checked(Ok(Check::UpToDate)));
        assert_eq!(app.update, UpdateState::UpToDate);
        app.finish_update(UpdateNews::Checked(Ok(Check::Available(release()))));
        assert_eq!(app.update, UpdateState::Available(release()));
        assert!(app.message.is_none() && !app.quitting);
    }

    #[test]
    fn a_failed_check_says_why() {
        let mut app = app();
        app.finish_update(UpdateNews::Checked(Err(UpdateError::Download(
            "Could not resolve host".into(),
        ))));
        assert_eq!(app.update, UpdateState::Idle);
        let message = app.message.clone().unwrap();
        assert_eq!(message.kind, MessageKind::Error);
        assert!(message.text.contains("Could not resolve host"));
    }

    #[test]
    fn a_failed_download_keeps_the_version_to_try_again() {
        let mut app = app();
        app.update = UpdateState::Downloading(release());
        app.finish_update(UpdateNews::Installing(Err(UpdateError::Checksum)));
        assert_eq!(app.update, UpdateState::Available(release()));
        assert!(app.message_text().unwrap().contains("SHA-256"));
        assert!(!app.quitting);
    }

    #[test]
    fn hostcon_closes_once_the_install_has_started() {
        let mut app = app();
        app.update = UpdateState::Downloading(release());
        app.finish_update(UpdateNews::Installing(Ok(())));
        assert!(app.quitting);
    }

    #[test]
    fn a_portable_copy_only_opens_the_page_of_the_new_version() {
        let recorder = Recorder::default();
        let mut app = app().with_launcher(Box::new(recorder.clone()));
        assert!(!app.can_install);
        // Nothing found yet: nothing to install.
        app.apply(Action::InstallUpdate);
        assert!(recorder.jobs.lock().unwrap().is_empty());
        app.update = UpdateState::Available(release());
        app.apply(Action::InstallUpdate);
        assert_eq!(
            recorded_page(&recorder),
            update::releases_page(Some(update::Version(9, 0, 0)))
        );
        assert_eq!(app.update, UpdateState::Available(release()));
        assert!(app.update_job.is_none());
    }

    #[test]
    fn a_vnc_host_opens_outside_with_the_viewer_of_the_settings() {
        let recorder = Recorder::default();
        let mut app = app().with_launcher(Box::new(recorder.clone()));
        app.apply(Action::ShowSettings);
        let Some(Dialog::Settings(form)) = &mut app.dialog else {
            panic!("no settings");
        };
        form.vnc_viewer = r"  D:\vnc\viewer.exe ".into();
        app.apply(Action::ConfirmDialog);
        assert_eq!(
            app.settings.vnc_viewer.as_deref(),
            Some(r"D:\vnc\viewer.exe")
        );

        let id = app
            .catalog
            .add_host(Host::new("pc", "pc.lab.test", Protocol::Vnc))
            .unwrap();
        app.apply(Action::OpenHost(id));
        let jobs = recorder.jobs.lock().unwrap();
        let [Job::Vnc(job)] = jobs.as_slice() else {
            panic!("not VNC: {jobs:?}");
        };
        assert_eq!(job.viewer.as_deref(), Some(r"D:\vnc\viewer.exe"));
        assert!(app.tabs.is_empty());
    }

    #[test]
    fn a_new_telnet_host_gets_no_credentials_window() {
        let mut app = app();
        app.apply(Action::NewHost);
        let Some(Dialog::Host(form)) = &mut app.dialog else {
            panic!("no dialog");
        };
        form.name = "sw".into();
        form.address = "sw.lab.test".into();
        form.protocol = Protocol::Telnet;
        form.credential = "Rete".into();
        app.apply(Action::ConfirmDialog);
        assert!(app.dialog.is_none());
        assert_eq!(app.catalog.hosts()[0].credential, None);
    }

    #[test]
    fn a_quick_connection_opens_a_tab_and_is_never_saved() {
        let recorder = Recorder::default();
        let mut app = app().with_launcher(Box::new(recorder.clone()));
        let saved = add_host(&mut app, "srv", "h");

        let host = view::quick_connect("ssh root@web.lab.test:2222").unwrap();
        app.apply(Action::QuickConnect(Box::new(host)));
        let job = recorded_ssh(&recorder);
        assert_eq!(
            (
                job.host.address.as_str(),
                job.host.port,
                job.user.as_deref()
            ),
            ("web.lab.test", Some(2222), Some("root"))
        );
        // No profile: `ssh` asks for the password itself.
        assert_eq!(job.password_profile, None);
        assert_eq!(app.tabs.len(), 1);
        assert_eq!(app.tabs[0].title, "ssh root@web.lab.test:2222");
        assert_eq!(app.catalog.hosts().len(), 1);
        assert_ne!(app.tabs[0].host, saved);

        // «Apri in finestra esterna» still knows the host, then it is gone with its tab.
        app.apply(Action::MoveOutside(0));
        assert_eq!(recorded_ssh(&recorder).host.address, "web.lab.test");
        assert!(app.tabs.is_empty() && app.quick_hosts.is_empty());

        // Two at once get different ids; closing one keeps the other.
        for text in ["rdp 10.0.0.5", "rdp 10.0.0.6"] {
            app.apply(Action::QuickConnect(Box::new(
                view::quick_connect(text).unwrap(),
            )));
        }
        assert_eq!(app.tabs.len(), 2);
        assert_ne!(app.tabs[0].host, app.tabs[1].host);
        app.apply(Action::CloseTab(0));
        assert_eq!(app.quick_hosts.len(), 1);
        app.apply(Action::Reconnect(0));
        assert_eq!(app.tabs.len(), 1);
    }

    #[test]
    fn ctrl_tab_goes_round_the_dashboard_and_the_tabs() {
        let mut app = app();
        app.apply(Action::NextTab);
        assert_eq!(app.active, None);
        for name in ["a", "b"] {
            let id = add_host(&mut app, name, name);
            open_in_tab(&mut app, id);
        }
        app.apply(Action::ShowDashboard);
        app.apply(Action::NextTab);
        assert_eq!(app.active, Some(0));
        app.apply(Action::NextTab);
        assert_eq!(app.active, Some(1));
        app.apply(Action::NextTab);
        assert_eq!(app.active, None);
        app.apply(Action::PreviousTab);
        assert_eq!(app.active, Some(1));
    }

    #[test]
    fn settings_are_changed_saved_and_turn_the_checks_off() {
        let dir = std::env::temp_dir().join(format!("hostcon-app-settings-{}", std::process::id()));
        let path = dir.join("settings.toml");
        let mut app = app().with_settings(Settings::default(), Some(path.clone()));
        assert!(app.settings.reachability);
        app.reachability = Reachability::new(Duration::from_secs(60), Duration::from_secs(2));

        app.apply(Action::ShowSettings);
        let Some(Dialog::Settings(form)) = &mut app.dialog else {
            panic!("no settings dialog");
        };
        form.reachability = false;
        form.theme = Theme::Dark;
        form.accent = Accent::Green;
        app.apply(Action::ConfirmDialog);
        assert!(app.dialog.is_none());
        assert!(!app.settings.reachability);
        assert_eq!(store::load_settings(&path).unwrap(), app.settings);

        // Cancelling changes nothing.
        app.apply(Action::ShowSettings);
        if let Some(Dialog::Settings(form)) = &mut app.dialog {
            form.theme = Theme::Light;
        }
        app.apply(Action::CancelDialog);
        assert_eq!(app.settings.theme, Theme::Dark);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn going_back_to_blue_restores_the_stock_colours() {
        for stock in [egui::Visuals::dark(), egui::Visuals::light()] {
            let mut visuals = stock.clone();
            ui::paint_accent(&mut visuals, Accent::Green);
            assert_ne!(visuals.selection, stock.selection);
            ui::paint_accent(&mut visuals, Accent::Blue);
            assert_eq!(visuals, stock);
        }
    }

    #[test]
    fn hosts_behind_a_gateway_are_not_checked() {
        let mut catalog = Catalog::default();
        let mut gateway = Host::new("gw", "10.0.0.5", Protocol::Rdp);
        gateway.rdp.gateway = Some("gw.lab.test".into());
        catalog.add_host(gateway).unwrap();
        let mut ssh = Host::new("nas", "nas.lab.test", Protocol::Ssh);
        ssh.port = Some(2222);
        let nas = catalog.add_host(ssh).unwrap();
        assert_eq!(
            reach_targets(&catalog),
            [Target {
                id: nas,
                address: "nas.lab.test".into(),
                port: 2222
            }]
        );
    }
}

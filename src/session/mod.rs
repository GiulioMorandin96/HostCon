//! Opening sessions: RDP inside the main window (`rdp_embedded`) or in `mstsc`, SSH and
//! Telnet in a terminal in a tab (`terminal`) or in Windows Terminal (or a console when it is
//! missing). The external windows stay as the fallback. Web pages always open in the system
//! browser, VNC hosts in an external viewer (`vnc`). The work runs on a thread: the interface
//! never waits for disk, the credential store or the programs started. What the user must
//! know comes back as `Notice`s.
//! How each system opens them is in `windows` and `macos`; on macOS RDP never goes in a
//! tab (ADR-0009).

pub mod embedded;
pub mod palette;
#[cfg(windows)]
pub mod rdp_embedded;
pub mod rdp_file;
pub mod ssh_command;
pub mod terminal;
pub mod terminal_keys;
pub mod vnc;

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod os;
#[cfg(windows)]
#[path = "windows.rs"]
mod os;

use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use crate::askpass;
use crate::model::{Host, Id};
use crate::secrets::{RdpEntry, SecretsError};
use embedded::{EmbeddedSession, Idle, PixelRect};
use ssh_command::BadValue;
use terminal::{GridSize, Terminal};

/// RDP inside a tab of the main window (the Microsoft control): only on Windows. Elsewhere
/// every RDP session opens in the external client.
pub const RDP_IN_TAB: bool = cfg!(windows);

/// Whether the RDP client takes the password from HostCon (`mstsc` through `TERMSRV/<host>`).
/// Windows App on macOS does not: it asks for it, so HostCon never reads it there.
pub const RDP_PASSWORD: bool = cfg!(windows);

/// User and password for one connection. The password is never printed.
pub struct Login {
    pub user: String,
    pub password: String,
}

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Login")
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

/// Everything needed to open one RDP connection.
#[derive(Debug)]
pub struct RdpJob {
    pub host: Host,
    /// `None`: no profile, `mstsc` asks for the credentials itself.
    pub login: Option<Login>,
}

/// Everything needed to open one terminal connection: SSH, or Telnet (which uses only
/// `host`: the Windows client takes neither a user nor a password).
#[derive(Debug)]
pub struct SshJob {
    pub host: Host,
    /// The user to sign in as; `None` lets OpenSSH choose (`~/.ssh/config`, Windows user).
    pub user: Option<String>,
    /// Credential profile whose password `ssh` gets when it asks (see `askpass`); only its
    /// name travels, in the environment of `ssh`.
    pub password_profile: Option<String>,
}

/// A web page to open in the system browser.
#[derive(Debug)]
pub struct WebJob {
    pub host: Host,
}

/// A page of HostCon itself (the releases), to open in the system browser.
#[derive(Debug)]
pub struct PageJob {
    /// What failed, if the browser does not open: the start of the message in the status bar.
    pub name: String,
    pub url: String,
}

/// A VNC host to open in an external viewer.
#[derive(Debug)]
pub struct VncJob {
    pub host: Host,
    /// The viewer set in the settings; `None` looks for a known one.
    pub viewer: Option<String>,
}

/// A job a `Recorder` has seen.
#[derive(Debug)]
pub enum Job {
    Web(WebJob),
    Page(PageJob),
    Vnc(VncJob),
    Rdp(RdpJob),
    /// RDP inside the main window.
    EmbeddedRdp(RdpJob),
    Ssh(SshJob),
    /// SSH in a terminal in a tab.
    EmbeddedSsh(SshJob),
}

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("credential store: {0}")]
    Credential(#[from] SecretsError),
    #[error("cannot write the temporary .rdp file: {0}")]
    File(std::io::Error),
    #[error("cannot start mstsc.exe: {0}")]
    Start(std::io::Error),
    #[error("OpenSSH client (ssh.exe) is not installed")]
    SshMissing,
    #[error("Telnet client (telnet.exe) is not installed")]
    TelnetMissing,
    #[error("no VNC viewer is installed or set")]
    VncViewerMissing,
    #[error("cannot start the VNC viewer: {0}")]
    VncStart(std::io::Error),
    #[error("{0}")]
    BadValue(#[from] BadValue),
    #[error("cannot start the terminal: {0}")]
    StartTerminal(std::io::Error),
    #[error("the main window has no handle for the session")]
    NoWindow,
    #[error("cannot start the RDP control: {0}")]
    Embed(String),
    #[error("cannot open the browser: {0}")]
    Browser(std::io::Error),
    /// macOS: neither Windows App nor Microsoft Remote Desktop is installed.
    #[error("no RDP client is installed")]
    RdpClientMissing,
    /// This kind of session does not exist (yet) on this system.
    #[error("not available on this system")]
    NotHere,
}

/// Where and how big an embedded session starts.
#[derive(Debug, Clone, Copy)]
pub struct Placement {
    /// Handle of the main window; `None` when there is none (tests).
    pub parent: Option<isize>,
    pub area: PixelRect,
    pub pixels_per_point: f32,
}

/// Something to tell the user about a connection, named by its host.
#[derive(Debug)]
pub enum Notice {
    Failed {
        host: String,
        error: SessionError,
    },
    /// Windows already had saved credentials for the host: `mstsc` uses those.
    AlreadySaved {
        host: String,
    },
    /// During the session the user typed other credentials in the Windows dialog and chose
    /// «Memorizza credenziali»: Windows keeps them in `entry`, the profile still has the old
    /// ones.
    SavedByWindows {
        host: Id,
        address: String,
        entry: RdpEntry,
    },
}

/// Opens sessions. `ExternalLauncher` is the real one; tests use `Recorder`.
pub trait Launcher {
    fn open_rdp(&mut self, job: RdpJob);
    fn open_ssh(&mut self, job: SshJob);
    /// Opens the host's page in the default browser.
    fn open_web(&mut self, job: WebJob);
    /// Opens a page of HostCon itself in the default browser.
    fn open_page(&mut self, job: PageJob);
    /// Opens the host in an external VNC viewer.
    fn open_vnc(&mut self, job: VncJob);
    /// Starts an RDP session inside the main window. It must run on the interface thread.
    fn embed_rdp(
        &mut self,
        job: RdpJob,
        placement: Placement,
    ) -> Result<Box<dyn EmbeddedSession>, SessionError>;
    /// Starts `ssh` in a terminal of `size`, drawn in a tab.
    fn open_terminal(&mut self, job: SshJob, size: GridSize) -> Result<Terminal, SessionError>;
    /// Notices collected since the last call.
    fn notices(&mut self) -> Vec<Notice>;
    /// Called by the launcher's threads when a notice arrives, to wake the interface.
    fn set_waker(&mut self, _waker: Box<dyn Fn() + Send + Sync>) {}
}

/// Remembers the jobs instead of opening anything.
#[derive(Clone, Default)]
pub struct Recorder {
    pub jobs: Arc<Mutex<Vec<Job>>>,
}

impl Recorder {
    fn record(&self, job: Job) {
        if let Ok(mut jobs) = self.jobs.lock() {
            jobs.push(job);
        }
    }
}

impl Launcher for Recorder {
    fn open_rdp(&mut self, job: RdpJob) {
        self.record(Job::Rdp(job));
    }

    fn open_ssh(&mut self, job: SshJob) {
        self.record(Job::Ssh(job));
    }

    fn open_web(&mut self, job: WebJob) {
        self.record(Job::Web(job));
    }

    fn open_page(&mut self, job: PageJob) {
        self.record(Job::Page(job));
    }

    fn open_vnc(&mut self, job: VncJob) {
        self.record(Job::Vnc(job));
    }

    fn embed_rdp(
        &mut self,
        job: RdpJob,
        _placement: Placement,
    ) -> Result<Box<dyn EmbeddedSession>, SessionError> {
        self.record(Job::EmbeddedRdp(job));
        Ok(Box::new(Idle))
    }

    fn open_terminal(&mut self, job: SshJob, size: GridSize) -> Result<Terminal, SessionError> {
        self.record(Job::EmbeddedSsh(job));
        Ok(Terminal::detached(size))
    }

    fn notices(&mut self) -> Vec<Notice> {
        Vec::new()
    }
}

type Waker = Arc<dyn Fn() + Send + Sync>;

/// Starts `mstsc.exe` with a temporary `.rdp` file, one thread per connection.
pub struct ExternalLauncher {
    dir: PathBuf,
    sender: Sender<Notice>,
    receiver: Receiver<Notice>,
    waker: Option<Waker>,
    count: u32,
}

impl Default for ExternalLauncher {
    fn default() -> Self {
        Self::new(std::env::temp_dir().join("HostCon"))
    }
}

impl ExternalLauncher {
    /// `.rdp` files (and on macOS `.command` scripts) go in `dir`; leftovers of an earlier run
    /// that ended badly are removed.
    pub fn new(dir: PathBuf) -> Self {
        let leftovers = dir.clone();
        std::thread::spawn(move || remove_temporary_files(&leftovers));
        let (sender, receiver) = channel();
        Self {
            dir,
            sender,
            receiver,
            waker: None,
            count: 0,
        }
    }
}

impl Launcher for ExternalLauncher {
    fn open_rdp(&mut self, job: RdpJob) {
        self.count += 1;
        let file = self
            .dir
            .join(format!("{}-{}.rdp", std::process::id(), self.count));
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            for notice in os::run_rdp(job, &file) {
                let _ = sender.send(notice);
                if let Some(wake) = &waker {
                    wake();
                }
            }
        });
    }

    fn open_ssh(&mut self, job: SshJob) {
        // Only macOS writes it: a `.command` script for Terminal, which removes itself.
        self.count += 1;
        let file = self
            .dir
            .join(format!("{}-{}.command", std::process::id(), self.count));
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let host = job.host.name.clone();
            if let Err(error) = os::run_external_terminal(job, &file) {
                let _ = sender.send(Notice::Failed { host, error });
                if let Some(wake) = &waker {
                    wake();
                }
            }
        });
    }

    fn open_web(&mut self, job: WebJob) {
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            if let Err(error) = os::run_browser(&job.host.web_url()) {
                let host = job.host.name;
                let _ = sender.send(Notice::Failed { host, error });
                if let Some(wake) = &waker {
                    wake();
                }
            }
        });
    }

    fn open_page(&mut self, job: PageJob) {
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            if let Err(error) = os::run_browser(&job.url) {
                let host = job.name;
                let _ = sender.send(Notice::Failed { host, error });
                if let Some(wake) = &waker {
                    wake();
                }
            }
        });
    }

    fn open_vnc(&mut self, job: VncJob) {
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            if let Err(error) = os::run_vnc(&job) {
                let host = job.host.name;
                let _ = sender.send(Notice::Failed { host, error });
                if let Some(wake) = &waker {
                    wake();
                }
            }
        });
    }

    fn embed_rdp(
        &mut self,
        job: RdpJob,
        placement: Placement,
    ) -> Result<Box<dyn EmbeddedSession>, SessionError> {
        #[cfg(windows)]
        {
            let parent = placement.parent.ok_or(SessionError::NoWindow)?;
            rdp_embedded::RdpControl::open(
                parent,
                &job,
                placement.area,
                placement.pixels_per_point,
                self.waker.clone(),
            )
            .map(|control| Box::new(control) as Box<dyn EmbeddedSession>)
            .map_err(|error| SessionError::Embed(error.message()))
        }
        #[cfg(not(windows))]
        {
            let _ = (job, placement);
            Err(SessionError::NotHere)
        }
    }

    fn open_terminal(&mut self, job: SshJob, size: GridSize) -> Result<Terminal, SessionError> {
        let job = os::terminal_job(&job)?;
        Terminal::start(&job, size, self.waker.clone()).map_err(SessionError::StartTerminal)
    }

    fn notices(&mut self) -> Vec<Notice> {
        self.receiver.try_iter().collect()
    }

    fn set_waker(&mut self, waker: Box<dyn Fn() + Send + Sync>) {
        self.waker = Some(Arc::from(waker));
    }
}

/// With a profile, `ssh` asks HostCon itself for the password (see `askpass`), even with a
/// terminal at hand. Only the profile's name travels; nothing without a profile.
fn askpass_env(profile: Option<&str>) -> Vec<(String, String)> {
    let (Some(profile), Ok(hostcon)) = (profile, std::env::current_exe()) else {
        return Vec::new();
    };
    vec![
        (
            "SSH_ASKPASS".to_owned(),
            hostcon.to_string_lossy().into_owned(),
        ),
        ("SSH_ASKPASS_REQUIRE".to_owned(), "force".to_owned()),
        (askpass::PROFILE_VARIABLE.to_owned(), profile.to_owned()),
    ]
}

fn remove_temporary_files(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("rdp") || e.eq_ignore_ascii_case("command"))
        {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_login_never_prints_its_password() {
        let login = Login {
            user: "admin".into(),
            password: "segreto".into(),
        };
        let printed = format!("{login:?}");
        assert!(printed.contains("admin") && !printed.contains("segreto"));
    }

    #[test]
    fn leftover_rdp_files_are_removed_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("hostcon-test-rdp-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("old.rdp"), "x").unwrap();
        std::fs::write(dir.join("keep.txt"), "x").unwrap();
        remove_temporary_files(&dir);
        assert!(!dir.join("old.rdp").exists() && dir.join("keep.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

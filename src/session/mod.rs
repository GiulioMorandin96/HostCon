//! Opening sessions: RDP inside the main window (`rdp_embedded`) or in `mstsc`, SSH and
//! Telnet in a terminal in a tab (`terminal`) or in Windows Terminal (or a console when it is
//! missing). The external windows stay as the fallback. Web pages always open in the system
//! browser, VNC hosts in an external viewer (`vnc`). The work runs on a thread: the interface
//! never waits for disk, the credential store or the programs started. What the user must
//! know comes back as `Notice`s.

pub mod embedded;
pub mod palette;
pub mod rdp_embedded;
pub mod rdp_file;
pub mod ssh_command;
pub mod terminal;
pub mod terminal_keys;
pub mod vnc;

use std::fmt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use crate::askpass;
use crate::model::{Host, Protocol};
use crate::secrets::{self, RdpLogin, SecretsError};
use embedded::{EmbeddedSession, Idle, PixelRect};
use ssh_command::BadValue;
use terminal::{GridSize, Terminal, TerminalJob};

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
    /// `.rdp` files go in `dir`; leftovers of an earlier run that ended badly are removed.
    pub fn new(dir: PathBuf) -> Self {
        let leftovers = dir.clone();
        std::thread::spawn(move || remove_rdp_files(&leftovers));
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
            for notice in run_mstsc(job, &file) {
                let _ = sender.send(notice);
                if let Some(wake) = &waker {
                    wake();
                }
            }
        });
    }

    fn open_ssh(&mut self, job: SshJob) {
        let sender = self.sender.clone();
        let waker = self.waker.clone();
        std::thread::spawn(move || {
            let host = job.host.name.clone();
            if let Err(error) = run_ssh(job) {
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
            if let Err(error) = run_browser(&job.host.web_url()) {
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
            if let Err(error) = run_browser(&job.url) {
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
            if let Err(error) = run_vnc(&job) {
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

    fn open_terminal(&mut self, job: SshJob, size: GridSize) -> Result<Terminal, SessionError> {
        let job = terminal_job(&job)?;
        Terminal::start(&job, size, self.waker.clone()).map_err(SessionError::StartTerminal)
    }

    fn notices(&mut self) -> Vec<Notice> {
        self.receiver.try_iter().collect()
    }

    fn set_waker(&mut self, waker: Box<dyn Fn() + Send + Sync>) {
        self.waker = Some(Arc::from(waker));
    }
}

/// Runs one connection to its end and returns what to tell the user.
fn run_mstsc(job: RdpJob, file: &Path) -> Vec<Notice> {
    let host = job.host.name.clone();
    let mut notices = Vec::new();
    let fail = |notices: &mut Vec<Notice>, error: SessionError| {
        notices.push(Notice::Failed {
            host: host.clone(),
            error,
        });
    };
    let address = job.host.address.clone();
    let mut written = false;
    let mut user = None;
    if let Some(login) = job.login {
        let replace_saved = job.host.rdp.replace_saved;
        match secrets::store_rdp_login(&address, &login.user, &login.password, replace_saved) {
            Ok(RdpLogin::Written) => written = true,
            // Saved for the same user: mstsc signs in as the profile would, nothing to say.
            Ok(RdpLogin::AlreadySaved { same_user: true }) => {}
            Ok(RdpLogin::AlreadySaved { same_user: false }) => {
                notices.push(Notice::AlreadySaved {
                    host: job.host.name.clone(),
                });
            }
            Err(error) => fail(&mut notices, error.into()),
        }
        user = Some(login.user);
    }

    let text = rdp_file::rdp_file(&job.host, user.as_deref());
    let started = std::fs::create_dir_all(file.parent().unwrap_or(file))
        .and_then(|()| std::fs::write(file, text))
        .map_err(SessionError::File)
        .and_then(|()| {
            Command::new(mstsc_path())
                .arg(file)
                .spawn()
                .map_err(SessionError::Start)
        });
    match started {
        // The file and the credentials are needed until mstsc has connected; its window
        // stays open for the whole session, so waiting for it to end is safe.
        Ok(mut child) => {
            let _ = child.wait();
        }
        Err(error) => fail(&mut notices, error),
    }

    let _ = std::fs::remove_file(file);
    if written && let Err(error) = secrets::forget_rdp_login(&address) {
        fail(&mut notices, error.into());
    }
    notices
}

/// The program a terminal runs for the host: `ssh.exe`, or `telnet.exe` for Telnet.
fn terminal_job(job: &SshJob) -> Result<TerminalJob, SessionError> {
    if job.host.protocol == Protocol::Telnet {
        return Ok(TerminalJob {
            program: telnet_program()?,
            args: ssh_command::telnet_args(&job.host)?,
            env: Vec::new(),
        });
    }
    let saved_password = job.password_profile.is_some();
    Ok(TerminalJob {
        program: ssh_program()?,
        args: ssh_command::ssh_args(&job.host, job.user.as_deref(), saved_password)?,
        env: askpass_env(job.password_profile.as_deref()),
    })
}

/// Starts `ssh.exe` (or `telnet.exe`) in a new Windows Terminal tab, or in a console of its
/// own. It does not wait: the terminal lives on its own.
fn run_ssh(job: SshJob) -> Result<(), SessionError> {
    let TerminalJob { program, args, env } = terminal_job(&job)?;
    let mut command = match windows_terminal() {
        // Windows Terminal hands this process's environment to the new tab.
        Some(wt) => {
            let mut command = Command::new(wt);
            command.args(ssh_command::windows_terminal_args(
                &job.host.name,
                &program.to_string_lossy(),
                &args,
            ));
            command
        }
        None => {
            let mut command = Command::new(&program);
            command.args(&args).creation_flags(CREATE_NEW_CONSOLE);
            command
        }
    };
    command.envs(env);
    command
        .spawn()
        .map(drop)
        .map_err(SessionError::StartTerminal)
}

/// Hands an `http(s)://` address to the handler Windows has for it, the default browser,
/// through `url.dll`. Not `cmd /c start`, where a shell would read `&` and `^`, and not
/// `explorer.exe`, which drops addresses with a query (`?a=1`). Only web addresses get
/// here: the handler would open a file path just as well.
fn run_browser(url: &str) -> Result<(), SessionError> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(SessionError::Browser(std::io::Error::other(
            "not a web address",
        )));
    }
    Command::new(system32().join("rundll32.exe"))
        .arg("url.dll,FileProtocolHandler")
        .arg(url)
        .spawn()
        .and_then(|mut child| child.wait())
        .map(drop)
        .map_err(SessionError::Browser)
}

/// Starts the VNC viewer on the host. It does not wait: the viewer lives on its own.
fn run_vnc(job: &VncJob) -> Result<(), SessionError> {
    let target = vnc::vnc_target(&job.host)?;
    let program_dirs: Vec<PathBuf> = ["ProgramFiles", "ProgramFiles(x86)"]
        .iter()
        .filter_map(std::env::var_os)
        .map(PathBuf::from)
        .collect();
    let viewer = vnc::find_viewer(job.viewer.as_deref(), &program_dirs, Path::exists)
        .ok_or(SessionError::VncViewerMissing)?;
    Command::new(viewer)
        .arg(target)
        .spawn()
        .map(drop)
        .map_err(SessionError::VncStart)
}

/// The Windows Telnet client, an optional feature that is off by default.
fn telnet_program() -> Result<PathBuf, SessionError> {
    let telnet = system32().join("telnet.exe");
    if telnet.exists() {
        Ok(telnet)
    } else {
        Err(SessionError::TelnetMissing)
    }
}

/// The system's OpenSSH client.
fn ssh_program() -> Result<PathBuf, SessionError> {
    let ssh = system32().join("OpenSSH").join("ssh.exe");
    if ssh.exists() {
        Ok(ssh)
    } else {
        Err(SessionError::SshMissing)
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

/// Win32 `CREATE_NEW_CONSOLE`: the console program gets a window of its own.
const CREATE_NEW_CONSOLE: u32 = 0x0000_0010;

/// Windows Terminal's command, if installed for this user. It is an app alias: a link that
/// `exists()` may not follow, so only the link itself is checked.
fn windows_terminal() -> Option<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")?;
    let wt = Path::new(&local)
        .join("Microsoft")
        .join("WindowsApps")
        .join("wt.exe");
    std::fs::symlink_metadata(&wt).ok().map(|_| wt)
}

fn system32() -> PathBuf {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    Path::new(&windows).join("System32")
}

/// The system copy of `mstsc.exe`, not whatever a `PATH` entry might offer.
fn mstsc_path() -> PathBuf {
    system32().join("mstsc.exe")
}

fn remove_rdp_files(dir: &Path) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("rdp"))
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
        remove_rdp_files(&dir);
        assert!(!dir.join("old.rdp").exists() && dir.join("keep.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    #[ignore = "opens the default browser"]
    fn a_web_page_opens_in_the_default_browser() {
        let mut host = Host::new("prova", "127.0.0.1", crate::model::Protocol::Web);
        host.port = Some(8766);
        host.web.http = true;
        host.web.path = Some("/admin?a=1&b=2".into());
        run_browser(&host.web_url()).unwrap();
    }

    #[test]
    fn telnet_runs_the_system_client_or_says_it_is_missing() {
        let job = SshJob {
            host: Host::new("sw", "sw.lab.test", Protocol::Telnet),
            user: Some("ignored".into()),
            password_profile: Some("ignored".into()),
        };
        match terminal_job(&job) {
            Ok(terminal) => {
                assert!(terminal.program.ends_with("System32\\telnet.exe"));
                assert_eq!(terminal.args, ["sw.lab.test"]);
                assert!(terminal.env.is_empty());
            }
            Err(error) => {
                assert!(matches!(error, SessionError::TelnetMissing));
                assert!(!system32().join("telnet.exe").exists());
            }
        }
    }

    #[test]
    fn the_vnc_viewer_starts_with_the_target_or_says_why_not() {
        let host = Host::new("pc", "pc.lab.test", Protocol::Vnc);
        // A harmless stand-in for a viewer: it gets `pc.lab.test::5900` and exits.
        let stand_in = system32().join("where.exe");
        let job = VncJob {
            host: host.clone(),
            viewer: Some(stand_in.to_string_lossy().into_owned()),
        };
        assert!(run_vnc(&job).is_ok());
        let job = VncJob {
            host: host.clone(),
            viewer: Some(r"C:\non-esiste\viewer.exe".into()),
        };
        assert!(matches!(run_vnc(&job), Err(SessionError::VncStart(_))));
        let job = VncJob {
            host: Host::new("pc", "-config x", Protocol::Vnc),
            viewer: Some(stand_in.to_string_lossy().into_owned()),
        };
        assert!(matches!(run_vnc(&job), Err(SessionError::BadValue(_))));
    }

    #[test]
    fn only_web_addresses_reach_explorer() {
        assert!(matches!(
            run_browser(r"C:\Windows"),
            Err(SessionError::Browser(_))
        ));
    }

    #[test]
    fn mstsc_comes_from_system32() {
        let path = mstsc_path().to_string_lossy().to_lowercase();
        assert!(path.ends_with("\\system32\\mstsc.exe"), "{path}");
    }
}

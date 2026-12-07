//! Opening sessions. Today: RDP in an external `mstsc` window (the fallback that stays even
//! when sessions open in tabs). SSH and embedded RDP come later.
//! The work runs on a thread: the interface never waits for disk, the credential store or
//! `mstsc`. What the user must know comes back as `Notice`s.

pub mod rdp_file;

use std::fmt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, Sender, channel};
use std::sync::{Arc, Mutex};

use crate::model::Host;
use crate::secrets::{self, RdpLogin, SecretsError};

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

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("credential store: {0}")]
    Credential(#[from] SecretsError),
    #[error("cannot write the temporary .rdp file: {0}")]
    File(std::io::Error),
    #[error("cannot start mstsc.exe: {0}")]
    Start(std::io::Error),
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
    /// Notices collected since the last call.
    fn notices(&mut self) -> Vec<Notice>;
    /// Called by the launcher's threads when a notice arrives, to wake the interface.
    fn set_waker(&mut self, _waker: Box<dyn Fn() + Send + Sync>) {}
}

/// Remembers the jobs instead of opening anything.
#[derive(Clone, Default)]
pub struct Recorder {
    pub jobs: Arc<Mutex<Vec<RdpJob>>>,
}

impl Launcher for Recorder {
    fn open_rdp(&mut self, job: RdpJob) {
        if let Ok(mut jobs) = self.jobs.lock() {
            jobs.push(job);
        }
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

/// The system copy of `mstsc.exe`, not whatever a `PATH` entry might offer.
fn mstsc_path() -> PathBuf {
    let windows = std::env::var_os("SystemRoot").unwrap_or_else(|| "C:\\Windows".into());
    Path::new(&windows).join("System32").join("mstsc.exe")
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
    fn mstsc_comes_from_system32() {
        let path = mstsc_path().to_string_lossy().to_lowercase();
        assert!(path.ends_with("\\system32\\mstsc.exe"), "{path}");
    }
}

//! How sessions open on Windows: RDP in `mstsc.exe` with a temporary `.rdp` file and the
//! profile's credentials in `TERMSRV/<host>`, SSH and Telnet (`ssh.exe`, `telnet.exe` of the
//! system) in a terminal or in Windows Terminal, web pages in the default browser, VNC in an
//! installed viewer. It does not choose what to open: that is `session` and `app`.

use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;

use super::terminal::TerminalJob;
use super::{
    Notice, RdpJob, SessionError, SshJob, VncJob, askpass_env, rdp_file, ssh_command, vnc,
};
use crate::model::Protocol;
use crate::secrets::{self, RdpLogin};

/// Runs one connection to its end and returns what to tell the user.
pub(super) fn run_rdp(job: RdpJob, file: &Path) -> Vec<Notice> {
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
    // Only with a profile: without one there is nothing in HostCon to bring up to date.
    let mut before = None;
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
        // How the entry looks now, to see whether Windows saves other credentials in it.
        before = secrets::rdp_entry(&address).ok();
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
    // Before removing HostCon's entry: one Windows saved instead is never removed here.
    if let Some(before) = before
        && let Ok(after) = secrets::rdp_entry(&address)
        && let Some(entry) = secrets::saved_by_windows(before.as_ref(), after)
    {
        notices.push(Notice::SavedByWindows {
            host: job.host.id,
            address: address.clone(),
            entry,
        });
    }
    if written && let Err(error) = secrets::forget_rdp_login(&address) {
        fail(&mut notices, error.into());
    }
    notices
}

/// The program a terminal runs for the host: `ssh.exe`, or `telnet.exe` for Telnet.
pub(super) fn terminal_job(job: &SshJob) -> Result<TerminalJob, SessionError> {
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
pub(super) fn run_external_terminal(job: SshJob, _file: &Path) -> Result<(), SessionError> {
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
pub(super) fn run_browser(url: &str) -> Result<(), SessionError> {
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
pub(super) fn run_vnc(job: &VncJob) -> Result<(), SessionError> {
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Host;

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

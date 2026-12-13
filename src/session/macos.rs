//! How sessions open on macOS: RDP in Microsoft's Windows App with a temporary `.rdp` file
//! (never in a tab, never with a password), SSH (`/usr/bin/ssh`) and Telnet (a `telnet` the
//! user installed) in a terminal in a tab or in a window of the macOS Terminal, VNC in Screen
//! Sharing (or the viewer set), web pages in the default browser, all through `open`.
//! It does not choose what to open: that is `session` and `app`.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::Duration;

use super::terminal::TerminalJob;
use super::{
    Notice, RdpJob, SessionError, SshJob, VncJob, askpass_env, rdp_file, ssh_command, vnc,
};
use crate::model::Protocol;

/// The system's OpenSSH client.
const SSH: &str = "/usr/bin/ssh";
/// Where a `telnet` may be: macOS has none since 10.13, Homebrew puts one in the first two.
/// An app started from the Finder gets only the system folders in `PATH`, so these are
/// looked at in any case.
const TELNET_DIRS: [&str; 3] = ["/opt/homebrew/bin", "/usr/local/bin", "/usr/bin"];

/// Microsoft's RDP client for the Mac, by its names in Launch Services: «Windows App», and
/// the older «Microsoft Remote Desktop» it replaced.
const RDP_APPS: [&str; 2] = ["Windows App", "Microsoft Remote Desktop"];
/// How long the `.rdp` file stays: `open` returns at once, so there is no end of the session
/// to wait for; the client has read the file well before. [DA VERIFICARE] on a slow Mac.
const RDP_FILE_LIFE: Duration = Duration::from_secs(60);

/// Opens the host in Windows App with a temporary `.rdp` file, then removes the file. No
/// password ever: Windows App asks for it and may keep it itself (ADR-0009); the profile's
/// user is in the file.
pub(super) fn run_rdp(job: RdpJob, file: &Path) -> Vec<Notice> {
    let host = job.host.name.clone();
    let user = job.login.map(|login| login.user);
    let text = rdp_file::rdp_file(&job.host, user.as_deref());
    let written = file
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::write(file, text));
    if let Err(error) = written {
        return vec![Notice::Failed {
            host,
            error: SessionError::File(error),
        }];
    }
    let opened = RDP_APPS.iter().any(|app| {
        Command::new("/usr/bin/open")
            .args(["-a", app])
            .arg(file)
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    });
    if opened {
        std::thread::sleep(RDP_FILE_LIFE);
    }
    let _ = std::fs::remove_file(file);
    if opened {
        Vec::new()
    } else {
        vec![Notice::Failed {
            host,
            error: SessionError::RdpClientMissing,
        }]
    }
}

/// The program a terminal runs for the host: `ssh`, or `telnet` for Telnet.
pub(super) fn terminal_job(job: &SshJob) -> Result<TerminalJob, SessionError> {
    if job.host.protocol == Protocol::Telnet {
        return Ok(TerminalJob {
            program: telnet_program()?,
            args: ssh_command::telnet_args(&job.host)?,
            env: Vec::new(),
        });
    }
    let ssh = PathBuf::from(SSH);
    if !ssh.exists() {
        return Err(SessionError::SshMissing);
    }
    let saved_password = job.password_profile.is_some();
    Ok(TerminalJob {
        program: ssh,
        args: ssh_command::ssh_args(&job.host, job.user.as_deref(), saved_password)?,
        env: askpass_env(job),
    })
}

/// Opens the host in a new window of the macOS Terminal, through a `.command` file that
/// removes itself as soon as it runs. `open` hands it to Terminal: no permission to control
/// another app is needed. It does not wait: the window lives on its own.
pub(super) fn run_external_terminal(job: SshJob, file: &Path) -> Result<(), SessionError> {
    let TerminalJob { program, args, env } = terminal_job(&job)?;
    let script =
        ssh_command::terminal_script(&job.host.name, &program.to_string_lossy(), &args, &env);
    write_script(file, &script).map_err(SessionError::StartTerminal)?;
    let opened = Command::new("/usr/bin/open")
        .args(["-a", "Terminal"])
        .arg(file)
        .status();
    match opened {
        Ok(status) if status.success() => Ok(()),
        Ok(status) => {
            let _ = std::fs::remove_file(file);
            Err(SessionError::StartTerminal(std::io::Error::other(format!(
                "open: {status}"
            ))))
        }
        Err(error) => {
            let _ = std::fs::remove_file(file);
            Err(SessionError::StartTerminal(error))
        }
    }
}

/// The script, readable and runnable by this user only.
fn write_script(file: &Path, script: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o700)
        .open(file)?
        .write_all(script.as_bytes())
}

/// Opens `vnc://host:port`: in the viewer set in the settings (an app, by name or path), or
/// else in what macOS has for it, Screen Sharing. It does not wait.
pub(super) fn run_vnc(job: &VncJob) -> Result<(), SessionError> {
    let url = vnc::vnc_url(&job.host)?;
    let mut command = Command::new("/usr/bin/open");
    if let Some(viewer) = job
        .viewer
        .as_deref()
        .map(str::trim)
        .filter(|v| !v.is_empty())
    {
        command.args(["-a", viewer.trim_matches('"')]);
    }
    let status = command.arg(url).status().map_err(SessionError::VncStart)?;
    if status.success() {
        Ok(())
    } else {
        Err(SessionError::VncViewerMissing)
    }
}

/// A `telnet` installed by the user, if any.
fn telnet_program() -> Result<PathBuf, SessionError> {
    let path = std::env::var_os("PATH").unwrap_or_default();
    std::env::split_paths(&path)
        .chain(TELNET_DIRS.iter().map(PathBuf::from))
        .map(|dir| dir.join("telnet"))
        .find(|telnet| telnet.is_file())
        .ok_or(SessionError::TelnetMissing)
}

/// Hands an `http(s)://` address to `open`, which gives it to the default browser. No shell
/// reads it, and only web addresses get here: `open` would open a file or an app as well.
pub(super) fn run_browser(url: &str) -> Result<(), SessionError> {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return Err(SessionError::Browser(std::io::Error::other(
            "not a web address",
        )));
    }
    let status = Command::new("/usr/bin/open")
        .arg(url)
        .status()
        .map_err(SessionError::Browser)?;
    if status.success() {
        Ok(())
    } else {
        Err(SessionError::Browser(std::io::Error::other(format!(
            "open: {status}"
        ))))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Host;

    #[test]
    fn only_web_addresses_reach_open() {
        assert!(matches!(
            run_browser("/Applications/Calculator.app"),
            Err(SessionError::Browser(_))
        ));
    }

    #[test]
    fn ssh_runs_the_system_client_with_the_profile_name_only() {
        let job = SshJob {
            host: Host::new("nas", "nas.lab.test", Protocol::Ssh),
            user: Some("root".into()),
            password_profile: Some("Lab".into()),
        };
        let terminal = terminal_job(&job).unwrap();
        assert_eq!(terminal.program, PathBuf::from(SSH));
        assert_eq!(
            terminal.args,
            [
                "-l",
                "root",
                "-o",
                "NumberOfPasswordPrompts=1",
                "--",
                "nas.lab.test"
            ]
        );
        let names: Vec<_> = terminal.env.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            names,
            [
                "SSH_ASKPASS",
                "SSH_ASKPASS_REQUIRE",
                "HOSTCON_SSH_HOST",
                "HOSTCON_SSH_USER",
                "HOSTCON_SSH_TOKEN",
                "HOSTCON_SSH_SOCKET"
            ]
        );
    }

    #[test]
    fn telnet_runs_an_installed_client_or_says_it_is_missing() {
        let job = SshJob {
            host: Host::new("sw", "sw.lab.test", Protocol::Telnet),
            user: None,
            password_profile: None,
        };
        match terminal_job(&job) {
            Ok(terminal) => assert!(terminal.program.ends_with("telnet")),
            Err(error) => assert!(matches!(error, SessionError::TelnetMissing)),
        }
    }

    #[test]
    fn the_script_is_private_and_runnable() {
        use std::os::unix::fs::PermissionsExt;
        let file =
            std::env::temp_dir().join(format!("hostcon-test-{}.command", std::process::id()));
        write_script(&file, "#!/bin/sh\n").unwrap();
        let mode = std::fs::metadata(&file).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o700);
        std::fs::remove_file(&file).unwrap();
    }
}

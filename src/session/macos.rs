//! How sessions open on macOS. For now only web pages, in the default browser through
//! `open`; RDP, SSH, Telnet and VNC say they are not available yet (Issues #58 and #59).
//! It does not choose what to open: that is `session` and `app`.

use std::path::Path;
use std::process::Command;

use super::terminal::TerminalJob;
use super::{Notice, RdpJob, SessionError, SshJob, VncJob};

/// Not yet on macOS (Issue #59).
pub(super) fn run_rdp(job: RdpJob, _file: &Path) -> Vec<Notice> {
    vec![Notice::Failed {
        host: job.host.name,
        error: SessionError::NotHere,
    }]
}

/// Not yet on macOS (Issue #58).
pub(super) fn terminal_job(_job: &SshJob) -> Result<TerminalJob, SessionError> {
    Err(SessionError::NotHere)
}

/// Not yet on macOS (Issue #58).
pub(super) fn run_external_terminal(_job: SshJob) -> Result<(), SessionError> {
    Err(SessionError::NotHere)
}

/// Not yet on macOS (Issue #59).
pub(super) fn run_vnc(_job: &VncJob) -> Result<(), SessionError> {
    Err(SessionError::NotHere)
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

    #[test]
    fn only_web_addresses_reach_open() {
        assert!(matches!(
            run_browser("/Applications/Calculator.app"),
            Err(SessionError::Browser(_))
        ));
    }
}

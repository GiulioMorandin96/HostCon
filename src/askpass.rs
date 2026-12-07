//! HostCon as `SSH_ASKPASS`: when `ssh` needs an answer it starts `hostcon <prompt>` and
//! reads the answer from its standard output, through a pipe. A password prompt gets the
//! password of the credential profile named in `HOSTCON_SSH_PROFILE` (read from the credential
//! store of the system, never from a file or the command line). A yes/no question, such as
//! trusting a new host key, is shown to the user as a Yes/No box (a dialog of `osascript` on
//! macOS): never answered alone. It does not open the main window.
//!
//! This module declares `unsafe`: on Windows it shows the Yes/No box with the Win32 API.
#![allow(unsafe_code)]

use std::io::Write;

#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::{
    IDYES, MB_ICONQUESTION, MB_SETFOREGROUND, MB_TOPMOST, MB_YESNO, MessageBoxW,
};
#[cfg(windows)]
use windows::core::HSTRING;

use crate::secrets::{SystemVault, Vault};
use crate::text;

/// Names the credential profile whose password `ssh` may ask for. Holds no secret.
pub const PROFILE_VARIABLE: &str = "HOSTCON_SSH_PROFILE";

#[derive(Debug, PartialEq, Eq)]
pub enum Prompt {
    /// `user@host's password:`
    Password,
    /// A question answered with yes or no, e.g. a new host key.
    YesNo,
    /// Anything else (a key passphrase, a one-time code…): not ours to answer.
    Other,
}

pub fn classify(prompt: &str) -> Prompt {
    let lower = prompt.to_lowercase();
    if lower.contains("(yes/no") {
        Prompt::YesNo
    } else if lower.trim_end().ends_with("password:") && !lower.contains("passphrase") {
        Prompt::Password
    } else {
        Prompt::Other
    }
}

/// When HostCon was started by `ssh` as its askpass helper: the profile to read and the
/// prompt. `None` for a normal start.
pub fn request() -> Option<(String, String)> {
    let profile = std::env::var(PROFILE_VARIABLE).ok()?;
    let mut args = std::env::args().skip(1);
    let prompt = args.next()?;
    args.next().is_none().then_some((profile, prompt))
}

/// Answers `ssh` and returns the process exit code: 0 answered, 1 nothing to answer.
pub fn run(profile: &str, prompt: &str) -> i32 {
    let answer = match classify(prompt) {
        Prompt::Password => SystemVault.password(profile).ok(),
        Prompt::YesNo => Some(if confirm(prompt) { "yes" } else { "no" }.to_owned()),
        Prompt::Other => None,
    };
    let Some(answer) = answer else {
        return 1;
    };
    let mut out = std::io::stdout().lock();
    match writeln!(out, "{answer}").and_then(|()| out.flush()) {
        Ok(()) => 0,
        Err(_) => 1,
    }
}

#[cfg(windows)]
fn confirm(question: &str) -> bool {
    let text = HSTRING::from(question);
    let title = HSTRING::from(text::SSH_QUESTION_TITLE);
    // SAFETY: both strings are valid NUL-terminated UTF-16 for the whole call, and no owner
    // window is given.
    let answer = unsafe {
        MessageBoxW(
            None,
            &text,
            &title,
            MB_YESNO | MB_ICONQUESTION | MB_SETFOREGROUND | MB_TOPMOST,
        )
    };
    answer == IDYES
}

/// The question in a dialog of macOS (`osascript`), with «No» as the default and as the
/// answer when the dialog is closed. Question and title travel as arguments of the script,
/// never inside its text, so nothing in them is read as AppleScript; they are the last two,
/// whether or not osascript keeps the `--` that ends its options.
#[cfg(not(windows))]
fn confirm(question: &str) -> bool {
    const SCRIPT: &str = "on run argv
display dialog (item -2 of argv) with title (item -1 of argv) buttons {\"No\", \"Sì\"} default button \"No\" cancel button \"No\" with icon caution
end run";
    std::process::Command::new("/usr/bin/osascript")
        .args(["-e", SCRIPT, "--", question, text::SSH_QUESTION_TITLE])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        // «No» is the cancel button: osascript then ends with an error.
        .is_ok_and(|status| status.success())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_are_told_apart() {
        assert_eq!(classify("root@nas.lab.test's password: "), Prompt::Password);
        assert_eq!(classify("Password:"), Prompt::Password);
        assert_eq!(
            classify(
                "The authenticity of host 'nas (10.0.0.9)' can't be established.\n\
                 ED25519 key fingerprint is SHA256:abc.\n\
                 Are you sure you want to continue connecting (yes/no/[fingerprint])? "
            ),
            Prompt::YesNo
        );
        assert_eq!(
            classify("Enter passphrase for key 'C:\\Users\\me\\.ssh\\id_ed25519': "),
            Prompt::Other
        );
        assert_eq!(classify("Verification code: "), Prompt::Other);
    }
}

//! HostCon as `SSH_ASKPASS`: when `ssh` needs an answer it starts `hostcon <prompt>` and
//! reads the answer from its standard output, through a pipe. A yes/no question, such as
//! trusting a new host key, is shown to the user as a Yes/No box (a dialog of `osascript` on
//! macOS): never answered alone. It does not open the main window.
//!
//! A password goes only to the host of the connection: the prompt must be OpenSSH's own for
//! the user and address HostCon started `ssh` with (`user@host's password:`, or the
//! `(user@host) …password:` of keyboard-interactive). A jump host from `~/.ssh/config` or any
//! other prompt gets nothing, and `ssh` fails that try.
//! - On Windows the helper reads the profile named in `HOSTCON_SSH_PROFILE` from the
//!   credential store, as any program of the user could.
//! - On macOS the Keychain asks before another program reads HostCon's items, and the helper
//!   is HostCon itself, so it must not read them for whoever starts it. The main window hands
//!   `ssh` a random token instead (`grant`), and the helper asks the main window for the
//!   password over a socket of this user; the token is good for one answer, for ten minutes.
//!
//! Nothing here writes a password to a file, a log or the command line.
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

#[cfg(windows)]
use crate::secrets::{SystemVault, Vault};
use crate::text;

/// Names the credential profile whose password `ssh` may get (Windows). Holds no secret.
#[cfg(windows)]
pub const PROFILE_VARIABLE: &str = "HOSTCON_SSH_PROFILE";
/// The address `ssh` was started with: a password goes to this host only.
pub const HOST_VARIABLE: &str = "HOSTCON_SSH_HOST";
/// The user `ssh` was started with, when HostCon chose one.
pub const USER_VARIABLE: &str = "HOSTCON_SSH_USER";
/// The one-time token that the main window answers (macOS).
#[cfg(target_os = "macos")]
pub const TOKEN_VARIABLE: &str = "HOSTCON_SSH_TOKEN";
/// The socket of the main window (macOS).
#[cfg(target_os = "macos")]
pub const SOCKET_VARIABLE: &str = "HOSTCON_SSH_SOCKET";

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

/// The host a password is for, as `ssh` was started.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Target {
    pub host: String,
    /// `None` when OpenSSH chose the user (`~/.ssh/config`, the user of the system).
    pub user: Option<String>,
}

/// Whether `prompt` asks the password of `target` itself, in the words OpenSSH writes:
/// `user@host's password:` for password authentication, `(user@host) <server text>` for
/// keyboard-interactive. Names and addresses are compared without case.
/// [DA VERIFICARE] with the OpenSSH of Windows and of macOS, and with `HostName` in
/// `~/.ssh/config`, where `ssh` names the real host and the prompt does not match.
pub fn for_target(prompt: &str, target: &Target) -> bool {
    if classify(prompt) != Prompt::Password {
        return false;
    }
    let prompt = prompt.trim();
    let who = match prompt.strip_prefix('(') {
        Some(rest) => rest.split_once(") ").map(|(who, _)| who),
        None => prompt.strip_suffix("'s password:"),
    };
    let Some((user, host)) = who.and_then(|who| who.rsplit_once('@')) else {
        return false;
    };
    let expected = target.host.trim();
    let expected = expected
        .strip_prefix('[')
        .and_then(|e| e.strip_suffix(']'))
        .unwrap_or(expected);
    !expected.is_empty()
        && host.eq_ignore_ascii_case(expected)
        && target
            .user
            .as_deref()
            .map(str::trim)
            .filter(|u| !u.is_empty())
            .is_none_or(|u| u.eq_ignore_ascii_case(user))
}

/// The environment that makes `ssh` ask HostCon for the password of `profile`, for `target`
/// only. Empty when there is no way to answer: `ssh` then asks in the terminal.
pub fn environment(profile: &str, target: &Target) -> Vec<(String, String)> {
    let Ok(hostcon) = std::env::current_exe() else {
        return Vec::new();
    };
    let mut env = vec![
        (
            "SSH_ASKPASS".to_owned(),
            hostcon.to_string_lossy().into_owned(),
        ),
        ("SSH_ASKPASS_REQUIRE".to_owned(), "force".to_owned()),
        (HOST_VARIABLE.to_owned(), target.host.trim().to_owned()),
    ];
    if let Some(user) = target
        .user
        .as_deref()
        .map(str::trim)
        .filter(|u| !u.is_empty())
    {
        env.push((USER_VARIABLE.to_owned(), user.to_owned()));
    }
    #[cfg(windows)]
    env.push((PROFILE_VARIABLE.to_owned(), profile.to_owned()));
    #[cfg(target_os = "macos")]
    {
        let Some((token, socket)) = server::grant(profile, target) else {
            return Vec::new();
        };
        env.push((TOKEN_VARIABLE.to_owned(), token));
        env.push((SOCKET_VARIABLE.to_owned(), socket));
    }
    env
}

/// HostCon started by `ssh` as its askpass helper.
#[derive(Debug, PartialEq, Eq)]
pub struct Request {
    pub prompt: String,
    pub target: Target,
    /// Windows: the profile to read. macOS: the token and the socket of the main window.
    source: Vec<String>,
}

/// When HostCon was started by `ssh` as its askpass helper: what it asks. `None` for a
/// normal start.
pub fn request() -> Option<Request> {
    let host = std::env::var(HOST_VARIABLE).ok()?;
    let mut args = std::env::args().skip(1);
    let prompt = args.next()?;
    if args.next().is_some() {
        return None;
    }
    #[cfg(windows)]
    let source = vec![std::env::var(PROFILE_VARIABLE).ok()?];
    #[cfg(target_os = "macos")]
    let source = vec![
        std::env::var(TOKEN_VARIABLE).ok()?,
        std::env::var(SOCKET_VARIABLE).ok()?,
    ];
    Some(Request {
        prompt,
        target: Target {
            host,
            user: std::env::var(USER_VARIABLE).ok(),
        },
        source,
    })
}

/// Answers `ssh` and returns the process exit code: 0 answered, 1 nothing to answer.
pub fn run(request: &Request) -> i32 {
    let answer = match classify(&request.prompt) {
        Prompt::Password if for_target(&request.prompt, &request.target) => password(request),
        Prompt::YesNo => Some(
            if confirm(&request.prompt) {
                "yes"
            } else {
                "no"
            }
            .to_owned(),
        ),
        Prompt::Password | Prompt::Other => None,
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
fn password(request: &Request) -> Option<String> {
    SystemVault.password(request.source.first()?).ok()
}

#[cfg(target_os = "macos")]
fn password(request: &Request) -> Option<String> {
    let [token, socket] = request.source.as_slice() else {
        return None;
    };
    server::ask(std::path::Path::new(socket), token, &request.prompt)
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

/// The tokens handed to `ssh`: each names a profile and a target, and is good for one
/// answer within `GRANT_LIFE`. Pure, so it is tested on every system.
#[cfg(any(target_os = "macos", test))]
mod grants {
    use std::collections::HashMap;
    use std::time::{Duration, Instant};

    use super::{Target, for_target};

    /// Long enough for a slow host and a host key question first; short enough that a token
    /// read from a forgotten process is no use.
    pub const GRANT_LIFE: Duration = Duration::from_secs(10 * 60);

    struct Grant {
        profile: String,
        target: Target,
        issued: Instant,
    }

    #[derive(Default)]
    pub struct Grants(HashMap<String, Grant>);

    impl Grants {
        pub fn issue(&mut self, token: String, profile: &str, target: &Target, now: Instant) {
            self.0
                .retain(|_, g| now.duration_since(g.issued) < GRANT_LIFE);
            self.0.insert(
                token,
                Grant {
                    profile: profile.to_owned(),
                    target: target.clone(),
                    issued: now,
                },
            );
        }

        /// The profile whose password answers `prompt`, if `token` is good and the prompt
        /// is for its target. A token is spent by any use, answered or not.
        pub fn take(&mut self, token: &str, prompt: &str, now: Instant) -> Option<String> {
            let grant = self.0.remove(token)?;
            (now.duration_since(grant.issued) < GRANT_LIFE && for_target(prompt, &grant.target))
                .then_some(grant.profile)
        }
    }
}

/// The main window's side on macOS: a socket of this user that answers a token with a
/// password, and the helper's side that asks it.
#[cfg(target_os = "macos")]
mod server {
    use std::io::{Read, Write};
    use std::os::unix::fs::PermissionsExt;
    use std::os::unix::net::{UnixListener, UnixStream};
    use std::path::{Path, PathBuf};
    use std::sync::{Arc, Mutex, OnceLock};
    use std::time::{Duration, Instant};

    use super::Target;
    use super::grants::Grants;
    use crate::secrets::{SystemVault, Vault};

    /// A request is a token and a prompt: a few hundred bytes.
    const MAX_REQUEST: u64 = 4096;
    /// How long a client may take to send its request.
    const READ_TIME: Duration = Duration::from_secs(2);
    /// How long the helper waits for the main window, which may be waiting for the user to
    /// allow the Keychain.
    const ANSWER_TIME: Duration = Duration::from_secs(120);

    struct Server {
        socket: PathBuf,
        grants: Arc<Mutex<Grants>>,
    }

    static SERVER: OnceLock<Option<Server>> = OnceLock::new();

    /// A new token for `profile` and `target`, and the socket to ask; `None` if the socket
    /// cannot be opened. The socket and its thread start on the first call.
    pub fn grant(profile: &str, target: &Target) -> Option<(String, String)> {
        let server = SERVER.get_or_init(start).as_ref()?;
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).ok()?;
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        server
            .grants
            .lock()
            .ok()?
            .issue(token.clone(), profile, target, Instant::now());
        Some((token, server.socket.to_string_lossy().into_owned()))
    }

    /// In the temporary folder of this user (`$TMPDIR`, which only they can open), readable
    /// and writable by them only. One thread waits on it: no work while nobody asks.
    fn start() -> Option<Server> {
        let socket =
            std::env::temp_dir().join(format!("hostcon-askpass-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&socket);
        let listener = UnixListener::bind(&socket).ok()?;
        std::fs::set_permissions(&socket, std::fs::Permissions::from_mode(0o600)).ok()?;
        let grants = Arc::new(Mutex::new(Grants::default()));
        let shared = Arc::clone(&grants);
        std::thread::Builder::new()
            .name("askpass".into())
            .spawn(move || {
                for stream in listener.incoming().flatten() {
                    answer(stream, &shared);
                }
            })
            .ok()?;
        Some(Server { socket, grants })
    }

    /// Reads `token\nprompt`, and writes the password or nothing.
    fn answer(mut stream: UnixStream, grants: &Mutex<Grants>) {
        if stream.set_read_timeout(Some(READ_TIME)).is_err() {
            return;
        }
        let mut request = String::new();
        if (&mut stream)
            .take(MAX_REQUEST)
            .read_to_string(&mut request)
            .is_err()
        {
            return;
        }
        let Some((token, prompt)) = request.split_once('\n') else {
            return;
        };
        let profile = grants
            .lock()
            .ok()
            .and_then(|mut g| g.take(token, prompt, Instant::now()));
        if let Some(password) = profile.and_then(|p| SystemVault.password(&p).ok()) {
            let _ = stream.write_all(password.as_bytes());
        }
    }

    /// The helper's side: the password for `prompt`, if the main window gives it.
    pub fn ask(socket: &Path, token: &str, prompt: &str) -> Option<String> {
        let mut stream = UnixStream::connect(socket).ok()?;
        stream.set_read_timeout(Some(ANSWER_TIME)).ok()?;
        stream
            .write_all(format!("{token}\n{prompt}").as_bytes())
            .ok()?;
        stream.shutdown(std::net::Shutdown::Write).ok()?;
        let mut password = String::new();
        stream.read_to_string(&mut password).ok()?;
        (!password.is_empty()).then_some(password)
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use super::grants::{GRANT_LIFE, Grants};
    use super::*;

    fn target(host: &str, user: Option<&str>) -> Target {
        Target {
            host: host.into(),
            user: user.map(Into::into),
        }
    }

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

    #[test]
    fn a_password_goes_only_to_the_host_and_user_of_the_connection() {
        let nas = target("NAS.lab.test", Some("root"));
        assert!(for_target("root@nas.lab.test's password: ", &nas));
        assert!(for_target("(root@nas.lab.test) Password: ", &nas));
        // A jump host, another user, a prompt chosen by a server, a passphrase.
        assert!(!for_target("root@jump.lab.test's password: ", &nas));
        assert!(!for_target("admin@nas.lab.test's password: ", &nas));
        assert!(!for_target("Password:", &nas));
        assert!(!for_target("(root@jump.lab.test) Password: ", &nas));
        assert!(!for_target("(root@nas.lab.test) Verification code: ", &nas));
        assert!(!for_target(
            "root@nas.lab.test's passphrase password: ",
            &nas
        ));
        assert!(!for_target("nas.lab.test's password: ", &nas));
    }

    #[test]
    fn users_with_a_domain_and_ipv6_addresses_are_recognised() {
        let windows = target("srv01", Some("mario@contoso.com"));
        assert!(for_target("mario@contoso.com@srv01's password: ", &windows));
        assert!(!for_target("mario@srv01's password: ", &windows));
        let v6 = target("[fe80::1]", None);
        assert!(for_target("pi@fe80::1's password: ", &v6));
        // Without a user of its own, OpenSSH chose it: any user of that host.
        assert!(for_target("io@fe80::1's password: ", &v6));
        assert!(!for_target("io@fe80::2's password: ", &v6));
    }

    #[test]
    fn a_token_answers_once_for_its_host_and_not_after_its_time() {
        let nas = target("nas.lab.test", Some("root"));
        let now = Instant::now();
        let mut grants = Grants::default();
        grants.issue("a".into(), "Root", &nas, now);
        assert_eq!(grants.take("b", "root@nas.lab.test's password:", now), None);
        assert_eq!(
            grants
                .take("a", "root@nas.lab.test's password:", now)
                .as_deref(),
            Some("Root")
        );
        assert_eq!(grants.take("a", "root@nas.lab.test's password:", now), None);

        // A wrong prompt spends the token too: no second guess.
        grants.issue("c".into(), "Root", &nas, now);
        assert_eq!(
            grants.take("c", "root@jump.lab.test's password:", now),
            None
        );
        assert_eq!(grants.take("c", "root@nas.lab.test's password:", now), None);

        grants.issue("d".into(), "Root", &nas, now);
        let late = now + GRANT_LIFE + Duration::from_secs(1);
        assert_eq!(
            grants.take("d", "root@nas.lab.test's password:", late),
            None
        );
    }
}

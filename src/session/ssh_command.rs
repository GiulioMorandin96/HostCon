//! Builds the arguments that open an SSH or Telnet host in a terminal: those of `ssh.exe` or
//! `telnet.exe`, and those of Windows Terminal around them. Pure: nothing is started here,
//! and no password is involved (OpenSSH asks for it in the terminal, or uses keys and the
//! agent; Telnet asks on the remote side).

use crate::model::Host;

/// A value that would change the meaning of the command line instead of being a value.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum BadValue {
    #[error("the address cannot start with '-' or contain spaces or control characters")]
    Address,
    #[error("the user cannot contain control characters")]
    User,
    #[error("the key path cannot contain control characters")]
    Key,
}

/// Arguments for `ssh.exe`: port, key and user when set, then the address after `--`, so
/// that nothing in it can be read as an option. With `saved_password` the password comes from
/// a profile: one try only, so a wrong saved password is not repeated against the account.
/// An address that cannot be taken for an option or split into two arguments.
fn checked_address(host: &Host) -> Result<&str, BadValue> {
    let address = host.address.trim();
    if address.is_empty()
        || address.starts_with('-')
        || address.chars().any(|c| c.is_whitespace() || c.is_control())
    {
        return Err(BadValue::Address);
    }
    Ok(address)
}

/// Arguments for `telnet.exe`: the address, then the port when it is not 23. The Windows
/// client has no `--`, so the address check is what keeps it from being read as an option.
pub fn telnet_args(host: &Host) -> Result<Vec<String>, BadValue> {
    let mut args = vec![checked_address(host)?.to_owned()];
    if let Some(port) = host.port.filter(|p| *p != host.protocol.default_port()) {
        args.push(port.to_string());
    }
    Ok(args)
}

pub fn ssh_args(
    host: &Host,
    user: Option<&str>,
    saved_password: bool,
) -> Result<Vec<String>, BadValue> {
    let address = checked_address(host)?;
    let mut args = Vec::new();
    if let Some(port) = host.port.filter(|p| *p != host.protocol.default_port()) {
        args.extend(["-p".to_owned(), port.to_string()]);
    }
    if let Some(key) = host
        .ssh
        .key
        .as_deref()
        .map(str::trim)
        .filter(|k| !k.is_empty())
    {
        if key.chars().any(char::is_control) {
            return Err(BadValue::Key);
        }
        args.extend(["-i".to_owned(), key.to_owned()]);
    }
    if let Some(user) = user.map(str::trim).filter(|u| !u.is_empty()) {
        if user.chars().any(char::is_control) {
            return Err(BadValue::User);
        }
        args.extend(["-l".to_owned(), user.to_owned()]);
    }
    if saved_password {
        args.extend(["-o".to_owned(), "NumberOfPasswordPrompts=1".to_owned()]);
    }
    args.extend(["--".to_owned(), address.to_owned()]);
    Ok(args)
}

/// Arguments for `wt.exe`: a new tab titled like the host, running `program` with `args`.
/// Windows Terminal splits its command line at `;`, so every `;` is escaped.
pub fn windows_terminal_args(title: &str, program: &str, args: &[String]) -> Vec<String> {
    let escape = |value: &str| value.replace(';', "\\;");
    let title: String = title.chars().filter(|c| !c.is_control()).collect();
    let mut all = vec![
        "new-tab".to_owned(),
        "--title".to_owned(),
        escape(&title),
        escape(program),
    ];
    all.extend(args.iter().map(|a| escape(a)));
    all
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Protocol;

    fn host() -> Host {
        Host::new("web 01", "web.example.test", Protocol::Ssh)
    }

    #[test]
    fn only_the_address_when_nothing_else_is_set() {
        assert_eq!(
            ssh_args(&host(), None, false).unwrap(),
            ["--", "web.example.test"]
        );
    }

    #[test]
    fn port_key_and_user_with_spaces_stay_single_arguments() {
        let mut host = host();
        host.port = Some(2222);
        host.ssh.key = Some(r" C:\Users\Giulio M\.ssh\id ed25519 ".into());
        let args = ssh_args(&host, Some("mario rossi"), false).unwrap();
        assert_eq!(
            args,
            [
                "-p",
                "2222",
                "-i",
                r"C:\Users\Giulio M\.ssh\id ed25519",
                "-l",
                "mario rossi",
                "--",
                "web.example.test"
            ]
        );
    }

    #[test]
    fn a_saved_password_gets_a_single_try() {
        assert_eq!(
            ssh_args(&host(), None, true).unwrap(),
            ["-o", "NumberOfPasswordPrompts=1", "--", "web.example.test"]
        );
    }

    #[test]
    fn the_default_port_is_not_written() {
        let mut host = host();
        host.port = Some(22);
        assert_eq!(ssh_args(&host, None, false).unwrap().len(), 2);
    }

    #[test]
    fn values_that_would_become_options_or_lines_are_refused() {
        for address in ["-oProxyCommand=calc", "web .test", "web\r\n.test", " "] {
            let mut host = host();
            host.address = address.into();
            assert_eq!(
                ssh_args(&host, None, false),
                Err(BadValue::Address),
                "{address:?}"
            );
        }
        assert_eq!(ssh_args(&host(), Some("a\nb"), false), Err(BadValue::User));
        let mut host = host();
        host.ssh.key = Some("k\0".into());
        assert_eq!(ssh_args(&host, None, false), Err(BadValue::Key));
    }

    #[test]
    fn telnet_gets_the_address_and_a_port_other_than_23() {
        let mut host = Host::new("sw", " sw.lab.test ", Protocol::Telnet);
        assert_eq!(telnet_args(&host).unwrap(), ["sw.lab.test"]);
        host.port = Some(23);
        assert_eq!(telnet_args(&host).unwrap(), ["sw.lab.test"]);
        host.port = Some(2323);
        assert_eq!(telnet_args(&host).unwrap(), ["sw.lab.test", "2323"]);
        host.address = "-f log.txt".into();
        assert_eq!(telnet_args(&host), Err(BadValue::Address));
    }

    #[test]
    fn a_user_starting_with_a_dash_is_only_a_value() {
        let args = ssh_args(&host(), Some("-oProxyCommand=calc"), false).unwrap();
        assert_eq!(args[..2], ["-l", "-oProxyCommand=calc"]);
        assert_eq!(args[2..], ["--", "web.example.test"]);
    }

    #[test]
    fn windows_terminal_gets_a_titled_tab_and_escaped_semicolons() {
        let ssh = vec![
            "-l".to_owned(),
            "a;b".to_owned(),
            "--".to_owned(),
            "h".to_owned(),
        ];
        assert_eq!(
            windows_terminal_args("web; 01\n", r"C:\Windows\System32\OpenSSH\ssh.exe", &ssh),
            [
                "new-tab",
                "--title",
                r"web\; 01",
                r"C:\Windows\System32\OpenSSH\ssh.exe",
                "-l",
                r"a\;b",
                "--",
                "h"
            ]
        );
    }
}

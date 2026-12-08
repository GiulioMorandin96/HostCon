//! Builds the text of a `.rdp` file for `mstsc.exe` (or Windows App on macOS) from a host and
//! its options.
//! Pure text: no file access, no Windows APIs, and never a password — `mstsc` takes the
//! password from the Windows credential store (`TERMSRV/<host>`), see `session`.

use crate::model::{Host, RdpOptions};

/// The `.rdp` file for `host`, signed in as `user` when a credential profile gives one.
/// Lines end with CRLF, as `mstsc` writes them.
pub fn rdp_file(host: &Host, user: Option<&str>) -> String {
    let options: &RdpOptions = &host.rdp;
    let mut lines: Vec<String> = Vec::new();
    let address = match host.port {
        Some(port) if port != host.protocol.default_port() => {
            format!("{}:{port}", clean(&host.address))
        }
        _ => clean(&host.address),
    };
    lines.push(format!("full address:s:{address}"));
    if let Some(user) = user.map(clean).filter(|u| !u.is_empty()) {
        lines.push(format!("username:s:{user}"));
    }
    // 2 = full screen, 1 = window.
    let screen = if options.windowed { 1 } else { 2 };
    lines.push(format!("screen mode id:i:{screen}"));
    lines.push(format!("use multimon:i:{}", u8::from(options.all_screens)));
    lines.push(format!(
        "redirectclipboard:i:{}",
        u8::from(options.clipboard)
    ));
    // Windows key combinations go to the remote session, also in a window: 1 = always remote.
    lines.push("keyboardhook:i:1".to_owned());
    // Only the size of the window changes with it, not the resolution of the session.
    lines.push("smart sizing:i:1".to_owned());
    lines.push("dynamic resolution:i:1".to_owned());
    // Credentials come from the credential store; mstsc asks only if they are missing.
    lines.push("prompt for credentials:i:0".to_owned());
    // 2 = warn on a certificate problem and let the user decide: never silently accepted.
    lines.push("authentication level:i:2".to_owned());
    lines.push("enablecredsspsupport:i:1".to_owned());
    match options
        .gateway
        .as_deref()
        .map(clean)
        .filter(|g| !g.is_empty())
    {
        Some(gateway) => {
            lines.push(format!("gatewayhostname:s:{gateway}"));
            // 1 = always use the gateway; credentials shared with the session.
            lines.push("gatewayusagemethod:i:1".to_owned());
            lines.push("gatewaycredentialssource:i:4".to_owned());
            lines.push("promptcredentialonce:i:1".to_owned());
        }
        None => lines.push("gatewayusagemethod:i:0".to_owned()),
    }
    let mut text = lines.join("\r\n");
    text.push_str("\r\n");
    text
}

/// A value cannot break out of its line: line breaks and control characters are dropped.
fn clean(value: &str) -> String {
    value.trim().chars().filter(|c| !c.is_control()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Protocol;

    fn host() -> Host {
        Host::new("srv", "srv-dc01.lab.test", Protocol::Rdp)
    }

    fn lines(text: &str) -> Vec<&str> {
        assert!(text.ends_with("\r\n"));
        text.split("\r\n").filter(|l| !l.is_empty()).collect()
    }

    #[test]
    fn defaults_full_screen_clipboard_and_no_gateway() {
        let text = rdp_file(&host(), Some(r"LAB\admin"));
        let lines = lines(&text);
        assert_eq!(lines[0], "full address:s:srv-dc01.lab.test");
        for expected in [
            r"username:s:LAB\admin",
            "screen mode id:i:2",
            "use multimon:i:0",
            "redirectclipboard:i:1",
            "keyboardhook:i:1",
            "prompt for credentials:i:0",
            "authentication level:i:2",
            "gatewayusagemethod:i:0",
        ] {
            assert!(lines.contains(&expected), "missing {expected}");
        }
        assert!(!text.contains("gatewayhostname"));
    }

    #[test]
    fn options_change_the_file() {
        let mut host = host();
        host.port = Some(3390);
        host.rdp.windowed = true;
        host.rdp.all_screens = true;
        host.rdp.clipboard = false;
        host.rdp.gateway = Some(" gw.lab.test ".into());
        let text = rdp_file(&host, None);
        let lines = lines(&text);
        assert_eq!(lines[0], "full address:s:srv-dc01.lab.test:3390");
        for expected in [
            "screen mode id:i:1",
            "use multimon:i:1",
            "redirectclipboard:i:0",
            "gatewayhostname:s:gw.lab.test",
            "gatewayusagemethod:i:1",
        ] {
            assert!(lines.contains(&expected), "missing {expected}");
        }
        assert!(!text.contains("username"));
    }

    #[test]
    fn the_default_port_is_not_written() {
        let mut host = host();
        host.port = Some(3389);
        assert!(rdp_file(&host, None).starts_with("full address:s:srv-dc01.lab.test\r\n"));
    }

    #[test]
    fn a_value_cannot_add_lines() {
        let mut host = host();
        host.address = "srv\r\nalternate shell:s:cmd.exe".into();
        let text = rdp_file(&host, Some("admin\npassword 51:b:00"));
        assert_eq!(text.matches("\r\n").count(), lines(&text).len());
        assert!(!text.lines().any(|l| l.starts_with("alternate shell")));
        assert!(!text.lines().any(|l| l.starts_with("password")));
    }

    #[test]
    fn never_holds_a_password() {
        let text = rdp_file(&host(), Some("admin")).to_lowercase();
        assert!(!text.contains("password"));
    }
}

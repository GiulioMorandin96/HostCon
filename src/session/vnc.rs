//! What opens a VNC host: which viewer program, and the one argument it gets. Pure: nothing
//! is started here and no file is touched (`exists` is passed in). No password ever: the
//! viewer asks for it. HostCon has no VNC engine of its own.

use std::path::{Path, PathBuf};

use crate::model::Host;
use crate::session::ssh_command::BadValue;

/// Viewers looked for when none is set, under `Program Files` and `Program Files (x86)`, in
/// this order. They all read `host::port` as "this TCP port" (one `:` would be a display
/// number). [DA VERIFICARE] with each viewer installed: only the documented syntax was
/// checked.
pub const KNOWN_VIEWERS: [&str; 5] = [
    r"TightVNC\tvnviewer.exe",
    r"TigerVNC\vncviewer.exe",
    r"RealVNC\VNC Viewer\vncviewer.exe",
    r"uvnc bvba\UltraVNC\vncviewer.exe",
    r"UltraVNC\vncviewer.exe",
];

/// The viewer to start: the one set in the settings, or the first known one found in
/// `program_dirs`. `None` when there is none.
pub fn find_viewer(
    configured: Option<&str>,
    program_dirs: &[PathBuf],
    exists: impl Fn(&Path) -> bool,
) -> Option<PathBuf> {
    if let Some(path) = configured.map(str::trim).filter(|p| !p.is_empty()) {
        return Some(PathBuf::from(path.trim_matches('"')));
    }
    KNOWN_VIEWERS
        .iter()
        .flat_map(|viewer| program_dirs.iter().map(move |dir| dir.join(viewer)))
        .find(|path| exists(path))
}

/// The argument for the viewer: `host::port`, IPv6 addresses in brackets.
pub fn vnc_target(host: &Host) -> Result<String, BadValue> {
    Ok(format!(
        "{}::{}",
        checked_address(host)?,
        host.effective_port()
    ))
}

/// The address for macOS: `vnc://host:port`, which `open` hands to Screen Sharing (or to the
/// app that took over `vnc://`). IPv6 addresses in brackets.
pub fn vnc_url(host: &Host) -> Result<String, BadValue> {
    Ok(format!(
        "vnc://{}:{}",
        checked_address(host)?,
        host.effective_port()
    ))
}

/// The address, in brackets when it is IPv6. It cannot be taken for an option or a path,
/// nor split into two arguments.
fn checked_address(host: &Host) -> Result<String, BadValue> {
    let address = host.address.trim();
    if address.is_empty()
        || address.starts_with(['-', '/'])
        || address
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || matches!(c, '@' | '?' | '#'))
    {
        return Err(BadValue::Address);
    }
    Ok(if address.contains(':') {
        format!("[{address}]")
    } else {
        address.to_owned()
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Protocol;

    #[test]
    fn the_target_names_the_port_with_two_colons() {
        let mut host = Host::new("pc", " pc.lab.test ", Protocol::Vnc);
        assert_eq!(vnc_target(&host).unwrap(), "pc.lab.test::5900");
        host.port = Some(5901);
        assert_eq!(vnc_target(&host).unwrap(), "pc.lab.test::5901");
        host.address = "fe80::1".into();
        assert_eq!(vnc_target(&host).unwrap(), "[fe80::1]::5901");
    }

    #[test]
    fn the_url_for_macos_names_the_port_with_one_colon() {
        let mut host = Host::new("pc", " pc.lab.test ", Protocol::Vnc);
        assert_eq!(vnc_url(&host).unwrap(), "vnc://pc.lab.test:5900");
        host.address = "fe80::1".into();
        host.port = Some(5901);
        assert_eq!(vnc_url(&host).unwrap(), "vnc://[fe80::1]:5901");
        host.address = "user@pc".into();
        assert_eq!(vnc_url(&host), Err(BadValue::Address));
    }

    #[test]
    fn options_and_split_values_are_refused() {
        for address in ["-config x", "/password=x", "a b", " ", "x@evil", "h?a=1"] {
            let host = Host::new("pc", address, Protocol::Vnc);
            assert_eq!(vnc_target(&host), Err(BadValue::Address), "{address:?}");
        }
    }

    #[test]
    #[cfg(windows)]
    fn the_configured_viewer_wins_then_the_first_known_one_found() {
        let dirs = [
            PathBuf::from(r"C:\Program Files"),
            PathBuf::from(r"C:\Program Files (x86)"),
        ];
        let tiger = PathBuf::from(r"C:\Program Files (x86)\TigerVNC\vncviewer.exe");
        let found = find_viewer(None, &dirs, |p| p == tiger);
        assert_eq!(found, Some(tiger.clone()));
        assert_eq!(
            find_viewer(Some(r#" "D:\vnc\viewer.exe" "#), &dirs, |_| true),
            Some(PathBuf::from(r"D:\vnc\viewer.exe"))
        );
        assert_eq!(find_viewer(Some("  "), &dirs, |_| false), None);
    }
}

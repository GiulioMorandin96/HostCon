//! Reads a `.rdp` file (as saved by Remote Desktop Connection, often in UTF-16): address and
//! port, gateway, window or full screen, every monitor, clipboard. The user name is noted but
//! not imported (a `.rdp` file has no password HostCon can read: `password 51` is tied to the
//! Windows account that saved it). Pure: the bytes come in, a planned host goes out.

use super::{ImportError, PlannedHost};
use crate::model::{Host, Protocol};

/// The text of a `.rdp` file, whatever its encoding (UTF-16 with or without a mark, UTF-8).
fn decode(bytes: &[u8]) -> String {
    let utf16 = |little: bool, data: &[u8]| {
        let units: Vec<u16> = data
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| {
                if little {
                    u16::from_le_bytes(*pair)
                } else {
                    u16::from_be_bytes(*pair)
                }
            })
            .collect();
        String::from_utf16_lossy(&units)
    };
    match bytes {
        [0xFF, 0xFE, rest @ ..] => utf16(true, rest),
        [0xFE, 0xFF, rest @ ..] => utf16(false, rest),
        [0xEF, 0xBB, 0xBF, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        // ASCII text in UTF-16 without a mark: every second byte is zero.
        [_, 0, ..] => utf16(true, bytes),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}

/// `host`, `host:port`, `[v6]` or `[v6]:port`.
fn address_and_port(full: &str) -> (String, Option<u16>) {
    if let Some(rest) = full.strip_prefix('[')
        && let Some((address, after)) = rest.split_once(']')
    {
        let port = after.strip_prefix(':').and_then(|p| p.parse().ok());
        return (address.to_owned(), port);
    }
    match full.split_once(':') {
        Some((address, port)) if !port.contains(':') => (address.to_owned(), port.parse().ok()),
        _ => (full.to_owned(), None),
    }
}

pub fn parse(name: &str, bytes: &[u8]) -> Result<PlannedHost, ImportError> {
    let text = decode(bytes);
    let mut address = String::new();
    let mut port = None;
    let mut server_port = None;
    let mut user = String::new();
    let mut gateway = String::new();
    let mut gateway_usage = None;
    let mut windowed = false;
    let mut all_screens = false;
    let mut clipboard = true;
    for line in text.lines() {
        let mut parts = line.trim().splitn(3, ':');
        let (Some(key), Some(_), Some(value)) = (parts.next(), parts.next(), parts.next()) else {
            continue;
        };
        let value = value.trim();
        match key.trim().to_lowercase().as_str() {
            "full address" => (address, port) = address_and_port(value),
            "server port" => server_port = value.parse::<u16>().ok(),
            "username" => user = value.to_owned(),
            "gateway hostname" => gateway = value.to_owned(),
            "gateway usage method" => gateway_usage = value.parse::<u8>().ok(),
            "screen mode id" => windowed = value == "1",
            "use multimon" => all_screens = value == "1",
            "redirectclipboard" => clipboard = value != "0",
            _ => {}
        }
    }
    if address.is_empty() {
        return Err(ImportError::NotRdp {
            file: format!("{name}.rdp"),
        });
    }
    let mut host = Host::new(name, address, Protocol::Rdp);
    host.port = port
        .or(server_port)
        .filter(|p| *p != 0 && *p != Protocol::Rdp.default_port());
    host.rdp.windowed = windowed;
    host.rdp.all_screens = all_screens;
    host.rdp.clipboard = clipboard;
    // 0 and 4: no gateway.
    if !gateway.is_empty() && !matches!(gateway_usage, Some(0 | 4)) {
        host.rdp.gateway = Some(gateway);
    }
    Ok(PlannedHost {
        host,
        folder: None,
        login: None,
        user_without_password: !user.is_empty(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "screen mode id:i:1\r\nuse multimon:i:0\r\n\
        full address:s:srv-dc01.lab.test:3390\r\nusername:s:LAB\\admin\r\n\
        redirectclipboard:i:0\r\ngateway hostname:s:gw.lab.test\r\ngateway usage method:i:1\r\n\
        password 51:b:01000000D08C9DDF\r\n";

    fn utf16(text: &str) -> Vec<u8> {
        let mut bytes = vec![0xFF, 0xFE];
        for unit in text.encode_utf16() {
            bytes.extend(unit.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn a_file_saved_by_remote_desktop_is_read() {
        let planned = parse("Server DC", &utf16(SAMPLE)).unwrap();
        let host = &planned.host;
        assert_eq!(
            (host.name.as_str(), host.address.as_str(), host.port),
            ("Server DC", "srv-dc01.lab.test", Some(3390))
        );
        assert!(host.rdp.windowed && !host.rdp.all_screens && !host.rdp.clipboard);
        assert_eq!(host.rdp.gateway.as_deref(), Some("gw.lab.test"));
        // The user is there, the password is not: no profile.
        assert!(planned.login.is_none() && planned.user_without_password);
    }

    #[test]
    fn utf8_ipv6_and_the_default_port() {
        let planned = parse(
            "v6",
            b"full address:s:[fe80::1]:3389\ngateway hostname:s:gw\ngateway usage method:i:4\n",
        )
        .unwrap();
        assert_eq!(planned.host.address, "fe80::1");
        assert_eq!(planned.host.port, None);
        assert_eq!(planned.host.rdp.gateway, None);
        assert!(!planned.user_without_password);
        let plain = parse("a", b"full address:s:10.0.0.5\nserver port:i:3391\n").unwrap();
        assert_eq!(
            (plain.host.address.as_str(), plain.host.port),
            ("10.0.0.5", Some(3391))
        );
    }

    #[test]
    fn a_file_without_address_is_refused() {
        assert!(matches!(
            parse("vuoto", b"screen mode id:i:2\n"),
            Err(ImportError::NotRdp { .. })
        ));
    }
}

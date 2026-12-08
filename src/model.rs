//! The catalog of saved connections: folders, hosts, favorites and simple inheritance.
//! Pure data and rules: no UI, no Windows APIs, no file access, and no secrets — a host
//! only names a credential profile, the password lives in the Windows credential store.

use std::collections::HashSet;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Version of the on-disk format written by this build.
pub const FORMAT_VERSION: u32 = 1;

pub type Id = u32;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Protocol {
    Rdp,
    Ssh,
    /// An administration page, opened in the system browser.
    Web,
    /// A Telnet session in a terminal, through the Windows Telnet client.
    Telnet,
    /// A remote desktop over VNC, in a viewer installed apart (TightVNC, TigerVNC…).
    Vnc,
}

impl Protocol {
    /// Every protocol, in the order the interface lists them.
    pub const ALL: [Protocol; 5] = [
        Protocol::Rdp,
        Protocol::Ssh,
        Protocol::Telnet,
        Protocol::Vnc,
        Protocol::Web,
    ];

    /// For `Web` the HTTPS port: see `Host::default_port` for plain HTTP.
    pub fn default_port(self) -> u16 {
        match self {
            Protocol::Rdp => 3389,
            Protocol::Ssh => 22,
            Protocol::Web => 443,
            Protocol::Telnet => 23,
            Protocol::Vnc => 5900,
        }
    }

    /// Whether a credential profile means anything for the protocol. A web page signs in
    /// through the browser; the Telnet client and the VNC viewers cannot be handed a
    /// password (the VNC viewer asks for it).
    pub fn uses_profile(self) -> bool {
        matches!(self, Protocol::Rdp | Protocol::Ssh)
    }

    /// Whether the session runs in a terminal (a tab, or Windows Terminal outside).
    pub fn is_terminal(self) -> bool {
        matches!(self, Protocol::Ssh | Protocol::Telnet)
    }
}

/// Port of plain HTTP, the default of a web host that does not use HTTPS.
pub const HTTP_PORT: u16 = 80;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Folder {
    pub id: Id,
    pub name: String,
    /// Containing folder; `None` for a top-level folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<Id>,
    /// Name of the credential profile inherited by the hosts below.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
    /// Small picture shown before the name; `None` for none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub icon: Option<FolderIcon>,
    /// The icon in colour (Windows' own emoji) instead of black and white.
    #[serde(default, skip_serializing_if = "is_false")]
    pub icon_color: bool,
}

/// The pictures a folder can wear, to tell folders apart at a glance. A short fixed list:
/// the file stores the word, the interface decides how to draw it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum FolderIcon {
    Windows,
    Linux,
    Ssh,
    Server,
    Network,
    Web,
    Cloud,
    Database,
    Security,
    Office,
    Home,
    Star,
}

impl FolderIcon {
    /// Every icon, in the order the folder dialog lists them.
    pub const ALL: [FolderIcon; 12] = [
        FolderIcon::Windows,
        FolderIcon::Linux,
        FolderIcon::Ssh,
        FolderIcon::Server,
        FolderIcon::Network,
        FolderIcon::Web,
        FolderIcon::Cloud,
        FolderIcon::Database,
        FolderIcon::Security,
        FolderIcon::Office,
        FolderIcon::Home,
        FolderIcon::Star,
    ];
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Host {
    pub id: Id,
    pub name: String,
    pub address: String,
    pub protocol: Protocol,
    /// `None` means the default port of the protocol.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub port: Option<u16>,
    /// Containing folder; `None` for a top-level host.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub folder: Option<Id>,
    /// Name of the credential profile; `None` inherits from the folders above.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub credential: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub favorite: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub notes: String,
    /// Only used by RDP hosts. Absent in the file when every option is the default.
    #[serde(default, skip_serializing_if = "RdpOptions::is_default")]
    pub rdp: RdpOptions,
    /// Only used by SSH hosts. Absent in the file when empty.
    #[serde(default, skip_serializing_if = "SshOptions::is_default")]
    pub ssh: SshOptions,
    /// Only used by web hosts. Absent in the file when empty.
    #[serde(default, skip_serializing_if = "WebOptions::is_default")]
    pub web: WebOptions,
}

/// The parts of a web address besides host and port. Never a user or a password: the
/// browser keeps those.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct WebOptions {
    /// Plain HTTP instead of HTTPS.
    #[serde(skip_serializing_if = "is_false")]
    pub http: bool,
    /// What follows the host, e.g. `/admin/`; `None` for the start page.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

impl WebOptions {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// SSH settings that `~/.ssh/config` cannot know per HostCon host. Everything else (agent,
/// jumps, known hosts) stays with OpenSSH.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SshOptions {
    /// Remote user; `None` takes the user of the credential profile, then OpenSSH's choice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// Private key file, e.g. `C:\Users\me\.ssh\id_ed25519`; `None` lets OpenSSH choose.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

impl SshOptions {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// The few RDP options worth choosing per host; everything else is left to `mstsc`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RdpOptions {
    /// In a window instead of full screen (the default).
    #[serde(skip_serializing_if = "is_false")]
    pub windowed: bool,
    /// Full screen across every monitor.
    #[serde(skip_serializing_if = "is_false")]
    pub all_screens: bool,
    /// Copy and paste between this PC and the remote one.
    #[serde(skip_serializing_if = "is_true")]
    pub clipboard: bool,
    /// Remote Desktop Gateway, e.g. `gw.example.com`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gateway: Option<String>,
    /// When the host has a profile, remove credentials that Windows already keeps for it
    /// (e.g. saved by `mstsc`) so that the profile is used. Off unless the user chooses it.
    #[serde(skip_serializing_if = "is_false")]
    pub replace_saved: bool,
}

impl Default for RdpOptions {
    fn default() -> Self {
        Self {
            windowed: false,
            all_screens: false,
            clipboard: true,
            gateway: None,
            replace_saved: false,
        }
    }
}

impl RdpOptions {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// `None` for a missing or blank value, the trimmed text otherwise.
fn trimmed(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

fn is_false(value: &bool) -> bool {
    !*value
}

fn is_true(value: &bool) -> bool {
    *value
}

impl Host {
    /// A host not yet in a catalog: `Catalog::add_host` assigns its id.
    pub fn new(name: impl Into<String>, address: impl Into<String>, protocol: Protocol) -> Self {
        Self {
            id: 0,
            name: name.into(),
            address: address.into(),
            protocol,
            port: None,
            folder: None,
            credential: None,
            favorite: false,
            notes: String::new(),
            rdp: RdpOptions::default(),
            ssh: SshOptions::default(),
            web: WebOptions::default(),
        }
    }

    /// The default port of the protocol; 80 for a web host on plain HTTP.
    pub fn default_port(&self) -> u16 {
        if self.protocol == Protocol::Web && self.web.http {
            HTTP_PORT
        } else {
            self.protocol.default_port()
        }
    }

    pub fn effective_port(&self) -> u16 {
        self.port.unwrap_or_else(|| self.default_port())
    }

    /// The page a web host opens, e.g. `https://nas.lab.test:5001/admin/`. The port is
    /// written only when it is not the default one of the scheme.
    pub fn web_url(&self) -> String {
        let scheme = if self.web.http { "http" } else { "https" };
        let address = if self.address.contains(':') && !self.address.starts_with('[') {
            format!("[{}]", self.address)
        } else {
            self.address.clone()
        };
        let port = match self.port {
            Some(port) if port != self.default_port() => format!(":{port}"),
            _ => String::new(),
        };
        let path = self.web.path.as_deref().unwrap_or("/");
        format!("{scheme}://{address}{port}{}", encode_unsafe(path))
    }
}

/// Percent-encodes what has no place in a URL as typed (spaces, quotes, control characters),
/// so that the address reaches the browser in one piece.
fn encode_unsafe(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if c.is_control() || c.is_whitespace() || matches!(c, '"' | '<' | '>' | '`') {
            let mut buf = [0; 4];
            for byte in c.encode_utf8(&mut buf).bytes() {
                out.push_str(&format!("%{byte:02X}"));
            }
        } else {
            out.push(c);
        }
    }
    out
}

/// A web address split into the fields of a host: `https://admin:pw@nas:5001/ui` gives
/// `nas`, port 5001, path `/ui`. The user and password are dropped, never kept.
#[derive(Debug, PartialEq, Eq)]
struct WebAddress {
    http: Option<bool>,
    address: String,
    port: Option<u16>,
    path: Option<String>,
}

fn split_web_address(text: &str) -> Result<WebAddress, ModelError> {
    let (http, rest) = match text.split_once("://") {
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("http") => (Some(true), rest),
        Some((scheme, rest)) if scheme.eq_ignore_ascii_case("https") => (Some(false), rest),
        Some(_) => return Err(ModelError::BadWebAddress),
        None => (None, text),
    };
    let (authority, path) = match rest.find(['/', '?', '#']) {
        Some(at) => (&rest[..at], Some(&rest[at..])),
        None => (rest, None),
    };
    // Whatever comes before `@` is a user and maybe a password: never stored.
    let authority = authority.rsplit_once('@').map_or(authority, |(_, a)| a);
    let port = |p: &str| {
        p.parse::<u16>()
            .ok()
            .filter(|p| *p != 0)
            .ok_or(ModelError::BadWebAddress)
    };
    let (address, port) = if let Some(v6) = authority.strip_prefix('[') {
        let (address, after) = v6.split_once(']').ok_or(ModelError::BadWebAddress)?;
        match after.strip_prefix(':') {
            Some(p) => (address, Some(port(p)?)),
            None if after.is_empty() => (address, None),
            None => return Err(ModelError::BadWebAddress),
        }
    } else {
        match authority.split_once(':') {
            Some((address, p)) if !p.contains(':') => (address, Some(port(p)?)),
            // No port, or a bare IPv6 address.
            _ => (authority, None),
        }
    };
    Ok(WebAddress {
        http,
        address: address.to_owned(),
        port,
        path: path.map(str::to_owned),
    })
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum ModelError {
    #[error("folder {0} does not exist")]
    UnknownFolder(Id),
    #[error("host {0} does not exist")]
    UnknownHost(Id),
    #[error("a folder cannot be moved inside itself or one of its subfolders")]
    FolderCycle,
    #[error("the name is empty")]
    EmptyName,
    #[error("the address is empty")]
    EmptyAddress,
    #[error("id {0} is used more than once")]
    DuplicateId(Id),
    #[error("the web address is not valid")]
    BadWebAddress,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Catalog {
    version: u32,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    folders: Vec<Folder>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hosts: Vec<Host>,
}

impl Default for Catalog {
    fn default() -> Self {
        Self {
            version: FORMAT_VERSION,
            folders: Vec::new(),
            hosts: Vec::new(),
        }
    }
}

impl Catalog {
    pub fn version(&self) -> u32 {
        self.version
    }

    pub fn folders(&self) -> &[Folder] {
        &self.folders
    }

    pub fn hosts(&self) -> &[Host] {
        &self.hosts
    }

    pub fn folder(&self, id: Id) -> Option<&Folder> {
        self.folders.iter().find(|f| f.id == id)
    }

    pub fn host(&self, id: Id) -> Option<&Host> {
        self.hosts.iter().find(|h| h.id == id)
    }

    /// Folders directly inside `parent` (`None` = top level), in saved order.
    pub fn folders_in(&self, parent: Option<Id>) -> impl Iterator<Item = &Folder> {
        self.folders.iter().filter(move |f| f.parent == parent)
    }

    /// Hosts directly inside `folder` (`None` = top level), in saved order.
    pub fn hosts_in(&self, folder: Option<Id>) -> impl Iterator<Item = &Host> {
        self.hosts.iter().filter(move |h| h.folder == folder)
    }

    pub fn favorites(&self) -> impl Iterator<Item = &Host> {
        self.hosts.iter().filter(|h| h.favorite)
    }

    /// The credential profile a host uses: its own, or the nearest one set on a folder above.
    /// None for a protocol that takes no profile (web, Telnet).
    pub fn effective_credential(&self, host: Id) -> Option<&str> {
        let host = self.host(host).filter(|h| h.protocol.uses_profile())?;
        if let Some(own) = host.credential.as_deref() {
            return Some(own);
        }
        let mut current = host.folder;
        // Bounded walk: even a corrupted parent chain cannot loop forever.
        for _ in 0..=self.folders.len() {
            let folder = self.folder(current?)?;
            if let Some(inherited) = folder.credential.as_deref() {
                return Some(inherited);
            }
            current = folder.parent;
        }
        None
    }

    pub fn add_folder(
        &mut self,
        name: impl Into<String>,
        parent: Option<Id>,
    ) -> Result<Id, ModelError> {
        let name = clean_name(name.into())?;
        self.require_folder(parent)?;
        let id = self.next_id();
        self.folders.push(Folder {
            id,
            name,
            parent,
            credential: None,
            icon: None,
            icon_color: false,
        });
        Ok(id)
    }

    /// Adds a host; its `id` field is ignored and a new one is assigned and returned.
    pub fn add_host(&mut self, mut host: Host) -> Result<Id, ModelError> {
        self.check_host(&mut host)?;
        host.id = self.next_id();
        let id = host.id;
        self.hosts.push(host);
        Ok(id)
    }

    /// Replaces the host that has the same id.
    pub fn update_host(&mut self, mut host: Host) -> Result<(), ModelError> {
        self.check_host(&mut host)?;
        let slot = self
            .hosts
            .iter_mut()
            .find(|h| h.id == host.id)
            .ok_or(ModelError::UnknownHost(host.id))?;
        *slot = host;
        Ok(())
    }

    pub fn remove_host(&mut self, id: Id) -> Result<Host, ModelError> {
        let index = self
            .hosts
            .iter()
            .position(|h| h.id == id)
            .ok_or(ModelError::UnknownHost(id))?;
        Ok(self.hosts.remove(index))
    }

    pub fn move_host(&mut self, id: Id, folder: Option<Id>) -> Result<(), ModelError> {
        self.require_folder(folder)?;
        self.host_mut(id)?.folder = folder;
        Ok(())
    }

    pub fn rename_folder(&mut self, id: Id, name: impl Into<String>) -> Result<(), ModelError> {
        let name = clean_name(name.into())?;
        self.folder_mut(id)?.name = name;
        Ok(())
    }

    pub fn set_folder_credential(
        &mut self,
        id: Id,
        credential: Option<String>,
    ) -> Result<(), ModelError> {
        self.folder_mut(id)?.credential = credential.filter(|c| !c.trim().is_empty());
        Ok(())
    }

    /// `color` is kept only with an icon.
    pub fn set_folder_icon(
        &mut self,
        id: Id,
        icon: Option<FolderIcon>,
        color: bool,
    ) -> Result<(), ModelError> {
        let folder = self.folder_mut(id)?;
        folder.icon = icon;
        folder.icon_color = color && icon.is_some();
        Ok(())
    }

    /// How many folders and hosts name this credential profile themselves (not by inheritance).
    pub fn credential_users(&self, profile: &str) -> (usize, usize) {
        let names = |c: &Option<String>| c.as_deref().is_some_and(|c| same_profile(c, profile));
        (
            self.folders.iter().filter(|f| names(&f.credential)).count(),
            self.hosts.iter().filter(|h| names(&h.credential)).count(),
        )
    }

    /// Points every folder and host that names `old` to `new` (`None` clears it).
    /// Returns whether anything changed.
    pub fn replace_credential(&mut self, old: &str, new: Option<&str>) -> bool {
        let slots = self
            .folders
            .iter_mut()
            .map(|f| &mut f.credential)
            .chain(self.hosts.iter_mut().map(|h| &mut h.credential));
        let mut changed = false;
        for slot in slots {
            if slot.as_deref().is_some_and(|c| same_profile(c, old)) && slot.as_deref() != new {
                *slot = new.map(str::to_owned);
                changed = true;
            }
        }
        changed
    }

    pub fn move_folder(&mut self, id: Id, parent: Option<Id>) -> Result<(), ModelError> {
        self.require_folder(Some(id))?;
        self.require_folder(parent)?;
        if let Some(parent) = parent
            && self.subtree(id).contains(&parent)
        {
            return Err(ModelError::FolderCycle);
        }
        self.folder_mut(id)?.parent = parent;
        Ok(())
    }

    /// Removes a folder with everything inside it. Returns how many folders and hosts went.
    pub fn remove_folder(&mut self, id: Id) -> Result<(usize, usize), ModelError> {
        self.require_folder(Some(id))?;
        let doomed = self.subtree(id);
        let (folders, hosts) = (self.folders.len(), self.hosts.len());
        self.folders.retain(|f| !doomed.contains(&f.id));
        self.hosts
            .retain(|h| h.folder.is_none_or(|f| !doomed.contains(&f)));
        Ok((folders - self.folders.len(), hosts - self.hosts.len()))
    }

    /// Checks the invariants a file read from disk may break.
    pub fn validate(&self) -> Result<(), ModelError> {
        let mut ids = HashSet::new();
        for id in self
            .folders
            .iter()
            .map(|f| f.id)
            .chain(self.hosts.iter().map(|h| h.id))
        {
            if !ids.insert(id) {
                return Err(ModelError::DuplicateId(id));
            }
        }
        for folder in &self.folders {
            self.require_folder(folder.parent)?;
            let mut current = folder.parent;
            let mut steps = 0;
            while let Some(parent) = current {
                steps += 1;
                if parent == folder.id || steps > self.folders.len() {
                    return Err(ModelError::FolderCycle);
                }
                current = self.folder(parent).and_then(|f| f.parent);
            }
        }
        for host in &self.hosts {
            self.require_folder(host.folder)?;
        }
        Ok(())
    }

    fn check_host(&self, host: &mut Host) -> Result<(), ModelError> {
        host.name = clean_name(std::mem::take(&mut host.name))?;
        host.address = host.address.trim().to_owned();
        if host.address.is_empty() {
            return Err(ModelError::EmptyAddress);
        }
        host.credential = host
            .credential
            .take()
            .filter(|c| !c.trim().is_empty() && host.protocol.uses_profile());
        host.rdp.gateway = host
            .rdp
            .gateway
            .take()
            .map(|g| g.trim().to_owned())
            .filter(|g| !g.is_empty());
        host.ssh.user = trimmed(host.ssh.user.take());
        host.ssh.key = trimmed(host.ssh.key.take());
        if host.protocol == Protocol::Web {
            check_web(host)?;
        } else {
            host.web = WebOptions::default();
        }
        self.require_folder(host.folder)
    }

    fn require_folder(&self, id: Option<Id>) -> Result<(), ModelError> {
        match id {
            Some(id) if self.folder(id).is_none() => Err(ModelError::UnknownFolder(id)),
            _ => Ok(()),
        }
    }

    fn folder_mut(&mut self, id: Id) -> Result<&mut Folder, ModelError> {
        self.folders
            .iter_mut()
            .find(|f| f.id == id)
            .ok_or(ModelError::UnknownFolder(id))
    }

    fn host_mut(&mut self, id: Id) -> Result<&mut Host, ModelError> {
        self.hosts
            .iter_mut()
            .find(|h| h.id == id)
            .ok_or(ModelError::UnknownHost(id))
    }

    /// `root` and every folder below it.
    pub fn subtree(&self, root: Id) -> HashSet<Id> {
        let mut found = HashSet::from([root]);
        loop {
            let before = found.len();
            for folder in &self.folders {
                if folder.parent.is_some_and(|p| found.contains(&p)) {
                    found.insert(folder.id);
                }
            }
            if found.len() == before {
                return found;
            }
        }
    }

    /// A copy with only the hosts in `hosts` and the folders in `folders`, plus every folder
    /// above one of them, so that the tree and the inherited profiles stay as they are. Ids
    /// and order are kept.
    pub fn subset(&self, folders: &HashSet<Id>, hosts: &HashSet<Id>) -> Catalog {
        let mut keep: HashSet<Id> = HashSet::new();
        let starts = self
            .hosts
            .iter()
            .filter(|h| hosts.contains(&h.id))
            .map(|h| h.folder)
            .chain(folders.iter().map(|f| Some(*f)));
        for start in starts {
            let mut current = start;
            // Bounded walk: even a corrupted parent chain cannot loop forever.
            for _ in 0..=self.folders.len() {
                let Some(folder) = current.and_then(|id| self.folder(id)) else {
                    break;
                };
                if !keep.insert(folder.id) {
                    break;
                }
                current = folder.parent;
            }
        }
        Catalog {
            version: self.version,
            folders: self
                .folders
                .iter()
                .filter(|f| keep.contains(&f.id))
                .cloned()
                .collect(),
            hosts: self
                .hosts
                .iter()
                .filter(|h| hosts.contains(&h.id))
                .cloned()
                .collect(),
        }
    }

    fn next_id(&self) -> Id {
        let folders = self.folders.iter().map(|f| f.id);
        let hosts = self.hosts.iter().map(|h| h.id);
        folders.chain(hosts).max().unwrap_or(0) + 1
    }
}

/// Takes a pasted address apart (`https://nas:5001/ui` → address, port, path) and tidies
/// the path. A scheme, port or path written in the address wins over the fields.
fn check_web(host: &mut Host) -> Result<(), ModelError> {
    let parts = split_web_address(&host.address)?;
    if parts.address.is_empty() {
        return Err(ModelError::EmptyAddress);
    }
    host.address = parts.address;
    if let Some(http) = parts.http {
        host.web.http = http;
    }
    if parts.port.is_some() {
        host.port = parts.port;
    }
    if parts.path.is_some() {
        host.web.path = parts.path;
    }
    host.web.path = trimmed(host.web.path.take())
        .map(|p| {
            if p.starts_with(['/', '?', '#']) {
                p
            } else {
                format!("/{p}")
            }
        })
        .filter(|p| p != "/");
    // The default port of the scheme is the same as none.
    if host.port == Some(host.default_port()) {
        host.port = None;
    }
    Ok(())
}

/// Profile names compare without case, like targets in the Windows credential store.
fn same_profile(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn clean_name(name: String) -> Result<String, ModelError> {
    let name = name.trim();
    if name.is_empty() {
        Err(ModelError::EmptyName)
    } else {
        Ok(name.to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> (Catalog, Id, Id, Id) {
        let mut catalog = Catalog::default();
        let clients = catalog.add_folder("Clienti", None).unwrap();
        let rossi = catalog.add_folder("Rossi", Some(clients)).unwrap();
        let mut dc = Host::new("srv-dc01", "10.0.0.5", Protocol::Rdp);
        dc.folder = Some(rossi);
        let dc = catalog.add_host(dc).unwrap();
        (catalog, clients, rossi, dc)
    }

    #[test]
    fn ids_are_unique_across_folders_and_hosts() {
        let (catalog, clients, rossi, dc) = sample();
        assert_eq!([clients, rossi, dc], [1, 2, 3]);
        assert_eq!(catalog.validate(), Ok(()));
    }

    #[test]
    fn a_subset_keeps_the_folders_above_what_it_holds() {
        let (mut catalog, clients, rossi, dc) = sample();
        let other = catalog.add_folder("Altro", None).unwrap();
        let loose = catalog
            .add_host(Host::new("loose", "10.0.0.9", Protocol::Ssh))
            .unwrap();
        let part = catalog.subset(&HashSet::new(), &HashSet::from([dc]));
        assert_eq!(
            part.folders().iter().map(|f| f.id).collect::<Vec<_>>(),
            [clients, rossi]
        );
        assert_eq!(part.hosts().iter().map(|h| h.id).collect::<Vec<_>>(), [dc]);
        assert_eq!(part.validate(), Ok(()));
        // An empty folder chosen on its own goes too; what is not chosen does not.
        let part = catalog.subset(&HashSet::from([other]), &HashSet::new());
        assert_eq!(part.folders().len(), 1);
        assert!(part.hosts().is_empty());
        let all_ids = catalog.folders().iter().map(|f| f.id).collect();
        let all_hosts = HashSet::from([dc, loose]);
        assert_eq!(catalog.subset(&all_ids, &all_hosts), catalog);
    }

    #[test]
    fn port_falls_back_to_the_protocol_default() {
        let mut host = Host::new("a", "b", Protocol::Ssh);
        assert_eq!(host.effective_port(), 22);
        host.port = Some(2222);
        assert_eq!(host.effective_port(), 2222);
        assert_eq!(Host::new("a", "b", Protocol::Rdp).effective_port(), 3389);
    }

    #[test]
    fn a_web_host_defaults_to_https_and_plain_http_to_port_80() {
        let mut host = Host::new("nas", "nas.lab.test", Protocol::Web);
        assert_eq!(host.effective_port(), 443);
        assert_eq!(host.web_url(), "https://nas.lab.test/");
        host.web.http = true;
        assert_eq!(host.effective_port(), 80);
        assert_eq!(host.web_url(), "http://nas.lab.test/");
        host.port = Some(8080);
        host.web.path = Some("/admin page/".into());
        assert_eq!(host.web_url(), "http://nas.lab.test:8080/admin%20page/");
    }

    #[test]
    fn a_web_url_brackets_ipv6_addresses() {
        let mut host = Host::new("fw", "fe80::1", Protocol::Web);
        host.port = Some(8443);
        assert_eq!(host.web_url(), "https://[fe80::1]:8443/");
    }

    #[test]
    fn a_pasted_web_address_is_split_and_loses_its_credentials() {
        let mut catalog = Catalog::default();
        let host = Host::new(
            "nas",
            " http://admin:segreto@nas.lab.test:5001/ui?x=1 ",
            Protocol::Web,
        );
        let id = catalog.add_host(host).unwrap();
        let host = catalog.host(id).unwrap();
        assert_eq!(host.address, "nas.lab.test");
        assert_eq!(host.port, Some(5001));
        assert!(host.web.http);
        assert_eq!(host.web.path.as_deref(), Some("/ui?x=1"));
        assert_eq!(host.web_url(), "http://nas.lab.test:5001/ui?x=1");
        assert!(!format!("{host:?}").contains("segreto"));
    }

    #[test]
    fn web_addresses_are_tidied_or_refused() {
        let mut catalog = Catalog::default();
        let mut add = |address: &str, path: Option<&str>| {
            let mut host = Host::new("x", address, Protocol::Web);
            host.web.path = path.map(str::to_owned);
            catalog
                .add_host(host)
                .map(|id| catalog.host(id).cloned().unwrap())
        };
        let host = add("https://[fe80::1]:443", Some("ui")).unwrap();
        assert_eq!((host.address.as_str(), host.port), ("fe80::1", None));
        assert_eq!(host.web.path.as_deref(), Some("/ui"));
        let host = add("router.lab.test", Some(" admin ")).unwrap();
        assert_eq!(host.web_url(), "https://router.lab.test/admin");
        let host = add("https://router.lab.test/", Some("/old")).unwrap();
        assert_eq!(host.web.path, None);
        assert_eq!(add("ftp://x", None), Err(ModelError::BadWebAddress));
        assert_eq!(add("x:99999", None), Err(ModelError::BadWebAddress));
        assert_eq!(add("https:///admin", None), Err(ModelError::EmptyAddress));
    }

    #[test]
    fn telnet_has_port_23_and_no_profile() {
        let mut catalog = Catalog::default();
        let mut host = Host::new("switch", "sw.lab.test", Protocol::Telnet);
        host.credential = Some("Admin".into());
        let id = catalog.add_host(host).unwrap();
        let host = catalog.host(id).unwrap();
        assert_eq!(
            (host.effective_port(), host.credential.as_deref()),
            (23, None)
        );
        assert!(Protocol::Telnet.is_terminal() && Protocol::Ssh.is_terminal());
        assert!(!Protocol::Web.uses_profile() && Protocol::Rdp.uses_profile());
        let folder = catalog.add_folder("Rete", None).unwrap();
        catalog
            .set_folder_credential(folder, Some("Admin".into()))
            .unwrap();
        catalog.move_host(id, Some(folder)).unwrap();
        assert_eq!(catalog.effective_credential(id), None);
    }

    #[test]
    fn web_options_are_dropped_by_other_protocols() {
        let mut catalog = Catalog::default();
        let mut host = Host::new("x", "h", Protocol::Ssh);
        host.web.http = true;
        let id = catalog.add_host(host).unwrap();
        assert!(catalog.host(id).unwrap().web.is_default());
    }

    #[test]
    fn credential_references_are_counted_renamed_and_cleared() {
        let mut catalog = Catalog::default();
        let folder = catalog.add_folder("Clienti", None).unwrap();
        catalog
            .set_folder_credential(folder, Some("Admin".into()))
            .unwrap();
        let mut host = Host::new("a", "h", Protocol::Rdp);
        host.credential = Some("admin".into());
        let a = catalog.add_host(host).unwrap();
        let b = catalog
            .add_host(Host::new("b", "h", Protocol::Rdp))
            .unwrap();

        assert_eq!(catalog.credential_users("ADMIN"), (1, 1));
        assert!(catalog.replace_credential("Admin", Some("Dominio")));
        assert_eq!(catalog.credential_users("Admin"), (0, 0));
        assert_eq!(
            catalog.host(a).unwrap().credential.as_deref(),
            Some("Dominio")
        );

        assert!(catalog.replace_credential("Dominio", None));
        assert!(!catalog.replace_credential("Dominio", None));
        assert_eq!(catalog.folder(folder).unwrap().credential, None);
        assert_eq!(catalog.host(b).unwrap().credential, None);
    }

    #[test]
    fn credential_is_inherited_from_the_nearest_folder() {
        let (mut catalog, clients, rossi, dc) = sample();
        assert_eq!(catalog.effective_credential(dc), None);

        catalog
            .set_folder_credential(clients, Some("Admin clienti".into()))
            .unwrap();
        assert_eq!(catalog.effective_credential(dc), Some("Admin clienti"));

        catalog
            .set_folder_credential(rossi, Some("Admin Rossi".into()))
            .unwrap();
        assert_eq!(catalog.effective_credential(dc), Some("Admin Rossi"));

        let mut host = catalog.host(dc).unwrap().clone();
        host.credential = Some("Solo questo".into());
        catalog.update_host(host).unwrap();
        assert_eq!(catalog.effective_credential(dc), Some("Solo questo"));
    }

    #[test]
    fn names_and_addresses_are_trimmed_and_required() {
        let mut catalog = Catalog::default();
        assert_eq!(catalog.add_folder("  ", None), Err(ModelError::EmptyName));
        assert_eq!(
            catalog.add_host(Host::new("srv", "  ", Protocol::Rdp)),
            Err(ModelError::EmptyAddress)
        );
        let id = catalog
            .add_host(Host::new(" srv ", " 10.0.0.1 ", Protocol::Rdp))
            .unwrap();
        let host = catalog.host(id).unwrap();
        assert_eq!(
            (host.name.as_str(), host.address.as_str()),
            ("srv", "10.0.0.1")
        );
    }

    #[test]
    fn unknown_folders_are_rejected() {
        let mut catalog = Catalog::default();
        assert_eq!(
            catalog.add_folder("x", Some(9)),
            Err(ModelError::UnknownFolder(9))
        );
        let mut host = Host::new("srv", "h", Protocol::Rdp);
        host.folder = Some(9);
        assert_eq!(catalog.add_host(host), Err(ModelError::UnknownFolder(9)));
    }

    #[test]
    fn a_folder_cannot_move_into_its_own_subtree() {
        let (mut catalog, clients, rossi, _) = sample();
        assert_eq!(
            catalog.move_folder(clients, Some(rossi)),
            Err(ModelError::FolderCycle)
        );
        assert_eq!(
            catalog.move_folder(clients, Some(clients)),
            Err(ModelError::FolderCycle)
        );
        catalog.move_folder(rossi, None).unwrap();
        assert_eq!(catalog.folder(rossi).unwrap().parent, None);
    }

    #[test]
    fn removing_a_folder_removes_everything_inside() {
        let (mut catalog, clients, _, _) = sample();
        let outside = catalog
            .add_host(Host::new("nas", "nas.local", Protocol::Ssh))
            .unwrap();
        assert_eq!(catalog.remove_folder(clients), Ok((2, 1)));
        assert!(catalog.folders().is_empty());
        assert_eq!(catalog.hosts().len(), 1);
        assert!(catalog.host(outside).is_some());
    }

    #[test]
    fn hosts_move_and_favorites_are_listed() {
        let (mut catalog, clients, rossi, dc) = sample();
        catalog.move_host(dc, Some(clients)).unwrap();
        assert_eq!(catalog.hosts_in(Some(clients)).count(), 1);
        assert_eq!(catalog.hosts_in(Some(rossi)).count(), 0);
        assert_eq!(catalog.folders_in(None).count(), 1);

        let mut host = catalog.host(dc).unwrap().clone();
        host.favorite = true;
        catalog.update_host(host).unwrap();
        assert_eq!(catalog.favorites().count(), 1);

        assert_eq!(catalog.remove_host(dc).unwrap().name, "srv-dc01");
        assert_eq!(catalog.remove_host(dc), Err(ModelError::UnknownHost(dc)));
    }
}

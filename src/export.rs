//! Export to one `.hostcon` file, to move HostCon to another computer or hand a part of it to
//! someone: the connections chosen (all of them by default), the settings and the credential
//! profiles with their passwords (ADR-0010).
//! The whole file is encrypted with AES-256-GCM, with a key drawn by PBKDF2-HMAC-SHA256 from
//! a password the user chooses at export time; nothing in it is readable without that
//! password. `restore` adds what such a file holds to the catalog and the credential store.
//! It does not pick files, read or write the disk, or decide where the file goes: `app` does.

use std::collections::{HashMap, HashSet};
use std::fmt;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Nonce};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::import::{ApplyError, Secret, free_name};
use crate::model::{Catalog, FORMAT_VERSION, Id};
use crate::secrets::{self, Profile, SecretsError, Vault};
use crate::settings::{SETTINGS_VERSION, Settings};
use crate::text;

/// Extension of the export files, without the dot.
pub const EXTENSION: &str = "hostcon";
/// The shortest password accepted to protect an export.
pub const MIN_PASSWORD: usize = 8;
/// PBKDF2 rounds of a new file (OWASP's figure for HMAC-SHA256); a file says its own.
pub const ITERATIONS: u32 = 600_000;

/// The file starts with these bytes, then a format byte.
const MAGIC: &[u8; 8] = b"HOSTCON\0";
const FORMAT: u8 = 1;
const SALT: usize = 16;
const NONCE: usize = 12;
const TAG: usize = 16;
/// Magic, format, iterations (u32, little endian), salt, nonce: also the associated data.
const HEADER: usize = MAGIC.len() + 1 + 4 + SALT + NONCE;
/// Fewer rounds than this in a file is a damaged or forged file, not a choice.
const MIN_ITERATIONS: u32 = 1_000;
/// Version of the content, inside the encryption.
const CONTENT_VERSION: u32 = 1;

/// What an export holds, in memory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Backup {
    pub catalog: Catalog,
    pub settings: Settings,
    pub profiles: Vec<(Profile, Secret)>,
}

#[derive(Debug, thiserror::Error, PartialEq, Eq)]
pub enum ExportError {
    #[error("not a HostCon export file")]
    NotExport,
    #[error("the file was written by a newer HostCon")]
    Newer,
    /// Wrong password, or a file changed after it was written: GCM cannot tell them apart.
    #[error("wrong password, or the file is damaged")]
    WrongPassword,
    /// The content decrypted but is not valid. The reason is never shown: it could quote a
    /// line of the content, passwords included.
    #[error("the content of the file is not valid")]
    Invalid,
    #[error("the system gave no random numbers")]
    Random,
    #[error("credential store: {0}")]
    Secrets(#[from] SecretsError),
}

/// Why a password cannot protect an export.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PasswordProblem {
    TooShort,
    Different,
}

/// Checks the password typed twice in the export dialog.
pub fn check_password(password: &str, again: &str) -> Result<(), PasswordProblem> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(PasswordProblem::TooShort);
    }
    if password != again {
        return Err(PasswordProblem::Different);
    }
    Ok(())
}

/// The folders and hosts chosen for an export. A folder above something chosen goes in the
/// file anyway (`Catalog::subset`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Selection {
    pub folders: HashSet<Id>,
    pub hosts: HashSet<Id>,
}

impl Selection {
    /// Every folder and host of `catalog`: the starting point.
    pub fn all(catalog: &Catalog) -> Self {
        Self {
            folders: catalog.folders().iter().map(|f| f.id).collect(),
            hosts: catalog.hosts().iter().map(|h| h.id).collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.folders.is_empty() && self.hosts.is_empty()
    }

    /// Whether every folder and host of `catalog` is chosen.
    pub fn is_all(&self, catalog: &Catalog) -> bool {
        catalog
            .folders()
            .iter()
            .all(|f| self.folders.contains(&f.id))
            && catalog.hosts().iter().all(|h| self.hosts.contains(&h.id))
    }

    /// Chooses or drops `folder` with everything inside it.
    pub fn set_folder(&mut self, catalog: &Catalog, folder: Id, chosen: bool) {
        let inside = catalog.subtree(folder);
        let hosts = catalog
            .hosts()
            .iter()
            .filter(|h| h.folder.is_some_and(|f| inside.contains(&f)))
            .map(|h| h.id);
        if chosen {
            self.folders.extend(&inside);
            self.hosts.extend(hosts);
        } else {
            self.folders.retain(|f| !inside.contains(f));
            for host in hosts {
                self.hosts.remove(&host);
            }
        }
    }

    pub fn set_host(&mut self, host: Id, chosen: bool) {
        if chosen {
            self.hosts.insert(host);
        } else {
            self.hosts.remove(&host);
        }
    }

    /// `Some(true)` when `folder` and everything inside it is chosen, `Some(false)` when
    /// nothing is, `None` when only a part is.
    pub fn folder_state(&self, catalog: &Catalog, folder: Id) -> Option<bool> {
        let inside = catalog.subtree(folder);
        let mut states = inside.iter().map(|f| self.folders.contains(f)).chain(
            catalog
                .hosts()
                .iter()
                .filter(|h| h.folder.is_some_and(|f| inside.contains(&f)))
                .map(|h| self.hosts.contains(&h.id)),
        );
        let first = states.next()?;
        states.all(|s| s == first).then_some(first)
    }
}

/// What there is to export of `selection`: that part of the catalog, the settings and the
/// profiles of the credential store with their passwords. All the profiles when everything
/// is chosen (a move to another computer); otherwise only those the part names, on its
/// folders or hosts, so that a part given to someone else carries no other password.
pub fn collect(
    catalog: &Catalog,
    settings: &Settings,
    vault: &dyn Vault,
    selection: &Selection,
) -> Result<Backup, SecretsError> {
    let everything = selection.is_all(catalog);
    let part = if everything {
        catalog.clone()
    } else {
        catalog.subset(&selection.folders, &selection.hosts)
    };
    let used: HashSet<String> = part
        .folders()
        .iter()
        .filter_map(|f| f.credential.as_deref())
        .chain(
            part.hosts()
                .iter()
                .filter(|h| h.protocol.uses_profile())
                .filter_map(|h| h.credential.as_deref()),
        )
        .map(str::to_lowercase)
        .collect();
    let mut profiles = Vec::new();
    for profile in vault.list()? {
        if !everything && !used.contains(&profile.name.to_lowercase()) {
            continue;
        }
        let password = vault.password(&profile.name)?;
        profiles.push((profile, Secret::new(password)));
    }
    Ok(Backup {
        catalog: part,
        settings: settings.clone(),
        profiles,
    })
}

/// The content as it is written, before encryption.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Content {
    version: u32,
    settings: Settings,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    profiles: Vec<StoredProfile>,
    connections: Catalog,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct StoredProfile {
    name: String,
    user: String,
    password: String,
}

impl fmt::Debug for StoredProfile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("StoredProfile")
            .field("name", &self.name)
            .field("user", &self.user)
            .finish_non_exhaustive()
    }
}

/// The encrypted file for `backup`, protected by `password`. Slow on purpose (`iterations`
/// rounds of PBKDF2): call it away from the interface thread.
pub fn seal(backup: &Backup, password: &str, iterations: u32) -> Result<Vec<u8>, ExportError> {
    let content = Content {
        version: CONTENT_VERSION,
        settings: backup.settings.clone(),
        profiles: backup
            .profiles
            .iter()
            .map(|(profile, secret)| StoredProfile {
                name: profile.name.clone(),
                user: profile.user.clone(),
                password: secret.expose().to_owned(),
            })
            .collect(),
        connections: backup.catalog.clone(),
    };
    let plain = toml::to_string(&content).map_err(|_| ExportError::Invalid)?;

    let mut salt = [0u8; SALT];
    let mut nonce = [0u8; NONCE];
    getrandom::fill(&mut salt).map_err(|_| ExportError::Random)?;
    getrandom::fill(&mut nonce).map_err(|_| ExportError::Random)?;
    let mut file = Vec::with_capacity(HEADER + plain.len() + TAG);
    file.extend_from_slice(MAGIC);
    file.push(FORMAT);
    file.extend_from_slice(&iterations.to_le_bytes());
    file.extend_from_slice(&salt);
    file.extend_from_slice(&nonce);

    let cipher = cipher(password, &salt, iterations)?;
    let sealed = cipher
        .encrypt(
            &Nonce::from(nonce),
            Payload {
                msg: plain.as_bytes(),
                aad: &file,
            },
        )
        .map_err(|_| ExportError::Invalid)?;
    file.extend_from_slice(&sealed);
    Ok(file)
}

/// Whether `bytes` look like an export file (before any password is asked).
pub fn is_export(bytes: &[u8]) -> bool {
    bytes.starts_with(MAGIC)
}

/// What the file `bytes` holds, read with `password`. Slow on purpose, like `seal`.
pub fn open(bytes: &[u8], password: &str) -> Result<Backup, ExportError> {
    if !is_export(bytes) {
        return Err(ExportError::NotExport);
    }
    if bytes.len() < HEADER + TAG {
        return Err(ExportError::WrongPassword);
    }
    let (header, sealed) = bytes.split_at(HEADER);
    if header[MAGIC.len()] > FORMAT {
        return Err(ExportError::Newer);
    }
    let mut at = MAGIC.len() + 1;
    let iterations =
        u32::from_le_bytes([header[at], header[at + 1], header[at + 2], header[at + 3]]);
    at += 4;
    let salt = &header[at..at + SALT];
    at += SALT;
    let nonce: [u8; NONCE] = header[at..at + NONCE]
        .try_into()
        .map_err(|_| ExportError::WrongPassword)?;
    if iterations < MIN_ITERATIONS {
        return Err(ExportError::WrongPassword);
    }

    let plain = cipher(password, salt, iterations)?
        .decrypt(
            &Nonce::from(nonce),
            Payload {
                msg: sealed,
                aad: header,
            },
        )
        .map_err(|_| ExportError::WrongPassword)?;
    let plain = String::from_utf8(plain).map_err(|_| ExportError::Invalid)?;
    let header: VersionOnly = toml::from_str(&plain).map_err(|_| ExportError::Invalid)?;
    if header.version > CONTENT_VERSION {
        return Err(ExportError::Newer);
    }
    let content: Content = toml::from_str(&plain).map_err(|_| ExportError::Invalid)?;
    if content.connections.version() > FORMAT_VERSION
        || content.settings.version() > SETTINGS_VERSION
    {
        return Err(ExportError::Newer);
    }
    content
        .connections
        .validate()
        .map_err(|_| ExportError::Invalid)?;
    Ok(Backup {
        catalog: content.connections,
        settings: content.settings,
        profiles: content
            .profiles
            .into_iter()
            .map(|p| {
                (
                    Profile {
                        name: p.name,
                        user: p.user,
                    },
                    Secret::new(p.password),
                )
            })
            .collect(),
    })
}

#[derive(Deserialize)]
struct VersionOnly {
    version: u32,
}

fn cipher(password: &str, salt: &[u8], iterations: u32) -> Result<Aes256Gcm, ExportError> {
    let mut key = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha256>(password.as_bytes(), salt, iterations, &mut key);
    Aes256Gcm::new_from_slice(&key).map_err(|_| ExportError::Invalid)
}

/// What a restore did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Restored {
    /// The folder that holds what was added to a catalog that was not empty.
    pub folder: Option<String>,
    pub hosts: usize,
    pub profiles: usize,
    /// The settings of the file, to take on: only when the catalog was empty, i.e. this is
    /// a new computer. Otherwise the settings already chosen here stay.
    pub settings: Option<Settings>,
}

/// Adds the backup to the catalog and its profiles to the credential store. Into an empty
/// catalog everything goes back where it was; otherwise into a new folder of its own, so it
/// can be removed in one go. A profile already here with the same name, user and password is
/// reused; one with the same name and other credentials is never overwritten: the imported
/// one gets a free name, and the connections follow it.
pub fn restore(
    backup: Backup,
    catalog: &mut Catalog,
    vault: &mut dyn Vault,
) -> Result<Restored, ApplyError> {
    let mut names: HashMap<String, String> = HashMap::new();
    let mut existing = vault.list()?;
    let mut created = 0;
    for (profile, secret) in &backup.profiles {
        let same = existing
            .iter()
            .find(|p| p.name.eq_ignore_ascii_case(&profile.name));
        let name = match same {
            Some(here)
                if here.user == profile.user && vault.password(&here.name)? == secret.expose() =>
            {
                here.name.clone()
            }
            Some(_) => {
                let name = free_name(&profile.name, existing.iter().map(|p| p.name.as_str()));
                let renamed = Profile {
                    name: name.clone(),
                    user: profile.user.clone(),
                };
                secrets::create(vault, &renamed, secret.expose())?;
                existing.push(renamed);
                created += 1;
                name
            }
            None => {
                secrets::create(vault, profile, secret.expose())?;
                existing.push(profile.clone());
                created += 1;
                profile.name.clone()
            }
        };
        names.insert(profile.name.to_lowercase(), name);
    }
    // Only the profiles the file carries: a name it does not carry must not reach a profile
    // of this computer, or a file from someone else could send its passwords to the hosts
    // it chose. Such a host asks for its credentials instead.
    let rename = |credential: &Option<String>| {
        credential
            .as_ref()
            .and_then(|c| names.get(&c.to_lowercase()).cloned())
    };

    let empty = catalog.folders().is_empty() && catalog.hosts().is_empty();
    let (top, folder) = if empty {
        (None, None)
    } else {
        let name = free_name(
            text::RESTORE_FOLDER,
            catalog.folders_in(None).map(|f| f.name.as_str()),
        );
        (Some(catalog.add_folder(name.clone(), None)?), Some(name))
    };

    // Parents first: a folder waits until the one it is in has its new id.
    let source = &backup.catalog;
    let mut ids: HashMap<Id, Id> = HashMap::new();
    let mut pending: Vec<_> = source.folders().iter().collect();
    while !pending.is_empty() {
        let before = pending.len();
        let mut later = Vec::new();
        for old in pending {
            let parent = match old.parent {
                None => top,
                Some(parent) => match ids.get(&parent) {
                    Some(id) => Some(*id),
                    None => {
                        later.push(old);
                        continue;
                    }
                },
            };
            let id = catalog.add_folder(old.name.clone(), parent)?;
            catalog.set_folder_credential(id, rename(&old.credential))?;
            catalog.set_folder_icon(id, old.icon, old.icon_color)?;
            ids.insert(old.id, id);
        }
        if later.len() == before {
            // Only a cycle is left, which `validate` refused when the file was opened.
            break;
        }
        pending = later;
    }

    let mut hosts = 0;
    for old in source.hosts() {
        let mut host = old.clone();
        host.folder = old.folder.and_then(|f| ids.get(&f).copied()).or(top);
        host.credential = rename(&old.credential);
        catalog.add_host(host)?;
        hosts += 1;
    }
    Ok(Restored {
        folder,
        hosts,
        profiles: created,
        settings: empty.then_some(trusted_settings(backup.settings)),
    })
}

/// The settings of a file, without what could start a program the file chose: a VNC viewer
/// is kept only as a local absolute path, never a network share or a bare name.
fn trusted_settings(mut settings: Settings) -> Settings {
    settings.vnc_viewer = settings.vnc_viewer.filter(|path| local_program(path));
    settings
}

/// Whether `path` names a program on a disk of this computer: `C:\…` on Windows, `/…` on
/// macOS; not `\\server\share\…`, `//server/…` or a name looked up in the `PATH`.
fn local_program(path: &str) -> bool {
    let path = path.trim().trim_matches('"');
    if path.starts_with(r"\\") || path.starts_with("//") {
        return false;
    }
    let bytes = path.as_bytes();
    let drive = bytes.len() > 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'\\' || bytes[2] == b'/');
    drive || (cfg!(not(windows)) && path.starts_with('/'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::{FolderIcon, Host, Protocol};
    use crate::secrets::MemoryVault;
    use crate::settings::Theme;

    /// Few rounds, so the tests stay quick; the format is the same.
    const ROUNDS: u32 = MIN_ITERATIONS;

    fn profile(name: &str, user: &str) -> Profile {
        Profile {
            name: name.into(),
            user: user.into(),
        }
    }

    /// Two folders (one inside the other), three hosts, two profiles.
    fn sample() -> (Catalog, Settings, MemoryVault) {
        let mut catalog = Catalog::default();
        let office = catalog.add_folder("Ufficio", None).unwrap();
        let servers = catalog.add_folder("Server", Some(office)).unwrap();
        catalog
            .set_folder_credential(office, Some("Admin".into()))
            .unwrap();
        catalog
            .set_folder_icon(servers, Some(FolderIcon::Server), true)
            .unwrap();
        let mut dc = Host::new("DC", "dc.lab.test", Protocol::Rdp);
        dc.folder = Some(servers);
        dc.favorite = true;
        catalog.add_host(dc).unwrap();
        let mut web = Host::new("Linux", "linux.lab.test", Protocol::Ssh);
        web.credential = Some("Root".into());
        catalog.add_host(web).unwrap();
        let mut pc = Host::new("PC", "pc.lab.test", Protocol::Rdp);
        pc.folder = Some(office);
        catalog.add_host(pc).unwrap();
        let mut settings = Settings::default();
        settings.theme = Theme::Dark;
        let mut vault = MemoryVault::default();
        secrets::create(&mut vault, &profile("Admin", r"LAB\admin"), "pw-admin").unwrap();
        secrets::create(&mut vault, &profile("Root", "root"), "pw-root").unwrap();
        (catalog, settings, vault)
    }

    fn sealed() -> Vec<u8> {
        let (catalog, settings, vault) = sample();
        let backup = collect(&catalog, &settings, &vault, &Selection::all(&catalog)).unwrap();
        seal(&backup, "una password lunga", ROUNDS).unwrap()
    }

    #[test]
    fn what_is_sealed_opens_with_the_same_password() {
        let (catalog, settings, vault) = sample();
        let backup = collect(&catalog, &settings, &vault, &Selection::all(&catalog)).unwrap();
        assert_eq!(backup.profiles.len(), 2);
        let file = seal(&backup, "una password lunga", ROUNDS).unwrap();
        assert!(is_export(&file));
        assert_eq!(open(&file, "una password lunga").unwrap(), backup);
    }

    #[test]
    fn nothing_is_readable_in_the_file() {
        let file = sealed();
        for secret in ["pw-admin", "pw-root", "dc.lab.test", "Ufficio", "admin"] {
            assert!(
                !file.windows(secret.len()).any(|w| w == secret.as_bytes()),
                "{secret} is readable"
            );
        }
        // A new salt and nonce every time: the same content never gives the same file.
        assert_ne!(file, sealed());
    }

    #[test]
    fn a_wrong_password_or_a_changed_byte_opens_nothing() {
        let file = sealed();
        assert_eq!(
            open(&file, "un'altra password"),
            Err(ExportError::WrongPassword)
        );
        for at in [MAGIC.len() + 1, HEADER - 1, HEADER, file.len() - 1] {
            let mut changed = file.clone();
            changed[at] ^= 1;
            assert!(open(&changed, "una password lunga").is_err(), "byte {at}");
        }
        assert_eq!(
            open(&file[..HEADER], "una password lunga"),
            Err(ExportError::WrongPassword)
        );
        assert_eq!(open(b"version = 1", "x"), Err(ExportError::NotExport));
    }

    #[test]
    fn a_file_of_a_newer_format_is_refused_clearly() {
        let mut file = sealed();
        file[MAGIC.len()] = FORMAT + 1;
        assert_eq!(open(&file, "una password lunga"), Err(ExportError::Newer));
    }

    #[test]
    fn errors_never_show_the_passwords() {
        let file = sealed();
        let error = open(&file, "sbagliata").unwrap_err();
        let shown = format!("{error} {error:?}");
        assert!(!shown.contains("pw-") && !shown.contains("sbagliata"));
        let (catalog, settings, vault) = sample();
        let backup = collect(&catalog, &settings, &vault, &Selection::all(&catalog)).unwrap();
        assert!(!format!("{backup:?}").contains("pw-"));
    }

    #[test]
    fn the_password_must_be_long_enough_and_typed_twice_the_same() {
        assert_eq!(
            check_password("corta", "corta"),
            Err(PasswordProblem::TooShort)
        );
        assert_eq!(
            check_password("abbastanza", "abbastanzA"),
            Err(PasswordProblem::Different)
        );
        assert_eq!(check_password("abbastanza", "abbastanza"), Ok(()));
    }

    #[test]
    fn on_a_new_computer_everything_comes_back_as_it_was() {
        let (catalog, settings, vault) = sample();
        let backup = collect(&catalog, &settings, &vault, &Selection::all(&catalog)).unwrap();
        let mut here = Catalog::default();
        let mut new_vault = MemoryVault::default();
        let restored = restore(backup, &mut here, &mut new_vault).unwrap();
        assert_eq!(restored.folder, None);
        assert_eq!(restored.hosts, 3);
        assert_eq!(restored.profiles, 2);
        assert_eq!(restored.settings, Some(settings));
        assert_eq!(here, catalog);
        assert_eq!(new_vault.password("Root").unwrap(), "pw-root");
        assert_eq!(new_vault.list().unwrap(), vault.list().unwrap());
    }

    #[test]
    fn into_a_catalog_in_use_it_goes_in_a_folder_and_keeps_the_settings_here() {
        let (catalog, settings, vault) = sample();
        let backup = collect(&catalog, &settings, &vault, &Selection::all(&catalog)).unwrap();
        let mut here = Catalog::default();
        here.add_host(Host::new("Mio", "mio.lab.test", Protocol::Ssh))
            .unwrap();
        let mut here_vault = MemoryVault::default();
        let restored = restore(backup, &mut here, &mut here_vault).unwrap();
        assert_eq!(restored.folder.as_deref(), Some(text::RESTORE_FOLDER));
        assert_eq!(restored.settings, None);
        let top = here.folders_in(None).next().unwrap().id;
        let office = here.folders_in(Some(top)).next().unwrap();
        assert_eq!(office.name, "Ufficio");
        assert_eq!(office.credential.as_deref(), Some("Admin"));
        let servers = here.folders_in(Some(office.id)).next().unwrap();
        assert_eq!(servers.icon, Some(FolderIcon::Server));
        assert!(servers.icon_color);
        let dc = here.hosts().iter().find(|h| h.name == "DC").unwrap();
        assert_eq!(dc.folder, Some(servers.id));
        assert!(dc.favorite);
        let linux = here.hosts().iter().find(|h| h.name == "Linux").unwrap();
        assert_eq!(linux.folder, Some(top));
        here.validate().unwrap();
    }

    #[test]
    fn a_profile_here_is_reused_or_never_overwritten() {
        let (catalog, settings, vault) = sample();
        let backup = collect(&catalog, &settings, &vault, &Selection::all(&catalog)).unwrap();
        let mut here = Catalog::default();
        let mut here_vault = MemoryVault::default();
        // Same as in the file: reused. Same name, other password: kept, the import is renamed.
        secrets::create(&mut here_vault, &profile("admin", r"LAB\admin"), "pw-admin").unwrap();
        secrets::create(&mut here_vault, &profile("Root", "root"), "altra").unwrap();
        let restored = restore(backup, &mut here, &mut here_vault).unwrap();
        assert_eq!(restored.profiles, 1);
        assert_eq!(here_vault.password("Root").unwrap(), "altra");
        assert_eq!(here_vault.password("Root (2)").unwrap(), "pw-root");
        let linux = here.hosts().iter().find(|h| h.name == "Linux").unwrap();
        assert_eq!(linux.credential.as_deref(), Some("Root (2)"));
        let office = here.folders().iter().find(|f| f.name == "Ufficio").unwrap();
        assert_eq!(office.credential.as_deref(), Some("admin"));
    }

    #[test]
    fn a_profile_the_file_does_not_carry_is_never_one_of_this_computer() {
        let (catalog, settings, _) = sample();
        // A file written by someone else: its hosts name «Admin» and «Root», but it carries
        // no profile at all.
        let backup = Backup {
            catalog,
            settings,
            profiles: Vec::new(),
        };
        let mut here = Catalog::default();
        let mut here_vault = MemoryVault::default();
        secrets::create(&mut here_vault, &profile("Admin", "io"), "pw-mia").unwrap();
        secrets::create(&mut here_vault, &profile("root", "io"), "pw-mia").unwrap();
        let restored = restore(backup, &mut here, &mut here_vault).unwrap();
        assert_eq!(restored.profiles, 0);
        assert!(here.folders().iter().all(|f| f.credential.is_none()));
        assert!(here.hosts().iter().all(|h| h.credential.is_none()));
        for host in here.hosts() {
            assert_eq!(here.effective_credential(host.id), None, "{}", host.name);
        }
    }

    #[test]
    fn a_vnc_viewer_comes_back_only_as_a_local_program() {
        let (catalog, mut settings, vault) = sample();
        let mut keeps = vec![
            r"C:\Program Files\TightVNC\tvnviewer.exe",
            r#""D:/vnc/viewer.exe""#,
        ];
        let mut drops = vec![
            r"\\server\share\viewer.exe",
            r"\\?\UNC\server\share\viewer.exe",
            "//server/share/viewer",
            "viewer.exe",
            r"vnc\viewer.exe",
        ];
        if cfg!(windows) {
            drops.push("/usr/local/bin/vncviewer");
        } else {
            keeps.push("/Applications/VNC Viewer.app/Contents/MacOS/vncviewer");
        }
        for (path, kept) in keeps
            .into_iter()
            .map(|p| (p, true))
            .chain(drops.into_iter().map(|p| (p, false)))
        {
            settings.vnc_viewer = Some(path.to_owned());
            let backup = collect(&catalog, &settings, &vault, &Selection::all(&catalog)).unwrap();
            let restored = restore(backup, &mut Catalog::default(), &mut MemoryVault::default())
                .unwrap()
                .settings
                .unwrap();
            assert_eq!(restored.vnc_viewer.is_some(), kept, "{path}");
            assert_eq!(restored.theme, settings.theme);
        }
    }

    fn folder_id(catalog: &Catalog, name: &str) -> Id {
        catalog
            .folders()
            .iter()
            .find(|f| f.name == name)
            .unwrap()
            .id
    }

    fn host_id(catalog: &Catalog, name: &str) -> Id {
        catalog.hosts().iter().find(|h| h.name == name).unwrap().id
    }

    #[test]
    fn a_folder_is_chosen_or_dropped_with_everything_inside() {
        let (catalog, _, _) = sample();
        let office = folder_id(&catalog, "Ufficio");
        let servers = folder_id(&catalog, "Server");
        let mut selection = Selection::all(&catalog);
        assert!(selection.is_all(&catalog));
        assert_eq!(selection.folder_state(&catalog, office), Some(true));

        selection.set_folder(&catalog, office, false);
        assert_eq!(selection.folder_state(&catalog, office), Some(false));
        assert_eq!(selection.folder_state(&catalog, servers), Some(false));
        assert_eq!(selection.hosts, HashSet::from([host_id(&catalog, "Linux")]));

        selection.set_folder(&catalog, servers, true);
        assert_eq!(selection.folder_state(&catalog, office), None);
        assert_eq!(selection.folder_state(&catalog, servers), Some(true));
        selection.set_host(host_id(&catalog, "PC"), true);
        selection.set_host(host_id(&catalog, "Linux"), false);
        assert!(!selection.is_all(&catalog));

        selection.set_folder(&catalog, office, false);
        assert!(selection.is_empty());
    }

    #[test]
    fn a_part_carries_its_folders_and_only_the_profiles_it_uses() {
        let (catalog, settings, mut vault) = sample();
        secrets::create(&mut vault, &profile("Altro", "altro"), "pw-altro").unwrap();
        // Everything: every profile, used or not.
        let all = collect(&catalog, &settings, &vault, &Selection::all(&catalog)).unwrap();
        assert_eq!(all.profiles.len(), 3);

        // Only the DC: its folders come along, and the profile it inherits from «Ufficio».
        let mut selection = Selection::all(&catalog);
        selection.set_folder(&catalog, folder_id(&catalog, "Ufficio"), false);
        selection.set_host(host_id(&catalog, "Linux"), false);
        selection.set_host(host_id(&catalog, "DC"), true);
        let part = collect(&catalog, &settings, &vault, &selection).unwrap();
        let names = |b: &Backup| -> Vec<String> {
            b.profiles.iter().map(|(p, _)| p.name.clone()).collect()
        };
        assert_eq!(names(&part), ["Admin"]);
        let folders: Vec<_> = part.catalog.folders().iter().map(|f| &f.name).collect();
        assert_eq!(folders, ["Ufficio", "Server"]);
        assert_eq!(part.catalog.hosts().len(), 1);
        part.catalog.validate().unwrap();

        // Only «Linux», at the top level: its own profile and no folder.
        let mut selection = Selection::all(&catalog);
        selection.set_folder(&catalog, folder_id(&catalog, "Ufficio"), false);
        let part = collect(&catalog, &settings, &vault, &selection).unwrap();
        assert_eq!(names(&part), ["Root"]);
        assert!(part.catalog.folders().is_empty());
        let file = seal(&part, "una password lunga", ROUNDS).unwrap();
        assert_eq!(open(&file, "una password lunga").unwrap(), part);
    }
}

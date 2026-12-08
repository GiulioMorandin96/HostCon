//! Import of connections from mRemoteNG (`confCons.xml`) and from `.rdp` files. Reading a file
//! gives a `Plan`, shown to the user before anything changes; `apply` then adds the folders
//! and hosts to the catalog and the passwords, as credential profiles, to the Windows store.
//! Nothing read here is written to a file: passwords stay in memory until they reach the
//! store. It does not start sessions, and it never changes or deletes the files it reads.

pub mod crypto;
pub mod mremoteng;
pub mod rdp;

use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::model::{Catalog, Host, Id, ModelError, Protocol};
use crate::secrets::{self, Profile, SecretsError, Vault};
use crate::text;

/// A password read from an imported file. Never printed, never saved except in the
/// Windows credential store.
#[derive(Clone, PartialEq, Eq)]
pub struct Secret(String);

impl Secret {
    pub fn new(value: String) -> Self {
        Self(value)
    }

    pub(crate) fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Secret {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Secret(..)")
    }
}

/// User and password found for a host; they become a credential profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Login {
    pub user: String,
    pub password: Secret,
}

/// A folder to create. `parent` is the index of another planned folder; `None` puts it
/// right inside the import folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedFolder {
    pub name: String,
    pub parent: Option<usize>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlannedHost {
    /// Its `folder` and `credential` are set by `apply`.
    pub host: Host,
    /// Index of the planned folder it goes in.
    pub folder: Option<usize>,
    pub login: Option<Login>,
    /// A user was given, but no password could be read: the host gets no profile.
    pub user_without_password: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SkipReason {
    /// A protocol HostCon does not open (VNC, HTTP…), by its mRemoteNG name.
    Protocol(String),
    NoAddress,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Skipped {
    pub name: String,
    pub reason: SkipReason,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    MRemoteNg,
    RdpFiles,
}

/// What an import will do, shown before it is confirmed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    pub source: Source,
    pub folders: Vec<PlannedFolder>,
    pub hosts: Vec<PlannedHost>,
    pub skipped: Vec<Skipped>,
    /// The file is protected by a password of its own: its passwords cannot be read.
    pub protected: bool,
}

impl Plan {
    fn empty(source: Source) -> Self {
        Self {
            source,
            folders: Vec::new(),
            hosts: Vec::new(),
            skipped: Vec::new(),
            protected: false,
        }
    }

    pub fn count(&self, protocol: Protocol) -> usize {
        self.hosts
            .iter()
            .filter(|h| h.host.protocol == protocol)
            .count()
    }

    /// How many credential profiles `apply` would create at most (one per user and password).
    pub fn logins(&self) -> usize {
        let mut seen: Vec<(&str, &str)> = Vec::new();
        for login in self.hosts.iter().filter_map(|h| h.login.as_ref()) {
            let key = (login.user.as_str(), login.password.expose());
            if !seen.contains(&key) {
                seen.push(key);
            }
        }
        seen.len()
    }

    pub fn users_without_password(&self) -> usize {
        self.hosts
            .iter()
            .filter(|h| h.user_without_password)
            .count()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ImportError {
    #[error("cannot read {file}: {error}")]
    Read { file: String, error: std::io::Error },
    #[error("{file} is not an mRemoteNG connection file ({reason})")]
    NotMRemoteNg { file: String, reason: String },
    #[error("{file} is encrypted with a password of its own")]
    Encrypted { file: String },
    #[error("{file} has no address")]
    NotRdp { file: String },
    #[error("{file} is not a HostCon export")]
    NotHostCon { file: String },
    #[error("{file}: only confCons.xml, .rdp and .hostcon files can be imported")]
    UnknownKind { file: String },
    #[error("nothing to import")]
    Empty,
    #[error("cannot start reading: {0}")]
    Thread(std::io::Error),
}

/// Reads the files the user picked or dropped: one mRemoteNG file, or any number of `.rdp`
/// files. It reads the disk: call it away from the interface thread.
pub fn read_files(paths: &[PathBuf]) -> Result<Plan, ImportError> {
    let mut plan: Option<Plan> = None;
    for path in paths {
        let file = file_name(path);
        let bytes = std::fs::read(path).map_err(|error| ImportError::Read {
            file: file.clone(),
            error,
        })?;
        let extension = path
            .extension()
            .map(|e| e.to_string_lossy().to_lowercase())
            .unwrap_or_default();
        let read = match extension.as_str() {
            "xml" => mremoteng::parse(&file, &String::from_utf8_lossy(&bytes))?,
            "rdp" => {
                let mut one = Plan::empty(Source::RdpFiles);
                let stem = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_else(|| file.clone());
                one.hosts.push(rdp::parse(&stem, &bytes)?);
                one
            }
            _ => return Err(ImportError::UnknownKind { file }),
        };
        plan = Some(match plan {
            None => read,
            Some(mut plan) => {
                plan.merge(read);
                plan
            }
        });
    }
    plan.filter(|p| !p.hosts.is_empty() || !p.skipped.is_empty())
        .ok_or(ImportError::Empty)
}

impl Plan {
    /// Adds another file's plan; an mRemoteNG file decides where everything goes.
    fn merge(&mut self, other: Plan) {
        let offset = self.folders.len();
        if other.source == Source::MRemoteNg {
            self.source = Source::MRemoteNg;
        }
        self.folders
            .extend(other.folders.into_iter().map(|f| PlannedFolder {
                parent: f.parent.map(|p| p + offset),
                ..f
            }));
        self.hosts
            .extend(other.hosts.into_iter().map(|h| PlannedHost {
                folder: h.folder.map(|f| f + offset),
                ..h
            }));
        self.skipped.extend(other.skipped);
        self.protected |= other.protected;
    }
}

fn file_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// What an import did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Summary {
    /// The folder that holds an mRemoteNG import.
    pub folder: Option<String>,
    pub hosts: usize,
    pub profiles: usize,
}

#[derive(Debug, thiserror::Error)]
pub enum ApplyError {
    #[error("credential store: {0}")]
    Secrets(#[from] SecretsError),
    #[error("{0}")]
    Model(#[from] ModelError),
}

/// Adds the plan to the catalog: an mRemoteNG file in a new folder of its own (so it can be
/// removed in one go), `.rdp` files at the top level. Each distinct user and password becomes
/// one credential profile, named after the user; an existing profile with the same user and
/// password is reused.
pub fn apply(
    plan: Plan,
    catalog: &mut Catalog,
    vault: &mut dyn Vault,
) -> Result<Summary, ApplyError> {
    let mut profiles = vault.list()?;
    let mut by_login: HashMap<(String, String), String> = HashMap::new();
    let mut created = 0;
    let mut names = Vec::new();
    for planned in &plan.hosts {
        let name = match &planned.login {
            Some(login) => {
                let key = (login.user.clone(), login.password.expose().to_owned());
                match by_login.get(&key) {
                    Some(name) => Some(name.clone()),
                    None => {
                        let (name, new) = profile_for(login, &profiles, vault)?;
                        if new {
                            let profile = Profile {
                                name: name.clone(),
                                user: login.user.clone(),
                            };
                            secrets::create(vault, &profile, login.password.expose())?;
                            profiles.push(profile);
                            created += 1;
                        }
                        by_login.insert(key, name.clone());
                        Some(name)
                    }
                }
            }
            None => None,
        };
        names.push(name);
    }

    let (top, folder) = match plan.source {
        Source::MRemoteNg => {
            let name = free_name(
                text::IMPORT_FOLDER,
                catalog.folders_in(None).map(|f| f.name.as_str()),
            );
            (Some(catalog.add_folder(name.clone(), None)?), Some(name))
        }
        Source::RdpFiles => (None, None),
    };
    let mut folder_ids: Vec<Id> = Vec::with_capacity(plan.folders.len());
    for planned in &plan.folders {
        let parent = planned
            .parent
            .and_then(|p| folder_ids.get(p).copied())
            .or(top);
        folder_ids.push(catalog.add_folder(planned.name.clone(), parent)?);
    }
    let mut hosts = 0;
    for (planned, credential) in plan.hosts.into_iter().zip(names) {
        let mut host = planned.host;
        host.folder = planned
            .folder
            .and_then(|f| folder_ids.get(f).copied())
            .or(top);
        host.credential = credential;
        catalog.add_host(host)?;
        hosts += 1;
    }
    Ok(Summary {
        folder,
        hosts,
        profiles: created,
    })
}

/// The profile to use for `login`: an existing one with the same user and password, or a new
/// free name (`true`).
fn profile_for(
    login: &Login,
    profiles: &[Profile],
    vault: &dyn Vault,
) -> Result<(String, bool), SecretsError> {
    for profile in profiles {
        if profile.user.eq_ignore_ascii_case(&login.user)
            && vault.password(&profile.name)? == login.password.expose()
        {
            return Ok((profile.name.clone(), false));
        }
    }
    let name = free_name(&login.user, profiles.iter().map(|p| p.name.as_str()));
    Ok((name, true))
}

/// `base`, or `base (2)`, `base (3)`… so that no name in `taken` is repeated (case ignored).
pub(crate) fn free_name<'a>(base: &str, taken: impl Iterator<Item = &'a str>) -> String {
    let taken: Vec<String> = taken.map(str::to_lowercase).collect();
    let mut name = base.to_owned();
    let mut n = 2;
    while taken.contains(&name.to_lowercase()) {
        name = format!("{base} ({n})");
        n += 1;
    }
    name
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::MemoryVault;

    fn host(name: &str, folder: Option<usize>, login: Option<(&str, &str)>) -> PlannedHost {
        PlannedHost {
            host: Host::new(name, format!("{name}.lab.test"), Protocol::Rdp),
            folder,
            login: login.map(|(user, password)| Login {
                user: user.into(),
                password: Secret::new(password.into()),
            }),
            user_without_password: false,
        }
    }

    fn plan() -> Plan {
        Plan {
            source: Source::MRemoteNg,
            folders: vec![
                PlannedFolder {
                    name: "Clienti".into(),
                    parent: None,
                },
                PlannedFolder {
                    name: "Rossi".into(),
                    parent: Some(0),
                },
            ],
            hosts: vec![
                host("dc", Some(1), Some(("LAB\\admin", "uno"))),
                host("web", Some(1), Some(("LAB\\admin", "uno"))),
                host("nas", None, Some(("LAB\\admin", "due"))),
                host("pc", Some(0), None),
            ],
            skipped: Vec::new(),
            protected: false,
        }
    }

    #[test]
    fn a_secret_is_never_printed() {
        let login = Login {
            user: "admin".into(),
            password: Secret::new("segreto".into()),
        };
        assert!(!format!("{login:?}").contains("segreto"));
    }

    #[test]
    fn folders_hosts_and_one_profile_per_login_are_created() {
        let mut catalog = Catalog::default();
        catalog.add_folder(text::IMPORT_FOLDER, None).unwrap();
        let mut vault = MemoryVault::default();
        let summary = apply(plan(), &mut catalog, &mut vault).unwrap();

        let folder = format!("{} (2)", text::IMPORT_FOLDER);
        assert_eq!(summary.folder.as_deref(), Some(folder.as_str()));
        assert_eq!((summary.hosts, summary.profiles), (4, 2));
        let profiles = vault.list().unwrap();
        let names: Vec<_> = profiles.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["LAB\\admin", "LAB\\admin (2)"]);
        assert_eq!(vault.password("LAB\\admin (2)").unwrap(), "due");

        let by_name = |name: &str| catalog.hosts().iter().find(|h| h.name == name).unwrap();
        let path = |host: &Host| {
            let mut names = Vec::new();
            let mut folder = host.folder;
            while let Some(id) = folder {
                let f = catalog.folder(id).unwrap();
                names.insert(0, f.name.clone());
                folder = f.parent;
            }
            names.join("/")
        };
        assert_eq!(path(by_name("dc")), format!("{folder}/Clienti/Rossi"));
        assert_eq!(path(by_name("nas")), folder);
        assert_eq!(by_name("web").credential.as_deref(), Some("LAB\\admin"));
        assert_eq!(by_name("nas").credential.as_deref(), Some("LAB\\admin (2)"));
        assert_eq!(by_name("pc").credential, None);
        assert_eq!(plan().logins(), 2);
    }

    #[test]
    fn an_existing_profile_with_the_same_login_is_reused() {
        let mut vault = MemoryVault::default();
        let profile = Profile {
            name: "Admin lab".into(),
            user: "LAB\\admin".into(),
        };
        secrets::create(&mut vault, &profile, "uno").unwrap();
        let mut catalog = Catalog::default();
        let summary = apply(plan(), &mut catalog, &mut vault).unwrap();
        assert_eq!(summary.profiles, 1);
        let dc = catalog.hosts().iter().find(|h| h.name == "dc").unwrap();
        assert_eq!(dc.credential.as_deref(), Some("Admin lab"));
    }

    #[test]
    fn rdp_files_go_to_the_top_level() {
        let mut plan = plan();
        plan.source = Source::RdpFiles;
        plan.folders.clear();
        for host in &mut plan.hosts {
            host.folder = None;
        }
        let mut catalog = Catalog::default();
        let summary = apply(plan, &mut catalog, &mut MemoryVault::default()).unwrap();
        assert_eq!(summary.folder, None);
        assert!(catalog.folders().is_empty());
        assert!(catalog.hosts().iter().all(|h| h.folder.is_none()));
    }

    #[test]
    fn files_of_other_kinds_are_refused() {
        let dir = std::env::temp_dir().join(format!("hostcon-import-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("note.txt");
        std::fs::write(&path, "ciao").unwrap();
        assert!(matches!(
            read_files(&[path]),
            Err(ImportError::UnknownKind { .. })
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

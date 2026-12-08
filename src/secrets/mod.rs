//! Credential profiles: a name, a user and a password, kept in the credential store of the
//! system (Credential Manager on Windows, the Keychain on macOS), per user. Nothing here
//! writes to a file or to a log, and the password never appears in `Debug` output or in
//! error messages.
//! It does not decide which host uses which profile: that is `model` (by profile name).
//! On Windows it also writes, and later removes, the short-lived `TERMSRV/<host>` entry that
//! `mstsc` reads to sign in without asking (see `windows`), and notices when Windows saved
//! new credentials there (`RdpEntry`): it cannot read their password, only their user.

use std::collections::BTreeMap;

use thiserror::Error;

#[cfg(target_os = "macos")]
mod macos;
#[cfg(windows)]
mod windows;

#[cfg(target_os = "macos")]
pub use macos::SystemVault;
#[cfg(windows)]
pub use windows::{
    RdpLogin, WindowsVault, WindowsVault as SystemVault, forget_rdp_login, rdp_entry,
    store_rdp_login,
};

/// Every HostCon entry in the credential store starts with this.
const TARGET_PREFIX: &str = "HostCon/profilo/";

/// A reusable identity. `user` may carry the domain (`DOMINIO\utente` or `utente@dominio`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    pub user: String,
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum SecretsError {
    #[error("profile name is empty")]
    EmptyName,
    #[error("user is empty")]
    EmptyUser,
    #[error("password is empty")]
    EmptyPassword,
    #[error("password is too long")]
    PasswordTooLong,
    #[error("a profile with this name already exists")]
    Duplicate,
    #[error("profile not found")]
    NotFound,
    /// The system error code; never carries the secret.
    #[error("credential store error {0:#010x}")]
    Store(i32),
}

/// The `TERMSRV/<host>` entry at one moment, without its password: enough to see whether
/// Windows saved new credentials for the host («Memorizza credenziali») during a session.
/// Windows never lets a program read the password of such an entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RdpEntry {
    pub user: String,
    /// When it was last written, as Windows counts time.
    pub written: u64,
    /// HostCon's own short-lived entry, removed when the session ends.
    pub hostcon: bool,
}

/// The entry Windows saved for the host between `before` and `after`, if it did: a new or
/// rewritten one that is not HostCon's own.
pub fn saved_by_windows(before: Option<&RdpEntry>, after: Option<RdpEntry>) -> Option<RdpEntry> {
    after.filter(|after| !after.hostcon && before != Some(after))
}

/// The user of a saved entry as a profile writes it: `mstsc` adds `MicrosoftAccount\` to
/// Microsoft accounts.
pub fn profile_user(saved: &str) -> String {
    const PREFIX: &str = "MicrosoftAccount\\";
    let saved = saved.trim();
    match saved.get(..PREFIX.len()) {
        Some(start) if start.eq_ignore_ascii_case(PREFIX) => saved[PREFIX.len()..].to_owned(),
        _ => saved.to_owned(),
    }
}

/// Where profiles live. The real one is `SystemVault`; tests use `MemoryVault`.
pub trait Vault {
    /// Profiles sorted by name, without passwords.
    fn list(&self) -> Result<Vec<Profile>, SecretsError>;
    /// The password of a profile, for the moment a session needs it.
    fn password(&self, name: &str) -> Result<String, SecretsError>;
    /// Creates or overwrites the profile `profile.name`.
    fn write(&mut self, profile: &Profile, password: &str) -> Result<(), SecretsError>;
    fn delete(&mut self, name: &str) -> Result<(), SecretsError>;
    /// The `TERMSRV/<address>` entry `mstsc` would use; `None` where there is none, and on
    /// systems whose RDP client keeps no such entry.
    fn rdp_entry(&self, _address: &str) -> Result<Option<RdpEntry>, SecretsError> {
        Ok(None)
    }
    /// Removes the `TERMSRV/<address>` entry if it is still `seen`, once a profile holds its
    /// credentials; a different one stays.
    fn forget_rdp_entry(&mut self, _address: &str, _seen: &RdpEntry) -> Result<(), SecretsError> {
        Ok(())
    }
}

/// Creates a profile; refuses a name already in use.
pub fn create(
    vault: &mut dyn Vault,
    profile: &Profile,
    password: &str,
) -> Result<(), SecretsError> {
    let profile = cleaned(profile)?;
    if password.is_empty() {
        return Err(SecretsError::EmptyPassword);
    }
    if exists(vault, &profile.name)? {
        return Err(SecretsError::Duplicate);
    }
    vault.write(&profile, password)
}

/// Changes the profile called `old_name`. `password: None` keeps the saved one.
pub fn update(
    vault: &mut dyn Vault,
    old_name: &str,
    profile: &Profile,
    password: Option<&str>,
) -> Result<(), SecretsError> {
    let profile = cleaned(profile)?;
    let renamed = !same_name(old_name, &profile.name);
    if renamed && exists(vault, &profile.name)? {
        return Err(SecretsError::Duplicate);
    }
    let password = match password.filter(|p| !p.is_empty()) {
        Some(typed) => typed.to_owned(),
        None => vault.password(old_name)?,
    };
    vault.write(&profile, &password)?;
    if renamed {
        vault.delete(old_name)?;
    }
    Ok(())
}

/// Removes every profile, for the uninstaller (`hostcon.exe --forget-profiles`) when the
/// user chooses to take their data away too. Returns how many went.
pub fn delete_all(vault: &mut dyn Vault) -> Result<usize, SecretsError> {
    let profiles = vault.list()?;
    for profile in &profiles {
        vault.delete(&profile.name)?;
    }
    Ok(profiles.len())
}

fn cleaned(profile: &Profile) -> Result<Profile, SecretsError> {
    let name = profile.name.trim();
    let user = profile.user.trim();
    if name.is_empty() {
        return Err(SecretsError::EmptyName);
    }
    if user.is_empty() {
        return Err(SecretsError::EmptyUser);
    }
    Ok(Profile {
        name: name.to_owned(),
        user: user.to_owned(),
    })
}

/// The credential store compares target names without case.
fn same_name(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

fn exists(vault: &dyn Vault, name: &str) -> Result<bool, SecretsError> {
    Ok(vault.list()?.iter().any(|p| same_name(&p.name, name)))
}

/// Profiles in memory, for tests and for runs that must not touch the real store.
#[derive(Default)]
pub struct MemoryVault {
    /// Keyed by lowercase name, like the real store.
    entries: BTreeMap<String, (Profile, String)>,
    /// `TERMSRV/<address>` entries, keyed by address.
    pub rdp: BTreeMap<String, RdpEntry>,
}

impl Vault for MemoryVault {
    fn list(&self) -> Result<Vec<Profile>, SecretsError> {
        Ok(self.entries.values().map(|(p, _)| p.clone()).collect())
    }

    fn password(&self, name: &str) -> Result<String, SecretsError> {
        self.entries
            .get(&name.to_lowercase())
            .map(|(_, password)| password.clone())
            .ok_or(SecretsError::NotFound)
    }

    fn write(&mut self, profile: &Profile, password: &str) -> Result<(), SecretsError> {
        self.entries.insert(
            profile.name.to_lowercase(),
            (profile.clone(), password.to_owned()),
        );
        Ok(())
    }

    fn delete(&mut self, name: &str) -> Result<(), SecretsError> {
        self.entries
            .remove(&name.to_lowercase())
            .map(|_| ())
            .ok_or(SecretsError::NotFound)
    }

    fn rdp_entry(&self, address: &str) -> Result<Option<RdpEntry>, SecretsError> {
        Ok(self.rdp.get(address.trim()).cloned())
    }

    fn forget_rdp_entry(&mut self, address: &str, seen: &RdpEntry) -> Result<(), SecretsError> {
        if self.rdp.get(address.trim()) == Some(seen) {
            self.rdp.remove(address.trim());
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(name: &str, user: &str) -> Profile {
        Profile {
            name: name.into(),
            user: user.into(),
        }
    }

    #[test]
    fn delete_all_empties_the_vault() {
        let mut vault = MemoryVault::default();
        create(&mut vault, &profile("Uno", "a"), "p1").unwrap();
        create(&mut vault, &profile("Due", "b"), "p2").unwrap();
        assert_eq!(delete_all(&mut vault), Ok(2));
        assert!(vault.list().unwrap().is_empty());
        assert_eq!(delete_all(&mut vault), Ok(0));
    }

    #[test]
    fn create_trims_and_refuses_incomplete_or_duplicate_profiles() {
        let mut vault = MemoryVault::default();
        create(&mut vault, &profile(" Admin ", r" LAB\admin "), "pw").unwrap();
        assert_eq!(vault.list().unwrap(), [profile("Admin", r"LAB\admin")]);

        assert_eq!(
            create(&mut vault, &profile("admin", "x"), "pw"),
            Err(SecretsError::Duplicate)
        );
        assert_eq!(
            create(&mut vault, &profile(" ", "x"), "pw"),
            Err(SecretsError::EmptyName)
        );
        assert_eq!(
            create(&mut vault, &profile("B", " "), "pw"),
            Err(SecretsError::EmptyUser)
        );
        assert_eq!(
            create(&mut vault, &profile("B", "x"), ""),
            Err(SecretsError::EmptyPassword)
        );
    }

    #[test]
    fn update_keeps_the_password_unless_a_new_one_is_typed() {
        let mut vault = MemoryVault::default();
        create(&mut vault, &profile("Admin", "a"), "first").unwrap();

        update(&mut vault, "Admin", &profile("Admin", "b"), None).unwrap();
        assert_eq!(vault.list().unwrap(), [profile("Admin", "b")]);
        assert_eq!(vault.password("Admin").unwrap(), "first");

        update(&mut vault, "Admin", &profile("Admin", "b"), Some("second")).unwrap();
        assert_eq!(vault.password("Admin").unwrap(), "second");
    }

    #[test]
    fn update_renames_and_refuses_a_name_already_taken() {
        let mut vault = MemoryVault::default();
        create(&mut vault, &profile("Admin", "a"), "pw").unwrap();
        create(&mut vault, &profile("Root", "root"), "pw2").unwrap();

        assert_eq!(
            update(&mut vault, "Admin", &profile("root", "a"), None),
            Err(SecretsError::Duplicate)
        );
        update(&mut vault, "Admin", &profile("Dominio", "a"), None).unwrap();
        let names: Vec<_> = vault.list().unwrap().into_iter().map(|p| p.name).collect();
        assert_eq!(names, ["Dominio", "Root"]);
        assert_eq!(vault.password("Dominio").unwrap(), "pw");
        assert_eq!(vault.password("Admin"), Err(SecretsError::NotFound));

        // Changing only the case of the name is a rename of the same entry, not a duplicate.
        update(&mut vault, "Dominio", &profile("DOMINIO", "a"), None).unwrap();
        assert_eq!(vault.password("dominio").unwrap(), "pw");
    }

    fn entry(user: &str, written: u64, hostcon: bool) -> RdpEntry {
        RdpEntry {
            user: user.into(),
            written,
            hostcon,
        }
    }

    #[test]
    fn only_an_entry_windows_wrote_during_the_session_counts_as_saved() {
        let ours = entry("vecchio", 1, true);
        let saved = entry("nuovo", 2, false);
        // HostCon's entry replaced by the one «Memorizza credenziali» wrote.
        assert_eq!(
            saved_by_windows(Some(&ours), Some(saved.clone())),
            Some(saved.clone())
        );
        // Saved where there was nothing (the embedded control writes no entry of its own).
        assert_eq!(
            saved_by_windows(None, Some(saved.clone())),
            Some(saved.clone())
        );
        // An entry saved earlier and left as it was: nothing new.
        assert_eq!(saved_by_windows(Some(&saved), Some(saved.clone())), None);
        // The same entry saved again with a new password: new.
        let again = entry("nuovo", 3, false);
        assert_eq!(
            saved_by_windows(Some(&saved), Some(again.clone())),
            Some(again)
        );
        // HostCon's own (another session to the same host rewrote it), or nothing at all.
        let rewritten = entry("vecchio", 4, true);
        assert_eq!(saved_by_windows(Some(&ours), Some(rewritten)), None);
        assert_eq!(saved_by_windows(Some(&ours), None), None);
    }

    #[test]
    fn a_microsoft_account_loses_its_prefix_in_the_profile() {
        assert_eq!(
            profile_user(r"MicrosoftAccount\a@outlook.it"),
            "a@outlook.it"
        );
        assert_eq!(
            profile_user(r"microsoftaccount\a@outlook.it"),
            "a@outlook.it"
        );
        assert_eq!(profile_user(r" LAB\admin "), r"LAB\admin");
        assert_eq!(profile_user("é"), "é");
    }

    #[test]
    fn errors_never_show_the_password() {
        let error = SecretsError::Store(-2147023728);
        assert!(!format!("{error} {error:?}").contains("pw"));
    }
}

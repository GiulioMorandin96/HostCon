//! Credential profiles: a name, a user and a password, kept in the Windows credential store
//! (Credential Manager, per Windows user). Nothing here writes to a file or to a log, and the
//! password never appears in `Debug` output or in error messages.
//! It does not decide which host uses which profile: that is `model` (by profile name).
//! It also writes, and later removes, the short-lived `TERMSRV/<host>` entry that `mstsc`
//! reads to sign in without asking.
//!
//! This module declares `unsafe`: it calls the Win32 credential API.
#![allow(unsafe_code)]

use std::collections::BTreeMap;

use thiserror::Error;
use windows::Win32::Foundation::{ERROR_NOT_FOUND, FILETIME};
use windows::Win32::Security::Credentials::{
    CRED_FLAGS, CRED_PERSIST, CRED_PERSIST_LOCAL_MACHINE, CRED_PERSIST_SESSION, CRED_TYPE,
    CRED_TYPE_DOMAIN_PASSWORD, CRED_TYPE_GENERIC, CREDENTIALW, CredDeleteW, CredEnumerateW,
    CredFree, CredReadW, CredWriteW,
};
use windows::core::{HSTRING, PCWSTR, PWSTR};

/// Every HostCon entry in the credential store starts with this.
const TARGET_PREFIX: &str = "HostCon/profilo/";
/// Limit of the credential store for a generic credential blob, in bytes.
const MAX_PASSWORD_BYTES: usize = 5 * 512;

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
    /// The Windows error code; never carries the secret.
    #[error("credential store error {0:#010x}")]
    Store(i32),
}

/// Where profiles live. The real one is `WindowsVault`; tests use `MemoryVault`.
pub trait Vault {
    /// Profiles sorted by name, without passwords.
    fn list(&self) -> Result<Vec<Profile>, SecretsError>;
    /// The password of a profile, for the moment a session needs it.
    fn password(&self, name: &str) -> Result<String, SecretsError>;
    /// Creates or overwrites the profile `profile.name`.
    fn write(&mut self, profile: &Profile, password: &str) -> Result<(), SecretsError>;
    fn delete(&mut self, name: &str) -> Result<(), SecretsError>;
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
}

/// The Windows credential store of the current user.
#[derive(Default)]
pub struct WindowsVault;

fn target(name: &str) -> HSTRING {
    HSTRING::from(format!("{TARGET_PREFIX}{name}"))
}

fn store_error(error: windows::core::Error) -> SecretsError {
    if error.code() == ERROR_NOT_FOUND.to_hresult() {
        SecretsError::NotFound
    } else {
        SecretsError::Store(error.code().0)
    }
}

/// Frees a buffer returned by the credential API when dropped.
struct CredBuffer(*const core::ffi::c_void);

impl Drop for CredBuffer {
    fn drop(&mut self) {
        // SAFETY: the pointer came from CredReadW / CredEnumerateW and is freed exactly once.
        unsafe { CredFree(self.0) };
    }
}

impl Vault for WindowsVault {
    fn list(&self) -> Result<Vec<Profile>, SecretsError> {
        let filter = HSTRING::from(format!("{TARGET_PREFIX}*"));
        let mut count = 0u32;
        let mut entries: *mut *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: both out-pointers are valid for the call; on success `entries` points to
        // `count` credential pointers owned by the system until CredFree.
        let listed = unsafe { CredEnumerateW(&filter, None, &mut count, &mut entries) };
        match listed.map_err(store_error) {
            Ok(()) => {}
            Err(SecretsError::NotFound) => return Ok(Vec::new()),
            Err(other) => return Err(other),
        }
        let _buffer = CredBuffer(entries.cast());
        let mut profiles = Vec::new();
        for index in 0..count as usize {
            // SAFETY: `index < count`, and every element is a valid CREDENTIALW whose strings
            // are NUL-terminated and live as long as `_buffer`.
            let (target, user) = unsafe {
                let credential = &**entries.add(index);
                (
                    credential.TargetName.to_string(),
                    if credential.UserName.is_null() {
                        Ok(String::new())
                    } else {
                        credential.UserName.to_string()
                    },
                )
            };
            if let (Ok(target), Ok(user)) = (target, user)
                && let Some(name) = target.strip_prefix(TARGET_PREFIX)
            {
                profiles.push(Profile {
                    name: name.to_owned(),
                    user,
                });
            }
        }
        profiles.sort_by_key(|p| p.name.to_lowercase());
        Ok(profiles)
    }

    fn password(&self, name: &str) -> Result<String, SecretsError> {
        let mut credential: *mut CREDENTIALW = std::ptr::null_mut();
        // SAFETY: the out-pointer is valid; on success it points to a credential owned by the
        // system until CredFree.
        unsafe { CredReadW(&target(name), CRED_TYPE_GENERIC, None, &mut credential) }
            .map_err(store_error)?;
        let _buffer = CredBuffer(credential.cast());
        // SAFETY: the blob pointer and size describe a readable byte buffer inside the
        // credential, alive as long as `_buffer`.
        let bytes = unsafe {
            let credential = &*credential;
            if credential.CredentialBlob.is_null() {
                &[][..]
            } else {
                std::slice::from_raw_parts(
                    credential.CredentialBlob,
                    credential.CredentialBlobSize as usize,
                )
            }
        };
        let units: Vec<u16> = bytes
            .as_chunks::<2>()
            .0
            .iter()
            .map(|pair| u16::from_le_bytes(*pair))
            .collect();
        Ok(String::from_utf16_lossy(&units))
    }

    fn write(&mut self, profile: &Profile, password: &str) -> Result<(), SecretsError> {
        write_credential(&Entry {
            target: &target(&profile.name),
            kind: CRED_TYPE_GENERIC,
            user: &profile.user,
            password,
            persist: CRED_PERSIST_LOCAL_MACHINE,
            comment: None,
        })
    }

    fn delete(&mut self, name: &str) -> Result<(), SecretsError> {
        delete_credential(&target(name), CRED_TYPE_GENERIC)
    }
}

struct Entry<'a> {
    target: &'a HSTRING,
    kind: CRED_TYPE,
    user: &'a str,
    password: &'a str,
    persist: CRED_PERSIST,
    comment: Option<&'a str>,
}

fn write_credential(entry: &Entry) -> Result<(), SecretsError> {
    // UTF-16, the form Windows tools expect for a password blob.
    let mut blob: Vec<u8> = entry
        .password
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .collect();
    if blob.len() > MAX_PASSWORD_BYTES {
        return Err(SecretsError::PasswordTooLong);
    }
    let user = HSTRING::from(entry.user);
    let comment = entry.comment.map(HSTRING::from);
    let credential = CREDENTIALW {
        Flags: CRED_FLAGS(0),
        Type: entry.kind,
        TargetName: PWSTR(entry.target.as_ptr().cast_mut()),
        Comment: comment
            .as_ref()
            .map_or(PWSTR::null(), |c| PWSTR(c.as_ptr().cast_mut())),
        LastWritten: FILETIME::default(),
        CredentialBlobSize: blob.len() as u32,
        CredentialBlob: blob.as_mut_ptr(),
        Persist: entry.persist,
        AttributeCount: 0,
        Attributes: std::ptr::null_mut(),
        TargetAlias: PWSTR::null(),
        UserName: PWSTR(user.as_ptr().cast_mut()),
    };
    // SAFETY: every pointer in `credential` refers to a local that outlives the call, the
    // strings are NUL-terminated, and CredWriteW only reads them.
    let written = unsafe { CredWriteW(&credential, 0) }.map_err(store_error);
    blob.fill(0);
    written
}

fn delete_credential(target: &HSTRING, kind: CRED_TYPE) -> Result<(), SecretsError> {
    // SAFETY: the target name is a valid NUL-terminated string for the whole call.
    unsafe { CredDeleteW(PCWSTR(target.as_ptr()), kind, None) }.map_err(store_error)
}

/// Comment and user of an entry; `NotFound` when there is no entry. Never reads the password.
fn read_entry(target: &HSTRING, kind: CRED_TYPE) -> Result<EntryInfo, SecretsError> {
    let mut credential: *mut CREDENTIALW = std::ptr::null_mut();
    // SAFETY: the out-pointer is valid; on success it points to a credential owned by the
    // system until CredFree.
    unsafe { CredReadW(target, kind, None, &mut credential) }.map_err(store_error)?;
    let _buffer = CredBuffer(credential.cast());
    // SAFETY: `credential` is valid while `_buffer` lives; comment and user, when present,
    // are NUL-terminated strings inside it.
    let (comment, user) = unsafe {
        let read = |text: PWSTR| {
            if text.is_null() {
                None
            } else {
                text.to_string().ok()
            }
        };
        (
            (read)((*credential).Comment),
            (read)((*credential).UserName),
        )
    };
    Ok(EntryInfo { comment, user })
}

#[derive(Debug, PartialEq, Eq)]
struct EntryInfo {
    comment: Option<String>,
    user: Option<String>,
}

/// `mstsc` saves Microsoft accounts as `MicrosoftAccount\<user>`: same person either way.
fn same_user(a: &str, b: &str) -> bool {
    let plain = |user: &str| {
        let lower = user.trim().to_lowercase();
        lower
            .strip_prefix("microsoftaccount\\")
            .map(str::to_owned)
            .unwrap_or(lower)
    };
    plain(a) == plain(b)
}

/// Marks the `TERMSRV/…` entries written by HostCon, so that only those are ever removed.
const RDP_COMMENT: &str = "HostCon";

/// What happened to the credentials `mstsc` will use for a host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RdpLogin {
    /// HostCon wrote `TERMSRV/<host>`; remove it with `forget_rdp_login` when `mstsc` ends.
    Written,
    /// Windows already had credentials for this host, saved by someone else (for example
    /// «Ricorda credenziali» in `mstsc`): they are left alone and `mstsc` uses them.
    /// `same_user`: they are for the same user as the profile, nothing to tell.
    AlreadySaved { same_user: bool },
}

fn rdp_target(address: &str) -> HSTRING {
    HSTRING::from(format!("TERMSRV/{}", address.trim()))
}

/// Puts user and password where `mstsc` looks for them (`TERMSRV/<address>`), for this
/// Windows logon only. An entry that HostCon did not write is never overwritten.
pub fn store_rdp_login(
    address: &str,
    user: &str,
    password: &str,
    replace_saved: bool,
) -> Result<RdpLogin, SecretsError> {
    let target = rdp_target(address);
    for kind in [CRED_TYPE_DOMAIN_PASSWORD, CRED_TYPE_GENERIC] {
        match read_entry(&target, kind) {
            // The user chose, for this host, that the profile wins: the saved entry goes.
            Ok(entry) if entry.comment.as_deref() != Some(RDP_COMMENT) && replace_saved => {
                delete_credential(&target, kind)?;
            }
            Ok(entry) if entry.comment.as_deref() != Some(RDP_COMMENT) => {
                let same_user = entry.user.is_some_and(|saved| same_user(&saved, user));
                return Ok(RdpLogin::AlreadySaved { same_user });
            }
            Ok(_) | Err(SecretsError::NotFound) => {}
            Err(other) => return Err(other),
        }
    }
    write_credential(&Entry {
        target: &target,
        kind: CRED_TYPE_DOMAIN_PASSWORD,
        user,
        password,
        // Gone at logoff even if HostCon cannot clean up.
        persist: CRED_PERSIST_SESSION,
        comment: Some(RDP_COMMENT),
    })?;
    Ok(RdpLogin::Written)
}

/// Removes `TERMSRV/<address>` if HostCon wrote it; anything else stays.
pub fn forget_rdp_login(address: &str) -> Result<(), SecretsError> {
    let target = rdp_target(address);
    match read_entry(&target, CRED_TYPE_DOMAIN_PASSWORD) {
        Ok(entry) if entry.comment.as_deref() == Some(RDP_COMMENT) => {
            delete_credential(&target, CRED_TYPE_DOMAIN_PASSWORD)
        }
        Ok(_) | Err(SecretsError::NotFound) => Ok(()),
        Err(other) => Err(other),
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

    #[test]
    fn a_microsoft_account_prefix_is_the_same_user() {
        assert!(same_user(r"MicrosoftAccount\rup-dev", "RUP-dev"));
        assert!(same_user(r"LAB\admin", r"lab\Admin"));
        assert!(!same_user(r"LAB\admin", "admin"));
    }

    #[test]
    fn errors_never_show_the_password() {
        let error = SecretsError::Store(-2147023728);
        assert!(!format!("{error} {error:?}").contains("pw"));
    }

    /// Real credential store, fake host (`.invalid` never resolves): run by hand with
    /// `cargo test -- --ignored`.
    #[test]
    #[ignore = "writes to the real Windows credential store"]
    fn rdp_login_is_written_removed_and_replaces_a_saved_entry_only_when_asked() {
        let host = "__hostcon_test__.invalid";
        let target = rdp_target(host);
        let _ = delete_credential(&target, CRED_TYPE_DOMAIN_PASSWORD);

        assert_eq!(
            store_rdp_login(host, "prova", "pw", false).unwrap(),
            RdpLogin::Written
        );
        assert_eq!(
            read_entry(&target, CRED_TYPE_DOMAIN_PASSWORD)
                .unwrap()
                .comment
                .as_deref(),
            Some(RDP_COMMENT)
        );
        // Written again by HostCon: still ours, overwritten.
        assert_eq!(
            store_rdp_login(host, "prova", "pw2", false).unwrap(),
            RdpLogin::Written
        );
        forget_rdp_login(host).unwrap();
        assert_eq!(
            read_entry(&target, CRED_TYPE_DOMAIN_PASSWORD),
            Err(SecretsError::NotFound)
        );

        // An entry saved by someone else stays as it is, and is not removed.
        write_credential(&Entry {
            target: &target,
            kind: CRED_TYPE_DOMAIN_PASSWORD,
            user: "altro",
            password: "x",
            persist: CRED_PERSIST_SESSION,
            comment: None,
        })
        .unwrap();
        assert_eq!(
            store_rdp_login(host, "prova", "pw", false).unwrap(),
            RdpLogin::AlreadySaved { same_user: false }
        );
        assert_eq!(
            store_rdp_login(host, "ALTRO", "pw", false).unwrap(),
            RdpLogin::AlreadySaved { same_user: true }
        );
        forget_rdp_login(host).unwrap();
        assert_eq!(
            read_entry(&target, CRED_TYPE_DOMAIN_PASSWORD)
                .unwrap()
                .comment,
            None
        );

        // With the host option on, the saved entry goes and HostCon's own one takes its place,
        // then is removed like any other.
        assert_eq!(
            store_rdp_login(host, "prova", "pw", true).unwrap(),
            RdpLogin::Written
        );
        let entry = read_entry(&target, CRED_TYPE_DOMAIN_PASSWORD).unwrap();
        assert_eq!(
            (entry.comment.as_deref(), entry.user.as_deref()),
            (Some(RDP_COMMENT), Some("prova"))
        );
        forget_rdp_login(host).unwrap();
        assert_eq!(
            read_entry(&target, CRED_TYPE_DOMAIN_PASSWORD),
            Err(SecretsError::NotFound)
        );
    }

    /// Talks to the real credential store of the current user: run by hand with
    /// `cargo test -- --ignored`. Uses its own entry and removes it.
    #[test]
    #[ignore = "writes to the real Windows credential store"]
    fn windows_vault_round_trip() {
        let mut vault = WindowsVault;
        let name = "__hostcon_test__";
        let _ = vault.delete(name);

        create(&mut vault, &profile(name, r"LAB\prova"), "pässword-ò").unwrap();
        assert!(vault.list().unwrap().contains(&profile(name, r"LAB\prova")));
        assert_eq!(vault.password(name).unwrap(), "pässword-ò");

        update(&mut vault, name, &profile(name, "altro"), None).unwrap();
        assert_eq!(vault.password(name).unwrap(), "pässword-ò");

        vault.delete(name).unwrap();
        assert!(!vault.list().unwrap().iter().any(|p| p.name == name));
        assert_eq!(vault.password(name), Err(SecretsError::NotFound));
    }
}

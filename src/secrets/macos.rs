//! The credential profiles in the login Keychain of the current macOS user, through the
//! `security-framework` crate. A profile is a generic password whose service is
//! `HostCon/profilo/<name>` and whose account is the profile's user: the same names as on
//! Windows (ADR-0009). Listing reads only the attributes, never a password.
//! It does not hold RDP credentials: on macOS Windows App keeps its own.

use security_framework::base::Error as KeychainError;
use security_framework::item::{ItemClass, ItemSearchOptions, Limit};
use security_framework::passwords::{get_generic_password, set_generic_password};

use super::{Profile, SecretsError, TARGET_PREFIX, Vault, same_name};

/// `errSecItemNotFound`.
const ITEM_NOT_FOUND: i32 = -25300;

/// The login Keychain of this Mac.
#[derive(Default)]
pub struct SystemVault;

fn service(name: &str) -> String {
    format!("{TARGET_PREFIX}{name}")
}

fn store_error(error: KeychainError) -> SecretsError {
    match error.code() {
        ITEM_NOT_FOUND => SecretsError::NotFound,
        code => SecretsError::Store(code),
    }
}

impl SystemVault {
    /// The profile as saved: the Keychain compares names with case, Windows without, so a
    /// name is matched without case like on Windows.
    fn find(&self, name: &str) -> Result<Profile, SecretsError> {
        self.list()?
            .into_iter()
            .find(|p| same_name(&p.name, name))
            .ok_or(SecretsError::NotFound)
    }

    /// Removes every entry of the profile, whatever its user.
    fn remove(name: &str) -> Result<(), SecretsError> {
        ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .service(&service(name))
            .delete()
            .map_err(store_error)
    }
}

impl Vault for SystemVault {
    fn list(&self) -> Result<Vec<Profile>, SecretsError> {
        let found = ItemSearchOptions::new()
            .class(ItemClass::generic_password())
            .load_attributes(true)
            .limit(Limit::All)
            .search();
        let results = match found.map_err(store_error) {
            Ok(results) => results,
            Err(SecretsError::NotFound) => return Ok(Vec::new()),
            Err(other) => return Err(other),
        };
        let mut profiles: Vec<Profile> = results
            .iter()
            .filter_map(|result| result.simplify_dict())
            .filter_map(|attributes| {
                let name = attributes.get("svce")?.strip_prefix(TARGET_PREFIX)?;
                Some(Profile {
                    name: name.to_owned(),
                    user: attributes.get("acct").cloned().unwrap_or_default(),
                })
            })
            .collect();
        profiles.sort_by_key(|p| p.name.to_lowercase());
        Ok(profiles)
    }

    fn password(&self, name: &str) -> Result<String, SecretsError> {
        let profile = self.find(name)?;
        let bytes =
            get_generic_password(&service(&profile.name), &profile.user).map_err(store_error)?;
        String::from_utf8(bytes).map_err(|_| SecretsError::NotFound)
    }

    fn write(&mut self, profile: &Profile, password: &str) -> Result<(), SecretsError> {
        // The user is the account of the entry: a new user means a new entry, so the old one
        // goes first. A name that differs only in case is the same profile.
        match self.find(&profile.name) {
            Ok(saved) => Self::remove(&saved.name)?,
            Err(SecretsError::NotFound) => {}
            Err(other) => return Err(other),
        }
        set_generic_password(&service(&profile.name), &profile.user, password.as_bytes())
            .map_err(store_error)
    }

    fn delete(&mut self, name: &str) -> Result<(), SecretsError> {
        let profile = self.find(name)?;
        Self::remove(&profile.name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::secrets::{create, update};

    fn profile(name: &str, user: &str) -> Profile {
        Profile {
            name: name.into(),
            user: user.into(),
        }
    }

    /// Talks to the real login Keychain: run by the macOS job of the CI, or by hand with
    /// `cargo test keychain -- --ignored`. Uses its own entry and removes it.
    #[test]
    #[ignore = "writes to the real Keychain"]
    fn keychain_round_trip() {
        let mut vault = SystemVault;
        let name = "__hostcon_test__";
        let _ = vault.delete(name);

        create(&mut vault, &profile(name, r"LAB\prova"), "pässword-ò").unwrap();
        assert!(vault.list().unwrap().contains(&profile(name, r"LAB\prova")));
        assert_eq!(vault.password(name).unwrap(), "pässword-ò");

        // A new user keeps the password and leaves a single entry.
        update(&mut vault, name, &profile(name, "altro"), None).unwrap();
        assert_eq!(vault.password(name).unwrap(), "pässword-ò");
        let saved: Vec<_> = vault
            .list()
            .unwrap()
            .into_iter()
            .filter(|p| p.name == name)
            .collect();
        assert_eq!(saved, [profile(name, "altro")]);

        // Renamed: the old name is gone.
        let renamed = "__hostcon_test_2__";
        let _ = vault.delete(renamed);
        update(&mut vault, name, &profile(renamed, "altro"), Some("nuova")).unwrap();
        assert_eq!(vault.password(name), Err(SecretsError::NotFound));
        assert_eq!(vault.password(renamed).unwrap(), "nuova");

        vault.delete(renamed).unwrap();
        assert!(!vault.list().unwrap().iter().any(|p| p.name == renamed));
        assert_eq!(vault.password(renamed), Err(SecretsError::NotFound));
    }
}

//! The credential store on macOS. Until the Keychain is wired in (Issue #57) there is none:
//! no profile is listed and none can be saved, so no secret ever lands anywhere else.

use super::{Profile, SecretsError, Vault};

/// The credential store of this Mac (none yet).
#[derive(Default)]
pub struct SystemVault;

impl Vault for SystemVault {
    fn list(&self) -> Result<Vec<Profile>, SecretsError> {
        Ok(Vec::new())
    }

    fn password(&self, _name: &str) -> Result<String, SecretsError> {
        Err(SecretsError::NotFound)
    }

    fn write(&mut self, _profile: &Profile, _password: &str) -> Result<(), SecretsError> {
        Err(SecretsError::Unavailable)
    }

    fn delete(&mut self, _name: &str) -> Result<(), SecretsError> {
        Err(SecretsError::NotFound)
    }
}

//! Decrypts the passwords of an mRemoteNG file, the way mRemoteNG encrypts them: AES-256-GCM
//! with a 16-byte nonce and a key from PBKDF2-HMAC-SHA1 (files since 1.76, `BlockCipherMode =
//! "GCM"`), or AES-128-CBC with the MD5 of the password as key (older files). It only reads:
//! HostCon never encrypts anything with this, and never keeps what it reads on disk.

use aes_gcm::aead::consts::U16;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::aes::Aes256;
use aes_gcm::{AesGcm, Nonce};
use base64::Engine;
use base64::engine::general_purpose::STANDARD;
use cbc::cipher::block_padding::Pkcs7;
use cbc::cipher::{BlockModeDecrypt, KeyIvInit};
use md5::{Digest, Md5};
use sha1::Sha1;

/// The password mRemoteNG uses when the user set none.
pub const DEFAULT_PASSWORD: &str = "mR3m";

const SALT: usize = 16;
const NONCE: usize = 16;
const TAG: usize = 16;
const BLOCK: usize = 16;

/// How a file encrypts its passwords.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Cipher {
    Gcm { iterations: u32 },
    Cbc,
}

/// The text behind `encrypted` (Base64), or `None` when it cannot be read with `password`.
pub fn decrypt(cipher: Cipher, encrypted: &str, password: &str) -> Option<String> {
    let data = STANDARD.decode(encrypted.trim()).ok()?;
    let plain = match cipher {
        Cipher::Gcm { iterations } => gcm(&data, password, iterations)?,
        Cipher::Cbc => cbc(&data, password)?,
    };
    String::from_utf8(plain).ok()
}

/// salt (16) ‖ nonce (16) ‖ ciphertext ‖ tag (16); the salt is also the associated data.
fn gcm(data: &[u8], password: &str, iterations: u32) -> Option<Vec<u8>> {
    if data.len() < SALT + NONCE + TAG || iterations == 0 {
        return None;
    }
    let (salt, rest) = data.split_at(SALT);
    let (nonce, body) = rest.split_at(NONCE);
    let mut key = [0u8; 32];
    pbkdf2::pbkdf2_hmac::<Sha1>(password.as_bytes(), salt, iterations, &mut key);
    let cipher = AesGcm::<Aes256, U16>::new_from_slice(&key).ok()?;
    let nonce = Nonce::<U16>::try_from(nonce).ok()?;
    cipher
        .decrypt(
            &nonce,
            Payload {
                msg: body,
                aad: salt,
            },
        )
        .ok()
}

/// IV (16) ‖ ciphertext, padded with PKCS#7.
fn cbc(data: &[u8], password: &str) -> Option<Vec<u8>> {
    if data.len() < 2 * BLOCK || !data.len().is_multiple_of(BLOCK) {
        return None;
    }
    let (iv, body) = data.split_at(BLOCK);
    let key = Md5::digest(password.as_bytes());
    let decryptor = cbc::Decryptor::<aes::Aes128>::new_from_slices(&key, iv).ok()?;
    let mut buffer = body.to_vec();
    let plain = decryptor.decrypt_padded::<Pkcs7>(&mut buffer).ok()?;
    Some(plain.to_vec())
}

#[cfg(test)]
mod tests {
    use super::*;
    use cbc::cipher::BlockModeEncrypt;

    /// A password from the public sample file of a well-known security training box (no real
    /// account): encrypted by mRemoteNG 1.76 with the default password, 1000 iterations.
    const SAMPLE: &str =
        "aEWNFV5uGcjUHF0uS17QTdT9kVqtKCPeoC0Nw5dmaPFjNQ2kt/zO5xDqE4HdVmHAowVRdC7emf7lWWA10dQKiw==";

    #[test]
    fn a_gcm_password_written_by_mremoteng_is_read() {
        let cipher = Cipher::Gcm { iterations: 1000 };
        assert_eq!(
            decrypt(cipher, SAMPLE, DEFAULT_PASSWORD).as_deref(),
            Some("thXLHM96BeKL0ER2")
        );
    }

    #[test]
    fn a_wrong_password_or_damaged_text_reads_nothing() {
        let cipher = Cipher::Gcm { iterations: 1000 };
        assert_eq!(decrypt(cipher, SAMPLE, "altra"), None);
        assert_eq!(decrypt(cipher, "non base64!", DEFAULT_PASSWORD), None);
        assert_eq!(decrypt(cipher, "", DEFAULT_PASSWORD), None);
        assert_eq!(decrypt(Cipher::Cbc, SAMPLE, DEFAULT_PASSWORD), None);
    }

    #[test]
    fn an_old_cbc_password_is_read() {
        // Encrypted here the way old mRemoteNG versions did: MD5 key, IV in front.
        let iv = [7u8; 16];
        let key = Md5::digest(DEFAULT_PASSWORD.as_bytes());
        let encryptor = cbc::Encryptor::<aes::Aes128>::new_from_slices(&key, &iv).unwrap();
        let mut buffer = [0u8; 32];
        let secret = b"vecchia-password";
        buffer[..secret.len()].copy_from_slice(secret);
        let body = encryptor
            .encrypt_padded::<Pkcs7>(&mut buffer, secret.len())
            .unwrap()
            .to_vec();
        let text = STANDARD.encode([iv.as_slice(), &body].concat());
        assert_eq!(
            decrypt(Cipher::Cbc, &text, DEFAULT_PASSWORD).as_deref(),
            Some("vecchia-password")
        );
    }
}

//! Versioned, authenticated session envelopes. The passphrase stays in memory.
use std::num::NonZeroU32;

use ring::{
    aead, pbkdf2,
    rand::{SecureRandom, SystemRandom},
};

const MAGIC: &[u8] = b"CCSS1";
const AAD: &[u8] = b"cc-switch/session-sync/v1";

pub(super) struct SessionKey(aead::LessSafeKey);

pub(super) fn random_salt() -> Result<[u8; 16], String> {
    let mut salt = [0; 16];
    SystemRandom::new()
        .fill(&mut salt)
        .map_err(|_| "Failed to generate session encryption salt")?;
    Ok(salt)
}

impl SessionKey {
    pub(super) fn derive(passphrase: &str, salt: &[u8]) -> Result<Self, String> {
        if passphrase.chars().count() < 12 || salt.len() != 16 {
            return Err("Use a shared session passphrase of at least 12 characters".into());
        }
        let mut key = [0; 32];
        pbkdf2::derive(
            pbkdf2::PBKDF2_HMAC_SHA256,
            NonZeroU32::new(600_000).unwrap(),
            salt,
            passphrase.as_bytes(),
            &mut key,
        );
        let key = aead::UnboundKey::new(&aead::AES_256_GCM, &key)
            .map_err(|_| "Failed to initialize session encryption")?;
        Ok(Self(aead::LessSafeKey::new(key)))
    }

    pub(super) fn seal(&self, bytes: &[u8]) -> Result<Vec<u8>, String> {
        let mut nonce = [0; 12];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| "Failed to generate session encryption nonce")?;
        let mut encrypted = bytes.to_vec();
        self.0
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(AAD),
                &mut encrypted,
            )
            .map_err(|_| "Failed to encrypt session")?;
        let mut result = Vec::with_capacity(MAGIC.len() + nonce.len() + encrypted.len());
        result.extend_from_slice(MAGIC);
        result.extend_from_slice(&nonce);
        result.extend_from_slice(&encrypted);
        Ok(result)
    }

    pub(super) fn open(&self, bytes: &[u8]) -> Result<Vec<u8>, String> {
        if bytes.len() < MAGIC.len() + 12 + aead::AES_256_GCM.tag_len() || !bytes.starts_with(MAGIC)
        {
            return Err("Invalid encrypted session envelope".into());
        }
        let nonce: [u8; 12] = bytes[MAGIC.len()..MAGIC.len() + 12].try_into().unwrap();
        let mut encrypted = bytes[MAGIC.len() + 12..].to_vec();
        self.0
            .open_in_place(
                aead::Nonce::assume_unique_for_key(nonce),
                aead::Aad::from(AAD),
                &mut encrypted,
            )
            .map(|plain| plain.to_vec())
            .map_err(|_| "Unable to decrypt sessions. Check the shared session passphrase".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authenticates_ciphertext_and_passphrase_and_randomizes_envelopes() {
        let salt = random_salt().unwrap();
        let key = SessionKey::derive("shared test passphrase", &salt).unwrap();
        let encrypted = key.seal(b"private conversation").unwrap();
        assert_eq!(key.open(&encrypted).unwrap(), b"private conversation");
        assert_ne!(encrypted, key.seal(b"private conversation").unwrap());
        let wrong = SessionKey::derive("another test passphrase", &salt).unwrap();
        assert!(wrong.open(&encrypted).is_err());
        let mut damaged = encrypted;
        *damaged.last_mut().unwrap() ^= 1;
        assert!(key.open(&damaged).is_err());
        assert!(key.open(b"CCSS1").is_err());
        assert!(SessionKey::derive("short", &salt).is_err());
    }
}

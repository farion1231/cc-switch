//! AES-256-GCM encryption/decryption for cloud sync artifacts (WebDAV / S3).
//!
//! File format: `HEADER(15) || SALT(16) || NONCE(12) || CIPHERTEXT+TAG(variable)`
//! - Header: `CCSWITCH ENC v2`
//! - Key derivation: PBKDF2-HMAC-SHA256 (600,000 iterations) -> 256-bit AES key
//! - AAD: `HEADER || SALT` (authenticates format version and salt)
//! - Uses `ring` crate (already a transitive dependency via rustls).

use std::num::NonZeroU32;

use ring::aead::{
    Aad, BoundKey, Nonce, NonceSequence, OpeningKey, SealingKey, UnboundKey, AES_256_GCM, NONCE_LEN,
};
use ring::error::Unspecified;
use ring::pbkdf2;
use ring::rand::{SecureRandom, SystemRandom};

const SALT_LEN: usize = 16;
const KEY_LEN: usize = 32;
const TAG_LEN: usize = 16;
const HEADER_PREFIX: &[u8] = b"CCSWITCH ENC ";
const HEADER: &[u8] = b"CCSWITCH ENC v2";
const PBKDF2_ITERATIONS: NonZeroU32 = NonZeroU32::new(600_000).unwrap();

/// Byte overhead added by [`encrypt`] (`HEADER || SALT || NONCE || TAG`).
pub const ENCRYPTION_OVERHEAD: usize = HEADER.len() + SALT_LEN + NONCE_LEN + TAG_LEN;

/// A simple nonce sequence that returns the nonce once then errors.
struct SingleNonce {
    nonce: Option<[u8; NONCE_LEN]>,
}

impl SingleNonce {
    fn new(nonce_bytes: [u8; NONCE_LEN]) -> Self {
        Self {
            nonce: Some(nonce_bytes),
        }
    }
}

impl NonceSequence for SingleNonce {
    fn advance(&mut self) -> Result<Nonce, Unspecified> {
        let bytes = self.nonce.take().ok_or(Unspecified)?;
        Ok(Nonce::assume_unique_for_key(bytes))
    }
}

/// Derive a 256-bit AES key from a passphrase using PBKDF2-HMAC-SHA256.
fn derive_key(salt: &[u8], passphrase: &str) -> [u8; KEY_LEN] {
    let mut key = [0u8; KEY_LEN];
    pbkdf2::derive(
        pbkdf2::PBKDF2_HMAC_SHA256,
        PBKDF2_ITERATIONS,
        salt,
        passphrase.as_bytes(),
        &mut key,
    );
    key
}

fn build_aad(header: &[u8], salt: &[u8]) -> [u8; HEADER.len() + SALT_LEN] {
    let mut aad = [0u8; HEADER.len() + SALT_LEN];
    aad[..HEADER.len()].copy_from_slice(header);
    aad[HEADER.len()..].copy_from_slice(salt);
    aad
}

/// Encrypt data with a passphrase. Returns `header || salt || nonce || ciphertext+tag`.
pub fn encrypt(data: &[u8], passphrase: &str) -> Result<Vec<u8>, String> {
    let rng = SystemRandom::new();

    let mut salt = [0u8; SALT_LEN];
    rng.fill(&mut salt).map_err(|_| "Failed to generate salt")?;

    let mut nonce_bytes = [0u8; NONCE_LEN];
    rng.fill(&mut nonce_bytes)
        .map_err(|_| "Failed to generate nonce")?;

    let key_bytes = derive_key(&salt, passphrase);
    let unbound_key = UnboundKey::new(&AES_256_GCM, &key_bytes)
        .map_err(|e| format!("Failed to create key: {e}"))?;
    let mut sealing_key = SealingKey::new(unbound_key, SingleNonce::new(nonce_bytes));

    let aad = build_aad(HEADER, &salt);
    let mut ciphertext = data.to_vec();
    sealing_key
        .seal_in_place_append_tag(Aad::from(&aad), &mut ciphertext)
        .map_err(|e| format!("Encryption failed: {e}"))?;

    let mut output = Vec::with_capacity(HEADER.len() + SALT_LEN + NONCE_LEN + ciphertext.len());
    output.extend_from_slice(HEADER);
    output.extend_from_slice(&salt);
    output.extend_from_slice(&nonce_bytes);
    output.extend(ciphertext);
    Ok(output)
}

/// Decrypt data with a passphrase. Expects `header || salt || nonce || ciphertext+tag`.
pub fn decrypt(data: &[u8], passphrase: &str) -> Result<Vec<u8>, String> {
    let header_len = HEADER.len();
    if data.len() < header_len || &data[..header_len] != HEADER {
        return Err(
            "Unsupported or invalid encryption header — expected CCSWITCH ENC v2".to_string(),
        );
    }

    let min_len = header_len + SALT_LEN + NONCE_LEN + TAG_LEN;
    if data.len() < min_len {
        return Err("Data too short to be a valid encrypted artifact".to_string());
    }

    let salt = &data[header_len..header_len + SALT_LEN];
    let nonce_bytes: [u8; NONCE_LEN] = data
        [header_len + SALT_LEN..header_len + SALT_LEN + NONCE_LEN]
        .try_into()
        .map_err(|_| "Invalid nonce length")?;
    let mut ciphertext = data[header_len + SALT_LEN + NONCE_LEN..].to_vec();

    let key_bytes = derive_key(salt, passphrase);
    let unbound_key = UnboundKey::new(&AES_256_GCM, &key_bytes)
        .map_err(|e| format!("Failed to create key: {e}"))?;
    let mut opening_key = OpeningKey::new(unbound_key, SingleNonce::new(nonce_bytes));

    let aad = build_aad(HEADER, salt);
    let plaintext = opening_key
        .open_in_place(Aad::from(&aad), &mut ciphertext)
        .map_err(|e| format!("Decryption failed (wrong key?): {e}"))?;
    Ok(plaintext.to_vec())
}

/// Check if data starts with a CC Switch encryption header (`CCSWITCH ENC ...`).
pub fn is_encrypted(data: &[u8]) -> bool {
    data.starts_with(HEADER_PREFIX)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn encrypt_decrypt_roundtrip() {
        let data = b"hello webdav encryption";
        let passphrase = "my-secret-key";
        let encrypted = encrypt(data, passphrase).unwrap();
        assert!(is_encrypted(&encrypted));
        assert!(encrypted.starts_with(b"CCSWITCH ENC v2"));
        let decrypted = decrypt(&encrypted, passphrase).unwrap();
        assert_eq!(decrypted, data);
    }

    #[test]
    fn empty_plaintext_roundtrip() {
        let encrypted = encrypt(b"", "passphrase").unwrap();
        assert!(is_encrypted(&encrypted));
        assert_eq!(decrypt(&encrypted, "passphrase").unwrap(), b"");
    }

    #[test]
    fn encrypt_produces_unique_ciphertexts() {
        let first = encrypt(b"same payload", "same-key").unwrap();
        let second = encrypt(b"same payload", "same-key").unwrap();
        assert_ne!(first, second);
    }

    #[test]
    fn wrong_key_fails() {
        let data = b"secret data";
        let encrypted = encrypt(data, "correct-key").unwrap();
        let result = decrypt(&encrypted, "wrong-key");
        assert!(result.is_err());
    }

    #[test]
    fn tampered_payload_fails() {
        let mut encrypted = encrypt(b"integrity test", "passphrase").unwrap();
        let last = encrypted.len() - 1;
        encrypted[last] ^= 0x01;
        assert!(decrypt(&encrypted, "passphrase").is_err());
    }

    #[test]
    fn unsupported_version_detected_as_encrypted_and_rejected() {
        let mut legacy = b"CCSWITCH ENC v1".to_vec();
        legacy.extend_from_slice(&[0u8; 64]);
        assert!(is_encrypted(&legacy));
        let err = decrypt(&legacy, "passphrase").unwrap_err();
        assert!(err.contains("CCSWITCH ENC v2"));
    }

    #[test]
    fn unencrypted_data_detected() {
        assert!(!is_encrypted(b"plain text"));
        assert!(!is_encrypted(b""));
    }
}

//! AES-256-GCM encryption for provider keys at rest.

use aes_gcm::aead::{Aead, KeyInit, OsRng};
use aes_gcm::{AeadCore, Aes256Gcm, Nonce};
use base64::Engine;

#[derive(Debug, thiserror::Error)]
pub enum CryptoError {
    #[error("encryption key must be 32 bytes of base64, got {0} bytes")]
    BadKeyLength(usize),
    #[error("encryption key is not valid base64: {0}")]
    BadBase64(#[from] base64::DecodeError),
    #[error("encryption failed")]
    Encrypt,
    #[error("decryption failed")]
    Decrypt,
    #[error("nonce must be 12 bytes, got {0}")]
    BadNonce(usize),
}

/// Holds the AES-256-GCM cipher used to seal provider keys.
#[derive(Clone)]
pub struct Crypto {
    cipher: Aes256Gcm,
}

impl Crypto {
    /// Build from a base64-encoded 32-byte key (env `TOWNCOMPUTE_KEY_ENC_KEY`).
    pub fn from_base64(key_b64: &str) -> Result<Self, CryptoError> {
        let key = base64::engine::general_purpose::STANDARD.decode(key_b64.trim())?;
        if key.len() != 32 {
            return Err(CryptoError::BadKeyLength(key.len()));
        }
        Ok(Self {
            cipher: Aes256Gcm::new_from_slice(&key).expect("32-byte key"),
        })
    }

    /// Encrypt plaintext, returning `(ciphertext, 12-byte nonce)`.
    pub fn encrypt(&self, plaintext: &[u8]) -> Result<(Vec<u8>, Vec<u8>), CryptoError> {
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let ciphertext = self
            .cipher
            .encrypt(&nonce, plaintext)
            .map_err(|_| CryptoError::Encrypt)?;
        Ok((ciphertext, nonce.to_vec()))
    }

    /// Decrypt ciphertext with its nonce.
    pub fn decrypt(&self, ciphertext: &[u8], nonce: &[u8]) -> Result<Vec<u8>, CryptoError> {
        if nonce.len() != 12 {
            return Err(CryptoError::BadNonce(nonce.len()));
        }
        self.cipher
            .decrypt(Nonce::from_slice(nonce), ciphertext)
            .map_err(|_| CryptoError::Decrypt)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_crypto() -> Crypto {
        let key = base64::engine::general_purpose::STANDARD.encode([7u8; 32]);
        Crypto::from_base64(&key).unwrap()
    }

    #[test]
    fn round_trip() {
        let crypto = test_crypto();
        let plaintext = b"sk-test-1234567890";
        let (ciphertext, nonce) = crypto.encrypt(plaintext).unwrap();
        assert_ne!(ciphertext, plaintext);
        assert_eq!(crypto.decrypt(&ciphertext, &nonce).unwrap(), plaintext);
    }

    #[test]
    fn wrong_key_fails() {
        let key = base64::engine::general_purpose::STANDARD.encode([9u8; 32]);
        let (ciphertext, nonce) = test_crypto().encrypt(b"secret").unwrap();
        assert!(Crypto::from_base64(&key)
            .unwrap()
            .decrypt(&ciphertext, &nonce)
            .is_err());
    }

    #[test]
    fn rejects_bad_key_length() {
        let key = base64::engine::general_purpose::STANDARD.encode([1u8; 16]);
        assert!(matches!(
            Crypto::from_base64(&key),
            Err(CryptoError::BadKeyLength(16))
        ));
    }
}

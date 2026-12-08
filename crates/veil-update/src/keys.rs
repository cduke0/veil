//! The release signing key pair. The public key is 64 hex digits, as compiled
//! into the app. The private key is a line of text,
//! `veil-update-secret-key-v1:<64 hex digits>`, kept in a file or a CI secret;
//! it never appears in `Debug` output, errors or logs.

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use zeroize::Zeroizing;

use crate::hex;

/// How a private key's text starts.
pub const SECRET_KEY_PREFIX: &str = "veil-update-secret-key-v1:";

#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum KeyError {
    #[error("not a Veil update public key (64 hex digits)")]
    BadPublic,
    #[error("not a Veil update signing key (veil-update-secret-key-v1:<64 hex digits>)")]
    BadSecret,
}

/// Verifies release signatures.
#[derive(Clone, Copy, PartialEq, Eq)]
pub struct PublicKey(VerifyingKey);

impl PublicKey {
    /// 64 hex digits, surrounding whitespace ignored. Weak (small-order) keys
    /// are refused.
    pub fn from_hex(s: &str) -> Result<Self, KeyError> {
        let bytes: [u8; 32] = hex::decode_array(s.trim()).ok_or(KeyError::BadPublic)?;
        let key = VerifyingKey::from_bytes(&bytes).map_err(|_| KeyError::BadPublic)?;
        if key.is_weak() {
            return Err(KeyError::BadPublic);
        }
        Ok(Self(key))
    }

    pub fn to_hex(&self) -> String {
        hex::encode(self.0.as_bytes())
    }

    /// Does `signature` sign this version and installer hash? Strict
    /// verification: no malleable signatures.
    pub fn verify(&self, version: &str, sha256: &[u8; 32], signature: &[u8; 64]) -> bool {
        let message = crate::signed_message(version, sha256);
        self.0
            .verify_strict(message.as_bytes(), &Signature::from_bytes(signature))
            .is_ok()
    }
}

impl std::fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PublicKey({})", self.to_hex())
    }
}

/// Signs releases. Wiped from memory when dropped.
pub struct SecretKey(SigningKey);

impl SecretKey {
    /// From 32 random bytes (`veil-cli update-keygen` reads them from the OS).
    pub fn from_seed(seed: &[u8; 32]) -> Self {
        Self(SigningKey::from_bytes(seed))
    }

    /// `veil-update-secret-key-v1:<64 hex digits>`; surrounding whitespace
    /// (a trailing newline) is ignored.
    pub fn from_text(text: &str) -> Result<Self, KeyError> {
        let digits = text
            .trim()
            .strip_prefix(SECRET_KEY_PREFIX)
            .ok_or(KeyError::BadSecret)?;
        let seed = Zeroizing::new(hex::decode_array::<32>(digits).ok_or(KeyError::BadSecret)?);
        Ok(Self::from_seed(&seed))
    }

    /// The text form, for writing to a key file.
    pub fn to_text(&self) -> Zeroizing<String> {
        let seed = Zeroizing::new(self.0.to_bytes());
        Zeroizing::new(format!("{SECRET_KEY_PREFIX}{}", hex::encode(seed.as_ref())))
    }

    pub fn public(&self) -> PublicKey {
        PublicKey(self.0.verifying_key())
    }

    /// Signs `veil-update\n<version>\n<sha256 hex>`.
    pub fn sign(&self, version: &str, sha256: &[u8; 32]) -> [u8; 64] {
        let message = crate::signed_message(version, sha256);
        self.0.sign(message.as_bytes()).to_bytes()
    }
}

impl std::fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "SecretKey(public {})", self.public().to_hex())
    }
}

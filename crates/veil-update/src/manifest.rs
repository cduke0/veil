//! `latest.json`: the small file the release workflow attaches to each
//! release, and the checks the app makes before it downloads anything.
//!
//! ```json
//! { "version": "0.2.0",
//!   "url": "https://github.com/cduke0/veil/releases/download/v0.2.0/VeilSetup-0.2.0.exe",
//!   "sha256": "<64 hex digits>",
//!   "signature": "<128 hex digits: Ed25519 over veil-update\n<version>\n<sha256>>",
//!   "notes": "optional, unsigned, not shown" }
//! ```

use serde::{Deserialize, Serialize};

use crate::hex;
use crate::keys::{PublicKey, SecretKey};
use crate::url::allowed_download_url;
use crate::version::{is_newer, parse_version};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub signature: String,
    /// Free text from the release, not covered by the signature. The app
    /// doesn't show it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub notes: Option<String>,
}

/// Why a manifest wasn't accepted. Kinds only: nothing from the manifest.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum ManifestError {
    #[error("the update manifest isn't valid")]
    Malformed,
    #[error("the update's version isn't a release version")]
    BadVersion,
    #[error("the update's download address isn't one of Veil's releases")]
    BadUrl,
    #[error("the update's SHA-256 isn't 64 hex digits")]
    BadHash,
    #[error("the update's signature doesn't match Veil's release key")]
    BadSignature,
}

impl ManifestError {
    /// Failed a trust check (address or signature), as opposed to being
    /// broken.
    pub fn is_untrusted(self) -> bool {
        matches!(self, Self::BadUrl | Self::BadSignature)
    }
}

/// A newer release whose manifest passed every check.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Update {
    pub version: semver::Version,
    pub url: String,
    pub sha256: [u8; 32],
    pub signature: [u8; 64],
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    /// The manifest's version isn't newer than this one.
    UpToDate,
    Available(Update),
}

impl Manifest {
    /// A signed manifest, for `veil-cli update-sign`. Refuses what the app
    /// would refuse.
    pub fn signed(
        key: &SecretKey,
        version: &str,
        url: &str,
        sha256: &[u8; 32],
        notes: Option<String>,
    ) -> Result<Self, ManifestError> {
        parse_version(version).ok_or(ManifestError::BadVersion)?;
        if !allowed_download_url(url) {
            return Err(ManifestError::BadUrl);
        }
        Ok(Self {
            version: version.to_string(),
            url: url.to_string(),
            sha256: hex::encode(sha256),
            signature: hex::encode(&key.sign(version, sha256)),
            notes,
        })
    }

    /// Is the signature `key`'s, over this version and hash? (The version
    /// rule and the address are [`check_manifest`]'s business.)
    pub fn signature_ok(&self, key: &PublicKey) -> bool {
        match (
            hex::decode_array::<32>(&self.sha256),
            hex::decode_array::<64>(&self.signature),
        ) {
            (Some(sha), Some(sig)) => key.verify(&self.version, &sha, &sig),
            _ => false,
        }
    }

    /// Pretty JSON with a trailing newline.
    pub fn to_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(self).unwrap_or_default();
        text.push('\n');
        text
    }
}

/// Reads a manifest and decides: up to date, or a newer release that names
/// one of Veil's own release downloads and is signed by `key`.
pub fn check_manifest(
    bytes: &[u8],
    current: &semver::Version,
    key: &PublicKey,
) -> Result<Check, ManifestError> {
    let text = std::str::from_utf8(bytes).map_err(|_| ManifestError::Malformed)?;
    let text = text.trim_start_matches('\u{feff}');
    let m: Manifest = serde_json::from_str(text).map_err(|_| ManifestError::Malformed)?;
    let version = parse_version(&m.version).ok_or(ManifestError::BadVersion)?;
    if !is_newer(&version, current) {
        return Ok(Check::UpToDate);
    }
    if !allowed_download_url(&m.url) {
        return Err(ManifestError::BadUrl);
    }
    let sha256: [u8; 32] = hex::decode_array(&m.sha256).ok_or(ManifestError::BadHash)?;
    let signature: [u8; 64] = hex::decode_array(&m.signature).ok_or(ManifestError::BadSignature)?;
    if !key.verify(&m.version, &sha256, &signature) {
        return Err(ManifestError::BadSignature);
    }
    Ok(Check::Available(Update {
        version,
        url: m.url,
        sha256,
        signature,
    }))
}

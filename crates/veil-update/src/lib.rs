//! Veil's updater, minus the network and the disk: what a release's
//! `latest.json` says, which addresses the updater may fetch, the version rule
//! (newer only, never a downgrade) and the Ed25519 signature that ties a
//! version to its installer's SHA-256.
//!
//! Shared by the app, which checks (`app/src-tauri/src/update`), and
//! `veil-cli update-sign`, which signs in the release workflow. See
//! docs/app.md#updates and docs/releasing.md#update-signing.

mod hex;
mod keys;
mod manifest;
mod url;
mod version;

pub use keys::{KeyError, PublicKey, SECRET_KEY_PREFIX, SecretKey};
pub use manifest::{Check, Manifest, ManifestError, Update, check_manifest};
/// Release versions (`semver`), as [`parse_version`] reads them.
pub use semver::Version;
pub use url::{allowed_download_url, allowed_redirect, redirect_target, request_parts};
pub use version::{is_newer, parse_version};

/// Where the app asks for the newest release's manifest. GitHub answers with
/// a redirect to the newest *published, non-prerelease* release's asset.
pub const MANIFEST_URL: &str =
    "https://github.com/cduke0/veil/releases/latest/download/latest.json";

/// Every installer URL a manifest names must start with this.
pub const DOWNLOAD_PREFIX: &str = "https://github.com/cduke0/veil/releases/download/";

/// The only hosts a request may be redirected to: GitHub and the hosts it
/// serves release assets from.
pub const ASSET_HOSTS: [&str; 4] = [
    "github.com",
    "objects.githubusercontent.com",
    "release-assets.githubusercontent.com",
    "github-releases.githubusercontent.com",
];

/// Redirects followed per request.
pub const MAX_REDIRECTS: usize = 5;

/// The most a manifest may be.
pub const MANIFEST_MAX_BYTES: u64 = 64 * 1024;

/// The most an installer may be.
pub const INSTALLER_MAX_BYTES: u64 = 200 * 1024 * 1024;

/// Sent with every request: names the program, nothing about the user or PC.
pub const USER_AGENT: &str = "Veil-Updater";

/// The public half of the key that signs Veil's releases (made with
/// `veil-cli update-keygen`; the private half is the release workflow's
/// `VEIL_UPDATE_SIGNING_KEY` secret and the owner's offline copy). A release
/// that changes this can only be installed automatically if it's signed with
/// the old key. See docs/releasing.md#update-signing.
pub const RELEASE_PUBLIC_KEY: &str =
    "1622dc2f0c6059c2d8825913ccc59dcc4fbd5b88de5fc7e37e3d8f4063705dda";

/// The key compiled into this build.
pub fn release_key() -> Result<PublicKey, KeyError> {
    PublicKey::from_hex(RELEASE_PUBLIC_KEY)
}

/// What a signature covers: `veil-update\n<version>\n<sha256 hex>`, the hex
/// in lowercase.
pub fn signed_message(version: &str, sha256: &[u8; 32]) -> String {
    format!("veil-update\n{version}\n{}", hex::encode(sha256))
}

/// The installer's file name for a version (`VeilSetup-0.2.0.exe`), as the
/// release workflow names it and the app saves it.
pub fn installer_file_name(version: &semver::Version) -> String {
    format!("VeilSetup-{version}.exe")
}

/// Lowercase hex.
pub fn to_hex(bytes: &[u8]) -> String {
    hex::encode(bytes)
}

/// A SHA-256 written as 64 hex digits.
pub fn parse_sha256(s: &str) -> Option<[u8; 32]> {
    hex::decode_array(s)
}

/// SHA-256 of a whole buffer.
pub fn sha256(bytes: &[u8]) -> [u8; 32] {
    let mut h = Sha256::new();
    h.update(bytes);
    h.finish()
}

/// SHA-256 over data that arrives in pieces (a download, a file read in chunks).
#[derive(Clone, Default)]
pub struct Sha256(sha2::Sha256);

impl Sha256 {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update(&mut self, chunk: &[u8]) {
        sha2::Digest::update(&mut self.0, chunk);
    }

    pub fn finish(self) -> [u8; 32] {
        sha2::Digest::finalize(self.0).into()
    }
}

#[cfg(test)]
mod tests;

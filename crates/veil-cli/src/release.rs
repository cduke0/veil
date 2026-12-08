//! Release signing for the app's updater: `update-keygen` makes the key pair
//! once, `update-sign` writes a release's `latest.json` (the release workflow
//! runs it). See docs/releasing.md#update-signing.
//!
//! The private key is read from a file or an environment variable, kept in
//! wiped memory, and never printed, logged or put in an error.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use anyhow::{Context as _, Result, bail};
use serde::Serialize;
use veil_update::{INSTALLER_MAX_BYTES, Manifest, ManifestError, SecretKey, Sha256};
use zeroize::Zeroizing;

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Keygen {
    pub public_key: String,
    pub key_file: PathBuf,
}

/// Writes a new private key to `out` (never over an existing file) and
/// returns the public key in the form `RELEASE_PUBLIC_KEY` takes.
pub fn keygen(out: &Path) -> Result<Keygen> {
    let mut seed = Zeroizing::new([0u8; 32]);
    getrandom::fill(seed.as_mut()).map_err(|_| anyhow::anyhow!("couldn't get random bytes"))?;
    let key = SecretKey::from_seed(&seed);
    if let Some(dir) = out.parent().filter(|d| !d.as_os_str().is_empty()) {
        std::fs::create_dir_all(dir).with_context(|| format!("can't create {}", dir.display()))?;
    }
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(out)
        .with_context(|| {
            format!(
                "can't create {} (an existing key file is never overwritten)",
                out.display()
            )
        })?;
    let mut text = key.to_text();
    text.push('\n');
    file.write_all(text.as_bytes())
        .and_then(|()| file.sync_all())
        .with_context(|| format!("can't write {}", out.display()))?;
    Ok(Keygen {
        public_key: key.public().to_hex(),
        key_file: out.to_path_buf(),
    })
}

/// Where `update-sign` gets the private key.
pub enum KeySource {
    File(PathBuf),
    Env(String),
}

pub struct SignArgs {
    pub key: KeySource,
    pub version: String,
    pub file: PathBuf,
    pub url: String,
    pub out: PathBuf,
    pub notes: Option<String>,
    /// Sign with a key that isn't the one compiled into this build (rotating
    /// keys, or tests).
    pub allow_other_key: bool,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Signed {
    pub version: String,
    pub url: String,
    pub sha256: String,
    pub size: u64,
    pub public_key: String,
    pub manifest: PathBuf,
}

fn read_key(source: &KeySource) -> Result<SecretKey> {
    let text: Zeroizing<String> = match source {
        KeySource::File(path) => {
            let bytes = Zeroizing::new(
                std::fs::read(path)
                    .with_context(|| format!("can't read the key file {}", path.display()))?,
            );
            Zeroizing::new(
                std::str::from_utf8(&bytes)
                    .map_err(|_| anyhow::anyhow!("{} isn't a key file", path.display()))?
                    .to_string(),
            )
        }
        KeySource::Env(var) => Zeroizing::new(std::env::var(var).map_err(|_| {
            anyhow::anyhow!("the environment variable {var} isn't set (or isn't text)")
        })?),
    };
    SecretKey::from_text(&text).map_err(|e| {
        let from = match source {
            KeySource::File(p) => p.display().to_string(),
            KeySource::Env(v) => format!("${v}"),
        };
        anyhow::anyhow!("{from}: {e}")
    })
}

/// SHA-256 and size of the installer, refusing files the app would refuse.
fn hash_file(path: &Path) -> Result<([u8; 32], u64)> {
    let mut f =
        std::fs::File::open(path).with_context(|| format!("can't open {}", path.display()))?;
    let mut h = Sha256::new();
    let mut size = 0u64;
    let mut buf = vec![0u8; 256 * 1024];
    loop {
        let n = f
            .read(&mut buf)
            .with_context(|| format!("can't read {}", path.display()))?;
        if n == 0 {
            break;
        }
        size += n as u64;
        if size > INSTALLER_MAX_BYTES {
            bail!(
                "{} is larger than the {} MB the app accepts",
                path.display(),
                INSTALLER_MAX_BYTES / (1024 * 1024)
            );
        }
        h.update(&buf[..n]);
    }
    if size == 0 {
        bail!("{} is empty", path.display());
    }
    Ok((h.finish(), size))
}

/// Writes `latest.json` for one release.
pub fn sign(args: &SignArgs) -> Result<Signed> {
    let key = read_key(&args.key)?;
    let public = key.public();
    let release = veil_update::release_key().ok();
    if !args.allow_other_key && release != Some(public) {
        bail!(
            "this signing key's public key is {}, but this build of Veil trusts {}; \
             installed copies would refuse the update. Use the right key, or pass \
             --allow-other-key when rotating keys (docs/releasing.md)",
            public.to_hex(),
            veil_update::RELEASE_PUBLIC_KEY
        );
    }
    let (sha256, size) = hash_file(&args.file)?;
    let manifest = Manifest::signed(&key, &args.version, &args.url, &sha256, args.notes.clone())
        .map_err(|e| match e {
            ManifestError::BadVersion => anyhow::anyhow!(
                "--version must be a release version like 0.2.0 or 0.3.0-beta.1 (no v, no +build)"
            ),
            ManifestError::BadUrl => anyhow::anyhow!(
                "--url must be {}<tag>/<file>.exe",
                veil_update::DOWNLOAD_PREFIX
            ),
            other => anyhow::anyhow!("{other}"),
        })?;
    // The same check the app makes, with the public half of this key.
    if !manifest.signature_ok(&public) {
        bail!("the signature didn't verify; nothing was written");
    }
    std::fs::write(&args.out, manifest.to_json())
        .with_context(|| format!("can't write {}", args.out.display()))?;
    Ok(Signed {
        version: manifest.version,
        url: manifest.url,
        sha256: manifest.sha256,
        size,
        public_key: public.to_hex(),
        manifest: args.out.clone(),
    })
}

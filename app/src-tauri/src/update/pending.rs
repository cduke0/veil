//! `updates\pending.json`: a downloaded, verified installer waiting for Veil
//! to restart, and how often running it has been tried.

use std::io::Read;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use veil_update::{PublicKey, Version, installer_file_name, is_newer, parse_version};

pub const PENDING_FILE: &str = "pending.json";

/// Starts that try a pending update before it's dropped (and downloaded
/// again at the next check).
pub const MAX_ATTEMPTS: u32 = 3;

/// A start this soon after the last try doesn't try again: the installer
/// relaunches Veil whatever happened, and a failed update mustn't loop.
pub const RETRY_AFTER_MS: u64 = 10 * 60 * 1000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Pending {
    pub version: String,
    /// The installer's file name in the updates folder (never a path).
    pub file: String,
    pub sha256: String,
    pub signature: String,
    #[serde(default)]
    pub attempts: u32,
    #[serde(default)]
    pub last_attempt_ms: Option<u64>,
}

pub fn path(dir: &Path) -> PathBuf {
    dir.join(PENDING_FILE)
}

/// `None` if missing or unreadable (an unreadable one is cleared at start).
pub fn read(dir: &Path) -> Option<Pending> {
    let mut raw = Vec::new();
    std::fs::File::open(path(dir))
        .ok()?
        .take(64 * 1024)
        .read_to_end(&mut raw)
        .ok()?;
    serde_json::from_slice(&raw).ok()
}

pub fn write(dir: &Path, p: &Pending) -> std::io::Result<()> {
    let json = serde_json::to_vec_pretty(p).map_err(std::io::Error::other)?;
    veil_inject::fsx::write_atomic(&path(dir), &json)
}

/// Is `name` a file the updater writes (an installer or a partial download)?
fn ours(name: &str) -> bool {
    name.starts_with("VeilSetup-") && (name.ends_with(".exe") || name.ends_with(".exe.part"))
}

/// Removes installers and partial downloads, except `keep`.
pub fn remove_installers(dir: &Path, keep: Option<&str>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if ours(&name) && Some(name.as_str()) != keep {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Forgets the pending update and removes every installer.
pub fn clear(dir: &Path) {
    let _ = std::fs::remove_file(path(dir));
    remove_installers(dir, None);
}

/// Why a pending update can't be run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Invalid {
    /// pending.json is malformed or names a file it shouldn't.
    Malformed,
    /// Its signature isn't the release key's.
    Signature,
    /// The installer is missing, unreadable, or not the file that was signed.
    File,
}

/// Checks a pending update again, just before it's run: the signature over
/// its version and hash, and the installer's bytes. Returns the installer.
pub fn verify(dir: &Path, p: &Pending, key: &PublicKey) -> Result<(PathBuf, Version), Invalid> {
    let version = parse_version(&p.version).ok_or(Invalid::Malformed)?;
    if p.file != installer_file_name(&version) {
        return Err(Invalid::Malformed);
    }
    let sha = veil_update::parse_sha256(&p.sha256).ok_or(Invalid::Malformed)?;
    let manifest = veil_update::Manifest {
        version: p.version.clone(),
        url: String::new(),
        sha256: p.sha256.clone(),
        signature: p.signature.clone(),
        notes: None,
    };
    if !manifest.signature_ok(key) {
        return Err(Invalid::Signature);
    }
    let file = dir.join(&p.file);
    if hash_file(&file).ok_or(Invalid::File)? != sha {
        return Err(Invalid::File);
    }
    Ok((file, version))
}

fn hash_file(path: &Path) -> Option<[u8; 32]> {
    let mut f = std::fs::File::open(path).ok()?;
    let mut h = veil_update::Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > veil_update::INSTALLER_MAX_BYTES {
            return None;
        }
        h.update(&buf[..n]);
    }
    Some(h.finish())
}

/// What to do with a pending update when Veil starts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AtStart {
    /// This build is that version or newer: the update happened. Clean up.
    Installed,
    /// Tried too often, or unreadable: drop it.
    GiveUp,
    /// Tried a moment ago: keep it ready, don't try now.
    Wait,
    /// Run the installer (unless Veil is streaming).
    Apply,
}

pub fn at_start(p: &Pending, current: &Version, now_ms: u64) -> AtStart {
    let Some(version) = parse_version(&p.version) else {
        return AtStart::GiveUp;
    };
    if !is_newer(&version, current) {
        return AtStart::Installed;
    }
    if p.attempts >= MAX_ATTEMPTS {
        return AtStart::GiveUp;
    }
    match p.last_attempt_ms {
        Some(last) if now_ms.saturating_sub(last) < RETRY_AFTER_MS && now_ms >= last => {
            AtStart::Wait
        }
        _ => AtStart::Apply,
    }
}

/// Notes a try, before the installer starts.
pub fn record_attempt(dir: &Path, p: &mut Pending, now_ms: u64) -> std::io::Result<()> {
    p.attempts = p.attempts.saturating_add(1);
    p.last_attempt_ms = Some(now_ms);
    write(dir, p)
}

#[cfg(test)]
mod tests {
    use super::*;
    use veil_update::SecretKey;

    fn key() -> SecretKey {
        SecretKey::from_seed(&[9; 32])
    }

    fn v(s: &str) -> Version {
        parse_version(s).unwrap()
    }

    /// A signed pending update for `version` with its installer on disk.
    fn pending_on_disk(dir: &Path, version: &str, bytes: &[u8]) -> Pending {
        let sha = veil_update::sha256(bytes);
        let file = installer_file_name(&v(version));
        std::fs::write(dir.join(&file), bytes).unwrap();
        Pending {
            version: version.into(),
            file,
            sha256: veil_update::to_hex(&sha),
            signature: veil_update::to_hex(&key().sign(version, &sha)),
            attempts: 0,
            last_attempt_ms: None,
        }
    }

    #[test]
    fn round_trips_and_clears() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(read(dir.path()), None);
        let p = pending_on_disk(dir.path(), "0.2.0", b"MZ new");
        write(dir.path(), &p).unwrap();
        assert_eq!(read(dir.path()), Some(p.clone()));
        std::fs::write(dir.path().join("VeilSetup-0.1.5.exe"), b"old").unwrap();
        std::fs::write(dir.path().join("VeilSetup-0.3.0.exe.part"), b"half").unwrap();
        std::fs::write(dir.path().join("notes.txt"), b"not ours").unwrap();
        remove_installers(dir.path(), Some(&p.file));
        assert!(dir.path().join(&p.file).is_file());
        assert!(!dir.path().join("VeilSetup-0.1.5.exe").exists());
        assert!(!dir.path().join("VeilSetup-0.3.0.exe.part").exists());
        clear(dir.path());
        assert_eq!(read(dir.path()), None);
        assert!(!dir.path().join(&p.file).exists());
        assert!(dir.path().join("notes.txt").exists());
        // Garbage reads as nothing.
        std::fs::write(path(dir.path()), b"{ nope").unwrap();
        assert_eq!(read(dir.path()), None);
    }

    #[test]
    fn verify_checks_signature_name_and_bytes() {
        let dir = tempfile::tempdir().unwrap();
        let public = key().public();
        let p = pending_on_disk(dir.path(), "0.2.0", b"MZ new");
        let (file, version) = verify(dir.path(), &p, &public).unwrap();
        assert_eq!(file, dir.path().join("VeilSetup-0.2.0.exe"));
        assert_eq!(version, v("0.2.0"));

        // Another key.
        let other = SecretKey::from_seed(&[1; 32]).public();
        assert_eq!(verify(dir.path(), &p, &other), Err(Invalid::Signature));
        // A tampered version: the signature doesn't cover it.
        let mut bad = p.clone();
        bad.version = "9.0.0".into();
        bad.file = "VeilSetup-9.0.0.exe".into();
        assert_eq!(verify(dir.path(), &bad, &public), Err(Invalid::Signature));
        // A file name that isn't the version's installer (or escapes the folder).
        for name in [r"..\Veil.exe", "VeilSetup-0.3.0.exe", "other.exe"] {
            let mut bad = p.clone();
            bad.file = name.into();
            assert_eq!(
                verify(dir.path(), &bad, &public),
                Err(Invalid::Malformed),
                "{name}"
            );
        }
        // The installer changed after it was checked.
        std::fs::write(&file, b"MZ swapped").unwrap();
        assert_eq!(verify(dir.path(), &p, &public), Err(Invalid::File));
        std::fs::remove_file(&file).unwrap();
        assert_eq!(verify(dir.path(), &p, &public), Err(Invalid::File));
    }

    #[test]
    fn start_decisions() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = pending_on_disk(dir.path(), "0.2.0", b"MZ");
        let now = 1_000_000_000;
        assert_eq!(at_start(&p, &v("0.1.0"), now), AtStart::Apply);
        // This build is the update (or newer): it was installed.
        assert_eq!(at_start(&p, &v("0.2.0"), now), AtStart::Installed);
        assert_eq!(at_start(&p, &v("0.3.0"), now), AtStart::Installed);
        // Tried a moment ago: wait (the installer relaunched Veil).
        p.attempts = 1;
        p.last_attempt_ms = Some(now - 60_000);
        assert_eq!(at_start(&p, &v("0.1.0"), now), AtStart::Wait);
        p.last_attempt_ms = Some(now - RETRY_AFTER_MS);
        assert_eq!(at_start(&p, &v("0.1.0"), now), AtStart::Apply);
        // A clock that went backwards doesn't block forever.
        p.last_attempt_ms = Some(now + 5_000);
        assert_eq!(at_start(&p, &v("0.1.0"), now), AtStart::Apply);
        // Too many tries.
        p.attempts = MAX_ATTEMPTS;
        p.last_attempt_ms = None;
        assert_eq!(at_start(&p, &v("0.1.0"), now), AtStart::GiveUp);
        p.version = "junk".into();
        p.attempts = 0;
        assert_eq!(at_start(&p, &v("0.1.0"), now), AtStart::GiveUp);
    }

    #[test]
    fn attempts_are_recorded_on_disk() {
        let dir = tempfile::tempdir().unwrap();
        let mut p = pending_on_disk(dir.path(), "0.2.0", b"MZ");
        write(dir.path(), &p).unwrap();
        record_attempt(dir.path(), &mut p, 42).unwrap();
        let back = read(dir.path()).unwrap();
        assert_eq!(back.attempts, 1);
        assert_eq!(back.last_attempt_ms, Some(42));
    }
}

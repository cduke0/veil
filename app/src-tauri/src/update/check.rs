//! One update check: fetch the newest release's `latest.json`, decide, and
//! when it names a newer signed release, download its installer to
//! `updates\VeilSetup-<version>.exe.part`, check its SHA-256 and signature,
//! and only then rename it and write `pending.json`.

use std::io::Write;
use std::path::Path;

use serde::Serialize;
use veil_update::{
    Check, INSTALLER_MAX_BYTES, MANIFEST_MAX_BYTES, ManifestError, PublicKey, Update, Version,
    check_manifest, installer_file_name,
};

use super::http::{self, FetchError, Sink, Transport};
use super::pending::{self, Pending};

/// Why a check didn't finish. Kinds only, shown as "couldn't check".
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    /// No connection, TLS, timeout.
    Network,
    /// GitHub answered with an error (or the release has no manifest).
    Server,
    /// The manifest isn't valid.
    Invalid,
    /// An address, redirect, hash or signature that isn't Veil's.
    Untrusted,
    /// Bigger than the updater accepts.
    TooLarge,
    /// The download couldn't be saved.
    Disk,
}

impl From<FetchError> for ErrorKind {
    fn from(e: FetchError) -> Self {
        match e {
            FetchError::Network => Self::Network,
            FetchError::Status(_) => Self::Server,
            FetchError::Redirect => Self::Untrusted,
            FetchError::TooLarge => Self::TooLarge,
            FetchError::Disk => Self::Disk,
        }
    }
}

impl From<ManifestError> for ErrorKind {
    fn from(e: ManifestError) -> Self {
        if e.is_untrusted() {
            Self::Untrusted
        } else {
            Self::Invalid
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    UpToDate,
    /// Downloaded and verified (now or by an earlier check).
    Ready(Pending),
}

/// Progress while downloading: the version, and a percentage when GitHub
/// announced the size.
pub type OnDownload<'a> = &'a mut dyn FnMut(&Version, Option<u8>);

pub fn run(
    t: &dyn Transport,
    manifest_url: &str,
    dir: &Path,
    current: &Version,
    key: &PublicKey,
    on_download: OnDownload<'_>,
) -> Result<Outcome, ErrorKind> {
    let bytes = http::fetch_bytes(t, manifest_url, MANIFEST_MAX_BYTES)?;
    let update = match check_manifest(&bytes, current, key)? {
        Check::UpToDate => return Ok(Outcome::UpToDate),
        Check::Available(u) => u,
    };
    // Already downloaded by an earlier check?
    if let Some(p) = pending::read(dir)
        && p.version == update.version.to_string()
        && pending::verify(dir, &p, key).is_ok()
    {
        return Ok(Outcome::Ready(p));
    }
    download(t, dir, &update, key, on_download).map(Outcome::Ready)
}

/// Writes the body to a file while hashing it.
struct FileSink<'a> {
    file: std::fs::File,
    hash: veil_update::Sha256,
    total: Option<u64>,
    done: u64,
    last_percent: Option<u8>,
    version: &'a Version,
    on_download: OnDownload<'a>,
}

impl Sink for FileSink<'_> {
    fn length(&mut self, len: Option<u64>) -> Result<(), FetchError> {
        self.total = len.filter(|&l| l > 0);
        (self.on_download)(self.version, self.total.map(|_| 0));
        Ok(())
    }

    fn chunk(&mut self, data: &[u8]) -> Result<(), FetchError> {
        self.file.write_all(data).map_err(|_| FetchError::Disk)?;
        self.hash.update(data);
        self.done += data.len() as u64;
        if let Some(total) = self.total {
            let percent = u8::try_from((self.done.min(total) * 100) / total).unwrap_or(100);
            if self.last_percent != Some(percent) {
                self.last_percent = Some(percent);
                (self.on_download)(self.version, Some(percent));
            }
        }
        Ok(())
    }
}

fn download(
    t: &dyn Transport,
    dir: &Path,
    update: &Update,
    key: &PublicKey,
    on_download: OnDownload<'_>,
) -> Result<Pending, ErrorKind> {
    std::fs::create_dir_all(dir).map_err(|_| ErrorKind::Disk)?;
    let name = installer_file_name(&update.version);
    let part = dir.join(format!("{name}.part"));
    let file = std::fs::File::create(&part).map_err(|_| ErrorKind::Disk)?;
    let mut sink = FileSink {
        file,
        hash: veil_update::Sha256::new(),
        total: None,
        done: 0,
        last_percent: None,
        version: &update.version,
        on_download,
    };
    let fetched = http::fetch(t, &update.url, INSTALLER_MAX_BYTES, &mut sink);
    let synced = sink.file.sync_all();
    let FileSink { file, hash, .. } = sink;
    drop(file);
    let fail = |kind: ErrorKind| {
        let _ = std::fs::remove_file(&part);
        kind
    };
    fetched.map_err(|e| fail(e.into()))?;
    synced.map_err(|_| fail(ErrorKind::Disk))?;

    // The bytes must be the ones the release key signed.
    let sha = hash.finish();
    let version = update.version.to_string();
    if sha != update.sha256 || !key.verify(&version, &sha, &update.signature) {
        return Err(fail(ErrorKind::Untrusted));
    }

    let installer = dir.join(&name);
    let _ = std::fs::remove_file(&installer);
    std::fs::rename(&part, &installer).map_err(|_| fail(ErrorKind::Disk))?;
    let p = Pending {
        version,
        file: name.clone(),
        sha256: veil_update::to_hex(&sha),
        signature: veil_update::to_hex(&update.signature),
        attempts: 0,
        last_attempt_ms: None,
    };
    if pending::write(dir, &p).is_err() {
        let _ = std::fs::remove_file(&installer);
        return Err(ErrorKind::Disk);
    }
    pending::remove_installers(dir, Some(&name));
    Ok(p)
}

#[cfg(test)]
mod tests {
    use super::super::http::tests::{FakeReply, FakeTransport};
    use super::*;
    use veil_update::{Manifest, SecretKey, parse_version};

    const MANIFEST: &str = "https://github.com/cduke0/veil/releases/latest/download/latest.json";
    const URL: &str = "https://github.com/cduke0/veil/releases/download/v0.2.0/VeilSetup-0.2.0.exe";
    const ASSET: &str = "https://release-assets.githubusercontent.com/github-production-release-asset/1/2?sp=r&sig=x";
    const INSTALLER: &[u8] = b"MZ synthetic installer, not a real program";

    fn key() -> SecretKey {
        SecretKey::from_seed(&[4; 32])
    }

    fn current() -> Version {
        parse_version("0.1.0").unwrap()
    }

    fn manifest(key: &SecretKey, version: &str, url: &str, bytes: &[u8]) -> Vec<u8> {
        Manifest::signed(key, version, url, &veil_update::sha256(bytes), None)
            .unwrap()
            .to_json()
            .into_bytes()
    }

    fn github(manifest: Vec<u8>, installer: &[u8]) -> FakeTransport {
        FakeTransport::default()
            .route(MANIFEST, Ok(FakeReply::Body(manifest)))
            .route(URL, Ok(FakeReply::Redirect(ASSET.into())))
            .route(ASSET, Ok(FakeReply::Body(installer.to_vec())))
    }

    fn files(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = std::fs::read_dir(dir)
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect()
            })
            .unwrap_or_default();
        names.sort();
        names
    }

    fn check(t: &FakeTransport, dir: &Path, key: &PublicKey) -> Result<Outcome, ErrorKind> {
        run(t, MANIFEST, dir, &current(), key, &mut |_, _| {})
    }

    #[test]
    fn downloads_verifies_and_marks_a_newer_release_ready() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("updates");
        let secret = key();
        let t = github(manifest(&secret, "0.2.0", URL, INSTALLER), INSTALLER);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("VeilSetup-0.1.5.exe"), b"an older download").unwrap();

        let mut seen = Vec::new();
        let out = run(
            &t,
            MANIFEST,
            &dir,
            &current(),
            &secret.public(),
            &mut |v, p| {
                seen.push((v.to_string(), p));
            },
        )
        .unwrap();
        let Outcome::Ready(p) = out else {
            panic!("expected an update");
        };
        assert_eq!(p.version, "0.2.0");
        assert_eq!(p.attempts, 0);
        assert_eq!(
            std::fs::read(dir.join("VeilSetup-0.2.0.exe")).unwrap(),
            INSTALLER
        );
        assert_eq!(pending::read(&dir), Some(p.clone()));
        assert!(pending::verify(&dir, &p, &secret.public()).is_ok());
        // The old installer is gone; nothing partial is left.
        assert_eq!(files(&dir), vec!["VeilSetup-0.2.0.exe", "pending.json"]);
        assert_eq!(seen.first(), Some(&("0.2.0".to_string(), Some(0))));
        assert_eq!(seen.last(), Some(&("0.2.0".to_string(), Some(100))));

        // A second check finds it already there: no second download.
        let asked = t.asked().len();
        assert_eq!(check(&t, &dir, &secret.public()), Ok(Outcome::Ready(p)));
        assert_eq!(t.asked().len(), asked + 1, "only the manifest was fetched");
    }

    #[test]
    fn same_version_is_up_to_date_and_downloads_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        let secret = key();
        let url = "https://github.com/cduke0/veil/releases/download/v0.1.0/VeilSetup-0.1.0.exe";
        let t = github(manifest(&secret, "0.1.0", url, INSTALLER), INSTALLER);
        assert_eq!(
            check(&t, tmp.path(), &secret.public()),
            Ok(Outcome::UpToDate)
        );
        assert_eq!(t.asked().len(), 1);
        assert!(files(tmp.path()).is_empty());
    }

    #[test]
    fn a_swapped_installer_is_deleted_and_not_marked_ready() {
        let tmp = tempfile::tempdir().unwrap();
        let secret = key();
        let t = github(
            manifest(&secret, "0.2.0", URL, INSTALLER),
            b"MZ something else",
        );
        assert_eq!(
            check(&t, tmp.path(), &secret.public()),
            Err(ErrorKind::Untrusted)
        );
        assert!(files(tmp.path()).is_empty(), "{:?}", files(tmp.path()));
    }

    #[test]
    fn untrusted_manifests_download_nothing() {
        let tmp = tempfile::tempdir().unwrap();
        // Signed by another key.
        let other = SecretKey::from_seed(&[8; 32]);
        let t = github(manifest(&other, "0.2.0", URL, INSTALLER), INSTALLER);
        assert_eq!(
            check(&t, tmp.path(), &key().public()),
            Err(ErrorKind::Untrusted)
        );
        assert_eq!(t.asked().len(), 1);
        // A tampered version.
        let mut m: Manifest =
            serde_json::from_slice(&manifest(&key(), "0.2.0", URL, INSTALLER)).unwrap();
        m.version = "0.9.0".into();
        let t = github(m.to_json().into_bytes(), INSTALLER);
        assert_eq!(
            check(&t, tmp.path(), &key().public()),
            Err(ErrorKind::Untrusted)
        );
        assert_eq!(t.asked().len(), 1);
        // Junk.
        let t = github(b"<html>".to_vec(), INSTALLER);
        assert_eq!(
            check(&t, tmp.path(), &key().public()),
            Err(ErrorKind::Invalid)
        );
        assert!(files(tmp.path()).is_empty());
    }

    #[test]
    fn network_server_and_size_failures_leave_nothing_behind() {
        let tmp = tempfile::tempdir().unwrap();
        let secret = key();
        let t = FakeTransport::default().route(MANIFEST, Err(FetchError::Network));
        assert_eq!(
            check(&t, tmp.path(), &secret.public()),
            Err(ErrorKind::Network)
        );
        let t = FakeTransport::default();
        assert_eq!(
            check(&t, tmp.path(), &secret.public()),
            Err(ErrorKind::Server)
        );
        // The installer's download drops halfway.
        let t = FakeTransport::default()
            .route(
                MANIFEST,
                Ok(FakeReply::Body(manifest(&secret, "0.2.0", URL, INSTALLER))),
            )
            .route(URL, Err(FetchError::Network));
        assert_eq!(
            check(&t, tmp.path(), &secret.public()),
            Err(ErrorKind::Network)
        );
        // An installer announced as too big.
        let t = FakeTransport::default()
            .route(
                MANIFEST,
                Ok(FakeReply::Body(manifest(&secret, "0.2.0", URL, INSTALLER))),
            )
            .route(
                URL,
                Ok(FakeReply::Announced(INSTALLER_MAX_BYTES + 1, vec![])),
            );
        assert_eq!(
            check(&t, tmp.path(), &secret.public()),
            Err(ErrorKind::TooLarge)
        );
        // A manifest that's too big.
        let t = FakeTransport::default().route(
            MANIFEST,
            Ok(FakeReply::Body(vec![b' '; MANIFEST_MAX_BYTES as usize + 1])),
        );
        assert_eq!(
            check(&t, tmp.path(), &secret.public()),
            Err(ErrorKind::TooLarge)
        );
        assert!(files(tmp.path()).is_empty(), "{:?}", files(tmp.path()));
    }

    #[test]
    fn a_newer_release_replaces_an_older_pending_one() {
        let tmp = tempfile::tempdir().unwrap();
        let secret = key();
        let t = github(manifest(&secret, "0.2.0", URL, INSTALLER), INSTALLER);
        check(&t, tmp.path(), &secret.public()).unwrap();
        let url3 = "https://github.com/cduke0/veil/releases/download/v0.3.0/VeilSetup-0.3.0.exe";
        let newer = b"MZ newer";
        let t = FakeTransport::default()
            .route(
                MANIFEST,
                Ok(FakeReply::Body(manifest(&secret, "0.3.0", url3, newer))),
            )
            .route(url3, Ok(FakeReply::Body(newer.to_vec())));
        let Ok(Outcome::Ready(p)) = check(&t, tmp.path(), &secret.public()) else {
            panic!("expected 0.3.0");
        };
        assert_eq!(p.version, "0.3.0");
        assert_eq!(
            files(tmp.path()),
            vec!["VeilSetup-0.3.0.exe", "pending.json"]
        );
    }
}

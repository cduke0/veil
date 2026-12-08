//! The user's settings on disk (`config.json`).
//!
//! - Load: missing file → defaults; unreadable JSON → defaults, and the broken
//!   file is copied to `config.json.corrupt` so nothing the user wrote is lost.
//!   Everything loaded goes through `Config::sanitize`.
//! - Save: sanitize, write a temp file in the same folder, flush, rename over
//!   the old file (atomic on NTFS). A crash mid-save leaves the old file intact.
//! - External edits: [`ConfigStore::poll_external`] notices when something
//!   else rewrote the file (a text editor, the app writing directly) and hands
//!   back the new sanitized config. Our own writes are recognised by content
//!   hash and ignored.
//!
//! Logs never contain config contents (word lists are private).

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use veil_core::Config;

use crate::fnv64;

#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    #[error("couldn't write the settings file: {0}")]
    Io(#[from] std::io::Error),
    #[error("couldn't encode the settings: {0}")]
    Encode(#[from] serde_json::Error),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Stamp {
    modified: Option<SystemTime>,
    len: u64,
}

fn stamp(path: &Path) -> Option<Stamp> {
    fs::metadata(path).ok().map(|m| Stamp {
        modified: m.modified().ok(),
        len: m.len(),
    })
}

pub struct ConfigStore {
    path: PathBuf,
    current: Config,
    /// Metadata and content hash of the file as we last saw (or wrote) it.
    seen_stamp: Option<Stamp>,
    seen_hash: Option<u64>,
    last_error: Option<String>,
}

impl ConfigStore {
    /// Load `path` (or defaults).
    pub fn open(path: impl Into<PathBuf>) -> Self {
        let path = path.into();
        let mut store = Self {
            path,
            current: Config::default(),
            seen_stamp: None,
            seen_hash: None,
            last_error: None,
        };
        match fs::read(&store.path) {
            Ok(bytes) => {
                store.seen_stamp = stamp(&store.path);
                store.seen_hash = Some(fnv64(&bytes));
                match parse(&bytes) {
                    Ok(cfg) => store.current = cfg,
                    Err(_) => {
                        tracing::warn!(
                            "settings file is not valid; using defaults and keeping a copy"
                        );
                        let backup = store.path.with_extension("json.corrupt");
                        if fs::copy(&store.path, &backup).is_err() {
                            tracing::warn!("couldn't keep a copy of the damaged settings file");
                        }
                        store.last_error = Some(
                            "Your settings file was damaged. Veil started with default settings and kept a copy (config.json.corrupt).".into(),
                        );
                    }
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                tracing::info!("no settings file yet; using defaults");
            }
            Err(e) => {
                tracing::warn!(kind = ?e.kind(), "couldn't read the settings file; using defaults");
                store.last_error = Some(format!("Veil couldn't read your settings file ({e})."));
            }
        }
        store
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn config(&self) -> &Config {
        &self.current
    }

    /// Problem from the last load or save, for health reporting.
    pub fn last_error(&self) -> Option<&str> {
        self.last_error.as_deref()
    }

    /// Sanitize, write atomically, and make it current. Returns what was stored.
    pub fn save(&mut self, mut config: Config) -> Result<Config, ConfigError> {
        config.sanitize();
        let mut bytes = serde_json::to_vec_pretty(&config)?;
        bytes.push(b'\n');
        if let Err(e) = write_atomic(&self.path, &bytes) {
            tracing::warn!(kind = ?e.kind(), "saving settings failed");
            self.last_error = Some(format!("Veil couldn't save your settings ({e})."));
            return Err(e.into());
        }
        self.seen_stamp = stamp(&self.path);
        self.seen_hash = Some(fnv64(&bytes));
        self.current = config.clone();
        self.last_error = None;
        Ok(config)
    }

    /// If the file changed on disk since we last saw it, and the new content
    /// is valid and different, adopt it and return it.
    pub fn poll_external(&mut self) -> Option<Config> {
        let now = stamp(&self.path);
        if now == self.seen_stamp {
            return None;
        }
        self.seen_stamp = now;
        // Deleted: keep running with what we have; the next save recreates it.
        now?;
        let bytes = fs::read(&self.path).ok()?;
        let hash = fnv64(&bytes);
        if Some(hash) == self.seen_hash {
            return None;
        }
        self.seen_hash = Some(hash);
        match parse(&bytes) {
            Ok(cfg) if cfg != self.current => {
                tracing::info!("settings file changed outside Veil; applying it");
                self.current = cfg.clone();
                Some(cfg)
            }
            Ok(_) => None,
            Err(_) => {
                // Probably mid-write by an editor; the next change brings it back.
                tracing::debug!("ignoring an unreadable settings file change");
                None
            }
        }
    }
}

fn parse(bytes: &[u8]) -> Result<Config, serde_json::Error> {
    let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
    let mut cfg: Config = serde_json::from_slice(bytes)?;
    cfg.sanitize();
    Ok(cfg)
}

/// Write `bytes` to `path` via a temp file in the same folder + rename.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let dir = path
        .parent()
        .filter(|d| !d.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(dir)?;
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "file".into());
    let tmp = dir.join(format!(
        ".{name}.{}.{}.tmp",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let written = (|| {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()
    })();
    if let Err(e) = written {
        let _ = fs::remove_file(&tmp);
        return Err(e);
    }
    // Another process (an editor, antivirus) can hold the target briefly.
    let mut last = None;
    for attempt in 0..5u64 {
        match fs::rename(&tmp, path) {
            Ok(()) => return Ok(()),
            Err(e) => {
                last = Some(e);
                std::thread::sleep(Duration::from_millis(20 * (attempt + 1)));
            }
        }
    }
    let _ = fs::remove_file(&tmp);
    Err(last.unwrap_or_else(|| std::io::Error::other("rename failed")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;
    use veil_core::config::{AppAction, AppRule, Strictness};

    #[test]
    fn missing_file_gives_defaults_and_save_creates_it() {
        let dir = TempDir::new();
        let path = dir.path().join("sub").join("config.json");
        let mut store = ConfigStore::open(&path);
        assert_eq!(store.config(), &Config::default());
        assert!(store.last_error().is_none());

        let cfg = Config {
            strictness: Strictness::Paranoid,
            blocked_sites: vec!["https://www.MyBank.example/login".into()],
            ..Default::default()
        };
        let saved = store.save(cfg).unwrap();
        assert_eq!(saved.blocked_sites, vec!["mybank.example".to_string()]);
        assert!(path.exists());

        let reopened = ConfigStore::open(&path);
        assert_eq!(reopened.config(), &saved);
        // No temp files left behind.
        let leftovers: Vec<_> = fs::read_dir(path.parent().unwrap())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(leftovers.is_empty());
    }

    #[test]
    fn corrupt_file_is_kept_and_defaults_used() {
        let dir = TempDir::new();
        let path = dir.path().join("config.json");
        fs::write(&path, b"{ this is not json").unwrap();
        let store = ConfigStore::open(&path);
        assert_eq!(store.config(), &Config::default());
        assert!(store.last_error().is_some());
        assert!(dir.path().join("config.json.corrupt").exists());
    }

    #[test]
    fn partial_file_loads_with_defaults_and_is_sanitized() {
        let dir = TempDir::new();
        let path = dir.path().join("config.json");
        fs::write(
            &path,
            "\u{feff}{\"strictness\":\"relaxed\",\"stream\":{\"holdbackMs\":99999},\"appRules\":[{\"exe\":\"  Foo.EXE \",\"action\":\"always_hide\"}]}",
        )
        .unwrap();
        let store = ConfigStore::open(&path);
        let c = store.config();
        assert_eq!(c.strictness, Strictness::Relaxed);
        assert_eq!(c.stream.holdback_ms, 1000);
        assert_eq!(
            c.app_rules,
            vec![AppRule {
                exe: "foo.exe".into(),
                action: AppAction::AlwaysHide
            }]
        );
    }

    #[test]
    fn own_writes_are_not_external_edits() {
        let dir = TempDir::new();
        let path = dir.path().join("config.json");
        let mut store = ConfigStore::open(&path);
        store.save(Config::default()).unwrap();
        assert!(store.poll_external().is_none());
        let c = Config {
            onboarded: true,
            ..Default::default()
        };
        store.save(c).unwrap();
        assert!(store.poll_external().is_none());
    }

    #[test]
    fn external_edits_are_noticed_once() {
        let dir = TempDir::new();
        let path = dir.path().join("config.json");
        let mut store = ConfigStore::open(&path);
        store.save(Config::default()).unwrap();

        let edited = Config {
            strictness: Strictness::Paranoid,
            personal_words: vec!["  Example Word  ".into()],
            ..Default::default()
        };
        // Make sure the size differs even if the mtime granularity is coarse.
        fs::write(&path, serde_json::to_vec(&edited).unwrap()).unwrap();

        let got = store.poll_external().expect("edit should be noticed");
        assert_eq!(got.strictness, Strictness::Paranoid);
        assert_eq!(got.personal_words, vec!["Example Word".to_string()]);
        assert_eq!(store.config(), &got);
        assert!(store.poll_external().is_none());
    }

    #[test]
    fn broken_external_edit_is_ignored_until_fixed() {
        let dir = TempDir::new();
        let path = dir.path().join("config.json");
        let mut store = ConfigStore::open(&path);
        store.save(Config::default()).unwrap();
        fs::write(&path, b"{\"strictness\":").unwrap();
        assert!(store.poll_external().is_none());
        assert_eq!(store.config(), &Config::default());
        fs::write(&path, b"{\"strictness\":\"paranoid\"}").unwrap();
        assert_eq!(
            store.poll_external().map(|c| c.strictness),
            Some(Strictness::Paranoid)
        );
    }

    #[test]
    fn deleted_file_keeps_current_config() {
        let dir = TempDir::new();
        let path = dir.path().join("config.json");
        let mut store = ConfigStore::open(&path);
        let c = Config {
            onboarded: true,
            ..Default::default()
        };
        store.save(c.clone()).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(store.poll_external().is_none());
        assert_eq!(store.config(), &c);
    }

    #[test]
    fn write_atomic_replaces_existing_files() {
        let dir = TempDir::new();
        let path = dir.path().join("engine.json");
        write_atomic(&path, b"one").unwrap();
        write_atomic(&path, b"two").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"two");
    }
}

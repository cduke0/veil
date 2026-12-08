//! The secrets vault: values the user saved so Veil hides them wherever they
//! appear (`vault_secret`). Stored as `vault.dat` next to engine.json
//! (`%LOCALAPPDATA%\Veil`, or `VEIL_HOME`), never in config.json.
//!
//! The file is locked twice with Windows DPAPI (`CryptProtectData`), both
//! times with Veil's own entropy: first for the current Windows account, then
//! that blob for this PC (`CRYPTPROTECT_LOCAL_MACHINE`). Opening it needs
//! both, so another account on this PC, this account's roaming profile on
//! another PC, and a copy of the file all fail. Layout: the 8-byte magic
//! `VEILVLT1`, then the outer blob. Inside the two layers: `VVP1`, an entry
//! count, and per entry its id, when it was added, its label and its value.
//!
//! A vault that can't be opened (locked by another account or PC, damaged,
//! unreadable) leaves the engine running without it: the app says so and
//! offers to clear it. Nothing is written over such a file except by
//! `vault.clear`.
//!
//! Values (and labels) live only in [`Vault`] and in the matcher built from
//! it, in buffers that are zeroized when dropped. Nothing here logs a value,
//! a label or the path, and no error message carries any of them.

use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use veil_core::detect::VaultMatcher;
use veil_core::detect::vault::{self as matching, ValueProblem};
use veil_protocol::{VAULT_MAX_ENTRIES, VaultEntryInfo, VaultListing, VaultStatus};
use zeroize::Zeroizing;

/// File magic (and format version).
const MAGIC: &[u8; 8] = b"VEILVLT1";
/// Payload magic, inside the DPAPI layers.
const PAYLOAD_MAGIC: &[u8; 4] = b"VVP1";
/// Veil's own DPAPI entropy: another program asking DPAPI to open the file
/// for this user would also have to know it.
const ENTROPY: &[u8] = b"Veil secrets vault 1 - DPAPI entropy";
/// Bigger files are not read (a full vault is well under 1 MiB).
const MAX_FILE_BYTES: u64 = 4 * 1024 * 1024;
const MAX_LABEL_BYTES: usize = matching::MAX_LABEL_CHARS * 4;
const MAX_VALUE_BYTES: usize = matching::MAX_CHARS * 4;

/// Why the vault couldn't be locked or unlocked.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum LockError {
    #[error("Windows couldn't unlock it")]
    Refused,
    #[error("this system can't lock a vault")]
    Unsupported,
}

/// Locks and unlocks the vault's bytes. DPAPI in the engine; tests may pass
/// their own.
pub trait Locker: Send + Sync {
    fn lock(&self, plain: &[u8]) -> Result<Vec<u8>, LockError>;
    fn unlock(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, LockError>;
}

/// Windows DPAPI: this account, then this PC, both with [`ENTROPY`].
pub struct Dpapi;

impl Locker for Dpapi {
    fn lock(&self, plain: &[u8]) -> Result<Vec<u8>, LockError> {
        let inner = dpapi::protect(plain, ENTROPY, false)?;
        dpapi::protect(&inner, ENTROPY, true)
    }

    fn unlock(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, LockError> {
        let inner = dpapi::unprotect(sealed, ENTROPY)?;
        dpapi::unprotect(&inner, ENTROPY)
    }
}

#[cfg(windows)]
mod dpapi {
    use windows::Win32::Foundation::{HLOCAL, LocalFree};
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_LOCAL_MACHINE, CRYPTPROTECT_UI_FORBIDDEN,
        CryptProtectData, CryptUnprotectData,
    };
    use windows::core::PCWSTR;
    use zeroize::{Zeroize, Zeroizing};

    use super::LockError;

    fn blob(bytes: &[u8]) -> Result<CRYPT_INTEGER_BLOB, LockError> {
        Ok(CRYPT_INTEGER_BLOB {
            cbData: u32::try_from(bytes.len()).map_err(|_| LockError::Refused)?,
            // DPAPI only reads input blobs.
            pbData: bytes.as_ptr().cast_mut(),
        })
    }

    /// Copy DPAPI's output out, wipe it and free it.
    fn take(out: &mut CRYPT_INTEGER_BLOB) -> Zeroizing<Vec<u8>> {
        let mut copy = Zeroizing::new(Vec::new());
        if !out.pbData.is_null() {
            // SAFETY: DPAPI allocated `cbData` bytes at `pbData` with
            // LocalAlloc; they're ours until LocalFree.
            let data = unsafe { std::slice::from_raw_parts_mut(out.pbData, out.cbData as usize) };
            copy.extend_from_slice(data);
            data.zeroize();
            // SAFETY: freed once, and the pointer is dropped right after.
            unsafe {
                let _ = LocalFree(Some(HLOCAL(out.pbData.cast())));
            }
        }
        out.pbData = std::ptr::null_mut();
        out.cbData = 0;
        copy
    }

    pub fn protect(data: &[u8], entropy: &[u8], machine: bool) -> Result<Vec<u8>, LockError> {
        let input = blob(data)?;
        let entropy = blob(entropy)?;
        let mut out = CRYPT_INTEGER_BLOB::default();
        let flags = CRYPTPROTECT_UI_FORBIDDEN
            | if machine {
                CRYPTPROTECT_LOCAL_MACHINE
            } else {
                0
            };
        // SAFETY: the input blobs point at live slices for the whole call;
        // `out` is written by DPAPI and freed by `take`.
        let done = unsafe {
            CryptProtectData(
                &input,
                PCWSTR::null(),
                Some(&entropy),
                None,
                None,
                flags,
                &mut out,
            )
        };
        let sealed = take(&mut out);
        done.map_err(|_| LockError::Refused)?;
        Ok(sealed.to_vec())
    }

    pub fn unprotect(data: &[u8], entropy: &[u8]) -> Result<Zeroizing<Vec<u8>>, LockError> {
        let input = blob(data)?;
        let entropy = blob(entropy)?;
        let mut out = CRYPT_INTEGER_BLOB::default();
        // SAFETY: as in `protect`.
        let done = unsafe {
            CryptUnprotectData(
                &input,
                None,
                Some(&entropy),
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut out,
            )
        };
        let plain = take(&mut out);
        done.map_err(|_| LockError::Refused)?;
        Ok(plain)
    }
}

#[cfg(not(windows))]
mod dpapi {
    use zeroize::Zeroizing;

    use super::LockError;

    pub fn protect(_: &[u8], _: &[u8], _: bool) -> Result<Vec<u8>, LockError> {
        Err(LockError::Unsupported)
    }

    pub fn unprotect(_: &[u8], _: &[u8]) -> Result<Zeroizing<Vec<u8>>, LockError> {
        Err(LockError::Unsupported)
    }
}

/// What went wrong with a vault call, in the user's words. Never carries a
/// value, a label or a path.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum VaultError {
    #[error("your vault couldn't be opened; clear it in the Veil app to start a new one")]
    NotOpen(VaultStatus),
    #[error("that value can't be saved: {0}")]
    Value(ValueProblem),
    #[error("that value is already in your vault")]
    Duplicate,
    #[error("your vault is full ({VAULT_MAX_ENTRIES} values at most); remove one first")]
    Full,
    #[error("that entry isn't in your vault")]
    NoSuchEntry,
    #[error("couldn't save your vault ({0})")]
    Save(String),
}

struct Entry {
    id: u64,
    added_ms: u64,
    label: Zeroizing<String>,
    value: Zeroizing<String>,
}

impl Entry {
    fn info(&self) -> VaultEntryInfo {
        VaultEntryInfo {
            id: format!("{:016x}", self.id),
            label: self.label.to_string(),
            length: matching::length_class(&self.value),
            matching: matching::check_value(&self.value).unwrap_or(matching::Matching::ExactOnly),
            added_ms: self.added_ms,
        }
    }
}

/// The vault file and its values. Counts only in `Debug`.
pub struct Vault {
    path: PathBuf,
    status: VaultStatus,
    entries: Vec<Entry>,
    locker: Arc<dyn Locker>,
}

impl std::fmt::Debug for Vault {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Vault")
            .field("status", &self.status)
            .field("entries", &self.entries.len())
            .finish_non_exhaustive()
    }
}

impl Vault {
    /// Open the vault at `path` with DPAPI. Never fails: a vault that can't
    /// be opened says so in [`status`](Self::status).
    pub fn open(path: PathBuf) -> Self {
        Self::open_with(path, Arc::new(Dpapi))
    }

    pub fn open_with(path: PathBuf, locker: Arc<dyn Locker>) -> Self {
        let (status, entries) = match read(&path, &*locker) {
            Ok(entries) => (VaultStatus::Ready, entries),
            Err(status) => (status, Vec::new()),
        };
        match status {
            VaultStatus::Ready if entries.is_empty() => {}
            VaultStatus::Ready => tracing::info!(entries = entries.len(), "secrets vault opened"),
            other => tracing::warn!(status = ?other, "the secrets vault couldn't be opened"),
        }
        Self {
            path,
            status,
            entries,
            locker,
        }
    }

    pub fn status(&self) -> VaultStatus {
        self.status
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Ids, labels, length classes, how each is matched and when it was
    /// added. Never a value.
    pub fn listing(&self) -> VaultListing {
        VaultListing {
            status: self.status,
            entries: self.entries.iter().map(Entry::info).collect(),
            max_entries: VAULT_MAX_ENTRIES as u32,
        }
    }

    /// The matcher for detectors and the paste guard; `None` when there is
    /// nothing to look for.
    pub fn matcher(&self) -> Option<Arc<VaultMatcher>> {
        (!self.entries.is_empty()).then(|| {
            Arc::new(VaultMatcher::new(
                self.entries.iter().map(|e| e.value.as_str()),
            ))
        })
    }

    fn ready(&self) -> Result<(), VaultError> {
        match self.status {
            VaultStatus::Ready => Ok(()),
            other => Err(VaultError::NotOpen(other)),
        }
    }

    /// Save a value. `now_ms` is wall-clock Unix milliseconds.
    pub fn add(
        &mut self,
        label: &str,
        value: &str,
        now_ms: u64,
    ) -> Result<VaultEntryInfo, VaultError> {
        self.ready()?;
        let value = matching::normalize_value(value);
        matching::check_value(value).map_err(VaultError::Value)?;
        if self.entries.iter().any(|e| e.value.as_str() == value) {
            return Err(VaultError::Duplicate);
        }
        if self.entries.len() >= VAULT_MAX_ENTRIES {
            return Err(VaultError::Full);
        }
        let mut id = random_id();
        while id == 0 || self.entries.iter().any(|e| e.id == id) {
            id = random_id();
        }
        self.entries.push(Entry {
            id,
            added_ms: now_ms,
            label: Zeroizing::new(matching::normalize_label(label)),
            value: Zeroizing::new(value.to_string()),
        });
        if let Err(e) = self.save() {
            self.entries.pop();
            return Err(e);
        }
        Ok(self.entries[self.entries.len() - 1].info())
    }

    /// Forget one value.
    pub fn remove(&mut self, id: &str) -> Result<(), VaultError> {
        self.ready()?;
        let id = u64::from_str_radix(id.trim(), 16).map_err(|_| VaultError::NoSuchEntry)?;
        let at = self
            .entries
            .iter()
            .position(|e| e.id == id)
            .ok_or(VaultError::NoSuchEntry)?;
        let removed = self.entries.remove(at);
        if let Err(e) = self.save() {
            self.entries.insert(at, removed);
            return Err(e);
        }
        Ok(())
    }

    /// Forget everything and delete the file, whatever state it was in.
    pub fn clear(&mut self) -> Result<(), VaultError> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(VaultError::Save(format!("{:?}", e.kind()))),
        }
        self.entries.clear();
        self.status = VaultStatus::Ready;
        Ok(())
    }

    /// Write the vault (or delete the file when it's empty).
    fn save(&self) -> Result<(), VaultError> {
        if self.entries.is_empty() {
            return match std::fs::remove_file(&self.path) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => {
                    Err(VaultError::Save(format!("{:?}", e.kind())))
                }
                _ => Ok(()),
            };
        }
        let payload = encode(&self.entries);
        let sealed = self
            .locker
            .lock(&payload)
            .map_err(|e| VaultError::Save(e.to_string()))?;
        let mut file = Vec::with_capacity(MAGIC.len() + sealed.len());
        file.extend_from_slice(MAGIC);
        file.extend_from_slice(&sealed);
        write_atomic(&self.path, &file).map_err(|e| VaultError::Save(format!("{e:?}")))
    }
}

fn random_id() -> u64 {
    let mut b = [0u8; 8];
    rand::fill(&mut b[..]);
    u64::from_le_bytes(b)
}

fn write_atomic(path: &Path, bytes: &[u8]) -> Result<(), io::ErrorKind> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.kind())?;
    }
    let tmp = path.with_extension("dat.tmp");
    let written = std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, path));
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e.kind());
    }
    Ok(())
}

/// Read and unlock the vault file. No file is an empty vault.
fn read(path: &Path, locker: &dyn Locker) -> Result<Vec<Entry>, VaultStatus> {
    match std::fs::metadata(path) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(_) => return Err(VaultStatus::Unavailable),
        Ok(m) if m.len() > MAX_FILE_BYTES => return Err(VaultStatus::Damaged),
        Ok(_) => {}
    }
    let bytes = std::fs::read(path).map_err(|_| VaultStatus::Unavailable)?;
    let sealed = bytes.strip_prefix(&MAGIC[..]).ok_or(VaultStatus::Damaged)?;
    if sealed.is_empty() {
        return Err(VaultStatus::Damaged);
    }
    let payload = locker.unlock(sealed).map_err(|e| match e {
        LockError::Refused => VaultStatus::Locked,
        LockError::Unsupported => VaultStatus::Unavailable,
    })?;
    decode(&payload).ok_or(VaultStatus::Damaged)
}

fn encode(entries: &[Entry]) -> Zeroizing<Vec<u8>> {
    let size: usize = entries
        .iter()
        .map(|e| 24 + e.label.len() + e.value.len())
        .sum();
    let mut out = Zeroizing::new(Vec::with_capacity(8 + size));
    out.extend_from_slice(PAYLOAD_MAGIC);
    out.extend_from_slice(&(entries.len() as u32).to_le_bytes());
    for e in entries {
        out.extend_from_slice(&e.id.to_le_bytes());
        out.extend_from_slice(&e.added_ms.to_le_bytes());
        out.extend_from_slice(&(e.label.len() as u32).to_le_bytes());
        out.extend_from_slice(e.label.as_bytes());
        out.extend_from_slice(&(e.value.len() as u32).to_le_bytes());
        out.extend_from_slice(e.value.as_bytes());
    }
    out
}

struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Option<&'a [u8]> {
        if n > self.bytes.len() {
            return None;
        }
        let (head, rest) = self.bytes.split_at(n);
        self.bytes = rest;
        Some(head)
    }

    fn u32(&mut self) -> Option<u32> {
        Some(u32::from_le_bytes(self.take(4)?.try_into().ok()?))
    }

    fn u64(&mut self) -> Option<u64> {
        Some(u64::from_le_bytes(self.take(8)?.try_into().ok()?))
    }

    fn text(&mut self, max: usize) -> Option<Zeroizing<String>> {
        let len = self.u32()? as usize;
        if len > max {
            return None;
        }
        let raw = self.take(len)?;
        let text = std::str::from_utf8(raw).ok()?;
        Some(Zeroizing::new(text.to_string()))
    }
}

/// Parse the unlocked payload. `None` when anything is off. Entries whose
/// value Veil wouldn't take now are dropped, duplicates too.
fn decode(payload: &[u8]) -> Option<Vec<Entry>> {
    let mut r = Reader { bytes: payload };
    if r.take(4)? != PAYLOAD_MAGIC {
        return None;
    }
    let count = r.u32()? as usize;
    if count > VAULT_MAX_ENTRIES {
        return None;
    }
    let mut entries: Vec<Entry> = Vec::with_capacity(count);
    for _ in 0..count {
        let id = r.u64()?;
        let added_ms = r.u64()?;
        let label = r.text(MAX_LABEL_BYTES)?;
        let value = r.text(MAX_VALUE_BYTES)?;
        let usable = matching::check_value(&value).is_ok()
            && id != 0
            && !entries.iter().any(|e| e.id == id || e.value == value);
        if usable {
            entries.push(Entry {
                id,
                added_ms,
                label,
                value,
            });
        }
    }
    if !r.bytes.is_empty() {
        return None;
    }
    Some(entries)
}

/// Wall-clock Unix milliseconds, for "added" dates.
pub fn unix_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

#[cfg(test)]
mod tests;

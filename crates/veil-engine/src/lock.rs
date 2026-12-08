//! The PIN lock: once the user sets a PIN, settings and anything that lets
//! viewers see more need it, so a sibling or a remote-control guest can't
//! turn Veil down. The engine enforces it (see `ipc::conn::GUARDED`); the
//! app and the Discord mod only ask for the PIN. docs/engine.md#pin-lock.
//!
//! - The PIN is kept only as an Argon2id hash with a random salt, in its own
//!   file (`lock.json`, [`crate::paths::EnginePaths::lock`]), never in
//!   config.json. It's never sent back over IPC, logged or printed.
//! - Unlocking is per connection and lasts [`UNLOCK_MS`] after the last
//!   guarded call; `lock.lock` locks every connection again.
//! - After [`FREE_TRIES`] wrong PINs each try waits longer: 30 s, then
//!   twice as long each time, up to an hour ([`wait_after`]). The count and
//!   the wait live in the lock file, so restarting the engine doesn't reset
//!   them.
//! - A lock file that can't be read keeps everything locked (fail closed)
//!   until it's reset by hand: delete lock.json ([`PinLock::poll_removed`]
//!   notices within a second; a closed Veil reads it at its next start).
//!   That's also the way out when the PIN is forgotten. This is a lock
//!   against people using the PC's own Veil, not against the PC's owner.
//!
//! Hashing is slow on purpose (tens of milliseconds): [`Verifier`] and
//! [`NewPin`] do it with no engine lock held.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use argon2::{Algorithm, Argon2, Params, Version};
use serde::{Deserialize, Serialize};
use veil_protocol::{LockInfo, PIN_MAX_LEN, PIN_MIN_LEN};
use zeroize::Zeroizing;

use crate::config_store::write_atomic;

/// How long an unlocked connection stays unlocked after its last guarded
/// call.
pub const UNLOCK_MS: u64 = 5 * 60_000;
/// Wrong PINs allowed before the first wait (typos happen).
pub const FREE_TRIES: u32 = 3;
/// The first wait; each wrong PIN after it doubles the wait.
pub const FIRST_WAIT_MS: u64 = 30_000;
/// The longest wait between tries.
pub const MAX_WAIT_MS: u64 = 60 * 60_000;

const FILE_VERSION: u32 = 1;
const KDF_NAME: &str = "argon2id";
const SALT_LEN: usize = 16;
const HASH_LEN: usize = 32;

/// Argon2id costs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KdfCost {
    /// Memory in KiB.
    pub m_kib: u32,
    /// Passes.
    pub t: u32,
    /// Lanes.
    pub p: u32,
}

impl KdfCost {
    /// 19 MiB, 2 passes, 1 lane: OWASP's Argon2id recommendation.
    pub const DEFAULT: Self = Self {
        m_kib: 19 * 1024,
        t: 2,
        p: 1,
    };

    /// Costs read from a file stay within reason, so a damaged or edited
    /// file can't make every try take gigabytes or minutes.
    fn sane(self) -> bool {
        (1..=4).contains(&self.p)
            && (8 * self.p..=256 * 1024).contains(&self.m_kib)
            && (1..=10).contains(&self.t)
    }
}

/// A PIN is 4 to 12 digits.
pub fn valid_pin(pin: &str) -> bool {
    (PIN_MIN_LEN..=PIN_MAX_LEN).contains(&pin.len()) && pin.bytes().all(|b| b.is_ascii_digit())
}

/// How long to wait after `failures` wrong PINs in a row.
pub fn wait_after(failures: u32) -> u64 {
    if failures < FREE_TRIES {
        return 0;
    }
    let doublings = (failures - FREE_TRIES).min(20);
    FIRST_WAIT_MS
        .saturating_mul(1u64 << doublings)
        .min(MAX_WAIT_MS)
}

fn derive(pin: &str, salt: &[u8], cost: KdfCost) -> Option<Zeroizing<[u8; HASH_LEN]>> {
    let params = Params::new(cost.m_kib, cost.t, cost.p, Some(HASH_LEN)).ok()?;
    let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, params);
    let mut out = Zeroizing::new([0u8; HASH_LEN]);
    argon
        .hash_password_into(pin.as_bytes(), salt, out.as_mut_slice())
        .ok()?;
    Some(out)
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn to_hex(bytes: &[u8]) -> String {
    const DIGITS: &[u8; 16] = b"0123456789abcdef";
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push(DIGITS[usize::from(b >> 4)] as char);
        s.push(DIGITS[usize::from(b & 0xf)] as char);
    }
    s
}

fn from_hex<const N: usize>(s: &str) -> Option<[u8; N]> {
    let s = s.as_bytes();
    if s.len() != N * 2 {
        return None;
    }
    let nibble = |c: u8| (c as char).to_digit(16).map(|d| d as u8);
    let mut out = [0u8; N];
    for (i, [hi, lo]) in s.as_chunks::<2>().0.iter().enumerate() {
        out[i] = (nibble(*hi)? << 4) | nibble(*lo)?;
    }
    Some(out)
}

/// lock.json on disk. No `Debug`: it holds the hash.
#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct LockFile {
    version: u32,
    kdf: String,
    m_kib: u32,
    t: u32,
    p: u32,
    salt: String,
    hash: String,
    /// Wrong PINs in a row.
    #[serde(default)]
    failures: u32,
    /// Unix time (ms) before which no try is allowed.
    #[serde(default)]
    retry_after: u64,
}

#[derive(Clone)]
struct Record {
    cost: KdfCost,
    salt: [u8; SALT_LEN],
    hash: [u8; HASH_LEN],
    failures: u32,
    /// Unix time (ms) before which no try is allowed.
    retry_after: u64,
}

impl Record {
    fn parse(bytes: &[u8]) -> Option<Self> {
        let bytes = bytes.strip_prefix(b"\xEF\xBB\xBF").unwrap_or(bytes);
        let f: LockFile = serde_json::from_slice(bytes).ok()?;
        if f.version != FILE_VERSION || f.kdf != KDF_NAME {
            return None;
        }
        let cost = KdfCost {
            m_kib: f.m_kib,
            t: f.t,
            p: f.p,
        };
        if !cost.sane() {
            return None;
        }
        Some(Self {
            cost,
            salt: from_hex(&f.salt)?,
            hash: from_hex(&f.hash)?,
            failures: f.failures,
            retry_after: f.retry_after,
        })
    }

    fn encode(&self) -> Result<Vec<u8>, serde_json::Error> {
        let mut bytes = serde_json::to_vec_pretty(&LockFile {
            version: FILE_VERSION,
            kdf: KDF_NAME.into(),
            m_kib: self.cost.m_kib,
            t: self.cost.t,
            p: self.cost.p,
            salt: to_hex(&self.salt),
            hash: to_hex(&self.hash),
            failures: self.failures,
            retry_after: self.retry_after,
        })?;
        bytes.push(b'\n');
        Ok(bytes)
    }
}

/// Never prints the salt or the hash.
impl std::fmt::Debug for Record {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Record")
            .field("cost", &self.cost)
            .field("failures", &self.failures)
            .finish_non_exhaustive()
    }
}

#[derive(Debug)]
enum Stored {
    /// No PIN: nothing is locked.
    Unset,
    Set(Record),
    /// The file exists but can't be read: locked, and no PIN can be checked.
    Damaged,
}

/// What a PIN is checked against, copied out so hashing needs no lock.
pub struct Verifier {
    cost: KdfCost,
    salt: [u8; SALT_LEN],
    hash: [u8; HASH_LEN],
}

impl Verifier {
    /// Slow on purpose.
    pub fn matches(&self, pin: &str) -> bool {
        derive(pin, &self.salt, self.cost).is_some_and(|h| ct_eq(&h[..], &self.hash))
    }
}

/// A new PIN, hashed with a fresh salt. Slow on purpose.
pub struct NewPin(Record);

impl NewPin {
    pub fn hash(pin: &str, cost: KdfCost) -> Option<Self> {
        let mut salt = [0u8; SALT_LEN];
        rand::fill(&mut salt[..]);
        let hash = derive(pin, &salt, cost)?;
        Some(Self(Record {
            cost,
            salt,
            hash: *hash,
            failures: 0,
            retry_after: 0,
        }))
    }
}

/// Why a PIN can't be checked right now.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Refused {
    /// No PIN is set.
    NoPin,
    /// The lock file can't be read.
    Damaged,
    /// Too soon after wrong PINs: try again in this many ms.
    Wait(u64),
}

#[derive(Debug)]
pub struct PinLock {
    path: PathBuf,
    stored: Stored,
    /// Engine clock (ms) before which no try is allowed.
    retry_at: u64,
    /// Unlocked connections and when each locks again (engine clock).
    unlocked: BTreeMap<u64, u64>,
}

impl PinLock {
    /// Read the lock file. `now` is the engine clock, `wall` Unix time (ms):
    /// a wait that was running when the engine stopped carries on, but
    /// never longer than its full length (a clock set back can't extend it).
    pub fn open(path: impl Into<PathBuf>, now: u64, wall: u64) -> Self {
        let path = path.into();
        let stored = match std::fs::read(&path) {
            Ok(bytes) => match Record::parse(&bytes) {
                Some(r) => Stored::Set(r),
                None => {
                    tracing::warn!("the PIN lock file can't be read; Veil stays locked");
                    Stored::Damaged
                }
            },
            Err(e) if e.kind() == io::ErrorKind::NotFound => Stored::Unset,
            Err(e) => {
                tracing::warn!(kind = ?e.kind(), "couldn't read the PIN lock file; Veil stays locked");
                Stored::Damaged
            }
        };
        let retry_at = match &stored {
            Stored::Set(r) => now.saturating_add(
                r.retry_after
                    .saturating_sub(wall)
                    .min(wait_after(r.failures)),
            ),
            _ => 0,
        };
        Self {
            path,
            stored,
            retry_at,
            unlocked: BTreeMap::new(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    /// A PIN is set (or the lock file can't be read, which locks too).
    pub fn is_set(&self) -> bool {
        !matches!(self.stored, Stored::Unset)
    }

    pub fn damaged(&self) -> bool {
        matches!(self.stored, Stored::Damaged)
    }

    /// May this connection make guarded calls now?
    pub fn allows(&self, conn: u64, now: u64) -> bool {
        match self.stored {
            Stored::Unset => true,
            Stored::Damaged => false,
            Stored::Set(_) => self.unlocked.get(&conn).is_some_and(|&until| now < until),
        }
    }

    /// A guarded call went through: stay unlocked a while longer.
    pub fn touch(&mut self, conn: u64, now: u64) {
        if let Some(until) = self.unlocked.get_mut(&conn)
            && now < *until
        {
            *until = now.saturating_add(UNLOCK_MS);
        }
    }

    /// Unlock a connection (after its PIN was checked).
    pub fn unlock(&mut self, conn: u64, now: u64) {
        if matches!(self.stored, Stored::Set(_)) {
            self.unlocked.insert(conn, now.saturating_add(UNLOCK_MS));
        }
    }

    /// Lock every connection again.
    pub fn lock_all(&mut self) {
        self.unlocked.clear();
    }

    /// The connection closed.
    pub fn forget(&mut self, conn: u64) {
        self.unlocked.remove(&conn);
    }

    pub fn info(&self, conn: u64, now: u64) -> LockInfo {
        let unlock_ms = match self.stored {
            Stored::Set(_) => self
                .unlocked
                .get(&conn)
                .filter(|&&until| now < until)
                .map(|until| until - now),
            _ => None,
        };
        LockInfo {
            set: self.is_set(),
            unlocked: self.allows(conn, now),
            unlock_ms,
            retry_ms: (self.is_set() && self.retry_at > now).then(|| self.retry_at - now),
            damaged: self.damaged(),
        }
    }

    /// What to check a PIN against, unless it's too soon to try.
    pub fn verifier(&self, now: u64) -> Result<Verifier, Refused> {
        match &self.stored {
            Stored::Unset => Err(Refused::NoPin),
            Stored::Damaged => Err(Refused::Damaged),
            Stored::Set(_) if now < self.retry_at => Err(Refused::Wait(self.retry_at - now)),
            Stored::Set(r) => Ok(Verifier {
                cost: r.cost,
                salt: r.salt,
                hash: r.hash,
            }),
        }
    }

    /// The outcome of checking a PIN from [`Self::verifier`]: a right one
    /// clears the count of wrong ones, a wrong one adds to it and may start
    /// a wait (kept in the file). Returns how long until the next try.
    pub fn record(&mut self, ok: bool, now: u64, wall: u64) -> Option<u64> {
        let Stored::Set(r) = &mut self.stored else {
            return None;
        };
        if ok {
            self.retry_at = 0;
            if r.failures != 0 || r.retry_after != 0 {
                r.failures = 0;
                r.retry_after = 0;
                self.persist();
            }
            return None;
        }
        r.failures = r.failures.saturating_add(1);
        let wait = wait_after(r.failures);
        r.retry_after = wall.saturating_add(wait);
        self.retry_at = now.saturating_add(wait);
        tracing::info!(wait_s = wait / 1000, "wrong PIN");
        self.persist();
        (wait > 0).then_some(wait)
    }

    /// Keep the count of wrong PINs on disk. A failed write keeps it in
    /// memory for this run.
    fn persist(&self) {
        let Stored::Set(r) = &self.stored else { return };
        let written = r
            .encode()
            .map_err(io::Error::other)
            .and_then(|bytes| write_atomic(&self.path, &bytes));
        if let Err(e) = written {
            tracing::warn!(kind = ?e.kind(), "couldn't update the PIN lock file");
        }
    }

    /// Use a new PIN from now on. The connection that set it stays
    /// unlocked; every other one is locked.
    pub fn set(&mut self, new: NewPin, conn: u64, now: u64) -> io::Result<()> {
        let bytes = new.0.encode().map_err(io::Error::other)?;
        write_atomic(&self.path, &bytes)?;
        self.stored = Stored::Set(new.0);
        self.retry_at = 0;
        self.unlocked.clear();
        self.unlock(conn, now);
        Ok(())
    }

    /// The user deleted the lock file by hand (the documented reset for a
    /// forgotten PIN or a damaged file): the PIN is off. True when that just
    /// happened. A file that changed or appeared is left alone until the
    /// next start.
    pub fn poll_removed(&mut self) -> bool {
        if matches!(self.stored, Stored::Unset) {
            return false;
        }
        match std::fs::metadata(&self.path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                self.stored = Stored::Unset;
                self.retry_at = 0;
                self.unlocked.clear();
                true
            }
            _ => false,
        }
    }

    /// Remove the PIN: nothing is locked any more.
    pub fn clear(&mut self) -> io::Result<()> {
        match std::fs::remove_file(&self.path) {
            Ok(()) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        self.stored = Stored::Unset;
        self.retry_at = 0;
        self.unlocked.clear();
        Ok(())
    }
}

/// Unix time in ms (0 if the clock is before 1970).
pub fn wall_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TempDir;

    /// Cheap costs keep these tests quick; the engine uses the default.
    const TEST_COST: KdfCost = KdfCost {
        m_kib: 64,
        t: 1,
        p: 1,
    };
    const CONN: u64 = 7;
    const OTHER: u64 = 8;

    fn with_pin(dir: &TempDir, pin: &str) -> PinLock {
        let mut lock = PinLock::open(dir.path().join("lock.json"), 1_000, 1_000_000);
        lock.set(NewPin::hash(pin, TEST_COST).unwrap(), CONN, 1_000)
            .unwrap();
        lock
    }

    fn attempt(lock: &mut PinLock, pin: &str, now: u64, wall: u64) -> Result<bool, Refused> {
        let v = lock.verifier(now)?;
        let ok = v.matches(pin);
        lock.record(ok, now, wall);
        Ok(ok)
    }

    #[test]
    fn pins_are_four_to_twelve_digits() {
        for ok in ["0000", "1234", "123456789012"] {
            assert!(valid_pin(ok), "{ok}");
        }
        for bad in ["", "123", "1234567890123", "12a4", "12 34", "١٢٣٤", "-123"] {
            assert!(!valid_pin(bad), "{bad}");
        }
    }

    #[test]
    fn hash_is_salted_slow_argon2id_and_never_the_pin() {
        let dir = TempDir::new();
        let lock = with_pin(&dir, "8642");
        let text = std::fs::read_to_string(lock.path()).unwrap();
        assert!(!text.contains("8642"));
        assert!(text.contains("\"kdf\": \"argon2id\""));
        let a = NewPin::hash("8642", TEST_COST).unwrap();
        let b = NewPin::hash("8642", TEST_COST).unwrap();
        assert_ne!(a.0.salt, b.0.salt, "fresh salt each time");
        assert_ne!(a.0.hash, b.0.hash, "same PIN, different hash");
        // The default costs are what the engine stores.
        let d = NewPin::hash("8642", KdfCost::DEFAULT).unwrap();
        let file: serde_json::Value = serde_json::from_slice(&d.0.encode().unwrap()).unwrap();
        assert_eq!(file["mKib"], 19 * 1024);
        assert_eq!(file["t"], 2);
        assert!(!format!("{:?}", d.0).contains(&to_hex(&d.0.hash)));
        let v = Verifier {
            cost: d.0.cost,
            salt: d.0.salt,
            hash: d.0.hash,
        };
        assert!(v.matches("8642"));
        assert!(!v.matches("8643"));
        assert!(!v.matches("86420"));
    }

    #[test]
    fn backoff_starts_after_three_tries_and_doubles_to_an_hour() {
        assert_eq!(wait_after(0), 0);
        assert_eq!(wait_after(2), 0);
        assert_eq!(wait_after(3), 30_000);
        assert_eq!(wait_after(4), 60_000);
        assert_eq!(wait_after(5), 120_000);
        assert_eq!(wait_after(9), 1_920_000);
        assert_eq!(wait_after(10), MAX_WAIT_MS);
        assert_eq!(wait_after(u32::MAX), MAX_WAIT_MS);
    }

    #[test]
    fn wrong_pins_back_off_and_a_right_one_resets() {
        let dir = TempDir::new();
        let mut lock = with_pin(&dir, "2468");
        let (mut now, mut wall) = (10_000, 5_000_000);
        for _ in 0..2 {
            assert_eq!(attempt(&mut lock, "1111", now, wall), Ok(false));
        }
        // The third wrong PIN starts a 30 s wait.
        assert_eq!(attempt(&mut lock, "1111", now, wall), Ok(false));
        assert_eq!(lock.info(OTHER, now).retry_ms, Some(30_000));
        // Even the right PIN isn't checked during the wait.
        assert_eq!(
            attempt(&mut lock, "2468", now + 29_999, wall),
            Err(Refused::Wait(1))
        );
        now += 30_000;
        wall += 30_000;
        assert_eq!(attempt(&mut lock, "0000", now, wall), Ok(false));
        assert_eq!(lock.info(OTHER, now).retry_ms, Some(60_000));
        now += 60_000;
        wall += 60_000;
        assert_eq!(attempt(&mut lock, "2468", now, wall), Ok(true));
        assert_eq!(lock.info(OTHER, now).retry_ms, None);
        let file: serde_json::Value =
            serde_json::from_str(&std::fs::read_to_string(lock.path()).unwrap()).unwrap();
        assert_eq!(file["failures"], 0);
        assert_eq!(file["retryAfter"], 0);
    }

    #[test]
    fn backoff_survives_a_restart_but_not_a_clock_set_back() {
        let dir = TempDir::new();
        let mut lock = with_pin(&dir, "2468");
        for _ in 0..3 {
            let _ = attempt(&mut lock, "1357", 50_000, 100_000_000);
        }
        assert_eq!(attempt(&mut lock, "1357", 80_000, 100_030_000), Ok(false));
        assert_eq!(lock.info(CONN, 80_000).retry_ms, Some(60_000));
        drop(lock);

        // The engine restarts 10 s later (its clock starts over).
        let lock = PinLock::open(dir.path().join("lock.json"), 100, 100_040_000);
        assert_eq!(lock.info(CONN, 100).retry_ms, Some(50_000));
        assert!(matches!(lock.verifier(100), Err(Refused::Wait(50_000))));
        assert!(!lock.allows(CONN, 100), "a restart locks everyone");

        // Setting the clock back a day doesn't make the wait longer than its full length.
        let lock = PinLock::open(dir.path().join("lock.json"), 0, 100_000_000 - 86_400_000);
        assert_eq!(lock.info(CONN, 0).retry_ms, Some(60_000));

        // The count carries on: one more wrong PIN after the wait doubles it.
        let mut lock = PinLock::open(dir.path().join("lock.json"), 0, 100_100_000);
        assert_eq!(attempt(&mut lock, "1357", 0, 100_100_000), Ok(false));
        assert_eq!(lock.info(CONN, 0).retry_ms, Some(120_000));
    }

    #[test]
    fn unlock_is_per_connection_and_expires_unless_used() {
        let dir = TempDir::new();
        let mut lock = with_pin(&dir, "2468");
        // Setting the PIN leaves the setter unlocked, everyone else locked.
        assert!(lock.allows(CONN, 1_000));
        assert!(!lock.allows(OTHER, 1_000));
        let start = 1_000;
        assert_eq!(lock.info(CONN, start).unlock_ms, Some(UNLOCK_MS));
        // Using it keeps it unlocked.
        lock.touch(CONN, start + UNLOCK_MS - 1);
        assert!(lock.allows(CONN, start + 2 * UNLOCK_MS - 2));
        // Idle for the whole time: locked again, and touching doesn't revive it.
        let later = start + 2 * UNLOCK_MS;
        assert!(!lock.allows(CONN, later));
        lock.touch(CONN, later);
        assert!(!lock.allows(CONN, later));
        assert_eq!(lock.info(CONN, later).unlock_ms, None);

        lock.unlock(OTHER, later);
        assert!(lock.allows(OTHER, later) && !lock.allows(CONN, later));
        lock.forget(OTHER);
        assert!(!lock.allows(OTHER, later));
        lock.unlock(CONN, later);
        lock.unlock(OTHER, later);
        lock.lock_all();
        assert!(!lock.allows(CONN, later) && !lock.allows(OTHER, later));
    }

    #[test]
    fn no_pin_means_unlocked_and_clear_removes_the_file() {
        let dir = TempDir::new();
        let path = dir.path().join("lock.json");
        let mut lock = PinLock::open(&path, 0, 0);
        assert!(!lock.is_set());
        assert!(lock.allows(CONN, 0));
        assert!(matches!(lock.verifier(0), Err(Refused::NoPin)));
        assert_eq!(
            lock.info(CONN, 0),
            LockInfo {
                set: false,
                unlocked: true,
                ..LockInfo::default()
            }
        );
        lock.unlock(CONN, 0);
        assert_eq!(lock.info(CONN, 0).unlock_ms, None);

        let mut lock = with_pin(&dir, "2468");
        assert!(path.exists());
        lock.clear().unwrap();
        assert!(!path.exists());
        assert!(lock.allows(OTHER, 0));
        assert!(!PinLock::open(&path, 0, 0).is_set());
    }

    #[test]
    fn a_damaged_lock_file_fails_closed() {
        let dir = TempDir::new();
        let path = dir.path().join("lock.json");
        for bad in [
            &b"{ not json"[..],
            br#"{"version":1,"kdf":"argon2id","mKib":19456,"t":2,"p":1,"salt":"zz","hash":"00"}"#,
            br#"{"version":1,"kdf":"md5","mKib":19456,"t":2,"p":1,"salt":"00000000000000000000000000000000","hash":"0000000000000000000000000000000000000000000000000000000000000000"}"#,
            // Costs out of bounds: a crafted file can't make every try take gigabytes.
            br#"{"version":1,"kdf":"argon2id","mKib":99999999,"t":2,"p":1,"salt":"00000000000000000000000000000000","hash":"0000000000000000000000000000000000000000000000000000000000000000"}"#,
            br#"{"version":2,"kdf":"argon2id","mKib":19456,"t":2,"p":1,"salt":"00000000000000000000000000000000","hash":"0000000000000000000000000000000000000000000000000000000000000000"}"#,
        ] {
            std::fs::write(&path, bad).unwrap();
            let mut lock = PinLock::open(&path, 0, 0);
            assert!(lock.is_set() && lock.damaged());
            lock.unlock(CONN, 0);
            assert!(!lock.allows(CONN, 0), "nothing unlocks a damaged lock");
            assert!(matches!(lock.verifier(0), Err(Refused::Damaged)));
            assert!(lock.info(CONN, 0).damaged);
        }
        // Deleting the file is the documented reset: noticed while running...
        let mut lock = PinLock::open(&path, 0, 0);
        assert!(!lock.poll_removed(), "still there");
        std::fs::remove_file(&path).unwrap();
        assert!(lock.poll_removed());
        assert!(!lock.is_set() && lock.allows(CONN, 0));
        assert!(!lock.poll_removed(), "once");
        // ...and at the next start.
        assert!(!PinLock::open(&path, 0, 0).is_set());
    }

    #[test]
    fn hex_round_trips() {
        let bytes = [0u8, 1, 0x7f, 0x80, 0xff, 0xab];
        assert_eq!(to_hex(&bytes), "00017f80ffab");
        assert_eq!(from_hex::<6>("00017F80ffab"), Some(bytes));
        assert_eq!(from_hex::<6>("00017f80ffa"), None);
        assert_eq!(from_hex::<3>("zz0000"), None);
    }
}

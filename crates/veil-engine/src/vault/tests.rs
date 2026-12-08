//! Vault store tests. Every value is made up; files live in a temp folder.

use super::*;
use crate::testutil::TempDir;

const VALUE: &str = "fake-vault-Tr0ub4dor&3x";
const LABEL: &str = "Fake bank login";

/// Reversible scrambling instead of DPAPI, for format tests that should run
/// anywhere. Refuses on request.
struct TestLocker {
    refuse: std::sync::atomic::AtomicBool,
}

impl TestLocker {
    fn new() -> Arc<Self> {
        Arc::new(Self {
            refuse: std::sync::atomic::AtomicBool::new(false),
        })
    }
}

impl Locker for TestLocker {
    fn lock(&self, plain: &[u8]) -> Result<Vec<u8>, LockError> {
        if self.refuse.load(std::sync::atomic::Ordering::SeqCst) {
            return Err(LockError::Refused);
        }
        let mut out = b"TL".to_vec();
        out.extend(plain.iter().map(|b| b ^ 0x5a));
        Ok(out)
    }

    fn unlock(&self, sealed: &[u8]) -> Result<Zeroizing<Vec<u8>>, LockError> {
        let body = sealed.strip_prefix(b"TL").ok_or(LockError::Refused)?;
        Ok(Zeroizing::new(body.iter().map(|b| b ^ 0x5a).collect()))
    }
}

fn contains(hay: &[u8], needle: &[u8]) -> bool {
    hay.windows(needle.len()).any(|w| w == needle)
}

#[test]
fn add_list_remove_and_reopen() {
    let dir = TempDir::new();
    let path = dir.path().join("vault.dat");
    let locker = TestLocker::new();
    let mut v = Vault::open_with(path.clone(), locker.clone());
    assert_eq!(v.status(), VaultStatus::Ready);
    assert!(v.matcher().is_none(), "nothing to look for yet");
    assert!(!path.exists(), "an empty vault has no file");

    let info = v
        .add(&format!("  {LABEL}  "), &format!("{VALUE}\r\n"), 1_000)
        .unwrap();
    assert_eq!(info.label, LABEL);
    assert_eq!(info.id.len(), 16);
    assert_eq!(info.added_ms, 1_000);
    assert_eq!(info.length, veil_protocol::VaultLength::Medium);
    assert_eq!(info.matching, veil_protocol::VaultMatching::Full);
    let short = v.add("", "fake42", 2_000).unwrap();
    assert_eq!(short.matching, veil_protocol::VaultMatching::WholeWord);
    assert_eq!(v.len(), 2);

    // The listing (what goes over the pipe) never holds a value.
    let listing = serde_json::to_string(&v.listing()).unwrap();
    assert!(!listing.contains("Tr0ub4dor") && !listing.contains("fake42"));
    assert!(listing.contains(LABEL));
    // Neither does Debug.
    assert!(!format!("{v:?}").contains("Tr0ub4dor"));

    let m = v.matcher().unwrap();
    assert_eq!(m.len(), 2);
    assert_eq!(m.find(&format!("pw {VALUE}")).len(), 1);

    // Reopen: same entries, same ids.
    let again = Vault::open_with(path.clone(), locker.clone());
    assert_eq!(again.status(), VaultStatus::Ready);
    assert_eq!(again.listing(), v.listing());

    v.remove(&info.id).unwrap();
    assert_eq!(v.remove(&info.id), Err(VaultError::NoSuchEntry));
    assert_eq!(v.remove("not hex"), Err(VaultError::NoSuchEntry));
    assert_eq!(Vault::open_with(path.clone(), locker.clone()).len(), 1);
    v.remove(&short.id).unwrap();
    assert!(!path.exists(), "removing the last value deletes the file");
}

#[test]
fn values_are_checked() {
    let dir = TempDir::new();
    let mut v = Vault::open_with(dir.path().join("vault.dat"), TestLocker::new());
    assert_eq!(
        v.add("x", "  abc  ", 1),
        Err(VaultError::Value(ValueProblem::TooShort))
    );
    assert_eq!(
        v.add("x", "   ", 1),
        Err(VaultError::Value(ValueProblem::Empty))
    );
    assert_eq!(
        v.add("x", &"y".repeat(matching::MAX_CHARS + 1), 1),
        Err(VaultError::Value(ValueProblem::TooLong))
    );
    v.add("x", VALUE, 1).unwrap();
    assert_eq!(
        v.add("y", &format!(" {VALUE} "), 1),
        Err(VaultError::Duplicate)
    );
    for i in 1..VAULT_MAX_ENTRIES {
        v.add("", &format!("fake-value-{i:04}"), 1).unwrap();
    }
    assert_eq!(v.add("", "fake-one-too-many", 1), Err(VaultError::Full));
    // Errors never echo what was sent.
    let e = v.add("", VALUE, 1).unwrap_err().to_string();
    assert!(!e.contains("Tr0ub4dor"));
    // A long label is cut.
    let mut v = Vault::open_with(dir.path().join("other.dat"), TestLocker::new());
    let info = v.add(&"L".repeat(300), VALUE, 1).unwrap();
    assert_eq!(info.label.chars().count(), matching::MAX_LABEL_CHARS);
}

#[test]
fn a_failed_save_changes_nothing() {
    let dir = TempDir::new();
    let path = dir.path().join("vault.dat");
    let locker = TestLocker::new();
    let mut v = Vault::open_with(path.clone(), locker.clone());
    let kept = v.add("", VALUE, 1).unwrap();
    v.add("", "fake-second-value", 2).unwrap();
    locker
        .refuse
        .store(true, std::sync::atomic::Ordering::SeqCst);
    assert!(matches!(
        v.add("", "fake-third-value", 3),
        Err(VaultError::Save(_))
    ));
    assert_eq!(v.len(), 2);
    assert!(matches!(v.remove(&kept.id), Err(VaultError::Save(_))));
    assert_eq!(v.len(), 2);
    assert_eq!(v.matcher().map(|m| m.len()), Some(2));
    locker
        .refuse
        .store(false, std::sync::atomic::Ordering::SeqCst);
    assert_eq!(Vault::open_with(path, locker).len(), 2);
}

/// Damaged, foreign, truncated and oversized files never panic and never
/// turn into a vault; the vault reports why and refuses changes until it's
/// cleared.
#[test]
fn broken_files_fail_safely() {
    let dir = TempDir::new();
    let locker = TestLocker::new();
    let good = {
        let path = dir.path().join("good.dat");
        let mut v = Vault::open_with(path.clone(), locker.clone());
        v.add(LABEL, VALUE, 1).unwrap();
        v.add("", "fake-second-value", 2).unwrap();
        std::fs::read(path).unwrap()
    };
    let sealed_payload = |payload: &[u8]| {
        let mut f = MAGIC.to_vec();
        f.extend(locker.lock(payload).unwrap());
        f
    };
    let mut cases: Vec<(&str, Vec<u8>, VaultStatus)> = vec![
        ("empty", Vec::new(), VaultStatus::Damaged),
        ("magic only", MAGIC.to_vec(), VaultStatus::Damaged),
        (
            "other magic",
            b"NOTVEIL1abcdef".to_vec(),
            VaultStatus::Damaged,
        ),
        (
            "config.json",
            br#"{"version":1}"#.to_vec(),
            VaultStatus::Damaged,
        ),
        (
            "unlock refused",
            [&MAGIC[..], b"XX garbage"].concat(),
            VaultStatus::Locked,
        ),
        ("bad payload", sealed_payload(b"VVP1"), VaultStatus::Damaged),
        (
            "bad payload magic",
            sealed_payload(b"NOPE\0\0\0\0"),
            VaultStatus::Damaged,
        ),
        (
            "too many entries",
            sealed_payload(&[&PAYLOAD_MAGIC[..], &1000u32.to_le_bytes()].concat()),
            VaultStatus::Damaged,
        ),
        (
            "trailing bytes",
            [&good[..], b"zz"].concat(),
            VaultStatus::Damaged,
        ),
    ];
    // Every truncation of a good file.
    for cut in (MAGIC.len() + 3..good.len()).step_by(5) {
        cases.push(("truncated", good[..cut].to_vec(), VaultStatus::Damaged));
    }
    for (name, bytes, want) in cases {
        let path = dir.path().join("case.dat");
        std::fs::write(&path, &bytes).unwrap();
        let mut v = Vault::open_with(path.clone(), locker.clone());
        assert_eq!(v.status(), want, "{name}");
        assert!(v.is_empty() && v.matcher().is_none(), "{name}");
        assert_eq!(v.listing().entries.len(), 0, "{name}");
        // Nothing is written over it by mistake.
        assert_eq!(
            v.add("", VALUE, 1),
            Err(VaultError::NotOpen(want)),
            "{name}"
        );
        assert!(v.remove("0000000000000001").is_err(), "{name}");
        assert_eq!(std::fs::read(&path).unwrap(), bytes, "{name}");
        // Clearing starts over.
        v.clear().unwrap();
        assert_eq!(v.status(), VaultStatus::Ready);
        assert!(!path.exists());
        v.add("", VALUE, 1).unwrap();
        v.clear().unwrap();
    }
    // Too big to be a vault: not even read.
    let path = dir.path().join("big.dat");
    let f = std::fs::File::create(&path).unwrap();
    f.set_len(MAX_FILE_BYTES + 1).unwrap();
    drop(f);
    assert_eq!(
        Vault::open_with(path, locker).status(),
        VaultStatus::Damaged
    );
}

#[test]
fn payload_decoding_never_panics() {
    let entry = |id: u64, value: &str| Entry {
        id,
        added_ms: 5,
        label: Zeroizing::new("label".into()),
        value: Zeroizing::new(value.into()),
    };
    let payload = encode(&[entry(1, VALUE), entry(2, "fake-second-value")]);
    assert_eq!(decode(&payload).unwrap().len(), 2);
    for cut in 0..payload.len() {
        assert!(decode(&payload[..cut]).is_none(), "cut at {cut}");
    }
    let mut x = 0x1234_5678_9abc_def0_u64;
    for _ in 0..500 {
        let mut p = payload.to_vec();
        x ^= x << 13;
        x ^= x >> 7;
        x ^= x << 17;
        let at = (x as usize) % p.len();
        p[at] ^= (x >> 32) as u8 | 1;
        let _ = decode(&p);
    }
    // Values Veil wouldn't take now, zero ids and duplicates are dropped.
    let payload = encode(&[
        entry(1, VALUE),
        entry(2, "abc"),
        entry(0, "fake-zero-id-value"),
        entry(3, VALUE),
        entry(1, "fake-same-id-value"),
    ]);
    assert_eq!(decode(&payload).unwrap().len(), 1);
}

/// The real thing: Windows DPAPI, this account and this PC.
#[cfg(windows)]
#[test]
fn dpapi_round_trip() {
    let plain = b"fake vault payload \x00\x01\xff";
    let sealed = Dpapi.lock(plain).unwrap();
    assert!(!contains(&sealed, b"fake vault payload"));
    assert_eq!(Dpapi.unlock(&sealed).unwrap().as_slice(), plain);
    // One flipped byte: refused, not garbage.
    let mut bad = sealed.clone();
    let mid = bad.len() / 2;
    bad[mid] ^= 0x40;
    assert_eq!(Dpapi.unlock(&bad).unwrap_err(), LockError::Refused);
    assert_eq!(Dpapi.unlock(b"not a blob").unwrap_err(), LockError::Refused);
    // A blob made with other entropy (another program's, or another kind of
    // key): DPAPI won't open it for Veil.
    let inner = dpapi::protect(plain, b"some other program", false).unwrap();
    let foreign = dpapi::protect(&inner, b"some other program", true).unwrap();
    assert_eq!(Dpapi.unlock(&foreign).unwrap_err(), LockError::Refused);
    // Only the account layer, without the PC layer: refused too.
    let account_only = dpapi::protect(plain, ENTROPY, false).unwrap();
    assert!(Dpapi.unlock(&account_only).is_err());
}

#[cfg(windows)]
#[test]
fn dpapi_vault_on_disk() {
    let dir = TempDir::new();
    let path = dir.path().join("vault.dat");
    let mut v = Vault::open(path.clone());
    assert_eq!(v.status(), VaultStatus::Ready);
    v.add(LABEL, VALUE, unix_ms()).unwrap();
    let file = std::fs::read(&path).unwrap();
    assert!(file.starts_with(MAGIC));
    assert!(!contains(&file, VALUE.as_bytes()), "the value is locked");
    assert!(!contains(&file, LABEL.as_bytes()), "so is its label");
    let utf16: Vec<u8> = VALUE.encode_utf16().flat_map(u16::to_le_bytes).collect();
    assert!(!contains(&file, &utf16));
    let again = Vault::open(path.clone());
    assert_eq!(again.status(), VaultStatus::Ready);
    assert_eq!(again.listing(), v.listing());

    // A foreign vault file (made with other entropy) is locked, not read.
    let inner = dpapi::protect(&encode(&again.entries), b"another app", false).unwrap();
    let mut foreign = MAGIC.to_vec();
    foreign.extend(dpapi::protect(&inner, b"another app", true).unwrap());
    std::fs::write(&path, &foreign).unwrap();
    let locked = Vault::open(path.clone());
    assert_eq!(locked.status(), VaultStatus::Locked);
    assert!(locked.matcher().is_none());
}

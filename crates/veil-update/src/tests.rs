//! Keys, signatures and manifests. Every key here is a throwaway made from a
//! fixed seed at test time, never the release key.

use super::*;

const URL: &str = "https://github.com/cduke0/veil/releases/download/v0.2.0/VeilSetup-0.2.0.exe";

fn test_key(n: u8) -> SecretKey {
    SecretKey::from_seed(&[n; 32])
}

fn current() -> semver::Version {
    parse_version("0.1.0").unwrap()
}

fn manifest_json(key: &SecretKey, version: &str, url: &str, sha: &[u8; 32]) -> Vec<u8> {
    Manifest::signed(key, version, url, sha, None)
        .unwrap()
        .to_json()
        .into_bytes()
}

#[test]
fn the_release_key_is_a_valid_public_key() {
    let key = release_key().expect("RELEASE_PUBLIC_KEY must parse");
    assert_eq!(key.to_hex(), RELEASE_PUBLIC_KEY);
}

#[test]
fn signed_message_format() {
    let sha = [0xab; 32];
    assert_eq!(
        signed_message("0.2.0", &sha),
        format!("veil-update\n0.2.0\n{}", "ab".repeat(32))
    );
}

#[test]
fn sha256_matches_known_values_in_one_go_and_in_pieces() {
    // SHA-256("abc"), FIPS 180-2.
    let expected = "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad";
    assert_eq!(to_hex(&sha256(b"abc")), expected);
    let mut h = Sha256::new();
    h.update(b"a");
    h.update(b"");
    h.update(b"bc");
    assert_eq!(to_hex(&h.finish()), expected);
    assert_eq!(parse_sha256(expected), Some(sha256(b"abc")));
    assert_eq!(parse_sha256("abc"), None);
}

#[test]
fn good_signature_verifies() {
    let key = test_key(1);
    let sha = sha256(b"installer bytes");
    let sig = key.sign("0.2.0", &sha);
    assert!(key.public().verify("0.2.0", &sha, &sig));
}

#[test]
fn bad_or_tampered_signatures_fail() {
    let key = test_key(1);
    let sha = sha256(b"installer bytes");
    let sig = key.sign("0.2.0", &sha);
    let public = key.public();

    // Wrong key.
    assert!(!test_key(2).public().verify("0.2.0", &sha, &sig));
    // Tampered version: a signature for 0.2.0 doesn't cover 9.9.9.
    assert!(!public.verify("9.9.9", &sha, &sig));
    assert!(!public.verify("0.2.0 ", &sha, &sig));
    // Tampered hash.
    let mut other = sha;
    other[0] ^= 1;
    assert!(!public.verify("0.2.0", &other, &sig));
    // Tampered signature.
    let mut bad = sig;
    bad[10] ^= 0x40;
    assert!(!public.verify("0.2.0", &sha, &bad));
    assert!(!public.verify("0.2.0", &sha, &[0u8; 64]));
}

#[test]
fn key_text_round_trips_and_never_shows_in_debug() {
    let key = test_key(7);
    let text = key.to_text();
    assert!(text.starts_with(SECRET_KEY_PREFIX));
    let back = SecretKey::from_text(&format!("  {}\r\n", text.as_str())).unwrap();
    assert_eq!(back.public(), key.public());

    let secret_hex = text.strip_prefix(SECRET_KEY_PREFIX).unwrap();
    let debug = format!("{key:?}");
    assert!(
        !debug.contains(secret_hex),
        "Debug must not show the private key"
    );
    assert!(debug.contains(&key.public().to_hex()));

    for bad in [
        "",
        secret_hex,
        "veil-update-secret-key-v2:00",
        &format!("{SECRET_KEY_PREFIX}{}", &secret_hex[2..]),
        &format!("{SECRET_KEY_PREFIX}{}zz", &secret_hex[2..]),
    ] {
        assert_eq!(SecretKey::from_text(bad).unwrap_err(), KeyError::BadSecret);
    }
    // Errors don't echo the input either.
    assert!(!KeyError::BadSecret.to_string().contains(secret_hex));
}

#[test]
fn public_key_hex_round_trips_and_rejects_junk() {
    let public = test_key(3).public();
    assert_eq!(PublicKey::from_hex(&public.to_hex()).unwrap(), public);
    assert_eq!(
        PublicKey::from_hex(&format!(" {}\n", public.to_hex().to_uppercase())).unwrap(),
        public
    );
    assert!(PublicKey::from_hex("").is_err());
    assert!(PublicKey::from_hex(&public.to_hex()[2..]).is_err());
    // The identity point is a weak key: refused.
    let mut identity = [0u8; 32];
    identity[0] = 1;
    assert!(PublicKey::from_hex(&to_hex(&identity)).is_err());
}

#[test]
fn accepts_a_newer_signed_release() {
    let key = test_key(1);
    let sha = sha256(b"setup");
    let json = manifest_json(&key, "0.2.0", URL, &sha);
    match check_manifest(&json, &current(), &key.public()).unwrap() {
        Check::Available(u) => {
            assert_eq!(u.version.to_string(), "0.2.0");
            assert_eq!(u.url, URL);
            assert_eq!(u.sha256, sha);
            assert!(key.public().verify("0.2.0", &u.sha256, &u.signature));
        }
        Check::UpToDate => panic!("0.2.0 is newer than 0.1.0"),
    }
}

#[test]
fn same_or_older_versions_are_up_to_date() {
    let key = test_key(1);
    let sha = sha256(b"setup");
    for v in ["0.1.0", "0.0.9"] {
        let url =
            format!("https://github.com/cduke0/veil/releases/download/v{v}/VeilSetup-{v}.exe");
        let json = manifest_json(&key, v, &url, &sha);
        assert_eq!(
            check_manifest(&json, &current(), &key.public()).unwrap(),
            Check::UpToDate,
            "{v}"
        );
    }
}

#[test]
fn signature_from_another_key_is_refused() {
    let json = manifest_json(&test_key(2), "0.2.0", URL, &sha256(b"setup"));
    assert_eq!(
        check_manifest(&json, &current(), &test_key(1).public()),
        Err(ManifestError::BadSignature)
    );
}

#[test]
fn tampered_manifests_are_refused() {
    let key = test_key(1);
    let sha = sha256(b"setup");
    let good: Manifest = serde_json::from_slice(&manifest_json(&key, "0.2.0", URL, &sha)).unwrap();
    let check = |m: &Manifest| check_manifest(m.to_json().as_bytes(), &current(), &key.public());

    // A signature for 0.2.0 moved onto a bigger version.
    let mut m = good.clone();
    m.version = "9.0.0".into();
    assert_eq!(check(&m), Err(ManifestError::BadSignature));
    // Someone else's installer behind a genuine signature.
    let mut m = good.clone();
    m.sha256 = to_hex(&sha256(b"something else"));
    assert_eq!(check(&m), Err(ManifestError::BadSignature));
    // A download from anywhere else.
    let mut m = good.clone();
    m.url = "https://evil.example/VeilSetup-0.2.0.exe".into();
    assert_eq!(check(&m), Err(ManifestError::BadUrl));
    let mut m = good.clone();
    m.url = "https://github.com/someone/veil/releases/download/v0.2.0/VeilSetup-0.2.0.exe".into();
    assert_eq!(check(&m), Err(ManifestError::BadUrl));
    // Malformed fields.
    let mut m = good.clone();
    m.sha256 = "1234".into();
    assert_eq!(check(&m), Err(ManifestError::BadHash));
    let mut m = good.clone();
    m.signature = "zz".into();
    assert_eq!(check(&m), Err(ManifestError::BadSignature));
    let mut m = good.clone();
    m.version = "v0.2.0".into();
    assert_eq!(check(&m), Err(ManifestError::BadVersion));
    // The URL doesn't matter to the signature, but it must still be allowed;
    // another release's URL with this version's genuine signature still
    // only downloads a file that must hash to the signed value.
    assert!(ManifestError::BadUrl.is_untrusted() && ManifestError::BadSignature.is_untrusted());
    assert!(!ManifestError::Malformed.is_untrusted());
}

#[test]
fn malformed_json_and_extra_fields() {
    let key = test_key(1).public();
    for bad in [
        &b""[..],
        b"null",
        b"[]",
        b"{}",
        b"{\"version\":\"0.2.0\"}",
        b"\xff\xfe",
    ] {
        assert_eq!(
            check_manifest(bad, &current(), &key),
            Err(ManifestError::Malformed),
            "{bad:?}"
        );
    }
    // Unknown fields and notes are fine (newer workflows may add some).
    let secret = test_key(1);
    let mut m: Manifest =
        serde_json::from_slice(&manifest_json(&secret, "0.2.0", URL, &sha256(b"x"))).unwrap();
    m.notes = Some("Bug fixes".into());
    let mut v = serde_json::to_value(&m).unwrap();
    v["future"] = serde_json::json!(true);
    let bytes = format!("\u{feff}{v}").into_bytes();
    assert!(matches!(
        check_manifest(&bytes, &current(), &key),
        Ok(Check::Available(_))
    ));
}

#[test]
fn signing_refuses_what_the_app_would_refuse() {
    let key = test_key(1);
    let sha = sha256(b"x");
    assert_eq!(
        Manifest::signed(&key, "v0.2.0", URL, &sha, None),
        Err(ManifestError::BadVersion)
    );
    assert_eq!(
        Manifest::signed(&key, "0.2.0", "https://evil.example/x.exe", &sha, None),
        Err(ManifestError::BadUrl)
    );
    let m = Manifest::signed(&key, "0.2.0", URL, &sha, Some("notes".into())).unwrap();
    assert!(m.signature_ok(&key.public()));
    assert!(!m.signature_ok(&test_key(2).public()));
    assert_eq!(m.sha256, to_hex(&sha));
    assert_eq!(m.signature.len(), 128);
    assert!(m.to_json().ends_with("}\n"));
}

#[test]
fn installer_file_names() {
    assert_eq!(
        installer_file_name(&parse_version("0.2.0").unwrap()),
        "VeilSetup-0.2.0.exe"
    );
    assert_eq!(
        installer_file_name(&parse_version("0.3.0-beta.1").unwrap()),
        "VeilSetup-0.3.0-beta.1.exe"
    );
}

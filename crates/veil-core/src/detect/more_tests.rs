//! Tests for the second detector pass: recovery codes, dates of birth,
//! usernames in paths, crypto wallets, cloud keys, connection strings, SSH
//! public keys, game servers and lobby codes.
//!
//! Every value here is synthetic. Keys are assembled at runtime (`format!`)
//! so source scanners don't mistake fixtures for real credentials, and
//! wallet addresses are encoded from made-up bytes by the test encoders in
//! `wallet_check`.

use super::wallet_check::{BITCOIN_ALPHABET, Bech32Variant, RIPPLE_ALPHABET, convert_bits, encode};
use super::*;
use crate::config::Strictness;
use crate::geometry::Rect;

fn set() -> DetectorSet {
    DetectorSet::new(&Config::default())
}

fn set_with(f: impl FnOnce(&mut Config)) -> DetectorSet {
    let mut c = Config::default();
    f(&mut c);
    DetectorSet::new(&c)
}

fn strict(level: Strictness) -> DetectorSet {
    set_with(|c| c.strictness = level)
}

fn ctx() -> TextContext<'static> {
    TextContext::default()
}

fn uia() -> TextContext<'static> {
    TextContext {
        origin: TextOrigin::Uia,
        ..TextContext::default()
    }
}

/// (detector id, matched text) for every detection.
fn hits_in(set: &DetectorSet, text: &str) -> Vec<(&'static str, String)> {
    set.scan(text, &uia())
        .into_iter()
        .map(|d| (d.detector, text[d.range].to_string()))
        .collect()
}

fn hits(text: &str) -> Vec<(&'static str, String)> {
    hits_in(&set(), text)
}

#[track_caller]
fn assert_hit(text: &str, id: &str, matched: &str) {
    let h = hits(text);
    assert!(
        h.iter().any(|(i, m)| *i == id && m == matched),
        "expected {id} on {matched:?}, got {h:?}"
    );
}

#[track_caller]
fn assert_covered(text: &str, category: Category, matched: &str) {
    let found = set().scan(text, &uia());
    assert!(
        found
            .iter()
            .any(|d| d.category == category && text[d.range.clone()].contains(matched)),
        "expected {category:?} covering {matched:?}, got {:?}",
        hits(text)
    );
}

#[track_caller]
fn assert_no(text: &str, category: Category) {
    let found = set().scan(text, &uia());
    assert!(
        !found.iter().any(|d| d.category == category),
        "unexpected {category:?}: {:?}",
        hits(text)
    );
}

fn confidence(text: &str, id: &str) -> Option<f32> {
    strict(Strictness::Paranoid)
        .scan(text, &uia())
        .into_iter()
        .find(|d| d.detector == id)
        .map(|d| d.confidence)
}

// ---------------------------------------------------------------------------
// Backup and recovery codes

#[test]
fn recovery_code_sheets() {
    let github = "Recovery codes\n\
        Keep your recovery codes as safe as your password. We recommend saving them with a password manager.\n\
        Download   Print   Copy\n\
        a1b2c-3d4e5   f6a7b-8c9d0\n\
        1e2f3-a4b5c   6d7e8-f9a0b\n\
        c1d2e-3f4a5   b6c7d-8e9f0\n\
        Generate new recovery codes";
    assert_hit(
        github,
        "recovery_codes",
        "a1b2c-3d4e5   f6a7b-8c9d0\n1e2f3-a4b5c   6d7e8-f9a0b\nc1d2e-3f4a5   b6c7d-8e9f0",
    );
    assert!(confidence(github, "recovery_codes").unwrap() >= 0.9);

    // Numbered, with a letters-only code and a used mark in the run.
    let discord = "Backup Codes\nThese can be used once each.\n\
        1. k7m2q9xw  2. pz4t8vbn\n3. qwrtzpkd  4. (used) h3j5k7m9\n5. n2b4v6c8";
    assert_hit(
        discord,
        "recovery_codes",
        "k7m2q9xw  2. pz4t8vbn\n3. qwrtzpkd  4. (used) h3j5k7m9\n5. n2b4v6c8",
    );

    // Google: two groups of four digits per code.
    let google =
        "Backup codes\nYou can only use each backup code once.\n1234 5678\n9012 3456\n7890 1234";
    assert_hit(google, "recovery_codes", "1234 5678\n9012 3456\n7890 1234");

    // One code typed into a sign-in box.
    assert_hit("Enter a recovery code: R12345", "recovery_codes", "R12345");
    // Microsoft's 25-character code.
    assert_hit(
        "Your recovery code: ABCD3-EFGH4-JKLM5-NPQR6-STUV7",
        "recovery_codes",
        "ABCD3-EFGH4-JKLM5-NPQR6-STUV7",
    );
}

#[test]
fn recovery_code_look_alikes() {
    for text in [
        "Recovery codes · Viewed 2 days ago",
        "Backup codes were generated on 2024-05-01 at 10:30.",
        "Recovery codes let you sign in if you lose your phone. Keep them safe.",
        "Download your backup codes",
        "Recovery codes\nDownload   Print   Copy",
        // No label: just ids.
        "a1b2c-3d4e5 f6a7b-8c9d0 1e2f3-a4b5c",
    ] {
        assert_no(text, Category::RecoveryCode);
    }
    // Prose words of the right length don't join a run.
    let h = hits("Backup codes\nx7k2m9qp\nDownload\nPrint");
    assert!(
        h.iter()
            .any(|(id, m)| *id == "recovery_codes" && m == "x7k2m9qp"),
        "{h:?}"
    );
}

#[test]
fn bitlocker_and_one_password_keys() {
    let groups: Vec<String> = [11223u32, 4567, 65535, 1, 22222, 30303, 9, 12345]
        .iter()
        .map(|n| format!("{:06}", n * 11))
        .collect();
    let key = groups.join("-");
    assert_hit(&format!("Recovery key: {key}"), "bitlocker_key", &key);
    assert_hit(&key, "bitlocker_key", &key);
    // One group that isn't a multiple of 11.
    let mut bad = groups.clone();
    bad[3] = "000012".into();
    assert_no(&bad.join("-"), Category::RecoveryCode);
    // Seven groups only.
    assert_no(&groups[..7].join("-"), Category::RecoveryCode);

    let secret = format!(
        "A3-{}-{}-{}-{}-{}-{}",
        "FAKE12", "XYZ789", "QW3RT", "Y5UIO", "P7ASD", "F9GHJ"
    );
    assert_hit(
        &format!("Secret Key {secret}"),
        "onepassword_secret_key",
        &secret,
    );
    assert_no("A3-ABC-DEF", Category::RecoveryCode);
}

#[test]
fn recovery_code_sheet_is_one_block_on_screen() {
    let line = |words: &[&str], y: i32| {
        let mut x = 10;
        let mut out = Vec::new();
        for w in words {
            out.push(OcrWord {
                text: (*w).into(),
                rect: Rect::new(x, y, 10 * w.chars().count() as i32, 20),
            });
            x += 10 * w.chars().count() as i32 + 30;
        }
        OcrLine { words: out }
    };
    let layout = TextLayout {
        lines: vec![
            line(&["Recovery", "codes"], 10),
            line(&["a1b2c-3d4e5", "f6a7b-8c9d0"], 40),
            line(&["1e2f3-a4b5c", "6d7e8-f9a0b"], 70),
            line(&["c1d2e-3f4a5", "b6c7d-8e9f0"], 100),
        ],
    };
    let found = set().scan_layout(&layout, &ctx());
    let d = found
        .iter()
        .find(|d| d.category == Category::RecoveryCode)
        .expect("codes");
    assert_eq!(d.rects.len(), 1, "{:?}", d.rects);
    let block = d.rects[0];
    for l in &layout.lines[1..] {
        for w in &l.words {
            assert!(block.contains(&w.rect), "{w:?} outside {block:?}");
        }
    }
    // The heading stays visible.
    assert!(!block.contains(&layout.lines[0].words[0].rect));
}

// ---------------------------------------------------------------------------
// Dates of birth

#[test]
fn dates_of_birth() {
    for (text, date) in [
        ("Date of birth: 14/03/1990", "14/03/1990"),
        ("DOB 1990-03-14", "1990-03-14"),
        ("D.O.B.: 03/14/90", "03/14/90"),
        ("Born on 12 March 1990 in a small town", "12 March 1990"),
        ("Born: March 12, 1990", "March 12, 1990"),
        ("Birthday: March 12", "March 12"),
        ("Birthday 12th of March", "12th of March"),
        ("Date of birth (DD/MM/YYYY): 01/02/2003", "01/02/2003"),
        ("Geburtsdatum: 01.02.1990", "01.02.1990"),
        ("Birth date\n7-Jul-1985", "7-Jul-1985"),
        ("DOB: 1990", "1990"),
    ] {
        assert_hit(text, "date_of_birth", date);
    }
    // OCR with look-alike letters for digits.
    let found = set().scan("DOB: 0l/O2/199O", &ctx());
    assert!(
        found.iter().any(|d| d.category == Category::DateOfBirth),
        "{found:?}"
    );
    // A bare year after "born" is weak: Paranoid only.
    assert!(confidence("born in 1990", "date_of_birth").is_some_and(|c| c < 0.6));
    assert_no("born in 1990", Category::DateOfBirth);
}

#[test]
fn dates_without_a_birth_label_stay_visible() {
    for text in [
        "Last login 14/03/2024",
        "Meeting on 12 March 2024",
        "Date of birth: Not set. Updated 2024-01-02",
        "Adobe 2024-01-02",
        "stubborn 12/03/2020",
        "Birthday party at 7.30",
        "Date of birth: 32/13/1990",
        "Birthday: hidden",
    ] {
        assert_no(text, Category::DateOfBirth);
    }
}

// ---------------------------------------------------------------------------
// Usernames in paths

#[test]
fn usernames_in_paths() {
    for (text, name) in [
        (r"PS C:\Users\JaneDoe> dir", "JaneDoe"),
        (r"C:\Users\jdoe\AppData\Local\Temp", "jdoe"),
        (r#""path": "C:\\Users\\jdoe\\Documents\\notes.txt""#, "jdoe"),
        (r"\\?\C:\Users\jdoe\file.txt", "jdoe"),
        (r"\\localhost\C$\Users\jdoe\Desktop", "jdoe"),
        ("c:/users/jdoe/projects", "jdoe"),
        ("jdoe@pc MINGW64 /c/Users/jdoe/projects", "jdoe"),
        ("/mnt/c/Users/jdoe/code", "jdoe"),
        ("/Users/jdoe/Library/Caches", "jdoe"),
        ("cd /home/jdoe/.ssh", "jdoe"),
        ("file:///C:/Users/jdoe/page.html", "jdoe"),
        (r"C:\Users\Jane Doe\Documents", "Jane Doe"),
        (r"copy it to C:\Users\jdoe and run it", "jdoe"),
        (r"Saved in C:\Users\jdoe.", "jdoe"),
        (r"C:\Users\jdoe.CORP\Desktop", "jdoe.CORP"),
    ] {
        assert_hit(text, "user_path", name);
    }
}

#[test]
fn generic_profiles_and_urls_are_not_usernames() {
    for text in [
        r"C:\Users\Public\Desktop",
        r"C:\Users\Default\NTUSER.DAT",
        r"C:\Users\All Users\Microsoft",
        r"%USERPROFILE%\Documents",
        r"C:\Users\%USERNAME%\AppData",
        r"C:\Users\<you>\Downloads",
        r"C:\Users\...\Downloads",
        "https://example.com/users/12345/profile",
        "GET /api/users/42 200",
        "site.example/home/about",
        "/home/runner/work/app",
        r"C:\Users\",
    ] {
        assert_no(text, Category::WindowsUsername);
    }
}

// ---------------------------------------------------------------------------
// Crypto wallets

fn hash20(seed: u8) -> Vec<u8> {
    (0..20u8)
        .map(|i| i.wrapping_mul(37).wrapping_add(seed))
        .collect()
}

fn base58check_addr(version: u8, seed: u8) -> String {
    let mut payload = vec![version];
    payload.extend(hash20(seed));
    encode::base58check(&payload, BITCOIN_ALPHABET)
}

#[test]
fn wallet_addresses_with_checksums() {
    let p2pkh = base58check_addr(0x00, 1);
    let p2sh = base58check_addr(0x05, 2);
    let segwit = encode::segwit("bc", 0, &hash20(3));
    let taproot = encode::segwit(
        "bc",
        1,
        &(0..32u8).map(|i| i.wrapping_mul(11)).collect::<Vec<_>>(),
    );
    let ltc = base58check_addr(0x30, 4);
    let ltc_segwit = encode::segwit("ltc", 0, &hash20(5));
    let doge = base58check_addr(0x1e, 6);
    let trx = base58check_addr(0x41, 7);
    let mut xrp_payload = vec![0u8];
    xrp_payload.extend(hash20(8));
    let xrp = encode::base58check(&xrp_payload, RIPPLE_ALPHABET);
    let bch = encode::cashaddr(0, &hash20(9));
    let mut xmr_data = vec![18u8];
    xmr_data.extend((0..64u8).map(|i| i.wrapping_mul(13).wrapping_add(5)));
    let xmr = encode::monero(&xmr_data);
    let ada_bytes: Vec<u8> = (0..57u8)
        .map(|i| i.wrapping_mul(7).wrapping_add(1))
        .collect();
    let ada = encode::bech32(
        "addr",
        &convert_bits(&ada_bytes, 8, 5, true).unwrap(),
        Bech32Variant::Bech32,
    );
    assert!(p2pkh.starts_with('1') && p2sh.starts_with('3'));
    assert!(ltc.starts_with('L') && doge.starts_with('D') && trx.starts_with('T'));
    assert!(xrp.starts_with('r') && xmr.starts_with('4'));

    for (addr, id) in [
        (&p2pkh, "btc_address"),
        (&p2sh, "btc_address"),
        (&segwit, "btc_address"),
        (&taproot, "btc_address"),
        (&ltc, "ltc_address"),
        (&ltc_segwit, "ltc_address"),
        (&doge, "doge_address"),
        (&trx, "trx_address"),
        (&xrp, "xrp_address"),
        (&bch, "bch_address"),
        (&xmr, "xmr_address"),
        (&ada, "ada_address"),
    ] {
        assert_hit(&format!("Send to {addr} please"), id, addr);
        // Bare, with no label: the checksum is enough.
        assert_hit(addr, id, addr);
    }
    assert_hit(
        &format!("bitcoincash:{bch}"),
        "bch_address",
        &format!("bitcoincash:{bch}"),
    );
    assert_hit(
        &format!("https://explorer.example/address/{segwit}"),
        "btc_address",
        &segwit,
    );
    // Upper-case bech32 (QR codes) is valid too.
    let upper = segwit.to_ascii_uppercase();
    assert_hit(&upper, "btc_address", &upper);
}

#[test]
fn wallet_look_alikes() {
    let good = base58check_addr(0x00, 1);
    // One changed character breaks the checksum.
    let mut bad = good.clone().into_bytes();
    let i = bad.len() - 3;
    bad[i] = if bad[i] == b'a' { b'b' } else { b'a' };
    let bad = String::from_utf8(bad).unwrap();
    let segwit = encode::segwit("bc", 0, &hash20(3));
    let mixed_case = format!("{}{}", &segwit[..10], segwit[10..].to_ascii_uppercase());
    for text in [
        bad.as_str(),
        mixed_case.as_str(),
        // A git commit, a tx hash, an identifier.
        "commit 9fceb02d0ae598e95dc970b74767f19372d61af8",
        "0x5f2a9c3b1d4e6f708192a3b4c5d6e7f8091a2b3c4d5e6f708192a3b4c5d6e7f8",
        "ThisIsAVeryLongFunctionNameWithNoDigitsAtAll",
        "0x0000000000000000000000000000000000000000",
    ] {
        assert_no(text, Category::CryptoWallet);
    }
}

#[test]
fn ethereum_addresses() {
    let hex = "fa1e00c0ffee1234567890abcdef1234567890ab";
    let checksummed = encode::eip55(hex);
    assert_ne!(checksummed, hex);
    let addr = format!("0x{checksummed}");
    assert_hit(&addr, "eth_address", &addr);
    assert!(confidence(&addr, "eth_address").unwrap() >= 0.9);
    let lower = format!("0x{hex}");
    assert_hit(&format!("Wallet: {lower}"), "eth_address", &lower);
    // Mixed case with a broken checksum: a typo or not an address.
    let broken = format!("0x{}", flip_case_once(&checksummed));
    assert_no(&broken, Category::CryptoWallet);
}

fn flip_case_once(s: &str) -> String {
    let mut done = false;
    s.chars()
        .map(|c| {
            if !done && c.is_ascii_alphabetic() {
                done = true;
                if c.is_ascii_uppercase() {
                    c.to_ascii_lowercase()
                } else {
                    c.to_ascii_uppercase()
                }
            } else {
                c
            }
        })
        .collect()
}

#[test]
fn solana_needs_a_label_or_a_solana_page() {
    let key: Vec<u8> = (0..32u8)
        .map(|i| i.wrapping_mul(29).wrapping_add(3))
        .collect();
    let sol = encode::base58(&key, BITCOIN_ALPHABET);
    assert!((32..=44).contains(&sol.len()), "{sol}");
    assert_hit(&format!("Wallet address: {sol}"), "sol_address", &sol);
    assert_hit(&format!("Phantom\n{sol}"), "sol_address", &sol);
    assert_no(&format!("id {sol}"), Category::CryptoWallet);
    assert!(confidence(&format!("id {sol}"), "sol_address").is_some());
}

#[test]
fn wallet_balances() {
    assert_hit("Balance: 0.4213 ETH", "wallet_balance", "0.4213 ETH");
    assert_hit(
        "Total balance\n12,345.67 USDT",
        "wallet_balance",
        "12,345.67 USDT",
    );
    assert_hit(
        "Wallet\nPortfolio $12,345.67",
        "wallet_balance",
        "$12,345.67",
    );
    assert_hit("Available: 1500 sats", "wallet_balance", "1500 sats");
    for text in [
        "BTC $67,000.12 +2.4% today",
        "1 ETH = $3,200",
        "Balance: $5,000",
        "Rebalance 0.5 ETH",
    ] {
        assert_no(text, Category::CryptoWallet);
    }
}

// ---------------------------------------------------------------------------
// Cloud console and vendor keys

#[test]
fn cloud_keys() {
    let cases = [
        (
            format!("abc8Q~{}", "FAKEfake0123456789_FAKEfake01234"),
            "azure_client_secret",
        ),
        (
            format!("GOCSPX-{}", "FAKEfake0123456789FAKEfake01"),
            "google_oauth",
        ),
        (
            format!("ya29.{}", "a0FAKEfake0123456789FAKEfake0123456789x"),
            "google_oauth",
        ),
        (
            format!("AAAAfake012:APA91b{}", "FAKEfake0123456789".repeat(8)),
            "firebase_fcm_key",
        ),
        (
            format!("sbp_{}", &"0123456789abcdef".repeat(3)[..40]),
            "supabase_key",
        ),
        (
            format!("sb_secret_{}", "FAKEfake0123456789FAKE"),
            "supabase_key",
        ),
        (
            format!("key-{}", "0123456789abcdef".repeat(2)),
            "mailgun_key",
        ),
        (
            format!("dop_v1_{}", "0123456789abcdef".repeat(4)),
            "digitalocean_token",
        ),
        (
            format!("HRKU-{}", &"FAKEfake0123456789".repeat(4)[..60]),
            "heroku_key",
        ),
        (format!("glpat-{}", "FAKEfake0123456789ab"), "gitlab_token"),
        (
            format!("hf_{}", "FAKEfakeFAKEfakeFAKEfakeFAKEfakeAB"),
            "huggingface_token",
        ),
        (
            format!("shpat_{}", "0123456789abcdef".repeat(2)),
            "shopify_token",
        ),
        (
            format!("pypi-AgEIcHlwaS5vcmc{}", "FAKEfake0123456789".repeat(4)),
            "pypi_token",
        ),
        (
            format!("dckr_pat_{}", "FAKEfake0123456789FAKEfake0"),
            "docker_token",
        ),
        (
            format!("123456789:AA{}", "FAKEfake0123456789FAKEfake0123456"),
            "telegram_bot_token",
        ),
        (
            format!("dapi{}", "0123456789abcdef".repeat(2)),
            "databricks_token",
        ),
        (
            format!("sq0atp-{}", "FAKEfake0123456789FAKE"),
            "square_token",
        ),
        (
            format!("cfxk_{}", "FAKEfake0123456789FAKE_ab12cd"),
            "fivem_license_key",
        ),
        (
            format!("lin_api_{}", &"FAKEfake0123456789".repeat(3)[..40]),
            "vendor_token",
        ),
        (
            format!("gsk_{}", &"FAKEfake0123456789".repeat(3)[..52]),
            "vendor_token",
        ),
        (
            format!("tskey-api-{}-{}", "kFAKE1", "FAKEfake0123456789FAKE"),
            "vendor_token",
        ),
    ];
    for (key, id) in &cases {
        let text = format!("token here: {key} ok");
        let h = hits(&text);
        assert!(
            h.iter().any(|(i, m)| i == id && m == key),
            "expected {id} on {key:?}, got {h:?}"
        );
    }
}

#[test]
fn cloud_keys_in_context() {
    let sas_sig = format!("{}%3D", "FAKEfake0123456789FAKEfake0123456789abcd");
    let sas = format!(
        "https://fakeacct.blob.core.windows.net/c/f.txt?sv=2022-11-02&ss=b&srt=o&sp=r&se=2030-01-01T00:00:00Z&sig={sas_sig}"
    );
    // A SAS link is a private link too, so by default the whole link is
    // covered; with private links off, the key detector still finds the
    // signature.
    let h = hits(&sas);
    assert!(
        h.iter().any(|(_, m)| m.contains(&sas_sig)),
        "SAS signature not covered: {h:?}"
    );
    let no_links = set_with(|c| {
        c.categories.insert(Category::PrivateLink, false);
    });
    let h = hits_in(&no_links, &sas);
    assert!(
        h.iter()
            .any(|(i, m)| *i == "azure_sas_token" && *m == sas_sig),
        "expected azure_sas_token on {sas_sig:?}, got {h:?}"
    );

    let cf = format!("{}{}", "FAKEfake0123456789", "fakeFAKE0123456789_-ab");
    assert_hit(
        &format!("Cloudflare API Token\n{cf}"),
        "cloudflare_token",
        &cf,
    );
    assert_no(&format!("Some other value\n{cf}"), Category::ApiKey);

    let uuid = "0fa1e000-1234-4abc-9def-0123456789ab";
    assert_hit(&format!("HEROKU_API_KEY {uuid}"), "heroku_key", uuid);

    let license = "FAKEfake0123456789FAKE";
    assert_hit(
        &format!("sv_licenseKey \"{license}\""),
        "fivem_license_key",
        license,
    );

    let key_id = &"0123456789abcdef".repeat(3)[..40];
    let json = format!(
        "{{\n  \"type\": \"service_account\",\n  \"project_id\": \"demo\",\n  \"private_key_id\": \"{key_id}\",\n  \"private_key\": \"-----BEGIN PRIVATE KEY-----\\nMIIEFAKEfake0123\\n-----END PRIVATE KEY-----\\n\",\n  \"client_email\": \"bot@demo.iam.gserviceaccount.com\"\n}}"
    );
    assert_hit(&json, "gcp_service_account", key_id);
    // The key itself is also a PEM block: covered either way.
    assert_covered(&json, Category::PrivateKey, "MIIEFAKEfake0123");
    let no_pem = set_with(|c| {
        c.categories.insert(Category::PrivateKey, false);
    });
    assert!(
        hits_in(&no_pem, &json)
            .iter()
            .any(|(id, m)| *id == "gcp_service_account" && m.contains("MIIEFAKEfake0123"))
    );
}

#[test]
fn cloud_key_look_alikes() {
    for text in [
        format!("key-{}", "0123456789abcdef0123456789abcde"),
        format!("dop_v1_{}", &"0123456789abcdef".repeat(4)[..63]),
        "sbp_ is the prefix of a Supabase token".to_string(),
        "hf_hub_download(repo_id)".to_string(),
        "glpat-short".to_string(),
        "see the dapi docs".to_string(),
    ] {
        assert_no(&text, Category::ApiKey);
    }
}

// ---------------------------------------------------------------------------
// Connection strings

#[test]
fn connection_strings() {
    let url = "postgres://app:Fake-Pa55w0rd@db.example-corp.net:5432/app";
    assert_hit(&format!("DATABASE_URL={url}"), "database_url", url);
    let mongo = "mongodb+srv://u:p4ssW0rdFake@cluster0.abcde.mongodb.net/test?retryWrites=true";
    assert_hit(&format!("\"{mongo}\""), "database_url", mongo);
    let redis = "rediss://default:FakeRedisPass1@cache.example-corp.net:6380";
    assert_hit(redis, "database_url", redis);

    let jdbc =
        "jdbc:sqlserver://db.example-corp.net:1433;databaseName=app;user=sa;password=Fake-Pa55";
    assert_hit(&format!("{jdbc};"), "jdbc_url", jdbc);
    let oracle = "jdbc:oracle:thin:scott/T1ger-fake@db.example-corp.net:1521:orcl";
    assert_hit(oracle, "jdbc_url", oracle);

    let ado =
        "Server=tcp:db.example-corp.net,1433;Initial Catalog=app;User ID=sa;Password=Fake-Pa55";
    assert_hit(
        &format!("\"Default\": \"{ado};\""),
        "kv_connection_string",
        ado,
    );
    let account_key = format!("{}==", &"FAKEfake0123456789+/".repeat(5)[..86]);
    let azure = format!(
        "DefaultEndpointsProtocol=https;AccountName=fakeacct;AccountKey={account_key};EndpointSuffix=core.windows.net"
    );
    assert_covered(&azure, Category::ConnectionString, "AccountName=fakeacct");
    assert_covered(&azure, Category::ConnectionString, &account_key);
    // The account key alone is an API key.
    assert_hit(
        &format!("AccountKey={account_key}"),
        "azure_storage_key",
        &account_key,
    );
}

#[test]
fn connection_string_strictness() {
    // Only a remote host: Balanced and Paranoid, not Relaxed.
    let remote = "redis://cache.example-corp.net:6379";
    assert_hit(remote, "database_url", remote);
    assert!(hits_in(&strict(Strictness::Relaxed), remote).is_empty());
    // This PC: Paranoid only.
    for local in [
        "postgres://localhost/app",
        "redis://127.0.0.1:6379",
        "mysql://db:3306/app",
    ] {
        assert_no(local, Category::ConnectionString);
        assert!(confidence(local, "database_url").is_some());
    }
    // Placeholders don't make a password.
    assert!(
        confidence(
            "postgres://user:${DB_PASSWORD}@localhost/app",
            "database_url"
        )
        .is_some_and(|c| c < 0.6)
    );
    assert_no("Password=hunter2", Category::ConnectionString);
    assert_no("color=red;Password=x1y2z3", Category::ConnectionString);
    assert_no("https://example.com/path", Category::ConnectionString);
}

// ---------------------------------------------------------------------------
// SSH public keys (off by default)

fn base64(data: &[u8]) -> String {
    const ALPHA: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            chunk.get(1).copied().unwrap_or(0),
            chunk.get(2).copied().unwrap_or(0),
        ];
        let n = (u32::from(b[0]) << 16) | (u32::from(b[1]) << 8) | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(ALPHA[((n >> (18 - 6 * i)) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn ssh_blob(kind: &str) -> String {
    let mut blob = Vec::new();
    blob.extend_from_slice(&(kind.len() as u32).to_be_bytes());
    blob.extend_from_slice(kind.as_bytes());
    blob.extend_from_slice(&32u32.to_be_bytes());
    blob.extend((0..32u8).map(|i| i.wrapping_mul(17)));
    base64(&blob)
}

#[test]
fn ssh_public_keys_are_opt_in() {
    let blob = ssh_blob("ssh-ed25519");
    assert!(blob.starts_with("AAAA"));
    let text = format!("ssh-ed25519 {blob} jdoe@laptop");
    assert_no(&text, Category::SshPublicKey);
    let on = set_with(|c| {
        c.categories.insert(Category::SshPublicKey, true);
    });
    let h = hits_in(&on, &text);
    assert!(
        h.iter()
            .any(|(id, m)| *id == "ssh_public_key" && *m == format!("{blob} jdoe@laptop")),
        "{h:?}"
    );
    // A blob that names another key type isn't one.
    let wrong = format!("ssh-rsa {} x", ssh_blob("ssh-ed25519"));
    assert!(
        hits_in(&on, &wrong)
            .iter()
            .all(|(id, _)| *id != "ssh_public_key")
    );
    assert!(hits_in(&on, "ssh-ed25519 AAAAshort").is_empty());
}

// ---------------------------------------------------------------------------
// Game servers

#[test]
fn game_server_connect_info() {
    assert_hit(
        "> connect play.example-rp.net:30120",
        "connect_command",
        "play.example-rp.net:30120",
    );
    // An IP after "connect" is already an IP address; with IPs switched
    // off it's still covered as server info.
    assert_covered(
        "connect 203.0.113.50:30120",
        Category::IpAddress,
        "203.0.113.50:30120",
    );
    let no_ips = set_with(|c| {
        c.categories.insert(Category::IpAddress, false);
    });
    assert!(
        hits_in(&no_ips, "connect 203.0.113.50:30120")
            .contains(&("connect_command", "203.0.113.50:30120".to_string()))
    );
    assert_hit(
        "Join at cfx.re/join/abc123 tonight",
        "cfx_join",
        "cfx.re/join/abc123",
    );
    assert_hit(
        "steam://connect/cs.example-game.net:27015/FakePass1",
        "steam_connect",
        "cs.example-game.net:27015/FakePass1",
    );
    assert_hit(
        "connect 198.51.100.7:27015; password FakePass1",
        "server_password",
        "FakePass1",
    );
    assert_hit(
        "rcon_password \"Fake-Rcon-99\"",
        "server_password",
        "Fake-Rcon-99",
    );
    assert_hit(
        "set sv_password FakeJoin42",
        "server_password",
        "FakeJoin42",
    );
    assert_hit(
        "Server Address\nmc.example-craft.net",
        "minecraft_server",
        "mc.example-craft.net",
    );
    assert_hit(
        "server-ip=mc.example-craft.net",
        "minecraft_server",
        "mc.example-craft.net",
    );
    assert_hit(
        "Join us: play.example-craft.net:25565",
        "minecraft_server",
        "play.example-craft.net:25565",
    );
}

#[test]
fn game_server_look_alikes() {
    for text in [
        "I couldn't connect to the server",
        "connect localhost:30120",
        "Server Address: server.properties",
        "Server: nginx",
        "rcon_password \"changeme\"",
        "the password is in the doc",
        "connection refused",
        "await connect self.client",
    ] {
        assert_no(text, Category::GameServer);
    }
}

// ---------------------------------------------------------------------------
// Lobby codes

#[test]
fn lobby_codes() {
    for (text, code) in [
        ("Lobby code: X7K2QD", "X7K2QD"),
        ("PARTY CODE: ABCD12", "ABCD12"),
        ("Room code is WXYZ", "WXYZ"),
        ("Private match code - 4F9A-2C7B", "4F9A-2C7B"),
        ("Custom Matchmaking Key: tourney42", "tourney42"),
        ("matchmaking key: fortnitefun", "fortnitefun"),
        ("Room ID: 48291637", "48291637"),
    ] {
        assert_hit(text, "lobby_code", code);
    }
    let roblox =
        "https://www.roblox.com/games/1234567/Fake-Game?privateServerLinkCode=FAKE0123456789fake";
    assert_hit(roblox, "roblox_private_server", roblox);
    let share = "https://www.roblox.com/share?code=fake0123abcd&type=Server";
    assert_hit(share, "roblox_private_server", share);
    let lobby = "steam://joinlobby/730/109775241000000000/76561190000000000";
    assert_hit(lobby, "steam_lobby", lobby);
}

#[test]
fn lobby_code_look_alikes() {
    for text in [
        "Lobby code: copied",
        "Game code is messy",
        "Room code: hidden",
        "Error code: ENOENT",
        "Join code here",
        "the lobby code feature",
        "https://www.roblox.com/games/1234567/Fake-Game",
    ] {
        assert_no(text, Category::LobbyCode);
    }
}

// ---------------------------------------------------------------------------
// Settings

#[test]
fn new_categories_switch_off_and_on() {
    let text = "Lobby code: X7K2QD";
    let off = set_with(|c| {
        c.categories.insert(Category::LobbyCode, false);
    });
    assert!(hits_in(&off, text).is_empty());
    for c in [
        Category::RecoveryCode,
        Category::DateOfBirth,
        Category::WindowsUsername,
        Category::CryptoWallet,
        Category::ConnectionString,
        Category::GameServer,
        Category::LobbyCode,
    ] {
        assert!(Config::default().category_enabled(c), "{c:?}");
        assert!(
            DETECTORS.iter().any(|d| d.category == c),
            "{c:?} has no detector"
        );
    }
    assert!(!Config::default().category_enabled(Category::SshPublicKey));
}

#[test]
fn mixed_prose_and_code_stay_clean() {
    let text = "We met on Tuesday to review the plan. The build passed in 12 minutes.\n\
        fn connect(host: &str) -> Result<(), Error> { todo!() }\n\
        let users = load_users(\"/data/users.json\");\n\
        Version 2.4.1 is out; see the changelog for 2024-05-01.\n\
        Total: $1,234.56 (incl. GST) | Invoice 99812\n";
    let found = set().scan(text, &uia());
    let ours = [
        Category::RecoveryCode,
        Category::DateOfBirth,
        Category::WindowsUsername,
        Category::CryptoWallet,
        Category::ConnectionString,
        Category::GameServer,
        Category::LobbyCode,
    ];
    assert!(
        !found.iter().any(|d| ours.contains(&d.category)),
        "{:?}",
        hits(text)
    );
}

#[test]
fn labels_next_to_multibyte_text_never_panic() {
    let labels = [
        "Recovery codes",
        "Backup code:",
        "Date of birth:",
        "Born on",
        "Lobby code:",
        "Custom matchmaking key:",
        "Server Address",
        "connect",
        "Balance:",
        "Wallet address:",
        "Cloudflare API token",
        "Password=",
        "ssh-ed25519 AAAA",
        "C:/Users/",
        "/home/",
    ];
    let pads = ["é", "日本", "🔑", "ß-1", "\u{200b}"];
    let on = set_with(|c| {
        c.strictness = Strictness::Paranoid;
        c.categories.insert(Category::SshPublicKey, true);
    });
    for label in labels {
        for pad in pads {
            for n in 0..6 {
                let text = format!("{label}{}{}x7k2m9qp", " ".repeat(n % 3), pad.repeat(n));
                let _ = on.scan(&text, &uia());
                let _ = on.scan(&text, &ctx());
            }
            // A multi-byte character right where the recovery window ends.
            for shift in 0..4 {
                let filler = format!("{}{}", "a ".repeat(1400), "x".repeat(shift));
                let text = format!("{label} {filler}{} a1b2c-3d4e5", pad.repeat(40));
                let _ = on.scan(&text, &uia());
            }
        }
    }
}

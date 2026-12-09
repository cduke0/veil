//! Detector tests. Every secret here is synthetic and assembled at runtime
//! (`format!`) so source scanners don't mistake fixtures for real credentials.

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

fn paranoid() -> DetectorSet {
    set_with(|c| c.strictness = Strictness::Paranoid)
}

fn ctx() -> TextContext<'static> {
    TextContext::default()
}

/// (detector id, matched text) for every detection.
fn hits(set: &DetectorSet, text: &str, ctx: &TextContext<'_>) -> Vec<(&'static str, String)> {
    set.scan(text, ctx)
        .into_iter()
        .map(|d| (d.detector, text[d.range].to_string()))
        .collect()
}

fn default_hits(text: &str) -> Vec<(&'static str, String)> {
    hits(&set(), text, &ctx())
}

fn assert_hit(text: &str, id: &str, matched: &str) {
    let h = default_hits(text);
    assert!(
        h.iter().any(|(i, m)| *i == id && m == matched),
        "expected {id} on {matched:?}, got {h:?}"
    );
}

fn assert_no(text: &str, id: &str) {
    let h = default_hits(text);
    assert!(!h.iter().any(|(i, _)| *i == id), "unexpected {id}: {h:?}");
}

fn confidence(set: &DetectorSet, text: &str, id: &str, c: &TextContext<'_>) -> Option<f32> {
    set.scan(text, c)
        .into_iter()
        .find(|d| d.detector == id)
        .map(|d| d.confidence)
}

#[test]
fn detector_ids_are_unique_and_snake_case() {
    let mut seen = std::collections::HashSet::new();
    for d in DETECTORS {
        assert!(seen.insert(d.id), "duplicate id {}", d.id);
        assert!(
            d.id.bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        );
        assert!(!matches!(
            d.category,
            Category::Manual | Category::Unverified
        ));
    }
}

#[test]
fn api_keys() {
    let cases = [
        (format!("ghp_{}", "FAKE0123456789abcdefFAKE0123456789ab"), "github_token"),
        (format!("sk-proj-{}", "FAKEfake0123456789FAKEfake0123456789xyz"), "openai_key"),
        (format!("sk-ant-api03-{}0123456789", "FAKE".repeat(10)), "anthropic_key"),
        (format!("sk_{}_{}", "live", "FAKE0123456789abcdefFAKE"), "stripe_key"),
        (format!("whsec_{}", "FAKE0123456789abcdefFAKE"), "stripe_key"),
        (format!("AKIA{}", "FAKEFAKEFAKE2345"), "aws_access_key"),
        (format!("AIza{}", "FAKE_fake-0123456789FAKEfake0123456"), "google_api_key"),
        (format!("xoxb-{}", "000000000000-0000000000000-FAKEfakeFAKEfakeFAKEfake"), "slack_token"),
        (
            format!("https://hooks.slack.com/services/{}", "T00000000/B00000000/FAKEfakeFAKEfakeFAKEfake"),
            "slack_webhook",
        ),
        (format!("SK{}", "0123456789abcdef0123456789abcdef"), "twilio"),
        (
            format!("SG.{}.{}", "FAKEfakeFAKEfake012345", "FAKEfakeFAKEfake0123456789FAKEfakeFAKEfake0"),
            "sendgrid",
        ),
        (format!("npm_{}", "FAKEfake0123456789FAKEfake0123456789"), "npm_token"),
        (
            format!("{}.{}.{}", "MTIzNDU2Nzg5MDEyMzQ1Njc4", "GaBcDe", "FAKEfake_FAKEfake-FAKEfake0123456"),
            "discord_token",
        ),
        (
            format!("https://discord.com/api/webhooks/{}/{}", "123456789012345678", "FAKE".repeat(17)),
            "discord_webhook",
        ),
        (
            "eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIn0.FAKEsignatureFAKEsignature".to_string(),
            "jwt",
        ),
    ];
    for (token, id) in &cases {
        let text = format!("the value is {token} ok");
        assert_hit(&text, id, token);
        // Also when it's the whole string.
        assert_hit(token, id, token);
    }
    // Glued to other word characters: not a token boundary.
    assert_no(
        &format!("xghp_{}", "FAKE0123456789abcdefFAKE0123456789ab"),
        "github_token",
    );
}

#[test]
fn discord_token_snowflake_raises_confidence() {
    let real_shape = format!(
        "{}.{}.{}",
        "MTIzNDU2Nzg5MDEyMzQ1Njc4", "GaBcDe", "FAKEfake_FAKEfake-FAKEfake0123456"
    );
    let other = format!(
        "{}.{}.{}",
        "MxyzxyzxyzxyzxyzxyzxyzxyzA", "GaBcDe", "FAKEfake_FAKEfake-FAKEfake0123456"
    );
    let s = set();
    let a = confidence(&s, &real_shape, "discord_token", &ctx()).unwrap();
    let b = confidence(&s, &other, "discord_token", &ctx()).unwrap();
    assert!(a > b);
}

#[test]
fn aws_secret_needs_context() {
    let secret = "FAKEfake0123456789/+FAKEfake0123456789ab";
    assert_hit(
        &format!("aws_secret_access_key = {secret}"),
        "aws_secret",
        secret,
    );
    assert_hit(
        &format!("AKIA{} {secret}", "FAKEFAKEFAKE2345"),
        "aws_secret",
        secret,
    );
    assert_no(&format!("checksum {secret}"), "aws_secret");
}

#[test]
fn generic_secret_assignments() {
    let value = "q8Zr2LmX0vB7nK4tW9cD";
    assert_hit(
        &format!("API_KEY={value}"),
        "generic_secret_assignment",
        value,
    );
    assert_hit(
        &format!("  \"clientSecret\": \"{value}\","),
        "generic_secret_assignment",
        value,
    );
    assert_hit(
        &format!("auth_token: {value}"),
        "generic_secret_assignment",
        value,
    );
    assert_hit(
        &format!("curl --token {value}"),
        "generic_secret_assignment",
        value,
    );
    for text in [
        "API_KEY=${API_KEY}",
        "token: process.env.TOKEN",
        "SECRET_KEY=<your-secret-here>",
        "token_type: bearer_token_type",
        "TOKEN_URL=https://example.com/oauth/token",
        "author: Jonathan Appleseed",
        "secret = getSecretFromVault()",
        "API_KEY=xxxxxxxxxxxxxxxx",
    ] {
        assert_no(text, "generic_secret_assignment");
    }
    // Printed secrets in a terminal get a confidence boost.
    let terminal = AppIdentity {
        exe: "WindowsTerminal.exe".into(),
        title: String::new(),
        class: String::new(),
    };
    let s = set();
    let plain = confidence(
        &s,
        "TOKEN=abc123def456",
        "generic_secret_assignment",
        &ctx(),
    );
    let term_ctx = TextContext {
        app: Some(&terminal),
        ..TextContext::default()
    };
    let term = confidence(
        &s,
        "TOKEN=abc123def456",
        "generic_secret_assignment",
        &term_ctx,
    );
    assert!(term.unwrap() > plain.unwrap_or(0.0));
}

#[test]
fn auth_headers() {
    let token = "FAKEfake0123456789abcdef";
    assert_hit(
        &format!("Authorization: Bearer {token}"),
        "auth_header",
        token,
    );
    assert_no("This is a bearer of good news", "auth_header");
}

#[test]
fn passwords() {
    assert_hit("password=Hunter2!x", "password_assignment", "Hunter2!x");
    assert_hit(
        "DB_PASSWORD: \"c0rrect-h0rse\"",
        "password_assignment",
        "c0rrect-h0rse",
    );
    assert_hit("Passwort: Geheim123", "password_assignment", "Geheim123");
    assert_hit("PIN: 4821", "password_assignment", "4821");
    assert_hit(
        "mysql --password=Sup3rS3cret",
        "password_assignment",
        "Sup3rS3cret",
    );
    for text in [
        "Password: required",
        "Password: ********",
        "Password: ••••••••",
        "Forgot password? Reset it",
        "password = ${DB_PASSWORD}",
        "passenger: Jane",
        "PIN: abcd",
    ] {
        assert_no(text, "password_assignment");
    }
    assert_hit(
        "ftp://admin:Sup3rS3cret@files.internal:2121/app",
        "url_credentials",
        "Sup3rS3cret",
    );
    // A database URL is covered whole (see `connection_strings`).
    assert_hit(
        "postgres://admin:Sup3rS3cret@db.internal:5432/app",
        "database_url",
        "postgres://admin:Sup3rS3cret@db.internal:5432/app",
    );
    assert_no("https://user:${PASS}@example.com", "url_credentials");
}

#[test]
fn private_keys() {
    let pem = "-----BEGIN RSA PRIVATE KEY-----\nMIIEowIBAAKCAQEAFAKEFAKEFAKEFAKE\nFAKEFAKEFAKEFAKEFAKEFAKEFAKE0000\n-----END RSA PRIVATE KEY-----";
    let text = format!("before\n{pem}\nafter");
    assert_hit(&text, "pem_private_key", pem);

    let ssh = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3BlbnNzaC1rZXktdjEAAAAAFAKEFAKE\n-----END OPENSSH PRIVATE KEY-----";
    assert_hit(ssh, "openssh_private_key", ssh);

    // Footer scrolled off screen: cover the header and the visible body.
    let cut = "-----BEGIN PRIVATE KEY-----\nMIIEvQIBADANBgkqhkiG9w0BAQEFAKE0\nFAKEFAKEFAKEFAKEFAKEFAKEFAKE0000";
    assert_hit(&format!("{cut}\n$ ls -la"), "pem_private_key", cut);

    let putty = "PuTTY-User-Key-File-3: ssh-ed25519\nEncryption: none\nComment: fake\nPublic-Lines: 2\nAAAAC3NzaC1lZDI1NTE5AAAAFAKEFAKE\nPrivate-Lines: 1\nAAAAIFAKEFAKEFAKEFAKEFAKEFAKE000\nPrivate-MAC: 0000000000000000";
    assert_hit(&format!("{putty}\nnext line"), "putty_key", putty);

    let age = format!("AGE-SECRET-KEY-1{}", "QQQQ".repeat(14) + "QQ");
    assert_hit(&age, "age_secret_key", &age);

    assert_no(
        "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----",
        "pem_private_key",
    );
}

#[test]
fn private_keys_survive_ocr_damage() {
    let dash = "-----";
    let body1 = "b3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAEbm9uZQAAAAAAAAABAAAAMwAAAAtzc2gtZW";
    let body2 = "VEIL+PRACTICE+SHEET+THIS+1S+NOT+A+REAL+KEY+NOTHING+T0+SEE+HERE+0000";
    // What Windows OCR returned for the practice sheet: em dash + hyphen,
    // trailing dashes gone, a line dropped, junk in the body.
    for (begin, end) in [
        ("—-BEGIN OPENSSH PRIVATE KEY", "—-END OPENSSH PRIVATE KEY"),
        ("-BEGIN OPENSSH PRIVATE KEY", "—-END OPENSSH PRIVATE KEY"),
        ("BEGIN OPENSSH PRIVATE KEY", "END OPENSSH PRIVATE KEY"),
        (
            "~~BEGlN OPENSSH PRlVATE KEY ~~",
            "~~END OPENSSH PRlVATE KEY ~~",
        ),
    ] {
        let block = format!("{begin}\n{body2}\n.11.\n{end}");
        let text = format!("AWS AKIA\n{block}\nRecovery phrase");
        let h = default_hits(&text);
        assert!(
            h.contains(&("openssh_private_key", block.clone())),
            "{begin:?}: {h:?}"
        );
    }
    // Footer missing or unreadable: header plus the readable body lines,
    // through a short junk line.
    let cut = format!("—-BEGIN OPENSSH PRIVATE KEY\n{body1}\n.11.\n{body2}");
    assert_hit(
        &format!("{cut}\nRecovery phrase words"),
        "openssh_private_key",
        &cut,
    );
    let c = confidence(&set(), &cut, "openssh_private_key", &ctx()).unwrap();
    assert!(c >= 0.85, "{c}");
    // A header read as "REY", or not readable at all: the footer and the
    // body above it still count.
    let rey = format!("-----BEGIN OPENSSH PRIVATE REY----\n{body1}\n-END OPENSSH PRIVATE KEY--");
    assert_hit(&format!("Keys\n{rey}\nnext"), "openssh_private_key", &rey);
    let footer_only = format!(
        "-----BEGlN 0PENSSH PRlVAT KEV\n{body1}\n.11.\n{body2}\n-END OPENSSH PRIVATE KEY--"
    );
    assert_hit(
        &format!("AWS AKIA\n{footer_only}\nRecovery phrase"),
        "openssh_private_key",
        &footer_only,
    );
    // A footer with nothing key-like above it is just text.
    assert_no(
        "Paste everything up to\n-----END OPENSSH PRIVATE KEY-----",
        "openssh_private_key",
    );
    // The exact form keeps its top confidence.
    let exact = format!("{dash}BEGIN RSA PRIVATE KEY{dash}\nMIIE\n{dash}END RSA PRIVATE KEY{dash}");
    assert!(confidence(&set(), &exact, "pem_private_key", &ctx()).unwrap() >= 0.99);
}

#[test]
fn private_key_words_in_prose_are_weak() {
    // Documentation that mentions the header without any key material.
    let doc = "The file starts with BEGIN OPENSSH PRIVATE KEY and ends with a footer.";
    let c = confidence(&paranoid(), doc, "openssh_private_key", &ctx());
    assert!(c.is_none_or(|c| c < 0.6), "{c:?}");
    for text in [
        "Click Begin to create a private key for your account.",
        "BEGINNER PRIVATE KEYBOARD",
        "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----",
        "-----BEGIN PUBLIC KEY-----\nMIIB\n-----END PUBLIC KEY-----",
    ] {
        assert!(
            confidence(&set(), text, "pem_private_key", &ctx()).is_none()
                && confidence(&set(), text, "openssh_private_key", &ctx()).is_none(),
            "{text}"
        );
    }
}

fn uia() -> TextContext<'static> {
    TextContext {
        origin: TextOrigin::Uia,
        ..TextContext::default()
    }
}

#[test]
fn api_keys_as_ocr_reads_them() {
    let stripe_body = "VEILPRACTICE0NLYVEILPRAC";
    let gh_body = "VeilPracticeNotARealTokenVeilPractic";
    let ocr_cases = [
        // Underscores read as spaces or dashes, "l" read as "1".
        (format!("sk live {stripe_body}"), "stripe_key"),
        (format!("sk-1ive_{stripe_body}"), "stripe_key"),
        (format!("sk_1ive{stripe_body}"), "stripe_key"),
        (format!("rk test {stripe_body}"), "stripe_key"),
        (format!("ghp {gh_body}"), "github_token"),
        (
            format!("ghp_{}", "VeiIPracticeNotAReaITokenVeiIPractic"),
            "github_token",
        ),
        // A stray dash read inside the body.
        (
            format!("ghp_{}", "VeilPracticeNotARea1-TokenVeilPractic"),
            "github_token",
        ),
        // AWS: "N7" read as "W" (19 chars), I read as l.
        (format!("AKIA{}", "IOSFODNWEXAMPLE"), "aws_access_key"),
        (format!("AKIA{}", "lOSFODNN7EXAMPLE"), "aws_access_key"),
        (format!("Akl{}", "AIOSFODNN7EXAMPLE"), "aws_access_key"),
        (
            format!("Alza{}", "SyFAKEfakeFAKEfake0123456789_-abcde"),
            "google_api_key",
        ),
        (
            format!("npm {}", "FAKEfakeFAKEfake0123456789abcdefFAKE"),
            "npm_token",
        ),
    ];
    for (token, id) in &ocr_cases {
        let text = format!("Key: {token} done");
        let h = default_hits(&text);
        assert!(
            h.iter().any(|(i, m)| i == id && m == token),
            "{token}: {h:?}"
        );
        // Typed text has no OCR noise: these shapes don't count there.
        let typed = hits(&set(), &text, &uia());
        let exact_shape = token.contains('_') && !token.contains("1ive");
        if !exact_shape {
            assert!(!typed.iter().any(|(i, _)| i == id), "{token}: {typed:?}");
        }
    }
    let c = confidence(
        &set(),
        &format!("sk live {stripe_body}"),
        "stripe_key",
        &ctx(),
    )
    .unwrap();
    assert!((0.85..0.95).contains(&c), "{c}");
}

#[test]
fn ocr_key_tolerance_keeps_prose_and_code_clean() {
    let p = paranoid();
    for text in [
        "We went live this evening and the test suite passed everywhere",
        "Ask live support about the test results tomorrow",
        "sk live streaming is great",
        "desk test VEILPRACTICE0NLYVEILPRAC",
        "sk live abcdefghijklmnopqrstu",
        "ghp is short for something else entirely",
        "AKIA is the prefix of an AWS access key id",
        "ASIAN MARKETS OPENED HIGHER TODAY",
        "npm install left-pad",
        "fn test_live_reload() { let gh = github_client(); }",
        "const SK_LIVE_PREFIX = 'sk_live_';",
        "ghp-pages-deploy-workflow-for-the-docs-site-and-blog",
        "gho_to-the-store-and-buy-some-milk-and-eggs-for-later",
    ] {
        let h = hits(&p, text, &ctx());
        assert!(
            !h.iter().any(|(id, _)| matches!(
                *id,
                "stripe_key" | "github_token" | "aws_access_key" | "google_api_key" | "npm_token"
            )),
            "{text}: {h:?}"
        );
    }
}

#[test]
fn cvv_as_ocr_reads_the_label() {
    assert_hit("cw 123", "card_cvv", "123");
    assert_hit("CW: 4321", "card_cvv", "4321");
    assert_hit("CVV2 123", "card_cvv", "123");
    assert_hit("CVC 987", "card_cvv", "987");
    // Only right before the number, and only in OCR text.
    assert_no("cw radio on 7030 kHz uses 500 watts", "card_cvv");
    assert_no("Rotate cw by 90 degrees then 180", "card_cvv");
    assert!(
        !hits(&set(), "cw 123", &uia())
            .iter()
            .any(|(id, _)| *id == "card_cvv")
    );
}

const VECTOR_12: &str =
    "legal winner thank year wave sausage worth useful legal winner thank yellow";

#[test]
fn seed_phrases() {
    let s = set();
    // Official BIP39 test vectors.
    let zero = "abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon abandon about";
    let c = confidence(&s, zero, "bip39_phrase", &ctx()).unwrap();
    assert!(c >= 0.9, "{c}");
    let mut v24 = vec!["abandon"; 23];
    v24.push("art");
    let v24 = v24.join(" ");
    assert_hit(&format!("words: {v24}."), "bip39_phrase", &v24);

    // Checksum raises confidence.
    let bad = VECTOR_12.replace("yellow", "zoo");
    let good = confidence(&s, VECTOR_12, "bip39_phrase", &ctx()).unwrap();
    let unchecked = confidence(&s, &bad, "bip39_phrase", &ctx()).unwrap();
    assert!(good > unchecked + 0.15, "{good} vs {unchecked}");
    // One word over and over without a valid checksum: a column of
    // statuses, not a phrase.
    let column = "open\nopen\nlater\nopen\ncancel\nopen\nopen\nlater\nopen\nreview\nopen\nlater";
    assert_no(column, "bip39_phrase");
    assert!(confidence(&s, &["abandon"; 12].join(" "), "bip39_phrase", &ctx()).is_none());

    // Numbered grid, wrapped over lines.
    let grid = "Your recovery phrase\n1. legal  2. winner  3. thank\n4. year  5. wave  6. sausage\n7. worth  8. useful  9. legal\n10. winner  11. thank  12. yellow";
    let found = default_hits(grid);
    let (_, m) = found
        .iter()
        .find(|(id, _)| *id == "bip39_phrase")
        .expect("grid");
    assert!(m.starts_with("legal") && m.ends_with("yellow"), "{m}");
}

#[test]
fn seed_phrases_tolerate_ocr_noise() {
    let s = set();
    // Two misread words that still resolve: the checksum confirms the fix.
    let noisy = "legal wlnner thank year wave sausaqe worth useful legal winner thank yellow";
    let c = confidence(&s, noisy, "bip39_phrase", &ctx()).unwrap();
    assert!(c >= 0.9, "{c}");
    // A garbled word that can't be resolved still leaves a detection.
    let garbled = "legal winner thank year wave xqzzvb worth useful legal winner thank yellow";
    assert!(confidence(&s, garbled, "bip39_phrase", &ctx()).is_some());
    // Three garbled words is too many.
    let worse = "legal xqzzvb thank year wave xqzzvb worth useful xqzzvb winner thank yellow";
    assert!(confidence(&paranoid(), worse, "bip39_phrase", &ctx()).is_none());
    // Digit confusables inside words.
    let digits = "lega1 winner thank year wave sausage w0rth useful legal winner thank yellow";
    assert!(confidence(&s, digits, "bip39_phrase", &ctx()).unwrap() >= 0.9);
}

#[test]
fn seed_phrases_wrapped_mid_word() {
    let s = set();
    // A narrow column that breaks words anywhere, as OCR reads it.
    let wrapped = "Recovery phrase\nabandon ability able about above absent a\nbsorb abstract absurd abuse access accide\nnt";
    let found = default_hits(wrapped);
    let (_, m) = found
        .iter()
        .find(|(id, _)| *id == "bip39_phrase")
        .expect("wrapped phrase");
    assert!(m.contains("\nabandon") && m.ends_with("\nnt"), "{m:?}");
    // The stub on its own line was dropped by OCR; the cut word still counts.
    let cut =
        "abandon ability able about above absent a\nbsorb abstract absurd abuse access accide";
    let c = confidence(&s, cut, "bip39_phrase", &ctx()).unwrap();
    assert!(c >= 0.65, "{c}");
    // The test vector, wrapped mid-word: the checksum still confirms it.
    let vector = "legal winner thank year wave saus\nage worth useful legal winner thank yel\nlow";
    let c = confidence(&s, vector, "bip39_phrase", &ctx()).unwrap();
    assert!(c >= 0.9, "{c}");
    // Two real words across a line break stay two words.
    let two = "legal winner thank year wave sausage worth useful legal\nwinner thank yellow";
    assert!(confidence(&s, two, "bip39_phrase", &ctx()).unwrap() >= 0.9);
}

#[test]
fn seed_grid_excludes_capitalised_headings_around_it() {
    // A word grid read column by column, between a heading above and the
    // next column's heading, as an OCR layout orders them.
    let text = "RECOVERY PHRASE\n1. abandon\n4. about\n7. absorb\n10. abuse\n2. ability 3. able\n5. above\n6. absent\n8. abstract 9. absurd\n11. access\n12. accident\nSIGN-IN CODE\nYour verification code is 381 924";
    let h = default_hits(text);
    let (_, m) = h
        .iter()
        .find(|(id, _)| *id == "bip39_phrase")
        .expect("grid");
    assert!(m.starts_with("abandon") && m.ends_with("accident"), "{m:?}");
    // A key block's footer right above: "PRIVATE KEY" are wordlist words too.
    let text = format!(
        "BEGIN OPENSSH PRIVATE KEY\nb3BlbnNzaC1rZXktdjEAAAAABG5vbmUAAAAE\nEND OPENSSH PRIVATE KEY\nRECOVERY PHRASE\n{VECTOR_12}"
    );
    let h = default_hits(&text);
    assert!(
        h.contains(&("bip39_phrase", VECTOR_12.to_string())),
        "{h:?}"
    );
    assert!(
        h.iter()
            .any(|(id, m)| *id == "openssh_private_key" && m.ends_with("PRIVATE KEY"))
    );
    // Title-case or lowercase edges are kept (over-covering is the safe side).
    let text = "Your phrase\nlegal winner thank year wave sausage worth useful legal winner thank yellow\nSign in";
    let h = default_hits(text);
    assert!(h.iter().any(|(id, _)| *id == "bip39_phrase"), "{h:?}");
}

#[test]
fn wrapping_does_not_turn_prose_into_a_seed_phrase() {
    let p = paranoid();
    for text in [
        "I will help you find the best way to fix this pro\nblem before the end of the week, and then we can a\nll go home early to rest.",
        "Please make sure your account has a\nbout enough balance before you start the trade with them to\nday.",
        "The quick brown fox jumps over the lazy dog while the cat watches from a\nwindow nearby.",
    ] {
        assert!(
            confidence(&p, text, "bip39_phrase", &ctx()).is_none(),
            "{text}"
        );
    }
}

#[test]
fn prose_is_not_a_seed_phrase() {
    let p = paranoid();
    for text in [
        "I will help you find the best way to fix this problem before the end of the week, and then we can all go home early.",
        "Please make sure your account has enough balance before you start the trade with them today.",
        "The quick brown fox jumps over the lazy dog while the cat watches from a window nearby.",
    ] {
        assert!(
            confidence(&p, text, "bip39_phrase", &ctx()).is_none(),
            "{text}"
        );
    }
    // A title-case menu made of wordlist words isn't confident enough for Balanced.
    let menu = "Home Music Movie Sport Game Travel Food Fashion Health Science Business Art";
    let c = confidence(&paranoid(), menu, "bip39_phrase", &ctx());
    assert!(c.is_none_or(|c| c < 0.6), "{c:?}");
}

#[test]
fn otp_codes() {
    assert_hit("Your verification code is 123456", "otp_code", "123456");
    assert_hit("Use code 482 913 to sign in", "otp_code", "482 913");
    assert_hit("2FA: 1234-5678", "otp_code", "1234-5678");
    assert_no("Total: 123456 items", "otp_code");
    assert_no("Price $123456", "otp_code");
    assert_no("Code sent to +61 412 345 678", "otp_code");
    let authy = AppIdentity {
        exe: "Authy Desktop.exe".into(),
        title: String::new(),
        class: String::new(),
    };
    let c = TextContext {
        app: Some(&authy),
        ..TextContext::default()
    };
    let h = hits(&set(), "GitHub\n123 456\nGoogle\n654321", &c);
    assert_eq!(
        h.iter().filter(|(id, _)| *id == "otp_code").count(),
        2,
        "{h:?}"
    );
}

#[test]
fn steam_guard_codes() {
    let steam = AppIdentity {
        exe: "steam.exe".into(),
        title: "Steam Guard".into(),
        class: String::new(),
    };
    let c = TextContext {
        app: Some(&steam),
        ..TextContext::default()
    };
    let h = hits(&set(), "Your Steam Guard code: 7XKQT", &c);
    assert!(h.contains(&("steam_guard", "7XKQT".to_string())), "{h:?}");
    // Outside Steam and without a Steam label, five capitals are just a word.
    assert_no("Press BXKQT to continue", "steam_guard");
}

#[test]
fn emails() {
    assert_hit(
        "Contact jane.citizen@example.com.au today",
        "email",
        "jane.citizen@example.com.au",
    );
    assert_hit(
        "mailto:support+tag@sub.example.io.",
        "email",
        "support+tag@sub.example.io",
    );
    assert_no("icon logo@2x.png", "email");
    assert_no("npm i react@18.2.0", "email");
    assert_no("git@github.com:org/repo.git", "email");
}

#[test]
fn phones() {
    for (text, phone) in [
        ("Call me on 0412 345 678 later", "0412 345 678"),
        ("Office +61 2 9876 5432", "+61 2 9876 5432"),
        ("(02) 9876 5432", "(02) 9876 5432"),
        ("Phone: 555-123-4567", "555-123-4567"),
        ("US +1 (415) 555-0132", "+1 (415) 555-0132"),
        ("London 020 7946 0958", "020 7946 0958"),
        ("+44 20 7946 0958", "+44 20 7946 0958"),
        ("mobile 0412345678", "0412345678"),
        ("+33 1 23 45 67 89", "+33 1 23 45 67 89"),
    ] {
        assert_hit(text, "phone", phone);
    }
    for text in [
        "Released 2024-01-15",
        "ping 192.168.1.100",
        "version 1.2.3.4567",
        "Order 1234567890",
        "Population 1,234,567",
        "Meeting 10:30-11:45",
        "4111 1111 1111 1111",
    ] {
        assert_no(text, "phone");
    }
}

#[test]
fn street_addresses() {
    assert_hit(
        "Ship to: 42 Wallaby Way, Sydney NSW 2000",
        "street_address",
        "42 Wallaby Way, Sydney NSW 2000",
    );
    assert_hit(
        "Unit 3, 12 Smith St\nSurry Hills NSW 2010\nAustralia",
        "street_address",
        "Unit 3, 12 Smith St\nSurry Hills NSW 2010",
    );
    assert_hit(
        "221B Baker Street, London NW1 6XE",
        "street_address",
        "221B Baker Street, London NW1 6XE",
    );
    assert_hit(
        "1600 Pennsylvania Avenue NW, Washington, DC 20500",
        "street_address",
        "1600 Pennsylvania Avenue NW, Washington, DC 20500",
    );
    assert_hit(
        "Meet at 10 Downing Street.",
        "street_address",
        "10 Downing Street",
    );
    assert_hit("PO Box 1234", "street_address", "PO Box 1234");
    for text in [
        "I have 3 big dogs and a park nearby",
        "We sold 25 units last week",
        "Section 2 Stanley Kubrick",
        "12 Village Greens",
    ] {
        assert!(
            !hits(&paranoid(), text, &ctx())
                .iter()
                .any(|(id, _)| *id == "street_address"),
            "{text}"
        );
    }
}

#[test]
fn street_addresses_run_through_the_town() {
    assert_hit(
        "Home 742 Evergreen Terrace, Springfield 2000",
        "street_address",
        "742 Evergreen Terrace, Springfield 2000",
    );
    assert_hit(
        "742 Evergreen Terrace, Springfield",
        "street_address",
        "742 Evergreen Terrace, Springfield",
    );
    assert_hit(
        "12 Smith St Surry Hills 2010 today",
        "street_address",
        "12 Smith St Surry Hills 2010",
    );
    // The town only counts on the street's own line, and a sentence after
    // the street isn't a town.
    assert_hit(
        "Meet at 10 Downing Street.\nMonday 2024 works",
        "street_address",
        "10 Downing Street",
    );
    assert_hit(
        "See you at 10 Downing Street, then lunch",
        "street_address",
        "10 Downing Street",
    );
}

#[test]
fn ip_addresses() {
    assert_hit(
        "Connect to 203.0.113.45:8080 now",
        "ipv4",
        "203.0.113.45:8080",
    );
    assert_hit("server at 10.0.0.12", "ipv4", "10.0.0.12");
    assert_hit("route 198.51.100.0/24", "ipv4", "198.51.100.0/24");
    for text in [
        "version 1.2.3.4",
        "release 1.2.3.4.5",
        "999.1.1.1",
        "ping 127.0.0.1",
    ] {
        assert_no(text, "ipv4");
    }
    assert_hit(
        "addr 2001:db8:85a3::8a2e:370:7334",
        "ipv6",
        "2001:db8:85a3::8a2e:370:7334",
    );
    assert_no("at 12:30:45 today", "ipv6");
    assert_no("std::vector<int>", "ipv6");
    assert_no("mac 00:1A:2B:3C:4D:5E", "ipv6");
}

#[test]
fn the_not_sure_band_is_reported_only_for_the_screen() {
    // An IP made of single digits: 0.5, below Balanced's 0.6.
    let text = "reach it on 1.2.3.4 tonight";
    let c = confidence(&paranoid(), text, "ipv4", &ctx()).expect("found under Paranoid");
    assert!((0.45..0.6).contains(&c), "{c}");
    assert_eq!(
        confidence(&set(), text, "ipv4", &ctx()),
        None,
        "sure finds only"
    );
    let cfg = Config::default();
    let screen = DetectorSet::with_not_sure(&cfg);
    assert_eq!(screen.min_confidence(), 0.45);
    let d = confidence(&screen, text, "ipv4", &ctx()).expect("not sure, still reported");
    assert!(cfg.is_not_sure(d));
    // Off, or Relaxed: nothing below the threshold.
    let off = Config {
        not_sure: crate::config::NotSureMode::Off,
        ..Config::default()
    };
    assert_eq!(
        confidence(&DetectorSet::with_not_sure(&off), text, "ipv4", &ctx()),
        None
    );
    let relaxed = Config {
        strictness: Strictness::Relaxed,
        ..Config::default()
    };
    assert_eq!(DetectorSet::with_not_sure(&relaxed).min_confidence(), 0.85);
}

#[test]
fn cards() {
    assert_hit(
        "Card: 4111 1111 1111 1111",
        "card_number",
        "4111 1111 1111 1111",
    );
    assert_hit("amex 3782 822463 10005", "card_number", "3782 822463 10005");
    assert_hit("5555-5555-5555-4444", "card_number", "5555-5555-5555-4444");
    assert_hit("378282246310005", "card_number", "378282246310005");
    // Luhn failure without a card label: not a card.
    assert_no("4111 1111 1111 1112", "card_number");
    // Order numbers that happen to pass Luhn.
    assert_no("Order #4111111111111111", "card_number");
    assert_no("IMEI 490154203237518", "card_number");
    let h = default_hits("Card 4111 1111 1111 1111 Exp 08/27 CVV 123");
    assert!(h.contains(&("card_expiry", "08/27".to_string())), "{h:?}");
    assert!(h.contains(&("card_cvv", "123".to_string())), "{h:?}");
    assert_no("Meeting on 08/27 at noon", "card_expiry");
    assert_no("We have 123 users", "card_cvv");
}

#[test]
fn ocr_letters_read_for_digits_still_match() {
    // Windows OCR reads 0 as o and 1 as l; the folded pass still finds them,
    // and the match covers the original (misread) text.
    assert_hit(
        "Card: 4o12 8888 8888 l88l",
        "card_number",
        "4o12 8888 8888 l88l",
    );
    let h = default_hits("Your code is 4O7l93");
    assert!(h.iter().any(|(_, m)| m == "4O7l93"), "{h:?}");
    // Typed text has no OCR noise: no folding there.
    let uia = TextContext {
        origin: TextOrigin::Uia,
        ..TextContext::default()
    };
    assert!(
        !hits(&set(), "Card: 4o12 8888 8888 l88l", &uia)
            .iter()
            .any(|(_, m)| m == "4o12 8888 8888 l88l")
    );
}

#[test]
fn bank_accounts() {
    assert_hit(
        "IBAN: GB82 WEST 1234 5698 7654 32 thanks",
        "iban",
        "GB82 WEST 1234 5698 7654 32",
    );
    assert_hit("DE89370400440532013000", "iban", "DE89370400440532013000");
    assert_no("GB82 WEST 1234 5698 7654 33", "iban");

    let h = default_hits("BSB 062-000 Account 12345678");
    assert!(
        h.contains(&("au_bsb_account", "062-000".to_string())),
        "{h:?}"
    );
    assert!(
        h.contains(&("au_bsb_account", "12345678".to_string())),
        "{h:?}"
    );

    assert_hit("Routing number: 021000021", "us_routing", "021000021");
    assert_no("Ref 021000021", "us_routing");

    let h = default_hits("Sort code 12-34-56, account 12345678");
    assert!(
        h.contains(&("uk_sort_code", "12-34-56".to_string())),
        "{h:?}"
    );
    assert!(
        h.contains(&("account_number", "12345678".to_string())),
        "{h:?}"
    );
    assert_no("Date 12-05-24", "uk_sort_code");

    assert_hit(
        "NZ 12-3456-7890123-00",
        "nz_bank_account",
        "12-3456-7890123-00",
    );
    assert_hit("Account number: 123456789", "account_number", "123456789");
}

#[test]
fn personal_words() {
    let s = set_with(|c| {
        c.personal_words = vec![
            "Jane Citizen".into(),
            "Wallaby Wanderers".into(),
            "42 Wallaby Way".into(),
            "Zoë".into(),
            "x".into(),
        ];
    });
    let words = |text: &str| -> Vec<String> {
        hits(&s, text, &ctx())
            .into_iter()
            .filter(|(id, _)| *id == "personal_word")
            .map(|(_, m)| m)
            .collect()
    };
    assert_eq!(words("Hello Jane Citizen!"), vec!["Jane Citizen"]);
    assert_eq!(words("HELLO JANE CITIZEN"), vec!["JANE CITIZEN"]);
    assert_eq!(words("from Jane\nCitizen"), vec!["Jane\nCitizen"]);
    assert_eq!(words("Jane Cltizen"), vec!["Jane Cltizen"]);
    assert_eq!(words("Jane C1tizen"), vec!["Jane C1tizen"]);
    assert_eq!(words("zoe and ZOË"), vec!["zoe", "ZOË"]);
    assert_eq!(words("go VVallaby Wanderers"), vec!["VVallaby Wanderers"]);
    // An exact personal entry outranks the overlapping street-address match.
    assert_eq!(words("42 Wallaby Way"), vec!["42 Wallaby Way"]);
    assert!(words("Janet Citizenship").is_empty());
    assert!(
        words("x marks the spot").is_empty(),
        "one-letter entries ignored"
    );

    // Exact matches are more confident than OCR-confusable ones, and
    // confusable spellings count for less in typed text than in OCR output.
    let exact = confidence(&s, "Jane Citizen", "personal_word", &ctx()).unwrap();
    let noisy = confidence(&s, "Jane Cltizen", "personal_word", &ctx()).unwrap();
    assert!(exact > noisy);
    let typed = TextContext {
        origin: TextOrigin::Clipboard,
        ..TextContext::default()
    };
    let p = set_with(|c| {
        c.strictness = Strictness::Paranoid;
        c.personal_words = vec!["Jane Citizen".into()];
    });
    let typed_noisy = confidence(&p, "Jane Cltizen", "personal_word", &typed).unwrap();
    assert!(typed_noisy < noisy);
    assert_eq!(
        confidence(&p, "Jane Citizen", "personal_word", &typed),
        Some(exact)
    );
}

#[test]
fn never_hide_suppresses_equal_or_containing() {
    let s = set_with(|c| {
        c.never_hide = vec!["Support@Public.Example".into(), "Jane".into()];
        c.personal_words = vec!["Jane Citizen".into()];
    });
    let h = hits(
        &s,
        "mail support@public.example or me@private.example",
        &ctx(),
    );
    assert_eq!(h, vec![("email", "me@private.example".to_string())]);
    let h = hits(&s, "Jane Citizen", &ctx());
    assert!(h.is_empty(), "{h:?}");
}

#[test]
fn disabled_categories_and_thresholds() {
    let text = "Email jane@example.com, 12 smith st";
    let off = set_with(|c| {
        c.categories.insert(Category::Email, false);
    });
    assert!(
        !hits(&off, text, &ctx())
            .iter()
            .any(|(id, _)| *id == "email")
    );
    // Lowercase street (0.5) is below Balanced but above Paranoid.
    assert!(
        !default_hits(text)
            .iter()
            .any(|(id, _)| *id == "street_address")
    );
    assert!(
        hits(&paranoid(), text, &ctx())
            .iter()
            .any(|(id, _)| *id == "street_address")
    );
    let relaxed = set_with(|c| c.strictness = Strictness::Relaxed);
    let all = relaxed.scan(text, &ctx());
    assert!(
        all.iter()
            .all(|d| d.confidence >= Strictness::Relaxed.min_confidence())
    );
}

#[test]
fn overlapping_detections_merge() {
    let text = "secret_password=Hunter2xyz!9";
    let found = set().scan(text, &ctx());
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(&text[found[0].range.clone()], "Hunter2xyz!9");
    // Sorted, non-overlapping output.
    let text = "a@b.com 0412 345 678 x@y.org 10.1.2.3";
    let found = set().scan(text, &ctx());
    assert!(found.windows(2).all(|w| w[0].range.end <= w[1].range.start));
}

fn word(text: &str, x: i32, y: i32) -> OcrWord {
    OcrWord {
        text: text.into(),
        rect: Rect::new(x, y, 10 * text.chars().count() as i32, 20),
    }
}

fn line(words: &[&str], y: i32) -> OcrLine {
    let mut x = 10;
    let mut out = Vec::new();
    for w in words {
        out.push(word(w, x, y));
        x += 10 * w.chars().count() as i32 + 8;
    }
    OcrLine { words: out }
}

#[test]
fn layout_maps_to_word_rects() {
    let layout = TextLayout {
        lines: vec![
            line(&["Email:", "jane@example.com", "now"], 10),
            line(&["nothing", "here"], 40),
        ],
    };
    let found = set().scan_layout(&layout, &ctx());
    assert_eq!(found.len(), 1);
    let d = &found[0];
    assert_eq!(d.category, Category::Email);
    let w = &layout.lines[0].words[1].rect;
    let pad = layout::word_padding(w.h);
    assert_eq!(d.rects, vec![w.inflate(pad)]);
}

#[test]
fn layout_partial_word_covers_whole_word() {
    let token = format!("token=ghp_{}", "FAKE0123456789abcdefFAKE0123456789ab");
    let layout = TextLayout {
        lines: vec![line(&["export", &token], 10)],
    };
    let found = set().scan_layout(&layout, &ctx());
    let d = found
        .iter()
        .find(|d| d.detector == "github_token")
        .expect("token");
    let w = &layout.lines[0].words[1].rect;
    assert_eq!(d.rects, vec![w.inflate(layout::word_padding(w.h))]);
}

#[test]
fn layout_multi_line_detection_gets_one_rect_per_line() {
    let words: Vec<&str> = VECTOR_12.split(' ').collect();
    let layout = TextLayout {
        lines: vec![
            line(&["Recovery", "phrase"], 10),
            line(&words[..6], 40),
            line(&words[6..], 70),
            line(&["Done"], 100),
        ],
    };
    let found = set().scan_layout(&layout, &ctx());
    let d = found
        .iter()
        .find(|d| d.category == Category::SeedPhrase)
        .expect("seed");
    // A seed phrase is one block: both lines and the gap between them.
    assert_eq!(d.rects.len(), 1);
    let (l1, l2) = (&layout.lines[1].words, &layout.lines[2].words);
    let expect = l1[0].rect.union(&l1[5].rect).union(&l2[5].rect);
    assert_eq!(d.rects[0], expect.inflate(layout::word_padding(20)));
    // Nothing on the "Done" line.
    assert!(d.rects.iter().all(|r| r.bottom() < 100));
}

#[test]
fn layout_key_block_covers_a_line_ocr_dropped() {
    // The first body line wasn't read at all: the cover still spans it.
    let begin = ["-----BEGIN", "OPENSSH", "PRIVATE", "KEY-----"];
    let end = ["-----END", "OPENSSH", "PRIVATE", "KEY-----"];
    let layout = TextLayout {
        lines: vec![
            line(&begin, 10),
            line(&["VEIL+PRACTICE+SHEET+NOT+A+REAL+KEY+0000"], 66),
            line(&end, 94),
        ],
    };
    let found = set().scan_layout(&layout, &ctx());
    let d = found
        .iter()
        .find(|d| d.category == Category::PrivateKey)
        .expect("key");
    assert_eq!(d.rects.len(), 1, "{:?}", d.rects);
    let r = d.rects[0];
    assert!(r.y <= 10 && r.bottom() >= 114, "{r:?}");
    // The missing line (y 38..58) is inside the cover.
    assert!(r.contains(&Rect::new(10, 38, 300, 20)), "{r:?}");
}

#[test]
fn layout_address_spanning_lines() {
    let layout = TextLayout {
        lines: vec![
            line(&["Deliver", "to:"], 10),
            line(&["42", "Wallaby", "Way"], 40),
            line(&["Sydney", "NSW", "2000"], 70),
        ],
    };
    let found = set().scan_layout(&layout, &ctx());
    let d = found
        .iter()
        .find(|d| d.category == Category::StreetAddress)
        .expect("address");
    // One rect per line, plus a filler for the gap between them.
    assert_eq!(d.rects.len(), 3, "{:?}", d.rects);
    let street = layout.lines[1].words[0]
        .rect
        .union(&layout.lines[1].words[2].rect);
    assert_eq!(d.rects[0], street.inflate(layout::word_padding(20)));
    let filler = d.rects[1];
    assert!(filler.y <= 60 && filler.bottom() >= 70, "{filler:?}");
}

#[test]
fn layout_form_rows_give_values_their_label() {
    // "BSB ....... 062-000": OCR layouts split the row into two lines (a
    // label column and a value column). The label still counts, and only
    // the value is covered.
    let row = |label: &[&str], value: &[&str], y: i32| -> [OcrLine; 2] {
        let mut v = line(value, y);
        for w in &mut v.words {
            w.rect.x += 400;
        }
        [line(label, y), v]
    };
    let [l1, v1] = row(&["BSB"], &["062-000"], 10);
    let [l2, v2] = row(&["CVV"], &["123"], 40);
    let [l3, v3] = row(&["Expires"], &["12/34"], 70);
    let [l4, v4] = row(&["Name"], &["Alex", "Example"], 100);
    // Reading order as the OCR layout gives it: label column, then values.
    let layout = TextLayout {
        lines: vec![l1, l2, l3, l4, v1.clone(), v2.clone(), v3.clone(), v4],
    };
    let found = set().scan_layout(&layout, &ctx());
    let find = |id: &str| {
        found
            .iter()
            .find(|d| d.detector == id)
            .unwrap_or_else(|| panic!("{id}: {found:?}"))
    };
    for (id, value) in [
        ("au_bsb_account", &v1),
        ("card_cvv", &v2),
        ("card_expiry", &v3),
    ] {
        let d = find(id);
        let w = value.words[0].rect;
        assert_eq!(d.rects, vec![w.inflate(layout::word_padding(w.h))], "{id}");
    }
    // Labels are never covered.
    for d in &found {
        assert!(d.rects.iter().all(|r| r.x >= 300), "{d:?}");
    }
}

#[test]
fn layout_word_grid_is_covered_whole_despite_row_labels() {
    // A 3 x 4 grid of single words, one line per cell, read column by
    // column. Each cell looks like a label for the cell to its right; that
    // context must not leak into the phrase.
    let words: Vec<&str> = VECTOR_12.split(' ').collect();
    let mut lines = Vec::new();
    for col in 0..3 {
        for row in 0..4 {
            let mut l = line(&[words[row * 3 + col]], 10 + 30 * row as i32);
            l.words[0].rect.x = 10 + 140 * col as i32;
            lines.push(l);
        }
    }
    let layout = TextLayout { lines };
    let found = set().scan_layout(&layout, &ctx());
    let seed: Vec<&LayoutDetection> = found
        .iter()
        .filter(|d| d.category == Category::SeedPhrase)
        .collect();
    assert_eq!(seed.len(), 1, "{found:?}");
    for l in &layout.lines {
        let w = l.words[0].rect;
        assert!(
            seed[0].rects.iter().any(|r| r.contains(&w)),
            "{w:?} not covered by {:?}",
            seed[0].rects
        );
    }
}

#[test]
fn layout_row_labels_only_from_short_labels_on_the_same_row() {
    let at = |words: &[&str], x: i32, y: i32| {
        let mut l = line(words, y);
        for w in &mut l.words {
            w.rect.x += x;
        }
        l
    };
    // Lines between the label and the value in reading order, so only the
    // row rule could connect them.
    let filler = || line(&["Shipping", "and", "handling", "fees"], 300);
    let cvv = |layout: &TextLayout| {
        set()
            .scan_layout(layout, &ctx())
            .iter()
            .any(|d| d.detector == "card_cvv")
    };
    // Control: a short label on the same row works.
    let ok = TextLayout {
        lines: vec![at(&["CVV"], 0, 10), filler(), at(&["123"], 500, 10)],
    };
    assert!(cvv(&ok));
    // A sentence to the left is another column, not a label.
    let prose = TextLayout {
        lines: vec![
            at(&["Enter", "the", "three", "digit", "CVV"], 0, 10),
            filler(),
            at(&["123"], 500, 10),
        ],
    };
    assert!(!cvv(&prose));
    // A label on another row doesn't apply.
    let other_row = TextLayout {
        lines: vec![at(&["CVV"], 0, 10), filler(), at(&["123"], 500, 200)],
    };
    assert!(!cvv(&other_row));
    // Nor one far across the screen (> 50 line heights).
    let far = TextLayout {
        lines: vec![at(&["CVV"], 0, 10), filler(), at(&["123"], 1400, 10)],
    };
    assert!(!cvv(&far));
}

#[test]
fn empty_and_odd_input() {
    let s = set();
    assert!(s.scan("", &ctx()).is_empty());
    assert!(s.scan_layout(&TextLayout::default(), &ctx()).is_empty());
    // Pseudo-random text with multi-byte characters must never panic and
    // must only return char-boundary ranges.
    let alphabet: Vec<char> = "aZ09 .:-@/+=_\n\t#$éü日本語€£·—ghp_sk-AKIA()[]{}\"'"
        .chars()
        .collect();
    let mut seed = 0x2545_f491_u32;
    for _ in 0..200 {
        let mut text = String::new();
        for _ in 0..300 {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            text.push(alphabet[seed as usize % alphabet.len()]);
        }
        for d in paranoid().scan(&text, &ctx()) {
            assert!(text.is_char_boundary(d.range.start) && text.is_char_boundary(d.range.end));
        }
    }
}

#[test]
fn context_debug_hides_title() {
    let app = AppIdentity {
        exe: "code.exe".into(),
        title: "secret-project-name.env".into(),
        class: String::new(),
    };
    let c = TextContext {
        app: Some(&app),
        ..TextContext::default()
    };
    assert!(!format!("{c:?}").contains("secret-project"));
}

/// ~20k chars of mixed text: prose, code, logs, numbers, a few real hits.
fn mixed_text() -> String {
    let block = format!(
        "Meeting notes for the week: we will ship the new build on 2024-03-15 at 10:30.\n\
         Contact jane.citizen@example.com or call 0412 345 678 if anything breaks.\n\
         fn main() {{ let total = items.iter().map(|x| x.price * 1.1).sum::<f64>(); }}\n\
         [INFO] 2024-03-15T10:30:00Z GET /api/v1/users/12345 200 OK 15ms from 10.0.0.12\n\
         export API_KEY={key}\n\
         Version 1.2.3.4 released; see https://example.com/docs?page=2&sort=desc\n\
         Order #100234 shipped to 42 Wallaby Way, Sydney NSW 2000 on Tuesday.\n\
         The quick brown fox jumps over the lazy dog while the team reviews the plan.\n\
         Total: $1,234.56 (incl. GST) | Invoice 99812 | Ref ABC-123-XYZ\n",
        key = "q8Zr2LmX0vB7nK4tW9cD"
    );
    let mut text = String::new();
    while text.len() < 20_000 {
        text.push_str(&block);
    }
    text
}

#[test]
fn scanning_20k_chars_is_fast() {
    let s = set_with(|c| {
        c.personal_words = vec!["Jane Citizen".into(), "Wallaby".into()];
        c.never_hide = vec!["public@example.com".into()];
    });
    let text = mixed_text();
    // Warm up: build the lazily-compiled patterns and wordlist.
    let warm = s.scan(&text, &ctx());
    assert!(!warm.is_empty());
    // Best of several runs: other processes (parallel builds) only add time.
    let best = |input: &str| {
        (0..7)
            .map(|_| {
                let start = std::time::Instant::now();
                std::hint::black_box(s.scan(std::hint::black_box(input), &ctx()));
                start.elapsed()
            })
            .min()
            .unwrap_or_default()
    };
    let per_scan = best(&text);
    eprintln!("scan of {} bytes: {:?}", text.len(), per_scan);
    let limit = if cfg!(debug_assertions) {
        std::time::Duration::from_millis(2000)
    } else {
        std::time::Duration::from_millis(10)
    };
    assert!(per_scan < limit, "scan took {per_scan:?}");

    // Worst case for the seed detector: nothing but wordlist words, with a
    // non-word every few tokens so runs keep starting and failing.
    let soup: Vec<&str> = seed::bip39()
        .words
        .iter()
        .enumerate()
        .flat_map(|(i, w)| {
            if i % 5 == 4 {
                vec![*w, "xqzzvb"]
            } else {
                vec![*w]
            }
        })
        .collect();
    let soup = soup.join(" ");
    let soup_time = best(&soup);
    eprintln!("word soup of {} bytes: {:?}", soup.len(), soup_time);
    assert!(soup_time < limit * 2, "word soup took {soup_time:?}");
}

#[test]
fn neighbouring_text_is_context_only() {
    let text = "or visitor2@example.com today";
    let found = set().scan_between(
        "write to visitor1@example.com",
        text,
        "visitor3@example.com",
        &uia(),
    );
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(&text[found[0].range.clone()], "visitor2@example.com");
    assert_eq!(found[0].category, Category::Email);
    // No context: the same as a plain scan.
    assert_eq!(
        set().scan_between("", text, "", &uia()),
        set().scan(text, &uia())
    );
}

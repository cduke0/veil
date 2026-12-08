//! API keys and tokens, private keys, and printed passwords.
//!
//! Prefixed tokens (ghp_, sk_live_, AKIA...) are found with one regex each,
//! but only after a single Aho-Corasick pass over the text says one of their
//! literal prefixes (or context words) is present at all, so text without any
//! trigger costs one linear scan.
//!
//! OCR text gets a second, tolerant look at the token shapes OCR breaks most:
//! underscores read as spaces or dashes (`sk live ...`, `ghp ...`), `l`/`1`/`I`
//! swapped in fixed prefixes, and a character merged or split inside a
//! fixed-length body (`N7` read as `W`). Only prefixes specific enough to stay
//! unambiguous get this treatment, at a lower confidence.

use std::ops::Range;
use std::sync::OnceLock;

use aho_corasick::AhoCorasick;
use regex::Regex;

use crate::category::Category;

use super::TextOrigin;
use super::checksum::{base64_decode, entropy};
use super::context::Scan;

const T_GITHUB: u32 = 1 << 0;
const T_SK_DASH: u32 = 1 << 1;
const T_STRIPE: u32 = 1 << 2;
const T_AWS: u32 = 1 << 3;
const T_AWS_SECRET: u32 = 1 << 4;
const T_GOOGLE: u32 = 1 << 5;
const T_SLACK: u32 = 1 << 6;
const T_SENDGRID: u32 = 1 << 7;
const T_NPM: u32 = 1 << 8;
const T_JWT: u32 = 1 << 9;
const T_ASSIGN: u32 = 1 << 10;
const T_AUTH_HEADER: u32 = 1 << 11;
const T_PASSWORD: u32 = 1 << 12;
const T_URL: u32 = 1 << 13;
const T_PEM: u32 = 1 << 14;
const T_WEBHOOK: u32 = 1 << 15;
const T_FLAG: u32 = 1 << 16;
/// OCR-tolerant key shapes (only looked at for OCR text).
const T_OCR_KEY: u32 = 1 << 17;

/// Literal triggers, matched ASCII-case-insensitively.
const TRIGGERS: &[(&str, u32)] = &[
    ("ghp_", T_GITHUB),
    ("gho_", T_GITHUB),
    ("ghu_", T_GITHUB),
    ("ghs_", T_GITHUB),
    ("ghr_", T_GITHUB),
    ("github_pat_", T_GITHUB),
    ("sk-", T_SK_DASH),
    ("_live_", T_STRIPE),
    ("_test_", T_STRIPE),
    ("whsec_", T_STRIPE),
    ("akia", T_AWS),
    ("asia", T_AWS),
    ("agpa", T_AWS),
    ("aida", T_AWS),
    ("aroa", T_AWS),
    ("aipa", T_AWS),
    ("anpa", T_AWS),
    ("anva", T_AWS),
    ("abia", T_AWS),
    ("acca", T_AWS),
    ("a3t", T_AWS),
    ("aws", T_AWS_SECRET),
    ("secret_access", T_AWS_SECRET),
    ("secretaccess", T_AWS_SECRET),
    ("secret access", T_AWS_SECRET),
    ("aiza", T_GOOGLE),
    ("xox", T_SLACK),
    ("hooks.slack.com", T_SLACK),
    ("sg.", T_SENDGRID),
    ("npm_", T_NPM),
    ("eyj", T_JWT),
    ("secret", T_ASSIGN),
    ("token", T_ASSIGN),
    ("key", T_ASSIGN),
    ("auth", T_ASSIGN),
    ("credential", T_ASSIGN),
    ("salt", T_ASSIGN),
    ("cookie", T_ASSIGN),
    ("bearer", T_AUTH_HEADER),
    ("basic", T_AUTH_HEADER),
    ("pass", T_PASSWORD),
    ("pwd", T_PASSWORD),
    ("pw", T_PASSWORD),
    ("pin", T_PASSWORD),
    ("kennwort", T_PASSWORD),
    ("passwort", T_PASSWORD),
    ("contrase", T_PASSWORD),
    ("senha", T_PASSWORD),
    ("wachtwoord", T_PASSWORD),
    ("://", T_URL),
    ("private", T_PEM),
    ("putty-user-key", T_PEM),
    ("age-secret-key", T_PEM),
    ("/webhooks/", T_WEBHOOK),
    ("--", T_FLAG),
    ("prlvate", T_PEM),
    ("pr1vate", T_PEM),
    ("live", T_OCR_KEY),
    ("1ive", T_OCR_KEY),
    ("iive", T_OCR_KEY),
    ("tive", T_OCR_KEY),
    ("test", T_OCR_KEY),
    ("ghp", T_OCR_KEY),
    ("gho", T_OCR_KEY),
    ("ghu", T_OCR_KEY),
    ("ghs", T_OCR_KEY),
    ("ghr", T_OCR_KEY),
    ("github", T_OCR_KEY),
    ("ak1a", T_OCR_KEY),
    ("akla", T_OCR_KEY),
    ("alza", T_OCR_KEY),
    ("a1za", T_OCR_KEY),
    ("npm", T_OCR_KEY),
];

struct Patterns {
    triggers: AhoCorasick,
    discord_token: Regex,
    discord_webhook: Regex,
    github: Regex,
    openai: Regex,
    anthropic: Regex,
    stripe: Regex,
    aws_access: Regex,
    aws_secret: Regex,
    google: Regex,
    slack_token: Regex,
    slack_webhook: Regex,
    twilio: Regex,
    sendgrid: Regex,
    npm: Regex,
    jwt: Regex,
    assignment: Regex,
    auth_header: Regex,
    cli_flag: Regex,
    password: Regex,
    url_credentials: Regex,
    pem_begin: Regex,
    pem_end: Regex,
    putty: Regex,
    age: Regex,
    ocr_stripe: Regex,
    ocr_github: Regex,
    ocr_github_pat: Regex,
    ocr_aws: Regex,
    ocr_google: Regex,
    ocr_npm: Regex,
}

fn re(pattern: &str) -> Regex {
    // Built-in constant patterns; `all_patterns_compile` covers every one.
    Regex::new(pattern).expect("built-in detector pattern")
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        triggers: AhoCorasick::builder()
            .ascii_case_insensitive(true)
            .build(TRIGGERS.iter().map(|(t, _)| *t))
            .expect("built-in trigger list"),
        discord_token: re(
            r"[MNO][A-Za-z0-9_\-]{23,27}\.[A-Za-z0-9_\-]{6}\.[A-Za-z0-9_\-]{27,40}|mfa\.[A-Za-z0-9_\-]{80,90}",
        ),
        discord_webhook: re(
            r"https?://(?:(?:ptb|canary)\.)?discord(?:app)?\.com/api(?:/v[0-9]+)?/webhooks/[0-9]{17,20}/[A-Za-z0-9_\-]{60,70}",
        ),
        github: re(
            r"(?:ghp|gho|ghu|ghs|ghr)_[A-Za-z0-9]{36,40}|github_pat_[A-Za-z0-9]{20,24}_[A-Za-z0-9]{55,64}",
        ),
        openai: re(r"sk-[A-Za-z0-9_\-]{20,250}"),
        anthropic: re(r"sk-ant-[A-Za-z0-9_\-]{32,250}"),
        stripe: re(r"(?:sk|rk|pk)_(?:live|test)_[A-Za-z0-9]{10,120}|whsec_[A-Za-z0-9]{20,64}"),
        aws_access: re(
            r"(?:A3T[A-Z0-9]|AKIA|ASIA|AGPA|AIDA|AROA|AIPA|ANPA|ANVA|ABIA|ACCA)[A-Z2-7]{16}",
        ),
        aws_secret: re(r"[A-Za-z0-9/+]{40}"),
        google: re(r"AIza[0-9A-Za-z_\-]{35}"),
        slack_token: re(r"xox[abposre]-[A-Za-z0-9\-]{10,250}"),
        slack_webhook: re(
            r"https://hooks\.slack\.com/(?:services|workflows|triggers)/[A-Za-z0-9_/\-]{20,120}",
        ),
        twilio: re(r"(?:SK|AC)[0-9a-f]{32}"),
        sendgrid: re(r"SG\.[A-Za-z0-9_\-]{22}\.[A-Za-z0-9_\-]{43}"),
        npm: re(r"npm_[A-Za-z0-9]{36}"),
        jwt: re(r"eyJ[A-Za-z0-9_\-]{10,}\.eyJ[A-Za-z0-9_\-]{10,}\.[A-Za-z0-9_\-]*"),
        assignment: re(concat!(
            r#"(?i)([a-z0-9_.\-]*(?:secret|token|api[_.\-]?key|apikey|access[_.\-]?key|auth[_.\-]?key|private[_.\-]?key|"#,
            r#"client[_.\-]?secret|credentials?|session[_.\-]?key|signing[_.\-]?key|encryption[_.\-]?key|master[_.\-]?key|"#,
            r#"salt|cookie|auth)[a-z0-9_.\-]*)["']?[ \t]*(?::=|=>|=|:)[ \t]*["'`]?([^\s"'`,;]{8,512})"#
        )),
        auth_header: re(r"(?i)(bearer|basic)[ \t]+([A-Za-z0-9._~+/\-]{12,}=*)"),
        cli_flag: re(concat!(
            r#"(?i)(?:^|[\s"'])--?(password|passwd|pass|pwd|token|api-key|apikey|api_key|secret|client-secret|"#,
            r#"auth-token|access-token)(?:=|[ \t]+)["']?([^\s"']{4,256})"#
        )),
        password: re(concat!(
            r#"(?i)(?:^|[^a-z0-9_\-])((?:[a-z0-9]+[_\-.])*(?:password|passwd|passwort|passphrase|passcode|pass|pwd|pw|pin|"#,
            r#"kennwort|mot de passe|contraseña|contrasena|senha|wachtwoord|lösenord))["']?[ \t]*(?::=|=>|=|:|：)[ \t]*"#,
            r#"["'`]?([^\s"'`]{3,256})"#
        )),
        url_credentials: re(
            r"[A-Za-z][A-Za-z0-9+.\-]{1,15}://([^\s:/@?#]{1,128}):([^\s/@?#]{1,256})@[A-Za-z0-9\[]",
        ),
        // OCR mangles the dashes around PEM armor: drops some or all of
        // them, or reads them as em/en dashes, tildes or underscores.
        // Groups: 1 leading dashes, 2 label, 3 trailing dashes.
        pem_begin: re(concat!(
            r"([\-\x{2010}-\x{2015}~=_]{1,12}[ ]?)?(?-u:\b)BEG[I1l]N[ ]+",
            r"([A-Z0-9 ]{0,40}?PR[I1l]VATE[ ]+[KR][E3][YV](?:[ ]+BLOCK)?)(?-u:\b)",
            r"([ ]?[\-\x{2010}-\x{2015}~=_]{1,12})?",
        )),
        pem_end: re(concat!(
            r"(?:[\-\x{2010}-\x{2015}~=_]{1,12}[ ]?)?(?-u:\b)END[ ]+",
            r"([A-Z0-9 ]{0,40}?)PR[I1l]VATE[ ]+[KR][E3][YV](?:[ ]+BLOCK)?(?-u:\b)",
            r"(?:[ ]?[\-\x{2010}-\x{2015}~=_]{1,12})?",
        )),
        putty: re(r"PuTTY-User-Key-File-[0-9]+:"),
        age: re(r"AGE-SECRET-KEY-1[0-9A-Z]{58}"),
        // OCR: underscores read as spaces or dashes (or dropped), and `l`
        // read as `1`, `I` or `t`. Groups: 1 mode, 2 body.
        ocr_stripe: re(concat!(
            r"(?:sk|rk|pk|5k)[ _\-\x{2010}-\x{2015}]{0,2}((?:[l1I|t]ive|l1ve|test|tesl|t3st))",
            r"[ _\-\x{2010}-\x{2015}]{0,2}([A-Za-z0-9]{10,120})",
        )),
        // A stray dash or two inside the body is a misread letter.
        ocr_github: re(r"gh[pousr][ _\-]{1,2}[A-Za-z0-9][A-Za-z0-9\-]{29,43}"),
        ocr_github_pat: re(
            r"github[ _\-]{1,2}pat[ _\-]{1,2}[A-Za-z0-9]{20,24}[ _\-]{0,2}[A-Za-z0-9]{55,64}",
        ),
        // AWS key ids are 20 characters; OCR may merge two ("N7" -> "W") or
        // split one, and read I as l or 1 (and K as k).
        ocr_aws: re(r"(?:A[Kk][Il1|]A|ASIA|A5IA)[A-Z0-9l|]{15,17}"),
        ocr_google: re(r"A[Il1|]za[0-9A-Za-z_\-]{33,37}"),
        ocr_npm: re(r"npm[ _\-]{1,2}[A-Za-z0-9]{34,38}"),
    })
}

/// Is `r` a whole token: not glued to letters, digits or any of `extra`?
fn bounded(s: &Scan<'_>, r: &Range<usize>, extra: &[u8]) -> bool {
    let free = |b: Option<u8>| b.is_none_or(|b| !(b.is_ascii_alphanumeric() || extra.contains(&b)));
    free(s.before(r.start)) && free(s.at(r.end))
}

pub(crate) fn scan(s: &mut Scan<'_>) {
    let p = patterns();
    let mut flags = 0u32;
    for m in p.triggers.find_overlapping_iter(s.text) {
        flags |= TRIGGERS[m.pattern().as_usize()].1;
    }
    let text = s.text;

    if text.contains('.') {
        for m in p.discord_token.find_iter(text) {
            let r = m.range();
            if !bounded(s, &r, b"_-.") {
                continue;
            }
            let token = m.as_str();
            let conf = if token.starts_with("mfa.") {
                0.95
            } else {
                // The first segment is the base64 user id: a decimal snowflake.
                let id = token.split('.').next().unwrap_or("");
                match base64_decode(id.as_bytes()) {
                    Some(d) if (17..=20).contains(&d.len()) && d.iter().all(u8::is_ascii_digit) => {
                        0.97
                    }
                    _ => 0.8,
                }
            };
            s.push(r, Category::ApiKey, conf, "discord_token");
        }
    }
    if flags & T_WEBHOOK != 0 {
        for m in p.discord_webhook.find_iter(text) {
            s.push(m.range(), Category::ApiKey, 0.97, "discord_webhook");
        }
    }
    if flags & T_GITHUB != 0 {
        simple(s, &p.github, b"_", 0.97, "github_token");
    }
    if flags & T_SK_DASH != 0 {
        for m in p.anthropic.find_iter(text) {
            let r = m.range();
            if bounded(s, &r, b"_-") {
                s.push(r, Category::ApiKey, 0.97, "anthropic_key");
            }
        }
        for m in p.openai.find_iter(text) {
            let r = m.range();
            let token = m.as_str();
            if token.starts_with("sk-ant-") || !bounded(s, &r, b"_-") {
                continue;
            }
            let body = token.as_bytes();
            let has_digit = body[3..].iter().any(u8::is_ascii_digit);
            let has_alpha = body[3..].iter().any(u8::is_ascii_alphabetic);
            if !has_digit || !has_alpha || entropy(&body[3..]) < 3.0 {
                continue;
            }
            let conf = if token.contains("T3BlbkFJ") {
                0.97
            } else if ["sk-proj-", "sk-svcacct-", "sk-admin-"]
                .iter()
                .any(|pre| token.starts_with(pre))
            {
                0.95
            } else {
                0.85
            };
            s.push(r, Category::ApiKey, conf, "openai_key");
        }
    }
    if flags & T_STRIPE != 0 {
        for m in p.stripe.find_iter(text) {
            let r = m.range();
            if !bounded(s, &r, b"_") {
                continue;
            }
            let t = m.as_str();
            let conf = if t.starts_with("sk_live_") || t.starts_with("rk_live_") {
                0.98
            } else if t.starts_with("whsec_") {
                0.95
            } else if t.starts_with("sk_test_") || t.starts_with("rk_test_") {
                0.88
            } else if t.starts_with("pk_live_") {
                0.7
            } else {
                // Publishable test keys are meant to be public.
                0.4
            };
            s.push(r, Category::ApiKey, conf, "stripe_key");
        }
    }
    let mut aws_keys: Vec<usize> = Vec::new();
    if flags & T_AWS != 0 {
        for m in p.aws_access.find_iter(text) {
            let r = m.range();
            if !bounded(s, &r, b"") {
                continue;
            }
            let t = m.as_str();
            let conf = if t.starts_with("AKIA") || t.starts_with("ASIA") {
                0.95
            } else {
                0.75
            };
            aws_keys.push(r.end);
            s.push(r, Category::ApiKey, conf, "aws_access_key");
        }
    }
    if flags & (T_AWS | T_AWS_SECRET) != 0 {
        const AWS_LABELS: &[&str] = &[
            "aws_secret_access_key",
            "secret_access_key",
            "secretaccesskey",
            "aws_secret",
            "aws secret",
            "secret access key",
            "secret key",
        ];
        for m in p.aws_secret.find_iter(text) {
            let r = m.range();
            if !bounded(s, &r, b"/+=") {
                continue;
            }
            let b = m.as_str().as_bytes();
            let upper = b.iter().any(u8::is_ascii_uppercase);
            let lower = b.iter().any(u8::is_ascii_lowercase);
            let other = b
                .iter()
                .any(|c| c.is_ascii_digit() || *c == b'/' || *c == b'+');
            if !(upper && lower && other) || entropy(b) < 4.0 {
                continue;
            }
            let near_key = aws_keys
                .iter()
                .any(|&end| end <= r.start && r.start - end < 200);
            if near_key || s.label_before(r.start, 100, AWS_LABELS) {
                s.push(r, Category::ApiKey, 0.9, "aws_secret");
            }
        }
    }
    if flags & T_GOOGLE != 0 {
        simple(s, &p.google, b"_-", 0.95, "google_api_key");
    }
    if flags & T_SLACK != 0 {
        for m in p.slack_token.find_iter(text) {
            let r = m.range();
            if bounded(s, &r, b"-") && m.as_str().bytes().any(|b| b.is_ascii_digit()) {
                s.push(r, Category::ApiKey, 0.95, "slack_token");
            }
        }
        for m in p.slack_webhook.find_iter(text) {
            s.push(m.range(), Category::ApiKey, 0.95, "slack_webhook");
        }
    }
    for m in p.twilio.find_iter(text) {
        let r = m.range();
        if bounded(s, &r, b"") {
            // SK... is an API key sid; AC... is the account sid (an identifier).
            let conf = if m.as_str().starts_with("SK") {
                0.85
            } else {
                0.6
            };
            s.push(r, Category::ApiKey, conf, "twilio");
        }
    }
    if flags & T_SENDGRID != 0 {
        simple(s, &p.sendgrid, b"_-", 0.97, "sendgrid");
    }
    if flags & T_NPM != 0 {
        simple(s, &p.npm, b"_", 0.95, "npm_token");
    }
    if flags & T_JWT != 0 {
        for m in p.jwt.find_iter(text) {
            let r = m.range();
            if !bounded(s, &r, b"_-.") {
                continue;
            }
            let mut parts = m.as_str().split('.');
            let header = parts.next().and_then(|h| base64_decode(h.as_bytes()));
            let signed = parts.nth(1).is_some_and(|sig| sig.len() >= 10);
            let mut conf = match header {
                Some(h) if h.windows(5).any(|w| w == b"\"alg\"") => 0.92,
                _ => 0.8,
            };
            if !signed {
                conf -= 0.15;
            }
            s.push(r, Category::ApiKey, conf, "jwt");
        }
    }
    if flags & T_ASSIGN != 0 {
        assignments(s, &p.assignment);
    }
    if flags & T_AUTH_HEADER != 0 {
        for caps in p.auth_header.captures_iter(text) {
            let (Some(kind), Some(value)) = (caps.get(1), caps.get(2)) else {
                continue;
            };
            if s.before(kind.start())
                .is_some_and(|b| b.is_ascii_alphanumeric())
            {
                continue;
            }
            let v = value.as_str().as_bytes();
            let mixed = v.iter().any(u8::is_ascii_digit)
                || (v.iter().any(u8::is_ascii_uppercase) && v.iter().any(u8::is_ascii_lowercase));
            if !mixed || entropy(v) < 3.0 || is_placeholder(value.as_str()) {
                continue;
            }
            let basic = kind.as_str().eq_ignore_ascii_case("basic");
            let conf = if basic {
                // Basic credentials decode to "user:password".
                match base64_decode(v) {
                    Some(d) if d.contains(&b':') => 0.9,
                    _ => 0.7,
                }
            } else {
                0.88
            };
            s.push(value.range(), Category::ApiKey, conf, "auth_header");
        }
    }
    if flags & (T_FLAG | T_PASSWORD | T_ASSIGN) != 0 {
        for caps in p.cli_flag.captures_iter(text) {
            let (Some(flag), Some(value)) = (caps.get(1), caps.get(2)) else {
                continue;
            };
            let v = trim_value(value.as_str());
            if v.starts_with('-') || is_placeholder(v) {
                continue;
            }
            let range = value.start()..value.start() + v.len();
            let f = flag.as_str().to_ascii_lowercase();
            let code_bonus = if s.code_like { 0.1 } else { 0.0 };
            if f.starts_with("pass") || f == "pwd" {
                s.push(
                    range,
                    Category::Password,
                    0.8 + code_bonus,
                    "password_assignment",
                );
            } else if let Some(c) = secret_value_confidence(v) {
                s.push(
                    range,
                    Category::ApiKey,
                    c + code_bonus,
                    "generic_secret_assignment",
                );
            }
        }
    }
    if flags & T_PASSWORD != 0 {
        passwords(s, &p.password);
    }
    if flags & T_URL != 0 {
        for caps in p.url_credentials.captures_iter(text) {
            let Some(pass) = caps.get(2) else { continue };
            let v = pass.as_str();
            if is_placeholder(v) || v.bytes().all(|b| b == b'*') {
                continue;
            }
            s.push(pass.range(), Category::Password, 0.9, "url_credentials");
        }
    }
    if flags & T_PEM != 0 {
        private_keys(s, p);
    }
    if flags & (T_OCR_KEY | T_GITHUB | T_STRIPE | T_AWS | T_GOOGLE | T_NPM) != 0
        && s.origin == TextOrigin::Ocr
    {
        ocr_keys(s, p);
    }
}

/// API keys as OCR tends to return them (see module docs). Lower confidence
/// than the exact shapes; where both match, the detections merge.
fn ocr_keys(s: &mut Scan<'_>, p: &Patterns) {
    let text = s.text;
    let mut found: Vec<(Range<usize>, f32, &'static str)> = Vec::new();
    for caps in p.ocr_stripe.captures_iter(text) {
        let (Some(all), Some(mode), Some(body)) = (caps.get(0), caps.get(1), caps.get(2)) else {
            continue;
        };
        let r = all.range();
        // As long as the real thing (`sk_live_` + 10), so a short word glued
        // to a prefix in prose doesn't qualify.
        if !bounded(s, &r, b"_") || all.as_str().len() < 18 {
            continue;
        }
        let b = body.as_str().as_bytes();
        // Real bodies are mixed case or contain digits; plain words aren't.
        if !b
            .iter()
            .any(|c| c.is_ascii_uppercase() || c.is_ascii_digit())
        {
            continue;
        }
        let publishable = all.as_str().starts_with('p');
        let live = mode.as_str().ends_with("ive") || mode.as_str() == "l1ve";
        let conf = match (publishable, live) {
            (false, true) => 0.9,
            (false, false) => 0.8,
            (true, true) => 0.65,
            // Publishable test keys are meant to be public.
            (true, false) => 0.4,
        };
        found.push((r, conf, "stripe_key"));
    }
    for re in [&p.ocr_github, &p.ocr_github_pat] {
        for m in re.find_iter(text) {
            let r = m.range();
            let body_dashes = m.as_str().get(5..).map_or(0, |b| b.matches('-').count());
            if bounded(s, &r, b"_-") && body_dashes <= 2 {
                found.push((r, 0.9, "github_token"));
            }
        }
    }
    for m in p.ocr_aws.find_iter(text) {
        let r = m.range();
        // Mostly upper case, like the real alphabet.
        let lower = m.as_str().bytes().filter(u8::is_ascii_lowercase).count();
        if bounded(s, &r, b"") && lower <= 2 {
            found.push((r, 0.85, "aws_access_key"));
        }
    }
    for m in p.ocr_google.find_iter(text) {
        let r = m.range();
        if bounded(s, &r, b"_-") {
            found.push((r, 0.85, "google_api_key"));
        }
    }
    for m in p.ocr_npm.find_iter(text) {
        let r = m.range();
        if bounded(s, &r, b"_") {
            found.push((r, 0.85, "npm_token"));
        }
    }
    for (r, conf, id) in found {
        s.push(r, Category::ApiKey, conf, id);
    }
}

fn simple(s: &mut Scan<'_>, re: &Regex, extra: &[u8], conf: f32, id: &'static str) {
    let text = s.text;
    for m in re.find_iter(text) {
        let r = m.range();
        if bounded(s, &r, extra) {
            s.push(r, Category::ApiKey, conf, id);
        }
    }
}

fn trim_value(v: &str) -> &str {
    v.trim_end_matches(['.', ',', ';', ')', ']', '}', '\'', '"', '`', '>'])
}

/// Values that are obviously not real secrets: placeholders, variable
/// references, masks.
pub(crate) fn is_placeholder(v: &str) -> bool {
    let l = v.to_ascii_lowercase();
    const WORDS: &[&str] = &[
        "example",
        "placeholder",
        "changeme",
        "change_me",
        "change-me",
        "your_",
        "your-",
        "yourkey",
        "yourtoken",
        "xxxx",
        "****",
        "....",
        "redacted",
        "dummy",
        "sample",
        "<",
        ">",
        "{{",
        "todo",
        "fixme",
        "insert",
        "replace",
        "_here",
        "not_set",
        "notset",
        "undefined",
    ];
    const REFS: &[&str] = &[
        "$",
        "%",
        "{",
        "process.env",
        "os.environ",
        "env.",
        "env(",
        "getenv",
        "secrets.",
        "vault:",
        "ref+",
        "import.meta",
        "config.",
        "settings.",
        "self.",
        "this.",
        "@",
        "http://",
        "https://",
        "file:",
        "/",
        "./",
        "~/",
    ];
    if WORDS.iter().any(|w| l.contains(w)) || REFS.iter().any(|r| l.starts_with(r)) {
        return true;
    }
    let first = v.as_bytes().first().copied();
    v.bytes().all(|b| Some(b) == first)
}

/// Confidence that an assigned value is a real secret, from its shape.
fn secret_value_confidence(v: &str) -> Option<f32> {
    let b = v.as_bytes();
    if b.len() < 8 || is_placeholder(v) || v.contains('(') {
        return None;
    }
    // Identifiers and plain words (`token: accessTokenFromStore`).
    let wordish = b
        .iter()
        .all(|c| c.is_ascii_alphabetic() || matches!(c, b'_' | b'.' | b'-'));
    if wordish && b.len() < 24 {
        return None;
    }
    if matches!(
        l_ascii(v).as_str(),
        "true" | "false" | "null" | "none" | "undefined" | "required" | "optional" | "string"
    ) {
        return None;
    }
    let h = entropy(b);
    if h < 2.5 {
        return None;
    }
    let mut conf: f32 = 0.55;
    if h >= 3.5 {
        conf += 0.15;
    }
    if b.len() >= 20 {
        conf += 0.1;
    }
    Some(conf)
}

fn l_ascii(v: &str) -> String {
    v.to_ascii_lowercase()
}

/// Key name endings that describe a secret rather than hold one.
const NON_SECRET_KEY_ENDINGS: &[&str] = &[
    "file",
    "path",
    "url",
    "uri",
    "name",
    "id",
    "type",
    "length",
    "len",
    "size",
    "ttl",
    "expiry",
    "expires",
    "expiration",
    "header",
    "field",
    "env",
    "var",
    "endpoint",
    "count",
    "limit",
    "timeout",
    "mode",
    "enabled",
    "prefix",
    "format",
    "version",
    "algorithm",
    "alg",
    "policy",
    "store",
    "location",
    "dir",
    "host",
    "port",
    "provider",
    "required",
    "label",
    "hint",
];

fn assignments(s: &mut Scan<'_>, re: &Regex) {
    let text = s.text;
    for caps in re.captures_iter(text) {
        let (Some(key), Some(value)) = (caps.get(1), caps.get(2)) else {
            continue;
        };
        let k = key.as_str().to_ascii_lowercase();
        let k_trim = k.trim_end_matches(['_', '-', '.']);
        if NON_SECRET_KEY_ENDINGS.iter().any(|e| k_trim.ends_with(e)) {
            continue;
        }
        // "author", "oauth_provider"... only count "auth" as a whole part.
        let auth_only = !["secret", "token", "key", "credential", "salt", "cookie"]
            .iter()
            .any(|w| k.contains(w));
        if auth_only {
            let parts: Vec<&str> = k.split(['_', '-', '.']).collect();
            if !parts.iter().any(|p| *p == "auth" || *p == "oauth") {
                continue;
            }
        }
        let v = trim_value(value.as_str());
        let Some(mut conf) = secret_value_confidence(v) else {
            continue;
        };
        if ["secret", "private", "api_key", "apikey", "api-key", "token"]
            .iter()
            .any(|w| k.contains(w))
        {
            conf += 0.05;
        }
        if s.code_like {
            conf += 0.1;
        }
        let start = value.start();
        s.push(
            start..start + v.len(),
            Category::ApiKey,
            conf.min(0.95),
            "generic_secret_assignment",
        );
    }
}

/// UI words that commonly follow "Password:" without being a password.
const PASSWORD_UI_WORDS: &[&str] = &[
    "required",
    "forgot",
    "forgotten",
    "incorrect",
    "invalid",
    "reset",
    "change",
    "changed",
    "show",
    "hide",
    "strength",
    "must",
    "should",
    "confirm",
    "enter",
    "new",
    "old",
    "current",
    "generate",
    "generated",
    "manager",
    "protected",
    "expired",
    "updated",
    "saved",
    "hint",
    "field",
    "none",
    "null",
    "true",
    "false",
    "optional",
    "weak",
    "strong",
    "medium",
    "good",
    "fair",
    "login",
    "sign",
    "characters",
    "match",
    "matches",
    "mismatch",
    "the",
    "your",
    "you",
    "and",
    "for",
    "not",
    "set",
    "unset",
    "string",
    "str",
    "text",
    "type",
    "hidden",
    "masked",
    "enabled",
    "disabled",
    "yes",
    "no",
    "off",
    "on",
    "see",
    "use",
    "same",
    // Form rows ("Password ...... Last changed 3 days ago") get their label
    // as context, so the words a settings page shows there matter too.
    "last",
    "never",
    "edit",
    "view",
    "reveal",
    "copy",
    "manage",
    "add",
    "remove",
    "update",
    "stored",
    "encrypted",
    "unknown",
    "empty",
    "blank",
    "default",
    "auto",
    "automatic",
    "click",
    "tap",
    "options",
    "settings",
];

fn passwords(s: &mut Scan<'_>, re: &Regex) {
    let text = s.text;
    for caps in re.captures_iter(text) {
        let (Some(key), Some(value)) = (caps.get(1), caps.get(2)) else {
            continue;
        };
        let k = key.as_str().to_ascii_lowercase();
        let v = trim_value(value.as_str());
        if v.is_empty() || is_placeholder(v) || v.contains('(') {
            continue;
        }
        let vb = v.as_bytes();
        // Masked values ("••••••", "******") are already hidden.
        if !vb.iter().any(u8::is_ascii_alphanumeric) {
            continue;
        }
        if PASSWORD_UI_WORDS.contains(&v.to_ascii_lowercase().as_str()) {
            continue;
        }
        let is_pin =
            k == "pin" || k.ends_with("_pin") || k.ends_with("-pin") || k.ends_with(".pin");
        if is_pin && (!(4..=12).contains(&vb.len()) || !vb.iter().all(u8::is_ascii_digit)) {
            continue;
        }
        let strong = vb.iter().any(|b| !b.is_ascii_alphabetic())
            || (vb.iter().any(u8::is_ascii_uppercase) && vb.iter().any(u8::is_ascii_lowercase));
        let mut conf: f32 = if strong { 0.9 } else { 0.65 };
        if s.code_like {
            conf += 0.05;
        }
        let start = value.start();
        s.push(
            start..start + v.len(),
            Category::Password,
            conf,
            "password_assignment",
        );
    }
}

/// Dashes that really are PEM armor: two or more (OCR may read the five
/// hyphens as an em dash plus a hyphen, so count characters, not bytes).
fn armor(m: Option<regex::Match<'_>>) -> bool {
    m.is_some_and(|m| m.as_str().trim().chars().count() >= 2)
}

fn private_keys(s: &mut Scan<'_>, p: &Patterns) {
    let text = s.text;
    let mut covered: Vec<Range<usize>> = Vec::new();
    for caps in p.pem_begin.captures_iter(text) {
        let (Some(all), Some(label)) = (caps.get(0), caps.get(2)) else {
            continue;
        };
        let id = if label.as_str().contains("OPENSSH") {
            "openssh_private_key"
        } else {
            "pem_private_key"
        };
        // Full armor on both sides, as printed; anything less is OCR damage.
        let exact = armor(caps.get(1)) && armor(caps.get(3));
        let dashed = caps.get(1).is_some() || caps.get(3).is_some();
        let rest = &text[all.end()..];
        let limit = rest.len().min(64 * 1024);
        let (end, conf) = match p.pem_end.find(&rest[..floor_boundary(rest, limit)]) {
            Some(m) => (all.end() + m.end(), if exact { 0.99 } else { 0.97 }),
            // Footer not visible (scrolled, cut off or unreadable): cover the
            // body we can see.
            None => {
                let (end, body) = extend_key_body(text, all.end(), &[], false);
                let conf = match (exact, dashed, body) {
                    (true, _, _) => 0.95,
                    (false, _, true) => 0.9,
                    // Some armor left and nothing readable after it.
                    (false, true, false) => 0.8,
                    // Only the words, no armor and no key: could be documentation.
                    (false, false, false) => 0.55,
                };
                (end, conf)
            }
        };
        covered.push(all.start()..end);
        s.push(all.start()..end, Category::PrivateKey, conf, id);
    }
    // A footer whose header OCR couldn't read: cover the key body above it.
    for caps in p.pem_end.captures_iter(text) {
        let Some(all) = caps.get(0) else { continue };
        if covered.iter().any(|r| r.contains(&all.start())) {
            continue;
        }
        let Some(start) = key_body_above(text, all.start()) else {
            continue;
        };
        let id = if caps.get(1).is_some_and(|l| l.as_str().contains("OPENSSH")) {
            "openssh_private_key"
        } else {
            "pem_private_key"
        };
        s.push(start..all.end(), Category::PrivateKey, 0.9, id);
    }
    for m in p.putty.find_iter(text) {
        let (end, _) = extend_key_body(
            text,
            m.end(),
            &[
                "Encryption:",
                "Comment:",
                "Public-Lines:",
                "Private-Lines:",
                "Key-Derivation:",
                "Argon2-Memory:",
                "Argon2-Passes:",
                "Argon2-Parallelism:",
                "Argon2-Salt:",
                "Private-MAC:",
                "Private-Hash:",
            ],
            true,
        );
        s.push(m.start()..end, Category::PrivateKey, 0.97, "putty_key");
    }
    for m in p.age.find_iter(text) {
        s.push(m.range(), Category::PrivateKey, 0.98, "age_secret_key");
    }
}

/// Start of the key body right above a PEM footer at `footer` (lines of key
/// material, a short misread line among them, and a garbled header line
/// still mentioning BEGIN or PRIVATE), or `None` if there is none.
fn key_body_above(text: &str, footer: usize) -> Option<usize> {
    let before = &text[..footer];
    // Lines above the footer's line, nearest first, with their start offsets.
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    if !before[line_start..].trim().is_empty() {
        return None; // the footer isn't at the start of its line
    }
    let mut start = None;
    let mut end = line_start;
    let mut junk = 0;
    for _ in 0..400 {
        if end == 0 {
            break;
        }
        let prev_end = end - 1; // the '\n' ending the previous line
        let prev_start = text[..prev_end].rfind('\n').map_or(0, |i| i + 1);
        let line = &text[prev_start..prev_end];
        let t = line.trim();
        if looks_like_key_body(t) {
            start = Some(prev_start + line.len() - line.trim_start().len());
            junk = 0;
        } else if start.is_some() && (t.contains("BEG") || t.contains("PRIV")) {
            return Some(prev_start + line.len() - line.trim_start().len());
        } else if start.is_some() && t.chars().count() <= 12 && junk == 0 && !t.is_empty() {
            junk += 1;
        } else {
            break;
        }
        end = prev_start;
    }
    start
}

/// A line of base64 key material, allowing for a few OCR misreads (a stray
/// symbol, a space inside a long run).
fn looks_like_key_body(t: &str) -> bool {
    let mut good = 0usize;
    let mut bad = 0usize;
    for c in t.chars() {
        if c.is_ascii_alphanumeric() || matches!(c, '+' | '/' | '=') {
            good += 1;
        } else if c != ' ' {
            bad += 1;
        }
    }
    // OCR may split a base64 run, but into long pieces; short words with
    // spaces between them are prose.
    let pieces_long = t
        .split(' ')
        .filter(|p| !p.is_empty())
        .all(|p| p.len() >= 12);
    let one_piece = !t.contains(' ');
    let b = t.as_bytes();
    let keyish = b
        .iter()
        .any(|c| c.is_ascii_digit() || matches!(c, b'+' | b'/' | b'='))
        || (b.len() >= 16
            && b.iter().any(u8::is_ascii_uppercase)
            && b.iter().any(u8::is_ascii_lowercase));
    good >= 8 && bad * 10 <= good && (one_piece || pieces_long) && keyish
}

/// Largest char boundary <= `i`.
fn floor_boundary(s: &str, mut i: usize) -> usize {
    while i > 0 && !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// Extend a key match over the following lines that look like key material
/// (base64 lines, PEM/PuTTY header lines). Returns the end byte offset.
///
/// `header_rest`: the rest of the first line belongs to the key too (PuTTY's
/// "PuTTY-User-Key-File-3: ssh-ed25519"); for PEM armor it's just text.
/// Returns the end offset and whether any key line was found after the first.
fn extend_key_body(text: &str, from: usize, headers: &[&str], header_rest: bool) -> (usize, bool) {
    let is_header = |t: &str| {
        headers.iter().any(|h| t.starts_with(h))
            || t.starts_with("Proc-Type:")
            || t.starts_with("DEK-Info:")
    };
    let lines: Vec<&str> = text[from..].split_inclusive('\n').take(400).collect();
    let mut end = from;
    let mut pos = from;
    let mut blank_run = 0;
    let mut found = false;
    for (n, line) in lines.iter().enumerate() {
        let t = line.trim();
        let lead = line.len() - line.trim_start().len();
        if n == 0 {
            if header_rest && !t.is_empty() {
                end = pos + lead + t.len();
            }
            pos += line.len();
            continue;
        }
        if t.is_empty() {
            blank_run += 1;
            if blank_run > 1 {
                break;
            }
        } else if is_header(t) || looks_like_key_body(t) {
            blank_run = 0;
            found = true;
            end = pos + lead + t.len();
            if t.starts_with("Private-MAC:") || t.starts_with("Private-Hash:") {
                break;
            }
        } else if t.chars().count() <= 12
            && lines
                .get(n + 1)
                .is_some_and(|next| looks_like_key_body(next.trim()))
        {
            // A short misread line inside the body (OCR junk): keep going.
        } else {
            break;
        }
        pos += line.len();
    }
    (end, found)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_patterns_compile() {
        let _ = patterns();
    }

    #[test]
    fn placeholders() {
        assert!(is_placeholder("${API_KEY}"));
        assert!(is_placeholder("<your-token>"));
        assert!(is_placeholder("process.env.TOKEN"));
        assert!(is_placeholder("xxxxxxxxxxxx"));
        assert!(is_placeholder("************"));
        assert!(!is_placeholder("q8Zr2LmX0vB7nK4t"));
    }

    #[test]
    fn value_confidence() {
        assert!(secret_value_confidence("q8Zr2LmX0vB7nK4tW9cD").unwrap() >= 0.8);
        assert!(secret_value_confidence("accessTokenFromStore").is_none());
        assert!(secret_value_confidence("getToken()").is_none());
        assert!(secret_value_confidence("abc").is_none());
    }
}

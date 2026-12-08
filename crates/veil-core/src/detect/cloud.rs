//! More cloud console and vendor keys (category `api_key`), on top of the
//! ones in `secrets`.
//!
//! Prefixed keys are a table: each rule has literal triggers, a pattern and a
//! confidence, and only runs when one Aho-Corasick pass over the text found
//! one of its triggers. Keys without a prefix (Cloudflare tokens, old Heroku
//! keys, new Mailgun keys) need the vendor's name next to them, and Google
//! service-account JSON is recognised by its fields.

use std::ops::Range;
use std::sync::OnceLock;

use aho_corasick::AhoCorasick;
use regex::Regex;

use crate::category::Category;

use super::checksum::entropy;
use super::context::Scan;

struct Rule {
    id: &'static str,
    /// Literals (matched ignoring ASCII case) that must appear for the
    /// pattern to run.
    triggers: &'static [&'static str],
    pattern: &'static str,
    conf: f32,
    /// Bytes besides letters and digits that may not touch the covered part.
    glue: &'static [u8],
    /// Capture group to cover (0: the whole match).
    group: usize,
}

const fn rule(
    id: &'static str,
    triggers: &'static [&'static str],
    pattern: &'static str,
    conf: f32,
    glue: &'static [u8],
) -> Rule {
    Rule {
        id,
        triggers,
        pattern,
        conf,
        glue,
        group: 0,
    }
}

const fn value(
    id: &'static str,
    triggers: &'static [&'static str],
    pattern: &'static str,
    conf: f32,
) -> Rule {
    Rule {
        id,
        triggers,
        pattern,
        conf,
        glue: b"",
        group: 1,
    }
}

const RULES: &[Rule] = &[
    // Azure: Entra ID client secrets, SAS signatures, storage and Service Bus keys.
    rule(
        "azure_client_secret",
        &["q~"],
        r"[A-Za-z0-9_~.\-]{3}[0-9]Q~[A-Za-z0-9_~.\-]{31,34}",
        0.9,
        b"_~.-",
    ),
    value(
        "azure_sas_token",
        &["sv="],
        r"sv=[0-9]{4}-[0-9]{2}-[0-9]{2}&[^\s<>]{0,400}?[?&]sig=([A-Za-z0-9%+/]{30,}(?:%3[Dd]|=){0,2})",
        0.9,
    ),
    value(
        "azure_storage_key",
        &["accountkey"],
        r#"(?i:accountkey)[ \t]*[=:][ \t]*["']?([A-Za-z0-9+/]{86}==)"#,
        0.95,
    ),
    value(
        "azure_storage_key",
        &["sharedaccesskey"],
        r#"(?i:sharedaccesskey)[ \t]*[=:][ \t]*["']?([A-Za-z0-9+/]{42,44}=)"#,
        0.95,
    ),
    // Google Cloud / Firebase.
    rule(
        "google_oauth",
        &["gocspx-"],
        r"GOCSPX-[A-Za-z0-9_\-]{28}",
        0.95,
        b"_-",
    ),
    rule(
        "google_oauth",
        &["ya29."],
        r"ya29\.[0-9A-Za-z_\-]{30,}",
        0.9,
        b"_-.",
    ),
    rule(
        "google_oauth",
        &["1//0"],
        r"1//0[0-9A-Za-z_\-]{40,}",
        0.85,
        b"_-/",
    ),
    rule(
        "firebase_fcm_key",
        &[":apa91b"],
        r"AAAA[A-Za-z0-9_\-]{7}:APA91b[A-Za-z0-9_\-]{120,160}",
        0.97,
        b"_-",
    ),
    // Supabase.
    rule("supabase_key", &["sbp_"], r"sbp_[a-f0-9]{40}", 0.95, b"_"),
    rule(
        "supabase_key",
        &["sb_secret_"],
        r"sb_secret_[A-Za-z0-9_\-]{20,80}",
        0.95,
        b"_-",
    ),
    // Mailgun (old format), DigitalOcean, Cloudflare Origin CA, Heroku.
    rule("mailgun_key", &["key-"], r"key-[0-9a-f]{32}", 0.85, b"_-"),
    rule(
        "digitalocean_token",
        &["_v1_"],
        r"do[opr]_v1_[a-f0-9]{64}",
        0.97,
        b"_",
    ),
    rule(
        "cloudflare_token",
        &["v1.0-"],
        r"v1\.0-[a-f0-9]{24}-[a-f0-9]{146}",
        0.95,
        b"-",
    ),
    rule(
        "heroku_key",
        &["hrku-"],
        r"HRKU-[A-Za-z0-9_\-]{60}",
        0.95,
        b"_-",
    ),
    // Developer platforms.
    rule(
        "gitlab_token",
        &[
            "glpat-", "glptt-", "gldt-", "glrt-", "glcbt-", "glimt-", "glsoat-", "glffct-",
            "gloas-", "glagent-",
        ],
        r"gl(?:pat|ptt|dt|rt|cbt|imt|soat|ffct|oas|agent)-[A-Za-z0-9_\-]{20,64}",
        0.95,
        b"_-",
    ),
    rule("huggingface_token", &["hf_"], r"hf_[A-Za-z]{34}", 0.9, b"_"),
    rule(
        "huggingface_token",
        &["api_org_"],
        r"api_org_[A-Za-z]{34}",
        0.9,
        b"_",
    ),
    rule(
        "shopify_token",
        &["shpat_", "shpss_", "shpca_", "shppa_"],
        r"shp(?:at|ss|ca|pa)_[a-fA-F0-9]{32}",
        0.97,
        b"_",
    ),
    rule(
        "pypi_token",
        &["pypi-ageichl"],
        r"pypi-AgEIcHlwaS5vcmc[A-Za-z0-9_\-]{50,}",
        0.97,
        b"_-",
    ),
    rule(
        "docker_token",
        &["dckr_pat_"],
        r"dckr_pat_[A-Za-z0-9_\-]{27}",
        0.95,
        b"_-",
    ),
    rule(
        "telegram_bot_token",
        &[":aa"],
        r"[0-9]{8,10}:AA[0-9A-Za-z_\-]{33}",
        0.9,
        b"_-:",
    ),
    rule(
        "databricks_token",
        &["dapi"],
        r"dapi[a-f0-9]{32}(?:-[0-9])?",
        0.9,
        b"_-",
    ),
    rule(
        "square_token",
        &["sq0atp-", "sq0csp-"],
        r"sq0(?:atp|csp)-[0-9A-Za-z_\-]{22,43}",
        0.95,
        b"_-",
    ),
    // FiveM server license keys (server.cfg).
    rule(
        "fivem_license_key",
        &["cfxk_"],
        r"cfxk_[A-Za-z0-9_]{20,64}",
        0.95,
        b"_",
    ),
    value(
        "fivem_license_key",
        &["sv_licensekey"],
        r#"(?i:sv_licensekey)[ \t]+["']?([A-Za-z0-9_]{16,64})"#,
        0.95,
    ),
    value(
        "fivem_license_key",
        &["steam_webapikey"],
        r#"(?i:steam_webapikey)[ \t]+["']?([0-9A-Fa-f]{32})"#,
        0.95,
    ),
    // The long tail: specific prefixes and lengths.
    rule(
        "vendor_token",
        &["lin_api_"],
        r"lin_api_[A-Za-z0-9]{40}",
        0.95,
        b"_",
    ),
    rule(
        "vendor_token",
        &["ntn_"],
        r"ntn_[A-Za-z0-9]{40,50}",
        0.9,
        b"_",
    ),
    rule(
        "vendor_token",
        &["pmak-"],
        r"PMAK-[a-f0-9]{24}-[a-f0-9]{34}",
        0.95,
        b"_-",
    ),
    rule(
        "vendor_token",
        &[
            "dp.pt.",
            "dp.st.",
            "dp.sa.",
            "dp.ct.",
            "dp.scim.",
            "dp.audit.",
        ],
        r"dp\.(?:pt|st|sa|ct|scim|audit)\.[A-Za-z0-9]{40,44}",
        0.95,
        b"_.",
    ),
    rule(
        "vendor_token",
        &["nrak-"],
        r"NRAK-[A-Z0-9]{27}",
        0.95,
        b"_-",
    ),
    rule(
        "vendor_token",
        &["glc_"],
        r"glc_[A-Za-z0-9+/]{32,400}={0,2}",
        0.9,
        b"_+/=",
    ),
    rule(
        "vendor_token",
        &["glsa_"],
        r"glsa_[A-Za-z0-9]{32}_[A-Fa-f0-9]{8}",
        0.95,
        b"_",
    ),
    rule(
        "vendor_token",
        &["sntrys_", "sntryu_"],
        r"sntry[su]_[A-Za-z0-9+/=_\-]{40,}",
        0.95,
        b"_-+/=",
    ),
    rule(
        "vendor_token",
        &["pscale_"],
        r"pscale_(?:tkn|pw|oauth)_[A-Za-z0-9_\-.]{32,64}",
        0.95,
        b"_-.",
    ),
    rule(
        "vendor_token",
        &["fo1_"],
        r"fo1_[A-Za-z0-9_\-]{43}",
        0.95,
        b"_-",
    ),
    rule(
        "vendor_token",
        &["gsk_"],
        r"gsk_[A-Za-z0-9]{52}",
        0.95,
        b"_",
    ),
    rule(
        "vendor_token",
        &["xai-"],
        r"xai-[A-Za-z0-9]{80}",
        0.95,
        b"_-",
    ),
    rule("vendor_token", &["r8_"], r"r8_[A-Za-z0-9]{37}", 0.9, b"_"),
    rule(
        "vendor_token",
        &["pplx-"],
        r"pplx-[A-Za-z0-9]{48}",
        0.95,
        b"_-",
    ),
    rule(
        "vendor_token",
        &["tskey-"],
        r"tskey-(?:api|auth|client|scim|webhook)-[A-Za-z0-9]{6,}-[A-Za-z0-9]{20,}",
        0.95,
        b"_-",
    ),
    rule(
        "vendor_token",
        &["atatt3"],
        r"ATATT3[A-Za-z0-9_\-=]{180,}",
        0.95,
        b"_-=",
    ),
    rule(
        "vendor_token",
        &["nfp_"],
        r"nfp_[A-Za-z0-9]{36}",
        0.95,
        b"_",
    ),
    rule(
        "vendor_token",
        &["sk.eyj"],
        r"sk\.eyJ[A-Za-z0-9_\-]{50,}\.[A-Za-z0-9_\-]{20,}",
        0.95,
        b"_-.",
    ),
    rule(
        "vendor_token",
        &["ltai"],
        r"LTAI[A-Za-z0-9]{20}",
        0.85,
        b"_",
    ),
    rule(
        "vendor_token",
        &[".atlasv1."],
        r"[A-Za-z0-9]{14}\.atlasv1\.[A-Za-z0-9_\-]{60,70}",
        0.95,
        b"_-.",
    ),
    rule(
        "vendor_token",
        &["hvs.", "hvb."],
        r"hv[sb]\.[A-Za-z0-9_\-]{90,}",
        0.95,
        b"_-.",
    ),
    rule("vendor_token", &["pul-"], r"pul-[a-f0-9]{40}", 0.95, b"_-"),
    rule("vendor_token", &["rnd_"], r"rnd_[A-Za-z0-9]{32}", 0.9, b"_"),
    rule("vendor_token", &["pnu_"], r"pnu_[A-Za-z0-9]{36}", 0.9, b"_"),
    rule(
        "vendor_token",
        &["cfpat-"],
        r"CFPAT-[A-Za-z0-9_\-]{43}",
        0.95,
        b"_-",
    ),
    rule(
        "vendor_token",
        &["figd_"],
        r"figd_[A-Za-z0-9_\-]{40}",
        0.95,
        b"_-",
    ),
    rule(
        "vendor_token",
        &["re_"],
        r"re_[A-Za-z0-9]{8}_[A-Za-z0-9]{24}",
        0.9,
        b"_",
    ),
    rule(
        "vendor_token",
        &["atbb"],
        r"ATBB[A-Za-z0-9_\-=.]{32,}",
        0.9,
        b"_-=.",
    ),
    rule(
        "vendor_token",
        &["-us"],
        r"[0-9a-f]{32}-us[0-9]{1,2}",
        0.85,
        b"_-",
    ),
];

/// Triggers for the label-based checks below (`LABELED` bit).
const LABEL_TRIGGERS: &[&str] = &[
    "cloudflare",
    "cf_api",
    "heroku",
    "mailgun",
    "service_account",
    "gserviceaccount",
];

struct Patterns {
    triggers: AhoCorasick,
    /// Trigger pattern index -> rule index (`usize::MAX`: a label trigger).
    owner: Vec<usize>,
    rules: Vec<Regex>,
    cf_token: Regex,
    uuid: Regex,
    mailgun_new: Regex,
    gcp_key_id: Regex,
    gcp_private_key: Regex,
}

fn re(pattern: &str) -> Regex {
    // Built-in constant patterns; covered by `all_patterns_compile`.
    Regex::new(pattern).expect("built-in detector pattern")
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| {
        let mut words: Vec<&str> = Vec::new();
        let mut owner = Vec::new();
        for (i, r) in RULES.iter().enumerate() {
            for t in r.triggers {
                words.push(t);
                owner.push(i);
            }
        }
        for t in LABEL_TRIGGERS {
            words.push(t);
            owner.push(usize::MAX);
        }
        Patterns {
            triggers: AhoCorasick::builder()
                .ascii_case_insensitive(true)
                .build(&words)
                .expect("built-in trigger list"),
            owner,
            rules: RULES.iter().map(|r| re(r.pattern)).collect(),
            cf_token: re(r"[A-Za-z0-9_\-]{40}|[0-9a-f]{37}"),
            uuid: re(
                r"[0-9a-fA-F]{8}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{4}-[0-9a-fA-F]{12}",
            ),
            mailgun_new: re(r"[0-9a-f]{32}-[0-9a-f]{8}-[0-9a-f]{8}"),
            gcp_key_id: re(r#""private_key_id"[ \t]*:[ \t]*"([0-9a-f]{40})""#),
            gcp_private_key: re(r#""private_key"[ \t]*:[ \t]*"([^"]{20,8192})"?"#),
        }
    })
}

fn whole(s: &Scan<'_>, r: &Range<usize>, glue: &[u8]) -> bool {
    let free = |b: Option<u8>| b.is_none_or(|b| !(b.is_ascii_alphanumeric() || glue.contains(&b)));
    free(s.before(r.start)) && free(s.at(r.end))
}

pub(crate) fn scan(s: &mut Scan<'_>) {
    let p = patterns();
    let mut on = vec![false; RULES.len()];
    let mut labeled = false;
    for m in p.triggers.find_overlapping_iter(s.text) {
        match p.owner.get(m.pattern().as_usize()) {
            Some(&usize::MAX) => labeled = true,
            Some(&i) => on[i] = true,
            None => {}
        }
    }
    let text = s.text;
    let mut found: Vec<(Range<usize>, f32, &'static str)> = Vec::new();
    for (i, rule) in RULES.iter().enumerate() {
        if !on[i] {
            continue;
        }
        for caps in p.rules[i].captures_iter(text) {
            let Some(m) = caps.get(rule.group) else {
                continue;
            };
            let r = m.range();
            if whole(s, &r, rule.glue) {
                found.push((r, rule.conf, rule.id));
            }
        }
    }
    if labeled {
        named_keys(s, p, &mut found);
    }
    for (r, conf, id) in found {
        s.push(r, Category::ApiKey, conf, id);
    }
}

const CLOUDFLARE_LABELS: &[&str] = &[
    "cloudflare",
    "cf_api_token",
    "cf_api_key",
    "cf_token",
    "api token",
    "global api key",
];

/// Keys with no prefix of their own, next to the vendor's name.
fn named_keys(s: &Scan<'_>, p: &Patterns, found: &mut Vec<(Range<usize>, f32, &'static str)>) {
    let text = s.text;
    if s.mentions(&["cloudflare", "cf_api"]) {
        for m in p.cf_token.find_iter(text) {
            let r = m.range();
            let b = m.as_str().as_bytes();
            let mixed = b.iter().any(u8::is_ascii_digit) && b.iter().any(u8::is_ascii_alphabetic);
            if whole(s, &r, b"_-")
                && mixed
                && entropy(b) >= 3.5
                && s.label_before(r.start, 60, CLOUDFLARE_LABELS)
            {
                found.push((r, 0.85, "cloudflare_token"));
            }
        }
    }
    if s.mentions(&["heroku"]) {
        for m in p.uuid.find_iter(text) {
            let r = m.range();
            if whole(s, &r, b"_-")
                && s.label_before(r.start, 40, &["heroku_api_key", "heroku api key", "heroku"])
            {
                found.push((r, 0.85, "heroku_key"));
            }
        }
    }
    if s.mentions(&["mailgun"]) {
        for m in p.mailgun_new.find_iter(text) {
            let r = m.range();
            if whole(s, &r, b"_-") {
                found.push((r, 0.85, "mailgun_key"));
            }
        }
    }
    if s.mentions(&["service_account", "gserviceaccount"]) {
        for caps in p.gcp_key_id.captures_iter(text) {
            if let Some(v) = caps.get(1) {
                found.push((v.range(), 0.95, "gcp_service_account"));
            }
        }
        for caps in p.gcp_private_key.captures_iter(text) {
            if let Some(v) = caps.get(1) {
                found.push((v.range(), 0.98, "gcp_service_account"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_patterns_compile() {
        let p = patterns();
        assert_eq!(p.rules.len(), RULES.len());
        for r in RULES {
            assert!(!r.triggers.is_empty(), "{}", r.id);
            // Triggers are matched against the text ignoring case, so each
            // must be something the pattern itself contains.
            for t in r.triggers {
                assert_eq!(*t, t.to_ascii_lowercase(), "{}", r.id);
            }
        }
    }
}

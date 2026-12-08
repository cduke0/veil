//! 2FA codes.
//!
//! - `otp_code`: 6–8 digits (also "123 456", "1234-5678") next to a code
//!   label, or anywhere inside an authenticator app. Without either, a bare
//!   6-digit number is just a number.
//! - `steam_guard`: 5 characters from Steam's code alphabet, in Steam or next
//!   to a Steam Guard label.

use std::ops::Range;

use crate::apps::AppClass;
use crate::category::Category;

use super::context::{ID_LABELS, Scan, digit_runs};

const OTP_LABELS: &[&str] = &[
    "code",
    "2fa",
    "two-factor",
    "two factor",
    "verification",
    "verify",
    "authenticator",
    "authentication",
    "otp",
    "one-time",
    "one time",
    "passcode",
    "mfa",
    "token",
    "sign-in",
    "signin",
    "login",
];

/// Labels right before a number that make it an account, phone or id rather
/// than a code.
const NOT_OTP_LABELS: &[&str] = &[
    "account", "acct", "acc", "a/c", "bsb", "sort", "routing", "iban", "phone", "mobile", "tel",
    "fax", "order", "invoice", "ticket", "tracking", "ref", "zip", "postcode", "abn", "tfn",
];

/// Steam Guard's alphabet: digits 2-9 and consonants without look-alikes.
const STEAM_ALPHABET: &[u8] = b"23456789BCDFGHJKMNPQRTVWXY";

pub(crate) fn scan(s: &mut Scan<'_>) {
    if s.has_digit {
        otp(s);
    }
    steam_guard(s);
}

/// Is `b` glued to the number (letters, digits, currency, decimal marks...)?
fn sticky_before(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || b >= 0x80
        || matches!(
            b,
            b'$' | b'#' | b'.' | b',' | b'/' | b':' | b'+' | b'_' | b'@'
        )
}

fn otp(s: &mut Scan<'_>) {
    let runs = digit_runs(s.bytes);
    let authenticator = s.app == AppClass::Authenticator;
    let mut k = 0;
    while k < runs.len() {
        let r = runs[k].clone();
        let mut range: Range<usize> = r.clone();
        let mut digits = r.len();
        let mut used = 1;
        if let Some(next) = runs.get(k + 1) {
            let split = next.start == r.end + 1 && matches!(s.bytes[r.end], b' ' | b'-');
            if split && r.len() == next.len() && (r.len() == 3 || r.len() == 4) {
                range = r.start..next.end;
                digits += next.len();
                used = 2;
            }
        }
        k += used;
        if !(6..=8).contains(&digits) {
            continue;
        }
        if s.before(range.start).is_some_and(sticky_before)
            || s.at(range.end)
                .is_some_and(|b| b.is_ascii_alphanumeric() || b >= 0x80 || b == b'%')
        {
            continue;
        }
        // Part of a longer group sequence (phone numbers, card numbers, decimals).
        let digit_at =
            |i: Option<usize>| i.and_then(|i| s.at(i)).is_some_and(|b| b.is_ascii_digit());
        let glued_before = matches!(s.before(range.start), Some(b' ' | b'-'))
            && digit_at(range.start.checked_sub(2));
        let glued_after = matches!(s.at(range.end), Some(b' ' | b'-' | b'.' | b','))
            && digit_at(Some(range.end + 1));
        if glued_before || glued_after {
            continue;
        }
        let labeled =
            s.label_before(range.start, 60, OTP_LABELS) || s.label_after(range.end, 24, OTP_LABELS);
        if !labeled && !authenticator {
            continue;
        }
        // A closer label says it's something else ("Sort code 12-34-56, account 12345678").
        if !authenticator
            && (s.label_before(range.start, 16, NOT_OTP_LABELS)
                || (s.label_before(range.start, 24, ID_LABELS)
                    && !s.label_before(range.start, 24, OTP_LABELS)))
        {
            continue;
        }
        let conf = match (labeled, authenticator) {
            (true, true) => 0.95,
            (false, true) => 0.9,
            _ => 0.85,
        };
        s.push(range, Category::TwoFactorCode, conf, "otp_code");
    }
}

fn steam_guard(s: &mut Scan<'_>) {
    let in_steam = s.steam_app;
    if !in_steam && !s.mentions(&["steam"]) {
        return;
    }
    let b = s.bytes;
    let mut found = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if !b[i].is_ascii_alphanumeric() {
            i += 1;
            continue;
        }
        let start = i;
        while i < b.len() && b[i].is_ascii_alphanumeric() {
            i += 1;
        }
        if i - start != 5
            || s.before(start).is_some_and(|c| c >= 0x80)
            || s.at(i).is_some_and(|c| c >= 0x80)
        {
            continue;
        }
        let t = &b[start..i];
        if !t.iter().all(|c| STEAM_ALPHABET.contains(c)) || !t.iter().any(u8::is_ascii_uppercase) {
            continue;
        }
        let guard_label =
            s.label_before(start, 200, &["steam guard", "steam mobile authenticator"]);
        let code_label = s.label_before(start, 60, &["code", "steam"]);
        let conf = if guard_label || (in_steam && code_label) {
            0.9
        } else if in_steam {
            0.75
        } else {
            continue;
        };
        found.push((start..i, conf));
    }
    for (r, conf) in found {
        s.push(r, Category::TwoFactorCode, conf, "steam_guard");
    }
}

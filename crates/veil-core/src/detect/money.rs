//! Money: payment cards (`card_number`, `card_expiry`, `card_cvv`) and bank
//! accounts (`iban`, `au_bsb_account`, `us_routing`, `uk_sort_code`,
//! `nz_bank_account`, `account_number`).

use std::ops::Range;
use std::sync::OnceLock;

use regex::Regex;

use crate::category::Category;

use super::TextOrigin;
use super::checksum::{aba_routing, iban_mod97, luhn};
use super::context::{ID_LABELS, Scan, digit_runs, digits_of};

struct Patterns {
    expiry: Regex,
    iban: Regex,
    bsb: Regex,
    sort_code: Regex,
    nz_account: Regex,
}

fn re(pattern: &str) -> Regex {
    // Built-in constant patterns; covered by `all_patterns_compile`.
    Regex::new(pattern).expect("built-in detector pattern")
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        expiry: re(r"(?:0[1-9]|1[0-2])[ ]?/[ ]?(?:20[0-9]{2}|[0-9]{2})"),
        iban: re(r"[A-Z]{2}[0-9]{2}(?:[ ]?[A-Z0-9]){11,30}"),
        bsb: re(r"[0-9]{3}[\- ]?[0-9]{3}"),
        sort_code: re(r"[0-9]{2}-[0-9]{2}-[0-9]{2}"),
        nz_account: re(r"[0-9]{2}-[0-9]{4}-[0-9]{7}-[0-9]{2,3}"),
    })
}

const CARD_LABELS: &[&str] = &[
    "card",
    "visa",
    "mastercard",
    "master card",
    "amex",
    "american express",
    "credit",
    "debit",
    "cc",
    "pan",
    "discover",
    "maestro",
    "jcb",
    "unionpay",
    "diners",
];

const EXPIRY_LABELS: &[&str] = &[
    "exp",
    "expiry",
    "expires",
    "expiration",
    "valid thru",
    "valid through",
    "valid until",
    "valid to",
    "good thru",
    "mm/yy",
    "mm / yy",
];

const CVV_LABELS: &[&str] = &[
    "cvv",
    "cvc",
    "cv2",
    "cvn",
    "csc",
    "cid",
    "security code",
    "card code",
    "card verification",
];

/// How OCR reads "CVV"/"CVC" in UI fonts (two Vs merge into a W, lowercase).
/// Only trusted right before the number: "cw" is also an ordinary abbreviation.
const CVV_OCR_LABELS: &[&str] = &["cw", "cw2", "cvw", "cwv", "c vv", "cv v", "ccv"];

const ACCOUNT_LABELS: &[&str] = &[
    "account number",
    "account no",
    "account #",
    "account",
    "acct",
    "acc",
    "a/c",
];

pub(crate) fn scan(s: &mut Scan<'_>) {
    if !s.has_digit {
        return;
    }
    let p = patterns();
    let runs = digit_runs(s.bytes);
    let phrases = phrases(s, &runs);
    let cards = cards(s, &phrases);
    expiry(s, &p.expiry, &cards);
    cvv(s, &runs);
    iban(s, &p.iban);
    bsb(s, &p.bsb);
    routing(s, &runs);
    sort_code(s, &p.sort_code);
    nz_account(s, &p.nz_account);
    account_numbers(s, &phrases);
}

/// Digit groups joined by single spaces or hyphens ("4111 1111 1111 1111").
fn phrases(s: &Scan<'_>, runs: &[Range<usize>]) -> Vec<Vec<Range<usize>>> {
    let mut out: Vec<Vec<Range<usize>>> = Vec::new();
    let mut cur: Vec<Range<usize>> = Vec::new();
    for r in runs {
        if let Some(last) = cur.last() {
            if r.start == last.end + 1 && matches!(s.bytes[last.end], b' ' | b'-') {
                cur.push(r.clone());
                continue;
            }
            out.push(std::mem::take(&mut cur));
        }
        cur.push(r.clone());
    }
    if !cur.is_empty() {
        out.push(cur);
    }
    out
}

/// Card brand from the IIN prefix, and whether `len` is valid for it.
fn brand_ok(d: &[u8]) -> Option<bool> {
    let len = d.len();
    let prefix = |n: usize| d.iter().take(n).fold(0u32, |a, &x| a * 10 + u32::from(x));
    let (p1, p2, p3, p4, p6) = (prefix(1), prefix(2), prefix(3), prefix(4), prefix(6));
    let lens: &[usize] = if p2 == 34 || p2 == 37 {
        &[15] // Amex
    } else if p1 == 4 {
        &[13, 16, 19] // Visa
    } else if (51..=55).contains(&p2) || (2221..=2720).contains(&p4) {
        &[16] // Mastercard
    } else if p4 == 6011
        || (644..=649).contains(&p3)
        || p2 == 65
        || (622126..=622925).contains(&p6)
        || (3528..=3589).contains(&p4)
        || (2200..=2204).contains(&p4)
        || p2 == 62
        || p2 == 81
    {
        &[16, 17, 18, 19] // Discover, JCB, Mir, UnionPay
    } else if (300..=305).contains(&p3) || p2 == 36 || p2 == 38 || p2 == 39 || p4 == 3095 {
        &[14, 15, 16, 17, 18, 19] // Diners Club
    } else if p2 == 50 || (56..=69).contains(&p2) || p2 == 60 || p3 == 508 || p2 == 82 {
        &[12, 13, 14, 15, 16, 17, 18, 19] // Maestro, RuPay
    } else {
        return None;
    };
    Some(lens.contains(&len))
}

/// Card numbers are printed as one run, in fours, or 4-6-5 / 4-6-4.
fn standard_grouping(groups: &[Range<usize>]) -> bool {
    let sizes: Vec<usize> = groups.iter().map(|g| g.len()).collect();
    match sizes.as_slice() {
        [_] => true,
        [4, 6, 5] | [4, 6, 4] => true,
        [init @ .., last] => init.iter().all(|&n| n == 4) && (1..=4).contains(last),
        [] => false,
    }
}

fn cards(s: &mut Scan<'_>, phrases: &[Vec<Range<usize>>]) -> Vec<Range<usize>> {
    let mut found: Vec<(Range<usize>, f32)> = Vec::new();
    for groups in phrases {
        let first = groups[0].start;
        let last = groups[groups.len() - 1].end;
        if s.before(first).is_some_and(|b| {
            b.is_ascii_alphanumeric() || b >= 0x80 || matches!(b, b'.' | b',' | b'_' | b'/')
        }) || s
            .at(last)
            .is_some_and(|b| b.is_ascii_alphanumeric() || b >= 0x80 || b == b'_')
            || (matches!(s.at(last), Some(b'.' | b','))
                && s.at(last + 1).is_some_and(|b| b.is_ascii_digit()))
        {
            continue;
        }
        let mut i = 0;
        while i < groups.len() {
            let mut best: Option<(usize, f32)> = None;
            let mut total = 0;
            for j in i..groups.len() {
                total += groups[j].len();
                if total > 19 {
                    break;
                }
                if total < 13 {
                    continue;
                }
                let conf = card_confidence(s, &groups[i..=j]);
                if best.is_none_or(|(_, c)| conf > c) {
                    best = Some((j, conf));
                }
            }
            match best {
                Some((j, conf)) if conf > 0.0 => {
                    found.push((groups[i].start..groups[j].end, conf));
                    i = j + 1;
                }
                _ => i += 1,
            }
        }
    }
    let ranges = found.iter().map(|(r, _)| r.clone()).collect();
    for (r, conf) in found {
        s.push(r, Category::PaymentCard, conf, "card_number");
    }
    ranges
}

fn card_confidence(s: &Scan<'_>, groups: &[Range<usize>]) -> f32 {
    let range = groups[0].start..groups[groups.len() - 1].end;
    let d = digits_of(&s.bytes[range.clone()]);
    let seps: Vec<u8> = groups.windows(2).map(|w| s.bytes[w[0].end]).collect();
    let consistent = seps.windows(2).all(|w| w[0] == w[1]);
    let standard = consistent && standard_grouping(groups);
    let valid = luhn(&d);
    let brand = brand_ok(&d);
    let card_label = s.label_before(range.start, 40, CARD_LABELS);
    if s.label_before(
        range.start,
        30,
        &["imei", "isbn", "imsi", "iccid", "ean", "upc"],
    ) {
        return 0.0;
    }
    let mut conf: f32 = match (valid, brand) {
        (true, Some(true)) if groups.len() == 1 => 0.9,
        (true, Some(true)) if standard => 0.97,
        (true, Some(true)) => 0.8,
        (true, _) if standard && groups.len() > 1 => 0.55,
        (true, _) => 0.45,
        // A misread digit breaks Luhn; with a card label, still likely a card.
        (false, Some(true)) if card_label && standard => 0.65,
        _ => return 0.0,
    };
    if card_label {
        conf += 0.05;
    } else if s.label_before(range.start, 30, ID_LABELS) {
        // "Order 4111..." / "Tracking 4111...": an identifier, not a card.
        conf -= 0.35;
    }
    conf.min(0.99)
}

fn expiry(s: &mut Scan<'_>, re: &Regex, cards: &[Range<usize>]) {
    let text = s.text;
    let mut found = Vec::new();
    for m in re.find_iter(text) {
        let r = m.range();
        if s.before(r.start)
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'/' || b == b'.')
            || s.at(r.end)
                .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'/')
        {
            continue;
        }
        let near_card = cards.iter().any(|c| {
            (c.end <= r.start && r.start - c.end <= 100)
                || (r.end <= c.start && c.start - r.end <= 60)
        });
        let conf = if s.label_before(r.start, 24, EXPIRY_LABELS) {
            0.85
        } else if near_card {
            0.75
        } else {
            continue;
        };
        found.push((r, conf));
    }
    for (r, conf) in found {
        s.push(r, Category::PaymentCard, conf, "card_expiry");
    }
}

fn cvv(s: &mut Scan<'_>, runs: &[Range<usize>]) {
    for r in runs {
        if !(3..=4).contains(&r.len()) {
            continue;
        }
        if s.before(r.start)
            .is_some_and(|b| b.is_ascii_alphabetic() && !s.label_before(r.start, 5, CVV_LABELS))
            || s.at(r.end).is_some_and(|b| b.is_ascii_alphanumeric())
        {
            continue;
        }
        if s.label_before(r.start, 20, CVV_LABELS) {
            s.push(r.clone(), Category::PaymentCard, 0.85, "card_cvv");
        } else if s.origin == TextOrigin::Ocr && s.label_before(r.start, 6, CVV_OCR_LABELS) {
            s.push(r.clone(), Category::PaymentCard, 0.8, "card_cvv");
        }
    }
}

/// IBAN length per country (ISO 13616 registry).
fn iban_length(cc: &[u8]) -> Option<usize> {
    Some(match cc {
        b"AD" => 24,
        b"AE" => 23,
        b"AL" => 28,
        b"AT" => 20,
        b"AZ" => 28,
        b"BA" => 20,
        b"BE" => 16,
        b"BG" => 22,
        b"BH" => 22,
        b"BI" => 27,
        b"BR" => 29,
        b"BY" => 28,
        b"CH" => 21,
        b"CR" => 22,
        b"CY" => 28,
        b"CZ" => 24,
        b"DE" => 22,
        b"DJ" => 27,
        b"DK" => 18,
        b"DO" => 28,
        b"EE" => 20,
        b"EG" => 29,
        b"ES" => 24,
        b"FI" => 18,
        b"FK" => 18,
        b"FO" => 18,
        b"FR" => 27,
        b"GB" => 22,
        b"GE" => 22,
        b"GI" => 23,
        b"GL" => 18,
        b"GR" => 27,
        b"GT" => 28,
        b"HR" => 21,
        b"HU" => 28,
        b"IE" => 22,
        b"IL" => 23,
        b"IQ" => 23,
        b"IS" => 26,
        b"IT" => 27,
        b"JO" => 30,
        b"KW" => 30,
        b"KZ" => 20,
        b"LB" => 28,
        b"LC" => 32,
        b"LI" => 21,
        b"LT" => 20,
        b"LU" => 20,
        b"LV" => 21,
        b"LY" => 25,
        b"MC" => 27,
        b"MD" => 24,
        b"ME" => 22,
        b"MK" => 19,
        b"MN" => 20,
        b"MR" => 27,
        b"MT" => 31,
        b"MU" => 30,
        b"NI" => 28,
        b"NL" => 18,
        b"NO" => 15,
        b"OM" => 23,
        b"PK" => 24,
        b"PL" => 28,
        b"PS" => 29,
        b"PT" => 25,
        b"QA" => 29,
        b"RO" => 24,
        b"RS" => 22,
        b"RU" => 33,
        b"SA" => 24,
        b"SC" => 31,
        b"SD" => 18,
        b"SE" => 24,
        b"SI" => 19,
        b"SK" => 24,
        b"SM" => 27,
        b"SO" => 23,
        b"ST" => 25,
        b"SV" => 28,
        b"TL" => 23,
        b"TN" => 24,
        b"TR" => 26,
        b"UA" => 29,
        b"VA" => 22,
        b"VG" => 24,
        b"XK" => 20,
        b"YE" => 30,
        _ => return None,
    })
}

fn iban(s: &mut Scan<'_>, re: &Regex) {
    let text = s.text;
    let mut found = Vec::new();
    for m in re.find_iter(text) {
        let start = m.start();
        if s.before(start).is_some_and(|b| b.is_ascii_alphanumeric()) {
            continue;
        }
        // (byte, offset in text) for every non-space char.
        let compact: Vec<(u8, usize)> = m
            .as_str()
            .bytes()
            .enumerate()
            .filter(|(_, b)| *b != b' ')
            .map(|(i, b)| (b, start + i))
            .collect();
        let bytes: Vec<u8> = compact.iter().map(|(b, _)| *b).collect();
        let known = iban_length(&bytes[..2]);
        let lengths: Vec<usize> = match known {
            Some(n) => vec![n],
            None => (15..=34).rev().collect(),
        };
        let labeled = s.label_before(start, 24, &["iban"]);
        let mut hit = None;
        for len in lengths {
            if len > bytes.len() {
                continue;
            }
            let end = compact[len - 1].1 + 1;
            // Must end at a group boundary, not inside a word.
            if s.at(end).is_some_and(|b| b.is_ascii_alphanumeric()) {
                continue;
            }
            if iban_mod97(&bytes[..len]) {
                hit = Some((start..end, if known.is_some() { 0.97 } else { 0.8 }));
                break;
            }
            if labeled && known.is_some() {
                hit = Some((start..end, 0.5));
            }
        }
        if let Some(h) = hit {
            found.push(h);
        }
    }
    for (r, conf) in found {
        s.push(r, Category::BankAccount, conf, "iban");
    }
}

/// The 6–10 digit account number that follows a BSB or sort code, if any.
fn account_after(s: &Scan<'_>, from: usize, max: (usize, usize)) -> Option<Range<usize>> {
    let end = (from + 40).min(s.bytes.len());
    let window = &s.bytes[from..end];
    let mut i = 0;
    while i < window.len() {
        if window[i].is_ascii_digit() {
            let start = i;
            let mut digits = 0;
            let mut j = i;
            while j < window.len() {
                if window[j].is_ascii_digit() {
                    digits += 1;
                    j += 1;
                } else if matches!(window[j], b' ' | b'-')
                    && window.get(j + 1).is_some_and(u8::is_ascii_digit)
                    && digits < max.1
                {
                    j += 1;
                } else {
                    break;
                }
            }
            if (max.0..=max.1).contains(&digits)
                && !window.get(j).is_some_and(|b| b.is_ascii_alphanumeric())
            {
                return Some(from + start..from + j);
            }
            return None;
        }
        // Only labels and punctuation may sit between the two numbers.
        if !(window[i].is_ascii_alphabetic()
            || matches!(
                window[i],
                b' ' | b'\t' | b'\n' | b'\r' | b':' | b',' | b'/' | b'#' | b'.'
            ))
        {
            return None;
        }
        i += 1;
    }
    None
}

fn bsb(s: &mut Scan<'_>, re: &Regex) {
    let text = s.text;
    let mut found = Vec::new();
    for m in re.find_iter(text) {
        let r = m.range();
        if s.before(r.start)
            .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'/'))
            || s.at(r.end)
                .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'/')
        {
            continue;
        }
        let labeled = s.label_before(r.start, 16, &["bsb"]);
        let dashed = m.as_str().contains('-');
        let account = account_after(s, r.end, (6, 10));
        let (bsb_conf, acc_conf) = match (labeled, dashed, &account) {
            (true, _, _) => (0.9, 0.88),
            (false, true, Some(_)) => (0.6, 0.6),
            _ => continue,
        };
        found.push((r, bsb_conf));
        if let Some(a) = account {
            found.push((a, acc_conf));
        }
    }
    for (r, conf) in found {
        s.push(r, Category::BankAccount, conf, "au_bsb_account");
    }
}

fn routing(s: &mut Scan<'_>, runs: &[Range<usize>]) {
    for r in runs {
        if r.len() != 9
            || s.before(r.start)
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'.' || b == b'-')
            || s.at(r.end)
                .is_some_and(|b| b.is_ascii_alphabetic() || b == b'.' || b == b'-')
        {
            continue;
        }
        let d = digits_of(&s.bytes[r.clone()]);
        if !aba_routing(&d) {
            continue;
        }
        let labeled = s.label_before(
            r.start,
            40,
            &["routing", "aba", "rtn", "ach", "transit", "wire", "fedwire"],
        );
        // Without a label one random 9-digit number in ten passes the checksum.
        let conf = if labeled { 0.9 } else { 0.3 };
        s.push(r.clone(), Category::BankAccount, conf, "us_routing");
    }
}

fn sort_code(s: &mut Scan<'_>, re: &Regex) {
    let text = s.text;
    let mut found = Vec::new();
    for m in re.find_iter(text) {
        let r = m.range();
        if s.before(r.start)
            .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'/' | b'.'))
            || s.at(r.end)
                .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'/'))
        {
            continue;
        }
        let labeled = s.label_before(r.start, 20, &["sort code", "sortcode", "sort"]);
        let conf = if labeled {
            0.9
        } else if super::personal::looks_like_date(m.as_str()) {
            continue;
        } else {
            0.4
        };
        found.push((r.clone(), conf, "uk_sort_code"));
        if labeled && let Some(a) = account_after(s, r.end, (8, 8)) {
            found.push((a, 0.85, "account_number"));
        }
    }
    for (r, conf, id) in found {
        s.push(r, Category::BankAccount, conf, id);
    }
}

fn nz_account(s: &mut Scan<'_>, re: &Regex) {
    let text = s.text;
    let mut found = Vec::new();
    for m in re.find_iter(text) {
        let r = m.range();
        if s.before(r.start)
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'-')
            || s.at(r.end)
                .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'-')
        {
            continue;
        }
        let conf = if s.label_before(r.start, 30, ACCOUNT_LABELS) {
            0.92
        } else {
            0.85
        };
        found.push((r, conf));
    }
    for (r, conf) in found {
        s.push(r, Category::BankAccount, conf, "nz_bank_account");
    }
}

fn account_numbers(s: &mut Scan<'_>, phrases: &[Vec<Range<usize>>]) {
    let mut found = Vec::new();
    for groups in phrases {
        let range = groups[0].start..groups[groups.len() - 1].end;
        let digits: usize = groups.iter().map(|g| g.len()).sum();
        if !(6..=17).contains(&digits)
            || s.before(range.start)
                .is_some_and(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'$'))
            || s.at(range.end).is_some_and(|b| b.is_ascii_alphanumeric())
        {
            continue;
        }
        if !s.label_before(range.start, 24, ACCOUNT_LABELS) {
            continue;
        }
        let strong = s.label_before(
            range.start,
            24,
            &["account number", "account no", "acct", "a/c", "account #"],
        );
        found.push((range, if strong { 0.8 } else { 0.7 }));
    }
    for (r, conf) in found {
        s.push(r, Category::BankAccount, conf, "account_number");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn all_patterns_compile() {
        let _ = patterns();
    }

    #[test]
    fn brands() {
        let d = |s: &str| digits_of(s.as_bytes());
        assert_eq!(brand_ok(&d("4111111111111111")), Some(true));
        assert_eq!(brand_ok(&d("411111111111111")), Some(false));
        assert_eq!(brand_ok(&d("378282246310005")), Some(true));
        assert_eq!(brand_ok(&d("5555555555554444")), Some(true));
        assert_eq!(brand_ok(&d("2223003122003222")), Some(true));
        assert_eq!(brand_ok(&d("6011111111111117")), Some(true));
        assert_eq!(brand_ok(&d("3530111333300000")), Some(true));
        assert_eq!(brand_ok(&d("1234567890123456")), None);
    }

    #[test]
    fn iban_lengths_cover_common_countries() {
        for cc in [
            "GB", "DE", "FR", "NL", "ES", "IT", "IE", "BE", "CH", "AT", "PL", "SE", "NO", "DK",
            "FI", "PT",
        ] {
            assert!(iban_length(cc.as_bytes()).is_some(), "{cc}");
        }
    }
}

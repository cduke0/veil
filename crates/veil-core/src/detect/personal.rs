//! Personal details: `email`, `phone`, `street_address`, `ipv4`, `ipv6`.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::ops::Range;
use std::sync::OnceLock;

use regex::Regex;

use crate::category::Category;

use super::context::{ID_LABELS, Scan};

struct Patterns {
    email: Regex,
    phone: Regex,
    street: Regex,
    po_box: Regex,
    locality: Regex,
    town_postcode: Regex,
    suburb: Regex,
    ipv4: Regex,
    ipv6: Regex,
}

fn re(pattern: &str) -> Regex {
    // Built-in constant patterns; covered by `all_patterns_compile`.
    Regex::new(pattern).expect("built-in detector pattern")
}

/// Street-type words after the street name ("Wallaby Way", "Main St").
const STREET_SUFFIXES: &str = concat!(
    "street|st|road|rd|avenue|ave|av|boulevard|blvd|drive|dr|lane|ln|court|ct|crt|crescent|cres|",
    "place|pl|parade|pde|highway|hwy|terrace|tce|ter|way|close|cl|circuit|cct|grove|gr|gv|square|sq|",
    "parkway|pkwy|esplanade|esp|trail|trl|track|row|mews|gardens|gdns|circle|cir|loop|walk|rise|",
    "vale|point|pt|promenade|quay|wharf|pike|alley|aly|plaza|plz|glen|green|grn|mall|ridge|rdg|",
    "hill|crossing|xing|route|rte|freeway|fwy|expressway|expy|turnpike|tpke|path|bend|vista|",
    "heights|hts|gate|grange|chase|fairway|retreat|outlook|boulevarde|strand|commons|landing|",
    "meadows|park|pass|centre|center|broadway|wynd|brae|crest|link|nook|rest|reach|run"
);

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        email: re(
            r"[A-Za-z0-9][A-Za-z0-9._%+\-]*@[A-Za-z0-9](?:[A-Za-z0-9\-]*[A-Za-z0-9])?(?:\.[A-Za-z0-9](?:[A-Za-z0-9\-]*[A-Za-z0-9])?)+",
        ),
        phone: re(r"\+?\(?[0-9][0-9()]*(?:[ .\-]{1,2}\(?[0-9][0-9()]*)*"),
        street: re(&format!(
            concat!(
                r"(?:(?i:unit|apt|apartment|suite|ste|flat|level|lvl|shop)\.?[ \t]*[0-9]+[A-Za-z]?[ \t]*[,/]?[ \t]*|",
                r"[0-9]+[A-Za-z]?[ \t]*/[ \t]*)?",
                r"[0-9]{{1,5}}[A-Za-z]?(?:[ \t]*-[ \t]*[0-9]{{1,5}}[A-Za-z]?)?[ \t]+",
                r"(?:(?:[A-Za-z][A-Za-z'.\-]*|[0-9]{{1,3}}(?:st|nd|rd|th))[ \t]+){{1,4}}",
                r"(?i:{})(?-u:\b)\.?(?:[ \t]+(?i:north|south|east|west|ne|nw|se|sw|n|s|e|w)(?-u:\b))?"
            ),
            STREET_SUFFIXES
        )),
        po_box: re(r"(?i:p\.?[ \t]?o\.?[ \t]?box|post office box|locked bag|gpo box)[ \t]+[0-9]{1,6}"),
        // Suburb/city + state/province + postcode (AU, US, CA) or a UK postcode.
        locality: re(concat!(
            r"^[ \t]*,?[ \t\r\n]*(?:[A-Z][A-Za-z'\-]+[ \t]+){0,3}[A-Z][A-Za-z'\-]+,?[ \t]+",
            r"(?:(?:NSW|VIC|QLD|SA|WA|TAS|NT|ACT|[A-Z]{2})[ \t,]+[0-9]{4,5}(?:-[0-9]{4})?|",
            r"[A-Z]{2}[ \t]+[A-Z][0-9][A-Z][ \t]?[0-9][A-Z][0-9]|",
            r"[A-Z]{1,2}[0-9][A-Z0-9]?[ \t]?[0-9][A-Z]{2})",
        )),
        // Suburb + postcode without a state ("Springfield 2000"), on the
        // street's own line only (a capitalised word and a year on the next
        // line is too common).
        town_postcode: re(concat!(
            r"^[ \t]*,?[ \t]*(?:[A-Z][A-Za-z'\-]+[ \t]+){0,3}[A-Z][A-Za-z'\-]+,?[ \t]+",
            r"[0-9]{4,5}(?:-[0-9]{4})?(?-u:\b)",
        )),
        // Just ", Suburb" (or ", City Name") after the street on the same line.
        suburb: re(r"^,[ \t]*(?:[A-Z][a-z'\-]+[ \t]+){0,2}[A-Z][a-z'\-]+(?-u:\b)"),
        ipv4: re(r"[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}\.[0-9]{1,3}(?:/[0-9]{1,2})?(?::[0-9]{1,5})?"),
        ipv6: re(r"(?:[0-9A-Fa-f]{0,4}:){2,7}[0-9A-Fa-f]{0,4}(?:[0-9]{1,3}(?:\.[0-9]{1,3}){3})?(?:%[0-9A-Za-z]+)?"),
    })
}

pub(crate) fn scan(s: &mut Scan<'_>) {
    let p = patterns();
    if s.bytes.contains(&b'@') {
        emails(s, &p.email);
    }
    if s.has_digit {
        phones(s, &p.phone);
        addresses(s, p);
        ipv4(s, &p.ipv4);
    }
    if s.bytes.contains(&b':') {
        ipv6(s, &p.ipv6);
    }
}

/// Generic TLDs people actually use in addresses. Any two-letter TLD
/// (country code) is also accepted.
const KNOWN_TLDS: &[&str] = &[
    "com",
    "net",
    "org",
    "edu",
    "gov",
    "mil",
    "int",
    "info",
    "biz",
    "io",
    "ai",
    "co",
    "dev",
    "app",
    "me",
    "tv",
    "xyz",
    "online",
    "site",
    "tech",
    "store",
    "shop",
    "cloud",
    "email",
    "mail",
    "live",
    "pro",
    "name",
    "page",
    "blog",
    "news",
    "art",
    "design",
    "gg",
    "fm",
    "mobi",
    "asia",
    "tel",
    "travel",
    "museum",
    "aero",
    "coop",
    "jobs",
    "today",
    "world",
    "life",
    "space",
    "website",
    "club",
    "agency",
    "studio",
    "solutions",
    "services",
    "systems",
    "network",
    "digital",
    "media",
    "group",
    "company",
    "team",
    "center",
    "global",
    "social",
    "games",
    "game",
    "chat",
    "link",
    "work",
    "icu",
    "top",
    "vip",
    "fun",
    "one",
    "zone",
    "wiki",
    "cafe",
    "city",
    "family",
    "foundation",
    "academy",
    "school",
    "university",
    "health",
    "law",
    "legal",
    "finance",
    "money",
    "bank",
    "insurance",
    "church",
    "london",
    "nyc",
    "berlin",
    "paris",
    "tokyo",
    "sydney",
    "melbourne",
    "proton",
    "icloud",
    "fastmail",
    "hey",
    "protonmail",
];

/// Things that look like addresses but are file names or package specs.
const FILE_TLDS: &[&str] = &[
    "png", "jpg", "jpeg", "gif", "svg", "webp", "ico", "bmp", "js", "mjs", "cjs", "ts", "tsx",
    "jsx", "css", "scss", "json", "html", "htm", "md", "txt", "py", "rs", "go", "rb", "java", "kt",
    "cs", "cpp", "hpp", "exe", "dll", "zip", "log", "lock", "yaml", "yml", "toml", "xml", "pdf",
    "mp4", "mp3", "wav", "vue", "php", "sh", "ps1",
];

fn emails(s: &mut Scan<'_>, re: &Regex) {
    let text = s.text;
    for m in re.find_iter(text) {
        let r = m.range();
        let addr = m.as_str();
        let Some((local, domain)) = addr.rsplit_once('@') else {
            continue;
        };
        if s.before(r.start)
            .is_some_and(|b| b == b'@' || b == b'.' || b == b'/')
        {
            continue;
        }
        // "scheme://user:password@host": URL credentials, not an address.
        if s.before(r.start) == Some(b':') {
            let token_start = text[..r.start]
                .rfind(char::is_whitespace)
                .map_or(0, |i| i + 1);
            if text[token_start..r.start].contains("://") {
                continue;
            }
        }
        let tld = domain.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
        if !(2..=24).contains(&tld.len()) || !tld.bytes().all(|b| b.is_ascii_alphabetic()) {
            continue;
        }
        let mut conf: f32 = if FILE_TLDS.contains(&tld.as_str()) {
            0.3
        } else if tld.len() == 2 || KNOWN_TLDS.contains(&tld.as_str()) {
            0.9
        } else {
            0.65
        };
        let domain_l = domain.to_ascii_lowercase();
        // SSH remotes ("git@github.com:user/repo") are not personal addresses.
        if local == "git"
            && [
                "github.com",
                "gitlab.com",
                "bitbucket.org",
                "ssh.dev.azure.com",
            ]
            .contains(&domain_l.as_str())
        {
            conf = 0.3;
        }
        // npm-style "name@1.2.3" never reaches here (numeric TLD); "pkg@latest.tag" might.
        if local.starts_with('.') || local.ends_with('.') {
            conf -= 0.2;
        }
        if s.label_before(r.start, 24, &["email", "e-mail", "mail", "contact"]) {
            conf += 0.05;
        }
        s.push(r, Category::Email, conf, "email");
    }
}

/// A number shaped like a calendar date ("2024-01-15", "15/01/2024").
pub(crate) fn looks_like_date(t: &str) -> bool {
    let parts: Vec<&str> = t.split(['-', '/', '.']).collect();
    if parts.len() != 3
        || !parts
            .iter()
            .all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit()))
    {
        return false;
    }
    let n: Vec<u32> = parts.iter().map(|p| p.parse().unwrap_or(0)).collect();
    let (a, b, c) = (n[0], n[1], n[2]);
    let year = |y: u32, len: usize| (len == 4 && (1900..=2100).contains(&y)) || len == 2;
    let day = |d: u32| (1..=31).contains(&d);
    let month = |m: u32| (1..=12).contains(&m);
    (year(a, parts[0].len()) && month(b) && day(c))
        || (day(a) && month(b) && year(c, parts[2].len()))
        || (month(a) && day(b) && year(c, parts[2].len()))
}

const PHONE_LABELS: &[&str] = &[
    "phone",
    "mobile",
    "mob",
    "tel",
    "telephone",
    "ph",
    "cell",
    "call",
    "fax",
    "contact",
    "whatsapp",
    "sms",
    "text",
    "landline",
    "number",
];

fn phones(s: &mut Scan<'_>, re: &Regex) {
    let text = s.text;
    for m in re.find_iter(text) {
        // Trim separators the greedy pattern may have taken at the end.
        let raw = m.as_str();
        let trimmed = raw.trim_end_matches([' ', '.', '-', '(']);
        let r = m.start()..m.start() + trimmed.len();
        let t = trimmed;
        let digits = t.bytes().filter(u8::is_ascii_digit).count();
        let plus = t.starts_with('+');
        if !(8..=15).contains(&digits) || (!plus && digits > 12) {
            continue;
        }
        if s.before(r.start).is_some_and(|b| {
            b.is_ascii_alphanumeric()
                || b >= 0x80
                || matches!(b, b'.' | b'/' | b':' | b'$' | b'#' | b'_' | b'-' | b'@')
        }) || s.at(r.end).is_some_and(|b| {
            b.is_ascii_alphanumeric() || b >= 0x80 || matches!(b, b'/' | b':' | b'%' | b'@' | b'_')
        }) {
            continue;
        }
        // Balanced parentheses only.
        let opens = t.matches('(').count();
        if opens != t.matches(')').count() || opens > 1 {
            continue;
        }
        let groups: Vec<&str> = t
            .split(|c: char| !c.is_ascii_digit())
            .filter(|g| !g.is_empty())
            .collect();
        let seps: Vec<char> = t.chars().filter(|c| matches!(c, ' ' | '.' | '-')).collect();
        // IPs and version strings: dot-only separators with 4+ groups.
        if !seps.is_empty() && seps.iter().all(|&c| c == '.') && groups.len() >= 4 {
            continue;
        }
        if looks_like_date(t) {
            continue;
        }
        // Long space-separated digit sequences in groups of 4 are cards, not phones.
        if groups.len() >= 4 && groups.iter().all(|g| g.len() == 4) {
            continue;
        }
        let first = t
            .trim_start_matches(['+', '('])
            .as_bytes()
            .first()
            .copied()
            .unwrap_or(b'0');
        let mut conf: f32 = if plus {
            0.85
        } else if t.starts_with('(') {
            0.8
        } else if groups.len() == 1 {
            // Bare digit runs are often ids; only national mobile prefixes are likely phones.
            let g = groups[0];
            if (g.starts_with("04") && g.len() == 10) || (g.starts_with("07") && g.len() == 11) {
                0.65
            } else if g.starts_with('0') && (9..=11).contains(&g.len()) {
                0.5
            } else {
                0.35
            }
        } else if first == b'0' && (9..=11).contains(&digits) {
            0.8
        } else if groups.len() == 3
            && groups[0].len() == 3
            && groups[1].len() == 3
            && groups[2].len() == 4
        {
            0.75
        } else if groups.len() == 4 && groups[0] == "1" && groups[3].len() == 4 {
            0.8
        } else {
            0.5
        };
        let phone_label = s.label_before(r.start, 30, PHONE_LABELS);
        if phone_label {
            conf += 0.15;
        }
        if !phone_label && s.label_before(r.start, 30, ID_LABELS) {
            conf -= 0.3;
        }
        s.push(r, Category::Phone, conf, "phone");
    }
}

const ADDRESS_LABELS: &[&str] = &[
    "address",
    "addr",
    "ship to",
    "shipping",
    "deliver to",
    "delivery",
    "billing",
    "residential",
    "home",
    "postal",
    "mailing",
    "lives at",
    "located at",
];

fn addresses(s: &mut Scan<'_>, p: &Patterns) {
    let text = s.text;
    let mut found: Vec<(Range<usize>, f32)> = Vec::new();
    for m in p.street.find_iter(text) {
        let mut r = m.range();
        // Keep the dot of an abbreviation ("St."), not a sentence's full stop.
        if let Some(body) = m.as_str().strip_suffix('.') {
            let last = body.rsplit([' ', '\t']).next().unwrap_or("");
            if last.len() > 4 {
                r.end -= 1;
            }
        }
        if s.before(r.start)
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-')
            || s.at(r.end).is_some_and(|b| b.is_ascii_alphanumeric())
        {
            continue;
        }
        // The street name words (between the number and the suffix).
        let words: Vec<&str> = m.as_str().split_whitespace().collect();
        let name_words: Vec<&&str> = words[..words.len().saturating_sub(1)]
            .iter()
            .filter(|w| w.bytes().next().is_some_and(|b| b.is_ascii_alphabetic()))
            .collect();
        let capitalized = name_words
            .iter()
            .all(|w| w.bytes().next().is_some_and(|b| b.is_ascii_uppercase()));
        // Lowercase prose ("3 big dogs and a park") only counts when short.
        if !capitalized && name_words.len() > 2 {
            continue;
        }
        let mut conf: f32 = if capitalized { 0.8 } else { 0.5 };
        let mut end = r.end;
        if let Some(l) = p.locality.find(&text[r.end..])
            && l.as_str().bytes().filter(|&b| b == b'\n').count() <= 2
        {
            end = r.end + l.end();
            conf += 0.15;
        } else if let Some(l) = p.town_postcode.find(&text[r.end..]) {
            end = r.end + l.end();
            conf += 0.1;
        } else if let Some(l) = p.suburb.find(&text[r.end..]) {
            // The town is part of the address even without a postcode.
            end = r.end + l.end();
        }
        if s.label_before(r.start, 40, ADDRESS_LABELS) {
            conf += 0.1;
        }
        found.push((r.start..end, conf));
    }
    for m in p.po_box.find_iter(text) {
        let r = m.range();
        if s.before(r.start).is_some_and(|b| b.is_ascii_alphanumeric()) {
            continue;
        }
        let mut end = r.end;
        let mut conf = 0.7;
        if let Some(l) = p.locality.find(&text[r.end..]) {
            end = r.end + l.end();
            conf += 0.15;
        }
        found.push((r.start..end, conf));
    }
    for (r, conf) in found {
        s.push(r, Category::StreetAddress, conf, "street_address");
    }
}

const IP_LABELS: &[&str] = &[
    "ip",
    "ipv4",
    "address",
    "addr",
    "host",
    "server",
    "dns",
    "gateway",
    "connect",
    "connected",
    "from",
    "remote",
    "peer",
    "public",
    "inet",
];
const VERSION_LABELS: &[&str] = &[
    "version", "ver", "build", "release", "v", "firmware", "driver",
];

fn ipv4(s: &mut Scan<'_>, re: &Regex) {
    let text = s.text;
    for m in re.find_iter(text) {
        let r = m.range();
        if s.before(r.start)
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'_' || b == b'-')
            || s.at(r.end)
                .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'_')
            || (s.at(r.end) == Some(b'.') && s.at(r.end + 1).is_some_and(|b| b.is_ascii_digit()))
        {
            continue;
        }
        let addr_part = m.as_str().split(['/', ':']).next().unwrap_or("");
        let Ok(ip) = addr_part.parse::<Ipv4Addr>() else {
            // Octet > 255 or leading zeros: not an address.
            continue;
        };
        let o = ip.octets();
        let mut conf: f32 = if ip.is_loopback()
            || ip.is_unspecified()
            || ip.is_broadcast()
            || o[0] == 255
            || o[0] >= 224
        {
            0.3
        } else if ip.is_private()
            || ip.is_link_local()
            || (o[0] == 100 && (64..128).contains(&o[1]))
        {
            0.7
        } else if o.iter().all(|&x| x < 10) {
            // "1.2.3.4": as likely a version number as an address.
            0.5
        } else {
            0.85
        };
        if s.label_before(r.start, 20, IP_LABELS) {
            conf += 0.15;
        }
        if s.label_before(r.start, 12, VERSION_LABELS) {
            conf -= 0.4;
        }
        s.push(r, Category::IpAddress, conf, "ipv4");
    }
}

fn ipv6(s: &mut Scan<'_>, re: &Regex) {
    let text = s.text;
    for m in re.find_iter(text) {
        let r = m.range();
        if s.before(r.start)
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b':' || b == b'_')
            || s.at(r.end)
                .is_some_and(|b| b.is_ascii_alphanumeric() || b == b':' || b == b'_')
        {
            continue;
        }
        let t = m.as_str();
        let addr_part = t.split('%').next().unwrap_or("");
        let Ok(ip) = addr_part.parse::<Ipv6Addr>() else {
            continue;
        };
        let groups = addr_part.split(':').filter(|g| !g.is_empty()).count();
        if groups < 3 {
            continue;
        }
        let seg = ip.segments();
        let conf = if ip.is_loopback() || ip.is_unspecified() {
            0.2
        } else if seg[0] & 0xffc0 == 0xfe80 {
            0.5
        } else if seg[0] & 0xfe00 == 0xfc00 {
            0.65
        } else {
            0.85
        };
        s.push(r, Category::IpAddress, conf, "ipv6");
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
    fn dates() {
        assert!(looks_like_date("2024-01-15"));
        assert!(looks_like_date("15/01/2024"));
        assert!(looks_like_date("01.02.23"));
        assert!(!looks_like_date("0412-345-678"));
        assert!(!looks_like_date("555-123-4567"));
    }
}

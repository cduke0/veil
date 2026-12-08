//! Always-hidden links: one page, or one part of a site, that the user wants
//! covered whole wherever it shows, without blocking the whole site.
//!
//! A rule is written like a link (`mail.google.com/mail/u/1`,
//! `https://github.com/org/private-repo`, `docs.google.com/spreadsheets/d/<id>`,
//! `youtube.com/watch?v=<id>`). A page URL matches a rule when:
//!
//! - **Scheme**: ignored (`http`, `https`, `view-source:https`, none at all).
//! - **Host**: equal, case-insensitive, after dropping user info, the port,
//!   leading `www.` and trailing dots. Subdomains do *not* match (that's what
//!   blocked sites are for).
//! - **Path**: the rule's path is a prefix of the page's path at segment
//!   boundaries: `/org/repo` matches `/org/repo` and `/org/repo/issues/1`, not
//!   `/org/repo-2`. Both sides are percent-decoded (`%2F` counts as `/`) and
//!   compared case-insensitively; empty segments (`//`), `.` segments, `..`
//!   (resolved), trailing slashes, backslashes and `;params` on a segment
//!   make no difference. A rule without a path matches every page of the host.
//! - **Query**: every `key=value` in the rule must appear in the page's query,
//!   in any order, among any others (decoded, `+` is a space,
//!   case-insensitive). A rule `key` without `=` only needs the key. A rule
//!   without a query matches any query.
//! - **Fragment**: a rule `#...` must be a prefix of the page's fragment at a
//!   `/`, `?` or `&` boundary (hash-routed apps: `#inbox/<id>`, `#/settings`).
//!   A rule without a fragment matches any fragment. Chrome's scroll-to-text
//!   directive (`#:~:text=`) is not part of the fragment.
//! - **Files**: `file:///C:/...` and drive paths (`C:\Users\...`) match as an
//!   empty host with that path.
//!
//! When in doubt the matcher errs on the side of matching: case, encoding
//! and slash tricks that still load the same page still match. It can't know
//! that two different hosts or paths serve the same page (`m.` sites,
//! redirects, short links).
//!
//! Page URLs are private: nothing here logs them, keeps them or prints them
//! (no `Debug` on the parsed forms).

use std::collections::HashSet;

/// Longest stored rule, in characters. Longer rules lose their fragment,
/// then their query, then path segments from the end until they fit: they
/// only ever get broader, never narrower.
pub const MAX_LINK_LEN: usize = 1000;

/// The stored form of a rule: scheme, user info, port and `www.` removed,
/// host lowercased, trailing slashes trimmed from the path. Path, query and
/// fragment keep the user's spelling. `""` when nothing usable is left.
///
/// "HTTPS://www.GitHub.com:443/Org/Repo/?tab=x#top" -> "github.com/Org/Repo?tab=x#top"
pub fn normalize_link(input: &str) -> String {
    let cleaned = clean_input(input);
    let s = cleaned.as_str();
    if let Some(path) = drive_path(s) {
        let path = path.trim_end_matches('/');
        return fit(String::new(), path, None, None);
    }
    let rest = strip_scheme(s);
    let (authority, tail) = split_authority(rest);
    let host = host_of(authority, false);
    let (before_fragment, fragment) = match tail.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (tail, None),
    };
    let (path, query) = match before_fragment.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (before_fragment, None),
    };
    let path = path.trim_end_matches('/');
    let query = query.filter(|q| !q.is_empty());
    let fragment = fragment.filter(|f| !f.is_empty());
    if host.is_empty() && path.is_empty() {
        return String::new();
    }
    fit(host, path, query, fragment)
}

/// Assemble a stored rule within [`MAX_LINK_LEN`], dropping the most
/// specific parts first.
fn fit(host: String, path: &str, query: Option<&str>, fragment: Option<&str>) -> String {
    let len = |p: &str, q: Option<&str>, f: Option<&str>| {
        host.chars().count()
            + p.chars().count()
            + q.map_or(0, |q| q.chars().count() + 1)
            + f.map_or(0, |f| f.chars().count() + 1)
    };
    let (mut path, mut query, mut fragment) = (path, query, fragment);
    if len(path, query, fragment) > MAX_LINK_LEN {
        fragment = None;
    }
    if len(path, query, fragment) > MAX_LINK_LEN {
        query = None;
    }
    while len(path, query, fragment) > MAX_LINK_LEN {
        match path.rfind('/') {
            Some(i) => path = path[..i].trim_end_matches('/'),
            None => {
                path = "";
                break;
            }
        }
    }
    if host.chars().count() > MAX_LINK_LEN || (host.is_empty() && path.is_empty()) {
        return String::new();
    }
    let mut out = host;
    out.push_str(path);
    if let Some(q) = query {
        out.push('?');
        out.push_str(q);
    }
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    out
}

/// Tabs and newlines are dropped anywhere (browsers do too), backslashes
/// become slashes, surrounding whitespace goes.
fn clean_input(input: &str) -> String {
    input
        .trim()
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .map(|c| if c == '\\' { '/' } else { c })
        .collect()
}

/// "C:/Users/x" or "/C:/Users/x" (what's left of `file:///C:/...`): the path.
fn drive_path(s: &str) -> Option<&str> {
    let rest = match s.get(..8) {
        Some(p) if p.eq_ignore_ascii_case("file:///") => &s[8..],
        _ => s,
    };
    let b = rest.as_bytes();
    (b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b.len() == 2 || b[2] == b'/'))
        .then_some(rest)
}

/// Drop `scheme://` (also nested ones like `view-source:https://`) and a
/// leading `//`.
fn strip_scheme(s: &str) -> &str {
    let mut rest = s;
    if let Some(i) = rest.find("://") {
        let scheme = &rest[..i];
        if !scheme.is_empty()
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.' | ':'))
        {
            rest = &rest[i + 3..];
        }
    }
    rest.trim_start_matches('/')
}

/// Split after the scheme into (authority, path-query-fragment).
fn split_authority(rest: &str) -> (&str, &str) {
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    (&rest[..end], &rest[end..])
}

/// The host of an authority: no user info, no port, lowercase, no leading
/// `www.`, no trailing dot. `decode` also undoes percent-encoding.
fn host_of(authority: &str, decode: bool) -> String {
    let host = authority.rsplit('@').next().unwrap_or("");
    let host = if host.starts_with('[') {
        // IPv6 literal: keep the brackets, drop the port after them.
        match host.find(']') {
            Some(i) => &host[..=i],
            None => host,
        }
    } else {
        host.split(':').next().unwrap_or("")
    };
    let host = if decode {
        percent_decode(host, false)
    } else {
        host.to_string()
    };
    let mut host = host.to_lowercase();
    while let Some(rest) = host.strip_prefix("www.") {
        host = rest.to_string();
    }
    host.trim_end_matches('.').to_string()
}

/// Undo `%XX` escapes (invalid UTF-8 becomes U+FFFD; a malformed escape
/// stays as typed). `plus_is_space` for query strings.
fn percent_decode(s: &str, plus_is_space: bool) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'%'
            && i + 2 < bytes.len()
            && let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2]))
        {
            out.push(h * 16 + l);
            i += 3;
            continue;
        }
        out.push(if plus_is_space && b == b'+' { b' ' } else { b });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

/// A link (rule or page) in comparable form: decoded and lowercased.
struct Parts {
    host: String,
    segments: Vec<String>,
    query: Vec<(String, Option<String>)>,
    fragment: Option<String>,
}

fn parse(input: &str) -> Parts {
    let cleaned = clean_input(input);
    let s = cleaned.as_str();
    let (host, tail) = match drive_path(s) {
        Some(path) => (String::new(), path),
        None => {
            let (authority, tail) = split_authority(strip_scheme(s));
            (host_of(authority, true), tail)
        }
    };
    let (before_fragment, fragment) = match tail.split_once('#') {
        Some((b, f)) => (b, Some(f)),
        None => (tail, None),
    };
    let (path, query) = match before_fragment.split_once('?') {
        Some((p, q)) => (p, Some(q)),
        None => (before_fragment, None),
    };
    Parts {
        host,
        segments: segments(path),
        query: query.map(query_pairs).unwrap_or_default(),
        fragment: fragment.and_then(fragment_key),
    }
}

/// Decoded, lowercased path segments with `.`/`..` resolved and empty
/// segments and `;params` dropped.
fn segments(path: &str) -> Vec<String> {
    let decoded = percent_decode(path, false)
        .to_lowercase()
        .replace('\\', "/");
    let mut out: Vec<String> = Vec::new();
    for raw in decoded.split('/') {
        let seg = raw.split(';').next().unwrap_or("");
        match seg {
            "" | "." => {}
            ".." => {
                out.pop();
            }
            s => out.push(s.to_string()),
        }
    }
    out
}

fn query_pairs(query: &str) -> Vec<(String, Option<String>)> {
    query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| match p.split_once('=') {
            Some((k, v)) => (
                percent_decode(k, true).to_lowercase(),
                Some(percent_decode(v, true).to_lowercase()),
            ),
            None => (percent_decode(p, true).to_lowercase(), None),
        })
        .collect()
}

/// The fragment as compared: decoded, lowercase, without a hashbang `!`,
/// leading or trailing slashes, or Chrome's `:~:` text directive.
fn fragment_key(fragment: &str) -> Option<String> {
    let decoded = percent_decode(fragment, false).to_lowercase();
    let decoded = match decoded.find(":~:") {
        Some(i) => decoded[..i].to_string(),
        None => decoded,
    };
    let key = decoded
        .trim_start_matches('!')
        .trim_start_matches('/')
        .trim_end_matches('/');
    (!key.is_empty()).then(|| key.to_string())
}

/// One blocked link, ready to match.
pub struct LinkRule {
    parts: Parts,
}

impl LinkRule {
    /// `None` for a rule with nothing to match on.
    pub fn parse(rule: &str) -> Option<Self> {
        let parts = parse(rule);
        let empty = parts.host.is_empty()
            && parts.segments.is_empty()
            && parts.query.is_empty()
            && parts.fragment.is_none();
        (!empty).then_some(Self { parts })
    }

    /// Does the page URL match this rule?
    pub fn matches(&self, page: &PageUrl) -> bool {
        let (rule, page) = (&self.parts, &page.parts);
        if rule.host != page.host || rule.segments.len() > page.segments.len() {
            return false;
        }
        if rule
            .segments
            .iter()
            .zip(&page.segments)
            .any(|(r, p)| r != p)
        {
            return false;
        }
        let query_ok = rule.query.iter().all(|(key, value)| {
            page.query
                .iter()
                .any(|(k, v)| k == key && (value.is_none() || v == value))
        });
        if !query_ok {
            return false;
        }
        match (&rule.fragment, &page.fragment) {
            (None, _) => true,
            (Some(_), None) => false,
            (Some(r), Some(p)) => {
                p == r
                    || p.strip_prefix(r.as_str())
                        .is_some_and(|rest| rest.starts_with(['/', '?', '&']))
            }
        }
    }
}

/// A page URL parsed once, to test against many rules.
pub struct PageUrl {
    parts: Parts,
}

impl PageUrl {
    pub fn parse(url: &str) -> Self {
        Self { parts: parse(url) }
    }
}

/// The user's blocked links, compiled.
#[derive(Default)]
pub struct LinkRules {
    rules: Vec<LinkRule>,
}

impl LinkRules {
    pub fn new<S: AsRef<str>>(list: &[S]) -> Self {
        Self {
            rules: list
                .iter()
                .filter_map(|s| LinkRule::parse(s.as_ref()))
                .collect(),
        }
    }

    pub fn is_empty(&self) -> bool {
        self.rules.is_empty()
    }

    pub fn len(&self) -> usize {
        self.rules.len()
    }

    /// Does the page URL match any rule?
    pub fn matches_url(&self, url: &str) -> bool {
        if self.rules.is_empty() || url.trim().is_empty() {
            return false;
        }
        let page = PageUrl::parse(url);
        self.rules.iter().any(|r| r.matches(&page))
    }
}

/// Stored forms of `list`, cleaned: normalized, empty ones dropped,
/// duplicates removed (first kept), at most `max` entries.
pub fn clean_links(list: &mut Vec<String>, max: usize) {
    let mut seen = HashSet::new();
    let mut out = Vec::with_capacity(list.len().min(max));
    for s in list.iter() {
        let n = normalize_link(s);
        if n.is_empty() || !seen.insert(n.to_lowercase()) {
            continue;
        }
        out.push(n);
        if out.len() >= max {
            break;
        }
    }
    *list = out;
}

/// Query keys that never identify a page (tracking, share and time
/// markers). "Hide this page" leaves them out so the rule still matches
/// the same page reached another way.
const NOISE_PARAMS: &[&str] = &[
    "fbclid", "gclid", "dclid", "gbraid", "wbraid", "msclkid", "mc_cid", "mc_eid", "igshid", "si",
    "feature", "t", "ref", "ref_src", "ref_url", "pp", "source",
];

/// The rule "Hide this page" adds for a page: its stored form without
/// tracking parameters and without Chrome's scroll-to-text directive.
pub fn rule_for_page(url: &str) -> String {
    let n = normalize_link(url);
    let (before_fragment, fragment) = match n.split_once('#') {
        Some((b, f)) => (b.to_string(), Some(f.to_string())),
        None => (n.clone(), None),
    };
    let (path, query) = match before_fragment.split_once('?') {
        Some((p, q)) => (p.to_string(), Some(q.to_string())),
        None => (before_fragment, None),
    };
    let query: Vec<&str> = query
        .as_deref()
        .unwrap_or("")
        .split('&')
        .filter(|p| !p.is_empty())
        .filter(|p| {
            let key = percent_decode(p.split('=').next().unwrap_or(""), true).to_lowercase();
            !(key.starts_with("utm_") || NOISE_PARAMS.contains(&key.as_str()))
        })
        .collect();
    let fragment = fragment.and_then(|f| {
        let f = match f.find(":~:") {
            Some(i) => f[..i].to_string(),
            None => f,
        };
        (!f.is_empty()).then_some(f)
    });
    let mut out = path;
    if !query.is_empty() {
        out.push('?');
        out.push_str(&query.join("&"));
    }
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(&f);
    }
    out
}

#[cfg(test)]
mod tests;

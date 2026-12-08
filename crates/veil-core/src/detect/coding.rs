//! Developer secrets that aren't single tokens: database connection strings
//! (`database_url`, `jdbc_url`, `kv_connection_string`) and SSH public keys
//! (`ssh_public_key`).
//!
//! A connection string is covered whole: host, user, password and database
//! together say where your data lives and how to get in. With a password (or
//! an Azure account key) it's near certain; with only a remote host it's
//! still on at the default level; one pointing at this PC (`localhost`, a
//! Docker service name) is only hidden by Paranoid.

use std::ops::Range;
use std::sync::OnceLock;

use aho_corasick::AhoCorasick;
use regex::Regex;

use crate::category::Category;

use super::TextOrigin;
use super::checksum::base64_decode;
use super::context::Scan;
use super::secrets::is_placeholder;

const T_URL: u32 = 1 << 0;
const T_JDBC: u32 = 1 << 1;
const T_KV: u32 = 1 << 2;
const T_SSH: u32 = 1 << 3;

const TRIGGERS: &[(&str, u32)] = &[
    ("://", T_URL),
    ("jdbc:", T_JDBC),
    ("password=", T_KV),
    ("pwd=", T_KV),
    ("accountkey=", T_KV),
    ("sharedaccesskey=", T_KV),
    ("ssh-", T_SSH),
    ("ecdsa-sha2-", T_SSH),
];

struct Patterns {
    triggers: AhoCorasick,
    db_url: Regex,
    jdbc: Regex,
    ssh: Regex,
}

fn re(pattern: &str) -> Regex {
    // Built-in constant patterns; covered by `all_patterns_compile`.
    Regex::new(pattern).expect("built-in detector pattern")
}

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        triggers: AhoCorasick::builder()
            .ascii_case_insensitive(true)
            .build(TRIGGERS.iter().map(|(t, _)| *t))
            .expect("built-in trigger list"),
        db_url: re(concat!(
            r"(?i:postgres(?:ql)?|mysql|mysqlx|mariadb|mongodb(?:\+srv)?|rediss?|amqps?|mssql|",
            r"sqlserver|cockroachdb|clickhouse|couchbases?|neo4j(?:\+s|\+ssc)?|bolt|cassandra|",
            r"oracle|db2|snowflake|memcached|nats|kafka|influxdb|rabbitmq|libsql|surrealdb)",
            r#"://[^\s"'`<>]{3,1024}"#
        )),
        jdbc: re(r#"(?i:jdbc):[a-zA-Z0-9]+(?::[a-zA-Z0-9]+)*:[^\s"'`<>]{3,1024}"#),
        ssh: re(concat!(
            r"(ssh-rsa|ssh-dss|ssh-ed25519|ssh-ed448|ecdsa-sha2-nistp(?:256|384|521)|",
            r"sk-ssh-ed25519@openssh\.com|sk-ecdsa-sha2-nistp256@openssh\.com)",
            r"[ \t]+(AAAA[A-Za-z0-9+/]{20,}={0,3})(?:[ \t]+([^\s]{1,100}))?",
        )),
    })
}

pub(crate) fn scan(s: &mut Scan<'_>) {
    let p = patterns();
    let mut flags = 0u32;
    for m in p.triggers.find_overlapping_iter(s.text) {
        flags |= TRIGGERS[m.pattern().as_usize()].1;
    }
    if flags == 0 {
        return;
    }
    let mut found: Vec<(Range<usize>, f32, &'static str)> = Vec::new();
    if flags & T_URL != 0 {
        db_urls(s, &p.db_url, &mut found);
    }
    if flags & T_JDBC != 0 {
        jdbc(s, &p.jdbc, &mut found);
    }
    if flags & T_KV != 0 {
        kv_strings(s, &mut found);
    }
    for (r, conf, id) in found {
        s.push(r, Category::ConnectionString, conf, id);
    }
    if flags & T_SSH != 0 {
        ssh_keys(s, &p.ssh);
    }
}

fn trim_url(t: &str) -> &str {
    t.trim_end_matches(['.', ',', ';', ')', ']', '}', '\'', '"', '`', '>', '*'])
}

/// A password value that is really there (not a placeholder or a mask).
fn real_secret(v: &str) -> bool {
    !v.is_empty()
        && !is_placeholder(v)
        && !v.bytes().all(|b| b == b'*' || b == b'x' || b == b'X')
        && !matches!(
            v.to_ascii_lowercase().as_str(),
            "password" | "pass" | "pwd" | "secret" | "changeme"
        )
}

/// Hosts on this PC or a local Docker network.
fn local_host(host: &str) -> bool {
    let lower = host.to_ascii_lowercase();
    // "host,port" (SQL Server) and several "host1,host2" (Mongo) hosts.
    let h = lower.split(',').next().unwrap_or(&lower);
    let name = if let Some(inner) = h.strip_prefix('[') {
        // "[::1]:6379"
        inner.split(']').next().unwrap_or(inner)
    } else {
        h.rsplit_once(':').map_or(h, |(n, port)| {
            if port.bytes().all(|b| b.is_ascii_digit()) {
                n
            } else {
                h
            }
        })
    };
    name.is_empty()
        || name == "localhost"
        || name.starts_with("127.")
        || name == "::1"
        || name == "0.0.0.0"
        || name == "host.docker.internal"
        || name.ends_with(".local")
        || name.ends_with(".localhost")
        || !name.contains('.') && !name.contains(':')
}

/// Confidence for a connection: credentials, else where it points.
fn connection_confidence(password: bool, user: bool, host: &str) -> f32 {
    if password {
        0.95
    } else if local_host(host) {
        // Paranoid only.
        0.4
    } else if user {
        0.8
    } else {
        0.65
    }
}

/// `password=`/`pwd=` in a query string or `;`-list with a real value.
fn query_password(t: &str) -> bool {
    t.split(['?', '&', ';'])
        .filter_map(|kv| kv.split_once('='))
        .any(|(k, v)| {
            let k = k.trim().to_ascii_lowercase();
            matches!(k.as_str(), "password" | "pwd" | "pass" | "passwd") && real_secret(v)
        })
}

fn db_urls(s: &Scan<'_>, re: &Regex, found: &mut Vec<(Range<usize>, f32, &'static str)>) {
    for m in re.find_iter(s.text) {
        let t = trim_url(m.as_str());
        let r = m.start()..m.start() + t.len();
        if s.before(r.start)
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'+')
        {
            continue;
        }
        let Some((_, rest)) = t.split_once("://") else {
            continue;
        };
        let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
        let (userinfo, host) = match authority.rsplit_once('@') {
            Some((u, h)) => (Some(u), h),
            None => (None, authority),
        };
        let (user, pass) = match userinfo {
            Some(u) => match u.split_once(':') {
                Some((name, p)) => (!name.is_empty(), real_secret(p)),
                None => (!u.is_empty(), false),
            },
            None => (false, false),
        };
        if host.is_empty() {
            continue;
        }
        let conf = connection_confidence(pass || query_password(rest), user, host);
        found.push((r, conf, "database_url"));
    }
}

fn jdbc(s: &Scan<'_>, re: &Regex, found: &mut Vec<(Range<usize>, f32, &'static str)>) {
    for m in re.find_iter(s.text) {
        let t = trim_url(m.as_str());
        let r = m.start()..m.start() + t.len();
        if s.before(r.start).is_some_and(|b| b.is_ascii_alphanumeric()) {
            continue;
        }
        // jdbc:sqlserver://host:1433;user=..;password=..
        // jdbc:postgresql://host/db?user=..&password=..
        // jdbc:oracle:thin:scott/tiger@host:1521:orcl
        let after = t
            .split_once("//")
            .map_or_else(|| t.rsplit_once('@').map_or("", |(_, h)| h), |(_, h)| h);
        let host = after.split(['/', ';', '?', '@']).next().unwrap_or("");
        let oracle_creds = t
            .split_once("@")
            .and_then(|(before, _)| before.rsplit(':').next())
            .and_then(|c| c.split_once('/'))
            .is_some_and(|(_, p)| real_secret(p));
        let in_url_creds = t.split_once("//").is_some_and(|(_, rest)| {
            rest.split('/')
                .next()
                .and_then(|a| a.rsplit_once('@'))
                .and_then(|(u, _)| u.split_once(':'))
                .is_some_and(|(_, p)| real_secret(p))
        });
        let password = oracle_creds || in_url_creds || query_password(t);
        let user = t.to_ascii_lowercase().contains("user");
        let conf = connection_confidence(password, user, host);
        found.push((r, conf, "jdbc_url"));
    }
}

/// Keys that say a `;`-list is a connection string.
const SERVER_KEYS: &[&str] = &[
    "server",
    "data source",
    "datasource",
    "host",
    "hostname",
    "address",
    "addr",
    "network address",
    "accountname",
    "endpoint",
    "defaultendpointsprotocol",
    "initial catalog",
    "database",
    "uid",
    "user id",
    "userid",
    "user",
    "username",
    "port",
    "provider",
    "driver",
    "dsn",
];

/// `Server=...;Database=...;User Id=...;Password=...;` and Azure's
/// `DefaultEndpointsProtocol=...;AccountName=...;AccountKey=...`.
fn kv_strings(s: &Scan<'_>, found: &mut Vec<(Range<usize>, f32, &'static str)>) {
    let text = s.text;
    let b = s.bytes;
    let mut line_start = 0;
    while line_start < b.len() {
        let line_end = b[line_start..]
            .iter()
            .position(|&c| c == b'\n')
            .map_or(b.len(), |i| line_start + i);
        let line = &text[line_start..line_end];
        let lower = line.to_ascii_lowercase();
        if ["password=", "pwd=", "accountkey=", "sharedaccesskey="]
            .iter()
            .any(|k| lower.contains(k))
        {
            // Segments between quotes, backticks and other non-list bytes.
            for (seg_start, seg) in segments(line) {
                if let Some((r, conf)) = kv_list(seg) {
                    let base = line_start + seg_start;
                    found.push((base + r.start..base + r.end, conf, "kv_connection_string"));
                }
            }
        }
        line_start = line_end + 1;
    }
}

/// Split a line at quotes and backticks.
fn segments(line: &str) -> Vec<(usize, &str)> {
    let mut out = Vec::new();
    let mut start = 0;
    for (i, c) in line.char_indices() {
        if matches!(c, '"' | '\'' | '`') {
            if i > start {
                out.push((start, &line[start..i]));
            }
            start = i + 1;
        }
    }
    if start < line.len() {
        out.push((start, &line[start..]));
    }
    out
}

/// The `key=value;` run in `seg` holding a secret key, if it's a connection
/// string: its range in `seg` and confidence.
fn kv_list(seg: &str) -> Option<(Range<usize>, f32)> {
    // Pieces split at ';' with their offsets.
    let mut pieces: Vec<(usize, &str)> = Vec::new();
    let mut at = 0;
    for piece in seg.split(';') {
        pieces.push((at, piece));
        at += piece.len() + 1;
    }
    let is_pair = |p: &str| {
        p.split_once('=').is_some_and(|(k, _)| {
            let k = k.trim();
            let k = k.rsplit([' ', '\t', ':', ',']).next().unwrap_or(k);
            (1..=40).contains(&k.len())
                && k.bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b' ' | b'_' | b'.' | b'-'))
        })
    };
    let key_of = |p: &str| {
        p.split_once('=')
            .map(|(k, _)| k.trim().to_ascii_lowercase())
            .unwrap_or_default()
    };
    let secret = pieces.iter().position(|(_, p)| {
        let k = key_of(p);
        let k = k
            .rsplit([' ', '\t', ':', ','])
            .next()
            .unwrap_or(&k)
            .to_string();
        matches!(
            k.as_str(),
            "password" | "pwd" | "accountkey" | "sharedaccesskey"
        ) || k.ends_with(" password")
    })?;
    let mut first = secret;
    while first > 0 && is_pair(pieces[first - 1].1) {
        first -= 1;
    }
    let mut last = secret;
    while last + 1 < pieces.len() && is_pair(pieces[last + 1].1) {
        last += 1;
    }
    if last == first {
        return None;
    }
    let keys: Vec<String> = pieces[first..=last]
        .iter()
        .map(|(_, p)| key_of(p))
        .collect();
    if !keys.iter().any(|k| {
        let k = k.rsplit([' ', '\t', ':', ',']).next().unwrap_or(k);
        SERVER_KEYS.contains(&k) || SERVER_KEYS.iter().any(|s| k.ends_with(s))
    }) {
        return None;
    }
    // The first pair may sit after a word ("conn: Server=..."): start at its key.
    let (off, p) = pieces[first];
    let key_start = p
        .split_once('=')
        .map(|(k, _)| {
            let trimmed = k.trim_end();
            let word = trimmed
                .rsplit([' ', '\t', ':', ','])
                .next()
                .unwrap_or(trimmed);
            // Multi-word keys ("Data Source", "User Id") keep their words.
            let multi = SERVER_KEYS
                .iter()
                .find(|s| s.contains(' ') && trimmed.to_ascii_lowercase().ends_with(*s));
            trimmed.len() - multi.map_or(word.len(), |s| s.len())
        })
        .unwrap_or(0);
    let start = off + key_start;
    let (loff, lp) = pieces[last];
    let end = loff + lp.trim_end().len();
    let value = pieces[secret]
        .1
        .split_once('=')
        .map_or("", |(_, v)| v.trim());
    let conf = if real_secret(value) { 0.95 } else { 0.5 };
    (start < end).then_some((start..end, conf))
}

fn ssh_keys(s: &mut Scan<'_>, re: &Regex) {
    let text = s.text;
    let mut found: Vec<(Range<usize>, f32)> = Vec::new();
    for caps in re.captures_iter(text) {
        let (Some(kind), Some(body)) = (caps.get(1), caps.get(2)) else {
            continue;
        };
        if s.before(kind.start())
            .is_some_and(|b| b.is_ascii_alphanumeric() || b == b'-')
            || s.at(body.end()).is_some_and(|b| b.is_ascii_alphanumeric())
        {
            continue;
        }
        // The blob starts with its own key type, length-prefixed.
        let inner = kind.as_str().as_bytes();
        let conf = match base64_decode(body.as_str().as_bytes()) {
            Some(d)
                if d.len() > 4 + inner.len()
                    && d[..4] == (inner.len() as u32).to_be_bytes()
                    && &d[4..4 + inner.len()] == inner =>
            {
                0.95
            }
            // OCR damage: the shape is right but the blob doesn't decode.
            None if s.origin == TextOrigin::Ocr && body.as_str().len() >= 60 => 0.75,
            _ => continue,
        };
        // The comment is usually "user@host" or an email.
        let end = caps.get(3).map_or(body.end(), |c| c.end());
        found.push((body.start()..end, conf));
    }
    for (r, conf) in found {
        s.push(r, Category::SshPublicKey, conf, "ssh_public_key");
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
    fn local_hosts() {
        assert!(local_host("localhost:5432"));
        assert!(local_host("127.0.0.1"));
        assert!(local_host("db"));
        assert!(local_host("[::1]:6379"));
        assert!(!local_host("db.example-corp.net:5432"));
        assert!(!local_host("203.0.113.7"));
    }

    #[test]
    fn kv_lists() {
        let (r, conf) =
            kv_list("Server=tcp:db.example.net,1433;Database=app;User Id=sa;Password=Fake-Pa55;")
                .unwrap();
        assert_eq!(conf, 0.95);
        assert_eq!(r.start, 0);
        assert!(kv_list("Password=hunter2").is_none());
        assert!(kv_list("color=red;Password=x1y2z3").is_none());
        let (_, weak) = kv_list("Server=db.example.net;Password=;").unwrap();
        assert_eq!(weak, 0.5);
    }
}

//! Games: where your server is and how to get into your lobby.
//!
//! `game_server`:
//! - `cfx_join`: FiveM `cfx.re/join/<code>` links.
//! - `connect_command`: a console `connect <host[:port]>` (FiveM's F8,
//!   Source and GoldSrc consoles, `+connect` launch options), at a line or
//!   command start.
//! - `steam_connect`: `steam://connect/<host:port>[/password]`.
//! - `minecraft_server`: a host after "Server Address" / "server-ip" style
//!   labels, or any host on Minecraft's ports (25565, 19132).
//! - `server_password`: server password cvars (`sv_password`,
//!   `rcon_password`...) and a `password <x>` straight after a connect.
//!   "Server password: x" is already a `password_assignment`.
//!
//! `lobby_code`:
//! - `lobby_code`: a code right after "lobby code", "party code", "match
//!   code", "room code", "custom game code"... Codes are uppercase letters
//!   and digits (or contain a digit); "matchmaking key" labels (Fortnite's
//!   custom keys) take any short word.
//! - `roblox_private_server`: private server links.
//! - `steam_lobby`: `steam://joinlobby/...` links.

use std::ops::Range;
use std::sync::OnceLock;

use aho_corasick::AhoCorasick;
use regex::Regex;

use crate::category::Category;

use super::context::Scan;
use super::secrets::is_placeholder;

struct Patterns {
    /// `LOBBY_LABELS`, then `SERVER_ADDRESS_LABELS`.
    labels: AhoCorasick,
    cfx: Regex,
    connect: Regex,
    steam_connect: Regex,
    host: Regex,
    mc_port: Regex,
    cvar_password: Regex,
    connect_password: Regex,
    roblox: Regex,
    steam_lobby: Regex,
}

fn re(pattern: &str) -> Regex {
    // Built-in constant patterns; covered by `all_patterns_compile`.
    Regex::new(pattern).expect("built-in detector pattern")
}

/// A server address: IPv4, bracketed IPv6 or a host name, optional port.
const HOST: &str = concat!(
    r"(?:[0-9]{1,3}(?:\.[0-9]{1,3}){3}|\[[0-9A-Fa-f:.]{2,45}\]|",
    r"(?:[A-Za-z0-9](?:[A-Za-z0-9\-]{0,61}[A-Za-z0-9])?\.)+[A-Za-z]{2,24})(?::[0-9]{2,5})?"
);

fn patterns() -> &'static Patterns {
    static P: OnceLock<Patterns> = OnceLock::new();
    P.get_or_init(|| Patterns {
        labels: AhoCorasick::builder()
            .build(
                LOBBY_LABELS
                    .iter()
                    .map(|(l, _)| *l)
                    .chain(SERVER_ADDRESS_LABELS.iter().copied()),
            )
            .expect("built-in label list"),
        cfx: re(r"(?i:(?:https?://)?cfx\.re/join/)[A-Za-z0-9]{4,8}(?-u:\b)"),
        connect: re(&format!(
            r#"(?im)(?:^|[;>\]\s"'+])[ \t]*connect[ \t]+["']?({HOST}|(?i:cfx\.re/join/)[A-Za-z0-9]{{4,8}})(?-u:\b)"#
        )),
        steam_connect: re(r#"(?i:steam://(?:connect|run/[0-9]+//\+connect%20))/?([^\s"'<>]{3,200})"#),
        host: re(&format!(r"^{HOST}(?-u:\b)")),
        mc_port: re(HOST),
        cvar_password: re(concat!(
            r#"(?i)(?:^|[\s;"'+])(?:set[ \t]+|setr[ \t]+|sets[ \t]+)?"#,
            r#"(sv_password|rcon_password|sv_joinpassword|server_password|server-password|game_password|"#,
            r#"join_password|serverpassword|rconpassword)[ \t]*[ =:][ \t]*["']?([^\s"';]{1,64})"#
        )),
        connect_password: re(r#"(?i);[ \t]*\+?password[ \t]+["']?([^\s"';]{1,64})|\+password[ \t]+["']?([^\s"';]{1,64})"#),
        roblox: re(concat!(
            r"(?i:(?:https?://)?(?:www\.)?roblox\.com/)(?:games/[0-9]+[^\s?]*\?privateServerLinkCode=[A-Za-z0-9_\-]{8,}|",
            r"share\?code=[A-Za-z0-9]{8,}&type=Server)",
        )),
        steam_lobby: re(r"(?i:steam://joinlobby/)[0-9]+/[0-9]+(?:/[0-9]+)?"),
    })
}

pub(crate) fn scan(s: &mut Scan<'_>) {
    let lower = &s.lower;
    let has = |needle: &[u8]| lower.windows(needle.len()).any(|w| w == needle);
    let mut servers: Vec<(Range<usize>, f32, &'static str)> = Vec::new();
    let mut lobbies: Vec<(Range<usize>, f32, &'static str)> = Vec::new();
    let p = patterns();
    let text = s.text;
    if has(b"cfx.re") {
        for m in p.cfx.find_iter(text) {
            servers.push((m.range(), 0.95, "cfx_join"));
        }
    }
    if has(b"connect") {
        connects(s, p, &mut servers);
    }
    if has(b"password") {
        server_passwords(s, p, &mut servers);
    }
    if s.has_digit || has(b"server") {
        minecraft(s, p, &mut servers);
    }
    if has(b"roblox.com") {
        for m in p.roblox.find_iter(text) {
            lobbies.push((m.range(), 0.95, "roblox_private_server"));
        }
    }
    if has(b"joinlobby") {
        for m in p.steam_lobby.find_iter(text) {
            lobbies.push((m.range(), 0.95, "steam_lobby"));
        }
    }
    lobby_codes(s, p, &mut lobbies);
    for (r, conf, id) in servers {
        s.push(r, Category::GameServer, conf, id);
    }
    for (r, conf, id) in lobbies {
        s.push(r, Category::LobbyCode, conf, id);
    }
}

/// Is a host this PC? Then it's only hidden at Paranoid (0.4).
fn local(host: &str) -> bool {
    let h = host.to_ascii_lowercase();
    let name = h.split(':').next().unwrap_or(&h);
    name == "localhost" || name.starts_with("127.") || name == "0.0.0.0" || h.starts_with("[::1]")
}

/// Host-shaped words that are really file names.
fn file_like(host: &str) -> bool {
    const EXT: &[&str] = &[
        "jar",
        "json",
        "txt",
        "exe",
        "dll",
        "properties",
        "yml",
        "yaml",
        "cfg",
        "lua",
        "js",
        "ts",
        "log",
        "png",
        "jpg",
        "zip",
        "toml",
        "ini",
        "xml",
        "md",
        "rs",
        "py",
        "sh",
        "bat",
    ];
    let name = host.split(':').next().unwrap_or(host);
    let tld = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    EXT.contains(&tld.as_str())
}

/// Could this be a server people connect to? IPs always; names need a
/// country code or a top-level domain game servers use, so code like
/// `connect self.client` isn't one.
fn plausible_host(host: &str) -> bool {
    const TLDS: &[&str] = &[
        "com", "net", "org", "gg", "io", "co", "xyz", "info", "biz", "me", "tv", "online", "site",
        "games", "game", "fun", "club", "host", "server", "network", "cloud", "dev", "app", "pro",
        "top", "live", "world", "zone", "space", "tech", "store", "link", "one", "icu", "vip",
        "rocks", "life", "city", "land", "plus", "team", "studio", "lol", "wtf", "red", "blue",
    ];
    if host.starts_with(|c: char| c.is_ascii_digit() || c == '[') {
        return true;
    }
    let name = host.split(':').next().unwrap_or(host);
    let tld = name.rsplit('.').next().unwrap_or("").to_ascii_lowercase();
    !file_like(host) && (tld.len() == 2 || TLDS.contains(&tld.as_str()))
}

fn connects(s: &Scan<'_>, p: &Patterns, out: &mut Vec<(Range<usize>, f32, &'static str)>) {
    let text = s.text;
    for caps in p.connect.captures_iter(text) {
        let Some(target) = caps.get(1) else { continue };
        let t = target.as_str();
        if !plausible_host(t) {
            continue;
        }
        let conf = if local(t) { 0.4 } else { 0.9 };
        out.push((target.range(), conf, "connect_command"));
    }
    for caps in p.steam_connect.captures_iter(text) {
        if let Some(target) = caps.get(1) {
            out.push((target.range(), 0.95, "steam_connect"));
        }
    }
}

fn server_passwords(s: &Scan<'_>, p: &Patterns, out: &mut Vec<(Range<usize>, f32, &'static str)>) {
    let text = s.text;
    for caps in p.cvar_password.captures_iter(text) {
        let Some(v) = caps.get(2) else { continue };
        if !is_placeholder(v.as_str()) && !v.as_str().eq_ignore_ascii_case("changeme") {
            out.push((v.range(), 0.9, "server_password"));
        }
    }
    for caps in p.connect_password.captures_iter(text) {
        let Some(v) = caps.get(1).or_else(|| caps.get(2)) else {
            continue;
        };
        // "; password x" only counts right after a connect on the same line.
        let line_start = text[..v.start()].rfind('\n').map_or(0, |i| i + 1);
        let line = text[line_start..v.start()].to_ascii_lowercase();
        if line.contains("connect") && !is_placeholder(v.as_str()) {
            out.push((v.range(), 0.9, "server_password"));
        }
    }
}

const SERVER_ADDRESS_LABELS: &[&str] = &[
    "server address",
    "server ip",
    "server-ip",
    "serverip",
    "server host",
    "server-host",
    "server hostname",
    "realm address",
];

fn minecraft(s: &Scan<'_>, p: &Patterns, out: &mut Vec<(Range<usize>, f32, &'static str)>) {
    let text = s.text;
    let b = s.bytes;
    // Hosts on Minecraft's ports, anywhere.
    if text.contains(":25565") || text.contains(":19132") {
        for m in p.mc_port.find_iter(text) {
            let t = m.as_str();
            if (t.ends_with(":25565") || t.ends_with(":19132"))
                && !s
                    .before(m.start())
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == b'.')
                && !local(t)
            {
                out.push((m.range(), 0.85, "minecraft_server"));
            }
        }
    }
    // A host right after a server-address label.
    for m in p.labels.find_overlapping_iter(s.lower.as_slice()) {
        if m.pattern().as_usize() < LOBBY_LABELS.len() {
            continue;
        }
        let (start, end) = (m.start(), m.end());
        if start > 0 && s.lower[start - 1].is_ascii_alphanumeric() {
            continue;
        }
        let mut pos = end;
        while pos < b.len()
            && pos - end < 12
            && matches!(
                b[pos],
                b' ' | b'\t' | b':' | b'=' | b'\n' | b'\r' | b'"' | b'\''
            )
        {
            pos += 1;
        }
        if pos == end || pos >= b.len() || !text.is_char_boundary(pos) {
            continue;
        }
        if let Some(h) = p.host.find(&text[pos..]) {
            let host = h.as_str();
            if plausible_host(host) {
                let conf = if local(host) { 0.4 } else { 0.85 };
                out.push((pos..pos + h.end(), conf, "minecraft_server"));
            }
        }
    }
}

/// Labels for lobby codes. `true`: the code may be any short word
/// (custom matchmaking keys are chosen by the host).
const LOBBY_LABELS: &[(&str, bool)] = &[
    ("lobby code", false),
    ("lobby id", false),
    ("lobby key", false),
    ("party code", false),
    ("party id", false),
    ("party key", false),
    ("match code", false),
    ("private match code", false),
    ("custom game code", false),
    ("custom match code", false),
    ("custom code", false),
    ("room code", false),
    ("room id", false),
    ("game code", false),
    ("game pin", false),
    ("join code", false),
    ("session code", false),
    ("squad code", false),
    ("server code", false),
    ("tournament code", false),
    ("matchmaking key", true),
    ("custom key", true),
    ("lobby password", true),
    ("match password", true),
    ("room password", true),
];

/// Words that follow a lobby label without being a code.
const UI_WORDS: &[&str] = &[
    "copy",
    "copied",
    "hidden",
    "hide",
    "show",
    "join",
    "enter",
    "none",
    "invalid",
    "expired",
    "required",
    "here",
    "below",
    "above",
    "generate",
    "generated",
    "reset",
    "the",
    "your",
    "a",
    "an",
    "and",
    "or",
    "to",
    "for",
    "is",
    "was",
    "will",
    "not",
    "set",
    "off",
    "on",
    "share",
    "create",
    "new",
    "optional",
    "private",
    "public",
    "code",
    "key",
    "id",
];

fn lobby_codes(s: &Scan<'_>, p: &Patterns, out: &mut Vec<(Range<usize>, f32, &'static str)>) {
    let lower = &s.lower;
    let b = s.bytes;
    let text = s.text;
    for m in p.labels.find_overlapping_iter(lower.as_slice()) {
        let Some(&(_, free_form)) = LOBBY_LABELS.get(m.pattern().as_usize()) else {
            continue;
        };
        let start = m.start();
        let mut end = m.end();
        if lower.get(end) == Some(&b's') {
            end += 1;
        }
        if (start > 0 && lower[start - 1].is_ascii_alphanumeric())
            || lower.get(end).is_some_and(|c| c.is_ascii_alphanumeric())
        {
            continue;
        }
        // Separators, then maybe "is".
        let mut pos = end;
        while pos < b.len()
            && pos - end < 8
            && matches!(
                b[pos],
                b' ' | b'\t' | b':' | b'=' | b'-' | b'#' | b'\n' | b'\r'
            )
        {
            pos += 1;
        }
        let gap_short = pos - end <= 6;
        if lower.get(pos..pos + 3) == Some(b"is ") {
            pos += 3;
        }
        let tok_start = pos;
        while pos < b.len() && (b[pos].is_ascii_alphanumeric() || b[pos] == b'-' || b[pos] == b'_')
        {
            pos += 1;
        }
        let tok_end = tok_start + text[tok_start..pos].trim_end_matches(['-', '_']).len();
        if tok_end <= tok_start {
            continue;
        }
        let t = &text[tok_start..tok_end];
        if s.at(tok_end).is_some_and(|c| c >= 0x80)
            || UI_WORDS.contains(&t.to_ascii_lowercase().as_str())
        {
            continue;
        }
        let alnum = t.bytes().filter(u8::is_ascii_alphanumeric).count();
        let digit = t.bytes().any(|c| c.is_ascii_digit());
        let upper_only = !t.bytes().any(|c| c.is_ascii_lowercase());
        let ok = if free_form {
            (3..=24).contains(&alnum) && !is_placeholder(t)
        } else {
            (4..=16).contains(&alnum) && (digit || upper_only)
        };
        if ok {
            let conf = if gap_short { 0.85 } else { 0.7 };
            out.push((tok_start..tok_end, conf, "lobby_code"));
        }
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
    fn hosts() {
        assert!(local("localhost:30120"));
        assert!(local("127.0.0.1:27015"));
        assert!(!local("play.example-mc.net"));
        assert!(file_like("server.properties"));
        assert!(!file_like("mc.example-mc.net:25565"));
        assert!(plausible_host("play.example-rp.net:30120"));
        assert!(plausible_host("203.0.113.5:27015"));
        assert!(!plausible_host("self.client"));
    }
}

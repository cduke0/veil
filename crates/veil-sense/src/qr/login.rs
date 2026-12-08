//! Which QR codes sign someone in or link a device.
//!
//! A login QR code is a live key to an account: whoever scans it (or
//! whoever a scammer talks into scanning theirs) gets signed in or gets a
//! device linked. This list says what such codes hold. Payloads are matched
//! in memory and dropped; nothing here keeps or logs them.
//!
//! Matching works on whatever part of the payload could be read, so a code
//! that was read only partly still counts when its start says it's a login.

/// Payloads that start with one of these are login or device-link codes.
const PREFIXES: &[&str] = &[
    // Telegram's QR login on desktop and web.
    "tg://login",
    // Signal's "link a device" code.
    "sgnl://linkdevice",
    "tsdevice:",
    // Authenticator setup and export codes hold the 2FA secret itself.
    "otpauth://",
    "otpauth-migration://",
    // LINE's QR login.
    "line://au/q/",
    // MetaMask's mobile sync code.
    "metamask-sync:",
    // WeChat's app login link.
    "weixin://",
];

/// Payloads that contain one of these (lowercase) are login codes.
const CONTAINS: &[&str] = &[
    // Discord's QR login ("remote auth"), any Discord host.
    "discord.com/ra/",
    "discordapp.com/ra/",
    // Steam's QR sign-in.
    "s.team/q/",
    // WeChat web login.
    "login.weixin.qq.com/l/",
    // LINE's QR login as a web link.
    "line.me/r/au/q/",
    // Microsoft and Xbox device sign-in.
    "microsoft.com/devicelogin",
    "microsoft.com/link",
    "aka.ms/remoteconnect",
    // Roblox Quick Login.
    "roblox.com/crossdevicelogin",
    // TV and console activation pages.
    "twitch.tv/activate",
    "youtube.com/activate",
    "google.com/device",
    "primevideo.com/mytv",
    "amazon.com/code",
    "disneyplus.com/begin",
];

/// Hosts whose codes are logins when the path talks about signing in.
const LOGIN_HOSTS: &[&str] = &[
    "battle.net",
    "blizzard.com",
    "epicgames.com",
    "playstation.com",
    "ea.com",
    "ubisoft.com",
    "riotgames.com",
    "whatsapp.com",
    "web.whatsapp.com",
    "instagram.com",
    "facebook.com",
    "tiktok.com",
    "netflix.com",
    "spotify.com",
    "steampowered.com",
    "steamcommunity.com",
];

/// Words in a path or query that mean signing in or linking a device.
const LOGIN_WORDS: &[&str] = &[
    "login", "log-in", "signin", "sign-in", "auth", "qr", "activate", "device", "link", "pair",
    "verify", "session", "token",
];

/// Does this payload sign someone in or link a device?
pub(crate) fn is_login(payload: &[u8]) -> bool {
    let text: String = payload
        .iter()
        .map(|&b| (b as char).to_ascii_lowercase())
        .collect();
    let text = text.trim();
    if PREFIXES.iter().any(|p| text.starts_with(p)) || CONTAINS.iter().any(|p| text.contains(p)) {
        return true;
    }
    if whatsapp_link(text) || wallet_connect(text) || wifi_with_password(text) {
        return true;
    }
    login_url(text)
}

/// Wi-Fi join codes carry the network's password (`WIFI:...;P:<password>;`).
fn wifi_with_password(text: &str) -> bool {
    text.starts_with("wifi:")
        && text[5..]
            .split(';')
            .any(|f| f.strip_prefix("p:").is_some_and(|p| !p.is_empty()))
}

/// WhatsApp's "link a device" code: `2@<ref>,<key>,<key>,<secret>` (the
/// first digit is a format version), base64 parts.
fn whatsapp_link(text: &str) -> bool {
    let b = text.as_bytes();
    b.len() > 20
        && b[0].is_ascii_digit()
        && b[1] == b'@'
        && text.matches(',').count() >= 3
        && b.iter()
            .all(|c| c.is_ascii_alphanumeric() || b"+/=,@_-".contains(c))
}

/// WalletConnect pairing codes connect a crypto wallet: `wc:<topic>@<n>?...`.
fn wallet_connect(text: &str) -> bool {
    text.starts_with("wc:") && text.contains('@')
}

/// A web address on a known account host whose path or query is about
/// signing in, or any address whose path says "login" next to a token-like
/// part (a long mix of letters and digits).
fn login_url(text: &str) -> bool {
    let rest = match text.split_once("://") {
        Some((scheme, rest))
            if scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+.-".contains(c)) =>
        {
            rest
        }
        _ => text,
    };
    let (host, path) = match rest.find(['/', '?', '#']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let host = host.rsplit('@').next().unwrap_or(host);
    let host = host.split(':').next().unwrap_or(host);
    if path.is_empty() || !host.contains('.') {
        return false;
    }
    let words = |p: &str| LOGIN_WORDS.iter().any(|w| p.contains(w));
    let known = LOGIN_HOSTS
        .iter()
        .any(|h| host == *h || host.ends_with(&format!(".{h}")));
    if known && words(path) {
        return true;
    }
    let strong = [
        "login",
        "signin",
        "sign-in",
        "qrlogin",
        "qr-login",
        "remote-auth",
        "remoteauth",
    ];
    strong.iter().any(|w| path.contains(w)) && has_token(path)
}

/// A part of at least 16 letters and digits, with both in it.
fn has_token(path: &str) -> bool {
    path.split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
        .any(|part| {
            part.len() >= 16
                && part.chars().any(|c| c.is_ascii_digit())
                && part.chars().any(|c| c.is_ascii_alphabetic())
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_login_codes() {
        let yes = [
            "https://discord.com/ra/fAkE0fIngErPr1ntxxxxxxxxxxxxxxxxxxxxxxxxxxxx",
            "https://ptb.discord.com/ra/abc",
            "HTTPS://DISCORDAPP.COM/RA/ABC",
            "tg://login?token=ZmFrZS10b2tlbi1mb3ItdGVzdHM",
            "https://s.team/q/1/1234567890123456789",
            "2@fakeRefValue0000000000,fakeKeyAAAA=,fakeIdBBBB=,fakeSecretCCCC=",
            "otpauth://totp/Example:alice@example.test?secret=JBSWY3DPEHPK3PXP&issuer=Example",
            "otpauth-migration://offline?data=ZmFrZQ",
            "sgnl://linkdevice?uuid=fake&pub_key=fake",
            "wc:7f6e5d4c3b2a1908@2?relay-protocol=irc&symKey=fake",
            "https://account.battle.net/login/qr?code=FAKE",
            "https://www.epicgames.com/activate?userCode=FAKE1234",
            "https://example.test/qr-login?session=a1b2c3d4e5f6a7b8c9d0",
            "https://login.weixin.qq.com/l/fakeuuid==",
            "https://microsoft.com/devicelogin",
            "WIFI:S:FakeNet;T:WPA;P:fakepassword;;",
            "https://line.me/R/au/q/FAKEtoken",
            "https://www.primevideo.com/mytv",
        ];
        for s in yes {
            assert!(is_login(s.as_bytes()), "{s}");
        }
    }

    #[test]
    fn ordinary_codes_are_not_logins() {
        let no = [
            "https://example.test/menu",
            "https://example.test/login",
            "https://shop.example.test/item/12345",
            "WIFI:S:FakeNet;T:nopass;;",
            "BEGIN:VCARD\nFN:Test Person\nEND:VCARD",
            "hello world",
            "https://www.epicgames.com/store/p/fake-game",
            "https://discord.gg/fakeinvite",
            "1234567890",
            "",
        ];
        for s in no {
            assert!(!is_login(s.as_bytes()), "{s}");
        }
    }

    #[test]
    fn a_partly_read_payload_still_counts() {
        // Only the start could be read: the rest is garbage bytes.
        let mut p = b"https://discord.com/ra/".to_vec();
        p.extend([0xff, 0x00, 0x13, 0x80]);
        assert!(is_login(&p));
    }
}

//! Browser address bars: which windows are browsers, how to recognise the
//! address bar without localized names, and how to turn what it displays
//! into a URL the site rules can match.
//!
//! Address bar text is private: never log it.

use veil_core::apps::AppClass;
use veil_core::scene::AppIdentity;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum BrowserFamily {
    /// Chrome, Edge, Brave, Opera, Opera GX, Vivaldi, Arc, Yandex, Chromium...
    Chromium,
    /// Firefox, LibreWolf, Zen, Waterfox, Floorp, Tor/Mullvad Browser...
    Gecko,
}

/// How sure we are that a window is a browser.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BrowserGuess {
    /// Known browser: always look for its address bar.
    Known(BrowserFamily),
    /// Same window class as a browser (e.g. an Electron app): probe its
    /// toolbar once, cheaply, and remember the answer per executable.
    Maybe(BrowserFamily),
}

/// Executables of Chromium-based browsers.
const CHROMIUM_EXES: &[&str] = &[
    "chrome.exe",
    "msedge.exe",
    "brave.exe",
    "opera.exe",
    "opera_gx.exe",
    "vivaldi.exe",
    "arc.exe",
    "browser.exe", // Yandex
    "chromium.exe",
    "thorium.exe",
    "iridium.exe",
    "whale.exe",
    "comet.exe",
    "dia.exe",
    "sidekick.exe",
    "maxthon.exe",
    "cent.exe",
    "slimjet.exe",
    "epic.exe",
    "coccoc.exe",
    "360chrome.exe",
    "qqbrowser.exe",
    "ucbrowser.exe",
    "srware iron.exe",
    "iron.exe",
];

/// Executables of Gecko-based browsers.
const GECKO_EXES: &[&str] = &[
    "firefox.exe",
    "librewolf.exe",
    "zen.exe",
    "waterfox.exe",
    "floorp.exe",
    "mullvadbrowser.exe",
    "palemoon.exe",
    "basilisk.exe",
    "seamonkey.exe",
    "mercury.exe",
    "ablaze.exe",
];

/// Chromium's views class for the omnibox text field (UIA ClassName). Not
/// localized.
pub const CHROMIUM_OMNIBOX_CLASS: &str = "OmniboxViewViews";
/// The DOM id of Firefox's URL input (exposed as UIA AutomationId). Not
/// localized.
pub const GECKO_URLBAR_ID: &str = "urlbar-input";

/// Is this window a (possible) browser?
pub fn browser_guess(app: &AppIdentity, class: AppClass) -> Option<BrowserGuess> {
    let exe = app.exe.as_str();
    if CHROMIUM_EXES.contains(&exe) {
        return Some(BrowserGuess::Known(BrowserFamily::Chromium));
    }
    if GECKO_EXES.contains(&exe) {
        return Some(BrowserGuess::Known(BrowserFamily::Gecko));
    }
    let family = match app.class.as_str() {
        "MozillaWindowClass" => Some(BrowserFamily::Gecko),
        c if c.starts_with("Chrome_WidgetWin_") => Some(BrowserFamily::Chromium),
        _ => None,
    };
    match (class, family) {
        (AppClass::Browser, Some(f)) => Some(BrowserGuess::Known(f)),
        // veil-core says browser but the class is unusual: try the generic
        // address-bar heuristic as Chromium-like.
        (AppClass::Browser, None) => Some(BrowserGuess::Known(BrowserFamily::Chromium)),
        (_, Some(f)) => Some(BrowserGuess::Maybe(f)),
        (_, None) => None,
    }
}

/// Schemes browsers show literally in the address bar.
const SCHEMES: &[&str] = &[
    "http://",
    "https://",
    "file://",
    "ftp://",
    "chrome://",
    "chrome-extension://",
    "edge://",
    "brave://",
    "opera://",
    "vivaldi://",
    "arc://",
    "about:",
    "moz-extension://",
    "view-source:",
    "data:",
];

const MAX_URL_LEN: usize = 4096;

/// Turn the address bar's display text into a URL, or `None` when it isn't
/// one (empty, or the user is typing a search).
///
/// - Chromium hides `https://` (and sometimes `www.`); add `https://` back.
/// - Internal pages (`chrome://`, `edge://`, `about:`...) keep their scheme.
/// - Scheme and host are lowercased; path and query are kept as shown.
pub fn normalize_address_text(raw: &str) -> Option<String> {
    let text: String = raw.trim().chars().filter(|c| !is_invisible(*c)).collect();
    let text = text.trim();
    if text.is_empty() || text.len() > MAX_URL_LEN || text.chars().any(char::is_whitespace) {
        return None;
    }
    let lower = text.to_ascii_lowercase();
    if let Some(scheme) = SCHEMES.iter().find(|s| lower.starts_with(**s)) {
        let rest = &text[scheme.len()..];
        if rest.is_empty() {
            return None;
        }
        if scheme.ends_with("//") && !scheme.starts_with("file") {
            let (host, tail) = split_host(rest);
            if host.is_empty() {
                return None;
            }
            return Some(format!("{scheme}{}{tail}", host.to_lowercase()));
        }
        return Some(format!("{scheme}{rest}"));
    }
    // Chromium shows local files as a bare drive path ("C:/Users/...").
    let bytes = text.as_bytes();
    if bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'/' | b'\\')
    {
        return Some(format!("file:///{}", text.replace('\\', "/")));
    }
    if lower.contains("://") {
        // Some other scheme: keep it as is, lowercase the scheme.
        let (scheme, rest) = text.split_once("://")?;
        if scheme.is_empty()
            || !scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
        {
            return None;
        }
        let (host, tail) = split_host(rest);
        return Some(format!(
            "{}://{}{tail}",
            scheme.to_ascii_lowercase(),
            host.to_lowercase()
        ));
    }
    // No scheme: must look like host[:port][/...].
    let (host, tail) = split_host(text);
    if !looks_like_host(host) {
        return None;
    }
    Some(format!("https://{}{tail}", host.to_lowercase()))
}

/// Split "host:port/path?q" into ("host:port", "/path?q").
fn split_host(s: &str) -> (&str, &str) {
    match s.find(['/', '?', '#']) {
        Some(i) => (&s[..i], &s[i..]),
        None => (s, ""),
    }
}

fn looks_like_host(host_port: &str) -> bool {
    let host_port = host_port.rsplit('@').next().unwrap_or(host_port);
    // [ipv6]:port
    if host_port.starts_with('[') {
        return host_port.contains(']');
    }
    let host = match host_port.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => h,
        Some(_) => return false,
        None => host_port,
    };
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    if !host.contains('.') || host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return false;
    }
    host.chars()
        .all(|c| c.is_alphanumeric() || c == '-' || c == '.' || c == '_')
}

fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{200B}'..='\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{FEFF}'
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app(exe: &str, class: &str) -> AppIdentity {
        AppIdentity {
            exe: exe.into(),
            title: String::new(),
            class: class.into(),
        }
    }

    #[test]
    fn known_browsers() {
        for exe in [
            "chrome.exe",
            "msedge.exe",
            "brave.exe",
            "opera.exe",
            "vivaldi.exe",
            "arc.exe",
        ] {
            assert_eq!(
                browser_guess(&app(exe, "Chrome_WidgetWin_1"), AppClass::Other),
                Some(BrowserGuess::Known(BrowserFamily::Chromium)),
                "{exe}"
            );
        }
        for exe in ["firefox.exe", "librewolf.exe", "zen.exe", "waterfox.exe"] {
            assert_eq!(
                browser_guess(&app(exe, "MozillaWindowClass"), AppClass::Other),
                Some(BrowserGuess::Known(BrowserFamily::Gecko)),
                "{exe}"
            );
        }
    }

    #[test]
    fn unknown_engines_by_window_class() {
        assert_eq!(
            browser_guess(&app("discord.exe", "Chrome_WidgetWin_1"), AppClass::Other),
            Some(BrowserGuess::Maybe(BrowserFamily::Chromium))
        );
        assert_eq!(
            browser_guess(&app("newfox.exe", "MozillaWindowClass"), AppClass::Other),
            Some(BrowserGuess::Maybe(BrowserFamily::Gecko))
        );
        assert_eq!(
            browser_guess(
                &app("newbrowser.exe", "Chrome_WidgetWin_1"),
                AppClass::Browser
            ),
            Some(BrowserGuess::Known(BrowserFamily::Chromium))
        );
        assert_eq!(
            browser_guess(&app("notepad.exe", "Notepad"), AppClass::Other),
            None
        );
    }

    #[test]
    fn chromium_elided_urls_get_https() {
        assert_eq!(
            normalize_address_text("example.com/login?next=%2F").as_deref(),
            Some("https://example.com/login?next=%2F")
        );
        assert_eq!(
            normalize_address_text("WWW.MyBank.COM.au/Accounts").as_deref(),
            Some("https://www.mybank.com.au/Accounts")
        );
        assert_eq!(
            normalize_address_text("localhost:3000/dev").as_deref(),
            Some("https://localhost:3000/dev")
        );
    }

    #[test]
    fn full_urls_and_internal_pages() {
        assert_eq!(
            normalize_address_text("https://Vault.Bitwarden.com/#/vault").as_deref(),
            Some("https://vault.bitwarden.com/#/vault")
        );
        assert_eq!(
            normalize_address_text("chrome://password-manager/passwords").as_deref(),
            Some("chrome://password-manager/passwords")
        );
        assert_eq!(
            normalize_address_text("edge://wallet/passwords").as_deref(),
            Some("edge://wallet/passwords")
        );
        assert_eq!(
            normalize_address_text("about:logins").as_deref(),
            Some("about:logins")
        );
        assert_eq!(
            normalize_address_text("file:///C:/Users/x/notes.txt").as_deref(),
            Some("file:///C:/Users/x/notes.txt")
        );
    }

    #[test]
    fn drive_paths_become_file_urls() {
        assert_eq!(
            normalize_address_text("C:/Users/x/page.html").as_deref(),
            Some("file:///C:/Users/x/page.html")
        );
        assert_eq!(
            normalize_address_text("d:\\notes\\todo.txt").as_deref(),
            Some("file:///d:/notes/todo.txt")
        );
        assert_eq!(normalize_address_text("C:"), None);
        assert_eq!(normalize_address_text("C:foo"), None);
    }

    #[test]
    fn searches_and_junk_are_not_urls() {
        assert_eq!(normalize_address_text(""), None);
        assert_eq!(normalize_address_text("   "), None);
        assert_eq!(normalize_address_text("how to reset password"), None);
        assert_eq!(normalize_address_text("weather"), None);
        assert_eq!(normalize_address_text("https://"), None);
        assert_eq!(normalize_address_text("a..b"), None);
        assert_eq!(normalize_address_text("host:notaport"), None);
    }

    #[test]
    fn bidi_marks_are_removed() {
        assert_eq!(
            normalize_address_text("\u{200E}example.org\u{200F}").as_deref(),
            Some("https://example.org")
        );
    }

    #[test]
    fn ip_and_ipv6_hosts() {
        assert_eq!(
            normalize_address_text("192.168.1.1/admin").as_deref(),
            Some("https://192.168.1.1/admin")
        );
        assert_eq!(
            normalize_address_text("[::1]:8080/").as_deref(),
            Some("https://[::1]:8080/")
        );
    }

    #[test]
    fn normalized_urls_match_domain_rules() {
        let url = normalize_address_text("online.mybank.com.au/home").unwrap();
        assert!(veil_core::apps::url_matches_domains(
            &url,
            &["mybank.com.au".to_string()]
        ));
    }
}

//! Command-line arguments for `Veil.exe`.
//!
//! - `--page <name>` / `--page=<name>`: open on a page (used by the Discord
//!   mod's "Open Veil" button and by second launches). `--page unlock` opens
//!   Home with the PIN prompt (Discord's buttons while Veil is locked).
//! - `--welcome`: open the one-minute setup.
//! - `--tray`: start hidden in the tray (launch at login).

use serde::Serialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Page {
    Home,
    Reports,
    Protection,
    Rules,
    Vault,
    Appearance,
    Highlights,
    Hotkeys,
    Integrations,
    Browsers,
    Privacy,
    General,
    Security,
    Safety,
    Performance,
}

/// Who asked for the PIN prompt.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum UnlockFrom {
    /// Discord's buttons while Veil is locked (`--page unlock`): unlock
    /// Discord's connection too.
    Discord,
    /// A tray action the engine refused while locked.
    Tray,
}

/// What `--page <name>` resolved to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PageArg {
    Page(Page),
    Welcome,
    Unlock,
}

fn parse_page(name: &str) -> Option<PageArg> {
    let page = match name.trim().to_ascii_lowercase().as_str() {
        // "live" is what the Discord mod's stream controls ask for.
        "home" | "dashboard" | "live" => Page::Home,
        // The Discord mod's "See report" after a Go Live.
        "reports" | "report" => Page::Reports,
        "protection" => Page::Protection,
        "rules" => Page::Rules,
        "vault" | "secrets" => Page::Vault,
        "appearance" => Page::Appearance,
        "highlights" | "overlay" => Page::Highlights,
        "hotkeys" => Page::Hotkeys,
        "integrations" | "discord" => Page::Integrations,
        "browsers" | "browser" | "extension" => Page::Browsers,
        "privacy" | "about" => Page::Privacy,
        "general" | "settings" => Page::General,
        "security" | "pin" | "backup" => Page::Security,
        "safety" | "stream-safety" => Page::Safety,
        "performance" | "games" => Page::Performance,
        "welcome" | "setup" => return Some(PageArg::Welcome),
        "unlock" => return Some(PageArg::Unlock),
        _ => return None,
    };
    Some(PageArg::Page(page))
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchArgs {
    pub page: Option<Page>,
    pub welcome: bool,
    pub tray: bool,
    /// Show the PIN prompt.
    pub unlock: Option<UnlockFrom>,
}

impl LaunchArgs {
    /// Asked for something to show (as opposed to a bare `--tray` start).
    pub fn wants_navigation(&self) -> bool {
        self.page.is_some() || self.welcome || self.unlock.is_some()
    }

    /// Should the main window be shown for this launch?
    pub fn wants_window(&self) -> bool {
        !self.tray || self.wants_navigation()
    }
}

/// Parse arguments, excluding the program name. Unknown flags and unknown page
/// names are ignored.
pub fn parse_args<I, S>(args: I) -> LaunchArgs
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let mut out = LaunchArgs::default();
    let mut iter = args.into_iter();
    while let Some(arg) = iter.next() {
        let arg = arg.as_ref().trim();
        let lower = arg.to_ascii_lowercase();
        let page_value = if lower == "--page" {
            iter.next().map(|v| v.as_ref().to_string())
        } else {
            lower.strip_prefix("--page=").map(str::to_string)
        };
        if let Some(value) = page_value {
            match parse_page(&value) {
                Some(PageArg::Page(p)) => out.page = Some(p),
                Some(PageArg::Welcome) => out.welcome = true,
                Some(PageArg::Unlock) => {
                    out.page = Some(Page::Home);
                    out.unlock = Some(UnlockFrom::Discord);
                }
                None => tracing::debug!("ignoring unknown --page value"),
            }
            continue;
        }
        match lower.as_str() {
            "--welcome" => out.welcome = true,
            "--tray" => out.tray = true,
            _ => {}
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> LaunchArgs {
        parse_args(args.iter().copied())
    }

    #[test]
    fn empty_args() {
        assert_eq!(parse(&[]), LaunchArgs::default());
        assert!(parse(&[]).wants_window());
    }

    #[test]
    fn page_with_space_and_equals() {
        assert_eq!(parse(&["--page", "rules"]).page, Some(Page::Rules));
        assert_eq!(parse(&["--page=hotkeys"]).page, Some(Page::Hotkeys));
        assert_eq!(parse(&["--page", "vault"]).page, Some(Page::Vault));
        assert_eq!(
            parse(&["--PAGE=Integrations"]).page,
            Some(Page::Integrations)
        );
    }

    #[test]
    fn page_aliases() {
        assert_eq!(parse(&["--page", "dashboard"]).page, Some(Page::Home));
        assert_eq!(parse(&["--page", "live"]).page, Some(Page::Home));
        assert_eq!(parse(&["--page", "discord"]).page, Some(Page::Integrations));
        assert_eq!(parse(&["--page", "extension"]).page, Some(Page::Browsers));
        assert_eq!(parse(&["--page", "about"]).page, Some(Page::Privacy));
        assert_eq!(parse(&["--page", "settings"]).page, Some(Page::General));
        assert_eq!(parse(&["--page", "reports"]).page, Some(Page::Reports));
        assert_eq!(parse(&["--page=report"]).page, Some(Page::Reports));
        assert_eq!(
            parse(&["--page", "highlights"]).page,
            Some(Page::Highlights)
        );
        assert_eq!(parse(&["--page", "overlay"]).page, Some(Page::Highlights));
    }

    #[test]
    fn welcome_page_and_flag() {
        let a = parse(&["--page", "welcome"]);
        assert!(a.welcome);
        assert_eq!(a.page, None);
        assert!(parse(&["--welcome"]).welcome);
    }

    #[test]
    fn unknown_page_is_ignored() {
        let a = parse(&["--page", "../../etc", "--tray"]);
        assert_eq!(a.page, None);
        assert!(a.tray);
        assert!(!a.wants_window());
    }

    #[test]
    fn page_without_value() {
        assert_eq!(parse(&["--page"]), LaunchArgs::default());
    }

    #[test]
    fn tray_with_page_still_shows_window() {
        let a = parse(&["--tray", "--page", "home"]);
        assert!(a.tray);
        assert!(a.wants_window());
    }

    #[test]
    fn unknown_flags_ignored() {
        assert_eq!(parse(&["--foo", "bar", "-x"]), LaunchArgs::default());
    }

    #[test]
    fn serializes_for_frontend() {
        let v = serde_json::to_value(parse(&["--page", "privacy"])).unwrap();
        assert_eq!(
            v,
            serde_json::json!({"page": "privacy", "welcome": false, "tray": false, "unlock": null})
        );
    }

    #[test]
    fn unlock_and_security_pages() {
        let a = parse(&["--page", "unlock"]);
        assert_eq!(a.page, Some(Page::Home));
        assert_eq!(a.unlock, Some(UnlockFrom::Discord));
        assert!(a.wants_window() && a.wants_navigation());
        assert_eq!(
            serde_json::to_value(a).unwrap()["unlock"],
            serde_json::json!("discord")
        );
        assert_eq!(parse(&["--page=security"]).page, Some(Page::Security));
        assert_eq!(parse(&["--page", "security"]).unlock, None);
    }
}

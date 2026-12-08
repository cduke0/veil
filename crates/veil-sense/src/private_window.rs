//! Private browser windows (Chrome Incognito, Edge InPrivate, Firefox
//! private windows, Brave private windows...), told apart from what Windows
//! and UI Automation already expose about the window itself. Page content is
//! never read for this.
//!
//! Signals, checked live on Windows 11 (see docs/sensing.md for the table):
//! - **Firefox and forks**: a private window gets its own taskbar group, so
//!   its AppUserModelID (a window property) ends in `;PrivateBrowsingAUMID`.
//!   Not localized. The title also ends in "Private Browsing" (localized).
//! - **Edge**: the title has an `[InPrivate]` part ("Page - [InPrivate] -
//!   Microsoft Edge").
//! - **Chrome and other Chromium browsers**: the title is the same as a
//!   normal window's, and so is the AppUserModelID. The window's root view
//!   (UIA ClassName `BrowserRootView`, a direct child of the window) is
//!   named with the accessible window title, which ends with the browser's
//!   name in a normal window ("Page - Google Chrome") and has the profile
//!   type after it in Incognito and guest windows ("Page - Google Chrome
//!   (Incognito)"). Whatever the language, text after the browser's name
//!   means a private (or guest) window.
//!
//! Titles and root view names are private: they're only compared here, never
//! kept or logged, and only verdicts leave this module.

use veil_core::scene::{PrivateBrowsing, WindowId};

use crate::url::BrowserFamily;

/// UIA ClassName of Chromium's root view. Not localized.
pub const CHROMIUM_ROOT_VIEW_CLASS: &str = "BrowserRootView";

/// What a Chromium window's root view said.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootView {
    Private,
    Normal,
    /// No root view, or a name that doesn't say either way.
    Unclear,
}

/// Product names Chromium browsers put at the end of their accessible
/// window title (lowercase). The window title's own last part is tried too.
const CHROMIUM_PRODUCTS: &[&str] = &[
    "google chrome",
    "chromium",
    "microsoft edge",
    "brave",
    "opera",
    "opera gx",
    "vivaldi",
    "yandex",
    "yandex browser",
    "arc",
    "thorium",
];

/// Release channels that may follow the product name in a normal window.
const CHANNELS: &[&str] = &["canary", "beta", "dev", "unstable", "sxs", "nightly"];

/// Words in the private-window annotation of Chromium browsers, used only
/// when the browser's name can't be found in the root view name.
const CHROMIUM_MARKERS: &[&str] = &[
    "incognito",
    "inkognito",
    "incógnito",
    "inprivate",
    "(private)",
    "(privat)",
    "(guest)",
    "(tor)",
    "シークレット",
    "无痕",
    "無痕",
    "시크릿",
    "инкогнито",
];

/// The title part Edge adds to InPrivate windows (also kept in other
/// languages).
const EDGE_INPRIVATE: &str = "[inprivate]";

/// What Firefox and its forks add to a private window's title, in the UI
/// languages we know of (lowercase). The AppUserModelID is the main signal.
const GECKO_MARKERS: &[&str] = &[
    "private browsing",
    "privater modus",
    "navigation privée",
    "navegación privada",
    "navegação privativa",
    "navigazione anonima",
    "privénavigatie",
    "prywatne przeglądanie",
    "приватный просмотр",
    "プライベートブラウジング",
    "隐私浏览",
    "隱私瀏覽",
];

/// Suffix Firefox adds to a private window's AppUserModelID (compared
/// lowercase).
const GECKO_PRIVATE_AUMID: &str = "privatebrowsingaumid";

/// Lowercase, without zero-width and direction marks (Edge writes
/// "Microsoft\u{200b} Edge"; right-to-left UIs wrap titles in marks), with
/// other spaces made plain, trimmed.
fn clean(s: &str) -> String {
    s.chars()
        .filter(|c| {
            !matches!(
                c,
                '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{feff}'
            )
        })
        .map(|c| if c.is_whitespace() { ' ' } else { c })
        .collect::<String>()
        .trim()
        .to_lowercase()
}

/// Title parts split on " - ", " – " and " — ".
fn title_parts(title: &str) -> Vec<String> {
    let t = clean(title);
    t.replace(" — ", " - ")
        .replace(" – ", " - ")
        .split(" - ")
        .map(|p| p.trim().to_string())
        .filter(|p| !p.is_empty())
        .collect()
}

/// Does the window title alone say this is a private window?
pub fn title_says_private(family: BrowserFamily, title: &str) -> bool {
    let parts = title_parts(title);
    let Some(last) = parts.last() else {
        return false;
    };
    match family {
        BrowserFamily::Chromium => {
            parts.iter().skip(1).any(|p| p == EDGE_INPRIVATE)
                || (parts.len() > 1 && CHROMIUM_MARKERS.iter().any(|m| last.contains(m)))
        }
        BrowserFamily::Gecko => GECKO_MARKERS.iter().any(|m| last.contains(m)),
    }
}

/// Does a window's AppUserModelID say private browsing?
pub fn aumid_says_private(aumid: &str) -> bool {
    aumid.to_lowercase().contains(GECKO_PRIVATE_AUMID)
}

/// Read a Chromium root view's name against the window title.
///
/// The name is the accessible window title: the tab ("Page", maybe with
/// "- Audio playing"), the browser's name, then, for a normal window of a
/// browser with several profiles, " - <profile name>", or for Incognito,
/// InPrivate and guest windows the profile type in brackets
/// ("(Incognito)", "（シークレット）"). So: nothing after the browser's
/// name, or a dash and a name, is a normal window; anything else after it is
/// a private one.
pub fn chromium_root_view(title: &str, root_name: &str) -> RootView {
    let root = clean(root_name);
    if root.is_empty() {
        return RootView::Unclear;
    }
    // The browser's name as the window title shows it first (so a profile
    // called "Brave ..." in Chrome can't be taken for it), then known names.
    let anchor = title_parts(title)
        .pop()
        .filter(|last| last.chars().count() >= 3);
    let end = anchor
        .as_deref()
        .and_then(|a| last_word_end(&root, a))
        .or_else(|| {
            CHROMIUM_PRODUCTS
                .iter()
                .filter_map(|p| last_word_end(&root, p))
                .max()
        });
    let Some(end) = end else {
        return if CHROMIUM_MARKERS.iter().any(|m| root.contains(m)) {
            RootView::Private
        } else {
            RootView::Unclear
        };
    };
    let mut rest = root[end..].trim();
    for ch in CHANNELS {
        if let Some(r) = rest.strip_prefix(ch)
            && r.chars().next().is_none_or(|c| !c.is_alphanumeric())
        {
            rest = r.trim();
            break;
        }
    }
    if rest.is_empty() {
        return RootView::Normal;
    }
    if let Some(profile) = rest.strip_prefix(['-', '–', '—']) {
        // A profile name, unless it is just the private annotation in a
        // language that writes it with a dash.
        let profile = profile
            .trim()
            .trim_matches(['(', ')', '（', '）', '[', ']']);
        let annotation = CHROMIUM_MARKERS
            .iter()
            .any(|m| m.trim_matches(['(', ')']) == profile);
        return if annotation {
            RootView::Private
        } else {
            RootView::Normal
        };
    }
    RootView::Private
}

fn starts_word(s: &str, i: usize) -> bool {
    s[..i]
        .chars()
        .next_back()
        .is_none_or(|c| !c.is_alphanumeric())
}

/// Where the last whole-word `w` in `s` ends.
fn last_word_end(s: &str, w: &str) -> Option<usize> {
    s.match_indices(w)
        .filter(|(i, _)| {
            starts_word(s, *i)
                && s[i + w.len()..]
                    .chars()
                    .next()
                    .is_none_or(|c| !c.is_alphanumeric())
        })
        .map(|(i, _)| i + w.len())
        .last()
}

/// What's known about one window, for its own verdict.
#[derive(Debug, Clone, Copy)]
pub struct Signals<'a> {
    /// Family of a known browser; `None` for anything else.
    pub family: Option<BrowserFamily>,
    pub title: &'a str,
    /// Gecko only: `Some(true)` the AppUserModelID says private,
    /// `Some(false)` it's set and doesn't, `None` none set (or not read).
    pub aumid_private: Option<bool>,
    /// Chromium only: what the root view said, `None` if not read yet.
    pub root_view: Option<RootView>,
}

/// A window's own verdict. Unclear stays `Unknown`: the caller covers those.
pub fn own_verdict(s: &Signals<'_>) -> PrivateBrowsing {
    let Some(family) = s.family else {
        return PrivateBrowsing::No;
    };
    if title_says_private(family, s.title) || s.aumid_private == Some(true) {
        return PrivateBrowsing::Yes;
    }
    match family {
        BrowserFamily::Gecko => match s.aumid_private {
            Some(false) => PrivateBrowsing::No,
            _ => PrivateBrowsing::Unknown,
        },
        BrowserFamily::Chromium => match s.root_view {
            Some(RootView::Private) => PrivateBrowsing::Yes,
            Some(RootView::Normal) => PrivateBrowsing::No,
            Some(RootView::Unclear) | None => PrivateBrowsing::Unknown,
        },
    }
}

/// One window for [`resolve`].
#[derive(Debug, Clone, Copy)]
pub struct Subject {
    pub id: WindowId,
    pub pid: u32,
    /// Root owner window, if it has one.
    pub owner: Option<WindowId>,
    /// A main window (unowned, shown on the taskbar). Menus, dropdowns and
    /// bubbles aren't.
    pub frame: bool,
    /// A window of a known browser.
    pub browser: bool,
    pub own: PrivateBrowsing,
}

fn rank(p: PrivateBrowsing) -> u8 {
    match p {
        PrivateBrowsing::No => 0,
        PrivateBrowsing::Unknown => 1,
        PrivateBrowsing::Yes => 2,
    }
}

/// Final verdicts, in order. A browser's main windows keep their own
/// verdict. Its other windows (menus, dropdowns, bubbles) take their
/// owner's; without a known owner, the most private of their process's main
/// windows (a private window and a normal one share one process); with no
/// main window either, only their own title can make them private.
pub fn resolve(subjects: &[Subject]) -> Vec<PrivateBrowsing> {
    let frame_verdict = |id: WindowId| {
        subjects
            .iter()
            .find(|s| s.id == id && s.frame && s.browser)
            .map(|s| s.own)
    };
    subjects
        .iter()
        .map(|s| {
            if !s.browser {
                return PrivateBrowsing::No;
            }
            if s.frame {
                return s.own;
            }
            if s.own == PrivateBrowsing::Yes {
                return PrivateBrowsing::Yes;
            }
            if let Some(v) = s.owner.and_then(frame_verdict) {
                return v;
            }
            subjects
                .iter()
                .filter(|f| f.frame && f.browser && f.pid == s.pid)
                .map(|f| f.own)
                .max_by_key(|p| rank(*p))
                .unwrap_or(PrivateBrowsing::No)
        })
        .collect()
}

#[cfg(test)]
mod tests;

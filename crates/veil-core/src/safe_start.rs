//! The safe-start check: what private things are open right before a stream
//! starts, by kind, so the user can close or minimize them first.
//!
//! It runs the same policy that covers the stream over what sensing knows
//! (the window list, its URLs and the candidates found so far) and keeps
//! the notable finds. Protection doesn't depend on it: whatever the user
//! answers, everything found is still covered on the stream.
//!
//! Only kinds, counts and window ids come out. Titles, URLs, text and exe
//! names never leave this module, and the engine turns window ids into
//! opaque per-check ids before anything crosses the pipe.

use std::collections::{BTreeMap, BTreeSet, HashMap};

use crate::apps::{self, AppClass};
use crate::category::Category;
use crate::config::Config;
use crate::geometry::Rect;
use crate::policy::{Policy, PolicyInput};
use crate::scene::{Candidate, CandidateSource, WindowId, WindowInfo, WindowKind};

/// Whole windows worth a warning, most important first.
pub const WINDOW_KINDS: &[Category] = &[
    Category::PasswordManager,
    Category::TwoFactorCode,
    Category::BankingSite,
    Category::CheckoutPage,
    Category::CredentialFile,
    Category::BlockedApp,
    Category::BlockedSite,
    Category::PrivateWindow,
    Category::EmailInbox,
    Category::ChatMessages,
    Category::PhoneMirror,
    Category::GameAccount,
    Category::BrowserAccount,
];

/// Things found in what's on screen worth a warning, most important first.
/// Everyday details (emails, phone numbers, IP addresses, folder paths...)
/// are left out: they're covered, but warning about them before every
/// stream would be noise.
pub const TEXT_KINDS: &[Category] = &[
    Category::SeedPhrase,
    Category::PrivateKey,
    Category::ApiKey,
    Category::Password,
    Category::RecoveryCode,
    Category::TwoFactorCode,
    Category::PaymentCard,
    Category::BankAccount,
    Category::CryptoWallet,
    Category::ConnectionString,
    Category::CredentialFile,
    Category::PrivateLink,
    Category::LoginQr,
    Category::PersonalWord,
    Category::StreetAddress,
    Category::DateOfBirth,
];

/// What is about to be shared, and what sensing knows about the screen.
pub struct CheckInput<'a> {
    /// The area that will be shared (a monitor, or the shared window's bounds).
    pub scope: Rect,
    /// When one window will be shared: that window.
    pub shared_window: Option<WindowId>,
    /// Top-level windows, topmost first.
    pub windows: &'a [WindowInfo],
    /// Candidates from every source. Discord's own areas and the user's
    /// hides are ignored here: they aren't something "open".
    pub candidates: &'a [Candidate],
}

/// Whole windows of one kind.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowFind {
    pub category: Category,
    /// Every window of this kind on the shared area, topmost first.
    pub windows: Vec<WindowId>,
    /// The ones "Hide it" may minimize: all but the window being shared.
    pub hideable: Vec<WindowId>,
}

/// Things of one kind found on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TextFind {
    pub category: Category,
    /// In how many windows (finds outside any window count as one).
    pub count: u32,
}

/// What the check found, in [`WINDOW_KINDS`] and [`TEXT_KINDS`] order.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Findings {
    pub windows: Vec<WindowFind>,
    pub text: Vec<TextFind>,
}

impl Findings {
    /// Nothing worth a warning.
    pub fn is_clean(&self) -> bool {
        self.windows.is_empty() && self.text.is_empty()
    }
}

/// What would be covered on the shared area right now, as kinds. The
/// user's rules apply: a kind that is switched off isn't covered, so it
/// isn't reported either.
pub fn check(config: &Config, input: &CheckInput<'_>) -> Findings {
    let candidates: Vec<Candidate> = input
        .candidates
        .iter()
        .filter(|c| {
            matches!(
                c.source,
                CandidateSource::Ocr
                    | CandidateSource::Uia
                    | CandidateSource::UiaText
                    | CandidateSource::Window
            )
        })
        .cloned()
        .collect();
    let policy = Policy::new(config.clone());
    let policy_input = PolicyInput {
        frame: 0,
        scope: input.scope,
        shared_window: input.shared_window,
        windows: input.windows,
        candidates: &candidates,
        manual: &[],
    };
    let by_id: HashMap<WindowId, &WindowInfo> = input.windows.iter().map(|w| (w.id, w)).collect();
    // A Normal window that isn't Discord: what Discord shows is the Discord
    // gate's job, and popups and toasts come and go.
    let ordinary = |id: Option<WindowId>| -> Option<&WindowInfo> {
        id.and_then(|id| by_id.get(&id).copied())
            .filter(|w| w.kind == WindowKind::Normal && !is_discord(w))
    };

    let mut windows: BTreeMap<usize, Vec<WindowId>> = BTreeMap::new();
    let mut add_window = |category: Category, id: WindowId| {
        if let Some(rank) = WINDOW_KINDS.iter().position(|c| *c == category) {
            let ids = windows.entry(rank).or_default();
            if !ids.contains(&id) {
                ids.push(id);
            }
        }
    };
    for (id, category) in policy.window_covers(&policy_input) {
        if ordinary(Some(id)).is_some() {
            add_window(category, id);
        }
    }

    let mut text: BTreeMap<usize, BTreeSet<Option<WindowId>>> = BTreeMap::new();
    for r in policy.evaluate(&policy_input).regions {
        if r.window
            .and_then(|id| by_id.get(&id))
            .is_some_and(|w| is_discord(w))
        {
            continue;
        }
        match (r.source, r.category) {
            // Whole windows are above; toasts, autofill and Explorer's
            // bands aren't worth a warning.
            (CandidateSource::Window, _) => continue,
            // A game launcher's sign-in window, found by its password box.
            (CandidateSource::Uia, Category::GameAccount) => {
                if let Some(w) = ordinary(r.window) {
                    add_window(Category::GameAccount, w.id);
                }
                continue;
            }
            // Password boxes are masked; a password in plain text is not.
            (CandidateSource::Uia, Category::Password) => continue,
            _ => {}
        }
        if let Some(rank) = TEXT_KINDS.iter().position(|c| *c == r.category) {
            text.entry(rank).or_default().insert(r.window);
        }
    }

    Findings {
        windows: windows
            .into_iter()
            .map(|(rank, ids)| WindowFind {
                category: WINDOW_KINDS[rank],
                hideable: ids
                    .iter()
                    .copied()
                    .filter(|id| Some(*id) != input.shared_window)
                    .collect(),
                windows: ids,
            })
            .collect(),
        text: text
            .into_iter()
            .map(|(rank, places)| TextFind {
                category: TEXT_KINDS[rank],
                count: u32::try_from(places.len()).unwrap_or(u32::MAX),
            })
            .collect(),
    }
}

fn is_discord(w: &WindowInfo) -> bool {
    apps::classify_app(&w.app) == AppClass::Discord
}

/// Does sensing know every page address the check needs? Every browser
/// window on the shared area has one, or UI Automation is off (then none
/// ever will). The engine waits for this, up to its time budget.
pub fn urls_known(
    config: &Config,
    scope: Rect,
    shared_window: Option<WindowId>,
    windows: &[WindowInfo],
) -> bool {
    if !config.scanning.uia {
        return true;
    }
    windows
        .iter()
        .filter(|w| w.kind == WindowKind::Normal)
        .filter(|w| match shared_window {
            Some(id) => w.id == id,
            None => w.rect.intersects(&scope),
        })
        .filter(|w| apps::classify_app(&w.app) == AppClass::Browser)
        .all(|w| w.url.is_some())
}

#[cfg(test)]
mod tests;

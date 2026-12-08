//! Heads-up notes: when Veil starts hiding something notable, a small note
//! on the user's own screen says so ("Your password manager is open. It's
//! hidden."). Capture shows it (`veil_capture::Pipeline::show_heads_up`,
//! never on a stream, never takes focus); this module decides when.
//!
//! Triggers are what the policy already decided, by category: a password
//! manager (window or page), an authenticator app, a banking or payment
//! page, an app or site the user always hides, a login QR code on screen
//! (with a warning not to scan codes others send), a notification popup. A
//! trigger fires when such a thing *appears*: a category in a window that
//! wasn't in the previous snapshot. Rate limits:
//! - one note at a time, at least [`MIN_GAP_MS`] apart;
//! - each kind at most once per its cooldown (notifications, the chattiest,
//!   once per [`NOTIFICATION_COOLDOWN_MS`], the rest per [`COOLDOWN_MS`]);
//! - an appearance waits at most [`PENDING_MS`] for its turn and is dropped
//!   if the thing is gone by then; when several wait, the most important
//!   goes first and one note stands for its whole kind.
//!
//! Notes and logs carry the kind only: never screen text, titles, URLs or
//! app names. The copy below is fixed.

use std::collections::HashMap;

use veil_capture::HeadsUp;
use veil_core::Rect;
use veil_core::category::Category;
use veil_core::scene::{CandidateSource, Region, WindowId};

/// Shortest time between two notes.
pub const MIN_GAP_MS: u64 = 6_000;
/// A kind of note isn't shown again for this long.
pub const COOLDOWN_MS: u64 = 120_000;
/// Notifications come often during a stream: say so less often.
pub const NOTIFICATION_COOLDOWN_MS: u64 = 300_000;
/// How long an appearance may wait for its turn.
pub const PENDING_MS: u64 = 4_000;

/// The second line of every note.
const DETAIL: &str = "Viewers see a cover. Only you can see this.";
/// The second line of the login QR note: scammers send people these codes
/// to scan.
const QR_DETAIL: &str = "Viewers see a cover. Never scan a login code someone sent you.";

/// What a note is about. Order = importance (first wins when several wait).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum NoteKind {
    PasswordManager,
    Authenticator,
    Banking,
    BlockedSite,
    BlockedApp,
    LoginQr,
    Notification,
}

impl NoteKind {
    /// The note a hidden region calls for, if any.
    pub fn of(region: &Region) -> Option<Self> {
        Some(match (region.category, region.source) {
            (Category::PasswordManager, _) => Self::PasswordManager,
            // Authenticator apps are hidden as whole windows; a code read
            // off the screen somewhere else is not "an authenticator app".
            (Category::TwoFactorCode, CandidateSource::Window) => Self::Authenticator,
            // A checkout is a payment page.
            (Category::BankingSite | Category::CheckoutPage, _) => Self::Banking,
            (Category::BlockedSite, _) => Self::BlockedSite,
            (Category::BlockedApp, _) => Self::BlockedApp,
            (Category::LoginQr, _) => Self::LoginQr,
            (Category::SystemNotification | Category::DiscordToast, _) => Self::Notification,
            _ => return None,
        })
    }

    pub fn title(self) -> &'static str {
        match self {
            Self::PasswordManager => "Your password manager is open. It's hidden.",
            Self::Authenticator => "An authenticator app is open. It's hidden.",
            Self::Banking => "A banking or payment page is open. It's hidden.",
            Self::BlockedSite => "A site you always hide is open. It's hidden.",
            Self::BlockedApp => "An app you always hide is open. It's hidden.",
            Self::LoginQr => "A login QR code is on screen. It's hidden.",
            Self::Notification => "A notification popped up. It's hidden.",
        }
    }

    /// For logs (a kind, never content).
    pub fn name(self) -> &'static str {
        match self {
            Self::PasswordManager => "password_manager",
            Self::Authenticator => "authenticator",
            Self::Banking => "banking",
            Self::BlockedSite => "blocked_site",
            Self::BlockedApp => "blocked_app",
            Self::LoginQr => "login_qr",
            Self::Notification => "notification",
        }
    }

    pub fn cooldown_ms(self) -> u64 {
        match self {
            Self::Notification => NOTIFICATION_COOLDOWN_MS,
            _ => COOLDOWN_MS,
        }
    }

    pub fn detail(self) -> &'static str {
        match self {
            Self::LoginQr => QR_DETAIL,
            _ => DETAIL,
        }
    }

    /// The note to show, on the monitor of `near`.
    pub fn note(self, near: Rect) -> HeadsUp {
        HeadsUp {
            title: self.title(),
            detail: self.detail(),
            near: Some(near),
        }
    }
}

/// One thing of a kind, in one window (or none).
type Key = (NoteKind, Option<WindowId>);

#[derive(Debug, Clone, Copy)]
struct Pending {
    key: Key,
    near: Rect,
    since: u64,
}

/// Decides which appearances become notes, and when.
#[derive(Debug, Default)]
pub struct HeadsUpGate {
    /// Notable things in the latest snapshot, with where one of them is.
    present: HashMap<Key, Rect>,
    pending: Vec<Pending>,
    shown_at: Option<u64>,
    kind_shown_at: HashMap<NoteKind, u64>,
}

impl HeadsUpGate {
    /// A new snapshot's regions.
    pub fn observe(&mut self, regions: &[Region], now: u64) {
        let mut present: HashMap<Key, Rect> = HashMap::new();
        for r in regions {
            if let Some(kind) = NoteKind::of(r) {
                present.entry((kind, r.window)).or_insert(r.rect);
            }
        }
        for (&key, &near) in &present {
            if !self.present.contains_key(&key) && !self.pending.iter().any(|p| p.key == key) {
                self.pending.push(Pending {
                    key,
                    near,
                    since: now,
                });
            }
        }
        // Gone before its turn: nothing to say any more.
        self.pending.retain(|p| present.contains_key(&p.key));
        self.present = present;
    }

    /// The note to show now, if one is due. Call after [`Self::observe`] and
    /// now and then in between (waiting notes get their turn).
    pub fn next(&mut self, now: u64) -> Option<(NoteKind, Rect)> {
        self.pending
            .retain(|p| now.saturating_sub(p.since) <= PENDING_MS);
        if self
            .shown_at
            .is_some_and(|t| now.saturating_sub(t) < MIN_GAP_MS)
        {
            return None;
        }
        let cooled = |k: NoteKind| {
            self.kind_shown_at
                .get(&k)
                .is_none_or(|&t| now.saturating_sub(t) >= k.cooldown_ms())
        };
        let (i, _) = self
            .pending
            .iter()
            .enumerate()
            .filter(|(_, p)| cooled(p.key.0))
            .min_by_key(|(_, p)| (p.key.0, p.since))?;
        let p = self.pending.remove(i);
        let kind = p.key.0;
        // One note stands for everything of its kind that's waiting.
        self.pending.retain(|q| q.key.0 != kind);
        self.shown_at = Some(now);
        self.kind_shown_at.insert(kind, now);
        Some((kind, p.near))
    }

    /// Notes are off right now (setting, pause, panic): nothing waits.
    pub fn drop_pending(&mut self) {
        self.pending.clear();
    }

    /// A new session: everything on screen counts as new again.
    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn region(category: Category, source: CandidateSource, window: Option<WindowId>) -> Region {
        Region {
            rect: Rect::new(100, 100, 400, 300),
            category,
            source,
            window,
        }
    }

    fn pm(window: WindowId) -> Region {
        region(
            Category::PasswordManager,
            CandidateSource::Window,
            Some(window),
        )
    }

    fn toast(window: WindowId) -> Region {
        region(
            Category::SystemNotification,
            CandidateSource::Window,
            Some(window),
        )
    }

    #[test]
    fn triggers_by_category() {
        let w = CandidateSource::Window;
        let ocr = CandidateSource::Ocr;
        let cases = [
            (
                Category::PasswordManager,
                w,
                Some(NoteKind::PasswordManager),
            ),
            (Category::TwoFactorCode, w, Some(NoteKind::Authenticator)),
            (Category::TwoFactorCode, ocr, None),
            (Category::BankingSite, w, Some(NoteKind::Banking)),
            (Category::CheckoutPage, w, Some(NoteKind::Banking)),
            (Category::ChatMessages, w, None),
            (Category::PrivateLink, CandidateSource::Uia, None),
            (Category::BlockedSite, w, Some(NoteKind::BlockedSite)),
            (Category::BlockedApp, w, Some(NoteKind::BlockedApp)),
            (
                Category::SystemNotification,
                w,
                Some(NoteKind::Notification),
            ),
            (
                Category::DiscordToast,
                CandidateSource::DiscordDom,
                Some(NoteKind::Notification),
            ),
            (Category::LoginQr, ocr, Some(NoteKind::LoginQr)),
            (Category::QrCode, ocr, None),
            (Category::Email, ocr, None),
            (Category::Password, CandidateSource::Uia, None),
            (Category::ApiKey, ocr, None),
            (Category::Manual, CandidateSource::Manual, None),
            (Category::Unverified, w, None),
        ];
        for (category, source, want) in cases {
            assert_eq!(
                NoteKind::of(&region(category, source, Some(1))),
                want,
                "{category:?} from {source:?}"
            );
        }
    }

    #[test]
    fn copy_is_fixed_and_generic() {
        for kind in [
            NoteKind::PasswordManager,
            NoteKind::Authenticator,
            NoteKind::Banking,
            NoteKind::BlockedSite,
            NoteKind::BlockedApp,
            NoteKind::LoginQr,
            NoteKind::Notification,
        ] {
            let note = kind.note(Rect::new(1, 2, 3, 4));
            assert!(note.title.ends_with("It's hidden."), "{kind:?}");
            assert!(note.detail.starts_with("Viewers see a cover."), "{kind:?}");
            assert_eq!(note.detail == QR_DETAIL, kind == NoteKind::LoginQr);
            assert_eq!(note.near, Some(Rect::new(1, 2, 3, 4)));
            assert!(!kind.name().is_empty());
        }
    }

    #[test]
    fn a_new_thing_gets_one_note_while_it_stays() {
        let mut g = HeadsUpGate::default();
        assert_eq!(g.next(0), None);
        g.observe(&[pm(1)], 1_000);
        let (kind, near) = g.next(1_000).expect("note");
        assert_eq!(kind, NoteKind::PasswordManager);
        assert_eq!(near, Rect::new(100, 100, 400, 300));
        // Still open in later snapshots: nothing more.
        for t in (1_100..60_000).step_by(500) {
            g.observe(&[pm(1)], t);
            assert_eq!(g.next(t), None);
        }
    }

    #[test]
    fn the_same_kind_waits_out_its_cooldown() {
        let mut g = HeadsUpGate::default();
        g.observe(&[pm(1)], 0);
        assert!(g.next(0).is_some());
        // Closed and opened again a minute later: still cooling down.
        g.observe(&[], 30_000);
        g.observe(&[pm(1)], 60_000);
        assert_eq!(g.next(60_000), None);
        // A different password manager window is the same kind too.
        g.observe(&[pm(1), pm(2)], 61_000);
        assert_eq!(g.next(61_000), None);
        // After the cooldown a new appearance gets a note again.
        g.observe(&[], COOLDOWN_MS + 1_000);
        g.observe(&[pm(3)], COOLDOWN_MS + 2_000);
        assert_eq!(
            g.next(COOLDOWN_MS + 2_000).map(|n| n.0),
            Some(NoteKind::PasswordManager)
        );
    }

    #[test]
    fn notes_keep_a_gap_and_the_most_important_goes_first() {
        let mut g = HeadsUpGate::default();
        let bank = region(Category::BankingSite, CandidateSource::Window, Some(5));
        g.observe(&[toast(9), bank.clone(), pm(1)], 0);
        assert_eq!(g.next(0).map(|n| n.0), Some(NoteKind::PasswordManager));
        // The others wait for the gap, and expire if it's too long.
        assert_eq!(g.next(MIN_GAP_MS - 1), None);
        assert_eq!(g.next(MIN_GAP_MS), None, "waited longer than PENDING_MS");

        // Everything closes; later two new things appear together.
        g.observe(&[], 50_000);
        let t = 100_000;
        g.observe(&[bank.clone(), toast(10)], t);
        assert_eq!(g.next(t).map(|n| n.0), Some(NoteKind::Banking));
        // Another notification shows up while the gap runs: its turn comes
        // once the gap is over, within PENDING_MS of appearing.
        let t2 = t + MIN_GAP_MS;
        g.observe(&[bank, toast(10), toast(11)], t2 - 2_000);
        assert_eq!(g.next(t2).map(|n| n.0), Some(NoteKind::Notification));
        assert_eq!(g.next(t2 + MIN_GAP_MS), None, "nothing else waits");
    }

    #[test]
    fn gone_before_its_turn_means_no_note() {
        let mut g = HeadsUpGate::default();
        g.observe(&[pm(1), toast(9)], 0);
        assert!(g.next(0).is_some());
        // The notification closed before the gap ended.
        g.observe(&[pm(1)], 3_000);
        assert_eq!(g.next(MIN_GAP_MS), None);
    }

    #[test]
    fn notifications_cool_down_longer() {
        let mut g = HeadsUpGate::default();
        g.observe(&[toast(1)], 0);
        assert!(g.next(0).is_some());
        g.observe(&[toast(2)], COOLDOWN_MS + 1_000);
        assert_eq!(g.next(COOLDOWN_MS + 1_000), None);
        g.observe(&[toast(3)], NOTIFICATION_COOLDOWN_MS + 1_000);
        assert!(g.next(NOTIFICATION_COOLDOWN_MS + 1_000).is_some());
    }

    #[test]
    fn off_drops_waiting_notes_and_reset_starts_over() {
        let mut g = HeadsUpGate::default();
        g.observe(&[pm(1)], 0);
        g.drop_pending();
        assert_eq!(g.next(0), None);
        // Still on screen: not "new" again just because it waited.
        g.observe(&[pm(1)], 500);
        assert_eq!(g.next(500), None);
        // A new session: what's on screen gets its note.
        g.reset();
        g.observe(&[pm(1)], 1_000);
        assert!(g.next(1_000).is_some());
    }
}

//! "Not sure" prompts: when Veil isn't sure something is private, it hides
//! it first, then asks the user to keep it hidden or show it.
//!
//! The policy already covers text finds in the not-sure band
//! (`veil_core::config::Config::cover_floor`), so nothing here can uncover
//! anything by itself: it only decides which covered find to ask about,
//! and when. "Show" goes through the scene's reveal (the same as click to
//! reveal), so a shown find ends when its pixels change.
//!
//! - **One prompt at a time.** A find waits [`SETTLE_MS`] on screen before
//!   it's asked about (text that flashes past isn't), oldest first; the
//!   prompt says how many more are waiting, and "keep all hidden" answers
//!   them together.
//! - **Rate limits.** [`GAP_MS`] between an answer and the next prompt. A
//!   prompt nobody answers closes after [`TIMEOUT_MS`] (the find stays
//!   covered and isn't asked about again), and the next one waits
//!   [`QUIET_MS`], doubling with every unanswered prompt up to
//!   [`MAX_QUIET_MS`]; any answer starts over.
//! - **Keep hidden sticks** while the find stays put: it follows the find's
//!   id (scrolling, window moves) and a re-read of the same spot (same kind
//!   and window, overlapping by [`SAME_OVERLAP`]). A find gone for longer
//!   than [`GRACE_MS`] is forgotten.
//!
//! Prompts carry an opaque id (per engine run) and the kind only.

use veil_core::scene::WindowId;
use veil_core::{Category, Rect};
use veil_protocol::{NotSureChoice, NotSurePrompt};

/// A find must be on screen this long before it's asked about.
pub const SETTLE_MS: u64 = 700;
/// Time between an answer and the next prompt.
pub const GAP_MS: u64 = 1_500;
/// An unanswered prompt closes after this long (its find stays covered).
pub const TIMEOUT_MS: u64 = 30_000;
/// Quiet time after an unanswered prompt; doubles each time.
pub const QUIET_MS: u64 = 60_000;
pub const MAX_QUIET_MS: u64 = 600_000;
/// A find not seen for this long is forgotten (kept or not).
pub const GRACE_MS: u64 = 2_000;
/// Finds kept track of at once; past this the oldest kept ones go first.
pub const MAX_ITEMS: usize = 256;
/// A new find of the same kind and window overlapping an old one by this
/// much (of the smaller) is the same thing read again.
pub const SAME_OVERLAP: f64 = 0.6;

/// One covered find Veil isn't sure about, that the user may be asked to
/// show: an OCR find (by its scene id) not under anything that can't be
/// revealed, and not also found surely by another read.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct NotSureFind {
    pub id: u64,
    pub category: Category,
    pub window: Option<WindowId>,
    pub rect: Rect,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum State {
    Waiting,
    Asking { since: u64, prompt: u64 },
    Kept,
}

#[derive(Debug, Clone)]
struct Item {
    find: u64,
    category: Category,
    window: Option<WindowId>,
    rect: Rect,
    first_seen: u64,
    last_seen: u64,
    state: State,
}

/// What an answer did.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Answered {
    /// Stays covered.
    Kept(Category),
    /// Reveal this find (scene id).
    Show(u64, Category),
    /// No open prompt has that id, or it can't be shown any more: nothing
    /// changes, whatever it was about stays covered.
    Gone,
}

#[derive(Debug)]
pub struct NotSurePrompts {
    /// Random per run: ids from an earlier run never match.
    run: String,
    prompts: u64,
    items: Vec<Item>,
    /// When the last `observe` ran (items seen then are on screen).
    observed_at: u64,
    /// No new prompt before this.
    next_at: u64,
    /// Quiet time after the next unanswered prompt.
    quiet_ms: u64,
    /// Finds to start as kept when they're next seen (covered again by
    /// hand after being shown).
    keep: Vec<u64>,
}

impl Default for NotSurePrompts {
    fn default() -> Self {
        Self::with_run(crate::random_hex(4))
    }
}

fn overlap_of_smaller(a: &Rect, b: &Rect) -> f64 {
    let small = a.area().min(b.area());
    if small <= 0 {
        return 0.0;
    }
    a.intersect(b).area() as f64 / small as f64
}

impl NotSurePrompts {
    pub fn with_run(run: impl Into<String>) -> Self {
        Self {
            run: run.into(),
            prompts: 0,
            items: Vec::new(),
            observed_at: 0,
            next_at: 0,
            quiet_ms: QUIET_MS,
            keep: Vec::new(),
        }
    }

    /// Forget everything (a new session, prompts switched off). Returns
    /// whether a prompt was open.
    pub fn reset(&mut self) -> bool {
        let open = self.asking().is_some();
        self.items.clear();
        self.keep.clear();
        self.next_at = 0;
        self.quiet_ms = QUIET_MS;
        open
    }

    fn asking(&self) -> Option<usize> {
        self.items
            .iter()
            .position(|i| matches!(i.state, State::Asking { .. }))
    }

    fn prompt_id(&self, n: u64) -> String {
        format!("{}-{n}", self.run)
    }

    /// The finds Veil isn't sure about that are covered now (all of them,
    /// every evaluation). New ones wait their turn; known ones are matched
    /// by id, or by place when they were read again.
    pub fn observe(&mut self, finds: &[NotSureFind], now: u64) {
        self.observed_at = now;
        let mut taken = vec![false; self.items.len()];
        let mut fresh: Vec<&NotSureFind> = Vec::new();
        for f in finds {
            let same = self
                .items
                .iter()
                .enumerate()
                .position(|(i, it)| !taken[i] && it.find == f.id)
                .or_else(|| {
                    self.items.iter().enumerate().position(|(i, it)| {
                        !taken[i]
                            && it.category == f.category
                            && it.window == f.window
                            && overlap_of_smaller(&it.rect, &f.rect) >= SAME_OVERLAP
                    })
                });
            match same {
                Some(i) => {
                    taken[i] = true;
                    let it = &mut self.items[i];
                    it.find = f.id;
                    it.rect = f.rect;
                    it.last_seen = now;
                }
                None => fresh.push(f),
            }
        }
        // The one being asked about can't be shown right now (it went away,
        // something covers it, or Veil is sure of it now): withdrawn, and
        // asked again when it's back.
        for (i, it) in self.items.iter_mut().enumerate() {
            if !taken[i] && matches!(it.state, State::Asking { .. }) {
                it.state = State::Waiting;
                self.next_at = self.next_at.max(now.saturating_add(GAP_MS));
            }
        }
        for f in fresh {
            let state = if self.keep.contains(&f.id) {
                State::Kept
            } else {
                State::Waiting
            };
            self.items.push(Item {
                find: f.id,
                category: f.category,
                window: f.window,
                rect: f.rect,
                first_seen: now,
                last_seen: now,
                state,
            });
        }
        self.keep.clear();
        self.items
            .retain(|it| now.saturating_sub(it.last_seen) <= GRACE_MS);
        if self.items.len() > MAX_ITEMS {
            self.trim();
        }
    }

    /// Too many to keep track of. Everything stays covered either way;
    /// what's dropped is only when it was first seen (the newest waiting
    /// ones go first, they come back as new) or, last, that the oldest
    /// kept ones were kept. Never the one being asked about.
    fn trim(&mut self) {
        while self.items.len() > MAX_ITEMS {
            let newest_waiting = self
                .items
                .iter()
                .enumerate()
                .filter(|(_, it)| it.state == State::Waiting)
                .max_by_key(|(_, it)| (it.first_seen, it.find))
                .map(|(i, _)| i);
            let oldest_kept = || {
                self.items
                    .iter()
                    .enumerate()
                    .filter(|(_, it)| it.state == State::Kept)
                    .min_by_key(|(_, it)| (it.last_seen, it.find))
                    .map(|(i, _)| i)
            };
            match newest_waiting.or_else(oldest_kept) {
                Some(i) => {
                    self.items.remove(i);
                }
                None => break,
            }
        }
    }

    /// Time passes: close a prompt nobody answered, open the next one when
    /// it's due. `allowed` is false while prompts mustn't show (paused,
    /// panic, protection off, prompts switched off): an open prompt goes
    /// back to waiting. Returns whether the open prompt changed.
    pub fn tick(&mut self, now: u64, allowed: bool) -> bool {
        let before = self.prompt();
        if let Some(i) = self.asking() {
            match self.items[i].state {
                State::Asking { .. } if !allowed => self.items[i].state = State::Waiting,
                State::Asking { since, .. } if now >= since.saturating_add(TIMEOUT_MS) => {
                    // Not answered: it stays covered, and the next one waits.
                    self.items[i].state = State::Kept;
                    self.next_at = now.saturating_add(self.quiet_ms);
                    self.quiet_ms = self.quiet_ms.saturating_mul(2).min(MAX_QUIET_MS);
                }
                _ => {}
            }
        }
        if allowed && self.asking().is_none() && now >= self.next_at {
            let seen = self.observed_at;
            let next = self
                .items
                .iter()
                .enumerate()
                .filter(|(_, it)| {
                    it.state == State::Waiting
                        && it.last_seen == seen
                        && now.saturating_sub(it.first_seen) >= SETTLE_MS
                })
                .min_by_key(|(_, it)| (it.first_seen, it.find))
                .map(|(i, _)| i);
            if let Some(i) = next {
                self.prompts += 1;
                self.items[i].state = State::Asking {
                    since: now,
                    prompt: self.prompts,
                };
            }
        }
        before != self.prompt()
    }

    /// The open prompt: its id, kind, and how many more are waiting.
    pub fn prompt(&self) -> Option<NotSurePrompt> {
        let it = &self.items[self.asking()?];
        let State::Asking { prompt, .. } = it.state else {
            return None;
        };
        let more = self
            .items
            .iter()
            .filter(|o| o.state == State::Waiting && o.last_seen == self.observed_at)
            .count();
        Some(NotSurePrompt {
            id: self.prompt_id(prompt),
            category: it.category,
            more: u32::try_from(more).unwrap_or(u32::MAX),
        })
    }

    /// The user answered prompt `id`. `can_show` says whether a find may
    /// still be shown (it's covered only because Veil isn't sure, and
    /// nothing that can't be revealed covers it).
    pub fn answer(
        &mut self,
        id: &str,
        choice: NotSureChoice,
        now: u64,
        can_show: impl Fn(u64) -> bool,
    ) -> Answered {
        let Some(i) = self.asking() else {
            return Answered::Gone;
        };
        let State::Asking { prompt, .. } = self.items[i].state else {
            return Answered::Gone;
        };
        if self.prompt_id(prompt) != id {
            return Answered::Gone;
        }
        // Someone is answering: the next prompt only needs a short gap.
        self.next_at = now.saturating_add(GAP_MS);
        self.quiet_ms = QUIET_MS;
        let (find, category) = (self.items[i].find, self.items[i].category);
        match choice {
            NotSureChoice::Keep => {
                self.items[i].state = State::Kept;
                Answered::Kept(category)
            }
            NotSureChoice::KeepAll => {
                for it in &mut self.items {
                    if it.state != State::Kept {
                        it.state = State::Kept;
                    }
                }
                Answered::Kept(category)
            }
            NotSureChoice::Show if can_show(find) => {
                // The reveal takes over: once it ends (the pixels change),
                // what's there is a new find.
                self.items.remove(i);
                Answered::Show(find, category)
            }
            NotSureChoice::Show => {
                self.items[i].state = State::Kept;
                Answered::Gone
            }
        }
    }

    /// These finds were shown and are covered again by hand: don't ask
    /// about them again.
    pub fn keep_finds(&mut self, finds: &[u64]) {
        self.keep.extend_from_slice(finds);
    }

    /// How many finds are kept track of (tests and diagnostics).
    pub fn tracked(&self) -> usize {
        self.items.len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(id: u64, category: Category, y: i32) -> NotSureFind {
        NotSureFind {
            id,
            category,
            window: Some(7),
            rect: Rect::new(100, y, 160, 16),
        }
    }

    fn email(id: u64) -> NotSureFind {
        find(id, Category::Email, 200)
    }

    fn prompts() -> NotSurePrompts {
        NotSurePrompts::with_run("t")
    }

    /// Observe `finds` and tick at `now`.
    fn step(p: &mut NotSurePrompts, finds: &[NotSureFind], now: u64) -> Option<NotSurePrompt> {
        p.observe(finds, now);
        p.tick(now, true);
        p.prompt()
    }

    #[test]
    fn asks_once_a_find_has_settled_by_kind_only() {
        let mut p = prompts();
        assert_eq!(step(&mut p, &[email(1)], 1_000), None, "not settled yet");
        let asked = step(&mut p, &[email(1)], 1_000 + SETTLE_MS).expect("asked");
        assert_eq!(asked.category, Category::Email);
        assert_eq!(asked.more, 0);
        assert_eq!(asked.id, "t-1");
        // Text that flashed past is never asked about.
        let mut p = prompts();
        step(&mut p, &[email(1)], 1_000);
        assert_eq!(step(&mut p, &[], 1_100), None);
        assert_eq!(step(&mut p, &[], 1_000 + SETTLE_MS * 2), None);
    }

    #[test]
    fn one_prompt_at_a_time_with_a_count() {
        let mut p = prompts();
        let page: Vec<NotSureFind> = (0..12)
            .map(|i| find(i + 1, Category::Phone, 100 + 20 * i as i32))
            .collect();
        step(&mut p, &page, 0);
        let first = step(&mut p, &page, SETTLE_MS).expect("asked");
        assert_eq!(first.more, 11);
        // Still the same prompt on later evaluations.
        assert_eq!(step(&mut p, &page, SETTLE_MS + 500), Some(first.clone()));
        // Answered: the next one only after a short gap.
        let now = SETTLE_MS + 600;
        assert_eq!(
            p.answer(&first.id, NotSureChoice::Keep, now, |_| true),
            Answered::Kept(Category::Phone)
        );
        assert_eq!(step(&mut p, &page, now + 10), None);
        let second = step(&mut p, &page, now + GAP_MS).expect("next");
        assert_ne!(second.id, first.id);
        assert_eq!(second.more, 10);
        // Keep all hidden: no more prompts for anything on the page.
        assert!(matches!(
            p.answer(&second.id, NotSureChoice::KeepAll, now + GAP_MS, |_| true),
            Answered::Kept(_)
        ));
        assert_eq!(step(&mut p, &page, now + GAP_MS * 10), None);
    }

    #[test]
    fn keep_hidden_sticks_while_the_find_stays_put() {
        let mut p = prompts();
        step(&mut p, &[email(1)], 0);
        let asked = step(&mut p, &[email(1)], SETTLE_MS).unwrap();
        p.answer(&asked.id, NotSureChoice::Keep, SETTLE_MS, |_| true);
        // Read again (a new id at the same spot), scrolled a little (same
        // id): still kept, never asked again.
        let mut later = SETTLE_MS;
        for f in [email(2), email(2), find(2, Category::Email, 190)] {
            later += 10_000;
            assert_eq!(step(&mut p, &[f], later), None);
        }
        // Something else at the same spot is another question.
        assert!(step(&mut p, &[find(3, Category::Phone, 190)], later + 1).is_none());
        assert_eq!(
            step(
                &mut p,
                &[find(3, Category::Phone, 190)],
                later + 1 + SETTLE_MS
            )
            .map(|q| q.category),
            Some(Category::Phone)
        );
        // Gone for a while, then back: asked again.
        let mut p = prompts();
        step(&mut p, &[email(1)], 0);
        let asked = step(&mut p, &[email(1)], SETTLE_MS).unwrap();
        p.answer(&asked.id, NotSureChoice::Keep, SETTLE_MS, |_| true);
        step(&mut p, &[], SETTLE_MS + 100);
        step(&mut p, &[], SETTLE_MS + 100 + GRACE_MS + 1);
        assert_eq!(p.tracked(), 0);
        let back = SETTLE_MS * 2 + GRACE_MS + 10_000;
        step(&mut p, &[email(9)], back);
        assert!(step(&mut p, &[email(9)], back + SETTLE_MS).is_some());
    }

    #[test]
    fn show_hands_the_find_over_and_refuses_what_cant_be_shown() {
        let mut p = prompts();
        step(&mut p, &[email(4)], 0);
        let asked = step(&mut p, &[email(4)], SETTLE_MS).unwrap();
        assert_eq!(
            p.answer("t-99", NotSureChoice::Show, SETTLE_MS, |_| true),
            Answered::Gone
        );
        assert_eq!(
            p.answer(&asked.id, NotSureChoice::Show, SETTLE_MS, |id| id == 4),
            Answered::Show(4, Category::Email)
        );
        assert_eq!(p.tracked(), 0);
        // A second answer to the same prompt does nothing.
        assert_eq!(
            p.answer(&asked.id, NotSureChoice::Show, SETTLE_MS, |_| true),
            Answered::Gone
        );
        // Can't be shown any more: stays covered, not asked again.
        let mut p = prompts();
        step(&mut p, &[email(5)], 0);
        let asked = step(&mut p, &[email(5)], SETTLE_MS).unwrap();
        assert_eq!(
            p.answer(&asked.id, NotSureChoice::Show, SETTLE_MS, |_| false),
            Answered::Gone
        );
        assert_eq!(step(&mut p, &[email(5)], SETTLE_MS + GAP_MS * 4), None);
    }

    #[test]
    fn unanswered_prompts_close_and_back_off() {
        let mut p = prompts();
        let page = [
            email(1),
            find(2, Category::Phone, 300),
            find(3, Category::Phone, 340),
        ];
        step(&mut p, &page, 0);
        let first = step(&mut p, &page, SETTLE_MS).unwrap();
        let closed = SETTLE_MS + TIMEOUT_MS;
        assert_eq!(step(&mut p, &page, closed), None, "timed out");
        assert_eq!(step(&mut p, &page, closed + QUIET_MS - 1), None, "quiet");
        let second = step(&mut p, &page, closed + QUIET_MS).unwrap();
        assert_ne!(second.id, first.id);
        // Ignored again: twice as quiet.
        let closed = closed + QUIET_MS + TIMEOUT_MS;
        assert_eq!(step(&mut p, &page, closed), None);
        assert_eq!(step(&mut p, &page, closed + QUIET_MS * 2 - 1), None);
        let third = step(&mut p, &page, closed + QUIET_MS * 2).unwrap();
        // An answer starts over.
        p.answer(
            &third.id,
            NotSureChoice::Keep,
            closed + QUIET_MS * 2,
            |_| true,
        );
        assert_eq!(p.quiet_ms, QUIET_MS);
        // The first one timed out: kept, never asked again.
        assert_eq!(step(&mut p, &page, closed + QUIET_MS * 10), None);
    }

    #[test]
    fn prompts_hold_while_not_allowed_and_reset_forgets() {
        let mut p = prompts();
        step(&mut p, &[email(1)], 0);
        p.observe(&[email(1)], SETTLE_MS);
        assert!(!p.tick(SETTLE_MS, false));
        assert_eq!(p.prompt(), None, "paused: nothing asked");
        assert!(p.tick(SETTLE_MS + 1, true));
        assert!(p.prompt().is_some());
        assert!(p.tick(SETTLE_MS + 2, false), "withdrawn while paused");
        assert_eq!(p.prompt(), None);
        assert!(p.tick(SETTLE_MS + 3, true), "and back");
        // Gone from the screen (or not showable now): withdrawn at once.
        p.observe(&[], SETTLE_MS + 4);
        assert_eq!(p.prompt(), None);
        assert_eq!(p.tracked(), 1, "still known for a moment");
        p.observe(&[email(1)], SETTLE_MS + 5);
        assert!(!p.tick(SETTLE_MS + 5, true), "after a short gap");
        assert!(p.tick(SETTLE_MS + 4 + GAP_MS, true));
        assert!(p.reset());
        assert_eq!(p.tracked(), 0);
        assert_eq!(p.prompt(), None);
    }

    #[test]
    fn covered_again_by_hand_counts_as_kept_and_the_list_is_bounded() {
        let mut p = prompts();
        p.keep_finds(&[8]);
        step(&mut p, &[email(8)], 0);
        assert_eq!(step(&mut p, &[email(8)], SETTLE_MS * 4), None);
        let mut p = prompts();
        let many: Vec<NotSureFind> = (0..(MAX_ITEMS as u64 + 50))
            .map(|i| NotSureFind {
                id: i + 1,
                category: Category::Phone,
                window: Some(7),
                rect: Rect::new((i as i32 % 40) * 40, (i as i32 / 40) * 30, 30, 16),
            })
            .collect();
        step(&mut p, &many, 0);
        assert_eq!(p.tracked(), MAX_ITEMS);
        let asked = step(&mut p, &many, SETTLE_MS).unwrap();
        assert!((asked.more as usize) < MAX_ITEMS);
    }
}

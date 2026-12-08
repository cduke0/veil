//! Policy: turns what sensing found plus the user's rules into the final list
//! of regions to cover, and the areas where unchecked content must stay covered.
//!
//! Inputs: windows (z-ordered), candidates from every source, manual hides,
//! the shared area (scope) and the config. Output: [`RegionSnapshot`].
//!
//! Rules applied here (see docs/detection.md):
//! - Veil's own windows (`VeilOwn`, or any Veil process) are ignored entirely:
//!   they are excluded from capture, so they neither show nor hide anything;
//! - disabled categories dropped (a login QR code falls back to "any QR code"
//!   when only that is on); confidence below `strictness.min_confidence()`
//!   dropped (manual hides are always kept), except text finds (OCR, app
//!   text) in the "not sure" band just below it (`Config::cover_floor`),
//!   which are covered until the user says to show them;
//! - per-app rules: AlwaysHide -> whole window (BlockedApp), NeverTouch -> drop
//!   everything in that window except Manual, NotificationsOnly -> keep only toasts/popups;
//! - always-hidden sites and links, and banking sites -> whole browser window
//!   content (BlockedSite/BankingSite);
//! - with `hide_private_windows`: private browser windows -> whole window
//!   (PrivateWindow); browser windows whose mode isn't known yet -> whole
//!   window (Unverified, fail closed);
//! - password managers / browser password pages -> whole window (PasswordManager);
//!   authenticator apps -> whole window (TwoFactorCode);
//! - credential files open in editors or terminals -> whole window (CredentialFile);
//! - last: chat apps and chat sites (ChatMessages), email apps and webmail
//!   (EmailInbox), phone mirroring (PhoneMirror), game launcher sign-in
//!   windows and account pages (GameAccount), checkout pages (CheckoutPage),
//!   account pages (BrowserAccount) -> whole window;
//! - toasts and autofill popups -> whole window;
//! - occlusion: a candidate fully covered by higher windows is dropped, and
//!   whole-window covers are clipped to the window's visible parts within the
//!   scope (transparent overlay apps never count as covering anything);
//! - window shares: only the shared window and its popups (same process, near
//!   the window or directly above it in z) are in scope; occlusion is off,
//!   because window capture sees the window even when other windows overlap it;
//! - pending areas per strictness: Paranoid = whole scope, Balanced = unverified
//!   windows + popups + terminals/editors, Relaxed = popups/toasts only
//!   (NeverTouch apps are never pending);
//! - overlapping regions merged: anything fully inside another region is
//!   dropped, overlapping regions of the same category become one when their
//!   bounding box adds little area.

use std::collections::{BTreeMap, HashMap, HashSet};

use crate::apps::{self, AppClass, SiteClass};
use crate::category::Category;
use crate::config::{AppAction, Config, Strictness};
use crate::geometry::Rect;
use crate::links::LinkRules;
use crate::scene::{
    Candidate, CandidateSource, FrameId, ManualHide, PrivateBrowsing, Region, RegionSnapshot,
    SeeThroughWindow, WindowId, WindowInfo, WindowKind,
};

pub struct PolicyInput<'a> {
    pub frame: FrameId,
    /// Desktop rect being shared (a monitor, or the shared window's bounds).
    pub scope: Rect,
    /// When sharing a single window, its id. Only that window (and its popups)
    /// can appear in the stream.
    pub shared_window: Option<crate::scene::WindowId>,
    /// Top-level windows, sorted by z (topmost first).
    pub windows: &'a [WindowInfo],
    pub candidates: &'a [Candidate],
    pub manual: &'a [ManualHide],
}

pub struct Policy {
    config: Config,
    /// `config.blocked_sites`, normalized once.
    blocked_sites: Vec<String>,
    /// `config.blocked_links`, compiled once.
    blocked_links: LinkRules,
}

/// Rect subtraction stops refining after this many pieces. Where the result
/// is covered, it keeps what it has (over-covering is allowed); where the
/// result is what shows, it gives up and nothing shows (see
/// [`subtract_exact`]).
const MAX_PIECES: usize = 64;

/// How far (px) a same-process popup may sit outside the shared window and
/// still count as one of its popups.
const POPUP_PROXIMITY: i32 = 48;

/// Overlapping same-category regions merge when their bounding box is at most
/// this much bigger than the area they actually cover.
const MERGE_SLACK: f64 = 1.3;

impl Policy {
    pub fn new(config: Config) -> Self {
        let blocked_sites = normalized_sites(&config);
        let blocked_links = LinkRules::new(&config.blocked_links);
        Self {
            config,
            blocked_sites,
            blocked_links,
        }
    }

    pub fn config(&self) -> &Config {
        &self.config
    }

    pub fn set_config(&mut self, config: Config) {
        self.blocked_sites = normalized_sites(&config);
        self.blocked_links = LinkRules::new(&config.blocked_links);
        self.config = config;
    }

    pub fn evaluate(&self, input: &PolicyInput<'_>) -> RegionSnapshot {
        let ctx = Ctx::new(&self.config, input);
        let mut regions: Vec<Region> = Vec::new();
        let mut whole_covered: HashSet<WindowId> = HashSet::new();

        // Whole-window covers first so they win ties with identical candidates.
        for w in ctx.wins.iter().filter(|w| w.in_scope) {
            if let Some(category) = self.whole_window_category(w) {
                for rect in ctx.visible_parts(w) {
                    regions.push(Region {
                        rect,
                        category,
                        source: CandidateSource::Window,
                        window: Some(w.info.id),
                    });
                }
                whole_covered.insert(w.info.id);
            }
        }

        for m in input.manual {
            self.manual_hide(&ctx, m, &mut regions);
        }

        let min = self.config.strictness.min_confidence();
        let text_min = self.config.cover_floor();
        for c in input.candidates {
            // Text finds Veil isn't sure about are covered too (fail
            // closed); the engine may ask the user about them.
            let floor = match c.source {
                CandidateSource::Ocr | CandidateSource::UiaText => text_min,
                _ => min,
            };
            if let Some(r) = self.candidate_region(&ctx, c, floor) {
                regions.push(r);
            }
        }

        let pending = self.pending_areas(&ctx, &whole_covered);
        RegionSnapshot {
            frame: input.frame,
            regions: tidy_regions(regions),
            pending_areas: tidy_rects(pending),
        }
    }

    /// The windows on the shared area that are covered whole, and the kind
    /// each is covered as, topmost first. Windows that don't show (hidden
    /// behind others, outside the scope) aren't listed. `evaluate` draws
    /// exactly these covers; unlike its regions, these are never merged
    /// across windows.
    pub fn window_covers(&self, input: &PolicyInput<'_>) -> Vec<(WindowId, Category)> {
        let ctx = Ctx::new(&self.config, input);
        ctx.wins
            .iter()
            .filter(|w| w.in_scope)
            .filter_map(|w| {
                let category = self.whole_window_category(w)?;
                (!ctx.visible_parts(w).is_empty()).then_some((w.info.id, category))
            })
            .collect()
    }

    fn candidate_region(&self, ctx: &Ctx<'_>, c: &Candidate, min: f32) -> Option<Region> {
        if c.window.is_some_and(|id| ctx.ignored.contains(&id)) {
            return None;
        }
        let win = c.window.and_then(|id| ctx.get(id));
        let manual = c.source == CandidateSource::Manual || c.category == Category::Manual;
        let mut category = c.category;
        if !manual {
            if !self.config.category_enabled(category) {
                // A login QR code with login codes off is still a QR code.
                category = category
                    .fallback()
                    .filter(|f| self.config.category_enabled(*f))?;
            }
            // A NaN confidence fails this test and is kept: fail closed.
            if c.confidence < min {
                return None;
            }
            if let Some(w) = win {
                match w.rule {
                    Some(AppAction::NeverTouch) => return None,
                    Some(AppAction::NotificationsOnly)
                        if !is_popup_kind(w.info.kind) && !is_notification(c.category) =>
                    {
                        return None;
                    }
                    _ => {}
                }
            }
        }
        if ctx.window_share && win.is_some_and(|w| !w.in_scope) {
            return None;
        }
        let rect = c.rect.intersect(&ctx.scope);
        if rect.is_empty() {
            return None;
        }
        if let Some(w) = win
            && ctx.fully_occluded(rect, w)
        {
            return None;
        }
        Some(Region {
            rect,
            category,
            source: c.source,
            window: c.window,
        })
    }

    fn manual_hide(&self, ctx: &Ctx<'_>, m: &ManualHide, out: &mut Vec<Region>) {
        let region = |rect: Rect, window: Option<WindowId>| Region {
            rect,
            category: Category::Manual,
            source: CandidateSource::Manual,
            window,
        };
        match m {
            ManualHide::Rect { rect } => {
                let r = rect.intersect(&ctx.scope);
                if !r.is_empty() {
                    out.push(region(r, None));
                }
            }
            ManualHide::Window { window } => {
                // Not in the list: minimized, closed or Veil's own: nothing visible.
                if let Some(w) = ctx.get(*window).filter(|w| w.in_scope) {
                    for r in ctx.visible_parts(w) {
                        out.push(region(r, Some(*window)));
                    }
                }
            }
            ManualHide::Element { window, offset } => {
                if let Some(w) = ctx.get(*window).filter(|w| w.in_scope) {
                    let r = offset
                        .offset(w.info.rect.x, w.info.rect.y)
                        .intersect(&ctx.scope);
                    if !r.is_empty() && !ctx.fully_occluded(r, w) {
                        out.push(region(r, Some(*window)));
                    }
                }
            }
        }
    }

    /// The category that hides this whole window, if any. User rules first,
    /// then sites, window kinds and app classes; the first enabled one wins.
    fn whole_window_category(&self, w: &Win<'_>) -> Option<Category> {
        let cfg = &self.config;
        let info = w.info;
        match w.rule {
            Some(AppAction::AlwaysHide) => return Some(Category::BlockedApp),
            Some(AppAction::NeverTouch) => return None,
            Some(AppAction::NotificationsOnly) => {
                let c = match info.kind {
                    WindowKind::Toast | WindowKind::Popup => Category::SystemNotification,
                    WindowKind::AutofillPopup => Category::AutofillPopup,
                    _ => return None,
                };
                return cfg.category_enabled(c).then_some(c);
            }
            None => {}
        }
        let mut options: Vec<Category> = Vec::with_capacity(4);
        let url = info.url.as_deref().filter(|u| !u.trim().is_empty());
        if let Some(url) = url
            && (apps::url_matches_domains(url, &self.blocked_sites)
                || self.blocked_links.matches_url(url))
        {
            options.push(Category::BlockedSite);
        }
        if cfg.hide_private_windows {
            match info.private_browsing {
                PrivateBrowsing::Yes => options.push(Category::PrivateWindow),
                PrivateBrowsing::Unknown => options.push(Category::Unverified),
                PrivateBrowsing::No => {}
            }
        }
        let site = url.map(apps::classify_url);
        match site {
            Some(SiteClass::Banking) => options.push(Category::BankingSite),
            Some(SiteClass::PasswordPage) => options.push(Category::PasswordManager),
            _ => {}
        }
        match info.kind {
            WindowKind::Toast => options.push(Category::SystemNotification),
            WindowKind::AutofillPopup => options.push(Category::AutofillPopup),
            _ => {}
        }
        match w.class {
            AppClass::PasswordManager => options.push(Category::PasswordManager),
            AppClass::Authenticator => options.push(Category::TwoFactorCode),
            AppClass::CodeEditor | AppClass::Terminal
                if apps::title_shows_credential_file(&info.app.title) =>
            {
                options.push(Category::CredentialFile);
            }
            _ => {}
        }
        everyday_covers(w, url, site, &mut options);
        options.into_iter().find(|&c| cfg.category_enabled(c))
    }

    fn pending_areas(&self, ctx: &Ctx<'_>, whole_covered: &HashSet<WindowId>) -> Vec<Rect> {
        let strictness = self.config.strictness;
        if strictness == Strictness::Paranoid {
            // What shows of "never touch" apps is left out; where that's
            // too many pieces to tell, it stays pending.
            let never: Vec<Rect> = ctx
                .wins
                .iter()
                .filter(|w| w.in_scope && w.rule == Some(AppAction::NeverTouch))
                .flat_map(|w| ctx.visible_parts_exact(w).unwrap_or_default())
                .collect();
            return subtract(ctx.scope, never.into_iter());
        }
        ctx.wins
            .iter()
            .filter(|w| w.in_scope && !whole_covered.contains(&w.info.id))
            .filter(|w| match w.rule {
                Some(AppAction::NeverTouch) => false,
                Some(AppAction::NotificationsOnly) => is_popup_kind(w.info.kind),
                _ => true,
            })
            .filter(|w| {
                let popup = is_popup_kind(w.info.kind);
                match strictness {
                    Strictness::Relaxed => popup,
                    _ => {
                        popup
                            || !w.info.verified
                            || matches!(w.class, AppClass::Terminal | AppClass::CodeEditor)
                    }
                }
            })
            .flat_map(|w| ctx.visible_parts(w))
            .collect()
    }
}

/// Chat apps, inboxes, phone mirroring, game launcher sign-ins, checkouts
/// and account pages: whole-window covers that come after every other kind
/// (an earlier, enabled one wins). Browser windows whose address bar hasn't
/// been read go by their page title (installed web apps have no address
/// bar).
fn everyday_covers(
    w: &Win<'_>,
    url: Option<&str>,
    site: Option<SiteClass>,
    options: &mut Vec<Category>,
) {
    let info = w.info;
    let site = site.or_else(|| {
        (url.is_none() && w.class == AppClass::Browser)
            .then(|| apps::browser_title_class(&info.app.title))
            .flatten()
    });
    match site {
        Some(SiteClass::Chat) => options.push(Category::ChatMessages),
        Some(SiteClass::Email) => options.push(Category::EmailInbox),
        Some(SiteClass::GameAccount) => options.push(Category::GameAccount),
        Some(SiteClass::BrowserAccount) => options.push(Category::BrowserAccount),
        _ => {}
    }
    if url.is_some_and(apps::is_checkout_url) {
        options.push(Category::CheckoutPage);
    }
    match w.class {
        AppClass::Chat => options.push(Category::ChatMessages),
        AppClass::Email => options.push(Category::EmailInbox),
        AppClass::PhoneMirror => options.push(Category::PhoneMirror),
        AppClass::GameLauncher if apps::game_login_title(&info.app.title) => {
            options.push(Category::GameAccount);
        }
        _ => {}
    }
}

fn normalized_sites(config: &Config) -> Vec<String> {
    config
        .blocked_sites
        .iter()
        .map(|s| crate::config::normalize_domain(s))
        .filter(|s| !s.is_empty())
        .collect()
}

fn is_popup_kind(kind: WindowKind) -> bool {
    matches!(
        kind,
        WindowKind::Popup | WindowKind::Toast | WindowKind::AutofillPopup
    )
}

fn is_notification(c: Category) -> bool {
    matches!(
        c,
        Category::SystemNotification | Category::DiscordToast | Category::AutofillPopup
    )
}

/// A window as the policy sees it.
struct Win<'a> {
    info: &'a WindowInfo,
    class: AppClass,
    rule: Option<AppAction>,
    in_scope: bool,
    /// Counts as covering what's beneath it (monitor shares only).
    occludes: bool,
}

struct Ctx<'a> {
    scope: Rect,
    window_share: bool,
    /// Non-Veil windows, topmost first.
    wins: Vec<Win<'a>>,
    by_id: HashMap<WindowId, usize>,
    /// Veil's own windows: never captured, never covered, never occluding.
    ignored: HashSet<WindowId>,
}

impl<'a> Ctx<'a> {
    fn new(cfg: &Config, input: &PolicyInput<'a>) -> Self {
        let mut ignored = HashSet::new();
        let mut wins: Vec<Win<'a>> = Vec::with_capacity(input.windows.len());
        for info in input.windows {
            let class = apps::classify_app(&info.app);
            if info.kind == WindowKind::VeilOwn || class == AppClass::Veil {
                ignored.insert(info.id);
                continue;
            }
            wins.push(Win {
                info,
                class,
                rule: cfg.app_rule(&exe_key(&info.app.exe)),
                in_scope: false,
                occludes: false,
            });
        }
        wins.sort_by_key(|w| w.info.z);
        let window_share = input.shared_window.is_some();
        let shared = input
            .shared_window
            .and_then(|id| wins.iter().position(|w| w.info.id == id));
        let flags: Vec<(bool, bool)> = wins
            .iter()
            .enumerate()
            .map(|(i, w)| {
                let in_scope = match (input.shared_window, shared) {
                    (None, _) => w.info.rect.intersects(&input.scope),
                    (Some(id), _) if w.info.id == id => true,
                    (Some(_), Some(s)) => is_popup_of(&wins, i, s),
                    (Some(_), None) => false,
                };
                let occludes = !window_share && !apps::is_overlay_app(&w.info.app);
                (in_scope, occludes)
            })
            .collect();
        for (w, (in_scope, occludes)) in wins.iter_mut().zip(flags) {
            w.in_scope = in_scope;
            w.occludes = occludes;
        }
        let by_id = wins
            .iter()
            .enumerate()
            .map(|(i, w)| (w.info.id, i))
            .collect();
        Self {
            scope: input.scope,
            window_share,
            wins,
            by_id,
            ignored,
        }
    }

    fn get(&self, id: WindowId) -> Option<&Win<'a>> {
        self.by_id.get(&id).map(|&i| &self.wins[i])
    }

    /// Windows drawn above `w` that hide what's under them.
    fn occluders<'s>(&'s self, w: &'s Win<'a>) -> impl Iterator<Item = Rect> + 's {
        self.wins
            .iter()
            .filter(move |o| o.occludes && o.info.z < w.info.z && o.info.id != w.info.id)
            .map(|o| o.info.rect)
    }

    /// The parts of `w` that show in the stream: its rect within the scope,
    /// minus higher windows (monitor shares only).
    fn visible_parts(&self, w: &Win<'a>) -> Vec<Rect> {
        let base = w.info.rect.intersect(&self.scope);
        if base.is_empty() {
            return Vec::new();
        }
        if self.window_share {
            return vec![base];
        }
        subtract(base, self.occluders(w))
    }

    /// Like [`Self::visible_parts`], for an area that shows: `None` when
    /// there are too many pieces to tell exactly (show nothing then).
    fn visible_parts_exact(&self, w: &Win<'a>) -> Option<Vec<Rect>> {
        let base = w.info.rect.intersect(&self.scope);
        if base.is_empty() || self.window_share {
            return Some(self.visible_parts(w));
        }
        subtract_exact(base, self.occluders(w))
    }

    fn fully_occluded(&self, rect: Rect, w: &Win<'a>) -> bool {
        !self.window_share && subtract(rect, self.occluders(w)).is_empty()
    }

    /// Is this see-through window drawn above `w`? It's above the window it
    /// sits on and everything under that. When that window isn't in the list
    /// (any more), assume it is.
    fn see_through_above(&self, s: &SeeThroughWindow, w: &Win<'a>) -> bool {
        match s.below {
            None => false,
            Some(id) => self
                .by_id
                .get(&id)
                .is_none_or(|&i| w.info.z >= self.wins[i].info.z),
        }
    }

    /// The parts of `w` nothing else is drawn over, for Spotlight: every
    /// window above it counts, overlay apps and see-through windows too,
    /// since what they draw isn't the spotlit window. `None` when there are
    /// too many pieces to tell exactly (show nothing then).
    fn bare_parts(&self, w: &Win<'a>, see_through: &[SeeThroughWindow]) -> Option<Vec<Rect>> {
        let base = w.info.rect.intersect(&self.scope);
        if base.is_empty() {
            return Some(Vec::new());
        }
        if self.window_share {
            // A window capture holds only that window.
            return Some(vec![base]);
        }
        let above = self
            .wins
            .iter()
            .filter(|o| o.info.z < w.info.z && o.info.id != w.info.id)
            .map(|o| o.info.rect);
        let overlays = see_through
            .iter()
            .filter(|s| self.see_through_above(s, w))
            .map(|s| s.rect);
        subtract_exact(base, above.chain(overlays))
    }
}

fn exe_key(exe: &str) -> String {
    exe.rsplit(['\\', '/'])
        .next()
        .unwrap_or(exe)
        .trim()
        .to_ascii_lowercase()
}

/// Is `wins[i]` a popup of the shared window `wins[s]`? Ownership isn't
/// reported, so: a popup-kind window of the same process that sits on or near
/// the shared window, or directly above it in z (only same-process popups in
/// between).
fn is_popup_of(wins: &[Win<'_>], i: usize, s: usize) -> bool {
    let (w, shared) = (&wins[i], &wins[s]);
    if !matches!(w.info.kind, WindowKind::Popup | WindowKind::AutofillPopup)
        || w.info.pid != shared.info.pid
    {
        return false;
    }
    if w.info
        .rect
        .intersects(&shared.info.rect.inflate(POPUP_PROXIMITY))
    {
        return true;
    }
    w.info.z < shared.info.z
        && wins
            .iter()
            .filter(|o| o.info.z > w.info.z && o.info.z < shared.info.z)
            .all(|o| {
                matches!(o.info.kind, WindowKind::Popup | WindowKind::AutofillPopup)
                    && o.info.pid == shared.info.pid
            })
}

/// `base` minus every rect in `holes`, as disjoint rects, for an area that
/// shows: `None` when that takes more than [`MAX_PIECES`] pieces (the caller
/// shows nothing then).
fn subtract_exact(base: Rect, holes: impl Iterator<Item = Rect>) -> Option<Vec<Rect>> {
    let mut pieces = if base.is_empty() {
        Vec::new()
    } else {
        vec![base]
    };
    for h in holes {
        if pieces.is_empty() {
            break;
        }
        if pieces.len() > MAX_PIECES {
            if pieces.iter().any(|p| p.intersects(&h)) {
                return None;
            }
            continue;
        }
        pieces = cut(pieces, &h);
    }
    Some(pieces)
}

/// `pieces` minus `h`.
fn cut(pieces: Vec<Rect>, h: &Rect) -> Vec<Rect> {
    let mut next = Vec::with_capacity(pieces.len() + 4);
    for p in pieces {
        let i = p.intersect(h);
        if i.is_empty() {
            next.push(p);
            continue;
        }
        if i.y > p.y {
            next.push(Rect::from_ltrb(p.x, p.y, p.right(), i.y));
        }
        if i.bottom() < p.bottom() {
            next.push(Rect::from_ltrb(p.x, i.bottom(), p.right(), p.bottom()));
        }
        if i.x > p.x {
            next.push(Rect::from_ltrb(p.x, i.y, i.x, i.bottom()));
        }
        if i.right() < p.right() {
            next.push(Rect::from_ltrb(i.right(), i.y, p.right(), i.bottom()));
        }
    }
    next
}

/// `base` minus every rect in `holes`, as disjoint rects, for an area that
/// is covered: past [`MAX_PIECES`] pieces it keeps what it has, which only
/// covers more.
fn subtract(base: Rect, holes: impl Iterator<Item = Rect>) -> Vec<Rect> {
    let mut pieces = if base.is_empty() {
        Vec::new()
    } else {
        vec![base]
    };
    for h in holes {
        if pieces.is_empty() || pieces.len() > MAX_PIECES {
            break;
        }
        pieces = cut(pieces, &h);
    }
    pieces
}

/// Would merging `a` and `b` into their bounding box add little area?
fn tight_merge(a: &Rect, b: &Rect) -> Option<Rect> {
    let inter = a.intersect(b);
    if inter.is_empty() {
        return None;
    }
    let bbox = a.union(b);
    let covered = (a.area() + b.area() - inter.area()) as f64;
    (bbox.area() as f64 <= covered * MERGE_SLACK).then_some(bbox)
}

/// Drop regions inside other regions and merge overlapping same-category
/// ones. Coverage never shrinks: rects are only removed when fully inside
/// another, and merges only grow.
fn tidy_regions(regions: Vec<Region>) -> Vec<Region> {
    let mut current: Vec<Region> = regions.into_iter().filter(|r| !r.rect.is_empty()).collect();
    for _ in 0..4 {
        // Biggest first, stable, so containers are accepted before what they contain.
        current.sort_by_key(|r| std::cmp::Reverse(r.rect.area()));
        let mut out: Vec<Region> = Vec::with_capacity(current.len());
        let mut changed = false;
        'next: for r in current {
            for o in out.iter_mut() {
                if o.rect.contains(&r.rect) {
                    changed = true;
                    continue 'next;
                }
                if o.category == r.category
                    && let Some(bbox) = tight_merge(&o.rect, &r.rect)
                {
                    o.rect = bbox;
                    if o.window != r.window {
                        o.window = None;
                    }
                    changed = true;
                    continue 'next;
                }
            }
            out.push(r);
        }
        current = out;
        if !changed {
            break;
        }
    }
    current
}

fn tidy_rects(rects: Vec<Rect>) -> Vec<Rect> {
    let regions = rects
        .into_iter()
        .map(|rect| Region {
            rect,
            category: Category::Unverified,
            source: CandidateSource::Window,
            window: None,
        })
        .collect();
    tidy_regions(regions).into_iter().map(|r| r.rect).collect()
}

/// How many things are hidden, per category, for the Discord badge and stats.
/// Regions of the same category that overlap or touch count as one (a
/// whole-window cover clipped around another window is still one window).
/// `Unverified` and the `Spotlight` curtain are not "things" and are never
/// counted.
pub fn hidden_counts(regions: &[Region]) -> BTreeMap<Category, u32> {
    let items: Vec<&Region> = regions
        .iter()
        .filter(|r| r.category.counts_as_hidden() && !r.rect.is_empty())
        .collect();
    let mut parent: Vec<usize> = (0..items.len()).collect();
    fn find(parent: &mut [usize], mut i: usize) -> usize {
        while parent[i] != i {
            parent[i] = parent[parent[i]];
            i = parent[i];
        }
        i
    }
    for (i, a) in items.iter().enumerate() {
        for (j, b) in items.iter().enumerate().skip(i + 1) {
            if a.category == b.category && a.rect.inflate(1).intersects(&b.rect) {
                let (ra, rb) = (find(&mut parent, i), find(&mut parent, j));
                if ra != rb {
                    parent[ra] = rb;
                }
            }
        }
    }
    let mut counts = BTreeMap::new();
    for (i, item) in items.iter().enumerate() {
        if find(&mut parent, i) == i {
            *counts.entry(item.category).or_insert(0) += 1;
        }
    }
    counts
}

/// Total of [`hidden_counts`].
pub fn hidden_total(regions: &[Region]) -> u32 {
    hidden_counts(regions).values().sum()
}

/// What Spotlight (a live control) keeps on stream; everything else in the
/// shared area is curtained off.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SpotlightTarget {
    /// One window (and its own popups, such as menus). It's followed as it
    /// moves; while it isn't on screen (closed, minimized, Veil's own) the
    /// whole shared area is curtained.
    Window(WindowId),
    /// A fixed desktop area (drag a box). Everything inside it shows,
    /// whatever window is there.
    Area(Rect),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Spotlight {
    pub target: SpotlightTarget,
    /// Where the spotlit window was before it last moved or resized, while
    /// it settles. Only what lies in that rect, the window's rect now and
    /// where the same step would take it next shows, so the stream doesn't
    /// show what the moving window uncovers while the window list catches up
    /// (a step behind still lands inside the window). `None` when it hasn't
    /// moved lately.
    pub settling_from: Option<Rect>,
}

/// The curtain for a spotlight: the shared area minus what the spotlight
/// shows, as regions of category [`Category::Spotlight`] that never move
/// with content. A spotlit window shows only where nothing else is drawn
/// over it: windows above it, overlay apps and the see-through windows in
/// `see_through` are curtained too. Fail closed: when the spotlit window
/// can't be found, or what shows of it is too many pieces to work out, the
/// curtain is the whole shared area. Detections inside what's shown are
/// left to [`Policy::evaluate`] as usual.
pub fn spotlight_curtain(
    config: &Config,
    input: &PolicyInput<'_>,
    spot: &Spotlight,
    see_through: &[SeeThroughWindow],
) -> Vec<Region> {
    let ctx = Ctx::new(config, input);
    let shown: Vec<Rect> = match spot.target {
        SpotlightTarget::Area(area) => vec![area.intersect(&ctx.scope)],
        SpotlightTarget::Window(id) => match ctx.by_id.get(&id).copied() {
            Some(s) if ctx.wins[s].in_scope => {
                // Its own popups (menus, dropdowns) are part of it.
                let own = std::iter::once(s)
                    .chain((0..ctx.wins.len()).filter(|&i| i != s && is_popup_of(&ctx.wins, i, s)));
                let parts: Option<Vec<Rect>> = own
                    .map(|i| ctx.bare_parts(&ctx.wins[i], see_through))
                    .try_fold(Vec::new(), |mut all, p| {
                        all.extend(p?);
                        Some(all)
                    });
                let parts = parts.unwrap_or_default();
                match spot.settling_from {
                    Some(before) => {
                        let now = ctx.wins[s].info.rect;
                        let ahead = Rect::new(
                            2 * now.x - before.x,
                            2 * now.y - before.y,
                            (2 * now.w - before.w).max(0),
                            (2 * now.h - before.h).max(0),
                        );
                        parts
                            .iter()
                            .map(|p| p.intersect(&before).intersect(&ahead))
                            .collect()
                    }
                    None => parts,
                }
            }
            // Not on screen, or not part of a window share: nothing shows.
            _ => Vec::new(),
        },
    };
    subtract(ctx.scope, shown.into_iter().filter(|r| !r.is_empty()))
        .into_iter()
        .filter(|r| !r.is_empty())
        .map(|rect| Region {
            rect,
            category: Category::Spotlight,
            source: CandidateSource::Window,
            window: None,
        })
        .collect()
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod spotlight_tests;

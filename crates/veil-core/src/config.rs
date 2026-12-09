//! User configuration. Serialized as camelCase JSON to
//! `%APPDATA%\Veil\config.json` by the engine and edited by the Discord mod's
//! settings tab through IPC.
//!
//! Contract: mirrored by hand in `mod/src/shared/config.ts`. Every field has a
//! serde default so older or partial files always load. When you add a field,
//! add it to the TS mirror and to `docs/ipc-protocol.md` in the same change.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::category::Category;

pub const CONFIG_VERSION: u32 = 1;

/// Max entries / lengths accepted from the settings UI. Keeps matching fast and
/// stops a pasted novel from stalling the detector.
pub const MAX_LIST_ENTRIES: usize = 500;
pub const MAX_ENTRY_LEN: usize = 200;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    pub version: u32,
    /// Master switch. When false Veil never swaps the stream source.
    pub enabled: bool,
    pub strictness: Strictness,
    /// What happens to text Veil isn't sure about (a find just below the
    /// strictness threshold, see [`Strictness::not_sure_floor`]): covered
    /// and asked about (default), covered without asking, or left visible.
    pub not_sure: NotSureMode,
    /// Per-category toggles. Missing keys mean the category's default
    /// (`Category::on_by_default`): on, except SSH public keys, and "any QR
    /// code" outside Paranoid.
    pub categories: BTreeMap<Category, bool>,
    pub style: StyleConfig,
    /// The user's personal word list (real name, school, suburb...). Matched
    /// case-insensitively, whole-word, tolerant of OCR noise.
    pub personal_words: Vec<String>,
    /// Things Veil must leave alone (public gamertag, business email...).
    pub never_hide: Vec<String>,
    pub app_rules: Vec<AppRule>,
    /// Always-hidden sites (domains, e.g. "mybank.com"; subdomains match).
    pub blocked_sites: Vec<String>,
    /// Always-hidden links: one page or part of a site
    /// (e.g. "mail.example.com/mail/u/1"). Matching rules: [`crate::links`].
    pub blocked_links: Vec<String>,
    /// Cover private browser windows (Incognito, InPrivate, private
    /// windows) whole. Windows whose mode can't be told yet stay covered.
    pub hide_private_windows: bool,
    pub hotkeys: Hotkeys,
    pub stream: StreamConfig,
    pub viewer: ViewerConfig,
    pub scanning: ScanningConfig,
    /// How much work Veil does while it protects (CPU and GPU load).
    pub performance: PerformanceConfig,
    /// Game mode and leaving playing videos and gameplay alone.
    pub game: GameConfig,
    pub discord: DiscordConfig,
    /// Veil desktop app preferences (look and feel, startup).
    pub app: AppPrefs,
    /// One-minute setup finished.
    pub onboarded: bool,
    /// Optional local crash reports. Off by default; nothing is ever uploaded.
    pub crash_reports: bool,
    /// Stream reports and the lifetime counter, kept on this PC only.
    pub reports: ReportsConfig,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            version: CONFIG_VERSION,
            enabled: true,
            strictness: Strictness::Balanced,
            not_sure: NotSureMode::Ask,
            categories: BTreeMap::new(),
            style: StyleConfig::default(),
            personal_words: Vec::new(),
            never_hide: Vec::new(),
            app_rules: Vec::new(),
            blocked_sites: Vec::new(),
            blocked_links: Vec::new(),
            hide_private_windows: false,
            hotkeys: Hotkeys::default(),
            stream: StreamConfig::default(),
            viewer: ViewerConfig::default(),
            scanning: ScanningConfig::default(),
            performance: PerformanceConfig::default(),
            game: GameConfig::default(),
            discord: DiscordConfig::default(),
            app: AppPrefs::default(),
            onboarded: false,
            crash_reports: false,
            reports: ReportsConfig::default(),
        }
    }
}

impl Config {
    /// Is this category switched on? Always-on categories ignore the toggle.
    pub fn category_enabled(&self, c: Category) -> bool {
        c.always_on()
            || self
                .categories
                .get(&c)
                .copied()
                .unwrap_or_else(|| c.on_by_default(self.strictness))
    }

    /// The rule for an executable (lowercase file name, e.g. "bitwarden.exe").
    pub fn app_rule(&self, exe: &str) -> Option<AppAction> {
        self.app_rules
            .iter()
            .find(|r| r.exe.eq_ignore_ascii_case(exe))
            .map(|r| r.action)
    }

    /// Clamp and clean user input. Call after loading and before saving.
    pub fn sanitize(&mut self) {
        self.version = CONFIG_VERSION;
        clean_list(&mut self.personal_words);
        clean_list(&mut self.never_hide);
        clean_list(&mut self.blocked_sites);
        for site in &mut self.blocked_sites {
            *site = normalize_domain(site);
        }
        self.blocked_sites.retain(|s| !s.is_empty());
        self.blocked_sites.dedup();
        crate::links::clean_links(&mut self.blocked_links, MAX_LIST_ENTRIES);
        for rule in &mut self.app_rules {
            rule.exe = rule.exe.trim().to_ascii_lowercase();
        }
        self.app_rules.retain(|r| !r.exe.is_empty());
        self.app_rules.truncate(MAX_LIST_ENTRIES);
        self.stream.holdback_ms = self.stream.holdback_ms.clamp(0, MAX_DELAY_MS);
        self.stream.max_delay_ms = self
            .stream
            .max_delay_ms
            .clamp(self.stream.holdback_ms, MAX_DELAY_MS);
        self.style.blur_strength = self.style.blur_strength.clamp(1, 5);
        if !is_hex_color(&self.style.color) {
            self.style.color = StyleConfig::default().color;
        }
        if self.stream.pause_text.chars().count() > MAX_ENTRY_LEN {
            self.stream.pause_text = self.stream.pause_text.chars().take(MAX_ENTRY_LEN).collect();
        }
        if self.stream.pause_detail.chars().count() > MAX_ENTRY_LEN {
            self.stream.pause_detail = self
                .stream
                .pause_detail
                .chars()
                .take(MAX_ENTRY_LEN)
                .collect();
        }
        self.stream.protection_off_minutes = self
            .stream
            .protection_off_minutes
            .clamp(1, PROTECTION_OFF_MAX_MINUTES);
        self.viewer.overlay.sanitize();
        self.performance.sanitize();
        self.discord.sanitize();
        self.reports.sanitize();
    }
}

fn clean_list(list: &mut Vec<String>) {
    for s in list.iter_mut() {
        *s = s.trim().chars().take(MAX_ENTRY_LEN).collect();
    }
    list.retain(|s| !s.is_empty());
    list.truncate(MAX_LIST_ENTRIES);
}

/// "https://www.MyBank.com/login" -> "mybank.com"
pub fn normalize_domain(input: &str) -> String {
    let s = input.trim().to_ascii_lowercase();
    let s = s.split("://").last().unwrap_or("");
    let s = s.split(['/', '?', '#']).next().unwrap_or("");
    let s = s.rsplit('@').next().unwrap_or("");
    let s = s.split(':').next().unwrap_or("");
    s.trim_start_matches("www.")
        .trim_end_matches('.')
        .to_string()
}

fn is_hex_color(s: &str) -> bool {
    s.len() == 7 && s.starts_with('#') && s[1..].chars().all(|c| c.is_ascii_hexdigit())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Strictness {
    /// Only high-confidence matches; unchecked content is shown.
    Relaxed,
    /// Default. Unchecked new windows, popups and risky apps stay covered until checked.
    #[default]
    Balanced,
    /// Everything that changed stays covered until checked; low-confidence matches hidden.
    Paranoid,
}

impl Strictness {
    /// Minimum detector confidence needed to hide something.
    pub fn min_confidence(self) -> f32 {
        match self {
            Strictness::Relaxed => 0.85,
            Strictness::Balanced => 0.6,
            Strictness::Paranoid => 0.35,
        }
    }

    /// Default stream holdback (ms) for this level when the user hasn't set one.
    pub fn default_holdback_ms(self) -> u32 {
        match self {
            Strictness::Relaxed => 50,
            Strictness::Balanced => 100,
            Strictness::Paranoid => 200,
        }
    }

    /// The bottom of the "not sure" band: text finds from here up to
    /// [`Self::min_confidence`] are covered as not sure (and may be asked
    /// about) instead of dropped. `None` under Relaxed, which only ever
    /// covers what Veil is sure of.
    pub fn not_sure_floor(self) -> Option<f32> {
        match self {
            Strictness::Relaxed => None,
            Strictness::Balanced => Some(0.45),
            Strictness::Paranoid => Some(0.25),
        }
    }
}

/// What happens to text Veil isn't sure about (`notSure`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotSureMode {
    /// Cover it, then ask the user to keep it hidden or show it.
    #[default]
    Ask,
    /// Cover it and never ask.
    Hide,
    /// Leave it visible, as Veil did before not-sure prompts.
    Off,
}

impl Config {
    /// The confidence a text find (OCR, app text) needs to be covered: the
    /// not-sure band's floor while the band is on, else
    /// [`Strictness::min_confidence`].
    pub fn cover_floor(&self) -> f32 {
        let min = self.strictness.min_confidence();
        match self.not_sure {
            NotSureMode::Off => min,
            NotSureMode::Ask | NotSureMode::Hide => {
                self.strictness.not_sure_floor().map_or(min, |f| f.min(min))
            }
        }
    }

    /// Is a text find this confident covered only because Veil isn't sure
    /// (inside the not-sure band)? A NaN confidence is never "not sure": it
    /// counts as sure, so it stays covered and is never offered to show.
    pub fn is_not_sure(&self, confidence: f32) -> bool {
        confidence >= self.cover_floor() && confidence < self.strictness.min_confidence()
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StyleConfig {
    pub kind: HideStyle,
    /// Solid block colour, "#rrggbb".
    pub color: String,
    /// Show the "Hidden by Veil" label on top of hidden areas.
    pub label: bool,
    /// Label says what it was ("Hidden by Veil · Email").
    pub label_shows_type: bool,
    /// 1 (light) .. 5 (heavy). Even 1 is irreversible: blur always downsamples
    /// first. Pixelate uses it for its block width.
    pub blur_strength: u8,
    /// A different style for some types, e.g. passwords as solid blocks while
    /// everything else is blurred. Types not listed use `kind`.
    pub by_type: BTreeMap<Category, HideStyle>,
    /// Labels and solid blocks follow a light or dark theme instead of
    /// `color`: Discord's (as its mod reports it) during a protected Go Live,
    /// otherwise the Veil app's (`app.theme`, "system" = Windows').
    pub match_theme: bool,
}

impl Default for StyleConfig {
    fn default() -> Self {
        Self {
            kind: HideStyle::Blur,
            color: "#1e1f22".into(),
            label: true,
            label_shows_type: true,
            blur_strength: 3,
            by_type: BTreeMap::new(),
            match_theme: false,
        }
    }
}

impl StyleConfig {
    /// The style things of this type are hidden with.
    pub fn kind_for(&self, category: Category) -> HideStyle {
        self.by_type.get(&category).copied().unwrap_or(self.kind)
    }
}

/// Light or dark, as a theme resolves for what viewers see.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ColorScheme {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HideStyle {
    #[default]
    Blur,
    Solid,
    Pixelate,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AppRule {
    /// Lowercase executable file name, e.g. "spotify.exe".
    pub exe: String,
    pub action: AppAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AppAction {
    /// Cover the whole app wherever it appears (blocklist).
    AlwaysHide,
    /// Never hide anything inside this app (except Manual hides).
    NeverTouch,
    /// Only hide this app's notifications/popups.
    NotificationsOnly,
}

/// Hotkey strings look like "Ctrl+Shift+F12". Empty string = unbound.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Hotkeys {
    pub panic: String,
    pub pause: String,
    pub pick_hide: String,
    pub hide_front_app: String,
    pub preview: String,
    pub highlights: String,
    /// Turn protection off for `stream.protectionOffMinutes`, or back on.
    /// Unbound by default: a stray key press shouldn't uncover the stream.
    pub protection_off: String,
    /// Spotlight the window in front, or end the spotlight. Unbound by
    /// default (a new global key would take it from other apps).
    pub spotlight: String,
    /// Click a covered thing to reveal it just this once. Unbound by default.
    pub reveal: String,
}

impl Default for Hotkeys {
    fn default() -> Self {
        Self {
            panic: "Ctrl+Shift+F12".into(),
            pause: "Ctrl+Shift+F11".into(),
            pick_hide: "Ctrl+Shift+F10".into(),
            hide_front_app: String::new(),
            preview: String::new(),
            highlights: String::new(),
            protection_off: String::new(),
            spotlight: String::new(),
            reveal: String::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct StreamConfig {
    /// Turn on Discord's Streamer Mode while live, restore after.
    pub auto_streamer_mode: bool,
    /// If Veil stalls or crashes mid-stream, freeze/black instead of showing raw screen.
    pub fail_closed: bool,
    pub panic_mode: PanicMode,
    /// Text on the "Be right back" pause screen.
    pub pause_text: String,
    /// How long frames are held back so checks can finish before viewers
    /// see them. With `adaptive_delay`, the shortest delay.
    pub holdback_ms: u32,
    /// Move the delay up and down with how long checks take: longer while
    /// reading is slow (so checks still finish before viewers see a frame),
    /// back down to `holdback_ms` when it's fast. See docs/capture.md.
    pub adaptive_delay: bool,
    /// The longest the adaptive delay may grow to, ms: `holdback_ms..=`
    /// [`MAX_DELAY_MS`].
    pub max_delay_ms: u32,
    /// How long "Protection off" lasts when no time is given (the hotkey,
    /// the tray, Discord's stream bar), in minutes:
    /// 1..=[`PROTECTION_OFF_MAX_MINUTES`].
    pub protection_off_minutes: u32,
    /// A smaller second line under `pause_text` on the pause screen.
    pub pause_detail: String,
    /// The pause screen shows the user's own image. The image itself is
    /// `pause-image.png` next to the config file (only the engine writes it,
    /// after checking it); with this off, or without that file, the pause
    /// screen is text only.
    pub pause_image: bool,
    /// Safe-start check: just before a stream starts (Go Live in Discord,
    /// Start protecting in the app), look for private things already open
    /// (a password manager, a banking page, a key in a terminal...) and ask
    /// whether to hide them first. Only a warning: they're covered either way.
    pub safe_start: bool,
    /// Hold until clean: with `safe_start`, wait to go live until nothing
    /// private is open (or the user goes live anyway, or the wait runs out).
    pub hold_until_clean: bool,
}

/// The longest "Protection off" can last, in minutes.
pub const PROTECTION_OFF_MAX_MINUTES: u32 = 120;

/// The longest stream delay, fixed or adaptive, in ms.
pub const MAX_DELAY_MS: u32 = 1000;

impl StreamConfig {
    /// The delay limits this config asks for: (shortest, longest) in ms.
    /// Equal when the delay is fixed.
    pub fn delay_range_ms(&self) -> (u32, u32) {
        if self.adaptive_delay {
            (self.holdback_ms, self.max_delay_ms.max(self.holdback_ms))
        } else {
            (self.holdback_ms, self.holdback_ms)
        }
    }
}

impl Default for StreamConfig {
    fn default() -> Self {
        Self {
            auto_streamer_mode: false,
            fail_closed: true,
            panic_mode: PanicMode::Black,
            pause_text: "Be right back".into(),
            holdback_ms: 100,
            adaptive_delay: true,
            max_delay_ms: 400,
            protection_off_minutes: 5,
            pause_detail: String::new(),
            pause_image: false,
            safe_start: true,
            hold_until_clean: false,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanicMode {
    /// Keep showing the last safe frame.
    Freeze,
    /// Show a black frame. The default: the last frame went out before the
    /// panic, so it may already hold what the user is panicking about.
    #[default]
    Black,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ViewerConfig {
    /// Small "what viewers see" window while live.
    pub preview: bool,
    /// Outline hidden areas on your own screen (never on the stream) when a
    /// protected session starts. Combined with `overlay.show`: see
    /// [`OverlayConfig::starts_on`].
    pub highlights: bool,
    /// How the on-screen highlight overlay looks, and where it shows.
    pub overlay: OverlayConfig,
    /// Heads-up notes: a small note on your own screen (never on the stream,
    /// never takes focus) when Veil starts hiding something notable, such as
    /// a password manager or a banking page. Protecting and practice.
    pub heads_up: bool,
}

impl Default for ViewerConfig {
    fn default() -> Self {
        Self {
            preview: true,
            highlights: true,
            overlay: OverlayConfig::default(),
            heads_up: true,
        }
    }
}

impl ViewerConfig {
    /// Does the highlight overlay start switched on for a session of this
    /// kind? Practice shows it unless `overlay.show` is `never`. Protected
    /// sessions show it when `overlay.show` is `always` *and* `highlights` is
    /// on (the older switch, still written by every client). The highlights
    /// hotkey and the app's live toggle flip it for the current session only.
    pub fn highlights_start_on(&self, practice: bool) -> bool {
        match self.overlay.show {
            OverlayShow::Never => false,
            OverlayShow::PracticeOnly => practice,
            OverlayShow::Always => practice || self.highlights,
        }
    }
}

/// Limits for [`OverlayConfig`]'s numbers. Sizes are pixels at 100% display
/// scale; the overlay multiplies them by each monitor's scale.
pub const OVERLAY_OPACITY_RANGE: (u8, u8) = (20, 100);
pub const OVERLAY_THICKNESS_RANGE: (u8, u8) = (1, 8);
pub const OVERLAY_ROUNDNESS_RANGE: (u8, u8) = (0, 20);
pub const OVERLAY_PADDING_RANGE: (u8, u8) = (0, 16);
pub const OVERLAY_DEFAULT_COLOR: &str = "#56b4e9";

/// The private highlight overlay on the user's own screen. Purely cosmetic:
/// nothing here changes what viewers see.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct OverlayConfig {
    /// Where the overlay is allowed to start on.
    pub show: OverlayShow,
    /// The design.
    pub style: OverlayStyle,
    pub color_mode: OverlayColorMode,
    /// "#rrggbb", used when `color_mode` is `single`.
    pub color: String,
    /// Percent, 20..=100. Scales every part of the design.
    pub opacity: u8,
    /// Line thickness, 1..=8 px.
    pub thickness: u8,
    /// Corner radius, 0..=20 px.
    pub roundness: u8,
    /// Gap between the hidden thing and its highlight, 0..=16 px.
    pub padding: u8,
    /// How areas Veil hasn't checked yet are drawn.
    pub unverified: OverlayUnverified,
    pub labels: OverlayLabels,
    pub animation: OverlayAnimation,
    /// Colour-blind friendly: `by_group` uses a palette that stays apart
    /// under the common colour-vision deficiencies, and every highlight gets
    /// a small mark whose shape says what kind of thing it is, so nothing
    /// relies on colour alone. Not part of any preset.
    pub color_blind_safe: bool,
}

impl Default for OverlayConfig {
    fn default() -> Self {
        let mut c = Self {
            show: OverlayShow::Always,
            style: OverlayStyle::Outline,
            color_mode: OverlayColorMode::ByGroup,
            color: OVERLAY_DEFAULT_COLOR.into(),
            opacity: 0,
            thickness: 0,
            roundness: 0,
            padding: 0,
            unverified: OverlayUnverified::Dashed,
            labels: OverlayLabels::Off,
            animation: OverlayAnimation::Fade,
            color_blind_safe: false,
        };
        OverlayPreset::Pins.apply(&mut c);
        c
    }
}

impl OverlayConfig {
    /// Clamp numbers into range and replace a bad colour with the default.
    pub fn sanitize(&mut self) {
        let clamp = |v: u8, (lo, hi): (u8, u8)| v.clamp(lo, hi);
        self.opacity = clamp(self.opacity, OVERLAY_OPACITY_RANGE);
        self.thickness = clamp(self.thickness, OVERLAY_THICKNESS_RANGE);
        self.roundness = clamp(self.roundness, OVERLAY_ROUNDNESS_RANGE);
        self.padding = clamp(self.padding, OVERLAY_PADDING_RANGE);
        if is_hex_color(&self.color) {
            self.color = self.color.to_ascii_lowercase();
        } else {
            self.color = OVERLAY_DEFAULT_COLOR.into();
        }
    }

    /// The preset whose look this config has, if any. Colour and `show` are
    /// not part of a preset.
    pub fn matching_preset(&self) -> Option<OverlayPreset> {
        OverlayPreset::ALL.iter().copied().find(|p| {
            let mut c = self.clone();
            p.apply(&mut c);
            c == *self
        })
    }
}

/// Where the overlay can show. See [`ViewerConfig::highlights_start_on`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayShow {
    /// While protecting (if `viewer.highlights` is on) and in practice.
    #[default]
    Always,
    /// Only in practice mode.
    PracticeOnly,
    /// Never starts on (the hotkey can still show it for one session).
    Never,
}

/// The overlay's design.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayStyle {
    /// Rounded outline with a whisper of fill.
    #[default]
    Outline,
    /// Viewfinder brackets on the four corners.
    Corners,
    /// A marker bar under the hidden thing.
    Underline,
    /// A soft wash of colour, no border.
    Tint,
    /// A bright line with a soft halo.
    Glow,
    /// Diagonal "redacted" stripes inside an outline.
    Stripes,
    /// Solid blocks, like viewers see.
    Blocks,
    /// A pin on the top-left corner and a faint wash.
    Dots,
}

impl OverlayStyle {
    pub const ALL: &'static [OverlayStyle] = &[
        OverlayStyle::Outline,
        OverlayStyle::Corners,
        OverlayStyle::Underline,
        OverlayStyle::Tint,
        OverlayStyle::Glow,
        OverlayStyle::Stripes,
        OverlayStyle::Blocks,
        OverlayStyle::Dots,
    ];
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayColorMode {
    /// Everything in `color`.
    #[default]
    Single,
    /// A colour per kind of thing (category group); "checking" is amber.
    ByGroup,
}

/// How areas that haven't been checked yet ("checking") look.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayUnverified {
    /// Dashed lines (styles without lines get a dashed outline).
    #[default]
    Dashed,
    /// Half as strong.
    Dimmer,
    /// Exactly like everything else.
    Same,
    /// Not drawn.
    Hidden,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayLabels {
    #[default]
    Off,
    /// A small tag with the kind of thing ("Email"), never the thing itself.
    Tag,
    /// A small round icon for the kind of thing.
    Icon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayAnimation {
    None,
    /// New highlights fade in.
    #[default]
    Fade,
    /// New highlights fade in with one gentle ring (a fade only under reduce motion).
    Pulse,
}

/// One-click looks for the overlay. A preset sets the design fields and
/// leaves colour, colour mode, `show` and `color_blind_safe` alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayPreset {
    Classic,
    Minimal,
    Soft,
    Bold,
    Underline,
    Redacted,
    Mirror,
    Pins,
}

impl OverlayPreset {
    pub const ALL: &'static [OverlayPreset] = &[
        OverlayPreset::Classic,
        OverlayPreset::Minimal,
        OverlayPreset::Soft,
        OverlayPreset::Bold,
        OverlayPreset::Underline,
        OverlayPreset::Redacted,
        OverlayPreset::Mirror,
        OverlayPreset::Pins,
    ];

    /// (style, opacity, thickness, roundness, padding, unverified, labels, animation)
    #[allow(clippy::type_complexity)]
    fn look(
        self,
    ) -> (
        OverlayStyle,
        u8,
        u8,
        u8,
        u8,
        OverlayUnverified,
        OverlayLabels,
        OverlayAnimation,
    ) {
        use OverlayAnimation as A;
        use OverlayLabels as L;
        use OverlayStyle as S;
        use OverlayUnverified as U;
        match self {
            OverlayPreset::Classic => (S::Outline, 90, 2, 6, 2, U::Dashed, L::Off, A::Fade),
            OverlayPreset::Minimal => (S::Corners, 85, 2, 4, 3, U::Dimmer, L::Off, A::Fade),
            OverlayPreset::Soft => (S::Tint, 80, 2, 8, 3, U::Dimmer, L::Off, A::Fade),
            OverlayPreset::Bold => (S::Glow, 100, 3, 8, 3, U::Dashed, L::Tag, A::Pulse),
            OverlayPreset::Underline => (S::Underline, 95, 2, 0, 1, U::Dashed, L::Off, A::Fade),
            OverlayPreset::Redacted => (S::Stripes, 85, 2, 4, 1, U::Dashed, L::Tag, A::Fade),
            OverlayPreset::Mirror => (S::Blocks, 92, 2, 4, 0, U::Dimmer, L::Tag, A::Fade),
            OverlayPreset::Pins => (S::Dots, 90, 2, 6, 2, U::Dashed, L::Icon, A::Pulse),
        }
    }

    /// Set this preset's design fields on `c`.
    pub fn apply(self, c: &mut OverlayConfig) {
        let (style, opacity, thickness, roundness, padding, unverified, labels, animation) =
            self.look();
        c.style = style;
        c.opacity = opacity;
        c.thickness = thickness;
        c.roundness = roundness;
        c.padding = padding;
        c.unverified = unverified;
        c.labels = labels;
        c.animation = animation;
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ScanningConfig {
    /// On-device text recognition (Windows OCR) of what's on screen.
    pub ocr: bool,
    /// Windows UI Automation (password fields, browser address bars, popups).
    pub uia: bool,
    /// Scan terminals and editors for printed secrets more aggressively.
    pub terminals: bool,
    /// Read on-screen text straight from apps through UI Automation (browser
    /// pages, Electron apps, text boxes) as a second source next to OCR:
    /// exact text and positions where apps expose them. Needs `uia`.
    pub read_app_text: bool,
}

impl Default for ScanningConfig {
    fn default() -> Self {
        Self {
            ocr: true,
            uia: true,
            terminals: true,
            read_app_text: true,
        }
    }
}

/// Frame rates `performance.maxFps` accepts (besides 0, the display's rate).
pub const MAX_FPS_RANGE: (u32, u32) = (10, 240);
/// Longest `performance.motionCheckMs`.
pub const MOTION_CHECK_MAX_MS: u32 = 2_000;
/// Most `performance.ocrThreads`.
pub const OCR_THREADS_MAX: u8 = 4;

/// How much work Veil does while it protects. None of these turn a check
/// off: they bound how often work is repeated.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PerformanceConfig {
    /// Most frames per second Veil captures, checks and puts on the
    /// protected output. 0 follows the display (up to its refresh rate).
    pub max_fps: u32,
    /// How often text inside constantly moving pictures (video, games,
    /// animations) is read again while they keep moving, in milliseconds.
    /// 0 reads on every change. Content that stops moving, scrolling, typing
    /// and everything new on screen is always read at once.
    pub motion_check_ms: u32,
    /// Text recognition threads. 0 picks automatically (a quarter of the
    /// CPU's threads, between 1 and 3).
    pub ocr_threads: u8,
}

impl Default for PerformanceConfig {
    fn default() -> Self {
        Self {
            max_fps: 60,
            motion_check_ms: 500,
            ocr_threads: 0,
        }
    }
}

impl PerformanceConfig {
    pub fn sanitize(&mut self) {
        if self.max_fps != 0 {
            self.max_fps = self.max_fps.clamp(MAX_FPS_RANGE.0, MAX_FPS_RANGE.1);
        }
        self.motion_check_ms = self.motion_check_ms.min(MOTION_CHECK_MAX_MS);
        self.ocr_threads = self.ocr_threads.min(OCR_THREADS_MAX);
    }

    /// Shortest time between two processed frames in microseconds (0: no
    /// limit of our own).
    pub fn frame_interval_us(&self) -> u64 {
        match self.max_fps {
            0 => 0,
            fps => 1_000_000 / fps as u64,
        }
    }
}

/// Games and moving pictures. Reading less only ever touches tiles whose
/// pixels prove a moving picture (nearly all of the tile keeps changing
/// frame after frame, with no scroll behind it), outside every area covered
/// until checked, never under Paranoid. Windows, popups and notifications
/// over a game or video, anything that holds still and anything already
/// covered are read as before. See `crate::games` and docs/capture.md.
///
/// Both ways of reading less are off by default: text that moves with a
/// moving picture (a sign in a game world, a name over a moving player, a
/// page scrolling in a video) is part of the picture, and is then covered
/// later (game mode) or not at all while it moves (skip). Text that comes to
/// rest on the picture (chat, a killfeed, subtitles) is read at once either
/// way (veil-capture's `still`). Pausing the highlights never changes the
/// stream, so it is on.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct GameConfig {
    /// Game mode: while a game is the focused window, its moving picture is
    /// read every [`crate::games::GAME_CHECK_MS`] instead of every
    /// `performance.motionCheckMs` (never more often than that, and on every
    /// change when the user reads moving pictures always).
    pub mode: bool,
    /// While a game is the focused window, the private highlights aren't
    /// drawn. The user's own screen only; the stream never changes.
    pub hide_highlights: bool,
    /// Skip videos and gameplay: a playing video (a block of moving picture
    /// the pixels prove) and the focused game's moving picture aren't read
    /// at all while they keep moving, only once they hold still. Text that
    /// moves with them can reach viewers unchecked.
    pub skip_moving_pictures: bool,
}

impl Default for GameConfig {
    fn default() -> Self {
        Self {
            mode: false,
            hide_highlights: true,
            skip_moving_pictures: false,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn performance_defaults_and_limits() {
        let c: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(c.performance, PerformanceConfig::default());
        assert_eq!(c.performance.max_fps, 60);
        assert_eq!(c.performance.frame_interval_us(), 16_666);
        let mut c: Config = serde_json::from_str(
            r#"{"performance":{"maxFps":1000,"motionCheckMs":999999,"ocrThreads":64}}"#,
        )
        .unwrap();
        c.sanitize();
        assert_eq!(c.performance.max_fps, MAX_FPS_RANGE.1);
        assert_eq!(c.performance.motion_check_ms, MOTION_CHECK_MAX_MS);
        assert_eq!(c.performance.ocr_threads, OCR_THREADS_MAX);
        // 0 means "follow the display" and "every change": both stay.
        let mut c: Config =
            serde_json::from_str(r#"{"performance":{"maxFps":0,"motionCheckMs":0}}"#).unwrap();
        c.sanitize();
        assert_eq!(
            (c.performance.max_fps, c.performance.motion_check_ms),
            (0, 0)
        );
        assert_eq!(c.performance.frame_interval_us(), 0);
        let mut c: Config = serde_json::from_str(r#"{"performance":{"maxFps":3}}"#).unwrap();
        c.sanitize();
        assert_eq!(c.performance.max_fps, MAX_FPS_RANGE.0);
    }

    #[test]
    fn game_defaults_never_read_less() {
        // Older files without the section: only the highlight pause is on.
        // Reading less (game mode, skipping) is the user's choice.
        let c: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(c.game, GameConfig::default());
        assert!(!c.game.mode && c.game.hide_highlights);
        assert!(!c.game.skip_moving_pictures);
        let v = serde_json::to_value(&c).unwrap();
        assert_eq!(v["game"]["mode"], false);
        assert_eq!(v["game"]["hideHighlights"], true);
        assert_eq!(v["game"]["skipMovingPictures"], false);
        // A partial section keeps the other defaults.
        let c: Config = serde_json::from_str(r#"{"game":{"skipMovingPictures":true}}"#).unwrap();
        assert!(c.game.skip_moving_pictures && !c.game.mode && c.game.hide_highlights);
    }

    #[test]
    fn empty_json_loads_defaults() {
        let c: Config = serde_json::from_str("{}").unwrap();
        assert_eq!(c, Config::default());
    }

    #[test]
    fn not_sure_band_per_strictness() {
        // Older files without the field ask about what Veil isn't sure of.
        let c: Config = serde_json::from_str(r#"{"strictness":"paranoid"}"#).unwrap();
        assert_eq!(c.not_sure, NotSureMode::Ask);
        assert_eq!(serde_json::to_value(&c).unwrap()["notSure"], "ask");
        let at = |strictness, not_sure| Config {
            strictness,
            not_sure,
            ..Config::default()
        };
        // Relaxed only ever covers what it's sure of.
        let relaxed = at(Strictness::Relaxed, NotSureMode::Ask);
        assert_eq!(relaxed.cover_floor(), 0.85);
        assert!(!relaxed.is_not_sure(0.8));
        // Balanced: 0.45 up to 0.6. Paranoid: 0.25 up to 0.35.
        let balanced = at(Strictness::Balanced, NotSureMode::Ask);
        assert_eq!(balanced.cover_floor(), 0.45);
        assert!(balanced.is_not_sure(0.45) && balanced.is_not_sure(0.59));
        assert!(!balanced.is_not_sure(0.6) && !balanced.is_not_sure(0.44));
        let paranoid = at(Strictness::Paranoid, NotSureMode::Hide);
        assert_eq!(paranoid.cover_floor(), 0.25);
        assert!(paranoid.is_not_sure(0.3) && !paranoid.is_not_sure(0.35));
        // Off: dropped below the threshold, as before.
        let off = at(Strictness::Balanced, NotSureMode::Off);
        assert_eq!(off.cover_floor(), 0.6);
        assert!(!off.is_not_sure(0.5));
        // NaN is never "not sure" (it stays covered as sure).
        assert!(!balanced.is_not_sure(f32::NAN));
        for s in [
            Strictness::Relaxed,
            Strictness::Balanced,
            Strictness::Paranoid,
        ] {
            assert!(s.not_sure_floor().is_none_or(|f| f < s.min_confidence()));
        }
        let c: Config = serde_json::from_str(r#"{"notSure":"off"}"#).unwrap();
        assert_eq!(c.not_sure, NotSureMode::Off);
    }

    #[test]
    fn style_per_type_and_theme_default_to_nothing() {
        let c: Config = serde_json::from_str(r#"{"style":{"kind":"solid"}}"#).unwrap();
        assert!(c.style.by_type.is_empty() && !c.style.match_theme);
        assert_eq!(c.style.kind_for(Category::Password), HideStyle::Solid);
        let v = serde_json::to_value(StyleConfig::default()).unwrap();
        assert_eq!(v["byType"], serde_json::json!({}));
        assert_eq!(v["matchTheme"], false);

        let c: Config = serde_json::from_str(
            r#"{"style":{"kind":"blur","byType":{"password":"solid","email":"pixelate"},"matchTheme":true}}"#,
        )
        .unwrap();
        assert_eq!(c.style.kind_for(Category::Password), HideStyle::Solid);
        assert_eq!(c.style.kind_for(Category::Email), HideStyle::Pixelate);
        assert_eq!(c.style.kind_for(Category::Phone), HideStyle::Blur);
        assert!(c.style.match_theme);
        // An override equal to the default stays: it keeps its meaning if
        // the default changes later.
        let mut c = c;
        c.style.kind = HideStyle::Solid;
        c.sanitize();
        assert_eq!(c.style.by_type.len(), 2);
    }

    #[test]
    fn stream_scheme_prefers_discord_then_the_app() {
        use ColorScheme::{Dark, Light};
        assert_eq!(stream_scheme(Theme::Light, Some(Dark), Some(Light)), Dark);
        assert_eq!(stream_scheme(Theme::Dark, Some(Light), None), Light);
        assert_eq!(stream_scheme(Theme::Light, None, Some(Dark)), Light);
        assert_eq!(stream_scheme(Theme::Dark, None, Some(Light)), Dark);
        assert_eq!(stream_scheme(Theme::System, None, Some(Light)), Light);
        assert_eq!(stream_scheme(Theme::System, None, None), Dark);
        assert_eq!(serde_json::to_value(Light).unwrap(), "light");
    }

    #[test]
    fn categories_default_on() {
        let mut c = Config::default();
        assert!(c.category_enabled(Category::Email));
        c.categories.insert(Category::Email, false);
        assert!(!c.category_enabled(Category::Email));
        c.categories.insert(Category::Manual, false);
        assert!(c.category_enabled(Category::Manual));
    }

    #[test]
    fn default_off_categories_need_turning_on() {
        let mut c = Config::default();
        assert!(!c.category_enabled(Category::SshPublicKey));
        assert!(c.category_enabled(Category::RecoveryCode));
        c.categories.insert(Category::SshPublicKey, true);
        assert!(c.category_enabled(Category::SshPublicKey));
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains(r#""ssh_public_key":true"#));
        let back: Config = serde_json::from_str(&json).unwrap();
        assert!(back.category_enabled(Category::SshPublicKey));
        // Only switchable categories can start off.
        for &cat in Category::ALL {
            assert!(
                cat.on_by_default(Strictness::Paranoid) || !cat.always_on(),
                "{cat:?}"
            );
        }
    }

    #[test]
    fn any_qr_code_is_on_only_under_paranoid_unless_switched() {
        let mut c = Config::default();
        assert!(c.category_enabled(Category::LoginQr));
        assert!(!c.category_enabled(Category::QrCode));
        c.strictness = Strictness::Relaxed;
        assert!(!c.category_enabled(Category::QrCode));
        c.strictness = Strictness::Paranoid;
        assert!(c.category_enabled(Category::QrCode));
        // The user's own choice wins either way.
        c.categories.insert(Category::QrCode, false);
        assert!(!c.category_enabled(Category::QrCode));
        c.strictness = Strictness::Balanced;
        c.categories.insert(Category::QrCode, true);
        assert!(c.category_enabled(Category::QrCode));
        let json = serde_json::to_string(&c).expect("json");
        assert!(json.contains(r#""qr_code":true"#), "{json}");
        let back: Config = serde_json::from_str(&json).expect("parse");
        assert!(back.category_enabled(Category::QrCode));
    }

    #[test]
    fn domains_normalize() {
        assert_eq!(
            normalize_domain("https://www.MyBank.com/login?x=1"),
            "mybank.com"
        );
        assert_eq!(
            normalize_domain("user@netbank.com.au:443"),
            "netbank.com.au"
        );
    }

    #[test]
    fn blocked_links_are_cleaned() {
        let mut c: Config = serde_json::from_str(
            r#"{"blockedLinks":[" https://www.Mail.example.com/mail/u/1/ ","","mail.example.com/mail/u/1","https://"],"hidePrivateWindows":true}"#,
        )
        .unwrap();
        assert!(c.hide_private_windows);
        c.sanitize();
        assert_eq!(
            c.blocked_links,
            vec!["mail.example.com/mail/u/1".to_string()]
        );
        // Long links are never cut into a narrower rule.
        let long = format!("example.com/a/b?id={}", "x".repeat(2 * MAX_ENTRY_LEN));
        c.blocked_links = vec![long];
        c.sanitize();
        assert_eq!(
            c.blocked_links[0],
            format!("example.com/a/b?id={}", "x".repeat(2 * MAX_ENTRY_LEN))
        );
        c.blocked_links = (0..MAX_LIST_ENTRIES + 5)
            .map(|i| format!("example.com/p{i}"))
            .collect();
        c.sanitize();
        assert_eq!(c.blocked_links.len(), MAX_LIST_ENTRIES);
        // Older configs load with the defaults.
        let old: Config = serde_json::from_str(r#"{"blockedSites":["example.com"]}"#).unwrap();
        assert!(old.blocked_links.is_empty());
        assert!(!old.hide_private_windows);
    }

    #[test]
    fn camel_case_wire_names() {
        let v = serde_json::to_value(Config::default()).unwrap();
        assert!(v.get("personalWords").is_some());
        assert!(v.get("blockedLinks").is_some());
        assert_eq!(v["hidePrivateWindows"], false);
        assert_eq!(v["stream"]["panicMode"], "black");
        assert_eq!(v["strictness"], "balanced");
    }

    #[test]
    fn overlay_defaults_are_the_pins_look() {
        let o = OverlayConfig::default();
        assert_eq!(o.show, OverlayShow::Always);
        assert_eq!(o.style, OverlayStyle::Dots);
        assert_eq!(o.color_mode, OverlayColorMode::ByGroup);
        assert_eq!(o.color, "#56b4e9");
        assert_eq!(
            (o.opacity, o.thickness, o.roundness, o.padding),
            (90, 2, 6, 2)
        );
        assert_eq!(o.unverified, OverlayUnverified::Dashed);
        assert_eq!(o.labels, OverlayLabels::Icon);
        assert_eq!(o.animation, OverlayAnimation::Pulse);
        assert_eq!(o.matching_preset(), Some(OverlayPreset::Pins));
        let v = serde_json::to_value(&o).unwrap();
        assert_eq!(v["colorMode"], "by_group");
        assert_eq!(v["show"], "always");
        assert_eq!(v["unverified"], "dashed");
    }

    #[test]
    fn configs_without_overlay_still_load() {
        // A config written before the overlay settings existed.
        let old = r##"{"viewer":{"preview":false,"highlights":false},"style":{"kind":"solid","color":"#000000"}}"##;
        let c: Config = serde_json::from_str(old).unwrap();
        assert!(!c.viewer.preview);
        assert!(!c.viewer.highlights);
        assert_eq!(c.viewer.overlay, OverlayConfig::default());
        assert!(c.viewer.heads_up, "older files get heads-up notes on");
        // A partial overlay object fills the rest with defaults.
        let partial = r##"{"viewer":{"overlay":{"style":"corners","labels":"tag"}}}"##;
        let c: Config = serde_json::from_str(partial).unwrap();
        assert_eq!(c.viewer.overlay.style, OverlayStyle::Corners);
        assert_eq!(c.viewer.overlay.labels, OverlayLabels::Tag);
        assert_eq!(c.viewer.overlay.opacity, 90);
        assert!(c.viewer.highlights);
        assert!(
            !c.viewer.overlay.color_blind_safe,
            "older files keep the usual palette"
        );
    }

    #[test]
    fn color_blind_safe_round_trips_and_survives_presets() {
        let mut o = OverlayConfig::default();
        assert!(!o.color_blind_safe);
        o.color_blind_safe = true;
        let v = serde_json::to_value(&o).unwrap();
        assert_eq!(v["colorBlindSafe"], true);
        let back: OverlayConfig = serde_json::from_value(v).unwrap();
        assert!(back.color_blind_safe);
        for &p in OverlayPreset::ALL {
            let mut c = o.clone();
            p.apply(&mut c);
            assert!(c.color_blind_safe, "{p:?} turned it off");
            assert_eq!(c.matching_preset(), Some(p));
        }
    }

    #[test]
    fn overlay_sanitize_clamps_and_fixes_colour() {
        let mut c = Config::default();
        c.viewer.overlay.opacity = 0;
        c.viewer.overlay.thickness = 200;
        c.viewer.overlay.roundness = 99;
        c.viewer.overlay.padding = 255;
        c.viewer.overlay.color = "blue".into();
        c.sanitize();
        let o = &c.viewer.overlay;
        assert_eq!(
            (o.opacity, o.thickness, o.roundness, o.padding),
            (20, 8, 20, 16)
        );
        assert_eq!(o.color, OVERLAY_DEFAULT_COLOR);
        c.viewer.overlay.color = "#ABCDEF".into();
        c.viewer.overlay.thickness = 0;
        c.sanitize();
        assert_eq!(c.viewer.overlay.color, "#abcdef");
        assert_eq!(c.viewer.overlay.thickness, 1);
    }

    #[test]
    fn every_preset_is_distinct_and_recognised() {
        let mut seen = Vec::new();
        for &p in OverlayPreset::ALL {
            let mut c = OverlayConfig {
                color: "#ff00ff".into(),
                color_mode: OverlayColorMode::ByGroup,
                show: OverlayShow::Never,
                ..OverlayConfig::default()
            };
            p.apply(&mut c);
            // Presets never touch colour or visibility.
            assert_eq!(c.color, "#ff00ff");
            assert_eq!(c.color_mode, OverlayColorMode::ByGroup);
            assert_eq!(c.show, OverlayShow::Never);
            // Preset values are already in range.
            let before = c.clone();
            c.sanitize();
            assert_eq!(c, before, "{p:?} is out of range");
            assert_eq!(c.matching_preset(), Some(p));
            assert!(!seen.contains(&c.style), "{p:?} reuses a style");
            seen.push(c.style);
        }
        assert_eq!(
            seen.len(),
            OverlayStyle::ALL.len(),
            "every style has a preset"
        );
        let custom = OverlayConfig {
            thickness: 7,
            ..OverlayConfig::default()
        };
        assert_eq!(custom.matching_preset(), None);
    }

    #[test]
    fn overlay_visibility_combines_with_the_highlights_switch() {
        let mut v = ViewerConfig::default();
        assert!(v.highlights_start_on(false) && v.highlights_start_on(true));
        v.highlights = false;
        assert!(!v.highlights_start_on(false), "the old switch still works");
        assert!(v.highlights_start_on(true), "practice keeps highlights");
        v.highlights = true;
        v.overlay.show = OverlayShow::PracticeOnly;
        assert!(!v.highlights_start_on(false));
        assert!(v.highlights_start_on(true));
        v.overlay.show = OverlayShow::Never;
        assert!(!v.highlights_start_on(false));
        assert!(!v.highlights_start_on(true), "practice respects never");
    }

    #[test]
    fn heads_up_round_trips_as_camel_case() {
        let mut c = Config::default();
        assert!(c.viewer.heads_up);
        c.viewer.heads_up = false;
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains(r#""headsUp":false"#));
        let back: Config = serde_json::from_str(&json).unwrap();
        assert!(!back.viewer.heads_up);
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct DiscordConfig {
    /// Protect automatically whenever you Go Live in Discord.
    pub auto_protect: bool,
    /// Show the Veil badge and buttons in Discord's stream controls.
    pub stream_controls: bool,
    /// A hidden DM or private channel gets a Show button in Discord that
    /// shows the open one until you leave it or the stream ends. Off: they
    /// always stay hidden.
    pub allow_show: bool,
    /// Server channels hidden whole while you stream (unless shown for that
    /// visit). Only the channel id and the name you see in Veil are kept,
    /// in this file only.
    pub private_channels: Vec<PrivateChannel>,
    /// Ask before pasting a password, key or token, private key or seed
    /// phrase into a Discord message box (the engine checks the text).
    pub paste_guard: bool,
    /// Silence Discord's own sounds (message pings, joins and leaves) while
    /// live, with Streamer Mode's "Disable Sounds".
    pub mute_sounds_live: bool,
    /// Warn when Discord's "Log in with QR code" or a login link is opened
    /// while live.
    pub qr_login_warning: bool,
}

impl Default for DiscordConfig {
    fn default() -> Self {
        Self {
            auto_protect: true,
            stream_controls: true,
            allow_show: true,
            private_channels: Vec::new(),
            paste_guard: true,
            mute_sounds_live: false,
            qr_login_warning: true,
        }
    }
}

impl DiscordConfig {
    /// Drop entries without a valid channel id, trim names, remove duplicates
    /// (the first entry for an id wins) and cap the list.
    pub fn sanitize(&mut self) {
        let mut seen = std::collections::BTreeSet::new();
        self.private_channels.retain_mut(|c| {
            c.id = c.id.trim().to_string();
            c.name = c.name.trim().chars().take(MAX_ENTRY_LEN).collect();
            is_channel_id(&c.id) && seen.insert(c.id.clone())
        });
        self.private_channels.truncate(MAX_LIST_ENTRIES);
    }

    /// Is this channel (or the channel a thread sits in) one the user picked?
    pub fn is_private_channel(&self, id: &str) -> bool {
        self.private_channels.iter().any(|c| c.id == id)
    }
}

/// A Discord channel id: a snowflake, digits only.
pub fn is_channel_id(s: &str) -> bool {
    (1..=25).contains(&s.len()) && s.bytes().all(|b| b.is_ascii_digit())
}

/// A server channel the user picked as private.
#[derive(Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct PrivateChannel {
    /// Discord's channel id.
    pub id: String,
    /// What Veil's list shows, e.g. "#mod-chat (My Server)". May be empty.
    pub name: String,
}

/// Channel ids and names are private: `Debug` never prints them.
impl std::fmt::Debug for PrivateChannel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PrivateChannel").finish_non_exhaustive()
    }
}

#[cfg(test)]
mod discord_tests {
    use super::*;

    fn picked(id: &str, name: &str) -> PrivateChannel {
        PrivateChannel {
            id: id.into(),
            name: name.into(),
        }
    }

    #[test]
    fn defaults_allow_show_and_pick_nothing() {
        let d = DiscordConfig::default();
        assert!(d.auto_protect && d.stream_controls && d.allow_show);
        assert!(d.private_channels.is_empty());
        assert!(d.paste_guard && d.qr_login_warning);
        // Muting needs Streamer Mode, which stays the user's choice by default.
        assert!(!d.mute_sounds_live);
    }

    #[test]
    fn older_files_without_the_new_fields_load() {
        let c: Config =
            serde_json::from_str(r#"{"discord":{"autoProtect":false,"streamControls":true}}"#)
                .unwrap();
        assert!(!c.discord.auto_protect);
        assert!(c.discord.allow_show);
        assert!(c.discord.private_channels.is_empty());
        assert!(c.discord.paste_guard && c.discord.qr_login_warning);
        assert!(!c.discord.mute_sounds_live);
    }

    #[test]
    fn guard_switches_round_trip_as_camel_case() {
        let mut c = Config::default();
        c.discord.paste_guard = false;
        c.discord.mute_sounds_live = true;
        c.discord.qr_login_warning = false;
        let json = serde_json::to_string(&c).unwrap();
        for key in [
            r#""pasteGuard":false"#,
            r#""muteSoundsLive":true"#,
            r#""qrLoginWarning":false"#,
        ] {
            assert!(json.contains(key), "{key}");
        }
        assert_eq!(serde_json::from_str::<Config>(&json).unwrap(), c);
    }

    #[test]
    fn round_trips_with_camel_case_names() {
        let mut c = Config::default();
        c.discord.allow_show = false;
        c.discord.private_channels = vec![picked("100000000000000001", "#mods (Test)")];
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains(r#""allowShow":false"#));
        assert!(json.contains(
            r##""privateChannels":[{"id":"100000000000000001","name":"#mods (Test)"}]"##
        ));
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn sanitize_keeps_only_valid_unique_ids() {
        let mut c = Config::default();
        c.discord.private_channels = vec![
            picked(" 100000000000000001 ", "  first  "),
            picked("100000000000000001", "duplicate"),
            picked("not-an-id", "bad"),
            picked("", "empty"),
            picked("1234567890123456789012345678", "too long"),
            picked("100000000000000002", &"x".repeat(MAX_ENTRY_LEN + 50)),
        ];
        c.sanitize();
        let ids: Vec<&str> = c
            .discord
            .private_channels
            .iter()
            .map(|p| p.id.as_str())
            .collect();
        assert_eq!(ids, ["100000000000000001", "100000000000000002"]);
        assert_eq!(c.discord.private_channels[0].name, "first");
        assert_eq!(
            c.discord.private_channels[1].name.chars().count(),
            MAX_ENTRY_LEN
        );
        assert!(c.discord.is_private_channel("100000000000000002"));
        assert!(!c.discord.is_private_channel("100000000000000003"));
    }

    #[test]
    fn the_list_is_capped() {
        let mut d = DiscordConfig {
            private_channels: (0..MAX_LIST_ENTRIES + 20)
                .map(|n| picked(&format!("{}", 100_000 + n), ""))
                .collect(),
            ..DiscordConfig::default()
        };
        d.sanitize();
        assert_eq!(d.private_channels.len(), MAX_LIST_ENTRIES);
    }

    #[test]
    fn debug_never_prints_ids_or_names() {
        let mut c = Config::default();
        c.discord.private_channels = vec![picked("100000000000000001", "#secret-room")];
        let dbg = format!("{c:?}");
        assert!(!dbg.contains("100000000000000001"));
        assert!(!dbg.contains("secret-room"));
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct AppPrefs {
    pub theme: Theme,
    /// Respect "reduce motion": crossfades instead of movement. `None` follows Windows.
    pub reduce_motion: Option<bool>,
    /// Start the Veil app (in the tray) when you sign in to Windows.
    pub launch_at_login: bool,
    /// Closing the window keeps Veil running in the tray.
    pub close_to_tray: bool,
    /// The app checks GitHub for a newer signed release every few hours,
    /// downloads it and installs it on the next restart (never during a
    /// stream). Off: no update check at all. Missing from older files: on.
    pub auto_update: bool,
}

impl Default for AppPrefs {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            reduce_motion: None,
            launch_at_login: true,
            close_to_tray: true,
            auto_update: true,
        }
    }
}

#[cfg(test)]
mod app_prefs_tests {
    use super::*;

    #[test]
    fn older_files_load_with_auto_update_on() {
        let c: Config =
            serde_json::from_str(r#"{"app":{"theme":"dark","closeToTray":false}}"#).unwrap();
        assert!(c.app.auto_update);
        assert_eq!(c.app.theme, Theme::Dark);
        assert!(!c.app.close_to_tray);
        let c: Config = serde_json::from_str("{}").unwrap();
        assert!(c.app.auto_update);
        let c: Config = serde_json::from_str(r#"{"app":{"autoUpdate":false}}"#).unwrap();
        assert!(!c.app.auto_update);
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains(r#""autoUpdate":false"#), "{json}");
    }
}

impl Theme {
    /// Light or dark; "system" follows `windows` (Windows' app mode), and
    /// dark when that isn't known.
    pub fn scheme(self, windows: Option<ColorScheme>) -> ColorScheme {
        match self {
            Theme::Dark => ColorScheme::Dark,
            Theme::Light => ColorScheme::Light,
            Theme::System => windows.unwrap_or_default(),
        }
    }
}

/// The theme labels and solid blocks follow with `style.matchTheme`:
/// `discord` is the theme Discord's mod reports for the protected Go Live
/// (`None` outside one, or before it has said), else the app's theme.
pub fn stream_scheme(
    app_theme: Theme,
    discord: Option<ColorScheme>,
    windows: Option<ColorScheme>,
) -> ColorScheme {
    discord.unwrap_or_else(|| app_theme.scheme(windows))
}

#[cfg(test)]
mod live_control_tests {
    use super::*;

    #[test]
    fn older_files_load_with_the_live_control_defaults() {
        let c: Config = serde_json::from_str(
            r#"{"hotkeys":{"panic":"F9"},"stream":{"pauseText":"Back soon"}}"#,
        )
        .unwrap();
        assert_eq!(c.hotkeys.panic, "F9");
        assert_eq!(c.hotkeys.protection_off, "");
        assert_eq!(c.hotkeys.spotlight, "");
        assert_eq!(c.hotkeys.reveal, "");
        assert_eq!(c.stream.pause_text, "Back soon");
        assert_eq!(c.stream.protection_off_minutes, 5);
        assert_eq!(c.stream.pause_detail, "");
        assert!(!c.stream.pause_image);
        assert!(c.stream.safe_start);
        assert!(!c.stream.hold_until_clean);
    }

    #[test]
    fn safe_start_fields_round_trip_in_camel_case() {
        let mut c = Config::default();
        c.stream.safe_start = false;
        c.stream.hold_until_clean = true;
        let json = serde_json::to_string(&c).unwrap();
        assert!(json.contains(r#""safeStart":false"#));
        assert!(json.contains(r#""holdUntilClean":true"#));
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn live_control_fields_round_trip_in_camel_case() {
        let mut c = Config::default();
        c.hotkeys.protection_off = "Ctrl+Alt+O".into();
        c.hotkeys.spotlight = "Ctrl+Alt+S".into();
        c.hotkeys.reveal = "Ctrl+Alt+R".into();
        c.stream.protection_off_minutes = 15;
        c.stream.pause_detail = "Grabbing a drink".into();
        c.stream.pause_image = true;
        let json = serde_json::to_string(&c).unwrap();
        for key in [
            r#""protectionOff":"Ctrl+Alt+O""#,
            r#""spotlight":"Ctrl+Alt+S""#,
            r#""reveal":"Ctrl+Alt+R""#,
            r#""protectionOffMinutes":15"#,
            r#""pauseDetail":"Grabbing a drink""#,
            r#""pauseImage":true"#,
        ] {
            assert!(json.contains(key), "{key} missing");
        }
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back, c);
    }

    #[test]
    fn sanitize_bounds_the_minutes_and_the_detail_line() {
        let mut c = Config::default();
        c.stream.protection_off_minutes = 0;
        c.stream.pause_detail = "x".repeat(MAX_ENTRY_LEN + 50);
        c.sanitize();
        assert_eq!(c.stream.protection_off_minutes, 1);
        assert_eq!(c.stream.pause_detail.chars().count(), MAX_ENTRY_LEN);
        c.stream.protection_off_minutes = 10_000;
        c.sanitize();
        assert_eq!(c.stream.protection_off_minutes, PROTECTION_OFF_MAX_MINUTES);
    }
}

/// Most stream reports kept (`reports.keep`).
pub const REPORTS_KEEP_RANGE: (u32, u32) = (1, 200);

/// Stream reports and the lifetime counter. Both are counts, kinds and
/// times only, written to files on this PC and never sent anywhere.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ReportsConfig {
    /// After each protected stream, save a report of what was hidden, when,
    /// and the near misses. Off: no report is kept (old ones stay until
    /// deleted).
    pub enabled: bool,
    /// How many reports to keep; the oldest go first.
    /// [`REPORTS_KEEP_RANGE`].
    pub keep: u32,
    /// Keep a running total of what Veil hid across streams (the lifetime
    /// counter).
    pub lifetime: bool,
    /// When a Discord Go Live ends, a short summary in Discord (needs
    /// `enabled`).
    pub discord_summary: bool,
}

impl Default for ReportsConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            keep: 20,
            lifetime: true,
            discord_summary: true,
        }
    }
}

impl ReportsConfig {
    pub fn sanitize(&mut self) {
        self.keep = self.keep.clamp(REPORTS_KEEP_RANGE.0, REPORTS_KEEP_RANGE.1);
    }
}

#[cfg(test)]
mod reports_tests {
    use super::*;

    #[test]
    fn older_files_load_with_reports_on() {
        let c: Config = serde_json::from_str(r#"{"strictness":"paranoid"}"#).unwrap();
        assert_eq!(c.reports, ReportsConfig::default());
        assert!(c.reports.enabled && c.reports.lifetime && c.reports.discord_summary);
        assert_eq!(c.reports.keep, 20);
        let c: Config = serde_json::from_str(r#"{"reports":{"enabled":false}}"#).unwrap();
        assert!(!c.reports.enabled);
        assert_eq!(
            c.reports.keep, 20,
            "a partial section keeps the other defaults"
        );
    }

    #[test]
    fn reports_round_trip_in_camel_case_and_keep_is_clamped() {
        let mut c = Config::default();
        c.reports.discord_summary = false;
        c.reports.keep = 0;
        c.sanitize();
        assert_eq!(c.reports.keep, REPORTS_KEEP_RANGE.0);
        c.reports.keep = 10_000;
        c.sanitize();
        assert_eq!(c.reports.keep, REPORTS_KEEP_RANGE.1);
        let json = serde_json::to_string(&c).unwrap();
        assert!(
            json.contains(
                r#""reports":{"enabled":true,"keep":200,"lifetime":true,"discordSummary":false}"#
            ),
            "{json}"
        );
        let back: Config = serde_json::from_str(&json).unwrap();
        assert_eq!(back, c);
    }
}

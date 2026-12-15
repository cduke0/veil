//! The engine IPC protocol. Spec: docs/ipc-protocol.md. TypeScript mirror:
//! mod/src/shared/protocol.ts (keep both in sync in the same change).
//!
//! Transport: a Windows named pipe, newline-delimited JSON (one message per
//! line, UTF-8). The pipe name and a per-boot auth token live in
//! `%LOCALAPPDATA%\Veil\engine.json` ([`EngineInfo`]), readable only by the user.
//! The first message on every connection must be `hello` with that token.
//!
//! Message shapes:
//! - request:      `{"id":1,"method":"status.get","params":{}}`
//! - notification: `{"method":"discord.regions","params":{...}}` (no id, no reply)
//! - response:     `{"id":1,"ok":true,"result":{...}}`
//! - error:        `{"id":1,"ok":false,"error":{"code":"...","message":"..."}}`
//! - event:        `{"event":"status","data":{...}}` (engine -> client, unsolicited)

pub mod paths;

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
pub use veil_core::config::{ColorScheme, Config, Strictness};
pub use veil_core::detect::vault::{
    LengthClass as VaultLength, MAX_CHARS as VAULT_MAX_CHARS, MAX_ENTRIES as VAULT_MAX_ENTRIES,
    MAX_LABEL_CHARS as VAULT_MAX_LABEL_CHARS, MIN_CHARS as VAULT_MIN_CHARS,
    Matching as VaultMatching,
};
use veil_core::{Category, Rect};
use zeroize::{Zeroize, Zeroizing};

pub const PROTOCOL_VERSION: u32 = 1;

/// Largest picture file `pause.setImage` takes, in bytes. Its base64 fits
/// in one message line (1 MiB) with room to spare.
pub const PAUSE_IMAGE_MAX_BYTES: usize = 768_000;

/// A PIN is 4 to 12 digits (`lock.set`).
pub const PIN_MIN_LEN: usize = 4;
pub const PIN_MAX_LEN: usize = 12;

/// Largest settings file `config.importPreview` / `config.import` take, in
/// bytes. Even with every character escaped it fits in one message line
/// (1 MiB) with its envelope.
pub const SETTINGS_FILE_MAX_BYTES: usize = 384 * 1024;
const _: () = assert!(SETTINGS_FILE_MAX_BYTES * 2 + 256 < 1024 * 1024);

/// Written by the engine at startup to `%LOCALAPPDATA%\Veil\engine.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct EngineInfo {
    /// Full pipe path, e.g. `\\.\pipe\veil-engine-<random>`.
    pub pipe: String,
    /// Random per-run token; clients send it in `hello`.
    pub token: String,
    pub pid: u32,
    pub engine_version: String,
    pub protocol_version: u32,
}

// ---------------------------------------------------------------------------
// Envelopes

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Request {
    /// Absent for notifications (no response is sent).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<u64>,
    #[serde(flatten)]
    pub call: Call,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Response {
    pub id: u64,
    pub ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub result: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<ErrorBody>,
}

impl Response {
    pub fn ok(id: u64, result: impl Serialize) -> Self {
        Self {
            id,
            ok: true,
            result: Some(serde_json::to_value(result).unwrap_or(serde_json::Value::Null)),
            error: None,
        }
    }

    pub fn err(id: u64, code: ErrorCode, message: impl Into<String>) -> Self {
        Self {
            id,
            ok: false,
            result: None,
            error: Some(ErrorBody {
                code,
                message: message.into(),
            }),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ErrorBody {
    pub code: ErrorCode,
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorCode {
    Unauthorized,
    BadRequest,
    UnknownMethod,
    NotReady,
    NoSession,
    Unsupported,
    Internal,
    /// A PIN is set and this connection isn't unlocked (`lock.unlock`).
    Locked,
}

/// Engine -> client push message.
// `Config` is much bigger than the other variants. Events are built, encoded
// once and dropped, so the size doesn't matter, and boxing it would change
// the API every client matches on.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "event", content = "data", rename_all = "camelCase")]
pub enum Event {
    Status(Status),
    Health(HealthReport),
    Notice(Notice),
    /// A global hotkey fired (the engine already acted on it; this is for UI state).
    Hotkey(HotkeyEvent),
    /// Result of a click-to-hide / drag-a-box pick.
    PickResult(PickResult),
    /// The saved config changed (from another client or the engine itself).
    Config(Config),
    /// The user asked to hide again whatever DM or private channel is shown
    /// on stream (`discord.hideShown`). Discord mods act on it; others ignore it.
    DiscordHideShown(Empty),
    /// A spotlight pick (`control.spotlight` with `pick`) finished.
    SpotlightResult(SpotlightResult),
    /// A click to reveal (`control.reveal`) finished.
    RevealResult(RevealResult),
    /// A protected stream ended and its report was saved on this PC
    /// (kinds, counts and times only).
    ReportReady(ReportSummary),
    /// The lifetime counter changed (a stream ended, or it was reset).
    Lifetime(LifetimeStats),
    /// The PIN lock changed: a PIN was set or removed, Veil was locked, or
    /// Discord's buttons were unlocked. Clients ask `lock.status` for what
    /// it means for their own connection.
    Lock(LockEvent),
    /// Whether Veil is protecting or practising, so the browser extension
    /// only works while it matters. The only event a `browser` client gets.
    BrowserActive(BrowserActive),
}

// ---------------------------------------------------------------------------
// Calls (method + params)

// `config.set` carries a whole `Config`; calls are rare and short-lived, so
// boxing it isn't worth the churn.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "method", content = "params")]
pub enum Call {
    #[serde(rename = "hello")]
    Hello(Hello),
    #[serde(rename = "config.get")]
    ConfigGet(Empty),
    #[serde(rename = "config.set")]
    ConfigSet(ConfigSet),
    #[serde(rename = "status.get")]
    StatusGet(Empty),
    #[serde(rename = "health.check")]
    HealthCheck(Empty),
    #[serde(rename = "sources.list")]
    SourcesList(Empty),
    #[serde(rename = "discord.attach")]
    DiscordAttach(DiscordAttach),
    #[serde(rename = "discord.regions")]
    DiscordRegions(DiscordRegions),
    #[serde(rename = "session.prepare")]
    SessionPrepare(Empty),
    #[serde(rename = "session.start")]
    SessionStart(SessionStart),
    #[serde(rename = "session.stop")]
    SessionStop(SessionStop),
    #[serde(rename = "practice.set")]
    PracticeSet(PracticeSet),
    #[serde(rename = "control.panic")]
    ControlPanic(Toggle),
    #[serde(rename = "control.pause")]
    ControlPause(Toggle),
    #[serde(rename = "control.pickHide")]
    ControlPickHide(PickHide),
    #[serde(rename = "control.hideFrontApp")]
    ControlHideFrontApp(HideFront),
    #[serde(rename = "control.clearManual")]
    ControlClearManual(Empty),
    #[serde(rename = "control.preview")]
    ControlPreview(Toggle),
    #[serde(rename = "control.highlights")]
    ControlHighlights(Toggle),
    /// Hide again a DM or private channel shown on stream for this visit.
    #[serde(rename = "discord.hideShown")]
    DiscordHideShown(Empty),
    /// Does text the user is about to paste hold a secret? (the paste guard)
    #[serde(rename = "paste.check")]
    PasteCheck(PasteCheck),
    /// Turn protection off for a while; it turns itself back on.
    #[serde(rename = "control.protectionOff")]
    ControlProtectionOff(ProtectionOff),
    /// Turn protection back on now.
    #[serde(rename = "control.protectionOn")]
    ControlProtectionOn(Empty),
    /// Show only one window or area on stream, or stop.
    #[serde(rename = "control.spotlight")]
    ControlSpotlight(SpotlightParams),
    /// Click something Veil hid by mistake to show it, just this once.
    #[serde(rename = "control.reveal")]
    ControlReveal(Empty),
    /// Cover everything revealed again.
    #[serde(rename = "control.clearReveals")]
    ControlClearReveals(Empty),
    /// Use this picture on the pause screen (and switch it on).
    #[serde(rename = "pause.setImage")]
    PauseSetImage(PauseImageData),
    /// Forget the pause picture (and switch it off).
    #[serde(rename = "pause.clearImage")]
    PauseClearImage(Empty),
    /// A small copy of the pause picture, for the app's preview.
    #[serde(rename = "pause.getImage")]
    PauseGetImage(Empty),
    /// Answer the open "not sure" prompt (`Status::not_sure`): keep it
    /// hidden, show it, or keep everything waiting hidden.
    #[serde(rename = "notSure.answer")]
    NotSureAnswer(NotSureAnswer),
    /// Safe-start check: what private things are open right before going
    /// live (kinds and counts only).
    #[serde(rename = "safeStart.check")]
    SafeStartCheck(SafeStartCheck),
    /// Minimize windows the last safe-start check found ("Hide it").
    #[serde(rename = "safeStart.hide")]
    SafeStartHide(SafeStartHide),
    /// Save a value in the secrets vault (the Veil app only).
    #[serde(rename = "vault.add")]
    VaultAdd(VaultAdd),
    /// What the vault holds: ids, labels, length classes and dates, never a
    /// value or any part of one (the Veil app only).
    #[serde(rename = "vault.list")]
    VaultList(Empty),
    /// Forget one saved value (the Veil app only).
    #[serde(rename = "vault.remove")]
    VaultRemove(VaultRemove),
    /// Forget every saved value and delete the vault file (the Veil app only).
    #[serde(rename = "vault.clear")]
    VaultClear(Empty),
    /// The browser extension's host introduces itself (`browser` clients).
    #[serde(rename = "browser.attach")]
    BrowserAttach(BrowserAttach),
    /// Run the detectors over page text (`browser` clients). Stateless.
    #[serde(rename = "browser.scan")]
    BrowserScan(BrowserScan),
    /// What one browser window's active tab shows (notification).
    #[serde(rename = "browser.page")]
    BrowserPage(BrowserPage),
    /// A browser window closed (notification).
    #[serde(rename = "browser.gone")]
    BrowserGone(BrowserGone),
    /// The stream reports kept on this PC, newest first.
    #[serde(rename = "reports.list")]
    ReportsList(Empty),
    /// One stream report.
    #[serde(rename = "reports.get")]
    ReportsGet(ReportId),
    /// Delete one stream report.
    #[serde(rename = "reports.delete")]
    ReportsDelete(ReportId),
    /// Delete every stream report.
    #[serde(rename = "reports.clear")]
    ReportsClear(Empty),
    /// The lifetime counter.
    #[serde(rename = "lifetime.get")]
    LifetimeGet(Empty),
    /// Start the lifetime counter over from zero.
    #[serde(rename = "lifetime.reset")]
    LifetimeReset(Empty),
    /// How much of the PC Veil is using (sampled at most once a second).
    #[serde(rename = "perf.get")]
    PerfGet(Empty),
    /// Turn Veil off: end any session, write the off marker (`off.json`, so
    /// nothing starts the engine again until the user turns Veil back on),
    /// then exit. Only the app, the CLI and tests may call it.
    #[serde(rename = "engine.shutdown")]
    EngineShutdown(Empty),
    /// Is a PIN set, and is this connection unlocked?
    #[serde(rename = "lock.status")]
    LockStatus(Empty),
    /// Unlock this connection with the PIN.
    #[serde(rename = "lock.unlock")]
    LockUnlock(PinUnlock),
    /// Lock every connection again now.
    #[serde(rename = "lock.lock")]
    LockLock(Empty),
    /// Set or change the PIN (changing needs the current one).
    #[serde(rename = "lock.set")]
    LockSet(PinSet),
    /// Remove the PIN (needs it).
    #[serde(rename = "lock.clear")]
    LockClear(PinClear),
    /// The settings as a file to save (no PIN, pause picture or anything
    /// that only makes sense on this PC).
    #[serde(rename = "config.export")]
    ConfigExport(Empty),
    /// What importing a settings file would change, without changing it.
    #[serde(rename = "config.importPreview")]
    ConfigImportPreview(SettingsText),
    /// Import a settings file.
    #[serde(rename = "config.import")]
    ConfigImport(SettingsText),
}

impl Call {
    /// The method name on the wire, e.g. `"config.set"`.
    pub fn method(&self) -> &'static str {
        match self {
            Call::Hello(_) => "hello",
            Call::ConfigGet(_) => "config.get",
            Call::ConfigSet(_) => "config.set",
            Call::StatusGet(_) => "status.get",
            Call::HealthCheck(_) => "health.check",
            Call::SourcesList(_) => "sources.list",
            Call::DiscordAttach(_) => "discord.attach",
            Call::DiscordRegions(_) => "discord.regions",
            Call::SessionPrepare(_) => "session.prepare",
            Call::SessionStart(_) => "session.start",
            Call::SessionStop(_) => "session.stop",
            Call::PracticeSet(_) => "practice.set",
            Call::ControlPanic(_) => "control.panic",
            Call::ControlPause(_) => "control.pause",
            Call::ControlPickHide(_) => "control.pickHide",
            Call::ControlHideFrontApp(_) => "control.hideFrontApp",
            Call::ControlClearManual(_) => "control.clearManual",
            Call::ControlPreview(_) => "control.preview",
            Call::ControlHighlights(_) => "control.highlights",
            Call::DiscordHideShown(_) => "discord.hideShown",
            Call::PasteCheck(_) => "paste.check",
            Call::ControlProtectionOff(_) => "control.protectionOff",
            Call::ControlProtectionOn(_) => "control.protectionOn",
            Call::ControlSpotlight(_) => "control.spotlight",
            Call::ControlReveal(_) => "control.reveal",
            Call::ControlClearReveals(_) => "control.clearReveals",
            Call::PauseSetImage(_) => "pause.setImage",
            Call::PauseClearImage(_) => "pause.clearImage",
            Call::PauseGetImage(_) => "pause.getImage",
            Call::LockStatus(_) => "lock.status",
            Call::LockUnlock(_) => "lock.unlock",
            Call::LockLock(_) => "lock.lock",
            Call::LockSet(_) => "lock.set",
            Call::LockClear(_) => "lock.clear",
            Call::ConfigExport(_) => "config.export",
            Call::ConfigImportPreview(_) => "config.importPreview",
            Call::ConfigImport(_) => "config.import",
            Call::NotSureAnswer(_) => "notSure.answer",
            Call::SafeStartCheck(_) => "safeStart.check",
            Call::SafeStartHide(_) => "safeStart.hide",
            Call::VaultAdd(_) => "vault.add",
            Call::VaultList(_) => "vault.list",
            Call::VaultRemove(_) => "vault.remove",
            Call::VaultClear(_) => "vault.clear",
            Call::BrowserAttach(_) => "browser.attach",
            Call::BrowserScan(_) => "browser.scan",
            Call::BrowserPage(_) => "browser.page",
            Call::BrowserGone(_) => "browser.gone",
            Call::ReportsList(_) => "reports.list",
            Call::ReportsGet(_) => "reports.get",
            Call::ReportsDelete(_) => "reports.delete",
            Call::ReportsClear(_) => "reports.clear",
            Call::LifetimeGet(_) => "lifetime.get",
            Call::LifetimeReset(_) => "lifetime.reset",
            Call::PerfGet(_) => "perf.get",
            Call::EngineShutdown(_) => "engine.shutdown",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Empty {}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hello {
    pub token: String,
    pub client: ClientKind,
    pub client_version: String,
    pub protocol_version: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ClientKind {
    /// The Veil desktop app (the main UI).
    App,
    DiscordMod,
    Cli,
    Setup,
    Test,
    /// The browser extension, through its native messaging host
    /// (`veil-browser-host`). Can only call `browser.*` and only gets the
    /// `browserActive` event.
    Browser,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HelloResult {
    pub engine_version: String,
    pub protocol_version: u32,
    pub capabilities: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ConfigSet {
    pub config: Config,
}

/// Sent by the Discord mod once per renderer load (and again after reconnects).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordAttach {
    /// Discord main window HWND as a decimal string.
    pub hwnd: String,
    pub pid: u32,
    /// e.g. "1.0.9271"
    pub discord_version: String,
    pub channel: DiscordChannel,
    pub mod_version: String,
    /// Other client mods detected in this Discord (e.g. "vencord", "betterdiscord").
    pub coexisting_mods: Vec<String>,
    pub self_test: SelfTestReport,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DiscordChannel {
    Stable,
    Ptb,
    Canary,
    Development,
    Unknown,
}

/// Which Discord internals the mod found. If any `critical` check fails the mod
/// must not claim protection: it shows a warning before Go Live instead.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SelfTestReport {
    pub checks: Vec<Check>,
}

impl SelfTestReport {
    pub fn critical_ok(&self) -> bool {
        self.checks.iter().filter(|c| c.critical).all(|c| c.ok)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Check {
    pub id: String,
    pub ok: bool,
    pub critical: bool,
    #[serde(default)]
    pub message: String,
}

/// Areas of Discord's own UI to hide (DM list, invites, account details,
/// in-app toasts). High-frequency notification; send only when changed.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordRegions {
    /// Increments on every send; the engine ignores out-of-order messages.
    pub seq: u64,
    /// `window.devicePixelRatio` when measured.
    pub dpr: f64,
    pub regions: Vec<DomRegion>,
    /// What the DM / private channel gate knows. `None` means the mod isn't
    /// measuring (or is too old to say): the engine keeps that Discord window
    /// covered whole until a message says what's on screen.
    #[serde(default)]
    pub gate: Option<DiscordGate>,
    /// Discord's theme, light or dark (`None`: the mod can't tell, or is
    /// too old to say). With `style.matchTheme`, labels and solid blocks
    /// follow it during a protected Go Live from this Discord. A value this
    /// engine doesn't know (from a newer mod) reads as `None` rather than
    /// rejecting the message, so region updates never stop over it.
    #[serde(default, deserialize_with = "known_theme")]
    pub theme: Option<ColorScheme>,
}

/// `theme`: a known scheme, else `None` (null, missing, or any other value).
fn known_theme<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Option<ColorScheme>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Theme {
        Known(ColorScheme),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Option::<Theme>::deserialize(d)? {
        Some(Theme::Known(s)) => Some(s),
        Some(Theme::Other(_)) | None => None,
    })
}

/// The open DM or private channel, by kind only (never ids or names).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiscordGate {
    /// The open channel is one the gate hides; `None` for any other view.
    #[serde(default)]
    pub kind: Option<GateKind>,
    /// The user pressed Show on it for this visit: it reaches the stream.
    #[serde(default)]
    pub shown: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum GateKind {
    Dm,
    GroupDm,
    PrivateChannel,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DomRegion {
    /// Stable key for diffing (e.g. "dm-list", "invite:3").
    pub key: String,
    /// CSS pixels relative to the Discord window's client area (getBoundingClientRect).
    pub rect: CssRect,
    pub category: Category,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct CssRect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

// ---------------------------------------------------------------------------
// Browser extension (docs/browser-extension.md). Mirror:
// browser/src/shared/protocol.ts.

/// `browserActive` event: Veil is protecting or practising.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BrowserActive {
    pub active: bool,
}

/// Which browser the extension runs in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BrowserKind {
    Chrome,
    Edge,
    Brave,
    Opera,
    Vivaldi,
    Chromium,
    #[default]
    #[serde(other)]
    Other,
}

/// First call of a `browser` connection.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserAttach {
    #[serde(default)]
    pub browser: BrowserKind,
    /// The browser process that started the host (the host fills it in;
    /// the extension sends 0). Its top-level windows are the candidates.
    #[serde(default)]
    pub browser_pid: u32,
    #[serde(default)]
    pub extension_version: String,
}

/// Page text to run the detectors over. Nothing of it is kept.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BrowserScan {
    pub blocks: Vec<BrowserBlock>,
}

/// One block of page text (a paragraph, a cell, an input's value).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BrowserBlock {
    /// The extension's id for the block, echoed in hits.
    pub id: u32,
    pub text: String,
    /// Up to 256 UTF-16 units of the text before it in document order
    /// (labels such as "Password" in the cell to the left).
    #[serde(default)]
    pub before: String,
    /// Up to 256 UTF-16 units of the text after it.
    #[serde(default)]
    pub after: String,
    /// An input's or text area's value rather than page text.
    #[serde(default)]
    pub field: bool,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BrowserScanResult {
    pub hits: Vec<BrowserHit>,
}

/// Something private in a block: UTF-16 offsets into its `text`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrowserHit {
    pub block: u32,
    pub start: u32,
    pub end: u32,
    pub category: Category,
    pub confidence: f32,
}

/// `browser.attach` result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BrowserAttachResult {
    pub active: bool,
}

/// A browser window as `chrome.windows` gives it (DIPs).
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct BrowserWindow {
    pub id: i64,
    #[serde(default)]
    pub left: f64,
    #[serde(default)]
    pub top: f64,
    #[serde(default)]
    pub width: f64,
    #[serde(default)]
    pub height: f64,
    #[serde(default)]
    pub focused: bool,
    /// `normal`, `minimized`, `maximized`, `fullscreen`, ...
    #[serde(default)]
    pub state: String,
    #[serde(default)]
    pub incognito: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
pub struct CssSize {
    pub w: f64,
    pub h: f64,
}

/// A private item measured in the page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrowserPageHit {
    pub rect: CssRect,
    pub category: Category,
    pub confidence: f32,
}

/// A password field measured in the page.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BrowserPassword {
    pub rect: CssRect,
    /// Seen masked before and showing its value now.
    #[serde(default)]
    pub revealed: bool,
}

/// What one browser window's active tab shows. Rects are CSS pixels
/// relative to the top frame's viewport.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BrowserPage {
    pub seq: u64,
    pub window: BrowserWindow,
    #[serde(default)]
    pub tab: i64,
    /// The tab's URL; local only, never logged.
    #[serde(default)]
    pub url: Option<String>,
    /// The content script measured this tab's page.
    #[serde(default)]
    pub ready: bool,
    /// Everything visible outside `media` is text the extension reported.
    #[serde(default)]
    pub complete: bool,
    /// Wall clock (Unix ms) when the content script measured the page; 0
    /// when not ready. Says how old the report is.
    #[serde(default)]
    pub measured_at: f64,
    #[serde(default)]
    pub dpr: f64,
    #[serde(default)]
    pub viewport: CssSize,
    #[serde(default)]
    pub hits: Vec<BrowserPageHit>,
    #[serde(default)]
    pub passwords: Vec<BrowserPassword>,
    /// Areas the extension can't read (pictures, canvases, video, frames,
    /// plugins): read by OCR as usual.
    #[serde(default)]
    pub media: Vec<CssRect>,
}

/// A browser window closed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct BrowserGone {
    pub window: i64,
}

/// Limits the engine applies to browser messages.
pub mod browser_limits {
    /// UTF-16 units of one block's `text`.
    pub const MAX_BLOCK_UNITS: usize = 20_000;
    /// UTF-16 units of `before` / `after`.
    pub const MAX_CONTEXT_UNITS: usize = 256;
    /// Blocks per `browser.scan`.
    pub const MAX_BLOCKS: usize = 400;
    /// Bytes of text per `browser.scan`.
    pub const MAX_SCAN_BYTES: usize = 256 * 1024;
    pub const MAX_HITS: usize = 2_000;
    pub const MAX_PASSWORDS: usize = 64;
    pub const MAX_MEDIA: usize = 256;
    /// A window whose report is older than this goes back to normal reading.
    pub const STALE_MS: u64 = 2_500;
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionPrepareResult {
    /// The source id Discord should capture instead of the real one, e.g. "window:1234:0".
    pub output_source_id: String,
    /// Output window HWND as a decimal string.
    pub output_hwnd: String,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStart {
    /// The real source: "screen:<n>:0" or "window:<hwnd>:0" (from Discord's picker or `sources.list`).
    pub real_source_id: String,
    #[serde(default)]
    pub source_name: Option<String>,
    /// For screen sources: the display's bounds from Electron's `screen` API
    /// (physical pixels), to resolve which monitor "screen:<n>:0" means.
    #[serde(default)]
    pub display_bounds: Option<Rect>,
    /// The output source id the Discord mod swapped in (from `session.prepare`).
    /// `None` when the Veil app starts protection for use in any other app.
    #[serde(default)]
    pub output_source_id: Option<String>,
    pub context: StreamContext,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamContext {
    pub kind: StreamKind,
    #[serde(default)]
    pub guild_id: Option<String>,
    #[serde(default)]
    pub channel_id: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StreamKind {
    /// Started from the Veil app: share Veil's protected window in any app
    /// (Zoom, Teams, Meet, OBS, recorders...).
    Standalone,
    Dm,
    GroupDm,
    GuildVoice,
    Stage,
    Call,
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStartResult {
    pub session_id: String,
    /// The protected window to share in any app ("window:<hwnd>:0").
    pub output_source_id: String,
    pub output_hwnd: String,
}

/// Things the user can protect (for the Veil app's source picker).
/// Local-only data: window titles appear here because the user is choosing
/// what to share; never log them.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceList {
    pub monitors: Vec<MonitorSource>,
    pub windows: Vec<WindowSource>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MonitorSource {
    /// "screen:<n>:0"
    pub source_id: String,
    pub name: String,
    pub rect: Rect,
    pub primary: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WindowSource {
    /// "window:<hwnd>:0"
    pub source_id: String,
    pub title: String,
    pub exe: String,
    pub rect: Rect,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionStop {
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PracticeSet {
    pub enabled: bool,
    /// Optional source to practice on; default is the monitor Discord is on.
    #[serde(default)]
    pub source_id: Option<String>,
}

/// `control.hideFrontApp` params. `{}` hides the app, or the site for a
/// browser on a web page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HideFront {
    /// Hide only the page the browser in front shows (a blocked link).
    #[serde(default)]
    pub page: bool,
}

/// `paste.check` params: text the user is pasting into a chat. It is only
/// classified: the engine never logs, keeps or echoes it, and `Debug` never
/// prints it.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PasteCheck {
    pub text: String,
}

impl std::fmt::Debug for PasteCheck {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PasteCheck").finish_non_exhaustive()
    }
}

/// `paste.check` result: the kinds of secret found (`password`, `api_key`,
/// `private_key`, `seed_phrase`, `vault_secret`), each once; empty when
/// there is none.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PasteCheckResult {
    pub categories: Vec<Category>,
}

/// `control.protectionOff` params.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectionOff {
    /// How long, 1..=120 minutes (clamped); `None` uses
    /// `stream.protectionOffMinutes`.
    #[serde(default)]
    pub minutes: Option<u32>,
    /// The user confirmed it. Required under Paranoid (`bad_request`
    /// without it).
    #[serde(default)]
    pub confirmed: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProtectionOffResult {
    /// Milliseconds until protection turns itself back on.
    pub remaining_ms: u64,
}

/// `control.spotlight` params. `{}` toggles: off when on, else the window
/// in front.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotlightParams {
    /// `false` ends the spotlight; `None` toggles.
    #[serde(default)]
    pub on: Option<bool>,
    /// Turning on: let the user click a window (`click`) or drag an area
    /// (`box`) instead of taking the window in front. The outcome arrives as
    /// a `spotlightResult` event.
    #[serde(default)]
    pub pick: Option<PickMode>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotlightToggleResult {
    /// A spotlight is on now.
    pub on: bool,
    /// A pick started; its outcome comes as `spotlightResult`.
    pub picking: bool,
}

/// What a spotlight shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpotlightKind {
    /// One window (followed as it moves).
    Window,
    /// A fixed area of the screen.
    Area,
    /// The spotlit window isn't on screen (closed, minimized): everything
    /// is curtained until it's back or the spotlight ends.
    WindowGone,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SpotlightResult {
    /// What is spotlit now; `None` when the pick was cancelled or found
    /// nothing to spotlight (the spotlight is unchanged then).
    pub spotlight: Option<SpotlightKind>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RevealResult {
    pub outcome: RevealOutcome,
    /// The kind of thing clicked (`revealed`, `not_allowed`, `unsupported`).
    #[serde(default)]
    pub category: Option<Category>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RevealOutcome {
    /// That one detection shows now, until it changes or the stream ends.
    Revealed,
    /// Nothing Veil hides was there.
    Nothing,
    /// Never revealed: password fields, password managers, always-hidden
    /// apps, sites and links, private windows.
    NotAllowed,
    /// A cover reveal can't lift (whole windows, "checking" areas,
    /// Discord's own areas, your own hides, the Spotlight curtain, things
    /// only found in an app's text).
    Unsupported,
    /// The user pressed Esc.
    Cancelled,
}

/// A "not sure" prompt: Veil covered something it isn't sure is private
/// and asks whether to keep it hidden. By kind only: never the text, where
/// it is or what app it's in.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotSurePrompt {
    /// Opaque, per engine run. Answers name it, so a late answer to a
    /// prompt that has moved on does nothing.
    pub id: String,
    /// What it looks like.
    pub category: Category,
    /// How many more things Veil isn't sure about are waiting (covered,
    /// not asked about yet).
    #[serde(default)]
    pub more: u32,
}

/// `notSure.answer` params.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotSureAnswer {
    /// The prompt's [`NotSurePrompt::id`].
    pub id: String,
    pub choice: NotSureChoice,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotSureChoice {
    /// Keep it covered (and stop asking about it while it stays put).
    Keep,
    /// Show it, like click to reveal: until it changes or the stream ends.
    Show,
    /// Keep it and everything else waiting covered, without asking.
    KeepAll,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NotSureAnswerResult {
    pub outcome: NotSureOutcome,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NotSureOutcome {
    /// It stays covered.
    Kept,
    /// It shows now, until it changes.
    Shown,
    /// That prompt isn't open any more (answered elsewhere, timed out, or
    /// the thing went away). Whatever it was about stays covered.
    Gone,
}

/// `pause.setImage`: a PNG, JPEG, GIF or BMP file as base64, at most
/// [`PAUSE_IMAGE_MAX_BYTES`] before encoding.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PauseImageData {
    pub data: String,
}

/// Length only: never the picture.
impl std::fmt::Debug for PauseImageData {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PauseImageData")
            .field("len", &self.data.len())
            .finish()
    }
}

/// The size of the pause picture as used (shrunk to fit 1920x1080).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PauseImageSize {
    pub width: u32,
    pub height: u32,
}

/// `pause.getImage`: `image` is a small PNG of the picture (base64, at most
/// 480x270); `None` without a picture. `width`/`height`: the picture as used.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PauseImagePreview {
    #[serde(default)]
    pub image: Option<String>,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
}

/// Size only: never the picture.
impl std::fmt::Debug for PauseImagePreview {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PauseImagePreview")
            .field("image", &self.image.as_ref().map(String::len))
            .field("width", &self.width)
            .field("height", &self.height)
            .finish()
    }
}

/// `safeStart.check` params: what is about to be shared, as for
/// `session.start`. Without a source (or one the engine can't resolve)
/// every screen is checked.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeStartCheck {
    #[serde(default)]
    pub source_id: Option<String>,
    #[serde(default)]
    pub display_bounds: Option<Rect>,
}

/// `safeStart.check` result: kinds and counts only. Never titles, URLs,
/// text or exe names; window ids are opaque and only mean something to
/// `safeStart.hide` with this `checkId`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeStartReport {
    /// This check's id (random, per check).
    pub check_id: String,
    /// Nothing worth a warning was found.
    pub clean: bool,
    /// Screen checks answered in time. `false`: the check may have missed
    /// things (it never blocks going live).
    pub complete: bool,
    /// Whole windows of a private kind, most important first.
    #[serde(default)]
    pub windows: Vec<SafeStartWindows>,
    /// Things found on screen (a key in a terminal...), most important first.
    #[serde(default)]
    pub text: Vec<SafeStartText>,
}

/// Whole windows of one kind.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeStartWindows {
    pub category: Category,
    /// How many windows of this kind are on the shared area.
    pub count: u32,
    /// Opaque ids of the ones "Hide it" may minimize (never the window
    /// being shared); may be fewer than `count`.
    #[serde(default)]
    pub ids: Vec<String>,
}

/// Things of one kind found on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeStartText {
    pub category: Category,
    /// In how many windows.
    pub count: u32,
}

/// `safeStart.hide` params: minimize windows from one check. `ids`
/// omitted: every window that check offered.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SafeStartHide {
    pub check_id: String,
    #[serde(default)]
    pub ids: Option<Vec<String>>,
}

/// `safeStart.hide` result: how many windows were minimized.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SafeStartHideResult {
    pub hidden: u32,
}

/// `vault.add` params: a value to hide wherever it appears, and the user's
/// name for it. The value only ever travels from the Veil app to the engine:
/// no result, event or log carries it back, `Debug` prints neither field,
/// and it is wiped from memory when dropped.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct VaultAdd {
    /// Trimmed and cut to [`VAULT_MAX_LABEL_CHARS`] by the engine; may be empty.
    #[serde(default)]
    pub label: String,
    /// [`VAULT_MIN_CHARS`] to [`VAULT_MAX_CHARS`] characters once trimmed.
    pub value: Zeroizing<String>,
}

impl std::fmt::Debug for VaultAdd {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultAdd").finish_non_exhaustive()
    }
}

/// `vault.remove` params.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct VaultRemove {
    pub id: String,
}

/// Whether the vault file could be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum VaultStatus {
    /// Open (possibly empty): its values are being hidden.
    Ready,
    /// The file is there, but Windows won't unlock it: it was made by another
    /// Windows account or on another PC (or Windows was reinstalled).
    Locked,
    /// Not a Veil vault, or its contents are broken.
    Damaged,
    /// The file couldn't be read, or this system can't lock a vault.
    Unavailable,
}

/// One saved value as clients see it: never the value or any part of it.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultEntryInfo {
    /// Random, stable for the entry's life (`vault.remove`).
    pub id: String,
    /// The user's name for it (may be empty).
    pub label: String,
    pub length: VaultLength,
    /// How it is matched (short values only as a whole word...).
    pub matching: VaultMatching,
    /// When it was saved, Unix milliseconds.
    pub added_ms: u64,
}

/// Labels can be private too: `Debug` shows their length only.
impl std::fmt::Debug for VaultEntryInfo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VaultEntryInfo")
            .field("id", &self.id)
            .field("label_len", &self.label.len())
            .field("length", &self.length)
            .field("matching", &self.matching)
            .field("added_ms", &self.added_ms)
            .finish()
    }
}

// ---------------------------------------------------------------------------
// The PIN lock. PINs travel only in these requests: never in a result, an
// event or a log. `Debug` never prints them, and they're wiped from memory
// when the request is dropped.

/// `lock.unlock`: unlock this connection for a few minutes.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PinUnlock {
    pub pin: String,
    /// Also unlock the Discord mods connected now (their own few minutes),
    /// so Veil's buttons in Discord work again.
    #[serde(default)]
    pub discord: bool,
}

impl std::fmt::Debug for PinUnlock {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PinUnlock")
            .field("discord", &self.discord)
            .finish_non_exhaustive()
    }
}

impl Drop for PinUnlock {
    fn drop(&mut self) {
        self.pin.zeroize();
    }
}

/// `lock.set`: the new PIN, and the current one when a PIN is set.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PinSet {
    pub pin: String,
    #[serde(default)]
    pub old_pin: Option<String>,
}

impl std::fmt::Debug for PinSet {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PinSet").finish_non_exhaustive()
    }
}

impl Drop for PinSet {
    fn drop(&mut self) {
        self.pin.zeroize();
        if let Some(old) = self.old_pin.as_mut() {
            old.zeroize();
        }
    }
}

/// `lock.clear`: the current PIN.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PinClear {
    pub pin: String,
}

impl std::fmt::Debug for PinClear {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PinClear").finish_non_exhaustive()
    }
}

impl Drop for PinClear {
    fn drop(&mut self) {
        self.pin.zeroize();
    }
}

/// `lock.status`: the lock as the calling connection sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockInfo {
    /// A PIN is set.
    pub set: bool,
    /// This connection may change settings and turn protection down (always
    /// true without a PIN).
    pub unlocked: bool,
    /// How long this connection stays unlocked without using it (null
    /// without a PIN, and while locked).
    #[serde(default)]
    pub unlock_ms: Option<u64>,
    /// After wrong PINs: how long until the next try is allowed.
    #[serde(default)]
    pub retry_ms: Option<u64>,
    /// The lock file can't be read: everything stays locked until it's
    /// reset (docs/engine.md#pin-lock).
    #[serde(default)]
    pub damaged: bool,
}

/// `lock.unlock`, `lock.set` and `lock.clear`: whether the PIN was right.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockAttempt {
    pub ok: bool,
    /// Wrong PIN, or too soon after wrong ones: how long until the next try
    /// is allowed (null: try again now).
    #[serde(default)]
    pub retry_ms: Option<u64>,
}

/// The `lock` event: global facts only.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LockEvent {
    /// A PIN is set.
    pub set: bool,
}

// ---------------------------------------------------------------------------
// Settings files (export / import)

/// `config.export` result, and the params of `config.importPreview` /
/// `config.import`: a settings file's text. User data: never logged, and
/// `Debug` shows its length only.
#[derive(Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct SettingsText {
    pub text: String,
}

impl std::fmt::Debug for SettingsText {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SettingsText")
            .field("len", &self.text.len())
            .finish()
    }
}

/// `vault.list` result.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct VaultListing {
    pub status: VaultStatus,
    /// Oldest first. Empty unless `status` is `ready`.
    pub entries: Vec<VaultEntryInfo>,
    /// Most values the vault takes ([`VAULT_MAX_ENTRIES`]).
    pub max_entries: u32,
}

/// `config.importPreview`: what importing the file would change. Setting
/// names only, never their values.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportPreview {
    /// The file's format version (0: a bare config.json).
    pub format_version: u32,
    /// Made by a newer Veil: settings this one doesn't know are skipped.
    pub newer: bool,
    /// Settings that would change, in config order.
    pub changes: Vec<ImportChange>,
    /// Settings in the file this Veil couldn't use (unknown or invalid),
    /// by name. At most 20.
    pub skipped: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ImportChange {
    /// The setting: a config field (`"strictness"`), or a section's field
    /// (`"style.kind"`), as camelCase JSON names.
    pub key: String,
    /// For lists: how many entries now and after the import.
    #[serde(default)]
    pub before: Option<u32>,
    #[serde(default)]
    pub after: Option<u32>,
}

/// `on: None` toggles.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Toggle {
    #[serde(default)]
    pub on: Option<bool>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct ToggleResult {
    pub on: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct PickHide {
    pub mode: PickMode,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PickMode {
    /// Click a window or element.
    Click,
    /// Drag a box.
    Box,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PickResult {
    /// None when the user cancelled (Esc).
    pub added: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HideFrontAppResult {
    /// What was added to "always hide", e.g. {"kind":"app","value":"bitwarden.exe"}.
    pub added: Option<AddedRule>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AddedRule {
    pub kind: AddedRuleKind,
    pub value: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AddedRuleKind {
    App,
    Site,
    /// A blocked link (`control.hideFrontApp` with `page: true`).
    Link,
}

// ---------------------------------------------------------------------------
// Status / health

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub state: EngineState,
    pub panic: bool,
    pub paused: bool,
    /// Fail-closed is currently engaged (stream frozen/black because Veil stalled).
    pub failsafe: bool,
    /// A game is the focused window while protecting: with `game.mode` its
    /// moving picture is read less often, and with `game.hideHighlights` the
    /// highlights are paused (`highlights` keeps the session's own toggle).
    #[serde(default)]
    pub game_in_front: bool,
    /// How many things are hidden right now (the Discord badge number).
    pub hidden_count: u32,
    /// Distinct things hidden since the current session started.
    #[serde(default)]
    pub session_hidden_total: u32,
    pub by_category: BTreeMap<Category, u32>,
    pub fps: f32,
    /// Capture-to-output latency including holdback.
    pub latency_ms: f32,
    #[serde(default)]
    pub session_id: Option<String>,
    /// What started the current session (Discord Go Live, or the Veil app).
    #[serde(default)]
    pub session_kind: Option<StreamKind>,
    /// Protected window to share in other apps while a session runs.
    #[serde(default)]
    pub output_source_id: Option<String>,
    pub preview: bool,
    pub highlights: bool,
    /// A DM or private channel the user chose to show is on stream right now
    /// (kind only). `discord.hideShown` hides it again.
    #[serde(default)]
    pub discord_shown: Option<GateKind>,
    /// Protection is off (`control.protectionOff`): milliseconds until it
    /// turns itself back on. `None` while protection is on, and when idle.
    #[serde(default)]
    pub protection_off_ms: Option<u64>,
    /// A spotlight is on (`control.spotlight`): what it shows.
    #[serde(default)]
    pub spotlight: Option<SpotlightKind>,
    /// How many things the user revealed (`control.reveal`) are shown now.
    #[serde(default)]
    pub revealed_count: u32,
    /// The open "not sure" prompt, if any (one at a time; `notSure.answer`
    /// answers it). Kind only.
    #[serde(default)]
    pub not_sure: Option<NotSurePrompt>,
}

impl Default for Status {
    fn default() -> Self {
        Self {
            state: EngineState::Idle,
            panic: false,
            paused: false,
            failsafe: false,
            game_in_front: false,
            hidden_count: 0,
            session_hidden_total: 0,
            by_category: BTreeMap::new(),
            fps: 0.0,
            latency_ms: 0.0,
            session_id: None,
            session_kind: None,
            output_source_id: None,
            preview: false,
            highlights: false,
            discord_shown: None,
            protection_off_ms: None,
            spotlight: None,
            revealed_count: 0,
            not_sure: None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EngineState {
    Idle,
    Practice,
    Starting,
    Live,
    Stopping,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HealthReport {
    pub ok: bool,
    pub checks: Vec<Check>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub level: NoticeLevel,
    /// Machine-readable, e.g. "failsafe_engaged", "discord_updated", "mod_selftest_failed".
    pub code: String,
    /// Plain-English, safe to show (never contains screen text).
    pub message: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum NoticeLevel {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HotkeyEvent {
    pub action: HotkeyAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum HotkeyAction {
    Panic,
    Pause,
    PickHide,
    HideFrontApp,
    Preview,
    Highlights,
    ProtectionOff,
    Spotlight,
    Reveal,
}

// ---------------------------------------------------------------------------
// Stream reports, the lifetime counter, the performance meter
//
// Kinds, counts and times only: never screen text, titles, URLs, pixels or
// anything else from the screen. Reports are files on this PC (see
// docs/engine.md, "Stream reports").

/// Version of [`StreamReport`]'s shape (in each file).
pub const REPORT_VERSION: u32 = 1;

/// `reports.get` / `reports.delete` params.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ReportId {
    pub id: String,
}

/// `reports.list` result, newest first.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ReportList {
    pub reports: Vec<ReportSummary>,
}

/// `reports.delete` result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ReportDeleted {
    /// It was there (and is gone now).
    pub deleted: bool,
}

/// `reports.clear` result.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct ReportsCleared {
    /// How many reports were deleted.
    pub deleted: u32,
}

/// One report in a list, and the `reportReady` event.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportSummary {
    /// `<startedAt>-<sessionId>`: digits, a dash and hex (also the file name).
    pub id: String,
    /// The session the report is about (`Status.sessionId` while it ran).
    pub session_id: String,
    pub session_kind: StreamKind,
    /// Wall-clock start and end, Unix milliseconds.
    pub started_at: u64,
    pub ended_at: u64,
    pub duration_ms: u64,
    /// Distinct things hidden.
    pub hidden_total: u32,
    #[serde(default)]
    pub by_category: BTreeMap<Category, u32>,
    /// Near misses caught within the hold-back (see [`NearMisses`]).
    #[serde(default)]
    pub held_back: u32,
    /// Things covered after the hold-back had run out.
    #[serde(default)]
    pub late: u32,
}

/// What Veil hid during one protected stream, when, and the near misses.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StreamReport {
    /// [`REPORT_VERSION`] when written.
    pub version: u32,
    pub id: String,
    pub session_id: String,
    pub session_kind: StreamKind,
    /// Wall-clock start and end, Unix milliseconds.
    pub started_at: u64,
    pub ended_at: u64,
    pub duration_ms: u64,
    /// Settings when the stream started. `holdback_ms` is the shortest
    /// stream delay; with the adaptive delay on, `max_delay_ms` is the
    /// longest it may grow to and `peak_delay_ms` the longest it reached.
    pub strictness: Strictness,
    pub holdback_ms: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_delay_ms: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub peak_delay_ms: Option<u32>,
    /// Distinct things hidden (the session's "hidden" total).
    pub hidden_total: u32,
    /// The same, by kind. Sums to `hidden_total`.
    #[serde(default)]
    pub by_category: BTreeMap<Category, u32>,
    /// The most things hidden at once.
    #[serde(default)]
    pub peak_hidden: u32,
    pub timeline: Timeline,
    pub near_misses: NearMisses,
    /// Panic, pause, protection off and fail-safe periods, in order.
    #[serde(default)]
    pub spans: Vec<ReportSpan>,
    /// Periods past the cap that are only counted in `near_misses`.
    #[serde(default)]
    pub spans_dropped: u32,
}

impl StreamReport {
    pub fn summary(&self) -> ReportSummary {
        ReportSummary {
            id: self.id.clone(),
            session_id: self.session_id.clone(),
            session_kind: self.session_kind,
            started_at: self.started_at,
            ended_at: self.ended_at,
            duration_ms: self.duration_ms,
            hidden_total: self.hidden_total,
            by_category: self.by_category.clone(),
            held_back: self.near_misses.held_back,
            late: self.near_misses.late,
        }
    }
}

/// The stream in equal slices of time (a minute each, longer for long
/// streams so there are at most a few hundred).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Timeline {
    pub bucket_ms: u64,
    pub buckets: Vec<TimelineBucket>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TimelineBucket {
    /// Things that started being hidden in this slice, by kind.
    #[serde(default)]
    pub hidden: BTreeMap<Category, u32>,
    #[serde(default)]
    pub held_back: u32,
    #[serde(default)]
    pub late: u32,
    /// How long the stream showed a "checking" cover in this slice.
    #[serde(default)]
    pub checking_ms: u32,
}

/// Near misses and the moments the stream wasn't showing your screen as
/// usual. Definitions: docs/engine.md, "Stream reports".
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NearMisses {
    /// Read from changed content and covered before the hold-back of the
    /// frame Veil read it in ran out.
    pub held_back: u32,
    #[serde(default)]
    pub held_back_by_category: BTreeMap<Category, u32>,
    /// Covered after the hold-back ran out, but where it appeared was
    /// already covered as "checking".
    pub while_checking: u32,
    /// Covered after the hold-back ran out, outside a "checking" cover:
    /// viewers may have seen it for up to `late_max_ms`.
    pub late: u32,
    #[serde(default)]
    pub late_by_category: BTreeMap<Category, u32>,
    /// The longest a late thing may have shown, in ms.
    #[serde(default)]
    pub late_max_ms: u32,
    /// How long the stream showed at least one "checking" cover.
    #[serde(default)]
    pub checking_ms: u64,
    #[serde(default)]
    pub panic: Episodes,
    #[serde(default)]
    pub paused: Episodes,
    #[serde(default)]
    pub protection_off: Episodes,
    /// Veil fell behind or part of it stopped: changing areas covered, or
    /// the stream frozen or black, until it recovered.
    #[serde(default)]
    pub fail_safe: Episodes,
    /// Things the user revealed (click to reveal).
    #[serde(default)]
    pub reveals: u32,
    #[serde(default)]
    pub reveals_by_category: BTreeMap<Category, u32>,
}

/// How often something happened and for how long in all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Episodes {
    pub count: u32,
    pub total_ms: u64,
}

/// One period, in ms from the start of the stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReportSpan {
    pub kind: SpanKind,
    pub start_ms: u64,
    pub duration_ms: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SpanKind {
    Panic,
    Paused,
    ProtectionOff,
    FailSafe,
}

/// The lifetime counter: totals over every protected stream since `since`.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct LifetimeStats {
    /// Things Veil hid ("Veil has stopped 214 leaks").
    pub hidden_total: u64,
    pub by_category: BTreeMap<Category, u64>,
    /// Near misses caught within the hold-back.
    pub held_back: u64,
    /// Protected streams counted.
    pub streams: u64,
    /// Time protected, in ms.
    pub protected_ms: u64,
    /// When counting started (Unix ms; the first stream or the last
    /// reset); `None` before the first.
    pub since: Option<u64>,
}

/// `perf.get`: how much of the PC Veil is using. CPU is averaged over
/// `interval_ms`; samples are taken at most once a second.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PerfStats {
    /// What the CPU figures are averaged over (0 for the very first sample).
    pub interval_ms: u64,
    pub logical_cpus: u32,
    /// Veil's processes as a share of the whole PC's CPU (0–100).
    pub cpu_percent: f32,
    /// RAM Veil's processes use (working set), bytes.
    pub memory_bytes: u64,
    pub processes: Vec<ProcessPerf>,
    /// Protecting or practising: the figures below are live.
    pub capturing: bool,
    /// Frames captured and frames put on the protected output, per second.
    pub capture_fps: f32,
    pub output_fps: f32,
    /// Time to take a captured frame in, and to compose and present one.
    pub capture_ms: FrameTimes,
    pub compose_ms: FrameTimes,
    /// Capture to output, hold-back included.
    pub latency_ms: f32,
    /// Frames dropped since the stream or practice started.
    pub dropped_frames: u64,
    /// Text recognition: average time per round over the interval, and
    /// rounds per second.
    pub ocr_round_ms: f32,
    pub ocr_rounds_per_sec: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FrameTimes {
    pub p50: f32,
    pub p95: f32,
}

/// One group of Veil's processes.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProcessPerf {
    pub kind: ProcessKind,
    /// Processes in the group (the app's includes its WebView2 helpers).
    pub count: u32,
    pub cpu_percent: f32,
    pub memory_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ProcessKind {
    /// veil-engine.exe: capture, checks, the protected window.
    Engine,
    /// Veil.exe and its WebView2 helpers, while connected.
    App,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hide_front_app_params() {
        let r: Request =
            serde_json::from_str(r#"{"id":1,"method":"control.hideFrontApp","params":{}}"#)
                .unwrap();
        assert_eq!(r.call, Call::ControlHideFrontApp(HideFront { page: false }));
        let r: Request = serde_json::from_str(
            r#"{"id":2,"method":"control.hideFrontApp","params":{"page":true}}"#,
        )
        .unwrap();
        assert_eq!(r.call, Call::ControlHideFrontApp(HideFront { page: true }));
        let added = HideFrontAppResult {
            added: Some(AddedRule {
                kind: AddedRuleKind::Link,
                value: "example.com/a".into(),
            }),
        };
        let v = serde_json::to_value(&added).unwrap();
        assert_eq!(v["added"]["kind"], "link");
    }

    #[test]
    fn request_wire_shape() {
        let r: Request =
            serde_json::from_str(r#"{"id":7,"method":"control.panic","params":{"on":true}}"#)
                .unwrap();
        assert_eq!(r.id, Some(7));
        assert_eq!(r.call, Call::ControlPanic(Toggle { on: Some(true) }));

        let n: Request = serde_json::from_str(r#"{"method":"status.get","params":{}}"#).unwrap();
        assert_eq!(n.id, None);

        let s = serde_json::to_string(&Request {
            id: Some(1),
            call: Call::StatusGet(Empty {}),
        })
        .unwrap();
        assert_eq!(s, r#"{"id":1,"method":"status.get","params":{}}"#);
    }

    #[test]
    fn event_wire_shape() {
        let e = Event::Hotkey(HotkeyEvent {
            action: HotkeyAction::Panic,
        });
        assert_eq!(
            serde_json::to_string(&e).unwrap(),
            r#"{"event":"hotkey","data":{"action":"panic"}}"#
        );
    }

    #[test]
    fn an_unknown_discord_theme_reads_as_none() {
        // A newer mod may send a theme this engine doesn't know: the rest of
        // the message must still arrive.
        for theme in [
            r#""midnight""#,
            r#""DARK""#,
            "5",
            r#"{"name":"onyx"}"#,
            r#"["dark"]"#,
            "null",
        ] {
            let json = format!(
                r#"{{"method":"discord.regions","params":{{"seq":7,"dpr":1.25,"regions":[],"gate":{{"kind":null,"shown":false}},"theme":{theme}}}}}"#
            );
            let r: Request = serde_json::from_str(&json).unwrap_or_else(|e| panic!("{theme}: {e}"));
            let Call::DiscordRegions(p) = r.call else {
                panic!("not discord.regions")
            };
            assert_eq!(p.theme, None, "{theme}");
            assert_eq!((p.seq, p.dpr), (7, 1.25), "{theme}");
            assert_eq!(p.gate, Some(DiscordGate::default()), "{theme}");
        }
        let p: DiscordRegions =
            serde_json::from_str(r#"{"seq":1,"dpr":1.0,"regions":[],"theme":"dark"}"#).unwrap();
        assert_eq!(p.theme, Some(ColorScheme::Dark));
    }

    #[test]
    fn discord_gate_wire_shape() {
        let r: Request = serde_json::from_str(
            r#"{"method":"discord.regions","params":{"seq":1,"dpr":1.0,"regions":[]}}"#,
        )
        .unwrap();
        let Call::DiscordRegions(p) = r.call else {
            panic!("not discord.regions")
        };
        assert_eq!(p.gate, None, "older mods send no gate: unknown");
        assert_eq!(p.theme, None, "older mods send no theme: unknown");

        let p = DiscordRegions {
            seq: 2,
            dpr: 1.5,
            regions: Vec::new(),
            gate: Some(DiscordGate {
                kind: Some(GateKind::GroupDm),
                shown: true,
            }),
            theme: Some(ColorScheme::Light),
        };
        let json = serde_json::to_string(&p).unwrap();
        assert!(json.contains(r#""gate":{"kind":"group_dm","shown":true}"#));
        assert!(json.contains(r#""theme":"light""#));
        let back: DiscordRegions = serde_json::from_str(&json).unwrap();
        assert_eq!(back, p);

        let hide: Request =
            serde_json::from_str(r#"{"id":4,"method":"discord.hideShown","params":{}}"#).unwrap();
        assert_eq!(hide.call, Call::DiscordHideShown(Empty {}));
        assert_eq!(
            serde_json::to_string(&Event::DiscordHideShown(Empty {})).unwrap(),
            r#"{"event":"discordHideShown","data":{}}"#
        );

        let status: Status = serde_json::from_str(
            r#"{"state":"live","panic":false,"paused":false,"failsafe":false,"hiddenCount":0,"byCategory":{},"fps":0,"latencyMs":0,"preview":false,"highlights":false}"#,
        )
        .unwrap();
        assert_eq!(status.discord_shown, None);
        let shown = Status {
            discord_shown: Some(GateKind::PrivateChannel),
            ..Status::default()
        };
        assert!(
            serde_json::to_string(&shown)
                .unwrap()
                .contains(r#""discordShown":"private_channel""#)
        );
    }

    #[test]
    fn paste_check_wire_shape_and_debug() {
        let r: Request = serde_json::from_str(
            r#"{"id":9,"method":"paste.check","params":{"text":"hunter2-secret"}}"#,
        )
        .unwrap();
        let Call::PasteCheck(p) = &r.call else {
            panic!("not paste.check")
        };
        assert_eq!(p.text, "hunter2-secret");
        assert!(
            !format!("{r:?}").contains("hunter2"),
            "Debug never prints the text"
        );
        let out = PasteCheckResult {
            categories: vec![Category::Password, Category::ApiKey],
        };
        assert_eq!(
            serde_json::to_string(&out).unwrap(),
            r#"{"categories":["password","api_key"]}"#
        );
    }

    #[test]
    fn protection_off_wire_shape() {
        let r: Request = serde_json::from_str(
            r#"{"id":1,"method":"control.protectionOff","params":{"minutes":15,"confirmed":true}}"#,
        )
        .unwrap();
        assert_eq!(
            r.call,
            Call::ControlProtectionOff(ProtectionOff {
                minutes: Some(15),
                confirmed: true
            })
        );
        let r: Request =
            serde_json::from_str(r#"{"id":2,"method":"control.protectionOff","params":{}}"#)
                .unwrap();
        assert_eq!(r.call, Call::ControlProtectionOff(ProtectionOff::default()));
        let r: Request =
            serde_json::from_str(r#"{"id":3,"method":"control.protectionOn","params":{}}"#)
                .unwrap();
        assert_eq!(r.call, Call::ControlProtectionOn(Empty {}));
        assert_eq!(
            serde_json::to_string(&ProtectionOffResult {
                remaining_ms: 300_000
            })
            .unwrap(),
            r#"{"remainingMs":300000}"#
        );
        let off = Status {
            protection_off_ms: Some(4_000),
            ..Status::default()
        };
        assert!(
            serde_json::to_string(&off)
                .unwrap()
                .contains(r#""protectionOffMs":4000"#)
        );
        let older: Status = serde_json::from_str(
            r#"{"state":"live","panic":false,"paused":false,"failsafe":false,"hiddenCount":0,"byCategory":{},"fps":0,"latencyMs":0,"preview":false,"highlights":false}"#,
        )
        .unwrap();
        assert_eq!(older.protection_off_ms, None);
        assert_eq!(
            serde_json::to_string(&HotkeyAction::ProtectionOff).unwrap(),
            r#""protection_off""#
        );
    }

    #[test]
    fn spotlight_wire_shape() {
        let r: Request =
            serde_json::from_str(r#"{"id":1,"method":"control.spotlight","params":{}}"#).unwrap();
        assert_eq!(r.call, Call::ControlSpotlight(SpotlightParams::default()));
        let r: Request = serde_json::from_str(
            r#"{"id":2,"method":"control.spotlight","params":{"on":true,"pick":"box"}}"#,
        )
        .unwrap();
        assert_eq!(
            r.call,
            Call::ControlSpotlight(SpotlightParams {
                on: Some(true),
                pick: Some(PickMode::Box)
            })
        );
        assert_eq!(
            serde_json::to_string(&Event::SpotlightResult(SpotlightResult {
                spotlight: Some(SpotlightKind::WindowGone)
            }))
            .unwrap(),
            r#"{"event":"spotlightResult","data":{"spotlight":"window_gone"}}"#
        );
        assert_eq!(
            serde_json::to_string(&SpotlightToggleResult {
                on: true,
                picking: false
            })
            .unwrap(),
            r#"{"on":true,"picking":false}"#
        );
        let s = Status {
            spotlight: Some(SpotlightKind::Area),
            ..Status::default()
        };
        assert!(
            serde_json::to_string(&s)
                .unwrap()
                .contains(r#""spotlight":"area""#)
        );
    }

    #[test]
    fn reveal_wire_shape() {
        let r: Request =
            serde_json::from_str(r#"{"id":1,"method":"control.reveal","params":{}}"#).unwrap();
        assert_eq!(r.call, Call::ControlReveal(Empty {}));
        let r: Request =
            serde_json::from_str(r#"{"id":2,"method":"control.clearReveals","params":{}}"#)
                .unwrap();
        assert_eq!(r.call, Call::ControlClearReveals(Empty {}));
        assert_eq!(
            serde_json::to_string(&Event::RevealResult(RevealResult {
                outcome: RevealOutcome::NotAllowed,
                category: Some(Category::PasswordManager),
            }))
            .unwrap(),
            r#"{"event":"revealResult","data":{"outcome":"not_allowed","category":"password_manager"}}"#
        );
        let older: RevealResult = serde_json::from_str(r#"{"outcome":"cancelled"}"#).unwrap();
        assert_eq!(older.category, None);
        let s = Status {
            revealed_count: 2,
            ..Status::default()
        };
        assert!(
            serde_json::to_string(&s)
                .unwrap()
                .contains(r#""revealedCount":2"#)
        );
    }

    #[test]
    fn not_sure_wire_shape() {
        let r: Request = serde_json::from_str(
            r#"{"id":1,"method":"notSure.answer","params":{"id":"ab12-3","choice":"keep_all"}}"#,
        )
        .unwrap();
        assert_eq!(
            r.call,
            Call::NotSureAnswer(NotSureAnswer {
                id: "ab12-3".into(),
                choice: NotSureChoice::KeepAll
            })
        );
        assert_eq!(
            serde_json::to_string(&NotSureAnswerResult {
                outcome: NotSureOutcome::Shown
            })
            .unwrap(),
            r#"{"outcome":"shown"}"#
        );
        let s = Status {
            not_sure: Some(NotSurePrompt {
                id: "ab12-3".into(),
                category: Category::Email,
                more: 2,
            }),
            ..Status::default()
        };
        assert!(
            serde_json::to_string(&s)
                .unwrap()
                .contains(r#""notSure":{"id":"ab12-3","category":"email","more":2}"#)
        );
        let older: Status = serde_json::from_str(
            r#"{"state":"live","panic":false,"paused":false,"failsafe":false,"hiddenCount":0,"byCategory":{},"fps":0,"latencyMs":0,"preview":false,"highlights":false}"#,
        )
        .unwrap();
        assert_eq!(older.not_sure, None);
        let p: NotSurePrompt = serde_json::from_str(r#"{"id":"x","category":"phone"}"#).unwrap();
        assert_eq!(p.more, 0);
    }

    #[test]
    fn pause_image_wire_shape() {
        let r: Request = serde_json::from_str(
            r#"{"id":1,"method":"pause.setImage","params":{"data":"iVBORw0KGgo="}}"#,
        )
        .unwrap();
        assert_eq!(
            r.call,
            Call::PauseSetImage(PauseImageData {
                data: "iVBORw0KGgo=".into()
            })
        );
        // Debug never shows the picture.
        assert!(!format!("{r:?}").contains("iVBOR"));
        let r: Request =
            serde_json::from_str(r#"{"id":2,"method":"pause.clearImage","params":{}}"#).unwrap();
        assert_eq!(r.call, Call::PauseClearImage(Empty {}));
        let r: Request =
            serde_json::from_str(r#"{"id":3,"method":"pause.getImage","params":{}}"#).unwrap();
        assert_eq!(r.call, Call::PauseGetImage(Empty {}));
        assert_eq!(
            serde_json::to_string(&PauseImagePreview::default()).unwrap(),
            r#"{"image":null,"width":0,"height":0}"#
        );
        let p = PauseImagePreview {
            image: Some("QUJD".into()),
            width: 640,
            height: 360,
        };
        assert!(!format!("{p:?}").contains("QUJD"));
        assert_eq!(
            serde_json::to_string(&PauseImageSize {
                width: 640,
                height: 360
            })
            .unwrap(),
            r#"{"width":640,"height":360}"#
        );
        // Base64 of the largest file fits in one line with its envelope.
        assert!(PAUSE_IMAGE_MAX_BYTES.div_ceil(3) * 4 + 128 < 1024 * 1024);
    }

    #[test]
    fn safe_start_wire_shape() {
        let r: Request =
            serde_json::from_str(r#"{"id":1,"method":"safeStart.check","params":{}}"#).unwrap();
        assert_eq!(r.call, Call::SafeStartCheck(SafeStartCheck::default()));
        let r: Request = serde_json::from_str(
            r#"{"id":2,"method":"safeStart.check","params":{"sourceId":"screen:0:0","displayBounds":{"x":0,"y":0,"w":1920,"h":1080}}}"#,
        )
        .unwrap();
        assert_eq!(
            r.call,
            Call::SafeStartCheck(SafeStartCheck {
                source_id: Some("screen:0:0".into()),
                display_bounds: Some(Rect::new(0, 0, 1920, 1080)),
            })
        );
        let r: Request = serde_json::from_str(
            r#"{"id":3,"method":"safeStart.hide","params":{"checkId":"c1","ids":["a","b"]}}"#,
        )
        .unwrap();
        assert_eq!(
            r.call,
            Call::SafeStartHide(SafeStartHide {
                check_id: "c1".into(),
                ids: Some(vec!["a".into(), "b".into()]),
            })
        );
        let r: Request =
            serde_json::from_str(r#"{"id":4,"method":"safeStart.hide","params":{"checkId":"c1"}}"#)
                .unwrap();
        assert_eq!(
            r.call,
            Call::SafeStartHide(SafeStartHide {
                check_id: "c1".into(),
                ids: None,
            })
        );
        let report = SafeStartReport {
            check_id: "c1".into(),
            clean: false,
            complete: true,
            windows: vec![SafeStartWindows {
                category: Category::PasswordManager,
                count: 2,
                ids: vec!["w1".into()],
            }],
            text: vec![SafeStartText {
                category: Category::ApiKey,
                count: 1,
            }],
        };
        assert_eq!(
            serde_json::to_string(&report).unwrap(),
            r#"{"checkId":"c1","clean":false,"complete":true,"windows":[{"category":"password_manager","count":2,"ids":["w1"]}],"text":[{"category":"api_key","count":1}]}"#
        );
        assert_eq!(
            serde_json::to_string(&SafeStartHideResult { hidden: 1 }).unwrap(),
            r#"{"hidden":1}"#
        );
    }

    #[test]
    fn vault_wire_shapes_and_debug() {
        // Synthetic, obviously fake values.
        let value = "fake-vault-value-Q7x";
        let line = serde_json::json!({
            "id": 5,
            "method": "vault.add",
            "params": {"label": "Fake bank login", "value": value}
        })
        .to_string();
        let r: Request = serde_json::from_str(&line).unwrap();
        let Call::VaultAdd(p) = &r.call else {
            panic!("not vault.add")
        };
        assert_eq!(p.value.as_str(), value);
        assert_eq!(p.label, "Fake bank login");
        let dbg = format!("{r:?}");
        assert!(!dbg.contains(value), "Debug never prints the value");
        assert!(!dbg.contains("Fake bank"), "or the label");
        // The label may be left out.
        let r: Request = serde_json::from_str(
            r#"{"id":6,"method":"vault.add","params":{"value":"fake-vault-2"}}"#,
        )
        .unwrap();
        assert!(matches!(&r.call, Call::VaultAdd(p) if p.label.is_empty()));
        for (line, call) in [
            (
                r#"{"id":1,"method":"vault.list","params":{}}"#,
                Call::VaultList(Empty {}),
            ),
            (
                r#"{"id":2,"method":"vault.clear","params":{}}"#,
                Call::VaultClear(Empty {}),
            ),
            (
                r#"{"id":3,"method":"vault.remove","params":{"id":"0f3a9c11d2e4b507"}}"#,
                Call::VaultRemove(VaultRemove {
                    id: "0f3a9c11d2e4b507".into(),
                }),
            ),
        ] {
            assert_eq!(serde_json::from_str::<Request>(line).unwrap().call, call);
        }
        let entry = VaultEntryInfo {
            id: "0f3a9c11d2e4b507".into(),
            label: "Fake bank login".into(),
            length: VaultLength::Medium,
            matching: VaultMatching::WholeWord,
            added_ms: 1_765_000_000_000,
        };
        assert!(!format!("{entry:?}").contains("Fake bank"));
        let listing = VaultListing {
            status: VaultStatus::Ready,
            entries: vec![entry],
            max_entries: VAULT_MAX_ENTRIES as u32,
        };
        assert_eq!(
            serde_json::to_string(&listing).unwrap(),
            r#"{"status":"ready","entries":[{"id":"0f3a9c11d2e4b507","label":"Fake bank login","length":"medium","matching":"whole_word","addedMs":1765000000000}],"maxEntries":64}"#
        );
        assert_eq!(
            serde_json::to_string(&VaultStatus::Locked).unwrap(),
            r#""locked""#
        );
        assert_eq!(
            serde_json::to_string(&VaultMatching::ExactOnly).unwrap(),
            r#""exact_only""#
        );
        // The paste guard can report a vault value.
        assert_eq!(
            serde_json::to_string(&PasteCheckResult {
                categories: vec![Category::VaultSecret]
            })
            .unwrap(),
            r#"{"categories":["vault_secret"]}"#
        );
        // The largest value fits in one line, whatever it holds.
        const { assert!(VAULT_MAX_CHARS * 6 + 256 < 1024 * 1024) };
    }

    #[test]
    fn report_methods_wire_shape() {
        for (line, call) in [
            (
                r#"{"id":1,"method":"reports.list","params":{}}"#,
                Call::ReportsList(Empty {}),
            ),
            (
                r#"{"id":1,"method":"reports.get","params":{"id":"1765000000000-ab12"}}"#,
                Call::ReportsGet(ReportId {
                    id: "1765000000000-ab12".into(),
                }),
            ),
            (
                r#"{"id":1,"method":"reports.delete","params":{"id":"x"}}"#,
                Call::ReportsDelete(ReportId { id: "x".into() }),
            ),
            (
                r#"{"id":1,"method":"reports.clear","params":{}}"#,
                Call::ReportsClear(Empty {}),
            ),
            (
                r#"{"id":1,"method":"lifetime.get","params":{}}"#,
                Call::LifetimeGet(Empty {}),
            ),
            (
                r#"{"id":1,"method":"lifetime.reset","params":{}}"#,
                Call::LifetimeReset(Empty {}),
            ),
            (
                r#"{"id":1,"method":"perf.get","params":{}}"#,
                Call::PerfGet(Empty {}),
            ),
            (
                r#"{"id":1,"method":"engine.shutdown","params":{}}"#,
                Call::EngineShutdown(Empty {}),
            ),
        ] {
            let r: Request = serde_json::from_str(line).unwrap();
            assert_eq!(r.call, call, "{line}");
        }
        assert_eq!(
            serde_json::to_string(&ReportDeleted { deleted: true }).unwrap(),
            r#"{"deleted":true}"#
        );
        assert_eq!(
            serde_json::to_string(&ReportsCleared { deleted: 3 }).unwrap(),
            r#"{"deleted":3}"#
        );
    }

    fn sample_report() -> StreamReport {
        let mut by_category = BTreeMap::new();
        by_category.insert(Category::Email, 2);
        StreamReport {
            version: REPORT_VERSION,
            id: "1765000000000-00ab".into(),
            session_id: "00ab".into(),
            session_kind: StreamKind::GuildVoice,
            started_at: 1_765_000_000_000,
            ended_at: 1_765_000_120_000,
            duration_ms: 120_000,
            strictness: Strictness::Balanced,
            holdback_ms: 100,
            max_delay_ms: Some(400),
            peak_delay_ms: Some(180),
            hidden_total: 2,
            by_category: by_category.clone(),
            peak_hidden: 2,
            timeline: Timeline {
                bucket_ms: 60_000,
                buckets: vec![
                    TimelineBucket {
                        hidden: by_category,
                        held_back: 1,
                        late: 0,
                        checking_ms: 250,
                    },
                    TimelineBucket::default(),
                ],
            },
            near_misses: NearMisses {
                held_back: 1,
                late: 1,
                late_max_ms: 40,
                panic: Episodes {
                    count: 1,
                    total_ms: 3_000,
                },
                ..NearMisses::default()
            },
            spans: vec![ReportSpan {
                kind: SpanKind::ProtectionOff,
                start_ms: 1_000,
                duration_ms: 60_000,
            }],
            spans_dropped: 0,
        }
    }

    #[test]
    fn report_and_event_wire_shape() {
        let report = sample_report();
        let v = serde_json::to_value(&report).unwrap();
        assert_eq!(v["sessionKind"], "guild_voice");
        assert_eq!(v["strictness"], "balanced");
        assert_eq!(v["byCategory"]["email"], 2);
        assert_eq!(v["timeline"]["bucketMs"], 60_000);
        assert_eq!(v["timeline"]["buckets"][0]["checkingMs"], 250);
        assert_eq!(v["nearMisses"]["heldBack"], 1);
        assert_eq!(v["nearMisses"]["lateMaxMs"], 40);
        assert_eq!(v["nearMisses"]["panic"]["totalMs"], 3_000);
        assert_eq!(v["spans"][0]["kind"], "protection_off");
        let back: StreamReport = serde_json::from_value(v).unwrap();
        assert_eq!(back, report);

        let e = Event::ReportReady(report.summary());
        let json = serde_json::to_string(&e).unwrap();
        assert!(
            json.starts_with(r#"{"event":"reportReady","data":{"id":"1765000000000-00ab","sessionId":"00ab","sessionKind":"guild_voice","startedAt":1765000000000"#),
            "{json}"
        );
        assert!(json.contains(r#""heldBack":1,"late":1"#), "{json}");

        // A minimal summary (older engines) still reads.
        let s: ReportSummary = serde_json::from_str(
            r#"{"id":"a","sessionId":"b","sessionKind":"standalone","startedAt":1,"endedAt":2,"durationMs":1,"hiddenTotal":0}"#,
        )
        .unwrap();
        assert!(s.by_category.is_empty() && s.held_back == 0);
    }

    #[test]
    fn lifetime_and_perf_wire_shape() {
        let l: LifetimeStats = serde_json::from_str("{}").unwrap();
        assert_eq!(l, LifetimeStats::default());
        let l = LifetimeStats {
            hidden_total: 214,
            streams: 3,
            since: Some(5),
            ..LifetimeStats::default()
        };
        let json = serde_json::to_string(&l).unwrap();
        assert_eq!(
            json,
            r#"{"hiddenTotal":214,"byCategory":{},"heldBack":0,"streams":3,"protectedMs":0,"since":5}"#
        );
        let p = PerfStats {
            interval_ms: 1_000,
            logical_cpus: 8,
            cpu_percent: 2.5,
            memory_bytes: 100,
            processes: vec![ProcessPerf {
                kind: ProcessKind::Engine,
                count: 1,
                cpu_percent: 2.5,
                memory_bytes: 100,
            }],
            capture_ms: FrameTimes { p50: 1.0, p95: 2.0 },
            ..PerfStats::default()
        };
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["cpuPercent"], 2.5);
        assert_eq!(v["processes"][0]["kind"], "engine");
        assert_eq!(v["captureMs"]["p95"], 2.0);
        assert_eq!(v["ocrRoundsPerSec"], 0.0);
    }

    #[test]
    fn lock_wire_shape_and_debug_never_prints_a_pin() {
        let r: Request = serde_json::from_str(
            r#"{"id":1,"method":"lock.unlock","params":{"pin":"8642","discord":true}}"#,
        )
        .unwrap();
        let Call::LockUnlock(p) = &r.call else {
            panic!("not lock.unlock")
        };
        assert_eq!((p.pin.as_str(), p.discord), ("8642", true));
        assert!(!format!("{r:?}").contains("8642"));
        let r: Request =
            serde_json::from_str(r#"{"id":2,"method":"lock.unlock","params":{"pin":"8642"}}"#)
                .unwrap();
        let Call::LockUnlock(p) = &r.call else {
            panic!("not lock.unlock")
        };
        assert!(!p.discord, "older clients don't send discord");

        let r: Request = serde_json::from_str(
            r#"{"id":3,"method":"lock.set","params":{"pin":"97531","oldPin":"8642"}}"#,
        )
        .unwrap();
        let Call::LockSet(p) = &r.call else {
            panic!("not lock.set")
        };
        assert_eq!(p.old_pin.as_deref(), Some("8642"));
        let dbg = format!("{r:?}");
        assert!(!dbg.contains("97531") && !dbg.contains("8642"));
        let r: Request =
            serde_json::from_str(r#"{"id":4,"method":"lock.set","params":{"pin":"97531"}}"#)
                .unwrap();
        let Call::LockSet(p) = &r.call else {
            panic!("not lock.set")
        };
        assert_eq!(p.old_pin, None);

        let r: Request =
            serde_json::from_str(r#"{"id":5,"method":"lock.clear","params":{"pin":"97531"}}"#)
                .unwrap();
        assert!(!format!("{r:?}").contains("97531"));
        for (method, call) in [
            ("lock.status", Call::LockStatus(Empty {})),
            ("lock.lock", Call::LockLock(Empty {})),
        ] {
            let r: Request =
                serde_json::from_str(&format!(r#"{{"id":6,"method":"{method}","params":{{}}}}"#))
                    .unwrap();
            assert_eq!(r.call, call);
        }

        assert_eq!(
            serde_json::to_string(&LockInfo {
                set: true,
                unlocked: true,
                unlock_ms: Some(300_000),
                retry_ms: None,
                damaged: false,
            })
            .unwrap(),
            r#"{"set":true,"unlocked":true,"unlockMs":300000,"retryMs":null,"damaged":false}"#
        );
        assert_eq!(
            serde_json::to_string(&LockAttempt {
                ok: false,
                retry_ms: Some(30_000)
            })
            .unwrap(),
            r#"{"ok":false,"retryMs":30000}"#
        );
        assert_eq!(
            serde_json::to_string(&Event::Lock(LockEvent { set: true })).unwrap(),
            r#"{"event":"lock","data":{"set":true}}"#
        );
        assert_eq!(
            serde_json::to_string(&Response::err(7, ErrorCode::Locked, "Veil is locked")).unwrap(),
            r#"{"id":7,"ok":false,"error":{"code":"locked","message":"Veil is locked"}}"#
        );
    }

    #[test]
    fn settings_file_wire_shape() {
        let r: Request = serde_json::from_str(
            r#"{"id":1,"method":"config.import","params":{"text":"{\"personalWords\":[\"Example\"]}"}}"#,
        )
        .unwrap();
        let Call::ConfigImport(p) = &r.call else {
            panic!("not config.import")
        };
        assert!(p.text.contains("Example"));
        assert!(
            !format!("{r:?}").contains("Example"),
            "Debug shows the length only"
        );
        let r: Request = serde_json::from_str(
            r#"{"id":2,"method":"config.importPreview","params":{"text":"{}"}}"#,
        )
        .unwrap();
        assert!(matches!(r.call, Call::ConfigImportPreview(_)));
        let r: Request =
            serde_json::from_str(r#"{"id":3,"method":"config.export","params":{}}"#).unwrap();
        assert_eq!(r.call, Call::ConfigExport(Empty {}));
        let preview = ImportPreview {
            format_version: 1,
            newer: false,
            changes: vec![
                ImportChange {
                    key: "strictness".into(),
                    before: None,
                    after: None,
                },
                ImportChange {
                    key: "personalWords".into(),
                    before: Some(1),
                    after: Some(3),
                },
            ],
            skipped: vec!["futureThing".into()],
        };
        assert_eq!(
            serde_json::to_string(&preview).unwrap(),
            r#"{"formatVersion":1,"newer":false,"changes":[{"key":"strictness","before":null,"after":null},{"key":"personalWords","before":1,"after":3}],"skipped":["futureThing"]}"#
        );
    }

    #[test]
    fn call_method_names_match_the_wire() {
        let calls = vec![
            Call::ConfigGet(Empty {}),
            Call::ConfigSet(ConfigSet {
                config: Config::default(),
            }),
            Call::StatusGet(Empty {}),
            Call::HealthCheck(Empty {}),
            Call::SourcesList(Empty {}),
            Call::DiscordHideShown(Empty {}),
            Call::SessionPrepare(Empty {}),
            Call::SessionStop(SessionStop::default()),
            Call::PracticeSet(PracticeSet {
                enabled: false,
                source_id: None,
            }),
            Call::ControlPanic(Toggle::default()),
            Call::ControlPause(Toggle::default()),
            Call::ControlPickHide(PickHide {
                mode: PickMode::Click,
            }),
            Call::ControlHideFrontApp(HideFront::default()),
            Call::ControlClearManual(Empty {}),
            Call::ControlPreview(Toggle::default()),
            Call::ControlHighlights(Toggle::default()),
            Call::PasteCheck(PasteCheck::default()),
            Call::ControlProtectionOff(ProtectionOff::default()),
            Call::ControlProtectionOn(Empty {}),
            Call::ControlSpotlight(SpotlightParams::default()),
            Call::ControlReveal(Empty {}),
            Call::ControlClearReveals(Empty {}),
            Call::PauseSetImage(PauseImageData::default()),
            Call::PauseClearImage(Empty {}),
            Call::PauseGetImage(Empty {}),
            Call::LockStatus(Empty {}),
            Call::LockUnlock(PinUnlock::default()),
            Call::LockLock(Empty {}),
            Call::LockSet(PinSet::default()),
            Call::LockClear(PinClear::default()),
            Call::ConfigExport(Empty {}),
            Call::ConfigImportPreview(SettingsText::default()),
            Call::ConfigImport(SettingsText::default()),
            Call::BrowserAttach(BrowserAttach {
                browser: BrowserKind::default(),
                browser_pid: 0,
                extension_version: String::new(),
            }),
            Call::BrowserScan(BrowserScan::default()),
            Call::BrowserPage(BrowserPage::default()),
            Call::BrowserGone(BrowserGone::default()),
        ];
        for c in calls {
            let name = c.method();
            let v = serde_json::to_value(Request { id: None, call: c }).unwrap();
            assert_eq!(v["method"], name);
        }
    }

    #[test]
    fn browser_page_wire_shape() {
        let r: Request = serde_json::from_str(
            r#"{"method":"browser.page","params":{"seq":3,"window":{"id":7,"left":0,"top":0,
            "width":800,"height":600,"focused":true,"state":"normal","incognito":false},
            "tab":9,"ready":true,"complete":true,"measuredAt":1765000000123.5,"dpr":1.25,
            "viewport":{"w":640,"h":480},"hits":[],"passwords":[],"media":[]}}"#,
        )
        .unwrap();
        let Call::BrowserPage(p) = r.call else {
            panic!("not a page");
        };
        assert_eq!((p.seq, p.window.id, p.tab), (3, 7, 9));
        assert!(p.ready && p.complete);
        assert_eq!(p.measured_at, 1_765_000_000_123.5);
        let v = serde_json::to_value(&p).unwrap();
        assert_eq!(v["measuredAt"], 1_765_000_000_123.5);
        // Older extensions leave it out: 0, nothing to vouch with.
        let r: Request = serde_json::from_str(
            r#"{"method":"browser.page","params":{"seq":1,"window":{"id":1}}}"#,
        )
        .unwrap();
        let Call::BrowserPage(p) = r.call else {
            panic!("not a page");
        };
        assert_eq!(p.measured_at, 0.0);
    }

    #[test]
    fn response_wire_shape() {
        let r = Response::err(3, ErrorCode::NoSession, "nope");
        assert_eq!(
            serde_json::to_string(&r).unwrap(),
            r#"{"id":3,"ok":false,"error":{"code":"no_session","message":"nope"}}"#
        );
    }
}

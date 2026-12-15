//! Every IPC method (see docs/ipc-protocol.md). Hotkeys run the same
//! `control_*` functions.

use std::sync::Arc;

use serde::Serialize;
use veil_capture::pause_image::{self, PauseImageError, THUMB_HEIGHT, THUMB_WIDTH};
use veil_capture::{CaptureTarget, PickKind};
use veil_core::Rect;
use veil_core::apps::{AppClass, classify_app};
use veil_core::config::{
    AppAction, AppRule, Config, PROTECTION_OFF_MAX_MINUTES, Strictness, normalize_domain,
};
use veil_core::detect::PasteGuard;
use veil_core::links;
use veil_core::policy::SpotlightTarget;
use veil_core::scene::{WindowInfo, WindowKind};
use veil_protocol::{
    AddedRule, AddedRuleKind, Call, ClientKind, DiscordAttach, DiscordRegions, Empty, ErrorCode,
    Event, HideFrontAppResult, NotSureAnswerResult, NotSureChoice, NotSureOutcome, NoticeLevel,
    PAUSE_IMAGE_MAX_BYTES, PasteCheck, PasteCheckResult, PauseImagePreview, PauseImageSize,
    PickMode, PracticeSet, ProtectionOffResult, SessionPrepareResult, SessionStart,
    SessionStartResult, SessionStop, SpotlightToggleResult, StreamKind, ToggleResult, VaultAdd,
    VaultRemove,
};

use super::{ApiError, ApiResult, ClientCtx, DiscordClient, Engine, Inner, PickPurpose, VaultView};
use crate::components::Sensor;
use crate::health;
use crate::not_sure::Answered;
use crate::pause_picture;
use crate::platform::{self, screen_index};
use crate::repair::CODE_RESTART_NEEDED;
use crate::scene::{self, DomSet};
use crate::session::SpotState;
use crate::session::{self, Phase, Transition, new_session_id};
use crate::vault;

/// More DOM regions than this in one message are ignored (abuse guard).
pub const MAX_DOM_REGIONS: usize = 512;

/// Why `control.protectionOff` was refused under Paranoid.
pub const PARANOID_CONFIRM: &str =
    "Under Paranoid, turning protection off needs your confirmation in the Veil app";

/// Veil's own executables never get an "always hide" rule.
const OWN_EXES: &[&str] = &["veil.exe", "veil-engine.exe"];

pub(super) fn json<T: Serialize>(value: T) -> ApiResult {
    serde_json::to_value(value).map_err(|_| ApiError::internal("couldn't encode the result"))
}

fn empty() -> ApiResult {
    Ok(serde_json::json!({}))
}

/// A vault problem as an IPC error (never a value, a label or a path).
fn vault_error(e: vault::VaultError) -> ApiError {
    use vault::VaultError as E;
    let code = match &e {
        E::NotOpen(_) => ErrorCode::NotReady,
        E::Value(_) | E::Duplicate | E::Full | E::NoSuchEntry => ErrorCode::BadRequest,
        E::Save(_) => ErrorCode::Internal,
    };
    ApiError::new(code, e.to_string())
}

/// A picture problem in the user's words (never the picture or a path).
fn picture_error(e: PauseImageError) -> String {
    match e {
        PauseImageError::TooLarge => "the picture file is too large (750 KB at most)".into(),
        other => other.to_string(),
    }
}

impl Engine {
    /// Run one authenticated call. `hello` is handled by the connection.
    /// Guarded methods (`ipc::conn::GUARDED`) need the connection unlocked
    /// while a PIN is set.
    pub fn handle(&self, ctx: &ClientCtx, call: Call) -> ApiResult {
        if self.is_shutting_down() {
            return Err(ApiError::not_ready("the engine is shutting down"));
        }
        // A browser connection can only report pages, and only it can.
        let browser_call = matches!(
            call,
            Call::BrowserAttach(_)
                | Call::BrowserScan(_)
                | Call::BrowserPage(_)
                | Call::BrowserGone(_)
        );
        match ctx.kind {
            Some(ClientKind::Browser) if !browser_call => {
                return Err(ApiError::new(
                    ErrorCode::Unauthorized,
                    "the browser extension can only report pages",
                ));
            }
            Some(ClientKind::Browser | ClientKind::Test) => {}
            _ if browser_call => {
                return Err(ApiError::new(
                    ErrorCode::Unauthorized,
                    "only the browser extension reports pages",
                ));
            }
            _ => {}
        }
        let shows = matches!(&call, Call::NotSureAnswer(p) if p.choice == NotSureChoice::Show);
        if crate::ipc::conn::guarded(call.method()) || shows {
            self.require_unlocked(ctx)?;
        }
        match call {
            Call::Hello(_) => Err(ApiError::bad_request("already connected")),
            Call::ConfigGet(_) => json(self.current_config()),
            Call::ConfigSet(p) => self.config_set(p.config),
            Call::StatusGet(_) => {
                let inner = self.inner.lock();
                json(self.status_of(&inner))
            }
            Call::HealthCheck(_) => self.health_check(),
            Call::SourcesList(_) => self.sources_list(),
            Call::DiscordAttach(p) => self.discord_attach(ctx, p),
            Call::DiscordRegions(p) => {
                self.discord_regions(ctx, p);
                empty()
            }
            Call::SessionPrepare(_) => self.session_prepare(),
            Call::SessionStart(p) => self.session_start(ctx, p),
            Call::SessionStop(p) => self.session_stop(p),
            Call::PracticeSet(p) => self.practice_set(p),
            Call::ControlPanic(t) => self.control_panic(t.on),
            Call::ControlPause(t) => self.control_pause(t.on),
            Call::ControlPickHide(p) => self.control_pick(p.mode),
            Call::ControlHideFrontApp(p) => self.control_hide_front_app(ctx, p.page),
            Call::ControlClearManual(_) => self.control_clear_manual(),
            Call::ControlPreview(t) => self.control_preview(t.on),
            Call::ControlHighlights(t) => self.control_highlights(t.on),
            Call::DiscordHideShown(_) => self.discord_hide_shown(),
            Call::PasteCheck(p) => self.paste_check(p),
            Call::ControlProtectionOff(p) => self.control_protection_off(p.minutes, p.confirmed),
            Call::ControlProtectionOn(_) => self.control_protection_on(),
            Call::ControlSpotlight(p) => self.control_spotlight(ctx, p.on, p.pick),
            Call::ControlReveal(_) => self.control_reveal(),
            Call::ControlClearReveals(_) => self.control_clear_reveals(),
            Call::PauseSetImage(p) => self.pause_set_image(&p.data),
            Call::PauseClearImage(_) => self.pause_clear_image(),
            Call::PauseGetImage(_) => self.pause_get_image(),
            Call::NotSureAnswer(p) => self.not_sure_answer(&p.id, p.choice),
            Call::SafeStartCheck(p) => self.safe_start_check(p),
            Call::SafeStartHide(p) => self.safe_start_hide(p),
            Call::VaultAdd(p) => self.vault_add(ctx, p),
            Call::VaultList(_) => self.vault_list(ctx),
            Call::VaultRemove(p) => self.vault_remove(ctx, p),
            Call::VaultClear(_) => self.vault_clear(ctx),
            Call::ReportsList(_) => self.reports_list(),
            Call::ReportsGet(p) => self.reports_get(&p.id),
            Call::ReportsDelete(p) => self.reports_delete(&p.id),
            Call::ReportsClear(_) => self.reports_clear(),
            Call::LifetimeGet(_) => self.lifetime_get(),
            Call::LifetimeReset(_) => self.lifetime_reset(),
            Call::PerfGet(_) => self.perf_get(),
            Call::LockStatus(_) => self.lock_status(ctx),
            Call::LockUnlock(p) => self.lock_unlock(ctx, &p),
            Call::LockLock(_) => self.lock_lock(),
            Call::LockSet(p) => self.lock_set(ctx, &p),
            Call::LockClear(p) => self.lock_clear(&p),
            Call::ConfigExport(_) => self.config_export(),
            Call::ConfigImportPreview(p) => self.config_import_preview(&p.text),
            Call::ConfigImport(p) => self.config_import(&p.text),
            Call::BrowserAttach(p) => self.browser_attach(ctx, p),
            Call::BrowserScan(p) => self.browser_scan(p),
            Call::BrowserPage(p) => {
                self.browser_page(ctx, p);
                empty()
            }
            Call::BrowserGone(p) => {
                self.browser_gone(ctx, p.window);
                empty()
            }
            Call::EngineShutdown(_) => self.engine_shutdown(ctx),
        }
    }

    // -- config / status / health ---------------------------------------------

    fn config_set(&self, config: Config) -> ApiResult {
        let (saved, prune) = {
            let mut inner = self.inner.lock();
            let keep_before = inner.store.config().reports.keep;
            let saved = inner
                .store
                .save(config)
                .map_err(|e| ApiError::internal(e.to_string()))?;
            tracing::info!("settings saved");
            self.apply_config(&mut inner);
            self.publish_health_if_changed(&mut inner);
            let keep = inner.store.config().reports.keep;
            (saved, (keep < keep_before).then_some(keep))
        };
        // Fewer reports kept: the oldest go now (files, outside the lock).
        if let Some(keep) = prune {
            self.prune_reports(keep);
        }
        json(saved)
    }

    fn health_check(&self) -> ApiResult {
        // Reads Discord install files: do it without holding the state lock.
        let integration = self.integrations.checks();
        let mut inner = self.inner.lock();
        inner.integration_checks = integration;
        let report = self.health_of(&inner);
        inner.last_health = Some(report.clone());
        self.hub
            .broadcast(&veil_protocol::Event::Health(report.clone()));
        json(report)
    }

    fn sources_list(&self) -> ApiResult {
        let exclude = {
            let inner = self.inner.lock();
            inner
                .pipeline
                .as_ref()
                .map(|p| {
                    let mut own = p.own_windows();
                    own.push(p.output_hwnd());
                    own
                })
                .unwrap_or_default()
        };
        json(platform::source_list(&*self.platform, &exclude))
    }

    // -- Discord ----------------------------------------------------------------

    fn discord_attach(&self, ctx: &ClientCtx, p: DiscordAttach) -> ApiResult {
        let hwnd: u64 = p
            .hwnd
            .trim()
            .parse()
            .map_err(|_| ApiError::bad_request("hwnd must be a decimal window handle"))?;
        if hwnd == 0 {
            return Err(ApiError::bad_request("hwnd must not be 0"));
        }
        let critical_ok = p.self_test.critical_ok();
        let label = health::channel_label(p.channel);
        {
            let mut inner = self.inner.lock();
            let frame = self.latest_frame(&inner);
            // A renderer reload re-attaches: its old regions are gone.
            if let Some(old) = inner.discord.get(&ctx.conn).map(|d| d.hwnd) {
                inner.scene.clear_dom(old, frame);
                if old != hwnd {
                    inner.scene.clear_dom_pending(old, frame);
                }
            }
            inner.scene.clear_dom(hwnd, frame);
            // Covered whole until the mod reports what the window shows.
            let bounds = self.platform.window_rect(hwnd);
            inner.scene.set_dom_pending(hwnd, bounds, frame);
            inner.discord.insert(
                ctx.conn,
                DiscordClient {
                    hwnd,
                    pid: p.pid,
                    channel: p.channel,
                    self_test: p.self_test,
                    last_seq: None,
                    gate: None,
                    hide_requested: false,
                    theme: None,
                },
            );
            tracing::info!(
                conn = ctx.conn,
                channel = health::channel_id(p.channel),
                other_mods = p.coexisting_mods.len(),
                critical_ok,
                "Discord attached"
            );
            self.publish_health_if_changed(&mut inner);
        }
        if critical_ok {
            self.hub.clear_sticky(CODE_RESTART_NEEDED);
        } else {
            self.notice(
                NoticeLevel::Warn,
                "mod_selftest_failed",
                format!(
                    "{label}: Veil can't protect Go Live right now. Restart Discord, or repair the integration in Veil."
                ),
            );
        }
        empty()
    }

    fn discord_regions(&self, ctx: &ClientCtx, p: DiscordRegions) {
        let mut inner = self.inner.lock();
        let Some(d) = inner.discord.get_mut(&ctx.conn) else {
            tracing::debug!(
                conn = ctx.conn,
                "Discord regions before discord.attach; ignored"
            );
            return;
        };
        if d.last_seq.is_some_and(|last| p.seq <= last) {
            tracing::debug!(conn = ctx.conn, "stale Discord regions dropped");
            return;
        }
        d.last_seq = Some(p.seq);
        let theme_changed = d.theme != p.theme;
        d.theme = p.theme;
        // Show is a weakening action: with a PIN set, only an unlocked
        // Discord connection may show a DM or private channel on stream.
        let may_show = p.gate.is_none_or(|g| !g.shown)
            || self.pin_lock.lock().allows(ctx.conn, self.clock.now_ms());
        let mut refused_show = false;
        // Known, and not still showing what the user asked to hide again.
        let reported = match p.gate {
            Some(g) if d.hide_requested && g.shown => false,
            Some(_) if !may_show => {
                d.hide_requested = true;
                refused_show = true;
                false
            }
            Some(_) => {
                d.hide_requested = false;
                true
            }
            None => false,
        };
        d.gate = p.gate;
        let hwnd = d.hwnd;
        let origin = self.platform.client_origin(hwnd);
        let regions = p
            .regions
            .into_iter()
            .take(MAX_DOM_REGIONS)
            .map(|r| (r.rect, r.category))
            .collect();
        let frame = self.latest_frame(&inner);
        inner.scene.set_dom(
            hwnd,
            DomSet {
                dpr: p.dpr,
                regions,
                origin,
            },
            frame,
        );
        if reported {
            inner.scene.clear_dom_pending(hwnd, frame);
        } else if !inner.scene.is_dom_pending(hwnd) {
            let bounds = self.platform.window_rect(hwnd);
            inner.scene.set_dom_pending(hwnd, bounds, frame);
        }
        // Labels and blocks follow the streaming Discord's theme.
        if theme_changed
            && inner.stream_client == Some(ctx.conn)
            && inner.store.config().style.match_theme
        {
            tracing::debug!("Discord's theme changed");
            self.sync_pipeline(&inner);
        }
        if refused_show {
            drop(inner);
            tracing::info!(conn = ctx.conn, "Show refused: Veil is locked");
            self.hub.broadcast(&Event::DiscordHideShown(Empty {}));
            self.notice(
                NoticeLevel::Warn,
                "discord_show_locked",
                "Veil is locked, so that stays hidden on stream. Enter your PIN in the Veil app to show it.",
            );
        }
    }

    /// Hide again whatever DM or private channel is shown on stream. Each
    /// Discord window that shows one stays covered whole until its mod says
    /// it's hidden; the mods hear it as the `discordHideShown` event.
    pub(super) fn discord_hide_shown(&self) -> ApiResult {
        let mut inner = self.inner.lock();
        let frame = self.latest_frame(&inner);
        let mut shown = Vec::new();
        for d in inner.discord.values_mut() {
            if let Some(g) = d.gate.as_mut().filter(|g| g.shown) {
                g.shown = false;
                d.hide_requested = true;
                shown.push(d.hwnd);
            }
        }
        for hwnd in &shown {
            let bounds = self.platform.window_rect(*hwnd);
            inner.scene.set_dom_pending(*hwnd, bounds, frame);
        }
        tracing::info!(windows = shown.len(), "hiding shown Discord channels again");
        self.hub.broadcast(&Event::DiscordHideShown(Empty {}));
        self.publish_status(&mut inner);
        empty()
    }

    // -- the paste guard ----------------------------------------------------------

    /// Classify text the user is pasting into a chat. Only the kinds of
    /// secret go back; the text is never logged or kept, and the scan runs
    /// outside the state lock.
    fn paste_check(&self, p: PasteCheck) -> ApiResult {
        let guard = {
            let inner = self.inner.lock();
            PasteGuard::new(inner.store.config())
        };
        let guard = guard.with_vault(self.vault_view.lock().matcher.clone());
        let categories = guard.check(&p.text);
        tracing::debug!(found = categories.len(), "paste checked");
        json(PasteCheckResult { categories })
    }

    // -- the secrets vault -----------------------------------------------------

    /// Only the Veil app manages the vault (and tests). The Discord mod's
    /// renderer shares its page with Discord's own code and other mods; its
    /// paste guard only needs `paste.check`.
    fn vault_client(ctx: &ClientCtx) -> Result<(), ApiError> {
        match ctx.kind {
            Some(ClientKind::App | ClientKind::Test) => Ok(()),
            _ => Err(ApiError::new(
                ErrorCode::Unsupported,
                "the secrets vault is managed in the Veil app",
            )),
        }
    }

    /// Save a value. The value never comes back: the result is the entry's
    /// id, label, length class and date.
    fn vault_add(&self, ctx: &ClientCtx, p: VaultAdd) -> ApiResult {
        Self::vault_client(ctx)?;
        let mut vault = self.vault.lock();
        let info = vault
            .add(&p.label, &p.value, vault::unix_ms())
            .map_err(vault_error)?;
        tracing::info!(entries = vault.len(), "secrets vault: value added");
        self.vault_changed(&vault);
        json(info)
    }

    fn vault_list(&self, ctx: &ClientCtx) -> ApiResult {
        Self::vault_client(ctx)?;
        json(self.vault.lock().listing())
    }

    fn vault_remove(&self, ctx: &ClientCtx, p: VaultRemove) -> ApiResult {
        Self::vault_client(ctx)?;
        let mut vault = self.vault.lock();
        vault.remove(&p.id).map_err(vault_error)?;
        tracing::info!(entries = vault.len(), "secrets vault: value removed");
        self.vault_changed(&vault);
        empty()
    }

    fn vault_clear(&self, ctx: &ClientCtx) -> ApiResult {
        Self::vault_client(ctx)?;
        let mut vault = self.vault.lock();
        vault.clear().map_err(vault_error)?;
        tracing::info!("secrets vault cleared");
        self.vault_changed(&vault);
        empty()
    }

    /// Hand the new matcher to sensing (the paste guard reads it per check),
    /// have capture read the screen again, and update health. Called with
    /// the vault lock held, so changes reach sensing in the order they were
    /// made.
    fn vault_changed(&self, vault: &vault::Vault) {
        let view = VaultView::of(vault);
        let matcher = view.matcher.clone();
        *self.vault_view.lock() = view;
        let mut inner = self.inner.lock();
        if let Some(s) = &inner.sense {
            s.set_vault(matcher);
        }
        // What's on screen now gets read again against the new vault.
        if let Some(p) = &inner.pipeline {
            p.recheck_all();
        }
        self.publish_health_if_changed(&mut inner);
    }

    // -- sessions -----------------------------------------------------------------

    fn session_prepare(&self) -> ApiResult {
        let mut inner = self.inner.lock();
        let result = self.ensure_pipeline(&mut inner);
        self.publish_health_if_changed(&mut inner);
        let p = result?;
        json(SessionPrepareResult {
            output_source_id: p.output_source_id(),
            output_hwnd: p.output_hwnd().to_string(),
        })
    }

    /// Resolve "screen:<n>:0" / "window:<hwnd>:0" to a capture target.
    pub(super) fn resolve_target(
        &self,
        id: &str,
        bounds: Option<Rect>,
    ) -> Result<CaptureTarget, ApiError> {
        let bounds = bounds.or_else(|| {
            screen_index(id).and_then(|n| self.platform.monitors().get(n).map(|m| m.rect))
        });
        let target = veil_capture::resolve_source_id(id, bounds)
            .map_err(|_| ApiError::bad_request("unknown source id"))?;
        if let CaptureTarget::Window { hwnd } = target
            && self.platform.window_rect(hwnd).is_none()
        {
            return Err(ApiError::bad_request("that window isn't open any more"));
        }
        Ok(target)
    }

    pub(super) fn target_rect(&self, target: CaptureTarget) -> Option<Rect> {
        match target {
            CaptureTarget::Monitor { rect } => Some(rect),
            CaptureTarget::Window { hwnd } => self.platform.window_rect(hwnd),
        }
    }

    fn check_not_own(inner: &Inner, target: CaptureTarget) -> Result<(), ApiError> {
        if let (CaptureTarget::Window { hwnd }, Some(p)) = (target, &inner.pipeline)
            && (hwnd == p.output_hwnd() || p.own_windows().contains(&hwnd))
        {
            return Err(ApiError::bad_request("Veil can't protect its own windows"));
        }
        Ok(())
    }

    fn session_start(&self, ctx: &ClientCtx, p: SessionStart) -> ApiResult {
        let result = self.session_start_locked(ctx, p);
        // A live stream whose new source failed has ended: save its report.
        self.flush_report();
        result
    }

    fn session_start_locked(&self, ctx: &ClientCtx, p: SessionStart) -> ApiResult {
        let mut inner = self.inner.lock();
        session::next(inner.session.phase, Transition::Start)?;
        let pipeline = match self.ensure_pipeline(&mut inner) {
            Ok(pl) => pl,
            Err(e) => {
                self.publish_health_if_changed(&mut inner);
                return Err(e);
            }
        };
        let sense = match self.ensure_sense(&mut inner) {
            Ok(s) => s,
            Err(e) => {
                self.publish_health_if_changed(&mut inner);
                return Err(e);
            }
        };
        let output_source_id = pipeline.output_source_id();
        if let Some(expected) = &p.output_source_id
            && *expected != output_source_id
        {
            return Err(ApiError::not_ready(
                "the protected window changed; call session.prepare again",
            ));
        }
        let target = self.resolve_target(&p.real_source_id, p.display_bounds)?;
        Self::check_not_own(&inner, target)?;

        let kind = match p.output_source_id {
            None => StreamKind::Standalone,
            Some(_) => p.context.kind,
        };
        let switching = inner.session.phase == Phase::Live;
        let now = self.clock.now_ms();
        inner.session.apply(Transition::Start)?;
        if !switching {
            inner.session.id = Some(new_session_id());
            inner.session.panic = false;
            inner.session.paused = false;
            inner.session.protection_off_until = None;
            inner.resume_since = None;
            inner.session.spotlight = None;
            inner.session.started_ms = now;
            inner.stats.reset();
            inner.heads_up.reset();
            inner.not_sure.reset();
            inner.crash_failsafe = false;
            inner.pipeline_failsafe = false;
            let viewer = inner.store.config().viewer.clone();
            inner.preview = viewer.preview;
            inner.highlights = viewer.highlights_start_on(false);
            inner.dropped_base = pipeline.stats().dropped_frames;
            let frame = pipeline.latest_frame_id();
            inner.scene.end_session(frame);
        }
        let scope_guess = self.target_rect(target);
        inner.session.kind = Some(kind);
        inner.stream_client = (kind != StreamKind::Standalone).then_some(ctx.conn);
        inner.session.target = Some(target);
        inner.session.shared_window = match target {
            CaptureTarget::Window { hwnd } => Some(hwnd),
            CaptureTarget::Monitor { .. } => None,
        };
        inner.session.scope = scope_guess;
        self.publish_status(&mut inner);

        pipeline.set_output_shareable(kind == StreamKind::Standalone);
        // Fail closed from the first frame: everything is pending until the
        // policy has run on real sensing data.
        let area = scope_guess.unwrap_or_else(|| self.platform.virtual_desktop());
        pipeline.submit_regions(scene::initial_snapshot(pipeline.latest_frame_id(), area));
        inner.last_pending = vec![area];
        self.sync_pipeline(&inner);

        if let Err(e) = pipeline.start_capture(target) {
            tracing::warn!("capture didn't start: {e}");
            let _ = inner.session.apply(Transition::StartFailed);
            self.end_capture(&mut inner);
            self.publish_status(&mut inner);
            return Err(ApiError::not_ready(format!(
                "couldn't start capturing that source: {e}"
            )));
        }
        let scope = pipeline.scope().or(scope_guess);
        inner.session.scope = scope;
        sense.set_own_windows(pipeline.own_windows());
        // Switching while protection is off: sensing stays idle.
        let (sense_scope, shared_window) = super::sense_scope(&inner);
        sense.set_scope(sense_scope, shared_window);
        if !switching {
            inner.watchdog.arm(now);
        }
        inner.session.apply(Transition::StartOk)?;
        if !switching {
            self.start_report(&mut inner, &*pipeline);
        }
        let frame = pipeline.latest_frame_id();
        inner.scene.touch(frame);
        self.sync_pipeline(&inner);
        self.evaluate_locked(&mut inner, true);
        self.publish_status(&mut inner);
        self.publish_health_if_changed(&mut inner);
        tracing::info!(kind = ?kind, switching, "protected session live");
        json(SessionStartResult {
            session_id: inner.session.id.clone().unwrap_or_default(),
            output_source_id,
            output_hwnd: pipeline.output_hwnd().to_string(),
        })
    }

    fn session_stop(&self, p: SessionStop) -> ApiResult {
        {
            let mut inner = self.inner.lock();
            if !inner.session.phase.streaming() {
                return Err(ApiError::no_session("no protected stream is running"));
            }
            if let Some(id) = &p.session_id
                && inner.session.id.as_ref() != Some(id)
            {
                return Err(ApiError::no_session("that session has already ended"));
            }
            inner.session.apply(Transition::Stop)?;
            self.publish_status(&mut inner);
            inner.session.apply(Transition::StopDone)?;
            self.end_capture(&mut inner);
            self.publish_status(&mut inner);
            tracing::info!("protected session stopped");
        }
        // Saved after the state lock is released (file writes).
        self.flush_report();
        empty()
    }

    /// Stop capturing and forget the session. The output window goes back to
    /// its black standby card.
    pub(super) fn end_capture(&self, inner: &mut Inner) {
        // A protected stream's report is done (saved by `flush_report`).
        self.finish_report(inner);
        if let Some(p) = &inner.pipeline {
            p.stop_capture();
            p.set_output_shareable(false);
            if std::mem::take(&mut inner.uncovered_sent) {
                p.set_uncovered_until(None);
            }
        }
        if let Some(s) = &inner.sense {
            s.set_scope(None, None);
        }
        for ev in inner.watchdog.disarm() {
            self.on_watch_event(inner, ev);
        }
        inner.crash_failsafe = false;
        inner.pipeline_failsafe = false;
        inner.resume_since = None;
        inner.picks.clear();
        inner.last_regions.clear();
        inner.last_pending.clear();
        inner.analysis_log.clear();
        inner.ocr_read = None;
        inner.last_reveals.clear();
        let frame = self.latest_frame(inner);
        inner.scene.end_session(frame);
        inner.stats.clear_current();
        inner.heads_up.reset();
        inner.not_sure.reset();
        inner.session.reset();
        inner.stream_client = None;
        // The next capture reads Windows' app mode at its first tick.
        inner.last_scheme_poll_ms = 0;
        inner.game = None;
        self.sync_paced(inner);
        self.sync_pipeline(inner);
        // A pipeline that crashed is replaced on the next prepare.
        if inner.pipeline.as_ref().is_some_and(|p| p.crashed()) {
            inner.pipeline = None;
        }
    }

    fn default_practice_monitor(&self, inner: &Inner) -> Rect {
        inner
            .discord
            .values()
            .find_map(|d| self.platform.monitor_of_window(d.hwnd))
            .or_else(|| {
                self.platform
                    .monitors()
                    .into_iter()
                    .find(|m| m.primary)
                    .map(|m| m.rect)
            })
            .unwrap_or_else(|| self.platform.virtual_desktop())
    }

    fn practice_set(&self, p: PracticeSet) -> ApiResult {
        let mut inner = self.inner.lock();
        if !p.enabled {
            if inner.session.phase == Phase::Practice {
                inner.session.apply(Transition::PracticeOff)?;
                self.end_capture(&mut inner);
                self.publish_status(&mut inner);
                tracing::info!("practice stopped");
            }
            return empty();
        }
        session::next(inner.session.phase, Transition::PracticeOn)?;
        let pipeline = self.ensure_pipeline(&mut inner)?;
        let sense = self.ensure_sense(&mut inner)?;
        let target = match &p.source_id {
            Some(id) => self.resolve_target(id, None)?,
            None => CaptureTarget::Monitor {
                rect: self.default_practice_monitor(&inner),
            },
        };
        Self::check_not_own(&inner, target)?;
        let was_idle = inner.session.phase == Phase::Idle;
        let now = self.clock.now_ms();
        inner.session.apply(Transition::PracticeOn)?;
        if was_idle {
            inner.session.panic = false;
            inner.session.paused = false;
            inner.session.protection_off_until = None;
            inner.resume_since = None;
            inner.session.spotlight = None;
            inner.session.started_ms = now;
            inner.stats.reset();
            inner.heads_up.reset();
            inner.not_sure.reset();
            inner.highlights = inner.store.config().viewer.highlights_start_on(true);
            inner.dropped_base = pipeline.stats().dropped_frames;
            let frame = pipeline.latest_frame_id();
            inner.scene.end_session(frame);
        }
        let scope_guess = self.target_rect(target);
        inner.session.target = Some(target);
        inner.session.shared_window = match target {
            CaptureTarget::Window { hwnd } => Some(hwnd),
            CaptureTarget::Monitor { .. } => None,
        };
        inner.session.scope = scope_guess;
        pipeline.set_output_shareable(false);
        let area = scope_guess.unwrap_or_else(|| self.platform.virtual_desktop());
        pipeline.submit_regions(scene::initial_snapshot(pipeline.latest_frame_id(), area));
        inner.last_pending = vec![area];
        self.sync_pipeline(&inner);
        if let Err(e) = pipeline.start_capture(target) {
            tracing::warn!("practice capture didn't start: {e}");
            self.end_capture(&mut inner);
            self.publish_status(&mut inner);
            return Err(ApiError::not_ready(format!(
                "couldn't start capturing that source: {e}"
            )));
        }
        let scope = pipeline.scope().or(scope_guess);
        inner.session.scope = scope;
        sense.set_own_windows(pipeline.own_windows());
        let (sense_scope, shared_window) = super::sense_scope(&inner);
        sense.set_scope(sense_scope, shared_window);
        if was_idle {
            inner.watchdog.arm(now);
        }
        let frame = pipeline.latest_frame_id();
        inner.scene.touch(frame);
        self.evaluate_locked(&mut inner, true);
        self.publish_status(&mut inner);
        tracing::info!("practice started");
        empty()
    }

    // -- live controls ----------------------------------------------------------------

    pub(super) fn control_panic(&self, on: Option<bool>) -> ApiResult {
        let mut inner = self.inner.lock();
        if !inner.session.phase.capturing() {
            return Err(ApiError::no_session("nothing is being protected right now"));
        }
        let new = on.unwrap_or(!inner.session.panic);
        inner.session.panic = new;
        self.sync_pipeline(&inner);
        self.publish_status(&mut inner);
        tracing::info!(on = new, "panic");
        json(ToggleResult { on: new })
    }

    pub(super) fn control_pause(&self, on: Option<bool>) -> ApiResult {
        let mut inner = self.inner.lock();
        if !inner.session.phase.capturing() {
            return Err(ApiError::no_session("nothing is being protected right now"));
        }
        let new = on.unwrap_or(!inner.session.paused);
        inner.session.paused = new;
        self.sync_pipeline(&inner);
        self.publish_status(&mut inner);
        tracing::info!(on = new, "pause");
        json(ToggleResult { on: new })
    }

    /// Protection off for a while (`minutes`, else the configured time). It
    /// turns itself back on, and ends with the session. Under Paranoid only
    /// with the user's confirmation.
    pub(super) fn control_protection_off(
        &self,
        minutes: Option<u32>,
        confirmed: bool,
    ) -> ApiResult {
        let mut inner = self.inner.lock();
        if !inner.session.phase.capturing() {
            return Err(ApiError::no_session("nothing is being protected right now"));
        }
        let cfg = inner.store.config();
        if cfg.strictness == Strictness::Paranoid && !confirmed {
            return Err(ApiError::bad_request(PARANOID_CONFIRM));
        }
        let minutes = minutes
            .unwrap_or(cfg.stream.protection_off_minutes)
            .clamp(1, PROTECTION_OFF_MAX_MINUTES);
        let remaining_ms = u64::from(minutes) * 60_000;
        let now = self.clock.now_ms();
        inner.session.protection_off_until = Some(now.saturating_add(remaining_ms));
        tracing::warn!(minutes, "protection turned off");
        self.protection_turned_off(&mut inner);
        self.evaluate_locked(&mut inner, true);
        self.publish_status(&mut inner);
        self.notice(
            NoticeLevel::Warn,
            "protection_off",
            format!(
                "Protection is off for {minutes} min. Viewers see your screen as it is until it turns back on."
            ),
        );
        json(ProtectionOffResult { remaining_ms })
    }

    /// Protection back on now. Fine when it's already on.
    pub(super) fn control_protection_on(&self) -> ApiResult {
        let mut inner = self.inner.lock();
        if inner.session.protection_off_until.take().is_some() {
            tracing::info!("protection turned back on");
            self.protection_back_on(&mut inner);
        }
        empty()
    }

    pub(super) fn control_pick(&self, mode: PickMode) -> ApiResult {
        let mut inner = self.inner.lock();
        self.begin_pick(&mut inner, mode, PickPurpose::Hide)?;
        empty()
    }

    /// Start a pick on the user's screen; its outcome goes to `purpose`.
    fn begin_pick(
        &self,
        inner: &mut Inner,
        mode: PickMode,
        purpose: PickPurpose,
    ) -> Result<(), ApiError> {
        if !matches!(inner.session.phase, Phase::Live | Phase::Practice) {
            return Err(ApiError::no_session("nothing is being protected right now"));
        }
        let Some(p) = inner.pipeline.clone() else {
            return Err(ApiError::not_ready("capture isn't running"));
        };
        // Capture cancels the picks this one replaces.
        for pick in &mut inner.picks {
            pick.1 = true;
        }
        inner.picks.push_back((purpose, false));
        p.begin_pick(match mode {
            PickMode::Click => PickKind::Click,
            PickMode::Box => PickKind::Box,
        });
        Ok(())
    }

    /// Click to reveal: the user clicks one covered thing, on the screen or
    /// in the viewer preview, and it shows until it changes. The outcome
    /// arrives as `revealResult`.
    pub(super) fn control_reveal(&self) -> ApiResult {
        let mut inner = self.inner.lock();
        self.begin_pick(&mut inner, PickMode::Click, PickPurpose::Reveal)?;
        empty()
    }

    /// Cover everything revealed again. Things Veil wasn't sure about that
    /// were shown aren't asked about again.
    fn control_clear_reveals(&self) -> ApiResult {
        let mut inner = self.inner.lock();
        if inner.scene.revealed_count() > 0 {
            let frame = self.latest_frame(&inner);
            let shown = inner.scene.clear_reveals(frame);
            inner.not_sure.keep_finds(&shown);
            tracing::info!("reveals covered again");
            self.evaluate_locked(&mut inner, true);
            self.publish_status(&mut inner);
        }
        empty()
    }

    /// Answer the open "not sure" prompt. Show reveals that one find, the
    /// same as click to reveal (until its pixels change), and only while it
    /// is still covered just because Veil isn't sure; anything else keeps
    /// it covered.
    fn not_sure_answer(&self, id: &str, choice: NotSureChoice) -> ApiResult {
        let mut inner = self.inner.lock();
        if !inner.session.phase.capturing() {
            return Err(ApiError::no_session("nothing is being protected right now"));
        }
        let now = self.clock.now_ms();
        let showable: Vec<u64> = inner
            .scene
            .not_sure_finds(inner.store.config(), &inner.last_regions)
            .into_iter()
            .map(|f| f.id)
            .collect();
        let answered = inner
            .not_sure
            .answer(id, choice, now, |find| showable.contains(&find));
        let outcome = match answered {
            Answered::Kept(category) => {
                tracing::info!(category = ?category, all = choice == NotSureChoice::KeepAll, "not sure: kept hidden");
                NotSureOutcome::Kept
            }
            Answered::Show(find, category) => {
                let frame = self.latest_frame(&inner);
                if inner.scene.reveal_finds(&[find], frame) > 0 {
                    tracing::info!(category = ?category, "not sure: shown");
                    self.evaluate_locked(&mut inner, true);
                    NotSureOutcome::Shown
                } else {
                    NotSureOutcome::Gone
                }
            }
            Answered::Gone => NotSureOutcome::Gone,
        };
        self.publish_status(&mut inner);
        json(NotSureAnswerResult { outcome })
    }

    /// Use this picture on the pause screen and switch it on. It's read,
    /// shrunk and stored without the state lock (it can take a moment).
    fn pause_set_image(&self, data: &str) -> ApiResult {
        // base64 of the largest file, plus room for a data: prefix.
        if data.len() > PAUSE_IMAGE_MAX_BYTES.div_ceil(3) * 4 + 64 {
            return Err(ApiError::bad_request(picture_error(
                PauseImageError::TooLarge,
            )));
        }
        let bytes = pause_picture::base64_decode(data)
            .ok_or_else(|| ApiError::bad_request("the picture isn't valid base64"))?;
        let image = pause_image::decode(&bytes, PAUSE_IMAGE_MAX_BYTES).map_err(|e| match e {
            PauseImageError::Unsupported => ApiError::new(ErrorCode::Unsupported, picture_error(e)),
            PauseImageError::Codec(_) => ApiError::internal(picture_error(e)),
            _ => ApiError::bad_request(picture_error(e)),
        })?;
        let size = PauseImageSize {
            width: image.width(),
            height: image.height(),
        };
        let _io = self.pause_io.lock();
        pause_picture::store(&pause_picture::path_for(&self.opts.paths.config), &image)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        tracing::info!(size.width, size.height, "pause picture set");
        let mut inner = self.inner.lock();
        inner.pause_image = Some(image);
        self.set_pause_image_on(&mut inner, true)?;
        json(size)
    }

    /// Forget the pause picture and switch it off.
    fn pause_clear_image(&self) -> ApiResult {
        let _io = self.pause_io.lock();
        pause_picture::remove(&pause_picture::path_for(&self.opts.paths.config)).map_err(|e| {
            ApiError::internal(format!("couldn't remove the picture ({:?})", e.kind()))
        })?;
        tracing::info!("pause picture removed");
        let mut inner = self.inner.lock();
        inner.pause_image = None;
        self.set_pause_image_on(&mut inner, false)?;
        empty()
    }

    /// `stream.pauseImage` saved as `on` (and applied); the pipeline gets
    /// the picture either way.
    fn set_pause_image_on(&self, inner: &mut Inner, on: bool) -> Result<(), ApiError> {
        let mut config = inner.store.config().clone();
        if config.stream.pause_image == on {
            self.sync_pipeline(inner);
            return Ok(());
        }
        config.stream.pause_image = on;
        inner
            .store
            .save(config)
            .map_err(|e| ApiError::internal(e.to_string()))?;
        self.apply_config(inner);
        Ok(())
    }

    /// A small PNG of the pause picture for the app's preview.
    fn pause_get_image(&self) -> ApiResult {
        let Some(image) = self.inner.lock().pause_image.clone() else {
            return json(PauseImagePreview::default());
        };
        let png = pause_image::encode_png(&image, THUMB_WIDTH, THUMB_HEIGHT)
            .map_err(|e| ApiError::internal(picture_error(e)))?;
        json(PauseImagePreview {
            image: Some(pause_picture::base64_encode(&png)),
            width: image.width(),
            height: image.height(),
        })
    }

    /// Sensing, and the processes whose windows never count as "the window
    /// in front": the engine, attached Discords, the Veil app and the caller.
    fn front_lookup(&self, ctx: &ClientCtx) -> Result<(Arc<dyn Sensor>, Vec<u32>), ApiError> {
        let mut inner = self.inner.lock();
        let sense = self.ensure_sense(&mut inner)?;
        let mut exclude: Vec<u32> = vec![std::process::id()];
        exclude.extend(inner.discord.values().map(|d| d.pid));
        exclude.extend(
            inner
                .clients
                .values()
                .filter(|c| matches!(c.kind, Some(ClientKind::App | ClientKind::DiscordMod)))
                .filter_map(|c| c.pid),
        );
        exclude.extend(ctx.pid);
        exclude.sort_unstable();
        exclude.dedup();
        Ok((sense, exclude))
    }

    /// Spotlight: show only one window or area, curtain off the rest. `on`
    /// `None` toggles; turning on takes the window in front, or starts a
    /// pick (`spotlightResult` brings its outcome).
    pub(super) fn control_spotlight(
        &self,
        ctx: &ClientCtx,
        on: Option<bool>,
        pick: Option<PickMode>,
    ) -> ApiResult {
        let current = {
            let inner = self.inner.lock();
            if !inner.session.phase.capturing() {
                return Err(ApiError::no_session("nothing is being protected right now"));
            }
            inner.session.spotlight.is_some()
        };
        if !on.unwrap_or(!current) {
            let mut inner = self.inner.lock();
            if inner.session.spotlight.take().is_some() {
                tracing::info!("spotlight off");
                self.evaluate_locked(&mut inner, true);
                self.publish_status(&mut inner);
            }
            return json(SpotlightToggleResult {
                on: false,
                picking: false,
            });
        }
        if let Some(mode) = pick {
            let mut inner = self.inner.lock();
            self.begin_pick(&mut inner, mode, PickPurpose::Spotlight)?;
            return json(SpotlightToggleResult {
                on: inner.session.spotlight.is_some(),
                picking: true,
            });
        }
        let (sense, exclude) = self.front_lookup(ctx)?;
        // Can take a moment (UI Automation): don't hold the state lock.
        let front = sense
            .last_foreground(&exclude)
            .filter(|w| w.kind != WindowKind::VeilOwn);
        let Some(front) = front else {
            return Err(ApiError::not_ready(
                "there's no window in front to spotlight; click the one you want first",
            ));
        };
        let mut inner = self.inner.lock();
        if !inner.session.phase.capturing() {
            return Err(ApiError::no_session("nothing is being protected right now"));
        }
        self.set_spotlight(&mut inner, SpotlightTarget::Window(front.id));
        json(SpotlightToggleResult {
            on: true,
            picking: false,
        })
    }

    /// Spotlight this window or area from now on.
    pub(super) fn set_spotlight(&self, inner: &mut Inner, target: SpotlightTarget) {
        inner.session.spotlight = Some(SpotState::new(target));
        tracing::info!(
            kind = match target {
                SpotlightTarget::Window(_) => "window",
                SpotlightTarget::Area(_) => "area",
            },
            "spotlight on"
        );
        self.evaluate_locked(inner, true);
        self.publish_status(inner);
    }

    /// "Hide front app": the app in front, or its site for a browser on a
    /// web page. With `page`, only the page that browser shows.
    pub(super) fn control_hide_front_app(&self, ctx: &ClientCtx, page: bool) -> ApiResult {
        let (sense, exclude) = self.front_lookup(ctx)?;
        // Can take a moment (UI Automation): don't hold the state lock.
        let front = sense.last_foreground(&exclude);
        let rule = if page { rule_for_page } else { rule_for_window };
        let Some(added) = front.as_ref().and_then(rule) else {
            tracing::info!("hide front app: nothing to add");
            return json(HideFrontAppResult { added: None });
        };
        let mut inner = self.inner.lock();
        let mut cfg = inner.store.config().clone();
        if add_rule(&mut cfg, &added) {
            inner
                .store
                .save(cfg)
                .map_err(|e| ApiError::internal(e.to_string()))?;
            self.apply_config(&mut inner);
        }
        tracing::info!(kind = ?added.kind, "hide front app: rule added");
        json(HideFrontAppResult { added: Some(added) })
    }

    fn control_clear_manual(&self) -> ApiResult {
        let mut inner = self.inner.lock();
        let frame = self.latest_frame(&inner);
        inner.scene.clear_manual(frame);
        self.evaluate_locked(&mut inner, true);
        self.publish_status(&mut inner);
        empty()
    }

    pub(super) fn control_preview(&self, on: Option<bool>) -> ApiResult {
        let mut inner = self.inner.lock();
        let new = on.unwrap_or(!inner.preview);
        inner.preview = new;
        self.sync_pipeline(&inner);
        self.publish_status(&mut inner);
        json(ToggleResult { on: new })
    }

    pub(super) fn control_highlights(&self, on: Option<bool>) -> ApiResult {
        let mut inner = self.inner.lock();
        let new = on.unwrap_or(!inner.highlights);
        inner.highlights = new;
        self.sync_pipeline(&inner);
        self.publish_status(&mut inner);
        json(ToggleResult { on: new })
    }
}

/// Is this a web page address (as opposed to a browser-internal page)?
fn is_web_url(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    match lower.split_once("://") {
        Some((scheme, _)) => scheme == "http" || scheme == "https",
        // Address bars often drop the scheme: "example.com/path".
        None => !lower.contains(' ') && lower.contains('.') && !lower.starts_with("about:"),
    }
}

/// What "hide this app or site" adds for a window: the site for a browser
/// showing a web page, otherwise the app. Discord and Veil are never added.
pub fn rule_for_window(w: &WindowInfo) -> Option<AddedRule> {
    if matches!(classify_app(&w.app), AppClass::Discord | AppClass::Veil) {
        return None;
    }
    let exe = w.app.exe.trim().to_ascii_lowercase();
    if OWN_EXES.contains(&exe.as_str()) || exe.starts_with("discord") {
        return None;
    }
    if let Some(url) = w.url.as_deref().filter(|u| is_web_url(u)) {
        let domain = normalize_domain(url);
        if domain.contains('.') && !domain.contains(char::is_whitespace) {
            return Some(AddedRule {
                kind: AddedRuleKind::Site,
                value: domain,
            });
        }
    }
    (!exe.is_empty()).then_some(AddedRule {
        kind: AddedRuleKind::App,
        value: exe,
    })
}

/// What "hide this page" adds for a window: the page a browser shows, as
/// a blocked link. Nothing for other windows, browser-internal pages,
/// Discord or Veil.
pub fn rule_for_page(w: &WindowInfo) -> Option<AddedRule> {
    if matches!(classify_app(&w.app), AppClass::Discord | AppClass::Veil) {
        return None;
    }
    let url = w.url.as_deref().filter(|u| is_web_url(u))?;
    let value = links::rule_for_page(url);
    let host = value.split(['/', '?', '#']).next().unwrap_or("");
    (host.contains('.') && !value.contains(char::is_whitespace)).then_some(AddedRule {
        kind: AddedRuleKind::Link,
        value,
    })
}

/// Add the rule to the config. Returns false if it was already there.
pub fn add_rule(cfg: &mut Config, added: &AddedRule) -> bool {
    match added.kind {
        AddedRuleKind::Link => {
            let key = added.value.to_lowercase();
            if cfg.blocked_links.iter().any(|l| l.to_lowercase() == key) {
                false
            } else {
                cfg.blocked_links.push(added.value.clone());
                true
            }
        }
        AddedRuleKind::Site => {
            if cfg.blocked_sites.contains(&added.value) {
                false
            } else {
                cfg.blocked_sites.push(added.value.clone());
                true
            }
        }
        AddedRuleKind::App => {
            match cfg
                .app_rules
                .iter_mut()
                .find(|r| r.exe.eq_ignore_ascii_case(&added.value))
            {
                Some(r) if r.action == AppAction::AlwaysHide => false,
                Some(r) => {
                    r.action = AppAction::AlwaysHide;
                    true
                }
                None => {
                    cfg.app_rules.push(AppRule {
                        exe: added.value.clone(),
                        action: AppAction::AlwaysHide,
                    });
                    true
                }
            }
        }
    }
}

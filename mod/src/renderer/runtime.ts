// Renderer runtime: finds Discord's internals, installs the Go Live hook and
// the media-engine guard, keeps the self-test and discord.attach current,
// runs the session lifecycle and the DOM region reporter, then starts the UI.
// Every hook degrades to "protection unavailable, warn the user".

import type { HostInfo } from "@shared/bridge";
import { categoryEnabled, isChannelId, type Config } from "@shared/config";
import type { Notice, Rect, SelfTestReport } from "@shared/protocol";
import { SafeStartFlow } from "@shared/safeStart";
import type { VeilClient } from "./client";
import {
  currentUserId,
  findDispatcher,
  pendingRequestIds,
  STORE_NAMES,
  tryCall,
  type ActiveStream,
  type DiscordModules,
  type FluxAction,
  type RelationshipStore,
} from "./discord/modules";
import { pageStorage } from "./discord/storage";
import { LoginQrGuard, type LoginWarning } from "./guards/loginQr";
import { PasteGuard } from "./guards/paste";
import { log } from "./log";
import { channelLabel, DmGate, resolveGateView, sameGateState, type GateChannel, type GateView } from "./regions/gate";
import { gateCategory, measureRegions, resolvedGroups } from "./regions/measure";
import { RegionReporter } from "./regions/reporter";
import { readTheme } from "./regions/theme";
import {
  friendRequestGroup,
  privateChannelEntries,
  SELECTOR_GROUPS,
  type GroupCondition,
  type SelectorGroup,
} from "./regions/selectors";
import { buildSelfTest, criticalProblems, sameReport } from "./selfTest";
import { encodeStreamKey, sameSource } from "./stream/actions";
import { GoLiveInterceptor } from "./stream/interceptor";
import { wrapSourceSetters, type SetterDecision } from "./stream/mediaEngine";
import { SessionController } from "./stream/session";
import { isNativeUtils, StreamSound, type NativeUtils } from "./stream/soundshare";
import { disableSoundsAction, storageChanges, StreamerModeController, streamerModeAction } from "./stream/streamerMode";
import { canVerify, collectStoreSourceIds } from "./stream/verify";
import { Finder } from "./webpack/finders";
import { collectWebpackRequires, waitForWebpackRequire, type WebpackRequire } from "./webpack/webpack";

const WEBPACK_TIMEOUT_MS = 60_000;
const STORE_TIMEOUT_MS = 30_000;
/** hookDiscord() waits on webpack and two lookups; past all three (and a margin) it's given up on. */
const HOOK_TIMEOUT_MS = WEBPACK_TIMEOUT_MS + 2 * STORE_TIMEOUT_MS + 5_000;
const REQUIRE_REFRESH_MS = 1_000;
const ATTACH_DEBOUNCE_MS = 400;
const PREPARE_RETRY_MIN_MS = 2_000;
const PREPARE_RETRY_MAX_MS = 30_000;
/** How often a missing RelationshipStore is looked for again (it's optional). */
const RELATIONSHIPS_RETRY_MS = 5_000;
/** A Go Live while the user has Veil turned off (notice `mod_veil_off`). */
export const VEIL_OFF_MESSAGE = "Veil is off, so this stream isn't protected. Open Veil to turn it back on.";

/** True once `p` settles, false if `ms` passes first. */
function settlesWithin(p: Promise<unknown>, ms: number): Promise<boolean> {
  return new Promise((resolve) => {
    const timer = setTimeout(() => resolve(false), ms);
    const done = () => {
      clearTimeout(timer);
      resolve(true);
    };
    p.then(done, done);
  });
}

function emptyModules(): DiscordModules {
  return {
    dispatcher: null,
    streaming: null,
    mediaEngine: null,
    streamerMode: null,
    channels: null,
    selectedChannel: null,
    users: null,
    guilds: null,
    relationships: null,
  };
}

/** Other client mods visible from the page. Names only. */
export function modsFromGlobals(w: object): string[] {
  const has = (k: string) => {
    try {
      return (w as Record<string, unknown>)[k] != null;
    } catch {
      return false;
    }
  };
  const out: string[] = [];
  if (has("Equicord")) out.push("equicord");
  else if (has("Vencord")) out.push("vencord");
  if (has("BdApi")) out.push("betterdiscord");
  if (has("replugged")) out.push("replugged");
  return out;
}

export function mergeMods(a: readonly string[], b: readonly string[]): string[] {
  const s = new Set([...a, ...b]);
  if (s.has("equicord")) s.delete("vencord");
  return [...s].sort();
}

export class Runtime {
  private req: WebpackRequire | null = null;
  /** Every webpack runtime on the page (Discord runs several); refreshed lazily. */
  private reqs: WebpackRequire[] = [];
  /** hookDiscord() finished: the self-test is worth reporting. */
  private hooksSettled = false;
  private reqsAt = 0;
  private readonly finder = new Finder(() => this.requires());
  private mods: DiscordModules = emptyModules();
  private interceptorInstalled = false;
  private settersWrapped = 0;
  private hostInfo: HostInfo | null = null;
  private readonly domSeen = new Map<string, boolean>(SELECTOR_GROUPS.map((g) => [g.id, false]));
  private report: SelfTestReport | null = null;
  private attached: SelfTestReport | null = null;
  private attachTimer: ReturnType<typeof setTimeout> | null = null;
  private prepareTimer: ReturnType<typeof setTimeout> | null = null;
  private notifiedDrop = 0;
  /** Discord's native utils (which process a source belongs to): only for stream sound. */
  private nativeUtils: NativeUtils | null = null;
  /** A hook-capture notice was shown for the current stream. */
  private notifiedSound = false;
  /** Navigation hooks for the gate are installed. */
  private watchingDispatch = false;
  private watchingSelection = false;
  /** When RelationshipStore was last looked for. */
  private relationshipsAt = 0;
  /** What the connected engine can do (its hello's `capabilities`); empty while not connected. */
  private engineCaps: ReadonlySet<string> = new Set();
  /** Picked channel ids, cached per config object. */
  private privateIdsFor: { config: Config | null; ids: ReadonlySet<string> } = { config: null, ids: new Set() };

  readonly interceptor: GoLiveInterceptor;
  /** DMs and picked private channels: hidden on stream unless shown for that visit. */
  readonly gate = new DmGate();
  readonly session: SessionController;
  /** The stream's sound follows the source the user picked, not Veil's window. */
  readonly sound: StreamSound;
  readonly streamerMode: StreamerModeController;
  readonly reporter: RegionReporter;
  /** Asks before a password, key, seed phrase or vault value is pasted into a message box. */
  readonly pasteGuard: PasteGuard;
  /** Warns about Discord's QR login and login links while live. */
  readonly loginQr: LoginQrGuard;

  constructor(private readonly client: VeilClient) {
    // Taken now: Discord removes window.localStorage once it has loaded.
    pageStorage();
    this.streamerMode = new StreamerModeController({
      isEnabled: () => {
        const s = this.mods.streamerMode;
        if (!s) return null;
        try {
          return s.enabled === true;
        } catch {
          return null;
        }
      },
      setEnabled: (on) => this.safeDispatch(streamerModeAction(on)),
      wanted: () => this.client.config.stream.autoStreamerMode,
      soundsDisabled: () => this.soundsDisabled(),
      setSoundsDisabled: (on) => this.safeDispatch(disableSoundsAction(on)),
      muteWanted: () => this.client.config.discord?.muteSoundsLive === true,
      muteFailed: () => {
        log.warn("couldn't mute Discord's sounds");
        this.notice({
          level: "warn",
          code: "mod_mute_sounds",
          message: "Veil couldn't mute Discord's sounds for this stream. Turn on Disable Sounds in Discord's Streamer Mode settings to keep pings off your stream.",
        });
      },
      later: (fn, ms) => void setTimeout(fn, ms),
      saved: storageChanges(() => pageStorage()),
    });

    this.session = new SessionController({
      call: (method, params) => this.client.call(method, params),
      displayBounds: (id) => window.VeilNative?.displayBounds(id) ?? Promise.resolve(null),
      lookupChannel: (id) => tryCall(this.mods.channels, "getChannel", id) ?? null,
      myUserId: () => currentUserId(this.mods),
      activeOwnStream: () => this.activeOwnStream(),
      storeSourceIds: () => collectStoreSourceIds([this.mods.streaming, this.mods.mediaEngine]),
      stopOwnStream: () => this.stopOwnStream(),
      notice: (n) => this.notice(n),
      setLive: (live) => {
        this.client.setRuntime({ live });
        this.updateReporter();
      },
      veilEnabled: () => this.client.config.enabled,
      streamerMode: this.streamerMode,
      streamEnded: () => {
        this.interceptor.streamEnded();
        this.sound.setPicked(null);
        this.notifiedSound = false;
      },
      log,
    });

    this.sound = new StreamSound({
      utils: () => this.nativeUtils,
      output: () => this.session.outputSourceId,
      discordPid: () => (typeof this.hostInfo?.pid === "number" ? this.hostInfo.pid : null),
      log,
    });

    this.interceptor = new GoLiveInterceptor({
      protectionEnabled: () => this.protectionEnabled(),
      outputSourceId: () => this.session.outputSourceId,
      problems: () => this.goLiveProblems(),
      mediaEngineGuarded: () => this.ensureSetterGuard() > 0,
      onProtected: (info) => this.session.onProtected(info),
      onSourcePicked: (id) => this.sound.setPicked(id),
      onUnresolvedStart: (action) => this.session.onUnresolvedStart(action),
      onStreamStop: (action) => this.session.onStreamStop(action),
      onStreamCreate: (action) => this.session.onStreamCreate(action),
      onUnprotectedApproved: () => log.warn("going live without protection (user's choice)"),
      onUnprotectedStart: () => this.onUnprotectedStart(),
      ask: (problems) => this.client.askGoLiveUnprotected(problems),
      safeStart: (info) => this.safeStart(info.realSourceId),
      redispatch: (action) => this.redispatch(action),
      log,
    });

    this.reporter = new RegionReporter({
      measure: () => this.measure(),
      send: (params) => this.client.notify("discord.regions", params),
      dpr: () => window.devicePixelRatio || 1,
    });

    this.pasteGuard = new PasteGuard({
      enabled: () => {
        const c = this.client.config;
        return c.enabled !== false && c.discord?.pasteGuard !== false;
      },
      // An older engine without paste.check: pastes aren't held (and no unknown_method).
      connected: () => this.client.connection === "connected" && this.engineCaps.has("paste_check"),
      check: async (text) => (await this.client.call("paste.check", { text }))?.categories ?? [],
      destination: () => this.chatKind(),
      confirm: (warning) => this.client.askPasteSecret(warning),
      log,
    });

    this.loginQr = new LoginQrGuard({
      enabled: () => {
        const c = this.client.config;
        return c.enabled !== false && c.discord?.qrLoginWarning !== false;
      },
      live: () => this.watching(),
      warn: (what) => this.notice(loginNotice(what)),
      askOpenLink: () => this.client.askOpenLoginLink(),
      log,
    });

    this.client.setGateActions({
      show: () => this.showGate(),
      hide: () => this.hideGate(),
      togglePrivateChannel: (id) => this.togglePrivateChannel(id),
    });
    // The Veil app's "hide again".
    this.client.onEvent("discordHideShown", () => this.hideGate());
  }

  async start(startUi: (client: VeilClient) => void): Promise<void> {
    this.wireClient();
    // Needs no Discord internals: guard pastes from the start.
    try {
      this.pasteGuard.install(window);
    } catch (e) {
      log.warn("couldn't install the paste guard", e);
    }
    try {
      this.loginQr.install(window);
    } catch (e) {
      log.warn("couldn't install the login link check", e);
    }
    try {
      this.hostInfo = (await this.client.hostInfo()) ?? null;
    } catch {
      this.hostInfo = null;
    }
    if (this.hostInfo?.outputSourceId) this.session.outputSourceId = this.hostInfo.outputSourceId;
    if (this.client.connection === "connected") this.engineCaps = new Set(this.hostInfo?.engineCapabilities ?? []);
    if (this.client.connection === "connected") void this.onConnected();

    // A lookup that never settles mustn't keep attach() and the self-test from
    // running: past the timeout, attach anyway and let the self-test say what's missing.
    const hooking = this.hookDiscord().catch((e: unknown) => log.error("couldn't hook into Discord", e));
    if (!(await settlesWithin(hooking, HOOK_TIMEOUT_MS))) {
      log.warn("finding Discord's modules is taking too long; protection unavailable until it finishes");
      void hooking.then(() => this.refreshSelfTest());
    }
    this.hooksSettled = true;
    this.refreshDomGroups();
    this.refreshSelfTest();
    // Sent first, but not awaited: the UI (and its Go Live prompt) shouldn't wait on the pipe.
    void this.attach();
    this.client.uiChecksChanged.on(() => this.refreshSelfTest());
    try {
      startUi(this.client);
    } catch (e) {
      log.error("UI failed to start", e);
    }
    // Stores that load late (non-critical ones especially) are picked up in the background.
    void this.resolveLateModules();
  }

  // -- Discord hooks -----------------------------------------------------------

  /**
   * The page's webpack runtimes for the finders. Only consulted on cache
   * misses; re-collected at most once a second so runtimes that boot after
   * ours (Discord's app bundle loads after a few small ones) are picked up.
   */
  private requires(): readonly WebpackRequire[] {
    if (!this.req) return [];
    const now = Date.now();
    if (now - this.reqsAt >= REQUIRE_REFRESH_MS) {
      this.reqsAt = now;
      const fresh = collectWebpackRequires(window);
      if (fresh.length > 0) this.reqs = fresh;
    }
    return this.reqs.length > 0 ? this.reqs : [this.req];
  }

  private async hookDiscord(): Promise<void> {
    this.req = await waitForWebpackRequire(window, { timeoutMs: WEBPACK_TIMEOUT_MS });
    if (!this.req) {
      log.warn("Discord's modules weren't found; protection unavailable");
      return;
    }
    const dispatcher = await this.finder.waitFor(() => findDispatcher(this.finder), STORE_TIMEOUT_MS);
    this.mods.dispatcher = dispatcher;
    this.installInterceptor();
    this.watchNavigation();
    const streaming = await this.finder.waitFor(() => this.finder.store(STORE_NAMES.streaming), STORE_TIMEOUT_MS);
    this.mods.streaming = streaming;
    this.resolveAvailable();
    this.ensureSetterGuard();
    this.resumeStreamerMode();
    if (streaming) {
      try {
        streaming.addChangeListener(() => setTimeout(() => this.session.onStoreChange(), 0));
      } catch (e) {
        log.warn("couldn't watch the streaming store", e);
      }
    }
  }

  private resolveAvailable(): void {
    const f = this.finder;
    this.mods.mediaEngine ??= f.store(STORE_NAMES.mediaEngine);
    this.mods.streamerMode ??= f.store(STORE_NAMES.streamerMode);
    this.mods.channels ??= f.store(STORE_NAMES.channels);
    this.mods.selectedChannel ??= f.store(STORE_NAMES.selectedChannel);
    this.mods.users ??= f.store(STORE_NAMES.users);
    this.mods.guilds ??= f.store(STORE_NAMES.guilds);
    this.mods.relationships ??= f.store(STORE_NAMES.relationships);
    this.nativeUtils ??= f.find<NativeUtils>("NativeUtils", isNativeUtils);
    this.watchNavigation();
  }

  private async resolveLateModules(): Promise<void> {
    if (!this.req) return;
    const missing = () =>
      !this.mods.mediaEngine ||
      !this.mods.streamerMode ||
      !this.mods.channels ||
      !this.mods.selectedChannel ||
      !this.mods.users;
    await this.finder.waitFor(() => {
      this.resolveAvailable();
      return missing() ? null : true;
    }, STORE_TIMEOUT_MS);
    this.ensureSetterGuard();
    this.resumeStreamerMode();
    this.refreshSelfTest();
  }

  /** Put back Streamer Mode settings an earlier run changed and never put back (once Discord's store is here). */
  private resumeStreamerMode(): void {
    if (!this.mods.streamerMode || !this.mods.dispatcher) return;
    try {
      this.streamerMode.resume();
    } catch (e) {
      log.warn("couldn't check Streamer Mode settings left from before", e);
    }
  }

  /** RelationshipStore: optional, so not waited for at startup; looked for again now and then while missing. */
  private relationshipStore(): RelationshipStore | null {
    if (!this.mods.relationships && this.req) {
      const now = Date.now();
      if (now - this.relationshipsAt >= RELATIONSHIPS_RETRY_MS) {
        this.relationshipsAt = now;
        this.mods.relationships = this.finder.store<RelationshipStore>(STORE_NAMES.relationships);
      }
    }
    return this.mods.relationships;
  }

  private installInterceptor(): void {
    const d = this.mods.dispatcher;
    if (!d || this.interceptorInstalled) return;
    try {
      d.addInterceptor(this.interceptor.handle);
      const list = (d as unknown as { _interceptors?: unknown })._interceptors;
      // Counted only when it's seen in the dispatcher's list (fail closed).
      this.interceptorInstalled = Array.isArray(list) && list.includes(this.interceptor.handle);
      if (this.interceptorInstalled) log.info("Go Live hook installed");
    } catch (e) {
      log.error("couldn't install the Go Live hook", e);
      this.interceptorInstalled = false;
    }
  }

  /** Wrap the media engine's source setters (idempotent). Returns how many are guarded. */
  private ensureSetterGuard(): number {
    const engine = tryCall<object>(this.mods.mediaEngine, "getMediaEngine");
    if (!engine || typeof engine !== "object") return this.settersWrapped;
    try {
      this.settersWrapped = wrapSourceSetters(engine, {
        decide: (ids) => this.decideSetter(ids),
        decideUnknown: () => this.decideUnknownSetter(),
        adjust: (args, ids) => this.adjustSound(args, ids),
        log,
      }).length;
    } catch (e) {
      log.warn("couldn't guard the media engine", e);
    }
    return this.settersWrapped;
  }

  /**
   * A media-engine call that already names Veil's window: Discord took the
   * stream's sound from Veil's process, which plays nothing. Point it at the
   * source the user picked (see stream/soundshare.ts).
   */
  private adjustSound(args: unknown[], ids: string[]): void {
    const output = this.session.outputSourceId;
    if (!output || ids.length === 0 || !ids.every((id) => sameSource(id, output))) return;
    // Normally found at startup; one more look here (a few calls per stream) if it wasn't.
    if (!this.nativeUtils && this.req) this.nativeUtils = this.finder.find<NativeUtils>("NativeUtils", isNativeUtils);
    const result = this.sound.adjust(args);
    if (result === "hook_capture" && !this.notifiedSound) {
      this.notifiedSound = true;
      setTimeout(
        () =>
          this.notice({
            level: "warn",
            code: "mod_stream_sound",
            message:
              "Viewers won't hear this window's sound: Discord is using its older way of capturing app audio. Turn on the experimental audio capture method in Discord's Voice & Video settings, then go live again.",
          }),
        0,
      );
    }
  }

  /** Discord is about to capture a source Veil can't identify. */
  private decideUnknownSetter(): "drop" | "pass" {
    if (!this.protectionEnabled() || this.interceptor.approvedUnprotected) return "pass";
    const at = Date.now();
    if (at - this.notifiedDrop > 5000) {
      this.notifiedDrop = at;
      setTimeout(
        () =>
          this.notice({
            level: "error",
            code: "mod_capture_blocked",
            message: "Veil blocked Discord from capturing a screen it can't identify. Pick your screen or window from Discord's own list and go live again.",
          }),
        0,
      );
    }
    return "drop";
  }

  private decideSetter(ids: string[]): SetterDecision {
    const at = Date.now();
    const output = this.session.outputSourceId;
    if (output && ids.every((id) => sameSource(id, output))) {
      setTimeout(() => this.session.onSetterCall(ids, null, at), 0);
      return { kind: "pass" };
    }
    if (!this.protectionEnabled() || this.interceptor.approvedUnprotected) {
      setTimeout(() => this.session.onSetterCall(ids, null, at), 0);
      return { kind: "pass" };
    }
    if (output) {
      const real = ids.find((id) => !sameSource(id, output)) ?? null;
      // Discord worked out this call's sound from the real source itself; later
      // calls that already name Veil's window get their sound from it too.
      if (real) this.sound.setPicked(real);
      setTimeout(() => this.session.onSetterCall([output], real, at), 0);
      return { kind: "swap", to: output };
    }
    // Protection expected but no output window: capture nothing rather than the raw screen.
    if (at - this.notifiedDrop > 5000) {
      this.notifiedDrop = at;
      setTimeout(
        () =>
          this.notice({
            level: "error",
            code: "mod_capture_blocked",
            message: "Veil blocked Discord from capturing your screen because protection wasn't ready. Stop the stream and try again.",
          }),
        0,
      );
    }
    return { kind: "drop" };
  }

  /**
   * The safe-start check before a protected Go Live (`stream.safeStart`): the engine looks at what is
   * about to be shared; when something private is open, the prompt asks first (with hold until clean,
   * it waits for a clean screen). Null: no check, go live now. Resolves true to go live.
   */
  safeStart(realSourceId: string): Promise<boolean> | null {
    const c = this.client.config;
    if (c.enabled === false || c.stream?.safeStart === false || this.client.connection !== "connected") return null;
    const flow = new SafeStartFlow({
      hold: c.stream?.holdUntilClean === true,
      check: async () => {
        let displayBounds: Rect | null = null;
        if (realSourceId.startsWith("screen:")) {
          displayBounds = await Promise.resolve(window.VeilNative?.displayBounds(realSourceId) ?? null).catch(() => null);
        }
        return this.client.call("safeStart.check", { sourceId: realSourceId, displayBounds });
      },
      hide: async (checkId, ids) => (await this.client.call("safeStart.hide", { checkId, ids }))?.hidden ?? 0,
      log,
    });
    let shown = false;
    flow.onChange((s) => {
      if (s.phase !== "asking" || shown) return;
      shown = true;
      if (!this.client.showSafeStart(flow)) flow.goLive();
    });
    return flow.start().then((outcome) => {
      log.info(`safe-start: ${outcome === "go" ? "going live" : "cancelled"}`);
      return outcome === "go";
    });
  }

  private redispatch(action: FluxAction): void {
    const d = this.mods.dispatcher;
    if (!d) return;
    const r = d.dispatch(action) as unknown;
    if (r && typeof (r as Promise<unknown>).catch === "function") {
      (r as Promise<unknown>).catch((e: unknown) => log.warn("re-dispatch failed", e));
    }
  }

  /** Dispatch outside of any running dispatch. */
  private safeDispatch(action: FluxAction): boolean {
    const d = this.mods.dispatcher;
    if (!d) return false;
    setTimeout(() => {
      try {
        const r = d.dispatch(action) as unknown;
        if (r && typeof (r as Promise<unknown>).catch === "function") (r as Promise<unknown>).catch(() => undefined);
      } catch (e) {
        log.warn("dispatch failed", e);
      }
    }, 0);
    return true;
  }

  /**
   * Streamer Mode's own "Disable Sounds" setting, or null when it can't be
   * read. The store's `disableSounds` getter only says the setting while
   * Streamer Mode is on (it is "in effect", not "set"), so the saved settings
   * are read first.
   */
  private soundsDisabled(): boolean | null {
    const s = this.mods.streamerMode;
    if (!s) return null;
    for (const getter of ["getSettings", "getState"]) {
      const settings = tryCall<{ disableSounds?: unknown }>(s, getter);
      if (settings && typeof settings.disableSounds === "boolean") return settings.disableSounds;
    }
    try {
      if (s.enabled === true && typeof s.disableSounds === "boolean") return s.disableSounds;
    } catch {
      // unreadable
    }
    return null;
  }

  /** Streamer Mode's "Disable Sounds" is there to read and set (self-test). */
  private canMuteSounds(): boolean {
    const s = this.mods.streamerMode;
    if (!s || !this.mods.dispatcher) return false;
    try {
      return this.soundsDisabled() !== null || "disableSounds" in s;
    } catch {
      return false;
    }
  }

  private activeOwnStream(): ActiveStream | null | undefined {
    const s = this.mods.streaming;
    if (!s || typeof s.getCurrentUserActiveStream !== "function") return undefined;
    try {
      return s.getCurrentUserActiveStream() ?? null;
    } catch {
      return undefined;
    }
  }

  private stopOwnStream(): boolean {
    const active = this.activeOwnStream();
    const owner = active?.ownerId ?? currentUserId(this.mods);
    if (!active || !active.channelId || !owner) return false;
    const streamKey = encodeStreamKey({
      streamType: active.streamType === "guild" && active.guildId ? "guild" : "call",
      guildId: active.guildId ?? null,
      channelId: active.channelId,
      ownerId: owner,
    });
    return this.safeDispatch({ type: "STREAM_STOP", streamKey, appContext: "APP" });
  }

  // -- protection state --------------------------------------------------------

  /**
   * Swap Go Live to Veil's window? Not when the user switched it off in the config, or turned Veil
   * off in the app (no engine runs then, on purpose, so there's nothing to fail closed for).
   */
  private protectionEnabled(): boolean {
    const c = this.client.config;
    return c.enabled !== false && c.discord?.autoProtect !== false && this.client.connection !== "off";
  }

  /** A Go Live went ahead as Discord made it. While Veil is off, say so: it isn't protected. */
  private onUnprotectedStart(): void {
    if (this.client.connection !== "off") return;
    log.warn("going live without protection (Veil is off)");
    this.notice({ level: "warn", code: "mod_veil_off", message: VEIL_OFF_MESSAGE });
  }

  /** Synchronous self-test right before Go Live. */
  private goLiveProblems(): string[] {
    const report = this.computeReport();
    const problems = criticalProblems(report);
    this.applyReport(report);
    return problems;
  }

  private computeReport(): SelfTestReport {
    const verifiable = canVerify([this.mods.streaming, this.mods.mediaEngine], this.settersWrapped);
    return buildSelfTest({
      webpack: this.req !== null,
      dispatcher: this.mods.dispatcher !== null && typeof this.mods.dispatcher.dispatch === "function",
      interceptor: this.interceptorInstalled,
      streamingStore: this.mods.streaming !== null && typeof this.mods.streaming.getCurrentUserActiveStream === "function",
      verify: verifiable,
      engine: this.client.connection,
      outputSourceId: this.session.outputSourceId,
      streamerModeStore: this.mods.streamerMode !== null,
      channelStores: this.mods.channels !== null && this.mods.selectedChannel !== null,
      mediaEngineSetters: this.settersWrapped,
      streamSound: this.settersWrapped > 0 && this.sound.available(),
      muteSounds: this.canMuteSounds(),
      domGroups: this.domSeen,
      uiChecks: this.client.uiChecks,
    });
  }

  private applyReport(report: SelfTestReport): void {
    const changed = !sameReport(this.report, report);
    this.report = report;
    if (!changed) return;
    const problems = criticalProblems(report);
    this.client.setRuntime({ protectionAvailable: problems.length === 0, problems });
    this.scheduleAttach();
  }

  private refreshSelfTest(): void {
    this.applyReport(this.computeReport());
  }

  private refreshDomGroups(): void {
    try {
      for (const [id, ok] of resolvedGroups(document, SELECTOR_GROUPS)) if (ok) this.domSeen.set(id, true);
    } catch {
      // ignore
    }
  }

  private scheduleAttach(): void {
    if (this.attachTimer) clearTimeout(this.attachTimer);
    this.attachTimer = setTimeout(() => {
      this.attachTimer = null;
      void this.attach();
    }, ATTACH_DEBOUNCE_MS);
  }

  private async attach(force = false): Promise<void> {
    if (this.client.connection !== "connected") return;
    // Until Discord's modules are found (or given up on), the report would
    // only say "not found yet" and make the engine warn for nothing.
    if (!this.hooksSettled) return;
    const report = this.report ?? this.computeReport();
    if (!force && sameReport(this.attached, report)) return;
    let host = this.hostInfo;
    if (!host) {
      try {
        host = (await this.client.hostInfo()) ?? null;
        this.hostInfo = host;
      } catch {
        host = null;
      }
    }
    try {
      await this.client.call("discord.attach", {
        hwnd: host?.hwnd ?? "0",
        pid: host?.pid ?? 0,
        discordVersion: host?.discordVersion ?? "unknown",
        channel: host?.channel ?? "unknown",
        modVersion: __VEIL_VERSION__,
        coexistingMods: mergeMods(host?.coexistingMods ?? [], modsFromGlobals(window)),
        selfTest: report,
      });
      this.attached = report;
      // The engine forgets this window's regions on every attach and keeps it
      // covered until it hears from us again: tell it now.
      this.reporter.resync();
      this.reporter.flush();
    } catch (e) {
      log.warn("discord.attach failed", e);
    }
  }

  // -- client wiring -------------------------------------------------------------

  private wireClient(): void {
    this.client.connectionChanged.on((state) => {
      if (state === "connected") void this.onConnected();
      else {
        this.engineCaps = new Set();
        this.session.engineDisconnected();
        this.refreshSelfTest();
      }
    });
    this.client.statusChanged.on(() => this.updateReporter());
    this.client.configChanged.on(() => {
      // Show turned off in the app: whatever is shown is hidden again.
      if (!this.showAllowed() && this.gate.hide()) this.reporter.flush();
      this.updateReporter();
      this.refreshSelfTest();
    });
  }

  private async onConnected(): Promise<void> {
    void this.refreshEngineCaps();
    const id = await this.session.prepare();
    this.reporter.resync();
    this.refreshSelfTest();
    await this.attach(true);
    if (id === null) this.retryPrepare(PREPARE_RETRY_MIN_MS);
  }

  /** What the engine that just connected can do (it may be newer or older than the last one). */
  private async refreshEngineCaps(): Promise<void> {
    try {
      const info = await this.client.hostInfo();
      if (this.client.connection === "connected") this.engineCaps = new Set(info?.engineCapabilities ?? []);
    } catch {
      // keep what we had
    }
  }

  /** The engine is up but its output window isn't: keep asking (Go Live is blocked until then). */
  private retryPrepare(delay: number): void {
    if (this.prepareTimer) clearTimeout(this.prepareTimer);
    this.prepareTimer = setTimeout(async () => {
      this.prepareTimer = null;
      if (this.client.connection !== "connected" || this.session.outputSourceId) return;
      const id = await this.session.prepare();
      this.refreshSelfTest();
      if (id === null) this.retryPrepare(Math.min(PREPARE_RETRY_MAX_MS, delay * 2));
    }, delay);
  }

  private notice(n: Notice): void {
    log.warn(`notice: ${n.code}`);
    this.client.notices.emit(n);
  }

  // -- DOM regions ----------------------------------------------------------------

  /** Live or practising (Discord's view or the engine's), with Veil enabled. */
  private watching(): boolean {
    const st = this.client.status.state;
    const engineActive = st === "live" || st === "practice" || st === "starting";
    return this.client.config.enabled !== false && (this.session.isLive || engineActive);
  }

  private updateReporter(): void {
    const active = this.watching();
    this.loginQr.setActive(active);
    // The gate first: the first measurement of a stream is already gated,
    // and ending one hides a shown channel again.
    this.gate.setActive(active);
    this.reporter.setActive(active);
    this.publishGate();
  }

  // -- the DM / private channel gate -----------------------------------------------

  private showAllowed(): boolean {
    const c = this.client.config;
    return c.enabled !== false && c.discord?.allowShow !== false;
  }

  private privateIds(): ReadonlySet<string> {
    const config = this.client.config;
    if (this.privateIdsFor.config !== config) {
      const ids = (config.discord?.privateChannels ?? []).map((c) => c.id).filter(isChannelId);
      this.privateIdsFor = { config, ids: new Set(ids) };
    }
    return this.privateIdsFor.ids;
  }

  /** What's open, from the stores and the URL. */
  private gateView(): GateView {
    let selectedId: string | null | undefined;
    if (this.mods.selectedChannel) {
      const raw = tryCall<unknown>(this.mods.selectedChannel, "getChannelId");
      selectedId = typeof raw === "string" ? raw : raw === null ? null : undefined;
    }
    const channel = selectedId ? (tryCall<GateChannel>(this.mods.channels, "getChannel", selectedId) ?? null) : null;
    const config = this.client.config;
    return resolveGateView({
      selectedId,
      channel,
      pathname: location.pathname,
      privateIds: this.privateIds(),
      hideDms: categoryEnabled(config, "discord_dms"),
      hidePrivate: categoryEnabled(config, "discord_private_channel"),
    });
  }

  /** Tell the UI what the gate says (only when it changed). */
  private publishGate(view: GateView = this.gateView()): void {
    const next = this.gate.ui(view, this.showAllowed());
    if (!sameGateState(next, this.client.runtime.gate)) this.client.setRuntime({ gate: next });
  }

  /** Discord is navigating: leaving the shown channel hides it again, at once. */
  private watchNavigation(): void {
    const d = this.mods.dispatcher;
    if (d && !this.watchingDispatch) {
      try {
        d.subscribe("CHANNEL_SELECT", this.onChannelSelect);
        d.subscribe("CHANNEL_DELETE", this.onChannelDelete);
        this.watchingDispatch = true;
      } catch (e) {
        log.warn("couldn't watch channel changes", e);
      }
    }
    const sel = this.mods.selectedChannel;
    if (sel && !this.watchingSelection) {
      try {
        sel.addChangeListener(() => setTimeout(this.onNavigated, 0));
        this.watchingSelection = true;
      } catch (e) {
        log.warn("couldn't watch the selected channel", e);
      }
    }
  }

  private readonly onChannelSelect = (action: FluxAction) => {
    try {
      const id = typeof action.channelId === "string" ? action.channelId : null;
      if (this.gate.navigate(id)) this.reporter.flush();
    } catch {
      // never break Discord's dispatch
    }
    setTimeout(this.onNavigated, 0);
  };

  private readonly onChannelDelete = (action: FluxAction) => {
    try {
      const ch = action.channel as { id?: unknown } | undefined;
      if (this.gate.closed(typeof ch?.id === "string" ? ch.id : null)) this.reporter.flush();
    } catch {
      // never break Discord's dispatch
    }
    setTimeout(this.onNavigated, 0);
  };

  private readonly onNavigated = () => {
    try {
      const view = this.gateView();
      if (this.gate.observe(view)) this.reporter.flush();
      else this.reporter.markDirty();
      this.publishGate(view);
    } catch (e) {
      log.warn("gate update failed", e);
    }
  };

  private showGate(): boolean {
    const view = this.gateView();
    this.gate.observe(view);
    const ok = this.gate.show(view, this.showAllowed());
    if (ok) {
      log.info(`shown on stream for this visit: ${view.kind ?? "none"}`);
      this.reporter.markDirty();
    }
    this.publishGate(view);
    return ok;
  }

  private hideGate(): void {
    if (this.gate.hide()) {
      log.info("hidden on stream again");
      this.reporter.flush();
    }
    this.publishGate();
  }

  /**
   * What kind of chat is open, for the paste guard's question ("this DM",
   * "this channel"). Never its name: the question is on screen, and a
   * private channel's name must not reach the stream.
   */
  private chatKind(): string | null {
    const id = tryCall<unknown>(this.mods.selectedChannel, "getChannelId");
    if (typeof id !== "string") return null;
    const ch = tryCall<GateChannel>(this.mods.channels, "getChannel", id);
    if (!ch) return null;
    if (ch.type === 1) return "this DM";
    if (ch.type === 3) return "this group DM";
    if (ch.type === 10 || ch.type === 11 || ch.type === 12) return "this thread";
    return "this channel";
  }

  private async togglePrivateChannel(id: string): Promise<boolean | null> {
    if (!isChannelId(id)) return null;
    // Optional, so it isn't waited for at startup.
    this.mods.guilds ??= this.finder.store(STORE_NAMES.guilds);
    const ch = tryCall<{ name?: unknown; guild_id?: unknown }>(this.mods.channels, "getChannel", id);
    const guildId = typeof ch?.guild_id === "string" ? ch.guild_id : null;
    const guild = guildId ? tryCall<{ name?: unknown }>(this.mods.guilds, "getGuild", guildId) : undefined;
    const name = channelLabel(ch?.name, guild?.name);
    let picked = false;
    await this.client.updateConfig((d) => {
      const list = d.discord.privateChannels ?? [];
      picked = !list.some((c) => c.id === id);
      d.discord.privateChannels = picked ? [...list, { id, name }] : list.filter((c) => c.id !== id);
    });
    log.info(picked ? "a channel was picked as private" : "a channel was unpicked");
    this.reporter.markDirty();
    this.onNavigated();
    return picked;
  }

  private groups(view: GateView): readonly SelectorGroup[] {
    // Only the rows of people with a pending request (all rows if Discord's relationships can't be read).
    const pending = pendingRequestIds(this.relationshipStore());
    const groups = SELECTOR_GROUPS.map((g) => (g.id === "friend_requests" ? friendRequestGroup(pending) : g));
    if (!categoryEnabled(this.client.config, "discord_private_channel")) return groups;
    const shown = this.gate.shownChannel(view);
    const ids = [...this.privateIds()].filter((id) => id !== shown);
    const entries = privateChannelEntries(ids);
    return entries ? [...groups, entries] : groups;
  }

  private measure() {
    const view = this.gateView();
    this.gate.observe(view);
    const conditions = new Set<GroupCondition>();
    if (this.gate.covers(view)) conditions.add("gated");
    const m = measureRegions(document, this.groups(view), {
      conditions,
      viewport: { w: window.innerWidth, h: window.innerHeight },
      gateCategory: view.kind ? gateCategory(view.kind) : undefined,
      gateFallback: view.channelRoute,
    });
    let newlySeen = false;
    for (const id of m.matched) {
      if (this.domSeen.get(id) === false) {
        this.domSeen.set(id, true);
        newlySeen = true;
      }
    }
    if (newlySeen) setTimeout(() => this.refreshSelfTest(), 0);
    setTimeout(() => this.publishGate(view), 0);
    return { ...m, gate: this.gate.report(view), theme: readTheme() };
  }
}

/** The warning notice for Discord's QR login or a login link's page. Fixed text. */
export function loginNotice(what: LoginWarning): Notice {
  return what === "qr_login"
    ? {
        level: "warn",
        code: "mod_qr_login",
        message:
          "Discord's login QR code is open while you're live. Close it unless you're signing in yourself: scammers ask streamers to show or scan these.",
      }
    : {
        level: "warn",
        code: "mod_login_link",
        message:
          "You opened a Discord login link while live. Don't confirm it unless you started this login yourself: it would sign someone else's device in to your account.",
      };
}

/** Is this page Discord's web app (and not some other window that got Veil's preload)? */
export function isDiscordAppPage(loc: { hostname: string; protocol: string }): boolean {
  if (loc.protocol !== "https:") return false;
  return /(^|\.)discord(app)?\.com$/i.test(loc.hostname);
}

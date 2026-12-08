// Stream controls, shown while live when discord.streamControls is on: the
// Veil badge with the live hidden count, plus panic, pause, protection off
// (with its countdown), spotlight, click to reveal, click-to-hide and Open Veil. Mounted next to Discord's voice/stream panel buttons (found
// by class prefix, with fallbacks), or as a small floating pill at the bottom
// of Discord's window when no mount point is found. While Veil is locked
// (PIN lock), protection off and click to reveal open the Veil app's PIN
// prompt instead: the PIN is never typed in Discord, where viewers could see it.

import { render } from "preact";
import { useEffect, useState } from "preact/hooks";
import { isLockedError, type VeilClient } from "../client";
import { AnimatedNumber } from "./AnimatedNumber";
import { byClassPrefix, createRoot, onDomChange, query } from "./dom";
import { useConfig, useConnection, useLock, useReducedMotion, useRuntime, useStatus } from "./hooks";
import {
  OpenIcon,
  PanicIcon,
  PauseIcon,
  PickIcon,
  RevealIcon,
  ShieldOffIcon,
  SpotlightIcon,
  VeilAlertIcon,
  VeilIcon,
} from "./icons";

export type ShieldState = "protected" | "starting" | "unprotected" | "panic" | "paused" | "protection_off";

export function shieldState(
  engineState: string,
  panic: boolean,
  paused: boolean,
  connected: boolean,
  protectionOff = false,
): ShieldState {
  if (!connected) return "unprotected";
  if (panic) return "panic";
  if (protectionOff) return "protection_off";
  if (paused) return "paused";
  if (engineState === "live") return "protected";
  if (engineState === "starting") return "starting";
  return "unprotected";
}

const SHIELD_LABEL: Record<ShieldState, string> = {
  protected: "Protected",
  starting: "Starting",
  unprotected: "Not protected",
  panic: "Panic on",
  paused: "Paused",
  protection_off: "Protection off",
};

/**
 * Toolbar keyboard (WAI-ARIA toolbar pattern): one tab stop, arrow keys,
 * Home and End move between the enabled buttons.
 */
export function onToolbarKey(e: KeyboardEvent): void {
  const keys = ["ArrowRight", "ArrowLeft", "ArrowDown", "ArrowUp", "Home", "End"];
  if (!keys.includes(e.key)) return;
  const bar = e.currentTarget as HTMLElement | null;
  const buttons = [...(bar?.querySelectorAll<HTMLButtonElement>("button") ?? [])].filter((b) => !b.disabled);
  const i = buttons.indexOf(document.activeElement as HTMLButtonElement);
  if (i < 0 || buttons.length === 0) return;
  e.preventDefault();
  e.stopPropagation();
  const step = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : -1;
  const next = e.key === "Home" ? 0 : e.key === "End" ? buttons.length - 1 : (i + step + buttons.length) % buttons.length;
  buttons[next]?.focus();
}

/** "4:05" (rounded up). Protection is off for two hours at most. */
export function formatCountdown(ms: number): string {
  const total = Math.max(0, Math.ceil(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = String(total % 60).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${s}` : `${m}:${s}`;
}

export function StreamControls({ client, floating }: { client: VeilClient; floating: boolean }) {
  const status = useStatus(client);
  const connection = useConnection(client);
  const reduced = useReducedMotion(client);
  const config = useConfig(client);
  const lock = useLock(client);
  const locked = lock.set && !lock.unlocked;
  const [busy, setBusy] = useState<string | null>(null);
  // The button that holds the toolbar's one tab stop.
  const [current, setCurrent] = useState("panic");
  const offMs = typeof status.protectionOffMs === "number" ? status.protectionOffMs : null;
  const state = shieldState(status.state, status.panic, status.paused, connection === "connected", offMs !== null);
  const offline = connection !== "connected";

  // Reveal outcomes the user should hear about here (the rest is visible on stream).
  useEffect(
    () =>
      client.onEvent("revealResult", (r) => {
        if (r.outcome === "not_allowed") {
          client.notices.emit({
            level: "warn",
            code: "mod_reveal_not_allowed",
            message: "That stays covered: passwords, password managers, private windows and always-hidden apps or sites can't be shown.",
          });
        }
      }),
    [client],
  );

  const protectionOff = () =>
    run("off", async () => {
      // Locked: the PIN is entered in the Veil app. Paranoid asks first, there too.
      if (locked) return unlock();
      if (config.strictness === "paranoid") {
        if (!(await client.openApp("live"))) throw new Error("app missing");
        return;
      }
      await client.call("control.protectionOff", {});
    });

  const reveal = () =>
    run("reveal", async () => {
      if (locked) return unlock();
      await client.call("control.reveal", {});
    });

  const unlock = async () => {
    if (!(await client.openUnlock())) throw new Error("app missing");
  };

  const run = async (id: string, fn: () => Promise<unknown>) => {
    if (busy) return;
    setBusy(id);
    try {
      await fn();
    } catch (e) {
      // The engine said it's locked (the lock state here was out of date).
      if (isLockedError(e)) await client.openUnlock().catch(() => false);
      else client.notices.emit({ level: "warn", code: "mod_control_failed", message: "Veil couldn't do that right now." });
    } finally {
      setBusy(null);
    }
  };

  const count = status.hiddenCount;
  const label = `${SHIELD_LABEL[state]}. Veil is hiding ${count} ${count === 1 ? "thing" : "things"}.`;
  // Every button that's enabled right now, in order; the tab stop falls back
  // to the first of them when the current one is disabled.
  const enabled = [
    ["panic", busy !== "panic" && !offline],
    ["pause", busy !== "pause" && !offline],
    ["off", busy !== "off" && busy !== "on" && !offline],
    ["spot", busy !== "spot" && !offline],
    ["reveal", busy !== "reveal" && !offline],
    ["pick", busy !== "pick" && !offline],
    ["open", true],
  ].flatMap(([k, ok]) => (ok ? [k as string] : []));
  const stop = enabled.includes(current) ? current : (enabled[0] ?? "open");
  const roving = (key: string) => ({ tabIndex: key === stop ? 0 : -1, onFocus: () => setCurrent(key) });

  return (
    <div
      class={`veil-controls${floating ? " veil-floating" : ""}${reduced ? " veil-reduce-motion" : ""}`}
      data-state={state}
      role="toolbar"
      aria-label="Veil"
      onKeyDown={onToolbarKey}
    >
      {/* The count changes all the time, so it isn't a live region; the state is, below. */}
      <div class="veil-shield" title={label} aria-label={label} role="img">
        <span class="veil-shield-icon">{state === "protected" || state === "starting" ? <VeilIcon /> : <VeilAlertIcon />}</span>
        <AnimatedNumber value={count} reduced={reduced} />
      </div>
      <span class="veil-sr-only" role="status">
        {`Veil: ${SHIELD_LABEL[state]}`}
      </span>
      <div class="veil-sep" aria-hidden="true" />
      <button
        type="button"
        class="veil-icon-btn veil-danger"
        aria-pressed={status.panic}
        title={status.panic ? "Turn panic off" : "Panic: black out or freeze the stream"}
        aria-label="Panic"
        {...roving("panic")}
        disabled={busy === "panic" || connection !== "connected"}
        onClick={() => run("panic", () => client.call("control.panic", {}))}
      >
        <PanicIcon />
      </button>
      <button
        type="button"
        class="veil-icon-btn"
        aria-pressed={status.paused}
        title={status.paused ? "Resume the stream" : "Pause: show a be-right-back card"}
        aria-label="Pause"
        {...roving("pause")}
        disabled={busy === "pause" || connection !== "connected"}
        onClick={() => run("pause", () => client.call("control.pause", {}))}
      >
        <PauseIcon />
      </button>
      {offMs !== null ? (
        <button
          type="button"
          class="veil-icon-btn veil-wide"
          data-on=""
          title="Protection is off. Turn it back on"
          aria-label={`Turn protection back on, ${formatCountdown(offMs)} left`}
          {...roving("off")}
          disabled={busy === "on" || offline}
          onClick={() => run("on", () => client.call("control.protectionOn", {}))}
        >
          <ShieldOffIcon />
          <span class="veil-countdown">{formatCountdown(offMs)}</span>
        </button>
      ) : (
        <button
          type="button"
          class="veil-icon-btn"
          title={
            locked
              ? "Veil is locked: turn protection off in the Veil app"
              : config.strictness === "paranoid"
                ? "Turn protection off (Veil asks first)"
                : `Turn protection off for ${config.stream.protectionOffMinutes} min`
          }
          aria-label="Turn protection off"
          {...roving("off")}
          disabled={busy === "off" || offline}
          onClick={() => protectionOff()}
        >
          <ShieldOffIcon />
        </button>
      )}
      <button
        type="button"
        class="veil-icon-btn"
        aria-pressed={!!status.spotlight}
        title={status.spotlight ? "End the spotlight" : "Spotlight: show only the window you were in last"}
        aria-label="Spotlight"
        {...roving("spot")}
        disabled={busy === "spot" || offline}
        onClick={() => run("spot", () => client.call("control.spotlight", {}))}
      >
        <SpotlightIcon />
      </button>
      <button
        type="button"
        class="veil-icon-btn"
        title={locked ? "Veil is locked: unlock it in the Veil app to reveal" : "Click something Veil hid by mistake to show it, just this once"}
        aria-label="Click to reveal"
        {...roving("reveal")}
        disabled={busy === "reveal" || offline}
        onClick={() => reveal()}
      >
        <RevealIcon />
      </button>
      <button
        type="button"
        class="veil-icon-btn"
        title="Click something on screen to hide it"
        aria-label="Click to hide"
        {...roving("pick")}
        disabled={busy === "pick" || connection !== "connected"}
        onClick={() => run("pick", () => client.call("control.pickHide", { mode: "click" }))}
      >
        <PickIcon />
      </button>
      <button
        type="button"
        class="veil-icon-btn"
        title="Open Veil"
        aria-label="Open Veil"
        {...roving("open")}
        onClick={() =>
          run("open", async () => {
            if (!(await client.openApp("live"))) throw new Error("app missing");
          })
        }
      >
        <OpenIcon />
      </button>
    </div>
  );
}

/** Where to mount next to Discord's own voice / stream buttons. */
export function findControlsAnchor(doc: ParentNode): { parent: Element; before: Node | null } | null {
  // The bottom-left panel stack: voice connection, stream/activity panel, user panel.
  const panels = query(doc, 'section[class^="panels_"], section[class*=" panels_"]') ?? query(doc, byClassPrefix("panels"));
  if (!panels) return null;
  // Right under the voice panel's camera / screen-share / activity buttons.
  const actions = query(panels, byClassPrefix("actionButtons"));
  if (actions?.parentElement) return { parent: actions.parentElement, before: actions.nextSibling };
  // Otherwise on top of the panel stack.
  return { parent: panels, before: panels.firstChild };
}

function Visible({ client, floating }: { client: VeilClient; floating: boolean }) {
  const runtime = useRuntime(client);
  const config = useConfig(client);
  if (!runtime.live || !config.discord.streamControls || !config.enabled) return null;
  return <StreamControls client={client} floating={floating} />;
}

/** Keeps the controls mounted while live (Discord re-renders its panels often). */
export function mountStreamControls(client: VeilClient): () => void {
  const host = createRoot("veil-root veil-controls-root");
  let floating: boolean | null = null;
  let stopObserving: (() => void) | null = null;

  const shouldShow = () => client.runtime.live && client.config.discord.streamControls && client.config.enabled;

  const place = () => {
    if (!shouldShow()) {
      if (host.isConnected) host.remove();
      return;
    }
    const anchor = findControlsAnchor(document);
    const wantFloating = anchor === null;
    if (anchor) {
      if (host.parentElement !== anchor.parent) {
        try {
          anchor.parent.insertBefore(host, anchor.before);
        } catch {
          document.body.appendChild(host);
        }
      }
    } else if (host.parentElement !== document.body) {
      document.body.appendChild(host);
    }
    if (floating !== wantFloating) {
      floating = wantFloating;
      host.classList.toggle("veil-controls-floating-root", wantFloating);
      render(<Visible client={client} floating={wantFloating} />, host);
      client.reportUiCheck({
        id: "ui:stream_controls_mount",
        ok: !wantFloating,
        critical: false,
        message: wantFloating ? "Stream controls fell back to a floating pill." : "Stream controls placed next to Discord's buttons.",
      });
    }
  };

  const update = () => {
    if (shouldShow()) {
      place();
      stopObserving ??= onDomChange(place);
    } else {
      stopObserving?.();
      stopObserving = null;
      if (host.isConnected) host.remove();
    }
  };

  const offs = [client.runtimeChanged.on(update), client.configChanged.on(update)];
  update();
  return () => {
    for (const off of offs) off();
    stopObserving?.();
    render(null, host);
    host.remove();
  };
}

// The gate's Show / Hide control. While live or practising, an open DM,
// group DM or picked private channel is hidden on stream; this small pill in
// its header says so and offers Show (for this visit only) or Hide. The same
// settings, and "hide again", are in the Veil app. Docked at the start of the
// channel header's toolbar, else floating at the top of Discord's window.
// While Veil is locked (PIN lock), Show opens the Veil app's PIN prompt; the
// engine won't let a locked Discord show anything anyway.

import { render } from "preact";
import type { GateKind, VeilClient } from "../client";
import { byClassPrefix, createRoot, onDomChange, query } from "./dom";
import { useLock, useReducedMotion, useRuntime } from "./hooks";
import { EyeIcon, EyeOffIcon } from "./icons";

const WHAT: Record<GateKind, string> = { dm: "this DM", group_dm: "this group DM", private_channel: "this channel" };

export function GateControl({ client, floating }: { client: VeilClient; floating: boolean }) {
  const runtime = useRuntime(client);
  const reduced = useReducedMotion(client);
  const lock = useLock(client);
  const g = runtime.gate;
  if (!g.kind) return null;
  const what = WHAT[g.kind];
  const locked = lock.set && !lock.unlocked;

  const show = () => {
    if (locked) {
      void client.openUnlock();
      return;
    }
    if (!client.showOnStream()) {
      client.notices.emit({ level: "warn", code: "mod_gate_show_failed", message: "Veil can't show this right now, so it stays hidden." });
    }
  };

  return (
    <div
      class={`veil-gate${floating ? " veil-gate-floating" : ""}${reduced ? " veil-reduce-motion" : ""}`}
      data-shown={g.shown ? "true" : "false"}
      role="group"
      aria-label="Veil"
    >
      <span class="veil-gate-state" role="status">
        {g.shown ? <EyeIcon size={14} /> : <EyeOffIcon size={14} />}
        <span>{g.shown ? "Shown on stream" : "Hidden on stream"}</span>
      </span>
      {g.shown ? (
        <button
          type="button"
          class="veil-gate-btn"
          title={`Hide ${what} from your stream again`}
          aria-label={`Hide ${what} from your stream again`}
          onClick={() => client.hideOnStream()}
        >
          Hide
        </button>
      ) : g.canShow ? (
        <button
          type="button"
          class="veil-gate-btn"
          aria-label={`Show ${what} on your stream`}
          title={locked ? `Veil is locked: unlock it in the Veil app to show ${what}` : `Show ${what} on your stream until you leave it`}
          onClick={show}
        >
          Show
        </button>
      ) : null}
    </div>
  );
}

/** At the start of the open channel's header toolbar (next to Discord's own icons). */
export function findGateAnchor(doc: ParentNode): { parent: Element; before: Node | null } | null {
  const header =
    query(doc, 'section[aria-label="Channel header"]') ?? query(doc, byClassPrefix("upperContainer")) ?? query(doc, '[class^="chat_"] > section');
  if (!header) return null;
  const toolbar = query(header, byClassPrefix("toolbar"));
  if (!toolbar) return null;
  return { parent: toolbar, before: toolbar.firstChild };
}

/** Keeps the control mounted while a gated channel is open (Discord re-renders its header often). */
export function mountGateControl(client: VeilClient): () => void {
  const host = createRoot("veil-root veil-gate-root");
  let floating: boolean | null = null;
  let stopObserving: (() => void) | null = null;
  // Self-test changes re-attach to the engine: report docking once, and
  // floating only while it never docked.
  let docked = false;
  let reportedFloating = false;

  const shouldShow = () => client.runtime.gate.kind !== null;

  const place = () => {
    if (!shouldShow()) {
      if (host.isConnected) host.remove();
      return;
    }
    const anchor = findGateAnchor(document);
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
      render(<GateControl client={client} floating={wantFloating} />, host);
      if (!wantFloating && !docked) {
        docked = true;
        client.reportUiCheck({ id: "ui:gate_control_mount", ok: true, critical: false, message: "Show / Hide placed in the channel header." });
      } else if (wantFloating && !docked && !reportedFloating) {
        reportedFloating = true;
        client.reportUiCheck({
          id: "ui:gate_control_mount",
          ok: false,
          critical: false,
          message: "The Show / Hide control fell back to a floating pill.",
        });
      }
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

  const off = client.runtimeChanged.on(update);
  update();
  return () => {
    off();
    stopObserving?.();
    render(null, host);
    host.remove();
  };
}

// The safe-start prompt: shown when the user presses Go Live and the
// engine's check found something private open ("Your password manager is
// open. It'll be hidden on stream."). Kinds only, never what was found.
// "Hide it" minimizes those windows, "Go live anyway" goes live, Cancel
// (also Esc and clicking outside) doesn't. With hold until clean it waits
// for a clean screen with a countdown. The flow (shared/safeStart.ts)
// decides; this only shows it and passes the answers on.

import { render } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { safeStartCopy, type SafeStartFlow, type SafeStartState } from "@shared/safeStart";
import { createRoot, prefersReducedMotion } from "./dom";
import { ShieldAlertIcon } from "./icons";

const EXIT_MS = 140;

export function SafeStartPrompt({ flow }: { flow: SafeStartFlow }) {
  const primaryRef = useRef<HTMLButtonElement>(null);
  const [state, setState] = useState<SafeStartState>(flow.state);
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => flow.onChange(setState), [flow]);

  // The hold countdown.
  useEffect(() => {
    if (state.holdEndsAt === null) return;
    const t = setInterval(() => setNow(Date.now()), 250);
    return () => clearInterval(t);
  }, [state.holdEndsAt]);

  useEffect(() => {
    primaryRef.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      if (e.key === "Escape") {
        e.stopPropagation();
        e.preventDefault();
        flow.cancel();
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
  }, [flow]);

  const copy = safeStartCopy(state, now);
  const hiding = state.phase === "hiding";

  return (
    <div
      class="veil-backdrop"
      data-closing={state.phase === "done" ? "" : undefined}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) flow.cancel();
      }}
    >
      <div
        class="veil-modal veil-modal-small"
        data-tone="warn"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="veil-safe-start-title"
        aria-describedby="veil-safe-start-body"
      >
        <div class="veil-modal-icon">
          <ShieldAlertIcon size={22} />
        </div>
        <h2 id="veil-safe-start-title" class="veil-modal-title">
          {copy.title}
        </h2>
        <div id="veil-safe-start-body" class="veil-modal-body">
          <ul class="veil-problems">
            {copy.lines.map((l) => (
              <li key={l}>{l}</li>
            ))}
          </ul>
          <p aria-live="polite">{copy.note}</p>
        </div>
        <div class="veil-modal-actions">
          <button type="button" class="veil-btn veil-btn-ghost" onClick={() => flow.cancel()}>
            {copy.cancelLabel}
          </button>
          <button
            type="button"
            ref={copy.canHide ? undefined : primaryRef}
            class={copy.canHide ? "veil-btn veil-btn-ghost" : "veil-btn veil-btn-primary"}
            onClick={() => flow.goLive()}
          >
            {copy.goLabel}
          </button>
          {copy.canHide && (
            <button
              type="button"
              ref={primaryRef}
              class="veil-btn veil-btn-primary"
              disabled={hiding}
              aria-busy={hiding}
              onClick={() => flow.hide()}
            >
              {copy.hideLabel}
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

/** Show the prompt in a Veil-owned root until the flow is done. */
export function showSafeStartPrompt(flow: SafeStartFlow, reduceMotionPref: boolean | null): void {
  if (!document.body) throw new Error("no document body yet");
  if (flow.state.phase === "done") return;
  const root = createRoot("veil-root veil-prompt-root");
  const reduced = prefersReducedMotion(reduceMotionPref);
  if (reduced) root.classList.add("veil-reduce-motion");
  document.body.appendChild(root);
  const previousFocus = document.activeElement as HTMLElement | null;
  let closed = false;
  const close = () => {
    if (closed) return;
    closed = true;
    off();
    render(null, root);
    root.remove();
    try {
      previousFocus?.focus?.();
    } catch {
      // ignore
    }
  };
  const off = flow.onChange((s) => {
    if (s.phase === "done") setTimeout(close, reduced ? 0 : EXIT_MS);
  });
  render(<SafeStartPrompt flow={flow} />, root);
}

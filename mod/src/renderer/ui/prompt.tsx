// "Veil can't protect this stream": shown before Go Live when protection is
// unavailable. Cancel is the primary, focused action; Esc and clicking
// outside also cancel. Resolves true only for "Go live anyway".

import { render } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import { createRoot, prefersReducedMotion, trapTab } from "./dom";
import { ShieldAlertIcon } from "./icons";

const EXIT_MS = 140;

export function UnprotectedPrompt({
  problems,
  onAnswer,
  reduced,
}: {
  problems: string[];
  onAnswer: (goAnyway: boolean) => void;
  reduced: boolean;
}) {
  const cancelRef = useRef<HTMLButtonElement>(null);
  const modalRef = useRef<HTMLDivElement>(null);
  const [closing, setClosing] = useState(false);

  const answer = (v: boolean) => {
    if (closing) return;
    setClosing(true);
    setTimeout(() => onAnswer(v), reduced ? 0 : EXIT_MS);
  };

  useEffect(() => {
    cancelRef.current?.focus();
    const onKey = (e: KeyboardEvent) => {
      // Modal: Tab stays inside (Discord behind can't take focus).
      trapTab(e, modalRef.current);
      if (e.key === "Escape") {
        e.stopPropagation();
        e.preventDefault();
        answer(false);
      }
    };
    window.addEventListener("keydown", onKey, true);
    return () => window.removeEventListener("keydown", onKey, true);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  return (
    <div
      class="veil-backdrop"
      data-closing={closing ? "" : undefined}
      onMouseDown={(e) => {
        if (e.target === e.currentTarget) answer(false);
      }}
    >
      <div ref={modalRef} class="veil-modal" role="alertdialog" aria-modal="true" aria-labelledby="veil-prompt-title" aria-describedby="veil-prompt-body">
        <div class="veil-modal-icon">
          <ShieldAlertIcon size={22} />
        </div>
        <h2 id="veil-prompt-title" class="veil-modal-title">
          Veil can't protect this stream
        </h2>
        <div id="veil-prompt-body" class="veil-modal-body">
          {problems.length > 0 && (
            <ul class="veil-problems">
              {problems.map((p) => (
                <li key={p}>{p}</li>
              ))}
            </ul>
          )}
          <p>If you go live anyway, viewers will see your screen without Veil hiding anything.</p>
        </div>
        <div class="veil-modal-actions">
          <button type="button" class="veil-btn veil-btn-ghost" onClick={() => answer(true)}>
            Go live anyway
          </button>
          <button type="button" ref={cancelRef} class="veil-btn veil-btn-primary" onClick={() => answer(false)}>
            Cancel
          </button>
        </div>
      </div>
    </div>
  );
}

/** Show the prompt in a Veil-owned root; resolves with the user's answer. */
export function showUnprotectedPrompt(problems: string[], reduceMotionPref: boolean | null): Promise<boolean> {
  return new Promise((resolve) => {
    if (!document.body) {
      resolve(false);
      return;
    }
    const root = createRoot("veil-root veil-prompt-root");
    const reduced = prefersReducedMotion(reduceMotionPref);
    if (reduced) root.classList.add("veil-reduce-motion");
    document.body.appendChild(root);
    const previousFocus = document.activeElement as HTMLElement | null;
    let settled = false;
    const done = (v: boolean) => {
      if (settled) return;
      settled = true;
      render(null, root);
      root.remove();
      try {
        previousFocus?.focus?.();
      } catch {
        // ignore
      }
      resolve(v);
    };
    render(<UnprotectedPrompt problems={problems} onAnswer={done} reduced={reduced} />, root);
  });
}

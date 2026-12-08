// Small confirms for Veil's Discord guards: "Paste a password into this
// channel?" (the paste guard) and "Open a Discord login link?" (the QR
// login warning). Cancel is the primary, focused action; Esc and clicking
// outside also cancel, and so does anything removing the confirm from the
// page. Resolves true only for the confirm button. Never shows what was
// pasted or a channel's name: only the kinds of secret and the kind of chat.

import { render } from "preact";
import { useEffect, useRef, useState } from "preact/hooks";
import type { PasteCategory, PasteWarning } from "../client";
import { createRoot, prefersReducedMotion, trapTab } from "./dom";
import { ShieldAlertIcon } from "./icons";

const EXIT_MS = 140;

export interface ConfirmCopy {
  title: string;
  body: string[];
  confirmLabel: string;
  cancelLabel: string;
}

const KIND_NOUN: Record<PasteCategory, string> = {
  password: "a password",
  api_key: "a key or token",
  private_key: "a private key",
  seed_phrase: "a seed phrase",
  vault_secret: "a secret from your vault",
};

/** "a, b and c" */
export function joinList(items: string[]): string {
  if (items.length <= 1) return items[0] ?? "";
  return `${items.slice(0, -1).join(", ")} and ${items[items.length - 1]}`;
}

export function pasteCopy(w: PasteWarning): ConfirmCopy {
  const what = joinList(w.kinds.map((k) => KIND_NOUN[k] ?? "a secret"));
  const where = w.destination?.trim() || "this chat";
  return {
    title: `Paste ${what} into ${where}?`,
    body: [
      `What you're pasting looks like ${what}. Anyone who can read ${where} could use it.`,
      "Veil checked it on this PC and didn't keep it.",
    ],
    confirmLabel: "Paste anyway",
    cancelLabel: "Cancel",
  };
}

export function loginLinkCopy(): ConfirmCopy {
  return {
    title: "Open a Discord login link?",
    body: [
      "This link can sign another device in to your Discord account. Scammers send these, often while you're streaming.",
      "Only open it if you started this login yourself.",
    ],
    confirmLabel: "Open anyway",
    cancelLabel: "Cancel",
  };
}

export function ConfirmPrompt({ copy, onAnswer, reduced }: { copy: ConfirmCopy; onAnswer: (yes: boolean) => void; reduced: boolean }) {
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
      <div
        ref={modalRef}
        class="veil-modal veil-modal-small"
        data-tone="warn"
        role="alertdialog"
        aria-modal="true"
        aria-labelledby="veil-confirm-title"
        aria-describedby="veil-confirm-body"
      >
        <div class="veil-modal-icon">
          <ShieldAlertIcon size={22} />
        </div>
        <h2 id="veil-confirm-title" class="veil-modal-title">
          {copy.title}
        </h2>
        <div id="veil-confirm-body" class="veil-modal-body">
          {copy.body.map((p) => (
            <p key={p}>{p}</p>
          ))}
        </div>
        <div class="veil-modal-actions">
          <button type="button" class="veil-btn veil-btn-ghost" onClick={() => answer(true)}>
            {copy.confirmLabel}
          </button>
          <button type="button" ref={cancelRef} class="veil-btn veil-btn-primary" onClick={() => answer(false)}>
            {copy.cancelLabel}
          </button>
        </div>
      </div>
    </div>
  );
}

/** Show a confirm in a Veil-owned root; resolves with the user's answer. */
export function showConfirm(copy: ConfirmCopy, reduceMotionPref: boolean | null): Promise<boolean> {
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
    // Something removed it (Discord re-rendering the page, another mod): that's a Cancel, never a question left hanging.
    let gone: MutationObserver | null = null;
    const done = (v: boolean) => {
      if (settled) return;
      settled = true;
      gone?.disconnect();
      render(null, root);
      root.remove();
      try {
        previousFocus?.focus?.();
      } catch {
        // ignore
      }
      resolve(v);
    };
    render(<ConfirmPrompt copy={copy} onAnswer={done} reduced={reduced} />, root);
    try {
      gone = new MutationObserver(() => {
        if (!root.isConnected) done(false);
      });
      gone.observe(document.documentElement, { childList: true, subtree: true });
    } catch {
      // no observer: the buttons still answer
    }
  });
}

import { useEffect, useRef, useState } from "react";
import { LockKeyhole } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/overlay";
import { formatWait, pinInput, validPin } from "@/lib/settingsFile";
import type { UnlockReason } from "@/store/store";
import { useStore, useVeil } from "@/store/react";

const REASON: Record<UnlockReason, string> = {
  settings: "Veil is locked. Enter your PIN to change settings.",
  action: "Veil is locked. Enter your PIN to do that.",
  discord: "Discord asked to unlock Veil. This also unlocks Veil's buttons in Discord for a few minutes.",
  tray: "Veil is locked. Enter your PIN, then choose that again.",
  manual: "Enter your PIN to change settings for the next few minutes.",
};

/** A box for a PIN: digits only, shown as dots, never autofilled or spellchecked. */
export function PinField({
  value,
  onChange,
  label,
  autoFocus,
  invalid,
}: {
  value: string;
  onChange: (pin: string) => void;
  label: string;
  autoFocus?: boolean;
  invalid?: boolean;
}) {
  return (
    <input
      type="password"
      inputMode="numeric"
      autoComplete="off"
      spellCheck={false}
      aria-label={label}
      aria-invalid={invalid || undefined}
      placeholder={label}
      autoFocus={autoFocus}
      value={value}
      onChange={(e) => onChange(pinInput(e.target.value))}
      className="h-10 w-full rounded-md border border-line-strong bg-surface px-3 font-mono text-lg tracking-[0.3em] text-fg outline-none placeholder:font-sans placeholder:text-base placeholder:tracking-normal placeholder:text-fg-3 focus:border-focus aria-[invalid=true]:border-danger"
    />
  );
}

/**
 * The PIN prompt, opened by the store whenever the engine answers `locked`
 * (or from Discord's "unlock" and the lock button). The PIN is sent to the
 * engine and forgotten; this window is excluded from capture.
 */
export function PinPrompt() {
  const store = useStore();
  const request = useVeil((s) => s.unlockRequest);
  const [pin, setPin] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [retryAt, setRetryAt] = useState<number | null>(null);
  const [now, setNow] = useState(() => Date.now());
  const [busy, setBusy] = useState(false);
  const open = request !== null;
  const ticking = useRef<ReturnType<typeof setInterval> | null>(null);

  useEffect(() => {
    if (!open) {
      setPin("");
      setError(null);
    }
  }, [open]);

  useEffect(() => {
    if (retryAt === null) return;
    ticking.current = setInterval(() => setNow(Date.now()), 500);
    return () => {
      if (ticking.current) clearInterval(ticking.current);
    };
  }, [retryAt]);

  const waitMs = retryAt !== null ? Math.max(0, retryAt - now) : 0;
  const waiting = waitMs > 0;

  const submit = async () => {
    if (!validPin(pin) || busy || waiting) return;
    setBusy(true);
    const r = await store.submitPin(pin);
    setBusy(false);
    setPin("");
    if (r.ok) {
      setRetryAt(null);
      if (request?.discord) store.toast({ level: "success", title: "Unlocked, Veil's buttons in Discord too" });
      return;
    }
    if (r.message) {
      setError(r.message);
    } else if (r.retryMs) {
      setNow(Date.now());
      setRetryAt(Date.now() + r.retryMs);
      setError("That PIN isn't right, and there were a few wrong tries.");
    } else {
      setError("That PIN isn't right.");
    }
  };

  return (
    <Dialog
      open={open}
      onOpenChange={(o) => {
        if (!o) store.cancelUnlock();
      }}
      title={
        <span className="flex items-center gap-2">
          <LockKeyhole className="size-5 text-accent" aria-hidden="true" />
          Enter your PIN
        </span>
      }
      description={request ? REASON[request.reason] : undefined}
      className="w-[min(420px,calc(100vw-48px))]"
      footer={
        <>
          <Button variant="ghost" onClick={() => store.cancelUnlock()}>
            Cancel
          </Button>
          <Button variant="primary" loading={busy} disabled={!validPin(pin) || waiting} onClick={() => void submit()}>
            Unlock
          </Button>
        </>
      }
    >
      <form
        onSubmit={(e) => {
          e.preventDefault();
          void submit();
        }}
      >
        <PinField value={pin} onChange={setPin} label="PIN" autoFocus invalid={!!error && !waiting} />
        <div className="mt-2 min-h-5 text-sm" role="status" aria-live="polite">
          {waiting ? (
            <span className="text-warn">
              {error ? `${error} ` : ""}Try again in <span className="tabular">{formatWait(waitMs)}</span>.
            </span>
          ) : error ? (
            <span className="text-danger">{error}</span>
          ) : (
            <span className="text-fg-3">4 to 12 digits. Forgot it? See PIN &amp; backup.</span>
          )}
        </div>
      </form>
    </Dialog>
  );
}

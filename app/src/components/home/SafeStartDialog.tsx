import { useEffect, useState } from "react";
import { EyeOff, ShieldAlert } from "lucide-react";
import { safeStartCopy, type SafeStartFlow, type SafeStartState } from "@shared/safeStart";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/overlay";

/**
 * The safe-start prompt: something private is open right before protection
 * starts. Kinds only ("Your password manager is open. It'll be hidden on
 * stream."), never what was found. "Hide it" minimizes those windows, "Go
 * live anyway" starts, closing the dialog cancels. With hold until clean it
 * waits for a clean screen, with a countdown. The flow decides; this shows it.
 */
export function SafeStartDialog({ flow }: { flow: SafeStartFlow | null }) {
  const [state, setState] = useState<SafeStartState | null>(flow?.state ?? null);
  const [now, setNow] = useState(() => Date.now());

  useEffect(() => {
    setState(flow?.state ?? null);
    if (!flow) return;
    const off = flow.onChange(setState);
    return () => off();
  }, [flow]);

  // The hold countdown.
  const holdEndsAt = state?.holdEndsAt ?? null;
  useEffect(() => {
    if (holdEndsAt === null) return;
    setNow(Date.now());
    const t = setInterval(() => setNow(Date.now()), 250);
    return () => clearInterval(t);
  }, [holdEndsAt]);

  const open = !!flow && !!state && (state.phase === "asking" || state.phase === "hiding");
  const copy = state ? safeStartCopy(state, now) : null;

  return (
    <Dialog
      open={open}
      onOpenChange={(o) => {
        if (!o) flow?.cancel();
      }}
      title={
        <span className="flex items-center gap-2">
          <ShieldAlert className="size-5 text-warn" aria-hidden="true" />
          {copy?.title}
        </span>
      }
      description={copy?.note}
      className="w-[min(480px,calc(100vw-48px))]"
      footer={
        <>
          <Button variant="ghost" onClick={() => flow?.cancel()}>
            {copy?.cancelLabel}
          </Button>
          <Button variant={copy?.canHide ? "secondary" : "primary"} onClick={() => flow?.goLive()}>
            {copy?.goLabel}
          </Button>
          {copy?.canHide && (
            <Button variant="primary" icon={<EyeOff />} loading={state?.phase === "hiding"} onClick={() => flow?.hide()} autoFocus>
              {copy.hideLabel}
            </Button>
          )}
        </>
      }
    >
      <ul className="space-y-2" aria-live="polite">
        {copy?.lines.map((line) => (
          <li key={line} className="rounded-md bg-surface-2 px-3 py-2 text-sm text-fg">
            {line}
          </li>
        ))}
      </ul>
    </Dialog>
  );
}

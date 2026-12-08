import { useEffect, useRef, useState, type KeyboardEvent } from "react";
import { AnimatePresence, motion } from "motion/react";
import { X } from "lucide-react";
import { KeyCombo } from "@/components/ui/feedback";
import { announce } from "@/lib/announce";
import { useReduceMotion } from "@/lib/appearance";
import { cn } from "@/lib/cn";
import { hotkeyParts, recordKey, type Modifier } from "@/lib/hotkeys";

/**
 * Click (or Enter) to record, then press the combination. Esc cancels,
 * Backspace clears, Tab leaves (it's never a shortcut, so no keyboard trap).
 * Produces canonical strings like "Ctrl+Shift+F12". Screen readers hear when
 * recording starts and what it ended with.
 */
export function HotkeyRecorder({
  value,
  onChange,
  label,
  invalid,
  describedBy,
}: {
  value: string;
  onChange: (value: string) => void;
  label: string;
  invalid?: boolean;
  describedBy?: string;
}) {
  const [recording, setRecording] = useState(false);
  const [mods, setMods] = useState<Modifier[]>([]);
  const [hint, setHint] = useState<string | null>(null);
  const ref = useRef<HTMLButtonElement>(null);
  const reduce = useReduceMotion();
  const spoken = (v: string) => (v ? hotkeyParts(v).join(" + ") : "");

  useEffect(() => {
    if (!recording) {
      setMods([]);
      setHint(null);
    }
  }, [recording]);

  const onKeyDown = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (!recording) {
      if ((e.key === "Backspace" || e.key === "Delete") && value) {
        e.preventDefault();
        onChange("");
        announce(`${label} hotkey cleared.`);
      }
      return;
    }
    if (e.key === "Tab" && !e.ctrlKey && !e.altKey && !e.metaKey) {
      // Let focus move on; leaving ends the recording.
      setRecording(false);
      return;
    }
    e.preventDefault();
    e.stopPropagation();
    const r = recordKey(e);
    switch (r.kind) {
      case "pending":
        setMods(r.mods);
        setHint(null);
        break;
      case "cancel":
        setRecording(false);
        announce(`${label} hotkey unchanged.`);
        break;
      case "clear":
        onChange("");
        setRecording(false);
        announce(`${label} hotkey cleared.`);
        break;
      case "invalid":
        setMods(r.mods);
        setHint(r.reason);
        break;
      case "done":
        onChange(r.value);
        setRecording(false);
        announce(`${label} hotkey set to ${spoken(r.value)}.`);
        break;
    }
  };

  const onKeyUp = (e: KeyboardEvent<HTMLButtonElement>) => {
    if (!recording) return;
    const next: Modifier[] = [];
    if (e.ctrlKey) next.push("Ctrl");
    if (e.altKey) next.push("Alt");
    if (e.shiftKey) next.push("Shift");
    if (e.metaKey) next.push("Win");
    setMods(next);
  };

  const parts = hotkeyParts(value);

  return (
    <div className="flex flex-col items-end gap-1">
      <div className="flex items-center gap-1">
        <button
          ref={ref}
          type="button"
          aria-label={`${label}: ${parts.length ? parts.join(" + ") : "not set"}. ${recording ? "Recording. Press the keys, Esc to cancel." : "Press Enter to change."}`}
          aria-describedby={describedBy}
          onClick={() =>
            setRecording((r) => {
              if (!r) announce("Recording. Press the new shortcut, or Esc to cancel.");
              return !r;
            })
          }
          onKeyDown={onKeyDown}
          onKeyUp={onKeyUp}
          onBlur={() => setRecording(false)}
          className={cn(
            "relative flex h-9 min-w-[180px] items-center justify-center gap-2 rounded-lg border px-3 text-sm transition-[border-color,background-color,box-shadow] duration-150",
            recording
              ? "border-accent bg-accent-soft shadow-[0_0_0_3px_var(--accent-soft)]"
              : invalid
                ? "border-danger/60 bg-surface hover:bg-surface-2"
                : "border-line-strong bg-surface hover:bg-surface-2",
          )}
        >
          <AnimatePresence mode="wait" initial={false}>
            {recording ? (
              <motion.span
                key="rec"
                initial={{ opacity: 0 }}
                animate={{ opacity: 1 }}
                exit={{ opacity: 0 }}
                transition={{ duration: 0.12 }}
                className="flex items-center gap-2 text-accent"
              >
                <motion.span
                  aria-hidden="true"
                  className="size-1.5 rounded-full bg-accent"
                  animate={reduce ? undefined : { opacity: [1, 0.3, 1] }}
                  transition={{ duration: 1.2, repeat: Infinity }}
                />
                {mods.length > 0 ? <KeyCombo parts={[...mods, "…"]} /> : "Press keys…"}
              </motion.span>
            ) : (
              <motion.span key={value || "none"} initial={{ opacity: 0, y: 3 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0 }} transition={{ duration: 0.14 }}>
                {parts.length ? <KeyCombo parts={parts} /> : <span className="text-fg-3">Not set</span>}
              </motion.span>
            )}
          </AnimatePresence>
        </button>
        <button
          type="button"
          onClick={() => {
            onChange("");
            announce(`${label} hotkey cleared.`);
            // This button hides once there's nothing to clear: keep focus on the recorder.
            ref.current?.focus();
          }}
          disabled={!value}
          aria-label={`Clear the ${label} hotkey`}
          className="grid size-8 place-items-center rounded-md text-fg-3 transition-colors hover:bg-surface-2 hover:text-fg disabled:invisible"
        >
          <X className="size-3.5" aria-hidden="true" />
        </button>
      </div>
      <div aria-live="polite" className="min-h-0 pr-9 text-xs text-warn">
        {recording && hint}
      </div>
    </div>
  );
}

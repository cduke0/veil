import { AnimatePresence, motion } from "motion/react";
import { Check, CircleAlert } from "lucide-react";
import { Spinner } from "@/components/ui/feedback";
import { useVeil } from "@/store/react";

/** Quiet "Saving… / Saved" note for settings pages. */
export function SaveIndicator() {
  const save = useVeil((s) => s.save);
  const offline = useVeil((s) => s.connection.state !== "connected");
  const content =
    save === "pending" && offline
      ? { key: "queued", icon: <CircleAlert className="size-3.5 text-warn" />, text: "Saves when the engine is back" }
      : save === "saving" || save === "pending"
        ? { key: "saving", icon: <Spinner className="size-3.5" />, text: "Saving…" }
        : save === "saved"
          ? { key: "saved", icon: <Check className="size-3.5 text-ok" />, text: "Saved" }
          : null;
  return (
    <div className="h-6 text-xs text-fg-3" role="status" aria-live="polite">
      <AnimatePresence mode="wait" initial={false}>
        {content && (
          <motion.span
            key={content.key}
            initial={{ opacity: 0, y: 4 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, transition: { duration: 0.12 } }}
            className="inline-flex items-center gap-1.5"
          >
            {content.icon}
            {content.text}
          </motion.span>
        )}
      </AnimatePresence>
    </div>
  );
}

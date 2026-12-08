import { useState } from "react";
import { AnimatePresence } from "motion/react";
import { Eye, EyeOff } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Banner } from "@/components/ui/feedback";
import { toEngineError } from "@/engine/types";
import { announce } from "@/lib/announce";
import { GATE_SHOWN_COPY } from "@/lib/copy";
import { focusMain, refocusIfLost } from "@/lib/focus";
import { isActive } from "@/store/derive";
import { useStore, useVeil } from "@/store/react";

/** A DM or private channel the user pressed Show on is on stream: hide it again from here. */
export function DiscordShownBanner({ className }: { className?: string }) {
  const store = useStore();
  const status = useVeil((s) => s.status);
  const shown = isActive(status) ? (status.discordShown ?? null) : null;
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  const hide = async () => {
    setBusy(true);
    setError(null);
    try {
      await store.call("discord.hideShown", {});
      announce("Hidden again.");
      // The banner closes with the button in it: land on the page heading.
      refocusIfLost(() => {
        focusMain();
        return null;
      });
    } catch (e) {
      setError(toEngineError(e).message);
    } finally {
      setBusy(false);
    }
  };

  return (
    <AnimatePresence initial={false}>
      {shown && (
        <Banner
          key="discord-shown"
          tone="warn"
          icon={<Eye aria-hidden="true" />}
          title={GATE_SHOWN_COPY[shown]}
          className={className}
          actions={
            <Button size="sm" icon={<EyeOff />} loading={busy} onClick={() => void hide()}>
              Hide again
            </Button>
          }
        >
          {error ?? "You pressed Show on it in Discord. It stays on stream until you leave it or the stream ends."}
        </Banner>
      )}
    </AnimatePresence>
  );
}

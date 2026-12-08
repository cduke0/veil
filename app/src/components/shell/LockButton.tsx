import { LockKeyhole, LockKeyholeOpen } from "lucide-react";
import { Tooltip } from "@/components/ui/overlay";
import { cn } from "@/lib/cn";
import { useStore, useVeil } from "@/store/react";

/**
 * Only with a PIN set: shows whether this app can change settings, and
 * locks Veil again (unlocked) or asks for the PIN (locked).
 */
export function LockButton() {
  const store = useStore();
  const lock = useVeil((s) => s.lock);
  if (!lock.set) return null;
  const label = lock.unlocked ? "Unlocked. Click to lock Veil now" : "Locked. Click to enter your PIN";
  return (
    <Tooltip content={label} side="bottom">
      <button
        type="button"
        aria-label={label}
        onClick={() => {
          if (lock.unlocked) {
            void store.lockNow().then(() => store.toast({ level: "info", title: "Veil is locked" }));
          } else {
            void store.requestUnlock({ reason: "manual", discord: false });
          }
        }}
        className={cn(
          "grid h-full w-[46px] place-items-center transition-colors duration-100 hover:bg-surface-2 active:bg-surface-3 [&_svg]:size-4",
          lock.unlocked ? "text-warn" : "text-fg-2 hover:text-fg",
        )}
      >
        {lock.unlocked ? <LockKeyholeOpen aria-hidden="true" /> : <LockKeyhole aria-hidden="true" />}
      </button>
    </Tooltip>
  );
}

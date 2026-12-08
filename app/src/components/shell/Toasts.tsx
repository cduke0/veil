import { useEffect, useRef } from "react";
import { AnimatePresence, motion } from "motion/react";
import { CircleAlert, CircleCheck, Info, TriangleAlert, X } from "lucide-react";
import { cn } from "@/lib/cn";
import { focusMain } from "@/lib/focus";
import { spring } from "@/lib/motion";
import type { ToastLevel } from "@/store/store";
import { useStore, useVeil } from "@/store/react";

const ICON: Record<ToastLevel, typeof Info> = { info: Info, success: CircleCheck, warn: TriangleAlert, error: CircleAlert };
const TINT: Record<ToastLevel, string> = { info: "text-accent", success: "text-ok", warn: "text-warn", error: "text-danger" };

/**
 * `raised` lifts the stack above a bottom action bar (setup's footer).
 * Screen readers hear toasts through the Announcer, so the stack itself
 * isn't a live region. Toasts wait while the pointer or focus is on them.
 */
export function Toasts({ raised = false }: { raised?: boolean }) {
  const store = useStore();
  const toasts = useVeil((s) => s.toasts);
  const hover = useRef(false);
  const focus = useRef(false);
  const hold = () => store.holdToasts(hover.current || focus.current);
  useEffect(() => {
    if (toasts.length === 0) {
      hover.current = false;
      focus.current = false;
      store.holdToasts(false);
    }
  }, [toasts.length, store]);
  return (
    <div
      role={toasts.length > 0 ? "region" : undefined}
      aria-label={toasts.length > 0 ? "Notifications" : undefined}
      data-toasts
      onPointerEnter={() => ((hover.current = true), hold())}
      onPointerLeave={() => ((hover.current = false), hold())}
      onFocus={() => ((focus.current = true), hold())}
      onBlur={(e) => {
        if (!e.currentTarget.contains(e.relatedTarget as Node | null)) {
          focus.current = false;
          hold();
        }
      }}
      className={cn("pointer-events-none fixed right-5 z-50 flex w-[360px] flex-col items-end gap-2", raised ? "bottom-24" : "bottom-5")}
    >
      <AnimatePresence initial={false}>
        {toasts.map((t) => {
          const Icon = ICON[t.level];
          return (
            <motion.div
              key={t.id}
              layout
              initial={{ opacity: 0, y: 16, scale: 0.96 }}
              animate={{ opacity: 1, y: 0, scale: 1 }}
              exit={{ opacity: 0, x: 24, transition: { duration: 0.14 } }}
              transition={spring.page}
              className="pointer-events-auto flex w-full items-start gap-3 rounded-lg border border-line bg-solid px-3.5 py-3 shadow-pop"
            >
              <Icon className={cn("mt-px size-[18px] shrink-0", TINT[t.level])} aria-hidden="true" />
              <div className="min-w-0 flex-1">
                <div className="text-sm font-semibold text-fg">{t.title}</div>
                {t.message && <div className="mt-0.5 text-sm text-fg-2">{t.message}</div>}
              </div>
              <button
                type="button"
                data-dismiss
                onClick={(e) => {
                  // Keep keyboard focus in the stack, or hand it back to the page.
                  const buttons = [...(e.currentTarget.closest("[data-toasts]")?.querySelectorAll<HTMLButtonElement>("button[data-dismiss]") ?? [])];
                  const i = buttons.indexOf(e.currentTarget);
                  const next = buttons[i + 1] ?? buttons[i - 1];
                  store.dismissToast(t.id);
                  if (next) next.focus();
                  else focusMain();
                }}
                aria-label={`Dismiss: ${t.title}`}
                className="-mr-1 -mt-0.5 grid size-6 place-items-center rounded text-fg-3 transition-colors hover:bg-surface-2 hover:text-fg"
              >
                <X className="size-3.5" aria-hidden="true" />
              </button>
            </motion.div>
          );
        })}
      </AnimatePresence>
    </div>
  );
}

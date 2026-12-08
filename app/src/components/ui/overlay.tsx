// Radix primitives (focus trapping, keyboard, ARIA) dressed in Veil's
// tokens and animated with motion.

import { useRef, type ReactNode } from "react";
import { AnimatePresence, motion } from "motion/react";
import { Dialog as D, Slider as S, Tooltip as T } from "radix-ui";
import { X } from "lucide-react";
import { cn } from "@/lib/cn";
import { focusMain } from "@/lib/focus";
import { spring } from "@/lib/motion";

// ---------------------------------------------------------------------------
// Tooltip

export function TooltipProvider({ children }: { children: ReactNode }) {
  return (
    <T.Provider delayDuration={350} skipDelayDuration={200}>
      {children}
    </T.Provider>
  );
}

export function Tooltip({ content, children, side = "top" }: { content: ReactNode; children: ReactNode; side?: "top" | "bottom" | "left" | "right" }) {
  if (!content) return <>{children}</>;
  return (
    <T.Root>
      <T.Trigger asChild>{children}</T.Trigger>
      <T.Portal>
        <T.Content
          side={side}
          sideOffset={6}
          collisionPadding={8}
          className="z-50 max-w-64 rounded-md border border-line bg-solid px-2.5 py-1.5 text-xs text-fg shadow-pop data-[state=delayed-open]:animate-[tooltip-in_140ms_var(--ease-out-expo)]"
        >
          {content}
        </T.Content>
      </T.Portal>
    </T.Root>
  );
}

// ---------------------------------------------------------------------------
// Dialog

export function Dialog({
  open,
  onOpenChange,
  title,
  description,
  children,
  footer,
  className,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  title: ReactNode;
  description?: ReactNode;
  children?: ReactNode;
  footer?: ReactNode;
  className?: string;
}) {
  // Our dialogs open from buttons and menus rather than a Radix trigger, so
  // Radix wouldn't know where to put focus back: remember what had it.
  const opener = useRef<HTMLElement | null>(null);
  return (
    <D.Root open={open} onOpenChange={onOpenChange}>
      <AnimatePresence>
        {open && (
          <D.Portal forceMount>
            <D.Overlay asChild forceMount>
              <motion.div
                className="fixed inset-0 z-40 bg-scrim"
                initial={{ opacity: 0 }}
                animate={{ opacity: 1 }}
                exit={{ opacity: 0, transition: { duration: 0.14 } }}
                transition={{ duration: 0.18 }}
              />
            </D.Overlay>
            {/* Without a description, say so: Radix then skips aria-describedby instead of warning. */}
            <D.Content
              asChild
              forceMount
              {...(description ? {} : { "aria-describedby": undefined })}
              onOpenAutoFocus={() => {
                opener.current = document.activeElement instanceof HTMLElement ? document.activeElement : null;
              }}
              onCloseAutoFocus={(e) => {
                e.preventDefault();
                const el = opener.current;
                opener.current = null;
                if (el?.isConnected) el.focus();
                else focusMain();
              }}
            >
              <motion.div
                className={cn(
                  "fixed left-1/2 top-1/2 z-50 flex max-h-[min(720px,calc(100vh-80px))] w-[min(560px,calc(100vw-48px))] flex-col",
                  "rounded-xl border border-line bg-solid shadow-pop",
                  className,
                )}
                initial={{ opacity: 0, scale: 0.97, x: "-50%", y: "-48%" }}
                animate={{ opacity: 1, scale: 1, x: "-50%", y: "-50%" }}
                exit={{ opacity: 0, scale: 0.98, x: "-50%", y: "-49%", transition: { duration: 0.12 } }}
                transition={spring.page}
              >
                <div className="flex items-start justify-between gap-4 px-5 pb-3 pt-5">
                  <div>
                    <D.Title className="font-display text-lg font-semibold text-fg">{title}</D.Title>
                    {description && <D.Description className="mt-1 text-sm text-fg-2">{description}</D.Description>}
                  </div>
                  <D.Close
                    aria-label="Close"
                    className="-mr-1 -mt-1 grid size-8 place-items-center rounded-md text-fg-2 transition-colors hover:bg-surface-2 hover:text-fg"
                  >
                    <X className="size-4" aria-hidden="true" />
                  </D.Close>
                </div>
                {children && <div className="min-h-0 flex-1 overflow-y-auto px-5 pb-4">{children}</div>}
                {footer && <div className="flex items-center justify-end gap-2 border-t border-line px-5 py-3.5">{footer}</div>}
              </motion.div>
            </D.Content>
          </D.Portal>
        )}
      </AnimatePresence>
    </D.Root>
  );
}

// ---------------------------------------------------------------------------
// Slider

export function Slider({
  value,
  onChange,
  min,
  max,
  step = 1,
  label,
  valueText,
  disabled,
  className,
  marks,
}: {
  value: number;
  onChange: (v: number) => void;
  min: number;
  max: number;
  step?: number;
  label: string;
  valueText?: string;
  disabled?: boolean;
  className?: string;
  /** Tick marks under the track (value -> label). */
  marks?: { value: number; label: string }[];
}) {
  const pct = (v: number) => ((v - min) / (max - min)) * 100;
  return (
    <div className={cn("w-full", className)}>
      <S.Root
        value={[value]}
        min={min}
        max={max}
        step={step}
        disabled={disabled}
        onValueChange={(v) => {
          const next = v[0];
          if (next !== undefined) onChange(next);
        }}
        className="relative flex h-5 w-full touch-none select-none items-center data-[disabled]:opacity-45"
      >
        <S.Track data-slider-track="" className="relative h-1 grow overflow-hidden rounded-full bg-surface-3">
          <S.Range data-slider-range="" className="absolute h-full rounded-full bg-accent-fill" />
        </S.Track>
        <S.Thumb
          aria-label={label}
          aria-valuetext={valueText}
          className="block size-4 rounded-full border-2 border-accent-fill bg-white shadow-[0_1px_3px_rgb(0_0_0/0.4)] transition-transform duration-150 hover:scale-110 active:scale-95"
        />
      </S.Root>
      {marks && (
        <div className="relative mt-1.5 h-4 text-2xs text-fg-3" aria-hidden="true">
          {marks.map((m) => {
            const p = pct(m.value);
            // Edge marks align inwards so they never poke out of the track.
            const shift = p <= 0 ? "translate-x-0" : p >= 100 ? "-translate-x-full" : "-translate-x-1/2";
            return (
              <span key={m.value} className={cn("absolute whitespace-nowrap", shift)} style={{ left: `${p}%` }}>
                {m.label}
              </span>
            );
          })}
        </div>
      )}
    </div>
  );
}

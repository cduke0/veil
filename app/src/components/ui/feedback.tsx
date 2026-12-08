import type { ReactNode } from "react";
import { motion } from "motion/react";
import { CircleAlert, Info, OctagonAlert, TriangleAlert } from "lucide-react";
import { cn } from "@/lib/cn";
import { spring } from "@/lib/motion";

export function Spinner({ className }: { className?: string }) {
  return (
    <svg viewBox="0 0 16 16" className={cn("animate-spin-slow", className)} aria-hidden="true">
      <circle cx="8" cy="8" r="6.25" fill="none" stroke="currentColor" strokeOpacity="0.2" strokeWidth="1.75" />
      <path d="M14.25 8A6.25 6.25 0 0 0 8 1.75" fill="none" stroke="currentColor" strokeWidth="1.75" strokeLinecap="round" />
    </svg>
  );
}

export type BadgeTone = "neutral" | "accent" | "ok" | "warn" | "danger";

const BADGE: Record<BadgeTone, string> = {
  neutral: "bg-surface-2 text-fg-2 border-line",
  accent: "bg-accent-soft text-accent border-transparent",
  ok: "bg-ok-soft text-ok border-transparent",
  warn: "bg-warn-soft text-warn border-transparent",
  danger: "bg-danger-soft text-danger border-transparent",
};

export function Badge({ tone = "neutral", icon, children, className }: { tone?: BadgeTone; icon?: ReactNode; children: ReactNode; className?: string }) {
  return (
    <span
      className={cn(
        "inline-flex h-5 items-center gap-1 whitespace-nowrap rounded-full border px-2 text-2xs font-semibold tracking-wide [&_svg]:size-3",
        BADGE[tone],
        className,
      )}
    >
      {icon}
      {children}
    </span>
  );
}

export function Kbd({ children, className }: { children: ReactNode; className?: string }) {
  return (
    <kbd
      className={cn(
        "inline-flex h-[22px] min-w-[22px] items-center justify-center rounded-[5px] border border-line-strong border-b-2 bg-surface-2 px-1.5",
        "font-sans text-xs font-medium text-fg",
        className,
      )}
    >
      {children}
    </kbd>
  );
}

/** "Ctrl+Shift+F12" as keycaps. */
export function KeyCombo({ parts, className, size = "md" }: { parts: string[]; className?: string; size?: "sm" | "md" }) {
  if (parts.length === 0) return null;
  return (
    <span className={cn("inline-flex items-center gap-1", className)} aria-label={parts.join(" + ")}>
      {parts.map((p, i) => (
        <Kbd key={`${p}-${i}`} className={size === "sm" ? "h-[18px] min-w-[18px] px-1 text-2xs" : undefined}>
          {p}
        </Kbd>
      ))}
    </span>
  );
}

export type BannerTone = "info" | "warn" | "danger";

const BANNER_ICON = { info: Info, warn: TriangleAlert, danger: OctagonAlert } as const;
const BANNER_STYLE: Record<BannerTone, string> = {
  info: "border-line bg-accent-soft [&_.banner-icon]:text-accent",
  warn: "border-warn/25 bg-warn-soft [&_.banner-icon]:text-warn",
  danger: "border-danger/30 bg-danger-soft [&_.banner-icon]:text-danger",
};

/** Inline status message with an icon, a title, an optional line and actions. */
export function Banner({
  tone = "info",
  title,
  children,
  actions,
  className,
  icon,
}: {
  tone?: BannerTone;
  title: ReactNode;
  children?: ReactNode;
  actions?: ReactNode;
  className?: string;
  icon?: ReactNode;
}) {
  const Icon = BANNER_ICON[tone];
  return (
    <motion.div
      layout="position"
      initial={{ opacity: 0, y: -6 }}
      animate={{ opacity: 1, y: 0 }}
      exit={{ opacity: 0, y: -6, transition: { duration: 0.12 } }}
      transition={spring.page}
      role={tone === "info" ? "status" : "alert"}
      className={cn("flex items-start gap-3 rounded-lg border px-4 py-3", BANNER_STYLE[tone], className)}
    >
      <span className="banner-icon mt-px [&_svg]:size-[18px]">{icon ?? <Icon aria-hidden="true" />}</span>
      <div className="min-w-0 flex-1">
        <div className="text-sm font-semibold text-fg">{title}</div>
        {children && <div className="mt-0.5 text-sm text-fg-2">{children}</div>}
      </div>
      {actions && <div className="flex shrink-0 items-center gap-2">{actions}</div>}
    </motion.div>
  );
}

export function EmptyState({
  icon,
  title,
  children,
  action,
  className,
}: {
  icon?: ReactNode;
  title: ReactNode;
  children?: ReactNode;
  action?: ReactNode;
  className?: string;
}) {
  return (
    <div className={cn("flex flex-col items-center justify-center px-6 py-10 text-center", className)}>
      {icon && (
        <div className="mb-3 grid size-11 place-items-center rounded-xl border border-line bg-surface-2 text-fg-2 [&_svg]:size-5">{icon}</div>
      )}
      <div className="text-md font-semibold text-fg">{title}</div>
      {children && <div className="mt-1 max-w-sm text-sm text-fg-2">{children}</div>}
      {action && <div className="mt-4">{action}</div>}
    </div>
  );
}

/** Error state with a retry, for anything that loads. */
export function ErrorState({ message, onRetry }: { message: string; onRetry?: () => void }) {
  return (
    <EmptyState
      icon={<CircleAlert />}
      title="Couldn't load this"
      action={
        onRetry && (
          <button type="button" onClick={onRetry} className="text-sm font-medium text-accent hover:underline">
            Try again
          </button>
        )
      }
    >
      {message}
    </EmptyState>
  );
}

export function Skeleton({ className }: { className?: string }) {
  return <div className={cn("skeleton rounded-md", className)} aria-hidden="true" />;
}

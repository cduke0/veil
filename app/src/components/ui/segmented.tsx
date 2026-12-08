import { useId, useRef, type KeyboardEvent, type ReactNode } from "react";
import { motion } from "motion/react";
import { cn } from "@/lib/cn";
import { spring } from "@/lib/motion";

export interface SegmentOption<T extends string> {
  value: T;
  label: ReactNode;
  /** Accessible name if label is just an icon. */
  ariaLabel?: string;
  disabled?: boolean;
}

/**
 * A radio group that looks like a segmented control. The selected pill
 * slides between options (shared layout). Arrow keys move the selection.
 */
export function Segmented<T extends string>({
  value,
  options,
  onChange,
  label,
  size = "md",
  className,
  stretch,
}: {
  value: T;
  options: SegmentOption<T>[];
  onChange: (value: T) => void;
  label: string;
  size?: "sm" | "md";
  className?: string;
  stretch?: boolean;
}) {
  const id = useId();
  const refs = useRef<(HTMLButtonElement | null)[]>([]);
  // One tab stop: the selected option, or the first enabled one when the
  // selected one is disabled or missing (so the group is never unreachable).
  const selectedIndex = options.findIndex((o) => o.value === value && !o.disabled);
  const tabStop = selectedIndex >= 0 ? selectedIndex : options.findIndex((o) => !o.disabled);

  const onKey = (e: KeyboardEvent, index: number) => {
    const enabled = options.map((o, i) => (o.disabled ? -1 : i)).filter((i) => i >= 0);
    const dir = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    const pos = enabled.indexOf(index);
    let next: number | undefined;
    if (e.key === "Home") next = enabled[0];
    else if (e.key === "End") next = enabled.at(-1);
    else if (dir) next = enabled[(pos + dir + enabled.length) % enabled.length];
    else return;
    e.preventDefault();
    if (next === undefined) return;
    const option = options[next];
    if (!option) return;
    onChange(option.value);
    refs.current[next]?.focus();
  };

  return (
    <div
      role="radiogroup"
      aria-label={label}
      className={cn(
        "relative inline-flex rounded-[9px] border border-line bg-surface-2 p-[3px]",
        stretch && "flex w-full",
        className,
      )}
    >
      {options.map((o, i) => {
        const selected = o.value === value;
        return (
          <button
            key={o.value}
            ref={(el) => {
              refs.current[i] = el;
            }}
            type="button"
            role="radio"
            aria-checked={selected}
            aria-label={o.ariaLabel}
            disabled={o.disabled}
            tabIndex={i === tabStop ? 0 : -1}
            onClick={() => onChange(o.value)}
            onKeyDown={(e) => onKey(e, i)}
            className={cn(
              "relative isolate inline-flex items-center justify-center gap-1.5 whitespace-nowrap rounded-md font-medium",
              "transition-colors duration-150 disabled:opacity-40 [&_svg]:size-3.5",
              size === "sm" ? "h-6 px-2.5 text-xs" : "h-7 px-3 text-sm",
              stretch && "flex-1",
              selected ? "text-fg" : "text-fg-2 hover:text-fg",
            )}
          >
            {selected && (
              <motion.span
                layoutId={`seg-${id}`}
                transition={spring.snappy}
                className="absolute inset-0 -z-10 rounded-md border border-line bg-solid-2 shadow-button light:bg-solid"
              />
            )}
            {o.label}
          </button>
        );
      })}
    </div>
  );
}

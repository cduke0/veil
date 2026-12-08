import { motion } from "motion/react";
import { cn } from "@/lib/cn";
import { spring } from "@/lib/motion";

export interface SwitchProps {
  checked: boolean;
  onChange: (next: boolean) => void;
  disabled?: boolean;
  /** Accessible name when there's no visible <label htmlFor>. */
  label?: string;
  id?: string;
  "aria-describedby"?: string;
  size?: "md" | "sm";
}

/**
 * Toggle switch. The thumb springs across and stretches a little while
 * pressed (transform only); the track colour fades.
 */
export function Switch({ checked, onChange, disabled, label, id, size = "md", ...aria }: SwitchProps) {
  const sm = size === "sm";
  const travel = sm ? 12 : 16;
  return (
    <button
      id={id}
      type="button"
      role="switch"
      aria-checked={checked}
      aria-label={label}
      aria-describedby={aria["aria-describedby"]}
      disabled={disabled}
      onClick={() => onChange(!checked)}
      className={cn(
        "group relative inline-flex shrink-0 items-center rounded-full border transition-colors duration-200",
        sm ? "h-[18px] w-[32px]" : "h-[22px] w-[40px]",
        checked ? "border-transparent bg-accent-fill" : "border-line-strong bg-surface-3 hover:bg-surface-2",
        "disabled:opacity-45",
      )}
    >
      <motion.span
        aria-hidden="true"
        initial={false}
        animate={{ x: checked ? travel : 0 }}
        whileTap={disabled ? undefined : { scaleX: 1.18 }}
        transition={spring.snappy}
        style={{ originX: checked ? 1 : 0 }}
        className={cn(
          "block rounded-full shadow-[0_1px_2px_rgb(0_0_0/0.35)] transition-colors duration-200",
          sm ? "ml-[2px] size-3" : "ml-[3px] size-[14px]",
          checked ? "bg-white" : "bg-fg-2",
        )}
      />
    </button>
  );
}

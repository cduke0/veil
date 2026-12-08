import { useEffect } from "react";
import { AnimatePresence, motion, useSpring, useTransform } from "motion/react";
import { useReduceMotion } from "@/lib/appearance";
import { cn } from "@/lib/cn";
import { spring } from "@/lib/motion";

const DIGITS = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9];

function DigitColumn({ digit }: { digit: number }) {
  return (
    <span className="relative inline-block h-[1em] overflow-clip leading-none" aria-hidden="true">
      <motion.span
        className="flex flex-col leading-none"
        initial={false}
        animate={{ y: `${-digit}em` }}
        transition={spring.ticker}
      >
        {DIGITS.map((d) => (
          <span key={d} className="block h-[1em]">
            {d}
          </span>
        ))}
      </motion.span>
    </span>
  );
}

/**
 * A counter whose digits roll like an odometer (transform only). New leading
 * digits slide in; under reduced motion the digits just snap.
 */
export function RollingNumber({ value, className }: { value: number; className?: string }) {
  const n = Math.max(0, Math.round(value));
  const digits = String(n).split("").map(Number);
  return (
    <span className={cn("tabular inline-flex items-baseline leading-none", className)}>
      <span className="sr-only">{n}</span>
      <AnimatePresence initial={false} mode="popLayout">
        {digits.map((d, i) => {
          // Key from the right so existing digits keep their column.
          const place = digits.length - i;
          return (
            <motion.span
              key={place}
              layout="position"
              initial={{ opacity: 0, y: "0.35em" }}
              animate={{ opacity: 1, y: 0 }}
              exit={{ opacity: 0, y: "-0.35em" }}
              transition={spring.ticker}
              className="inline-block"
            >
              <DigitColumn digit={d} />
            </motion.span>
          );
        })}
      </AnimatePresence>
    </span>
  );
}

/** A number that springs to its new value. For fps, ms, counts in chips. */
export function SpringNumber({
  value,
  decimals = 0,
  suffix = "",
  className,
}: {
  value: number;
  decimals?: number;
  suffix?: string;
  className?: string;
}) {
  const reduce = useReduceMotion();
  const mv = useSpring(value, { stiffness: 180, damping: 28 });
  const text = useTransform(mv, (v) => `${v.toFixed(decimals)}${suffix}`);
  useEffect(() => {
    if (reduce) mv.jump(value);
    else mv.set(value);
  }, [mv, value, reduce]);
  return (
    <span className={cn("tabular", className)}>
      <span className="sr-only">
        {value.toFixed(decimals)}
        {suffix}
      </span>
      <motion.span aria-hidden="true">{text}</motion.span>
    </span>
  );
}

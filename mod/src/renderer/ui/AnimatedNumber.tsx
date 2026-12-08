// A number that counts to its new value (ease-out, ~320 ms) and pulses
// gently when it goes up. Instant when reduced motion is on.

import { useEffect, useRef, useState } from "preact/hooks";

export const COUNT_MS = 320;

export function easeOutCubic(t: number): number {
  const c = Math.min(1, Math.max(0, t));
  return 1 - (1 - c) ** 3;
}

/** Value shown at time `t` ms into a count from `from` to `to`. */
export function tweenValue(from: number, to: number, t: number, duration = COUNT_MS): number {
  if (duration <= 0) return to;
  return Math.round(from + (to - from) * easeOutCubic(t / duration));
}

export function AnimatedNumber({ value, reduced }: { value: number; reduced: boolean }) {
  const [shown, setShown] = useState(value);
  const [pulse, setPulse] = useState(0);
  const shownRef = useRef(value);
  const raf = useRef<number | null>(null);

  useEffect(() => {
    const from = shownRef.current;
    if (from === value) return;
    if (value > from) setPulse((p) => p + 1);
    if (raf.current !== null) cancelAnimationFrame(raf.current);
    if (reduced) {
      shownRef.current = value;
      setShown(value);
      return;
    }
    const start = performance.now();
    const step = (now: number) => {
      const v = tweenValue(from, value, now - start);
      shownRef.current = v;
      setShown(v);
      raf.current = v === value ? null : requestAnimationFrame(step);
    };
    raf.current = requestAnimationFrame(step);
    return () => {
      if (raf.current !== null) cancelAnimationFrame(raf.current);
    };
  }, [value, reduced]);

  return (
    <span class="veil-count" key={reduced ? "static" : `p${pulse}`} data-pulse={!reduced && pulse > 0 ? "" : undefined}>
      {shown}
    </span>
  );
}

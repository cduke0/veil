import { useRef, type KeyboardEvent } from "react";

/**
 * A radio group's keyboard (WAI-ARIA radio pattern): one tab stop, the
 * selected item or else the first; arrow keys and Home/End move the
 * selection and focus. Disabled groups don't move.
 */
export function useRoving<T>(values: readonly T[], value: T | null, onChange: (v: T) => void, disabled = false) {
  const refs = useRef<(HTMLElement | null)[]>([]);
  const onKeyDown = (e: KeyboardEvent, i: number) => {
    if (disabled) return;
    const step = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
    let next: number;
    if (e.key === "Home") next = 0;
    else if (e.key === "End") next = values.length - 1;
    else if (step) next = (i + step + values.length) % values.length;
    else return;
    e.preventDefault();
    const v = values[next];
    if (v === undefined) return;
    onChange(v);
    refs.current[next]?.focus();
  };
  const selected = value === null ? -1 : values.indexOf(value);
  return {
    ref: (i: number) => (el: HTMLElement | null) => {
      refs.current[i] = el;
    },
    tabIndex: (i: number) => (i === selected || (selected < 0 && i === 0) ? 0 : -1),
    onKeyDown,
  };
}

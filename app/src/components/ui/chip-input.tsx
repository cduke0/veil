import { useId, useRef, useState, type ClipboardEvent, type KeyboardEvent, type ReactNode } from "react";
import { AnimatePresence, motion } from "motion/react";
import { X } from "lucide-react";
import { cn } from "@/lib/cn";
import { spring } from "@/lib/motion";

export interface ChipInputProps {
  values: string[];
  /** Add raw text (may hold several entries). Return a note to show, or null. */
  onAdd: (raw: string) => string | null;
  onRemove: (value: string) => void;
  label: string;
  placeholder?: string;
  /** Blur the chips (for word lists someone could read over your shoulder). */
  masked?: boolean;
  emptyHint?: ReactNode;
  className?: string;
  /** Chip icon, e.g. a globe for sites. */
  chipIcon?: ReactNode;
  /** A comma ends an entry (default). Off for links, which can hold commas. */
  commaSeparates?: boolean;
}

/**
 * Tag-style list editor. Enter or comma adds, paste splits on commas and
 * new lines, Backspace on an empty field removes the last chip.
 */
export function ChipInput({
  values,
  onAdd,
  onRemove,
  label,
  placeholder,
  masked,
  emptyHint,
  className,
  chipIcon,
  commaSeparates = true,
}: ChipInputProps) {
  const [text, setText] = useState("");
  const [note, setNote] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const noteId = useId();

  const commit = (raw: string) => {
    if (!raw.trim()) return;
    setNote(onAdd(raw));
    setText("");
  };

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter" || (commaSeparates && e.key === ",")) {
      e.preventDefault();
      commit(text);
    } else if (e.key === "Backspace" && text === "" && values.length > 0) {
      e.preventDefault();
      const last = values.at(-1);
      if (last !== undefined) onRemove(last);
    } else if (e.key === "Escape") {
      setText("");
      setNote(null);
    }
  };

  const onPaste = (e: ClipboardEvent<HTMLInputElement>) => {
    const pasted = e.clipboardData.getData("text");
    if ((commaSeparates ? /[\n,;]/ : /\s/).test(pasted.trim())) {
      e.preventDefault();
      commit(text + pasted);
    }
  };

  return (
    <div className={className}>
      <div
        onClick={() => inputRef.current?.focus()}
        className={cn(
          "flex min-h-11 flex-wrap items-center gap-1.5 rounded-lg border border-line-strong bg-surface px-2 py-1.5",
          "transition-[border-color,box-shadow] duration-150 focus-within:border-focus focus-within:shadow-[0_0_0_3px_var(--accent-soft)]",
        )}
      >
        <AnimatePresence initial={false} mode="popLayout">
          {values.map((v) => (
            <motion.span
              key={v}
              layout
              initial={{ opacity: 0, scale: 0.85 }}
              animate={{ opacity: 1, scale: 1 }}
              exit={{ opacity: 0, scale: 0.85, transition: { duration: 0.12 } }}
              transition={spring.pop}
              className="inline-flex h-7 max-w-full items-center gap-1.5 rounded-md border border-line bg-surface-2 pl-2 pr-1 text-sm text-fg"
            >
              {chipIcon && <span className="text-fg-3 [&_svg]:size-3.5">{chipIcon}</span>}
              <span className={cn("truncate transition-[filter] duration-200", masked && "blur-[5px]")} data-selectable>
                {v}
              </span>
              <button
                type="button"
                onClick={(e) => {
                  e.stopPropagation();
                  onRemove(v);
                  // The chip goes away: keep the keyboard in the field.
                  inputRef.current?.focus();
                }}
                aria-label={`Remove ${masked ? "this entry" : v}`}
                className="grid size-5 place-items-center rounded text-fg-3 transition-colors hover:bg-surface-3 hover:text-fg"
              >
                <X className="size-3.5" aria-hidden="true" />
              </button>
            </motion.span>
          ))}
        </AnimatePresence>
        <input
          ref={inputRef}
          value={text}
          onChange={(e) => {
            setText(e.target.value);
            if (note) setNote(null);
          }}
          onKeyDown={onKeyDown}
          onPaste={onPaste}
          onBlur={() => commit(text)}
          aria-label={label}
          aria-describedby={noteId}
          placeholder={values.length === 0 ? placeholder : "Add another…"}
          spellCheck={false}
          autoComplete="off"
          className="h-7 min-w-[12ch] flex-1 bg-transparent px-1 text-base text-fg outline-none placeholder:text-fg-3"
        />
      </div>
      <div id={noteId} aria-live="polite" className="mt-1.5 min-h-[18px] px-1 text-sm">
        {note ? <span className="text-warn">{note}</span> : values.length === 0 && emptyHint ? <span className="text-fg-3">{emptyHint}</span> : null}
      </div>
    </div>
  );
}

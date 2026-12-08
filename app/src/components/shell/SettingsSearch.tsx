import { useEffect, useId, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { Search, X } from "lucide-react";
import type { PageId } from "@/engine/types";
import { cn } from "@/lib/cn";
import { NAV, useNav } from "@/lib/nav";
import { searchSettings } from "@/lib/settingsSearch";

const PAGE = new Map(NAV.flatMap((s) => s.items.map((i) => [i.id, i] as const)));
const pageLabel = (id: PageId) => PAGE.get(id)?.label ?? id;

/**
 * The sidebar's settings search. While there's a query its results replace the
 * page list; Enter or a click opens the page and flashes the setting.
 * Ctrl+F or Ctrl+K jumps here from anywhere in the app.
 */
export function SettingsSearch({ query, onQueryChange }: { query: string; onQueryChange: (q: string) => void }) {
  const { navigate } = useNav();
  const input = useRef<HTMLInputElement>(null);
  const listId = useId();
  const [active, setActive] = useState(0);
  const results = useMemo(() => searchSettings(query, pageLabel), [query]);

  useEffect(() => setActive(0), [query]);

  useEffect(() => {
    const onKey = (e: globalThis.KeyboardEvent) => {
      if ((e.ctrlKey || e.metaKey) && !e.altKey && (e.key === "f" || e.key === "k")) {
        e.preventDefault();
        input.current?.focus();
        input.current?.select();
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);

  const open = (i: number) => {
    const r = results[i];
    if (!r) return;
    onQueryChange("");
    navigate(r.page, r.anchor ?? r.label);
  };

  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    e.stopPropagation();
    if (e.key === "ArrowDown" || e.key === "ArrowUp") {
      e.preventDefault();
      if (results.length) setActive((a) => (a + (e.key === "ArrowDown" ? 1 : -1) + results.length) % results.length);
    } else if (e.key === "Enter") {
      e.preventDefault();
      open(active);
    } else if (e.key === "Escape" && query) {
      e.preventDefault();
      onQueryChange("");
    }
  };

  const optionId = (i: number) => `${listId}-${i}`;
  const showing = query.trim() !== "";

  return (
    <div className="px-3 pb-2 pt-1">
      <div className="group relative">
        <Search className="pointer-events-none absolute left-3 top-1/2 size-4 -translate-y-1/2 text-fg-3" aria-hidden="true" />
        <input
          ref={input}
          type="text"
          role="combobox"
          aria-label="Search settings"
          aria-expanded={showing}
          aria-controls={listId}
          aria-autocomplete="list"
          aria-activedescendant={showing && results.length ? optionId(active) : undefined}
          value={query}
          onChange={(e) => onQueryChange(e.target.value)}
          onKeyDown={onKeyDown}
          placeholder="Search settings"
          spellCheck={false}
          autoComplete="off"
          className="h-9 w-full rounded-md border border-line bg-surface pl-9 pr-14 text-sm text-fg placeholder:text-fg-3 transition-colors focus:border-accent focus:outline-none"
        />
        {query ? (
          <button
            type="button"
            onClick={() => {
              onQueryChange("");
              input.current?.focus();
            }}
            aria-label="Clear search"
            className="absolute right-1.5 top-1/2 grid size-6 -translate-y-1/2 place-items-center rounded text-fg-3 hover:bg-surface-2 hover:text-fg"
          >
            <X className="size-3.5" aria-hidden="true" />
          </button>
        ) : (
          <kbd className="pointer-events-none absolute right-2 top-1/2 -translate-y-1/2 rounded border border-line px-1.5 font-sans text-2xs text-fg-3 group-focus-within:opacity-0">
            Ctrl F
          </kbd>
        )}
      </div>
      {showing && (
        <ul id={listId} role="listbox" aria-label="Matching settings" className="mt-2 space-y-0.5">
          {results.length === 0 && (
            <li role="presentation" className="px-3 py-2 text-sm text-fg-3">
              No settings match.
            </li>
          )}
          {results.map((r, i) => {
            const page = PAGE.get(r.page);
            const Icon = page?.icon;
            return (
              <li
                key={`${r.page}-${r.label}`}
                id={optionId(i)}
                role="option"
                aria-selected={i === active}
                onMouseDown={(e) => e.preventDefault()}
                onMouseEnter={() => setActive(i)}
                onClick={() => open(i)}
                className={cn(
                  "flex cursor-pointer items-start gap-2.5 rounded-md px-3 py-2 transition-colors",
                  i === active ? "bg-surface-3 text-fg" : "text-fg-2",
                )}
              >
                {Icon && <Icon className={cn("mt-0.5 size-4 shrink-0", i === active ? "text-accent" : "text-fg-3")} aria-hidden="true" />}
                <span className="min-w-0">
                  <span className="block truncate text-sm font-medium">{r.label}</span>
                  <span className="block truncate text-2xs text-fg-3">{pageLabel(r.page)}</span>
                </span>
              </li>
            );
          })}
        </ul>
      )}
    </div>
  );
}

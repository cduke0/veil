import { useState, type KeyboardEvent } from "react";
import { AnimatePresence, motion } from "motion/react";
import { Siren } from "lucide-react";
import { SettingsSearch } from "@/components/shell/SettingsSearch";
import { KeyCombo } from "@/components/ui/feedback";
import { cn } from "@/lib/cn";
import { hotkeyParts } from "@/lib/hotkeys";
import { NAV, useNav } from "@/lib/nav";
import { spring } from "@/lib/motion";
import { isActive } from "@/store/derive";
import { useStore, useVeil } from "@/store/react";

/** Panic stays one click away on every page while a session runs. */
function PanicDock() {
  const store = useStore();
  const status = useVeil((s) => s.status);
  const panicKey = useVeil((s) => s.config?.hotkeys.panic ?? "");
  const active = isActive(status);
  const on = status.panic;

  return (
    <AnimatePresence initial={false}>
      {active && (
        <motion.div
          initial={{ opacity: 0, y: 12 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0, y: 12, transition: { duration: 0.12 } }}
          transition={spring.page}
          className="px-3 pb-3"
        >
          <button
            type="button"
            onClick={() => void store.run("control.panic", { on: !on }, "Couldn't change panic")}
            aria-pressed={on}
            className={cn(
              "flex w-full items-center gap-2.5 rounded-lg border px-3 py-2.5 text-left transition-[background-color,border-color,color,transform] duration-100 active:scale-[0.98]",
              on
                ? "border-transparent bg-danger-fill text-white hover:bg-danger-fill-hover"
                : "border-danger/35 bg-danger-soft text-danger hover:border-danger/60",
            )}
          >
            <Siren className="size-4 shrink-0" aria-hidden="true" />
            <span className="flex-1 text-sm font-semibold">{on ? "End panic" : "Panic"}</span>
            {!on && <KeyCombo parts={hotkeyParts(panicKey)} size="sm" className="opacity-80" />}
          </button>
        </motion.div>
      )}
    </AnimatePresence>
  );
}

function EngineFooter() {
  const connection = useVeil((s) => s.connection);
  const label =
    connection.state === "connected"
      ? `Engine ${connection.engineVersion ?? ""}`.trim()
      : connection.state === "connecting"
        ? "Connecting…"
        : connection.state === "off"
          ? "Veil is off"
          : "Engine offline";
  const dot = connection.state === "connected" ? "bg-ok" : connection.state === "connecting" ? "bg-fg-3" : "bg-warn";
  return (
    <div className="flex items-center gap-2 px-5 pb-4 text-xs text-fg-3" role="status">
      <span className={cn("size-1.5 rounded-full", dot)} aria-hidden="true" />
      {label}
    </div>
  );
}

/** Up/Down (and Home/End) move between pages' buttons, on top of Tab. */
function onNavKey(e: KeyboardEvent<HTMLElement>) {
  const keys = ["ArrowDown", "ArrowUp", "Home", "End"];
  if (!keys.includes(e.key)) return;
  const items = [...e.currentTarget.querySelectorAll<HTMLButtonElement>("button[data-nav-item]")];
  const i = items.indexOf(document.activeElement as HTMLButtonElement);
  if (i < 0) return;
  e.preventDefault();
  const next = e.key === "Home" ? 0 : e.key === "End" ? items.length - 1 : (i + (e.key === "ArrowDown" ? 1 : -1) + items.length) % items.length;
  items[next]?.focus();
}

export function Sidebar() {
  const { page, navigate } = useNav();
  const [query, setQuery] = useState("");
  return (
    <nav aria-label="Main" className="flex w-[232px] shrink-0 flex-col" onKeyDown={onNavKey}>
      <SettingsSearch query={query} onQueryChange={setQuery} />
      <div className={cn("flex-1 overflow-y-auto px-3 pb-3 pt-1", query.trim() && "hidden")}>
        {NAV.map((section, si) => (
          <div key={section.title ?? si} className={si > 0 ? "mt-5" : undefined}>
            {section.title && (
              <div id={`nav-${si}`} className="mb-1 px-3 text-2xs font-semibold uppercase tracking-[0.08em] text-fg-3">
                {section.title}
              </div>
            )}
            <ul className="space-y-0.5" aria-labelledby={section.title ? `nav-${si}` : undefined}>
              {section.items.map((item) => {
                const active = item.id === page;
                const Icon = item.icon;
                return (
                  <li key={item.id}>
                    <button
                      type="button"
                      data-nav-item
                      onClick={() => navigate(item.id)}
                      aria-current={active ? "page" : undefined}
                      className={cn(
                        "group relative flex h-9 w-full items-center gap-3 rounded-md px-3 text-base transition-colors duration-150",
                        active ? "text-fg" : "text-fg-2 hover:bg-surface-2 hover:text-fg",
                      )}
                    >
                      {active && (
                        <motion.span
                          layoutId="nav-active"
                          transition={spring.snappy}
                          className="absolute inset-0 rounded-md bg-surface-3"
                        >
                          <span className="absolute left-0 top-1/2 h-4 w-[3px] -translate-y-1/2 rounded-full bg-accent" />
                        </motion.span>
                      )}
                      <Icon
                        className={cn("relative size-[18px] transition-colors", active ? "text-accent" : "text-fg-3 group-hover:text-fg-2")}
                        aria-hidden="true"
                      />
                      <span className="relative font-medium">{item.label}</span>
                    </button>
                  </li>
                );
              })}
            </ul>
          </div>
        ))}
      </div>
      <PanicDock />
      <EngineFooter />
    </nav>
  );
}

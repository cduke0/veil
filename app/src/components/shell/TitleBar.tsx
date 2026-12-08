import { useEffect, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { LogoMark } from "@/components/VeilMark";
import { useReduceMotion } from "@/lib/appearance";
import { cn } from "@/lib/cn";
import { useNav } from "@/lib/nav";
import { spring } from "@/lib/motion";
import { heroState, type Tone } from "@/store/derive";
import { useHost, useVeil } from "@/store/react";
import { LockButton } from "./LockButton";
import { MockMenu } from "./MockMenu";

const PILL: Record<Tone, string> = {
  neutral: "text-fg-2 bg-surface-2 border-line",
  active: "text-accent bg-accent-soft border-transparent",
  warn: "text-warn bg-warn-soft border-transparent",
  danger: "text-white bg-danger-fill border-transparent",
};

const DOT: Record<Tone, string> = {
  neutral: "bg-fg-3",
  active: "bg-accent",
  warn: "bg-warn",
  danger: "bg-white",
};

/** Live status pill: always visible, click to go home. */
function StatusPill({ hideNav }: { hideNav?: boolean }) {
  const { navigate } = useNav();
  const connection = useVeil((s) => s.connection);
  const status = useVeil((s) => s.status);
  const health = useVeil((s) => s.health);
  const config = useVeil((s) => s.config);
  const reduce = useReduceMotion();
  const hero = heroState(connection, status, health, config);
  const live = hero.tone === "active" || hero.tone === "danger";
  const count = status.hiddenCount;

  return (
    <motion.button
      type="button"
      layout
      transition={spring.snappy}
      onClick={() => !hideNav && navigate("home")}
      aria-label={`Status: ${hero.short}${live ? `, ${count} hidden` : ""}. Open Home.`}
      className={cn(
        "inline-flex h-7 items-center gap-2 rounded-full border px-3 text-xs font-semibold transition-colors duration-150",
        PILL[hero.tone],
      )}
    >
      <span className="relative grid size-2 place-items-center">
        {live && !reduce && (
          <motion.span
            className={cn("absolute inset-0 rounded-full", DOT[hero.tone])}
            animate={{ scale: [1, 2.6], opacity: [0.6, 0] }}
            transition={{ duration: hero.tone === "danger" ? 0.9 : 2, repeat: Infinity, ease: "easeOut" }}
          />
        )}
        <span className={cn("relative size-2 rounded-full", DOT[hero.tone])} />
      </span>
      <AnimatePresence mode="popLayout" initial={false}>
        <motion.span
          key={hero.short}
          initial={{ opacity: 0, y: 6 }}
          animate={{ opacity: 1, y: 0 }}
          exit={{ opacity: 0, y: -6 }}
          transition={{ duration: 0.16 }}
        >
          {hero.short}
        </motion.span>
      </AnimatePresence>
      {live && hero.kind !== "panic" && (
        <span className="tabular font-medium opacity-80">
          · {count} hidden
        </span>
      )}
    </motion.button>
  );
}

function WindowButton({ label, onClick, children, close }: { label: string; onClick: () => void; children: React.ReactNode; close?: boolean }) {
  return (
    <button
      type="button"
      aria-label={label}
      title={label}
      onClick={onClick}
      className={cn(
        "grid h-full w-[46px] place-items-center text-fg-2 transition-colors duration-100",
        close ? "hover:bg-[#c42b1c] hover:text-white active:bg-[#b22a1b]" : "hover:bg-surface-2 hover:text-fg active:bg-surface-3",
      )}
    >
      {children}
    </button>
  );
}

/**
 * Custom title bar: drag region, live status, and Windows-style caption
 * buttons. Double-clicking the empty area maximises (Tauri handles it).
 */
export function TitleBar({ minimal = false }: { minimal?: boolean }) {
  const host = useHost();
  const win = host.window;
  const [maximized, setMaximized] = useState(false);

  useEffect(() => {
    if (!win) return;
    const update = () => void win.isMaximized().then(setMaximized).catch(() => {});
    update();
    return win.onResized(update);
  }, [win]);

  return (
    <div data-tauri-drag-region className="relative z-30 flex h-10 shrink-0 items-center">
      <div data-tauri-drag-region className="flex h-full items-center gap-2.5 pl-4 pr-3">
        <LogoMark size={16} />
        <span data-tauri-drag-region className="text-xs font-semibold tracking-wide text-fg-2">
          Veil
        </span>
      </div>
      <div data-tauri-drag-region className="flex h-full flex-1 items-center justify-center">
        {!minimal && <StatusPill />}
      </div>
      <div className="flex h-full items-center">
        {host.kind === "mock" && <MockMenu />}
        {!minimal && <LockButton />}
        {win && (
          <>
            <WindowButton label="Minimise" onClick={win.minimize}>
              <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                <path d="M0 5.5h10" stroke="currentColor" strokeWidth="1" />
              </svg>
            </WindowButton>
            <WindowButton label={maximized ? "Restore" : "Maximise"} onClick={win.toggleMaximize}>
              {maximized ? (
                <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                  <path d="M2.5 2.5V1a.5.5 0 0 1 .5-.5h6a.5.5 0 0 1 .5.5v6a.5.5 0 0 1-.5.5H7.5" fill="none" stroke="currentColor" />
                  <rect x="0.5" y="2.5" width="7" height="7" rx="0.5" fill="none" stroke="currentColor" />
                </svg>
              ) : (
                <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                  <rect x="0.5" y="0.5" width="9" height="9" rx="1" fill="none" stroke="currentColor" />
                </svg>
              )}
            </WindowButton>
            <WindowButton label="Close" onClick={win.close} close>
              <svg width="10" height="10" viewBox="0 0 10 10" aria-hidden="true">
                <path d="M0.5 0.5l9 9M9.5 0.5l-9 9" stroke="currentColor" strokeWidth="1" />
              </svg>
            </WindowButton>
          </>
        )}
      </div>
    </div>
  );
}

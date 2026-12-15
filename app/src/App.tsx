import { useCallback, useEffect, useMemo, useRef, useState, type ComponentType } from "react";
import { AnimatePresence, motion } from "motion/react";
import { ShieldOff, Siren } from "lucide-react";
import { NotSurePrompt } from "@/components/NotSurePrompt";
import { PinPrompt } from "@/components/PinPrompt";
import { TurnOffDialog } from "@/components/TurnOffDialog";
import { UpdateDialogs } from "@/components/UpdateDialogs";
import { Announcer } from "@/components/shell/Announcer";
import { Sidebar } from "@/components/shell/Sidebar";
import { TitleBar } from "@/components/shell/TitleBar";
import { Toasts } from "@/components/shell/Toasts";
import type { PageId } from "@/engine/types";
import { focusIsLost, MAIN_ID } from "@/lib/focus";
import { formatRemaining } from "@/lib/live";
import { useReduceMotion } from "@/lib/appearance";
import { NavContext, type Nav } from "@/lib/nav";
import { revealSetting } from "@/lib/settingsSearch";
import { spring } from "@/lib/motion";
import { Appearance } from "@/pages/Appearance";
import { Browsers } from "@/pages/Browsers";
import { General } from "@/pages/General";
import { Highlights } from "@/pages/Highlights";
import { Home } from "@/pages/Home";
import { Hotkeys } from "@/pages/Hotkeys";
import { Integrations } from "@/pages/Integrations";
import { Performance } from "@/pages/Performance";
import { Privacy } from "@/pages/Privacy";
import { Protection } from "@/pages/Protection";
import { Reports } from "@/pages/Reports";
import { Rules } from "@/pages/Rules";
import { Safety } from "@/pages/Safety";
import { Vault } from "@/pages/Vault";
import { Security } from "@/pages/Security";
import { Welcome } from "@/pages/welcome/Welcome";
import { protectionOffMs } from "@/store/derive";
import { useHost, useStore, useVeil } from "@/store/react";

const PAGES: Record<PageId, ComponentType> = {
  home: Home,
  reports: Reports,
  protection: Protection,
  rules: Rules,
  vault: Vault,
  appearance: Appearance,
  highlights: Highlights,
  hotkeys: Hotkeys,
  integrations: Integrations,
  browsers: Browsers,
  privacy: Privacy,
  general: General,
  security: Security,
  safety: Safety,
  performance: Performance,
};

/** Red edge around the whole window while panic is on: impossible to miss. */
function PanicFrame() {
  const panic = useVeil((s) => s.status.panic);
  return (
    <AnimatePresence>
      {panic && (
        <motion.div
          aria-hidden="true"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0, transition: { duration: 0.2 } }}
          transition={{ duration: 0.08 }}
          className="pointer-events-none fixed inset-0 z-40 rounded-[8px] border-2 border-danger-fill shadow-[inset_0_0_40px_var(--danger-glow)]"
        />
      )}
    </AnimatePresence>
  );
}

/**
 * Floating "Panic is on" bar over every page but Home (whose hero says it).
 * Not a live region: the Announcer says panic once, not on every page change.
 */
function PanicBar({ page }: { page: PageId }) {
  const store = useStore();
  const panic = useVeil((s) => s.status.panic) && page !== "home";
  const mode = useVeil((s) => s.config?.stream.panicMode ?? "black");
  return (
    <AnimatePresence>
      {panic && (
        <motion.div
          role="group"
          aria-label="Panic"
          initial={{ opacity: 0, y: -16, x: "-50%" }}
          animate={{ opacity: 1, y: 0, x: "-50%" }}
          exit={{ opacity: 0, y: -12, x: "-50%", transition: { duration: 0.14 } }}
          transition={{ type: "spring", stiffness: 700, damping: 40 }}
          className="absolute left-1/2 top-4 z-20 flex items-center gap-3 rounded-full bg-danger-fill py-1.5 pl-4 pr-1.5 text-white shadow-pop"
        >
          <Siren className="size-4" aria-hidden="true" />
          <span className="text-sm font-semibold">
            Panic is on · viewers see {mode === "black" ? "a black screen" : "a frozen frame"}
          </span>
          <button
            type="button"
            className="h-7 rounded-full bg-white px-3 text-sm font-semibold text-[#a3161d] transition-[transform,background-color] duration-150 hover:bg-white/90 active:scale-[0.97]"
            onClick={() => void store.run("control.panic", { on: false }, "Couldn't end panic")}
          >
            End panic
          </button>
        </motion.div>
      )}
    </AnimatePresence>
  );
}

/** Amber edge around the window while protection is off (panic's red edge wins). */
function ProtectionOffFrame() {
  const off = useVeil((s) => protectionOffMs(s.status) !== null && !s.status.panic);
  return (
    <AnimatePresence>
      {off && (
        <motion.div
          aria-hidden="true"
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0, transition: { duration: 0.2 } }}
          transition={{ duration: 0.12 }}
          className="pointer-events-none fixed inset-0 z-40 rounded-[8px] border-2 border-warn"
        />
      )}
    </AnimatePresence>
  );
}

/**
 * Floating "Protection is off" bar with the time left, over every page but
 * Home (whose hero says it). Not a live region, so the countdown doesn't talk
 * every second; the Announcer says when it starts, nears the end and ends.
 */
function ProtectionOffBar({ page }: { page: PageId }) {
  const store = useStore();
  const ms = useVeil((s) => protectionOffMs(s.status));
  const belowPanic = useVeil((s) => s.status.panic) && page !== "home";
  const show = ms !== null && page !== "home";
  return (
    <AnimatePresence>
      {show && (
        <motion.div
          role="group"
          aria-label="Protection off"
          initial={{ opacity: 0, y: -16, x: "-50%" }}
          animate={{ opacity: 1, y: 0, x: "-50%" }}
          exit={{ opacity: 0, y: -12, x: "-50%", transition: { duration: 0.14 } }}
          transition={{ type: "spring", stiffness: 700, damping: 40 }}
          className={`absolute left-1/2 z-20 flex items-center gap-3 rounded-full border border-warn/40 bg-solid py-1.5 pl-4 pr-1.5 text-fg shadow-pop ${belowPanic ? "top-16" : "top-4"}`}
        >
          <ShieldOff className="size-4 text-warn" aria-hidden="true" />
          <span className="text-sm font-semibold">
            Protection is off · back on in <span className="tabular">{formatRemaining(ms ?? 0)}</span>
          </span>
          <button
            type="button"
            className="h-7 rounded-full bg-accent-fill px-3 text-sm font-semibold text-white transition-[transform,filter] duration-150 hover:brightness-110 active:scale-[0.97]"
            onClick={() => void store.run("control.protectionOn", {}, "Couldn't turn protection back on")}
          >
            Turn back on
          </button>
        </motion.div>
      )}
    </AnimatePresence>
  );
}

/** First thing Tab reaches: jumps past the title bar and sidebar. */
function SkipLink() {
  return (
    <a
      href={`#${MAIN_ID}`}
      onClick={(e) => {
        e.preventDefault();
        const main = document.getElementById(MAIN_ID);
        const heading = main?.querySelector<HTMLElement>("h1[tabindex]");
        (heading ?? main)?.focus();
      }}
      className="fixed left-3 top-2 z-[60] -translate-y-16 rounded-md bg-solid px-3 py-2 text-sm font-semibold text-fg shadow-pop transition-transform focus-visible:translate-y-0"
    >
      Skip to content
    </a>
  );
}

/**
 * One page. When it mounts after a navigation that started inside the page
 * area (a link on Home, say) or lost focus, focus moves to its heading so
 * keyboard and screen reader users land on the new page. Navigating from the
 * sidebar leaves focus in the sidebar.
 */
function PageFrame({ moveFocus, children }: { moveFocus: React.RefObject<boolean>; children: React.ReactNode }) {
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (!moveFocus.current) return;
    moveFocus.current = false;
    const el = ref.current;
    const heading = el?.querySelector<HTMLElement>("h1[tabindex]");
    (heading ?? el)?.focus({ preventScroll: true });
  }, [moveFocus]);
  return (
    <div ref={ref} tabIndex={-1} className="mx-auto w-full max-w-[880px] px-10 pb-16 pt-8 focus:outline-none">
      {children}
    </div>
  );
}

export function App({ version }: { version: string }) {
  const host = useHost();
  const store = useStore();
  const onboarded = useVeil((s) => (s.config ? s.config.onboarded : null));
  const [page, setPage] = useState<PageId>("home");
  const [forceWelcome, setForceWelcome] = useState(false);
  const readySent = useRef(false);

  useEffect(() => {
    let alive = true;
    // Discord's locked buttons open the app to ask for the PIN (never typed in Discord).
    const unlockFromDiscord = () => {
      void store.refreshLock().then((lock) => {
        if (!lock.set) store.toast({ level: "info", title: "Veil isn't locked" });
        else void store.requestUnlock({ reason: "discord", discord: true });
      });
    };
    void host
      .launchIntent()
      .then((intent) => {
        if (!alive) return;
        if (intent.page) setPage(intent.page);
        if (intent.welcome) setForceWelcome(true);
        if (intent.unlock) unlockFromDiscord();
      })
      .catch(() => {})
      .finally(() => {
        if (!readySent.current) {
          readySent.current = true;
          // Let the first frame paint before the window appears.
          requestAnimationFrame(() => host.ready());
        }
      });
    const off = host.onNavigate((req) => {
      if (req.page) setPage(req.page);
      if (req.welcome) setForceWelcome(true);
      if (req.unlock === "tray") void store.requestUnlock({ reason: "tray", discord: false });
      else if (req.unlock) unlockFromDiscord();
    });
    return () => {
      alive = false;
      off();
    };
  }, [host, store]);

  const focusNewPage = useRef(false);
  const reduceMotion = useReduceMotion();
  const navigate = useCallback(
    (p: PageId, setting?: string) => {
      const nav = document.querySelector("nav[aria-label='Main']");
      const active = document.activeElement;
      focusNewPage.current = !setting && (focusIsLost() || !nav?.contains(active));
      setPage(p);
      if (setting) revealSetting(setting, reduceMotion);
    },
    [reduceMotion],
  );
  const nav = useMemo<Nav>(() => ({ page, navigate, openWelcome: () => setForceWelcome(true) }), [page, navigate]);

  const showWelcome = forceWelcome || onboarded === false;
  const finishWelcome = () => {
    setForceWelcome(false);
    setPage("home");
    store.updateConfig((c) => {
      c.onboarded = true;
    });
  };

  const Page = PAGES[page];

  return (
    <NavContext.Provider value={nav}>
      <div className="flex h-full flex-col">
        <SkipLink />
        <TitleBar minimal={showWelcome} />
        <AnimatePresence mode="wait" initial={false}>
          {showWelcome ? (
            <motion.div
              key="welcome"
              className="min-h-0 flex-1"
              initial={{ opacity: 0 }}
              animate={{ opacity: 1 }}
              exit={{ opacity: 0, scale: 0.985, transition: { duration: 0.18 } }}
            >
              <Welcome onDone={finishWelcome} />
            </motion.div>
          ) : (
            <motion.div
              key="shell"
              className="flex min-h-0 flex-1"
              initial={{ opacity: 0, scale: 1.01 }}
              animate={{ opacity: 1, scale: 1 }}
              transition={spring.page}
            >
              <Sidebar />
              <main
                id={MAIN_ID}
                tabIndex={-1}
                className="relative min-w-0 flex-1 overflow-clip rounded-tl-xl border-l border-t border-layer-line bg-layer focus:outline-none"
              >
                <PanicBar page={page} />
                <ProtectionOffBar page={page} />
                <AnimatePresence mode="wait" initial={false}>
                  <motion.div
                    key={page}
                    className="absolute inset-0 overflow-y-auto"
                    initial={{ opacity: 0, y: 10 }}
                    animate={{ opacity: 1, y: 0 }}
                    exit={{ opacity: 0, y: -4, transition: { duration: 0.1 } }}
                    transition={spring.page}
                  >
                    <PageFrame moveFocus={focusNewPage}>
                      <Page />
                    </PageFrame>
                  </motion.div>
                </AnimatePresence>
              </main>
            </motion.div>
          )}
        </AnimatePresence>
        <PanicFrame />
        <ProtectionOffFrame />
        {!showWelcome && <NotSurePrompt />}
        {!showWelcome && onboarded !== null && <UpdateDialogs version={version} />}
        <TurnOffDialog />
        <PinPrompt />
        <Toasts raised={showWelcome} />
        <Announcer />
        <span className="sr-only">Veil {version}</span>
      </div>
    </NavContext.Provider>
  );
}

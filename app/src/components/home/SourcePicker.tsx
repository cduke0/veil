import { useEffect, useMemo, useState, type KeyboardEvent, type ReactNode } from "react";
import { motion } from "motion/react";
import { AppWindow, Check, Monitor, Search } from "lucide-react";
import type { SourceList } from "@shared/protocol";
import type { SafeStartFlow } from "@shared/safeStart";
import { Button } from "@/components/ui/button";
import { EmptyState, ErrorState, Skeleton } from "@/components/ui/feedback";
import { Dialog } from "@/components/ui/overlay";
import { startProtecting } from "@/engine/safeStart";
import { toEngineError } from "@/engine/types";
import { useReduceMotion } from "@/lib/appearance";
import { cn } from "@/lib/cn";
import { duration, ease, itemVariants, listVariants } from "@/lib/motion";
import { thumbnailWidth, useOnScreen, useSourceThumbnails, type ThumbnailState } from "@/lib/thumbnails";
import { useStore } from "@/store/react";
import { SafeStartDialog } from "./SafeStartDialog";

const LAST_SOURCE_KEY = "veil.lastSource";

/** Only the source id is remembered, never a window title. */
export function lastSourceId(): string | null {
  try {
    return localStorage.getItem(LAST_SOURCE_KEY);
  } catch {
    return null;
  }
}

function rememberSource(id: string) {
  try {
    localStorage.setItem(LAST_SOURCE_KEY, id);
  } catch {
    // fine: it's only a convenience
  }
}

type Load = { state: "loading" } | { state: "error"; message: string } | { state: "ready"; sources: SourceList };

/** A screen with no picture: the display's shape, to scale. */
function MonitorShape({ w, h }: { w: number; h: number }) {
  const ratio = w / Math.max(1, h);
  const width = 64;
  const height = Math.round(width / ratio);
  return (
    <span
      className="relative block rounded-[4px] border-2 border-current"
      style={{ width, height: Math.min(48, Math.max(28, height)) }}
      aria-hidden="true"
    >
      <span className="absolute -bottom-[7px] left-1/2 h-[5px] w-3 -translate-x-1/2 rounded-b-[2px] bg-current opacity-70" />
    </span>
  );
}

/** The app's first letter on a tile, standing in for its icon. */
function AppGlyph({ exe, large = false }: { exe: string; large?: boolean }) {
  return (
    <span
      aria-hidden="true"
      className={cn(
        "grid shrink-0 place-items-center font-bold uppercase text-fg-2",
        large ? "size-11 rounded-lg bg-surface-2 text-lg" : "size-5 rounded-[5px] bg-surface-3 text-2xs",
      )}
    >
      {exe.charAt(0) || <AppWindow className={large ? "size-5" : "size-3"} />}
    </span>
  );
}

/**
 * Show `src` once it's decoded, so a refresh swaps pictures without a blank
 * frame. Null right away when the picture goes.
 */
function useDecoded(src: string | null): string | null {
  const [shown, setShown] = useState<string | null>(src);
  useEffect(() => {
    if (!src) {
      setShown(null);
      return;
    }
    let cancelled = false;
    const img = new Image();
    img.src = src;
    const show = () => {
      if (!cancelled) setShown(src);
    };
    if (typeof img.decode === "function") img.decode().then(show, show);
    else show();
    return () => {
      cancelled = true;
    };
  }, [src]);
  return shown;
}

/**
 * A card's picture area, always 16:9 so nothing moves when pictures arrive or
 * refresh: a skeleton until the first picture, which fades in; the icon when
 * there's none. Decorative: the card's text names the source.
 */
function Preview({ thumb, fallback, selected }: { thumb: ThumbnailState | undefined; fallback: ReactNode; selected: boolean }) {
  const reduce = useReduceMotion();
  const src = useDecoded(thumb?.image ?? null);
  return (
    <span
      className={cn(
        "relative block aspect-video overflow-hidden rounded-md border transition-colors duration-150",
        selected ? "border-accent/60 bg-surface-3" : "border-line bg-surface-3",
      )}
    >
      {thumb === undefined && <Skeleton className="absolute inset-0 rounded-none" />}
      {thumb && !thumb.image && <span className="absolute inset-0 grid place-items-center text-fg-3">{fallback}</span>}
      {src && (
        <motion.img
          src={src}
          alt=""
          draggable={false}
          className="absolute inset-0 size-full object-contain"
          initial={{ opacity: 0, scale: reduce ? 1 : 1.02 }}
          animate={{ opacity: 1, scale: 1 }}
          transition={{ duration: reduce ? duration.fast : duration.slow, ease: ease.out }}
        />
      )}
      {selected && (
        <span aria-hidden="true" className="absolute right-2 top-2 grid size-5 place-items-center rounded-full bg-accent-fill text-white shadow-sm">
          <Check className="size-3" strokeWidth={3} aria-hidden="true" />
        </span>
      )}
    </span>
  );
}

function CardSkeleton() {
  return (
    <div className="rounded-lg border border-line p-2">
      <Skeleton className="aspect-video w-full rounded-md" />
      <Skeleton className="mx-1 mt-2.5 mb-1 h-3.5 w-3/5" />
    </div>
  );
}

const card = (selected: boolean) =>
  cn(
    "flex w-full min-w-0 flex-col gap-2 rounded-lg border p-2 text-left transition-colors duration-150",
    selected ? "border-accent bg-accent-soft" : "border-line bg-surface hover:bg-surface-2",
  );

/**
 * Pick a monitor or window to protect, from live pictures of each. `sources.list`
 * titles and the pictures are shown only here, in a window that's excluded from
 * capture, and never stored.
 */
export function SourcePicker({
  open,
  onOpenChange,
  mode,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  mode: "start" | "switch";
}) {
  const store = useStore();
  const [load, setLoad] = useState<Load>({ state: "loading" });
  const [selected, setSelected] = useState<string | null>(null);
  const [query, setQuery] = useState("");
  const [starting, setStarting] = useState(false);
  /** The safe-start check found something and is asking. */
  const [safeFlow, setSafeFlow] = useState<SafeStartFlow | null>(null);

  const fetchSources = () => {
    setLoad({ state: "loading" });
    store
      .call("sources.list", {})
      .then((sources) => {
        setLoad({ state: "ready", sources });
        const all = [...sources.monitors.map((m) => m.sourceId), ...sources.windows.map((w) => w.sourceId)];
        const last = lastSourceId();
        setSelected((cur) =>
          cur && all.includes(cur)
            ? cur
            : last && all.includes(last)
              ? last
              : (sources.monitors.find((m) => m.primary)?.sourceId ?? all[0] ?? null),
        );
      })
      .catch((e) => setLoad({ state: "error", message: toEngineError(e).message }));
  };

  useEffect(() => {
    if (open) {
      setQuery("");
      fetchSources();
    }
  }, [open]);

  const windows = useMemo(() => {
    if (load.state !== "ready") return [];
    const q = query.trim().toLowerCase();
    return load.sources.windows.filter((w) => !q || w.title.toLowerCase().includes(q) || w.exe.toLowerCase().includes(q));
  }, [load, query]);

  // One radio group, one tab stop: the selected source (or the first shown).
  const shown = useMemo(
    () => (load.state === "ready" ? [...load.sources.monitors.map((m) => m.sourceId), ...windows.map((w) => w.sourceId)] : []),
    [load, windows],
  );
  const tabStop = selected && shown.includes(selected) ? selected : shown[0];

  // Live pictures of the cards on screen, every 2 s while the picker is open.
  const { track, onScreen } = useOnScreen();
  const visible = useMemo(() => (onScreen ? shown.filter((id) => onScreen.has(id)) : shown), [shown, onScreen]);
  const thumbs = useSourceThumbnails(visible, open && load.state === "ready", thumbnailWidth(window.devicePixelRatio));

  const onRadioKey = (e: KeyboardEvent<HTMLButtonElement>) => {
    const keys = ["ArrowDown", "ArrowRight", "ArrowUp", "ArrowLeft", "Home", "End"];
    if (!keys.includes(e.key)) return;
    const radios = [...(e.currentTarget.closest("[role=radiogroup]")?.querySelectorAll<HTMLButtonElement>("[role=radio]") ?? [])];
    const i = radios.indexOf(e.currentTarget);
    if (i < 0 || radios.length === 0) return;
    e.preventDefault();
    const step = e.key === "ArrowDown" || e.key === "ArrowRight" ? 1 : -1;
    const next = e.key === "Home" ? 0 : e.key === "End" ? radios.length - 1 : (i + step + radios.length) % radios.length;
    const el = radios[next];
    if (!el?.dataset.source) return;
    setSelected(el.dataset.source);
    el.focus();
  };

  const start = async () => {
    if (!selected || load.state !== "ready" || starting) return;
    const monitor = load.sources.monitors.find((m) => m.sourceId === selected);
    // Monitor names are generic ("Display 1"); window titles stay out of it.
    const req = { sourceId: selected, sourceName: monitor?.name ?? null, displayBounds: monitor?.rect ?? null };
    setStarting(true);
    let started: boolean;
    if (mode === "start") {
      // The safe-start check first: it may ask before going live.
      const outcome = await startProtecting(store, req, setSafeFlow);
      setSafeFlow(null);
      started = outcome.kind === "started";
    } else {
      const result = await store.run(
        "session.start",
        { realSourceId: req.sourceId, sourceName: req.sourceName, displayBounds: req.displayBounds, context: { kind: "standalone" } },
        "Couldn't start protecting",
      );
      started = result !== null;
    }
    setStarting(false);
    if (started) {
      rememberSource(selected);
      onOpenChange(false);
    }
  };

  const radio = (id: string) => ({
    type: "button" as const,
    role: "radio",
    "aria-checked": selected === id,
    "data-source": id,
    tabIndex: tabStop === id ? 0 : -1,
    onKeyDown: onRadioKey,
    onClick: () => setSelected(id),
    onDoubleClick: () => void start(),
  });

  return (
    <>
      <Dialog
        open={open}
        onOpenChange={onOpenChange}
        title={mode === "start" ? "What do you want to share?" : "Switch what you're sharing"}
        description="Veil protects it, then you share Veil's protected window in any app."
        className="w-[min(760px,calc(100vw-48px))]"
        footer={
          <>
            <Button variant="ghost" onClick={() => onOpenChange(false)}>
              Cancel
            </Button>
            <Button variant="primary" onClick={() => void start()} disabled={!selected} loading={starting}>
              {mode === "start" ? "Start protecting" : "Switch"}
            </Button>
          </>
        }
      >
        {load.state === "loading" && (
          <div className="space-y-3" role="status" aria-busy="true">
            <span className="sr-only">Finding your screens and windows…</span>
            <Skeleton className="h-3 w-16" />
            <div className="grid grid-cols-2 gap-3">
              <CardSkeleton />
              <CardSkeleton />
            </div>
            <Skeleton className="mt-5 h-3 w-20" />
            <Skeleton className="h-9 rounded-md" />
            <div className="grid grid-cols-3 gap-3">
              <CardSkeleton />
              <CardSkeleton />
              <CardSkeleton />
            </div>
          </div>
        )}
        {load.state === "error" && <ErrorState message={load.message} onRetry={fetchSources} />}
        {load.state === "ready" && (
          <div role="radiogroup" aria-label="Screens and windows">
            <h3 className="mb-2 text-xs font-semibold uppercase tracking-[0.08em] text-fg-3">Screens</h3>
            {load.sources.monitors.length === 0 ? (
              <p className="mb-4 text-sm text-fg-2">No screens found.</p>
            ) : (
              <motion.div variants={listVariants} initial="hidden" animate="show" className="mb-5 grid grid-cols-2 gap-3">
                {load.sources.monitors.map((m) => {
                  const sel = selected === m.sourceId;
                  return (
                    <motion.button variants={itemVariants} key={m.sourceId} ref={track(m.sourceId)} {...radio(m.sourceId)} className={card(sel)}>
                      <Preview thumb={thumbs.get(m.sourceId)} fallback={<MonitorShape w={m.rect.w} h={m.rect.h} />} selected={sel} />
                      <span className="flex min-w-0 items-baseline gap-2 px-1 pb-0.5">
                        <span className="min-w-0 flex-1 truncate text-sm font-semibold text-fg">
                          {m.name}
                          {m.primary && <span className="font-normal text-fg-2"> · Main</span>}
                        </span>
                        <span className="tabular shrink-0 text-xs text-fg-3">
                          {m.rect.w} × {m.rect.h}
                        </span>
                      </span>
                    </motion.button>
                  );
                })}
              </motion.div>
            )}

            <div className="mb-2 flex items-center justify-between gap-3">
              <h3 className="text-xs font-semibold uppercase tracking-[0.08em] text-fg-3">Windows</h3>
            </div>
            <label className="mb-3 flex h-9 items-center gap-2 rounded-md border border-line-strong bg-surface px-3 focus-within:border-focus">
              <Search className="size-4 text-fg-3" aria-hidden="true" />
              <input
                value={query}
                onChange={(e) => setQuery(e.target.value)}
                placeholder="Search windows"
                aria-label="Search windows"
                className="h-full flex-1 bg-transparent text-base text-fg outline-none placeholder:text-fg-3"
              />
            </label>
            {windows.length === 0 ? (
              <EmptyState className="py-6" title={query ? "No windows match" : "No windows to show"}>
                {query ? "Try another word." : "Open the app you want to share, then try again."}
              </EmptyState>
            ) : (
              <motion.ul variants={listVariants} initial="hidden" animate="show" className="grid grid-cols-3 gap-3">
                {windows.map((w) => {
                  const sel = selected === w.sourceId;
                  return (
                    <motion.li variants={itemVariants} key={w.sourceId} className="min-w-0">
                      <button ref={track(w.sourceId)} {...radio(w.sourceId)} className={card(sel)}>
                        <Preview thumb={thumbs.get(w.sourceId)} fallback={<AppGlyph exe={w.exe} large />} selected={sel} />
                        <span className="flex min-w-0 items-center gap-2 px-1">
                          <AppGlyph exe={w.exe} />
                          <span className="min-w-0 flex-1">
                            <span className="block truncate text-sm text-fg" data-selectable>
                              {w.title}
                            </span>
                            <span className="block truncate text-2xs text-fg-3">{w.exe}</span>
                          </span>
                        </span>
                      </button>
                    </motion.li>
                  );
                })}
              </motion.ul>
            )}
          </div>
        )}
        <p className="mt-4 flex items-center gap-2 text-xs text-fg-3">
          <Monitor className="size-3.5" aria-hidden="true" />
          Sharing a whole screen protects everything on it, including new windows.
        </p>
      </Dialog>
      {/* Outside the picker, so it shows even if the picker was closed while checking. */}
      <SafeStartDialog flow={safeFlow} />
    </>
  );
}

// Live pictures for the source picker. The backend makes them on request
// (`source_thumbnails`); this asks every 2 s for the cards on screen, only
// while the picker is open and the app is visible, and forgets them all when
// it closes. Pictures stay in memory: never stored, logged or sent anywhere.

import { useCallback, useEffect, useRef, useState } from "react";
import { toEngineError, type SourceThumbnail } from "@/engine/types";
import { useHost } from "@/store/react";

/** How often the pictures refresh while the picker is open. */
export const THUMBNAIL_REFRESH_MS = 2000;
/** How soon cards that just came into view are asked for. */
const NEW_CARDS_MS = 80;
/** Closed for this long (past any closing animation): the pictures are dropped. */
const FORGET_MS = 300;

/** One source's picture: `image` null means it has none (show its icon). */
export interface ThumbnailState {
  image: string | null;
  /** When it was last refreshed (ms). */
  at: number;
}

export type Thumbnails = ReadonlyMap<string, ThumbnailState>;

const NONE: Thumbnails = new Map();

/** Picture width in device pixels for cards about 340 CSS px wide, within what the backend makes. */
export function thumbnailWidth(devicePixelRatio: number): number {
  const dpr = Number.isFinite(devicePixelRatio) && devicePixelRatio > 0 ? devicePixelRatio : 1;
  return Math.min(448, Math.max(320, Math.round(352 * dpr)));
}

/**
 * The order to ask in: never-pictured first, then the stalest, otherwise as
 * shown. The backend stops after a time budget, so everyone gets a turn.
 */
export function thumbnailOrder(ids: readonly string[], have: Thumbnails): string[] {
  return ids
    .map((id, i) => ({ id, i, at: have.get(id)?.at ?? -Infinity }))
    .sort((a, b) => a.at - b.at || a.i - b.i)
    .map((x) => x.id);
}

/**
 * Fold an answer in. Ids missing from it weren't reached in time and keep
 * their picture. Returns `prev` itself when nothing changed.
 */
export function mergeThumbnails(prev: Thumbnails, answer: readonly SourceThumbnail[], now: number): Thumbnails {
  if (answer.length === 0) return prev;
  const next = new Map(prev);
  for (const t of answer) next.set(t.id, { image: t.image, at: now });
  return next;
}

/**
 * A call failed: cards still waiting for their first picture show their
 * icon instead of a skeleton forever; the rest keep what they have.
 */
export function failThumbnails(prev: Thumbnails, ids: readonly string[], now: number): Thumbnails {
  const waiting = ids.filter((id) => !prev.has(id));
  if (waiting.length === 0) return prev;
  const next = new Map(prev);
  for (const id of waiting) next.set(id, { image: null, at: now });
  return next;
}

const pageVisible = () => typeof document === "undefined" || document.visibilityState !== "hidden";

/**
 * Pictures of `ids`, refreshed every 2 s while `active` and the app is
 * visible. Inactive drops them. A card with no entry yet is still loading.
 */
export function useSourceThumbnails(ids: readonly string[], active: boolean, maxWidth: number): Thumbnails {
  const host = useHost();
  const [thumbs, setThumbs] = useState<Thumbnails>(NONE);
  const latest = useRef<Thumbnails>(NONE);
  const wanted = useRef<readonly string[]>(ids);
  const width = useRef(maxWidth);
  const kick = useRef<() => void>(() => {});
  wanted.current = ids;
  width.current = maxWidth;

  const set = useCallback((next: Thumbnails) => {
    if (next === latest.current) return;
    latest.current = next;
    setThumbs(next);
  }, []);

  useEffect(() => {
    if (!active) {
      // Forget them once the picker's closing animation is over.
      const t = setTimeout(() => set(NONE), FORGET_MS);
      return () => clearTimeout(t);
    }
    let stopped = false;
    let busy = false;
    let again = false;
    let timer: ReturnType<typeof setTimeout> | undefined;

    const schedule = (ms: number) => {
      clearTimeout(timer);
      timer = setTimeout(() => void tick(), ms);
    };
    const tick = async () => {
      timer = undefined;
      // Hidden: wait for visibilitychange.
      if (stopped || busy || !pageVisible()) return;
      const ask = thumbnailOrder(wanted.current, latest.current);
      if (ask.length > 0) {
        busy = true;
        again = false;
        try {
          const answer = await host.sourceThumbnails(ask, width.current);
          if (!stopped) set(mergeThumbnails(latest.current, answer, Date.now()));
        } catch (e) {
          if (stopped) return;
          const code = toEngineError(e).code;
          // Still busy with the last one: try again next time.
          if (code !== "busy") set(failThumbnails(latest.current, ask, Date.now()));
          // No pictures on this system: icons it is, no more asking.
          if (code === "unsupported") return;
        } finally {
          busy = false;
        }
      }
      if (!stopped) schedule(again ? NEW_CARDS_MS : THUMBNAIL_REFRESH_MS);
    };

    const onVisibility = () => {
      if (!pageVisible()) {
        clearTimeout(timer);
        timer = undefined;
      } else if (timer === undefined && !busy) {
        schedule(0);
      }
    };
    kick.current = () => {
      if (stopped) return;
      if (busy) again = true;
      else if (pageVisible()) schedule(NEW_CARDS_MS);
    };
    document.addEventListener("visibilitychange", onVisibility);
    schedule(0);
    return () => {
      stopped = true;
      clearTimeout(timer);
      document.removeEventListener("visibilitychange", onVisibility);
      kick.current = () => {};
    };
  }, [active, host, set]);

  // Cards that just came into view (scrolling, searching) are asked for now,
  // not at the next refresh.
  const key = ids.join("\n");
  useEffect(() => {
    if (active && wanted.current.some((id) => !latest.current.has(id))) kick.current();
  }, [key, active]);

  return thumbs;
}

/**
 * Which tracked elements are on screen (or nearly), by id. Clipping by the
 * dialog's scroll area counts. Null where IntersectionObserver is missing:
 * treat everything as on screen.
 */
export function useOnScreen(): { track: (id: string) => (el: Element | null) => void; onScreen: ReadonlySet<string> | null } {
  const supported = typeof IntersectionObserver !== "undefined";
  const [seen, setSeen] = useState<ReadonlySet<string>>(() => new Set());
  const observer = useRef<IntersectionObserver | null>(null);
  const ids = useRef(new Map<Element, string>());
  const refs = useRef(new Map<string, (el: Element | null) => void>());

  const io = () => {
    if (!supported) return null;
    observer.current ??= new IntersectionObserver(
      (entries) =>
        setSeen((prev) => {
          let next: Set<string> | null = null;
          for (const e of entries) {
            const id = ids.current.get(e.target);
            if (id === undefined || e.isIntersecting === prev.has(id)) continue;
            next ??= new Set(prev);
            if (e.isIntersecting) next.add(id);
            else next.delete(id);
          }
          return next ?? prev;
        }),
      { rootMargin: "160px 0px" },
    );
    return observer.current;
  };

  const track = (id: string) => {
    let cb = refs.current.get(id);
    if (!cb) {
      let el: Element | null = null;
      cb = (next) => {
        if (el) {
          io()?.unobserve(el);
          ids.current.delete(el);
        }
        el = next;
        if (next) {
          ids.current.set(next, id);
          io()?.observe(next);
        } else {
          setSeen((prev) => {
            if (!prev.has(id)) return prev;
            const out = new Set(prev);
            out.delete(id);
            return out;
          });
        }
      };
      refs.current.set(id, cb);
    }
    return cb;
  };

  return { track, onScreen: supported ? seen : null };
}

// A box whose `[data-hide="<category>"]` children get highlighted exactly
// like Veil's on-screen overlay draws them: the same paint ops
// (lib/overlayStyle.ts mirrors veil-capture), drawn on a canvas at device
// pixels with the device pixel ratio as the scale, so thickness rounding and
// label sizes match the real overlay on a monitor at that scale.

import { useCallback, useEffect, useLayoutEffect, useRef, type ReactNode } from "react";
import type { Category } from "@shared/config";
import { cn } from "@/lib/cn";
import { AppearTracker, buildOps, drawOps, type OverlayLook, type PaintItem, type PaintOp, type Rect } from "@/lib/overlayStyle";

/** Elements to highlight, in device pixels relative to the canvas. */
function measure(box: HTMLElement, canvas: HTMLElement, dpr: number): { rect: Rect; category: Category }[] {
  const origin = canvas.getBoundingClientRect();
  const out: { rect: Rect; category: Category }[] = [];
  for (const el of box.querySelectorAll<HTMLElement>("[data-hide]")) {
    const r = el.getBoundingClientRect();
    if (r.width <= 0 || r.height <= 0) continue;
    const x = Math.round((r.left - origin.left) * dpr);
    const y = Math.round((r.top - origin.top) * dpr);
    out.push({
      rect: { x, y, w: Math.round((r.right - origin.left) * dpr) - x, h: Math.round((r.bottom - origin.top) * dpr) - y },
      category: el.dataset.hide as Category,
    });
  }
  return out;
}

export function OverlayStage({
  look,
  children,
  className,
  animate = true,
  live = false,
  replay = 0,
}: {
  look: OverlayLook;
  children: ReactNode;
  className?: string;
  /** Run entrance animations for things that appear (off: draw them settled). */
  animate?: boolean;
  /** Redraw every frame (content is moving). */
  live?: boolean;
  /** Bump to forget what's been seen, so everything animates in again. */
  replay?: number;
}) {
  const box = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const tracker = useRef(new AppearTracker());
  const ops = useRef<PaintOp[]>([]);
  const frame = useRef(0);
  const state = useRef({ look, animate, live });
  state.current = { look, animate, live };

  const draw = useCallback((): number | null => {
    const b = box.current;
    const c = canvas.current;
    if (!b || !c) return null;
    const dpr = typeof window === "undefined" ? 1 : window.devicePixelRatio || 1;
    const w = Math.max(1, Math.round(c.clientWidth * dpr));
    const h = Math.max(1, Math.round(c.clientHeight * dpr));
    if (c.width !== w || c.height !== h) {
      c.width = w;
      c.height = h;
    }
    const ctx = c.getContext("2d");
    if (!ctx) return null;
    const now = performance.now();
    const found = measure(b, c, dpr);
    const items: PaintItem[] = state.current.animate
      ? tracker.current.update(found, now).map((t) => ({ ...t }))
      : found.map((f) => ({ ...f, bornMs: -1e9 }));
    const bounds = { left: 0, top: 0, right: w, bottom: h };
    const { until } = buildOps(state.current.look, items, bounds, dpr, now, ops.current);
    ctx.setTransform(1, 0, 0, 1, 0, 0);
    ctx.clearRect(0, 0, w, h);
    drawOps(ctx, ops.current, bounds);
    return until;
  }, []);

  const kick = useCallback(() => {
    if (frame.current || typeof requestAnimationFrame === "undefined") return;
    const tick = () => {
      frame.current = 0;
      const until = draw();
      if (state.current.live || (until !== null && until > performance.now())) kick();
    };
    frame.current = requestAnimationFrame(tick);
  }, [draw]);

  // Redraw after every render: the look or the content may have changed.
  useLayoutEffect(() => {
    kick();
  });

  useEffect(() => {
    tracker.current.reset();
    kick();
  }, [replay, kick]);

  useEffect(() => {
    const b = box.current;
    if (!b || typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(() => kick());
    ro.observe(b);
    // Fonts arriving change text widths.
    void document.fonts?.ready.then(() => kick());
    return () => {
      ro.disconnect();
      if (frame.current) cancelAnimationFrame(frame.current);
      frame.current = 0;
    };
  }, [kick]);

  return (
    <div ref={box} className={cn("relative", className)}>
      {children}
      <canvas ref={canvas} aria-hidden="true" className="pointer-events-none absolute inset-0 h-full w-full" />
    </div>
  );
}

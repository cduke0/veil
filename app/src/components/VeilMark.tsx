import { useEffect, useId, useState } from "react";
import { animate, AnimatePresence, motion, useAnimate, useMotionValue, useTransform, type MotionValue } from "motion/react";
import { useReduceMotion } from "@/lib/appearance";
import { cn } from "@/lib/cn";
import { INNER_HALF, lensPath, lidsAt, OUTER_HALF, pixelShift } from "@/lib/eyeShape";
import { spring } from "@/lib/motion";
import type { Tone } from "@/store/derive";

// The Veil mark: an eye whose upper-right corner dissolves into pixels. Same
// shapes, in the same 1024-unit square, as app/src-tauri/icons/source/build_icons.py.
const BAND =
  "M64 512A473.6 473.6 0 0 1 960 512A473.6 473.6 0 0 1 64 512ZM202.4 512A345.6 345.6 0 0 1 821.6 512A345.6 345.6 0 0 1 202.4 512Z";
// Everything but the dissolving corner (grid cells with column - row >= 5).
const KEEP = "M0 0H320V64H384V128H448V192H512V256H576V320H640V384H704V448H768V512H832V576H896V640H960V704H1024V1024H0Z";
const CELL = 64;
type Cell = readonly [number, number];
const LOOSE: readonly Cell[] = [
  [8, 3], [9, 3], [9, 4], [10, 4], [11, 2], [11, 5], [12, 3], [13, 7], [13, 8], [14, 4], [14, 5], [14, 8], [15, 6],
];
/** Loose pixels drawn slightly darker. */
const SHADED_CELLS: readonly Cell[] = [[9, 3], [10, 4], [11, 5], [13, 7], [14, 4], [14, 8]];
const cellPath = ([x, y]: Cell, dy = 0) => `M${x * CELL} ${Math.round((y * CELL + dy) * 10) / 10}h${CELL}v${CELL}h-${CELL}Z`;
const CELLS = LOOSE.map((c) => cellPath(c)).join("");
const SHADED = SHADED_CELLS.map((c) => cellPath(c)).join("");
const GRADIENT = { x1: 160, y1: 96, x2: 864, y2: 928, gradientUnits: "userSpaceOnUse" } as const;
const SHADE = { fill: "#1d1470", fillOpacity: 0.14 } as const;

export type Glyph = "eye" | "pause" | "alert";

const FILLS: Record<Tone, [string, string]> = {
  neutral: ["var(--mark-idle-a)", "var(--mark-idle-b)"],
  active: ["#a598ff", "#4b3fd6"],
  warn: ["#f8c768", "#d0850a"],
  danger: ["#ff7f84", "#c02630"],
};

const GLOW: Record<Tone, string> = {
  neutral: "transparent",
  active: "var(--accent-glow)",
  warn: "rgb(245 184 77 / 0.4)",
  danger: "var(--danger-glow)",
};

/** When the lids are shut, so a new glyph is swapped in out of sight. */
const SHUT_MS = 150;

/** What sits in the middle of the eye: the pupil, or a pause or alert sign in its place. */
function Centre({ glyph }: { glyph: Glyph }) {
  return (
    <AnimatePresence initial={false} mode="popLayout">
      {glyph === "eye" && (
        <motion.circle
          key="eye"
          cx="512"
          cy="512"
          r="128"
          fill="#fff"
          initial={{ opacity: 0, scale: 0.4 }}
          animate={{ opacity: 1, scale: 1 }}
          exit={{ opacity: 0, scale: 0.4 }}
          transition={spring.pop}
          style={{ originX: "512px", originY: "512px" }}
        />
      )}
      {glyph === "pause" && (
        <motion.g
          key="pause"
          initial={{ opacity: 0, scale: 0.6 }}
          animate={{ opacity: 1, scale: 1 }}
          exit={{ opacity: 0, scale: 0.6 }}
          transition={spring.pop}
          style={{ originX: "512px", originY: "512px" }}
        >
          <rect x="384" y="384" width="64" height="256" rx="20" fill="#fff" />
          <rect x="576" y="384" width="64" height="256" rx="20" fill="#fff" />
        </motion.g>
      )}
      {glyph === "alert" && (
        <motion.g
          key="alert"
          initial={{ opacity: 0, scale: 0.6 }}
          animate={{ opacity: 1, scale: 1 }}
          exit={{ opacity: 0, scale: 0.6 }}
          transition={spring.pop}
          style={{ originX: "512px", originY: "512px" }}
        >
          <rect x="464" y="360" width="96" height="184" rx="48" fill="#fff" />
          <circle cx="512" cy="624" r="44" fill="#fff" />
        </motion.g>
      )}
    </AnimatePresence>
  );
}

/** A loose pixel's square, carried along with the lids while the eye blinks. */
function useCellPath(lid: MotionValue<number>, cell: Cell) {
  return useTransform(lid, (t) => cellPath(cell, pixelShift(cell[0] * CELL + CELL / 2, cell[1] * CELL + CELL / 2, t)));
}

function LoosePixel({ lid, cell, index, live }: { lid: MotionValue<number>; cell: Cell; index: number; live: boolean }) {
  const d = useCellPath(lid, cell);
  return (
    <motion.path
      d={d}
      fill="#fff"
      initial={false}
      animate={live ? { opacity: [1, 0.3, 1] } : { opacity: 1 }}
      transition={live ? { duration: 2.4 + (index % 3) * 0.6, repeat: Infinity, ease: "easeInOut", delay: (index * 0.37) % 2.2 } : { duration: 0.3 }}
    />
  );
}

function PixelShade({ lid, cell }: { lid: MotionValue<number>; cell: Cell }) {
  const d = useCellPath(lid, cell);
  return <motion.path d={d} {...SHADE} />;
}

/**
 * The status mark. Tone sets the colour, glyph what's in the middle. A change
 * of state blinks the eye: the top lid comes down over the pupil, the new
 * glyph is swapped in while it's shut, and the eye opens again (panic shakes
 * it instead). The loose pixels slowly fade in and out in every state. All of
 * the motion stops under reduced motion.
 */
export function VeilMark({ tone, glyph, size = 120, className }: { tone: Tone; glyph: Glyph; size?: number; className?: string }) {
  const uid = useId().replace(/:/g, "");
  const reduce = useReduceMotion();
  const [scope, animateScope] = useAnimate<HTMLDivElement>();
  const lid = useMotionValue(0);
  const [shown, setShown] = useState(glyph);

  const outer = useTransform(lid, (t) => {
    const l = lidsAt(t);
    return lensPath(OUTER_HALF, l.outerTop, l.outerBottom);
  });
  const inner = useTransform(lid, (t) => {
    const l = lidsAt(t);
    return lensPath(INNER_HALF, l.innerTop, l.innerBottom);
  });

  useEffect(() => {
    if (reduce || !scope.current) {
      lid.set(0);
      setShown(glyph);
      return;
    }
    if (tone === "danger") {
      setShown(glyph);
      const open = animate(lid, 0, { duration: 0.12 });
      const shake = animateScope(scope.current, { x: [0, -7, 7, -5, 5, -2, 0] }, { duration: 0.42, ease: "easeOut" });
      return () => {
        open.stop();
        shake.stop();
      };
    }
    // The lids close quickly, rest a moment, and open a little slower.
    const blink = animate(lid, [lid.get(), 1, 1, 0], { duration: 0.4, times: [0, 0.34, 0.48, 1], ease: ["easeIn", "linear", "easeOut"] });
    const swap = window.setTimeout(() => setShown(glyph), SHUT_MS);
    return () => {
      blink.stop();
      window.clearTimeout(swap);
    };
  }, [tone, glyph, reduce, lid, animateScope, scope]);

  const live = !reduce;

  return (
    <div className={cn("relative grid place-items-center", className)} style={{ width: size * 1.7, height: size * 1.7 }} aria-hidden="true">
      {/* Soft glow behind */}
      <motion.div
        className="absolute rounded-full"
        style={{ width: size * 1.3, height: size * 1.3, background: `radial-gradient(closest-side, ${GLOW[tone]}, transparent)` }}
        animate={{ opacity: tone === "neutral" ? 0 : 0.9 }}
        transition={{ duration: 0.4 }}
      />

      <div ref={scope} className="relative" style={{ width: size, height: size }}>
        <svg viewBox="0 0 1024 1024" width={size} height={size} className="overflow-visible drop-shadow-[0_10px_24px_rgb(0_0_0/0.28)]">
          <defs>
            {(Object.keys(FILLS) as Tone[]).map((t) => (
              <linearGradient key={t} id={`${uid}-${t}`} {...GRADIENT}>
                <stop offset="0" style={{ stopColor: FILLS[t][0] }} />
                <stop offset="1" style={{ stopColor: FILLS[t][1] }} />
              </linearGradient>
            ))}
            <clipPath id={`${uid}-keep`}>
              <path d={KEEP} />
            </clipPath>
            {/* The opening between the inner lids: the pupil only shows through it. */}
            <clipPath id={`${uid}-open`}>
              <motion.path d={inner} />
            </clipPath>
            <mask id={`${uid}-shape`} maskUnits="userSpaceOnUse" x="0" y="0" width="1024" height="1024">
              <g clipPath={`url(#${uid}-keep)`}>
                <motion.path d={outer} fill="#fff" />
                <motion.path d={inner} fill="#000" />
                <g clipPath={`url(#${uid}-open)`}>
                  <Centre glyph={shown} />
                </g>
              </g>
              {LOOSE.map((cell, i) => (
                <LoosePixel key={`${cell[0]}-${cell[1]}`} lid={lid} cell={cell} index={i} live={live} />
              ))}
            </mask>
          </defs>

          <g mask={`url(#${uid}-shape)`}>
            {/* Stacked fills crossfade between tones. */}
            {(Object.keys(FILLS) as Tone[]).map((t) => (
              <motion.rect
                key={t}
                width="1024"
                height="1024"
                fill={`url(#${uid}-${t})`}
                initial={false}
                animate={{ opacity: t === tone ? 1 : 0 }}
                transition={{ duration: tone === "danger" ? 0.12 : 0.35 }}
              />
            ))}
            {SHADED_CELLS.map((cell) => (
              <PixelShade key={`${cell[0]}-${cell[1]}`} lid={lid} cell={cell} />
            ))}
          </g>
        </svg>
      </div>
    </div>
  );
}

/** The flat logo for the title bar and About. */
export function LogoMark({ size = 18, className }: { size?: number; className?: string }) {
  const uid = useId().replace(/:/g, "");
  return (
    <svg viewBox="0 0 1024 1024" width={size} height={size} className={className} aria-hidden="true">
      <defs>
        <linearGradient id={`${uid}-g`} {...GRADIENT}>
          <stop offset="0" stopColor="#a598ff" />
          <stop offset="0.55" stopColor="#7467f5" />
          <stop offset="1" stopColor="#4b3fd6" />
        </linearGradient>
        <clipPath id={`${uid}-keep`}>
          <path d={KEEP} />
        </clipPath>
      </defs>
      <g clipPath={`url(#${uid}-keep)`} fill={`url(#${uid}-g)`}>
        <path d={BAND} fillRule="evenodd" />
        <circle cx="512" cy="512" r="128" />
      </g>
      <path d={CELLS} fill={`url(#${uid}-g)`} />
      <path d={SHADED} {...SHADE} />
    </svg>
  );
}

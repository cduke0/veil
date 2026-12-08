// Live previews of how hidden things look on stream. A UI mock-up of the
// engine's compositor (blur / solid / pixelate + label): blur and solid are
// drawn with CSS, pixelate with the engine's own algorithm on a canvas
// (lib/hideStyle.ts mirrors veil_core::compose::pixel). The real covering
// always happens in the engine.

import { useLayoutEffect, useRef, type ReactNode } from "react";
import { AnimatePresence, motion } from "motion/react";
import { DropdownMenu as M } from "radix-ui";
import { Check, Pipette, Plus, X } from "lucide-react";
import { CATEGORY_LABEL, HIDE_STYLES, styleFor, type Category, type ColorScheme, type HideStyle, type StyleConfig } from "@shared/config";
import { Segmented } from "@/components/ui/segmented";
import { cn } from "@/lib/cn";
import { CATEGORY_COPY, GROUP_COPY, STYLE_COPY } from "@/lib/copy";
import { refocusIfLost } from "@/lib/focus";
import { paletteFor, pixelate, rgbaCss } from "@/lib/hideStyle";
import { spring } from "@/lib/motion";
import { useRoving } from "@/lib/roving";
import { categoriesIn, GROUP_ORDER } from "@/store/configEdit";

const BLUR_PX = [2.5, 3.5, 5, 6.5, 8];
/** Any fixed key: previews don't need a secret. */
const PREVIEW_KEY = 0x5eed;

/** The first ancestor colour that isn't see-through (what the text sits on). */
function backgroundOf(el: Element | null): string {
  for (let e = el; e; e = e.parentElement) {
    const bg = getComputedStyle(e).backgroundColor;
    if (bg && bg !== "transparent" && !/rgba\(.*,\s*0\)$/.test(bg)) return bg;
  }
  return "#ffffff";
}

/**
 * Text pixelated exactly as viewers would see it: drawn at device pixels
 * on its own background, then run through the engine's pixelate.
 */
function PixelText({ text, strength }: { text: string; strength: number }) {
  const measure = useRef<HTMLSpanElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  useLayoutEffect(() => {
    const m = measure.current;
    const c = canvas.current;
    if (!m || !c) return;
    const dpr = Math.max(1, window.devicePixelRatio || 1);
    const { width, height } = m.getBoundingClientRect();
    const cs = getComputedStyle(m);
    c.width = Math.max(1, Math.round(width * dpr));
    c.height = Math.max(1, Math.round(height * dpr));
    const ctx = c.getContext("2d");
    if (!ctx) return;
    ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
    ctx.fillStyle = backgroundOf(m.parentElement);
    ctx.fillRect(0, 0, width, height);
    ctx.font = `${cs.fontWeight} ${cs.fontSize} ${cs.fontFamily}`;
    ctx.fillStyle = cs.color;
    ctx.textBaseline = "middle";
    ctx.fillText(text, 0, height / 2);
    const img = ctx.getImageData(0, 0, c.width, c.height);
    pixelate(img.data, c.width, { x: 0, y: 0, w: c.width, h: c.height }, strength, 1080 * dpr, PREVIEW_KEY);
    ctx.putImageData(img, 0, 0);
  });
  return (
    <span className="relative inline-block">
      <span ref={measure} className="invisible">
        {text}
      </span>
      <canvas ref={canvas} className="absolute inset-0 h-full w-full [image-rendering:pixelated]" aria-hidden="true" />
    </span>
  );
}

/**
 * One hidden value, rendered the way Veil would cover it: its type's style,
 * and with `style.matchTheme` labels and blocks in `scheme`'s colours.
 */
export function Hidden({ text, category, style, scheme = "dark" }: { text: string; category: Category; style: StyleConfig; scheme?: ColorScheme }) {
  const kind = styleFor(style, category);
  const colors = paletteFor(style, scheme);
  let body: ReactNode;
  if (kind === "blur") {
    body = (
      <span className="block" style={{ filter: `blur(${BLUR_PX[style.blurStrength - 1] ?? 5}px)` }}>
        {text}
      </span>
    );
  } else if (kind === "solid") {
    body = (
      <span className="block text-transparent" style={{ backgroundColor: colors.block }}>
        {text}
      </span>
    );
  } else {
    body = <PixelText key={scheme} text={text} strength={style.blurStrength} />;
  }
  return (
    <span role="img" className="relative inline-flex align-middle" aria-label={`Hidden ${CATEGORY_LABEL[category]}`}>
      <span className="relative inline-flex overflow-clip rounded-[3px]">
      <AnimatePresence mode="popLayout" initial={false}>
        <motion.span
          key={`${kind}-${kind === "solid" ? colors.block : style.blurStrength}`}
          initial={{ opacity: 0 }}
          animate={{ opacity: 1 }}
          exit={{ opacity: 0 }}
          transition={{ duration: 0.2 }}
          className="block px-0.5"
          aria-hidden="true"
        >
          {body}
        </motion.span>
      </AnimatePresence>
      </span>
      <AnimatePresence initial={false}>
        {style.label && (
          <motion.span
            initial={{ opacity: 0, scale: 0.9 }}
            animate={{ opacity: 1, scale: 1 }}
            exit={{ opacity: 0, scale: 0.9 }}
            transition={spring.pop}
            className="pointer-events-none absolute inset-0 grid place-items-center"
            aria-hidden="true"
          >
            <span
              className="whitespace-nowrap rounded-full px-1.5 py-px text-[10px] font-semibold leading-[14px]"
              style={{ backgroundColor: rgbaCss(colors.pill), color: rgbaCss(colors.ink) }}
            >
              Hidden by Veil{style.labelShowsType ? ` · ${CATEGORY_LABEL[category]}` : ""}
            </span>
          </motion.span>
        )}
      </AnimatePresence>
    </span>
  );
}

/** The preview panel's colours: a light page, or a Discord-dark one. */
const PAGES = {
  light: { page: "bg-[#f6f6f9] text-[#1b1b22]", bar: "bg-white border-black/5", dim: "text-[#55576a]", faint: "text-[#8a8c9c]" },
  dark: { page: "bg-[#313338] text-[#dbdee1]", bar: "bg-[#2b2d31] border-black/20", dim: "text-[#b5bac1]", faint: "text-[#949ba4]" },
} as const;

/**
 * A small fake "account settings" panel with private details covered. With
 * `style.matchTheme` it shows a page in `scheme` (labels and blocks follow).
 */
export function HidePreview({ style, scheme = "light", className }: { style: StyleConfig; scheme?: ColorScheme; className?: string }) {
  const rows: [string, string, Category][] = [
    ["Email", "alex.example@example.com", "email"],
    ["Phone", "+1 (555) 010-4477", "phone"],
    ["Card", "4242 4242 4242 4242", "payment_card"],
    ["Password", "correct-horse-battery", "password"],
  ];
  const look = style.matchTheme ? scheme : "light";
  const p = PAGES[look];
  return (
    <div className={cn("overflow-clip rounded-xl border border-line shadow-card", p.page, className)}>
      <div className={cn("flex items-center gap-1.5 border-b px-3 py-2", p.bar)}>
        <span className="size-2.5 rounded-full bg-[#ff5f57]" />
        <span className="size-2.5 rounded-full bg-[#febc2e]" />
        <span className="size-2.5 rounded-full bg-[#28c840]" />
        <span className={cn("ml-2 text-xs font-medium", p.dim)}>Account settings</span>
        <span className={cn("ml-auto text-2xs font-semibold uppercase tracking-wider", p.faint)}>What viewers see</span>
      </div>
      <div className="flex items-center gap-3 px-4 pt-4">
        <span className="grid size-10 place-items-center rounded-full bg-[#5d50ea] text-sm font-bold text-white">A</span>
        <div>
          <div className="text-sm font-semibold">Alex Example</div>
          <div className={cn("text-xs", p.dim)}>Member since 2021</div>
        </div>
      </div>
      <dl className="space-y-2.5 px-4 pb-4 pt-3.5 text-sm">
        {rows.map(([label, value, cat]) => (
          <div key={label} className="flex items-center justify-between gap-4">
            <dt className={p.dim}>{label}</dt>
            <dd className="font-medium">
              <Hidden text={value} category={cat} style={style} scheme={look} />
            </dd>
          </div>
        ))}
      </dl>
    </div>
  );
}

const STYLES = HIDE_STYLES;

/** Blur / Solid / Pixelate as three picture cards. */
export function StylePicker({ style, scheme, onChange }: { style: StyleConfig; scheme?: ColorScheme; onChange: (kind: HideStyle) => void }) {
  const roving = useRoving(STYLES, style.kind, onChange);
  return (
    <div role="radiogroup" aria-label="Hide style" className="grid grid-cols-3 gap-3">
      {STYLES.map((kind, i) => {
        const selected = style.kind === kind;
        return (
          <button
            key={kind}
            ref={roving.ref(i)}
            type="button"
            role="radio"
            aria-checked={selected}
            tabIndex={roving.tabIndex(i)}
            onKeyDown={(e) => roving.onKeyDown(e, i)}
            onClick={() => onChange(kind)}
            className={cn(
              "relative flex flex-col gap-3 rounded-xl border p-3 text-left transition-[background-color,border-color,transform] duration-150 active:scale-[0.98]",
              selected ? "border-accent bg-accent-soft" : "border-line bg-surface hover:bg-surface-2",
            )}
          >
            <span aria-hidden="true" className="grid h-[72px] place-items-center rounded-lg bg-[#f6f6f9] text-[15px] font-semibold text-[#1b1b22]">
              <Hidden text="alex@mail.com" category="email" style={{ ...style, kind, label: false, byType: {} }} scheme={scheme} />
            </span>
            <span>
              <span className="block text-base font-semibold text-fg">{STYLE_COPY[kind].name}</span>
              <span className="mt-0.5 block text-xs text-fg-2">{STYLE_COPY[kind].description}</span>
            </span>
            {selected && (
              <motion.span
                layoutId="style-check"
                transition={spring.snappy}
                className="absolute right-2.5 top-2.5 grid size-5 place-items-center rounded-full bg-accent-fill text-white"
              >
                <Check className="size-3" strokeWidth={3} aria-hidden="true" />
              </motion.span>
            )}
          </button>
        );
      })}
    </div>
  );
}

const SWATCHES: [string, string][] = [
  ["#1e1f22", "Charcoal"],
  ["#000000", "Black"],
  ["#4b3fd6", "Violet"],
  ["#2563eb", "Blue"],
  ["#15803d", "Green"],
  ["#c2410c", "Orange"],
  ["#be123c", "Rose"],
  ["#ffffff", "White"],
];

export function ColorSwatches({ value, onChange, disabled }: { value: string; onChange: (hex: string) => void; disabled?: boolean }) {
  const custom = !SWATCHES.some(([hex]) => hex.toLowerCase() === value.toLowerCase());
  const hexes = SWATCHES.map(([hex]) => hex);
  const roving = useRoving(hexes, hexes.find((h) => h.toLowerCase() === value.toLowerCase()) ?? null, onChange, disabled);
  return (
    <div role="radiogroup" aria-label="Block colour" className={cn("flex flex-wrap items-center gap-2", disabled && "opacity-45")}>
      {SWATCHES.map(([hex, name], i) => {
        const selected = hex.toLowerCase() === value.toLowerCase();
        return (
          <button
            key={hex}
            ref={roving.ref(i)}
            type="button"
            role="radio"
            aria-checked={selected}
            aria-label={name}
            title={name}
            disabled={disabled}
            tabIndex={roving.tabIndex(i)}
            onKeyDown={(e) => roving.onKeyDown(e, i)}
            onClick={() => onChange(hex)}
            className={cn(
              "relative size-7 rounded-full border border-line-strong transition-transform duration-150 hover:scale-110 active:scale-95",
              selected && "ring-2 ring-accent ring-offset-2 ring-offset-[var(--layer)]",
            )}
            style={{ backgroundColor: hex }}
          />
        );
      })}
      <label
        className={cn(
          "relative grid size-7 cursor-pointer place-items-center rounded-full border border-dashed border-line-strong text-fg-2 transition-transform duration-150 hover:scale-110",
          "has-[:focus-visible]:outline-2 has-[:focus-visible]:outline-offset-2 has-[:focus-visible]:outline-[var(--focus)]",
          custom && "ring-2 ring-accent ring-offset-2 ring-offset-[var(--layer)]",
        )}
        style={custom ? { backgroundColor: value, borderStyle: "solid" } : undefined}
        title="Pick any colour"
      >
        {!custom && <Pipette className="size-3.5" aria-hidden="true" />}
        <input
          type="color"
          value={value}
          disabled={disabled}
          onChange={(e) => onChange(e.target.value)}
          aria-label={custom ? `Any colour, now ${value}` : "Pick any colour"}
          className="absolute inset-0 cursor-pointer opacity-0"
        />
      </label>
    </div>
  );
}

const STYLE_OPTIONS = HIDE_STYLES.map((k) => ({ value: k, label: STYLE_COPY[k].name }));

/**
 * A different style for some types ("Style per type"): one row per type with
 * its own style, and a menu to add one. Types not listed use the main style.
 */
export function TypeStyles({
  style,
  onChange,
}: {
  style: StyleConfig;
  onChange: (byType: Partial<Record<Category, HideStyle>>) => void;
}) {
  const addRef = useRef<HTMLButtonElement>(null);
  const listed = GROUP_ORDER.flatMap((g) => categoriesIn(g)).filter((c) => style.byType[c] !== undefined);
  const set = (c: Category, kind: HideStyle | null) => {
    const next = { ...style.byType };
    if (kind) next[c] = kind;
    else delete next[c];
    onChange(next);
  };
  const free = GROUP_ORDER.map((g) => [g, categoriesIn(g).filter((c) => style.byType[c] === undefined)] as const).filter(([, cs]) => cs.length > 0);
  // A new row starts on a style other than the main one, so it means something.
  const fresh: HideStyle = style.kind === "solid" ? "blur" : "solid";
  return (
    <div className="divide-y divide-line">
      <AnimatePresence initial={false}>
        {listed.map((c) => (
          <motion.div
            key={c}
            layout="position"
            initial={{ opacity: 0, height: 0 }}
            animate={{ opacity: 1, height: "auto" }}
            exit={{ opacity: 0, height: 0 }}
            transition={{ duration: 0.18 }}
            className="overflow-clip"
          >
            <div className="flex items-center gap-3 px-4 py-2.5">
              <span className="min-w-0 flex-1 truncate text-base font-medium text-fg">{CATEGORY_COPY[c].name}</span>
              <Segmented<HideStyle>
                size="sm"
                label={`Style for ${CATEGORY_COPY[c].name}`}
                value={style.byType[c] ?? style.kind}
                onChange={(k) => set(c, k)}
                options={STYLE_OPTIONS}
              />
              <button
                type="button"
                onClick={() => {
                  set(c, null);
                  refocusIfLost(() => addRef.current);
                }}
                aria-label={`Use the main style for ${CATEGORY_COPY[c].name}`}
                title="Use the main style"
                className="grid size-7 place-items-center rounded-md text-fg-3 transition-colors hover:bg-surface-2 hover:text-fg"
              >
                <X className="size-4" aria-hidden="true" />
              </button>
            </div>
          </motion.div>
        ))}
      </AnimatePresence>
      <div className="flex items-center justify-between gap-3 px-4 py-2.5">
        <span className="text-sm text-fg-2">
          {listed.length === 0 ? `Everything uses ${STYLE_COPY[style.kind].name}.` : `Everything else uses ${STYLE_COPY[style.kind].name}.`}
        </span>
        <M.Root>
          <M.Trigger
            ref={addRef}
            disabled={free.length === 0}
            className="inline-flex h-8 items-center gap-1.5 rounded-lg border border-line bg-surface px-2.5 text-sm font-medium text-fg transition-colors hover:bg-surface-2 disabled:opacity-50"
          >
            <Plus className="size-4" aria-hidden="true" />
            Add a type
          </M.Trigger>
          <M.Portal>
            <M.Content align="end" sideOffset={6} className="z-50 max-h-80 min-w-56 overflow-y-auto rounded-lg border border-line bg-solid p-1 shadow-pop">
              {free.map(([g, cs]) => (
                <M.Group key={g}>
                  <M.Label className="px-2.5 pb-1 pt-1.5 text-2xs font-semibold uppercase tracking-wider text-fg-3">
                    {g === "whole_apps_and_sites" ? "Apps, sites and more" : GROUP_COPY[g].name}
                  </M.Label>
                  {cs.map((c) => (
                    <M.Item
                      key={c}
                      onSelect={() => set(c, fresh)}
                      className="flex h-8 cursor-default select-none items-center rounded-md px-2.5 text-sm text-fg outline-none data-[highlighted]:bg-surface-2"
                    >
                      {CATEGORY_COPY[c].name}
                    </M.Item>
                  ))}
                </M.Group>
              ))}
            </M.Content>
          </M.Portal>
        </M.Root>
      </div>
    </div>
  );
}

// The private highlight overlay: how it looks on your own screen and when it
// shows. Viewers never see any of it. Settings live in config.viewer.overlay
// (plus the older viewer.highlights switch, see store/configEdit.ts).

import { useMemo, useState, type ReactNode } from "react";
import { motion } from "motion/react";
import { BellRing, Blend, Check, Eye, Gamepad2, MonitorPlay, Palette, PenLine, Pipette, RotateCcw, ScanSearch, Shapes, Shield, Sparkles, SquareDashed, Tag, Waves } from "lucide-react";
import {
  applyOverlayPreset,
  defaultOverlay,
  matchingOverlayPreset,
  OVERLAY_PRESETS,
  OVERLAY_STYLES,
  type Category,
  type CategoryGroup,
  type Config,
  type OverlayAnimation,
  type OverlayColorMode,
  type OverlayLabels,
  type OverlayPreset,
  type OverlayShow,
  type OverlayStyle,
  type OverlayUnverified,
} from "@shared/config";
import { ConfigGate, type UpdateConfig } from "@/components/ConfigGate";
import { OverlayPreview } from "@/components/overlay/OverlayPreview";
import { OverlayStage } from "@/components/overlay/OverlayStage";
import { SaveIndicator } from "@/components/shell/SaveIndicator";
import { Button } from "@/components/ui/button";
import { Badge, KeyCombo } from "@/components/ui/feedback";
import { Card, PageBody, PageHeader, Section, SettingRow } from "@/components/ui/layout";
import { Slider } from "@/components/ui/overlay";
import { SwitchRow } from "@/components/ui/rows";
import { Segmented } from "@/components/ui/segmented";
import { useReduceMotion } from "@/lib/appearance";
import { cn } from "@/lib/cn";
import {
  COLOR_BLIND_COPY,
  GROUP_COPY,
  HEADS_UP_COPY,
  OVERLAY_ANIMATION_COPY,
  OVERLAY_LABELS_COPY,
  OVERLAY_PRESET_COPY,
  OVERLAY_SHOW_COPY,
  OVERLAY_STYLE_COPY,
  OVERLAY_SWATCHES,
  OVERLAY_UNVERIFIED_COPY,
} from "@/lib/copy";
import { hotkeyParts } from "@/lib/hotkeys";
import { spring } from "@/lib/motion";
import { useRoving } from "@/lib/roving";
import { colorFor, cssColor, markFor, markOps, resolveLook, type Mark, type OverlayLook, type Rgba } from "@/lib/overlayStyle";
import { overlayVisibility, setOverlayPreset, setOverlayVisibility } from "@/store/configEdit";

/** Styles that ignore line thickness / corner roundness. */
const NO_THICKNESS: ReadonlySet<OverlayStyle> = new Set(["tint", "blocks"]);
const NO_ROUNDNESS: ReadonlySet<OverlayStyle> = new Set(["underline"]);

/** Groups in the "kind of thing" legend, in settings order. Coding shares a colour with logins, so it's only listed with marks. */
const LEGEND_GROUPS: CategoryGroup[] = ["logins_and_secrets", "personal_details", "money", "notifications", "discord", "browser", "coding", "gaming", "whole_apps_and_sites"];

/** A category of each group, for looking up its colour and mark. */
const GROUP_SAMPLE: Record<CategoryGroup, Category> = {
  logins_and_secrets: "password",
  personal_details: "email",
  money: "payment_card",
  notifications: "system_notification",
  discord: "discord_dms",
  browser: "autofill_popup",
  coding: "credential_file",
  gaming: "game_server",
  whole_apps_and_sites: "manual",
};

/** A tiny sample (an email and a "checking" bit) for preset cards. */
function MiniSample({ look }: { look: OverlayLook }) {
  return (
    <OverlayStage look={look} animate={false} className="h-[92px] overflow-clip rounded-lg bg-[#eef0f5] dark:bg-[#1d2030]">
      <div aria-hidden="true" className="absolute inset-x-0 top-[40px] flex items-center gap-3.5 px-4 text-[12px] leading-[16px] text-[#1b1b22] dark:text-[#e6e7ee]">
        <span data-hide="email">alex@mail.com</span>
        <span data-hide="unverified" className="h-2 w-[46px] shrink-0 rounded-full bg-black/15 dark:bg-white/15" />
      </div>
      <div aria-hidden="true" className="absolute inset-x-0 top-[70px] flex gap-2 px-4">
        <span className="h-1.5 w-12 rounded-full bg-black/10 dark:bg-white/10" />
        <span className="h-1.5 w-20 rounded-full bg-black/10 dark:bg-white/10" />
      </div>
    </OverlayStage>
  );
}

function PresetGrid({ config, update, reduce }: { config: Config; update: UpdateConfig; reduce: boolean }) {
  const o = config.viewer.overlay;
  const current = matchingOverlayPreset(o);
  const choose = (p: OverlayPreset) => update((c) => setOverlayPreset(c, p));
  const roving = useRoving(OVERLAY_PRESETS, current, choose);
  return (
    <div role="radiogroup" aria-label="Highlight looks" className="grid grid-cols-4 gap-3">
      {OVERLAY_PRESETS.map((p, i) => {
        const selected = current === p;
        const look = resolveLook(applyOverlayPreset(o, p), reduce);
        return (
          <button
            key={p}
            ref={roving.ref(i)}
            type="button"
            role="radio"
            aria-checked={selected}
            tabIndex={roving.tabIndex(i)}
            onKeyDown={(e) => roving.onKeyDown(e, i)}
            onClick={() => choose(p)}
            className={cn(
              "group relative flex flex-col gap-2.5 rounded-xl border p-2 text-left transition-[background-color,border-color,transform] duration-150 active:scale-[0.98]",
              selected ? "border-accent bg-accent-soft" : "border-line bg-surface hover:bg-surface-2",
            )}
          >
            <MiniSample look={look} />
            <span className="px-1 pb-1">
              <span className="block text-sm font-semibold text-fg">{OVERLAY_PRESET_COPY[p].name}</span>
              <span className="mt-0.5 block text-xs text-fg-2">{OVERLAY_PRESET_COPY[p].description}</span>
            </span>
            {selected && (
              <motion.span
                layoutId="overlay-preset-check"
                transition={spring.snappy}
                className="absolute right-3.5 top-3.5 grid size-5 place-items-center rounded-full bg-accent-fill text-white shadow-button"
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

const HEX = /^#?([0-9a-fA-F]{6})$/;

function HighlightColor({ value, onChange }: { value: string; onChange: (hex: string) => void }) {
  const lower = value.toLowerCase();
  const values = OVERLAY_SWATCHES.map(([hex]) => hex);
  const custom = !values.includes(lower);
  const roving = useRoving(values, custom ? null : lower, onChange);
  const [draft, setDraft] = useState<string | null>(null);
  return (
    <div className="flex flex-wrap items-center gap-2">
      <div role="radiogroup" aria-label="Highlight colour" className="flex items-center gap-2">
        {OVERLAY_SWATCHES.map(([hex, name], i) => {
          const selected = hex === lower;
          return (
            <button
              key={hex}
              ref={roving.ref(i)}
              type="button"
              role="radio"
              aria-checked={selected}
              aria-label={name}
              title={name}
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
      </div>
      <label
        className={cn(
          "relative grid size-7 cursor-pointer place-items-center rounded-full border border-dashed border-line-strong text-fg-2 transition-transform duration-150 hover:scale-110 focus-within:ring-2 focus-within:ring-focus",
          custom && "border-solid ring-2 ring-accent ring-offset-2 ring-offset-[var(--layer)]",
        )}
        style={custom ? { backgroundColor: value } : undefined}
        title="Pick any colour"
      >
        {!custom && <Pipette className="size-3.5" aria-hidden="true" />}
        <input
          type="color"
          value={lower}
          onChange={(e) => onChange(e.target.value.toLowerCase())}
          aria-label="Pick any colour"
          className="absolute inset-0 cursor-pointer opacity-0"
        />
      </label>
      <input
        aria-label="Colour as hex"
        value={draft ?? value}
        maxLength={7}
        spellCheck={false}
        onChange={(e) => {
          const v = e.target.value;
          setDraft(v);
          const m = HEX.exec(v.trim());
          if (m?.[1]) onChange(`#${m[1].toLowerCase()}`);
        }}
        onBlur={() => setDraft(null)}
        className={cn(
          "ml-1 h-8 w-[88px] rounded-md border bg-surface px-2.5 font-mono text-sm uppercase text-fg outline-none focus:border-focus",
          draft !== null && !HEX.test(draft.trim()) ? "border-danger" : "border-line-strong",
        )}
      />
    </div>
  );
}

/** A highlight's mark, drawn as SVG from the same ops as the overlay. */
export function MarkSwatch({ mark, color }: { mark: Mark; color: Rgba }) {
  const ops = markOps(mark, 10, 10, 1, color, 1);
  return (
    <svg width="20" height="20" viewBox="0 0 20 20" aria-hidden="true" className="shrink-0">
      {ops.map((o, i) => {
        switch (o.op) {
          case "dot":
            return <circle key={i} cx={o.cx} cy={o.cy} r={o.r} fill={cssColor(o.color)} />;
          case "line":
            return <line key={i} x1={o.x0} y1={o.y0} x2={o.x1} y2={o.y1} stroke={cssColor(o.color)} strokeWidth={o.width} strokeLinecap="round" />;
          case "fill":
            return <rect key={i} x={o.rect.left} y={o.rect.top} width={o.rect.right - o.rect.left} height={o.rect.bottom - o.rect.top} fill={cssColor(o.color)} />;
          case "stroke":
            return (
              <rect
                key={i}
                x={o.rect.left}
                y={o.rect.top}
                width={o.rect.right - o.rect.left}
                height={o.rect.bottom - o.rect.top}
                rx={o.radius}
                fill="none"
                stroke={cssColor(o.color)}
                strokeWidth={o.width}
              />
            );
          default:
            return null;
        }
      })}
    </svg>
  );
}

/** What each kind of thing looks like: its colour (by kind) and, colour-blind friendly, its mark. */
function GroupLegend({ look }: { look: OverlayLook }) {
  const marks = look.colorBlindSafe;
  const chip = (key: string, category: Category, name: string) => {
    const color = colorFor(look, category);
    return (
      <li key={key} className="inline-flex items-center gap-1.5 rounded-full border border-line bg-surface-2 py-0.5 pl-1 pr-2.5 text-xs text-fg-2">
        {marks ? (
          <MarkSwatch mark={markFor(category)} color={color} />
        ) : (
          <span aria-hidden="true" className="ml-0.5 size-3 rounded-full ring-1 ring-black/15" style={{ backgroundColor: cssColor(color) }} />
        )}
        {name}
      </li>
    );
  };
  const groups = LEGEND_GROUPS.filter((g) => marks || g !== "coding");
  return (
    <ul aria-label={marks ? "Colours and marks by kind of thing" : "Colours by kind of thing"} className="mt-2.5 flex flex-wrap gap-1.5">
      {groups.map((g) => chip(g, GROUP_SAMPLE[g], GROUP_COPY[g].name === "Always on" ? "Apps, sites and your hides" : GROUP_COPY[g].name))}
      {chip("checking", "unverified", "Not checked yet")}
    </ul>
  );
}

function SliderRow({
  icon,
  title,
  description,
  value,
  min,
  max,
  unit,
  disabled,
  onChange,
  marks,
}: {
  icon: ReactNode;
  title: string;
  description: ReactNode;
  value: number;
  min: number;
  max: number;
  unit: string;
  disabled?: boolean;
  onChange: (v: number) => void;
  marks: [string, string];
}) {
  return (
    <SettingRow
      icon={icon}
      title={title}
      description={description}
      disabled={disabled}
      control={
        <div className="flex w-64 items-start gap-3 pt-4">
          <Slider
            label={title}
            min={min}
            max={max}
            value={value}
            valueText={`${value}${unit === "%" ? " percent" : " pixels"}`}
            disabled={disabled}
            onChange={onChange}
            marks={[
              { value: min, label: marks[0] },
              { value: max, label: marks[1] },
            ]}
          />
          <output className="-mt-0.5 w-11 shrink-0 text-right font-mono text-sm tabular-nums text-fg-2">
            {value}
            {unit === "%" ? "%" : "px"}
          </output>
        </div>
      }
    />
  );
}

/** What a heads-up note looks like on screen (the engine draws the real one). */
function HeadsUpSample() {
  const { title, detail } = HEADS_UP_COPY.example;
  return (
    <div role="img" aria-label={`Example heads-up note: ${title}`} className="mt-3 flex justify-center rounded-lg bg-surface-2 px-4 py-5">
      <div aria-hidden className="flex min-w-72 items-center gap-3 rounded-[10px] border border-white/10 bg-[#202124] px-4 py-3 shadow-lg shadow-black/30">
        <div className="grid size-8 shrink-0 place-items-center rounded-full bg-[#8478ff]/20 text-[#9a90ff] [&_svg]:size-4 [&_svg]:fill-current">
          <Shield />
        </div>
        <div className="min-w-0">
          <div className="text-sm font-semibold text-white/95">{title}</div>
          <div className="text-xs text-white/65">{detail}</div>
        </div>
      </div>
    </div>
  );
}

/** Everything on the page below the header; exported for tests. */
export function OverlaySettings({ config, update }: { config: Config; update: UpdateConfig }) {
  const reduce = useReduceMotion();
  const [playing, setPlaying] = useState(!reduce);
  const o = config.viewer.overlay;
  const look = useMemo(() => resolveLook(o, reduce), [o, reduce]);
  const vis = overlayVisibility(config);
  const preset = matchingOverlayPreset(o);
  const keys = hotkeyParts(config.hotkeys.highlights);
  const set = (f: (d: Config["viewer"]["overlay"]) => void) => update((c) => f(c.viewer.overlay));
  const hotkeyNote =
    keys.length > 0 ? (
      <>
        {" "}
        <KeyCombo parts={keys} size="sm" className="mx-0.5 align-middle" />{" "}
        {vis === "always" ? "turns them off for the current stream." : "still shows them for one stream."}
      </>
    ) : null;

  return (
    <PageBody>
      <motion.div
        variants={{ hidden: { opacity: 0, y: 6 }, show: { opacity: 1, y: 0, transition: spring.page } }}
        className="z-10 -mx-1 mb-6 px-1 pb-1 [@media(min-height:820px)]:sticky [@media(min-height:820px)]:top-0 [@media(min-height:820px)]:bg-layer [@media(min-height:820px)]:pt-1"
      >
        <OverlayPreview look={look} playing={playing} onPlayingChange={setPlaying} off={vis === "never"} />
      </motion.div>

      <Section>
        <Card>
          <SettingRow
            icon={<Eye />}
            title="Show highlights"
            description={
              <>
                {OVERLAY_SHOW_COPY[vis].description}
                {hotkeyNote}
              </>
            }
            control={
              <Segmented<OverlayShow>
                label="Show highlights"
                value={vis}
                onChange={(v) => update((c) => setOverlayVisibility(c, v))}
                options={(["always", "practice_only", "never"] as OverlayShow[]).map((v) => ({ value: v, label: OVERLAY_SHOW_COPY[v].name }))}
              />
            }
          />
          <SwitchRow
            icon={<Gamepad2 />}
            title="Pause highlights over games"
            description="Your highlights stay out of the way while a game is in front. Viewers see the same stream either way."
            checked={config.game.hideHighlights}
            disabled={vis === "never"}
            onChange={(on) => update((c) => (c.game.hideHighlights = on))}
          />
        </Card>
      </Section>

      <Section
        title="Looks"
        description="Pick a starting point, then fine-tune it below. Your colour stays."
        action={
          <div className="flex items-center gap-2">
            {preset === null && <Badge tone="accent">Custom</Badge>}
            <Button
              size="sm"
              variant="ghost"
              icon={<RotateCcw />}
              onClick={() =>
                update((c) => {
                  c.viewer.overlay = { ...defaultOverlay(), show: c.viewer.overlay.show, colorBlindSafe: c.viewer.overlay.colorBlindSafe };
                })
              }
            >
              Reset
            </Button>
          </div>
        }
      >
        <PresetGrid config={config} update={update} reduce={reduce} />
      </Section>

      <Section title="Colour">
        <Card>
          <SettingRow
            icon={<Palette />}
            title="Colour"
            description={
              o.colorMode === "single"
                ? "One colour for everything."
                : o.colorBlindSafe
                  ? "Each kind of thing gets its own colour, picked to stay apart with colour blindness. Kinds that share a colour have different marks."
                  : "Each kind of thing gets its own colour."
            }
            control={
              <Segmented<OverlayColorMode>
                label="Colour by"
                value={o.colorMode}
                onChange={(m) => set((d) => (d.colorMode = m))}
                options={[
                  { value: "single", label: "One colour" },
                  { value: "by_group", label: "By kind" },
                ]}
              />
            }
          >
            {o.colorMode === "single" ? (
              <div className="mt-3">
                <HighlightColor value={o.color} onChange={(hex) => set((d) => (d.color = hex))} />
              </div>
            ) : (
              <GroupLegend look={look} />
            )}
          </SettingRow>
          <SwitchRow
            icon={<Shapes />}
            title={COLOR_BLIND_COPY.title}
            description={o.colorBlindSafe ? COLOR_BLIND_COPY.on : COLOR_BLIND_COPY.off}
            checked={o.colorBlindSafe}
            onChange={(on) => set((d) => (d.colorBlindSafe = on))}
          >
            {o.colorBlindSafe && o.colorMode === "single" && <GroupLegend look={look} />}
          </SwitchRow>
          <SliderRow
            icon={<Blend />}
            title="Opacity"
            description="Lower it if highlights get in the way of reading."
            value={o.opacity}
            min={20}
            max={100}
            unit="%"
            marks={["Faint", "Solid"]}
            onChange={(v) => set((d) => (d.opacity = v))}
          />
        </Card>
      </Section>

      <Section title="Shape">
        <Card>
          <SettingRow icon={<SquareDashed />} title="Design" description="The shape drawn around each hidden thing.">
            <div className="mt-3">
              <Segmented<OverlayStyle>
                label="Design"
                stretch
                value={o.style}
                onChange={(s) => set((d) => (d.style = s))}
                options={OVERLAY_STYLES.map((s) => ({ value: s, label: OVERLAY_STYLE_COPY[s] }))}
              />
            </div>
          </SettingRow>
          <SliderRow
            icon={<PenLine />}
            title="Thickness"
            description={NO_THICKNESS.has(o.style) ? `${OVERLAY_STYLE_COPY[o.style]} has no lines.` : "How heavy lines, bars and pins are."}
            value={o.thickness}
            min={1}
            max={8}
            unit="px"
            marks={["Hairline", "Heavy"]}
            disabled={NO_THICKNESS.has(o.style)}
            onChange={(v) => set((d) => (d.thickness = v))}
          />
          <SliderRow
            icon={<Waves />}
            title="Corner roundness"
            description={
              NO_ROUNDNESS.has(o.style)
                ? "Underlines have no corners."
                : o.style === "stripes"
                  ? "Stripes keep small corners (up to 4 px)."
                  : "Square to soft."
            }
            value={o.roundness}
            min={0}
            max={20}
            unit="px"
            marks={["Square", "Round"]}
            disabled={NO_ROUNDNESS.has(o.style)}
            onChange={(v) => set((d) => (d.roundness = v))}
          />
          <SliderRow
            icon={<ScanSearch />}
            title="Padding"
            description="Space between the hidden thing and its highlight."
            value={o.padding}
            min={0}
            max={16}
            unit="px"
            marks={["Tight", "Roomy"]}
            onChange={(v) => set((d) => (d.padding = v))}
          />
        </Card>
      </Section>

      <Section title="Details">
        <Card>
          <SettingRow
            icon={<SquareDashed />}
            title="Not checked yet"
            description="New things stay covered for viewers until Veil has read them. This is how those areas look to you."
            control={
              <Segmented<OverlayUnverified>
                label="Not checked yet"
                value={o.unverified}
                onChange={(u) => set((d) => (d.unverified = u))}
                options={(["dashed", "dimmer", "same", "hidden"] as OverlayUnverified[]).map((u) => ({ value: u, label: OVERLAY_UNVERIFIED_COPY[u] }))}
              />
            }
          />
          <SettingRow
            icon={<Tag />}
            title="Labels"
            description={o.labels === "off" ? "No labels." : "Says what kind of thing it is, like “Email”. Never what it says."}
            control={
              <Segmented<OverlayLabels>
                label="Labels"
                value={o.labels}
                onChange={(l) => set((d) => (d.labels = l))}
                options={(["off", "tag", "icon"] as OverlayLabels[]).map((l) => ({ value: l, label: OVERLAY_LABELS_COPY[l] }))}
              />
            }
          />
          <SettingRow
            icon={<Sparkles />}
            title="When something new is hidden"
            description={
              reduce && o.animation === "pulse"
                ? "Reduce motion is on, so new highlights fade in without the ring."
                : o.animation === "none"
                  ? "Highlights appear at once."
                  : o.animation === "fade"
                    ? "New highlights fade in."
                    : "New highlights fade in with one soft ring."
            }
            control={
              <Segmented<OverlayAnimation>
                label="When something new is hidden"
                value={o.animation}
                onChange={(a) => set((d) => (d.animation = a))}
                options={(["none", "fade", "pulse"] as OverlayAnimation[]).map((a) => ({ value: a, label: OVERLAY_ANIMATION_COPY[a] }))}
              />
            }
          />
        </Card>
      </Section>

      <Section title="Also on your screen" description="Veil's own windows never reach the stream.">
        <Card>
          <SwitchRow
            icon={<MonitorPlay />}
            title="Viewer preview"
            description="A small window showing exactly what viewers see, opened when a stream starts."
            checked={config.viewer.preview}
            onChange={(on) => update((c) => (c.viewer.preview = on))}
          />
          <SwitchRow
            icon={<BellRing />}
            title={HEADS_UP_COPY.title}
            description={config.viewer.headsUp ? HEADS_UP_COPY.on : HEADS_UP_COPY.off}
            checked={config.viewer.headsUp}
            onChange={(on) => update((c) => (c.viewer.headsUp = on))}
          >
            {config.viewer.headsUp && (
              <>
                <ul className="mt-2 list-disc space-y-0.5 pl-5 text-sm text-fg-2">
                  {HEADS_UP_COPY.triggers.map((t) => (
                    <li key={t}>{t}</li>
                  ))}
                </ul>
                <p className="mt-2 text-sm text-fg-3">{HEADS_UP_COPY.pace}</p>
                <HeadsUpSample />
              </>
            )}
          </SwitchRow>
        </Card>
      </Section>
    </PageBody>
  );
}

export function Highlights() {
  return (
    <>
      <PageHeader
        title="On your screen"
        description="Highlights, the viewer preview and heads-up notes. Only you see these; viewers never do."
        aside={<SaveIndicator />}
      />
      <ConfigGate>{(config, update) => <OverlaySettings config={config} update={update} />}</ConfigGate>
    </>
  );
}

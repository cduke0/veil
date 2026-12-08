import { useState } from "react";
import { Droplet, Gauge, SunMoon, Tag, Type } from "lucide-react";
import type { ColorScheme, HideStyle } from "@shared/config";
import { ConfigGate } from "@/components/ConfigGate";
import { ColorSwatches, HidePreview, StylePicker, TypeStyles } from "@/components/HideStyle";
import { SaveIndicator } from "@/components/shell/SaveIndicator";
import { Card, PageBody, PageHeader, Section, SettingRow } from "@/components/ui/layout";
import { SwitchRow } from "@/components/ui/rows";
import { Segmented } from "@/components/ui/segmented";
import { Slider } from "@/components/ui/overlay";

const STRENGTH = ["Light", "Soft", "Medium", "Strong", "Heavy"];

/** The theme the app shows right now (what "match" uses outside Go Live). */
function appScheme(): ColorScheme {
  return typeof document !== "undefined" && document.documentElement.dataset.theme === "light" ? "light" : "dark";
}

function strengthText(level: string, inUse: Set<HideStyle>): string {
  if (inUse.has("blur") && inUse.has("pixelate")) return `${level}. Stronger blur and bigger pixels. Even the lightest can't be undone.`;
  if (inUse.has("blur")) return `${level}. Even the lightest blur can't be reversed.`;
  if (inUse.has("pixelate")) return `${level}. Bigger pixels as it goes up.`;
  return "Only for Blur and Pixelate.";
}

export function Appearance() {
  const [previewScheme, setPreviewScheme] = useState<ColorScheme>(appScheme);
  return (
    <>
      <PageHeader title="Hide style" description="How hidden things look to viewers." aside={<SaveIndicator />} />
      <ConfigGate>
        {(config, update) => {
          const s = config.style;
          const inUse = new Set<HideStyle>([s.kind, ...Object.values(s.byType).filter((k): k is HideStyle => k !== undefined)]);
          const strengthOn = inUse.has("blur") || inUse.has("pixelate");
          const colourOn = inUse.has("solid") && !s.matchTheme;
          const level = STRENGTH[s.blurStrength - 1] ?? "Medium";
          return (
            <PageBody>
              <Section title="Hide style" description="Every style is permanent on the stream: nobody can undo it afterwards.">
                <StylePicker style={s} scheme={previewScheme} onChange={(kind) => update((c) => (c.style.kind = kind))} />
                {s.matchTheme && (
                  <div className="mt-4 flex items-center justify-between gap-3 px-1">
                    <span className="text-sm text-fg-2">Preview with Discord in</span>
                    <Segmented<ColorScheme>
                      size="sm"
                      label="Preview theme"
                      value={previewScheme}
                      onChange={setPreviewScheme}
                      options={[
                        { value: "dark", label: "Dark" },
                        { value: "light", label: "Light" },
                      ]}
                    />
                  </div>
                )}
                <HidePreview style={s} scheme={previewScheme} className="mt-4" />
              </Section>

              <Section title="Style per type" description="Use a different style for some things, like passwords as solid blocks while everything else is blurred.">
                <Card>
                  <TypeStyles style={s} onChange={(byType) => update((c) => (c.style.byType = byType))} />
                </Card>
              </Section>

              <Section title="Details">
                <Card>
                  <SettingRow
                    icon={<Gauge />}
                    title="Strength"
                    description={strengthText(level, inUse)}
                    disabled={!strengthOn}
                    control={
                      <div className="w-56 pt-4">
                        <Slider
                          label="Strength"
                          min={1}
                          max={5}
                          value={s.blurStrength}
                          valueText={STRENGTH[s.blurStrength - 1]}
                          disabled={!strengthOn}
                          onChange={(v) => update((c) => (c.style.blurStrength = v))}
                          marks={[
                            { value: 1, label: "Light" },
                            { value: 5, label: "Heavy" },
                          ]}
                        />
                      </div>
                    }
                  />
                  <SwitchRow
                    icon={<SunMoon />}
                    title="Match Discord's theme"
                    description="Labels and solid blocks turn light or dark with Discord while you Go Live, and follow Veil's theme the rest of the time."
                    checked={s.matchTheme}
                    onChange={(on) => update((c) => (c.style.matchTheme = on))}
                  />
                  <SettingRow
                    icon={<Droplet />}
                    title="Block colour"
                    description={
                      s.matchTheme
                        ? "Blocks follow the theme while “Match Discord's theme” is on."
                        : inUse.has("solid")
                          ? "The colour of solid blocks."
                          : "Only for the Solid style."
                    }
                    disabled={!colourOn}
                    control={<ColorSwatches value={s.color} disabled={!colourOn} onChange={(hex) => update((c) => (c.style.color = hex))} />}
                  />
                  <SwitchRow
                    icon={<Tag />}
                    title="“Hidden by Veil” label"
                    description="A small tag on hidden areas so viewers know it's on purpose."
                    checked={s.label}
                    onChange={(on) => update((c) => (c.style.label = on))}
                  />
                  <SwitchRow
                    icon={<Type />}
                    title="Say what it was"
                    description="“Hidden by Veil · Email”. It names the kind of thing, never the thing itself."
                    checked={s.labelShowsType}
                    disabled={!s.label}
                    onChange={(on) => update((c) => (c.style.labelShowsType = on))}
                  />
                </Card>
              </Section>

            </PageBody>
          );
        }}
      </ConfigGate>
    </>
  );
}

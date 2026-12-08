import {
  AppWindow,
  Eye,
  Focus,
  Highlighter,
  MousePointerClick,
  Pause,
  RotateCcw,
  ScanEye,
  ShieldOff,
  Siren,
  type LucideIcon,
} from "lucide-react";
import { defaultConfig } from "@shared/config";
import { ConfigGate } from "@/components/ConfigGate";
import { HotkeyRecorder } from "@/components/HotkeyRecorder";
import { SaveIndicator } from "@/components/shell/SaveIndicator";
import { Button } from "@/components/ui/button";
import { Card, PageBody, PageHeader, Section, SettingRow } from "@/components/ui/layout";
import { cn } from "@/lib/cn";
import { HOTKEY_COPY } from "@/lib/copy";
import { HOTKEY_FIELDS, hotkeyIssues, type HotkeyField } from "@/lib/hotkeys";
import { useVeil } from "@/store/react";

const ICONS: Record<HotkeyField, LucideIcon> = {
  panic: Siren,
  pause: Pause,
  pickHide: MousePointerClick,
  hideFrontApp: AppWindow,
  preview: Eye,
  highlights: Highlighter,
  protectionOff: ShieldOff,
  spotlight: Focus,
  reveal: ScanEye,
};

export function Hotkeys() {
  const health = useVeil((s) => s.health);
  return (
    <>
      <PageHeader
        title="Hotkeys"
        description="They work everywhere, even in a full-screen game or with Veil in the tray."
        aside={<SaveIndicator />}
      />
      <ConfigGate>
        {(config, update) => {
          const issues = hotkeyIssues(config.hotkeys, health);
          const isDefault = HOTKEY_FIELDS.every((f) => config.hotkeys[f] === defaultConfig().hotkeys[f]);
          return (
            <PageBody>
              <Section
                title="Shortcuts"
                description="Click a shortcut, then press the keys you want. Esc cancels, Backspace clears."
                action={
                  <Button
                    size="sm"
                    variant="ghost"
                    icon={<RotateCcw />}
                    disabled={isDefault}
                    onClick={() => update((c) => (c.hotkeys = defaultConfig().hotkeys))}
                  >
                    Reset all
                  </Button>
                }
              >
                <Card>
                  {HOTKEY_FIELDS.map((field) => {
                    const Icon = ICONS[field];
                    const list = issues[field];
                    const hasError = list.some((i) => i.level === "error");
                    return (
                      <SettingRow
                        key={field}
                        icon={<Icon className={field === "panic" ? "text-danger" : undefined} />}
                        title={HOTKEY_COPY[field].name}
                        description={HOTKEY_COPY[field].description}
                        control={({ descId }) => (
                          <HotkeyRecorder
                            label={HOTKEY_COPY[field].name}
                            value={config.hotkeys[field]}
                            invalid={hasError}
                            describedBy={list.length > 0 ? `${descId} hk-issues-${field}` : descId}
                            onChange={(v) => update((c) => (c.hotkeys[field] = v))}
                          />
                        )}
                      >
                        {list.length > 0 && (
                          <ul id={`hk-issues-${field}`} className="mt-1.5 space-y-0.5">
                            {list.map((issue) => (
                              <li
                                key={issue.message}
                                className={cn("flex items-center gap-1.5 text-xs", issue.level === "error" ? "text-danger" : "text-warn")}
                              >
                                <span className="size-1 rounded-full bg-current" aria-hidden="true" />
                                {/* Not by colour alone: the word comes first. */}
                                <span className={issue.level === "error" ? "font-semibold" : "sr-only"}>
                                  {issue.level === "error" ? "Can't use this: " : "Warning: "}
                                </span>
                                {issue.message}
                              </li>
                            ))}
                          </ul>
                        )}
                      </SettingRow>
                    );
                  })}
                </Card>
              </Section>
              <p className="px-1 text-sm text-fg-3">
                Drag a box has no shortcut of its own. Use it from Home while you're protecting.
              </p>
            </PageBody>
          );
        }}
      </ConfigGate>
    </>
  );
}

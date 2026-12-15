import { Download, Gift, LogIn, LogOut, Monitor, Power, PowerOff, RefreshCw, Sparkles, Wand2, X } from "lucide-react";
import type { Theme } from "@shared/config";
import { ConfigGate } from "@/components/ConfigGate";
import { SaveIndicator } from "@/components/shell/SaveIndicator";
import { Button } from "@/components/ui/button";
import { Card, PageBody, PageHeader, Section, SettingRow } from "@/components/ui/layout";
import { SwitchRow } from "@/components/ui/rows";
import { Segmented } from "@/components/ui/segmented";
import { showWhatsNew } from "@/lib/changelog";
import { THEME_COPY, TURN_OFF_COPY, UPDATE_COPY, WHATS_NEW_COPY } from "@/lib/copy";
import { useNav } from "@/lib/nav";
import { askTurnOff } from "@/lib/power";
import { checkBusy, updateLine, useUpdates } from "@/lib/updates";
import { useHost } from "@/store/react";

type MotionPref = "system" | "reduce" | "full";

/** Veil's own updates: the setting, Check now / Restart now, and What's new. */
function Updates({ auto, setAuto }: { auto: boolean; setAuto: (on: boolean) => void }) {
  const { status, check, restart, restarting, canRestart } = useUpdates();
  const C = UPDATE_COPY;
  const ready = status?.state === "ready";
  const percent = status?.state === "downloading" && status.percent !== null ? ` ${status.percent}%` : "";
  return (
    <Section title={C.section}>
      <Card>
        <SwitchRow
          icon={<RefreshCw />}
          title={C.auto.title}
          description={auto ? C.auto.on : C.auto.off}
          checked={auto}
          onChange={setAuto}
        />
        <SettingRow
          icon={<Download />}
          title={C.check.title}
          description={status ? C.check.version(status.current) : undefined}
          control={
            ready ? (
              <div className="flex flex-col items-end gap-1">
                <Button variant="primary" loading={restarting} disabled={!canRestart} onClick={() => void restart()}>
                  {C.ready.restart}
                </Button>
                {!canRestart && <span className="text-xs text-fg-2">{C.ready.busy}</span>}
              </div>
            ) : (
              <Button loading={checkBusy(status)} disabled={!status?.supported} onClick={() => void check()}>
                {C.check.button}
              </Button>
            )
          }
        >
          <div className="mt-1 min-h-5 text-sm text-fg-2" aria-live="polite">
            {status && updateLine(status)}
            {percent && (
              <span className="tabular" aria-hidden="true">
                {percent}
              </span>
            )}
          </div>
        </SettingRow>
        <SettingRow
          icon={<Gift />}
          title={WHATS_NEW_COPY.row.title}
          description={WHATS_NEW_COPY.row.description}
          control={<Button onClick={showWhatsNew}>{WHATS_NEW_COPY.row.button}</Button>}
        />
      </Card>
    </Section>
  );
}

export function General() {
  const { openWelcome } = useNav();
  const host = useHost();
  return (
    <>
      <PageHeader title="General" description="Startup, the tray, and how the Veil app looks." aside={<SaveIndicator />} />
      <ConfigGate>
        {(config, update) => {
          const motionPref: MotionPref = config.app.reduceMotion === null ? "system" : config.app.reduceMotion ? "reduce" : "full";
          return (
            <PageBody>
              <Section title="Veil">
                <Card>
                  <SwitchRow
                    icon={<Power />}
                    title="Veil is on"
                    description="When off, Veil won't step in when you Go Live in Discord. You can still start protection here."
                    checked={config.enabled}
                    onChange={(on) => update((c) => (c.enabled = on))}
                  />
                  <SettingRow
                    icon={<PowerOff />}
                    title={TURN_OFF_COPY.row.title}
                    description={TURN_OFF_COPY.row.description}
                    control={<Button onClick={askTurnOff}>{TURN_OFF_COPY.row.button}</Button>}
                  />
                  <SwitchRow
                    icon={<LogIn />}
                    title="Start with Windows"
                    description="Veil waits quietly in the tray, ready for your next stream."
                    checked={config.app.launchAtLogin}
                    onChange={(on) => update((c) => (c.app.launchAtLogin = on))}
                  />
                  <SwitchRow
                    icon={<X />}
                    title="Closing keeps Veil in the tray"
                    description="Hotkeys and Discord protection keep working. Quit from the tray icon."
                    checked={config.app.closeToTray}
                    onChange={(on) => update((c) => (c.app.closeToTray = on))}
                  />
                </Card>
              </Section>

              <Section title="The Veil app">
                <Card>
                  <SettingRow
                    icon={<Monitor />}
                    title="Theme"
                    description="System follows your Windows setting."
                    control={
                      <Segmented<Theme>
                        label="Theme"
                        value={config.app.theme}
                        onChange={(t) => update((c) => (c.app.theme = t))}
                        options={(["system", "dark", "light"] as Theme[]).map((t) => ({ value: t, label: THEME_COPY[t] }))}
                      />
                    }
                  />
                  <SettingRow
                    icon={<Sparkles />}
                    title="Motion"
                    description="Reduce swaps movement for simple fades."
                    control={
                      <Segmented<MotionPref>
                        label="Motion"
                        value={motionPref}
                        onChange={(m) => update((c) => (c.app.reduceMotion = m === "system" ? null : m === "reduce"))}
                        options={[
                          { value: "system", label: "Like Windows" },
                          { value: "reduce", label: "Reduce" },
                          { value: "full", label: "Full" },
                        ]}
                      />
                    }
                  />
                </Card>
              </Section>
              <Updates auto={config.app.autoUpdate ?? true} setAuto={(on) => update((c) => (c.app.autoUpdate = on))} />
              <Section title="Setup">
                <Card>
                  <SettingRow
                    icon={<Wand2 />}
                    title="Run the one-minute setup again"
                    description="Walk through what to hide and how careful, your words, hide style, Discord and a practice run."
                    control={<Button onClick={openWelcome}>Open setup</Button>}
                  />
                  <SettingRow
                    icon={<LogOut />}
                    title={TURN_OFF_COPY.quit.title}
                    description={TURN_OFF_COPY.quit.description}
                    control={
                      <Button variant="ghost" onClick={() => host.quit()}>
                        {TURN_OFF_COPY.quit.button}
                      </Button>
                    }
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

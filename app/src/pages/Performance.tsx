import { useState } from "react";
import { Cpu, Film, Gamepad2, Gauge, SkipForward } from "lucide-react";
import { ConfigGate } from "@/components/ConfigGate";
import { PerfCard } from "@/components/reports/HomeCards";
import { SaveIndicator } from "@/components/shell/SaveIndicator";
import { Button } from "@/components/ui/button";
import { Card, PageBody, PageHeader, Section, SettingRow } from "@/components/ui/layout";
import { Dialog } from "@/components/ui/overlay";
import { SwitchRow } from "@/components/ui/rows";
import { Segmented } from "@/components/ui/segmented";
import { gameModeCopy, motionCheckCopy, SKIP_MOVING_PICTURES_CONFIRM, skipMovingPicturesCopy } from "@/lib/copy";

/** How much of the PC Veil uses, and how it treats games and videos. */
export function Performance() {
  const [confirmSkipOpen, setConfirmSkipOpen] = useState(false);
  return (
    <>
      <PageHeader title="Performance" description="How much of your PC Veil uses while it protects, and how it treats games and videos." aside={<SaveIndicator />} />
      <ConfigGate>
        {(config, update) => (
          <PageBody>
              <Section title="Load" description="None of these switch a check off.">
                <div className="mb-3">
                  <PerfCard detailed />
                </div>
                <Card>
                  <SettingRow
                    icon={<Gauge />}
                    title="Frame rate limit"
                    description={
                      config.performance.maxFps === 0
                        ? "Veil keeps up with your display. Uses the most CPU and GPU on fast monitors."
                        : `Veil captures, checks and shows viewers at most ${config.performance.maxFps} frames a second. Lower is lighter.`
                    }
                    control={
                      <Segmented
                        label="Frame rate limit"
                        value={String(config.performance.maxFps)}
                        onChange={(v) => update((c) => (c.performance.maxFps = Number(v)))}
                        options={[
                          { value: "30", label: "30" },
                          { value: "60", label: "60" },
                          { value: "120", label: "120" },
                          { value: "0", label: "Display" },
                        ]}
                      />
                    }
                  />
                  <SettingRow
                    icon={<Film />}
                    title="Video, games and animations"
                    description={motionCheckCopy(config.performance.motionCheckMs, config.strictness)}
                    control={
                      <Segmented
                        label="How often moving pictures are read"
                        value={String(config.performance.motionCheckMs)}
                        onChange={(v) => update((c) => (c.performance.motionCheckMs = Number(v)))}
                        options={[
                          { value: "1000", label: "1×/s" },
                          { value: "500", label: "2×/s" },
                          { value: "250", label: "4×/s" },
                          { value: "0", label: "Always" },
                        ]}
                      />
                    }
                  />
                  <SettingRow
                    icon={<Cpu />}
                    title="Text reading threads"
                    description={
                      config.performance.ocrThreads === 0
                        ? "Veil picks for your CPU. Fewer threads leave more of it free for games, but big screen changes take longer to check."
                        : `Up to ${config.performance.ocrThreads} of your CPU's threads read text at once. Fewer leave more free for games, but big screen changes take longer to check.`
                    }
                    control={
                      <Segmented
                        label="Text reading threads"
                        value={String(config.performance.ocrThreads)}
                        onChange={(v) => update((c) => (c.performance.ocrThreads = Number(v)))}
                        options={[
                          { value: "0", label: "Auto" },
                          { value: "1", label: "1" },
                          { value: "2", label: "2" },
                          { value: "3", label: "3" },
                          { value: "4", label: "4" },
                        ]}
                      />
                    }
                  />
                </Card>
              </Section>

              <Section title="Games and videos" description="Lighter on your PC while you play. Nothing drawn over a game or video is ever skipped.">
                <Card>
                  <SwitchRow
                    icon={<Gamepad2 />}
                    title="Game mode"
                    description={gameModeCopy(config.game, config.performance.motionCheckMs, config.strictness)}
                    checked={config.game.mode}
                    onChange={(on) => update((c) => (c.game.mode = on))}
                  />
                  <SwitchRow
                    icon={<SkipForward />}
                    title="Skip videos and gameplay"
                    description={skipMovingPicturesCopy(config.game.skipMovingPictures, config.strictness)}
                    checked={config.game.skipMovingPictures && config.strictness !== "paranoid"}
                    disabled={config.strictness === "paranoid"}
                    onChange={(on) => {
                      if (!on) update((c) => (c.game.skipMovingPictures = false));
                      else setConfirmSkipOpen(true);
                    }}
                  />
                </Card>
              </Section>

              <Dialog
                open={confirmSkipOpen}
                onOpenChange={setConfirmSkipOpen}
                title={SKIP_MOVING_PICTURES_CONFIRM.title}
                description={SKIP_MOVING_PICTURES_CONFIRM.description}
                footer={
                  <>
                    <Button variant="ghost" onClick={() => setConfirmSkipOpen(false)}>
                      Keep reading them
                    </Button>
                    <Button
                      variant="danger"
                      onClick={() => {
                        update((c) => (c.game.skipMovingPictures = true));
                        setConfirmSkipOpen(false);
                      }}
                    >
                      Skip them
                    </Button>
                  </>
                }
              />
          </PageBody>
        )}
      </ConfigGate>
    </>
  );
}

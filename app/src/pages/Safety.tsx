import { useState } from "react";
import { ArrowUpToLine, Gauge, Hourglass, ScanSearch, ShieldAlert, ShieldOff, Siren, Snowflake, Timer } from "lucide-react";
import { MAX_DELAY_MS, type PanicMode } from "@shared/config";
import { ConfigGate } from "@/components/ConfigGate";
import { PauseScreenSection } from "@/components/PauseScreen";
import { SaveIndicator } from "@/components/shell/SaveIndicator";
import { Button } from "@/components/ui/button";
import { Card, PageBody, PageHeader, Section, SettingRow } from "@/components/ui/layout";
import { Dialog, Slider } from "@/components/ui/overlay";
import { SwitchRow } from "@/components/ui/rows";
import { Segmented } from "@/components/ui/segmented";
import { PANIC_COPY, SAFE_START_COPY, STRICTNESS_COPY } from "@/lib/copy";
import { minutesLabel, PROTECTION_OFF_CHOICES } from "@/lib/live";
import { defaultHoldback } from "@/store/configEdit";

/** What viewers see when something goes wrong, and the checks around going live. */
export function Safety() {
  const [confirmFailOpen, setConfirmFailOpen] = useState(false);
  return (
    <>
      <PageHeader title="Stream safety" description="What viewers see when you hit panic or pause, before you go live, and if Veil runs into trouble." aside={<SaveIndicator />} />
      <ConfigGate>
        {(config, update) => {
          const holdbackDefault = defaultHoldback(config.strictness);
          const { holdbackMs, adaptiveDelay, maxDelayMs } = config.stream;
          const longest = Math.max(holdbackMs, maxDelayMs);
          return (
            <PageBody>
              <Section title="If something goes wrong" description="Viewers get a covered, frozen or black frame, never your raw screen.">
                <Card>
                  <SwitchRow
                    icon={<ShieldAlert />}
                    title="Fail closed"
                    description={
                      config.stream.failClosed
                        ? "If Veil stalls or crashes mid-stream, viewers get a black screen. Recommended."
                        : "If Veil stalls, viewers keep seeing the last protected frame. Your raw screen is still never shown."
                    }
                    checked={config.stream.failClosed}
                    onChange={(on) => {
                      if (on) update((c) => (c.stream.failClosed = true));
                      else setConfirmFailOpen(true);
                    }}
                  />
                  <SettingRow
                    icon={<Siren />}
                    title="Panic shows"
                    description={PANIC_COPY[config.stream.panicMode].description}
                    control={
                      <Segmented<PanicMode>
                        label="Panic shows"
                        value={config.stream.panicMode}
                        onChange={(m) => update((c) => (c.stream.panicMode = m))}
                        options={[
                          { value: "black", label: <><span className="size-3 rounded-[3px] bg-black ring-1 ring-line-strong" />Black</> },
                          { value: "freeze", label: <><Snowflake />Freeze</> },
                        ]}
                      />
                    }
                  />
                  <SettingRow
                    icon={<Timer />}
                    title="Safety hold-back"
                    description={
                      adaptiveDelay
                        ? `Frames wait at least ${holdbackMs} ms so checks finish before viewers see them. Stream sound isn't held back, so viewers hear it about that much sooner. ${STRICTNESS_COPY[config.strictness].name} suggests ${holdbackDefault} ms.`
                        : `Frames wait ${holdbackMs} ms so checks finish before viewers see them. Stream sound isn't held back, so viewers hear it about that much sooner. ${STRICTNESS_COPY[config.strictness].name} suggests ${holdbackDefault} ms.`
                    }
                    control={
                      <div className="w-56 pt-4">
                        <Slider
                          label="Safety hold-back"
                          min={0}
                          max={MAX_DELAY_MS}
                          step={10}
                          value={holdbackMs}
                          valueText={`${holdbackMs} milliseconds`}
                          onChange={(v) =>
                            update((c) => {
                              c.stream.holdbackMs = v;
                              // The longest delay is never shorter than the shortest.
                              if (c.stream.maxDelayMs < v) c.stream.maxDelayMs = v;
                            })
                          }
                          marks={[
                            { value: 0, label: "Snappy" },
                            { value: MAX_DELAY_MS, label: "Safest" },
                          ]}
                        />
                      </div>
                    }
                  />
                  <SwitchRow
                    icon={<Gauge />}
                    title="Stretch the delay when checks are slow"
                    description={
                      adaptiveDelay
                        ? `When your PC is busy and checks take longer, frames wait longer too (up to ${longest} ms) so they still finish in time. The delay eases back down once things are quick again. It costs no extra CPU.`
                        : `Frames always wait ${holdbackMs} ms, even when a check takes longer. Something new on screen can then show for a moment before it's covered.`
                    }
                    checked={adaptiveDelay}
                    onChange={(on) => update((c) => (c.stream.adaptiveDelay = on))}
                  />
                  {adaptiveDelay && (
                    <SettingRow
                      icon={<ArrowUpToLine />}
                      title="Longest delay"
                      description={`The delay never grows past ${longest} ms. If a check takes longer still, new windows and pop-ups stay covered as “checking” until it lands.`}
                      control={
                        <div className="w-56 pt-4">
                          <Slider
                            label="Longest delay"
                            min={0}
                            max={MAX_DELAY_MS}
                            step={10}
                            value={longest}
                            valueText={`${longest} milliseconds`}
                            onChange={(v) => update((c) => (c.stream.maxDelayMs = Math.max(v, c.stream.holdbackMs)))}
                            marks={[
                              { value: 0, label: "Shortest" },
                              { value: MAX_DELAY_MS, label: "1 s" },
                            ]}
                          />
                        </div>
                      }
                    />
                  )}
                </Card>
              </Section>

              <Section title={SAFE_START_COPY.section} description={SAFE_START_COPY.sectionDescription}>
                <Card>
                  <SwitchRow
                    icon={<ScanSearch />}
                    title={SAFE_START_COPY.check.title}
                    description={config.stream.safeStart ? SAFE_START_COPY.check.on : SAFE_START_COPY.check.off}
                    checked={config.stream.safeStart}
                    onChange={(on) => update((c) => (c.stream.safeStart = on))}
                  />
                  <SwitchRow
                    icon={<Hourglass />}
                    title={SAFE_START_COPY.hold.title}
                    description={config.stream.safeStart ? SAFE_START_COPY.hold.description : SAFE_START_COPY.hold.needsCheck}
                    checked={config.stream.safeStart && config.stream.holdUntilClean}
                    disabled={!config.stream.safeStart}
                    onChange={(on) => update((c) => (c.stream.holdUntilClean = on))}
                  />
                </Card>
              </Section>

              <PauseScreenSection config={config} update={update} />

              <Section title="Protection off" description="Live controls turn protection off for a while when you need to show everything.">
                <Card>
                  <SettingRow
                    icon={<ShieldOff />}
                    title="Lasts"
                    description={`Unless you pick a time, protection stays off for ${minutesLabel(config.stream.protectionOffMinutes)}. It always turns back on by itself, and when the stream ends.${config.strictness === "paranoid" ? " On Paranoid, Veil asks you first." : ""}`}
                    control={
                      <Segmented
                        label="Protection off lasts"
                        value={String(config.stream.protectionOffMinutes)}
                        onChange={(v) => update((c) => (c.stream.protectionOffMinutes = Number(v)))}
                        options={[
                          ...(PROTECTION_OFF_CHOICES as readonly number[]).includes(config.stream.protectionOffMinutes)
                            ? []
                            : [{ value: String(config.stream.protectionOffMinutes), label: `${config.stream.protectionOffMinutes}m` }],
                          ...PROTECTION_OFF_CHOICES.map((m) => ({ value: String(m), label: m === 60 ? "1h" : `${m}m` })),
                        ]}
                      />
                    }
                  />
                </Card>
              </Section>

              <Dialog
                open={confirmFailOpen}
                onOpenChange={setConfirmFailOpen}
                title="Turn off fail closed?"
                description="If Veil stalls mid-stream, viewers would keep seeing the last protected frame instead of a black screen. That frame might be out of date, but your raw screen is still never shown."
                footer={
                  <>
                    <Button variant="ghost" onClick={() => setConfirmFailOpen(false)}>
                      Keep it on
                    </Button>
                    <Button
                      variant="danger"
                      onClick={() => {
                        update((c) => (c.stream.failClosed = false));
                        setConfirmFailOpen(false);
                      }}
                    >
                      Turn off
                    </Button>
                  </>
                }
              />
            </PageBody>
          );
        }}
      </ConfigGate>
    </>
  );
}

import type { ReactNode } from "react";
import { motion } from "motion/react";
import { Ban, Bug, Code, Eye, FolderOpen, HardDrive, ShieldCheck, WifiOff } from "lucide-react";
import { ConfigGate } from "@/components/ConfigGate";
import { LogoMark } from "@/components/VeilMark";
import { Button } from "@/components/ui/button";
import { Card, PageBody, PageHeader, Section } from "@/components/ui/layout";
import { SwitchRow } from "@/components/ui/rows";
import type { ExternalTarget } from "@/engine/types";
import { itemVariants, listVariants } from "@/lib/motion";
import { useHost, useStore, useVeil } from "@/store/react";

// Plain-English summary of PRIVACY.md. Keep the two in step.
const EXPLAINER: { icon: ReactNode; title: string; points: string[] }[] = [
  {
    icon: <Eye />,
    title: "What Veil looks at",
    points: [
      "The screen or window you share, only while you're protecting or practising.",
      "Text on it, read on your PC by Windows' own text recognition.",
      "Which apps are open and your browser's address, so your rules work.",
      "Parts of Discord's window (DMs, invites, account details), so it can hide them.",
    ],
  },
  {
    icon: <ShieldCheck />,
    title: "What it does with it",
    points: [
      "Decides what to cover, covers it, and forgets it.",
      "Screen text is never saved, never logged and never sent anywhere.",
      "It only counts what it hid, like “3 hidden: 2 emails, 1 password”.",
    ],
  },
  {
    icon: <Ban />,
    title: "What it never does",
    points: [
      "Send anything about you. No account, no analytics, no tracking. It works offline.",
      "Upload crash reports. Even when they're on, they stay on this PC.",
      "Let anyone else control it. Viewers can't change or turn off Veil.",
    ],
  },
];

function StoredRow({ what, where, target }: { what: string; where: string; target?: ExternalTarget }) {
  const host = useHost();
  const store = useStore();
  return (
    <div className="flex items-center gap-4 px-4 py-3 [&+&]:border-t [&+&]:border-line">
      <div className="min-w-0 flex-1">
        <div className="text-base font-medium text-fg">{what}</div>
        <code className="mt-0.5 block truncate font-mono text-xs text-fg-2" data-selectable>
          {where}
        </code>
      </div>
      {target && (
        <Button
          size="sm"
          variant="ghost"
          icon={<FolderOpen />}
          aria-label={`Open the folder for ${what.toLowerCase()}`}
          onClick={() =>
            void host.openExternal(target).catch((e: { message?: string }) => store.toast({ level: "info", title: e.message ?? "Couldn't open that folder" }))
          }
        >
          Open
        </Button>
      )}
    </div>
  );
}

export function Privacy() {
  const host = useHost();
  const engineVersion = useVeil((s) => s.connection.engineVersion);
  return (
    <>
      <PageHeader title="Privacy & about" description="Veil sees your screen so it can protect it. Here's exactly what that means." />
      <PageBody>
        <motion.div variants={itemVariants} className="mb-7 flex items-center gap-4 rounded-2xl border border-line bg-surface p-5 shadow-card">
          <span className="grid size-11 shrink-0 place-items-center rounded-xl bg-ok-soft text-ok">
            <WifiOff className="size-5" aria-hidden="true" />
          </span>
          <div>
            <div className="font-display text-xl font-semibold text-fg">Nothing about you leaves your PC.</div>
            <div className="mt-0.5 text-sm text-fg-2">
              Everything happens on this computer. The one thing Veil asks the internet is whether GitHub has a new version of Veil, and you
              can turn that off in General.
            </div>
          </div>
        </motion.div>

        <Section>
          <motion.div variants={listVariants} initial="hidden" animate="show" className="grid grid-cols-3 gap-3">
            {EXPLAINER.map((block) => (
              <motion.div key={block.title} variants={itemVariants}>
                <Card className="h-full p-4">
                  <div className="flex items-center gap-2 text-fg [&_svg]:size-4 [&_svg]:text-accent">
                    {block.icon}
                    <h2 className="text-sm font-semibold">{block.title}</h2>
                  </div>
                  <ul className="mt-3 space-y-2">
                    {block.points.map((p) => (
                      <li key={p} className="flex gap-2 text-sm text-fg-2">
                        <span className="mt-[7px] size-1 shrink-0 rounded-full bg-fg-3" aria-hidden="true" />
                        {p}
                      </li>
                    ))}
                  </ul>
                </Card>
              </motion.div>
            ))}
          </motion.div>
        </Section>

        <Section title="What's kept on this PC" description="Only your Windows account can read these.">
          <Card>
            <StoredRow what="Your settings, word lists and rules" where="%APPDATA%\Veil\config.json" target="config_folder" />
            <StoredRow
              what="Your secrets vault, locked with Windows' encryption for your account and this PC (if you use it)"
              where="%LOCALAPPDATA%\Veil\vault.dat"
            />
            <StoredRow what="Technical logs (errors and timings, never screen content)" where="%LOCALAPPDATA%\Veil\logs" target="logs_folder" />
            <StoredRow what="Stream reports (kinds, counts and times, never screen content)" where="%LOCALAPPDATA%\Veil\reports" />
            <StoredRow what="The lifetime counter" where="%LOCALAPPDATA%\Veil\lifetime.json" />
            <StoredRow what="Which Discord installs you turned Veil on for" where="%LOCALAPPDATA%\Veil\integrations.json" />
            <StoredRow what="Your PIN, scrambled so it can't be read back (only if you set one)" where="%LOCALAPPDATA%\Veil\lock.json" />
            <StoredRow what="A downloaded update, until it's installed" where="%LOCALAPPDATA%\Veil\updates" />
          </Card>
        </Section>

        <ConfigGate>
          {(config, update) => (
            <Section title="Crash reports">
              <Card>
                <SwitchRow
                  icon={<Bug />}
                  title="Save crash reports on this PC"
                  description="Off by default. Reports never include screen content and are never uploaded. You decide if you share one."
                  checked={config.crashReports}
                  onChange={(on) => update((c) => (c.crashReports = on))}
                />
              </Card>
            </Section>
          )}
        </ConfigGate>

        <Section title="About">
          <Card>
            <div className="flex items-center gap-4 px-4 py-4">
              <LogoMark size={36} />
              <div className="min-w-0 flex-1">
                <div className="text-base font-semibold text-fg">Veil</div>
                <div className="tabular text-sm text-fg-2">
                  App {__APP_VERSION__}
                  {engineVersion ? ` · Engine ${engineVersion}` : ""}
                </div>
              </div>
              <Button size="sm" icon={<Code />} onClick={() => void host.openExternal("github").catch(() => {})}>
                Source code
              </Button>
            </div>
            <div className="flex items-center gap-2 border-t border-line px-4 py-3 text-sm text-fg-2">
              <HardDrive className="size-4 text-fg-3" aria-hidden="true" />
              Open source under the MIT licence, so anyone can check everything on this page in the code.
            </div>
          </Card>
        </Section>
      </PageBody>
    </>
  );
}

import { useState } from "react";
import { DropdownMenu as M } from "radix-ui";
import { FlaskConical } from "lucide-react";
import type { MockEngine } from "@/engine/mock";
import type { MockHost } from "@/engine/mockHost";
import { showWhatsNew } from "@/lib/changelog";
import { useHost, useStore } from "@/store/react";

const ITEM =
  "flex h-8 cursor-default select-none items-center rounded-md px-2.5 text-sm text-fg outline-none data-[highlighted]:bg-surface-2";

/**
 * Dev-only menu shown when the UI runs against the in-memory mock engine.
 * Lets you push the UI into states that are hard to reach by hand.
 */
export function MockMenu() {
  const store = useStore();
  const host = useHost();
  const [crash, setCrash] = useState(false);
  const engine = (store.transport as { engine?: MockEngine }).engine;
  if (crash) throw new Error("Crash requested from the mock menu");
  if (!engine) return null;
  const d = engine.debug;
  const h = (host as Partial<MockHost>).debug;
  const hostItems: [string, () => void][] = h
    ? [
        ["Update ready", h.updateReady],
        ["Update check fails", h.updateCheckFails],
      ]
    : [];
  const items: [string, () => void][] = [
    ["Simulate Discord Go Live", d.goLiveDiscord],
    ["End the stream", d.endSession],
    ["Discord: show a DM", d.showDiscordDm],
    ["Not sure about 3 things", d.notSure],
    ["Hotkey: panic", d.hotkey],
    ["Safety cover on", () => d.setFailsafe(true)],
    ["Safety cover off", () => d.setFailsafe(false)],
    ["Health problem on", () => d.setHealthProblem(true)],
    ["Health problem off", () => d.setHealthProblem(false)],
    ["Vault: locked elsewhere", () => d.setVaultStatus("locked")],
    ["Engine disconnects", d.disconnect],
    ["Engine missing", d.engineMissing],
    ["Reconnect engine", d.reconnect],
    ["PIN: unlock runs out", () => (d.expireUnlock(), void store.refreshLock())],
    ["Run setup again", d.resetSetup],
    ...hostItems,
    ["What's new", showWhatsNew],
    ["Crash this window", () => setCrash(true)],
  ];
  return (
    <M.Root>
      <M.Trigger
        className="mr-2 inline-flex h-6 items-center gap-1.5 rounded-full border border-dashed border-line-strong px-2.5 text-2xs font-semibold uppercase tracking-wider text-fg-3 hover:text-fg-2"
        aria-label="Mock engine controls"
      >
        <FlaskConical className="size-3" aria-hidden="true" />
        Mock
      </M.Trigger>
      <M.Portal>
        <M.Content align="end" sideOffset={6} className="z-50 min-w-56 rounded-lg border border-line bg-solid p-1 shadow-pop">
          <M.Label className="px-2.5 pb-1 pt-1.5 text-2xs font-semibold uppercase tracking-wider text-fg-3">Mock engine</M.Label>
          {items.map(([label, run]) => (
            <M.Item key={label} className={ITEM} onSelect={run}>
              {label}
            </M.Item>
          ))}
        </M.Content>
      </M.Portal>
    </M.Root>
  );
}

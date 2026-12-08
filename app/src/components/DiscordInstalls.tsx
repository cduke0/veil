import { motion } from "motion/react";
import { MessageSquare, RefreshCw, RotateCw, Wrench } from "lucide-react";
import type { DiscordIntegration } from "@/engine/types";
import { Button } from "@/components/ui/button";
import { Badge, EmptyState, ErrorState, Skeleton } from "@/components/ui/feedback";
import { Card } from "@/components/ui/layout";
import { Switch } from "@/components/ui/switch";
import { OTHER_MOD_NAMES } from "@/lib/copy";
import { refocusIfLost } from "@/lib/focus";
import { itemVariants, listVariants } from "@/lib/motion";
import { installStatus, needsRestart, veilLoadedIn, type useIntegrations } from "@/lib/useIntegrations";
import { useVeil } from "@/store/react";

type Integrations = ReturnType<typeof useIntegrations>;

function InstallRow({ install, api }: { install: DiscordIntegration; api: Integrations }) {
  const busy = api.busy[install.channel];
  const health = useVeil((s) => s.health);
  const st = installStatus(install);
  const loaded = install.running && veilLoadedIn(install, health);
  const restart = needsRestart(install, health);
  const needsRepair = install.enabled && install.coreFound && (!install.injected || !install.loaderValid);
  // Repair and Restart go away once done; focus then moves to the switch.
  const switchId = `discord-install-${install.channel}`;
  return (
    <motion.li variants={itemVariants} className="flex items-center gap-3.5 px-4 py-3.5 [&+&]:border-t [&+&]:border-line">
      <span className="grid size-9 shrink-0 place-items-center rounded-lg bg-[#5865f2]/15 text-[#7983f5]">
        <MessageSquare className="size-[18px]" aria-hidden="true" />
      </span>
      <div className="min-w-0 flex-1">
        <div className="flex flex-wrap items-center gap-2">
          <span className="text-base font-semibold text-fg">{install.name}</span>
          <span className="tabular text-xs text-fg-3">{install.version}</span>
          <Badge tone={st.tone}>{st.label}</Badge>
          {install.running && <Badge tone={loaded ? "ok" : "neutral"}>{loaded ? "Running with Veil" : "Running"}</Badge>}
        </div>
        <div className="mt-1 flex flex-wrap items-center gap-1.5 text-xs text-fg-2">
          {install.otherMods.length === 0 ? (
            <span>No other mods</span>
          ) : (
            <>
              <span>Works alongside</span>
              {install.otherMods.map((m) => (
                <Badge key={m} tone="accent">
                  {OTHER_MOD_NAMES[m] ?? m}
                </Badge>
              ))}
            </>
          )}
        </div>
      </div>
      <div className="flex shrink-0 items-center gap-1.5">
        {needsRepair && (
          <Button
            size="sm"
            icon={<Wrench />}
            loading={busy === "repair"}
            aria-label={`Repair ${install.name}`}
            onClick={() => void api.repair(install).finally(() => refocusIfLost(() => document.getElementById(switchId)))}
          >
            Repair
          </Button>
        )}
        {restart && (
          <Button
            size="sm"
            variant="ghost"
            icon={<RotateCw />}
            loading={busy === "restart"}
            aria-label={`Restart ${install.name}`}
            onClick={() => void api.restart(install).finally(() => refocusIfLost(() => document.getElementById(switchId)))}
          >
            Restart Discord
          </Button>
        )}
        <Switch
          id={switchId}
          label={`Use Veil in ${install.name}`}
          checked={install.enabled}
          disabled={!install.coreFound || busy === "toggle"}
          onChange={(on) => void api.setEnabled(install, on)}
        />
      </div>
    </motion.li>
  );
}

/** Every Discord install Veil found, with its status and the mods it shares with. */
export function DiscordInstalls({ api }: { api: Integrations }) {
  const { load } = api;
  if (load.state === "loading") {
    return (
      <Card className="space-y-3 p-4" aria-busy="true">
        <Skeleton className="h-10" />
        <Skeleton className="h-10" />
      </Card>
    );
  }
  if (load.state === "error") {
    return (
      <Card>
        <ErrorState message={load.message} onRetry={api.refresh} />
      </Card>
    );
  }
  if (load.installs.length === 0) {
    return (
      <Card>
        <EmptyState
          icon={<MessageSquare />}
          title="No Discord on this PC"
          action={
            <Button size="sm" icon={<RefreshCw />} onClick={api.refresh}>
              Look again
            </Button>
          }
        >
          Veil looks for Discord, PTB, Canary and Development. You can still share Veil's protected window in Discord by hand.
        </EmptyState>
      </Card>
    );
  }
  return (
    <Card>
      <motion.ul variants={listVariants} initial="hidden" animate="show">
        {load.installs.map((i) => (
          <InstallRow key={i.channel} install={i} api={api} />
        ))}
      </motion.ul>
    </Card>
  );
}

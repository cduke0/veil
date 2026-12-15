import type { ReactNode } from "react";
import { PlugZap, Power } from "lucide-react";
import type { Config } from "@shared/config";
import { TurnOnButton } from "@/components/TurnOffDialog";
import { EmptyState, Skeleton } from "@/components/ui/feedback";
import { TURN_OFF_COPY } from "@/lib/copy";
import { useStore, useVeil } from "@/store/react";

export type UpdateConfig = (mutate: (draft: Config) => void) => void;

/** Loading and offline states for pages that edit the config. */
export function ConfigGate({ children }: { children: (config: Config, update: UpdateConfig) => ReactNode }) {
  const store = useStore();
  const config = useVeil((s) => s.config);
  const connection = useVeil((s) => s.connection);
  if (config) return <>{children(config, (m) => store.updateConfig(m))}</>;
  if (connection.state === "connecting") {
    return (
      <div className="space-y-3" role="status" aria-busy="true">
        <span className="sr-only">Loading your settings…</span>
        <Skeleton className="h-16 rounded-xl" />
        <Skeleton className="h-40 rounded-xl" />
        <Skeleton className="h-28 rounded-xl" />
      </div>
    );
  }
  if (connection.state === "off") {
    return (
      <EmptyState icon={<Power />} title={TURN_OFF_COPY.off.title} action={<TurnOnButton />}>
        {TURN_OFF_COPY.off.settings}
      </EmptyState>
    );
  }
  return (
    <EmptyState icon={<PlugZap />} title="Your settings live in Veil's engine">
      {connection.message ?? "It isn't running right now. Veil keeps trying to start it, and your settings will appear here."}
    </EmptyState>
  );
}

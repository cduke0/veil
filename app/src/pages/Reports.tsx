import { useCallback, useEffect, useState } from "react";
import { ChartColumn, MessageSquare, RotateCcw, ShieldCheck, Trash2 } from "lucide-react";
import { REPORTS_KEEP_RANGE } from "@shared/config";
import type { ReportSummary, StreamReport } from "@shared/protocol";
import { ConfigGate } from "@/components/ConfigGate";
import { LifetimeCard } from "@/components/reports/HomeCards";
import { ReportDetail, ReportList } from "@/components/reports/ReportViews";
import { SaveIndicator } from "@/components/shell/SaveIndicator";
import { Button } from "@/components/ui/button";
import { ErrorState, Skeleton } from "@/components/ui/feedback";
import { Card, PageBody, PageHeader, Section, SettingRow } from "@/components/ui/layout";
import { Dialog } from "@/components/ui/overlay";
import { SwitchRow } from "@/components/ui/rows";
import { Segmented } from "@/components/ui/segmented";
import { toEngineError } from "@/engine/types";
import { useStore, useVeil } from "@/store/react";

/** How many reports "Keep" offers (the current value is added if it's another). */
export const KEEP_CHOICES = [5, 20, 50, 100] as const;

type Load<T> = { state: "loading" } | { state: "ready"; value: T } | { state: "error"; message: string };

export function Reports() {
  const store = useStore();
  const connected = useVeil((s) => s.connection.state === "connected");
  const latest = useVeil((s) => s.lastReport?.id ?? null);
  const [list, setList] = useState<Load<ReportSummary[]>>({ state: "loading" });
  const [open, setOpen] = useState<{ id: string; load: Load<StreamReport> } | null>(null);
  const [confirm, setConfirm] = useState<"clear" | "reset" | "delete" | null>(null);

  const reload = useCallback(() => {
    store
      .call("reports.list", {})
      .then((r) => setList({ state: "ready", value: r.reports }))
      .catch((e) => setList({ state: "error", message: toEngineError(e).message }));
  }, [store]);

  // Load when connected, and again when a new report arrives.
  useEffect(() => {
    if (connected) reload();
  }, [connected, latest, reload]);

  const show = (id: string) => {
    setOpen({ id, load: { state: "loading" } });
    store
      .call("reports.get", { id })
      .then((r) => setOpen((cur) => (cur?.id === id ? { id, load: { state: "ready", value: r } } : cur)))
      .catch((e) => setOpen((cur) => (cur?.id === id ? { id, load: { state: "error", message: toEngineError(e).message } } : cur)));
  };

  const doConfirm = async () => {
    const what = confirm;
    setConfirm(null);
    if (what === "clear") {
      const r = await store.run("reports.clear", {}, "Couldn't delete the reports");
      if (r) store.toast({ level: "success", title: r.deleted ? `Deleted ${r.deleted} ${r.deleted === 1 ? "report" : "reports"}` : "No reports to delete" });
      setOpen(null);
      reload();
    } else if (what === "delete" && open) {
      await store.run("reports.delete", { id: open.id }, "Couldn't delete the report");
      setOpen(null);
      reload();
    } else if (what === "reset") {
      if (await store.run("lifetime.reset", {}, "Couldn't reset the counter")) {
        store.toast({ level: "success", title: "The counter starts again from zero" });
      }
    }
  };

  if (open) {
    return (
      <>
        {open.load.state === "ready" ? (
          <ReportDetail report={open.load.value} onBack={() => setOpen(null)} onDelete={() => setConfirm("delete")} />
        ) : open.load.state === "error" ? (
          <ErrorState message={open.load.message} onRetry={() => show(open.id)} />
        ) : (
          <div className="space-y-3" aria-busy="true">
            <Skeleton className="h-8 w-60" />
            <Skeleton className="h-24" />
            <Skeleton className="h-48" />
          </div>
        )}
        <ConfirmDialog kind={confirm} onCancel={() => setConfirm(null)} onConfirm={() => void doConfirm()} />
      </>
    );
  }

  return (
    <>
      <PageHeader
        title="Stream reports"
        description="What Veil hid in each protected stream, when, and anything that came close. Kept on this PC only."
        aside={<SaveIndicator />}
      />
      <PageBody>
        <Section>
          <LifetimeCard />
        </Section>
        <Section title="Your streams">
          {list.state === "ready" ? (
            <ReportList reports={list.value} onOpen={show} />
          ) : list.state === "error" ? (
            <Card>
              <ErrorState message={list.message} onRetry={reload} />
            </Card>
          ) : (
            <div className="space-y-2" aria-busy="true">
              <Skeleton className="h-[68px]" />
              <Skeleton className="h-[68px]" />
            </div>
          )}
        </Section>
        <ConfigGate>
          {(config, update) => (
            <Section title="Settings" description="Reports hold kinds, counts and times only, never what was on screen. Nothing is ever sent anywhere.">
              <Card>
                <SwitchRow
                  icon={<ChartColumn />}
                  title="Save a report after each stream"
                  description={config.reports.enabled ? `Veil keeps your last ${config.reports.keep}.` : "Off: no new reports. The ones you have stay until you delete them."}
                  checked={config.reports.enabled}
                  onChange={(on) => update((c) => (c.reports.enabled = on))}
                />
                <SettingRow
                  title="Keep"
                  description="The oldest go first."
                  disabled={!config.reports.enabled}
                  control={
                    <Segmented
                      label="Reports to keep"
                      value={String(config.reports.keep)}
                      onChange={(v) => update((c) => (c.reports.keep = Math.min(REPORTS_KEEP_RANGE[1], Math.max(REPORTS_KEEP_RANGE[0], Number(v)))))}
                      options={[
                        ...((KEEP_CHOICES as readonly number[]).includes(config.reports.keep) ? [] : [{ value: String(config.reports.keep), label: String(config.reports.keep) }]),
                        ...KEEP_CHOICES.map((n) => ({ value: String(n), label: String(n), disabled: !config.reports.enabled })),
                      ]}
                    />
                  }
                />
                <SwitchRow
                  icon={<MessageSquare />}
                  title="Summary in Discord"
                  description="When a Go Live ends, a small note in Discord says what Veil hid."
                  checked={config.reports.discordSummary && config.reports.enabled}
                  disabled={!config.reports.enabled}
                  onChange={(on) => update((c) => (c.reports.discordSummary = on))}
                />
                <SwitchRow
                  icon={<ShieldCheck />}
                  title="Lifetime counter"
                  description="A running total of what Veil has hidden, on Home."
                  checked={config.reports.lifetime}
                  onChange={(on) => update((c) => (c.reports.lifetime = on))}
                />
                <SettingRow
                  icon={<RotateCcw />}
                  title="Reset the counter"
                  description="Start the lifetime total again from zero."
                  control={
                    <Button variant="ghost" onClick={() => setConfirm("reset")}>
                      Reset
                    </Button>
                  }
                />
                <SettingRow
                  icon={<Trash2 />}
                  title="Delete all reports"
                  description="Removes every report from this PC. The counter stays."
                  control={
                    <Button variant="danger-soft" onClick={() => setConfirm("clear")}>
                      Delete all
                    </Button>
                  }
                />
              </Card>
            </Section>
          )}
        </ConfigGate>
      </PageBody>
      <ConfirmDialog kind={confirm} onCancel={() => setConfirm(null)} onConfirm={() => void doConfirm()} />
    </>
  );
}

const CONFIRM = {
  clear: { title: "Delete all stream reports?", description: "They're removed from this PC for good. The lifetime counter stays.", action: "Delete all" },
  delete: { title: "Delete this report?", description: "It's removed from this PC for good.", action: "Delete" },
  reset: { title: "Reset the lifetime counter?", description: "The total starts again from zero. Your reports stay.", action: "Reset" },
} as const;

function ConfirmDialog({ kind, onCancel, onConfirm }: { kind: keyof typeof CONFIRM | null; onCancel: () => void; onConfirm: () => void }) {
  const copy = kind ? CONFIRM[kind] : null;
  return (
    <Dialog
      open={copy !== null}
      onOpenChange={(o) => !o && onCancel()}
      title={copy?.title ?? ""}
      description={copy?.description}
      footer={
        <>
          <Button variant="ghost" onClick={onCancel}>
            Cancel
          </Button>
          <Button variant="danger" onClick={onConfirm}>
            {copy?.action ?? "OK"}
          </Button>
        </>
      }
    />
  );
}

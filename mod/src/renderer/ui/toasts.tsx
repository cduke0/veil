// Veil notices inside Discord (warnings and errors only; info lives in the
// app), plus a short "what Veil hid" summary when a Go Live ends. A small
// stack at the bottom right, auto-dismissed after a few seconds.
// The "not sure" prompt sits at the top of the same stack while live.

import { render } from "preact";
import { useEffect, useState } from "preact/hooks";
import { CATEGORY_LABEL, type Category, type Config } from "@shared/config";
import type { Notice, ReportSummary, Status } from "@shared/protocol";
import type { VeilClient } from "../client";
import { createRoot } from "./dom";
import { useReducedMotion } from "./hooks";
import { ShieldAlertIcon, VeilIcon } from "./icons";
import { NotSureCard } from "./notSure";

export const TOAST_MS = 7000;
/** The stream summary stays a little longer: it has a button. */
export const REPORT_TOAST_MS = 12000;
const MAX_TOASTS = 3;
/** Sessions remembered as "this Discord was live for it". */
const MAX_SESSIONS = 8;

type Item = ({ kind: "notice" } & Notice) | { kind: "report"; level: "info"; code: string; message: string; detail: string | null };

let nextId = 1;

export function shouldShow(n: Notice): boolean {
  return n.level === "warn" || n.level === "error";
}

/** The session this Discord is streaming right now, if any. */
export function liveSessionId(live: boolean, status: Status): string | null {
  if (!live) return null;
  if (status.state !== "live" && status.state !== "starting") return null;
  return status.sessionId ?? null;
}

/**
 * Whether to show a finished stream's summary here: only for a Go Live this
 * Discord was streaming, and only when the user wants reports and the summary.
 */
export function shouldShowReport(config: Config, summary: ReportSummary, liveSessions: ReadonlySet<string>): boolean {
  const reports = config.reports;
  if (!reports?.enabled || !reports.discordSummary) return false;
  if (summary.sessionKind === "standalone") return false;
  return liveSessions.has(summary.sessionId);
}

/** "Stream over. Veil hid 3 things." plus a line of the top kinds (counts and kinds only). */
export function reportToastText(summary: ReportSummary): { message: string; detail: string | null } {
  const n = summary.hiddenTotal;
  const message = n === 0 ? "Stream over. Nothing needed hiding." : `Stream over. Veil hid ${n} ${n === 1 ? "thing" : "things"}.`;
  const kinds = (Object.entries(summary.byCategory) as [Category, number][])
    .filter(([, c]) => c > 0)
    .sort((a, b) => b[1] - a[1] || a[0].localeCompare(b[0]));
  // Some categories share a label ("Notification"); merge them.
  const merged = new Map<string, number>();
  for (const [c, count] of kinds) {
    const label = CATEGORY_LABEL[c] ?? c;
    merged.set(label, (merged.get(label) ?? 0) + count);
  }
  const parts = [...merged].slice(0, 3).map(([label, count]) => `${label} ${count}`);
  if (summary.late > 0) parts.push(`${summary.late} covered a moment late`);
  return { message, detail: parts.length ? parts.join(" · ") : null };
}

export function Toasts({ client }: { client: VeilClient }) {
  const [items, setItems] = useState<(Item & { id: number })[]>([]);
  const reduced = useReducedMotion(client);

  const push = (item: Item, ms: number) => {
    const id = nextId++;
    setItems((cur) => [...cur.filter((c) => c.code !== item.code), { ...item, id }].slice(-MAX_TOASTS));
    setTimeout(() => setItems((cur) => cur.filter((c) => c.id !== id)), ms);
  };

  useEffect(
    () =>
      client.notices.on((n) => {
        if (shouldShow(n)) push({ kind: "notice", ...n }, TOAST_MS);
      }),
    [client],
  );

  useEffect(() => {
    // Remember the sessions this Discord was live for, so a report from a
    // stream the app ran (or another Discord ran) never shows up here.
    const live = new Set<string>();
    const note = () => {
      const id = liveSessionId(client.runtime.live, client.status);
      if (!id || live.has(id)) return;
      live.add(id);
      if (live.size > MAX_SESSIONS) live.delete(live.values().next().value as string);
    };
    note();
    const offs = [
      client.statusChanged.on(note),
      client.runtimeChanged.on(note),
      client.onEvent("reportReady", (summary) => {
        if (!shouldShowReport(client.config, summary, live)) return;
        live.delete(summary.sessionId);
        push({ kind: "report", level: "info", code: `report:${summary.id}`, ...reportToastText(summary) }, REPORT_TOAST_MS);
      }),
    ];
    return () => offs.forEach((off) => off());
  }, [client]);

  const dismiss = (id: number) => setItems((cur) => cur.filter((c) => c.id !== id));

  return (
    // One persistent live region: each new notice is read once (no nested roles, no double reading).
    <div class={`veil-toasts${reduced ? " veil-reduce-motion" : ""}`} role="log" aria-live="polite" aria-relevant="additions" aria-label="Veil notices">
      <NotSureCard client={client} />
      {items.map((t) => (
        <div key={t.id} class="veil-toast" data-level={t.level}>
          {t.kind === "report" ? <VeilIcon /> : <ShieldAlertIcon />}
          <span class="veil-toast-text">
            <span class="veil-sr-only">{t.level === "error" ? "Veil error: " : "Veil: "}</span>
            {t.message}
            {t.kind === "report" && t.detail && <span class="veil-toast-detail">{t.detail}</span>}
          </span>
          {t.kind === "report" && (
            <button
              type="button"
              class="veil-toast-action"
              onClick={() => {
                dismiss(t.id);
                void client.openApp("reports");
              }}
            >
              See report
            </button>
          )}
          <button type="button" class="veil-toast-close" aria-label="Dismiss this Veil notice" onClick={() => dismiss(t.id)}>
            <span aria-hidden="true">×</span>
          </button>
        </div>
      ))}
    </div>
  );
}

export function mountToasts(client: VeilClient): () => void {
  const host = createRoot("veil-root veil-toasts-root");
  document.body.appendChild(host);
  render(<Toasts client={client} />, host);
  return () => {
    render(null, host);
    host.remove();
  };
}

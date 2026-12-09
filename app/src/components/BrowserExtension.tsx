import { useCallback, useEffect, useState } from "react";
import { FolderOpen, Globe, Link2 } from "lucide-react";
import type { HealthReport } from "@shared/protocol";
import { toEngineError, type BrowserIntegration } from "@/engine/types";
import { Button } from "@/components/ui/button";
import { Badge, ErrorState, Skeleton } from "@/components/ui/feedback";
import { Card } from "@/components/ui/layout";
import { useHost, useStore, useVeil } from "@/store/react";

type Load = { state: "loading" } | { state: "error"; message: string } | { state: "ready"; browser: BrowserIntegration };

const FRIENDLY: Record<string, string> = {
  not_found: "Veil's browser extension is missing. Reinstall Veil to fix this.",
};

/** Browsers with the extension connected right now: the engine lists a `browser.<id>` check for each. */
export function linkedBrowsers(health: HealthReport | null): string[] {
  return (health?.checks ?? []).filter((c) => c.id.startsWith("browser.") && c.ok).map((c) => c.message.split(":")[0] ?? "");
}

/** The Veil extension for Chrome, Edge, Brave, Opera, Vivaldi and Chromium. */
export function BrowserExtension() {
  const host = useHost();
  const store = useStore();
  const health = useVeil((s) => s.health);
  const [load, setLoad] = useState<Load>({ state: "loading" });
  const [busy, setBusy] = useState<"connect" | "folder" | null>(null);

  const refresh = useCallback(() => {
    host.integrations
      .browser()
      .then((browser) => setLoad({ state: "ready", browser }))
      .catch((e) => setLoad({ state: "error", message: toEngineError(e).message }));
  }, [host]);

  useEffect(() => {
    refresh();
  }, [refresh]);

  const run = async (kind: "connect" | "folder", fn: () => Promise<void>) => {
    setBusy(kind);
    try {
      await fn();
    } catch (e) {
      const err = toEngineError(e);
      store.toast({ level: "error", title: "Browser extension", message: FRIENDLY[err.code] ?? err.message });
    } finally {
      setBusy(null);
    }
  };

  if (load.state === "loading") {
    return (
      <Card className="p-4" aria-busy="true">
        <Skeleton className="h-10" />
      </Card>
    );
  }
  if (load.state === "error") {
    return (
      <Card>
        <ErrorState message={load.message} onRetry={refresh} />
      </Card>
    );
  }

  const { browser } = load;
  const linked = linkedBrowsers(health);
  return (
    <Card className="px-4 py-3.5">
      <div className="flex items-center gap-3.5">
        <span className="grid size-9 shrink-0 place-items-center rounded-lg bg-accent-soft text-accent">
          <Globe className="size-[18px]" aria-hidden="true" />
        </span>
        <div className="min-w-0 flex-1">
          <div className="flex flex-wrap items-center gap-2">
            <span className="text-base font-semibold text-fg">Veil for your browser</span>
            {!browser.available ? (
              <Badge tone="warn">Not included</Badge>
            ) : linked.length > 0 ? (
              linked.map((name) => (
                <Badge key={name} tone="ok">
                  {name} connected
                </Badge>
              ))
            ) : (
              <Badge tone={browser.registered ? "neutral" : "warn"}>{browser.registered ? "Ready to add" : "Not connected"}</Badge>
            )}
          </div>
          <p className="mt-1 text-xs text-fg-2">
            Web pages are read straight from the browser instead of from the screen: less work for your PC, and text is found exactly.
            Pictures and video in pages are still checked on screen.
          </p>
        </div>
        {browser.available && (
          <div className="flex shrink-0 items-center gap-1.5">
            {!browser.registered && (
              <Button
                size="sm"
                icon={<Link2 />}
                loading={busy === "connect"}
                onClick={() =>
                  void run("connect", async () => {
                    setLoad({ state: "ready", browser: await host.integrations.browserConnect() });
                    store.toast({ level: "success", title: "Browsers can reach Veil now" });
                  })
                }
              >
                Connect
              </Button>
            )}
            <Button
              size="sm"
              variant="ghost"
              icon={<FolderOpen />}
              loading={busy === "folder"}
              onClick={() => void run("folder", () => host.openExternal("browser_extension_folder"))}
            >
              Open extension folder
            </Button>
          </div>
        )}
      </div>
      {browser.available && linked.length === 0 && (
        <ol className="mt-3 list-decimal space-y-0.5 border-t border-line pt-3 pl-5 text-xs text-fg-2">
          <li>In your browser, open the extensions page (chrome://extensions, or edge://extensions in Edge).</li>
          <li>Turn on Developer mode, choose Load unpacked, and pick the extension folder.</li>
          <li>Start protecting in Veil. The badge above shows when your browser is connected.</li>
        </ol>
      )}
    </Card>
  );
}

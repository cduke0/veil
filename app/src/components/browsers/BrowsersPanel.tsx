import { useEffect, useRef, useState, type ReactNode } from "react";
import { AnimatePresence, motion } from "motion/react";
import { Check, CircleAlert, Copy, FolderOpen, Globe, Link2, Plus, Store } from "lucide-react";
import type { BrowserStatus } from "@/engine/types";
import { Button } from "@/components/ui/button";
import { Badge, Banner, EmptyState, ErrorState, Skeleton, Spinner } from "@/components/ui/feedback";
import { Card, Section, SettingRow } from "@/components/ui/layout";
import { browserRowState, browsersSummary, connectedKinds, devModeHint, type BrowserRowState } from "@/lib/browsers";
import { cn } from "@/lib/cn";
import { itemVariants, listVariants, spring } from "@/lib/motion";
import { useBrowsers, type BrowsersApi } from "@/lib/useBrowsers";
import { useStore, useVeil } from "@/store/react";

/** A tint per browser for its letter tile (no logos: they're their makers'). */
const TINT: Record<string, string> = {
  chrome: "bg-[#4285f4]/15 text-[#7aa7f7]",
  edge: "bg-[#0fa3a3]/15 text-[#3fc4bf]",
  brave: "bg-[#fb542b]/15 text-[#fb7b5b]",
  opera: "bg-[#ff1b2d]/15 text-[#ff6470]",
  opera_gx: "bg-[#fa1e4e]/15 text-[#ff6487]",
  vivaldi: "bg-[#ef3939]/15 text-[#f27474]",
  chromium: "bg-[#5d8ee8]/15 text-[#8aaef0]",
};

function BrowserTile({ b }: { b: BrowserStatus }) {
  return (
    <span
      className={cn("grid size-9 shrink-0 place-items-center rounded-lg text-sm font-bold", TINT[b.id] ?? "bg-surface-3 text-fg-2")}
      aria-hidden="true"
    >
      {b.name.slice(0, 1)}
    </span>
  );
}

const ROW_TEXT: Record<BrowserRowState, (b: BrowserStatus) => string> = {
  connected: (b) => `Connected. Veil reads pages straight from ${b.name}.`,
  added: (b) => `Added. It connects when ${b.name} and Veil are both running.`,
  off: (b) => `Turned off in ${b.name}. Turn it on again at ${b.extensionsPage}.`,
  missing: () => "Not added yet.",
};

function StatusBadge({ state }: { state: BrowserRowState }) {
  switch (state) {
    case "connected":
      return (
        <Badge tone="ok" icon={<Check />}>
          Connected
        </Badge>
      );
    case "added":
      return <Badge>Added</Badge>;
    case "off":
      return (
        <Badge tone="warn" icon={<CircleAlert />}>
          Turned off
        </Badge>
      );
    case "missing":
      return null;
  }
}

function Step({ n, title, children }: { n: number; title: string; children: ReactNode }) {
  return (
    <li className="flex gap-3">
      <span className="grid size-6 shrink-0 place-items-center rounded-full bg-accent-soft text-xs font-semibold text-accent" aria-hidden="true">
        {n}
      </span>
      <div className="min-w-0 flex-1 pt-0.5">
        <div className="text-sm font-semibold text-fg">{title}</div>
        <div className="mt-0.5 text-sm text-fg-2">{children}</div>
      </div>
    </li>
  );
}

function Address({ children }: { children: string }) {
  return <code className="rounded bg-surface-3 px-1.5 py-0.5 font-mono text-xs text-fg">{children}</code>;
}

/** How to add Veil to one browser: its store page once Veil is listed, else Load unpacked. */
function Guide({ b, folder, api }: { b: BrowserStatus; folder: string | null; api: BrowsersApi }) {
  const steps = b.storeUrl ? (
    <Step n={1} title={`Choose Add to ${b.name}`}>
      On Veil's page in the store.{" "}
      <Button size="sm" variant="ghost" icon={<Store />} loading={api.busy === `store:${b.id}`} onClick={() => void api.openStore(b.id)}>
        Open it again
      </Button>
    </Step>
  ) : (
    <>
      <Step n={1} title="Open the extensions page">
        <span className="flex flex-wrap items-center gap-x-2 gap-y-1">
          In {b.name}'s address bar, go to <Address>{b.extensionsPage}</Address>
          <Button size="sm" variant="ghost" icon={<Copy />} onClick={() => void api.copy(b.extensionsPage, "Address")}>
            Copy
          </Button>
        </span>
      </Step>
      <Step n={2} title="Turn on Developer mode">
        {devModeHint(b.id)}
      </Step>
      <Step n={3} title="Add Veil">
        Drag Veil's browser folder onto the page, or choose Load unpacked and pick it.
        <span className="mt-2 flex flex-wrap gap-1.5">
          <Button size="sm" icon={<FolderOpen />} loading={api.busy === "folder"} onClick={() => void api.showFolder()}>
            Show the folder
          </Button>
          {folder && (
            <Button size="sm" variant="ghost" icon={<Copy />} onClick={() => void api.copy(folder, "Folder path")}>
              Copy its path
            </Button>
          )}
        </span>
      </Step>
    </>
  );
  return (
    <motion.div
      initial={{ height: 0, opacity: 0 }}
      animate={{ height: "auto", opacity: 1 }}
      exit={{ height: 0, opacity: 0, transition: { duration: 0.15 } }}
      transition={spring.page}
      className="overflow-hidden"
    >
      <div className="mt-3 rounded-lg border border-line bg-surface-2 p-3.5">
        <ol className="space-y-3">{steps}</ol>
        <div className="mt-3.5 flex items-center gap-2 border-t border-line pt-3 text-xs text-fg-2">
          <Spinner className="size-3.5 text-accent" />
          Waiting for {b.name}. This updates by itself.
        </div>
      </div>
    </motion.div>
  );
}

function BrowserRow({
  b,
  state,
  open,
  onToggle,
  folder,
  api,
}: {
  b: BrowserStatus;
  state: BrowserRowState;
  open: boolean;
  onToggle: () => void;
  folder: string | null;
  api: BrowsersApi;
}) {
  return (
    <motion.li variants={itemVariants} layout="position" className="px-4 py-3 [&+&]:border-t [&+&]:border-line">
      <div className="flex items-center gap-3">
        <BrowserTile b={b} />
        <div className="min-w-0 flex-1">
          <div className="text-base font-medium text-fg">{b.name}</div>
          <div className="text-sm text-fg-2">{ROW_TEXT[state](b)}</div>
        </div>
        <StatusBadge state={state} />
        {state === "missing" && (
          <Button
            size="sm"
            variant={open ? "ghost" : "primary"}
            icon={open ? undefined : <Plus />}
            aria-expanded={open}
            onClick={() => {
              if (!open && b.storeUrl) void api.openStore(b.id);
              onToggle();
            }}
          >
            {open ? "Hide steps" : `Add to ${b.name}`}
          </Button>
        )}
        {state === "off" && (
          <Button size="sm" variant="ghost" icon={<Copy />} onClick={() => void api.copy(b.extensionsPage, "Address")}>
            Copy address
          </Button>
        )}
      </div>
      <AnimatePresence initial={false}>{open && <Guide b={b} folder={folder} api={api} />}</AnimatePresence>
    </motion.li>
  );
}

/**
 * Veil's extension in each browser on this PC, with a guide to add it. The
 * Browsers page shows it whole; setup shows just the list.
 */
export function BrowsersPanel({ variant }: { variant: "page" | "setup" }) {
  const store = useStore();
  const [open, setOpen] = useState<string | null>(null);
  const api = useBrowsers({ watch: open !== null });
  const health = useVeil((s) => s.health);
  const connected = connectedKinds(health);
  const { load } = api;

  // The browser being added shows up: close its steps and say so.
  const info = load.state === "ready" ? load.info : null;
  const openBrowser = info?.browsers.find((b) => b.id === open);
  const added = openBrowser !== undefined && openBrowser.extension !== "missing";
  const said = useRef<string | null>(null);
  useEffect(() => {
    if (!added || !openBrowser || said.current === openBrowser.id) return;
    said.current = openBrowser.id;
    setOpen(null);
    store.toast({ level: "success", title: `Veil is in ${openBrowser.name}` });
  }, [added, openBrowser, store]);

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
        <ErrorState message={load.message} onRetry={api.refresh} />
      </Card>
    );
  }

  const { info: data } = load;
  const list =
    data.browsers.length === 0 ? (
      <Card>
        <EmptyState icon={<Globe />} title="No Chromium browser here">
          Veil's extension works in Chrome, Edge, Brave, Opera, Vivaldi and Chromium. Firefox isn't supported yet.
        </EmptyState>
      </Card>
    ) : (
      <Card>
        <motion.ul variants={listVariants} initial="hidden" animate="show" aria-label="Browsers on this PC">
          {data.browsers.map((b) => (
            <BrowserRow
              key={b.id}
              b={b}
              state={browserRowState(b, data.browsers, connected)}
              open={open === b.id}
              onToggle={() => setOpen((o) => (o === b.id ? null : b.id))}
              folder={data.folder}
              api={api}
            />
          ))}
        </motion.ul>
      </Card>
    );

  const unavailable = !data.available && (
    <Banner tone="warn" title="This copy of Veil doesn't include the browser extension" className="mb-3">
      Reinstall Veil to add it.
    </Banner>
  );
  const unreachable = data.available && !data.registered && (
    <Banner
      tone="warn"
      title="Browsers can't reach Veil"
      className="mb-3"
      actions={
        <Button size="sm" icon={<Link2 />} loading={api.busy === "repair"} onClick={() => void api.repair()}>
          Repair
        </Button>
      }
    >
      The extension can't talk to Veil until this is fixed.
    </Banner>
  );

  if (variant === "setup") {
    return (
      <>
        {unavailable}
        {unreachable}
        {list}
      </>
    );
  }

  const summary = browsersSummary(data, connected);
  return (
    <>
      {unavailable}
      {unreachable}
      <motion.div variants={itemVariants}>
        <Card className="mb-7 flex items-center gap-4 px-5 py-4">
          <span
            className={cn(
              "grid size-11 shrink-0 place-items-center rounded-xl [&_svg]:size-5",
              summary.tone === "ok" ? "bg-ok-soft text-ok" : summary.tone === "warn" ? "bg-warn-soft text-warn" : "bg-accent-soft text-accent",
            )}
            aria-hidden="true"
          >
            {summary.tone === "ok" ? <Check /> : summary.tone === "warn" ? <CircleAlert /> : <Globe />}
          </span>
          <div className="min-w-0 flex-1">
            <div className="text-md font-semibold text-fg">{summary.title}</div>
            <div className="mt-0.5 text-sm text-fg-2">
              {summary.tone === "ok"
                ? "Web pages are read from inside the browser: lighter for your PC, and text is found exactly."
                : "Add it once per browser. Without it, Veil still covers web pages by reading the screen."}
            </div>
          </div>
        </Card>
      </motion.div>

      <Section title="Your browsers" description="Chromium browsers used on this PC, and Veil's extension in each.">
        {list}
      </Section>

      <Section title="Connection" description="How the extension reaches Veil. It talks only to Veil on this PC and sends nothing anywhere else.">
        <Card>
          <SettingRow
            icon={<Link2 />}
            title="Browsers can reach Veil"
            description={
              data.registered
                ? "Chrome, Edge, Brave, Opera, Vivaldi and Chromium know where Veil is."
                : data.available
                  ? "Not set up. Repair, above, fixes it."
                  : "Not included in this copy of Veil."
            }
            control={
              data.registered ? (
                <Badge tone="ok" icon={<Check />}>
                  Ready
                </Badge>
              ) : (
                <Badge tone="warn" icon={<CircleAlert />}>
                  Not set up
                </Badge>
              )
            }
          />
          <SettingRow
            icon={<Globe />}
            title="In your browser"
            description="Click Veil's icon in the browser's toolbar to see whether it's connected, whether you're live, and whether it's reading the page."
          />
        </Card>
      </Section>
    </>
  );
}

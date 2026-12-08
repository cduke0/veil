import { useId, useState, type ReactNode } from "react";
import { motion } from "motion/react";
import { DropdownMenu as M } from "radix-ui";
import {
  AppWindow,
  ChevronDown,
  Clock,
  EyeOff,
  Eraser,
  Eye,
  Focus,
  Highlighter,
  Link2,
  MousePointerClick,
  Pause,
  Play,
  ScanEye,
  ShieldCheck,
  ShieldOff,
  Siren,
  SquareDashedMousePointer,
} from "lucide-react";
import type { Hotkeys } from "@shared/config";
import { Button } from "@/components/ui/button";
import { KeyCombo, Spinner } from "@/components/ui/feedback";
import { Dialog } from "@/components/ui/overlay";
import { cn } from "@/lib/cn";
import { hotkeyParts } from "@/lib/hotkeys";
import { formatRemaining, minutesLabel, PROTECTION_OFF_CHOICES, spotlightDetail } from "@/lib/live";
import { itemVariants, listVariants } from "@/lib/motion";
import { isActive, protectionOffMs } from "@/store/derive";
import { useStore, useVeil } from "@/store/react";

type Kind = "action" | "toggle" | "danger" | "caution";

const MENU_ITEM =
  "flex h-8 cursor-default select-none items-center gap-2 rounded-md px-2.5 text-sm text-fg outline-none data-[highlighted]:bg-surface-2 [&_svg]:size-3.5 [&_svg]:text-fg-3";

interface Secondary {
  label: string;
  icon: ReactNode;
  busy?: boolean;
  disabled?: boolean;
  /** One action, or a menu of them. */
  onClick?: () => void;
  menu?: { label: string; icon?: ReactNode; onSelect: () => void }[];
}

function ControlTile({
  icon,
  title,
  detail,
  onClick,
  kind = "action",
  on,
  disabled,
  hotkey,
  busy,
  secondary,
}: {
  icon: ReactNode;
  title: string;
  detail: string;
  onClick: () => void;
  kind?: Kind;
  on?: boolean;
  disabled?: boolean;
  hotkey?: string;
  busy?: boolean;
  /** A second, narrower action in a strip under the tile ("Just this page"). */
  secondary?: Secondary;
}) {
  const parts = hotkey ? hotkeyParts(hotkey) : [];
  const id = useId();
  // Named by its title alone; the detail and hotkey describe it. Only tiles
  // whose title stays the same are toggle buttons (Panic says "End panic"
  // instead, so it isn't one).
  const tile = (
    <motion.button
      variants={secondary ? undefined : itemVariants}
      type="button"
      onClick={onClick}
      disabled={disabled}
      aria-pressed={kind === "toggle" ? !!on : undefined}
      aria-busy={busy || undefined}
      aria-labelledby={`${id}-t`}
      aria-describedby={parts.length > 0 && kind !== "toggle" ? `${id}-d ${id}-k` : `${id}-d`}
      whileTap={disabled ? undefined : { scale: 0.97 }}
      className={cn(
        "group relative flex min-h-[92px] flex-col items-start gap-2 rounded-xl border p-3.5 text-left transition-colors duration-150",
        secondary && "flex-1 rounded-b-none",
        // Motion owns the tile's own opacity (entrance), so dim the contents.
        "disabled:border-dashed disabled:bg-transparent disabled:[&>*]:opacity-45",
        kind === "danger"
          ? on
            ? "border-transparent bg-danger-fill text-white"
            : "border-danger/30 bg-danger-soft text-danger hover:border-danger/60"
          : kind === "caution" && on
            ? "border-warn/60 bg-warn-soft text-fg"
            : on
            ? "border-accent/50 bg-accent-soft text-fg"
            : "border-line bg-surface text-fg hover:bg-surface-2",
      )}
    >
      <div className="flex w-full items-center justify-between">
        <span
          className={cn(
            "grid size-8 place-items-center rounded-lg [&_svg]:size-[17px]",
            kind === "danger"
              ? on
                ? "bg-white/20"
                : "bg-danger/15"
              : kind === "caution"
                ? on
                  ? "bg-warn text-black"
                  : "bg-surface-3 text-warn"
                : on
                  ? "bg-accent-fill text-white"
                  : "bg-surface-3 text-fg-2",
          )}
        >
          {busy ? <Spinner className="size-4" /> : icon}
        </span>
        {kind === "toggle" && (
          <span aria-hidden="true" className={cn("text-2xs font-semibold uppercase tracking-wider", on ? "text-accent" : "text-fg-3")}>
            {on ? "On" : "Off"}
          </span>
        )}
        {kind !== "toggle" && parts.length > 0 && (
          <span id={`${id}-k`}>
            <span className="sr-only">Hotkey </span>
            <KeyCombo parts={parts} size="sm" className="opacity-75" />
          </span>
        )}
      </div>
      <div>
        <div id={`${id}-t`} className="text-sm font-semibold">
          {title}
        </div>
        <div id={`${id}-d`} className={cn("mt-0.5 text-xs", kind === "danger" ? "opacity-85" : "text-fg-2")}>
          {detail}
        </div>
      </div>
    </motion.button>
  );
  if (!secondary) return tile;
  const stripDisabled = disabled || secondary.disabled;
  const strip = (
    <motion.button
      type="button"
      onClick={secondary.menu ? undefined : secondary.onClick}
      disabled={stripDisabled}
      aria-busy={secondary.busy || undefined}
      whileTap={stripDisabled ? undefined : { scale: 0.97 }}
      className={cn(
        "flex h-8 w-full items-center gap-1.5 rounded-b-xl border border-t-0 border-line bg-surface px-3.5 text-left text-xs font-medium text-fg-2",
        "transition-colors duration-150 hover:bg-surface-2 hover:text-fg [&_svg]:size-3.5",
        "disabled:border-dashed disabled:bg-transparent disabled:[&>*]:opacity-45",
      )}
    >
      {secondary.busy ? <Spinner className="size-3.5" /> : secondary.icon}
      <span className="flex-1">{secondary.label}</span>
      {secondary.menu && <ChevronDown aria-hidden="true" />}
      {/* Which tile this strip belongs to, for screen readers. */}
      <span className="sr-only">, {title}</span>
    </motion.button>
  );
  return (
    <motion.div variants={itemVariants} className="flex flex-col">
      {tile}
      {secondary.menu ? (
        <M.Root>
          <M.Trigger asChild>{strip}</M.Trigger>
          <M.Portal>
            <M.Content align="start" sideOffset={4} className="z-50 min-w-48 rounded-lg border border-line bg-solid p-1 shadow-pop">
              {secondary.menu.map((item) => (
                <M.Item key={item.label} className={MENU_ITEM} onSelect={item.onSelect}>
                  {item.icon}
                  {item.label}
                </M.Item>
              ))}
            </M.Content>
          </M.Portal>
        </M.Root>
      ) : (
        strip
      )}
    </motion.div>
  );
}

/** Paranoid asks before protection goes off. */
function ConfirmProtectionOff({
  minutes,
  onCancel,
  onConfirm,
}: {
  minutes: number | null;
  onCancel: () => void;
  onConfirm: (minutes: number) => void;
}) {
  return (
    <Dialog
      open={minutes !== null}
      onOpenChange={(open) => !open && onCancel()}
      title="Turn protection off?"
      description={`You're on Paranoid. For ${minutesLabel(minutes ?? 0)}, viewers see your screen exactly as it is: nothing is covered. It turns back on by itself, or when you say.`}
      footer={
        <>
          <Button variant="ghost" onClick={onCancel}>
            Keep protecting
          </Button>
          <Button variant="danger" icon={<ShieldOff />} onClick={() => minutes !== null && onConfirm(minutes)}>
            Turn off for {minutesLabel(minutes ?? 0)}
          </Button>
        </>
      }
    />
  );
}

/** Every live control, with its hotkey. Disabled until a session runs. */
export function LiveControls() {
  const store = useStore();
  const status = useVeil((s) => s.status);
  const hotkeys = useVeil((s) => s.config?.hotkeys) as Hotkeys | undefined;
  const panicMode = useVeil((s) => s.config?.stream.panicMode ?? "black");
  const gamePausesHighlights = useVeil((s) => s.config?.game.hideHighlights ?? true);
  const paranoid = useVeil((s) => s.config?.strictness === "paranoid");
  const offMinutes = useVeil((s) => s.config?.stream.protectionOffMinutes ?? 5);
  const [busy, setBusy] = useState<string | null>(null);
  const [confirmMinutes, setConfirmMinutes] = useState<number | null>(null);
  const active = isActive(status);
  const offMs = protectionOffMs(status);
  const revealed = status.revealedCount ?? 0;

  const run = async (key: string, fn: () => Promise<unknown>) => {
    setBusy(key);
    try {
      await fn();
    } finally {
      setBusy(null);
    }
  };

  const pick = (mode: "click" | "box") =>
    run(mode, async () => {
      const ok = await store.run("control.pickHide", { mode }, "Couldn't start hiding");
      if (ok) {
        store.toast({
          level: "info",
          title: mode === "click" ? "Click what you want to hide" : "Drag a box over what you want to hide",
          message: "Press Esc to cancel.",
        });
      }
    });

  const hideFront = () =>
    run("front", async () => {
      const r = await store.run("control.hideFrontApp", {}, "Couldn't hide that app");
      if (!r) return;
      store.toast(
        r.added
          ? { level: "success", title: `Always hiding ${r.added.value}`, message: "Change it any time in Rules." }
          : { level: "info", title: "No app to hide", message: "Switch to the app you want hidden, then try again." },
      );
    });

  const hidePage = () =>
    run("page", async () => {
      const r = await store.run("control.hideFrontApp", { page: true }, "Couldn't hide that page");
      if (!r) return;
      store.toast(
        r.added
          ? { level: "success", title: "Always hiding this page", message: "Change it any time in Rules, under Blocked pages." }
          : { level: "info", title: "No page to hide", message: "Switch to the browser tab you want hidden, then try again." },
      );
    });

  const turnOff = (minutes: number, confirmed = false) => {
    if (paranoid && !confirmed) {
      setConfirmMinutes(minutes);
      return;
    }
    setConfirmMinutes(null);
    void run("off", () => store.run("control.protectionOff", { minutes, confirmed }, "Couldn't turn protection off"));
  };

  const spotlight = (pick?: "click" | "box") =>
    run(pick ? `spot-${pick}` : "spot", async () => {
      if (!pick && status.spotlight) {
        await store.run("control.spotlight", { on: false }, "Couldn't end the spotlight");
        return;
      }
      const r = await store.run("control.spotlight", { on: true, pick: pick ?? null }, "Couldn't start the spotlight");
      if (!r) return;
      if (r.picking) {
        store.toast({
          level: "info",
          title: pick === "box" ? "Drag a box over what to show" : "Click the window to show",
          message: "Everything else gets covered. Press Esc to cancel.",
        });
      } else if (r.on) {
        store.toast({ level: "success", title: "Spotlight on", message: "Viewers only see the window you used last. Everything else is covered." });
      }
    });

  const reveal = () =>
    run("reveal", async () => {
      const ok = await store.run("control.reveal", {}, "Couldn't start click to reveal");
      if (ok) {
        store.toast({
          level: "info",
          title: "Click what you want to show",
          message: "On your screen or in the viewer preview. Press Esc to cancel.",
        });
      }
    });

  return (
    <motion.div variants={listVariants} initial="hidden" animate="show" className="grid grid-cols-4 gap-3">
      <ControlTile
        kind="danger"
        icon={<Siren />}
        title={status.panic ? "End panic" : "Panic"}
        detail={panicMode === "black" ? "Black out the stream" : "Freeze the stream"}
        on={status.panic}
        disabled={!active}
        hotkey={hotkeys?.panic}
        onClick={() => void store.run("control.panic", { on: !status.panic }, "Couldn't change panic")}
      />
      <ControlTile
        kind="toggle"
        icon={status.paused ? <Play /> : <Pause />}
        title="Pause screen"
        detail="Show “Be right back”"
        on={status.paused}
        disabled={!active}
        onClick={() => void store.run("control.pause", { on: !status.paused }, "Couldn't pause")}
      />
      <ControlTile
        kind="caution"
        icon={offMs !== null ? <ShieldCheck /> : <ShieldOff />}
        title={offMs !== null ? "Turn back on" : "Protection off"}
        detail={offMs !== null ? `Back on by itself in ${formatRemaining(offMs)}` : `Show your screen as it is for ${minutesLabel(offMinutes)}`}
        on={offMs !== null}
        disabled={!active}
        hotkey={hotkeys?.protectionOff}
        busy={busy === "off"}
        onClick={() =>
          offMs !== null
            ? void store.run("control.protectionOn", {}, "Couldn't turn protection back on")
            : turnOff(offMinutes)
        }
        secondary={{
          label: offMs !== null ? "Start the time over" : "For how long?",
          icon: <Clock />,
          menu: PROTECTION_OFF_CHOICES.map((m) => ({ label: minutesLabel(m), onSelect: () => turnOff(m) })),
        }}
      />
      <ControlTile
        kind="toggle"
        icon={<Focus />}
        title="Spotlight"
        detail={spotlightDetail(status.spotlight)}
        on={!!status.spotlight}
        disabled={!active}
        hotkey={hotkeys?.spotlight}
        busy={busy === "spot"}
        onClick={() => void spotlight()}
        secondary={{
          label: "Pick what to show",
          icon: <MousePointerClick />,
          busy: busy === "spot-click" || busy === "spot-box",
          menu: [
            { label: "Click a window", icon: <MousePointerClick />, onSelect: () => void spotlight("click") },
            { label: "Drag an area", icon: <SquareDashedMousePointer />, onSelect: () => void spotlight("box") },
          ],
        }}
      />
      <ControlTile
        icon={<MousePointerClick />}
        title="Click to hide"
        detail="Hide a window or thing"
        disabled={!active}
        hotkey={hotkeys?.pickHide}
        busy={busy === "click"}
        onClick={() => void pick("click")}
      />
      <ControlTile
        icon={<SquareDashedMousePointer />}
        title="Drag a box"
        detail="Hide any area"
        disabled={!active}
        busy={busy === "box"}
        onClick={() => void pick("box")}
      />
      <ControlTile
        icon={<AppWindow />}
        title="Hide front app"
        detail="Always hide it from now on"
        disabled={!active}
        hotkey={hotkeys?.hideFrontApp}
        busy={busy === "front"}
        onClick={() => void hideFront()}
        secondary={{ label: "Just this page", icon: <Link2 />, busy: busy === "page", onClick: () => void hidePage() }}
      />
      <ControlTile
        icon={<Eraser />}
        title="Clear my hides"
        detail="Undo click and box hides"
        disabled={!active}
        busy={busy === "clear"}
        onClick={() =>
          void run("clear", async () => {
            if (await store.run("control.clearManual", {})) store.toast({ level: "success", title: "Your hides are cleared" });
          })
        }
      />
      <ControlTile
        kind="toggle"
        icon={<Eye />}
        title="Viewer preview"
        detail="See what viewers see"
        on={status.preview}
        disabled={!active}
        onClick={() => void store.run("control.preview", { on: !status.preview })}
      />
      <ControlTile
        kind="toggle"
        icon={<Highlighter />}
        title="Highlights"
        detail={
          status.highlights && status.gameInFront && gamePausesHighlights
            ? "Paused while your game is in front"
            : "Outline hidden things for you"
        }
        on={status.highlights}
        disabled={!active}
        onClick={() => void store.run("control.highlights", { on: !status.highlights })}
      />
      <ControlTile
        icon={<ScanEye />}
        title="Click to reveal"
        detail={revealed > 0 ? `${revealed} shown just this once` : "Show one thing hidden by mistake"}
        disabled={!active}
        hotkey={hotkeys?.reveal}
        busy={busy === "reveal"}
        onClick={() => void reveal()}
        secondary={{
          label: "Cover them again",
          icon: <EyeOff />,
          disabled: revealed === 0,
          busy: busy === "cover",
          onClick: () =>
            void run("cover", async () => {
              if (await store.run("control.clearReveals", {})) store.toast({ level: "success", title: "Covered again" });
            }),
        }}
      />
      <ConfirmProtectionOff minutes={confirmMinutes} onCancel={() => setConfirmMinutes(null)} onConfirm={(m) => turnOff(m, true)} />
    </motion.div>
  );
}

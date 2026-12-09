import { useCallback, useEffect, useRef, useState, type ReactNode } from "react";
import { AnimatePresence, motion } from "motion/react";
import { AppWindow, ArrowLeft, ArrowRight, BellRing, Check, FileText, FlaskConical, Lock, MessageSquare, RotateCw, ShieldCheck, Square, WifiOff } from "lucide-react";
import { BrowsersPanel } from "@/components/browsers/BrowsersPanel";
import { CategoryGroups } from "@/components/CategoryGroups";
import { ConfigGate } from "@/components/ConfigGate";
import { HidePreview, StylePicker } from "@/components/HideStyle";
import { StrictnessPicker } from "@/components/StrictnessPicker";
import { LiveStats } from "@/components/home/LiveStats";
import { VeilMark } from "@/components/VeilMark";
import { Button } from "@/components/ui/button";
import { ChipInput } from "@/components/ui/chip-input";
import { Badge, Banner, EmptyState, KeyCombo, Skeleton } from "@/components/ui/feedback";
import { Card } from "@/components/ui/layout";
import { SwitchRow } from "@/components/ui/rows";
import { Switch } from "@/components/ui/switch";
import { cn } from "@/lib/cn";
import { OTHER_MOD_NAMES } from "@/lib/copy";
import { MAIN_ID, refocusIfLost } from "@/lib/focus";
import { hotkeyParts } from "@/lib/hotkeys";
import { itemVariants, listVariants, spring } from "@/lib/motion";
import { needsRestart, useIntegrations } from "@/lib/useIntegrations";
import { addEntries, GROUP_ORDER, removeEntry } from "@/store/configEdit";
import { isActive } from "@/store/derive";
import { useHost, useStore, useVeil } from "@/store/react";
import { sendTestNotification, startPractice } from "@/engine/practice";

const STEPS = ["Welcome", "Protect", "Your words", "Style", "Discord", "Browser", "Try it", "Done"] as const;

function StepHeader({ title, children }: { title: string; children?: ReactNode }) {
  return (
    <div className="mb-6">
      <h1 tabIndex={-1} className="font-display text-3xl font-semibold tracking-[-0.015em] text-fg focus:outline-none">
        {title}
      </h1>
      {children && <p className="mt-2 max-w-[56ch] text-md text-fg-2">{children}</p>}
    </div>
  );
}

function Intro() {
  const promises = [
    { icon: <ShieldCheck />, title: "Covers private things by itself", text: "Passwords, keys, emails, card numbers, notifications, DMs and more." },
    { icon: <WifiOff />, title: "Stays on your PC", text: "No account, no tracking. Nothing about you leaves this PC." },
    { icon: <AppWindow />, title: "Works in any app", text: "Discord, Zoom, Teams, Meet, OBS and screen recorders." },
  ];
  return (
    <div className="flex flex-col items-center text-center">
      <VeilMark tone="active" glyph="eye" size={104} />
      <h1 tabIndex={-1} className="mt-2 font-display text-[40px] font-semibold leading-[48px] tracking-[-0.02em] text-fg focus:outline-none">
        Share your screen, not your secrets.
      </h1>
      <p className="mt-3 max-w-[50ch] text-md text-fg-2">
        Veil hides private things before anyone watching can see them. Setup takes about a minute.
      </p>
      <motion.ul variants={listVariants} initial="hidden" animate="show" className="mt-8 grid w-full grid-cols-3 gap-3 text-left">
        {promises.map((p) => (
          <motion.li key={p.title} variants={itemVariants} className="rounded-xl border border-line bg-surface p-4">
            <span className="grid size-9 place-items-center rounded-lg bg-accent-soft text-accent [&_svg]:size-[18px]">{p.icon}</span>
            <div className="mt-3 text-base font-semibold text-fg">{p.title}</div>
            <div className="mt-0.5 text-sm text-fg-2">{p.text}</div>
          </motion.li>
        ))}
      </motion.ul>
    </div>
  );
}

function ProtectStep() {
  return (
    <>
      <StepHeader title="What should Veil hide?">Pick how careful Veil is. Everything is on to start, so switch off anything you're happy to show.</StepHeader>
      <ConfigGate>
        {(config, update) => (
          <>
            <Card className="mb-4 p-4">
              <div className="mb-3 px-1 text-sm font-semibold text-fg">How careful</div>
              <StrictnessPicker config={config} update={update} />
            </Card>
            <CategoryGroups config={config} update={update} expandable={false} groups={GROUP_ORDER.filter((g) => g !== "whole_apps_and_sites")} />
            <p className="mt-4 flex items-center gap-2 text-sm text-fg-3">
              <Lock className="size-3.5" aria-hidden="true" />
              Apps and sites you block, and anything Veil hasn't checked yet, are always hidden.
            </p>
          </>
        )}
      </ConfigGate>
    </>
  );
}

function WordsStep() {
  return (
    <>
      <StepHeader title="Anything personal to you?">
        Your real name, school, street, suburb or workplace. Veil hides these words wherever they show up.
      </StepHeader>
      <ConfigGate>
        {(config, update) => (
          <>
            <ChipInput
              label="Add a personal word"
              placeholder="Type a word and press Enter"
              values={config.personalWords}
              onAdd={(raw) => {
                const r = addEntries(config.personalWords, raw);
                if (r.added.length) update((c) => (c.personalWords = r.list));
                return r.note;
              }}
              onRemove={(v) => update((c) => (c.personalWords = removeEntry(c.personalWords, v)))}
              emptyHint="You can skip this and add words later in Rules."
            />
            <Card className="mt-2 flex items-start gap-3 p-4">
              <Lock className="mt-0.5 size-4 shrink-0 text-accent" aria-hidden="true" />
              <p className="text-sm text-fg-2">
                Your words stay on this PC and are never logged or sent anywhere. Veil's own window is hidden from screen capture, so
                viewers can't see this list either.
              </p>
            </Card>
          </>
        )}
      </ConfigGate>
    </>
  );
}

function StyleStep() {
  return (
    <>
      <StepHeader title="How should hidden things look?">Pick what feels right. You can change it any time.</StepHeader>
      <ConfigGate>
        {(config, update) => (
          <>
            <StylePicker style={config.style} onChange={(kind) => update((c) => (c.style.kind = kind))} />
            <HidePreview style={config.style} className="mt-4" />
            <Card className="mt-4">
              <SwitchRow
                title="Add a “Hidden by Veil” label"
                description="So viewers know it's on purpose."
                checked={config.style.label}
                onChange={(on) => update((c) => (c.style.label = on))}
              />
            </Card>
          </>
        )}
      </ConfigGate>
    </>
  );
}

function DiscordStep() {
  const api = useIntegrations();
  const { load, busy } = api;
  const installs = load.state === "ready" ? load.installs.filter((i) => i.coreFound) : [];
  const allOn = installs.length > 0 && installs.every((i) => i.enabled);
  const anyBusy = Object.values(busy).some(Boolean);
  const health = useVeil((s) => s.health);
  const restartNeeded = installs.filter((i) => needsRestart(i, health));

  const setAll = async (on: boolean) => {
    for (const i of installs) if (i.enabled !== on) await api.setEnabled(i, on, true);
  };

  return (
    <>
      <StepHeader title="Using Discord?">
        Turn this on and Veil protects every Go Live by itself, with a few handy buttons in Discord. Everything else stays in this app.
      </StepHeader>
      {load.state === "loading" && <Skeleton className="h-28 rounded-xl" />}
      {load.state === "error" && <Banner tone="warn" title="Couldn't check for Discord">{load.message}</Banner>}
      {load.state === "ready" && installs.length === 0 && (
        <Card>
          <EmptyState icon={<MessageSquare />} title="Discord isn't on this PC">
            No problem. You can share Veil's protected window in Discord or any other app.
          </EmptyState>
        </Card>
      )}
      {installs.length > 0 && (
        <Card>
          <div className="flex items-center gap-4 px-4 py-4">
            <span className="grid size-10 shrink-0 place-items-center rounded-lg bg-[#5865f2]/15 text-[#7983f5]">
              <MessageSquare className="size-5" aria-hidden="true" />
            </span>
            <div className="min-w-0 flex-1">
              <div className="text-base font-semibold text-fg">Protect my Discord streams</div>
              <div className="text-sm text-fg-2">Works with Vencord, Equicord, BetterDiscord, Replugged or no mod at all.</div>
            </div>
            <Switch label="Protect my Discord streams" checked={allOn} disabled={anyBusy} onChange={(on) => void setAll(on)} />
          </div>
          <motion.ul variants={listVariants} initial="hidden" animate="show" className="border-t border-line">
            {installs.map((i) => (
              <motion.li key={i.channel} variants={itemVariants} className="flex items-center gap-2 px-4 py-2.5 text-sm [&+&]:border-t [&+&]:border-line">
                <span className={cn("size-1.5 rounded-full", i.enabled ? "bg-ok" : "bg-fg-3")} aria-hidden="true" />
                <span className="font-medium text-fg">{i.name}</span>
                <span className="sr-only">{i.enabled ? "(protected)" : "(off)"}</span>
                <span className="tabular text-xs text-fg-3">{i.version}</span>
                <span className="ml-auto flex gap-1.5">
                  {i.otherMods.map((m) => (
                    <Badge key={m} tone="accent">
                      {OTHER_MOD_NAMES[m] ?? m}
                    </Badge>
                  ))}
                  {i.running && <Badge>Running</Badge>}
                </span>
              </motion.li>
            ))}
          </motion.ul>
          <ConfigGate>
            {(config, update) => (
              <div className="border-t border-line">
                <SwitchRow
                  title="Streamer Mode while live"
                  description="Turns on Discord's Streamer Mode during a stream, then puts it back."
                  checked={config.stream.autoStreamerMode}
                  onChange={(on) => update((c) => (c.stream.autoStreamerMode = on))}
                />
              </div>
            )}
          </ConfigGate>
        </Card>
      )}
      <AnimatePresence>
        {restartNeeded.length > 0 && (
          <Banner
            tone="info"
            title="Restart Discord to finish"
            className="mt-3"
            actions={
              <Button size="sm" icon={<RotateCw />} loading={restartNeeded.some((i) => busy[i.channel] === "restart")} onClick={() => void Promise.all(restartNeeded.map((i) => api.restart(i)))}>
                Restart now
              </Button>
            }
          >
            Veil loads the next time Discord starts.
          </Banner>
        )}
      </AnimatePresence>
      <p className="mt-4 text-xs text-fg-3">
        Heads up: Discord's terms don't allow client mods. It's a real, if small, risk to your account. If Veil can't hook in after a Discord
        update, your stream freezes or goes black. It never shows your raw screen.
      </p>
    </>
  );
}

function BrowserStep() {
  return (
    <>
      <StepHeader title="Using a web browser?">
        Add Veil's extension and it reads pages from inside your browser: lighter for your PC, and text is found exactly. It's optional. Without it,
        Veil still covers web pages by reading the screen.
      </StepHeader>
      <BrowsersPanel variant="setup" />
      <p className="mt-4 text-xs text-fg-3">You can add it later on the Browsers page.</p>
    </>
  );
}

function PracticeStep() {
  const store = useStore();
  const host = useHost();
  const status = useVeil((s) => s.status);
  const connected = useVeil((s) => s.connection.state === "connected");
  const practising = status.state === "practice";
  const otherSession = isActive(status) && !practising;
  const [busy, setBusy] = useState(false);
  const startRef = useRef<HTMLButtonElement>(null);
  const stopRef = useRef<HTMLButtonElement>(null);

  const toggle = async (on: boolean) => {
    setBusy(true);
    try {
      if (on) await startPractice(store, host);
      else await store.run("practice.set", { enabled: false }, "Couldn't stop practice mode");
    } finally {
      setBusy(false);
      // Start and Stop swap places: keep focus on whichever is there now.
      refocusIfLost(() => stopRef.current ?? startRef.current);
    }
  };

  return (
    <>
      <StepHeader title="Try it out">
        Practice mode runs Veil without sharing anything. The practice sheet opens in your browser, full of fake private details, and a test notification shows a fake message. Watch
        them disappear in the viewer preview.
      </StepHeader>
      <Card className="p-5">
        <div className="flex items-center gap-4">
          <span className={cn("grid size-11 place-items-center rounded-xl transition-colors", practising ? "bg-accent-fill text-white" : "bg-surface-3 text-fg-2")}>
            <FlaskConical className="size-5" aria-hidden="true" />
          </span>
          <div className="min-w-0 flex-1">
            <div className="text-base font-semibold text-fg">{practising ? "Practising" : "Practice mode"}</div>
            <div className="text-sm text-fg-2">
              {practising
                ? status.highlights
                  ? "A viewer preview and highlights are on your screen. Only you can see them."
                  : "A viewer preview is on your screen. Only you can see it."
                : otherSession
                  ? "You're already protecting a stream, so practice is off."
                  : "Nothing is shared while you practise."}
            </div>
          </div>
          {practising ? (
            <div className="flex gap-2">
              <Button icon={<FileText />} onClick={() => void host.openTestSheet().catch(() => {})}>
                Practice sheet
              </Button>
              <Button icon={<BellRing />} onClick={() => void sendTestNotification(store, host)}>
                Test notification
              </Button>
              <Button ref={stopRef} icon={<Square />} loading={busy} onClick={() => void toggle(false)}>
                Stop
              </Button>
            </div>
          ) : (
            <Button
              ref={startRef}
              variant="primary"
              icon={<FlaskConical />}
              loading={busy}
              disabled={!connected || otherSession}
              onClick={() => void toggle(true)}
            >
              Start practice
            </Button>
          )}
        </div>
      </Card>
      <AnimatePresence initial={false}>
        {practising && (
          <motion.div initial={{ opacity: 0, y: 10 }} animate={{ opacity: 1, y: 0 }} exit={{ opacity: 0 }} transition={spring.page} className="mt-4">
            <LiveStats />
          </motion.div>
        )}
      </AnimatePresence>
      {!connected && <p className="mt-3 text-sm text-warn">Practice needs Veil's engine, which isn't running yet. You can try it later from Home.</p>}
    </>
  );
}

function DoneStep() {
  return (
    <div className="flex flex-col items-center text-center">
      <motion.div initial={{ scale: 0.8, opacity: 0 }} animate={{ scale: 1, opacity: 1 }} transition={spring.pop}>
        <VeilMark tone="active" glyph="eye" size={96} />
      </motion.div>
      <h1 tabIndex={-1} className="font-display text-[36px] font-semibold leading-[44px] tracking-[-0.02em] text-fg focus:outline-none">
        You're all set.
      </h1>
      <p className="mt-3 max-w-[48ch] text-md text-fg-2">
        Start protecting from Home and share “Veil — Protected Stream” in any app. With Discord on, just Go Live.
      </p>
      <ConfigGate>
        {(config, update) => (
          <Card className="mt-7 w-full max-w-md text-left">
            <div className="flex items-center gap-3 px-4 py-3.5">
              <Check className="size-4 shrink-0 text-ok" aria-hidden="true" />
              <span className="flex-1">
                <span className="block text-sm text-fg">Panic key, for emergencies</span>
                <span className="block text-xs text-fg-3">
                  {config.stream.panicMode === "black" ? "Blacks out your stream at once." : "Freezes your stream at once."}
                </span>
              </span>
              {config.hotkeys.panic ? <KeyCombo parts={hotkeyParts(config.hotkeys.panic)} size="sm" /> : <span className="text-sm text-fg-3">Not set</span>}
            </div>
            <div className="border-t border-line">
              <SwitchRow
                title="Start Veil with Windows"
                description="Veil waits in the tray, ready when you go live."
                checked={config.app.launchAtLogin}
                onChange={(on) => update((c) => (c.app.launchAtLogin = on))}
              />
            </div>
            <div className="border-t border-line">
              <SwitchRow
                title="Keep Veil up to date"
                description="Gets signed updates from GitHub and installs them when Veil restarts, never during a stream."
                checked={config.app.autoUpdate ?? true}
                onChange={(on) => update((c) => (c.app.autoUpdate = on))}
              />
            </div>
          </Card>
        )}
      </ConfigGate>
    </div>
  );
}

const variants = {
  enter: (dir: number) => ({ opacity: 0, x: dir * 36 }),
  center: { opacity: 1, x: 0 },
  exit: (dir: number) => ({ opacity: 0, x: dir * -36, transition: { duration: 0.14 } }),
};

/** The one-minute setup: first run, `--welcome`, or General → Run the one-minute setup again. */
export function Welcome({ onDone }: { onDone: () => void }) {
  const store = useStore();
  const host = useHost();
  const status = useVeil((s) => s.status);
  const [[step, dir], setStep] = useState<[number, number]>([0, 1]);
  const last = STEPS.length - 1;

  const navigated = useRef(false);
  const go = (next: number) => {
    navigated.current = true;
    setStep([Math.max(0, Math.min(last, next)), next > step ? 1 : -1]);
  };
  // A new step takes focus to its heading, so it's announced and Tab starts there.
  const stepRef = useCallback((el: HTMLDivElement | null) => {
    if (!el || !navigated.current) return;
    navigated.current = false;
    el.querySelector<HTMLElement>("h1")?.focus({ preventScroll: true });
  }, []);

  const finish = () => {
    if (status.state === "practice") void store.run("practice.set", { enabled: false });
    void host.closeTestSheet().catch(() => {});
    void store.flush();
    onDone();
  };

  useEffect(() => {
    document.getElementById(MAIN_ID)?.scrollTo({ top: 0 });
  }, [step]);

  const body = [<Intro key="0" />, <ProtectStep key="1" />, <WordsStep key="2" />, <StyleStep key="3" />, <DiscordStep key="4" />, <BrowserStep key="5" />, <PracticeStep key="6" />, <DoneStep key="7" />][step];

  return (
    <div className="flex h-full flex-col">
      <nav aria-label="Setup progress" className="mx-auto mt-2 flex w-full max-w-[720px] items-center gap-1.5 px-8">
        {STEPS.map((name, i) => (
          <button
            key={name}
            type="button"
            onClick={() => i < step && go(i)}
            disabled={i >= step}
            aria-current={i === step ? "step" : undefined}
            aria-label={`Step ${i + 1} of ${STEPS.length}: ${name}`}
            className="group flex-1 py-2 disabled:cursor-default"
          >
            <span className="relative block h-1 overflow-clip rounded-full bg-surface-3">
              <motion.span
                className="absolute inset-0 origin-left rounded-full bg-accent-fill"
                initial={false}
                animate={{ scaleX: i <= step ? 1 : 0 }}
                transition={spring.page}
              />
            </span>
            <span className={cn("mt-1.5 block text-left text-2xs font-medium transition-colors", i === step ? "text-fg" : i < step ? "text-fg-2 group-hover:text-fg" : "text-fg-3")}>
              {name}
            </span>
          </button>
        ))}
      </nav>

      <main id={MAIN_ID} tabIndex={-1} aria-label="Setup" className="min-h-0 flex-1 overflow-y-auto focus:outline-none">
        <div className={cn("mx-auto w-full max-w-[720px] px-8 pb-8", step === 0 || step === last ? "pt-10" : "pt-8")}>
          <AnimatePresence mode="wait" custom={dir} initial={false}>
            <motion.div ref={stepRef} key={step} custom={dir} variants={variants} initial="enter" animate="center" exit="exit" transition={spring.page}>
              {body}
            </motion.div>
          </AnimatePresence>
        </div>
      </main>

      <footer className="border-t border-layer-line">
        <div className="mx-auto flex w-full max-w-[720px] items-center justify-between gap-3 px-8 py-4">
          <div>
            {step === 0 ? (
              <Button key="skip" variant="ghost" onClick={finish}>
                Skip setup
              </Button>
            ) : step < last ? (
              <Button key="back" variant="ghost" icon={<ArrowLeft />} onClick={() => go(step - 1)}>
                Back
              </Button>
            ) : null}
          </div>
          <div className="flex items-center gap-3">
            <span className="tabular text-xs text-fg-3">
              <span className="sr-only">Step </span>
              {step + 1} of {STEPS.length}
            </span>
            {step < last ? (
              <Button key="next" variant="primary" size="lg" iconEnd={<ArrowRight />} onClick={() => go(step + 1)}>
                {step === 0 ? "Get started" : step === last - 1 ? "Finish" : "Continue"}
              </Button>
            ) : (
              <Button key="open" variant="primary" size="lg" iconEnd={<ArrowRight />} onClick={finish}>
                Open Veil
              </Button>
            )}
          </div>
        </div>
      </footer>
    </div>
  );
}

import type { ReactNode } from "react";
import type { StyleConfig } from "@shared/config";
import { AnimatePresence, motion } from "motion/react";
import { ChevronRight, Globe, Keyboard, ListChecks, MessageSquare, Palette, ShieldCheck } from "lucide-react";
import { Hero } from "@/components/home/Hero";
import { LiveControls } from "@/components/home/LiveControls";
import { LiveStats } from "@/components/home/LiveStats";
import { ShareGuide } from "@/components/home/ShareGuide";
import { DiscordShownBanner } from "@/components/discord/DiscordShownBanner";
import { LastReportCard, LifetimeCard, PerfCard } from "@/components/reports/HomeCards";
import { Button } from "@/components/ui/button";
import { Banner, KeyCombo } from "@/components/ui/feedback";
import { Section } from "@/components/ui/layout";
import type { PageId } from "@/engine/types";
import { STRICTNESS_COPY, STYLE_COPY } from "@/lib/copy";
import { hotkeyParts } from "@/lib/hotkeys";
import { browsersSummary, connectedKinds } from "@/lib/browsers";
import { itemVariants, listVariants } from "@/lib/motion";
import { useNav } from "@/lib/nav";
import { useBrowsers } from "@/lib/useBrowsers";
import { useIntegrations } from "@/lib/useIntegrations";
import { enabledCount } from "@/store/configEdit";
import { healthProblems, isActive, isStandalone, plural } from "@/store/derive";
import { useStore, useVeil } from "@/store/react";

function SummaryLink({ icon, title, value, to }: { icon: ReactNode; title: string; value: ReactNode; to: PageId }) {
  const { navigate } = useNav();
  return (
    <motion.button
      variants={itemVariants}
      type="button"
      onClick={() => navigate(to)}
      className="group flex items-center gap-3 rounded-xl border border-line bg-surface px-4 py-3.5 text-left shadow-card transition-colors duration-150 hover:bg-surface-2"
    >
      <span className="grid size-9 shrink-0 place-items-center rounded-lg bg-surface-3 text-fg-2 transition-colors group-hover:text-accent [&_svg]:size-[18px]">
        {icon}
      </span>
      <span className="min-w-0 flex-1">
        <span className="block text-xs font-medium text-fg-2">{title}</span>
        <span className="mt-0.5 block truncate text-base font-semibold text-fg">{value}</span>
      </span>
      <ChevronRight className="size-4 text-fg-3 transition-transform duration-150 group-hover:translate-x-0.5" aria-hidden="true" />
    </motion.button>
  );
}

function DiscordSummary() {
  const { load } = useIntegrations();
  const value =
    load.state !== "ready"
      ? load.state === "loading"
        ? "Checking…"
        : "Couldn't check"
      : load.installs.length === 0
        ? "Not found on this PC"
        : load.installs.some((i) => i.enabled)
          ? `On in ${load.installs
              .filter((i) => i.enabled)
              .map((i) => i.name.replace("Discord ", "").replace("Discord", "Stable"))
              .join(", ")}`
          : "Off";
  return <SummaryLink icon={<MessageSquare />} title="Discord" value={value} to="integrations" />;
}

function BrowsersSummary() {
  const { load } = useBrowsers();
  const health = useVeil((s) => s.health);
  const value =
    load.state === "ready" ? browsersSummary(load.info, connectedKinds(health)).title : load.state === "loading" ? "Checking…" : "Couldn't check";
  return <SummaryLink icon={<Globe />} title="Browser extension" value={value} to="browsers" />;
}

/** What's set up, at a glance, when nothing is running. */
function IdleSummary() {
  const config = useVeil((s) => s.config);
  if (!config) return null;
  const { on, total } = enabledCount(config);
  return (
    <Section title="Your protection">
      <motion.div variants={listVariants} initial="hidden" animate="show" className="grid grid-cols-2 gap-3">
        <SummaryLink
          icon={<ShieldCheck />}
          title="What Veil hides"
          value={`${on} of ${total} kinds · ${STRICTNESS_COPY[config.strictness].name}`}
          to="protection"
        />
        <SummaryLink
          icon={<ListChecks />}
          title="Your rules"
          value={`${plural(config.personalWords.length, "personal word")} · ${plural(config.appRules.length + config.blockedSites.length + config.blockedLinks.length, "app, site or page", "apps, sites and pages")}`}
          to="rules"
        />
        <SummaryLink
          icon={<Palette />}
          title="Hide style"
          value={`${STYLE_COPY[config.style.kind].name}${config.style.label ? " with a label" : ""}${hideStyleExtras(config.style)}`}
          to="appearance"
        />
        <SummaryLink
          icon={<Keyboard />}
          title="Panic key"
          value={config.hotkeys.panic ? <KeyCombo parts={hotkeyParts(config.hotkeys.panic)} size="sm" /> : "Not set"}
          to="hotkeys"
        />
        <DiscordSummary />
        <BrowsersSummary />
      </motion.div>
    </Section>
  );
}

function HealthBanners() {
  const store = useStore();
  const health = useVeil((s) => s.health);
  const problems = healthProblems(health).filter((c) => !c.critical && !c.id.startsWith("hotkey"));
  const hotkeyProblems = healthProblems(health).filter((c) => c.id.startsWith("hotkey"));
  const { navigate } = useNav();
  return (
    <AnimatePresence initial={false}>
      {problems.length > 0 && (
        <Banner
          key="health"
          tone="warn"
          title={problems.length === 1 ? "Something needs a look" : `${problems.length} things need a look`}
          className="mb-3"
          actions={
            <Button size="sm" variant="ghost" onClick={() => void store.checkHealth()}>
              Check again
            </Button>
          }
        >
          {problems.length === 1 ? (
            problems[0]?.message
          ) : (
            <ul className="list-disc space-y-0.5 pl-4">
              {problems.slice(0, 4).map((c) => (
                <li key={c.id}>{c.message}</li>
              ))}
            </ul>
          )}
        </Banner>
      )}
      {hotkeyProblems.length > 0 && (
        <Banner
          key="hotkeys"
          tone="warn"
          title={hotkeyProblems.length === 1 ? "A hotkey isn't working" : "Some hotkeys aren't working"}
          className="mb-3"
          actions={
            <Button size="sm" variant="ghost" onClick={() => navigate("hotkeys")}>
              Fix hotkeys
            </Button>
          }
        >
          Another app is using it. Pick a different combination.
        </Banner>
      )}
    </AnimatePresence>
  );
}

/** ", 2 types differ, matches Discord" for the Home summary. */
function hideStyleExtras(style: StyleConfig): string {
  const own = Object.keys(style.byType).length;
  return `${own ? `, ${plural(own, "type", "types")} differ${own === 1 ? "s" : ""}` : ""}${style.matchTheme ? ", matches Discord" : ""}`;
}

export function Home() {
  const status = useVeil((s) => s.status);
  const active = isActive(status);
  const standalone = isStandalone(status);

  return (
    <div>
      <h1 tabIndex={-1} className="sr-only">
        Home
      </h1>
      <HealthBanners />
      <div className="mb-3 empty:hidden">
        <LastReportCard />
      </div>
      <Hero />
      <AnimatePresence mode="popLayout" initial={false}>
        {active ? (
          <motion.div
            key="live"
            initial={{ opacity: 0, y: 12 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, transition: { duration: 0.12 } }}
            className="mt-6 space-y-6"
          >
            <DiscordShownBanner />
            {standalone && <ShareGuide />}
            <LiveStats />
            <Section title="Live controls" className="mb-0">
              <LiveControls />
            </Section>
            <PerfCard />
          </motion.div>
        ) : (
          <motion.div
            key="idle"
            initial={{ opacity: 0, y: 12 }}
            animate={{ opacity: 1, y: 0 }}
            exit={{ opacity: 0, transition: { duration: 0.12 } }}
            className="mt-6"
          >
            <div className="mb-7 space-y-3">
              <LifetimeCard />
              <PerfCard />
            </div>
            <motion.div initial="hidden" animate="show">
              <IdleSummary />
            </motion.div>
            <Section title="Live controls" description="These work once you start protecting or practising." className="mb-0">
              <LiveControls />
            </Section>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}

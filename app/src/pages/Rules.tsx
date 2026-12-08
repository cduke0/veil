import { useEffect, useId, useMemo, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { AppWindow, Eye, EyeOff, Globe, Link2, Lock, Plus, Trash2, VenetianMask } from "lucide-react";
import type { AppAction, AppRule } from "@shared/config";
import { ConfigGate, type UpdateConfig } from "@/components/ConfigGate";
import { SaveIndicator } from "@/components/shell/SaveIndicator";
import { Button } from "@/components/ui/button";
import { ChipInput } from "@/components/ui/chip-input";
import { EmptyState } from "@/components/ui/feedback";
import { Card, PageBody, PageHeader, Section } from "@/components/ui/layout";
import { SwitchRow } from "@/components/ui/rows";
import { Segmented } from "@/components/ui/segmented";
import { APP_ACTION_COPY } from "@/lib/copy";
import { refocusIfLost } from "@/lib/focus";
import { spring } from "@/lib/motion";
import {
  addEntries,
  linkHasPage,
  looksLikeDomain,
  looksLikeLink,
  MAX_LINK_LEN,
  normalizeDomain,
  normalizeExe,
  normalizeLink,
  removeAppRule,
  removeEntry,
  splitLinks,
  upsertAppRule,
} from "@/store/configEdit";
import { useStore } from "@/store/react";

const ACTIONS: AppAction[] = ["always_hide", "never_touch", "notifications_only"];

/** Exe names of windows that are open right now, for quick picks. */
function useRunningApps(): string[] {
  const store = useStore();
  const [apps, setApps] = useState<string[]>([]);
  useEffect(() => {
    let alive = true;
    store
      .call("sources.list", {})
      .then((s) => {
        if (!alive) return;
        const names = [...new Set(s.windows.map((w) => normalizeExe(w.exe)).filter(Boolean))];
        setApps(names.sort());
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [store]);
  return apps;
}

function AppRules({ rules, update }: { rules: AppRule[]; update: UpdateConfig }) {
  const running = useRunningApps();
  const [text, setText] = useState("");
  const [error, setError] = useState<string | null>(null);
  const inputRef = useRef<HTMLInputElement>(null);
  const errorId = useId();
  const suggestions = useMemo(() => running.filter((exe) => !rules.some((r) => r.exe === exe)).slice(0, 8), [running, rules]);

  const add = (raw: string) => {
    const exe = normalizeExe(raw);
    if (!exe) {
      setError("Type the app's name, like spotify or bitwarden.exe.");
      return;
    }
    if (rules.some((r) => r.exe === exe)) {
      setError(`${exe} already has a rule.`);
      return;
    }
    update((c) => (c.appRules = upsertAppRule(c.appRules, exe, "always_hide")));
    setText("");
    setError(null);
  };

  return (
    <Card>
      {rules.length === 0 ? (
        <EmptyState icon={<AppWindow />} title="No app rules yet" className="py-7">
          Veil already knows password managers and banking apps. Add any other app you want handled your way.
        </EmptyState>
      ) : (
        <ul>
          <AnimatePresence initial={false}>
            {rules.map((rule) => (
              <motion.li
                key={rule.exe}
                layout
                initial={{ opacity: 0, y: -6 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0, transition: { duration: 0.12 } }}
                transition={spring.page}
                className="flex items-center gap-3 border-b border-line px-4 py-3"
              >
                <span aria-hidden="true" className="grid size-8 shrink-0 place-items-center rounded-md bg-surface-3 text-xs font-bold uppercase text-fg-2">
                  {rule.exe.charAt(0)}
                </span>
                <span className="min-w-0 flex-1">
                  <span className="block truncate text-base font-medium text-fg" data-selectable>
                    {rule.exe}
                  </span>
                  <span className="block text-xs text-fg-2">{APP_ACTION_COPY[rule.action].description}</span>
                </span>
                <Segmented
                  size="sm"
                  label={`What Veil does with ${rule.exe}`}
                  value={rule.action}
                  onChange={(action) => update((c) => (c.appRules = upsertAppRule(c.appRules, rule.exe, action)))}
                  options={ACTIONS.map((a) => ({ value: a, label: APP_ACTION_COPY[a].name }))}
                />
                <Button
                  size="icon-sm"
                  variant="ghost"
                  aria-label={`Remove the rule for ${rule.exe}`}
                  onClick={() => {
                    update((c) => (c.appRules = removeAppRule(c.appRules, rule.exe)));
                    refocusIfLost(() => inputRef.current);
                  }}
                >
                  <Trash2 />
                </Button>
              </motion.li>
            ))}
          </AnimatePresence>
        </ul>
      )}
      <div className="px-4 py-3.5">
        <form
          className="flex gap-2"
          onSubmit={(e) => {
            e.preventDefault();
            add(text);
          }}
        >
          <input
            ref={inputRef}
            value={text}
            onChange={(e) => {
              setText(e.target.value);
              setError(null);
            }}
            placeholder="App name, e.g. spotify.exe"
            aria-label="App to add"
            aria-invalid={error ? true : undefined}
            aria-describedby={error ? errorId : undefined}
            spellCheck={false}
            className="h-8 flex-1 rounded-md border border-line-strong bg-surface px-3 text-base text-fg outline-none placeholder:text-fg-3 focus:border-focus"
          />
          <Button type="submit" icon={<Plus />} disabled={!text.trim()}>
            Add app
          </Button>
        </form>
        <div id={errorId} className="mt-1.5 min-h-[18px] text-sm text-warn" aria-live="polite">
          {error}
        </div>
        {suggestions.length > 0 && (
          <div className="mt-1 flex flex-wrap items-center gap-1.5">
            <span className="mr-1 text-xs text-fg-3">Open now:</span>
            {suggestions.map((exe) => (
              <button
                key={exe}
                type="button"
                onClick={() => {
                  add(exe);
                  refocusIfLost(() => inputRef.current);
                }}
                aria-label={`Add ${exe}`}
                className="inline-flex h-6 items-center gap-1 rounded-full border border-line bg-surface-2 px-2.5 text-xs text-fg-2 transition-colors hover:border-line-strong hover:text-fg"
              >
                <Plus className="size-3" aria-hidden="true" />
                {exe}
              </button>
            ))}
          </div>
        )}
      </div>
    </Card>
  );
}

export function Rules() {
  const [masked, setMasked] = useState(false);
  return (
    <>
      <PageHeader title="Rules" description="Your own words, things to leave alone, and apps and sites to handle your way." aside={<SaveIndicator />} />
      <ConfigGate>
        {(config, update) => (
          <PageBody>
            <Section
              title="Your personal words"
              description="Your name, school, street, suburb, workplace. Veil hides them wherever they appear."
              action={
                <Button
                  size="sm"
                  variant="ghost"
                  icon={masked ? <Eye /> : <EyeOff />}
                  aria-label={masked ? "Show your personal words" : "Blur your personal words"}
                  onClick={() => setMasked((m) => !m)}
                >
                  {masked ? "Show" : "Blur"}
                </Button>
              }
            >
              <ChipInput
                label="Add a personal word"
                placeholder="Type a word or phrase and press Enter"
                values={config.personalWords}
                masked={masked}
                onAdd={(raw) => {
                  const r = addEntries(config.personalWords, raw);
                  if (r.added.length) update((c) => (c.personalWords = r.list));
                  return r.note;
                }}
                onRemove={(v) => update((c) => (c.personalWords = removeEntry(c.personalWords, v)))}
                emptyHint="Tip: paste a list separated by commas."
              />
              <p className="-mt-0.5 flex items-center gap-1.5 px-1 text-xs text-fg-3">
                <Lock className="size-3" aria-hidden="true" />
                Kept only on this PC. This window never shows up in your stream.
              </p>
            </Section>

            <Section title="Never hide" description="Things that look private but are fine to show, like your public gamertag or a work email.">
              <ChipInput
                label="Add something Veil should never hide"
                placeholder="e.g. hello@mystudio.com"
                values={config.neverHide}
                onAdd={(raw) => {
                  const r = addEntries(config.neverHide, raw);
                  if (r.added.length) update((c) => (c.neverHide = r.list));
                  return r.note;
                }}
                onRemove={(v) => update((c) => (c.neverHide = removeEntry(c.neverHide, v)))}
              />
            </Section>

            <Section title="Apps" description="Always hide an app, leave it alone, or only hide its popups.">
              <AppRules rules={config.appRules} update={update} />
            </Section>

            <Section title="Blocked sites" description="Veil covers these sites as a whole page in any browser. Subdomains count too.">
              <ChipInput
                label="Add a site to always hide"
                placeholder="e.g. mybank.com"
                chipIcon={<Globe />}
                values={config.blockedSites}
                onAdd={(raw) => {
                  const r = addEntries(config.blockedSites, raw, (s) => {
                    const d = normalizeDomain(s);
                    return looksLikeDomain(d) ? d : "";
                  });
                  if (r.added.length) update((c) => (c.blockedSites = r.list));
                  return r.note;
                }}
                onRemove={(v) => update((c) => (c.blockedSites = removeEntry(c.blockedSites, v)))}
                emptyHint="Paste a full link if that's easier. Veil keeps just the site."
              />
            </Section>

            <Section
              title="Blocked pages"
              description="Hide one page or part of a site, not the whole site. Everything under it counts too, like every issue in a repo."
            >
              <ChipInput
                label="Add a page to always hide"
                placeholder="e.g. github.com/me/private-repo"
                chipIcon={<Link2 />}
                commaSeparates={false}
                values={config.blockedLinks}
                onAdd={(raw) => {
                  let wholeSite = false;
                  const r = addEntries(
                    config.blockedLinks,
                    raw,
                    (s) => {
                      const link = normalizeLink(s);
                      if (!looksLikeLink(link)) return "";
                      if (!linkHasPage(link)) {
                        wholeSite = true;
                        return "";
                      }
                      return link;
                    },
                    { maxLen: MAX_LINK_LEN, split: splitLinks },
                  );
                  if (r.added.length) update((c) => (c.blockedLinks = r.list));
                  return wholeSite ? "That's a whole site. Add it under Blocked sites instead." : r.note;
                }}
                onRemove={(v) => update((c) => (c.blockedLinks = removeEntry(c.blockedLinks, v)))}
                emptyHint="Paste the link from your address bar. Or use “Just this page” on Home while you protect."
              />
            </Section>

            <Section title="Private windows" description="Incognito in Chrome, InPrivate in Edge, private windows in Firefox and Brave.">
              <SwitchRow
                icon={<VenetianMask />}
                title="Hide private windows"
                description="Covered whole while you protect. A browser window stays covered until Veil can tell it isn't private."
                checked={config.hidePrivateWindows}
                onChange={(on) => update((c) => (c.hidePrivateWindows = on))}
              >
                {config.hidePrivateWindows && !config.scanning.uia && (
                  <p className="px-1 text-xs text-warn">
                    UI Automation is off in Scanning, so Veil can't check Chrome and other Chromium windows. They all stay covered.
                  </p>
                )}
              </SwitchRow>
            </Section>
          </PageBody>
        )}
      </ConfigGate>
    </>
  );
}

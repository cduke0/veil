import { useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { Bell, ChevronDown, Code, CreditCard, Gamepad2, Globe, KeyRound, Lock, MessageSquare, UserRound, type LucideIcon } from "lucide-react";
import { ALWAYS_ON, categoryEnabled, type CategoryGroup, type Config } from "@shared/config";
import { Badge } from "@/components/ui/feedback";
import { Card } from "@/components/ui/layout";
import { Switch } from "@/components/ui/switch";
import type { UpdateConfig } from "@/components/ConfigGate";
import { cn } from "@/lib/cn";
import { CATEGORY_COPY, GROUP_COPY } from "@/lib/copy";
import { itemVariants, listVariants, spring } from "@/lib/motion";
import { categoriesIn, categoryNote, GROUP_ORDER, groupState, setCategory, setGroup, togglableIn } from "@/store/configEdit";

export const GROUP_ICON: Record<CategoryGroup, LucideIcon> = {
  logins_and_secrets: KeyRound,
  personal_details: UserRound,
  money: CreditCard,
  notifications: Bell,
  discord: MessageSquare,
  browser: Globe,
  coding: Code,
  whole_apps_and_sites: Lock,
  gaming: Gamepad2,
};

function GroupCard({ group, config, update, expandable }: { group: CategoryGroup; config: Config; update: UpdateConfig; expandable: boolean }) {
  const [open, setOpen] = useState(false);
  const Icon = GROUP_ICON[group];
  const state = groupState(config, group);
  const togglable = togglableIn(group);
  const locked = togglable.length === 0;
  const cats = categoriesIn(group);
  const onCount = togglable.filter((c) => categoryEnabled(config, c)).length;
  const panelId = `group-${group}`;
  const Heading = expandable ? "button" : "div";

  return (
    <motion.div variants={itemVariants}>
      <Card className="overflow-clip">
        <div className="flex items-center gap-3.5 px-4 py-3.5">
          <span
            className={cn(
              "grid size-9 shrink-0 place-items-center rounded-lg transition-colors duration-200 [&_svg]:size-[18px]",
              state === "off" ? "bg-surface-3 text-fg-3" : "bg-accent-soft text-accent",
            )}
          >
            <Icon aria-hidden="true" />
          </span>
          {/* Plain text when there's nothing to expand (setup), not a disabled button. */}
          <Heading
            {...(expandable
              ? { type: "button" as const, onClick: () => setOpen((o) => !o), "aria-expanded": open, "aria-controls": panelId }
              : {})}
            className="min-w-0 flex-1 text-left"
          >
            <span className="flex items-center gap-2">
              <span className="text-base font-semibold text-fg">{GROUP_COPY[group].name}</span>
              {locked ? (
                <Badge>Always on</Badge>
              ) : state === "mixed" ? (
                <Badge tone="warn">
                  {onCount} of {togglable.length} on
                </Badge>
              ) : null}
            </span>
            <span className="mt-0.5 block text-sm text-fg-2">{GROUP_COPY[group].description}</span>
          </Heading>
          {expandable && (
            <button
              type="button"
              onClick={() => setOpen((o) => !o)}
              aria-label={`${open ? "Hide" : "Show"} ${GROUP_COPY[group].name} details`}
              aria-expanded={open}
              aria-controls={panelId}
              className="grid size-8 place-items-center rounded-md text-fg-3 transition-colors hover:bg-surface-2 hover:text-fg"
            >
              <motion.span animate={{ rotate: open ? 180 : 0 }} transition={spring.snappy} className="grid place-items-center">
                <ChevronDown className="size-4" aria-hidden="true" />
              </motion.span>
            </button>
          )}
          {!locked && (
            <Switch
              label={`Hide ${GROUP_COPY[group].name.toLowerCase()}`}
              checked={state !== "off"}
              onChange={(on) => update((c) => setGroup(c, group, on))}
            />
          )}
        </div>
        <AnimatePresence initial={false}>
          {expandable && open && (
            <motion.div
              id={panelId}
              initial={{ opacity: 0, height: 0 }}
              animate={{ opacity: 1, height: "auto" }}
              exit={{ opacity: 0, height: 0 }}
              transition={{ duration: 0.22, ease: [0.16, 1, 0.3, 1] }}
            >
              <ul className="border-t border-line">
                {cats.map((c) => {
                  const always = ALWAYS_ON.has(c);
                  return (
                    <li key={c} className="flex items-center gap-3 py-2.5 pl-[66px] pr-4 [&+&]:border-t [&+&]:border-line">
                      <div className="min-w-0 flex-1">
                        <div className="text-sm font-medium text-fg">{CATEGORY_COPY[c].name}</div>
                        <div className="text-xs text-fg-2">{categoryNote(config, c) ?? CATEGORY_COPY[c].description}</div>
                      </div>
                      {always ? (
                        <Lock className="size-3.5 text-fg-3" role="img" aria-label="Always on" />
                      ) : (
                        <Switch
                          size="sm"
                          label={CATEGORY_COPY[c].name}
                          checked={categoryEnabled(config, c)}
                          onChange={(on) => update((d) => setCategory(d, c, on))}
                        />
                      )}
                    </li>
                  );
                })}
              </ul>
            </motion.div>
          )}
        </AnimatePresence>
      </Card>
    </motion.div>
  );
}

/** Every category, grouped, with group switches and per-type detail. */
export function CategoryGroups({
  config,
  update,
  expandable = true,
  groups = GROUP_ORDER,
}: {
  config: Config;
  update: UpdateConfig;
  expandable?: boolean;
  groups?: readonly CategoryGroup[];
}) {
  return (
    <motion.div variants={listVariants} initial="hidden" animate="show" className="space-y-2.5">
      {groups.map((g) => (
        <GroupCard key={g} group={g} config={config} update={update} expandable={expandable} />
      ))}
    </motion.div>
  );
}

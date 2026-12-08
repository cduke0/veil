import { useEffect, useState } from "react";
import { motion } from "motion/react";
import { ArrowRight } from "lucide-react";
import { Button } from "@/components/ui/button";
import { Dialog } from "@/components/ui/overlay";
import { CHANGELOG, lastSeenVersion, notesFor, onShowWhatsNew, rememberSeen, whatsNewAtStart, type Release } from "@/lib/changelog";
import { UPDATE_COPY, WHATS_NEW_COPY } from "@/lib/copy";
import { itemVariants, listVariants } from "@/lib/motion";
import { useNav } from "@/lib/nav";
import { promptFor, useUpdates } from "@/lib/updates";

/**
 * The two update dialogs, on whatever page is open: "Update ready" when a
 * downloaded update waits for a restart, and "What's new" once after Veil
 * updated. The ready prompt goes first.
 */
export function UpdateDialogs({ version }: { version: string }) {
  const { status, restart, restarting, canRestart } = useUpdates();
  const [dismissed, setDismissed] = useState<ReadonlySet<string>>(() => new Set());
  const ready = promptFor(status, dismissed);
  return (
    <>
      <UpdateReady
        version={ready}
        canRestart={canRestart}
        restarting={restarting}
        onRestart={() => void restart()}
        onLater={(v) => setDismissed((d) => new Set(d).add(v))}
      />
      <WhatsNew version={version} held={ready !== null} />
    </>
  );
}

/** Once per version per run. Later leaves it for the next start. */
function UpdateReady({
  version,
  canRestart,
  restarting,
  onRestart,
  onLater,
}: {
  version: string | null;
  canRestart: boolean;
  restarting: boolean;
  onRestart: () => void;
  onLater: (version: string) => void;
}) {
  // Keep the version on screen while the dialog animates out.
  const [shown, setShown] = useState(version);
  if (version && version !== shown) setShown(version);
  const later = () => {
    if (shown) onLater(shown);
  };
  const C = UPDATE_COPY.ready;
  return (
    <Dialog
      open={version !== null}
      onOpenChange={(open) => {
        if (!open) later();
      }}
      title={
        <>
          {C.title}{" "}
          <span className="ml-1 font-sans text-sm font-medium text-fg-3">Veil {shown}</span>
        </>
      }
      description={C.body}
      className="w-[min(440px,calc(100vw-48px))]"
      footer={
        <>
          {!canRestart && <span className="mr-auto text-sm text-fg-2">{C.busy}</span>}
          <Button variant="ghost" onClick={later}>
            {C.later}
          </Button>
          <Button variant="primary" loading={restarting} disabled={!canRestart} onClick={onRestart}>
            {C.restart}
          </Button>
        </>
      }
    />
  );
}

/**
 * The changelog's highlights: by itself once after an update (versions the
 * user hasn't seen yet), and from General's What's new any time.
 */
function WhatsNew({ version, held }: { version: string; held: boolean }) {
  const { navigate } = useNav();
  const [due] = useState(() => whatsNewAtStart(CHANGELOG, lastSeenVersion(), version));
  const [view, setView] = useState<{ releases: Release[]; afterUpdate: boolean } | null>(
    due.length ? { releases: due, afterUpdate: true } : null,
  );

  useEffect(() => {
    // A first install, or nothing new: start counting from this version.
    if (!due.length) rememberSeen(version);
  }, [due, version]);

  useEffect(
    () =>
      onShowWhatsNew(() => {
        const notes = notesFor(CHANGELOG, version);
        if (notes) setView({ releases: [notes], afterUpdate: false });
      }),
    [version],
  );

  // Keep the content while the dialog animates out.
  const [shown, setShown] = useState(view);
  if (view && view !== shown) setShown(view);
  const close = () => {
    setView(null);
    rememberSeen(version);
  };
  const C = WHATS_NEW_COPY;
  const releases = shown?.releases ?? [];
  const newest = releases[0]?.version ?? version;
  const several = releases.length > 1;

  return (
    <Dialog
      open={view !== null && !held}
      onOpenChange={(open) => {
        if (!open) close();
      }}
      title={C.title(newest)}
      description={shown?.afterUpdate ? C.afterUpdate : C.manual}
      className="w-[min(520px,calc(100vw-48px))]"
      footer={
        <Button variant="primary" onClick={close}>
          {C.done}
        </Button>
      }
    >
      <div className="space-y-4">
        {releases.map((r) => (
          <section key={r.version} aria-label={several ? C.version(r.version) : undefined}>
            {several && <h3 className="mb-1.5 text-2xs font-semibold uppercase tracking-wider text-fg-3">{C.version(r.version)}</h3>}
            <motion.ul className="-mx-2 space-y-0.5" variants={listVariants} initial="hidden" animate="show">
              {r.highlights.map((h) => (
                <motion.li key={h.title} variants={itemVariants} className="flex items-start gap-3 rounded-lg px-2 py-2">
                  <span className="mt-2 size-1.5 shrink-0 rounded-full bg-accent" aria-hidden="true" />
                  <div className="min-w-0 flex-1">
                    <div className="text-base font-medium text-fg">{h.title}</div>
                    <p className="mt-0.5 text-sm text-fg-2">{h.body}</p>
                  </div>
                  {h.page && (
                    <Button
                      size="sm"
                      variant="ghost"
                      className="mt-0.5"
                      iconEnd={<ArrowRight />}
                      aria-label={`${C.showMe}: ${h.title}`}
                      onClick={() => {
                        close();
                        navigate(h.page!);
                      }}
                    >
                      {C.showMe}
                    </Button>
                  )}
                </motion.li>
              ))}
            </motion.ul>
          </section>
        ))}
      </div>
    </Dialog>
  );
}

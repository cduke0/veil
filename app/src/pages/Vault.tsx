import { useEffect, useMemo, useState, useSyncExternalStore } from "react";
import { AnimatePresence, motion } from "motion/react";
import { Eye, EyeOff, KeyRound, Lock, Plus, ShieldCheck, Trash2 } from "lucide-react";
import { VAULT_MAX_LABEL_CHARS } from "@shared/protocol";
import { Button } from "@/components/ui/button";
import { Banner, EmptyState, ErrorState, Skeleton } from "@/components/ui/feedback";
import { Card, PageBody, PageHeader, Section } from "@/components/ui/layout";
import { Dialog } from "@/components/ui/overlay";
import { spring } from "@/lib/motion";
import { entryTitle, formatAdded, LENGTH_COPY, MATCHING_COPY, prepareValue, STATUS_COPY, STORAGE_NOTES, VaultModel } from "@/lib/vault";
import { useStore, useVeil } from "@/store/react";

const INPUT =
  "h-9 w-full rounded-md border border-line-strong bg-surface px-3 text-base text-fg outline-none placeholder:text-fg-3 focus:border-focus disabled:opacity-60";

/** Add a value: a label, the value (masked unless shown), and Save. */
function AddForm({ model, disabled }: { model: VaultModel; disabled: boolean }) {
  const store = useStore();
  const [label, setLabel] = useState("");
  const [value, setValue] = useState("");
  const [shown, setShown] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const note = value.trim() ? prepareValue(value).note : null;

  const save = async () => {
    setBusy(true);
    const outcome = await model.add(label, value);
    setBusy(false);
    if (!outcome.ok) {
      setError(outcome.error);
      return;
    }
    // Drop the value straight away: it lives in the engine now.
    setValue("");
    setLabel("");
    setShown(false);
    setError(null);
    store.toast({ level: "success", title: "Saved to your vault", message: "Veil hides it wherever it appears." });
  };

  return (
    <Card className="px-4 py-4">
      <form
        className="grid gap-3"
        onSubmit={(e) => {
          e.preventDefault();
          void save();
        }}
      >
        <label className="grid gap-1.5">
          <span className="text-sm font-medium text-fg">What is it?</span>
          <input
            value={label}
            onChange={(e) => setLabel(e.target.value)}
            maxLength={VAULT_MAX_LABEL_CHARS}
            placeholder="e.g. Email password, Stripe live key"
            disabled={disabled}
            spellCheck={false}
            autoComplete="off"
            className={INPUT}
          />
        </label>
        <label className="grid gap-1.5">
          <span className="text-sm font-medium text-fg">The value to hide</span>
          <span className="flex gap-2">
            <input
              type={shown ? "text" : "password"}
              value={value}
              onChange={(e) => {
                setValue(e.target.value);
                setError(null);
              }}
              placeholder="Paste your real password, key or token"
              aria-invalid={error ? true : undefined}
              aria-describedby="vault-value-help"
              disabled={disabled}
              spellCheck={false}
              autoComplete="off"
              autoCorrect="off"
              autoCapitalize="off"
              data-selectable
              className={`${INPUT} font-mono`}
            />
            <Button
              type="button"
              variant="ghost"
              size="icon"
              aria-label={shown ? "Hide the value" : "Show the value"}
              aria-pressed={shown}
              onClick={() => setShown((s) => !s)}
              disabled={disabled}
            >
              {shown ? <EyeOff /> : <Eye />}
            </Button>
          </span>
        </label>
        <div className="flex items-start justify-between gap-4">
          <div id="vault-value-help" className="min-h-[20px] text-sm" aria-live="polite">
            {error ? <span className="text-warn">{error}</span> : <span className="text-fg-2">{note ?? "Veil's window never shows on stream, so it's safe to show it while you check it."}</span>}
          </div>
          <Button type="submit" icon={<Plus />} disabled={disabled || busy || !value.trim()}>
            Save to vault
          </Button>
        </div>
      </form>
    </Card>
  );
}

export function Vault() {
  const store = useStore();
  const connected = useVeil((s) => s.connection.state === "connected");
  const model = useMemo(() => new VaultModel((method, params) => store.call(method, params)), [store]);
  const state = useSyncExternalStore(model.subscribe, model.getState);
  const [confirmClear, setConfirmClear] = useState(false);

  useEffect(() => {
    if (connected) void model.refresh();
  }, [connected, model]);

  const listing = state.listing;
  const status = listing?.status ?? "ready";
  const entries = listing?.entries ?? [];
  const full = listing ? entries.length >= listing.maxEntries : false;

  const clear = async () => {
    setConfirmClear(false);
    const err = await model.clear();
    if (err) store.toast({ level: "error", title: "Couldn't clear your vault", message: err });
    else store.toast({ level: "success", title: "Vault cleared", message: "Every saved value is gone from this PC." });
  };

  const remove = async (id: string) => {
    const err = await model.remove(id);
    if (err) store.toast({ level: "error", title: "Couldn't remove it", message: err });
  };

  return (
    <>
      <PageHeader
        title="Secrets vault"
        description="Paste your real passwords and keys once. Veil hides those exact values anywhere they appear. Locked and stored only on your PC."
      />
      <PageBody>
        {state.error && !listing ? (
          <Card>
            <ErrorState message={state.error} onRetry={() => void model.refresh()} />
          </Card>
        ) : state.loading && !listing ? (
          <Card className="space-y-3 p-4">
            <Skeleton className="h-9 w-full" />
            <Skeleton className="h-9 w-full" />
          </Card>
        ) : (
          <>
            <AnimatePresence>
              {status !== "ready" && (
                <Banner
                  tone="warn"
                  title={STATUS_COPY[status].title}
                  className="mb-6"
                  actions={
                    <Button size="sm" variant="danger-soft" onClick={() => setConfirmClear(true)}>
                      Clear vault
                    </Button>
                  }
                >
                  {STATUS_COPY[status].body}
                </Banner>
              )}
            </AnimatePresence>

            <Section title="Add a secret" description={full ? "Your vault is full. Remove a value to add another." : "Labels are just for you. Values are never shown again."}>
              <AddForm model={model} disabled={status !== "ready" || full || !connected} />
            </Section>

            <Section
              title="Saved"
              description={entries.length ? `${entries.length} of ${listing?.maxEntries ?? 0}, hidden whenever Veil protects your screen.` : undefined}
              action={
                entries.length > 0 && (
                  <Button size="sm" variant="ghost" icon={<Trash2 />} onClick={() => setConfirmClear(true)} disabled={state.busy}>
                    Remove all
                  </Button>
                )
              }
            >
              <Card>
                {entries.length === 0 ? (
                  <EmptyState icon={<KeyRound />} title="Nothing saved yet" className="py-8">
                    Veil already finds common passwords and keys by their shape. Save the ones that matter most so they're hidden even when they look ordinary.
                  </EmptyState>
                ) : (
                  <ul>
                    <AnimatePresence initial={false}>
                      {entries.map((e) => (
                        <motion.li
                          key={e.id}
                          layout
                          initial={{ opacity: 0, y: -6 }}
                          animate={{ opacity: 1, y: 0 }}
                          exit={{ opacity: 0, transition: { duration: 0.12 } }}
                          transition={spring.page}
                          className="flex items-center gap-3 border-b border-line px-4 py-3 last:border-b-0"
                        >
                          <span className="grid size-8 shrink-0 place-items-center rounded-md bg-accent-soft text-accent [&_svg]:size-4">
                            <Lock aria-hidden="true" />
                          </span>
                          <span className="min-w-0 flex-1">
                            <span className="block truncate text-base font-medium text-fg">{entryTitle(e)}</span>
                            <span className="block text-xs text-fg-2">
                              {LENGTH_COPY[e.length]} · {formatAdded(e.addedMs)} · {MATCHING_COPY[e.matching]}
                            </span>
                          </span>
                          <Button size="icon-sm" variant="ghost" aria-label={`Remove ${entryTitle(e)}`} onClick={() => void remove(e.id)} disabled={state.busy}>
                            <Trash2 />
                          </Button>
                        </motion.li>
                      ))}
                    </AnimatePresence>
                  </ul>
                )}
              </Card>
            </Section>

            <Section title="How Veil keeps these safe">
              <Card className="px-4 py-3.5">
                <ul className="space-y-2.5">
                  {STORAGE_NOTES.map((n) => (
                    <li key={n} className="flex gap-2.5 text-sm text-fg-2">
                      <ShieldCheck className="mt-0.5 size-4 shrink-0 text-accent" aria-hidden="true" />
                      <span>{n}</span>
                    </li>
                  ))}
                </ul>
              </Card>
            </Section>
          </>
        )}

        <Dialog
          open={confirmClear}
          onOpenChange={setConfirmClear}
          title={status === "ready" ? "Remove every saved secret?" : "Clear your vault?"}
          description={
            status === "ready"
              ? "Veil forgets them and deletes the vault file from this PC. This can't be undone."
              : "Veil deletes the vault file it can't open and starts a new, empty one. This can't be undone."
          }
          footer={
            <>
              <Button variant="ghost" onClick={() => setConfirmClear(false)}>
                Keep them
              </Button>
              <Button variant="danger" onClick={() => void clear()}>
                {status === "ready" ? "Remove all" : "Clear vault"}
              </Button>
            </>
          }
        />
      </PageBody>
    </>
  );
}

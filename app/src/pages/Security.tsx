import { useState } from "react";
import { motion } from "motion/react";
import { Download, FileWarning, KeyRound, LockKeyhole, LockKeyholeOpen, Upload } from "lucide-react";
import type { ImportPreview } from "@shared/protocol";
import { PinField } from "@/components/PinPrompt";
import { Button } from "@/components/ui/button";
import { Badge, Banner } from "@/components/ui/feedback";
import { Card, PageBody, PageHeader, Section, SettingRow } from "@/components/ui/layout";
import { Dialog } from "@/components/ui/overlay";
import { toEngineError, type PickedFile } from "@/engine/types";
import { itemVariants } from "@/lib/motion";
import {
  exportFileName,
  FORGOT_PIN,
  formatWait,
  LOCKED_ACTIONS,
  OPEN_ACTIONS,
  summarizeImport,
  validPin,
} from "@/lib/settingsFile";
import { useHost, useStore, useVeil } from "@/store/react";

type PinDialog = "set" | "change" | "remove" | null;

/** Set, change or remove the PIN. The PINs typed here go to the engine and are forgotten. */
function PinDialogs({ open, onClose }: { open: PinDialog; onClose: () => void }) {
  const store = useStore();
  const [current, setCurrent] = useState("");
  const [next, setNext] = useState("");
  const [again, setAgain] = useState("");
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);

  const close = () => {
    setCurrent("");
    setNext("");
    setAgain("");
    setError(null);
    onClose();
  };

  const wrong = (retryMs: number | null | undefined) =>
    setError(retryMs ? `That PIN isn't right. Try again in ${formatWait(retryMs)}.` : "That PIN isn't right.");

  const submit = async () => {
    if (busy) return;
    setError(null);
    setBusy(true);
    try {
      if (open === "remove") {
        const r = await store.clearPin(current);
        if (!r.ok) return wrong(r.retryMs);
        store.toast({ level: "success", title: "PIN removed", message: "Anyone using this PC can change Veil's settings again." });
        return close();
      }
      if (next !== again) return setError("The two new PINs don't match.");
      const r = await store.setPin(next, open === "change" ? current : null);
      if (!r.ok) return wrong(r.retryMs);
      store.toast({
        level: "success",
        title: open === "change" ? "PIN changed" : "PIN set",
        message: "Veil stays unlocked here for a few minutes, then asks for it.",
      });
      return close();
    } catch (e) {
      setError(toEngineError(e).message);
    } finally {
      setBusy(false);
    }
  };

  const ready =
    open === "remove" ? validPin(current) : validPin(next) && validPin(again) && (open === "set" || validPin(current));
  const title = open === "remove" ? "Remove your PIN?" : open === "change" ? "Change your PIN" : "Set a PIN";
  const description =
    open === "remove"
      ? "Enter your PIN. Without one, anyone using this PC can change Veil's settings and turn protection off."
      : "4 to 12 digits. Pick one others in your home won't guess, and that you'll remember.";

  return (
    <Dialog
      open={open !== null}
      onOpenChange={(o) => !o && close()}
      title={title}
      description={description}
      className="w-[min(440px,calc(100vw-48px))]"
      footer={
        <>
          <Button variant="ghost" onClick={close}>
            Cancel
          </Button>
          <Button variant={open === "remove" ? "danger" : "primary"} loading={busy} disabled={!ready} onClick={() => void submit()}>
            {open === "remove" ? "Remove PIN" : open === "change" ? "Change PIN" : "Set PIN"}
          </Button>
        </>
      }
    >
      <form
        className="space-y-2.5"
        onSubmit={(e) => {
          e.preventDefault();
          if (ready) void submit();
        }}
      >
        {(open === "change" || open === "remove") && (
          <PinField value={current} onChange={setCurrent} label="Current PIN" autoFocus invalid={!!error} />
        )}
        {open !== "remove" && (
          <>
            <PinField value={next} onChange={setNext} label="New PIN" autoFocus={open === "set"} />
            <PinField value={again} onChange={setAgain} label="New PIN again" invalid={again.length > 0 && again !== next.slice(0, again.length)} />
          </>
        )}
        <div className="min-h-5 text-sm text-danger" role="status" aria-live="polite">
          {error}
        </div>
        {/* Submitting with Enter */}
        <button type="submit" className="hidden" aria-hidden="true" tabIndex={-1} />
      </form>
    </Dialog>
  );
}

function PinSection() {
  const store = useStore();
  const lock = useVeil((s) => s.lock);
  const connected = useVeil((s) => s.connection.state === "connected");
  const [dialog, setDialog] = useState<PinDialog>(null);

  return (
    <Section
      title="PIN lock"
      description="So a sibling, a friend at your PC or someone controlling it remotely can't turn Veil down."
    >
      {lock.damaged && (
        <Banner tone="danger" title="Veil's lock file is damaged, so Veil stays locked" className="mb-3">
          {FORGOT_PIN}
        </Banner>
      )}
      <Card>
        <SettingRow
          icon={lock.set ? lock.unlocked ? <LockKeyholeOpen /> : <LockKeyhole /> : <KeyRound />}
          title={
            <span className="flex items-center gap-2">
              PIN
              {lock.set ? (
                <Badge tone={lock.unlocked ? "warn" : "ok"}>{lock.unlocked ? "Unlocked here" : "Locked"}</Badge>
              ) : (
                <Badge>Off</Badge>
              )}
            </span>
          }
          description={
            lock.set
              ? "Settings and anything that turns protection down need your PIN. After you enter it, Veil stays unlocked here until you leave it alone for 5 minutes."
              : "Off: anyone using this PC can change Veil's settings and turn protection off."
          }
          control={
            lock.set ? (
              <div className="flex gap-2">
                {lock.unlocked ? (
                  <Button size="sm" icon={<LockKeyhole />} onClick={() => void store.lockNow()}>
                    Lock now
                  </Button>
                ) : (
                  <Button size="sm" icon={<LockKeyholeOpen />} onClick={() => void store.requestUnlock({ reason: "manual", discord: false })}>
                    Unlock
                  </Button>
                )}
                <Button size="sm" variant="outline" disabled={!connected || lock.damaged} onClick={() => setDialog("change")}>
                  Change
                </Button>
                <Button size="sm" variant="danger-soft" disabled={!connected || lock.damaged} onClick={() => setDialog("remove")}>
                  Remove
                </Button>
              </div>
            ) : (
              <Button variant="primary" icon={<KeyRound />} disabled={!connected} onClick={() => setDialog("set")}>
                Set a PIN
              </Button>
            )
          }
        />
        <div className="border-t border-line px-4 py-3.5">
          <div className="text-sm font-medium text-fg">With a PIN, these need it</div>
          <ul className="mt-2 space-y-1.5">
            {LOCKED_ACTIONS.map((a) => (
              <li key={a} className="flex gap-2 text-sm text-fg-2">
                <span className="mt-[7px] size-1 shrink-0 rounded-full bg-fg-3" aria-hidden="true" />
                {a}
              </li>
            ))}
          </ul>
          <p className="mt-2.5 text-sm text-fg-2">{OPEN_ACTIONS}</p>
          <p className="mt-1.5 text-sm text-fg-2">
            Hotkeys for protection off and click to reveal don't work while a PIN is set. In Discord, Veil's buttons for those open this app
            to ask for your PIN: it's never typed where viewers could see it.
          </p>
        </div>
        <div className="border-t border-line px-4 py-3.5">
          <div className="text-sm font-medium text-fg">Forgot your PIN?</div>
          <p className="mt-1 text-sm text-fg-2" data-selectable>
            {FORGOT_PIN}
          </p>
        </div>
      </Card>
      <PinDialogs open={dialog} onClose={() => setDialog(null)} />
    </Section>
  );
}

function ImportDialog({
  file,
  preview,
  onClose,
}: {
  file: PickedFile | null;
  preview: ImportPreview | null;
  onClose: () => void;
}) {
  const store = useStore();
  const [busy, setBusy] = useState(false);
  const lines = preview ? summarizeImport(preview) : [];

  const apply = async () => {
    if (!file || busy) return;
    setBusy(true);
    try {
      await store.call("config.import", { text: file.text });
      store.toast({ level: "success", title: "Settings imported" });
      onClose();
    } catch (e) {
      const err = toEngineError(e);
      if (err.code === "locked") store.toast({ level: "warn", title: "Veil is locked, so nothing was imported" });
      else store.toast({ level: "error", title: "Couldn't import that file", message: err.message });
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open={file !== null && preview !== null}
      onOpenChange={(o) => !o && onClose()}
      title="Import these settings?"
      description={file ? `From ${file.name}. Your PIN and pause picture stay as they are.` : undefined}
      footer={
        <>
          <Button variant="ghost" onClick={onClose}>
            Cancel
          </Button>
          <Button variant="primary" loading={busy} disabled={lines.length === 0} onClick={() => void apply()}>
            Import
          </Button>
        </>
      }
    >
      {preview?.newer && (
        <Banner tone="warn" title="Made by a newer Veil" className="mb-3">
          Settings this version doesn't know are skipped.
        </Banner>
      )}
      {lines.length === 0 ? (
        <p className="text-sm text-fg-2">This file has the settings you already have. Nothing would change.</p>
      ) : (
        <>
          <div className="mb-2 text-sm font-medium text-fg">What changes</div>
          <ul className="divide-y divide-line rounded-lg border border-line">
            {lines.map((l) => (
              <li key={l.section} className="flex items-center justify-between gap-4 px-3 py-2 text-sm">
                <span className="text-fg">{l.label}</span>
                {l.detail && <span className="tabular text-fg-2">{l.detail}</span>}
              </li>
            ))}
          </ul>
        </>
      )}
      {preview && preview.skipped.length > 0 && (
        <p className="mt-3 flex gap-2 text-sm text-fg-2">
          <FileWarning className="mt-0.5 size-4 shrink-0 text-warn" aria-hidden="true" />
          <span>
            Skipped, because this Veil can't use {preview.skipped.length === 1 ? "it" : "them"}: {preview.skipped.join(", ")}.
          </span>
        </p>
      )}
    </Dialog>
  );
}

function FileSection() {
  const store = useStore();
  const host = useHost();
  const connected = useVeil((s) => s.connection.state === "connected");
  const [busy, setBusy] = useState<"export" | "import" | null>(null);
  const [file, setFile] = useState<PickedFile | null>(null);
  const [preview, setPreview] = useState<ImportPreview | null>(null);

  const exportFile = async () => {
    setBusy("export");
    try {
      const { text } = await store.call("config.export", {});
      const name = await host.settingsFile.save(text, exportFileName());
      if (name) store.toast({ level: "success", title: "Settings saved", message: name });
    } catch (e) {
      store.toast({ level: "error", title: "Couldn't save your settings", message: toEngineError(e).message });
    } finally {
      setBusy(null);
    }
  };

  const importFile = async () => {
    setBusy("import");
    try {
      const picked = await host.settingsFile.open();
      if (!picked) return;
      const p = await store.call("config.importPreview", { text: picked.text });
      setFile(picked);
      setPreview(p);
    } catch (e) {
      store.toast({ level: "error", title: "Couldn't read that file", message: toEngineError(e).message });
    } finally {
      setBusy(null);
    }
  };

  return (
    <Section title="Back up your settings" description="Save your settings to a file, or load them on a new PC.">
      <Card>
        <SettingRow
          icon={<Download />}
          title="Export settings"
          description="Your rules, word lists, hotkeys and look, as a file you pick. It has your word lists in it, so keep it somewhere private. Never in it: your PIN and pause picture."
          control={
            <Button icon={<Download />} loading={busy === "export"} disabled={!connected || busy !== null} onClick={() => void exportFile()}>
              Export…
            </Button>
          }
        />
        <SettingRow
          icon={<Upload />}
          title="Import settings"
          description="Load a file you exported. You'll see what changes first. Files from older and newer Veils work. Needs your PIN when Veil is locked."
          control={
            <Button icon={<Upload />} loading={busy === "import"} disabled={!connected || busy !== null} onClick={() => void importFile()}>
              Import…
            </Button>
          }
        />
      </Card>
      <ImportDialog
        file={file}
        preview={preview}
        onClose={() => {
          setFile(null);
          setPreview(null);
        }}
      />
    </Section>
  );
}

export function Security() {
  return (
    <>
      <PageHeader title="PIN & backup" description="Lock Veil's settings behind a PIN, and save them to a file." />
      <PageBody>
        <motion.div variants={itemVariants}>
          <PinSection />
          <FileSection />
        </motion.div>
      </PageBody>
    </>
  );
}

import { useCallback, useEffect, useRef, useState } from "react";
import { motion } from "motion/react";
import { ImagePlus, MessageSquareText, Trash2, Type } from "lucide-react";
import type { Config } from "@shared/config";
import type { UpdateConfig } from "@/components/ConfigGate";
import { Button } from "@/components/ui/button";
import { Card, Section, SettingRow } from "@/components/ui/layout";
import { SwitchRow } from "@/components/ui/rows";
import { refocusIfLost } from "@/lib/focus";
import { pauseCardText, PICTURE_ACCEPT, PictureError, preparePicture } from "@/lib/pausePicture";
import { toEngineError } from "@/engine/types";
import { useStore, useVeil } from "@/store/react";

const INPUT =
  "h-8 w-60 rounded-md border border-line-strong bg-surface px-3 text-base text-fg outline-none placeholder:text-fg-3 focus:border-focus";

/**
 * What viewers see while paused, drawn the way the engine draws it: the
 * picture as large as fits on black, text centred, or on a dark band along
 * the bottom over a picture. Sizes are fractions of the screen's height.
 */
export function PausePreview({ text, detail, picture }: { text: string; detail: string; picture: string | null }) {
  const words = pauseCardText(text, detail, picture !== null);
  const hasText = words.title !== "" || words.detail !== "";
  const lines = (
    <div className="flex flex-col items-center gap-[2.4cqh] px-[3cqh] text-center">
      {words.title && <div className="whitespace-nowrap text-[max(6.25cqh,16px)] font-semibold leading-tight text-white/95">{words.title}</div>}
      {words.detail && <div className="whitespace-nowrap text-[max(2.63cqh,11px)] leading-tight text-white/55">{words.detail}</div>}
    </div>
  );
  return (
    <div
      role="img"
      aria-label={`Preview of your pause screen: ${picture ? "your picture" : "a black screen"}${[words.title, words.detail]
        .filter(Boolean)
        .map((w) => `, “${w}”`)
        .join("")}.`}
      className="relative aspect-video w-full overflow-hidden rounded-lg bg-black ring-1 ring-line [container-type:size]"
    >
      {picture && <img src={`data:image/png;base64,${picture}`} alt="" className="absolute inset-0 size-full object-contain" />}
      {hasText &&
        (picture ? (
          <div className="absolute inset-x-0 bottom-0 bg-black/60 py-[3.75cqh]">{lines}</div>
        ) : (
          <div className="absolute inset-0 grid place-items-center">{lines}</div>
        ))}
    </div>
  );
}

/** The pause screen: text, a second line, the user's own picture, and a preview. */
export function PauseScreenSection({ config, update }: { config: Config; update: UpdateConfig }) {
  const store = useStore();
  const connected = useVeil((s) => s.connection.state === "connected");
  const [picture, setPicture] = useState<string | null>(null);
  const [busy, setBusy] = useState<"choose" | "remove" | null>(null);
  const fileInput = useRef<HTMLInputElement>(null);
  const chooseRef = useRef<HTMLButtonElement>(null);

  const loadPicture = useCallback(async () => {
    try {
      const r = await store.call("pause.getImage", {});
      setPicture(r.image);
    } catch {
      // An older engine without pictures: the text-only preview stays.
    }
  }, [store]);

  useEffect(() => {
    if (connected) void loadPicture();
  }, [connected, loadPicture]);

  const choose = async (file: File) => {
    setBusy("choose");
    try {
      const data = await preparePicture(file);
      // Unsaved edits first, so they can't switch the picture back off.
      await store.flush();
      if (await store.run("pause.setImage", { data }, "Couldn't use that picture")) {
        await loadPicture();
        store.toast({ level: "success", title: "Pause picture set", message: "Viewers see it whenever you pause." });
      }
    } catch (e) {
      const message = e instanceof PictureError ? e.message : toEngineError(e).message;
      store.toast({ level: "error", title: "Couldn't use that picture", message });
    } finally {
      setBusy(null);
    }
  };

  const remove = async () => {
    setBusy("remove");
    try {
      await store.flush();
      if (await store.run("pause.clearImage", {}, "Couldn't remove the picture")) setPicture(null);
    } finally {
      setBusy(null);
    }
  };

  const showPicture = picture !== null && config.stream.pauseImage;

  return (
    <Section title="Pause screen" description="What viewers see while you're paused. Your picture stays on this PC, in Veil's settings folder.">
      <Card>
        <div className="px-4 pb-1 pt-4">
          <motion.div layout="position" className="mx-auto max-w-[520px]">
            <PausePreview text={config.stream.pauseText} detail={config.stream.pauseDetail} picture={showPicture ? picture : null} />
          </motion.div>
        </div>
        <SettingRow
          icon={<MessageSquareText />}
          title="Text"
          description={picture && config.stream.pauseImage ? "Leave it empty to show just your picture." : "Shown in the middle of the screen."}
          control={({ controlId, descId }) => (
            <input
              id={controlId}
              aria-describedby={descId}
              value={config.stream.pauseText}
              maxLength={200}
              onChange={(e) => update((c) => (c.stream.pauseText = e.target.value))}
              placeholder="Be right back"
              className={INPUT}
            />
          )}
        />
        <SettingRow
          icon={<Type />}
          title="Second line"
          description="Smaller, under the text. Optional."
          control={({ controlId, descId }) => (
            <input
              id={controlId}
              aria-describedby={descId}
              value={config.stream.pauseDetail}
              maxLength={200}
              onChange={(e) => update((c) => (c.stream.pauseDetail = e.target.value))}
              placeholder="Back in a few minutes"
              className={INPUT}
            />
          )}
        />
        <SettingRow
          icon={<ImagePlus />}
          title="Your picture"
          description="PNG, JPEG, GIF or BMP. Big pictures are shrunk to fit 1920 × 1080."
          control={
            <div className="flex items-center gap-2">
              {picture && (
                <Button variant="ghost" icon={<Trash2 />} loading={busy === "remove"} disabled={busy !== null} onClick={() => void remove().finally(() => refocusIfLost(() => chooseRef.current))}>
                  Remove
                </Button>
              )}
              <Button
                ref={chooseRef}
                icon={<ImagePlus />}
                loading={busy === "choose"}
                disabled={busy !== null || !connected}
                onClick={() => fileInput.current?.click()}
              >
                {picture ? "Change…" : "Choose…"}
              </Button>
              <input
                ref={fileInput}
                type="file"
                accept={PICTURE_ACCEPT}
                className="hidden"
                aria-hidden="true"
                tabIndex={-1}
                onChange={(e) => {
                  const file = e.target.files?.[0];
                  e.target.value = "";
                  if (file) void choose(file);
                }}
              />
            </div>
          }
        />
        {picture && (
          <SwitchRow
            icon={<ImagePlus />}
            title="Show my picture"
            description="Off keeps the picture for later and shows only the text."
            checked={config.stream.pauseImage}
            onChange={(on) => update((c) => (c.stream.pauseImage = on))}
          />
        )}
      </Card>
    </Section>
  );
}

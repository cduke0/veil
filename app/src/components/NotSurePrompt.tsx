import { useEffect, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { Eye, EyeOff, Highlighter, ShieldQuestion } from "lucide-react";
import type { NotSureChoice } from "@shared/protocol";
import { Button } from "@/components/ui/button";
import { toEngineError } from "@/engine/types";
import { notSureDetail, notSureTitle } from "@/lib/copy";
import { spring } from "@/lib/motion";
import { openNotSure } from "@/store/derive";
import { useStore, useVeil } from "@/store/react";

/**
 * "Veil wasn't sure about an email address. It's hidden." with Keep hidden and Show (and Keep all
 * hidden when more are waiting). One at a time; the engine decides when. The thing stays covered
 * until the user says Show, and Show works like click to reveal. "Highlight it" turns the private
 * highlights on, so the cover is outlined (with its kind) on the user's own screen.
 */
export function NotSurePrompt() {
  const store = useStore();
  const status = useVeil((s) => s.status);
  const prompt = openNotSure(status);
  const [busy, setBusy] = useState<NotSureChoice | "highlight" | null>(null);
  const [error, setError] = useState<string | null>(null);

  useEffect(() => {
    setError(null);
    setBusy(null);
  }, [prompt?.id]);

  const answer = async (choice: NotSureChoice) => {
    if (!prompt) return;
    setBusy(choice);
    setError(null);
    try {
      await store.call("notSure.answer", { id: prompt.id, choice });
    } catch (e) {
      setError(toEngineError(e).message);
    } finally {
      setBusy(null);
    }
  };

  const highlight = async () => {
    setBusy("highlight");
    await store.run("control.highlights", { on: true }, "Couldn't turn the highlights on");
    setBusy(null);
  };

  return (
    <div className="pointer-events-none fixed inset-x-0 bottom-5 z-40 flex justify-center px-5">
      <AnimatePresence initial={false}>
        {prompt && (
          <motion.div
            key={prompt.id}
            role="alertdialog"
            aria-labelledby="not-sure-title"
            aria-describedby="not-sure-detail"
            initial={{ opacity: 0, y: 16, scale: 0.97 }}
            animate={{ opacity: 1, y: 0, scale: 1 }}
            exit={{ opacity: 0, y: 8, transition: { duration: 0.14 } }}
            transition={spring.page}
            className="pointer-events-auto flex w-full max-w-[520px] items-start gap-3 rounded-lg border border-line bg-solid px-4 py-3.5 shadow-pop"
          >
            <ShieldQuestion className="mt-px size-5 shrink-0 text-accent" aria-hidden="true" />
            <div className="min-w-0 flex-1">
              <div id="not-sure-title" className="text-sm font-semibold text-fg">
                {notSureTitle(prompt.category)}
              </div>
              <div id="not-sure-detail" className="mt-0.5 text-sm text-fg-2">
                {error ?? notSureDetail(prompt.more)}
              </div>
              <div className="mt-3 flex flex-wrap items-center gap-2">
                <Button
                  size="sm"
                  variant="primary"
                  icon={<EyeOff />}
                  loading={busy === "keep"}
                  disabled={busy !== null}
                  onClick={() => void answer("keep")}
                >
                  Keep hidden
                </Button>
                <Button size="sm" icon={<Eye />} loading={busy === "show"} disabled={busy !== null} onClick={() => void answer("show")}>
                  Show
                </Button>
                {prompt.more > 0 && (
                  <Button size="sm" variant="ghost" loading={busy === "keep_all"} disabled={busy !== null} onClick={() => void answer("keep_all")}>
                    Keep all hidden
                  </Button>
                )}
                {!status.highlights && (
                  <Button
                    size="sm"
                    variant="ghost"
                    icon={<Highlighter />}
                    loading={busy === "highlight"}
                    disabled={busy !== null}
                    title="Outline what Veil hides on your own screen (never on the stream)"
                    onClick={() => void highlight()}
                  >
                    Highlight it
                  </Button>
                )}
              </div>
            </div>
          </motion.div>
        )}
      </AnimatePresence>
    </div>
  );
}

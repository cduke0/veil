import { useId, useRef, useState } from "react";
import { AnimatePresence, motion } from "motion/react";
import { Hash, Plus, Trash2 } from "lucide-react";
import type { PrivateChannel } from "@shared/config";
import type { UpdateConfig } from "@/components/ConfigGate";
import { Button } from "@/components/ui/button";
import { EmptyState } from "@/components/ui/feedback";
import { refocusIfLost } from "@/lib/focus";
import { spring } from "@/lib/motion";
import { addPrivateChannel, privateChannelTitle, removePrivateChannel } from "@/store/configEdit";

const INPUT =
  "h-8 rounded-md border border-line-strong bg-surface px-3 text-base text-fg outline-none placeholder:text-fg-3 focus:border-focus";

/** The server channels Veil hides whole while streaming. Also editable from Discord's channel menu. */
export function PrivateChannels({ channels, update }: { channels: PrivateChannel[]; update: UpdateConfig }) {
  const [link, setLink] = useState("");
  const [name, setName] = useState("");
  const [note, setNote] = useState<string | null>(null);
  const linkRef = useRef<HTMLInputElement>(null);
  const noteId = useId();

  const add = () => {
    const r = addPrivateChannel(channels, link, name);
    if (r.note) {
      setNote(r.note);
      return;
    }
    update((c) => (c.discord.privateChannels = r.list));
    setLink("");
    setName("");
    setNote(null);
  };

  return (
    <>
      {channels.length === 0 ? (
        <EmptyState icon={<Hash />} title="No private channels yet" className="py-7">
          Right-click a channel in Discord and pick Hide while streaming, or paste its link below.
        </EmptyState>
      ) : (
        <ul aria-label="Private channels">
          <AnimatePresence initial={false}>
            {channels.map((c) => (
              <motion.li
                key={c.id}
                layout
                initial={{ opacity: 0, y: -6 }}
                animate={{ opacity: 1, y: 0 }}
                exit={{ opacity: 0, transition: { duration: 0.12 } }}
                transition={spring.page}
                className="flex items-center gap-3 border-b border-line px-4 py-3"
              >
                <span className="grid size-8 shrink-0 place-items-center rounded-md bg-surface-3 text-fg-2 [&_svg]:size-4">
                  <Hash aria-hidden="true" />
                </span>
                <span className="min-w-0 flex-1 truncate text-base font-medium text-fg" data-selectable>
                  {privateChannelTitle(c)}
                </span>
                <Button
                  size="icon-sm"
                  variant="ghost"
                  aria-label={`Stop hiding ${privateChannelTitle(c)}`}
                  onClick={() => {
                    update((d) => (d.discord.privateChannels = removePrivateChannel(d.discord.privateChannels, c.id)));
                    refocusIfLost(() => linkRef.current);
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
            add();
          }}
        >
          <input
            ref={linkRef}
            value={link}
            onChange={(e) => {
              setLink(e.target.value);
              setNote(null);
            }}
            placeholder="Channel link or ID"
            aria-label="Channel link or ID"
            aria-invalid={note ? true : undefined}
            aria-describedby={note ? noteId : undefined}
            spellCheck={false}
            className={`${INPUT} min-w-0 flex-[3]`}
          />
          <input
            value={name}
            onChange={(e) => setName(e.target.value)}
            placeholder="Name (optional)"
            aria-label="A name to recognise it by (optional)"
            maxLength={200}
            className={`${INPUT} min-w-0 flex-[2]`}
          />
          <Button type="submit" icon={<Plus />} disabled={!link.trim()}>
            Add
          </Button>
        </form>
        <div id={noteId} className="mt-1.5 min-h-[18px] text-sm text-warn" aria-live="polite">
          {note}
        </div>
      </div>
    </>
  );
}

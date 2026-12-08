// The app's two live regions: polite for most things, assertive for panic
// and errors. They're always mounted (screen readers only follow regions
// that exist before their text changes) and visually hidden. Toasts and the
// few status changes statusAnnouncement picks are said here; nothing else
// in the app needs role="status" for them.

import { useEffect, useRef, useState } from "react";
import { announce, onAnnounce, statusAnnouncement, type AnnounceSnapshot } from "@/lib/announce";
import { heroState, protectionOffMs } from "@/store/derive";
import { useStore } from "@/store/react";

/** Messages that arrive this close together are said as one. */
const JOIN_MS = 400;

function useRegion(): [string, (text: string) => void] {
  const [text, setText] = useState("");
  const last = useRef({ at: 0, text: "" });
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const say = (t: string) => {
    const now = Date.now();
    const joined = now - last.current.at < JOIN_MS && last.current.text ? `${last.current.text} ${t}` : t;
    last.current = { at: now, text: joined };
    // Clear first, so the same words twice in a row are said twice.
    setText("");
    if (timer.current) clearTimeout(timer.current);
    timer.current = setTimeout(() => setText(joined), 60);
  };
  useEffect(
    () => () => {
      if (timer.current) clearTimeout(timer.current);
    },
    [],
  );
  return [text, say];
}

export function Announcer() {
  const store = useStore();
  const [polite, sayPolite] = useRegion();
  const [assertive, sayAssertive] = useRegion();
  const says = useRef({ sayPolite, sayAssertive });
  says.current = { sayPolite, sayAssertive };

  useEffect(() => onAnnounce((text, loud) => (loud ? says.current.sayAssertive(text) : says.current.sayPolite(text))), []);

  // Status changes and new toasts, straight from the store.
  useEffect(() => {
    let prev: AnnounceSnapshot | null = null;
    let seen = new Set(store.getState().toasts.map((t) => t.id));
    const check = () => {
      const s = store.getState();
      const hero = heroState(s.connection, s.status, s.health, s.config);
      const next: AnnounceSnapshot = { kind: hero.kind, title: hero.title, detail: hero.detail, offMs: protectionOffMs(s.status) };
      const said = statusAnnouncement(prev, next);
      if (said) announce(said.text, { assertive: said.assertive });
      prev = next;
      for (const t of s.toasts) {
        if (seen.has(t.id)) continue;
        announce(t.message ? `${t.title}. ${t.message}` : t.title, { assertive: t.level === "error" });
      }
      seen = new Set(s.toasts.map((t) => t.id));
    };
    check();
    return store.subscribe(check);
  }, [store]);

  return (
    <>
      <div role="status" aria-live="polite" aria-atomic="true" className="sr-only" data-testid="announce-polite">
        {polite}
      </div>
      <div role="alert" aria-live="assertive" aria-atomic="true" className="sr-only" data-testid="announce-assertive">
        {assertive}
      </div>
    </>
  );
}

// The "not sure" prompt in Discord: while the user streams with Veil, a
// small card in Veil's notice stack says that Veil hid something it isn't
// sure is private ("Veil wasn't sure about an email address. It's hidden.")
// and offers Keep hidden, Show (on stream, until it changes) and, when more
// are waiting, Keep all hidden. Kind only, never the thing. The same prompt,
// and the setting that turns it off, are in the Veil app.

import { useState } from "preact/hooks";
import { notSureWhat } from "@shared/config";
import type { NotSureChoice, NotSurePrompt, Status } from "@shared/protocol";
import type { RuntimeState, VeilClient } from "../client";
import { useRuntime, useStatus } from "./hooks";
import { ShieldQuestionIcon } from "./icons";

/** The prompt to show in Discord: only while this Discord is live and Veil protects the stream. */
export function discordNotSure(status: Status, runtime: RuntimeState): NotSurePrompt | null {
  return runtime.live && status.state === "live" ? (status.notSure ?? null) : null;
}

export function notSureText(p: NotSurePrompt): string {
  return `Veil wasn't sure about ${notSureWhat(p.category)}. It's hidden.`;
}

function Card({ client, prompt }: { client: VeilClient; prompt: NotSurePrompt }) {
  const [busy, setBusy] = useState(false);

  const answer = (choice: NotSureChoice) => {
    if (busy) return;
    setBusy(true);
    client
      .call("notSure.answer", { id: prompt.id, choice })
      .catch(() => {
        client.notices.emit({
          level: "warn",
          code: "mod_not_sure_failed",
          message: "Veil couldn't take that answer here. It stays hidden; you can answer in the Veil app.",
        });
      })
      .finally(() => setBusy(false));
  };

  return (
    <div class="veil-toast veil-notsure" role="alertdialog" aria-label="Veil isn't sure" data-level="info">
      <ShieldQuestionIcon />
      <div class="veil-notsure-body">
        <span class="veil-toast-text">{notSureText(prompt)}</span>
        {prompt.more > 0 && (
          <span class="veil-notsure-more">{prompt.more === 1 ? "1 more is waiting, also hidden." : `${prompt.more} more are waiting, also hidden.`}</span>
        )}
        <div class="veil-notsure-actions">
          <button type="button" class="veil-gate-btn veil-notsure-keep" disabled={busy} onClick={() => answer("keep")}>
            Keep hidden
          </button>
          <button type="button" class="veil-gate-btn" disabled={busy} title="Show it on your stream until it changes" onClick={() => answer("show")}>
            Show
          </button>
          {prompt.more > 0 && (
            <button type="button" class="veil-gate-btn" disabled={busy} onClick={() => answer("keep_all")}>
              Keep all hidden
            </button>
          )}
        </div>
      </div>
    </div>
  );
}

/** Rendered at the top of Veil's notice stack. */
export function NotSureCard({ client }: { client: VeilClient }) {
  const status = useStatus(client);
  const runtime = useRuntime(client);
  const prompt = discordNotSure(status, runtime);
  return prompt ? <Card key={prompt.id} client={client} prompt={prompt} /> : null;
}

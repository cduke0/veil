// In-Discord UI. Deliberately small: the Veil desktop app is the main UI.
// Here: the Veil badge (live hidden count) and Veil buttons (panic, pause,
// hide, open Veil) next to Discord's stream controls, the "Veil can't protect
// this stream" prompt, the safe-start prompt ("Your password manager is
// open..."), a small "Veil" entry in Discord settings, the Show /
// Hide control for hidden DMs and private channels, "Hide while streaming"
// in a channel's menu, the paste guard's and login link's confirms,
// notices, and the "not sure" prompt while live.
// Built with Preact into Veil's own DOM roots, styled with Discord's CSS
// variables so it follows the theme. Depends on client.ts only.

import type { VeilClient } from "../client";
import { mountChannelMenu } from "./channelMenu";
import { loginLinkCopy, pasteCopy, showConfirm } from "./confirm";
import { whenBody } from "./dom";
import { mountGateControl } from "./gateControl";
import { showUnprotectedPrompt } from "./prompt";
import { showSafeStartPrompt } from "./safeStart";
import { mountSettingsEntry } from "./settings";
import { mountStreamControls } from "./streamControls";
import { mountToasts } from "./toasts";

const STARTED = Symbol.for("veil.ui.started");

export function startUi(client: VeilClient): void {
  const g = globalThis as typeof globalThis & { [STARTED]?: boolean };
  if (g[STARTED]) return;
  g[STARTED] = true;

  // Registered first: Go Live can be blocked before the DOM is even ready.
  client.setUnprotectedPrompt((problems) => showUnprotectedPrompt(problems, client.config.app?.reduceMotion ?? null));
  client.setPastePrompt((warning) => showConfirm(pasteCopy(warning), client.config.app?.reduceMotion ?? null));
  client.setLoginLinkPrompt(() => showConfirm(loginLinkCopy(), client.config.app?.reduceMotion ?? null));
  client.setSafeStartPrompt((flow) => showSafeStartPrompt(flow, client.config.app?.reduceMotion ?? null));

  whenBody(() => {
    for (const [name, mount] of [
      ["notices", mountToasts],
      ["stream controls", mountStreamControls],
      ["settings entry", mountSettingsEntry],
      ["show / hide control", mountGateControl],
      ["channel menu", mountChannelMenu],
    ] as const) {
      try {
        mount(client);
      } catch (e) {
        console.warn(`[veil] ${name} failed to start`, e instanceof Error ? e.name : typeof e);
      }
    }
  });
}

// The toolbar popup: Veil's status for this browser and the tab it was opened
// on, kept live by the service worker while the popup is open.

import type { PopupChrome } from "../shared/chrome";
import { isObject } from "../shared/messages";
import { POPUP_PORT, type FromPopup, type PopupStatus } from "../shared/popup";
import { renderPopup, versionLabel } from "./render";

declare const chrome: PopupChrome;

async function main(): Promise<void> {
  const version = document.getElementById("version");
  if (version) version.textContent = versionLabel(chrome.runtime.getManifest());

  const [tab] = await chrome.tabs.query({ active: true, currentWindow: true }).catch(() => []);
  const port = chrome.runtime.connect({ name: POPUP_PORT });
  port.onMessage.addListener((msg) => {
    if (isObject(msg) && msg.type === "status" && isObject(msg.status)) {
      renderPopup(document, msg.status as unknown as PopupStatus);
    }
  });
  const watch: FromPopup = { type: "watch", tabId: tab?.id ?? -1, url: tab?.url };
  port.postMessage(watch);

  document.getElementById("reload")?.addEventListener("click", () => {
    if (tab?.id === undefined) return;
    void chrome.tabs
      .reload(tab.id)
      .catch(() => undefined)
      .then(() => window.close());
  });
}

void main();

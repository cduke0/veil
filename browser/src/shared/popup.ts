// What the toolbar popup shows, and the messages between it and the service
// worker (a runtime port named POPUP_PORT while the popup is open). Internal
// to the extension: nothing here reaches Veil.

export const POPUP_PORT = "veil-popup";

/** The service worker's link to Veil. */
export type LinkState =
  /** Not known yet: the worker just started. */
  | "starting"
  /** The browser can't start Veil's host: Veil isn't installed, or this browser isn't connected. */
  | "setup"
  /** The host runs, but Veil doesn't. */
  | "offline"
  | "connected";

/** The tab the popup was opened on. */
export type PageState =
  /** Its content script reads it for Veil. */
  | "reading"
  /** Its content script is there, waiting for a stream. */
  | "ready"
  /** A web page loaded before the extension: a reload brings the content script. */
  | "reload"
  /** A page browsers keep extensions off (their own pages, the stores). */
  | "blocked";

export interface PopupStatus {
  link: LinkState;
  /** Veil is protecting a stream right now. */
  live: boolean;
  page: PageState;
}

export type FromPopup = { type: "watch"; tabId: number; url?: string };
export type ToPopup = { type: "status"; status: PopupStatus };

/** A native port closed with `reason` (chrome.runtime.lastError). */
export function linkAfterDrop(reason: string | undefined): LinkState {
  // "Specified native messaging host not found." / "Access to the specified
  // native messaging host is forbidden.": the host isn't registered for us.
  return reason !== undefined && /not found|forbidden/i.test(reason) ? "setup" : "offline";
}

const STORES = [
  /^https:\/\/chromewebstore\.google\.com\//i,
  /^https:\/\/chrome\.google\.com\/webstore/i,
  /^https:\/\/microsoftedge\.microsoft\.com\/addons/i,
];

export function pageState(url: string | undefined, hasScript: boolean, working: boolean): PageState {
  if (hasScript) return working ? "reading" : "ready";
  if (!url || !/^https?:/i.test(url) || STORES.some((r) => r.test(url))) return "blocked";
  return "reload";
}

/** `none`: not known, shown without a dot. */
export type Tone = "live" | "ok" | "muted" | "warn" | "none";

export interface Row {
  value: string;
  tone: Tone;
}

export interface PopupView {
  tone: Tone;
  title: string;
  detail: string;
  app: Row;
  stream: Row;
  page: Row;
  /** Offer to reload the tab. */
  reload: boolean;
}

const UNKNOWN: Row = { value: "—", tone: "none" };

/** The words and colours for a status. */
export function popupView(s: PopupStatus): PopupView {
  const reload = s.link === "connected" && s.page === "reload";
  switch (s.link) {
    case "starting":
      return {
        tone: "muted",
        title: "Connecting to Veil",
        detail: "One moment.",
        app: { value: "Connecting", tone: "muted" },
        stream: UNKNOWN,
        page: UNKNOWN,
        reload,
      };
    case "setup":
      return {
        tone: "warn",
        title: "Finish setting up",
        detail: "Open the Veil app, go to Browsers and choose Repair.",
        app: { value: "Not set up", tone: "warn" },
        stream: UNKNOWN,
        page: UNKNOWN,
        reload,
      };
    case "offline":
      return {
        tone: "muted",
        title: "Veil isn't running",
        detail: "Start Veil and this browser connects by itself.",
        app: { value: "Not running", tone: "muted" },
        stream: UNKNOWN,
        page: UNKNOWN,
        reload,
      };
    case "connected":
      break;
  }
  const page = pageRow(s.page);
  if (!s.live) {
    return {
      tone: "ok",
      title: "Ready",
      detail: "No stream running. Veil reads your pages when you go live.",
      app: { value: "Connected", tone: "ok" },
      stream: { value: "Not live", tone: "muted" },
      page,
      reload,
    };
  }
  return {
    tone: "live",
    title: "Protecting your stream",
    detail: LIVE_DETAIL[s.page],
    app: { value: "Connected", tone: "ok" },
    stream: { value: "Live", tone: "live" },
    page,
    reload,
  };
}

const LIVE_DETAIL: Record<PageState, string> = {
  reading: "Veil is reading this page and covers what's private.",
  ready: "Veil covers this page from the screen.",
  reload: "Reload this page so Veil can read it.",
  blocked: "Browsers keep extensions off this page, so Veil covers it from the screen.",
};

function pageRow(p: PageState): Row {
  switch (p) {
    case "reading":
      return { value: "Reading", tone: "live" };
    case "ready":
      return { value: "Ready", tone: "ok" };
    case "reload":
      return { value: "Needs a reload", tone: "warn" };
    case "blocked":
      return { value: "Can't be read", tone: "muted" };
  }
}

/** The toolbar button's tooltip. */
export function actionTitle(link: LinkState, live: boolean): string {
  switch (link) {
    case "connected":
      return live ? "Veil: protecting your stream" : "Veil: connected";
    case "offline":
      return "Veil isn't running";
    case "setup":
      return "Veil: finish setting up in the Veil app";
    case "starting":
      return "Veil";
  }
}

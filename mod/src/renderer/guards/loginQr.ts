// The QR login warning, inside Discord. While live (or practising):
// - Discord's own "Log in with QR code" (the login screen's QR, also shown
//   when adding an account) gets a warning notice when it appears;
// - a Discord login link (`discord.com/ra/...`, what that QR code holds) is
//   held when clicked and only opened if the user says so;
// - landing on a login link's page inside Discord gets a warning notice.
// Opening someone's login link signs their device in to your account: a
// classic way to steal accounts, often done while the victim streams.
//
// Spotting QR codes on screen is the engine's job; this is only Discord's UI.
// No text is read: elements by class prefix, links by their href, the page by
// its path.

import { cls } from "../regions/selectors";

/** Discord's login link: what its login QR code holds. */
export const LOGIN_LINK_RE = /^(?:https?:)?\/\/(?:(?:www|ptb|canary)\.)?discord(?:app)?\.com\/ra\/[\w-]+/i;

/** Discord's QR login: the login screen's QR code (also in "Add an account"). */
export const QR_LOGIN_SELECTORS: readonly string[] = [
  ...cls("qrLogin", "qrLoginInner"),
  ...cls("authBox", "authBoxExpanded").flatMap((box) => cls("qrCode", "qrCodeContainer").map((qr) => `${box} ${qr}`)),
];

/** How often the page is looked at, at most, while something changes. */
export const CHECK_MS = 250;

export type LoginWarning = "qr_login" | "login_page";

export interface Logger {
  info(msg: string): void;
  warn(msg: string, e?: unknown): void;
}

export interface LoginQrDeps {
  /** Veil and the warning are switched on. */
  enabled(): boolean;
  /** The user is live or practising. */
  live(): boolean;
  /** Show the warning (a notice). */
  warn(what: LoginWarning): void;
  /** Ask before opening a login link. Resolves true for "Open anyway". */
  askOpenLink(): Promise<boolean>;
  log: Logger;
}

export function isLoginLink(href: string | null | undefined): boolean {
  return typeof href === "string" && LOGIN_LINK_RE.test(href.trim());
}

/** Discord is showing a login link's page itself (`/ra/<code>`). */
export function isLoginPage(pathname: string): boolean {
  return /^\/ra\/[\w-]+/.test(pathname);
}

/** Discord's QR login is on screen. */
export function qrLoginOpen(root: ParentNode): boolean {
  try {
    return root.querySelector(QR_LOGIN_SELECTORS.join(", ")) !== null;
  } catch {
    return false;
  }
}

/** The link a click lands on, if any. */
function anchorOf(target: EventTarget | null): HTMLAnchorElement | null {
  const el = target && typeof (target as Element).closest === "function" ? (target as Element) : ((target as Node | null)?.parentElement ?? null);
  try {
    return (el?.closest("a[href]") as HTMLAnchorElement | null) ?? null;
  } catch {
    return null;
  }
}

export class LoginQrGuard {
  private active = false;
  private observer: MutationObserver | null = null;
  private timer: ReturnType<typeof setTimeout> | null = null;
  /** What was on screen at the last look: each warning is given once per appearance. */
  private sawQr = false;
  private sawPage = false;
  /** A link the user chose to open: its next click goes through. */
  private allowed: HTMLAnchorElement | null = null;

  constructor(private readonly deps: LoginQrDeps) {}

  /** Watch link clicks (capture phase, before Discord's own handlers). */
  install(win: Window): () => void {
    const onClick = (e: Event) => this.onClick(e);
    win.addEventListener("click", onClick, true);
    win.addEventListener("auxclick", onClick, true);
    return () => {
      win.removeEventListener("click", onClick, true);
      win.removeEventListener("auxclick", onClick, true);
      this.setActive(false);
    };
  }

  /** Live or practising, and switched on: watch the page. Off: stop and forget. */
  setActive(on: boolean): void {
    const next = on && this.safe(() => this.deps.enabled(), false);
    if (next === this.active) return;
    this.active = next;
    if (next) {
      try {
        this.observer ??= new MutationObserver(() => this.schedule());
        if (document.body) this.observer.observe(document.body, { childList: true, subtree: true });
      } catch (e) {
        this.deps.log.warn("couldn't watch for Discord's QR login", e);
      }
      this.check();
    } else {
      this.observer?.disconnect();
      if (this.timer) clearTimeout(this.timer);
      this.timer = null;
      this.sawQr = false;
      this.sawPage = false;
    }
  }

  /** Look at the page now. */
  check(): void {
    if (!this.active) return;
    const qr = qrLoginOpen(document);
    if (qr && !this.sawQr) this.warn("qr_login");
    this.sawQr = qr;
    const page = isLoginPage(location.pathname);
    if (page && !this.sawPage) this.warn("login_page");
    this.sawPage = page;
  }

  onClick(e: Event): void {
    try {
      if (e.type === "auxclick" && (e as MouseEvent).button !== 1) return;
      const a = anchorOf(e.target);
      if (!a) return;
      if (this.allowed === a) {
        this.allowed = null;
        return;
      }
      if (!this.deps.live() || !this.deps.enabled() || !isLoginLink(a.getAttribute("href") ?? a.href)) return;
      e.preventDefault();
      e.stopImmediatePropagation();
      this.deps.log.info("held a Discord login link while live");
      void this.ask(a);
    } catch (err) {
      this.deps.log.warn("login link check skipped", err);
    }
  }

  private async ask(a: HTMLAnchorElement): Promise<void> {
    let open = false;
    try {
      open = await this.deps.askOpenLink();
    } catch (err) {
      // Fail safe: an account takeover link stays closed if Veil can't ask.
      this.deps.log.warn("login link prompt failed; not opening it", err);
    }
    this.deps.log.info(open ? "login link opened anyway" : "login link not opened");
    if (!open || !a.isConnected) return;
    this.allowed = a;
    try {
      a.click();
    } finally {
      this.allowed = null;
    }
  }

  private warn(what: LoginWarning): void {
    this.deps.log.info(`login warning: ${what}`);
    try {
      this.deps.warn(what);
    } catch (e) {
      this.deps.log.warn("couldn't show the login warning", e);
    }
  }

  private schedule(): void {
    if (this.timer || !this.active) return;
    this.timer = setTimeout(() => {
      this.timer = null;
      this.check();
    }, CHECK_MS);
  }

  private safe<T>(fn: () => T, fallback: T): T {
    try {
      return fn();
    } catch {
      return fallback;
    }
  }
}

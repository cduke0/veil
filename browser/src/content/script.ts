// The content script's connection to the background: a runtime port per
// tab. It does nothing until the background says this tab should work.
// When the port drops (the service worker stopped) the agent stops too;
// the background asks for a reconnect when it starts again, and a tab that
// comes back into view reconnects by itself.

import type { ContentChrome, Port } from "../shared/chrome";
import { PORT_NAME, RECONNECT, isObject, type ToBackground } from "../shared/messages";
import type { BrowserHit } from "../shared/protocol";
import { Agent } from "./agent";
import type { Scheduler } from "./schedule";

export class ContentScript {
  private port: Port | null = null;
  private disposed = false;
  private readonly agent: Agent;

  constructor(
    private readonly c: ContentChrome,
    private readonly win: Window,
    schedule: Scheduler,
  ) {
    const dom = c.dom;
    this.agent = new Agent({
      win,
      send: (msg) => this.post(msg),
      shadowRoot: dom
        ? (el) => {
            try {
              return dom.openOrClosedShadowRoot(el);
            } catch {
              return el.shadowRoot;
            }
          }
        : (el) => el.shadowRoot,
      canOpenClosed: dom !== undefined,
      schedule,
    });
  }

  get working(): boolean {
    return this.agent.working;
  }

  start(): void {
    this.c.runtime.onMessage.addListener(this.onRuntimeMessage);
    this.win.addEventListener("pageshow", this.wake);
    this.win.document.addEventListener("visibilitychange", this.wake);
    this.connect();
  }

  /** Stop for good: the extension was reloaded, or a newer copy of this script took over. */
  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.agent.setWorking(false);
    this.c.runtime.onMessage.removeListener(this.onRuntimeMessage);
    this.win.removeEventListener("pageshow", this.wake);
    this.win.document.removeEventListener("visibilitychange", this.wake);
    const port = this.port;
    this.port = null;
    try {
      port?.disconnect();
    } catch {
      // already gone
    }
  }

  private connect(): void {
    if (this.disposed || this.port) return;
    let port: Port;
    try {
      // No id: the extension was reloaded or removed and this copy is orphaned.
      if (!this.c.runtime.id) throw new Error("orphaned");
      port = this.c.runtime.connect({ name: PORT_NAME });
    } catch {
      this.dispose();
      return;
    }
    this.port = port;
    port.onMessage.addListener((msg) => this.onMessage(port, msg));
    port.onDisconnect.addListener(() => {
      if (this.port !== port) return;
      this.port = null;
      this.agent.setWorking(false);
      if (!this.c.runtime.id) this.dispose();
    });
  }

  private onMessage(port: Port, msg: unknown): void {
    if (port !== this.port || !isObject(msg) || typeof msg.type !== "string") return;
    switch (msg.type) {
      case "state":
        this.agent.setWorking(msg.work === true);
        break;
      case "scanned":
        if (typeof msg.req === "number" && Array.isArray(msg.hits)) {
          this.agent.onScanned(msg.req, msg.hits as BrowserHit[]);
        }
        break;
      case "scanFailed":
        if (typeof msg.req === "number") this.agent.onScanFailed(msg.req);
        break;
    }
  }

  private post(msg: ToBackground): void {
    try {
      this.port?.postMessage(msg);
    } catch {
      // The port closed under us; onDisconnect stops the agent.
    }
  }

  private readonly onRuntimeMessage = (msg: unknown): void => {
    if (isObject(msg) && msg.type === RECONNECT) this.connect();
  };

  private readonly wake = (): void => {
    if (this.win.document.visibilityState === "visible") this.connect();
  };
}

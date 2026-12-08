// @vitest-environment jsdom
// Accessibility checks over the real app on the mock engine: every page
// passes axe (WCAG 2.1 A/AA rules that can run without a layout engine),
// and the keyboard flows work: skip link, sidebar, page focus, dialogs,
// switches, radio groups and announcements. Colour contrast needs real
// rendering, so it's checked by hand (docs/app.md#accessibility).

import { act, cleanup, render, screen, waitFor, within } from "@testing-library/react";
import userEvent from "@testing-library/user-event";
import axe from "axe-core";
import { afterEach, beforeAll, describe, expect, it } from "vitest";
import { App } from "@/App";
import { TooltipProvider } from "@/components/ui/overlay";
import { MockEngine } from "@/engine/mock";
import { createMockHost, MOCK_NEXT_VERSION } from "@/engine/mockHost";
import type { PageId } from "@/engine/types";
import { AppearanceProvider } from "@/lib/appearance";
import { CHANGELOG, isVersion } from "@/lib/changelog";
import { NAV } from "@/lib/nav";
import { SETTINGS } from "@/lib/settingsSearch";
import { VeilStore } from "@/store/store";
import { VeilProvider } from "@/store/react";

class MemoryStorage {
  private m = new Map<string, string>();
  get length() {
    return this.m.size;
  }
  clear() {
    this.m.clear();
  }
  getItem(k: string) {
    return this.m.get(k) ?? null;
  }
  key(i: number) {
    return [...this.m.keys()][i] ?? null;
  }
  removeItem(k: string) {
    this.m.delete(k);
  }
  setItem(k: string, v: string) {
    this.m.set(k, v);
  }
}

beforeAll(() => {
  // jsdom has no canvas, media queries or layout observers.
  HTMLCanvasElement.prototype.getContext = (() => null) as typeof HTMLCanvasElement.prototype.getContext;
  window.matchMedia ??= ((query: string) => ({
    matches: false,
    media: query,
    onchange: null,
    addEventListener: () => {},
    removeEventListener: () => {},
    addListener: () => {},
    removeListener: () => {},
    dispatchEvent: () => false,
  })) as typeof window.matchMedia;
  globalThis.ResizeObserver ??= class {
    observe() {}
    unobserve() {}
    disconnect() {}
  } as unknown as typeof ResizeObserver;
  Element.prototype.scrollTo ??= () => {};
  // Everything motion animates finishes at once.
  document.documentElement.dataset.reduceMotion = "";
});

let store: VeilStore | null = null;

afterEach(() => {
  cleanup();
  store?.stop();
  store = null;
  localStorage.clear();
});

async function mountApp({ onboarded = true, version = "test" }: { onboarded?: boolean; version?: string } = {}) {
  const engine = new MockEngine({ onboarded, storage: new MemoryStorage() as unknown as Storage });
  const host = createMockHost(onboarded ? "onboarded" : null, new URLSearchParams(), { engineState: () => engine.status.state });
  store = new VeilStore(engine.transport(), { toastMs: 0, debounceMs: 0 });
  store.start();
  const user = userEvent.setup();
  const view = render(
    <VeilProvider store={store} host={host}>
      <AppearanceProvider>
        <TooltipProvider>
          <App version={version} />
        </TooltipProvider>
      </AppearanceProvider>
    </VeilProvider>,
  );
  await waitFor(() => expect(store?.getState().config).not.toBeNull());
  return { user, view, store, engine, host };
}

async function axeViolations(): Promise<string[]> {
  const result = await axe.run(document.body, {
    runOnly: { type: "tag", values: ["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"] },
    // Needs real layout and colours; checked in the running app instead.
    rules: { "color-contrast": { enabled: false } },
  });
  return result.violations.flatMap((v) => v.nodes.map((n) => `${v.id}: ${n.target.join(" ")} (${v.help})`));
}

const navLabel = (id: PageId) => NAV.flatMap((s) => s.items).find((i) => i.id === id)!.label;
const sidebar = () => screen.getByRole("navigation", { name: "Main" });

describe("every page", () => {
  it("uses an axe that does catch problems", async () => {
    document.body.innerHTML = `<main><h1>x</h1><button></button><img src="x.png"></main>`;
    const found = await axeViolations();
    expect(found.some((v) => v.startsWith("button-name"))).toBe(true);
    expect(found.some((v) => v.startsWith("image-alt"))).toBe(true);
    document.body.innerHTML = "";
  });

  it("passes axe and has one h1, reached from the sidebar", async () => {
    const { user } = await mountApp();
    for (const section of NAV) {
      for (const item of section.items) {
        await user.click(within(sidebar()).getByRole("button", { name: item.label }));
        await waitFor(() => expect(within(sidebar()).getByRole("button", { name: item.label }).getAttribute("aria-current")).toBe("page"));
        const main = screen.getByRole("main");
        await waitFor(() => expect(within(main).getAllByRole("heading", { level: 1 })).toHaveLength(1));
        expect(await axeViolations(), item.label).toEqual([]);
      }
    }
  }, 120_000);

  it("passes axe in setup too, with a main landmark and focus on each new step", async () => {
    const { user } = await mountApp({ onboarded: false });
    const main = await screen.findByRole("main", { name: "Setup" });
    expect(await axeViolations()).toEqual([]);
    await user.click(screen.getByRole("button", { name: "Get started" }));
    await waitFor(() => expect(document.activeElement?.tagName).toBe("H1"));
    expect(main.contains(document.activeElement)).toBe(true);
    expect(await axeViolations()).toEqual([]);
    const first = document.activeElement?.textContent;
    await user.click(screen.getByRole("button", { name: "Continue" }));
    await waitFor(() => expect(document.activeElement?.textContent).toBe("Anything personal to you?"));
    // Back goes back, to the previous step's heading.
    await user.click(screen.getByRole("button", { name: "Back" }));
    await waitFor(() => expect(document.activeElement?.textContent).toBe(first));
  }, 60_000);
});

describe("keyboard", () => {
  it("starts with a skip link that jumps to the page heading", async () => {
    const { user } = await mountApp();
    await user.tab();
    const skip = screen.getByRole("link", { name: "Skip to content" });
    expect(document.activeElement).toBe(skip);
    await user.keyboard("{Enter}");
    expect(document.activeElement).toBe(screen.getByRole("heading", { level: 1, name: "Home" }));
  });

  it("moves through the sidebar with arrow keys and keeps focus there when navigating from it", async () => {
    const { user } = await mountApp();
    const home = within(sidebar()).getByRole("button", { name: "Home" });
    home.focus();
    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).toBe(within(sidebar()).getByRole("button", { name: navLabel("reports") }));
    await user.keyboard("{End}");
    expect(document.activeElement).toBe(within(sidebar()).getByRole("button", { name: navLabel("privacy") }));
    await user.keyboard("{Enter}");
    await screen.findByRole("heading", { level: 1, name: /privacy/i });
    expect(sidebar().contains(document.activeElement)).toBe(true);
  });

  it("takes focus to the new page's heading when a link inside a page navigates", async () => {
    const { user } = await mountApp();
    await user.click(await screen.findByRole("button", { name: /your rules/i }));
    await waitFor(() => expect(document.activeElement).toBe(screen.getByRole("heading", { level: 1, name: "Rules" })));
  });

  it("traps focus in a dialog, closes it with Escape and gives focus back", async () => {
    const { user } = await mountApp();
    const start = await screen.findByRole("button", { name: "Start protecting" });
    await user.click(start);
    const dialog = await screen.findByRole("dialog", { name: "What do you want to share?" });
    await waitFor(() => expect(dialog.contains(document.activeElement)).toBe(true));
    // The sources are one radio group with one tab stop and arrow keys.
    const radios = await within(dialog).findAllByRole("radio");
    expect(radios.filter((r) => r.tabIndex === 0)).toHaveLength(1);
    for (let i = 0; i < 12; i++) {
      await user.tab();
      expect(dialog.contains(document.activeElement)).toBe(true);
    }
    const checked = radios.find((r) => r.getAttribute("aria-checked") === "true")!;
    checked.focus();
    await user.keyboard("{ArrowDown}");
    expect(document.activeElement).not.toBe(checked);
    expect(document.activeElement?.getAttribute("aria-checked")).toBe("true");
    expect(await axeViolations()).toEqual([]);
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
    await waitFor(() => expect(document.activeElement).toBe(start));
  });

  it("works switches with Space and radio groups with arrow keys", async () => {
    const { user } = await mountApp();
    await user.click(within(sidebar()).getByRole("button", { name: navLabel("highlights") }));
    const cb = await screen.findByRole("switch", { name: "Colour-blind friendly" });
    expect(cb.getAttribute("aria-checked")).toBe("false");
    cb.focus();
    await user.keyboard(" ");
    await waitFor(() => expect(screen.getByRole("switch", { name: "Colour-blind friendly" }).getAttribute("aria-checked")).toBe("true"));
    expect(store?.getState().config?.viewer.overlay.colorBlindSafe).toBe(true);
    // The legend shows a mark per kind.
    expect(screen.getByRole("list", { name: /marks/ })).toBeTruthy();

    const group = screen.getByRole("radiogroup", { name: "Labels" });
    const before = store?.getState().config?.viewer.overlay.labels;
    const current = within(group).getByRole("radio", { checked: true });
    expect(current.tabIndex).toBe(0);
    current.focus();
    await user.keyboard("{ArrowRight}");
    await waitFor(() => expect(within(screen.getByRole("radiogroup", { name: "Labels" })).getByRole("radio", { checked: true })).not.toBe(current));
    expect(store?.getState().config?.viewer.overlay.labels).not.toBe(before);
  });

  it("ends hotkey recording with Tab instead of trapping focus", async () => {
    const { user } = await mountApp();
    await user.click(within(sidebar()).getByRole("button", { name: navLabel("hotkeys") }));
    const recorder = await screen.findByRole("button", { name: /^Panic:/ });
    recorder.focus();
    await user.keyboard("{Enter}");
    expect(recorder.getAttribute("aria-label")).toMatch(/Recording/);
    await user.tab();
    expect(document.activeElement).not.toBe(recorder);
    expect(recorder.getAttribute("aria-label")).not.toMatch(/Recording/);
  });
});

describe("screen readers", () => {
  it("announce toasts and status changes once, from always-present live regions", async () => {
    const { engine } = await mountApp();
    const polite = screen.getByTestId("announce-polite");
    const assertive = screen.getByTestId("announce-assertive");
    expect(polite.getAttribute("aria-live")).toBe("polite");
    act(() => {
      store?.toast({ level: "success", title: "Your hides are cleared" });
    });
    await waitFor(() => expect(polite.textContent).toBe("Your hides are cleared"));
    // Panic interrupts.
    await act(async () => {
      engine.debug.goLiveDiscord();
    });
    await waitFor(() => expect(store?.getState().status.state).toBe("live"));
    await act(async () => {
      await store?.call("control.panic", { on: true });
    });
    await waitFor(() => expect(assertive.textContent).toMatch(/Panic is on/));
  });

  it("names the live control tiles by their title and marks toggles as pressed or not", async () => {
    const { engine } = await mountApp();
    await act(async () => {
      engine.debug.goLiveDiscord();
    });
    const main = screen.getByRole("main");
    const pause = await within(main).findByRole("button", { name: "Pause screen" });
    expect(pause.getAttribute("aria-pressed")).toBe("false");
    expect(within(main).getByRole("button", { name: "Panic" }).hasAttribute("aria-pressed")).toBe(false);
    expect(within(main).getByRole("button", { name: "Highlights" }).hasAttribute("aria-pressed")).toBe(true);
  });
});

describe("updates", () => {
  it("asks to restart on any page once an update is ready, and waits for the stream to end", async () => {
    const { user, engine, host } = await mountApp();
    await act(async () => {
      engine.debug.goLiveDiscord();
    });
    await waitFor(() => expect(store?.getState().status.state).toBe("live"), { timeout: 5000 });
    act(() => host.debug.updateReady());
    const dialog = await screen.findByRole("dialog", { name: /Update ready/ }, { timeout: 5000 });
    expect(within(dialog).getByText(`Veil ${MOCK_NEXT_VERSION}`)).toBeTruthy();
    expect(within(dialog).getByText("A new update has been installed. It will take effect when you restart Veil.")).toBeTruthy();
    // Never mid-stream: Restart now is off and says why, in words.
    expect((within(dialog).getByRole("button", { name: "Restart now" }) as HTMLButtonElement).disabled).toBe(true);
    expect(within(dialog).getByText("Finish your stream first")).toBeTruthy();
    expect(await axeViolations()).toEqual([]);

    await user.click(within(dialog).getByRole("button", { name: "Later" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull(), { timeout: 5000 });

    // General still offers it, for when the stream is over (its status loads on mount).
    await user.click(within(sidebar()).getByRole("button", { name: navLabel("general") }));
    const row = await waitFor(
      () => {
        const el = screen.getByRole("main").querySelector<HTMLElement>('[data-setting="Check for updates"]');
        expect(el).not.toBeNull();
        expect(within(el!).getByText(`Veil ${MOCK_NEXT_VERSION} is ready. It installs when you restart Veil.`)).toBeTruthy();
        return el!;
      },
      { timeout: 5000 },
    );
    expect((within(row).getByRole("button", { name: "Restart now" }) as HTMLButtonElement).disabled).toBe(true);
    await act(async () => {
      engine.debug.endSession();
    });
    await waitFor(() => expect((within(row).getByRole("button", { name: "Restart now" }) as HTMLButtonElement).disabled).toBe(false), {
      timeout: 5000,
    });
    expect(await axeViolations()).toEqual([]);
  }, 30_000);

  it("checks from General and names a failure by its kind", async () => {
    const { user, host } = await mountApp();
    await user.click(within(sidebar()).getByRole("button", { name: navLabel("general") }));
    const check = await screen.findByRole("button", { name: "Check now" });
    await user.click(check);
    await screen.findByText("Veil is up to date.", undefined, { timeout: 5000 });
    act(() => host.debug.updateCheckFails());
    await screen.findByText("Couldn't check for updates: no connection to GitHub.", undefined, { timeout: 5000 });
    expect(screen.getByRole("switch", { name: "Install updates automatically" }).getAttribute("aria-checked")).toBe("true");
  }, 30_000);

  it("shows what's new once after an update, and Show me opens the page", async () => {
    const [newest] = CHANGELOG.filter((r) => isVersion(r.version));
    localStorage.setItem("veil.whatsNewSeen", "0.0.1");
    const { user } = await mountApp({ version: newest!.version });
    const dialog = await screen.findByRole("dialog", { name: `What's new in Veil ${newest!.version}` }, { timeout: 5000 });
    expect(within(dialog).getByText("Veil updated itself. Here's what changed.")).toBeTruthy();
    for (const h of newest!.highlights) expect(within(dialog).getByText(h.title)).toBeTruthy();
    expect(await axeViolations()).toEqual([]);
    const target = newest!.highlights.find((h) => h.page && h.page !== "home")!;
    await user.click(within(dialog).getByRole("button", { name: `Show me: ${target.title}` }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull(), { timeout: 5000 });
    await waitFor(() => expect(within(sidebar()).getByRole("button", { name: navLabel(target.page!) }).getAttribute("aria-current")).toBe("page"), {
      timeout: 5000,
    });
    expect(localStorage.getItem("veil.whatsNewSeen")).toBe(newest!.version);
  });

  it("stays quiet on a first install and opens from General", async () => {
    const { user } = await mountApp({ version: "0.1.0" });
    await user.click(within(sidebar()).getByRole("button", { name: navLabel("general") }));
    expect(screen.queryByRole("dialog")).toBeNull();
    await waitFor(() => expect(localStorage.getItem("veil.whatsNewSeen")).toBe("0.1.0"));
    await user.click(await screen.findByRole("button", { name: "See what's new" }));
    const dialog = await screen.findByRole("dialog", { name: /What's new in Veil/ }, { timeout: 5000 });
    expect(within(dialog).getByText("The highlights of this version.")).toBeTruthy();
    await user.click(within(dialog).getByRole("button", { name: "Got it" }));
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull(), { timeout: 5000 });
  });
});

describe("settings search", () => {
  it("finds every setting on the page it names", async () => {
    const { user } = await mountApp();
    const pages = [...new Set(SETTINGS.map((s) => s.page))];
    for (const page of pages) {
      await user.click(within(sidebar()).getByRole("button", { name: navLabel(page) }));
      const main = screen.getByRole("main");
      await waitFor(() => expect(within(main).getAllByRole("heading", { level: 1 })).toHaveLength(1));
      for (const s of SETTINGS.filter((s) => s.page === page)) {
        await waitFor(() => {
          const here = new Set([...main.querySelectorAll<HTMLElement>("[data-setting]")].map((el) => el.dataset.setting));
          expect(here.has(s.anchor ?? s.label), `${s.label} on ${page}`).toBe(true);
        });
      }
    }
  }, 120_000);

  it("opens the page from the keyboard and lands on the setting", async () => {
    const { user } = await mountApp();
    await user.keyboard("{Control>}f{/Control}");
    const box = screen.getByRole("combobox", { name: "Search settings" });
    expect(document.activeElement).toBe(box);
    await user.keyboard("streamer mode");
    expect(within(screen.getByRole("listbox", { name: "Matching settings" })).getAllByRole("option")[0]?.textContent).toContain("Streamer Mode while live");
    await user.keyboard("{Enter}");
    await waitFor(() => expect(within(sidebar()).getByRole("button", { name: navLabel("integrations") }).getAttribute("aria-current")).toBe("page"));
    const row = await waitFor(() => {
      const el = screen.getByRole("main").querySelector<HTMLElement>('[data-setting="Streamer Mode while live"]');
      expect(el?.classList.contains("setting-flash")).toBe(true);
      return el!;
    });
    expect(row.contains(document.activeElement)).toBe(true);
    expect((screen.getByRole("combobox", { name: "Search settings" }) as HTMLInputElement).value).toBe("");
  });

  it("says when nothing matches", async () => {
    const { user } = await mountApp();
    await user.click(screen.getByRole("combobox", { name: "Search settings" }));
    await user.keyboard("zzzz");
    expect(screen.getByText("No settings match.")).toBeTruthy();
  });
});

describe("source picker", () => {
  it("shows a live picture on each card, the icon when there's none, and keeps the radios' names", async () => {
    const { user } = await mountApp();
    await user.click(await screen.findByRole("button", { name: "Start protecting" }));
    const dialog = await screen.findByRole("dialog", { name: "What do you want to share?" });
    // Every source but the mock's "minimized" window gets a picture (the mock takes half a second the first time).
    await waitFor(() => expect(dialog.querySelectorAll("img")).toHaveLength(8), { timeout: 4000 });
    for (const img of dialog.querySelectorAll("img")) {
      expect(img.getAttribute("alt")).toBe("");
      expect(img.getAttribute("src")?.startsWith("data:image/svg+xml")).toBe(true);
    }
    expect(within(dialog).getByRole("radio", { name: /Display 1/ }).querySelector("img")).not.toBeNull();
    const minimized = within(dialog).getByRole("radio", { name: /Spotify Premium/ });
    expect(minimized.querySelector("img")).toBeNull();
    expect(await axeViolations()).toEqual([]);
    await user.keyboard("{Escape}");
    await waitFor(() => expect(screen.queryByRole("dialog")).toBeNull());
  });
});

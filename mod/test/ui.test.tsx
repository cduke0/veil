// The small in-Discord UI against synthetic Discord-like DOM.

import { afterEach, describe, expect, it } from "vitest";
import type { VeilNativeApi } from "@shared/bridge";
import { CATEGORIES, defaultConfig, notSureWhat } from "@shared/config";
import { idleStatus, type EventMsg, type ReportSummary } from "@shared/protocol";
import { VeilClient } from "../src/renderer/client";
import { easeOutCubic, tweenValue } from "../src/renderer/ui/AnimatedNumber";
import { channelFromTarget, findChannelMenu, insertMenuItem, menuLabel, mountChannelMenu } from "../src/renderer/ui/channelMenu";
import { findGateAnchor, mountGateControl } from "../src/renderer/ui/gateControl";
import { discordNotSure, notSureText } from "../src/renderer/ui/notSure";
import { showUnprotectedPrompt } from "../src/renderer/ui/prompt";
import { showSafeStartPrompt } from "../src/renderer/ui/safeStart";
import { SafeStartFlow } from "@shared/safeStart";
import type { SafeStartReport } from "@shared/protocol";
import { loginLinkCopy, showConfirm } from "../src/renderer/ui/confirm";
import { findSettingsMount, insertSettingsItem, itemClassFrom, mountSettingsEntry, settingsStatus } from "../src/renderer/ui/settings";
import { findControlsAnchor, formatCountdown, mountStreamControls, shieldState } from "../src/renderer/ui/streamControls";
import { liveSessionId, mountToasts, reportToastText, shouldShowReport } from "../src/renderer/ui/toasts";

// Preact runs effects after paint (rAF or a 35 ms timeout), so give it a moment.
const wait = (ms = 60) => new Promise((r) => setTimeout(r, ms));

function fakeNative(): VeilNativeApi & { emit(e: EventMsg): void; opened: string[] } {
  const cbs: ((e: EventMsg) => void)[] = [];
  const opened: string[] = [];
  return {
    call: (async () => ({})) as never,
    notify: () => undefined,
    onEvent: (cb) => {
      cbs.push(cb);
      return () => undefined;
    },
    onConnection: () => () => undefined,
    connectionState: () => "disconnected",
    hostInfo: async () => ({ hwnd: "1", pid: 1, discordVersion: "x", channel: "stable", modVersion: "x", coexistingMods: [], outputSourceId: null }),
    displayBounds: async () => null,
    openApp: async (page) => (opened.push(page ?? "dashboard"), true),
    emit: (e) => cbs.forEach((cb) => cb(e)),
    opened,
  };
}

afterEach(() => {
  document.body.innerHTML = "";
});

describe("unprotected prompt", () => {
  it("lists the problems, focuses Cancel, and resolves false on Cancel", async () => {
    const p = showUnprotectedPrompt(["The Veil engine isn't running."], true);
    await wait();
    const dialog = document.querySelector('[role="alertdialog"]')!;
    expect(dialog.textContent).toContain("Veil can't protect this stream");
    expect(dialog.textContent).toContain("The Veil engine isn't running.");
    const buttons = [...dialog.querySelectorAll("button")];
    const cancel = buttons.find((b) => b.textContent === "Cancel")!;
    expect(document.activeElement).toBe(cancel);
    expect(cancel.className).toContain("veil-btn-primary");
    cancel.click();
    await expect(p).resolves.toBe(false);
    expect(document.querySelector(".veil-prompt-root")).toBeNull();
  });

  it("resolves true for 'Go live anyway' and false for Escape", async () => {
    const p = showUnprotectedPrompt([], true);
    await wait();
    [...document.querySelectorAll("button")].find((b) => b.textContent === "Go live anyway")!.click();
    await expect(p).resolves.toBe(true);

    const q = showUnprotectedPrompt([], true);
    await wait();
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await expect(q).resolves.toBe(false);
  });

  it("is what VeilClient.askGoLiveUnprotected uses once registered", async () => {
    const client = new VeilClient(fakeNative());
    client.setUnprotectedPrompt((problems) => showUnprotectedPrompt(problems, true));
    const p = client.askGoLiveUnprotected(["x"]);
    await wait();
    [...document.querySelectorAll("button")].find((b) => b.textContent === "Cancel")!.click();
    await expect(p).resolves.toBe(false);
  });
});

describe("safe-start prompt", () => {
  const report: SafeStartReport = {
    checkId: "c1",
    clean: false,
    complete: true,
    windows: [{ category: "password_manager", count: 1, ids: ["w1"] }],
    text: [{ category: "api_key", count: 1 }],
  };

  function asking(opts: { hold?: boolean; r?: SafeStartReport } = {}) {
    const hides: string[][] = [];
    const flow = new SafeStartFlow({
      hold: opts.hold ?? false,
      check: async () => opts.r ?? report,
      hide: async (_id, ids) => (hides.push(ids), ids.length),
    });
    const outcome = flow.start();
    return { flow, outcome, hides };
  }

  it("says what kind of thing is open, focuses Hide it, and Hide it minimizes then goes live", async () => {
    const { flow, outcome, hides } = asking();
    await wait(0);
    expect(flow.state.phase).toBe("asking");
    showSafeStartPrompt(flow, true);
    await wait();
    const dialog = document.querySelector('[role="alertdialog"]')!;
    expect(dialog.textContent).toContain("Before you go live");
    expect(dialog.textContent).toContain("Your password manager is open. It'll be hidden on stream.");
    expect(dialog.textContent).toContain("A key or token is on screen. It'll be hidden on stream.");
    const hide = [...dialog.querySelectorAll("button")].find((b) => b.textContent === "Hide it")!;
    expect(document.activeElement).toBe(hide);
    hide.click();
    await expect(outcome).resolves.toBe("go");
    expect(hides).toEqual([["w1"]]);
    await wait();
    expect(document.querySelector(".veil-prompt-root")).toBeNull();
  });

  it("Go live anyway goes live; Escape cancels", async () => {
    const a = asking();
    await wait(0);
    showSafeStartPrompt(a.flow, true);
    await wait();
    [...document.querySelectorAll("button")].find((b) => b.textContent === "Go live anyway")!.click();
    await expect(a.outcome).resolves.toBe("go");
    expect(a.hides).toEqual([]);
    await wait();

    const b = asking();
    await wait(0);
    showSafeStartPrompt(b.flow, true);
    await wait();
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    await expect(b.outcome).resolves.toBe("cancel");
  });

  it("without windows to minimize there's no Hide it; with hold it counts down", async () => {
    const a = asking({ r: { ...report, windows: [] }, hold: true });
    await wait(0);
    showSafeStartPrompt(a.flow, true);
    await wait();
    const dialog = document.querySelector('[role="alertdialog"]')!;
    const labels = [...dialog.querySelectorAll("button")].map((b) => b.textContent);
    expect(labels).toEqual(["Cancel", "Go live anyway"]);
    expect(dialog.textContent).toContain("Waiting for a clean screen");
    expect(dialog.textContent).toMatch(/Going live anyway in [01]:\d\d/);
    a.flow.cancel();
    await expect(a.outcome).resolves.toBe("cancel");
  });

  it("is what VeilClient.showSafeStart uses once registered", async () => {
    const client = new VeilClient(fakeNative());
    const { flow } = asking();
    await wait(0);
    expect(client.showSafeStart(flow)).toBe(false);
    client.setSafeStartPrompt((f) => showSafeStartPrompt(f, true));
    expect(client.showSafeStart(flow)).toBe(true);
    await wait();
    expect(document.querySelector('[role="alertdialog"]')).not.toBeNull();
    flow.cancel();
    // A prompt that can't show reports false, so the caller goes live.
    client.setSafeStartPrompt(() => {
      throw new Error("no DOM");
    });
    expect(client.showSafeStart(flow)).toBe(false);
  });
});

describe("stream controls", () => {
  it("knows its shield state", () => {
    expect(shieldState("live", false, false, true)).toBe("protected");
    expect(shieldState("starting", false, false, true)).toBe("starting");
    expect(shieldState("live", true, false, true)).toBe("panic");
    expect(shieldState("live", false, true, true)).toBe("paused");
    expect(shieldState("idle", false, false, true)).toBe("unprotected");
    expect(shieldState("live", false, false, false)).toBe("unprotected");
    expect(shieldState("live", false, true, true, true)).toBe("protection_off");
    expect(shieldState("live", true, false, true, true)).toBe("panic");
    expect(formatCountdown(272_400)).toBe("4:33");
    expect(formatCountdown(7_200_000)).toBe("2:00:00");
  });

  it("finds a mount point next to Discord's voice buttons by class prefix", () => {
    document.body.innerHTML = `<section class="panels_a1"><div class="wrapper_w"><div class="actionButtons_b2"></div><div class="after_x"></div></div></section>`;
    const a = findControlsAnchor(document)!;
    expect(a.parent.className).toBe("wrapper_w");
    expect((a.before as Element).className).toBe("after_x");
    document.body.innerHTML = `<section class="x panels__35e86"><div class="first_f"></div></section>`;
    expect(findControlsAnchor(document)!.parent.className).toContain("panels__35e86");
    document.body.innerHTML = `<div></div>`;
    expect(findControlsAnchor(document)).toBeNull();
  });

  it("shows the badge with the hidden count only while live, docked or floating", async () => {
    document.body.innerHTML = `<section class="panels_a1"><div class="wrap_w"><div class="actionButtons_b2"></div></div></section>`;
    const native = fakeNative();
    const client = new VeilClient(native);
    const stop = mountStreamControls(client);
    expect(document.querySelector(".veil-controls")).toBeNull();
    native.emit({ event: "status", data: { ...idleStatus(), state: "live", hiddenCount: 3 } });
    client.setRuntime({ live: true });
    await wait();
    const controls = document.querySelector(".wrap_w .veil-controls")!;
    expect(controls).not.toBeNull();
    expect(controls.getAttribute("data-state")).toBe("unprotected"); // engine connection is down in this fake
    expect(controls.querySelector(".veil-count")?.textContent).toBe("3");
    expect(client.uiChecks.find((c) => c.id === "ui:stream_controls_mount")?.ok).toBe(true);
    (controls.querySelector('[aria-label="Open Veil"]') as HTMLButtonElement).click();
    await wait();
    expect(native.opened).toEqual(["live"]);
    client.setRuntime({ live: false });
    await wait();
    expect(document.querySelector(".veil-controls")).toBeNull();
    stop();
  });

  it("falls back to a floating pill without a mount point", async () => {
    const client = new VeilClient(fakeNative());
    const stop = mountStreamControls(client);
    client.setRuntime({ live: true });
    await wait();
    expect(document.querySelector(".veil-controls.veil-floating")).not.toBeNull();
    expect(client.uiChecks.find((c) => c.id === "ui:stream_controls_mount")?.ok).toBe(false);
    stop();
  });

  it("turns protection off and back on, spotlights and reveals", async () => {
    const native = fakeNative();
    const calls: { method: string; params: unknown }[] = [];
    const config = defaultConfig();
    native.connectionState = () => "connected";
    native.call = (async (method: string, params: unknown) => {
      calls.push({ method, params });
      if (method === "config.get") return config;
      if (method === "status.get") return { ...idleStatus(), state: "live" };
      return {};
    }) as never;
    const client = new VeilClient(native);
    await wait();
    const stop = mountStreamControls(client);
    client.setRuntime({ live: true });
    await wait();
    const button = (label: string) => document.querySelector(`[aria-label^="${label}"]`) as HTMLButtonElement;
    button("Turn protection off").click();
    await wait();
    expect(calls.at(-1)).toEqual({ method: "control.protectionOff", params: {} });

    native.emit({ event: "status", data: { ...idleStatus(), state: "live", protectionOffMs: 272_400 } });
    await wait();
    expect(document.querySelector(".veil-controls")!.getAttribute("data-state")).toBe("protection_off");
    const back = button("Turn protection back on");
    expect(back.textContent).toContain("4:33");
    back.click();
    await wait();
    expect(calls.at(-1)?.method).toBe("control.protectionOn");

    button("Spotlight").click();
    await wait();
    expect(calls.at(-1)).toEqual({ method: "control.spotlight", params: {} });
    button("Click to reveal").click();
    await wait();
    expect(calls.at(-1)).toEqual({ method: "control.reveal", params: {} });

    // A reveal that isn't allowed becomes a warning here.
    const notices: string[] = [];
    client.notices.on((n) => notices.push(n.code));
    native.emit({ event: "revealResult", data: { outcome: "not_allowed", category: "password" } });
    expect(notices).toEqual(["mod_reveal_not_allowed"]);
    stop();
  });

  it("sends Paranoid users to the app to turn protection off", async () => {
    const native = fakeNative();
    const calls: string[] = [];
    const config = defaultConfig();
    config.strictness = "paranoid";
    native.connectionState = () => "connected";
    native.call = (async (method: string) => {
      calls.push(method);
      if (method === "config.get") return config;
      if (method === "status.get") return { ...idleStatus(), state: "live" };
      return {};
    }) as never;
    const client = new VeilClient(native);
    await wait();
    const stop = mountStreamControls(client);
    client.setRuntime({ live: true });
    await wait();
    (document.querySelector('[aria-label="Turn protection off"]') as HTMLButtonElement).click();
    await wait();
    expect(native.opened).toEqual(["live"]);
    expect(calls).not.toContain("control.protectionOff");
    stop();
  });

  it("respects discord.streamControls", async () => {
    const client = new VeilClient(fakeNative());
    client.config.discord.streamControls = false;
    const stop = mountStreamControls(client);
    client.setRuntime({ live: true });
    await wait();
    expect(document.querySelector(".veil-controls")).toBeNull();
    stop();
  });
});

const SETTINGS = `
<div class="layer_l1">
  <div class="standardSidebarView_s1">
    <div class="sidebarRegion_r1">
      <nav class="sidebar_n1">
        <div role="tablist" class="side_t1">
          <div class="header_h1">User Settings</div>
          <div role="tab" aria-selected="true" class="item_i1 selected_s9 themed_t">My Account</div>
          <div role="tab" aria-selected="false" class="item_i1 themed_t">Profiles</div>
          <div class="separator_p1"></div>
          <div role="tab" aria-selected="false" class="item_i1 themed_t">Log Out</div>
        </div>
      </nav>
    </div>
    <div class="contentRegion_c1"><div class="contentColumn_cc"></div></div>
  </div>
</div>`;

describe("settings entry", () => {
  it("finds Discord's settings sidebar and inserts one native-looking Veil item", () => {
    document.body.innerHTML = SETTINGS;
    const mount = findSettingsMount(document)!;
    expect(mount.tablist.className).toBe("side_t1");
    expect(mount.content?.className).toBe("contentRegion_c1");
    let clicks = 0;
    const item = insertSettingsItem(mount.tablist, () => clicks++);
    expect(insertSettingsItem(mount.tablist, () => clicks++)).toBe(item); // idempotent
    expect(item.textContent).toBe("Veil");
    expect(item.className).toBe("item_i1 themed_t veil-settings-item");
    expect(item.nextElementSibling?.className).toBe("separator_p1"); // above Log Out
    item.click();
    expect(clicks).toBe(1);
    expect(itemClassFrom(null)).toBe("veil-settings-item-fallback");
  });

  it("opens Veil's page with status, the auto-protect toggle and Open Veil; closes on other tabs", async () => {
    document.body.innerHTML = SETTINGS;
    const native = fakeNative();
    const client = new VeilClient(native);
    const stop = mountSettingsEntry(client);
    const item = document.querySelector("[data-veil-settings-item]") as HTMLElement;
    expect(item).not.toBeNull();
    expect(client.uiChecks.find((c) => c.id === "ui:settings_mount")?.ok).toBe(true);
    item.click();
    await wait();
    const page = document.querySelector(".veil-settings-page")!;
    expect(page.textContent).toContain("Veil isn't running");
    expect(page.querySelector('[role="switch"]')?.getAttribute("aria-checked")).toBe("true");
    (page.querySelector(".veil-btn-primary") as HTMLButtonElement).click();
    await wait();
    expect(native.opened).toEqual(["dashboard"]);
    (document.querySelectorAll('[role="tab"]')[1] as HTMLElement).click();
    await wait();
    expect(document.querySelector(".veil-settings-page")).toBeNull();
    stop();
    expect(document.querySelector("[data-veil-settings-item]")).toBeNull();
  });

  it("switches the paste guard from Discord's settings", async () => {
    document.body.innerHTML = SETTINGS;
    const saved: unknown[] = [];
    const native: VeilNativeApi = {
      ...fakeNative(),
      connectionState: () => "connected",
      call: (async (method: string, params: { config?: unknown }) => {
        if (method === "config.set") {
          saved.push(params.config);
          return params.config;
        }
        if (method === "status.get") return idleStatus();
        return defaultConfig();
      }) as never,
    };
    const client = new VeilClient(native);
    await wait();
    const stop = mountSettingsEntry(client);
    (document.querySelector("[data-veil-settings-item]") as HTMLElement).click();
    await wait();
    const paste = document.querySelector('[aria-label="Ask before pasting secrets"]') as HTMLButtonElement;
    expect(paste.getAttribute("aria-checked")).toBe("true");
    paste.click();
    await wait();
    expect((saved.at(-1) as ReturnType<typeof defaultConfig>).discord.pasteGuard).toBe(false);
    expect((saved.at(-1) as ReturnType<typeof defaultConfig>).discord.autoProtect).toBe(true);
    expect(document.querySelector('[aria-label="Ask before pasting secrets"]')?.getAttribute("aria-checked")).toBe("false");
    stop();
  });

  it("reports a missing mount point without breaking", () => {
    document.body.innerHTML = `<div class="standardSidebarView_s1"><div class="weird"></div></div>`;
    const client = new VeilClient(fakeNative());
    const stop = mountSettingsEntry(client);
    expect(client.uiChecks.find((c) => c.id === "ui:settings_mount")?.ok).toBe(false);
    stop();
  });

  it("summarises status", () => {
    expect(settingsStatus(true, true, true, true)).toBe("protected");
    expect(settingsStatus(true, true, true, false)).toBe("attention");
    expect(settingsStatus(true, true, false, true)).toBe("engine");
    expect(settingsStatus(false, true, true, true)).toBe("off");
    expect(settingsStatus(true, false, true, true)).toBe("off");
    // Turned off in the Veil app: whatever the saved settings say.
    expect(settingsStatus(true, true, false, false, true)).toBe("veil_off");
    expect(settingsStatus(false, true, false, false, true)).toBe("veil_off");
  });
});

describe("animated number", () => {
  it("eases out and lands exactly", () => {
    expect(easeOutCubic(0)).toBe(0);
    expect(easeOutCubic(1)).toBe(1);
    expect(easeOutCubic(0.5)).toBeGreaterThan(0.5);
    expect(tweenValue(0, 10, 0)).toBe(0);
    expect(tweenValue(0, 10, 10_000)).toBe(10);
    expect(tweenValue(10, 2, 10_000)).toBe(2);
  });
});

describe("gate control", () => {
  const HEADER = `<section class="title_a upperContainer_b" aria-label="Channel header">
    <div class="children_c">@friend</div>
    <div class="toolbar_t1"><div class="iconWrapper_i"></div></div>
  </section>`;

  function gated(client: VeilClient, gate: { kind: "dm" | "group_dm" | "private_channel" | null; shown: boolean; canShow: boolean }) {
    client.setRuntime({ gate });
  }

  it("docks at the start of the channel header's toolbar", () => {
    document.body.innerHTML = HEADER;
    const a = findGateAnchor(document)!;
    expect(a.parent.className).toBe("toolbar_t1");
    expect(a.before).toBe(document.querySelector(".iconWrapper_i"));
    document.body.innerHTML = "<div></div>";
    expect(findGateAnchor(document)).toBeNull();
  });

  it("says hidden and offers Show only while a gated channel is open; Show and Hide go to the runtime", async () => {
    document.body.innerHTML = HEADER;
    const client = new VeilClient(fakeNative());
    const asked: string[] = [];
    client.setGateActions({
      show: () => (asked.push("show"), true),
      hide: () => void asked.push("hide"),
      togglePrivateChannel: async () => true,
    });
    const checks: string[] = [];
    client.uiChecksChanged.on((c) => checks.push(...c.map((x) => `${x.id}:${x.ok}`)));
    const stop = mountGateControl(client);
    await wait();
    expect(document.querySelector(".veil-gate")).toBeNull();

    gated(client, { kind: "dm", shown: false, canShow: true });
    await wait();
    const pill = document.querySelector(".toolbar_t1 .veil-gate")!;
    expect(pill.textContent).toContain("Hidden on stream");
    expect(pill.getAttribute("data-shown")).toBe("false");
    (pill.querySelector("button") as HTMLButtonElement).click();
    expect(asked).toEqual(["show"]);
    expect(checks).toContain("ui:gate_control_mount:true");

    gated(client, { kind: "dm", shown: true, canShow: false });
    await wait();
    const shown = document.querySelector(".veil-gate")!;
    expect(shown.textContent).toContain("Shown on stream");
    const hide = shown.querySelector("button") as HTMLButtonElement;
    expect(hide.textContent).toBe("Hide");
    hide.click();
    expect(asked).toEqual(["show", "hide"]);

    // Show off (or Veil unsure): no button, still says hidden.
    gated(client, { kind: "private_channel", shown: false, canShow: false });
    await wait();
    expect(document.querySelector(".veil-gate button")).toBeNull();
    expect(document.querySelector(".veil-gate")!.textContent).toContain("Hidden on stream");

    gated(client, { kind: null, shown: false, canShow: false });
    await wait();
    expect(document.querySelector(".veil-gate")).toBeNull();
    stop();
  });

  it("floats when the header isn't found, and never shows ids or names", async () => {
    document.body.innerHTML = "<main></main>";
    const client = new VeilClient(fakeNative());
    const stop = mountGateControl(client);
    gated(client, { kind: "group_dm", shown: false, canShow: true });
    await wait();
    const pill = document.querySelector(".veil-gate.veil-gate-floating")!;
    expect(pill).not.toBeNull();
    expect(pill.textContent).toBe("Hidden on streamShow");
    expect(client.uiChecks.find((c) => c.id === "ui:gate_control_mount")?.ok).toBe(false);
    stop();
  });

  it("tells the user when Show didn't work", async () => {
    document.body.innerHTML = HEADER;
    const client = new VeilClient(fakeNative());
    const notices: string[] = [];
    client.notices.on((n) => notices.push(n.code));
    const stop = mountGateControl(client);
    gated(client, { kind: "dm", shown: false, canShow: true });
    await wait();
    (document.querySelector(".veil-gate button") as HTMLButtonElement).click(); // no runtime registered
    expect(notices).toEqual(["mod_gate_show_failed"]);
    stop();
  });
});

describe("channel menu", () => {
  const CHANNEL = "200000000000000001";
  const LIST = `<nav class="sidebar_s"><ul>
    <li><a class="link_l" data-list-item-id="channels___${CHANNEL}" href="/channels/300000000000000001/${CHANNEL}"><span class="name_n">mods</span></a></li>
    <li><a class="link_l" data-list-item-id="private-channels-uid_1___100000000000000001" href="/channels/@me/100000000000000001">friend</a></li>
  </ul></nav>`;
  const MENU = `<div class="layerContainer_l"><div class="menu_m" role="menu" id="channel-context" aria-label="Channel Actions">
    <div class="scroller_s">
      <div role="group"><div class="item_i labelContainer_lc colorDefault_cd focused_f" role="menuitem" id="channel-context-mark-as-read"><div class="label_lb">Mark As Read</div></div></div>
      <div class="separator_sp" role="separator"></div>
      <div role="group"><div class="item_i labelContainer_lc colorDanger_cd" role="menuitem"><div class="label_lb">Delete Channel</div></div></div>
    </div></div></div>`;

  it("knows which server channel was right-clicked, never a DM", () => {
    document.body.innerHTML = LIST;
    expect(channelFromTarget(document.querySelector(".name_n"))).toBe(CHANNEL);
    expect(channelFromTarget(document.querySelector('[href^="/channels/@me"]'))).toBeNull();
    expect(channelFromTarget(document.body)).toBeNull();
    expect(channelFromTarget(null)).toBeNull();
  });

  it("adds one native-looking item after the first group", () => {
    document.body.innerHTML = MENU;
    const menu = findChannelMenu(document)!;
    expect(menu.id).toBe("channel-context");
    let clicks = 0;
    const item = insertMenuItem(menu, false, () => clicks++);
    expect(insertMenuItem(menu, false, () => clicks++)).toBe(item);
    expect(item.className).toBe("item_i labelContainer_lc colorDefault_cd veil-menu-item");
    expect(item.textContent).toBe(menuLabel(false));
    expect(item.parentElement!.previousElementSibling!.className).toBe("separator_sp");
    item.click();
    expect(clicks).toBe(1);
    expect(menuLabel(true)).toBe("Stop hiding while streaming");
  });

  it("right-click, then the menu: picks the channel through the runtime", async () => {
    document.body.innerHTML = LIST;
    const client = new VeilClient(fakeNative());
    const toggled: string[] = [];
    client.setGateActions({ show: () => false, hide: () => undefined, togglePrivateChannel: async (id) => (toggled.push(id), true) });
    const notices: string[] = [];
    client.notices.on((n) => notices.push(n.code));
    const stop = mountChannelMenu(client);
    document.querySelector(".name_n")!.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    document.body.insertAdjacentHTML("beforeend", MENU);
    await wait();
    const item = document.querySelector("[data-veil-menu-item]") as HTMLElement;
    expect(item.textContent).toBe("Hide while streaming");
    item.click();
    await wait(0);
    expect(toggled).toEqual([CHANNEL]);
    expect(notices).toEqual(["mod_private_channel_added"]);
    expect(client.uiChecks.find((c) => c.id === "ui:channel_menu")?.ok).toBe(true);
    // No text from Discord in what Veil says.
    stop();
  });

  it("leaves menus alone that didn't come from a channel", async () => {
    document.body.innerHTML = LIST;
    const client = new VeilClient(fakeNative());
    const stop = mountChannelMenu(client);
    document.querySelector('[href^="/channels/@me"]')!.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
    document.body.insertAdjacentHTML("beforeend", MENU);
    await wait();
    expect(document.querySelector("[data-veil-menu-item]")).toBeNull();
    stop();
  });
});

describe("not sure prompt", () => {
  function setup(calls: { method: string; params: unknown }[], fail = false) {
    const native = fakeNative();
    native.call = (async (method: string, params: unknown) => {
      calls.push({ method, params });
      if (fail) throw { code: "not_ready", message: "x" };
      return { outcome: "kept" };
    }) as never;
    const client = new VeilClient(native);
    return { native, client };
  }

  function prompt(id: string, category: "email" | "phone", more: number) {
    return { ...idleStatus(), state: "live" as const, notSure: { id, category, more } };
  }

  it("shows only while live in Discord, by kind only, and answers by id", async () => {
    const calls: { method: string; params: unknown }[] = [];
    const { native, client } = setup(calls);
    const stop = mountToasts(client);
    native.emit({ event: "status", data: prompt("r1-1", "email", 0) });
    await wait();
    expect(document.querySelector(".veil-notsure")).toBeNull(); // not live in Discord yet
    client.setRuntime({ live: true });
    await wait();
    const card = document.querySelector(".veil-notsure")!;
    expect(card.textContent).toContain("Veil wasn't sure about an email address. It's hidden.");
    const labels = [...card.querySelectorAll("button")].map((b) => b.textContent);
    expect(labels).toEqual(["Keep hidden", "Show"]);
    [...card.querySelectorAll("button")].find((b) => b.textContent === "Show")!.click();
    await wait();
    expect(calls).toEqual([{ method: "notSure.answer", params: { id: "r1-1", choice: "show" } }]);
    // Several waiting: a count and Keep all hidden.
    native.emit({ event: "status", data: prompt("r1-2", "phone", 3) });
    await wait();
    const next = document.querySelector(".veil-notsure")!;
    expect(next.textContent).toContain("a phone number");
    expect(next.textContent).toContain("3 more are waiting");
    [...next.querySelectorAll("button")].find((b) => b.textContent === "Keep all hidden")!.click();
    await wait();
    expect(calls[1]).toEqual({ method: "notSure.answer", params: { id: "r1-2", choice: "keep_all" } });
    // Answered or closed: gone. Practice (not live in Discord) never shows it.
    native.emit({ event: "status", data: { ...idleStatus(), state: "live", notSure: null } });
    await wait();
    expect(document.querySelector(".veil-notsure")).toBeNull();
    native.emit({ event: "status", data: { ...prompt("r1-3", "email", 0), state: "practice" } });
    await wait();
    expect(document.querySelector(".veil-notsure")).toBeNull();
    stop();
  });

  it("says so when an answer can't reach the engine (it stays hidden)", async () => {
    const calls: { method: string; params: unknown }[] = [];
    const { native, client } = setup(calls, true);
    const notices: string[] = [];
    client.notices.on((n) => notices.push(n.code));
    const stop = mountToasts(client);
    client.setRuntime({ live: true });
    native.emit({ event: "status", data: prompt("r2-1", "email", 0) });
    await wait();
    (document.querySelector(".veil-notsure-keep") as HTMLButtonElement).click();
    await wait();
    expect(notices).toEqual(["mod_not_sure_failed"]);
    stop();
  });

  it("words every kind as a phrase, with a safe fallback", () => {
    expect(discordNotSure(prompt("a", "email", 0), { protectionAvailable: true, problems: [], live: true, gate: { kind: null, shown: false, canShow: false } })?.id).toBe("a");
    expect(notSureText({ id: "x", category: "phone", more: 0 })).toBe("Veil wasn't sure about a phone number. It's hidden.");
    for (const c of CATEGORIES) expect(notSureWhat(c).length).toBeGreaterThan(3);
    expect(notSureWhat("discord_dms")).toBe("something that may be private");
  });
});

describe("stream summary toast", () => {
  const summary = (over: Partial<ReportSummary> = {}): ReportSummary => ({
    id: "1765000000000-00ab",
    sessionId: "00ab",
    sessionKind: "guild_voice",
    startedAt: 1_765_000_000_000,
    endedAt: 1_765_000_600_000,
    durationMs: 600_000,
    hiddenTotal: 5,
    byCategory: { email: 3, api_key: 1, system_notification: 1 },
    heldBack: 1,
    late: 0,
    ...over,
  });

  it("only names a session while this Discord is live for it", () => {
    const live = { ...idleStatus(), state: "live" as const, sessionId: "00ab" };
    expect(liveSessionId(true, live)).toBe("00ab");
    expect(liveSessionId(false, live)).toBeNull();
    expect(liveSessionId(true, { ...live, state: "practice" })).toBeNull();
    expect(liveSessionId(true, { ...live, sessionId: null })).toBeNull();
  });

  it("shows for this Discord's Go Live only, and only when the user wants it", () => {
    const c = defaultConfig();
    const mine = new Set(["00ab"]);
    expect(shouldShowReport(c, summary(), mine)).toBe(true);
    expect(shouldShowReport(c, summary({ sessionId: "00cd" }), mine)).toBe(false);
    expect(shouldShowReport(c, summary({ sessionKind: "standalone" }), mine)).toBe(false);
    expect(shouldShowReport({ ...c, reports: { ...c.reports, discordSummary: false } }, summary(), mine)).toBe(false);
    expect(shouldShowReport({ ...c, reports: { ...c.reports, enabled: false } }, summary(), mine)).toBe(false);
  });

  it("says counts and kinds only", () => {
    expect(reportToastText(summary())).toEqual({ message: "Stream over. Veil hid 5 things.", detail: "Email 3 · Key / token 1 · Notification 1" });
    expect(reportToastText(summary({ hiddenTotal: 1, byCategory: { email: 1 }, late: 2 }))).toEqual({
      message: "Stream over. Veil hid 1 thing.",
      detail: "Email 1 · 2 covered a moment late",
    });
    expect(reportToastText(summary({ hiddenTotal: 0, byCategory: {} }))).toEqual({ message: "Stream over. Nothing needed hiding.", detail: null });
  });

  it("appears after a Go Live ends, opens the report page, and ignores other streams", async () => {
    const native = fakeNative();
    const client = new VeilClient(native);
    const stop = mountToasts(client);
    await wait();
    // A stream the app ran (this Discord wasn't live): nothing.
    native.emit({ event: "status", data: { ...idleStatus(), state: "live", sessionId: "0001" } });
    native.emit({ event: "status", data: idleStatus() });
    native.emit({ event: "reportReady", data: summary({ id: "1-0001", sessionId: "0001" }) });
    await wait();
    expect(document.querySelector(".veil-toast")).toBeNull();

    // This Discord's Go Live.
    client.setRuntime({ live: true });
    native.emit({ event: "status", data: { ...idleStatus(), state: "live", sessionId: "00ab" } });
    client.setRuntime({ live: false });
    native.emit({ event: "status", data: idleStatus() });
    native.emit({ event: "reportReady", data: summary() });
    await wait();
    const toast = document.querySelector(".veil-toast")!;
    expect(toast.getAttribute("data-level")).toBe("info");
    expect(toast.textContent).toContain("Stream over. Veil hid 5 things.");
    expect(toast.textContent).toContain("Email 3");
    (toast.querySelector(".veil-toast-action") as HTMLButtonElement).click();
    await wait();
    expect(native.opened).toEqual(["reports"]);
    expect(document.querySelector(".veil-toast")).toBeNull();

    // The same report twice (a reconnect) doesn't show again.
    native.emit({ event: "reportReady", data: summary() });
    await wait();
    expect(document.querySelector(".veil-toast")).toBeNull();
    stop();
  });
});

describe("PIN lock in Discord", () => {
  /** A connected Discord whose engine says Veil is locked (or not). */
  function lockedNative(locked: { set: boolean; unlocked: boolean }) {
    const native = fakeNative();
    const calls: string[] = [];
    const lock = { ...locked };
    native.connectionState = () => "connected";
    native.call = (async (method: string) => {
      calls.push(method);
      if (method === "config.get") return defaultConfig();
      if (method === "status.get") return { ...idleStatus(), state: "live" };
      if (method === "lock.status") return { ...lock, unlockMs: null, retryMs: null, damaged: false };
      if ((method === "control.protectionOff" || method === "control.reveal") && lock.set && !lock.unlocked) {
        throw { code: "locked", message: "Veil is locked. Enter your PIN to change this." };
      }
      return {};
    }) as never;
    return { native, calls, lock };
  }

  it("never takes a PIN in Discord: protection off and reveal open the app's unlock prompt", async () => {
    const { native, calls } = lockedNative({ set: true, unlocked: false });
    const client = new VeilClient(native);
    await wait();
    expect(client.locked).toBe(true);
    const notices: string[] = [];
    client.notices.on((n) => notices.push(n.code));
    const stop = mountStreamControls(client);
    client.setRuntime({ live: true });
    await wait();
    const off = document.querySelector('[aria-label="Turn protection off"]') as HTMLButtonElement;
    expect(off.title).toContain("locked");
    off.click();
    await wait();
    (document.querySelector('[aria-label="Click to reveal"]') as HTMLButtonElement).click();
    await wait();
    expect(native.opened).toEqual(["unlock", "unlock"]);
    expect(calls).not.toContain("control.protectionOff");
    expect(calls).not.toContain("control.reveal");
    expect(notices).toContain("mod_locked");
    // Panic and pause aren't locked.
    (document.querySelector('[aria-label="Panic"]') as HTMLButtonElement).click();
    await wait();
    expect(calls).toContain("control.panic");
    expect(document.querySelector("input")).toBeNull();
    stop();
  });

  it("opens the unlock prompt when the engine says locked, and follows lock events", async () => {
    const { native, calls, lock } = lockedNative({ set: false, unlocked: true });
    const client = new VeilClient(native);
    await wait();
    expect(client.locked).toBe(false);
    const stop = mountStreamControls(client);
    client.setRuntime({ live: true });
    await wait();
    // A PIN was set elsewhere and this Discord didn't hear yet.
    lock.set = true;
    lock.unlocked = false;
    (document.querySelector('[aria-label="Turn protection off"]') as HTMLButtonElement).click();
    await wait();
    expect(calls).toContain("control.protectionOff");
    expect(native.opened).toEqual(["unlock"]);
    expect(client.locked).toBe(true);

    // Unlocked from the app (for Discord too): the lock event brings it here.
    lock.unlocked = true;
    native.emit({ event: "lock", data: { set: true } });
    await wait();
    expect(client.locked).toBe(false);
    (document.querySelector('[aria-label="Click to reveal"]') as HTMLButtonElement).click();
    await wait();
    expect(calls.at(-1)).toBe("control.reveal");
    expect(native.opened).toEqual(["unlock"]);
    stop();
  });

  it("Show opens the app's unlock prompt while locked instead of showing", async () => {
    document.body.innerHTML = `<section class="title_a upperContainer_b" aria-label="Channel header">
      <div class="toolbar_t1"><div class="iconWrapper_i"></div></div></section>`;
    const { native } = lockedNative({ set: true, unlocked: false });
    const client = new VeilClient(native);
    await wait();
    const asked: string[] = [];
    client.setGateActions({
      show: () => (asked.push("show"), true),
      hide: () => void asked.push("hide"),
      togglePrivateChannel: async () => true,
    });
    const stop = mountGateControl(client);
    client.setRuntime({ gate: { kind: "dm", shown: false, canShow: true } });
    await wait();
    const show = document.querySelector(".veil-gate button") as HTMLButtonElement;
    expect(show.title).toContain("locked");
    show.click();
    await wait();
    expect(asked).toEqual([]);
    expect(native.opened).toEqual(["unlock"]);
    stop();
  });

  it("older engines without a lock leave everything as it was", async () => {
    const native = fakeNative();
    native.connectionState = () => "connected";
    native.call = (async (method: string) => {
      if (method === "lock.status") throw { code: "unknown_method", message: "unknown method" };
      if (method === "config.get") return defaultConfig();
      return { ...idleStatus() };
    }) as never;
    const client = new VeilClient(native);
    await wait();
    expect(client.lock).toEqual({ set: false, unlocked: true });
    expect(client.locked).toBe(false);
  });
});

describe("keyboard and screen readers", () => {
  const tab = (shiftKey = false) =>
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Tab", shiftKey, bubbles: true, cancelable: true }));

  it("keeps Tab inside the go-live prompt and the confirms", async () => {
    for (const open of [() => showUnprotectedPrompt(["x"], true), () => showConfirm(loginLinkCopy(), true)]) {
      const p = open();
      await wait();
      const modal = document.querySelector('[role="alertdialog"]')!;
      expect(modal.getAttribute("aria-modal")).toBe("true");
      const [anyway, cancel] = [...modal.querySelectorAll("button")];
      expect(document.activeElement).toBe(cancel);
      tab();
      expect(document.activeElement).toBe(anyway);
      tab(true);
      expect(document.activeElement).toBe(cancel);
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
      await expect(p).resolves.toBe(false);
    }
  });

  it("makes the stream controls one tab stop with arrow keys, and doesn't read out every count", async () => {
    const native = fakeNative();
    native.connectionState = () => "connected";
    native.call = (async (method: string) => {
      if (method === "config.get") return defaultConfig();
      if (method === "status.get") return { ...idleStatus(), state: "live" };
      return {};
    }) as never;
    const client = new VeilClient(native);
    await wait();
    const stop = mountStreamControls(client);
    client.setRuntime({ live: true });
    await wait();
    const bar = document.querySelector('[role="toolbar"]') as HTMLElement;
    const buttons = [...bar.querySelectorAll("button")];
    expect(buttons.filter((b) => b.tabIndex === 0)).toHaveLength(1);
    for (const b of buttons) expect(b.getAttribute("aria-label")).toBeTruthy();
    buttons[0]!.focus();
    bar.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowRight", bubbles: true, cancelable: true }));
    expect(document.activeElement).toBe(buttons[1]);
    bar.dispatchEvent(new KeyboardEvent("keydown", { key: "End", bubbles: true, cancelable: true }));
    expect(document.activeElement?.getAttribute("aria-label")).toBe("Open Veil");
    await wait();
    expect((document.activeElement as HTMLButtonElement).tabIndex).toBe(0);
    // The badge isn't a live region (its number changes all the time); the state line is.
    expect(bar.querySelector(".veil-shield")?.getAttribute("role")).toBe("img");
    expect(bar.querySelector('[role="status"]')?.textContent).toBe("Veil: Protected");
    native.emit({ event: "status", data: { ...idleStatus(), state: "live", paused: true, hiddenCount: 9 } });
    await wait();
    expect(bar.querySelector('[role="status"]')?.textContent).toBe("Veil: Paused");
    stop();
  });

  it("reads notices once from one live region, and the settings tab is reachable with Tab", async () => {
    const client = new VeilClient(fakeNative());
    const stop = mountToasts(client);
    await wait();
    client.notices.emit({ level: "warn", code: "x", message: "Something to know." });
    await wait();
    const region = document.querySelector(".veil-toasts")!;
    expect(region.getAttribute("aria-live")).toBe("polite");
    const toast = region.querySelector(".veil-toast")!;
    expect(toast.getAttribute("role")).toBeNull();
    expect(toast.querySelector("button")?.getAttribute("aria-label")).toBe("Dismiss this Veil notice");
    stop();

    document.body.innerHTML = `<div role="tablist"><div role="tab" aria-selected="true" class="item_i1">My Account</div></div>`;
    const item = insertSettingsItem(document.querySelector('[role="tablist"]')!, () => {});
    expect(item.tabIndex).toBe(0);
  });
});

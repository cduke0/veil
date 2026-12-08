// The paste guard against a synthetic Discord message box and a fake engine.
// Every "secret" here is made up; the engine's answers are scripted.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { VeilNativeApi } from "@shared/bridge";
import { defaultConfig } from "@shared/config";
import { idleStatus } from "@shared/protocol";
import { VeilClient, type PasteWarning } from "../src/renderer/client";
import { chunks, messageBoxOf, MIN_CHECK_CHARS, PasteGuard, secretKinds, type PasteGuardDeps } from "../src/renderer/guards/paste";
import { Runtime } from "../src/renderer/runtime";
import { joinList, loginLinkCopy, pasteCopy, showConfirm } from "../src/renderer/ui/confirm";

const wait = (ms = 10) => new Promise((r) => setTimeout(r, ms));

/** Made-up "secrets": the engine's answers are scripted, nothing here is real. */
const SECRET = "Tr0ub4dor&3xFAKE";
const CLEAN = "see you at the meeting later";

/** A clipboard as a paste event carries it. */
function transfer(data: Record<string, string>, files = 0) {
  return {
    types: [...Object.keys(data), ...(files > 0 ? ["Files"] : [])],
    files: Array.from({ length: files }, () => ({})),
    getData: (t: string) => data[t] ?? "",
  };
}

function pasteEvent(data: Record<string, string>, files = 0): Event {
  const ev = new Event("paste", { bubbles: true, cancelable: true, composed: true });
  Object.defineProperty(ev, "clipboardData", { value: transfer(data, files) });
  return ev;
}

function textOf(ev: Event): string {
  return (ev as ClipboardEvent).clipboardData?.getData("text/plain") ?? "";
}

let box: HTMLElement;
let leaf: HTMLElement;
/** Pastes Discord's own handler received (it takes them, as Discord's editor does). */
let received: Event[];

beforeEach(() => {
  document.body.innerHTML = `
    <form>
      <div class="channelTextArea_a1b2c3 other_x">
        <div id="box" role="textbox" contenteditable="true" data-slate-editor="true"><span id="leaf">hi</span></div>
      </div>
    </form>
    <input id="search" />
    <div class="note_q1"><textarea id="note"></textarea></div>`;
  box = document.getElementById("box")!;
  leaf = document.getElementById("leaf")!;
  received = [];
  box.addEventListener("paste", (e) => {
    received.push(e);
    e.preventDefault();
  });
});

afterEach(() => {
  document.body.innerHTML = "";
});

interface Harness {
  guard: PasteGuard;
  checked: string[];
  asked: PasteWarning[];
  logs: string[];
  uninstall: () => void;
}

function harness(opts: Partial<PasteGuardDeps> & { answer?: boolean; found?: string[] } = {}): Harness {
  const checked: string[] = [];
  const asked: PasteWarning[] = [];
  const logs: string[] = [];
  const guard = new PasteGuard({
    enabled: () => true,
    connected: () => true,
    check: async (text) => {
      checked.push(text);
      return opts.found ?? [];
    },
    destination: () => "this channel",
    confirm: async (w) => {
      asked.push(w);
      return opts.answer ?? false;
    },
    log: {
      info: (m) => logs.push(m),
      warn: (m, e) => logs.push(`${m} ${String(e)}`),
    },
    ...opts,
  });
  const uninstall = guard.install(window);
  return { guard, checked, asked, logs, uninstall };
}

let current: Harness | null = null;
afterEach(() => {
  current?.uninstall();
  current = null;
});
const use = (h: Harness) => (current = h);

describe("the paste guard", () => {
  it("holds a paste into a message box, asks the engine, and lets a clean one in unchanged", async () => {
    const h = use(harness());
    const ev = pasteEvent({ "text/plain": CLEAN, "text/html": "<b>see you</b>" });
    leaf.dispatchEvent(ev);
    expect(ev.defaultPrevented).toBe(true);
    expect(received).toEqual([]); // Discord hasn't seen it yet
    await wait();
    expect(h.checked).toEqual([CLEAN]);
    expect(h.asked).toEqual([]);
    expect(received).toHaveLength(1);
    const replay = received[0] as ClipboardEvent;
    expect(replay).not.toBe(ev);
    expect(replay.target).toBe(leaf);
    expect(replay.clipboardData?.getData("text/plain")).toBe(CLEAN);
    expect(replay.clipboardData?.getData("text/html")).toBe("<b>see you</b>");
  });

  it("asks before a secret goes in: Cancel keeps it out", async () => {
    const h = use(harness({ found: ["api_key", "password", "email"], answer: false }));
    box.focus();
    leaf.dispatchEvent(pasteEvent({ "text/plain": `token ${SECRET}` }));
    await wait();
    expect(h.asked).toEqual([{ kinds: ["password", "api_key"], destination: "this channel" }]);
    expect(received).toEqual([]);
    expect(document.activeElement).toBe(box);
  });

  it("asks before a secret goes in: Paste anyway puts it in", async () => {
    const h = use(harness({ found: ["seed_phrase"], answer: true }));
    leaf.dispatchEvent(pasteEvent({ "text/plain": SECRET }));
    await wait();
    expect(h.asked).toHaveLength(1);
    expect(received.map(textOf)).toEqual([SECRET]);
  });

  it("fails open: an engine error, no answer in time, or a broken prompt lets the paste in", async () => {
    use(harness({ check: async () => Promise.reject({ code: "not_ready", message: "x" }) }));
    leaf.dispatchEvent(pasteEvent({ "text/plain": SECRET }));
    await wait();
    expect(received.map(textOf)).toEqual([SECRET]);
    current!.uninstall();

    received = [];
    use(harness({ check: () => new Promise(() => undefined), timeoutMs: 30 }));
    leaf.dispatchEvent(pasteEvent({ "text/plain": SECRET }));
    await wait(10);
    expect(received).toEqual([]);
    await wait(60);
    expect(received.map(textOf)).toEqual([SECRET]);
    current!.uninstall();

    received = [];
    use(harness({ found: ["password"], confirm: () => Promise.reject(new Error("ui")) }));
    leaf.dispatchEvent(pasteEvent({ "text/plain": SECRET }));
    await wait();
    expect(received.map(textOf)).toEqual([SECRET]);
  });

  it("leaves other pastes alone", async () => {
    const off = use(harness({ enabled: () => false }));
    const plain = (target: Element, data: Record<string, string>, files = 0) => {
      const ev = pasteEvent(data, files);
      target.dispatchEvent(ev);
      return ev;
    };
    expect(plain(leaf, { "text/plain": SECRET }).defaultPrevented).toBe(true); // Discord's handler took it
    expect(received).toHaveLength(1);
    expect(off.checked).toEqual([]);
    off.uninstall();

    const h = use(harness({ connected: () => false }));
    plain(leaf, { "text/plain": SECRET });
    h.uninstall();
    const h2 = use(harness());
    // Too short to be a secret, an upload, a search box, a note, nothing to read.
    plain(leaf, { "text/plain": "x".repeat(MIN_CHECK_CHARS - 1) });
    plain(leaf, { "text/plain": `   ${"y".repeat(MIN_CHECK_CHARS - 1)}  ` });
    plain(leaf, { "text/plain": SECRET }, 1);
    plain(document.getElementById("search")!, { "text/plain": SECRET });
    plain(document.getElementById("note")!, { "text/plain": SECRET });
    plain(leaf, {});
    await wait();
    expect(h.checked).toEqual([]);
    expect(h2.checked).toEqual([]);
    // Every paste into the box reached Discord straight away, untouched.
    expect(received).toHaveLength(6);

    // Another handler already took it: not Veil's business.
    const taken = pasteEvent({ "text/plain": SECRET });
    taken.preventDefault();
    leaf.dispatchEvent(taken);
    await wait();
    expect(h2.checked).toEqual([]);
  });

  it("replays a rich paste as the input event Discord's editor takes it from", async () => {
    document.body.innerHTML = `<div class="channelTextArea_z"><div id="rich" role="textbox" contenteditable="true" data-slate-editor="true"></div></div>`;
    const rich = document.getElementById("rich")!;
    const got: { type: string; data: string | undefined; fragment: string | undefined }[] = [];
    // Like Slate in Chromium: plain-text pastes from the paste event, everything else from beforeinput.
    rich.addEventListener("paste", (e) => {
      const dt = (e as ClipboardEvent).clipboardData!;
      if (dt.types.length === 1 && dt.types[0] === "text/plain") {
        got.push({ type: "paste", data: dt.getData("text/plain"), fragment: undefined });
        e.preventDefault();
      }
    });
    rich.addEventListener("beforeinput", (e) => {
      const ie = e as InputEvent;
      if (ie.inputType !== "insertFromPaste") return;
      got.push({ type: "beforeinput", data: ie.dataTransfer?.getData("text/plain"), fragment: ie.dataTransfer?.getData("application/x-slate-fragment") });
      e.preventDefault();
    });
    const exec = vi.fn(() => true);
    const original = document.execCommand;
    document.execCommand = exec as never;
    try {
      use(harness());
      rich.dispatchEvent(pasteEvent({ "text/plain": CLEAN, "text/html": "<b>x</b>", "application/x-slate-fragment": "FRAGMENT" }));
      await wait();
      rich.dispatchEvent(pasteEvent({ "text/plain": SECRET }));
      await wait();
      expect(got).toEqual([
        { type: "beforeinput", data: CLEAN, fragment: "FRAGMENT" },
        { type: "paste", data: SECRET, fragment: undefined },
      ]);
      expect(exec).not.toHaveBeenCalled();
    } finally {
      document.execCommand = original;
    }
  });

  it("types the text in when nobody takes the replayed paste", async () => {
    document.body.innerHTML = `<div class="channelTextArea_z"><div id="bare" role="textbox" contenteditable="true"></div></div>`;
    const bare = document.getElementById("bare")!;
    const exec = vi.fn(() => true);
    const original = document.execCommand;
    document.execCommand = exec as never;
    try {
      use(harness());
      bare.dispatchEvent(pasteEvent({ "text/plain": CLEAN }));
      await wait();
      expect(exec).toHaveBeenCalledWith("insertText", false, CLEAN);
    } finally {
      document.execCommand = original;
    }
  });

  it("checks long pastes in overlapping pieces and never logs what was pasted", async () => {
    const h = use(harness({ found: ["private_key"], answer: false }));
    const long = `${"a".repeat(200_000)}${SECRET}${"b".repeat(100_000)}`;
    const spies = (["log", "info", "warn", "error", "debug"] as const).map((k) => vi.spyOn(console, k));
    leaf.dispatchEvent(pasteEvent({ "text/plain": long }));
    await wait();
    expect(h.checked.length).toBe(3);
    expect(h.checked.join("")).toContain(SECRET);
    const logged = [...h.logs, ...spies.flatMap((s) => s.mock.calls.flat().map(String))].join("\n");
    expect(logged).not.toContain(SECRET);
    expect(logged).toContain("private_key");
    spies.forEach((s) => s.mockRestore());
  });
});

describe("typing while a paste is checked", () => {
  /** What reached Discord, in order: pastes, typed text and keys. */
  let order: string[];
  let exec: ReturnType<typeof vi.fn>;
  const original = document.execCommand;
  beforeEach(() => {
    order = [];
    box.addEventListener("paste", (e) => order.push(`paste:${textOf(e)}`));
    // Like Discord: Enter sends (and takes the key); other keys are left to the browser.
    box.addEventListener("keydown", (e) => {
      order.push(`key:${e.key}`);
      if (e.key === "Enter" && !e.shiftKey) e.preventDefault();
    });
    exec = vi.fn((cmd: string, _ui?: boolean, value?: string) => (order.push(`${cmd}:${value ?? ""}`), true));
    document.execCommand = exec as never;
  });
  afterEach(() => {
    document.execCommand = original;
  });

  const key = (target: Element, k: string, init: KeyboardEventInit = {}) => {
    const ev = new KeyboardEvent("keydown", { key: k, bubbles: true, cancelable: true, ...init });
    target.dispatchEvent(ev);
    return ev.defaultPrevented;
  };
  /** A check that answers when told to. */
  function slow(found: string[] = []) {
    let answer: () => void = () => undefined;
    const check = () => new Promise<string[]>((r) => (answer = () => r(found)));
    return { check, answer: () => answer() };
  }

  it("keys typed meanwhile go in after the paste, in order: Ctrl+V then Enter sends the paste", async () => {
    const s = slow();
    use(harness({ check: s.check }));
    leaf.dispatchEvent(pasteEvent({ "text/plain": CLEAN }));
    expect(key(leaf, "o")).toBe(true);
    expect(key(leaf, "k")).toBe(true);
    expect(key(leaf, "Enter")).toBe(true);
    expect(order).toEqual([]); // Discord saw nothing yet
    s.answer();
    await wait();
    expect(order).toEqual([`paste:${CLEAN}`, "insertText:ok", "key:Enter"]);
    // Released: typing goes straight through again.
    expect(key(leaf, "x")).toBe(false);
    expect(order.at(-1)).toBe("key:x");
  });

  it("after Paste anyway the held Enter sends; after Cancel it's dropped but typed text stays", async () => {
    const yes = slow(["api_key"]);
    use(harness({ check: yes.check, answer: true }));
    leaf.dispatchEvent(pasteEvent({ "text/plain": SECRET }));
    key(leaf, "Enter");
    yes.answer();
    await wait();
    expect(order).toEqual([`paste:${SECRET}`, "key:Enter"]);
    current!.uninstall();

    order.length = 0;
    const no = slow(["api_key"]);
    use(harness({ check: no.check, answer: false }));
    leaf.dispatchEvent(pasteEvent({ "text/plain": SECRET }));
    key(leaf, "h");
    key(leaf, "i");
    key(leaf, "Enter");
    no.answer();
    await wait();
    expect(order).toEqual(["insertText:hi"]);
  });

  it("holds keys only while the engine answers, only in a message box, and never shortcuts or an input method's keys", async () => {
    const s = slow(["password"]);
    let release: (v: boolean) => void = () => undefined;
    use(harness({ check: s.check, confirm: () => new Promise((r) => (release = r)) }));
    leaf.dispatchEvent(pasteEvent({ "text/plain": SECRET }));
    expect(key(leaf, "a", { ctrlKey: true })).toBe(false); // select all
    expect(key(leaf, "v", { ctrlKey: true })).toBe(false); // another paste: its own event waits instead
    expect(key(leaf, "ArrowLeft")).toBe(false);
    expect(key(leaf, "Escape")).toBe(false);
    expect(key(leaf, "a", { isComposing: true })).toBe(false);
    expect(key(document.getElementById("search")!, "a")).toBe(false);
    expect(key(leaf, "€", { ctrlKey: true, altKey: true })).toBe(true); // AltGr types
    s.answer();
    await wait();
    // The question is open: typing isn't held behind it.
    expect(key(leaf, "z")).toBe(false);
    release(false);
    await wait();
    expect(order.filter((o) => o.startsWith("insertText"))).toEqual(["insertText:€"]);
  });

  it("a paste made meanwhile waits behind the one being checked", async () => {
    const s = slow();
    use(harness({ check: s.check }));
    leaf.dispatchEvent(pasteEvent({ "text/plain": CLEAN }));
    const second = pasteEvent({ "text/plain": "hi" }); // too short to check, but it keeps its place
    leaf.dispatchEvent(second);
    expect(second.defaultPrevented).toBe(true);
    s.answer();
    await wait();
    expect(order).toEqual([`paste:${CLEAN}`, "paste:hi"]);
  });

  it("a key nobody takes does what the browser would", async () => {
    const s = slow();
    use(harness({ check: s.check }));
    leaf.dispatchEvent(pasteEvent({ "text/plain": CLEAN }));
    key(leaf, "Backspace");
    key(leaf, "Enter", { shiftKey: true });
    s.answer();
    await wait();
    expect(order).toEqual([`paste:${CLEAN}`, "key:Backspace", "delete:", "key:Enter", "insertLineBreak:"]);
  });

  it("Paste anyway puts the text at the caret it was pasted at, not where focus left it", async () => {
    box.innerHTML = "hello world";
    const text = box.firstChild!;
    const sel = document.getSelection()!;
    sel.collapse(text, 5);
    const outside = document.createElement("button");
    document.body.appendChild(outside);
    let caret: [Node | null, number] = [null, -1];
    box.addEventListener("paste", () => (caret = [sel.anchorNode, sel.anchorOffset]));
    use(
      harness({
        found: ["password"],
        confirm: async () => {
          // What a question does: focus moves away, and coming back puts the caret at the start.
          outside.focus();
          sel.collapse(box, 0);
          return true;
        },
      }),
    );
    box.dispatchEvent(pasteEvent({ "text/plain": SECRET }));
    await wait();
    expect(caret).toEqual([text, 5]);
  });
});

describe("paste guard helpers", () => {
  it("finds message boxes only", () => {
    document.body.innerHTML = `
      <div class="x channelTextArea_q"><textarea id="t"></textarea></div>
      <form><div id="old" data-slate-editor="true" contenteditable="true"><p id="p">a</p></div></form>
      <div id="loose" data-slate-editor="true" contenteditable="true"></div>
      <input id="i" />`;
    expect(messageBoxOf(document.getElementById("t"))?.id).toBe("t");
    expect(messageBoxOf(document.getElementById("p"))?.id).toBe("old");
    expect(messageBoxOf(document.getElementById("p")!.firstChild)?.id).toBe("old");
    expect(messageBoxOf(document.getElementById("loose"))).toBeNull();
    expect(messageBoxOf(document.getElementById("i"))).toBeNull();
    expect(messageBoxOf(null)).toBeNull();
    expect(messageBoxOf(window)).toBeNull();
  });

  it("splits long text into overlapping pieces without breaking characters", () => {
    expect(chunks("short")).toEqual(["short"]);
    const text = "abcdefghij".repeat(3);
    const parts = chunks(text, 10, 3, 8);
    expect(parts[0]).toBe("abcdefghij");
    expect(parts[1]!.startsWith("hij")).toBe(true);
    for (let i = 0; i < 26; i++) expect(parts.some((p) => p.includes(text.slice(i, i + 4)))).toBe(true);
    expect(chunks("x".repeat(100), 10, 2, 3)).toHaveLength(3);
    // An emoji (two UTF-16 units) across a boundary stays whole in a piece.
    const emoji = `${"a".repeat(9)}😀${"b".repeat(20)}`;
    const ep = chunks(emoji, 10, 2, 8);
    for (const p of ep) expect(() => encodeURIComponent(p)).not.toThrow();
    expect(ep.some((p) => p.includes("😀"))).toBe(true);
  });

  it("keeps the secret kinds in a fixed order", () => {
    expect(secretKinds(["seed_phrase", "email", "password", "password"])).toEqual(["password", "seed_phrase"]);
    expect(secretKinds([])).toEqual([]);
    // A value from the Veil app's secrets vault comes last.
    expect(secretKinds(["vault_secret", "api_key"])).toEqual(["api_key", "vault_secret"]);
  });

  it("checks pastes as short as the shortest vault value", () => {
    expect(MIN_CHECK_CHARS).toBe(6);
  });
});

describe("the confirm", () => {
  it("words the question from kinds and destination only", () => {
    expect(joinList(["a"])).toBe("a");
    expect(joinList(["a", "b", "c"])).toBe("a, b and c");
    const c = pasteCopy({ kinds: ["api_key"], destination: "this channel" });
    expect(c.title).toBe("Paste a key or token into this channel?");
    expect(c.confirmLabel).toBe("Paste anyway");
    expect(pasteCopy({ kinds: ["password", "seed_phrase"], destination: null }).title).toBe(
      "Paste a password and a seed phrase into this chat?",
    );
    expect(pasteCopy({ kinds: ["vault_secret"], destination: "#general" }).title).toBe(
      "Paste a secret from your vault into #general?",
    );
    expect(loginLinkCopy().confirmLabel).toBe("Open anyway");
  });

  it("Cancel is focused, Esc cancels, the confirm button resolves true", async () => {
    const first = showConfirm(pasteCopy({ kinds: ["password"], destination: "this DM" }), true);
    await wait(60);
    const dialog = document.querySelector('[role="alertdialog"]')!;
    expect(dialog.textContent).toContain("Paste a password into this DM?");
    expect(document.activeElement?.textContent).toBe("Cancel");
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
    expect(await first).toBe(false);
    expect(document.querySelector('[role="alertdialog"]')).toBeNull();

    const second = showConfirm(loginLinkCopy(), true);
    await wait(60);
    const yes = [...document.querySelectorAll("button")].find((b) => b.textContent === "Open anyway")!;
    yes.click();
    expect(await second).toBe(true);
  });

  it("counts as Cancel when something removes it from the page", async () => {
    const answer = showConfirm(pasteCopy({ kinds: ["password"], destination: null }), true);
    await wait(10);
    document.querySelector(".veil-prompt-root")!.remove();
    expect(await answer).toBe(false);
  });
});

describe("the paste guard in the runtime", () => {
  function native(categories: string[], engineCapabilities: string[] = ["paste_check"]) {
    const calls: { method: string; params: unknown }[] = [];
    const api: VeilNativeApi = {
      call: (async (method: string, params: unknown) => {
        calls.push({ method, params });
        if (method === "paste.check") return { categories };
        if (method === "config.get") return defaultConfig();
        if (method === "status.get") return idleStatus();
        return {};
      }) as never,
      notify: () => undefined,
      onEvent: () => () => undefined,
      onConnection: () => () => undefined,
      connectionState: () => "connected",
      hostInfo: async () => ({ hwnd: "1", pid: 1, discordVersion: "x", channel: "stable", modVersion: "x", coexistingMods: [], outputSourceId: null, engineCapabilities }),
      displayBounds: async () => null,
      openApp: async () => true,
    };
    return { api, calls };
  }

  it("asks the engine through paste.check and follows the switches", async () => {
    const { api, calls } = native(["password"]);
    const client = new VeilClient(api);
    await wait();
    const rt = new Runtime(client);
    await (rt as unknown as { refreshEngineCaps(): Promise<void> }).refreshEngineCaps();
    const asked: PasteWarning[] = [];
    client.setPastePrompt(async (w) => (asked.push(w), false));

    let ev = pasteEvent({ "text/plain": SECRET });
    rt.pasteGuard.onPaste(Object.defineProperty(ev, "target", { value: leaf }));
    await wait();
    expect(calls.filter((c) => c.method === "paste.check").map((c) => c.params)).toEqual([{ text: SECRET }]);
    expect(asked).toEqual([{ kinds: ["password"], destination: null }]);

    client.config.discord.pasteGuard = false;
    ev = pasteEvent({ "text/plain": SECRET });
    rt.pasteGuard.onPaste(Object.defineProperty(ev, "target", { value: leaf }));
    expect(ev.defaultPrevented).toBe(false);
    client.config.discord.pasteGuard = true;
    client.config.enabled = false;
    ev = pasteEvent({ "text/plain": SECRET });
    rt.pasteGuard.onPaste(Object.defineProperty(ev, "target", { value: leaf }));
    expect(ev.defaultPrevented).toBe(false);
  });

  it("names the kind of chat, never a channel's name", async () => {
    const { api } = native(["password"]);
    const client = new VeilClient(api);
    await wait();
    const rt = new Runtime(client);
    await (rt as unknown as { refreshEngineCaps(): Promise<void> }).refreshEngineCaps();
    const asked: PasteWarning[] = [];
    client.setPastePrompt(async (w) => (asked.push(w), false));
    const mods = (rt as unknown as { mods: Record<string, unknown> }).mods;
    let type = 0;
    mods.selectedChannel = { getChannelId: () => "500000000000000001" };
    mods.channels = { getChannel: () => ({ type, name: "mods-only-FAKE" }) };
    for (const t of [0, 11, 1, 3]) {
      type = t;
      rt.pasteGuard.onPaste(Object.defineProperty(pasteEvent({ "text/plain": SECRET }), "target", { value: leaf }));
      await wait();
    }
    expect(asked.map((w) => w.destination)).toEqual(["this channel", "this thread", "this DM", "this group DM"]);
    expect(JSON.stringify(asked)).not.toContain("mods-only");
  });

  it("an older engine without paste_check: pastes aren't held and paste.check is never sent", async () => {
    const { api, calls } = native(["password"], []);
    const client = new VeilClient(api);
    await wait();
    const rt = new Runtime(client);
    await (rt as unknown as { refreshEngineCaps(): Promise<void> }).refreshEngineCaps();
    const ev = pasteEvent({ "text/plain": SECRET });
    rt.pasteGuard.onPaste(Object.defineProperty(ev, "target", { value: leaf }));
    expect(ev.defaultPrevented).toBe(false);
    await wait();
    expect(calls.some((c) => c.method === "paste.check")).toBe(false);
  });
});

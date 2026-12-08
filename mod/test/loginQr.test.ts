// The QR login warning against a synthetic Discord-like DOM. Login links here
// are made up; nothing is opened.

import { afterEach, describe, expect, it } from "vitest";
import { CHECK_MS, isLoginLink, isLoginPage, LoginQrGuard, qrLoginOpen, type LoginQrDeps, type LoginWarning } from "../src/renderer/guards/loginQr";
import { loginNotice } from "../src/renderer/runtime";

const wait = (ms = 10) => new Promise((r) => setTimeout(r, ms));
const LINK = "https://discord.com/ra/FAKEfakeFAKEfake0123";

afterEach(() => {
  document.body.innerHTML = "";
  history.replaceState(null, "", "/");
});

function harness(opts: Partial<LoginQrDeps> & { answer?: boolean | "throw" } = {}) {
  const warned: LoginWarning[] = [];
  let asked = 0;
  const guard = new LoginQrGuard({
    enabled: () => true,
    live: () => true,
    warn: (w) => void warned.push(w),
    askOpenLink: async () => {
      asked++;
      if (opts.answer === "throw") throw new Error("ui");
      return opts.answer ?? false;
    },
    log: { info: () => undefined, warn: () => undefined },
    ...opts,
  });
  const uninstall = guard.install(window);
  return { guard, warned, asked: () => asked, uninstall };
}

describe("login links", () => {
  it("knows Discord's login links and nothing else", () => {
    for (const ok of [LINK, "http://discord.com/ra/abc", "//ptb.discord.com/ra/abc-1", "https://canary.discord.com/ra/x", "https://discordapp.com/ra/x", " https://www.discord.com/ra/x "]) {
      expect(isLoginLink(ok), ok).toBe(true);
    }
    for (const no of [
      "https://discord.com/invite/abc",
      "https://discord.com/channels/1/2",
      "https://discord.com/rab/x",
      "https://discord.com.evil.example/ra/x",
      "https://evil.example/discord.com/ra/x",
      "/ra/x",
      "",
      null,
      undefined,
    ]) {
      expect(isLoginLink(no), String(no)).toBe(false);
    }
    expect(isLoginPage("/ra/abc")).toBe(true);
    expect(isLoginPage("/channels/@me")).toBe(false);
    expect(isLoginPage("/ra/")).toBe(false);
  });

  it("holds a login link clicked while live: Cancel keeps it closed", async () => {
    document.body.innerHTML = `<a id="l" href="${LINK}"><span id="s">a link</span></a>`;
    const h = harness({ answer: false });
    let discordSaw = 0;
    document.getElementById("l")!.addEventListener("click", (e) => {
      discordSaw++;
      e.preventDefault();
    });
    const ev = new MouseEvent("click", { bubbles: true, cancelable: true });
    document.getElementById("s")!.dispatchEvent(ev);
    expect(ev.defaultPrevented).toBe(true);
    await wait();
    expect(h.asked()).toBe(1);
    expect(discordSaw).toBe(0);
    h.uninstall();
  });

  it("Open anyway lets the click through once; a broken prompt keeps it closed", async () => {
    document.body.innerHTML = `<a id="l" href="${LINK}">a link</a>`;
    const a = document.getElementById("l")!;
    let discordSaw = 0;
    a.addEventListener("click", (e) => {
      discordSaw++;
      e.preventDefault();
    });
    const h = harness({ answer: true });
    a.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    await wait();
    expect(discordSaw).toBe(1);
    h.uninstall();

    const broken = harness({ answer: "throw" });
    a.dispatchEvent(new MouseEvent("click", { bubbles: true, cancelable: true }));
    await wait();
    expect(broken.asked()).toBe(1);
    expect(discordSaw).toBe(1);
    broken.uninstall();
  });

  it("leaves links alone when not live, switched off, or not a login link; middle clicks are held too", async () => {
    document.body.innerHTML = `<a id="l" href="${LINK}">x</a><a id="other" href="https://discord.com/invite/abc">y</a>`;
    const click = (id: string, init: MouseEventInit = {}, type = "click") => {
      const ev = new MouseEvent(type, { bubbles: true, cancelable: true, ...init });
      document.getElementById(id)!.dispatchEvent(ev);
      return ev.defaultPrevented;
    };
    const notLive = harness({ live: () => false });
    expect(click("l")).toBe(false);
    notLive.uninstall();
    const off = harness({ enabled: () => false });
    expect(click("l")).toBe(false);
    off.uninstall();
    const h = harness();
    expect(click("other")).toBe(false);
    expect(click("l", { button: 2 }, "auxclick")).toBe(false);
    expect(click("l", { button: 1 }, "auxclick")).toBe(true);
    await wait();
    expect(h.asked()).toBe(1);
    h.uninstall();
  });
});

describe("Discord's QR login", () => {
  it("is found by its classes, not by any QR code", () => {
    document.body.innerHTML = `<div class="authBox_a1 x"><div class="qrCodeContainer_q1"><svg></svg></div></div>`;
    expect(qrLoginOpen(document)).toBe(true);
    document.body.innerHTML = `<div class="qrLogin_l1"></div>`;
    expect(qrLoginOpen(document)).toBe(true);
    // A QR code somewhere else (an authenticator setup, say) isn't the login.
    document.body.innerHTML = `<div class="modal_m"><div class="qrCode_q1"></div></div>`;
    expect(qrLoginOpen(document)).toBe(false);
  });

  it("warns once each time it appears while live, and stops when not live", async () => {
    const h = harness();
    document.body.innerHTML = `<div class="qrLogin_l1"></div>`;
    h.guard.setActive(true);
    expect(h.warned).toEqual(["qr_login"]);
    // Still open: no second warning.
    document.body.appendChild(document.createElement("div"));
    await wait(CHECK_MS + 50);
    expect(h.warned).toEqual(["qr_login"]);
    // Closed, then opened again.
    document.body.innerHTML = "<div></div>";
    await wait(CHECK_MS + 50);
    document.body.innerHTML = `<div class="authBox_a"><div class="qrCode_q"></div></div>`;
    await wait(CHECK_MS + 50);
    expect(h.warned).toEqual(["qr_login", "qr_login"]);
    // Not live: nothing more.
    h.guard.setActive(false);
    document.body.innerHTML = "<div></div>";
    await wait(10);
    document.body.innerHTML = `<div class="qrLogin_l1"></div>`;
    await wait(CHECK_MS + 50);
    expect(h.warned).toEqual(["qr_login", "qr_login"]);
    h.uninstall();
  });

  it("warns when Discord shows a login link's page, and not at all when switched off", async () => {
    history.replaceState(null, "", "/ra/FAKEfake");
    const h = harness();
    h.guard.setActive(true);
    expect(h.warned).toEqual(["login_page"]);
    h.uninstall();

    document.body.innerHTML = `<div class="qrLogin_l1"></div>`;
    const off = harness({ enabled: () => false });
    off.guard.setActive(true);
    expect(off.warned).toEqual([]);
    off.uninstall();
  });

  it("words its notices plainly", () => {
    expect(loginNotice("qr_login")).toMatchObject({ level: "warn", code: "mod_qr_login" });
    expect(loginNotice("login_page")).toMatchObject({ level: "warn", code: "mod_login_link" });
    expect(loginNotice("qr_login").message).toMatch(/QR code/);
  });
});

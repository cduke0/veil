import { describe, expect, it } from "vitest";
import { categoryEnabled, defaultConfig } from "@shared/config";
import {
  addEntries,
  addPrivateChannel,
  categoryNote,
  parseChannelInput,
  privateChannelTitle,
  removePrivateChannel,
  defaultHoldback,
  enabledCount,
  followsStrictness,
  groupState,
  linkHasPage,
  looksLikeLink,
  MAX_ENTRY_LEN,
  MAX_LINK_LEN,
  normalizeDomain,
  normalizeExe,
  normalizeLink,
  removeAppRule,
  removeEntry,
  setCategory,
  setGroup,
  splitEntries,
  splitLinks,
  upsertAppRule,
} from "@/store/configEdit";

describe("word lists", () => {
  it("splits pasted text on commas, semicolons and new lines", () => {
    expect(splitEntries(" Jordan, Riverside High;\n  Maple St ,, ")).toEqual(["Jordan", "Riverside High", "Maple St"]);
  });

  it("adds entries, keeping casing and skipping case-insensitive duplicates", () => {
    const r = addEntries(["Jordan"], "jordan, Riverside High");
    expect(r.list).toEqual(["Jordan", "Riverside High"]);
    expect(r.added).toEqual(["Riverside High"]);
    expect(r.note).toMatch(/already on the list/);
  });

  it("rejects entries over the engine's length limit", () => {
    const r = addEntries([], "x".repeat(MAX_ENTRY_LEN + 1));
    expect(r.added).toEqual([]);
    expect(r.note).toMatch(/under 200/);
  });

  it("stops at 500 entries", () => {
    const full = Array.from({ length: 500 }, (_, i) => `w${i}`);
    const r = addEntries(full, "one more");
    expect(r.list).toHaveLength(500);
    expect(r.note).toMatch(/limit/);
  });

  it("applies a normaliser (sites)", () => {
    const r = addEntries([], "https://www.MyBank.com/login, mybank.com", normalizeDomain);
    expect(r.list).toEqual(["mybank.com"]);
  });

  it("removes entries", () => {
    expect(removeEntry(["a", "b"], "a")).toEqual(["b"]);
  });
});

describe("normalisers", () => {
  it("normalises domains like veil-core", () => {
    expect(normalizeDomain("https://www.MyBank.com/login?x=1")).toBe("mybank.com");
    expect(normalizeDomain("user@netbank.com.au:443")).toBe("netbank.com.au");
    expect(normalizeDomain("  ")).toBe("");
  });

  it("normalises links like veil-core's normalize_link", () => {
    const cases: [string, string][] = [
      ["HTTPS://www.GitHub.example:443/Org/Repo/?tab=x#top", "github.example/Org/Repo?tab=x#top"],
      ["mail.example.com/mail/u/1/", "mail.example.com/mail/u/1"],
      ["  https://user:pw@docs.example.com/d/AbC123/edit  ", "docs.example.com/d/AbC123/edit"],
      ["view-source:https://example.com/x", "example.com/x"],
      ["//example.com/x", "example.com/x"],
      ["https://www.example.com/", "example.com"],
      ["example.com/?", "example.com"],
      ["example.com\\a\\b", "example.com/a/b"],
      ["exam\tple.com/a\nb", "example.com/ab"],
      ["[::1]:8080/admin", "[::1]/admin"],
      ["C:\\Users\\Someone\\Taxes.pdf", "C:/Users/Someone/Taxes.pdf"],
      ["file:///C:/Users/Someone/Taxes.pdf", "C:/Users/Someone/Taxes.pdf"],
      ["", ""],
      ["https://", ""],
    ];
    for (const [input, want] of cases) expect(normalizeLink(input), input).toBe(want);
  });

  it("adds links without splitting on commas, and points whole sites elsewhere", () => {
    expect(looksLikeLink("example.com/a")).toBe(true);
    expect(looksLikeLink("C:/Users/x")).toBe(true);
    expect(looksLikeLink("localhost/admin")).toBe(false);
    expect(looksLikeLink("not a link")).toBe(false);
    expect(linkHasPage("example.com")).toBe(false);
    expect(linkHasPage("example.com/a")).toBe(true);
    expect(linkHasPage("example.com#/a")).toBe(true);
    const r = addEntries([], "https://app.example/view?ids=1,2\nexample.com/b", normalizeLink, { maxLen: MAX_LINK_LEN, split: splitLinks });
    expect(r.added).toEqual(["app.example/view?ids=1,2", "example.com/b"]);
    const long = `example.com/${"a".repeat(500)}`;
    expect(addEntries([], long, normalizeLink, { maxLen: MAX_LINK_LEN, split: splitLinks }).added).toEqual([long]);
    expect(addEntries([], long, normalizeLink).added).toEqual([]);
  });

  it("normalises exe names from paths and bare names", () => {
    expect(normalizeExe("C:\\Program Files\\Spotify\\Spotify.exe")).toBe("spotify.exe");
    expect(normalizeExe("Bitwarden")).toBe("bitwarden.exe");
    expect(normalizeExe('"obs64.EXE"')).toBe("obs64.exe");
    expect(normalizeExe("")).toBe("");
    expect(normalizeExe("bad|name")).toBe("");
  });
});

describe("app rules", () => {
  it("adds, updates and removes rules", () => {
    let rules = upsertAppRule([], "Spotify", "always_hide");
    expect(rules).toEqual([{ exe: "spotify.exe", action: "always_hide" }]);
    rules = upsertAppRule(rules, "spotify.exe", "never_touch");
    expect(rules).toEqual([{ exe: "spotify.exe", action: "never_touch" }]);
    expect(upsertAppRule(rules, "  ", "always_hide")).toEqual(rules);
    expect(removeAppRule(rules, "spotify.exe")).toEqual([]);
  });
});

describe("categories", () => {
  it("turns categories off and back on (missing means on)", () => {
    const c = defaultConfig();
    setCategory(c, "email", false);
    expect(c.categories.email).toBe(false);
    setCategory(c, "email", true);
    expect("email" in c.categories).toBe(false);
    expect(categoryEnabled(c, "email")).toBe(true);
  });

  it("never switches off always-on categories", () => {
    const c = defaultConfig();
    setCategory(c, "manual", false);
    expect(c.categories.manual).toBeUndefined();
    setGroup(c, "whole_apps_and_sites", false);
    expect(groupState(c, "whole_apps_and_sites")).toBe("on");
  });

  it("reports group state", () => {
    const c = defaultConfig();
    expect(groupState(c, "money")).toBe("on");
    setCategory(c, "bank_account", false);
    expect(groupState(c, "money")).toBe("mixed");
    setGroup(c, "money", false);
    expect(groupState(c, "money")).toBe("off");
    // 42 switchable: the 5 money ones are off, ssh_public_key starts off, and
    // qr_code (all other QR codes) is off outside Paranoid; login_qr is on.
    expect(enabledCount(c)).toEqual({ on: 35, total: 42 });
  });

  it("stores only what differs from a category's default", () => {
    const c = defaultConfig();
    expect(categoryEnabled(c, "ssh_public_key")).toBe(false);
    setCategory(c, "ssh_public_key", true);
    expect(c.categories.ssh_public_key).toBe(true);
    expect(categoryEnabled(c, "ssh_public_key")).toBe(true);
    setCategory(c, "ssh_public_key", false);
    expect("ssh_public_key" in c.categories).toBe(false);
    expect(categoryEnabled(c, "ssh_public_key")).toBe(false);
    expect(groupState(c, "coding")).toBe("mixed");
    setGroup(c, "gaming", false);
    expect(c.categories).toMatchObject({ game_server: false, lobby_code: false });
    expect(groupState(c, "gaming")).toBe("off");
  });

  it("keeps all other QR codes off unless picked or under Paranoid", () => {
    const c = defaultConfig();
    expect(categoryEnabled(c, "login_qr")).toBe(true);
    expect(categoryEnabled(c, "qr_code")).toBe(false);
    c.strictness = "paranoid";
    expect(categoryEnabled(c, "qr_code")).toBe(true);
    c.strictness = "balanced";
    expect("qr_code" in c.categories).toBe(false);
    expect(followsStrictness("qr_code")).toBe(true);
    expect(followsStrictness("login_qr")).toBe(false);
  });

  it("keeps a QR switch the user flipped, whatever strictness comes later", () => {
    // Off and on again under Paranoid: on is now the user's choice.
    const c = defaultConfig();
    c.strictness = "paranoid";
    setCategory(c, "qr_code", false);
    setCategory(c, "qr_code", true);
    expect(c.categories.qr_code).toBe(true);
    c.strictness = "balanced";
    expect(categoryEnabled(c, "qr_code")).toBe(true);
    // Switched off, it stays off under Paranoid too.
    setCategory(c, "qr_code", false);
    c.strictness = "paranoid";
    expect(c.categories.qr_code).toBe(false);
    expect(categoryEnabled(c, "qr_code")).toBe(false);
    // Login QR codes have one default: matching it clears the key.
    setCategory(c, "login_qr", false);
    expect(c.categories.login_qr).toBe(false);
    setCategory(c, "login_qr", true);
    expect("login_qr" in c.categories).toBe(false);
  });

  it("turns all other QR codes on and off with the Logins and secrets group", () => {
    const c = defaultConfig();
    // Off outside Paranoid, so the group starts mixed.
    expect(groupState(c, "logins_and_secrets")).toBe("mixed");
    setGroup(c, "logins_and_secrets", true);
    expect(c.categories.qr_code).toBe(true);
    expect(groupState(c, "logins_and_secrets")).toBe("on");
    setGroup(c, "logins_and_secrets", false);
    expect(c.categories.qr_code).toBe(false);
    c.strictness = "paranoid";
    expect(groupState(c, "logins_and_secrets")).toBe("off");
  });

  it("says QR codes need text recognition when it's off", () => {
    const c = defaultConfig();
    expect(categoryNote(c, "login_qr")).toBeUndefined();
    c.scanning.ocr = false;
    expect(categoryNote(c, "login_qr")).toMatch(/Read text on screen/);
    expect(categoryNote(c, "qr_code")).toMatch(/Read text on screen/);
    expect(categoryNote(c, "email")).toBeUndefined();
  });

  it("knows each strictness level's holdback", () => {
    expect(defaultHoldback("relaxed")).toBe(50);
    expect(defaultHoldback("balanced")).toBe(100);
    expect(defaultHoldback("paranoid")).toBe(200);
  });
});

describe("private Discord channels", () => {
  const ID = "200000000000000001";

  it("reads a pasted channel link from any Discord client, or a bare id", () => {
    expect(parseChannelInput(ID)).toBe(ID);
    expect(parseChannelInput(` https://discord.com/channels/300000000000000001/${ID} `)).toBe(ID);
    expect(parseChannelInput(`https://canary.discord.com/channels/300000000000000001/${ID}/400000000000000001`)).toBe(ID);
    expect(parseChannelInput(`https://ptb.discordapp.com/channels/300000000000000001/${ID}`)).toBe(ID);
    expect(parseChannelInput(`discord.com/channels/300000000000000001/${ID}/`)).toBe(ID);
    expect(parseChannelInput(`https://discord.com/channels/@me/${ID}`)).toBeNull();
    expect(parseChannelInput(`https://example.com/channels/1/${ID}`)).toBeNull();
    expect(parseChannelInput("#mods")).toBeNull();
    expect(parseChannelInput("")).toBeNull();
  });

  it("adds by link with an optional name, refusing DMs, junk and duplicates", () => {
    let r = addPrivateChannel([], `https://discord.com/channels/300000000000000001/${ID}`, "  #mods (Test)  ");
    expect(r).toEqual({ list: [{ id: ID, name: "#mods (Test)" }], note: null });
    r = addPrivateChannel(r.list, ID, "again");
    expect(r.list).toHaveLength(1);
    expect(r.note).toMatch(/already on the list/);
    expect(addPrivateChannel([], `https://discord.com/channels/@me/${ID}`, "").note).toMatch(/That's a DM/);
    expect(addPrivateChannel([], "mods", "").note).toMatch(/Copy Link/);
    expect([...addPrivateChannel([], ID, "x".repeat(MAX_ENTRY_LEN + 9)).list[0]!.name]).toHaveLength(MAX_ENTRY_LEN);
  });

  it("removes and names entries", () => {
    const list = [
      { id: ID, name: "" },
      { id: "200000000000000002", name: "#staff" },
    ];
    expect(removePrivateChannel(list, ID)).toEqual([list[1]]);
    expect(privateChannelTitle(list[0]!)).toBe("Channel ending 0001");
    expect(privateChannelTitle(list[1]!)).toBe("#staff");
  });
});

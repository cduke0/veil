// The bundled changelog (app/src/changelog.json) and the What's new rules.
// CI runs this on every pull request, so a malformed entry never ships;
// scripts/check-version.ps1 separately fails when the manifest version has
// no entry (docs/releasing.md#changelog).

import { describe, expect, it } from "vitest";
import pkg from "../package.json";
import { PAGE_IDS, type PageId } from "@/engine/types";
import {
  CHANGELOG,
  compareVersions,
  isVersion,
  notesFor,
  releasesBetween,
  UNRELEASED,
  whatsNewAtStart,
  type Release,
} from "@/lib/changelog";

const appVersion = pkg.version;

const MAX_HIGHLIGHTS = 6;
const MAX_TITLE = 60;
const MAX_BODY = 300;

describe("the changelog", () => {
  it("lists versions newest first, each once, with 'unreleased' only at the top", () => {
    expect(CHANGELOG.length).toBeGreaterThan(0);
    const versions = CHANGELOG.map((r) => r.version);
    expect(new Set(versions).size).toBe(versions.length);
    versions.forEach((v, i) => {
      if (v === UNRELEASED) expect(i, "'unreleased' must be the first entry").toBe(0);
      else expect(isVersion(v), `${v} is SemVer like 0.2.0 or 0.2.0-beta.1`).toBe(true);
    });
    const released = versions.filter(isVersion);
    for (let i = 1; i < released.length; i++) {
      expect(compareVersions(released[i - 1]!, released[i]!), `${released[i - 1]} before ${released[i]}`).toBe(1);
    }
  });

  it("explains every version in a few short, plain highlights", () => {
    for (const r of CHANGELOG) {
      expect(r.highlights.length, r.version).toBeGreaterThan(0);
      expect(r.highlights.length, r.version).toBeLessThanOrEqual(MAX_HIGHLIGHTS);
      expect(Object.keys(r).sort(), r.version).toEqual(["highlights", "version"]);
      for (const h of r.highlights) {
        const where = `${r.version}: ${h.title}`;
        expect(Object.keys(h).every((k) => ["title", "body", "page"].includes(k)), where).toBe(true);
        expect(h.title.trim().length, where).toBeGreaterThan(0);
        expect(h.title.length, where).toBeLessThanOrEqual(MAX_TITLE);
        expect(h.body.trim().length, where).toBeGreaterThan(0);
        expect(h.body.length, where).toBeLessThanOrEqual(MAX_BODY);
        // Shown as plain text in the app and the release notes.
        expect(/[<>*_`#[\]]/.test(h.title + h.body), `${where}: plain text, no markup`).toBe(false);
        if (h.page !== undefined) expect(PAGE_IDS.includes(h.page), `${where}: ${h.page} is a page`).toBe(true);
      }
      expect(new Set(r.highlights.map((h) => h.title)).size, r.version).toBe(r.highlights.length);
    }
  });

  it("has the notes for this version", () => {
    expect(
      CHANGELOG.some((r) => r.version === appVersion),
      `app/src/changelog.json needs an entry for ${appVersion} (docs/releasing.md#changelog)`,
    ).toBe(true);
  });
});

describe("versions", () => {
  it("compare in SemVer order", () => {
    const ordered = ["0.1.0", "0.1.1", "0.2.0-alpha", "0.2.0-alpha.1", "0.2.0-alpha.beta", "0.2.0-beta.2", "0.2.0-beta.11", "0.2.0-rc.1", "0.2.0", "1.0.0", "10.0.0"];
    for (let i = 1; i < ordered.length; i++) {
      expect(compareVersions(ordered[i - 1]!, ordered[i]!), `${ordered[i - 1]} < ${ordered[i]}`).toBe(-1);
      expect(compareVersions(ordered[i]!, ordered[i - 1]!)).toBe(1);
    }
    expect(compareVersions("0.2.0", "0.2.0")).toBe(0);
    for (const bad of ["", "1", "1.2", "01.2.3", "1.2.3+build", "v1.2.3", UNRELEASED, "test"]) {
      expect(isVersion(bad), bad).toBe(false);
      expect(compareVersions(bad, "1.0.0"), bad).toBeNull();
    }
  });
});

describe("what's new", () => {
  const h = (title: string, page?: PageId) => ({ title, body: `${title}, explained.`, ...(page ? { page } : {}) });
  const log: Release[] = [
    { version: UNRELEASED, highlights: [h("Next")] },
    { version: "0.3.0", highlights: [h("Three", "general")] },
    { version: "0.2.1", highlights: [h("Two one")] },
    { version: "0.2.0", highlights: [h("Two")] },
    { version: "0.1.0", highlights: [h("One")] },
  ];
  const versions = (rs: Release[]) => rs.map((r) => r.version);

  it("shows the versions since the one last seen, newest first", () => {
    expect(versions(whatsNewAtStart(log, "0.2.0", "0.3.0"))).toEqual(["0.3.0", "0.2.1"]);
    expect(versions(whatsNewAtStart(log, "0.1.0", "0.2.0"))).toEqual(["0.2.0"]);
    // A version without notes of its own (a hotfix) shows nothing new.
    expect(versions(whatsNewAtStart(log, "0.3.0", "0.3.1"))).toEqual([]);
    // Never the unreleased notes.
    expect(versions(releasesBetween(log, "0.0.1", "9.0.0"))).not.toContain(UNRELEASED);
  });

  it("shows nothing on a first install, a restart, a downgrade or a dev build", () => {
    expect(whatsNewAtStart(log, null, "0.3.0")).toEqual([]);
    expect(whatsNewAtStart(log, "0.3.0", "0.3.0")).toEqual([]);
    expect(whatsNewAtStart(log, "0.3.0", "0.2.0")).toEqual([]);
    expect(whatsNewAtStart(log, "0.2.0", "0.0.0-test")).toEqual([]);
    expect(whatsNewAtStart(log, "junk", "0.3.0")).toEqual([]);
    expect(whatsNewAtStart(log, "0.2.0", "test")).toEqual([]);
  });

  it("opens this version's notes from General, or the newest released ones", () => {
    expect(notesFor(log, "0.2.0")?.version).toBe("0.2.0");
    expect(notesFor(log, "0.0.0-test")?.version).toBe("0.3.0");
    expect(notesFor([], "0.1.0")).toBeNull();
  });
});

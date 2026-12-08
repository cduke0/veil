// What's new: the changelog bundled with the app (app/src/changelog.json),
// shown once after Veil updates and from General any time. Nothing is
// fetched; the notes ship inside the build they describe. Every version needs
// an entry: scripts/check-version.ps1 fails without one (docs/releasing.md#changelog).

import data from "@/changelog.json";
import type { PageId } from "@/engine/types";

export interface Highlight {
  /** A few words: the feature's name. */
  title: string;
  /** One or two plain sentences: what it does for the user. */
  body: string;
  /** The page "Show me" opens. */
  page?: PageId;
}

export interface Release {
  /** SemVer, or "unreleased" for the next version's notes (first entry only). */
  version: string;
  highlights: Highlight[];
}

/** Notes for the next version, written as changes land; the bump names them. */
export const UNRELEASED = "unreleased";

/** Newest first. Checked by app/test/changelog.test.ts. */
export const CHANGELOG: readonly Release[] = (data as { releases: Release[] }).releases;

// SemVer 2.0 without build metadata, as releases are tagged (scripts/lib/versions.ps1).
const PART = "(?:0|[1-9]\\d*|\\d*[A-Za-z-][0-9A-Za-z-]*)";
const SEMVER = new RegExp(`^(0|[1-9]\\d*)\\.(0|[1-9]\\d*)\\.(0|[1-9]\\d*)(?:-(${PART}(?:\\.${PART})*))?$`);

interface Parsed {
  core: [number, number, number];
  pre: string[];
}

function parse(v: string): Parsed | null {
  const m = SEMVER.exec(v);
  if (!m) return null;
  return { core: [Number(m[1]), Number(m[2]), Number(m[3])], pre: m[4] ? m[4].split(".") : [] };
}

export function isVersion(v: string): boolean {
  return parse(v) !== null;
}

function comparePre(a: string[], b: string[]): number {
  // A release is newer than its prereleases.
  if (!a.length || !b.length) return b.length - a.length;
  for (let i = 0; i < Math.min(a.length, b.length); i++) {
    const x = a[i]!;
    const y = b[i]!;
    if (x === y) continue;
    const nx = /^\d+$/.test(x);
    const ny = /^\d+$/.test(y);
    if (nx && ny) return Number(x) - Number(y);
    if (nx !== ny) return nx ? -1 : 1;
    return x < y ? -1 : 1;
  }
  return a.length - b.length;
}

/** SemVer order: negative when a is older. Null when either isn't a version. */
export function compareVersions(a: string, b: string): number | null {
  const x = parse(a);
  const y = parse(b);
  if (!x || !y) return null;
  for (let i = 0; i < 3; i++) {
    const d = x.core[i]! - y.core[i]!;
    if (d) return Math.sign(d);
  }
  return Math.sign(comparePre(x.pre, y.pre));
}

/** Released entries newer than `after` and no newer than `upTo`, newest first. */
export function releasesBetween(log: readonly Release[], after: string, upTo: string): Release[] {
  return log.filter((r) => {
    const newer = compareVersions(r.version, after);
    const notAhead = compareVersions(r.version, upTo);
    return newer !== null && notAhead !== null && newer > 0 && notAhead <= 0;
  });
}

/**
 * What to show when this build starts, given the version the user last saw.
 * Nothing on a first install (nothing changed for them) or a downgrade.
 */
export function whatsNewAtStart(log: readonly Release[], lastSeen: string | null, current: string): Release[] {
  if (!lastSeen || !isVersion(current)) return [];
  const order = compareVersions(lastSeen, current);
  if (order === null || order >= 0) return [];
  return releasesBetween(log, lastSeen, current);
}

/** This version's notes, else the newest released ones (a dev build's version may have none). */
export function notesFor(log: readonly Release[], current: string): Release | null {
  const released = log.filter((r) => isVersion(r.version));
  return released.find((r) => r.version === current) ?? released[0] ?? null;
}

// The last version whose notes the user has had the chance to see. Only a
// version number, kept in the app's own WebView storage.
const SEEN_KEY = "veil.whatsNewSeen";

export function lastSeenVersion(): string | null {
  try {
    return localStorage.getItem(SEEN_KEY);
  } catch {
    return null;
  }
}

export function rememberSeen(version: string): void {
  if (!isVersion(version)) return;
  try {
    localStorage.setItem(SEEN_KEY, version);
  } catch {
    // fine: at worst the notes show again
  }
}

// General's "What's new" button and the mock menu open the dialog from anywhere.
const openers = new Set<() => void>();

export function showWhatsNew(): void {
  for (const open of openers) open();
}

export function onShowWhatsNew(open: () => void): () => void {
  openers.add(open);
  return () => {
    openers.delete(open);
  };
}

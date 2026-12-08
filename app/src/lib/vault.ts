// The Vault page's model and words. The engine (Rust) checks, stores, locks
// and matches every value; this keeps the page in step with it. A value
// typed here goes to the engine once and is never asked for again: the
// engine never sends one back, and the page drops it as soon as it's saved.

import {
  VAULT_MAX_CHARS,
  VAULT_MIN_CHARS,
  VAULT_WHOLE_WORD_BELOW,
  type Method,
  type Params,
  type Results,
  type VaultEntryInfo,
  type VaultLength,
  type VaultListing,
  type VaultMatching,
  type VaultStatus,
} from "@shared/protocol";
import { toEngineError } from "@/engine/types";

/** Characters as the engine counts them (Unicode scalar values). */
export function charCount(s: string): number {
  return [...s].length;
}

export interface PreparedValue {
  /** What would be sent: surrounding whitespace (a pasted line break) removed. */
  value: string;
  /** Why it can't be saved, or null. */
  error: string | null;
  /** Something to know before saving it, or null. */
  note: string | null;
}

/** The same checks the engine makes, so the form can say what's wrong before sending. */
export function prepareValue(raw: string): PreparedValue {
  const value = raw.trim();
  const n = charCount(value);
  if (n === 0) return { value, error: "Paste or type the value to hide.", note: null };
  if (n < VAULT_MIN_CHARS) {
    return { value, error: `Too short: Veil needs at least ${VAULT_MIN_CHARS} characters to hide it safely.`, note: null };
  }
  if (n > VAULT_MAX_CHARS) {
    return { value, error: `Too long: ${VAULT_MAX_CHARS.toLocaleString("en-US")} characters at most.`, note: null };
  }
  const note = n < VAULT_WHOLE_WORD_BELOW ? "Short values are only hidden where they stand alone, not inside longer words." : null;
  return { value, error: null, note };
}

export const LENGTH_COPY: Record<VaultLength, string> = {
  short: "6–11 characters",
  medium: "12–31 characters",
  long: "32 or more characters",
};

export const MATCHING_COPY: Record<VaultMatching, string> = {
  full: "Hidden even when misread or cut short",
  whole_word: "Short, so only hidden where it stands alone",
  exact_only: "Mostly symbols, so only hidden exactly as saved",
};

export const STATUS_COPY: Record<Exclude<VaultStatus, "ready">, { title: string; body: string }> = {
  locked: {
    title: "Your vault is locked to another account or PC",
    body: "Windows won't open it for this account on this PC (it was made somewhere else, or Windows was reinstalled), so its values aren't being hidden. Clear it to start a new one.",
  },
  damaged: {
    title: "Your vault file is damaged",
    body: "Veil can't read what's in it, so its values aren't being hidden. Clear it to start a new one.",
  },
  unavailable: {
    title: "Veil couldn't open your vault",
    body: "The vault file couldn't be read right now, so its values aren't being hidden. Try again, or clear it to start a new one.",
  },
};

/** The plain-English notes on how the vault keeps values. */
export const STORAGE_NOTES: readonly string[] = [
  "Stored only on this PC, in your Veil folder, never in your settings file. It's locked with Windows' own encryption for your Windows account and this PC: another account, another PC or a copy of the file can't open it.",
  "Veil never shows a saved value again, not even here. To change one, remove it and add it again.",
  "Values stay inside Veil's engine. They're never written to logs or crash reports and never sent anywhere.",
  "On stream, Veil hides them wherever they appear: as typed, misread by text recognition, or cut short in a narrow field.",
  "In Discord, the paste guard asks before you paste one into a chat.",
];

export function entryTitle(e: Pick<VaultEntryInfo, "label">): string {
  return e.label.trim() || "Untitled secret";
}

/** "Added today", "Added yesterday", "Added 3 Mar 2026". */
export function formatAdded(ms: number, now: number = Date.now()): string {
  const day = (t: number) => {
    const d = new Date(t);
    return new Date(d.getFullYear(), d.getMonth(), d.getDate()).getTime();
  };
  const days = Math.round((day(now) - day(ms)) / 86_400_000);
  if (days <= 0) return "Added today";
  if (days === 1) return "Added yesterday";
  const d = new Date(ms);
  return `Added ${d.getDate()} ${d.toLocaleString("en-GB", { month: "short" })} ${d.getFullYear()}`;
}

type Call = <M extends Method>(method: M, params: Params[M]) => Promise<Results[M]>;

export interface VaultState {
  listing: VaultListing | null;
  loading: boolean;
  /** Loading failed (engine offline or too old). */
  error: string | null;
  busy: boolean;
}

export type AddOutcome = { ok: true; entry: VaultEntryInfo } | { ok: false; error: string };

/** What the Vault page shows, and its calls. Works the same against the engine and the mock. */
export class VaultModel {
  state: VaultState = { listing: null, loading: true, error: null, busy: false };
  private listeners = new Set<() => void>();

  constructor(private readonly call: Call) {}

  subscribe = (cb: () => void): (() => void) => {
    this.listeners.add(cb);
    return () => this.listeners.delete(cb);
  };

  getState = (): VaultState => this.state;

  private set(patch: Partial<VaultState>): void {
    this.state = { ...this.state, ...patch };
    for (const cb of this.listeners) cb();
  }

  async refresh(): Promise<void> {
    try {
      const listing = await this.call("vault.list", {});
      this.set({ listing, loading: false, error: null });
    } catch (e) {
      this.set({ loading: false, error: toEngineError(e).message });
    }
  }

  /** Save a value. Nothing about the value is kept here, whatever happens. */
  async add(label: string, raw: string): Promise<AddOutcome> {
    const prepared = prepareValue(raw);
    if (prepared.error) return { ok: false, error: prepared.error };
    this.set({ busy: true });
    try {
      const entry = await this.call("vault.add", { label: label.trim(), value: prepared.value });
      await this.refresh();
      return { ok: true, entry };
    } catch (e) {
      return { ok: false, error: toEngineError(e).message };
    } finally {
      this.set({ busy: false });
    }
  }

  async remove(id: string): Promise<string | null> {
    return this.run(() => this.call("vault.remove", { id }));
  }

  async clear(): Promise<string | null> {
    return this.run(() => this.call("vault.clear", {}));
  }

  /** Run a change, then reload. Resolves to an error message, or null. */
  private async run(change: () => Promise<unknown>): Promise<string | null> {
    this.set({ busy: true });
    try {
      await change();
      await this.refresh();
      return null;
    } catch (e) {
      return toEngineError(e).message;
    } finally {
      this.set({ busy: false });
    }
  }
}

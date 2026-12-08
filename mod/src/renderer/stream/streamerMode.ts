// Auto Streamer Mode: turn it on when a stream starts (if the user wants
// that), and back off afterwards only if Veil was the one that turned it on.
//
// Muting Discord's sounds while live uses Streamer Mode's own "Disable
// Sounds" setting, which only takes effect while Streamer Mode is on, so
// muting turns Streamer Mode on for the stream too. Both are put back only if
// Veil changed them and the user hasn't changed them back already.
//
// Discord saves both settings. So what Veil changed is saved too (in the
// page's local storage): if Discord is reloaded, crashes or is closed while
// live, the next start puts them back instead of leaving Discord silent.

/** How often, and how far apart, the sound setting is looked at again when it can't be read yet. */
export const MUTE_RETRIES = 10;
export const MUTE_RETRY_MS = 100;
/** When the mute is checked to have taken effect. */
export const MUTE_VERIFY_MS = 500;

export interface StreamerModeDeps {
  /** Current Streamer Mode state, or null if the store wasn't found. */
  isEnabled(): boolean | null;
  /** Ask Discord to change it. Returns false if that wasn't possible. */
  setEnabled(on: boolean): boolean;
  /** config.stream.autoStreamerMode */
  wanted(): boolean;
  /**
   * Streamer Mode's own "Disable Sounds" setting (not whether it's in
   * effect right now), or null when it can't be read yet.
   */
  soundsDisabled?(): boolean | null;
  /** Ask Discord to change "Disable Sounds". Returns false if that wasn't possible. */
  setSoundsDisabled?(on: boolean): boolean;
  /** config.discord.muteSoundsLive (and Veil enabled) */
  muteWanted?(): boolean;
  /** The mute didn't take effect (once per stream). */
  muteFailed?(): void;
  later?(fn: () => void, ms: number): void;
  /** Where what Veil changed is kept across restarts. */
  saved?: SavedChanges;
}

/** What Veil changed and hasn't put back yet. */
export interface VeilChanges {
  streamerMode: boolean;
  sounds: boolean;
}

export interface SavedChanges {
  load(): VeilChanges | null;
  /** null: nothing to put back. */
  save(changes: VeilChanges | null): void;
}

export class StreamerModeController {
  private turnedOnByVeil = false;
  private mutedByVeil = false;
  private live = false;
  private resumed = false;

  constructor(private readonly deps: StreamerModeDeps) {}

  get veilTurnedItOn(): boolean {
    return this.turnedOnByVeil;
  }

  get veilMutedSounds(): boolean {
    return this.mutedByVeil;
  }

  onLive(): void {
    this.live = true;
    const mute = this.deps.muteWanted?.() === true;
    if (!this.turnedOnByVeil && (this.deps.wanted() || mute)) {
      // Already on (the user's choice) or unknown: leave it.
      if (this.deps.isEnabled() === false && this.deps.setEnabled(true)) {
        this.turnedOnByVeil = true;
        this.persist();
      }
    }
    if (mute) this.mute(MUTE_RETRIES);
  }

  onEnded(): void {
    this.live = false;
    this.putBack();
  }

  /**
   * At startup, once Streamer Mode can be read: what an earlier run changed
   * and never put back (Discord reloaded, crashed or closed while live) is put
   * back now, or at the end of the stream if one is already on.
   */
  resume(): void {
    if (this.resumed) return;
    this.resumed = true;
    let saved: VeilChanges | null = null;
    try {
      saved = this.deps.saved?.load() ?? null;
    } catch {
      saved = null;
    }
    if (!saved) return;
    this.turnedOnByVeil ||= saved.streamerMode === true;
    this.mutedByVeil ||= saved.sounds === true;
    if (!this.live) this.putBack();
  }

  /**
   * Undo what Veil changed, unless the user already changed it back. A
   * setting that can't be read is put back anyway: Veil set it, and Discord
   * would otherwise keep it. Sounds go first, while Streamer Mode is still on.
   * What can't be put back now stays saved for the next try.
   */
  private putBack(): void {
    if (this.mutedByVeil) {
      if (this.deps.soundsDisabled?.() === false || this.deps.setSoundsDisabled?.(false) === true) this.mutedByVeil = false;
    }
    if (this.turnedOnByVeil) {
      if (this.deps.isEnabled() === false || this.deps.setEnabled(false)) this.turnedOnByVeil = false;
    }
    this.persist();
  }

  private persist(): void {
    try {
      this.deps.saved?.save(this.turnedOnByVeil || this.mutedByVeil ? { streamerMode: this.turnedOnByVeil, sounds: this.mutedByVeil } : null);
    } catch {
      // not kept: put back at the end of this stream only
    }
  }

  private mute(tries: number): void {
    if (!this.live || this.mutedByVeil || !this.deps.setSoundsDisabled) return;
    const off = this.deps.soundsDisabled?.() ?? null;
    if (off === true) return; // the user already silenced them
    if (off === false) {
      if (this.deps.setSoundsDisabled(true)) {
        this.mutedByVeil = true;
        this.persist();
        this.deps.later?.(() => {
          if (this.live && this.mutedByVeil && this.deps.soundsDisabled?.() !== true) this.deps.muteFailed?.();
        }, MUTE_VERIFY_MS);
      } else {
        this.deps.muteFailed?.();
      }
      return;
    }
    // Not readable yet (Streamer Mode is still turning on): look again shortly.
    if (tries > 0 && this.deps.later) this.deps.later(() => this.mute(tries - 1), MUTE_RETRY_MS);
    else this.deps.muteFailed?.();
  }
}

/** The Flux action Discord's own Streamer Mode toggle dispatches. */
export function streamerModeAction(on: boolean): { type: string; key: string; value: boolean } {
  return { type: "STREAMER_MODE_UPDATE", key: "enabled", value: on };
}

/** The Flux action Discord's Streamer Mode "Disable Sounds" switch dispatches. */
export function disableSoundsAction(on: boolean): { type: string; key: string; value: boolean } {
  return { type: "STREAMER_MODE_UPDATE", key: "disableSounds", value: on };
}

/** The local storage key what Veil changed is saved under. */
export const SAVED_KEY = "veilStreamerModeChanges";

/** Saved changes in a Storage (the page's local storage). */
export function storageChanges(storage: () => Storage | null): SavedChanges {
  return {
    load() {
      const raw = storage()?.getItem(SAVED_KEY);
      if (!raw) return null;
      const v = JSON.parse(raw) as Partial<VeilChanges> | null;
      if (!v || typeof v !== "object") return null;
      return { streamerMode: v.streamerMode === true, sounds: v.sounds === true };
    },
    save(changes) {
      const s = storage();
      if (!s) return;
      if (changes) s.setItem(SAVED_KEY, JSON.stringify(changes));
      else s.removeItem(SAVED_KEY);
    },
  };
}

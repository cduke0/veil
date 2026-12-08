// Preload-chain helpers shared by the main process and the preload.
//
// When Veil takes over a window's preload it remembers the one it replaced in
// two places of its own: a map keyed by webContents id (main process) and a
// command-line switch in `webPreferences.additionalArguments`, which shows up
// in the renderer's `process.argv`. Never in another mod's variable (Vencord
// and BetterDiscord both use `process.env.DISCORD_PRELOAD`).

export const PREV_PRELOAD_SWITCH = "--veil-prev-preload=";

/** base64url without padding: survives Chromium's command-line quoting. */
function toBase64Url(text: string): string {
  const bytes = new TextEncoder().encode(text);
  let bin = "";
  for (const b of bytes) bin += String.fromCharCode(b);
  return btoa(bin).replace(/\+/g, "-").replace(/\//g, "_").replace(/=+$/, "");
}

function fromBase64Url(text: string): string | null {
  if (!/^[A-Za-z0-9_-]*$/.test(text)) return null;
  try {
    const bin = atob(text.replace(/-/g, "+").replace(/_/g, "/"));
    const bytes = Uint8Array.from(bin, (c) => c.charCodeAt(0));
    return new TextDecoder("utf-8", { fatal: true }).decode(bytes);
  } catch {
    return null;
  }
}

export function encodePrevPreloadArg(preloadPath: string): string {
  return PREV_PRELOAD_SWITCH + toBase64Url(preloadPath);
}

/** The previous preload recorded in argv, or null. The last switch wins. */
export function decodePrevPreloadArg(argv: readonly string[]): string | null {
  for (let i = argv.length - 1; i >= 0; i--) {
    const a = argv[i];
    if (a?.startsWith(PREV_PRELOAD_SWITCH)) {
      const decoded = fromBase64Url(a.slice(PREV_PRELOAD_SWITCH.length));
      return decoded ? decoded : null;
    }
  }
  return null;
}

/** Case-insensitive Windows path compare (also normalises slashes). */
export function samePath(a: string | null | undefined, b: string | null | undefined): boolean {
  if (!a || !b) return false;
  const norm = (p: string) => p.replace(/\//g, "\\").replace(/\\+$/, "").toLowerCase();
  return norm(a) === norm(b);
}

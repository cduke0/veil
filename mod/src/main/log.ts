// Main-process logging. Goes to Discord's stdout/console only (never a file,
// never the network). Only ever pass fixed messages, states, codes and counts:
// no paths (they contain the Windows user name), titles or message content.

function errText(e: unknown): string {
  if (e && typeof e === "object") {
    const code = (e as { code?: unknown }).code;
    const name = (e as { name?: unknown }).name;
    if (typeof code === "string") return code;
    if (typeof name === "string") return name;
  }
  return typeof e;
}

export const log = {
  info(msg: string): void {
    console.log(`[veil] ${msg}`);
  },
  warn(msg: string, e?: unknown): void {
    console.warn(`[veil] ${msg}${e === undefined ? "" : ` (${errText(e)})`}`);
  },
  error(msg: string, e?: unknown): void {
    console.error(`[veil] ${msg}${e === undefined ? "" : ` (${errText(e)})`}`);
  },
};

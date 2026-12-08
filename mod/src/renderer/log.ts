// Renderer logging (DevTools console only). Pass fixed messages, ids, states
// and counts. Never message content, user or channel names, or DOM text.

const TAG = "%c[veil]";
const STYLE = "color:#8b7cf6;font-weight:600";

function errText(e: unknown): string {
  if (e instanceof Error) return e.name;
  if (e && typeof e === "object" && typeof (e as { code?: unknown }).code === "string") return (e as { code: string }).code;
  return typeof e;
}

export const log = {
  info(msg: string): void {
    console.log(TAG, STYLE, msg);
  },
  warn(msg: string, e?: unknown): void {
    console.warn(TAG, STYLE, e === undefined ? msg : `${msg} (${errText(e)})`);
  },
  error(msg: string, e?: unknown): void {
    console.error(TAG, STYLE, e === undefined ? msg : `${msg} (${errText(e)})`);
  },
};

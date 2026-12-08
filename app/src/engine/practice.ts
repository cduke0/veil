import type { SourceList } from "@shared/protocol";
import type { VeilStore } from "@/store/store";
import type { HostApi } from "./types";

/** The `<title>` of public/practice-sheet.html, as browsers show it. */
export const PRACTICE_SHEET_TITLE = "Veil practice sheet";

/**
 * The monitor the practice sheet is on (by the centre of its browser
 * window), so practice scans the screen the user is looking at, not just the
 * primary monitor. Undefined if the sheet's window isn't listed yet.
 */
export function monitorShowingSheet(list: SourceList): string | undefined {
  const sheet = list.windows.find((w) => w.title.includes(PRACTICE_SHEET_TITLE));
  if (!sheet) return undefined;
  const cx = sheet.rect.x + sheet.rect.w / 2;
  const cy = sheet.rect.y + sheet.rect.h / 2;
  return list.monitors.find((m) => cx >= m.rect.x && cx < m.rect.x + m.rect.w && cy >= m.rect.y && cy < m.rect.y + m.rect.h)
    ?.sourceId;
}

const sleep = (ms: number) => new Promise((r) => setTimeout(r, ms));

/**
 * Open the practice sheet, wait briefly for its browser window, and start
 * practice on the monitor showing it (or the engine's default if it never
 * shows up). Resolves to whether practice started.
 */
export async function startPractice(store: VeilStore, host: HostApi, waitMs = 3000): Promise<boolean> {
  await host.openTestSheet().catch(() => {});
  let sourceId: string | undefined;
  for (let waited = 0; waited < waitMs && !sourceId; waited += 300) {
    await sleep(300);
    const list = await store.call("sources.list", {}).catch(() => null);
    if (list) sourceId = monitorShowingSheet(list);
  }
  const result = await store.run("practice.set", sourceId ? { enabled: true, sourceId } : { enabled: true }, "Couldn't start practice mode");
  return result !== null;
}

/**
 * Ask Windows to show a real notification with fake text, so the user can
 * watch Veil hide it. (A notification drawn inside the practice sheet would
 * only be page content.) Resolves to whether Windows accepted it.
 */
export async function sendTestNotification(store: VeilStore, host: HostApi): Promise<boolean> {
  try {
    await host.sendTestNotification();
    store.toast({
      level: "info",
      title: "Test notification sent",
      message: "It pops up on your main screen. Watch it get hidden in the viewer preview. If nothing appears, Do not disturb may be on.",
    });
    return true;
  } catch (e) {
    const message = typeof e === "object" && e !== null && "message" in e ? String((e as { message: unknown }).message) : undefined;
    store.toast({ level: "error", title: "Couldn't send a test notification", message });
    return false;
  }
}

import { describe, expect, it } from "vitest";
import { announce, onAnnounce, statusAnnouncement, type AnnounceSnapshot } from "@/lib/announce";

const snap = (kind: AnnounceSnapshot["kind"], offMs: number | null = null, title = "T", detail = "D"): AnnounceSnapshot => ({ kind, title, detail, offMs });

describe("status announcements", () => {
  it("say nothing at first, while starting or connecting, or when nothing changed", () => {
    expect(statusAnnouncement(null, snap("protecting"))).toBeNull();
    expect(statusAnnouncement(snap("idle"), snap("starting"))).toBeNull();
    expect(statusAnnouncement(snap("offline"), snap("connecting"))).toBeNull();
    expect(statusAnnouncement(snap("protecting"), snap("protecting"))).toBeNull();
  });

  it("interrupt for panic only, and say when it ends", () => {
    expect(statusAnnouncement(snap("protecting"), snap("panic", null, "Panic is on", "Viewers see a frozen frame."))).toEqual({
      text: "Panic is on. Viewers see a frozen frame.",
      assertive: true,
    });
    expect(statusAnnouncement(snap("panic"), snap("protecting", null, "Protecting"))).toEqual({ text: "Panic ended. Protecting.", assertive: false });
    expect(statusAnnouncement(snap("protecting"), snap("paused", null, "Paused", "Viewers see your pause screen."))?.assertive).toBe(false);
    expect(statusAnnouncement(snap("paused"), snap("protecting", null, "Protecting"))?.text).toBe("Resumed. Protecting.");
    expect(statusAnnouncement(snap("protecting"), snap("idle"))?.text).toBe("Stopped protecting.");
    expect(statusAnnouncement(snap("practice"), snap("idle"))?.text).toBe("Practice stopped.");
    expect(statusAnnouncement(snap("offline"), snap("idle"))).toBeNull();
  });

  it("follow the protection-off countdown sparingly", () => {
    const on = statusAnnouncement(snap("protecting"), snap("protection_off", 300_000));
    expect(on?.text).toContain("turns back on in 5 minutes");
    // Ticking: quiet.
    for (let ms = 299_000; ms > 61_000; ms -= 1000) {
      expect(statusAnnouncement(snap("protection_off", ms + 1000), snap("protection_off", ms))).toBeNull();
    }
    // A minute left: once.
    expect(statusAnnouncement(snap("protection_off", 61_000), snap("protection_off", 60_000))?.text).toBe("Protection turns back on in 1 minute.");
    expect(statusAnnouncement(snap("protection_off", 60_000), snap("protection_off", 59_000))).toBeNull();
    // Started over.
    expect(statusAnnouncement(snap("protection_off", 30_000), snap("protection_off", 900_000))?.text).toBe("Protection stays off for 15 minutes more.");
    expect(statusAnnouncement(snap("protection_off", 1000), snap("protecting"))?.text).toBe("Protection is back on.");
    expect(statusAnnouncement(snap("protecting"), snap("protection_off", 3_600_000))?.text).toContain("1 hour");
  });

  it("deliver announce() to listeners, skipping empty text", () => {
    const heard: [string, boolean][] = [];
    const off = onAnnounce((t, a) => heard.push([t, a]));
    announce("Copied");
    announce("  ");
    announce("Panic", { assertive: true });
    off();
    announce("after");
    expect(heard).toEqual([
      ["Copied", false],
      ["Panic", true],
    ]);
  });
});

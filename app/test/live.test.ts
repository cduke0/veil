import { describe, expect, it } from "vitest";
import { PAUSE_IMAGE_MAX_BYTES } from "@shared/protocol";
import { formatRemaining, minutesLabel, revealToast, spotlightDetail, spotlightToast } from "@/lib/live";
import { encodingPlan, fitWithin, pauseCardText } from "@/lib/pausePicture";

describe("live control words", () => {
  it("formats the time left, rounding up", () => {
    expect(formatRemaining(300_000)).toBe("5:00");
    expect(formatRemaining(299_001)).toBe("5:00");
    expect(formatRemaining(61_000)).toBe("1:01");
    expect(formatRemaining(1)).toBe("0:01");
    expect(formatRemaining(0)).toBe("0:00");
    expect(formatRemaining(-5)).toBe("0:00");
    expect(formatRemaining(7_200_000)).toBe("2:00:00");
    expect(formatRemaining(3_723_000)).toBe("1:02:03");
  });

  it("names durations", () => {
    expect(minutesLabel(1)).toBe("1 minute");
    expect(minutesLabel(15)).toBe("15 minutes");
    expect(minutesLabel(60)).toBe("1 hour");
    expect(minutesLabel(120)).toBe("2 hours");
  });

  it("says what the spotlight shows", () => {
    expect(spotlightDetail("window")).toMatch(/one window/);
    expect(spotlightDetail("area")).toMatch(/one area/);
    expect(spotlightDetail("window_gone")).toMatch(/covered/);
    expect(spotlightDetail(null)).toMatch(/cover the rest/);
    expect(spotlightToast(null).level).toBe("info");
    expect(spotlightToast("window_gone").level).toBe("warn");
    expect(spotlightToast("area").title).toBe("Spotlight on");
  });

  it("turns reveal outcomes into toasts by kind only", () => {
    expect(revealToast({ outcome: "revealed", category: "email" })).toMatchObject({
      level: "success",
      title: "Showing that email just this once",
    });
    expect(revealToast({ outcome: "not_allowed", category: "password" })?.level).toBe("warn");
    expect(revealToast({ outcome: "unsupported", category: "manual" })?.level).toBe("info");
    expect(revealToast({ outcome: "nothing" })?.title).toMatch(/Nothing hidden/);
    expect(revealToast({ outcome: "cancelled" })).toBeNull();
  });
});

describe("pause picture", () => {
  it("shrinks to fit and never grows", () => {
    expect(fitWithin(800, 600, 1920, 1080)).toEqual({ w: 800, h: 600 });
    expect(fitWithin(3840, 2160, 1920, 1080)).toEqual({ w: 1920, h: 1080 });
    expect(fitWithin(4000, 1000, 1920, 1080)).toEqual({ w: 1920, h: 480 });
    expect(fitWithin(1000, 4000, 1920, 1080)).toEqual({ w: 270, h: 1080 });
    expect(fitWithin(0, 0, 10, 10)).toEqual({ w: 1, h: 1 });
  });

  it("tries PNG first, then JPEG, then smaller", () => {
    const plan = encodingPlan(4000, 3000);
    expect(plan[0]).toEqual({ w: 1440, h: 1080, type: "image/png" });
    expect(plan[1]).toMatchObject({ w: 1440, h: 1080, type: "image/jpeg", quality: 0.92 });
    const last = plan.at(-1)!;
    expect(last.type).toBe("image/jpeg");
    expect(last.w).toBeLessThan(1440);
    // Every step fits the engine's limits.
    for (const step of plan) expect(step.w <= 1920 && step.h <= 1080).toBe(true);
    expect(PAUSE_IMAGE_MAX_BYTES).toBe(768_000);
  });

  it("says what the engine's card says", () => {
    expect(pauseCardText("  ", "", false)).toEqual({ title: "Be right back", detail: "" });
    expect(pauseCardText("", "", true)).toEqual({ title: "", detail: "" });
    expect(pauseCardText(" Back soon ", " snack ", true)).toEqual({ title: "Back soon", detail: "snack" });
    expect(pauseCardText("", "only a detail", false)).toEqual({ title: "", detail: "only a detail" });
  });
});

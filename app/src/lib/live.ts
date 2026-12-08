// Words and small helpers for the live controls: protection off, spotlight,
// click to reveal. No detection logic here (the engine decides everything).

import { CATEGORY_LABEL, type Category } from "@shared/config";
import type { RevealResult, SpotlightKind } from "@shared/protocol";
import type { Toast } from "@/store/store";

/** Durations offered for turning protection off, minutes. */
export const PROTECTION_OFF_CHOICES = [1, 5, 15, 30, 60] as const;

/** "4:05", or "1:02:03" past an hour. Rounds up: "0:01" until it's over. */
export function formatRemaining(ms: number): string {
  const total = Math.max(0, Math.ceil(ms / 1000));
  const h = Math.floor(total / 3600);
  const m = Math.floor((total % 3600) / 60);
  const s = total % 60;
  const ss = String(s).padStart(2, "0");
  return h > 0 ? `${h}:${String(m).padStart(2, "0")}:${ss}` : `${m}:${ss}`;
}

/** "5 minutes", "1 minute", "1 hour", "90 minutes". */
export function minutesLabel(minutes: number): string {
  if (minutes === 60) return "1 hour";
  if (minutes === 120) return "2 hours";
  return `${minutes} minute${minutes === 1 ? "" : "s"}`;
}

export function spotlightDetail(kind: SpotlightKind | null | undefined): string {
  switch (kind) {
    case "window":
      return "Only one window shows";
    case "area":
      return "Only one area shows";
    case "window_gone":
      return "Its window is gone: all covered";
    default:
      return "Show one window, cover the rest";
  }
}

function kindName(category: Category | null | undefined): string {
  return category ? CATEGORY_LABEL[category].toLowerCase() : "that";
}

/** What a finished click to reveal says. */
export function revealToast(r: RevealResult): Omit<Toast, "id"> | null {
  switch (r.outcome) {
    case "revealed":
      return {
        level: "success",
        title: `Showing that ${kindName(r.category)} just this once`,
        message: "It's covered again as soon as it changes or moves to another window.",
      };
    case "nothing":
      return { level: "info", title: "Nothing hidden there", message: "Click right on a cover to show it." };
    case "not_allowed":
      return {
        level: "warn",
        title: "That can't be shown",
        message: "Passwords, password managers, private windows and apps, sites or pages you always hide stay covered.",
      };
    case "unsupported":
      return {
        level: "info",
        title: "That cover can't be lifted",
        message: "Only things Veil read on screen can be shown. Whole windows, your own hides and the spotlight stay covered.",
      };
    case "cancelled":
      return null;
  }
}

/** What a finished spotlight pick says. */
export function spotlightToast(kind: SpotlightKind | null): Omit<Toast, "id"> {
  if (kind === "window") {
    return { level: "success", title: "Spotlight on", message: "Viewers only see that window. Everything else is covered." };
  }
  if (kind === "area") {
    return { level: "success", title: "Spotlight on", message: "Viewers only see that area. Everything else is covered." };
  }
  if (kind === "window_gone") {
    return { level: "warn", title: "Spotlight on, but its window is gone", message: "Everything is covered until it's back." };
  }
  return { level: "info", title: "Nothing spotlit", message: "The spotlight didn't change." };
}

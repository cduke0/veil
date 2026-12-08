// The On your screen page's live preview: a small fake screen (made-up details
// only) with Veil's overlay drawn over it. While it plays, a notification
// slides in and out and a "checking" area resolves into a hidden IP address,
// so entrance animations and the "not checked yet" look can be seen.

import { useEffect, useState } from "react";
import { EyeOff, Pause, Play } from "lucide-react";
import { cn } from "@/lib/cn";
import type { OverlayLook } from "@/lib/overlayStyle";
import { OverlayStage } from "./OverlayStage";

/** Scenario steps within one loop (ms). */
const LOOP_MS = 7000;
const TOAST_IN = 1200;
const CHECKED = 3000;
const TOAST_OUT = 5200;

interface Scene {
  toast: boolean;
  checked: boolean;
}

export function sceneAt(ms: number): Scene {
  const t = ((ms % LOOP_MS) + LOOP_MS) % LOOP_MS;
  return { toast: t >= TOAST_IN && t < TOAST_OUT, checked: t >= CHECKED };
}

/** Everything on screen at once (paused). */
const STILL: Scene = { toast: true, checked: true };

function useScene(playing: boolean): Scene {
  const [scene, setScene] = useState<Scene>(playing ? sceneAt(0) : STILL);
  useEffect(() => {
    if (!playing) {
      setScene(STILL);
      return;
    }
    const start = performance.now();
    setScene(sceneAt(0));
    const id = setInterval(() => {
      const next = sceneAt(performance.now() - start);
      setScene((s) => (s.toast === next.toast && s.checked === next.checked ? s : next));
    }, 100);
    return () => clearInterval(id);
  }, [playing]);
  return scene;
}

function TitleBar({ title, dark }: { title: string; dark?: boolean }) {
  return (
    <div className={cn("flex h-7 shrink-0 items-center gap-2 px-3 text-[11px]", dark ? "text-[#8a8b99]" : "border-b border-black/5 bg-white text-[#55576a]")}>
      <span className="truncate font-medium">{title}</span>
      <span className="ml-auto flex items-center gap-3 opacity-70" aria-hidden="true">
        <span className="h-px w-2 bg-current" />
        <span className="size-2 border border-current" />
        <span className="relative size-2">
          <span className="absolute left-1/2 top-0 h-2.5 w-px -translate-x-1/2 rotate-45 bg-current" />
          <span className="absolute left-1/2 top-0 h-2.5 w-px -translate-x-1/2 -rotate-45 bg-current" />
        </span>
      </span>
    </div>
  );
}

export function OverlayPreview({
  look,
  playing,
  onPlayingChange,
  off,
  className,
}: {
  look: OverlayLook;
  playing: boolean;
  onPlayingChange: (playing: boolean) => void;
  /** Highlights are switched off everywhere. */
  off?: boolean;
  className?: string;
}) {
  const scene = useScene(playing);
  const slide = !look.reduceMotion;
  return (
    <div className={cn("overflow-clip rounded-xl border border-line bg-solid shadow-card", className)}>
      <div className="flex items-center gap-2 border-b border-line px-3.5 py-2">
        <span className="text-sm font-semibold text-fg">Preview</span>
        <span className="text-xs text-fg-3">Your screen, with made-up details. Only you see highlights.</span>
        <button
          type="button"
          onClick={() => onPlayingChange(!playing)}
          aria-pressed={playing}
          className="ml-auto inline-flex h-7 items-center gap-1.5 rounded-md px-2.5 text-xs font-medium text-fg-2 transition-colors hover:bg-surface-2 hover:text-fg [&_svg]:size-3.5"
        >
          {playing ? <Pause aria-hidden="true" /> : <Play aria-hidden="true" />}
          {playing ? "Pause" : "Play"}
        </button>
      </div>
      <div
        role="img"
        aria-label={
          off
            ? "Preview: highlights are off."
            : "Preview of your highlights over a sample screen: an email, a phone number, a card number, a key in a terminal, an area still being checked and a notification."
        }
        className="relative"
      >
        <OverlayStage look={look} live={playing} className={cn("h-[288px] select-none", off && "[&>canvas]:opacity-0")}>
          <div aria-hidden="true" className="absolute inset-0 bg-[linear-gradient(160deg,#27354f_0%,#344a6c_55%,#40597f_100%)]">
            {/* Settings window */}
            <div className="absolute left-4 top-4 flex h-[176px] w-[46%] flex-col overflow-clip rounded-lg bg-[#f6f6f9] shadow-[0_8px_24px_rgb(0_0_0/0.35)]">
              <TitleBar title="Account settings" />
              <dl className="space-y-3 px-4 pt-3.5 text-[13px] leading-[18px] text-[#1b1b22]">
                <div className="flex items-center gap-3">
                  <dt className="w-14 text-[#55576a]">Email</dt>
                  <dd>
                    <span data-hide="email">alex.example@example.com</span>
                  </dd>
                </div>
                <div className="flex items-center gap-3">
                  <dt className="w-14 text-[#55576a]">Phone</dt>
                  <dd>
                    <span data-hide="phone">+1 (555) 010-4477</span>
                  </dd>
                </div>
                <div className="flex items-center gap-3">
                  <dt className="w-14 text-[#55576a]">Card</dt>
                  <dd>
                    <span data-hide="payment_card">4242 4242 4242 4242</span>
                  </dd>
                </div>
                <div className="flex items-center gap-3 text-[#8a8c9c]">
                  <dt className="w-14">Plan</dt>
                  <dd>Member since 2021</dd>
                </div>
              </dl>
            </div>
            {/* Terminal */}
            <div className="absolute right-4 top-4 flex h-[176px] w-[calc(54%-48px)] flex-col overflow-clip rounded-lg bg-[#16161b] shadow-[0_8px_24px_rgb(0_0_0/0.35)]">
              <TitleBar title="Terminal" dark />
              <div className="space-y-[3px] px-3.5 pt-1.5 font-mono text-[12px] leading-[17px] text-[#ededf2]">
                <div>$ cat .env</div>
                <div>
                  <span data-hide="api_key">DEMO_TOKEN=veil-demo-not-a-secret</span>
                </div>
                <div>$ ip addr</div>
                <div className="-mx-1.5 px-1.5 py-0.5" data-hide={scene.checked ? undefined : "unverified"}>
                  <span data-hide={scene.checked ? "ip_address" : undefined}>inet 203.0.113.42/24</span>
                </div>
                <div>$ npm run build</div>
                <div className="-mx-1.5 h-[22px] px-1.5 text-[#8a8b99]" data-hide="unverified">
                  building…
                </div>
              </div>
            </div>
            {/* Taskbar */}
            <div className="absolute inset-x-0 bottom-0 flex h-8 items-center justify-center gap-2 bg-[#141a26]/80">
              {["#5d50ea", "#2b88d8", "#e8a33d", "#3a3f4b"].map((c) => (
                <span key={c} className="size-4 rounded-[4px]" style={{ backgroundColor: c }} />
              ))}
            </div>
            {/* Notification */}
            <div
              data-hide={scene.toast ? "system_notification" : undefined}
              className={cn(
                "absolute bottom-10 right-4 w-[236px] rounded-lg bg-[#24242b] px-3.5 py-2.5 text-[12px] shadow-[0_10px_30px_rgb(0_0_0/0.45)] transition-[transform,opacity] duration-[420ms] ease-[cubic-bezier(0.16,1,0.3,1)]",
                scene.toast ? "translate-x-0 opacity-100" : cn("opacity-0", slide && "translate-x-[110%]"),
              )}
            >
              <div className="font-semibold text-[#ededf2]">New message</div>
              <div className="mt-0.5 truncate text-[#a8a9b8]">Sam: are you streaming tonight?</div>
            </div>
          </div>
        </OverlayStage>
        {off && (
          <div className="pointer-events-none absolute inset-0 grid place-items-center">
            <span className="inline-flex items-center gap-2 rounded-full bg-black/70 px-3.5 py-1.5 text-sm font-medium text-white">
              <EyeOff className="size-4" aria-hidden="true" />
              Highlights are off. Viewers are still protected.
            </span>
          </div>
        )}
      </div>
    </div>
  );
}

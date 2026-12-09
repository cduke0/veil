# Architecture

## Processes

Veil is app-first. `veil-engine.exe` does all the protecting. `Veil.exe` (the desktop app) is the main UI. The Discord mod is an optional integration. The app and the mod are both just clients of the engine's IPC pipe.

```
┌──────────── Veil.exe (Tauri) ────────────┐
│ React UI (WebView2): onboarding, dashboard│
│ live controls, preview, rules, hotkeys,   │
│ integrations · tray · single instance     │
│ Rust backend: pipe client, veil-inject    │──── named pipe ────┐
│ updater (the only network code)           │                    │
│ window excluded from capture              │                    │
└───────────────────────────────────────────┘                    │
```

```
┌──────────────────────── Discord.exe (Electron) ────────────────────────┐
│ main process                                                           │
│   discord_desktop_core/index.js ──try{require(Veil main.js)}──┐        │
│   Veil main.js: patches BrowserWindow (chains preloads),       │        │
│   spawns/connects veil-engine, relays IPC                      │        │
│ renderer (Discord page)                                        │        │
│   Veil preload ──► window.VeilNative ──► renderer.js           │        │
│   runtime: Flux hooks, Go Live source swap, Streamer Mode,     │        │
│            DOM regions (DMs, invites, account, toasts)          │        │
│   ui: Veil badge, stream buttons, settings tab, setup          │        │
└───────────────────────────────┬────────────────────────────────┘        │
                                │ named pipe, NDJSON, token auth          │
┌───────────────────────────────▼─────────── veil-engine.exe ────────────┐
│ IPC server · config store · session state machine · hotkeys · watchdog │
│ orchestrator:                                                          │
│   veil-sense ──SenseUpdate──► veil_core::Policy ──RegionSnapshot──┐     │
│        ▲ AnalysisFrame (changed pixels)                          ▼     │
│   veil-capture: WGC capture ► holdback ring ► GPU compositor ► OUTPUT  │
│                                                         WINDOW ◄───────┼── Discord captures this
│   preview window + highlight overlay (excluded from capture)          │
│ --background: watches Discord installs, re-injects after updates      │
└────────────────────────────────────────────────────────────────────────┘
```

Discord's Go Live capture runs natively inside Discord's voice engine, not in JavaScript, so Veil can't edit frames inside Discord. Instead the mod **swaps the source id** Discord is about to capture (`screen:N:0` / `window:HWND:0`) for the id of Veil's output window. Discord then captures, encodes, previews and clips only protected frames. Thumbnails and Clips are covered automatically for the same reason.

## Fail-safe model

| Failure | What viewers see | Mechanism |
|---|---|---|
| Engine crashes | stream freezes or ends (the output window is gone) | Discord was never capturing the real source |
| Engine pipeline stalls | last safe frame, then black after about 1 s (fixed, not configurable) | output window only shows composited frames; capture's supervisor paints black and restarts the compose thread |
| Sensing (OCR/UIA) stalls | unverified areas stay covered; after a timeout, the whole frame | pending tiles + sense heartbeat in the watchdog |
| Mod hook missing after a Discord update | Go Live shows "Veil can't protect this stream" (cancel / go live anyway) | renderer self-test before every Go Live |
| Engine not running at Go Live | mod starts it; until `session.prepare` succeeds, it blocks with the same prompt | main.js spawns the engine on demand |
| Source swap didn't happen, or can't be confirmed | mod stops the stream | post-start verification in the runtime (2.5-12 s after Go Live) |
| Discord asks for a raw source while Veil is on | the capture is dropped rather than allowed | guard on the media engine's source setters |
| Engine thread or component panics | black until the session restarts | `catch_unwind` around policy and component threads, engine fail-closed |

`stream.failClosed = false` (opt-out) keeps streaming the last composited state instead of going black, but **never** switches to the raw source.

## Coordinate spaces

- **Desktop physical pixels**: everything in veil-core, veil-sense, the policy and IPC `Rect`s. The engine is per-monitor DPI aware v2.
- **Source-local pixels**: only inside veil-capture: desktop rect minus the captured source's origin (monitor rect, or the window's DWM extended frame bounds).
- **CSS pixels**: only in `discord.regions` from the mod: client-area-relative `getBoundingClientRect()` values plus `devicePixelRatio`. The engine maps them with the Discord window's client origin (`ClientToScreen`).

## Temporal model ("when in doubt, hide")

Frames get increasing `FrameId`s. The compositor outputs frame *F* only after the stream delay, so checks for *F* usually finish before viewers see it. The delay is `holdbackMs`, or with `stream.adaptiveDelay` (on by default) anything from `holdbackMs` to `maxDelayMs`: it grows while checks take longer and eases back once they're quick, so a busy PC gets more time instead of letting unchecked frames out ([capture.md](capture.md#adaptive-delay)).

**Tiles.** Capture splits each frame into tiles (e.g. 64×64) and keeps, per tile, the frames where it changed and the frames whose content was **checked** (`Pipeline::mark_verified`, called when OCR finishes for those rects). A change starts an *epoch* of frames with identical content. A tile is **verified** for frame *F* only if a check landed in *F*'s own epoch; otherwise it is **unverified**. A check of a later frame never vouches for content that had already changed by then (text that scrolled past, a one-frame flash), and forgotten history counts as unverified. Details: [capture.md](capture.md).

**Pending areas.** The policy decides where unverified tiles must be covered (`RegionSnapshot::pending_areas`), based on strictness:

| Strictness | Pending areas | Confidence threshold |
|---|---|---|
| Relaxed | unverified popups and toasts | 0.85 |
| Balanced (default) | unverified new windows, popups, toasts, terminals and code editors | 0.60 |
| Paranoid | the entire shared area | 0.35 |

When composing frame *F*, a tile is covered (category `Unverified`) if it's unverified at *F* **and** inside a pending area.

**Region snapshots.** Each `RegionSnapshot` is stamped with the frame its content came from (OCR results use the analyzed frame; live sources such as UIA password fields and app text, the window list and Discord DOM use the newest captured frame at arrival). "Newest captured frame" (`Pipeline::latest_frame_id`) is the newest frame whose change detection and motion estimation are done, a frame or two behind capture, so the motion log always reaches every stamp. When composing frame *F*, cover the union of:
1. the newest snapshot with `frame ≤ F`, and
2. every snapshot with `frame > F` that has already arrived.

This keeps the result correct for unchanged tiles and over-covers for at most one holdback window when something disappears. Over-covering is allowed. Under-covering is not.

**Motion.** Scrolling changes almost every tile but moves content rigidly. Next to the tile diff, the GPU hashes every 64-pixel row and column segment of each frame; the capture thread matches them against the previous frame to find a vertical or horizontal shift and the exact areas that moved by it, pixel-proven (a hash match per row, anchored by a sequence of rows that occurs only once nearby, so repeated content never "moves" to the wrong copy; the mouse cursor, drawn into frames, is bridged but never proves anything). A frame without a proven move is treated as before. A proven move between frames *P* and *F* (a *step*) is used three ways:
- **Covers follow content.** A snapshot stamped *s* covers frame *F* at its regions carried through the steps between *s* and *F* (forwards or backwards). Parts of a region inside the moved area move with it; the rest stays, unless its place provably shows other moved content; where the rest changed it is also covered where the move would have put it; pixels that are what they were keep their cover whatever the move says (a line that appears again further down is a copy). When nothing a region showed is where it was (it all changed or is flat colour), only the pixels that changed and aren't moved content stay covered until they are read: something that disappears from over a scrolling page leaves no cover on the blank page. OCR regions move; UIA regions (password fields and app text) and Discord DOM regions cover both where they were reported and where the content went; window and manual regions never move. Without a complete chain of steps, regions stay put (the behaviour without motion).
- **Checks follow content.** A tile of *F* that is an exact copy of content verified in *P* is verified in *F* too, now or when *P*'s check arrives later. Newly revealed content (the strip a scroll uncovers) and anything bridged under the cursor are never verified this way, so Paranoid only blanks the new strip while a checked page scrolls. Exact copies of checked content aren't read again (only the new strip is); the periodic refresh re-reads everything anyway.
- **The engine keeps its OCR candidates on the content.** It reads the capture's motion log (`Pipeline::motion_span`) and carries every stored OCR candidate to the stamp of the snapshot it builds, and a late OCR result (with its analyzed rects) from its frame to where that content is now. So a snapshot's regions are where their content is *at its stamp*, which is what the compositor assumes when it carries them on.

**How often things are read.** Everything that changes is read, and what is covered until checked (the pending areas above) is always read at once. Three things are read less often than "every frame", because reading them every frame finds nothing new:
- *The mouse pointer.* A change that is provably only the pointer moving (outside pending areas) is not a content change; the area is read again by the refresh once the pointer has left.
- *Moving pictures.* A tile that changes frame after frame with no scroll behind it (video, a game, an animation) and lies outside every pending area is read once per `performance.motionCheckMs` (default 500 ms) while it keeps moving, and at once when it holds still. Text that appears inside a picture that keeps moving is therefore covered at most about one interval plus one read later; `motionCheckMs = 0` reads every change. Under Paranoid the whole shared area is pending, so nothing is paced.
- *Unchanged content.* The periodic refresh re-reads what changed (or was under the pointer) since its last read, everything every 30 s, and everything when the config changes.
- *Games and videos, by the user's choice* (`game.mode`, `game.skipMovingPictures`, both off by default). Game mode reads the focused game's moving picture every 2 s instead of every `motionCheckMs`; skip doesn't read playing video or the game picture while it keeps moving. Either applies only to tiles whose pixels prove a picture (nearly every pixel keeps changing, no scroll behind it), wholly inside the game's or video window's visible part (nothing drawn over it), outside pending areas and covers, and never under Paranoid. Text that comes to rest on a moving picture (chat, subtitles, a killfeed) is read about four frames after it appears either way: the diff shader tracks what holds still on the picture (fresh still detail). Text that moves with the picture is part of it, so it is covered later (game mode) or not while the picture moves (skip). Details: [capture.md](capture.md#analysis-frames).

`performance.maxFps` limits how many frames are captured at all; every frame that is captured goes through the same rules. Details: [capture.md](capture.md#analysis-frames).

**Deadline.** If a frame reaches the end of its delay while sensing is behind, it goes out with whatever is unverified covered by the rules above. The watchdog tracks the sense heartbeat; if it stalls for longer than `senseStallMs` (Balanced 1 s, Paranoid 300 ms), the whole frame is treated as pending.

## Windows Veil owns

| Window | Captured by Discord? | Excluded from Veil's own capture | Notes |
|---|---|---|---|
| Output window | yes (it *is* the stream) | n/a (never on a captured monitor) | positioned off-screen, `WS_EX_TOOLWINDOW`, sized to the source, title "Veil — Protected Stream" |
| Viewer preview | no | `WDA_EXCLUDEFROMCAPTURE` | small, movable, topmost optional |
| Highlight overlay | no | `WDA_EXCLUDEFROMCAPTURE` | per monitor, click-through except in pick mode; draws nothing where a Veil window is what the user sees |
| Heads-up note | no | `WDA_EXCLUDEFROMCAPTURE` (never shown if that fails) | small card near the bottom of a monitor, click-through, topmost, never activated; a few seconds per note |
| Veil app window (`Veil.exe`) | no | `WDA_EXCLUDEFROMCAPTURE` | the engine also ignores every window owned by a Veil process, which is why the practice sheet opens in the browser |

## Component responsibilities

- **veil-core**: pure logic. Config, categories, detectors, app/site knowledge, policy, CPU reference compositor.
- **veil-capture** ([capture.md](capture.md)): WGC capture of monitors and windows, holdback ring (GPU textures), tile change detection (compute shader, read back hashes only), D3D11 compositor (irreversible blur, solid, pixelate, Direct2D/DirectWrite labels), output/preview/overlay windows, panic (freeze/black), pause card, standby card, pick mode, internal watchdog. The output window sits fully off-screen and only ever shows swapchain content (off-screen GDI is not captured).
- **veil-sense** ([sensing.md](sensing.md)): window tracker (WinEvent hooks, z-order, DWM bounds, cloaking), app identity, whether the focused window is a game, toasts and autofill-popup classification, UIA (password fields incl. revealed ones, browser URLs, private browser windows, element at point, on-screen text read straight from apps), OCR scheduler (dirty-area priority, tiling for big screens, parallel engines), detection via `DetectorSet`, QR codes found and read from the same pixels (a code seen only in part is covered at its finders and read again whole, `SenseUpdate::ReadAgain`). Veil's own windows are reported as `VeilOwn`; click-through overlays (game overlays, FPS counters) never count as covering anything. Separately, it reports Veil's windows and the windows above them (`SenseUpdate::VeilWindows`), so the highlight overlay can keep off them. For window shares the policy turns occlusion off, because window capture sees the shared window even under other windows.
- **veil-engine** ([engine.md](engine.md)): owns the process. It runs the IPC server (single-instance, token auth), config load/save/watch, session state machine (`idle → starting → live ⇄ panic/paused → stopping`, plus `practice`), orchestrator threads, hotkeys (`RegisterHotKey`), stats (hidden count per category), watchdog, and `--background` mode (start with Windows, serve IPC and wake fully when the app or mod connects). The Discord repair watcher runs in both modes. `VEIL_HOME` sandboxes every file for dev runs.
- **veil-app** (`Veil.exe`): Tauri 2. The Rust side owns the engine connection (spawns the engine if it isn't running), tray, single instance, launch at login, capture exclusion of its own windows, calls into veil-inject for the Discord & apps page, and the updater. The React side owns every screen. It starts standalone sessions (`session.start` with kind `standalone`) and shows `outputSourceId` so the user can share Veil's protected window in any app.
- **Updates** ([app.md](app.md#updates)): the app's backend is the only part of Veil that goes online. An installed release build asks GitHub Releases for `latest.json` (a minute after start, then every 6 hours, while `app.autoUpdate` is on), downloads a strictly newer installer from GitHub only, and keeps it in `updates\` once its SHA-256 and Ed25519 signature check out (`crates/veil-update` holds the rules, the app the network and disk). Restart now, or the next start, runs `VeilSetup.exe /update /relaunch`, which uses veil-inject's update install: it never stops an engine with a session open, refreshes the loader only in the Discord installs that already had Veil, and reopens the app. The engine, the mod and the WebView never touch the network.
- **mod**: main.js (loader, BrowserWindow patch, engine client, launches `Veil.exe` for "Open Veil"), preload (bridge, chain to the next preload), renderer runtime (webpack, Flux, source swap, Streamer Mode, DOM regions, self-test), small UI (Preact, Discord CSS variables).

## Using Veil outside Discord

Any app that can share or record a window can use Veil: start protection in the Veil app and share **"Veil — Protected Stream"** in Zoom, Teams, Meet, Slack, OBS (Window Capture) or a recorder. Planned for later: a virtual display, so apps that only share whole screens can pick a "Veil screen", plus a virtual camera and an OBS source plugin.

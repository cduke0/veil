# Engine (`veil-engine.exe`)

The engine owns protection. The Veil app and the Discord mod are clients of its IPC pipe ([ipc-protocol.md](ipc-protocol.md)). Code: `crates/veil-engine` (a library plus a thin `main.rs`).

## Modes and lifecycle

| Command | Started by | Behaviour |
|---|---|---|
| `veil-engine` | the Veil app, the Discord mod's `main.js` | sensing and hotkeys start immediately; capture starts on `session.prepare` |
| `veil-engine --background` | `HKCU\...\Run` at login | Discord update-repair watcher; otherwise idle until the app or the Discord mod says `hello` (then it behaves like a normal start) |
| `veil-engine --version` | anyone | prints the version and exits |
| `--log-level <filter>` | | `info` (default), `debug`, `veil_engine=trace`, ... |
| `--console` | | also log to stderr (debugging) |

- **Per-monitor DPI aware v2** is set before any window exists.
- **One engine per user session**: a named mutex (`Local\VeilEngine.Instance`). A second launch logs "already running" and exits with code 0, so `--background` after a normal start (or the reverse) is a no-op. Clients just read `engine.json` and connect to whichever engine is running; a background engine wakes up on their `hello`.
- **Startup**: logging → off check → mutex → engine state (config loaded) → message window (hotkeys, end-of-session) → orchestrator + watchdog threads → pipe server → `engine.json` written (only once the pipe is listening) → sensing (normal mode) → repair watcher.
- **Turned off** (`off.json`): while the user has turned Veil off, every launch (normal or `--background`) logs "Veil is turned off" and exits at once with code 0, before the mutex: no window, no pipe, no `engine.json`, no repair watcher. See [Turning Veil off](#turning-veil-off).
- **Clean shutdown** (Ctrl+C, console close, Windows sign-out/shutdown via `WM_ENDSESSION`, the named event `Local\VeilEngine.Shutdown`, or `engine.shutdown`): stop capturing (the output window goes back to its black standby card), destroy Veil's windows, stop sensing, unregister hotkeys, close every pipe connection, remove `engine.json` (only if it still holds this run's token).
- Release builds use the Windows subsystem (no console window at login); `--help`/`--version` attach to the parent console.

### Files

| Path | What |
|---|---|
| `%LOCALAPPDATA%\Veil\engine.json` | `EngineInfo`: random pipe name, random 256-bit token, pid, versions. Rewritten every run, removed on clean exit. |
| `%LOCALAPPDATA%\Veil\off.json` | `OffMarker` (`{"since": <unix ms>}`): present while the user has turned Veil off. Only its presence counts. Written by `engine.shutdown`, removed by the Veil app when it is opened and by `VeilSetup` installs |
| `%APPDATA%\Veil\config.json` | the user's settings, see below |
| `%LOCALAPPDATA%\Veil\install.json` | read by the repair watcher to find the mod's `main.js` |
| `%LOCALAPPDATA%\Veil\vault.dat` | the secrets vault, locked with Windows DPAPI for this account and this PC (see [Secrets vault](#secrets-vault)); no file means an empty vault |
| `%LOCALAPPDATA%\Veil\lock.json` | the PIN lock: Argon2id hash, salt, costs, wrong tries in a row and the wait (see [PIN lock](#pin-lock)). Only while a PIN is set |
| `%LOCALAPPDATA%\Veil\logs\engine.<date>.log` | daily rolling logs, 7 kept |
| `%LOCALAPPDATA%\Veil\reports\<id>.json` | stream reports, the last `reports.keep` (see [Stream reports](#stream-reports)) |
| `%LOCALAPPDATA%\Veil\lifetime.json` | the lifetime counter |

Set **`VEIL_HOME`** to put all of them in one folder instead (dev runs, tests). The mutex and shutdown event names then get a suffix derived from that folder, so a sandboxed engine runs next to the real one. With no `install.json` in `VEIL_HOME`, the repair watcher never touches Discord.

## Threads

| Thread | Does |
|---|---|
| main | startup, then waits for a shutdown request and runs the clean shutdown |
| `veil-ipc-accept` | creates pipe instances and waits for clients (overlapped `ConnectNamedPipe`) |
| `veil-ipc-client` / `veil-ipc-writer` | per connection: reader (framing, auth, dispatch) and writer (drains the outbound queue). Overlapped I/O on one handle so reads and writes don't serialize. |
| `veil-orchestrator` | sensing updates, analysis frames (capture → sensing), pipeline events, policy evaluation |
| `veil-watchdog` | every 50 ms: heartbeats, fail-safe, sensing restarts, status events, outside config edits, health changes |
| `veil-messages` | hidden top-level window: `RegisterHotKey`, `WM_HOTKEY`, `WM_ENDSESSION` |
| `veil-capture`, `veil-sense` | actor threads hosting `veil_capture::Pipeline` and `veil_sense::Sense` |
| `veil-repair` | Discord update watcher |

All engine state lives behind one lock. Component calls are messages to the actor threads (queries time out after 250 ms and fall back to the last known value), so a hung or panicking component can't wedge the engine. A panic inside a component is caught on its thread and marks it crashed; a panic in an engine thread is caught per iteration. Both **fail closed** (below).

## Session state machine

```
idle ──practice.set(on)──► practice ──practice.set(off)──► idle
idle / practice / live ──session.start──► starting ──capture ok──► live
                                              └── capture failed ──► idle
live ──session.stop──► stopping ──► idle
live: panic and paused are flags (also usable in practice)
```

- `session.prepare` creates the capture pipeline (and its black standby output window) lazily and returns `outputSourceId`/`outputHwnd`. Failure → `not_ready`, and health says why.
- `session.start`:
  - Discord passes `outputSourceId` (what it swapped in). It must match the current output window, or the call fails with `not_ready` so the mod stops the stream rather than streaming the wrong thing.
  - The Veil app omits it → kind `standalone` → `set_output_shareable(true)` (a normal window that Zoom/Teams/OBS can pick).
  - `screen:<n>:0` without `displayBounds` resolves to monitor *n* in `EnumDisplayMonitors` order (the same order `sources.list` uses). Windows that are gone, and Veil's own windows, are rejected (`bad_request`).
  - Refused (`not_ready`) when capture or sensing isn't available: the engine never pretends to protect.
  - While `live`, another `session.start` switches the source and keeps the session id.
  - Before capture starts, the pipeline gets a snapshot whose pending area is the whole source, and snapshots stay whole-scope-pending until sensing has reported the window list. The first frames are covered, never raw.
- `session.stop` (optionally with `sessionId`; a mismatch is `no_session`) stops capture, makes the output non-shareable again, clears manual hides and per-session counters.
- **Capture lets go when nothing needs it.** Idle (no stream or practice) with no Discord mod connected for 5 s (`UNUSED_CAPTURE_MS`, checked by the watchdog tick), the engine drops the pipeline: the output, preview and overlay windows close and capture's GPU device and threads stop (torn down on the component's own thread). The next `session.prepare`, `session.start` or practice builds a new one. While a Discord mod is connected it stays: the mod keeps the output window's source id from `session.prepare` for its synchronous Go Live swap. Frame ids are unique for the whole process, never per pipeline (see [capture.md](capture.md)), so nothing from the old pipeline can verify a frame of the new one.
- Practice: capture without a stream (output stays a hidden tool window), preview forced on. Default source: the monitor the attached Discord window is on, else the primary monitor.
- Highlights (the private overlay): each practice run and protected session starts them per `ViewerConfig::highlights_start_on` (practice: unless `viewer.overlay.show` is `never`; protected: `show` is `always` and `viewer.highlights` is on). `control.highlights` and the hotkey flip them for that session only. A config change to either setting re-applies it to the running session at once; other config edits (the overlay's look included, which goes to the pipeline live through `PipelineOptions.overlay`) leave a hotkey toggle alone.
- Manual hides: a pick result is resolved through `Sense::window_at` / `element_rect_at`. An element clearly smaller than its window becomes `ManualHide::Element` (follows the window), otherwise the whole window; a dragged box becomes `ManualHide::Rect`. `pickResult.added` is `"element"`, `"window"`, `"area"` or `null`.
- `control.hideFrontApp`: `Sense::last_foreground`, excluding the engine, attached Discord processes and connected app/mod processes. A browser on an `http(s)` page adds the normalized domain to `blockedSites`; anything else adds an `always_hide` rule for the exe. With `page: true` ("Just this page") a browser on a web page adds that page to `blockedLinks` (`veil_core::links::rule_for_page`: the stored form without tracking parameters such as `utm_*`, `fbclid`, `si` or `t`, and without Chrome's `#:~:text=` directive), and anything else adds nothing. Discord and Veil are never added. The config is saved and broadcast.

## Orchestration

Inputs are kept in a scene and turned into a `RegionSnapshot` by `veil_core::policy::Policy`:

- **Windows** and **live candidates** (UIA password fields, app text read through UIA, window classification): replaced wholesale per source, so app text never removes OCR or password-field candidates.
- **OCR**: a result for frame *F* replaces older OCR candidates that lie entirely inside the union of the analyzed rects (a candidate only partly inside stays: over-cover). A read also finds the unchanged text on the lines around what changed, outside the area it vouches for: such a find takes the place of older ones of the same kind and window that it covers whole (keeping the highest confidence), so the same find isn't stored once per read. New candidates are stored relative to their window and follow it when it moves, until the area is rescanned. Every candidate has an id shared by the pieces motion splits it into, so they are carried and tidied together; past 20 000 stored pieces the older half is joined into one cover per window and kind over everything they covered (a cover is never forgotten to make room).
- **Discord DOM regions** (`discord.regions`): CSS pixels relative to Discord's client area, mapped with the HWND from `discord.attach` (`ClientToScreen`) and `dpr`, rounded outwards. Re-mapped when the Discord window moves. Out-of-order `seq` is dropped; `discord.attach` resets it.
- **Discord windows pending**: a Discord window is covered whole as `unverified` while its mod's DM / private channel gate is unknown: from `discord.attach` until a `discord.regions` with a `gate`, after one with `gate: null` (not measuring), when its client disconnects while the window is still open, and after `discord.hideShown` until that mod reports nothing shown. The cover uses sensing's window rect (following moves and resizes), else the bounds when it was marked. `Status.discordShown` is the kind of a channel some attached Discord shows on stream, while capturing.
- **Manual hides** for this session.
- **Areas to read again** (`SenseUpdate::ReadAgain`): straight to the pipeline (`FramePipeline::read_again`). Sensing saw part of a QR code and covered its finders as "checking" in the OCR update just before; capture reads the area whole from a newer frame (see [sensing.md](sensing.md#qr-codes)).
- **Veil's window stack** (`SenseUpdate::VeilWindows`): not part of the scene or the policy. It goes straight to the pipeline (`FramePipeline::set_veil_windows`), and a newly created pipeline gets the latest one, so the highlight overlay keeps its boxes off Veil's windows (see [capture.md](capture.md#output-preview-and-overlays)).

**Stamping.** OCR input carries its analyzed frame; everything else is stamped with the newest captured frame when it arrives. A snapshot gets the newest stamp of its inputs. That is what the temporal model in [architecture.md](architecture.md) needs: a snapshot must hold for every frame at or after its stamp. Mixing live data into an older stamp could under-cover; a newer stamp only over-covers.

**Motion.** The compositor carries a snapshot's OCR regions from its stamp along the captured content's motion, so they must sit where their content is *at the stamp*. The scene keeps every stored OCR candidate at one motion frame (`Scene::motion_at`). Before each evaluation it asks the pipeline for the motion since then (`FramePipeline::motion_span`, the capture's motion log in desktop pixels) and carries the candidates to the stamp; an OCR result for an older frame, and the analyzed rects it replaces candidates in, are carried from their frame to the motion frame first (the analyzed rects only where the content provably still is). If the log doesn't cover the range, nothing moves (the behaviour without motion). Candidates of a window that moved in the last 90 frames are left to the window anchor, so a drag isn't applied twice.

**Order matters.** When OCR finishes, the engine evaluates and submits the new snapshot *before* calling `Pipeline::mark_verified` for the analyzed rects. The pipeline never sees tiles as checked without the regions covering what the check found.

**Rate.** Evaluation runs on change, at most every 16 ms (about display rate), except OCR results, fail-safe changes and manual hides, which evaluate immediately.

Analysis frames are passed to sensing only when it has taken the previous one; otherwise they stay in capture's capacity-1 queue and capture keeps accumulating dirty areas. Without sensing nothing is ever verified, so changed areas stay covered. The engine also hands sensing's analysis gate to the pipeline (`Sensor::analysis_gate` → `FramePipeline::set_analysis_gate`, whenever either side is created) so capture reads pixels back only when OCR will start on them, and takes it away again when crashed sensing is dropped.

**Performance settings.** `performance.maxFps` and `performance.motionCheckMs` go to the pipeline as `PipelineOptions::frame_interval_us` and `motion_check_ms`; `performance.ocrThreads` goes to sensing with the config. All three apply live. Every config change also calls `FramePipeline::recheck_all`, so content read under the old rules gets its second look now, not at the next full refresh.

**Games and videos.** Sensing says which focused window is a game (`SenseUpdate::Game`, see [sensing.md](sensing.md#games)); the engine keeps it for the session and forgets it when the session ends or sensing restarts. Two things follow:

- With `game.hideHighlights` (on by default) the highlight overlay is suspended while a game is in front: `effective_highlights` turns it off without touching the session's own toggle, so `Status.highlights` stays what the user chose and `Status.gameInFront` says why nothing is drawn. The stream never changes because of this.
- After every evaluation, on a game change and on every config change, the engine works out the areas whose moving pictures are read at a pace of their own (`veil_core::games::paced_areas`: the focused game with `game.mode` or `game.skipMovingPictures`, windows that may play video with skip) from the scene's windows, the scope and the focused game, and hands them to the pipeline when they changed (`FramePipeline::set_paced_areas`). There are none while nothing is captured, under Paranoid, while sensing is stalled or after a crash fail-safe. What the pipeline does with them, and why both are off by default: [capture.md](capture.md#analysis-frames).

**Status.** `hiddenCount` and `byCategory` count the regions in the latest snapshot (not `unverified`). `sessionHiddenTotal` approximates distinct things hidden this session: a region counts as new when nothing in the previous snapshot looks like the same thing (same category and overlapping, or same window and about the same size). Status events go out on change (checked every 50 ms) and every 250 ms while live or practising.

## Hide style theme

With `style.matchTheme` on, labels and solid blocks on the stream follow a light or dark theme (`PipelineOptions.scheme`, resolved by `stream_scheme` in `engine/mod.rs`; the colours are in [capture.md](capture.md#compositor)):

- **During a protected Go Live** (`streaming` and a session kind other than `standalone`): the theme of the Discord whose `session.start` started it, as its mod reports it with each `discord.regions` (`theme`). When that changes the pipeline gets new options at once, and the frame on screen is composed again.
- **Otherwise**, or while that Discord can't tell (`theme` null or missing): the app's `app.theme`; `system` follows Windows' app mode (`AppsUseLightTheme` under `HKCU\Software\Microsoft\Windows\CurrentVersion\Themes\Personalize`), read at start and every 2 s while capturing with the setting on, dark when it can't be read.

With the setting off the scheme is still resolved but nothing uses it: blocks are `style.color` and labels the dark pill, as before.

## Heads-up notes

`heads_up.rs` (pure, unit-tested) decides when a small note on the user's own screen says that Veil started hiding something notable; capture shows it (`FramePipeline::show_heads_up`, see [capture.md](capture.md#output-preview-and-overlays)). On when `viewer.headsUp` is on (default), while protecting or practising, and not while paused or in panic, or while a game is in front and `game.hideHighlights` is on (notes waiting then are dropped).

- **Triggers**, from each evaluated snapshot's regions: a password manager (`password_manager`, window or page), an authenticator app (`two_factor_code` from a whole window, not a code read off the screen), a banking or payment page (`banking_site`, or a checkout page, `checkout_page`), an always-hidden site or app (`blocked_site`, `blocked_app`), a login QR code on screen (`login_qr`, the QR login warning; a QR code Veil couldn't read counts, as it may be one), a notification popup (`system_notification`, `discord_toast`). A trigger fires when such a thing *appears*: its kind in a window that wasn't in the previous snapshot. A new session starts over, so what's on screen at the start counts.
- **Rate limits**: one note at a time, at least 6 s apart; each kind at most once per 2 minutes (notifications once per 5 minutes); an appearance waits at most 4 s for its turn and is dropped if the thing is gone by then; when several wait, the most important goes first (the order above) and one note stands for its whole kind. Waiting notes are looked at again on every watchdog tick.
- **Copy** is fixed, one line per kind ("Your password manager is open. It's hidden.") plus "Viewers see a cover. Only you can see this." A login QR code's note says "A login QR code is on screen. It's hidden." and, as its second line, "Viewers see a cover. Never scan a login code someone sent you.": scammers send people their own login codes to scan, which signs the scammer into the victim's account. The note shows on the monitor of the thing it is about. Notes and logs carry the kind only (`heads-up note kind=password_manager`), never text, titles, URLs or names, and nothing goes over IPC.

## Stream reports

After each protected stream (never practice), a report of what Veil hid, when, and what came close. `report.rs` (pure, unit-tested) holds `ReportBuilder` and `ReportStore`; `engine/reports.rs` wires them in. Kinds, counts and times only: nothing in a report, the counter or their logs says what was on screen, in which window, or which Discord channel.

- **When**: a report starts when a session goes live (`session.start`) and covers the whole session, source switches included. It finishes when the session ends: `session.stop`, a source switch that fails to start, or the engine shutting down. Building it happens under the state lock and costs a few counters per evaluation; the file is written after the lock is let go (`flush_report`, serialized by `report_io`), then `reportReady` and `lifetime` go out.
- **Hidden**: a thing counts once, when it starts being covered: the same rule as `Status.sessionHiddenTotal` (`HiddenStats::observe` returns what's new). The timeline keeps them in 10 s slices while the stream runs, merged at the end so a report has at most 120 (10 s, 30 s, 1, 2, 5, 10, 15, 30 min or whole hours each).
- **Near misses** are timed from the frame Veil read the thing in. Only things read by OCR from content that had just changed (an analysis frame of kind `Changed`) are timed; things found any other way (UI Automation, the Discord mod, whole apps and sites) are counted but not timed, since nothing says when they appeared on screen.
  - **Caught in the hold-back**: covered no later than that frame's capture time plus the stream delay in use when the check came back (`PipelineStats::delay_ms`, never below `stream.holdbackMs`), so the frames it was read in went out covered.
  - **Covered while checking**: covered after that, but where it appeared was inside an area covered as "checking" when the result came in.
  - **Covered late**: neither; viewers may have seen it for up to the time past the hold-back (`lateMaxMs`, the longest). The time is from the frame Veil read; when text reading is busy the thing may have appeared a little before that frame, so this is a lower bound.
  - Nothing is late while panic or the pause screen is on: viewers weren't seeing the screen.
  - **Periods**: panic, the pause screen, protection off and the fail-safe (sensing or the pipeline fell behind), each with when and how long (at most 200 listed; more are counted). "Checking" time is the time the stream showed at least one "checking" cover (`PipelineStats::checking_ms`). Things revealed with click to reveal are counted by kind.
- **Files**: one JSON file per report in `reports\` (`<startedAt>-<sessionId>.json`, a few KB; files over 1 MiB aren't read), written to a temp file and renamed. After each save, and when `reports.keep` is lowered, the oldest past `keep` are deleted. Only names shaped like report ids are ever read or deleted, so `reports.get`/`reports.delete` can't reach other files, and `reports.clear` leaves anything else in the folder alone. Unreadable files are skipped by `reports.list`.
- **Lifetime counter** (`lifetime.json`): totals across streams, by kind, plus streams counted, protected time, things caught in the hold-back and `since`. Added to when a stream ends with `reports.lifetime` on (whatever `reports.enabled` says); `lifetime.reset` starts it from zero. A broken file reads as zero.
- **Switches** (`reports.*`): `enabled` off stops new reports (the old ones stay until deleted); `lifetime` off stops adding to the counter; `discordSummary` is read by the mod only.

### Performance meter

`perf.get` (`perf.rs`, `PerfSampler`) answers "how much of my PC is Veil using": CPU and memory of the engine and of each connected app (the app's process and its children, such as WebView2), with frame figures from the capture pipeline (`PipelineStats`: frames in and out, capture and compose time p50/p95 over the last 128 frames, delay, dropped frames this session) and text reading (`SenseStats`: the average OCR round since the last reading, rounds a second). Process figures come from `GetProcessTimes` and `K32GetProcessMemoryInfo` (working set) over a Toolhelp snapshot, at most 64 processes, never reading another process's memory; a CPU share needs two readings of the same process (same pid and start time), so the first reading says 0 with `intervalMs: 0`. Readings are taken at most once a second; calls in between get the last one. The work is done outside the state lock. GPU use isn't measured: Windows only reports it per process through performance counters, which cost more than the rest of the meter.

## Watchdog

| What | Limit | Fail-closed action | Released when |
|---|---|---|---|
| Sensing heartbeat (`Sense::heartbeat_ms`) | Relaxed 2 s, Balanced 1 s, Paranoid 300 ms | every snapshot gets the whole scope as a pending area: anything that changes stays covered; `notice failsafe_engaged`, `status.failsafe` | heartbeat is fresh again (`failsafe_released`) |
| Pipeline heartbeat (`Pipeline::heartbeat_ms`) | 1.5 s | panic forced on (black if `stream.failClosed`, else freeze); `notice pipeline_stalled` | heartbeat fresh (`pipeline_recovered`) |
| Pipeline's own fail-safe (`PipelineEvent::FailSafe`) | (capture decides) | reflected in `status.failsafe` and notices | the event says so |
| A component or engine thread panics | immediately | panic on with black, whole scope pending; `notice component_crashed` | the session is stopped |

Heartbeats are measured from when the session started, so a new session gets one full limit of grace. Crashed sensing is restarted (every 5 s while crashed, every 30 s if it never started) and gets the session scope back; the sensing fail-safe covers the gap. A crashed pipeline can't be swapped mid-stream (Discord is capturing its window), so the stream stays black until the session is stopped; the next `session.prepare` builds a new one.

## Live controls

Session-scoped controls next to panic and pause (`calls.rs`, state in `Session` and `Scene`). Each ends with the session: `session.stop`, practice off, and a new session started from idle or practice.

**Protection off, with a timer** (`control.protectionOff`, `control.protectionOn`, the `protection_off` hotkey). Sets `Session::protection_off_until` (engine clock). While it's in the future every evaluation submits an empty snapshot (`scene::uncovered_snapshot`: no regions, no pending areas), so viewers see the screen as it is, held back as usual. Panic, pause, the pipeline's stall fail-safe and the crash blackout still apply on top. Counts are 0 and no heads-up notes come while it's off.

- **It costs almost nothing while off.** Nothing is covered, so nothing is read: sensing gets no scope (`set_scope(None, None)`: OCR drops its queue, UI Automation unregisters, only the tracker's foreground hook stays), the engine takes no analysis frames (`takes_frames`), so capture's one-frame channel stays full and it stops reading pixels back (it keeps composing the output and noting changed tiles), and there are no paced areas. A source switch, a moved source or a sensing restart keeps it that way (`sense_scope`). Discord's DOM regions and the browser extension still report.
- **Coming back on fails closed.** Turning back on (by time or by hand) forgets what sensing knew (`Scene::forget_sensing`: the window list and live UI Automation finds; OCR finds stay and still cover), points sensing at the scope again (which resets every window to unverified), asks capture to read everything again (`recheck_all`), and covers everything: the snapshot's pending area is the whole scope (`resume_since`) until sensing has a fresh window list in which every window has been read whole again, or 10 s have passed (`RESUME_MAX_MS`; after that the strictness's own pending areas apply, which still cover what isn't verified). Capture only shows a tile under a pending area once a check landed after its last change, so anything that changed while protection was off stays covered until it's read, held-back frames included (a newer snapshot that has arrived covers older frames, see [architecture.md](architecture.md#temporal-model-when-in-doubt-hide)).

- It turns itself back on in whichever looks first once the time is up: the watchdog tick (every 50 ms) or the next evaluation (`protection_off_now`), so a late tick can't stretch it. Turning back on (by time or by hand) forces an evaluation, publishes the status and sends `notice protection_on`. Capture also gets the deadline itself, 3 s late (`FramePipeline::set_uncovered_until`, sent with each uncovered snapshot, `PROTECTION_OFF_GRACE_MS`): if no covering snapshot has cleared it by then (the engine's state lock wedged, the tick stuck), the output goes black on its own. It's cleared after the first snapshot that covers again, and when the session ends. Turning off sends `notice protection_off` (Discord shows it as a toast).
- 1–120 minutes (clamped); without a time, `stream.protectionOffMinutes`. Calling it again while off starts the time over.
- **Paranoid asks first** (decision: confirm rather than block, since a Paranoid user could switch strictness anyway; the confirmation is the useful friction): without `confirmed: true` the call is `bad_request`. The Veil app asks in a dialog; the hotkey can't confirm, so under Paranoid it does nothing and sends `notice protection_off_needs_confirm`; Discord's stream bar and the tray open the app instead.
- `Status.protectionOffMs` is the time left; status events go out whenever the whole second changes (`status_key` compares it in seconds), plus the usual 4 Hz.
- Logs say "protection turned off" with the minutes, and how it came back on. Nothing about the screen.

**Spotlight** (`control.spotlight`, the `spotlight` hotkey). `Session::spotlight` holds a window or an area. Every evaluation adds the curtain to the snapshot after the policy (`scene::spotlight_regions` → `veil_core::policy::spotlight_curtain`, see [detection.md](detection.md#policy)): the shared area minus what the spotlight shows, as `spotlight` regions that never move with content. Fail closed:

- The curtain is the default: a spotlit window that isn't in sensing's window list (closed, minimized, not yet listed), is Veil's own, or isn't part of a window share curtains the whole shared area (`Status.spotlight: window_gone`). Windows above the spotlit one are curtained, overlay apps and see-through windows included (sensing sends those as `SenseUpdate::SeeThrough`, each with the listed window under it; one sitting on a window that's no longer listed counts as on top). Its own popups (menus) show. With more windows on top than can be cut out exactly, everything is curtained.
- It follows the window: each evaluation uses the window's current rect. When the rect changed since the last evaluation, the window counts as moving for 300 ms (`SPOTLIGHT_SETTLE_MS`): only what lies in its previous rect, its rect now and one more step the same way shows, so a frame that the window list hasn't caught up with yet still shows only the window. The watchdog tick re-evaluates once it has settled.
- What's inside the spotlight is protected as usual: the policy's regions and pending areas are untouched. Protection off lifts the curtain too (nothing is covered while off); it's back when protection is.
- Turning on without `pick` takes the window in front (`Sense::last_foreground`, never the engine, attached Discords or connected Veil apps, the same as hide front app). With `pick` the pick's outcome decides: a click is the window under it (`Sense::window_at`), a drag is the area. Each pick's purpose (`PickPurpose`) is fixed when it starts (`Inner::picks`, oldest first): capture answers every pick in order, so each answer goes where its own pick was meant to, even when a newer pick started before it was handled (a hide click is never taken as a reveal). When one pick replaces another, the cancellation capture sends for the old one is dropped rather than reported; an answer with no pick waiting is ignored.
- The curtain isn't counted (`Category::counts_as_hidden`), gets no stream label, and the highlight overlay doesn't outline it.

**Click to reveal** (`control.reveal`, `control.clearReveals`, the `reveal` hotkey). A click pick (purpose `Reveal`); a click on the viewer preview is mapped to what the preview shows there (`FramePipeline::preview_hit`). A click on the preview over nothing it shows (its bars or frame), and any pick capture can't place in time, is cancelled: the desktop behind the preview isn't what the user saw, so neither a reveal nor a spotlight box goes there. The engine looks at what covers the stream at that point (the last submitted snapshot, `Inner::last_regions`) and asks `Scene::reveal_at`:

- Never: anything there is a password field (`password`, or any `Uia` region), a password manager, an always-hidden app, site or link (`blocked_app`, `blocked_site`) or a private window → `not_allowed`. Anything else there that isn't text found on screen (whole-window covers, "checking", Discord DOM regions, manual hides, the Spotlight curtain) → `unsupported`, since lifting one detection wouldn't show anything.
- Otherwise the smallest detection under the point is revealed, by the id of its OCR find (`StoredOcr::id`; the one containing the point, else the one overlapping the region most). A thing found only in an app's text (no OCR find) is `unsupported`: there's no pixels-backed find to follow. A reveal only ever lifts covers that are that one thing (`same_as_revealed`): app text finds of the same window and kind that reach no further than about a character past the OCR find on any side (its height across, half of it up and down) and lie mostly (60%) on it are left uncovered with it. When the app's text covers more there (a value box holding two emails is reported as one cover over the whole box), the click is `unsupported`: lifting the find alone would show nothing, and lifting the box would show the rest. At most 32 reveals; the oldest is covered again past that.
- **It follows the find:** scrolling carries the OCR find (same id), a window move carries it with the window. A find in another window is another detection, so text dragged to another window is covered.
- **It ends when the thing changes, at once:** capture watches every revealed thing itself (`Scene::reveal_watches` → `FramePipeline::set_reveals`, sent before the snapshot that lifts its covers): with its rect (the find and the app text lifted with it), category and `since`, the frame its pixels were first read at. As soon as new unchecked content shows up under it, capture covers it in every frame from then on and sends `PipelineEvent::RevealsChanged`; the engine ends those reveals (`Scene::end_reveals`). That doesn't depend on sensing: an analysis frame held back while OCR is busy can't delay it (see "Reveals" in [capture.md](capture.md#temporal-model)). Besides, every `Changed` or `Recheck` analysis frame is checked in `on_analysis` before it goes to sensing (`Scene::content_changed`). A re-read of unchanged content (a refresh, a recheck after a config change) replaces the find with a new id; the new find takes the reveal over when it's the same thing by the same rule (a wider find holds something else too and stays covered) and keeps the first `since`. Before an OCR result lands, the engine asks capture which reveals it covered again (`changed_reveals`; no answer ends them all), so a re-read of new content at the same spot never takes a reveal over even when capture's event hasn't been handled yet. App text can report changed text before capture's analysis frame reaches the engine; in that window an app text find of new text at the very same spot is left uncovered like the old one, which is no longer than Balanced already leaves changed text in a checked window uncovered until OCR reads it. Under Paranoid the whole area is pending, so the pointer moving over a revealed thing counts as a change: pick in the viewer preview there.
- Nothing a viewer does reaches it: it needs the token-authenticated pipe (the app, the Discord mod, the hotkey) and a click on the pick overlay on the user's own screen.
- Ends with the session; `control.clearReveals` covers everything again. `Status.revealedCount` says how many show. Logs carry the outcome and the category only.

**"Not sure" prompts** (`notSure.answer`, `Status.notSure`; `not_sure.rs`, pure and unit-tested, plus `Scene::not_sure_finds`). When Veil isn't sure something is private, it hides it first, then asks. The policy covers text finds in the not-sure band ([detection.md](detection.md#scanning-rules)) like any other find, so nothing here can uncover anything on its own; with `notSure: ask` (the default) the engine only decides what to ask about, and when:

- **What's asked about**: after every evaluation, `Scene::not_sure_finds` lists the OCR finds in the band that the stream covers now: one per find (its pieces joined), not revealed, not a kind reveal refuses (passwords, password managers, always-hidden apps and sites, private windows), not also found surely where it is (another read or app text of the same kind), covered by a region of its own kind, and not under anything a reveal can't lift (whole-window covers, "checking", Discord's areas, the user's own hides, the Spotlight curtain). Not-sure finds only in an app's text (no OCR find to follow) are covered and never asked about.
- **One prompt at a time**: a find waits 700 ms on screen first, then the oldest is asked about. `Status.notSure` is `{id, category, more}`: an opaque id (random per run, then a count), the kind, and how many more are waiting. A prompt whose find goes away, gets covered by something else or becomes sure is withdrawn and asked again later.
- **Rate limits**: 1.5 s between an answer and the next prompt. An unanswered prompt closes after 30 s (its find stays covered and isn't asked about again) and the next one waits 1 minute, doubling with every unanswered prompt up to 10 minutes; any answer starts over. Nothing is asked while paused, in panic, while protection is off or with `notSure` set to `hide` or `off` (a prompt that's open is withdrawn).
- **Keep hidden** (`keep`) keeps it covered and stops asking about it while it stays put: it follows the find's id (scrolling, window moves) and a re-read of the same spot (same kind and window, overlapping by 60%). A find gone for more than 2 s is forgotten. **Keep all hidden** (`keep_all`) does that for everything waiting.
- **Show** (`show`) reveals that one find through `Scene::reveal_finds`, exactly like click to reveal: it follows the find, ends when its pixels change (then what's there is a new question) and counts in `Status.revealedCount`; `control.clearReveals` covers it again, and it isn't asked about again. It's checked again when the answer arrives: a find that can't be shown any more gives `gone` and stays covered.
- Ends with the session. Logs carry the kind and counts only (`not-sure prompt category=Email more=2`). Which thing it is shows only on the user's own screen: the highlights outline the cover with its kind (the app's prompt has a "Highlight it" button that turns them on) and the viewer preview shows it covered.

**Pause screen picture** (`pause.setImage`, `pause.clearImage`, `pause.getImage`; `pause_picture.rs`). Not a session control: a setting with a file. The picture arrives base64 over the pipe and is read without the state lock: `veil_capture::pause_image::decode` checks the size and the first bytes, reads it with Windows' own decoder for that format, shrinks it to fit 1920x1080 and flattens it onto black. Only then is it written, re-encoded as PNG (pixels only), to `pause-image.png` next to `config.json` (temp file, then rename), kept in `Inner::pause_image`, and `stream.pauseImage` switched on and saved. `pause_io` keeps two changes from crossing. At start the engine loads the file if it's there (a broken or missing file is logged as such and skipped); it stays loaded while `stream.pauseImage` is off, and capture gets it (`PipelineOptions::pause_image`) only while it's on. `pause.getImage` encodes a 480x270 PNG for the app's preview. Nothing logs the picture or its path; logs carry its size.

## Turning Veil off

`engine.shutdown` is the clean way to have none of Veil running, for a game whose anti-cheat might mind an overlay or a capture, or to give the PC back entirely. Only the Veil app, the CLI and tests may call it (anything else gets `unsupported`; the Discord mod's renderer shares its page with Discord's own code and other mods), and it's PIN-guarded.

1. Write `off.json` (`OffMarker`, atomically). If that fails the call is `internal` and nothing stops: Veil stays on rather than turn off in a way that comes straight back.
2. `Engine::shutdown`: a running stream ends the fail-closed way (its report is saved, the output goes black, then capture and its windows are torn down), sensing stops, hotkeys are unregistered. Later calls get `not_ready`.
3. Reply `{}`, then ask the process to exit 150 ms later (`EXIT_DELAY_MS`, so the reply reaches the client first) through the same path as the named shutdown event: the pipe closes, `engine.json` is removed, the process exits with code 0.

The marker is written first so that whoever sees the pipe close finds it: the Discord mod's main process and the app's connection loop never start the engine while it exists, and the engine itself exits at once if anything starts it anyway (the login `--background` start, an older mod). Opening the Veil app removes it and starts the engine; so does installing Veil. `is_turned_off` checks it.

## Safe-start check

`safeStart.check` and `safeStart.hide` (`engine/safe_start.rs`; ids in `safe_start.rs`; the judgement in `veil_core::safe_start`). Right before a stream starts, the client asks what private things are open on what is about to be shared, and may offer "Hide it". It's a warning, never the protection: whatever the user answers, the session covers everything as usual, and the clients go live when the check is slow, fails or isn't there.

- **What it looks at.** While a session or practice runs, the scene as it is (no wait). While idle, sensing isn't looking at anything (see [sensing.md](sensing.md#idle-and-scope)), so the check gives it the area about to be shared (`Sense::set_scope`) and waits for a fresh window list and, for browsers on that area, their page addresses (`veil_core::safe_start::urls_known`), at least `safe_start_settle_ms` (400 ms, so app text can come in) and at most `safe_start_budget_ms` (1.5 s). Then sensing goes back to idle and what it reported is forgotten (`Scene::forget_sensing`: window list, UIA, app text and window candidates), so the next session starts from cold, covering whatever changes until a window list arrives, exactly as before. A session or practice that starts during the look takes sensing over: the check stops waiting and leaves the scope alone. One check at a time (`safe_start_io`); a second waits up to the budget, then gets `not_ready`. The call blocks only its own pipe connection.
- **What counts.** `veil_core::safe_start::check` runs the real policy (`Policy::window_covers` for whole windows, `Policy::evaluate` for the rest) over the windows and the candidates from sensing (OCR, UIA, app text, window classification; never Discord's DOM areas or the user's hides), with the user's rules: a kind that's switched off isn't covered, so it isn't reported. Whole windows of a private kind (`WINDOW_KINDS`: password managers and browser password pages, authenticator apps, banking and checkout pages, credential files, always-hidden apps, sites and links, private windows, inboxes, chat apps, phone mirroring, game launcher sign-ins, account pages) are reported per window; ordinary windows only (no popups or toasts), never Discord's (the Discord gate's job), only where they show on the shared area. Things found on screen (`TEXT_KINDS`: seed phrases, keys, passwords in plain text, backup codes, 2FA codes, cards, bank details, wallets, connection strings, private links, login QR codes, personal words, addresses, dates of birth) are reported by kind and the number of windows they're in; masked password boxes and everyday details (emails, phone numbers, IPs, folder paths) aren't, since warning about them before every stream would be noise.
- **Ids.** Every check gets a random id, and every window it offers a random opaque id (`SafeStartRun`), kept with the window and the process that owns it now (`Platform::window_pid`). A window gets no id when its owner can't be read, when it's the engine's own, or when it's the window being shared (minimizing it would blank the share). `safeStart.hide` acts only on ids of the latest check, each once, for 10 minutes (`CHECK_TTL_MS`); anything else is `bad_request` and nothing is minimized. Before minimizing, the owner is read again: a window closed since the check (its handle reused by another process) is skipped. Minimizing is `ShowWindowAsync(SW_SHOWMINNOACTIVE)`: posted, so a hung app can't hold the engine, and nothing is activated.
- **Privacy.** The result is kinds, counts and opaque ids. Titles, URLs, text and exe names stay in the engine; logs say "safe-start check" with counts, whether it was complete and how long it waited, and "windows minimized" with counts.

## Secrets vault

`vault.rs` keeps the values the user saved in the app's Vault page (`vault.add`, `vault.list`, `vault.remove`, `vault.clear`; see [ipc-protocol.md](ipc-protocol.md#methods)). Only clients that said `hello` as `app` (or `test`) may call them; the Discord mod, the CLI and setup get `unsupported`, so a script running in Discord's renderer can't list, add or wipe the vault through the mod's bridge.

- **On disk**: `vault.dat` next to `engine.json`, never in `config.json`. Magic `VEILVLT1`, then a DPAPI blob made with `CRYPTPROTECT_LOCAL_MACHINE` (this PC) wrapping a DPAPI blob made for the current Windows account, both with Veil's own entropy and `CRYPTPROTECT_UI_FORBIDDEN`. Opening needs both layers: another account on this PC, this account's roaming profile on another PC, a reinstalled Windows, or a copy of the file all fail. Inside: `VVP1`, an entry count, and per entry a random 64-bit id, the Unix time it was added, its label and its value. Every change rewrites the file (temp file, then rename); removing the last value deletes it.
- **Can't be opened**: a missing file is an empty vault. A file with the wrong magic, over 4 MiB, or whose contents don't parse is `damaged`; one DPAPI won't unlock is `locked`; one that can't be read is `unavailable`. The engine runs on without vault matching, `vault.list` reports the status, health gets a non-critical `vault` check, and `vault.add`/`vault.remove` answer `not_ready` so nothing writes over the file. Only `vault.clear` deletes it and starts an empty vault.
- **In memory**: values and labels sit in `Zeroizing` buffers (wiped on drop), as do DPAPI's output (wiped before `LocalFree`) and the plaintext payload while it's built or read. Each change builds a `veil_core::detect::VaultMatcher` (also wiped on drop) and hands it to sensing (`Sensor::set_vault`, also when sensing is restarted; capture then reads the screen again, `recheck_all`) and to the paste guard (`paste.check` reads it per call). The pipe reader wipes each request line once handled. `Debug` shows counts, errors never carry a value, label or path, and logs say only "value added", "value removed", "cleared" with the number of entries.
- **Lock order**: `vault` (held across the file and DPAPI work) → `inner`; `vault_view` (status and matcher) is a leaf that `ensure_sense`, the paste guard and health read while holding `inner`.

Vault values are never revealed by click to reveal (`not_allowed`).

## Hotkeys

Strings like `Ctrl+Shift+F12`: modifiers `Ctrl`, `Alt`, `Shift`, `Win` (any order, any case) plus one key: `F1`–`F24`, `A`–`Z`, `0`–`9`, `Space`, `Enter`, `Tab`, `Esc`, `Backspace`, `Delete`, `Insert`, `Home`, `End`, `PageUp`, `PageDown`, arrows, `PrintScreen`, `Pause`, `ScrollLock`, `Numpad0`–`Numpad9` and numpad operators, punctuation (`; = , - . / \` [ ] \ '`, also `Plus`, `Minus`, ...). Empty = unbound. Keys that type text need Ctrl, Alt or Win; only F-keys, PrintScreen, Pause and ScrollLock may be bound bare.

They're registered (`MOD_NOREPEAT`) on the message thread once the engine is active, and re-registered on every config change. Health reports, per action (`hotkey.<action>`), strings that don't parse, two Veil actions on the same keys (the first keeps it), and combinations another app already owns. A hotkey runs exactly the IPC handler (`control.panic`, ...) and then emits `hotkey {action}`; if the action did nothing (e.g. panic while idle) no event is sent.

## PIN lock

`crate::lock` (state) and `engine/lock_calls.rs` (the `lock.*` methods). The lock exists so a sibling, a friend at the PC or a remote-control guest can't turn Veil down through its own UIs; the app and the Discord mod only ask for the PIN, the engine decides.

- **Guarded methods** (`GUARDED` next to `METHODS` in `ipc/conn.rs`, reviewed one by one; a test fails when a method isn't classified): `config.set`, `config.import`, `control.protectionOff`, `control.reveal`, `control.clearManual`, `pause.setImage`, `pause.clearImage`, `vault.remove`, `vault.clear`, `engine.shutdown`. `Engine::handle` refuses them with `locked` unless the calling connection is unlocked, and each one that goes through keeps the connection unlocked for another `UNLOCK_MS` (5 minutes). Everything else stays open, see [ipc-protocol.md](ipc-protocol.md#pin-lock).
- **Discord's Show** (`discord.regions` with a shown gate) from a locked Discord connection isn't honoured: the window is covered as after `discord.hideShown`, `discordHideShown` and the `discord_show_locked` notice go out. `lock.unlock` with `discord: true` (from the app, after Discord opened it with `--page unlock`) unlocks the Discord connections too. `lock.lock` locks every connection and hides a shown DM again.
- **Hotkeys**: while a PIN is set, the protection-off hotkey (when it would turn protection off) and the reveal hotkey don't act and send `hotkey_locked`; a key press can't enter a PIN. Turning protection back on and every other hotkey still work.
- **Storage**: `lock.json` holds `{version, kdf: "argon2id", mKib, t, p, salt, hash, failures, retryAfter}` (19 MiB, 2 passes, 1 lane, 16-byte random salt, 32-byte hash; costs from a file are bounds-checked). Written atomically. Never in config.json, a result, an event, an error or a log; PIN-carrying params print nothing in `Debug`, are wiped on drop (`zeroize`), and so is every request line after it's handled.
- **Wrong PINs**: 3 free tries, then 30 s doubling with each wrong PIN up to an hour (`wait_after`). The wait is global, every try is made one at a time (`lock_turn`, held while hashing, never the state lock), and during a wait the PIN isn't checked. `failures` and `retryAfter` (Unix time) are kept in the file: after a restart the wait carries on, but never longer than its full length, so setting the clock back can't stretch it. A right PIN clears them.
- **Fail closed**: a lock file that can't be read (bad JSON, unknown version or algorithm, costs out of bounds) keeps every connection locked; `lock.status` says `damaged` and the lock methods answer `unsupported` with the way out.
- **Reset** (forgotten PIN or a damaged file): delete `lock.json`. The watchdog notices within a second (`PinLock::poll_removed`, with the config poll), the PIN is off and `lock` is broadcast; a stopped engine reads it at its next start. Anyone signed in to the Windows account can do this or edit config.json: the lock is sibling-proof, not owner-proof.

## Settings file

`config.json` is loaded and sanitized at start (missing → defaults; broken → defaults, with the broken file copied to `config.json.corrupt` and a health warning). Saves sanitize, write a temp file in the same folder and rename it over the old one. The file is checked every second for outside edits (an editor, another tool); a valid change is applied live (policy, sensing, capture options, hotkeys) and broadcast as a `config` event. Our own writes are recognised by content hash.

**Export and import** (`crate::settings_file`): `config.export` writes `{"format":"veil-settings","formatVersion":1,"engineVersion","config"}` without `onboarded`, `stream.pauseImage` and `version`; the app saves it where the user picks. `config.importPreview` and `config.import` read one back: at most 384 KB; a bare config.json is format version 0; a newer format still loads (`newer`). Merging keeps current values for what the file lacks, skips what this engine doesn't know or can't read (sections field by field, lists entry by entry, `categories` taken whole), never touches the local-only fields, and sanitizes the result like every save. The preview lists changed setting names (with list lengths) and skipped names, never values; logs say only how many.

## Discord update repair

The `veil-repair` thread watches `%LOCALAPPDATA%\Discord`, `DiscordPTB`, `DiscordCanary` and `DiscordDevelopment` with recursive `ReadDirectoryChangesW` (names and last-write), plus a rescan every 10 minutes that also picks up roots created later. Changes are debounced (5 s quiet, at most 50 s) and compared against a fingerprint per root: the newest `app-*` (numeric version order), its `discord_desktop_core-*` modules, and the newest core's `index.js` size and time. Only a real difference calls `veil_inject::repair_all(<mod_dir>\main.js)` (from `install.json`). One pass also runs at start-up. It runs in both modes: in normal mode it simply catches updates while the engine happens to be running.

Outcomes become notices: `discord_updated_restart_needed` (warn: Discord is running unmodded), `discord_repaired` (info), `discord_repair_failed` (error). Warnings and errors are sticky: clients that connect later get them right after `hello`, until a Discord client attaches with a passing self-test.

## Health

`health.check` (and the `health` event, sent after checks and whenever the cheap checks change, polled every second):

| Check id | Critical | From |
|---|---|---|
| `capture`, `output_window` | yes | pipeline created / creation error / crashed |
| `sense`, `sense.<id>` | `sense` yes | sensing running; per-source checks from `SenseUpdate::Health` |
| `pipeline.heartbeat`, `sense.heartbeat` | yes | watchdog, while a session runs |
| `engine` | yes | a crash fail-safe is engaged |
| `hotkey.<action>` | no | parse errors, conflicts, registration failures |
| `discord.selftest.<channel>` | no | the `selfTest` from each attached Discord |
| `integration.discord.<channel>` | no | `veil-inject` status of each enabled install (read-only) |
| `config` | no | settings file couldn't be read or saved |
| `vault` | no | only while the secrets vault couldn't be opened (locked, damaged, unreadable) |

`ok` is false only when a critical check fails.

## Notices

`failsafe_engaged`, `failsafe_released`, `pipeline_stalled`, `pipeline_recovered`, `component_crashed`, `source_lost`, `mod_selftest_failed`, `discord_updated_restart_needed`, `discord_repaired`, `discord_repair_failed`, `hotkey_locked`, `discord_show_locked`. Messages are plain English and never contain screen content.

## Privacy in logs

Logs hold states, categories, counts, channels and error kinds. Never screen text, window titles, URLs, word lists, the token, a PIN or its hash, a settings file's contents, or pixels. Panics are logged by location and thread, not by message. The `hideFrontApp` result goes to the client (the user just chose it) but the log only says "site", "link" or "app".

## Running and debugging

```powershell
# A sandboxed engine next to everything else, logging to the console:
$env:VEIL_HOME = "$env:TEMP\veil-dev"
cargo run -p veil-engine -- --console --log-level debug
Get-Content "$env:VEIL_HOME\engine.json"       # pipe name + token for a test client

# Background mode (idle until the app or the mod connects):
cargo run -p veil-engine -- --background --console

# Ask it to stop cleanly (removes engine.json):
# signal the named event Local\VeilEngine.Shutdown<suffix>, or press Ctrl+C in its console

# It exits at once with "Veil is turned off"? A test turned it off; turn it on again:
Remove-Item "$env:VEIL_HOME\off.json"
```

- Logs: `%LOCALAPPDATA%\Veil\logs` (or `$env:VEIL_HOME\logs`).
- Where the CPU goes: with `--log-level info,veil_perf=debug` the `veil_perf` target logs the running totals of the work counters every second while a session runs: frames captured, skipped and composed, loop wake-ups, readbacks and megapixels by kind, tile comparisons, tiles changed / explained by the pointer / queued to read / in moving pictures, tiles sent (ordinary, moving at an interval, come to rest), OCR rounds, engine calls, megapixels and engine time, second reads (calls, kilopixels, remembered), words, regions answered from memory and regions not needed, UIA scans and text reads. Counts only. `cargo test --release -p veil-engine --test perf -- --ignored --nocapture --test-threads=1` turns them into per-workload CPU numbers (see [capture.md](capture.md#testing)).
- Without real capture/sensing (e.g. in a VM without a GPU) the engine still serves the pipe: `health.check` explains what's missing and `session.start` returns `not_ready`.
- Tests: `cargo test -p veil-engine`. They run the engine on fakes (`src/testutil.rs`) in temp folders, including an end-to-end test that starts the real pipe server on a random pipe and talks to it with real pipe clients (`src/ipc/e2e_tests.rs`). Nothing touches the real `%APPDATA%\Veil`, `%LOCALAPPDATA%\Veil` or Discord.

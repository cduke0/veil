# Engine IPC protocol (v1)

Source of truth: `crates/veil-protocol/src/lib.rs`. TypeScript mirror: `mod/src/shared/protocol.ts`.

## Transport

- Windows named pipe. The running engine writes `%LOCALAPPDATA%\Veil\engine.json`:
  `{ "pipe": "\\\\.\\pipe\\veil-engine-<random>", "token": "<random>", "pid": 1234, "engineVersion": "0.1.0", "protocolVersion": 1 }`.
  The pipe's security descriptor allows only the current user. The token is regenerated every run.
- Newline-delimited JSON, UTF-8, one message per line. Maximum line length is 1 MiB.
- The first message on every connection must be `hello` with the token, or the engine closes the pipe.
- Multiple clients can connect at once: the Discord mod (one per Discord channel install), the CLI and setup. Events go to every authenticated client.

## Envelopes

```jsonc
{"id":1,"method":"status.get","params":{}}                       // request
{"method":"discord.regions","params":{...}}                       // notification (no id, no reply)
{"id":1,"ok":true,"result":{...}}                                 // success
{"id":1,"ok":false,"error":{"code":"no_session","message":"..."}} // failure
{"event":"status","data":{...}}                                   // engine push
```

Error codes: `unauthorized`, `bad_request`, `unknown_method`, `not_ready`, `no_session`, `unsupported`, `internal`, `locked` (a PIN is set and this connection isn't unlocked: ask for the PIN, see [PIN lock](#pin-lock)).

Clients match replies to requests by `id`. Replies come in request order, except `paste.check`'s, which can come after later ones.

## Methods

| Method | Params | Result | Notes |
|---|---|---|---|
| `hello` | `token, client, clientVersion, protocolVersion` | `engineVersion, protocolVersion, capabilities[]` | `client`: `app`/`discord_mod`/`cli`/`setup`/`test`/`browser` (`browser` may call only the methods in [Browser extension](#browser-extension)). Wrong token → `unauthorized`, other protocol version → `unsupported`; both close the pipe |
| `config.get` | `{}` | `Config` | |
| `config.set` | `{config}` | `Config` (sanitized, saved) | Broadcasts a `config` event |
| `status.get` | `{}` | `Status` | |
| `health.check` | `{}` | `HealthReport` | Capture, OCR, UIA, output window, mod self-test, connected browsers (`browser.<chrome/edge/brave/opera/vivaldi/chromium/other>`, ok, one per browser with the extension attached) |
| `sources.list` | `{}` | `SourceList{monitors[{sourceId, name, rect, primary}], windows[{sourceId, title, exe, rect}]}` | For the app's source picker. Monitors in `EnumDisplayMonitors` order (`screen:<n>:0`); shareable top-level windows, never Veil's own. Titles are local-only: never logged |
| `discord.attach` | `hwnd, pid, discordVersion, channel, modVersion, coexistingMods[], selfTest` | `{}` | Sent on every renderer load |
| `discord.regions` | `seq, dpr, regions[{key, rect(css), category}], gate?{kind, shown}, theme?` | — (notification) | Send only when changed; the engine drops stale `seq`. `gate` and `theme` below |
| `discord.hideShown` | `{}` | `{}` | Hide again a DM or private channel shown on stream for this visit: broadcasts `discordHideShown`, and keeps each Discord window that showed one covered until its mod reports it hidden |
| `paste.check` | `text` | `{categories[]}` | The paste guard: the kinds of secret in text the user is pasting into a chat, each once, in the order `password`, `api_key`, `private_key`, `seed_phrase`, `vault_secret` (empty: none; `vault_secret`: a value saved in the secrets vault). Works with or without a session. Only the first 512 KiB are looked at. Runs on the connection's own paste thread, so a long paste never holds up later calls on the pipe (`discord.regions`): its reply can come after theirs. At most 16 wait; more get `not_ready` at once. The engine says it has it with the `paste_check` capability; the mod holds no pastes without it. The text is never logged, kept or echoed (bad params get a plain `bad_request`), and `Debug` never prints it. Rules: [detection.md](detection.md#paste-guard-detectpaste) |
| `session.prepare` | `{}` | `outputSourceId, outputHwnd` | Ensures the standby output window exists. The mod caches the id so its synchronous Flux interceptor can swap without waiting. |
| `session.start` | `realSourceId, sourceName?, displayBounds?, outputSourceId?, context{kind, guildId?, channelId?}` | `sessionId, outputSourceId, outputHwnd` | Starts capturing the real source into the output window. The app omits `outputSourceId` (kind `standalone`: the output window becomes shareable in any app). A stale `outputSourceId` → `not_ready`. While live, a second call switches the source and keeps the session |
| `session.stop` | `sessionId?` | `{}` | Output window returns to standby (black). Nothing running or another session's id → `no_session` |
| `practice.set` | `enabled, sourceId?` | `{}` | Detection plus preview and highlights without a stream |
| `control.panic` | `on?` (omit to toggle) | `{on}` | Black or freeze, per `stream.panicMode` (default black) |
| `control.pause` | `on?` | `{on}` | "Be right back" card |
| `control.pickHide` | `mode: click/box` | `{}` | Result arrives as a `pickResult` event |
| `control.hideFrontApp` | `page?` | `{added: {kind: app/site/link, value} or null}` | Adds the last non-Discord foreground app (or its site, for browsers) to always-hide. With `page: true`, only the page that browser shows, as a `blockedLinks` entry (`null` when the front window isn't a browser on a web page) |
| `control.clearManual` | `{}` | `{}` | Removes this stream's manual hides |
| `control.preview` | `on?` | `{on}` | Viewer preview window |
| `control.highlights` | `on?` | `{on}` | Private highlight overlay |
| `control.protectionOff` | `minutes?, confirmed?` | `{remainingMs}` | Protection off for `minutes` (1–120, clamped; default `stream.protectionOffMinutes`): nothing is covered until it turns itself back on. Ends with the session. Under Paranoid only with `confirmed: true`, else `bad_request`. Needs a session (`no_session`). Calling it again while off starts the time over. Meanwhile sensing idles and capture stops reading pixels back ([engine.md](engine.md#live-controls)) |
| `control.protectionOn` | `{}` | `{}` | Protection back on now (fine when it's already on). Whatever changed while it was off stays covered until it's been read again |
| `control.reveal` | `{}` | `{}` | Click to reveal: the user clicks one covered thing, on their screen or in the viewer preview, and only that detection shows until it changes. The outcome comes as `revealResult`. Needs a session |
| `control.clearReveals` | `{}` | `{}` | Cover everything revealed again |
| `control.spotlight` | `on?, pick?` | `{on, picking}` | Show only one window or area; everything else in the shared area is curtained (category `spotlight`). `on: false` ends it, `on` omitted toggles. Turning on takes the window in front (`not_ready` when there's none), or with `pick: click/box` lets the user click a window or drag an area (`picking: true`; the outcome comes as `spotlightResult`). Needs a session; ends with it |
| `pause.setImage` | `data` | `{width, height}` | The pause screen's picture: a PNG, JPEG, GIF (first frame) or BMP file as base64 (a `data:` URL is fine), at most 768,000 bytes before encoding (`PAUSE_IMAGE_MAX_BYTES`), so it fits in one line. Read with Windows' own decoder for the format its first bytes name, at most 16,384 px a side and 25 million pixels; shrunk to fit 1920x1080; stored re-encoded as `pause-image.png` next to `config.json` (pixels only, no metadata); sets `stream.pauseImage` (broadcasts `config`). Result: the size used. A bad file (empty, too large, not one of those formats, too many pixels, damaged) → `bad_request`; pictures can't be read on this system at all (an engine built without Windows' imaging) → `unsupported`; a decoder or encoder failure, or the file can't be written → `internal`. On any error the old picture stays |
| `pause.clearImage` | `{}` | `{}` | Deletes the picture and clears `stream.pauseImage` |
| `pause.getImage` | `{}` | `{image, width, height}` | `image`: a small PNG of the picture (base64, at most 480x270) for the app's preview, `null` without one; `width`/`height`: the picture as used |
| `notSure.answer` | `id, choice` | `{outcome}` | Answers the open "not sure" prompt (`Status.notSure`, `id` is its opaque id). `choice`: `keep` (keep it covered; not asked about again while it stays put), `show` (shows that one find like click to reveal: until its pixels change or the session ends) or `keep_all` (it and everything waiting stay covered, unasked). `outcome`: `kept`, `shown`, or `gone` when that prompt isn't open any more (answered elsewhere, timed out, the thing went away, or it can't be shown now); whatever it was about stays covered. Needs a session (`no_session`). Capability `not_sure` |
| `safeStart.check` | `sourceId?, displayBounds?` | `{checkId, clean, complete, windows[{category, count, ids[]}], text[{category, count}]}` | The safe-start check, right before going live: what private things are open on what is about to be shared (as for `session.start`; omitted or a source the engine can't resolve: every screen). `windows`: whole windows of a private kind (password manager, banking or checkout page, chat app, always-hidden app...), `ids` opaque and only for `safeStart.hide` with this `checkId` (never the window being shared; may be fewer than `count`). `text`: things found on screen (a key in a terminal...), by kind. Most important first. Kinds and counts only: never titles, URLs, text or exe names. `complete: false`: sensing didn't answer in time. While idle it takes up to about 1.5 s (it blocks only its own connection); while practising or live it answers at once. No sensing → `not_ready`. Details: [engine.md](engine.md#safe-start-check) |
| `safeStart.hide` | `checkId, ids?` | `{hidden}` | "Hide it": minimize (without activating anything) windows the latest check offered; `ids` omitted: all of them. Each id once, for 10 minutes; another check's id, an old check or an id never offered → `bad_request` and nothing is minimized. A window whose handle now belongs to another process is skipped. `hidden`: how many were minimized |
| `vault.add` | `label?, value` | `VaultEntryInfo` | Save a value in the secrets vault, hidden wherever it appears (`vault_secret`). `value`: 6–4096 characters once trimmed (`VAULT_MIN_CHARS`, `VAULT_MAX_CHARS`); `label`: the user's name for it, trimmed, control characters dropped, at most 64 characters. Too short/long, already saved or a full vault (64 values, `VAULT_MAX_ENTRIES`) → `bad_request`; a vault that couldn't be opened → `not_ready`; saving failed → `internal`. The value only ever travels app → engine: no result, event or log carries it, errors never echo it, `Debug` prints neither field, and the engine wipes it from memory when it's dropped. Vault calls are for the Veil app only (`hello` as `app`); other clients get `unsupported` |
| `vault.list` | `{}` | `{status, entries[], maxEntries}` | `status`: `ready`, `locked` (Windows won't unlock it: another account or PC), `damaged` (not a Veil vault, or broken) or `unavailable` (couldn't be read). `entries` (oldest first, empty unless `ready`): `VaultEntryInfo{id, label, length, matching, addedMs}`. `id`: 16 hex digits; `length`: `short` (6–11 characters), `medium` (12–31) or `long` (32+); `matching`: `full`, `whole_word` (under 8 characters: only where it stands alone) or `exact_only` (mostly symbols); `addedMs`: Unix milliseconds. Never a value or any part of one |
| `vault.remove` | `id` | `{}` | Forget one value. Unknown id → `bad_request`; vault not open → `not_ready` |
| `vault.clear` | `{}` | `{}` | Forget every value and delete the vault file, whatever its status (the only way out of `locked`, `damaged` or `unavailable`) |
| `reports.list` | `{}` | `{reports: ReportSummary[]}` | The stream reports kept on this PC, newest first. Unreadable files are skipped |
| `reports.get` | `id` | `StreamReport` | One report in full. An id that isn't a report's (`<startedAt>-<hex>`) or a report that's gone → `bad_request` |
| `reports.delete` | `id` | `{deleted}` | Deletes one report; `deleted: false` when there was none (a bad id included) |
| `reports.clear` | `{}` | `{deleted}` | Deletes every report (only report files: anything else in the folder stays); how many went |
| `lifetime.get` | `{}` | `LifetimeStats` | The lifetime counter |
| `lifetime.reset` | `{}` | `LifetimeStats` | Starts the counter again from zero (`since` = now) and broadcasts `lifetime` |
| `perf.get` | `{}` | `PerfStats` | The performance meter. Measured at most once a second: calls within a second of the last reading get that reading again. The first reading has `intervalMs: 0` and zero CPU (CPU use needs two readings) |
| `engine.shutdown` | `{}` | `{}` | Turn Veil off: writes `%LOCALAPPDATA%\Veil\off.json` (if that fails: `internal`, and nothing stops), ends any session the fail-closed way, replies, then exits about 150 ms later. While `off.json` exists the engine won't start and no client starts it; opening the Veil app removes it. `app`, `cli` and `test` clients only (others: `unsupported`). Capability `shutdown`. Details: [engine.md](engine.md#turning-veil-off) |
| `lock.status` | `{}` | `LockInfo{set, unlocked, unlockMs?, retryMs?, damaged}` | The PIN lock as this connection sees it. `unlocked` is always true without a PIN; `unlockMs`: time left before this connection locks again (null without a PIN or while locked); `retryMs`: wait after wrong PINs; `damaged`: lock.json can't be read, so everything stays locked |
| `lock.unlock` | `pin, discord?` | `LockAttempt{ok, retryMs?}` | Unlock this connection (`lock.unlock`, 5 minutes after its last guarded call). `discord: true` also unlocks every Discord mod connected now. Wrong PIN → `ok: false` (with `retryMs` once a wait starts); during a wait the PIN isn't checked. Not 4-12 digits → `bad_request`; no PIN set → `bad_request`; damaged lock file → `unsupported` |
| `lock.lock` | `{}` | `{}` | Lock every connection now, and hide again a DM or private channel shown in Discord. Broadcasts `lock` |
| `lock.set` | `pin, oldPin?` | `LockAttempt` | Set a PIN (4-12 digits), or change it (`oldPin` required while one is set, checked like `lock.unlock`). The caller stays unlocked, every other connection is locked. Broadcasts `lock` |
| `lock.clear` | `pin` | `LockAttempt` | Remove the PIN (checked like `lock.unlock`). Broadcasts `lock` |
| `config.export` | `{}` | `{text}` | The settings as a file's text (`{"format":"veil-settings","formatVersion":1,"engineVersion","config"}`, pretty JSON). Never in it: the PIN or its hash, the pause picture, `onboarded`, `stream.pauseImage`, `version` |
| `config.importPreview` | `text` | `ImportPreview{formatVersion, newer, changes[{key, before?, after?}], skipped[]}` | What importing would change, by setting name (`strictness`, `style.kind`; `before`/`after`: list lengths), never values. `formatVersion` 0 is a bare config.json; `newer`: made by a newer Veil. `skipped`: settings this Veil can't use (unknown or invalid), at most 20. Not a settings file, or over `SETTINGS_FILE_MAX_BYTES` (384 KB) → `bad_request` |
| `config.import` | `text` | `Config` (sanitized, saved) | Imports the file (rules below). Broadcasts `config` |

## Events

| Event | Data | When |
|---|---|---|
| `status` | `Status` | On change, and at about 4 Hz while live or practising |
| `health` | `HealthReport` | After checks and when health changes |
| `notice` | `{level, code, message}` | Fail-safe engaged/released, Discord updated, self-test failed, ... |
| `hotkey` | `{action}` | A global hotkey fired (the engine has already acted on it) |
| `pickResult` | `{added}` | Pick mode finished |
| `config` | `Config` | Config saved by any client |
| `discordHideShown` | `{}` | `discord.hideShown` was called; Discord mods hide what they show (others ignore it) |
| `revealResult` | `{outcome, category?}` | A click to reveal finished. `outcome`: `revealed`, `nothing` (nothing hidden there), `not_allowed` (password fields, password managers, always-hidden apps, sites and links, private windows), `unsupported` (whole-window covers, "checking" areas, Discord's own areas, the user's own hides, the Spotlight curtain, things only found in an app's text, an app's text box holding more than the thing clicked) or `cancelled`. `category` is the kind clicked, never its content |
| `spotlightResult` | `{spotlight}` | A spotlight pick finished: `window`, `area` or `window_gone` (the window clicked isn't in sensing's window list yet, or went away: everything is curtained until it is), or null when it was cancelled or found nothing (the spotlight is unchanged then) |
| `reportReady` | `ReportSummary` | A protected stream ended and its report was saved (only with `reports.enabled`; never for practice) |
| `lifetime` | `LifetimeStats` | The lifetime counter changed: a stream ended (with `reports.lifetime`) or `lifetime.reset` |
| `lock` | `{set}` | The PIN lock changed: a PIN was set, changed or removed (also by deleting lock.json), Veil was locked, or Discord was unlocked from the app. Clients ask `lock.status` again |

`Status`: `state (idle/practice/starting/live/stopping), panic, paused, failsafe, hiddenCount, sessionHiddenTotal, byCategory{}, fps, latencyMs, sessionId?, sessionKind?, outputSourceId?, preview, highlights, discordShown?, protectionOffMs?, spotlight?, revealedCount?, notSure?`. `discordShown` (`dm`, `group_dm`, `private_channel` or null) says a DM or private channel the user pressed Show on is on stream right now; null when idle. `protectionOffMs` is how long until protection turns itself back on while it's off (`control.protectionOff`), null otherwise; missing from older engines. While it counts down, a status event goes out each time the whole second changes, besides the 4 Hz ones. `spotlight` is `window`, `area` or `window_gone` (the spotlit window isn't on screen, so everything is curtained) while a spotlight is on, null otherwise. `revealedCount` is how many things the user revealed show right now (0 when idle; missing from older engines). `notSure` is the open "not sure" prompt, or null: `{id, category, more}`, where `id` is opaque and per engine run, `category` the kind of thing Veil hid without being sure it's private, and `more` how many more such things are covered and waiting to be asked about. One prompt at a time; the status changes when it opens, closes or its count changes. Null when idle, while paused or in panic, while protection is off and with `notSure` set to anything but `ask`; missing from older engines. Kind and counts only: never the text, where it is or which app.

Picks (`control.pickHide`, `control.reveal`, `control.spotlight` with `pick`) made on the viewer preview stand for what the preview shows at that spot: the engine maps them to the desktop (`Pipeline::preview_hit`) before using them. A pick on the preview over nothing it shows (letterbox bars, its frame) is cancelled, as is a box with one corner on the preview and one off it.

### `discord.regions` and the gate

Each snapshot carries `gate`: what the mod's DM / private channel gate knows, by kind only (never ids or names). `kind` is `dm`, `group_dm` or `private_channel` when the open channel is one the gate hides, else null; `shown` is true when the user pressed Show on it for this visit. The gate itself is described in [discord-integration.md](discord-integration.md#dms-and-private-channels-the-gate).

`gate` missing or null means the mod isn't measuring (it sends that when a stream or practice ends) or is too old to say. Fail closed: the engine covers that Discord window whole, as `unverified`, until a snapshot with a `gate` arrives. The same cover applies from `discord.attach` (a renderer reload re-attaches) until the first such snapshot, while a Discord client's pipe is gone but its window is still open, and after `discord.hideShown` until the mod reports nothing shown. Regions sent with a `gate` replace the cover.

Each snapshot may also carry `theme`, `dark` or `light`: Discord's own theme as the mod reads it (missing or null when it can't tell, and from older mods). Any other value (say, from a newer mod) counts as unknown: the engine keeps the rest of the message and never rejects it over `theme`. With `style.matchTheme` on, labels and solid blocks on the stream follow it while a protected Go Live from that Discord runs; outside one, or while it is unknown, they follow the app's theme (see `style` below).

`Status.gameInFront` (missing from older engines: read it as `false`): a game is the focused window while protecting or practising. With `game.mode` its moving picture is read less often, and with `game.hideHighlights` the highlight overlay is paused; `highlights` still says what the session's own toggle is.

### Stream reports, the lifetime counter and the performance meter

Kinds, counts and times only: no screen text, titles, URLs, pixels or Discord ids. How the engine builds them, and what each near miss means: [engine.md](engine.md#stream-reports).

- `ReportSummary`: `id, sessionId, sessionKind, startedAt, endedAt, durationMs, hiddenTotal, byCategory{}, heldBack, late`. Times are Unix ms; `id` is `<startedAt>-<sessionId>`.
- `StreamReport`: the summary's fields (with `heldBack` and `late` inside `nearMisses`) plus `version` (`REPORT_VERSION`, 1), `strictness`, `holdbackMs`, `maxDelayMs` and `peakDelayMs` (only with the adaptive delay on: its ceiling and the longest delay it reached), `peakHidden` (the most hidden at once), `timeline{bucketMs, buckets[{hidden{}, heldBack, late, checkingMs}]}` (at most 120 slices of 10 s, 30 s, 1, 2, 5, 10, 15 or 30 min or whole hours), `nearMisses`, `spans[{kind, startMs, durationMs}]` (`kind`: `panic`, `paused`, `protection_off`, `fail_safe`; ms from the start; at most 200) and `spansDropped`.
- `nearMisses`: `heldBack, heldBackByCategory{}, whileChecking, late, lateByCategory{}, lateMaxMs, checkingMs, panic, paused, protectionOff, failSafe` (each `{count, totalMs}`), `reveals, revealsByCategory{}`.
- `LifetimeStats`: `hiddenTotal, byCategory{}, heldBack, streams, protectedMs, since` (`since`: Unix ms of the first counted stream or the last reset, null before either).
- `PerfStats`: `intervalMs` (since the reading before; 0 for the first), `logicalCpus`, `cpuPercent` (share of the whole PC: 100 = every logical CPU busy), `memoryBytes` (working sets), `processes[{kind: engine/app, count, cpuPercent, memoryBytes}]` (the engine, and each connected app with its child processes, such as WebView2), `capturing`, `captureFps`, `outputFps`, `captureMs{p50, p95}`, `composeMs{p50, p95}`, `latencyMs`, `droppedFrames` (this session), `ocrRoundMs` (the average text-reading round since the last reading, or the last one), `ocrRoundsPerSec`. Frame figures are zero when nothing is capturing. GPU use isn't measured.

Notice codes sent by the engine: `failsafe_engaged`, `failsafe_released`, `pipeline_stalled`, `pipeline_recovered`, `component_crashed`, `source_lost`, `mod_selftest_failed`, `discord_updated_restart_needed`, `discord_repaired`, `discord_repair_failed`, `protection_off` (warn), `protection_on` (info), `protection_off_needs_confirm` (warn: the protection-off hotkey under Paranoid), `hotkey_locked` (warn: a protection-off or reveal hotkey while a PIN is set), `discord_show_locked` (warn: a locked Discord tried to show a DM or private channel). Restart-needed and repair-failed notices are re-sent to clients that connect later. Engine behaviour behind these: [engine.md](engine.md).

## Browser extension

The browser extension's native host (`veil-browser-host.exe`) connects with `hello {client: "browser"}`. A `browser` connection may call only these methods (anything else, `hello` aside, is `unauthorized`) and gets no event but `browserActive`. Everything else about it (limits, window matching, what the engine does with a report, privacy): [browser-extension.md](browser-extension.md).

| Method | Params | Result | Notes |
|---|---|---|---|
| `browser.attach` | `browser, browserPid, extensionVersion` | `{active}` | First, once per connection. `browserPid`: the browser process that started the host (the host fills it in). `active`: protecting or practising now |
| `browser.scan` | `blocks[{id, text, before, after, field}]` | `{hits[{block, start, end, category, confidence}]}` | The detectors over page text, with the user's config and secrets vault. Stateless: the engine keeps none of it. Offsets are UTF-16 units into `text`. Over the limits → `bad_request` |
| `browser.page` | `BrowserPage` | — (notification) | What one window's active tab shows (CSS px), and `measuredAt` (the page's `Date.now()` when measured, 0 when not `ready`; the engine vouches only for a fresh report). Older `seq` dropped |
| `browser.gone` | `window` | — (notification) | The window closed: its report is dropped |

| Event | Data | When |
|---|---|---|
| `browserActive` | `{active}` | Protecting or practising started or stopped (to `browser` clients only) |

## PIN lock

Once the user sets a PIN (`lock.set`), the engine refuses the **guarded methods** with `locked` unless the calling connection is unlocked (`lock.unlock`). The list is `GUARDED` in `crates/veil-engine/src/ipc/conn.rs` (mirror: `GUARDED_METHODS` in `protocol.ts`): `config.set`, `config.import`, `control.protectionOff`, `control.reveal`, `control.clearManual`, `pause.setImage`, `pause.clearImage`, `vault.remove`, `vault.clear`, `engine.shutdown`; and `notSure.answer` with `choice: show` (Keep stays open). Everything else stays open on purpose: reading, starting and stopping protection or practice, the Discord mod's reports, everything that only covers more (panic, pause, click to hide, hide the front app, spotlight, hide a shown DM again, cover reveals again, protection back on, preview, highlights, the safe-start check and its Hide it, adding to the secrets vault), and stream reports, the lifetime counter and the performance meter. A test fails when a new method isn't classified.

- Unlocking is per connection and lasts 5 minutes after that connection's last guarded call; `lock.lock` locks every connection. A connection that closes forgets its unlock; an engine restart locks everyone.
- A Discord mod's Show is guarded too: a `discord.regions` gate with `shown: true` from a locked Discord connection isn't honoured. The engine covers that window as after `discord.hideShown`, broadcasts `discordHideShown` and sends the `discord_show_locked` notice. Discord never asks for the PIN: its locked buttons open the Veil app (`--page unlock`), which unlocks with `discord: true`.
- Hotkeys for guarded actions (protection off while it's on, click to reveal) don't act while a PIN is set; they send `hotkey_locked`.
- Wrong PINs: 3 free tries, then a wait of 30 s doubling with each wrong PIN up to an hour, shared by every connection, kept in the lock file so a restart doesn't reset it.
- The PIN is kept only as an Argon2id hash (19 MiB, 2 passes, random 16-byte salt) in `lock.json` ([engine.md](engine.md#pin-lock)). It travels only in `lock.unlock`, `lock.set` and `lock.clear` params; it's never in a result, an event, an error or a log, `Debug` prints nothing of it, and the engine wipes it from memory after use.

### Settings files

`config.import` merges the file into the current settings: a setting the file lacks keeps its current value; one this Veil doesn't know or can't read is skipped (a list keeps the entries it can read); `categories` is taken whole. `onboarded`, `stream.pauseImage` and `version` never change. The result is sanitized like `config.set`. A file whose `formatVersion` is newer than this engine's (1) still loads, with `newer: true`. Nothing in a file is ever logged or echoed in an error.

## Config

`Config` is `crates/veil-core/src/config.rs` (mirror: `mod/src/shared/config.ts`). Every field has a default, so older or partial files load, and `config.set` returns the sanitized copy. Most fields are documented on the struct. The highlight overlay, heads-up notes and app text settings are below.

### `notSure`

What happens to text Veil isn't sure about: a find whose confidence is in the band just below the strictness threshold (Balanced 0.45 to 0.6, Paranoid 0.25 to 0.35, none under Relaxed; `Strictness::not_sure_floor`, mirrored by `NOT_SURE_FLOOR`). `ask` (default): it's covered, and the user is asked to keep it hidden or show it (`Status.notSure`, `notSure.answer`). `hide`: covered, never asked. `off`: left visible, as before not-sure prompts. Older files without the field load as `ask`. Only text finds (OCR and app text) have a band; window, Discord and manual covers are unchanged.

### `categories`

A map from category wire name (`Category`, snake_case, e.g. `"email"`, `"lobby_code"`) to on/off. A missing key means the category's default (`Category::on_by_default`, mirrored by `categoryOnByDefault` and `DEFAULT_OFF`): on, except `ssh_public_key`, which starts off, and `qr_code`, on only under Paranoid (below). The app stores only what differs from the default (`false` for an on-by-default category switched off, `true` for `ssh_public_key` switched on). Always-on categories (`manual`, `unverified`, `blocked_app`, `blocked_site`, `private_window`, `spotlight`, `vault_secret`) ignore their key. `vault_secret` (last in the list) only ever finds values the user saved in the secrets vault (`vault.add`), so it is on whenever the vault holds any, at every strictness. New categories are added at the end of the list; their group (`CategoryGroup`, now including `gaming`) picks the colour and icon in `by_group` highlights.

### `style`

How hidden things look to viewers.

| Field | Values | Default |
|---|---|---|
| `kind` | `blur`, `solid`, `pixelate` | `blur` |
| `color` | `#rrggbb`, solid blocks (anything else becomes the default) | `#1e1f22` |
| `label` | "Hidden by Veil" label on hidden areas | `true` |
| `labelShowsType` | the label names the type ("Hidden by Veil · Email") | `true` |
| `blurStrength` | 1–5: blur strength, and pixelate's narrowest block | 3 |
| `byType` | map of category → style, e.g. `{"password": "solid", "email": "blur"}`; types not listed use `kind` | `{}` |
| `matchTheme` | labels and solid blocks follow a light or dark theme instead of `color` | `false` |

With `matchTheme` the theme is Discord's during a protected Go Live (the `theme` its mod sends with `discord.regions`), otherwise the app's `app.theme` (`system` follows Windows' app mode, dark when that can't be read). Dark: `#1e1f22` blocks, a dark pill with light text (the classic label). Light: `#e3e5e8` blocks, a white pill with dark text. With it off, nothing follows a theme: blocks are `color` and labels the dark pill. How each style is drawn: [capture.md](capture.md#compositor).

### `viewer.overlay`

How the private highlight overlay on the user's own screen looks and when it shows. It never changes what viewers see. Sizes are pixels at 100% display scale (multiplied by each monitor's scale).

| Field | Values | Default |
|---|---|---|
| `show` | `always` (protecting and practice), `practice_only`, `never` | `always` |
| `style` | `outline`, `corners`, `underline`, `tint`, `glow`, `stripes`, `blocks`, `dots` | `dots` |
| `colorMode` | `single` (everything in `color`), `by_group` (a colour per category group, "checking" amber) | `by_group` |
| `color` | `#rrggbb` (anything else becomes the default) | `#56b4e9` |
| `opacity` | 20–100 (%) | 90 |
| `thickness` | 1–8 px | 2 |
| `roundness` | 0–20 px | 6 |
| `padding` | 0–16 px | 2 |
| `unverified` | `dashed`, `dimmer`, `same`, `hidden` (how areas not checked yet look) | `dashed` |
| `labels` | `off`, `tag` (category name), `icon` | `icon` |
| `animation` | `none`, `fade`, `pulse` (new highlights; pulse is a fade under reduce motion) | `pulse` |
| `colorBlindSafe` | `true`: `by_group` uses a palette that stays apart with colour blindness, and every highlight gets a small mark whose shape says its kind ([capture.md](capture.md#highlight-overlay-styling)). Older configs load with it off | `false` |

Out-of-range numbers are clamped. The defaults are the Pins preset, coloured by kind (`by_group`). Presets (`OverlayPreset`: classic, minimal, soft, bold, underline, redacted, mirror, pins) set `style`, `opacity`, `thickness`, `roundness`, `padding`, `unverified`, `labels` and `animation` together and leave colour, `show` and `colorBlindSafe` alone; they are not stored.

**When highlights start on** (`ViewerConfig::highlights_start_on`): practice shows them unless `show` is `never`. A protected session shows them when `show` is `always` and `viewer.highlights` is on (the older switch; the app writes `highlights = (show == always)`). `control.highlights` and the highlights hotkey flip them for the current session only. Changing either setting mid-session applies it at once and replaces a hotkey toggle. `Status.highlights` is whether they are on for the current session (or would start on, when idle).

### `viewer.headsUp`

`true` (default) or `false`. Heads-up notes: a small note on the user's own screen (excluded from capture, never takes focus) when Veil starts hiding a password manager, an authenticator app, a banking or payment page, an always-hidden app or site, a login QR code (the QR login warning), or a notification popup. Protecting and practice; rate-limited by the engine (see [engine.md](engine.md#heads-up-notes)). Older config files without the field load with it on. No IPC message carries a note.

### `discord`

| Field | Values | Default |
|---|---|---|
| `autoProtect` | Go Live swaps in Veil's protected window | `true` |
| `streamControls` | the shield badge and Veil buttons in Discord's stream controls | `true` |
| `allowShow` | a hidden DM or private channel gets a Show button in Discord, for that visit only; off keeps them hidden (and hides one that is shown) | `true` |
| `privateChannels` | `[{id, name}]`: server channels hidden whole while streaming (unless shown for that visit), and threads inside them | `[]` |
| `pasteGuard` | ask before pasting a password, key or token, private key, seed phrase or secrets-vault value into a Discord message box (`paste.check`) | `true` |
| `muteSoundsLive` | silence Discord's own sounds (message pings, joins, leaves) while live, with Streamer Mode's "Disable Sounds" (Streamer Mode is turned on for the stream too) | `false` |
| `qrLoginWarning` | warn when Discord's "Log in with QR code" or a login link (`discord.com/ra/...`) is opened while live or practising; a login link asks first | `true` |

`privateChannels` is the only place picked channels are stored: `id` is Discord's channel id (digits only; anything else is dropped), `name` is what the Veil app shows for it (up to 200 characters, may be empty; the Discord mod fills in `#channel (Server)` when picking from the channel menu). Duplicate ids keep the first entry; the list holds at most 500. Neither field ever appears in logs, errors or `Debug` output. Older config files without these fields load with the defaults. DMs need no list: whether DMs are hidden at all is the `discord_dms` category, and private channels the `discord_private_channel` category. Friend requests and the notes you wrote on people are the `discord_friend_request` and `discord_note` categories (Discord DOM regions, below).

### Live control settings

| Field | Values | Default |
|---|---|---|
| `hotkeys.protectionOff` | hotkey string: protection off for `stream.protectionOffMinutes`, or back on (refused under Paranoid) | `""` (unbound) |
| `hotkeys.spotlight` | hotkey string: spotlight the window in front, or end the spotlight | `""` (unbound) |
| `hotkeys.reveal` | hotkey string: click a covered thing to reveal it just this once | `""` (unbound) |
| `stream.protectionOffMinutes` | 1–120: how long protection stays off when no time is given (hotkey, tray, Discord) | 5 |
| `stream.pauseDetail` | a smaller second line under `stream.pauseText` on the pause screen, up to 200 characters | `""` |
| `stream.pauseImage` | the pause screen shows the user's image (`pause.setImage`) | `false` |

The three hotkeys start unbound: binding one by default would take that key from every other app, and a stray press of the protection-off key must not uncover a stream. `stream.pauseImage` only says whether to show the image; the image is `pause-image.png` next to `config.json`, written only by the engine after it checked it (`pause.setImage`), so `config.set` can't point the engine at any other file. With the field on and no file, the pause screen is text only. Older config files without these fields load with the defaults.

The `spotlight` category is the Spotlight curtain: always on, never counted in `hiddenCount` or `byCategory`, label "Spotlight".

### `stream.adaptiveDelay` and `stream.maxDelayMs`

| Field | Values | Default |
|---|---|---|
| `stream.holdbackMs` | 0–1000: how long frames wait before viewers see them. With `adaptiveDelay` on, the shortest delay | by strictness: 50 / 100 / 200 |
| `stream.adaptiveDelay` | move the delay up while checks take longer than `holdbackMs` (a busy PC, a long page being read) and back down once they're quick again, between `holdbackMs` and `maxDelayMs`. It measures how long changed content waits for its check; it costs nothing extra | `true` |
| `stream.maxDelayMs` | `holdbackMs`–1000: the longest the adaptive delay may grow to. Stored clamped to that range | 400 |

How the delay moves is in [capture.md](capture.md#adaptive-delay). The delay in use shows in `Status.latencyMs` (it includes it). Older config files without the fields load with the defaults, so the delay becomes adaptive after an update; `holdbackMs` keeps its meaning as the shortest delay.

### `stream.safeStart` and `stream.holdUntilClean`

| Field | Values | Default |
|---|---|---|
| `stream.safeStart` | the safe-start check before going live: starting protection in the app and Go Live in Discord run `safeStart.check` first and ask when something private is open ("Hide it", "Go live anyway", Cancel) | `true` |
| `stream.holdUntilClean` | with `safeStart`: wait to go live until a check comes back clean (checked again every 2 s, at most 60 s, then it goes live anyway), the user goes live anyway or cancels | `false` |

The engine only answers the checks; the clients decide when to ask (`mod/src/shared/safeStart.ts`, shared by the app and the mod). It's a warning, never the protection: anything slow or broken goes live, protected as usual. Older config files without the fields load with the defaults.

### `scanning.readAppText`

`true` (default) or `false`. Read on-screen text straight from apps through UI Automation (browser pages, Electron apps that expose their text, native text boxes) as a second text source next to OCR. Its covers come as their own candidate source and never remove OCR's. It needs `scanning.uia`: with `uia` off nothing is read whatever this says, and the app shows the switch disabled. Turning it off mid-session withdraws its candidates at once. Older config files without the field load with it on. The engine reports the reader as the `sense.uia_text` health check, and only counts and timings ever leave the reader (see [sensing.md](sensing.md#reading-app-text)).

### `blockedLinks` and `hidePrivateWindows`

`blockedLinks` (list, default empty) sits next to `blockedSites`: one page or one part of a site to cover whole in any browser, like `mail.example.com/mail/u/1` or `github.com/org/private-repo`. `config.set` stores each entry without its scheme, user info, port, `www.` or trailing slash, host lowercased, path, query and fragment as typed (`veil_core::links::normalize_link`), drops empty and duplicate entries, and keeps at most 500. Entries can be up to 1000 characters; a longer one loses its fragment, then its query, then path segments from the end, so it only ever gets broader. Matching rules are in [detection.md](detection.md#blocked-links-linksrs). Pages it covers count as `blocked_site`.

`hidePrivateWindows` (default `false`): cover private browser windows (Chrome Incognito and Guest, Edge InPrivate, Firefox and Brave private windows) whole while protecting, as `private_window`. A browser window whose mode isn't known yet is covered too (as `unverified`, "Checking") until it is. How each browser is told apart is in [sensing.md](sensing.md#private-browser-windows).

Older config files without these fields load with the defaults. Both are user data like `blockedSites`: they appear in `Config` and in nothing else.

### `categories`: QR codes

`categories` maps a category to `true`/`false`; a missing key means the category's default. Every category defaults to on except `qr_code` ("all other QR codes"), which defaults to on only while `strictness` is `paranoid` (`Category::on_by_default`, mirror `categoryOnByDefault`). An explicit `true` or `false` wins at every strictness. The app stores `qr_code` whenever the user flips its switch (or its group's), so a choice made under one strictness stays under another; a user who never touched it follows Paranoid on and off. Other categories are stored only when they differ from their default. `login_qr` (login and device-link QR codes, and any QR code Veil couldn't read, which may be one) defaults to on. When `login_qr` is off and `qr_code` is on, a login code is still covered, as `qr_code` (`Category::fallback`, mirror `CATEGORY_FALLBACK`). Both are found from pixels by veil-sense (see [sensing.md](sensing.md#qr-codes)); only the category ever crosses the pipe, never what a code holds.

### `performance`

How much work the engine does while it protects. None of these turn a check off; they bound how often work is repeated. Older config files without the section load with the defaults. All three apply to a running session at once.

| Field | Values | Default |
|---|---|---|
| `maxFps` | 0 (follow the display) or 10–240: the most frames per second captured, checked and shown on the protected output | 60 |
| `motionCheckMs` | 0–2000: how often text inside constantly moving pictures (video, games, animations) is read again while they keep moving; 0 reads every change. Content that holds still, typing, scrolling, new windows and everything inside a pending area are always read at once (see [architecture.md](architecture.md#temporal-model-when-in-doubt-hide)) | 500 |
| `ocrThreads` | 0 (automatic: a quarter of the CPU's threads, between 1 and 3) or 1–4 text recognition threads | 0 |

Out-of-range numbers are clamped (`maxFps` 1–9 becomes 10).

### `game`

Games and moving pictures. Older config files without the section load with the defaults; all three apply to a running session at once. Reading less only ever applies to tiles whose pixels prove a moving picture, wholly inside the game's or a video window's visible part (nothing drawn over it), outside pending areas and covers, and never under Paranoid (see [capture.md](capture.md#analysis-frames)).

| Field | Values | Default |
|---|---|---|
| `mode` | Game mode: while a game is the focused window, its moving picture is read every 2 s instead of every `performance.motionCheckMs` (no change when that is already 2 s or more, or 0 = every change). Text that moves with the picture can take up to about 2.15 s to be covered; text that comes to rest on it (chat, a killfeed) is read about four frames after it appears | `false` |
| `hideHighlights` | While a game is the focused window, the highlight overlay is paused (with or without `mode`). The user's own screen only | `true` |
| `skipMovingPictures` | Skip videos and gameplay: a playing video (a block of moving picture at least 192×128 px the pixels prove) and the focused game's moving picture aren't read while they keep moving, only once they hold still. Text that moves with them can reach viewers unchecked; text that comes to rest on them (subtitles, chat) is still read about four frames after it appears | `false` |

### `reports`

Stream reports and the lifetime counter. Older config files without the section load with the defaults.

| Field | Values | Default |
|---|---|---|
| `enabled` | save a report when a protected stream ends (`reportReady`); off keeps the reports there are | `true` |
| `keep` | 1–200: reports kept; the oldest go first, at once when it's lowered | 20 |
| `lifetime` | add each stream to the lifetime counter | `true` |
| `discordSummary` | the Discord mod shows a short summary when a Go Live ends (with `enabled`) | `true` |

### `app`

The Veil app's own preferences. The engine stores them and sends them back; only the app acts on them (see [app.md](app.md)). Older config files without a field load with its default.

| Field | Values | Default |
|---|---|---|
| `theme` | `system`, `dark` or `light` | `system` |
| `reduceMotion` | `true`, `false`, or `null` to follow Windows | `null` |
| `launchAtLogin` | start the app in the tray at sign-in | `true` |
| `closeToTray` | closing the window keeps Veil in the tray | `true` |
| `autoUpdate` | the app checks GitHub for a newer signed release, downloads it and installs it when Veil next restarts, never during a stream ([app.md](app.md#updates)). Off: the app makes no update check at all. Missing from older engines: treat as `true` | `true` |

## Privacy rules for the protocol

No message ever contains screen text, window titles, URLs or pixels (`safeStart.check` answers with kinds, counts and opaque per-check window ids). Three exceptions, all user-owned settings data: `Config` (the user's own word lists and rules, and the Discord channels they picked as private; also as a settings file's text in `config.export`, `config.importPreview` and `config.import`, never logged, `Debug` shows its length only), `control.hideFrontApp` results (an exe name, domain or page link the user just chose to block), and the pause picture the user chose (`pause.setImage`, `pause.getImage`; never logged, and `Debug` shows its length only). The `paste.check` request carries text the user is pasting, from the Discord mod to the engine on this PC only; its answer is categories only, and nothing about the text is logged or kept. `vault.add` carries a secret value from the Veil app to the engine only: nothing ever sends it back (`vault.list` and `vault.add` answer with ids, labels, length classes and dates), and the vault's labels go only to the app. The Discord gate is reported by kind only (`gate`, `discordShown`): which DM or channel is open never leaves Discord. "Not sure" prompts carry an opaque id, a kind and a count only (`Status.notSure`, `notSure.answer`); which thing it is shows only on the user's own screen (the highlights, the viewer preview). Stream reports, the lifetime counter and the performance meter hold kinds, counts and times only, and stay on this PC. A PIN is only ever in the params of `lock.unlock`, `lock.set` and `lock.clear`, from the Veil app to the engine on this PC.

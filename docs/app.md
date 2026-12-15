# The Veil app

`Veil.exe` is the main UI for everything Veil does. It's a Tauri 2 app: a Rust backend (`app/src-tauri`, crate `veil-app`) and a React frontend (`app/src`) running in WebView2. It's a client of the engine's pipe, the same as the Discord mod. It never protects anything itself: when the engine isn't running, the app says so and tries to start it.

## Layout

```
app/
  index.html, vite.config.ts, vitest.config.ts, aliases.ts
  public/                  veil.svg, practice-sheet.html
  src/
    main.tsx               picks the Tauri or mock transport, mounts <App>
    App.tsx                shell, page switch, panic frame, launch intents
    engine/                types, Tauri transport + host, mock engine + mock host
    store/                 VeilStore, React bindings, config edit helpers, view-model (derive.ts)
    lib/                   hotkey grammar, copy, motion presets, appearance, nav, integrations hook,
                           overlayStyle (mirror of veil-capture's overlay paint model, for previews),
                           hideStyle (mirror of veil-core's palette and pixelate, for previews),
                           announce (screen reader announcements), focus and roving (keyboard helpers),
                           thumbnails (the source picker's live pictures)
    components/ui/         design system primitives (button, switch, segmented, slider, dialog...)
    components/home/       hero, source picker, share guide, live numbers, live controls
    components/overlay/    highlight overlay preview (OverlayStage canvas, animated OverlayPreview)
    components/reports/    report list and detail, timeline chart, Home's report, counter and performance cards
    components/browsers/   the browser extension list and its add steps (Browsers page and setup)
    components/shell/      title bar, sidebar, toasts, announcer (live regions), save indicator, mock menu
    components/            shared feature pieces (category groups, hide style, hotkey recorder...)
    pages/                 Home, Reports, Protection, Rules, Vault, Safety, Appearance, Highlights, Hotkeys, Integrations, Browsers, General, Performance, Security, Privacy
    pages/welcome/         the one-minute setup
    styles/index.css       tokens, theme, Tailwind v4 setup
  test/                    vitest (store, config edits, derive, hotkeys, mock, overlay style and settings, reports,
                           announcements; a11y.test.tsx renders the app in jsdom for axe and keyboard checks)
  src-tauri/               Veil.exe
```

Protocol and config types aren't redefined here. `@shared/*` is an alias for `mod/src/shared/*`, so the app and the mod share one copy of `protocol.ts` and `config.ts`.

## Running it

```powershell
pnpm install
pnpm dev:app                          # tauri dev: Vite on :1420 + a debug Veil.exe
pnpm --filter @veil/app dev:web       # the UI alone in a browser, on the mock engine
pnpm --filter @veil/app typecheck
pnpm --filter @veil/app test
pnpm --filter @veil/app build         # -> app/dist
cargo build -p veil-app --release     # -> target/release/Veil.exe, with app/dist embedded
cargo test -p veil-app
cargo clippy -p veil-app --all-targets -- -D warnings
```

`cargo build` embeds `app/dist` because `veil-app`'s default feature is `custom-protocol`, so build the frontend first (the root `pnpm build` does them in order). `tauri dev` passes `--no-default-features` so the debug build loads from Vite instead. A placeholder `dist/index.html` is generated if the folder is missing, so `cargo check --workspace` works on a fresh clone.

For dev runs against a real engine, set `VEIL_HOME` to a scratch folder for both processes. The app then reads `engine.json` and `install.json` from that folder, writes its logs to `VEIL_HOME\logs`, never writes the launch-at-login Run key, and refuses to change Discord installs (code `sandboxed`). The engine the app starts inherits the variable.

### Mock engine

Outside Tauri, or with `?mock` in the URL, the UI runs on an in-memory `MockEngine` (`src/engine/mock.ts`) that implements the same methods and events as the real one: sources, sessions, practice, panic, pause, preview, pick-to-hide, protection off (with its countdown), spotlight, click to reveal, the pause picture (kept as sent; it can't decode), the safe-start check (it finds what `safeStartFinds` says, nothing by default; "Hide it" takes windows off that list), secrets vault (in memory only; like the engine it never sends a value back), rules, health, ticking stats, stream reports and the lifetime counter (a report when a stream stops, `reportReady` and `lifetime` events; `?mock=onboarded` starts with two past reports and 214 leaks), and a made-up performance meter. URL options:

- `?mock=onboarded` skips setup. `?mock=nodiscord` hides the fake Discord installs.
- `?page=<name>` opens a page. `?welcome` opens setup.

A flask button in the title bar (mock only) pushes the UI into states that are hard to reach by hand: a simulated Discord Go Live, a DM shown on stream from Discord (for Hide again), a panic hotkey, the safety cover, a health problem, a vault locked to another account or PC, engine disconnects or missing, "run setup again", **Update ready** (a check finds version 0.2.0 and downloads it), **Update check fails** (a network error) and **What's new**. The mock host's updater (`src/engine/mockHost.ts`) finds nothing until asked, and its Restart now refuses with `busy` unless the mock engine is idle, like the real one. Mock state survives a reload (sessionStorage).

## Backend (`app/src-tauri`)

| Module | Does |
|---|---|
| `main.rs` | builder, single instance, window setup, close to tray |
| `args.rs` | `--page <name>`, `--welcome`, `--tray` |
| `engine.rs` | pipe client: connect, hello, calls, events, reconnect, spawn |
| `engine_path.rs` | where `veil-engine.exe` is |
| `framing.rs` | NDJSON line buffer (1 MiB max per line) |
| `paths.rs` | per-user paths, or `VEIL_HOME` |
| `power.rs` | Veil off and on: `off.json`, a start at login while off, opening Veil turns it on (see [Turning Veil off](#turning-veil-off)) |
| `tray.rs` | tray icon, tooltip and menu as a pure function of status |
| `prefs.rs` | close to tray, launch at login, what the tray shows (panic mode, Paranoid, protection-off minutes) |
| `integrations.rs` | Discord installs through `veil-inject` |
| `update/` | the updater (see [Updates](#updates)): `mod.rs` schedule, status and restart, `check.rs` one check and download, `http.rs` WinHTTP with GitHub-only redirects and size caps, `pending.rs` `updates\pending.json` |
| `thumbnails/` | the source picker's live pictures (see [Source picker](#source-picker)): `mod.rs` ids, sizes, budget and the command, `win.rs` GDI, `PrintWindow` and WIC |
| `win.rs` | `WDA_EXCLUDEFROMCAPTURE`, Windows build, shell open |
| `logging.rs` | daily `app.log` in the logs folder, `RUST_LOG` filter (default `info`) |

### Startup

The window is created hidden. The frontend calls `app_ready` after its first paint, and the window is shown then (unless launched with `--tray`), so it never flashes blank. Before that the backend excludes the window from capture and applies Mica on Windows 11 (build 22000+); older builds get a solid background.

First of all, while Veil is turned off a start at login (`--tray` alone) ends at once, before any window or tray icon; any other launch turns Veil back on (see [Turning Veil off](#turning-veil-off)).

Before any of that, a downloaded update waiting for a restart is installed when Veil isn't streaming: the app starts the installer and quits without opening a window (see [Updates](#updates)).

A second launch focuses the running instance and forwards its `--page`/`--welcome` as a `navigate` event. Page names: `home` (also `dashboard`, `live`), `reports` (also `report`), `protection` (What to hide), `rules`, `vault` (also `secrets`), `safety` (Stream safety, also `stream-safety`), `appearance` (Hide style), `highlights` (On your screen, also `overlay`), `hotkeys`, `integrations` (Discord & apps, also `discord`), `browsers` (also `browser`, `extension`), `general` (also `settings`), `performance` (also `games`), `security` (PIN & backup, also `pin`, `backup`), `privacy` (also `about`). The Discord mod's "Open Veil" buttons use these.

### Engine connection

1. Read `engine.json` for the pipe name and token. If it's missing or the pipe doesn't answer, start the engine, then retry with backoff (250 ms doubling to 5 s).
2. The engine is looked up in this order: `enginePath` from `install.json`, `veil-engine.exe` next to `Veil.exe`, then (debug builds only) `target\release` or `target\debug` above the app. It's started detached, with no console, at most once every 10 s.
3. Send `hello` with client `app` and the token. Calls time out after 15 s.
4. While connected, every engine event is forwarded to the frontend as-is.

The frontend sees one of five connection states: `connecting`, `connected`, `disconnected` (with a plain-English reason), `engine_missing` and `off` (Veil is turned off: the engine isn't started, and the loop only looks once a second for it being turned on). For the first 8 s it stays `connecting` so a normal startup doesn't flash an error.

### Commands and events

| Command | Purpose |
|---|---|
| `engine_call(method, params)` | any engine method; rejects with `{code, message}` |
| `engine_connection` | current connection info |
| `launch_intent`, `app_ready` | launch arguments; show the window |
| `app_info` | version, Mica on, debug build |
| `set_theme(theme)` | window theme and Mica variant |
| `integrations_list`, `integrations_set_enabled`, `integrations_repair`, `integrations_restart_discord` | Discord installs |
| `integrations_browser`, `integrations_browser_connect`, `integrations_browser_store(id)` | The browser extension: `{available, registered, browsers, folder}`: the extension and its host ship with this copy, every Chromium browser can start the host, the Chromium browsers used here with Veil's extension in each (`missing`, `off` or `on`, read from their profiles' preference files by `veil_inject::browser::find_browsers`; read only, so a `VEIL_HOME` run sees them too), and the extension's folder for Load unpacked. Connect registers the host again (`veil_inject::browser::register_host`); refused as `sandboxed` in a `VEIL_HOME` run, since the keys are the real `HKCU` ones. Store opens Veil's store page in that browser, and is `not_found` until Veil is listed ([browser-extension.md](browser-extension.md#store-listings)) |
| `open_test_sheet`, `close_test_sheet` | practice sheet (see below) |
| `send_test_notification` | practice: a real Windows notification with fake text |
| `open_external(target)` | `github`, `logs_folder`, `config_folder` or `browser_extension_folder` (the built extension next to the engine, or a dev checkout's `browser\dist`, selected in Explorer so it can be dragged onto a browser's extensions page) only |
| `settings_file_save(text, suggestedName)` | Windows' save dialog (owned by the main window, kept out of captures), then writes the engine's export there; resolves the file name or null (cancelled). `suggestedName` is reduced to a plain `*.json` name |
| `settings_file_open` | Windows' open dialog (same), reads the file (384 KB at most, UTF-8); resolves `{name, text}` or null. The path is never logged or returned |
| `source_thumbnails(ids, maxWidth)` | live pictures for the source picker: `[{id, image}]`, `image` a JPEG `data:` URL or null (no picture). Ids not reached within the time budget are left out. `busy` while the previous call runs, `unsupported` off Windows. See [Source picker](#source-picker) |
| `update_status` | the updater's status: `{current, supported, state, version, percent, error, checkedAt}` |
| `update_check` | Check now (works with automatic updates off); answers at once, progress comes as `update-status`. `not_ready` when this copy doesn't update itself |
| `update_restart` | install the ready update and quit; the installer opens Veil again. `busy` ("Finish your stream first.") while a session is open, `not_ready` without a ready update, `failed` when the installer couldn't start or the download no longer verifies (it's deleted and downloaded again) |
| `quit_app` | quit (the engine keeps running) |
| `turn_off` | finish turning Veil off and quit: the frontend has asked the engine with `engine.shutdown`, which marks Veil off; with no engine connected the app writes `off.json` itself. `busy` while the engine is still connected and Veil isn't marked off, `internal` when the marker couldn't be written (Veil stays on) |
| `turn_on` | turn Veil back on while the app is open (removes `off.json`; the engine starts within a second) |

Events: `engine-event` (raw engine event), `engine-connection` (connection info), `navigate` (page from a second launch; `unlock: "discord"` for `--page unlock`, `unlock: "tray"` when a tray action was refused with `locked`), `update-status` (the updater's status, on every change), `turn-off-request` (the tray's Turn Veil off…: the app shows its confirm dialog).

`--page unlock` (Discord's buttons while Veil is locked) opens Home with the PIN prompt, which then unlocks Discord's connections too (`lock.unlock` with `discord: true`); `--page security` opens PIN & backup. The file dialogs run on a thread of their own with COM; a thread-local CBT hook sets `WDA_EXCLUDEFROMCAPTURE` on each dialog window as it's created and activated (`dialog.rs`).

Only the `main` window has a capability, and `withGlobalTauri` is off.

### Tray

The icon has four states (idle, protecting, paused, panic) and a tooltip that says what's happening. Menu: Open Veil, Start/Stop protecting (or Stop practice), Panic, Pause, protection off, Turn Veil off…, Quit Veil. Turn Veil off… opens the window and asks there (see [Turning Veil off](#turning-veil-off)). While protecting, the protection item says "Turn protection off for N min" (`stream.protectionOffMinutes`) and calls `control.protectionOff`; while it's off, the icon is the amber paused one, the tooltip counts down ("Protection off, back on in 4:32") and the item is "Turn protection back on". Under Paranoid the item is "Turn protection off…" and opens the app on Home, where the user confirms (the tray can't ask). `prefs.rs` keeps strictness and the default minutes from each config the engine sends. "Start protecting" uses the source of the last session started through this `Veil.exe`, or the primary monitor. Left click opens the window.

### Close to tray and launch at login

Both follow `config.app`, applied only from a config the engine sent. Closing the window hides it while `closeToTray` is on. The Run key is left alone until the one-minute setup is finished (`onboarded`): setup's last step asks ("Start Veil with Windows", on by default). Launch at login writes `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` value `Veil` = `"<path>\Veil.exe" --tray`. Debug builds skip the registry unless `VEIL_DEV_LOGIN_ITEM=1`, and sandboxed runs always skip it.

### Turning Veil off

Two ways to stop, for different needs. **Quit Veil** closes the app and tray icon only: the engine keeps running, so a Go Live in Discord is still protected. **Turn Veil off** (General, the tray, and Home while the engine can't be reached) stops everything, so nothing of Veil runs while the user plays a game: no engine, no protected window or overlays, no tray icon, no hooks, and nothing an anti-cheat could take for an overlay.

1. A dialog asks first (`components/TurnOffDialog.tsx`, opened with `askTurnOff()` or the tray's `turn-off-request`). It says everything closes and stays off until Veil is opened again, that Discord's Go Live then shares the screen as it is, and, while a stream runs through Veil, that viewers stop seeing the screen.
2. `turnVeilOff` (`lib/power.ts`) calls `engine.shutdown` when connected. It needs the PIN when Veil is locked: the usual PIN prompt comes up, and cancelling it leaves Veil on. The engine writes `off.json`, ends any stream (the protected window closes, so viewers get nothing, never the raw screen) and exits ([engine.md](engine.md#turning-veil-off)).
3. Then `turn_off`: the app writes `off.json` itself if no engine was connected to do it, and quits without showing the window again.

While `off.json` is there nothing starts Veil: the start at login exits at once, the app (if it's open) doesn't start the engine, the engine exits if something starts it anyway, and the Discord mod doesn't start it either ([discord-integration.md](discord-integration.md)). It survives a restart of the PC. **Opening Veil** (any launch but `--tray` alone, the Discord mod's Open Veil buttons included) removes it and Veil starts as usual. If the app is open while Veil is off (the marker couldn't be removed, say), Home and the settings pages say "Veil is off" with **Turn Veil on** (`turn_on`). A fresh install turns Veil on; an update leaves it as it was, and uninstalling removes the marker.

### Updates

The installed app keeps itself up to date from GitHub Releases. It's the only network code in Veil ([AGENTS.md](../AGENTS.md) rule 2, [PRIVACY.md](../PRIVACY.md)). The rules that don't touch the network or the disk (the manifest, allowed URLs, the version rule, the signature) are in `crates/veil-update`; the app does the rest in `src-tauri/src/update/`.

**Who checks.** Only an installed release build: not a debug build, not a run with `VEIL_HOME` set, and not a copy that isn't the one `install.json` names (or a dev install). Those report `supported: false` and never connect.

**When.** With `app.autoUpdate` on (the default), about a minute after the app starts and then every 6 hours. Check now on General checks once whatever the setting says. Turning the setting on schedules a check a minute later.

**One check.**
1. GET `https://github.com/cduke0/veil/releases/latest/download/latest.json` (64 KB at most) with User-Agent `Veil-Updater`, nothing else about the user or PC. `releases/latest` only ever means the newest **published, non-prerelease** release.
2. WinHTTP, TLS 1.2 or 1.3 only, no cookies, no stored credentials, 15 s to connect and 30 s per read. Redirects are followed by hand, at most 5, and only to `github.com`, `objects.githubusercontent.com`, `release-assets.githubusercontent.com` and `github-releases.githubusercontent.com` over https.
3. The manifest is `{version, url, sha256, signature, notes?}`. It's used only if its version is strictly newer than this build (never a downgrade or the same version), its `url` is an `.exe` under `https://github.com/cduke0/veil/releases/download/<tag>/`, and its Ed25519 signature over `veil-update\n<version>\n<sha256 hex>` checks out against the public key compiled into the app (`veil_update::RELEASE_PUBLIC_KEY`).
4. The installer downloads to `updates\VeilSetup-<version>.exe.part` (200 MB at most, also enforced while reading), hashed as it arrives. If the SHA-256 matches, it's renamed and `updates\pending.json` is written; any other file is deleted. On any failure the download is deleted and only the kind of error is logged and shown: `network`, `server`, `invalid`, `untrusted`, `too_large` or `disk`.
5. A check that finds no newer version also drops a pending update the newest release no longer names (it was withdrawn).

**Installing.** Restart now (in the Update ready dialog or on General), or the next start of `Veil.exe` while an update is pending (including the `--tray` start at login), checks the installer's hash and signature again, notes the try in `pending.json`, starts `VeilSetup.exe /update /relaunch` (plus `/tray` for a tray start) and quits. The installer replaces the app files, starts the new engine and opens Veil again (`/relaunch`; never from an elevated installer, which would make the app elevated too). It reopens Veil whatever happened, so a failed update still leaves Veil running. At start, an update this build already is (or is newer than) is cleaned up; one tried in the last 10 minutes waits (so a failing installer can't loop), and one tried 3 times is dropped and downloaded again later.

**Never during a stream.** Restart now is disabled with "Finish your stream first" while the engine has a session open (practice, starting, live or stopping), and the backend refuses with `busy` too. At start the app asks the engine over its pipe; an engine that doesn't answer clearly counts as busy, and the update waits. The installer checks again before it stops the engine and again after copying; if a stream started meanwhile, it leaves the running engine alone (the new engine takes over when it next starts) and exits with code 4. Discord choices are kept: the update refreshes Veil's loader in the Discord installs it was already turned on for and changes nothing else. **An open Discord keeps the Veil mod it loaded until Discord restarts**: the update never closes or restarts Discord. The old mod reconnects to the new engine while the pipe's `protocolVersion` is unchanged; a release that changes it gets `unsupported`, and Discord shows Veil as unavailable (Discord itself keeps working) until it restarts. The next time Discord starts it loads the new mod.

**The UI.** `lib/updates.ts` (`useUpdates`) follows `update-status`. `components/UpdateDialogs.tsx` shows **Update ready** on any page, once per version per run: "A new update has been installed. It will take effect when you restart Veil.", with Restart now and Later. General has an **Updates** section: "Install updates automatically" (`app.autoUpdate`), Check for updates with the version and a status line (not checked yet, checking, downloading with a percentage, up to date, ready with Restart now, or "Couldn't check for updates" with the kind only), and What's new.

### What's new

After an update, the app shows what changed: the highlights of every version newer than the one the user last saw, from `src/changelog.json`, which ships inside the build (nothing is fetched). Each highlight is a short title, a sentence or two, and optionally a page that "Show me" opens. It shows once, after the Update ready prompt if both are due; a first install shows nothing; General's **What's new** opens this version's notes any time. The last version shown is kept in the WebView's local storage (`veil.whatsNewSeen`, a version number only). Logic and tests: `lib/changelog.ts`, `test/changelog.test.ts`; how to write the notes and the CI check that every version has them: [releasing.md](releasing.md#changelog).

### Practice sheet

The engine ignores every window owned by a Veil process, so a practice page inside `Veil.exe` would never be covered. `open_test_sheet` writes `public/practice-sheet.html` (compiled into the binary) to `%TEMP%\veil-practice-sheet.html` and opens it in the default browser, which practice mode scans like any other app. Starting practice from the app (`src/engine/practice.ts`) opens the sheet first, waits up to 3 s for a window titled "Veil practice sheet" in `sources.list`, and practises on the monitor under that window's centre. If the window never appears, the engine's default monitor is used. Without this, a sheet that opened on a second monitor would never be scanned. A notification drawn inside the page would only be page content, so practice also offers **Test notification**: `send_test_notification` (`src-tauri/src/notify.rs`) registers Veil's AppUserModelID under `HKCU\Software\Classes\AppUserModelId\app.veil.desktop` (unpackaged apps need it before Windows shows their notifications; uninstall removes the key) and shows one silent notification with fake text that expires from the notification centre after a minute. It appears on the main screen, where practice hides it like any app's. The sheet itself only has a hint card pointing to the button. The page is self-contained with `default-src 'none'`. Every value on it is fake, and token-shaped strings are assembled at runtime so secret scanners don't flag the source (a unit test checks both).

## Frontend

### Data flow

```
Tauri transport ─┐                         ┌─► useVeil(selector) in components
                 ├─► VeilStore ── snapshot ┤
Mock transport ──┘   (status, config,      └─► store.run / updateConfig / call
                      health, connection,
                      toasts)
```

`VeilStore` (`src/store/store.ts`) holds everything the UI shows and is read with `useSyncExternalStore`. On connect it loads `status.get`, `config.get` and `health.check`, then follows events.

Config edits are optimistic. `updateConfig(fn)` applies the change locally at once, then sends one `config.set` after 350 ms of quiet. The engine's sanitized config replaces the local copy unless newer edits are still pending. If the engine isn't connected, edits stay queued and are sent on reconnect. The title bar shows saving, saved and failed states.

`derive.ts` turns connection, status, health and config into what the dashboard, title-bar pill and tray-like texts say (`heroState`), so that logic is unit-tested apart from React.

### Screens

- **Welcome**: seven short steps (welcome, what to protect and how careful, your own words, hide style, Discord with Streamer Mode, try it in practice mode, done: the panic key, start with Windows and automatic updates). Shown until `config.app.onboarded`, or with `--welcome`.
- **Home**: the animated Veil eye and status, source picker, how-to-share panel, live numbers (hidden now, this session, frame rate, delay, hidden by type), live controls (panic, pause screen, protection off, spotlight, click to hide, drag a box, hide front app with a "Just this page" strip, clear my hides, viewer preview, highlights, click to reveal), health and hotkey banners, and while a DM or private channel shown from Discord is on stream (`status.discordShown`), a banner with **Hide again** (`discord.hideShown`).
- **Reports** (`reports.*`): the lifetime counter, every stream report kept on this PC (newest first: when, what kind of stream, how long, the top kinds, a badge for late covers or near misses) and a **Settings** card (save a report after each stream, how many to keep, the summary in Discord, the lifetime counter, Reset the counter and Delete all, both behind a confirm). Opening a report shows its numbers (hidden, caught in the hold-back, covered late, "checking" time; the delay it ran with, `delaySummary`), a **timeline chart** (`TimelineChart`: one bar per slice stacked by category group in the overlay's group colours, slices with a "checking" cover tinted, a dot where something was covered late, a strip below for panic, pause, protection off and the fail-safe; described in text for screen readers), what was hidden by kind, the near misses in plain words (`nearMissRows` in `lib/reports.ts`) and **Delete this report**. Words and chart geometry live in `lib/reports.ts`; the engine builds the reports.
- **Home** also shows, after a stream stops, a **Stream over** card (`reportReady`: what Veil hid and any near misses, **See report** opens Reports; dismissable), the **lifetime counter** ("Veil has stopped 214 leaks", plus the running stream's count; Copy puts the count on the clipboard; hidden when `reports.lifetime` is off) and the **performance meter** ("Veil is using 2.1% CPU and 380 MB of memory", engine and app, and while protecting frames in/out and compose time). `usePerf` polls `perf.get` once a second while the card is on screen. The **Performance** page has the detailed meter (capture time, text reading per round, delay, dropped frames).
- **Integrations** also holds **DMs and private channels**: Hide DMs and Hide private channels (the `discord_dms` and `discord_private_channel` categories), Show button in Discord (`discord.allowShow`), the same Hide again banner, and the list of private channels (`discord.privateChannels`: add by pasting a channel link or ID with an optional name, remove; `parseChannelInput` in `store/configEdit.ts`).
- **Browsers** (`browsers`) is the Veil browser extension: a summary (connected, added, or not yet), each Chromium browser used on this PC as connected (the engine's `browser.<kind>` health check), added, turned off or not added, and Add, which opens that browser's steps to load it unpacked (or its store page once Veil is listed) and watches until the browser has it. Connection shows whether browsers can reach Veil, with Repair. The one-minute setup has the same list as its Browser step, and Home a Browser extension summary ([browser-extension.md](browser-extension.md#installing)).
- **Integrations** also holds **Leak guards**, one switch each: Ask before pasting secrets (`discord.pasteGuard`), Hide friend requests and Hide your notes on people (the `discord_friend_request` and `discord_note` categories, also under Discord on Protection), Mute Discord's sounds while live (`discord.muteSoundsLive`) and Warn about QR logins (`discord.qrLoginWarning`). What each does in Discord: [discord-integration.md](discord-integration.md#paste-guard).
- **The sidebar** groups the settings pages by task (`NAV` in `lib/nav.tsx`): **Protect** (What to hide = `protection`, Rules, Secrets vault), **While live** (Stream safety = `safety`, Hide style = `appearance`, On your screen = `highlights`, Hotkeys), **Connect** (Discord & apps = `integrations`, Browsers) and **Veil** (General, Performance, PIN & backup = `security`, Privacy & about). Every setting the engine has is reachable on one of them.
- **Settings search** (`components/shell/SettingsSearch.tsx`, index in `lib/settingsSearch.ts`): a box at the top of the sidebar (Ctrl+F or Ctrl+K from anywhere) whose matches replace the page list while there's a query. Each entry names its page and the title of its row or section (`data-setting`, set by `SettingRow` and `Section` from a string title); Enter or a click opens the page, scrolls the setting into view, flashes it (`.setting-flash`) and focuses its control. A test opens every page and checks each entry's row is there, so a renamed setting can't leave a dead result.
- **Protection** also holds **When Veil isn't sure** (`notSure`): Hide and ask me, Hide quietly, Leave it (with a note under Relaxed, which has nothing to ask about).
- **"Not sure" prompt** (`components/NotSurePrompt.tsx`, on every page while protecting or practising): when `Status.notSure` is set, a card at the bottom says "Veil wasn't sure about an email address. It's hidden." (kind only, `notSureWhat` in `@shared/config`) with Keep hidden, Show and, when more are waiting, the count and Keep all hidden (`notSure.answer`). While the highlights are off, **Highlight it** turns them on for the session (`control.highlights`) so the cover is outlined with its kind on the user's own screen. The mock engine's flask menu has "Not sure about 3 things".
- **PIN & backup** (`pages/Security.tsx`): **PIN lock**: set a PIN (twice), change it (current + new twice), remove it (current), Lock now / Unlock, what a PIN locks and what always works, and how to reset a forgotten PIN (delete `lock.json`). **Back up your settings**: Export… (`config.export`, then `settings_file_save` with `veil-settings-<date>.json`) and Import… (`settings_file_open`, then `config.importPreview`; a dialog lists what changes by section, with list counts, warns about a newer Veil's file and names skipped settings; Import calls `config.import`). Words in `lib/settingsFile.ts`.
- **The PIN prompt** (`components/PinPrompt.tsx`): whenever the engine answers `locked`, `store.call` opens it (`unlockRequest`) and retries the call once unlocked; calls that hit `locked` meanwhile wait on the same prompt, and a cancelled prompt rejects them with `locked` (a locked settings save is reverted with a toast). A digits-only password field (4-12), the wait after wrong PINs counted down, and a pointer to the reset. The PIN goes straight to `lock.unlock` and isn't kept. The title bar's lock button (only with a PIN) shows locked or unlocked and locks or asks for the PIN; the store re-reads `lock.status` on `lock` events and when this app's unlock runs out.
- **Rules** has personal words, never hide, apps, **Blocked sites**, **Blocked pages** (`blockedLinks`: paste a link, kept in the engine's stored form by `normalizeLink`; commas don't split entries, a bare site is pointed to Blocked sites) and **Private windows** (the `hidePrivateWindows` switch, with a warning when UI Automation is off because Chromium windows then stay covered).
- **Source picker** (`components/home/SourcePicker.tsx`): see [Source picker](#source-picker).
- **Starting protection** (Home's source picker): before `session.start`, the safe-start check (`stream.safeStart`, `engine/safeStart.ts`, the flow and words shared with the Discord mod in `@shared/safeStart`) asks the engine what private things are open on that screen or window. Nothing found, an error or no answer within 2.5 s: it starts straight away (the Start button spins meanwhile). Something found: a dialog (`components/home/SafeStartDialog.tsx`) says what kinds ("Your password manager is open. It'll be hidden on stream."), with **Hide it** (minimizes those windows through `safeStart.hide`, then starts), **Go live anyway** and Cancel (back to the picker). With `stream.holdUntilClean` it says "Waiting for a clean screen", checks again every 2 s, counts down 60 s and then starts anyway. Switching the source of a running session doesn't check. The tray's Start protecting doesn't either (it has no window to ask in).
- **Stream safety** (`pages/Safety.tsx`) holds **If something goes wrong** (fail closed, after a confirm to turn it off; what panic shows; the safety hold-back; **Stretch the delay when checks are slow** (`stream.adaptiveDelay`) and, while it's on, the **Longest delay** slider (`stream.maxDelayMs`, never below the hold-back: moving the hold-back past it pushes it up)), the **Pause screen**, **Protection off** (how long it lasts) and **Before you go live**: Check before going live (`stream.safeStart`) and Hold until clean (`stream.holdUntilClean`, disabled while the check is off); words in `SAFE_START_COPY`.
- **Secrets vault** (`pages/Vault.tsx`, model and words in `lib/vault.ts`): **Add a secret** (a label and the value in a masked field with a show/hide button; pasting works, a pasted line break is dropped; `prepareValue` makes the engine's own length checks first so the form can say what's wrong, and notes that short values only match where they stand alone), the **Saved** list (label, length class, date added and how it's matched, from `vault.list`; remove one, or **Remove all** after a confirm), and plain notes on how values are kept. The value goes to the engine once with `vault.add` and the field is emptied straight away; the engine never sends a value back. When the vault couldn't be opened (`status` `locked`, `damaged` or `unavailable`), a banner says why and offers **Clear vault** (`vault.clear`, after a confirm); adding is disabled until then. `VaultModel` keeps the page in step and is tested against the mock engine. The page is also reachable with `--page vault`.
- **Performance** (`pages/Performance.tsx`, `performance`): the frame rate limit (30, 60, 120 or the display's rate), how often video, games and animations are read while they keep moving (once, twice or four times a second, or always), and the number of text reading threads (Auto or 1–4). Each row says in plain words what it costs: the moving-pictures row states how long text that moves with a picture can take to be covered at the chosen rate, and that text that comes to rest on it is read right away (`motionCheckCopy` in `lib/copy.ts`), and that Paranoid reads every change whatever is chosen.
- **Performance** also holds **Games and videos** (`game`): Game mode (with plain words on how much later text that moves with the game picture can be covered, and that chat and anything else that comes to rest on it is still checked right away, or why it changes nothing under Paranoid or when moving pictures are read on every change, `gameModeCopy`) and Skip videos and gameplay, which asks for confirmation before it turns on (`SKIP_MOVING_PICTURES_CONFIRM`) and is disabled under Paranoid. While a game is in front and the highlights are paused for it, Home's Highlights tile says so (`Status.gameInFront`).
- **Hide style** (`pages/Appearance.tsx`, `style`): **Hide style** (Blur, Solid, Pixelate as picture cards, and a fake "account settings" panel showing what viewers see: each row in its type's style, with the label; with "Match Discord's theme" on, a Dark/Light switch shows the panel, labels and blocks in either theme), **Style per type** (`style.byType`: a row per type with its own style and a button back to the main style; "Add a type" lists the rest by group), **Details** (Strength for blur and pixelate, Match Discord's theme, block colour, which is disabled with the reason while the theme picks it or no solid style is in use, the label and "say what it was"). The Veil app's own theme and motion are on **General**, with Veil is on, Turn Veil off (see [Turning Veil off](#turning-veil-off)), Start with Windows, Closing keeps Veil in the tray, **Updates** (Install updates automatically, Check for updates, What's new; see [Updates](#updates)), setup again and Quit. The previews come from `components/HideStyle.tsx`: blur and solid in CSS, pixelate drawn on a canvas at device pixels and run through `lib/hideStyle.ts`, a step-for-step mirror of `veil_core::compose::pixel` whose test checks the same numbers as the Rust one; label and block colours come from its mirror of `compose::palette`.
- **On your screen** (`pages/Highlights.tsx`, `viewer.overlay`, `viewer.preview`, `viewer.headsUp`, `game.hideHighlights`): how the private on-screen overlay marks hidden things. A live preview sits at the top (sticky on tall windows): a fake screen with made-up details where a notification slides in and a "checking" area resolves, drawn by `OverlayStage` with the same paint ops as the real overlay (`lib/overlayStyle.ts` mirrors `veil-capture`'s `highlight_style.rs` line for line; the canvas runs at device pixels with the pixel ratio as the scale, so sizes round like the overlay on a monitor at that scale). It plays by default and starts paused under reduce motion; a Pause/Play button stops it. Below: **Show highlights** (protecting and practice, practice only, never; one control over `overlay.show` and the older `viewer.highlights` switch, see `overlayVisibility` in `store/configEdit.ts`; with Pause highlights over games under it), **Looks** (eight preset cards, each a mini live sample in the user's colour; "Custom" when nothing matches; Reset), **Colour** (one colour with swatches, a colour picker and a hex field, or by kind with a legend; **Colour-blind friendly** (`overlay.colorBlindSafe`): colours that stay apart with colour blindness and a mark per kind, which the legend shows by drawing `markOps` as SVG; Reset keeps it; opacity), **Shape** (design, thickness, corner roundness, padding; sliders a design doesn't use are disabled with the reason), **Details** (how "not checked yet" areas look, labels, entrance animation, with a note when reduce motion turns the pulse into a fade) and **Also on your screen** (the Viewer preview switch, `viewer.preview`, and `viewer.headsUp`: the heads-up notes switch, what triggers a note, how often notes come, and a sample of the note drawn in HTML to match the real one; copy in `HEADS_UP_COPY`, `lib/copy.ts`). Highlights never draw over the app's own window (or any other Veil window), so the overlay doesn't get in the way of the settings themselves.

Panic shows everywhere: a red frame around the window, a bar on every page but Home, and a dock in the sidebar.

Live controls (`components/home/LiveControls.tsx`, words in `lib/live.ts`):

- **Protection off**: the tile turns protection off for `stream.protectionOffMinutes`; its strip offers 1, 5, 15, 30 or 60 minutes. While off, the window gets an amber frame, every page but Home a bar with the time left and **Turn back on** (`control.protectionOn`), the hero says it with the time left (`heroState` kind `protection_off`, above pause, below panic and the safety cover), and the tile becomes **Turn back on**. Under Paranoid a dialog asks first and sends `confirmed: true`. The countdown is `Status.protectionOffMs`, which the engine sends at least once a second.
- **Spotlight**: the tile spotlights the window the user was last in (`control.spotlight` with `on: true`) or ends it; its strip menu picks instead (click a window or drag an area, `pick`). The tile says what's spotlit (`Status.spotlight`, including "its window is gone"), and `spotlightResult` events become toasts.
- **Click to reveal**: starts the pick (`control.reveal`) and says where to click; `revealResult` events become toasts that name the kind only (`revealToast`). The strip, **Cover them again**, calls `control.clearReveals` while `Status.revealedCount` is above 0.
- The protection off, spotlight and reveal hotkeys (unbound by default) are on the Hotkeys page.

Stream safety's **Pause screen** section (`components/PauseScreen.tsx`) edits `stream.pauseText` and `stream.pauseDetail` and the user's picture, with a preview drawn like the engine draws the card (picture as large as fits on black; text centred, or on a dark band along the bottom over a picture; `pauseCardText` mirrors the engine's text fallback). Choosing a picture shrinks it in the WebView (`lib/pausePicture.ts`: at most 1920x1080, PNG if it fits under `PAUSE_IMAGE_MAX_BYTES`, else JPEG at falling quality and size; EXIF rotation applied, transparency on black) and sends it with `pause.setImage`; the engine checks and stores it. The preview comes from `pause.getImage`. **Remove** calls `pause.clearImage`, and **Show my picture** switches `stream.pauseImage`. Its **Protection off** section sets how long it lasts by default.

### Source picker

Home's **Start protecting** and **Switch** open a picker laid out like Discord's Go Live: screens first (two to a row, labelled "Display 1 · Main" with the resolution), then a search box and the windows (three to a row, app letter, title and exe under each). Every card has a live picture on top, so people recognise what they're sharing instead of reading titles. The cards are one radio group (arrow keys, Home, End, one tab stop); double-click starts; the last source id is remembered (`veil.lastSource`, never a title).

Pictures come from the backend's `source_thumbnails` (`src-tauri/src/thumbnails/`), polled by `useSourceThumbnails` (`lib/thumbnails.ts`):

- Only while the picker is open and the app is visible, every 2 s after the last answer, and only for the cards on screen (an `IntersectionObserver` with a little margin). Cards that scroll or search into view are asked for at once. Never-pictured and stalest cards go first.
- A card shows a skeleton until its first picture, which fades in (no scale under reduce motion). Refreshes swap the picture once it's decoded, in a fixed 16:9 frame, so nothing moves. A source with no picture shows an icon instead (the monitor's outline, or the app's letter).
- The pictures are dropped from memory when the picker closes.

The backend side, per call: ids are de-duplicated and capped at 48, the width is clamped to 96 to 480 px, and work stops starting new pictures after 1.2 s (ids not reached are left out, and the picker keeps their last picture). One call runs at a time. It runs on a blocking thread, never the UI thread.

- **Screens** (`screen:<n>:0`, numbered in `EnumDisplayMonitors` order like the engine): `StretchBlt` in halftone mode from the screen DC straight into a thumbnail-sized DIB, so a 4K screen never needs a full-size copy. Windows marked `WDA_EXCLUDEFROMCAPTURE` aren't in what the screen DC returns, so Veil's own windows (this picker included) never show in its pictures.
- **Windows** (`window:<hwnd>:0`): skipped before any pixels are touched when gone, minimized, invisible or cloaked, hung, owned by Veil, or asking not to be captured (any display affinity). Otherwise `PrintWindow(PW_RENDERFULLCONTENT)` (DWM draws the window's own content, GPU apps and covered windows included) into a scratch DIB reused across the call; the visible part (DWM's frame bounds, without the invisible resize borders) is shrunk the same way. Windows over about 8K are skipped. A picture of one flat colour counts as none (that's what a failed `PrintWindow` gives).
- **Encoding**: JPEG through Windows Imaging Component at quality 0.72, as a base64 `data:` URL (the CSP allows `data:` images). JPEG because a 384 px screen picture is about 10 to 20 KB, against several times that as PNG; WIC because it's part of Windows, so there's no codec to ship and it's fast in debug builds too. A data URL needs nothing freed afterwards.

Pictures are memory only: never written to disk, never logged (the debug log line has counts: made, missed by kind, skipped, milliseconds) and never sent over the engine pipe. In the browser preview the mock host returns made-up SVG pictures (`engine/mockThumbnails.ts`) that change a little on each refresh, and one window (`window:1004:0`) acts minimized to show the icon.

### Design system

- Tokens live in `src/styles/index.css` as CSS variables for dark and light, mapped to Tailwind v4 theme colours (`window`, `layer`, `surface`, `surface-2`, `surface-3`, `solid`, `line`, `fg`, `fg-2`, `fg-3`, `accent`, `warn`, `danger`, `ok`, `focus`). With Mica the window background is transparent and layers are translucent.
- System font (Segoe UI Variable), a fixed type scale (`2xs` 11 px to `3xl` 34 px), radii `xs` to `2xl`. No remote fonts or images.
- Primitives in `components/ui`: Button, Switch, Segmented, Slider, Dialog, Tooltip, Badge, Banner, Kbd, EmptyState, ErrorState, Skeleton, ChipInput, RollingNumber. Radix provides the dialog, tooltip, slider and menu behaviour.
- Status never relies on colour alone: every state has its own icon and words. Text meets WCAG AA contrast in both themes.

### Motion

Presets are in `src/lib/motion.ts`: spring transitions for page changes, the sidebar's shared-layout indicator, list staggering, rolling digits for counters, a pulse on the live dot and the Veil eye, and a distinct panic state. Reduce motion follows `config.app.reduceMotion`, or Windows' setting when that's unset. Under it, motion keeps opacity fades only, numbers jump instead of rolling, and decorative loops stop.

### Accessibility

**Keyboard.** Everything works with Tab, Shift+Tab, Enter, Space, Escape and the arrow keys, with a visible focus ring (`:focus-visible`, `--focus`).

- The first Tab stop is **Skip to content**, which focuses the page's heading (`#main`, `lib/focus.ts`). Page `h1`s take focus from script only (`tabIndex={-1}`); Home has a visually hidden one.
- The sidebar moves with Up/Down/Home/End as well as Tab. Navigating from the sidebar keeps focus there; navigating from inside a page (Home's summary links, "Fix hotkeys") or after focus was lost moves it to the new page's heading (`PageFrame` in `App.tsx`).
- Radio-like pickers (Segmented, the source picker, preset cards, swatches, hide style cards) are radio groups with one tab stop and arrow keys, Home and End (`lib/roving.ts`); a group whose selected option is disabled or missing still has a tab stop. Switches toggle with Space or Enter; sliders are Radix sliders (arrows, Page Up/Down, Home/End).
- Dialogs (Radix) and menus trap focus, close with Escape and give focus back. The live control tiles are named by their title with the detail and hotkey as their description; only tiles whose title doesn't change are toggle buttons (`aria-pressed`).
- The hotkey recorder starts with Enter or Space; Esc cancels, Backspace or Delete clears, and Tab ends recording and moves on (no keyboard trap).
- When something the user just used goes away (a removed rule or channel, Repair, the practice Start/Stop swap, "Hide again", "Use the main style", a dismissed toast), focus moves to a sensible neighbour instead of falling to the page (`refocusIfLost`, `lib/focus.ts`). Setup moves focus to each new step's heading.

**Screen readers.** Controls have roles, names and states (`aria-pressed`, `aria-checked`, `aria-expanded`, `aria-current`); icon-only buttons have labels; settings rows tie their label and description to the control; errors are linked with `aria-describedby`; decorative icons and previews are hidden, and previews that carry meaning are `role="img"` with a description. The **Announcer** (`components/shell/Announcer.tsx`) owns the app's two always-mounted live regions (polite, and assertive for panic and errors): toasts are said once from there, as are short confirmations ("Copied", "Panic hotkey set to Ctrl + Shift + F12"). Status changes go through `statusAnnouncement` (`lib/announce.ts`), which speaks sparingly: starting, panic (interrupting), pause and resume, protection off (when it starts, when it's restarted, a minute before the end, and when it's back on; the countdown itself never talks), the safety cover, and stopping. The panic and protection-off bars and the hidden count aren't live regions. Toasts don't time out while the pointer or keyboard focus is on them (`VeilStore.holdToasts`).

**Contrast themes and motion.** Under Windows contrast themes (`forced-colors: active`) the app uses the theme's colours, and `index.css` puts back what colour carried: control edges, the selected radio, current page and pressed toggle as `Highlight`, the switch thumb and track, the slider, disabled states in `GrayText`, and a 3 px focus ring. Previews (`canvas`) keep their real colours. Reduce motion follows `config.app.reduceMotion` or Windows' setting: motion keeps fades only, decorative loops (including the hotkey recorder's dot) stop, and hover and press scaling stop too.

**Checks.** `test/a11y.test.tsx` renders the app on the mock engine in jsdom: every page and setup pass axe-core's WCAG 2.0, 2.1 and 2.2 A/AA rules (colour contrast excluded: it needs real rendering), and Testing Library with user-event walks the skip link, sidebar, page focus, a dialog's focus trap and return, radio groups, switches, the hotkey recorder and the announcer. Still needed by hand: a run with Narrator and NVDA, and a look at the app under a Windows contrast theme.

## Security

- CSP (`tauri.conf.json`): `default-src 'self'`, scripts only from the app, `connect-src` only Tauri IPC, no objects, frames or form posts. Nothing is loaded from the network at runtime. The WebView never talks to the network; the updater runs in the backend.
- The updater trusts nothing it downloads until it checks out: the manifest's version, URL and signature, then the installer's SHA-256, again right before it runs. Swapping a release's files, or anything on the network path, can't push an installer without the Ed25519 release key, and the signature binds the version, so an old release can't be replayed as new. The key also sits in the release workflow's secret, so who can change workflows or push release tags matters ([releasing.md](releasing.md#repository-settings)). See [Updates](#updates) and [releasing.md](releasing.md#update-signing).
- `open_external` takes a fixed set of targets, never a URL from the page. The GitHub link opens in the user's browser.
- Every app window is excluded from capture (`WDA_EXCLUDEFROMCAPTURE`), including the settings file dialogs. The PIN prompt lives in the main window, so it never reaches a stream.
- The source picker's pictures are made on request, kept in memory, shown only in the main window and dropped when the picker closes. They're never written to disk, logged or sent to the engine. Windows that ask not to be captured get no picture.
- Logs carry method names, error codes and counts. They never contain screen text, window titles, URLs or rule word lists, and the UI doesn't persist any of those outside the engine's config (the source picker remembers only a source id).

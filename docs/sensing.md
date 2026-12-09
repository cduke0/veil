# Sensing (`crates/veil-sense`)

veil-sense works out what is on screen and what might be private, for every app, with no per-app setup. It reports what it sees as `SenseUpdate`s; the engine feeds them to `veil_core::policy::Policy`. Sensing never applies the user's rules.

Universal mechanisms come first (window classification, UI Automation, OCR of the pixels actually captured); app knowledge (`veil_core::apps`) only refines them.

Nothing in this crate logs, prints or `Debug`-formats screen text, window titles, URLs or pixels. Logs carry counts, timings and categories only.

## Sources

| Source | What it finds | Update |
|---|---|---|
| Window tracker | every visible top-level window: z-order, DWM bounds, exe/class/title, kind (`Normal`, `Popup`, `Toast`, `AutofillPopup`), foreground, first-seen time, `verified`; File Explorer's path band and Home's recent files | `Windows` (full list), `Live { source: Window }` (toasts and autofill popups as whole-window candidates, Explorer covers) |
| UI Automation | password fields (also revealed ones), browser page URLs (`WindowInfo.url`), Chromium root views for private windows (`WindowInfo.private_browsing`, only with `hidePrivateWindows`), the focused text field, element at a point; address bars showing a private link, browser profile menus, game launcher sign-in screens | `Live { source: Uia }` (password fields, private-link address bars, profile menus, launcher sign-in windows) |
| App text (UI Automation) | the text apps expose (browser pages, Electron apps, text boxes), read exactly with its positions, run through `DetectorSet::scan` per element | `Live { source: UiaText }` |
| OCR | words on changed areas of captured frames, run through `DetectorSet::scan_layout` per window | `Ocr { frame, analyzed, candidates }` |
| QR codes | QR codes in the same changed areas, from the pixels: login and device-link codes (`login_qr`), any other code (`qr_code`), read where possible (see [QR codes](#qr-codes)) | with OCR's `Ocr { .. }`; `ReadAgain(rects)` for codes seen in part |
| Health | one check per source: `window_tracker`, `uia`, `uia_text`, `ocr` | `Health` |
| Games (window tracker) | whether the foreground window is a game (see [Games](#games)) | `Game(Some(id))` / `Game(None)` |

## Threads

| Thread | Job | Never blocks on |
|---|---|---|
| `veil-sense-windows` | WinEvent hooks + message loop, window snapshots, classification, verification, foreground history | other processes: titles via `InternalGetWindowText` (no `WM_GETTEXT`), bounds via DWM |
| `veil-sense-uia` | UIA in the MTA: focus events, password scans, address bars | each call is bounded by UIA connection (1 s) and transaction (1.5 s) timeouts; scans by a time budget |
| `veil-sense-uia-query` | `element_rect_at` (click-to-hide), its own UIA instance | a busy scan; the caller waits at most 700 ms |
| `veil-sense-uia-text-N` | app text reader: its own UIA instance, events, reads, detection | other sensing: OCR and password scans never wait for it; each call bounded by UIA timeouts (1 s / 1.5 s) |
| `veil-sense-uia-text-watch` | supervisor: replaces a reader stuck in a call for 6 s | the reader |
| `veil-sense-ocr` | dispatcher: frame slot, region planning, layout, detectors | workers: every wait has a timeout |
| `veil-sense-ocr-N` | one `OcrEngine` each, one tile at a time. `performance.ocrThreads` workers (1-4); 0, the default, picks a quarter of the CPU's threads, between 1 and 3. A change restarts the pool | a hung recognition: abandoned after 3 s and cancelled |

`submit_frame` never blocks: it queues the frame under a short lock. Each analysis frame only carries the pixels of its own area, so the queue (`schedule::PendingQueue`) moves the parts of older frames' dirty areas that lie inside a newer frame's area over to the newer frame (newer pixels win) and keeps the rest queued with the older frame's pixels, which are still current there. No dirty area is ever dropped by merging. Frames are read oldest first within a priority (`AnalysisKind`: `Changed` and `Recheck` before `Refresh`); a refresh never takes work from a more urgent frame and yields between region groups when urgent work arrives. At most 8 frames wait; beyond that the oldest least-urgent one is dropped and capture's verification sweep asks for that area again (it is still unverified there).

**Telling capture when to read back** (`Sense::analysis_gate`, `veil_core::frame::AnalysisGate`). The dispatcher publishes whether changed content, or any work at all, is queued or being read, and counts the frames it was handed. Capture reads pixels back from the GPU only when the answer says they would be read now, and is woken when the dispatcher runs out of work (see [capture.md](capture.md#analysis-frames)). The gate carries two flags and a counter: no pixels, no text.

## Idle and scope

With no scope (`set_scope(None, _)`) nothing scans: OCR drops frames, UIA unregisters its focus handler and clears its state, and the tracker keeps only a foreground hook (so `last_foreground` still works). The engine's [safe-start check](engine.md#safe-start-check) sets a scope for up to 1.5 s while idle to look at what is about to be shared, then sets none again. With a scope:

- all window hooks are installed (create/destroy/show/hide, move/size, minimize, cloak/uncloak, title, menus);
- UIA scans the windows intersecting the scope (for window shares: the shared window and its process's popups);
- OCR reads submitted frames.

`ScanningConfig.ocr = false` stops OCR (windows then count as verified once they have been stable for 100 ms); `uia = false` stops UIA (no password fields, no URLs, no app text, autofill popups fall back to `Popup`); `readAppText = false` stops only the app text reader (it unregisters its events and withdraws its candidates); `terminals = false` turns off `code_like` for terminals and editors.

## Window tracker

- Hooks only set a flag. The loop coalesces bursts (16 ms debounce, at most one snapshot per 33 ms) and re-enumerates every second anyway (z-order changes without events, missed events).
- `EnumWindows` gives z-order (topmost first). Skipped: invisible, minimized, DWM-cloaked, off-screen, `WDA_EXCLUDEFROMCAPTURE`, Veil's own (`set_own_windows`) and see-through overlays (click-through `WS_EX_TRANSPARENT`, layered alpha < 200, big colour-keyed windows, big topmost/tool per-pixel-alpha overlays). See-through windows never occlude anything in a capture, so they must not be in the list the policy uses for occlusion.
- Identity: lowercase exe from `QueryFullProcessImageNameW` (cached per pid, dropped when the pid leaves the list), class, title. UWP frames (`ApplicationFrameHost.exe`) report the hosted app's process.
- `verified`: when a window appears or changes size, its visible area inside the scope (minus windows above it; for window shares the whole shared window) must be read by OCR from frames captured at or after that moment. The moment is taken in the WinEvent callback (create/show/uncloak/restore), not when the debounced snapshot runs, so the first frame showing the window counts. OCR results that arrive before the tracker has computed a window's target are kept (last 32 analyses) and applied. Moves keep the state (pending parts move with the window). A new scope resets every window to unverified; the next frame read verifies them again.
- Foreground history (32 entries) feeds `last_foreground`; shell chrome (taskbar, Start, search, notification hosts) is skipped.
- `SenseUpdate::Windows` is sent only when the list actually changed.
- **Last window change** (`veil_sense::last_window_change_ms()`): the time of the newest top-level window event (create, destroy, show, hide, cloak, uncloak, move or resize, reorder, foreground, minimize or restore; title changes don't count), taken in the WinEvent callback before any debounce. It is `u64::MAX` ("unknown") while not every hook is installed, and set to the install time when they all are. The engine vouches for a browser page only when no window changed shortly before the vouched frame ([browser-extension.md](browser-extension.md#what-the-engine-does-with-it)).
- **See-through windows, for Spotlight** (`SenseUpdate::SeeThrough`): windows `classify::is_see_through` keeps out of the window list (click-through, mostly transparent or big colour-keyed overlays) still draw over what's under them. The same walk lists them (not Veil's own, not excluded from capture), each with `below`: the listed window right under it (`None` when none is). Sent when the list changes while a scope is set, before the `Windows` of the same walk. Geometry only.
- **Veil's windows, for the highlight overlay** (`SenseUpdate::VeilWindows`, module `veil_stack`): the same walk also notes every window that is on screen as something opaque (visible, not minimized or cloaked, not see-through), with `veil` set for Veil's own windows (`set_own_windows`) and windows of any Veil process (`apps::is_veil_exe`: `Veil.exe`, `veil-engine.exe`, ...), excluded from capture or not. The report keeps the Veil windows and the non-Veil windows above them that overlap one of them, topmost first, and is sent when it changes while a scope is set. Geometry only: ids, rects and the flag. These windows still stay out of `SenseUpdate::Windows`. Changes to the engine's own windows aren't hook events (`WINEVENT_SKIPOWNPROCESS`) and show at the next resync; capture follows those itself.

### Classification

| Kind | Rule |
|---|---|
| Toast (0.95) | `Windows.UI.Core.CoreWindow` with a known "New notification" title (English and ~20 localizations) |
| Toast (0.85) | CoreWindow of `ShellExperienceHost.exe` / `ShellHost.exe` hugging the tray side of the work area: on its bottom edge (toasts) or most of its height (Action Center / Notification Center). Right side; left side for RTL layouts |
| Toast (0.70) | any other small (180-720 x 40-520 logical px) topmost window that is non-activating or a tool window, without caption or taskbar button, not foreground, in a work-area corner (third-party notifications: Telegram, Outlook alerts, game launchers...). Shell chrome processes excluded |
| AutofillPopup (0.90) | a browser popup class (`Chrome_WidgetWin_1/2`, `MozillaDropShadowWindowClass`, `MozillaWindowClass`, `Auto-Suggest Dropdown`) of the same process as the focused edit field (from UIA), attached to its top or bottom edge and aligned with it. The address bar's own dropdown is excluded |
| Popup | menus (`#32768`), tooltips, owned caption-less `WS_POPUP` windows, small caption-less tool windows |

All rules are DPI-scaled. Toasts and autofill popups are also sent as `Live` candidates (`system_notification`, `autofill_popup`).

### Games

Every snapshot also decides whether the foreground window is a game (`veil_core::games::is_game`; the Windows side is `win/games.rs`). `SenseUpdate::Game(Some(id))` / `Game(None)` goes out when that changes while a scope is set, and `Game(None)` when sensing goes idle. The engine uses it for game mode, skipping gameplay and pausing the highlights (see [capture.md](capture.md#analysis-frames) and [engine.md](engine.md#orchestration)). Only positive evidence counts; anything unknown is no game and keeps the normal reading:

- never: windows that aren't ordinary (popups, toasts, Veil's own), apps Veil knows as something else (browsers, terminals, editors, Discord, password managers, authenticators, Veil), and launchers, stores and tools that show account details (Steam, Epic, Riot Client, the League client, Battle.net, EA app, Ubisoft Connect, GOG Galaxy, the Xbox app, Rockstar, Playnite, OBS...);
- yes: a known game exe, an Unreal shipping build (`*-Win64-Shipping.exe`), FiveM's game process, a game engine's window class (Unity, Unreal, Source, RAGE, CryEngine, League, osu!), or an exe in Windows' own game list: `HKCU\System\GameConfigStore\Children`, entries of type 1 with a `MatchedExeFullPath` (the games the Xbox app and Game Bar matched to an installed exe, and anything marked "Remember this is a game" in Game Bar). The list is read when a new foreground process is looked at, at most once a minute;
- yes, but only when the window covers its whole monitor: an SDL, GLFW or LWJGL window (used by games and by other programs), an exe in a game library folder (`steamapps\common`, Epic Games, Riot Games, XboxGames, GOG, Ubisoft, EA, Amazon, Rockstar, itch), or the shell reporting an exclusive full-screen Direct3D app (`SHQueryUserNotificationState` = `QUNS_RUNNING_D3D_FULL_SCREEN`, asked only for a window that fills its monitor).

The exe path is read once per process (`QueryFullProcessImageNameW`) and compared in memory; it is never logged or sent anywhere, and only "game or not" leaves the module. If Veil misses a game, "Remember this is a game" in Game Bar (Win+G) adds it.

## UI Automation

- `CUIAutomation8` on an MTA thread, connection timeout 1 s, transaction timeout 1.5 s. The first calls after creating it sometimes fail with `E_FAIL`; setup is serialized across threads and retried every 2 s (the `uia` health check says so meanwhile).
- Event-driven: a focus-changed handler (registered only while a scope is set) reports the focused element with cached properties. A focused password field is reported at once; a focused edit triggers a rescan of its window soon after.
- Full scans: `FindAllBuildCache(Descendants, IsPassword OR ControlType=Edit)` with cached RuntimeId, rect, IsOffscreen, IsPassword, name, AutomationId. Foreground window every 1.5 s, other windows every 5 s, background browser/Electron windows every 15 s; a slow scan backs its window off to 10x its duration (max 60 s). At most 250 ms of new scans per tick, foreground first.
- Known password fields have their rects refreshed every 250 ms (pages scroll), with one `BuildUpdatedCache` call each.
- Revealed passwords stay hidden: fields are remembered per window by RuntimeId once seen masked; an edit appearing where a remembered field just was (within 15 s) takes over; edits whose name or AutomationId says password/PIN in ~40 languages count too. Memory is dropped when the window closes or after 10 minutes unseen. Confidences: masked 0.95, revealed 0.90, same place 0.85, by name 0.80.
- Offscreen fields are not reported; rects are clipped to their window.

### Browser URLs

The address bar is found without localized names, by a breadth-first walk of the browser's toolbar band (top quarter of the window, 150-400 px), at most 400 nodes / 12 levels / 300 ms, that never enters the page document:

1. Chromium: UIA ClassName `OmniboxViewViews` (Chrome, Edge, Brave, Opera, Yandex and most Chromium builds).
2. Gecko: AutomationId `urlbar-input` (Firefox, LibreWolf, Zen, Waterfox, Floorp).
3. Otherwise the widest edit field in the band (Vivaldi, whose UI is itself a document, is entered only for known browsers; Arc and others).

The element is cached per window; its value is read once a second (every 250 ms for the foreground window) with one `BuildUpdatedCache` call, skipped while the user is typing in it (it has keyboard focus). Display text is normalized: Chromium's elided `https://` is restored, scheme and host lowercased, internal pages (`chrome://`, `edge://`, `about:`) kept, local files that Chromium shows as a drive path (`C:/...`) turned into `file:///C:/...`, search text rejected.

Which windows are browsers: known exe names, or `veil_core::apps` saying Browser, or a browser window class (`Chrome_WidgetWin_*`, `MozillaWindowClass`). Unknown apps with a browser class (Electron apps) are probed once; no address bar means the exe is skipped for 10 minutes.

### Private browser windows

Only while `hidePrivateWindows` is on (otherwise every window is `PrivateBrowsing::No` and nothing below runs). Each window of a known browser gets `WindowInfo.private_browsing`: `Yes`, `No`, or `Unknown` until it's known. The policy covers `Yes` whole as `private_window` and `Unknown` whole as `unverified` (fail closed). Electron apps that only share a browser's window class are never browsers here. The rules are pure logic in `private_window.rs`; only what Windows and UIA say about the window itself is used, never page content. Titles and root view names are compared in memory and never kept or logged: only verdicts leave the module.

| Browser | Signal | Read by | Verified live (Windows 11, throwaway profiles) |
|---|---|---|---|
| Firefox (and forks that keep its private taskbar group: LibreWolf, Zen, Waterfox, Floorp) | the window's AppUserModelID (`SHGetPropertyStoreForWindow`, a window property, never blocks) ends in `;PrivateBrowsingAUMID`; not localized. Fallback: the title's last part says "Private Browsing" (English and a few other languages). An id without the suffix means normal; no id at all means unknown | tracker, on every snapshot until an id is found | Firefox: private window `Yes`, normal window `No` |
| Edge | the title has an `[InPrivate]` part ("Page - [InPrivate] - Microsoft Edge"), so it's known on the first snapshot; then the root view, as for Chrome | tracker, then UIA | InPrivate `Yes` at once, normal `No` after the root view read |
| Chrome, and other Chromium browsers | nothing in the title or the AppUserModelID. The window's `BrowserRootView` child (UIA ClassName, a direct child of the window, one cached read) is named with the accessible window title: in a normal window it ends with the browser's name, or the browser's name, a dash and the profile name when there are several profiles; Incognito and Guest windows have the profile type in brackets after the browser's name ("Page - Google Chrome (Incognito)", "(Guest)"). Text after the browser's name that isn't a dash and a name means private, whatever the language | UIA (`veil-sense-uia`), at most 8 windows per tick, foreground first; a name that says neither way is read again every second | Chrome: Incognito `Yes`, Guest `Yes`, normal `No` with one and with two profiles |
| Brave, Opera, Opera GX, Vivaldi, Yandex, Arc, Thorium | the same Chromium root view; Brave's private windows are Incognito profiles | UIA | not verified (not installed). If a browser names its root view differently, its windows stay `Unknown` and covered |
| Pale Moon, SeaMonkey, Basilisk and other Gecko builds without per-window AppUserModelIDs | title words only | tracker | not verified: their normal windows stay `Unknown` and covered while the option is on |

Menus, dropdowns and bubbles (windows that are owned or kept off the taskbar) take their owner's verdict; without a known owner, the most private of their process's main windows (a private and a normal window share one browser process), so a menu of a private window is never shown while its window is covered. With UI Automation off (`scanning.uia = false`), Chromium windows can't be read: Edge InPrivate windows are still found by title, and every other Chromium browser window stays `Unknown` and covered while the option is on (the app says so). A new window, a new session or turning the option on starts every Chromium window as `Unknown` until its root view is read (one UIA call, normally within a tick).

### Chromium accessibility cost

Chromium and Electron build their web accessibility tree when a UIA client reads into web content, which costs CPU and memory in that process while it stays on. Limits:

- nothing is registered or scanned while idle;
- the address-bar walk stays in the toolbar band and never enters page documents (for unknown Electron apps, not even a top-level one);
- full password scans of browser and Electron windows run every 1.5 s only for the foreground window, every 15 s otherwise, and back off further when slow;
- windows the Veil browser extension reports on (`Sense::set_extension_windows`) get no UIA at all: no address-bar reads, password scans, private-window checks or app-text reads, and what UIA found in them before is dropped. The extension reports their address, private mode, password fields and page text instead ([browser-extension.md](browser-extension.md)), so the browser can switch its accessibility tree off. OCR still reads them;
- `SenseStats` reports scan count, average and maximum duration.

## Everyday apps and sites

Most of these are covered whole by the policy from the window list alone: chat apps, email apps, phone mirroring, game launcher sign-in windows (by title), chat and webmail sites, game account pages, account pages and checkout pages (see [detection.md](detection.md#app-and-site-knowledge-appsrs)). Sensing adds the parts that need a closer look, and covers only those parts where it can find them reliably.

### File Explorer

The window tracker covers each File Explorer window (`CabinetWClass` of `explorer.exe`) as `file_paths` (pure logic in `explorer.rs`, Win32 only, no UI Automation):

- the band from the window's top edge down to the active tab's content (the visible `ShellTabWindowClass` child): tabs, address bar, search box ("Search <folder>") and, on Windows 11, the command bar. Folder names, and with them often the user's own name, show in all of them;
- Home and Gallery: Windows 11 draws them in a XAML island (`FileExplorer_FolderViewIsland`), which is covered (Quick access, Favorites and Recent on Home);
- Windows 10's Quick access has no island: a window titled Quick access or Home (English and a few other languages) has its content covered;
- no visible content child yet (a window being built, a layout Veil doesn't know): the whole window, fail closed.

Children are found with `EnumChildWindows`, `GetClassNameW`, `IsWindowVisible` and `GetWindowRect`, none of which wait on Explorer, on every snapshot while a scope is set and `file_paths` is on. The covers follow the window like toasts do. Verified live on Windows 11 (build 26300): a scratch folder gets the band only (136 px at 100%), Home gets the band and its content (`tests/explorer_paths.rs`). Not covered: the navigation pane (its user folder entry), the preview and details panes, file dialogs of other apps, jump lists and Start's recommended files.

### Private links in the address bar

When the address bar (see [Browser URLs](#browser-urls)) shows a link that carries a token, code, key or reset path (`veil_core::private_link`), the address bar is covered as `private_link`, never the page. The bar's rect is kept relative to its window, so the cover follows the window between reads; the verdict (only the verdict, never the link) is kept while the user types in the bar. The foreground window's bar is read every 250 ms, so such a link is covered about a quarter of a second after it shows (plus the hold-back); text in the page and links elsewhere are covered by the `private_link` detector through OCR and app text. Verified live in Chrome with a throwaway profile and a fake reset link on `127.0.0.1` (`tests/browser_accounts.rs`).

### Profile menus

Popups of known browsers are walked once when they appear (and up to twice more within a second while their views are built): a breadth-first walk of the control view, at most 120 nodes, 10 levels and 150 ms, four popups per tick. Only class names and AutomationIds are compared (`account_menu.rs`):

| Browser | Marker | Cover | Verified |
|---|---|---|---|
| Chrome (and Chromium browsers that keep its menu) | `ProfileMenuViewBase` / `ProfileMenuView` under the bubble | the whole popup | live, throwaway profile (`tests/browser_accounts.rs`) |
| Edge | `EdgeProfileFlyoutView`, `EdgeProfileCardView` | the whole popup | structure seen live with a throwaway profile |
| Firefox | AutomationId `PanelUI-fxa` / `fxa-menu` (accounts panel); `appMenu-fxa*` (the account row of the main menu) | the panel whole; only the row in the main menu | not verified (a fresh profile's first-run dialog hides the browser from UIA) |

The account pages themselves (`chrome://settings/people`, `accounts.google.com`...) are site rules. The toolbar's avatar button isn't covered.

### Game launcher sign-in screens

A sign-in window with its own title ("Battle.net Login", "Sign in to Steam"...) is covered whole by the policy. Launchers that sign in inside their main window (Riot Client, Epic Games Launcher, EA app, Ubisoft Connect) are covered whole as `game_account` while a password field shows in them (the password scans above): the account name or email next to it is covered with it, and the launcher shows again once signed in. Not verified live (no launcher was signed out on the development machine, and the user's own launchers weren't touched).

## Reading app text

OCR reads pixels and can miss or garble characters (on the practice sheet Windows OCR drops the `sk_live_` key line at every scale, fragments the GitHub token, misreads the AWS key and drops PEM body lines). Most apps can say exactly what text they show and where: Chromium browsers (Chrome, Edge, Brave, Opera, Vivaldi), Electron apps once their accessibility tree is on, Firefox, and native text controls (Win32 Edit and RichEdit, WPF, WinUI). The app text reader (`win/uia_text.rs`, pure logic in `apptext.rs`) asks them through UI Automation. Its candidates are a second source next to OCR: they add covers and never remove OCR's.

**Which windows.** The windows in the shared area (window shares: the shared window and its process's popups), foreground first, then by size. Skipped: Veil's own windows, toasts and autofill popups, windows covered whole anyway (password managers, authenticators, credential files, blocked apps, sites and links, banking and password pages, chat and email apps and sites, phone mirroring, game launcher sign-in windows and account pages, account pages and checkout pages, when those categories are on, and private or not-yet-known browser windows while `hidePrivateWindows` is on), and apps with a `never_touch` or `notifications_only` rule.

**Which elements.** A breadth-first walk of the window's control view (600 nodes, 24 levels, 250 ms) collects up to 16 text elements: anything with the Text pattern (documents, edits, WinUI text), plus edits that only have the Value pattern. Password fields, offscreen parts and controls that never hold text elements (buttons, list and tree items, menus, scroll bars...) aren't entered; a text element's children aren't either (its text covers them). The walk runs when a window is first seen, every 5 s for the foreground window (15 s otherwise), after structure and focus changes (at most every 1.5 s), and when an element disappears.

**Only what's visible.**
- Chromium and Gecko (FrameworkId `Chrome` / `Gecko`): `GetVisibleRanges` walks every line of the whole document (5.7 s on a 150 kB page, enough to time out and stall the browser), so the visible text is bounded instead with `RangeFromPoint` at six points of the element's visible area (corners and edge middles, about 2 ms each): from the start of the earliest line found to the end of the latest one. The bound is reused while the top-left and bottom-right points still find the same text (two hit tests), and rebuilt after any change event and at least every 5 s.
- Everything else: `GetVisibleRanges`, joined into one range from the first range's start to the last one's end (one call; native controls answer it cheaply). Slower than 150 ms and the element switches to points.
- Value-pattern edits: the value (capped), with the whole element as the cover.

At most 40 000 UTF-16 units are read per element. The text is cleaned for the detectors (`apptext::Prepared`: `\r\n`, NBSP and other spaces, U+2028/2029 and object replacement characters made plain, zero-width characters dropped) and scanned with `TextContext { origin: Uia, app, code_like }`: the same detectors and thresholds as OCR, minus OCR's digit look-alike pass (the text is exact), and personal-word confusables count 0.1 less. A fingerprint of the text (kept in memory only) skips detection when nothing changed; known detections are then only re-measured.

**From characters to rects.** Character moves are slow in Chromium (about 15 us per character, on the browser's UI thread), so a detection is located by paragraph first: a cursor walks forward by `TextUnit_Paragraph` (Chromium's paragraphs line up with the `\n`s in its text), then by at most 2 000 characters inside the paragraph. Units depend on the provider: UTF-16 code units (Win32, WPF, WinUI), user-perceived characters (Chromium, Gecko) or code points; they're tried in the framework's likely order, and only when the text has characters where they differ. The located range must read back as the detection's text (whitespace aside), or the detection is left to OCR (`uia_text_map_failures`); a fallback moves by characters from the start when that's under 2 000. `GetBoundingRectangles` gives one rect per line piece; pieces on a line are merged, slivers (line-break carets) dropped, each line padded like OCR covers (`clamp(h / 6, 2, 16)`) and clipped to the element's visible area. A multi-line match (a PEM key) gives one rect per line.

Coordinates: the reader thread is per-monitor DPI aware v2, so UIA returns physical desktop pixels like every other `Rect`. Checked on 100% displays only (no scaled monitor on the development machine); see Known gaps.

**Events, debounce, safety net.** For the foreground window and the two biggest others: text changed, structure changed (subtree), scroll position changed (`VerticalScrollPercent` / `HorizontalScrollPercent`, subtree); plus focus changes everywhere. Handlers only queue a note. A window's events are coalesced: read once things are quiet for 120 ms, never later than 400 ms after the first event. Periodic re-reads catch anything events miss: the foreground window every 1 s, others every 3 s, slow windows at most once per 8x their read cost (max 30 s).

**Staleness.** A read replaces a window's results. A window that moves (same size) shifts its covers at once and is re-read; one that's resized keeps its old covers until the immediate re-read. Results not confirmed by a successful read for 10 s are dropped, as are those of elements that are gone or windows that left the share. Candidates are stamped like every live source (the newest captured frame on arrival, see [architecture.md](architecture.md)); text that moved or changed between two reads is covered by OCR and the pending-area rules as before.

**Budgets and failure.**
- 150 ms of reads per round (foreground first), 400 ms per window read, 64 detections and 32 rects each per element.
- A call that times out (UIA's 1.5 s transaction timeout) drops that window's results and leaves it alone for 30 s.
- A supervisor watches the reader: a group of calls running past 6 s means a call hung beyond UIA's timeouts. That window is skipped for 2 minutes and a fresh reader (own thread, own automation object) takes over; the stuck one exits if its call ever returns. After 3 replacements in 10 minutes reading stops and `uia_text` reports it (OCR still runs).
- The reader is not part of the sensing heartbeat: it never vouches for pixels (no tile is marked checked because of it), so a stall only loses its extra covers, and a hung app can't black out the stream.

**Cost** (debug build, 1080p, Edge 158 in app mode on a 150 kB page of text, about 9 400 characters visible):

| What | Edge CPU | Reader thread |
|---|---|---|
| Building the bound (6 hit tests) | ~14 ms | ~14 ms |
| Unchanged view check (2 hit tests + reading the text) | ~6 ms | ~5 ms |
| Idle, 20 s spans: sensing without app text vs with it | 71.4 vs 70.7 ms CPU/s (no measurable difference) | |
| Continuous scrolling (4 steps a second), alternating 6 s spans | +45 to +75 ms CPU/s | +15 to +45 ms CPU/s |

For comparison, the existing password scans already cost that page about 70 ms CPU/s (`FindAll` over the whole tree every 1.5 s), against under 3 ms with no UIA client. On the practice sheet the first read takes 70-125 ms (Chromium builds its tree), later ones 25-60 ms; covers follow a scroll about 100-200 ms after the page moves. Win32 Edit and RichEdit reads take 6-30 ms (the first one up to ~170 ms). In VS Code (Electron) the reader found the workbench's text but not the editor's lines (a fake email on screen never showed up; VS Code exposes editor text only in its screen-reader mode), so app text adds nothing there, and its cost was below VS Code's own background noise (60-200 ms CPU/s swings).

**Verified:** Edge (practice sheet: Stripe, GitHub and AWS keys, the private key, email and card number covered at the rendered text, covers follow scrolling), Win32 Edit and RichEdit with fake text, VS Code (nothing to read in the editor). Not verified: Chrome, Brave, Opera, Vivaldi, Firefox, Discord, Slack, Teams, WPF and WinUI apps.

## OCR

- `Windows.Media.Ocr`, fully on-device. The engine comes from the user's profile languages, then English (`en-US`, `en-GB`, `en`), then any installed OCR language. If none is installed, the `ocr` health check fails with instructions and frames stay unverified (fail closed).
- Planning (`schedule.rs`): every dirty rect grows horizontally to the window under it (or by 320 px over the desktop) and by 32 px vertically, so words aren't cut; overlapping regions merge. Growing stops at moving pictures capture holds back by their pace (`AnalysisFrame::paced`: game mode, skipping videos and gameplay), and two regions don't merge when one region around them would take in such a picture: the tiles along a held video's edges are read as usual, and their context would otherwise take in the whole video. Every dirty rect is still read; only its context stops there. Regions that stay apart are read apart, however much of the frame they add up to (a window's two edge columns are not a reason to read the screen between them). Regions over the foreground window are read and reported first. A round has a 250 ms budget: lower-priority regions left over are put back into the queue (parts inside a newer frame are read from its newer pixels) and the next round reads everything, so nothing starves.
- `analyzed` is the dirty rects themselves: a read vouches only for what changed, not for the context it read around it. Failed regions are requeued, never reported as analyzed.
- Windows in a region (`panes.rs`, whole-screen sharing only). A window's changed tiles grown to its width usually hold a few columns of whatever lies beside it, which would make the region one uncuttable picture. The window's own part is taken out and cut by itself when the pixels show every edge of it that lies in the region, within `NEAR` (2 px) of where the window tracker puts it: a *wall* is a column that is a clear step (`STEP`, 8 levels of a colour channel) from the next column out, or the one after, in every row, differs from its outer neighbour in at least half the rows and equals its inner neighbour in three quarters of them; a *floor* is the same along a row, or a row of one colour. Text never passes for either (the rows between its lines are the same on both sides). Corners (`CORNER` 12 rows, `FLOOR_SIDE` 16 columns) aren't checked, walls need `WALL_ROWS` (64) rows. What is left around the window is read as four strips that overlap in the corners (rows above and below from side to side, columns left and right from top to bottom), so no cut is made that the pixels don't show; a strip may hold a window of its own (`MAX_DEPTH` 3, `MAX_PARTS` 24). When nothing is proven the region is read whole, as before.
- Pieces (`bands.rs`). Each part is cut into the pieces that hold something before it is read: *sections* at rows of one colour from side to side, *blocks* between columns that are the same in every row, *bands* between blank rows; a band is joined to the one above only when the gap to the rows joined last is small (measured against those rows, not against everything joined so far, so something tall like the mouse pointer doesn't glue every line below it together). A piece is a band with up to 8 px of the blank rows around it. What can't be cut (a picture, text over a picture) comes back as one piece. Each piece is looked up and remembered by the pixels of its own rows (its *core*, plus how much blank room it had, up to `ROOM` 4 px), so a line that only moved, or that sits next to the line being typed in, costs a hash and no recognition. Pieces not known from before are read by the OCR pool, at most `MAX_READS` (64) at a time; more than that are read as one picture and remembered per piece. Second looks (refinement) stay inside the part their line was read in. The trace point `OCR region in pieces` gives counts only (`parts`, `known`, `read`).
- Regions nobody needs (`schedule::reading_is_moot`): a region that lies wholly inside one window whose app rule discards what OCR finds (Never touch; Popups only, for its ordinary windows), with nothing above it reaching in, is reported as analyzed without being read. Every word in it would have been thrown away. A game with a Never touch rule costs no recognition at all.
- What was read is remembered by its pixels (`ocr_cache.rs`). Each region's source pixels are hashed (128 bits, keyed per run so a page can't arrange a collision) and the words read from them are kept under the hash: at most 2048 pieces and 60 000 words, least recently used dropped first. The same pixels give the same words, so a hit skips preparation, recognition and refinement; the words still go through layout and the detectors every time, so the current config, windows and rules always apply. This is what makes a blinking caret (two pictures), a spinner (a few pictures in a loop), a hover highlight and every refresh of an unchanged band cost a hash. A read that was cut short (refinement out of time, a first pass below the best scale) is kept marked incomplete; a refresh reads such a region in full again (at most twice) instead of trusting it. Refinement crops have the same kind of memory (`CropCache`, keyed by the crop's pixels, scale and black-and-white mode; at most 4 096 crops and 40 000 words): when a big region changes in one corner, the lines elsewhere in it that need a closer second read are not read again. Both hold screen text, so they live in memory only, are cleared when nothing is shared, are never logged, and print only counts under `Debug`.
- Preparation (`imageprep.rs`): BGRA to 8-bit gray, bilinear upscale, dark-mode inversion (mean luma < 110), padding to 48 px. Upscaling to 2x (or 1.5x) is chosen per region when the result stays under 2.5 Mpx and the measured engine cost (ms per Mpx, averaged) fits the budget: UI text at 11-14 px reads much better at 2x.
- Tiling (`tiling.rs`): tiles never exceed `OcrEngine::MaxImageDimension`; columns overlap by at least 512 px (long tokens stay whole in one tile), rows by 96 px. Big regions are also split into row bands so the 1-3 workers run in parallel. Each tile owns a core (midpoints of its overlaps); words cut by an interior edge or centred outside the core are dropped, then duplicates (same text, IoU > 0.5) are removed.
- Refinement (`refine.rs`, run per round after the first pass by `ocr_dispatch.rs`): the first pass reads whole regions at whatever scale the budget allows, often 1x, and that is exactly where small monospaced tokens get mangled (`ghp_` read as `g hp_`, `N7` as `W`), small grey labels go unread, and some lines vanish. The second look:
  - finds *dropped ink*: rows of text-like contrast (polarity independent) that no recognized word covers by half. Boxes of one or two glyphs (list numbers, icons, the stub of a word wrapped at a column edge) are read once, after everything else;
  - scores recognized lines: key-like tokens (+3), words split with no real space or numbers split at their dots (`203 .O. 113.42`, +2), junk characters such as `€` inside tokens or `_`/`|` (+1); a secret-ish label on the line and small text read at 1x add +1 to a line that already scored;
  - plans tight crops (line plus a margin of one line height, 8-24 px) at the scale that brings the text to ~24 px (1.5-2.5x), dropped values on a labelled row first, wide lines in overlapping pieces that fit the engine; dropped ink is read twice, plain and thresholded to black and white at 0.75x less scale (`imageprep::binarize`), the better read wins;
  - erases underscores before each crop is read and puts them back into the words (below);
  - replaces the first-pass words centred in a crop with the crop's words when they hold at least ~3/4 as much readable text; words read in a crop's margin are dropped. A failed or timed-out crop keeps the first pass.
  
  Budget: `clamp(250 ms - first pass, 60, 150) ms` of engine time per worker, crops costed from the measured engine speed (ms per Mpx and a fixed per-call cost, both averaged), at most 24 crops per region. Refinement runs inside the round, before its words go to the detectors and the round's area is reported as analyzed, so a re-read secret is never reported a round late. The one-shot path (`ocr_image`) plans with fixed nominal costs (40 ms/Mpx, 150 ms) so diagnostics and tests re-read the same crops on any machine and build.
- Underscores (`imageprep::erase_underscores`): Windows OCR drops whole lines that contain two or more underscores in fonts like Cascadia Mono/Code (Windows Terminal's default), because the underscore sits just under the baseline and touches its neighbours: `sk_live_...`, `STRIPE_SECRET_KEY`, `my_variable_name`. Thin bars at the baseline of a glyph row (aspect, thickness, letters above, nothing in the middle) are painted out before the crop is read, then put back into the word that spans them (`sk` + `_` + `live`), so detectors see the real token.
- Layout (`textlayout.rs`): words go to the topmost window under their centre (window shares: always the shared window), lines are rebuilt left to right (vertical overlap, gaps up to 3 times the line's typical height), and lines are put in reading order by recursive XY-cut: the widest whitespace gap (across the whole remaining set, vertical or horizontal) splits it, side by side columns before rows, so a grid of numbered words reads row by row inside its own column instead of interleaving with the next card.
- Detection: `DetectorSet::scan_layout` per window with `TextContext { origin: Ocr, app, code_like }` (`code_like` for terminals and code editors via `apps::classify_app`, when `scanning.terminals` is on). The detector set is rebuilt on the OCR thread after `set_config` and after `set_vault` (the engine's secrets-vault matcher, `vault_secret`). OCR and app text both build it with `DetectorSet::with_not_sure` plus the vault matcher, so finds in the "not sure" band just below the threshold are reported too, with their confidence ([detection.md](detection.md#scanning-rules)). The engine also has capture read everything again after a vault change (`recheck_all`), like after a config change.

## QR codes

Login QR codes are live keys to an account: scanning one signs in or links a device (Discord's QR login, WhatsApp, Telegram, Steam...), and scammers ask people to show theirs on stream, or send people their own to scan. veil-sense finds QR codes from the pixels it already reads, reads them where it can, and reports each as a candidate: `login_qr` (login and device-link codes, and any code it couldn't read, which may be one; on by default) or `qr_code` (any other code it read; off by default, on under Paranoid, see [ipc-protocol.md](ipc-protocol.md#categories-qr-codes)). The reader is our own (`src/qr/`, pure Rust, no OS calls, no network, no dependency): the decoding had to keep going on a code that only partly reads.

**Where and when.** In the OCR dispatcher's round, over the same regions OCR reads (what changed, grown to its window, see OCR above), skipping regions whose app has a Never touch rule, and only while one of the two categories is on. Codes go out in the same `Ocr` update as the round's text candidates (source `Ocr`), so they replace earlier finds where the area was read again, follow scrolling and window moves like OCR candidates, and stay while the area hasn't been read again. A region whose text read failed still reports its codes (they need no OCR); the area isn't vouched for, so it is read again as usual.

**Finding them** (`qr/finder.rs`, `qr/locate.rs`):
1. A gray copy of the region and a threshold per 8x8 block from the darkest and lightest pixel around it (5x5 blocks, or 13x13 where that has no contrast, else mid gray), so light pages, dark pages and codes drawn light-on-dark all work.
2. Every third row is cut into runs of one colour; five runs in the proportions 1:1:3:1:1 (either colour in the middle) are checked down and across through their middle. Every row through a finder pattern's middle square shows the pattern, and that square is at least three rows tall, so every third row meets each one. A pattern seen across near the region's top or bottom edge whose check down runs off that edge, whole and in proportion on the other side, is kept as *cut*, its middle measured from the whole side (see Codes seen in part).
3. Each finder's middle and module size are then measured to a fraction of a pixel where its ring edges cross halfway between its dark and light (codes drawn at 125% or 150% have soft edges).
4. Three finders of one colour and size in an L (equal arms within 15%, a right angle within about 7°) span a grid. Codes on screens are drawn straight, so the grid is affine, its step measured between finder middles. The version is estimated from that distance (and its neighbours tried); the timing patterns between the finders must alternate (75% of their modules), which every QR code has and icons that look like finder patterns don't. At most 40 finders a region are tried in groups (the groups grow with the cube), those more rows saw first; the rest are never ignored: each is covered where it is, as `login_qr` (a finder not tried isn't known not to be a login's).
5. Modules are read at their middles (bilinear) against a threshold halfway between the finders' dark and light.

**Reading them** (`qr/decode.rs`, `qr/rs.rs`, `qr/tables.rs`): format information from the better of its two copies (nearest of the 32 valid words, up to 3 bits off), the mask removed, codewords read in placement order, de-interleaved and corrected block by block (Reed-Solomon, Berlekamp-Massey), then segments (numeric, alphanumeric, byte, kanji, ECI) parsed until the data stops making sense. A block that can't be corrected keeps its codewords as read, so a code whose first block holds is still read from its start. Mirrored codes are tried too, and a reading that doesn't come out complete is tried again with the grid nudged by a third of a module each way (a nudged reading whose start says login is kept if none comes out complete).

**Codes seen in part.** A region is what changed, so a code can lie partly outside it: a strip a scroll reveals, a refresh band through the middle of a code, a dialog whose code only partly changed. A finder pattern that belongs to no code found and looks like one module by module (its 3x3 middle and outer ring one colour, its inner ring and the one-module separator every code has around it the other, at most one module off: a selected radio button, a round target icon or a few letters pass the run checks but not this) is *loose*; so is a cut finder whose part inside the region passes the same check. Its reach is where the rest of its code could be: 94 modules around its middle (codes up to version 20).

A code scrolling in a few rows at a time may never show a finder whole in one region: only the tile rows with new pixels changed, read with 32 px around them, and a finder is 35 to 60 px tall at 100% to 150%. Each finder is seen cut by the region's edge instead, in some round, as it passes.
1. The reach is scanned again inside the frame's image, which holds some context around what changed (merged with other loose finders' reaches, skipped where the region already covered it). A code found there is reported like any other.
2. Where the reach, clipped to the shared area, goes past the image, the pixels aren't in this frame. The finder is covered as `unverified` ("checking") at once, all of it on screen even where it reaches past the image (a cut one), which is enough to make a code unscannable (a code missing a finder can't be located), and the reach is asked to be read again whole from a newer frame: `SenseUpdate::ReadAgain(rects)`, sent right after the `Ocr` update with the covers. The engine hands it to capture (`Pipeline::read_again`, see [capture.md](capture.md#analysis-frames)). The read finds the code (or not), and its area covers the "checking" finders, so they go.
3. Where the reach goes past the shared area but everything of it on screen is in the image (a code cut by the edge of the screen or of a shared window), nothing more can be seen: it isn't asked for again.

An area mostly (three quarters) inside one asked for within the last second isn't asked for at once (a code scrolling by asks for a slightly different area every round): it's held, the newest per area, and asked for when the second is over, even if no frame comes in between; its finders stay covered meanwhile (`qr::ReadAgainGate`). When a code scrolls in, the last of its finders to appear brings the whole code into one read: going down, the top finders come first (their reach is read, still cut), then the bottom-left one (its reach now holds all three); going up, the other way round.

**Which are logins** (`qr/login.rs`), matched in memory on whatever part could be read: Discord's QR login (`discord.com/ra/`, any Discord host), Telegram (`tg://login`), WhatsApp's link-a-device code (`<n>@<ref>,<key>,<key>,<secret>`), Steam (`s.team/q/`), Signal device links, LINE and WeChat logins, Microsoft/Xbox device sign-in, Roblox Quick Login, TV and console activation pages (Twitch, YouTube, Google), WalletConnect pairing codes, authenticator setup and export codes (`otpauth://`, `otpauth-migration://`: the 2FA secret itself), Wi-Fi codes that carry a password; account hosts (Battle.net, Blizzard, Epic, PlayStation, EA, Ubisoft, Riot, WhatsApp, Instagram, Facebook, TikTok, Netflix, Spotify, Steam) when the path talks about signing in, linking or a token; and any address whose path says login or sign-in next to a token-like part (16+ letters and digits, mixed). Everything else is `qr_code`.

| What | Category | Confidence |
|---|---|---|
| Login code, read in full | `login_qr` | 0.95 |
| Login code, partly read (its start says login) | `login_qr` | 0.90 |
| Other code, read in full | `qr_code` | 0.95 |
| A code (finders and timing patterns) that couldn't be read, or only partly with no sign of a login | `login_qr` | 0.90 |
| A finder past the 40 a region tries | `login_qr` | 0.90 |

All of them clear every strictness's threshold. A code that can't be read is covered as a login because it may be one: drawn with soft edges, under a big logo, misjudged in size, or in a login format Veil doesn't know. It brings the QR login note too. The cover is the code plus about a module around it; two codes whose covers overlap each keep theirs, and one code seen from two overlapping regions is one. When login codes are off and other codes are on, the policy keeps a login code as `qr_code`.

**Privacy.** The payload exists only inside the reader, for as long as it takes to classify it; results carry a rect and a kind. `Payload`'s `Debug` prints its length only, and logs say how many codes were found (`QR codes found codes=1`), nothing else.

**Cost** (release build, one thread, machine busy with five other builds, so numbers are noisy): a scan of a whole 1920x1080 screen of text with one code on it, 4.5-6.5 ms; ordinary changed regions are a fraction of the screen and cost proportionally less. Unchanged content isn't scanned again (it isn't read). The perf benchmark (`crates/veil-engine/tests/perf.rs`, a shared window, `VEIL_PERF_QR=0` for the comparison) measured QR scanning at 0.2 ms per second on a static page, about 1-2 ms on the caret, spinner and typing, 9 ms in the game, 15 ms in the video and 21 ms while scrolling (about 2% of the engine's CPU there); the engine's total with QR codes off was within the run-to-run noise of the total with them on, and the fake address was hidden as fast. `SenseStats` counts scans, megapixels, time and codes (`qr_*`), and the engine's `veil_perf` log line carries them.

**Tested** on synthetic codes only (made with the `qrcode` crate in tests, every payload fake): versions 1-40 at every level, all eight masks, damaged modules, a code with only its first block intact, drawn at 1 to 8 px per module (1.5 and 2.5 with soft edges), with quiet zones of 1, 2 and 4 modules, on light and dark pages, light-on-dark and low contrast, among text-like marks, with a logo over the middle (levels Q and H), two codes one module apart (each covered), a code that can't be read (covered as a login), finders past the 40 crowding out a small code (its finders covered), and pictures with no code (text and dark text, whole and cut into bands at every height, noise, three bullseye icons in an L); seen in part: a code cut by its region (found in the frame around it), one reaching past the frame (finders covered, read again, then found), one cut by the screen edge (not asked for again), a selected radio button (not a finder), finders cut by the picture's top or bottom edge at 3 to 8 px per module, and a login code scrolling up into a viewport 2, 7 or 23 rows a round at 4, 6 and 8 px per module with the viewport's edge at three places in its tile, read as capture and the dispatcher read a scroll (never all three finders uncovered, covered as a login in the end; up to 18 px per module passes where the new rows start a tile, the worst place); and end to end through `Sense` with real OCR running (`tests/qr_codes.rs`).

## Heartbeat

`heartbeat_ms()` is the oldest progress time among the active sources (tracker always; OCR when a scope is set, OCR is on and an engine exists; UIA when a scope is set and UIA is on). The app text reader is not one of them: it never vouches for pixels, and its supervisor replaces it when a call hangs (see Reading app text). A source inside a call that may legitimately take a while marks itself busy and counts as alive for a grace period: OCR tile 2.5 s, UIA call 3 s, UIA full-tree search 10 s. A call hanging longer stops the heartbeat and the engine's watchdog fails closed.

## Budgets

| What | Budget |
|---|---|
| Window snapshot | ~1-2 ms; at most every 33 ms, plus every 1 s |
| OCR round | 250 ms before deferring lower-priority regions |
| OCR refinement | what's left of the round, 60-150 ms per worker; at most 24 crops per region |
| OCR tile | 3 s, then cancelled |
| OCR memory | 2 048 pieces / 60 000 words; 4 096 crops / 40 000 words |
| QR scan | the OCR round's regions; ~5 ms for a whole 1080p screen (release) |
| UIA call | 1 s connect, 1.5 s transaction |
| UIA scans per tick | 250 ms |
| App text: reads per round / per window | 150 ms / 400 ms; 40 000 UTF-16 units per element |
| App text: element search | 600 nodes, 24 levels, 250 ms |
| App text: hung call | 6 s, then the reader is replaced and the window skipped for 2 min |
| Address-bar search | 400 nodes, 12 levels, 300 ms |
| `element_rect_at` | 700 ms (500 ms walk) |
| `stop()` | 5 s, then threads still in a hung OS call are left to exit |

Measured on a 1080p desktop while the machine was busy compiling (debug build): full-screen OCR pass 120-480 ms, later frames only their dirty areas; UIA password scans 13-23 ms average, 33 ms max; `element_rect_at` 2-16 ms; heartbeat age under 160 ms; `stop()` 60-115 ms.

One-shot reads of the practice sheet (release build, one thread, `scan_image`): 900-1920 px wide at 100%, first pass 50-65 ms at 1x, refinement 35-50 ms for 8-14 crops; at 125% (1600x1625) and 150% (1920x1950) 40-50 ms for 10-16 crops. Detection over the result: ~24 ms on the first call (building the patterns), 0.2 ms after that.

## Diagnostics

- `Sense::stats()` also counts OCR work: rounds, engine calls, megapixels and engine time, regions answered from memory (`ocr_cache_hits`), regions not needed (`ocr_skipped`), and the second reads (`ocr_refine_calls`, `ocr_refine_megapixels`, `ocr_refine_cached`).
- `Sense::stats()` returns counts and timings (`SenseStats`), including the app text reader's (`uia_text_*`: reads, average/max/last read time, windows, elements, candidates, units read, events, placement failures, timeouts, reader replacements). It logs the same at debug level every minute. Never any text.
- `cargo test -p veil-sense --lib uia_text -- --ignored --test-threads=1 --nocapture` runs the app text live tests: the practice sheet in Edge (throwaway profile, closed afterwards), Win32 Edit and RichEdit windows with fake text, the setting turned off, and the cost measurements in Edge and VS Code.
- `cargo test -p veil-sense --test explorer_paths -- --ignored --test-threads=1` opens File Explorer on an empty scratch folder and on Home for a moment and checks the `file_paths` covers (classes and rects only).
- `cargo test -p veil-sense --test browser_accounts -- --ignored --test-threads=1` opens Chrome with a throwaway profile on a fake reset link on `127.0.0.1`, checks that only the address bar is covered, clicks the profile button and checks the menu is covered whole; then closes Chrome and deletes the profile.
- `cargo test -p veil-sense --test veil_windows -- --ignored` opens three small windows for a moment and checks `SenseUpdate::VeilWindows`: a stand-in Veil window (`set_own_windows`) is listed with its bounds, the window above it that overlaps it comes first, one above it elsewhere is left out, and the Veil window drops out once hidden.
- `veil_sense::ocr_image(image, origin)` runs the OCR path once on the calling thread (practice mode, tests), refinement included.
- `cargo test --release -p veil-sense --lib qr::tests::scan_cost -- --ignored --nocapture` times a QR scan of a full 1080p synthetic screen, with and without a code on it.
- `cargo run --release -p veil-sense --example scan_image -- sheet.png` OCRs a PNG and runs the detectors the way live sensing does, printing categories, confidences, rects and timings (first pass, refinement, crops, engine megapixels, detection). `--no-refine` skips the second look, `--scale=N` forces the first-pass scale, `--crops` lists what was re-read. `--show-text` (with `--boxes` for word rects) prints the recognized lines: only for fake images such as renders of `app/public/practice-sheet.html`.
- `tests/practice_sheet.rs` is the regression harness: real OCR, layout and detectors over committed grayscale renders of the practice sheet (light 1280 px, dark 900 px, light at 125%), asserting every private item is covered word by word and nothing else is (labels, headings, prose), plus GDI-rendered prose, UI rows and code that must give no detections, and Cascadia Mono lines with underscores that must be read. Re-render the fixtures when the sheet's layout changes.
- `cargo run -p veil-sense --example sense_demo` prints window kinds, counts and candidate categories/rects for 15 s (`--ocr-screen` also OCRs the primary screen through a GDI grab; `--private` turns `hidePrivateWindows` on and prints each browser window's verdict with its exe, pid and rect, never its title; `synthetic` OCRs GDI-rendered fake data at several sizes, scales and both themes, then end to end through `Sense`).

## Per-browser notes

| Browser | Address bar | Autofill popup | Notes |
|---|---|---|---|
| Chrome, Edge, Brave, Chromium, Yandex | `OmniboxViewViews` | `Chrome_WidgetWin_1` popup below the field | content a11y is served by the browser process, so focus pid = popup pid. Verified live in Chrome and Edge: URL read (including a local file), masked password field 0.95, a "PIN" text field by name 0.80 then 0.90 once remembered, email and search fields not flagged |
| Opera, Opera GX | omnibox class or widest toolbar edit | same | not verified |
| Vivaldi | widest edit in the top band of its UI document | same | UI is a web document; only entered because Vivaldi is a known browser. Not verified |
| Arc | widest toolbar edit | same | not verified on Windows |
| Firefox, LibreWolf, Zen, Waterfox, Floorp | `urlbar-input` (native UIA) or widest toolbar edit (MSAA proxy) | `MozillaDropShadowWindowClass` popup | Firefox's native UIA exposes DOM ids as AutomationId (checked). Not verified end to end: a fresh profile opens a first-run Terms of Use modal that hides the rest of the browser from UIA |

## Known gaps

- Only one OCR language runs at a time (the profile's first supported one); mixed-script screens (e.g. English + Japanese) are read in that language only.
- Windows hidden behind others and then revealed (alt-tab) are not re-marked unverified; changed tiles still go through capture's tile verification and holdback.
- Toast detection for the shell relies on geometry when the title is in an unlisted language; shell flyouts docked bottom-right (volume, calendar on Windows 10) are classified as toasts too (over-covering, which is safe).
- Third-party toast-like popups are heuristic (0.7): Relaxed strictness (0.85) won't hide them.
- Autofill popups need UIA focus information; with UIA off they are reported as plain popups.
- Password fields inside apps with no UIA support (some games, custom-drawn UIs) are only found by OCR (`password=` style text), not as fields.
- Arc and Opera address bars rely on the generic edit heuristic and haven't been verified on real installs.
- Blocked links match what the address bar shows. Chrome, Edge and Firefox show the path, query and fragment by default; a browser set to show only the site there leaves link rules nothing to match beyond the host (blocked sites still work).
- Like blocked sites, a blocked link is covered once the address bar has been read (once a second): a navigation inside a window that was already checked can show the new page until then. New windows and new content stay covered by the pending-area rules meanwhile.
- Private windows: Brave, Opera, Vivaldi, Arc and Gecko builds without per-window AppUserModelIDs are not verified (see Private browser windows); the Chromium rule was checked with an English UI only. A language that writes the private annotation without brackets and isn't in the marker list would read as a normal window.
- RDP/remote and protected (DRM) content shows black in capture and is not read.
- Windows OCR drops whole lines made of long runs of `1` (e.g. the test card `4111 1111 1111 1111`) at every size, scale and theme tried; other card numbers on the same image are read. Detectors only see what OCR returns, so such a line is missed unless UIA or app knowledge covers it.
- Windows OCR sometimes reads `0` as `o` (`000` as `ooo`) in UI fonts. Number detectors fed by OCR should treat `o`/`O` inside digit runs as `0`.
- Windows OCR drops whole lines with two or more underscores in Cascadia Mono/Code (see Underscores above). Only refinement crops get the underscore erasing, so such a line is read only when the round has budget left for it; dropped values on labelled rows go first.
- Short low-contrast labels ("CVV" in muted grey at 125%) are read at some scales and not others, even on a tight crop. The black-and-white read at a smaller scale catches the practice sheet's; a label the engine never reads leaves its value without label context (CVVs need theirs).
- Refinement is best effort per round: on a slow machine or a busy round, lower-priority crops (damaged but already read lines) wait for the next time that area changes.
- App text: positions were checked on 100% displays only. UIA returns physical pixels to a per-monitor-v2 thread, so scaled monitors should line up, but that hasn't been seen live.
- App text: in a page whose layout puts visible text outside the document-order span between the six sample points (rare), that text is left to OCR. Text that's visible but not exposed (canvas, VS Code's editor, images) is OCR only too.
- App text: Chromium and Electron build their accessibility tree when a UIA client asks; the password scans already do that, and the text reader's own cost is small at rest but grows while the user scrolls (see Cost).
- Shell toast classification is unit-tested but not verified live: test toasts on the development machine showed no banner window (notifications were being held, likely by Do Not Disturb).
- Everyday apps: desktop chat, email and phone apps are covered whole rather than just their message lists, since their layouts couldn't be checked here. A profile menu shown before its first walk finishes, or an address bar read up to 250 ms after a private link shows, is covered meanwhile only by the pending-area rules and OCR's `private_link` detector. Jump lists couldn't be opened by a background process here, so they aren't handled.
- QR codes seen in part: while a code scrolls in, the rows shown before its last finder appears aren't covered (only its finders are, and only once their reach goes past the frame); a code is unscannable without all three finders, but a recording of the scroll holds those rows. Finders bigger than about 18 px per module (a code drawn some 700 px across or more) scrolling in a few rows at a time may never show whole or cut through their middle inside one region, and then show until a refresh band reads them. Only the top and bottom edges of a region are watched for cut finders (regions span their window's width). A code with rounded finder patterns (some styled codes) found whole is read as usual, but seen in part it isn't followed up (its finders don't pass the finder check).
- QR codes: tested on synthetic codes only; not yet seen on a real login page (Discord's QR login, WhatsApp Web, Steam). The login list is from the payload formats these services are known to use; one that changes its format, or a login code it doesn't know, counts as `qr_code` when it reads in full (covered only when that category is on; one that doesn't read is covered as a login). Codes drawn under perspective or rotated by other than a right angle (a photo of a phone on screen) aren't read; codes smaller than about 1.5 px per module, or with no quiet zone where the page around them is the code's dark colour, may not be found. QR codes need text recognition on (`scanning.ocr`) and an OCR language installed: they are found in its round. The app says so on the two QR switches while Read text on screen is off, and the switch itself lists QR codes among what it's needed for.
- Games: the rules are unit-tested and Windows' game list is read live (`win::games` tests), but the switch of a real game coming to the front hasn't been watched end to end (the perf benchmark's stage never takes the focus). A game that is none of the above (an unknown exe in a window that doesn't fill its monitor) is not recognised, which only means it is read like any other window.

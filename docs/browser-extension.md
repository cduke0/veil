# Browser extension (`browser/`, `crates/veil-browser-host`)

The Veil browser extension reads web pages from the inside: the exact text the page holds, where each private item is on screen, its password fields, its address and whether the window is private. The engine uses that instead of reading the browser from the outside (UI Automation into the browser's accessibility tree, and OCR of every change), which costs both Veil and the browser far more CPU and is less exact. It is optional: without it, browsers are protected exactly as before.

Supported: Chromium browsers (Chrome, Edge, Brave, Opera, Vivaldi, Chromium). Not yet: Firefox (its page area has no window of its own to place covers on, see [Known gaps](#known-gaps)).

```
 page (content script) ──runtime port──► background service worker
                                             │ chrome.runtime.connectNative("com.veil.bridge")
                                             ▼  stdio: u32 length + JSON (Chrome native messaging)
                                     veil-browser-host.exe
                                             │ named pipe, NDJSON, hello with the per-run token
                                             ▼
                                        veil-engine.exe
```

## Rules

- **The engine decides.** The extension never decides what is private: it sends page text to the engine (`browser.scan`), the engine runs the same `DetectorSet` as OCR and app text (with the user's config and secrets vault), and answers with ranges. Detection logic stays in Rust (AGENTS.md rule 6).
- **Nothing leaves the PC, nothing is kept.** Text goes extension → host → engine over local stdio and the user-only pipe, and only to the detectors. The engine doesn't store page text (each scan is stateless), the host doesn't buffer or log it, and the extension keeps it in memory only while the page is open, never in extension storage. Logs on every side carry counts and categories only, never text, URLs or titles.
- **A browser connection can only report.** The host forwards only `browser.*` methods; the engine accepts nothing else from a `browser` client (`unauthorized`) and sends it no event but `browserActive`. An extension can't read config, status or the vault, and can't change anything.
- **Idle costs nothing.** The extension does no work while Veil isn't protecting or practising (`browserActive` false): no observers, no walks, no messages beyond the attach.
- **Fail closed.** The extension only *adds* covers, *vouches* for plain page text it has read, and *slows down* re-reading of that text. Anything it can't vouch for (pictures, canvases, video, frames, plugins, text drawn by CSS, pages it can't run in, a stale or missing report, anything another window covers) is read by OCR exactly as without it. If the extension stops reporting, the window goes back to normal reading within 2.5 s, and anything changed meanwhile is still unverified and read at once. When in doubt the engine doesn't vouch: OCR reads the page as before.

## Protocol

The host connects with `hello {client: "browser"}`. Contract files: `crates/veil-protocol/src/lib.rs` (`BrowserAttach`, `BrowserScan`, `BrowserPage`, `BrowserGone`), `browser/src/shared/protocol.ts`, this section and [ipc-protocol.md](ipc-protocol.md#browser-extension).

| Method | Params | Result | Notes |
|---|---|---|---|
| `browser.attach` | `browser, browserPid, extensionVersion` | `{active}` | Once per connection, first. `browser`: `chrome`/`edge`/`brave`/`opera`/`vivaldi`/`chromium`/`other`. The host sets `browserPid` (the browser process that started it); the extension sends 0 |
| `browser.scan` | `blocks[{id, text, before, after, field}]` | `{hits[{block, start, end, category, confidence}]}` | Detection only, stateless. `text` ≤ 20 000 UTF-16 units, `before`/`after` ≤ 256 each (neighbouring text in document order, for labels), at most 400 blocks and 256 KiB of text per call. `start`/`end` are UTF-16 offsets into `text`. `field`: an input's value |
| `browser.page` | see below | — (notification) | One per browser window (its active tab). On change (a complete report goes out again at most 100 ms after any change in the page), and at least every 1 s as a heartbeat while active |
| `browser.gone` | `window` | — (notification) | The window closed |

Engine push: `{"event":"browserActive","data":{"active":true}}` whenever protecting or practising starts or stops (the only event a browser client gets). The host adds `{"event":"hostConnected"}` when it (re)connects to the engine; the extension then attaches again.

`browser.page`:

```jsonc
{
  "seq": 12,                    // per connection, increasing; older ones are dropped
  "window": { "id": 3, "left": 0, "top": 0, "width": 1920, "height": 1040,
              "focused": true, "state": "maximized", "incognito": false },  // chrome.windows, DIPs
  "tab": 55,
  "url": "https://example.com/inbox",   // the tab's URL; omitted when unknown
  "ready": true,                // the content script measured this tab's page
  "complete": true,             // everything visible outside `media` is text the extension reported
  "measuredAt": 1765300000123,  // Date.now() when the page was measured; 0 when not ready
  "dpr": 1.25,                  // window.devicePixelRatio (display scale × page zoom)
  "viewport": { "w": 1536, "h": 793 },  // innerWidth / innerHeight, CSS px
  "hits":      [ { "rect": {"x":10,"y":20,"w":180,"h":18}, "category": "email", "confidence": 0.9 } ],
  "passwords": [ { "rect": {...}, "revealed": false } ],
  "media":     [ {"x":0,"y":300,"w":640,"h":360} ]
}
```

Rects are CSS pixels relative to the top frame's viewport (`getBoundingClientRect`). Limits: 2 000 hits, 64 password fields, 256 media rects (more media means `complete` is treated as false). A tab the extension can't run in (`chrome://` pages, the Web Store, the PDF viewer, a page that hasn't loaded the script yet) is reported with `ready: false`, `measuredAt: 0` and only its `url`.

### What `complete` means

The content script says `complete` only when every piece of text visible outside `media` has been scanned by the engine and its hits are in the report. It is false:

- while any visible text is waiting for its scan, or a scan failed;
- for 250 ms after text that was never scanned, or that had hits, changed or was removed (the old pixels may still be on screen and nobody checked them);
- while hidden elements are being checked again after something that can reveal them without changing the DOM: the pointer moving onto or off an element, focus moving, a CSS transition or animation ending, the URL's `#hash` changing (`:hover`, `:focus-within`, `:target`);
- with more media than the limit.

`media` holds what the extension can't read: pictures (anything at least 32 px on one side: a line of text fits in a 300 x 20 picture), video, canvases, frames, plugins, SVG, elements with a CSS background or mask picture (gradients don't count), and elements whose `::before` / `::after` draw text, an attribute's value or a picture (CSS `content`; icon-font glyphs, quotes and list counters don't count). Which elements have those is learned once per element, a bounded number at a time, and again when its `class` or `style` changes or the pointer or focus moves onto it.

## Native messaging host

`veil-browser-host.exe` sits next to `veil-engine.exe`. The browser starts it when the extension connects and closes its stdin when the extension goes away; the host then exits.

- Registered per user for every Chromium browser: `HKCU\Software\Google\Chrome\NativeMessagingHosts\com.veil.bridge`, `...\Microsoft\Edge\...`, `...\BraveSoftware\Brave-Browser\...`, `...\Chromium\...` (Opera and Vivaldi read Chrome's key), each pointing at `%LOCALAPPDATA%\Veil\browser\com.veil.bridge.json`, whose `allowed_origins` is only Veil's extension ids: the unpacked one (`chrome-extension://jgfbonmlcggkojkjolonafjchgmbhpae/`; the manifest's `key` keeps it stable) and, once Veil is listed, each store's ([Store listings](#store-listings)).
- Reads `engine.json` (`VEIL_HOME` for dev runs), connects, says `hello` as `browser`. Until the engine is there it answers `browserActive {active: false}` and tries again every 2 s.
- Forwards extension → engine only objects whose `method` is `browser.attach`, `browser.scan`, `browser.page` or `browser.gone` (anything else is dropped), and fills in `browserPid` (the first browser process among its parents). One `browser.attach` per engine connection: later ones wait for, or get, its reply; other calls before it are refused with `not_ready`. Engine → extension: replies and `browserActive` only. Messages from the extension may be up to 8 MiB, lines to the engine up to 1 MiB (longer ones are dropped), and messages to the extension stay under Chrome's 1 MB limit.
- Never logs or keeps message contents.

## What the engine does with it

- **Which window.** A report is matched to one top-level window of the browser process (`browserPid`) whose visible `Chrome_RenderWidgetHostHWND` child has the viewport's size in physical pixels (`viewport × dpr`, within 2 px), preferring the one whose window rect matches `window` scaled by its monitor's DPI, then the focused one. No unique match: the hits are placed on every window that matches (over-cover) and nothing else below applies.
- **Covers.** `desktop = content origin (ClientToScreen of the render widget) + css × dpr`, rounded outwards, clipped to the content area. Hits become candidates of source `browser` (the text thresholds and "not sure" band, like app text), password fields `password` (0.95, revealed 0.90). Stamped with the newest captured frame when they arrive, re-placed when the window moves, dropped when the report is stale.
- **Address and private windows.** The window's `url` and `private_browsing` come from the report instead of UI Automation, so blocked sites, blocked links and private windows apply as soon as the tab changes. A private link in the URL covers the toolbar band above the page (the window's top down to the render widget) as `private_link`.
- **Less outside reading.** While a window has a fresh `ready` report, sensing leaves it alone: no address-bar reads, password scans, private-window checks or app-text reads through UI Automation (`Sense::set_extension_windows`), so the browser can switch its accessibility tree off. With `complete`, changes in the page's text area (below) are read by OCR at most once per `BROWSER_CHECK_MS` (2 s) as a safety net (`Pace::Extension`), instead of at once. Pending areas (new windows, popups, everything under Paranoid) are always read at once and never paced.
- **Vouching.** A report also tells the engine that the page's text area showed nothing private beyond its hits when it was measured. The engine marks that area verified in the temporal model for the frame at `measuredAt` (`Pipeline::vouch`): those tiles count as checked from their last change up to their next one, so they leave the stream's delay without waiting for OCR, and OCR never reads them. Any later change starts a new, unchecked epoch as usual. The engine vouches only when all of these hold, and otherwise does nothing (OCR reads as before):
  - the report matches exactly one window, and is `ready` and `complete`;
  - Paranoid is off, and sensing isn't stalled;
  - the report is fresh: its age by the engine's wall clock (`now − measuredAt`) is between −50 ms and 500 ms. The vouched frame is the one shown `age + 50 ms` ago, so the page as measured is on it or after it;
  - no window was created, destroyed, shown, hidden, moved or reordered from 100 ms before that frame (`veil_sense::last_window_change_ms`; unknown while the window hooks aren't all installed, and then nothing is vouched);
  - the windows above the browser window, listed at that moment (`Platform::windows_above`, `GW_HWNDPREV`, skipping hidden, cloaked and capture-excluded ones), are known, and none of the browser's own (its popups, autofill, menus) overlaps the page.
- **The text area.** What is vouched and paced: the page area minus `media`, minus the status strip along its bottom (32 DIP at the window's DPI: the link preview and loading bubble the browser draws there), minus every window above it, minus windows sensing knows to be see-through, minus pending areas. No pacing either when a window the scene lists from the browser itself overlaps the page.

## Installing

The app's **Browsers** page, and the Browser step of the one-minute setup, list the Chromium browsers used on this PC with Veil's extension in each (`veil_inject::browser::find_browsers`):

- **Which browsers.** One whose profiles folder exists: `%LOCALAPPDATA%\Google\Chrome\User Data`, `...\Microsoft\Edge\User Data`, `...\BraveSoftware\Brave-Browser\User Data`, `...\Vivaldi\User Data`, `...\Chromium\User Data`, and `%APPDATA%\Opera Software\Opera Stable` and `Opera GX Stable` (both Opera to the engine).
- **Added, turned off or not added.** In each profile (`Default`, `Profile N`, and Opera's folder itself) Veil reads `Secure Preferences` and `Preferences`, and in them only `extensions.settings.<id>` for Veil's ids. A file that doesn't mention one isn't parsed. An entry with a `path` or `location` is added; `state: 0` or any `disable_reasons` means turned off. Nothing is written, logged or kept.
- **Connected.** The engine's `browser.<kind>` health check while the extension is attached.

Until Veil is in the stores, adding it is "Load unpacked": Chrome on Windows installs extensions other programs ask for only from its store, and branded Chrome ignores `--load-extension` since 137. The steps give the extensions page to type in the address bar (browsers don't open their own pages for other programs), where Developer mode is, and the folder: Show the folder selects it in Explorer to drag onto the page, and Copy its path is for Load unpacked's picker. While the steps are open the page looks again every 2.5 s, and also whenever Veil's window gets focus back; when the browser has the extension the steps close.

Setup registers the host for every Chromium browser and ships the built extension in `%LOCALAPPDATA%\Veil\app\browser`; uninstall removes both. The Browsers page registers the host again (Repair) when it isn't.

### Store listings

When Veil is listed in the Chrome Web Store and Edge Add-ons, each store gives it its own id: put them in `veil_inject::browser::STORE_IDS`. The store package is the built extension without the manifest's `key`. Then:

- the host's `allowed_origins` and the Browsers page's detection include the store ids;
- **Add** on the Browsers page opens Veil's store page in that browser (`integrations_browser_store`, through the browser's App Paths name, else the default browser): one click on the store's own Add button;
- Setup asks each browser that hasn't got Veil to add it from its store (`offer_extension`): `HKCU\Software\Google\Chrome\Extensions\<id>` (Edge: `...\Microsoft\Edge\Extensions`, Brave: `...\BraveSoftware\Brave-Browser\Extensions`) with the store's `update_url`. The browser asks its user to turn Veil on. Uninstall removes the keys (`withdraw_offer`), and the browser removes the extension with them.

## Toolbar button

Veil's icon in the browser toolbar opens a small popup (`static/popup.html`, `src/popup`): Veil's link (connecting, not set up, not running, connected), whether a stream is live, and the current tab (being read, ready, needs a reload, or can't be read: the browser's own pages and the stores). Reload this page is offered when a tab loaded before the extension. The service worker keeps the popup live over a `veil-popup` runtime port, which only the extension's own pages may open, and sends it only changes. While Veil can't be reached the toolbar icon is grey and its tooltip says why.

The service worker learns "not set up" from the browser's reason when the host won't start (not found, or forbidden), and "not running" from the host refusing `browser.attach`. When the engine says inactive it attaches again, which tells a finished stream (attach answered) from Veil quitting (refused). None of this reaches Veil: it's the extension's own state.

## Known gaps

- Firefox: not supported yet. Its page area has no child window of its own, so the engine can't place page coordinates on screen exactly.
- Cross-origin frames (embedded widgets, many payment forms) are `media`: read by OCR as usual.
- Text the page draws without DOM text (canvas editors, text in images, CSS `content`) isn't seen by the extension; it reports those elements as `media`, which OCR reads.
- Browser UI drawn over the page area inside the render widget itself, other than the status strip at the bottom, is read by the 2 s safety net only. UI in a window of its own (menus, popups, autofill) stops vouching and pacing while it overlaps the page.
- A see-through overlay window over the whole screen (game and GPU overlays) is subtracted from the text area, so a page under it gets no vouching: OCR reads it as without the extension.
- Adding the extension takes a few steps (Load unpacked) until Veil is in the browsers' stores; see [Installing](#installing). The store listings themselves are still to do.

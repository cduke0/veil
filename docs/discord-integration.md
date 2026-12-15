# Discord integration

The Discord integration is an extra on top of the Veil app. It makes protection automatic when you Go Live and adds a few in-Discord controls. Everything else lives in the app. This doc covers how the mod gets into Discord and what it hooks once inside. Install and coexistence details are in [compatibility.md](compatibility.md).

Code: `mod/src/main` (Electron main process), `mod/src/preload`, `mod/src/renderer` (runtime) and `mod/src/renderer/ui` (UI). Contracts: `mod/src/shared/bridge.ts` (main/preload ⇄ renderer) and `mod/src/renderer/client.ts` (runtime ⇄ UI).

## Load chain

1. `veil-inject` prepends one guarded line to `discord_desktop_core/index.js`:
   `try { require("<mod_dir>\\main.js"); } catch (e) { console.error("[veil] loader failed", e); } // veil-loader`
2. **`main.js` (main process)**, before Discord creates its main window. It runs once per process (a global symbol guards against a second load), and every step is wrapped so a failure leaves Discord exactly as it was:
   1. Reads `%LOCALAPPDATA%\Veil\install.json` (`InstallManifest`) to find the engine, the app and the mod bundle.
   2. Creates the engine client (not connected yet) and collects host facts.
   3. Registers the `ipcMain` handlers for every channel in `shared/bridge.ts`. This happens **before** the BrowserWindow patch, so no window can ever load Veil's preload without its bridge.
   4. Patches `electron.BrowserWindow`: it replaces the `BrowserWindow` export in the `electron` require-cache entry with a subclass (other exports keep their lazy getters; nothing is evaluated early). For every window that has a preload, the subclass copies the options (Discord's object is never mutated), records the preload that was there (Discord's, or another mod's) and installs Veil's `preload.js`. Veil keeps that record in its own storage only: a map keyed by `webContents.id`, plus a `--veil-prev-preload=<base64url>` switch appended to `webPreferences.additionalArguments` (Discord's own arguments are kept). It never reads or writes `process.env.DISCORD_PRELOAD` (Vencord and BetterDiscord share that variable). If Veil's `preload.js` is missing when a window is created, the window keeps its own preload.
   5. Connects to the engine (below).
3. **`preload.js`** (only requires `electron`, so it also runs sandboxed):
   1. One `ipcRenderer.sendSync(veil:preload-init)` returns `PreloadInit`: the previous preload, the connection state, and the text of `renderer.js` and `renderer.css` (read by main from the mod folder; re-read on every load for `dev` installs).
   2. Exposes `window.VeilNative` (`VeilNativeApi`) with `contextBridge` (or directly when context isolation is off).
   3. Injects `renderer.js` with `webFrame.executeJavaScript` and `renderer.css` with `webFrame.insertCSS` at `DOMContentLoaded` (neither is affected by CSP).
   4. Loads the preload it replaced: the registry entry, else the argv switch, never itself. Unsandboxed (Discord's main window): `require(path)`. Sandboxed: main also sends that preload's source and it runs with the sandbox's own `require`. Steps 1–3 are each wrapped in `try/catch`, so step 4 always runs; errors thrown by the original preload propagate exactly as they would without Veil.
4. **`renderer.js`**: the runtime and the small in-Discord UI. It only starts on `https://*.discord.com` / `discordapp.com` pages, once per page.

### How the chain looks with other mods

Whoever patched `BrowserWindow` last runs first in the constructor:

| Setup | Order of patching | Renderer preload chain |
|---|---|---|
| no other mod | Veil | Veil → Discord |
| Vencord / Equicord / Replugged (asar shim loads first) | mod, then Veil | mod → Veil → Discord |
| BetterDiscord (its line comes after Veil's in `index.js`) | Veil, then BD | Veil → BD → Discord |

These cases are unit-tested with simulated mods in `mod/test/preloadChain.test.ts`.

## Main process

### Engine connection (`main/engineClient.ts`)

- Reads `%LOCALAPPDATA%\Veil\engine.json`. If it's missing, or its `pid` is no longer alive, it starts `install.json`'s `enginePath` (detached, hidden, at most once every 20 s; the engine is single-instance) and polls `engine.json` every 400 ms. With no install it reports `engine_missing` and checks again every 15 s.
- While the user has turned Veil off in the Veil app (`%LOCALAPPDATA%\Veil\off.json`, see [engine.md](engine.md#turning-veil-off)) and no engine is running, it starts nothing and reports `off`, looking again every 2 s; once the user opens Veil, the app starts the engine and the mod connects as usual. A running engine always wins over the marker.
- `net.connect(pipe)`, NDJSON framing (UTF-8 safe across chunks, 1 MiB line cap), `hello` first with the token and `client: "discord_mod"`. A rejected or unanswered (5 s) hello drops the connection and re-reads `engine.json` (stale token after an engine restart).
- Requests are matched by id and time out after 15 s. On disconnect every pending call is rejected with `not_ready`, the cached output id is forgotten, and it reconnects with exponential backoff (250 ms doubling to 10 s, ±20 % jitter), reset after a successful hello.
- Calls while disconnected reject immediately with `not_ready`; notifications are dropped (the region reporter re-sends a full snapshot after reconnecting).

### Bridge (`main/ipc.ts`)

| Channel | Kind | Does |
|---|---|---|
| `veil:preload-init` | sendSync | `PreloadInit` (see above); marks the sender as Veil-enabled |
| `veil:call` | invoke | engine request; replies `{ok,result}` / `{ok:false,error:{code,message}}` (Electron strips non-`Error` rejections), the preload turns failures into rejections with `{code,message}`. `hello` is refused. |
| `veil:notify` | send | engine notification (e.g. `discord.regions`) |
| `veil:host-info` | invoke | `HostInfo`, with `engineCapabilities`: the connected engine's hello `capabilities` (empty while not connected) |
| `veil:display-bounds` | invoke | physical-pixel bounds of a `screen:<n>:0` source, or null |
| `veil:open-app` | invoke | launches `install.json`'s `appPath` with `--page <name>` (`dashboard`, `live`, `rules`, `integrations`, `settings`, `security`, `unlock` (the PIN prompt); anything else becomes `dashboard`). False if the app isn't installed. |
| `veil:event`, `veil:connection` | main → renderer | engine events and connection state, relayed to every webContents that loaded Veil's preload |

### Host facts (`main/host.ts`, `main/displays.ts`)

- `hwnd`: `getNativeWindowHandle()` of the sender's window (falling back to the first window Veil patched), as a decimal string. `pid`: the main process.
- Version and channel from `resources/build_info.json` (`releaseChannel`), falling back to `app.getVersion()` and the exe name (`DiscordPTB.exe`, ...).
- Other mods, by name only (never paths): module-cache paths, the first 4 KiB of `resources/app.asar` (read with `original-fs`), and extra `require` lines in `discord_desktop_core/index.js` (`betterdiscord`, or `unknown`). The renderer adds page globals (`Vencord`, `Equicord`, `BdApi`, `replugged`).
- `displayBounds`: `desktopCapturer.getSources({types:["screen"]})` maps the source id to its `display_id`, then `screen.dipToScreenRect` gives physical pixels. Ids it can't map return null (no index guessing) and the engine resolves them itself.

## Renderer runtime

### Finding Discord internals (`renderer/webpack`, `renderer/discord/modules.ts`)

- Webpack's require comes from pushing a chunk with a unique `Symbol` id onto `window.webpackChunkdiscord_app` once a runtime has replaced its `push`, then popping it again. The runtime polls (50 ms, up to 60 s). It **never** `defineProperty`s the global.
- Discord's page runs **several** webpack (rspack) runtimes on that one array: the app bundle plus small separate ones (Sentry, fast-connect, a wasm loader). Each wraps the previous runtime's `push`, so the pushed chunk's callback receives every runtime's require, the app's first and the smallest last. Veil keeps all of them and the finders search every module cache, biggest first. On a miss the list is re-collected (at most once a second), so an app runtime that boots after a smaller one is still found. Taking only the last require (the smallest bundle) is what made the dispatcher and store checks fail on 2026 builds.
- Finders search the module cache by shape (each module's exports, `default` and named exports), never by minified names or ids: `FluxDispatcher` = has `dispatch`, `subscribe`, `unsubscribe`, `addInterceptor`; stores by `getName()` (`ApplicationStreamingStore`, `MediaEngineStore`, `StreamerModeStore`, `ChannelStore`, `SelectedChannelStore`, `UserStore`, `GuildStore`, only to name a channel the user picks as private, and `RelationshipStore`, only to tell which Friends list rows are friend requests; optional, so startup doesn't wait for it, and looked for again every 5 s while missing); Discord's native utils = has a `getPidFromDesktopSource` function (only for [stream sound](#stream-sound)). Results are cached; `waitFor` retries with backoff. Catch-all Proxies are skipped: Discord's intl message tables answer every property (`then` included), so one would pass any shape test, and a promise resolved with one never settles. The interceptor is installed as soon as the dispatcher is found; late stores are picked up in the background. If finding the modules hasn't finished once its timeouts have passed, Veil attaches anyway and the self-test says what's missing.
- No webpack code patching. Veil uses Flux, stores, one wrapped media-engine instance and the DOM.

### Go Live source swap (critical)

- `session.prepare` runs on every (re)connect and after each stream; the runtime caches `outputSourceId` so the swap is **synchronous**. A disconnect clears it (a new engine run has a new output window).
- A Flux interceptor (`stream/interceptor.ts`) sees every action. Only `STREAM_*` and `MEDIA_ENGINE_*` types get a second look: `STREAM_START`, and any other such action that carries a capture source id. The payload is walked (depth 6, cycle-safe) for `screen:…` / `window:…` strings under `sourceId`-style keys anywhere, or `id` inside desktop/source/description objects, so `{sourceId}`, `{settings:{desktopSettings:{sourceId}}}` and `{desktopDescription:{id}}` shapes are all handled. `pid` and `sourceName` are kept (Discord doesn't take the stream's sound from `pid`; see [Stream sound](#stream-sound)). The moment a rewrite sticks, the interceptor reports the real id synchronously (`onSourcePicked`), before Discord's stores see the action; a new `STREAM_START` first reports null.
  - **Disabled** (`config.enabled` or `discord.autoProtect` off): the action passes through untouched.
  - **Veil turned off** (connection `off`: the user turned Veil off in the app, so no engine runs on purpose): treated like disabled, whatever the last config said. The action passes through untouched, the media-engine guard lets the real source through, and after a new `STREAM_START` a warning notice (`mod_veil_off`) says "Veil is off, so this stream isn't protected. Open Veil to turn it back on." This isn't a failure to fail closed on: it's the clean way to stream without Veil, and only the Veil app (with the PIN, when one is set) turns Veil off. An engine that crashed or was killed is `disconnected`, never `off`, and still blocks and asks.
  - **Available**: every found id is rewritten in place to `outputSourceId`; after the dispatch, `session.start` gets the real id, `displayBounds` for screens, the output id and the context (`dm` / `group_dm` / `guild_voice` / `stage` / `call`, from `ChannelStore`'s channel type and the action's `streamType`). Until the engine delivers frames the output window shows its black standby card. A failed `session.start` leaves viewers on that black card and shows an error notice.
  - **Safe-start check** (`stream.safeStart`, on by default; only a new `STREAM_START` that would be protected): the action is held, unmodified, while the runtime runs the shared safe-start flow (`shared/safeStart.ts`): `safeStart.check` with the real source id (and `displayBounds` for screens). Clean, an error, an engine without the method, or no answer within 2.5 s → the original action is re-dispatched and protected as above. Something private open → the safe-start prompt (below): "Hide it" (`safeStart.hide`, then go live), "Go live anyway", or Cancel (nothing is dispatched; the next Go Live is checked again). With `stream.holdUntilClean` it checks again every 2 s and goes live once clean, or after 60 s anyway. Repeated Go Live presses while it checks are swallowed; the re-dispatch isn't checked again, and still fails closed into the "can't protect" prompt if protection broke meanwhile. Source changes, unprotected starts and the media-engine guard are never held.
  - **Unavailable** (a critical self-test check fails, the engine is down, or there is no output id): the action is dropped and `client.askGoLiveUnprotected(problems)` opens the prompt. "Go live anyway" re-dispatches the original action object, unmodified, and lets this stream's later source actions through; the next Go Live is judged afresh.
  - A rewrite that doesn't stick (frozen payload), a `STREAM_START` with no recognisable source and no media-engine guard, or any exception on a Go Live action all fail closed into the same prompt.
- `STREAM_STOP` / `STREAM_DELETE` for the current user's stream key (others' streams are ignored), or the streaming store reporting no active own stream after one was seen, → `session.stop`, then `session.prepare` again.

### Defense in depth

- **Media-engine guard** (`stream/mediaEngine.ts`): methods named like `set…GoLive…Source` / `set…Desktop…Source` on `MediaEngineStore.getMediaEngine()` are wrapped on that instance (idempotent). A non-Veil id is swapped for the output id when protection is expected; with no output id the call is dropped (no capture beats raw capture) and the user is told. A swap also starts the session if the interceptor couldn't read the action. A call let through unchanged because it already names Veil's window gets one more look (`adjust`) for its sound source, below.
- **Post-start verification** (`stream/verify.ts`): 2.5 s, 6 s and 12 s after a protected start, the ids reported by zero-argument source getters on the streaming and media-engine stores, plus the ids the guard saw since the swap, must all be Veil's output id. A different id stops the stream at once; no evidence by the last check also stops it. Either way the user gets an error notice.

### Stream sound

Discord picks a stream's sound by **process**, not by window (seen in Discord 1.0.9271's web client and `discord_voice`). When the Go Live source is set, its media engine store asks the native utils `getPidFromDesktopSource(sourceId)`: the owner of a `window:<hwnd>`, or `1` for any `screen…` source ("the PC's sound except Discord"). It hands that to the media engine as `desktopDescription.soundshareId`, and the voice engine captures that process tree's audio with WASAPI process loopback (`soundshareLoopback`, Discord's default; its older hook capture is used only when the user turns the experimental method off). After the swap the source is Veil's output window, whose owner is `veil-engine.exe`. It plays nothing, so viewers heard silence for window and screen shares alike.

What Veil does (`stream/soundshare.ts`, wired in `runtime.ts`):

- It remembers the source the user picked for the current stream: the interceptor reports it when it swaps the id, the media-engine guard when it swaps one. A new `STREAM_START` and the end of the stream forget it.
- When a media-engine setter call already names Veil's window and carries a numeric `soundshareId` (sound on), the guard's `adjust` hook sets `soundshareId` to what Discord itself would have used for the picked source: `getPidFromDesktopSource(picked)` (the app's process for a window, `1` for a screen), passed through `getAudioPid` in hook mode, as Discord does. This happens in place, before Discord's method runs, and nothing else in the call changes: the source id stays Veil's, and so does the `sourcePid` Discord keeps for its video hook and game detection. Video can't come from the real source this way.
- Left alone, and so silent, rather than guessed:
  - Sound turned off in Discord's Go Live (`soundshareId` null).
  - No picked source, for example when the user picks Veil's own window in Discord's list.
  - Discord can't resolve the process, or its utils are missing (self-test `stream_sound` fails, a warning only).
  - The picked source is Discord itself: Discord's own voice must never reach its stream.
  - Discord's older hook capture on a window. Discord sets its hook up for the process it resolved (Veil's), so pointing elsewhere would likely only trade silence for a capture error. The user gets one notice per stream (`mod_stream_sound`) to turn the experimental method back on. A screen's `1` needs no hook and is always routed.
- No echo: a window share sends only that app's process tree. A screen share gets the same whole-PC sound (`1`) Discord uses without Veil, which leaves out Discord's own playback (other people's voices). The microphone isn't playback, so it's in neither. (Discord's behaviour here, not Veil's: confirm on a real stream.)

**The sound isn't held back.** Viewers hear it about `Status.latencyMs` before they see the matching frame: the stream delay (the hold-back, 50 / 100 / 200 ms on Relaxed / Balanced / Paranoid, or more while the adaptive delay has stretched it) plus capture and compose time. Holding it back would need the engine to capture the source's sound, delay it and play the delayed copy for Discord to capture. Discord only captures what a process really plays: process loopback is taken after the app's session volume, mute and stream volume. On Windows 11, a muted session, volume 0 and stream volume 0 all captured as exact silence, while a -70 dBFS tone at full volume was captured at full strength, on the default output and on every other active output. So the delayed copy would have to play out loud and the user would hear everything twice. The only clean way to sync would be playing the delayed copy to an output device the user doesn't listen to (a virtual audio cable, which needs a third-party driver), with per-app mixing for screen shares so the copy isn't recaptured. That isn't built. The app says the sound isn't held back next to the hold-back setting. The adaptive delay keeps that offset small: it only grows while checks are slow, and eases back after.

### Streamer Mode

When the user's stream goes live and `stream.autoStreamerMode` is on (off by default: Streamer Mode stays the user's choice) and Veil is enabled, Veil dispatches `STREAMER_MODE_UPDATE {key:"enabled", value:true}` if Streamer Mode is off, and remembers that it did. When the stream ends it turns it back off only if Veil turned it on and it's still on. Muting Discord's sounds (below) turns Streamer Mode on for the stream too, the same way.

### Discord's own sounds while live

**Can Discord's message pings and other sounds reach the stream?** Discord's stream sound is chosen by process (see [Stream sound](#stream-sound)):

- A window share of another app sends that app's process tree only: Discord's sounds can't be in it.
- A share of Discord's own window is kept silent by Veil.
- A screen share sends "the PC's sound except Discord" (`soundshareId` `1`), and here it isn't certain. Discord plays its notification sounds (pings, joins and leaves, the stream's own sounds) as web audio, which Chromium outputs from a separate audio service process, a child of Discord's main process. Its voice engine, which plays other people's voices, runs elsewhere. Whether Discord's "except Discord" leaves out its whole process tree or only the voice engine's process is up to its native voice module, and it hasn't been heard on a real stream yet.

Unknown counts as "can reach" (fail closed), so Veil silences them while live: with `discord.muteSoundsLive` on (off by default, since it needs Streamer Mode) and Veil enabled, going live turns on Streamer Mode's own **Disable Sounds** (`STREAMER_MODE_UPDATE {key:"disableSounds", value:true}`), which only takes effect while Streamer Mode is on, so Streamer Mode is turned on too if it's off. When the stream ends, each is turned back off only if Veil turned it on and the user hasn't turned it off already; a setting that can't be read then is turned off anyway, since Veil set it and Discord would keep it. This also keeps pings out of a microphone when the user streams with speakers.

- The setting is read from the store's saved settings (`getSettings()` or `getState()`); without those, from its `disableSounds` getter, which is the setting only while Streamer Mode is on, so Veil waits for Streamer Mode (up to ten looks, 100 ms apart) rather than guess. A setting the user already had on is left alone, and so is one they change mid-stream.
- If the mute can't be read or didn't take effect after 500 ms, the user gets one notice (`mod_mute_sounds`) saying to turn on Disable Sounds themselves. Self-test `mute_sounds` (a warning only) says whether the store has the setting.
- Discord saves both settings, so what Veil changed is saved too: two flags (`{"streamerMode":true,"sounds":true}`) under `veilStreamerModeChanges` in the page's local storage, removed once both are put back. If Discord reloads, crashes or is closed while live, the next start puts both back as soon as Streamer Mode's store is found (or at the end of the stream, if one is already on). What can't be put back (the dispatch failed) stays saved for the next try. Discord removes `window.localStorage` once loaded, so the mod takes it at startup, or through a fresh frame's `localStorage` getter called on the page; without either, nothing is kept and a crash mid-stream leaves both on.
- Changing the switch mid-stream applies from the next stream.

### DOM regions

While live or practising (Discord's view or the engine's `live`/`starting`/`practice` state, and Veil enabled), a `requestAnimationFrame` loop measures and sends `discord.regions`. It measures only when a MutationObserver (body subtree, layout-relevant attributes), a ResizeObserver (document plus every measured element), a captured `scroll` or a window `resize` signalled a change, at most every 66 ms, plus a safety re-measure every second. Results are diffed (0.5 px tolerance, `dpr` and the gate's state included) and only changes are sent, as full snapshots with increasing `seq`, each carrying the gate's state (`gate`, below). On stop it sends one empty snapshot with `gate: null` ("not measuring"); after a reconnect, and after every successful `discord.attach` (the engine forgets a window's regions on attach), it re-sends at once.

Each snapshot also says which theme Discord shows (`theme`, `renderer/regions/theme.ts`): `light` or `dark` from Discord's global theme class on `<html>` or `<body>` (`theme-light`; `theme-dark`, `theme-darker`, `theme-midnight`), else from the page background's brightness, null when it can't tell. A theme change alone is a change worth sending (a MutationObserver also watches `<html>`'s class). With `style.matchTheme` the engine colours labels and solid blocks to match it during this Discord's Go Live.

Rects are `getBoundingClientRect()` CSS pixels, padded 2 px, rounded outward and clipped to the viewport. Region keys are `<group>:<n>`. Only rects and categories leave the page; no text is read except testing input values for an invite-link pattern in place.

Selectors live in one registry (`renderer/regions/selectors.ts`). Classes are matched by prefix (`[class^="p_"], [class*=" p_"]`), several fallbacks per group, nested matches collapsed:

| Group | Category | What | Only when |
|---|---|---|---|
| `dm_list` | `discord_dms` | DM list (`privateChannels_`) | |
| `dm_chat` | the gate's | the open channel's messages (`chat_`, `chatContent_`, `messagesWrapper_`, `callContainer_`, `chat-messages` list) | the gate hides it |
| `dm_composer` | the gate's | its text box (`channelTextArea_`) | the gate hides it |
| `dm_header` | the gate's | its header (`upperContainer_`, title bar) | the gate hides it |
| `dm_members` | the gate's | member list, DM profile panel, search results, thread sidebar | the gate hides it |
| `private_channel_entries` | `discord_private_channel` | picked channels' entries in a server's channel list and links to them (`[data-list-item-id="channels___<id>"]`, `a[href$="/<id>"]`; digit-only ids, at most 100) | a channel is picked and not shown |
| `gate_fallback` | the gate's | the whole window | the gate hides a channel the URL says is open, but `dm_chat` found nothing (fail closed) |
| `invite_links` | `discord_invite` | `discord.gg/`, `discord.com/invite/`, `discordapp.com/invite/` links | |
| `invite_embeds` | `discord_invite` | invite embeds | |
| `invite_modal` | `discord_invite` | "Invite people" link field (input value test) | |
| `account_details` | `discord_account` | My Account card (email, phone) | |
| `account_connections` | `discord_account` | Connections | |
| `account_switcher` | `discord_account` | account switcher | |
| `friend_requests` | `discord_friend_request` | rows of the Friends list whose person has a pending request, incoming or sent (`peopleListItem_` rows or `[data-list-item-id^="people-list___"]`, matched to `RelationshipStore` types 3 and 4 by user id) | always measured; without readable relationships, or for a row that carries no user key, every row is covered (fail closed) |
| `notes` | `discord_note` | the note box in a profile popout, full profile or a DM's profile panel (the text area inside `userPopoutOuter_`, `userProfileOuter_`, `userProfileModalOuter_`, `biteSizeOuter_`, `fullSizeOuter_`, `profilePanel_`, `userPanelOuter_`), and `note_` / `noteTextArea_` / `userNote_` elements | |
| `toasts` | `discord_toast` | in-app toasts and notification popups | |

"The gate's" category is `discord_dms` for a DM or group DM and `discord_private_channel` for a picked server channel. Streamer Mode already hides some of these; DOM regions are defense in depth.

Friend requests and notes are switched with their categories (`discord_friend_request`, `discord_note`) on the Veil app's Discord & apps page; the engine drops regions of a category that is off. Which rows are requests comes from `RelationshipStore` (`getMutableRelationships()` or `getRelationships()`, either a type number or an object with `type` per user id); only ids and types are read, and only rects and categories leave the page. Friend requests also reach the screen as Discord's own toasts (the `toasts` group) and in the DM list's message requests (`dm_list`).

### DMs and private channels (the gate)

Code: `renderer/regions/gate.ts` (pure: what's open, and the state machine), wired in `runtime.ts`. While live or practising, an open DM, group DM or a server channel the user picked as private (`discord.privateChannels`, and threads inside one) is **hidden whole**: its messages, text box, header and side panels, as above. It reaches the stream only after the user presses **Show** on it, and only for that visit.

- **What's open** comes from `SelectedChannelStore` + `ChannelStore` (type 1 DM, 3 group DM; a picked id, or a thread type 10–12 whose `parent_id` is picked), cross-checked with the URL (`/channels/@me/<id>`, `/channels/<server>/<id>`). Either one saying "hide" is enough. The gate is **unknown** when they disagree (mid-navigation), when the open channel isn't loaded yet, or (stores missing, channels picked) when a server channel might be a thread of a picked one. Unknown means hidden, and Show isn't offered. A channel the category switch turns off (`discord_dms`, `discord_private_channel`) isn't gated at all.
- **Shown for this visit**: the gate remembers one channel id (in memory only). It's forgotten, so the channel is hidden again, when Discord switches to any other channel (`CHANNEL_SELECT`, acted on before the stores catch up, and the selected-channel store's change), the channel is closed or deleted (`CHANNEL_DELETE`), the gate becomes unknown or stops applying (unpicked, category off), the stream or practice ends, Show is turned off (`discord.allowShow`), the user presses Hide, or the Veil app asks (`discord.hideShown` → the `discordHideShown` event). Coming back to a channel finds it hidden again. Hiding sends a snapshot at once rather than waiting for the next frame.
- **Fail closed when Veil can't find it**: if the gate hides a channel the URL says is open but `dm_chat` produced no region (a Discord update renamed its classes), `gate_fallback` covers the whole Discord window. Finding only the text box doesn't count.
- **What the engine hears**: `gate: {kind, shown}` with each snapshot: `kind` is `dm`, `group_dm`, `private_channel` or null, never an id or a name. The engine keeps a Discord window **covered whole** (as "not checked yet") from `discord.attach` until a snapshot with a `gate` arrives, after a snapshot with `gate: null` (the mod stopped measuring, so the next stream starts covered), while the mod's pipe is gone but the window is open, and after `discord.hideShown` until the mod reports nothing shown. See [ipc-protocol.md](ipc-protocol.md#discordregions-and-the-gate).
- **Picking channels**: from Discord's channel menu (below) or the Veil app's Discord & apps page (paste a channel link or ID). Only the channel id and a name to recognise it by are kept, in the user's config file. The menu names it `#channel (Server)` from `ChannelStore` and `GuildStore`; no DOM text is read.

### Paste guard

Code: `renderer/guards/paste.ts` (wired in `runtime.ts`), the question in `ui/confirm.tsx`. Switch: `discord.pasteGuard` (on by default), on the Veil app's Discord & apps page; Veil's master switch turns it off too. It needs no Discord internals, so it is installed as soon as the renderer runs.

When the user pastes into a Discord message box (the chat's rich text editor or a text area inside `channelTextArea_`, so also threads, DMs and the edit box; never search, settings or profile fields), a capture-phase `paste` listener on the window holds the paste: `preventDefault` and `stopImmediatePropagation`, so neither Discord nor another mod sees it yet. The text goes to the engine as `paste.check` (in overlapping pieces of 128 Ki characters, at most eight, for very long pastes; pieces never split a character), and only categories come back (rules in [detection.md](detection.md#paste-guard-detectpaste)).

- **Nothing found**: the paste is replayed at once.
- **A secret found**: a small confirm asks, for example "Paste a key or token into this channel?", or "Paste a secret from your vault into this channel?" when the paste holds a value saved in the Veil app's secrets vault (`vault_secret`; the vault itself is managed only in the app) (the open chat's kind from `ChannelStore`: "this channel", "this thread", "this DM", "this group DM" or "this chat"). Never a channel's name, since the question is on screen and a private channel's name must not reach the stream, and never the pasted text. Cancel is the primary, focused answer, and Esc or clicking outside also cancel; focus and the caret go back to where the paste was made. "Paste anyway" replays the paste there. If something removes the question from the page, it counts as Cancel.
- **Replaying** first puts the caret back where it was when the user pasted (focusing the box after a question would put it at the start), then does what the browser would have done, in three steps, stopping at the first one a handler takes (`preventDefault`): a new `paste` event with the same clipboard data (every text type, so Discord's own paste handling is unchanged) on the original target, marked so the guard lets it through; then the `beforeinput` `insertFromPaste` event a real paste is followed by, with the same data (rich text editors, Discord's included, take rich pastes and pastes copied from Discord itself, with mentions and emoji, from this one); then the plain text typed in with `insertText`.
- **Typing order**: while a paste is being checked, keys typed into a message box wait behind it (capture-phase `keydown`, `preventDefault` and `stopImmediatePropagation`): typed characters, Enter, Backspace and Delete. When the paste is in, they follow in order: text with `insertText`, other keys as a new `keydown` that Discord's handlers see (Enter sends the message, paste included), and, if no handler takes one, what the browser would do (`insertParagraph` or `insertLineBreak`, `delete`, `forwardDelete`). If the paste was cancelled, a plain Enter typed behind it is dropped, so the rest isn't sent as if the paste were in it. Shortcuts (Ctrl, Alt or Meta with a key, Ctrl+Alt counts as AltGr typing), arrows, Tab and Esc are never held, and nor is input while an input method is composing. Keys are only held while the engine answers, never while the question is open. A second paste made meanwhile waits behind the first, so pastes keep their order too.
- **Never blocks typing, fails open**: only pastes are held, and only when the engine is connected and has the `paste_check` capability (an older engine: nothing is held and `paste.check` is never sent), the paste has at least 6 characters of text (the shortest value the vault takes) and no files (uploads go straight through, untouched). No answer within 1 s, an engine error (`not_ready` when 16 checks already wait included) or a broken prompt, and the paste goes in as if Veil weren't there. A paste another handler already took is left alone. The engine checks pastes on each connection's own thread, so a long paste never delays `discord.regions`.
- **Privacy**: the text never leaves the PC and is never logged or kept, in the mod or the engine; logs say only which kinds were found and whether the user pasted anyway.

### QR login warning

Code: `renderer/guards/loginQr.ts` (wired in `runtime.ts`), the question in `ui/confirm.tsx`. Switch: `discord.qrLoginWarning` (on by default), on the Veil app's Discord & apps page; Veil's master switch turns it off too. It applies while the user is live or practising, the same window as DOM regions. Spotting QR codes on the screen itself is the engine's job; this is only Discord's own UI.

A Discord login QR code holds a login link (`discord.com/ra/<code>`). Opening someone's login link on a signed-in Discord, and confirming, signs their device in to your account: a classic account-stealing scam, often run while the victim streams.

- **Discord's QR login on screen** (the login screen's QR code, also shown when adding an account; `qrLogin_`, or `qrCode_` / `qrCodeContainer_` inside `authBox_`, so an authenticator setup's QR code doesn't count): a warning notice (`mod_qr_login`) when it appears, once per appearance. A MutationObserver on the page, at most every 250 ms, only while live or practising.
- **A login link clicked** (`http(s)://[www.|ptb.|canary.]discord[app].com/ra/...`, by its `href`; click and middle-click): a capture-phase listener holds it and asks "Open a Discord login link?" (Cancel is primary). "Open anyway" clicks it again and lets that click through. If the question can't be shown, the link stays closed: not opening a link blocks nothing else.
- **A login link's page inside Discord** (path `/ra/...`): a warning notice (`mod_login_link`), once per visit.
- No text is read: elements by class prefix, links by `href`, the page by its path. Logs say only which warning fired and the answer.

### Self-test

Runs at startup, again whenever its inputs change (connection, output id, config, late modules, UI mount points, a selector group seen for the first time), and synchronously before every Go Live. It goes to the engine in `discord.attach` (with host info and `coexistingMods`) on every connect and whenever the result changes, then the UI starts (`startUi(veil())`).

| Check id | Critical | Passes when |
|---|---|---|
| `webpack` | yes | webpack's require was obtained |
| `flux_dispatcher` | yes | dispatcher found |
| `flux_interceptor` | yes | the Go Live interceptor is registered (seen in the dispatcher's interceptor list) |
| `stream_store` | yes | `ApplicationStreamingStore` with `getCurrentUserActiveStream` |
| `stream_verify` | yes | store source getters or wrapped media-engine setters exist |
| `engine_connected` | yes | engine pipe connected |
| `output_source` | yes | an output id from `session.prepare` is cached |
| `streamer_mode_store` | no | `StreamerModeStore` found |
| `channel_stores` | no | `ChannelStore` and `SelectedChannelStore` found |
| `media_engine_setters` | no | at least one source setter wrapped |
| `stream_sound` | no | Discord's native utils found and source setters wrapped, so stream sound can follow the picked source |
| `mute_sounds` | no | Streamer Mode's "Disable Sounds" can be read and set, so Discord's sounds can be muted while live |
| `dom:<group>` | no | the selector group matched at least once this run |
| `ui:stream_controls_mount` | no | controls docked next to Discord's buttons (not floating) |
| `ui:settings_mount` | no | Veil entry added to Discord's settings |
| `ui:gate_control_mount` | no | Show / Hide docked in the channel header (reported once docked; not floating) |
| `ui:channel_menu` | no | "Hide while streaming" added to a channel menu (reported once it worked) |

Critical failures become `RuntimeState.problems` (plain English) and the prompt's text.

### In-Discord UI (kept small)

Built with Preact into Veil-owned roots, styled with Discord's CSS variables (light/dark follow automatically; fallbacks for both), quick ease-out motion, and no motion when the OS asks for reduced motion or `app.reduceMotion` is on.

- **Stream controls** (while live and `discord.streamControls` is on): a Veil badge (the eye mark) with the live hidden count (counts up, pulses gently when it rises; green protected, amber starting/paused/protection off, red not protected/panic), then panic, pause, protection off, spotlight, click to reveal, click-to-hide and "Open Veil" (`--page live`). Protection off calls `control.protectionOff` with the user's default time; while it's off the button shows the time left (`Status.protectionOffMs`) and turns it back on (`control.protectionOn`). Under Paranoid it opens the Veil app on Home instead, where the user confirms (Discord never confirms for them). Spotlight toggles `control.spotlight` (the window the user was in before Discord), click to reveal starts `control.reveal`; a reveal that isn't allowed shows a warning toast here. The engine's `protection_off` notice is a toast too. The bar wraps onto a second row when the panel is narrow. Docked right under the voice panel's action buttons (`panels_` → `actionButtons_`), else on top of the panel stack, else a floating pill at the bottom of Discord's window. Re-mounted when Discord re-renders.
- **"Veil can't protect this stream"** prompt: lists the problems; Cancel is primary and focused; Esc and clicking outside cancel; "Go live anyway" is the secondary action.
- **Safe-start prompt** (`ui/safeStart.tsx`, words in `shared/safeStart.ts`, shared with the Veil app): "Before you go live" with one line per kind ("Your password manager is open. It'll be hidden on stream.", "A key or token is on screen. It'll be hidden on stream."), never what was found. **Hide it** (primary and focused, when there are windows to minimize), **Go live anyway**, Cancel; Esc and clicking outside cancel. With hold until clean the title is "Waiting for a clean screen" with a countdown ("Going live anyway in 0:42"), and it closes by itself once the screen is clean. Same look as the prompt above, amber icon.
- **Guard questions** (`ui/confirm.tsx`): "Paste a key or token into this channel?" (the [paste guard](#paste-guard)) and "Open a Discord login link?" (the [QR login warning](#qr-login-warning)). Same look and keys as the prompt above, with an amber icon: Cancel is primary and focused, Esc and clicking outside cancel. Never shows the pasted text.
- **Show / Hide on a hidden channel** (`ui/gateControl.tsx`): while the gate hides the open DM or private channel, a small pill at the start of its header toolbar (`section[aria-label="Channel header"]` or `upperContainer_` → `toolbar_`) says "Hidden on stream" with **Show** (when `discord.allowShow` is on and the gate is sure what's open), or "Shown on stream" with **Hide**. Without a header it floats at the top of Discord's window. The pill sits inside the covered header, so viewers never see it while the channel is hidden.
- **"Hide while streaming"** in a server channel's right-click menu (`ui/channelMenu.ts`): the channel comes from the right-clicked list entry (`data-list-item-id="channels___<id>"`) or channel link; a menu with id `channel-context` (or `thread-context`) opening within 1.5 s gets one item, in a group of its own after the first group, with classes copied from Discord's own items. It picks or unpicks the channel ("Stop hiding while streaming") and closes the menu with Escape. DMs get no item: they are hidden anyway. If the menu isn't found, nothing is added and the self-test says so.
- **Veil entry in Discord settings**: when the settings layer (`standardSidebarView_`) opens, a "Veil" item copying Discord's own item classes is inserted above the last separator. Its page (overlaid on the content region) shows status (protected / needs attention with problems / auto-protect off / Veil isn't running), the auto-protect toggle, the paste guard toggle (`discord.pasteGuard`; every guard is also on the Veil app's Discord & apps page), and **Open Veil** (`--page dashboard`). Skipped, and reported in the self-test, if the sidebar isn't found.
- **Notices**: engine and runtime warnings/errors as small toasts, bottom right.
- **"Not sure" prompt** (`ui/notSure.tsx`): while this Discord is live and Veil protects the stream (`RuntimeState.live` and `Status.state` live), the open prompt (`Status.notSure`) sits at the top of the notice stack: "Veil wasn't sure about an email address. It's hidden." with Keep hidden, Show (on stream, until it changes) and, when more are waiting, the count and Keep all hidden, answered with `notSure.answer`. Kind only. An answer that can't reach the engine leaves it hidden and says so in a toast. The app shows the same prompt and holds the setting.
- **Stream summary** (`ui/toasts.tsx`, with `reports.enabled` and `reports.discordSummary`): when a Go Live ends and the engine sends `reportReady`, a toast in the same stack says "Stream over. Veil hid 12 things." with the top kinds and any late covers (counts and kinds only) and a **See report** button that opens the Veil app on its Reports page (`--page reports`). Only for a session this Discord was live for (the session id seen while `runtime.live` and the engine said `live` or `starting`), so a stream the app ran, or another Discord's, never shows here; a report shows once. The whole report, settings and history are in the app.
- **PIN lock**: Discord never asks for the PIN (anything typed in Discord could be on stream). `VeilClient` keeps `lock.status` for this connection (`client.lock`, `lockChanged`, refreshed on connect and on `lock` events; marked locked whenever a call fails with `locked`). While locked, protection off, click to reveal and Show open the Veil app with `--page unlock` (`client.openUnlock()`, plus a "Veil is locked" toast) instead of acting; their tooltips say so. Saving from the settings entry or the channel menu while locked does the same. The engine enforces it anyway: a locked Discord's Show isn't honoured. Panic, pause, spotlight and click to hide always work.
- **Keyboard and screen readers**: the stream controls are a toolbar with one tab stop (arrow keys, Home and End move between enabled buttons), every button has a name, and the toggles say pressed or not. The badge is an image whose name has the count; it isn't a live region (the count changes all the time). A hidden status line says only the state ("Veil: Paused") so a screen reader hears state changes once. Both dialogs keep Tab inside them (`trapTab`) and return focus on close. Notices are read once from one polite region. The settings tab is reachable with Tab (Discord's own arrow-key navigation doesn't know it), and the Show / Hide pill's buttons name what they show or hide. Windows contrast themes get edges, pressed states and a focus ring back through `forced-colors` rules in `styles.css`.

## Manual verification (real Discord)

Unit tests cover the logic with synthetic fixtures; these need a real Discord. Use a test account and a second account or device to watch. Run each block on Stable without mods, then with Vencord (or Equicord), and once on PTB or Canary. With BetterDiscord, repeat the load and Go Live blocks.

**Keyboard and screen reader** (Narrator or NVDA)
- [ ] Tab reaches the stream controls once; arrow keys move along them; each button is read with its name and pressed state; pausing is announced once as "Veil: Paused", and the hidden count isn't read out as it changes.
- [ ] The go-live prompt and the paste and login-link questions take focus on Cancel, keep Tab inside, close with Esc and give focus back.
- [ ] The Veil settings tab is reachable with Tab; "Hide while streaming" in the channel menu is reachable with the arrow keys (Discord's menu navigation may skip injected items; if so, it's reachable with the mouse only and the app's private channel list is the keyboard path).

**Load and coexistence**
- [ ] Discord starts normally; DevTools console shows `[veil] Go Live hook installed` and no Veil errors.
- [ ] With Vencord: Vencord's settings and plugins still work; the Veil app's Discord & apps page lists `vencord` as a coexisting mod.
- [ ] With BetterDiscord: BD loads and its plugins work; `betterdiscord` is listed.
- [ ] Rename the mod folder and restart Discord: Discord (and other mods) load normally without Veil.
- [ ] `discord.attach` arrives at the engine with the right channel, version and HWND, and a self-test with all critical checks passing.

**Go Live**
- [ ] Go Live with a screen in a server voice channel: the viewer sees the protected output (a test secret on screen is covered); the stream preview thumbnail is protected too.
- [ ] Same for a window source, a DM call, a group DM call and a Stage.
- [ ] Change the stream source mid-stream ("Change Windows"): it stays protected.
- [ ] Stream sound, with a second account listening: a window share plays that app's sound only, a screen share plays the PC's sound; neither carries Discord's own voices or your microphone back; "Change Windows" switches the sound to the new app; Sound off in the Go Live dialog stays silent. The sound arrives slightly before the matching picture, by about the hold-back.
- [ ] With Discord's experimental audio capture method turned off: a window share is silent and Veil says so once; a screen share still has sound.
- [ ] Multi-monitor: streaming monitor 2 protects monitor 2.
- [ ] Stop streaming, leave the call, and get disconnected: the engine session stops each time.
- [ ] Another user's stream ending in the same channel doesn't stop yours.
- [ ] Stop a Go Live that hid something: the "Stream over" toast shows bottom right with the count and kinds; **See report** opens the Veil app on Reports with that report on top. With "Summary in Discord" off (Reports page), no toast. A stream started from the Veil app shows no toast in Discord.

**Safe-start check**
- [ ] With a password manager (or a throwaway banking page) open on the shared screen, Go Live shows "Before you go live"; Hide it minimizes it and the stream starts protected; Cancel doesn't start a stream; Go live anyway starts it (covered).
- [ ] A clean screen goes live after a short pause (under 2 s), with no prompt; with the engine slow or closed nothing waits longer than 2.5 s.
- [ ] Hold until clean on: the prompt counts down, closing the password manager starts the stream by itself within about 2 s, and after 60 s it goes live anyway.
- [ ] The held and re-dispatched Go Live starts the stream normally in every share type (screen, window, DM call, Stage), with sound, and the preview thumbnail is protected.

**Disabled vs broken**
- [ ] Auto-protect off (Discord settings entry or the app): Go Live streams the raw source with no prompt.
- [ ] Engine closed: Go Live shows "Veil can't protect this stream"; Cancel doesn't start a stream; "Go live anyway" starts an unprotected stream; the next Go Live asks again.
- [ ] Engine killed mid-stream: the stream freezes or ends, never shows the raw screen.
- [ ] Turn Veil off in the app (no stream): the engine and app exit; Discord's Veil settings say "Veil is off"; Go Live streams the raw source with no prompt and a "Veil is off" notice; nothing restarts the engine (wait a minute, restart Discord, sign out and in). Opening Veil turns it back on and the next Go Live is protected.
- [ ] Turn Veil off while a Go Live is protected: the stream goes black or ends, never shows the raw screen.

**Streamer Mode**
- [ ] Off before Go Live: it turns on when live and off after.
- [ ] Already on before Go Live: it stays on after.

**Discord's sounds while live** (a second account listening)
- [ ] Before turning the mute on, find out whether pings reach a screen share at all: with `muteSoundsLive` off, share a screen with sound and get a DM from a third account. Write down whether the viewer hears the ping, and update this doc and the features row.
- [ ] With the mute on: Streamer Mode → Disable Sounds turns on when live and off after; the DM ping, join and leave sounds are silent for you and the viewer while live.
- [ ] Disable Sounds already on, or Streamer Mode already on: both stay as they were after the stream.
- [ ] Auto Streamer Mode off, mute on: Streamer Mode still turns on for the stream (Disable Sounds needs it) and back off after.
- [ ] Press Ctrl+R while live (and, separately, end Discord in Task Manager while live): after Discord starts again, Streamer Mode and Disable Sounds are back off. DevTools → Application → Local Storage shows no `veilStreamerModeChanges` left.

**DOM regions** (stream the screen Discord is on)
- [ ] DM list, an open DM and a group DM (chat, header, member list) are covered while live, and uncovered after.
- [ ] Invite links and an invite embed in a server channel are covered; so is the "Invite people" link field.
- [ ] My Account (email/phone), Connections and the account switcher are covered.
- [ ] An in-app toast is covered.
- [ ] Friends → Pending: incoming and sent requests are covered row by row; the Online and All tabs aren't. A request that arrives while live is covered as soon as it shows.
- [ ] A note you wrote on someone is covered in their profile popout, their full profile and a shown DM's profile panel; the box is covered even while empty.
- [ ] Resizing Discord, scrolling chat and changing Discord's zoom keep the covers aligned.
- [ ] Practice mode from the Veil app reports regions without a stream.
- [ ] With "Match Discord's theme" on (Veil app, Appearance) and labels on: Go Live in Discord's dark theme shows dark labels and blocks to the viewer; switch Discord to light mid-stream and they turn light within a second; Ash, Onyx and the custom gradient themes come out dark or light as they look.

**DMs and private channels** (practice mode is enough; watch the protected preview)
- [ ] An open DM and a group DM are covered whole (messages, text box, header, member list or profile, search results); a DM call's call area too.
- [ ] Show in the DM's header uncovers it; the DM list stays covered. Switching to another DM or channel and back finds it covered again, and so does ending practice.
- [ ] Hide, the Veil app's "Hide again" (Home and Integrations) and turning off "Show button in Discord" each cover it again at once.
- [ ] Right-click a server channel: "Hide while streaming" appears in Discord's style, picks it (it shows up in the Veil app's list with its name), and the channel is covered whole while open, with its entry in the channel list covered; a thread in it too. "Stop hiding while streaming" unpicks it.
- [ ] With Vencord or BetterDiscord loaded, their own channel-menu items and the header still work.
- [ ] Ctrl+R in Discord while practising: Discord is covered whole until Veil reattaches, then only what should be.

**Leak guards**
- [ ] Paste a made-up token (`ghp_` + 36 letters and digits) into a server channel's message box: "Paste a key or token into this channel?" appears (no channel name); Cancel leaves the box as it was, Paste anyway pastes it at the caret (type a few words first, click in the middle of them, then paste). Paste the token and press Enter at once: after Paste anyway, the message is sent with the token in it; after Cancel, nothing is sent. Paste a normal sentence and press Enter at once: it's sent with the sentence. Type quickly right after pasting: the letters land after the paste. Save a made-up phrase (e.g. `fake vault words 42`) in the Veil app's Vault page, paste a sentence containing it: "Paste a secret from your vault into this channel?" appears. A normal sentence, an image and a long log paste go in as before, with no noticeable delay. With the engine closed, pastes go in unchecked. With Vencord or BetterDiscord, their paste features (and Discord's long-paste-as-file) still work.
- [ ] Integrations → "Ask before pasting secrets" off: no question.
- [ ] While practising, open the account switcher → Add an account: a warning notice about the QR code appears once. Click a made-up `https://discord.com/ra/...` link in a chat: "Open a Discord login link?" appears; Cancel keeps it closed. Not practising: the link opens as usual.

**UI**
- [ ] The Veil badge and buttons appear under the voice panel's buttons while live, with a counting hidden number; panic, pause, click-to-hide and Open Veil work.
- [ ] Protection off: the stream shows the raw screen, a toast says so, the button counts down, the badge turns amber; the button turns it back on, and so does the time running out. Under Paranoid the button opens the Veil app instead. The bar still fits (or wraps neatly) in the voice panel.
- [ ] Spotlight from the bar shows only the window used before Discord; pressing it again ends it. Click to reveal shows one covered thing; clicking a password field gives the warning toast.
- [ ] "Not sure" prompt: with something that only half looks like an email or phone on screen (Balanced), it's covered on stream, and the prompt appears at the bottom right in Discord and in the app; Show uncovers just that one until it changes, Keep hidden keeps it covered and doesn't ask again; several at once show a count and Keep all hidden.
- [ ] The Veil settings entry appears, its toggle saves, and Open Veil opens the app.
- [ ] Light theme, dark theme and OS "reduce motion" all look right.

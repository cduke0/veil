# Compatibility

Goal: **one click, and Veil works**, whatever Discord build you run and whatever other mods you have installed. No manual steps, ever.

All of this is implemented in `crates/veil-inject` (discovery, detection, inject/uninject, repair, and the shared install/uninstall code in `veil_inject::install`), used by `VeilSetup.exe`, `veil-cli.exe`, the engine and the app.

## Discord builds

| Build | Root folder (per user) | Exe | Supported |
|---|---|---|---|
| Stable | `%LOCALAPPDATA%\Discord` | `Discord.exe` | ✅ |
| PTB | `%LOCALAPPDATA%\DiscordPTB` | `DiscordPTB.exe` | ✅ |
| Canary | `%LOCALAPPDATA%\DiscordCanary` | `DiscordCanary.exe` | ✅ |
| Development | `%LOCALAPPDATA%\DiscordDevelopment` | `DiscordDevelopment.exe` | ✅ |
| Vesktop / Legcord (web Discord in Electron) | own folders | | not yet: no automatic Go Live. Share "Veil — Protected Stream" by hand. Planned: a different capture path (WebRTC `getDisplayMedia`), same engine |
| Browser Discord | — | | not yet: no automatic Go Live. Share "Veil — Protected Stream" by hand. The Veil browser extension already reads the page's text for the engine ([browser-extension.md](browser-extension.md)); swapping Go Live from it is planned |

How an install is found:

- A Squirrel install root has `Update.exe` plus `app-<version>` folders. Versions are compared numerically (`app-1.0.10` is newer than `app-1.0.9`).
- Veil targets the **newest** `app-*` that has the channel's exe **and** `modules\discord_desktop_core-<n>\discord_desktop_core\index.js`, using the highest `<n>`. A newer folder that's still being filled in by an update is skipped until it's complete.
- The version shown is `resources\build_info.json`'s `version`, or the folder name if that file is missing.
- If a build has the exe but no core module yet (first start still downloading), it's listed with "Discord hasn't finished installing", kept enabled, and repaired once the module appears.
- A root with no `app-*` folder containing the exe (only `Update.exe` and logs, or empty `app-*` folders, as left after an uninstall) is ignored entirely.
- The pre-2022 layout with modules under `%APPDATA%\discord\<version>\modules` is not supported; every current Discord build uses `app-*\modules`.

## Other client mods

| Mod | How it loads | How Veil recognises it | Veil's approach | Result |
|---|---|---|---|---|
| none | — | `index.js` only loads `./core.asar`, `app.asar` is Discord's own | guarded line in `desktop_core\index.js` | ✅ |
| Vencord | replaces `resources\app.asar` with a two-file shim whose `index.js` requires `...\Vencord\dist\patcher.js`; original becomes `_app.asar` | reads the shim's `index.js` out of the asar archive | never touches `app.asar` or `_app.asar` | ✅ both run |
| Equicord | same shim, requiring Equicord's patcher | as Vencord | as Vencord | ✅ both run |
| Replugged | turns `resources\app.asar` into a folder whose `index.js` requires `replugged.asar`; original becomes `app.orig.asar` | reads the folder's `index.js`, or the `app.orig.asar` marker | as Vencord | ⚠️ Veil coexists, but Replugged's current release fails on Discord 1.0.9271 on its own (the same errors without Veil). Veil then reports protection unavailable rather than protecting a half-loaded Discord |
| BetterDiscord | writes `require("...betterdiscord.asar")` into `desktop_core\index.js` | that `require` line | adds its own marked line and leaves BD's in place | ✅ both run |
| `resources\app` folder (old Vencord, other loaders) | Electron loads it before `app.asar` | reads its `index.js` | as Vencord | ✅ |
| OpenAsar | replaces `app.asar` with its own build | reported as "unknown loader (OpenAsar)" | Veil's line is still added (OpenAsar still loads `desktop_core`) | ✅ both run; `veil-cli doctor` still flags it as an unknown loader |
| Unknown loader | anything else in `index.js` or `app.asar` | reported with the path it loads | Veil's line is still added | ⚠️ works in most cases, flagged in `veil-cli doctor` |

Several mods at once (for example Vencord plus BetterDiscord) are detected and reported together; each keeps working.

Last checked on a real PC in December 2026, with Discord Stable 1.0.9271 and Canary 1.0.1399:
- **Plain Discord:** Veil loads and attaches with protection available.
- **Vencord and BetterDiscord:** the same holds whichever is installed first, and with both together.
- **OpenAsar:** the same holds.
- **Discord updates:** for a new `app-*` folder or a new core module, Veil's engine adds its line again within about 5 seconds.
- **Replugged:** see its row above.
- **Equicord:** not run on that PC.

### Exactly what Veil changes in Discord

One line, prepended to `discord_desktop_core\index.js`:

```js
try { require("C:\\Users\\...\\AppData\\Local\\Veil\\app\\mod\\main.js"); } catch (e) { console.error("[veil] loader failed", e); } // veil-loader
module.exports = require('./core.asar');
```

- The path is a JS string literal escaped to pure ASCII (`\\`, `\"`, `\uXXXX` for anything else), so user names with accents or other scripts work, and the line is valid in any file encoding.
- If a Veil line is already there it's **updated in place** (where it is, even below BetterDiscord's line); duplicates collapse to one. If nothing would change, the file isn't written at all.
- Every other byte is preserved: other mods' lines, CRLF or LF line endings (a new line uses the file's own ending, CRLF if it has none), a UTF-8 BOM, UTF-16 files, and the read-only attribute.
- Writes are atomic (temp file in the same folder, flushed, renamed over the original).
- Before the first edit Veil keeps a one-time backup of the untouched file as `index.js.veil.bak` next to it. Removing Veil's line deletes the backup again.
- Removing Veil deletes only lines that start with `try` and end with `// veil-loader`, in **every** `app-*` version of that Discord (Squirrel keeps the previous version around), and nothing else.
- `app.asar`, `_app.asar`, `app.orig.asar` and `resources\app` are only ever read.

### Why this works with everything

- **Different injection points.** asar-shim mods load first (from `app.asar`); Veil loads when Discord's core module loads, before the main window exists.
- **BrowserWindow subclass chaining.** Each mod subclasses whatever `BrowserWindow` it finds, records the preload it replaces, and requires that preload from its own. The chain (Vencord preload → Veil preload → Discord preload, in whatever order) keeps every mod working. Veil stores its "previous preload" in its own map (and passes it to its preload as an `additionalArguments` switch), never in another mod's variable or in `DISCORD_PRELOAD`. Note that Vencord and BetterDiscord installed together can't chain through their shared environment variable, with or without Veil; Veil's chain works with either.
- **Renderer coexistence.** Veil gets webpack by pushing a chunk; it never redefines `webpackChunkdiscord_app`. It uses Flux interceptors (several can coexist) and its own DOM roots. It never patches webpack module code, so it can't collide with another mod's patches. The paste guard and the login link check listen in the capture phase on the window: a paste into a message box is held for the engine's answer (a few milliseconds) and replayed with the same data, so other mods' paste handlers on Discord's editor see it once, a moment later (one listening on the window ahead of Veil would see both); a paste another handler already took is left alone, and so are uploads. While such a paste is held, keys typed into the message box wait behind it and are put in after it (typed text with `insertText`, Enter, Backspace and Delete as a fresh `keydown`), so a mod reacting to keys in the editor sees them once, a moment later; shortcuts are never held. Only Discord login links are held, and only while live or practising.
- **Guarded loader.** `try { require(...) } catch {}` means a missing or broken Veil never stops Discord from starting.

## Updates

Discord updates create a new `app-<version>` folder (or a new `discord_desktop_core-<n>`) without Veil's line, and a BetterDiscord reinstall rewrites `index.js` from scratch. Which builds the user wants Veil in is stored in `%LOCALAPPDATA%\Veil\integrations.json` (`{"discord": {"stable": true, ...}}`). Repair (`veil_inject::repair_all`) goes through every enabled build and rewrites the line when it is missing, points at a file that doesn't exist, or points anywhere other than the current `install.json`'s `modDir\main.js`. It reports `needs_restart` when that Discord is running, so the user can be asked to restart it.

Repair runs from the engine's `--background` mode (started at login through `HKCU\...\Run`, value `VeilEngine`), which watches the Discord roots, and on demand from `veil-cli repair` and the app's Discord & apps page. Before every Go Live, the mod's self-test confirms the hooks still work.

## Install and uninstall

Everything is per user. Nothing needs admin rights, and setup's manifest says `asInvoker`, so Windows never elevates it.

### What install does

The same code (`veil_inject::install::install`) runs for `VeilSetup.exe`, `veil-cli install` and the app:

1. Closes Veil's own engine and app if they're running from the install folder (asks politely, then ends them after 3 s).
2. Copies the bundle into `%LOCALAPPDATA%\Veil\app` (staged in `app.new`, then swapped in; if the old folder is locked it falls back to replacing files one by one):
   `Veil.exe` (if this build has the app), `veil-engine.exe`, `veil-cli.exe`, `VeilSetup.exe` (a copy without the payload, used as the uninstaller), `mod\main.js preload.js renderer.js renderer.css`, and, when the build has them, `veil-browser-host.exe` and the built browser extension `browser\manifest.json background.js content.js`.
3. Writes `%LOCALAPPDATA%\Veil\install.json`, and turns Veil back on if the user had turned it off (removes `off.json`; an update leaves it, so a Veil that was off stays off).
4. Turns on the Discord integration for every build found (or only `--channel` ones), injects the loader, saves `integrations.json`. Skipped with `--no-discord` / `/nodiscord` / the unticked checkbox.
5. Registers repair at login: `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`, value `VeilEngine` = `"...\veil-engine.exe" --background`. With `veil-browser-host.exe` installed, also registers the browser extension's native messaging host: writes `%LOCALAPPDATA%\Veil\browser\com.veil.bridge.json` and points `HKCU\Software\{Google\Chrome, Microsoft\Edge, BraveSoftware\Brave-Browser, Chromium}\NativeMessagingHosts\com.veil.bridge` at it ([browser-extension.md](browser-extension.md#native-messaging-host)). A failure there is a warning, not a failed install.
6. Adds the Apps & features entry `HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\Veil`: `DisplayName`, `DisplayVersion`, `Publisher`, `DisplayIcon`, `UninstallString` (`"...\VeilSetup.exe" /uninstall`), `QuietUninstallString` (`"...\VeilSetup.exe" /S /uninstall`), `InstallLocation`, `EstimatedSize`, `NoModify`, `NoRepair`.
7. Adds `Veil.lnk` to the Start menu (`Programs`) if the build has `Veil.exe`.
8. Starts `veil-engine.exe --background`.

Running it again updates in place; every step is idempotent. Discord is never closed by the install itself: Veil loads the next time Discord starts.

### VeilSetup.exe

One window (a native task dialog):

1. **Welcome**: the Discord builds it found, with their other mods ("Discord 1.0.9271 (with Vencord)"), an "Add Veil to Discord" checkbox (on), and one big **Install Veil** button ("Update" or "Reinstall" if Veil is already there).
2. **Progress** while it installs.
3. If a Discord build that got Veil is running: **"Discord needs to restart to finish. Restart now?"** Restart closes that build (asks politely, then ends it after 3 s, since Discord usually just hides in the tray) and starts it again with `Update.exe --processStart`. Later leaves it running.
4. **Done**, with **Open Veil**, which starts `Veil.exe --welcome`.

| Command line | Does |
|---|---|
| `VeilSetup.exe` | install or update, with the window |
| `VeilSetup.exe /uninstall` | asks first, with a "remove my settings too" checkbox |
| `VeilSetup.exe /S` | silent install; never restarts Discord or opens the app |
| `VeilSetup.exe /S /uninstall [/purge]` | silent uninstall (`/purge` also deletes settings) |
| `VeilSetup.exe /update [/relaunch [/tray]]` | what the app runs for an automatic update ([app.md](app.md#updates)): silent, only over an existing non-dev install, and never while a stream or practice session runs (the engine is asked first; no clear answer counts as busy, exit code 4). It keeps the user's choices: Veil's loader is refreshed only in the Discord builds it was already turned on for, Discord is never closed or restarted (a running one keeps the mod it loaded until it restarts), and Start with Windows stays as the user set it. The engine is asked again after copying: if a stream started meanwhile, that engine is left running and the new one starts next time; otherwise the new engine starts |
| `/relaunch` | after a silent install or update, open the Veil app again (with `--tray` when `/tray` is given), as the user, whatever the outcome; skipped when setup runs elevated |
| `/nodiscord` | install without the Discord integration |
| `/source DIR` | install from a folder instead of the built-in payload |
| `/sandbox DIR` | testing: everything goes under `DIR` (registry into a private hive file), no processes are touched |

Exit codes: 0 done, 1 failed, 2 bad arguments, 3 another setup is running, 4 update postponed because Veil is streaming, 1602 cancelled. A log of steps (paths and counts only) goes to `%TEMP%\VeilSetup.log`.

A `VeilSetup.exe` built without a payload installs from the Veil files next to it (that's how the installed copy works), or explains that the installer is incomplete.

### Uninstall

From Apps & features, `VeilSetup.exe /uninstall`, or `veil-cli uninstall`. It closes Veil's engine and app, removes Veil's line from every version of every Discord build (other mods' lines and files untouched), removes the `Run` value (and its `StartupApproved` twin), the Apps & features entry, the browser extension's `NativeMessagingHosts` keys and manifest, and the shortcut, deletes `install.json`, `integrations.json`, `engine.json`, `off.json` and the whole `%LOCALAPPDATA%\Veil` folder. Your settings in `%APPDATA%\Veil` are kept unless you tick "remove my settings" (`/purge`, `--purge-settings`). If a running Discord had Veil loaded, setup offers to restart it. An uninstaller running from inside the install folder moves its own exe to `%TEMP%` first so the folder can be deleted; the next install cleans that up.

### veil-cli.exe

The command-line tool is `veil-cli.exe`, not `veil.exe`: Windows file names are case-insensitive, so `veil.exe` would be the same file as the app's `Veil.exe`. Every command accepts `--json`.

| Command | Does |
|---|---|
| `veil-cli status` | installed version, repair-at-login, engine, every Discord build: Veil loaded / missing / broken, loader path, other mods, running |
| `veil-cli doctor` | checks install.json and the files it names, the login entry, each Discord build (line present, valid, pointing at the current install), other mods (unknown ones flagged), the engine (reads `engine.json`, connects, `hello` + `health.check`; "engine not running" is not a failure) and `config.json` validity (never prints its content). Exits 1 if anything fails. |
| `veil-cli install [--source DIR] [--no-discord] [--channel stable\|ptb\|canary\|development]... [--restart-discord] [--no-start]` | install or update (default source: the exe's own folder) |
| `veil-cli uninstall [--keep-files] [--purge-settings] [--restart-discord]` | remove Veil |
| `veil-cli repair [--restart-discord]` | re-add the loader wherever it's missing or stale |
| `veil-cli dev-inject [--repo DIR] [--release] [--channel ...]` | developers: points `install.json` at the checkout (`mod\dist`, `target\debug` or `release`, `Veil.exe` if built) and injects every build found. Registers nothing. Undo with `veil-cli uninstall --keep-files`. |

Testing overrides on every command: `--sandbox DIR`, `--local-appdata`, `--roaming-appdata`, `--discord-base`, `--start-menu`, `--registry-hive FILE`, `--no-processes`.

### Packaging

`scripts\package.ps1` builds the mod (pnpm), the app if `app\src-tauri\tauri.conf.json` exists (it continues without `Veil.exe` if the app isn't set up or fails to build), the release engine and CLI, a payload-less `VeilSetup.exe` for the uninstaller, stages `dist\payload\`, and builds `dist\VeilSetup.exe` with `VEIL_SETUP_PAYLOAD` pointing at it (zlib-compressed and embedded at build time). It only builds; it never installs or runs anything.

## Manual verification checklist

Automated tests cover all of the above on synthetic fixtures. Before a release, check on a real Windows 11 machine (ideally a VM snapshot):

**Real install with Vencord**
- [ ] Install Vencord into Discord Stable with its installer; confirm Vencord's settings show up in Discord.
- [ ] Run `dist\VeilSetup.exe`. The welcome page lists "Discord <version> (with Vencord)". Click Install Veil.
- [ ] With Discord open, the restart question appears; Restart now closes and reopens Discord.
- [ ] In Discord: Vencord still loads (its settings section is there) and Veil's settings entry is there. Go Live swaps in "Veil — Protected Stream".
- [ ] `veil-cli status`: "Veil: loaded", "Other mods: Vencord". `veil-cli doctor` exits 0.
- [ ] `resources\app.asar` and `_app.asar` are byte-identical to before (compare hashes).

**Real install with BetterDiscord**
- [ ] Install BetterDiscord, then Veil. `index.js` has Veil's line first and BD's `require` line intact. Both BD and Veil work after a restart.
- [ ] Reinstall BetterDiscord (its installer rewrites `index.js`): `veil-cli doctor` fails with "loader line is missing"; within a few seconds the background engine (or `veil-cli repair`) restores it; BD's line is untouched.
- [ ] Vencord + BetterDiscord together: both listed, all three work.

**Discord update repair**
- [ ] Note the current `app-*` version. Let Discord update (or copy the newest `app-*` folder to the next version number with a vanilla `index.js`).
- [ ] With `veil-engine --background` running, the new version's `index.js` gets Veil's line without user action, and the user is told to restart Discord if it was running.
- [ ] After the restart, Veil is active in the new version.
- [ ] Repeat on PTB or Canary: only that build is touched.

**Uninstall**
- [ ] Apps & features shows "Veil" with version, publisher and icon. Uninstall from there: the confirmation page appears; leave "remove my settings" unticked.
- [ ] Every `app-*\modules\discord_desktop_core-*\...\index.js` has no `veil-loader` line and no `.veil.bak` file; Vencord/BD files are unchanged and still work.
- [ ] `%LOCALAPPDATA%\Veil` is gone, `%APPDATA%\Veil\config.json` is still there, the `VeilEngine` Run value, the four `NativeMessagingHosts\com.veil.bridge` keys and the Start menu shortcut are gone.
- [ ] `VeilSetup.exe /S /uninstall /purge` on a second install also removes `%APPDATA%\Veil`.
- [ ] Silent install `VeilSetup.exe /S` works and doesn't restart a running Discord.

# AGENTS.md

Guide for anyone, human or AI agent, changing this repo. Read this first, then the doc for the area you're touching.

## What Veil is

A desktop app that protects screen shares automatically. A native Rust engine produces a **protected output window**: your screen with private things covered. The user shares that window in any app. The **Veil app** (Tauri) is the main UI for everything. The **Discord integration** is an extra: a client mod that swaps the protected window into Go Live automatically and adds a few in-Discord controls. Product scope is tracked in [docs/features.md](docs/features.md). Architecture is in [docs/architecture.md](docs/architecture.md).

## Rules that are never negotiable

1. **Fail closed.** If anything is unknown, slow, crashed or stalled, viewers get a covered, frozen or black frame. They never get the raw screen. Any code path that could show unprotected pixels on the stream is a P0 bug.
2. **Nothing leaves the PC.** No network calls, telemetry, analytics or remote logging, anywhere. The one exception is the app's update check (`app/src-tauri/src/update`): it only downloads Veil's own signed releases from GitHub, sends nothing about the user, and can be switched off (`app.autoUpdate`). Don't add another. Crash reports are local only and off by default.
3. **Never keep or log private content.** Detectors see text; nothing downstream does. No screen text, window titles, URLs, OCR output, pixels or config word lists in logs, errors, panics, `Debug` output or IPC events. Log categories and counts only.
4. **Viewers can't touch Veil.** Only the local user controls it. The IPC pipe requires the per-run token from `%LOCALAPPDATA%\Veil\engine.json`.
5. **Never break Discord.** The loader is wrapped in `try/catch`. Every Discord hook must degrade to "protection unavailable, warn the user", not to a crash or a blank client. Other mods (Vencord, BetterDiscord...) must keep working.
6. **Rust first.** Anything performance-sensitive or security-relevant goes in Rust. TypeScript is for UI only: the app's WebView frontend, inside Discord (hooks, relaying, small UI), and the browser extension (reading the page's DOM and relaying it). If any of them needs detection logic, call the engine or compile `veil-core` to WASM. Never reimplement it in JS.
7. **App first, Discord second.** Every feature is reachable from the Veil app. The Discord UI is a convenience layer and never the only place to do something.
8. **Veil's own windows never reach a stream.** The app window, preview and overlays use `WDA_EXCLUDEFROMCAPTURE`.

## Repo map and ownership boundaries

| Area | Owns | Depends on |
|---|---|---|
| `crates/veil-core` | config schema, categories, detectors, app/site knowledge, policy, CPU reference compositor | nothing OS-specific |
| `crates/veil-protocol` | IPC messages, on-disk paths | veil-core |
| `crates/veil-capture` | WGC capture, holdback ring, tile change map, D3D11 compositor, output/preview/overlay windows, pick mode | veil-core |
| `crates/veil-sense` | window tracker, UIA, toasts, autofill popups, Windows OCR | veil-core |
| `crates/veil-engine` | IPC server, config store, sessions, orchestrator, hotkeys, watchdog, stats, update-repair watcher | all crates |
| `crates/veil-inject` | Discord install discovery, loader inject/uninject, other-mod detection, the update install that never stops a stream, the browser extension's native host registration | veil-protocol |
| `crates/veil-update` | the update manifest (`latest.json`), allowed URLs and redirects, version rule, Ed25519 release signature; no network or disk | nothing OS-specific |
| `app/src-tauri` (`veil-app`) | `Veil.exe`: Tauri backend, engine pipe client, tray, single instance, capture exclusion, integrations, the updater | veil-protocol, veil-inject, veil-update |
| `app/src` | the app UI: React + motion, design system, every screen | Tauri commands/events only |
| `crates/veil-cli`, `crates/veil-setup` | `veil-cli.exe` (plus the release tools `update-keygen`, `update-sign`), `VeilSetup.exe` | veil-inject, veil-protocol, veil-update |
| `mod/src/main`, `mod/src/preload` | Electron loader, preload chaining, engine pipe client, bridge | `mod/src/shared` |
| `mod/src/renderer` (except `ui/`) | webpack access, Flux hooks, Go Live source swap, Streamer Mode, DOM region reporter, self-test | `client.ts`, `shared` |
| `mod/src/renderer/ui` | the small in-Discord UI (badge, stream buttons, prompt, settings entry) | `client.ts` only |
| `crates/veil-browser-host` | `veil-browser-host.exe`: the browser extension's native messaging host, relaying only `browser.*` calls to the engine pipe | veil-protocol |
| `browser/` (`@veil/browser`) | the Chromium extension: page text, hits, password fields and media rects for the engine ([docs/browser-extension.md](docs/browser-extension.md)) | `browser/src/shared` |

### Contracts (change with care)

These files are shared between components. Change them additively. Update both sides **in the same change**, and update the matching doc.

- `crates/veil-core/src/config.rs` + `category.rs` ⇄ `mod/src/shared/config.ts`
- `crates/veil-protocol/src/lib.rs` ⇄ `mod/src/shared/protocol.ts` ⇄ `docs/ipc-protocol.md`; the `browser.*` part also ⇄ `browser/src/shared/protocol.ts` ⇄ `docs/browser-extension.md`
- `mod/src/shared/bridge.ts`: preload ⇄ renderer
- `mod/src/renderer/client.ts`: runtime ⇄ UI
- Public APIs of `veil-capture` (`Pipeline`), `veil-sense` (`Sense`) and `veil-inject`, all consumed by `veil-engine`

## Commands

```powershell
cargo check --workspace
cargo test --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo fmt --all
pnpm install
pnpm --filter @veil/mod build       # -> mod/dist
pnpm --filter @veil/mod typecheck
pnpm --filter @veil/mod test
pnpm --filter @veil/browser build   # -> browser/dist (Load unpacked)
pnpm --filter @veil/browser test
pnpm --filter @veil/app dev         # Veil app with hot reload (tauri dev)
pnpm --filter @veil/app typecheck
```

GPU and window tests are `#[ignore]`d. Run them with `cargo test -p veil-capture -- --ignored --test-threads=1`. For dev runs of the engine or CLI, set `VEIL_HOME` to a scratch folder so they never touch your real `%LOCALAPPDATA%\Veil`, config or Discord. See [docs/engine.md](docs/engine.md).

`veil-core` and `veil-protocol` must stay platform-independent and fully unit-tested. Windows crates gate OS code behind `#[cfg(windows)]` and keep pure logic (tile maps, temporal model, parsers) in plain modules with unit tests.

## Conventions

- Rust 2024 edition. `thiserror` for library errors, `anyhow` only in binaries. `tracing` for logs. No `unwrap()` on anything that can fail at runtime in engine paths; a panic mid-stream must still fail closed.
- Coordinates are **desktop physical pixels** unless a name says otherwise (`css`, `local`). The engine and all its windows are per-monitor DPI aware v2.
- JSON on the wire is camelCase. Enum values are snake_case.
- TypeScript: strict mode, no `any` in exported signatures. Discord internals are found by shape (props and code), never by minified names or module ids. Discord CSS classes are matched by prefix (`[class^="privateChannels_"]`), never by full hashed name.
- Tests sit next to the code (Rust `#[cfg(test)]`) or in `mod/test`. Fixtures must be synthetic: never commit real screenshots, tokens or personal data. Test secrets must be obviously fake (and shaped so GitHub secret scanning ignores them where possible).
- Docs: if you change behaviour described in `docs/`, update the doc in the same change.
- What's new: users see [`app/src/changelog.json`](app/src/changelog.json) in the app after every update, and it starts each release's notes. If users will notice your change (a new feature, a changed behaviour, a fix they'd feel), add a highlight to the `unreleased` entry at the top (create it if it's missing): a short `title`, a `body` of one or two plain sentences on what changed and what it does for them, and optionally the `page` where it lives. Plain text, no markdown, no internal names. Release Please's release pull request names the `unreleased` entry after the new version. Every version must have an entry: `scripts/check-version.ps1` fails CI without one, and `app/test/changelog.test.ts` checks the format. See [docs/releasing.md](docs/releasing.md#changelog).

## Git

- Small, focused commits. Commit messages and pull request titles are [Conventional Commits](https://www.conventionalcommits.org/): `type(scope): summary`, the summary lower case and imperative, with no full stop. For example `feat(app): add a pause hotkey`, `fix(engine): cover toasts on a second monitor`, `docs: explain the update key`.
  - **Types:** `feat` (something new for users), `fix` (a bug fix), `perf`, `refactor`, `docs`, `test`, `build`, `ci`, `chore`, `revert`, `style`. Only `feat`, `fix`, `perf` and `revert` lead to a release; a docs-only change is `docs`, not `feat(docs)`.
  - **Scope** (optional): the area, such as `app`, `engine`, `core`, `capture`, `sense`, `inject`, `mod`, `update`, `setup`, `cli` or `deps`.
  - **Breaking changes** add `!` before the colon: `feat(protocol)!: ...`.
- Pull requests are squash-merged with the PR title as the commit message, so the title is what lands on `main`; the **PR title** check enforces the format. Release Please reads these titles to pick the next version and write `CHANGELOG.md` ([docs/releasing.md](docs/releasing.md)). Never change version numbers by hand: its release pull request does.
- Never commit captures, logs, configs or anything from `%APPDATA%\Veil` or `%LOCALAPPDATA%\Veil`.

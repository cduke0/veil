<div align="center">

<img src="docs/media/logo.svg" width="88" height="88" alt="Veil logo: an eye dissolving into pixels" />

# Veil

**Automatic screen-share protection for Windows.**

Share your screen anywhere. Passwords, keys, messages and personal details are hidden before anyone watching sees them.

[![CI](https://github.com/cduke0/veil/actions/workflows/ci.yml/badge.svg)](https://github.com/cduke0/veil/actions/workflows/ci.yml)
[![Release](https://img.shields.io/github/v/release/cduke0/veil?include_prereleases&label=release&color=7467f5)](https://github.com/cduke0/veil/releases)
[![Windows 10 and 11](https://img.shields.io/badge/Windows-10%20%7C%2011-7467f5)](#install)
[![MIT license](https://img.shields.io/badge/license-MIT-7467f5)](LICENSE)

[Download](https://github.com/cduke0/veil/releases/latest) · [How it works](#how-it-works) · [Discord](#discord) · [Privacy](PRIVACY.md) · [Contributing](CONTRIBUTING.md)

<br />

<img src="docs/media/demo.webp" width="100%" alt="Veil finds an API key, a connection string, an email, a password and a phone number on screen, then covers each one on the stream while the streamer keeps working." />

</div>

<br />

## Why Veil

- **It's automatic.** No regions to draw and no scenes to set up. Veil reads the screen as you go and hides what's private, frame by frame, while you scroll, type and switch windows.
- **It fails closed.** Anything Veil hasn't checked yet stays covered. If something stalls or crashes, viewers get a frozen or black frame, never your raw screen.
- **It stays on your PC.** Detection runs locally with Windows' own text recognition. No account, no analytics, no cloud.

## Install

1. Download `VeilSetup-<version>.exe` from the [latest release](https://github.com/cduke0/veil/releases/latest).
2. Run it. Veil installs for your Windows account only, so it never asks for admin rights.
3. Follow the one-minute setup in the Veil app.

The installer isn't code-signed yet, so Windows SmartScreen may say "Windows protected your PC". Choose **More info**, then **Run anyway**. Each release lists the installer's SHA-256 in `SHA256SUMS.txt` if you want to check it.

Veil keeps itself up to date from this repository's releases. A new version downloads in the background, is checked against the release's signature, and takes effect the next time Veil starts (or right away if you choose **Restart now**). It never updates in the middle of a stream. You can turn this off under **General → Updates**.

To uninstall, use **Settings → Apps → Installed apps → Veil**. Discord goes back exactly as it was.

> [!NOTE]
> Veil is new and improving quickly. It already catches the common things well. Try **Practice** mode first to see what it covers on your own setup, and if it ever misses something, please [open an issue](https://github.com/cduke0/veil/issues/new) so it can be fixed.

## How it works

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/media/how-it-works-dark.svg" />
  <img src="docs/media/how-it-works-light.svg" width="100%" alt="Your screen goes into the Veil engine on your PC, which captures it, finds private things and covers them. Out comes a protected window that you share in Discord, Zoom, Teams or OBS, so viewers only see it covered. The Veil app controls the engine, and with Discord, Go Live picks the protected window by itself." />
</picture>

1. You start protection in the **Veil app**, or just Go Live in Discord with the integration on. The **Veil engine** produces a **protected window**: a live copy of your screen with private things covered. You share that window in any app. In Discord, Veil swaps it in for you.
2. The engine reads the screen with on-device text recognition (Windows OCR), Windows UI Automation (password fields, address bars, popups) and Discord's own UI, then covers what it finds (blur, solid block or pixelate, with a "Hidden by Veil" label) before the frame goes out.
3. Frames are held back a moment (100 ms by default) so checks finish before viewers see anything. Viewers might see a brief blur, but never a leak.
4. Stream thumbnails and Clips come from the protected stream too, so they're covered.

## What it hides

- **Logins and secrets**: password fields and password managers, API keys and tokens, private keys, seed phrases, 2FA codes, login QR codes, `.env` files and secrets printed in terminals.
- **Personal details**: emails, phone numbers, addresses, IP addresses and your own word list.
- **Money**: card and bank numbers, whole banking sites and checkout pages.
- **Messages**: Windows and Discord notifications, your Discord DMs and private channels, other chat apps, email inboxes and Phone Link.
- **Everything else you choose**: any app or site you block, game launcher sign-ins, browser autofill and profile menus, links that carry sign-in tokens, and File Explorer's paths and recent files.

While you're live you also get a panic key that blacks out the stream (or freezes it, if you prefer), click or drag to hide, "hide this app or site", a pause screen, a viewer preview, and highlights on your own screen showing what's covered. Three strictness levels (Relaxed, Balanced, Paranoid) and per-app rules let you tune it. The full tracker is in [docs/features.md](docs/features.md).

## Discord

With the Discord integration on, you don't have to open Veil at all: hit **Go Live** like normal and Veil protects the stream. It also adds a small Veil badge with a live count and quick buttons next to Discord's stream controls, and can turn on Streamer Mode while you're live.

Setup adds it in one click and repairs it by itself after Discord updates.

| | Supported |
|---|---|
| Discord Stable, PTB, Canary, Development | ✅ automatic |
| Alongside Vencord, Equicord, BetterDiscord, Replugged, or no mod at all | ✅ every mod keeps working |
| OpenAsar and other loaders | ⚠️ expected to work, flagged in `veil-cli doctor` |
| Vesktop, Legcord, Discord in a browser | Start protecting in Veil and share "Veil — Protected Stream" there. Automatic Go Live is planned. |

How Veil fits next to other mods, and exactly what it changes in Discord, is in [docs/compatibility.md](docs/compatibility.md).

> [!CAUTION]
> Discord's Terms of Service don't allow client mods. Most people who use them never hear about it, but it is a real risk to your account, and a Discord update can break a mod without warning. Veil is built to fail safe: if it breaks, your stream freezes or goes black. The Discord integration is optional; sharing Veil's protected window works without it.

## Privacy

Veil can see your whole screen, so [PRIVACY.md](PRIVACY.md) explains in plain English what it looks at and what it does with it. In short: screen content never leaves your PC and is never saved or logged, there's no account or tracking, and nobody watching your stream can change or turn off Veil. The only network request Veil makes is the update check against this repository's releases, which you can turn off.

Found a security issue? See [SECURITY.md](SECURITY.md).

## Building from source

Requirements: Windows 10 2004+ or Windows 11, Rust (stable, MSVC), Node 22+, pnpm 10+, and Visual Studio Build Tools with the Windows SDK.

```powershell
pnpm install
pnpm build          # mod bundle + release binaries
pnpm test           # cargo test + vitest
pnpm dev:app        # the Veil app with hot reload
```

`scripts\package.ps1` builds everything into a single `dist\VeilSetup.exe`. To try the Discord integration from your checkout:

```powershell
pnpm dev:inject     # builds, then adds the loader to every Discord install found
pnpm dev:uninject   # removes it again
```

| Path | What it is |
|---|---|
| `crates/veil-core` | Detection, rules, policy, reference compositor. No OS code. |
| `crates/veil-protocol` | Engine IPC messages and on-disk paths. |
| `crates/veil-capture` | Windows Graphics Capture, GPU compositor, output, preview and overlay windows. |
| `crates/veil-sense` | Window tracking, UI Automation, notifications, Windows OCR. |
| `crates/veil-engine` | The background engine: sessions, IPC pipe, hotkeys, watchdog, update repair. |
| `crates/veil-inject` | Finds Discord installs, adds and removes the loader next to other mods. |
| `crates/veil-cli` | `veil-cli.exe`: install, uninstall, status, doctor, dev commands. |
| `crates/veil-setup` | `VeilSetup.exe`: the one-click installer. |
| `app/` | `Veil.exe`: the desktop app (Tauri). Rust in `app/src-tauri`, React in `app/src`. |
| `mod/` | The Discord integration: loader, preload bridge, runtime, small in-Discord UI. |
| `docs/` | Architecture, protocol, detection, Discord integration, compatibility, releasing. |

Anything performance-sensitive or security-relevant is Rust. TypeScript is only for UI: the app's window, and inside Discord.

## Contributing

Issues and pull requests are welcome. Start with [CONTRIBUTING.md](CONTRIBUTING.md), then [AGENTS.md](AGENTS.md) for the rules every change follows (fail closed, nothing leaves the PC, no private data in logs) and which files are shared contracts.

## License

[MIT](LICENSE)

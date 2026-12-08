# Security

Veil sees everything on the user's screen, so security bugs here are serious.

## Reporting

Please report vulnerabilities privately via GitHub Security Advisories on this repository ("Report a vulnerability"). Do not open a public issue for a leak or bypass.

## What counts as a vulnerability

- **Any way unprotected pixels reach the stream** (the Go Live source not swapped, a fail-open path, a race in the holdback or temporal model, a detector bypass that a third party can trigger).
- Any way someone other than the local user can control the engine (pipe auth bypass, injection through Discord content, remote-control escalation).
- Private data written to disk, logs or IPC where the docs say it isn't.
- Discord breaking (failing to start) because of Veil.
- Any way to make the app's updater install, keep or run something that isn't a Veil release signed with the release key: a manifest, URL, redirect, hash or signature check that can be bypassed, a downgrade, or the updater sending anything about the user (see [docs/app.md](docs/app.md#updates)).

## Threat model (short)

- **In scope:** viewers of the stream, people in the same Discord call, malicious Discord content (messages, embeds) trying to influence Veil, other local low-privilege processes trying to talk to the pipe, and anyone on the network path to GitHub trying to push an update, which needs the release key's signature.
- **Out of scope:** an attacker with code execution as the same Windows user (they can already read the screen), physical access, and Discord itself.
- **The PIN lock** stops people who use Veil's own UI (a sibling at the PC, a remote-control guest) from changing settings or turning protection down. It is enforced by the engine, so any way around it through the pipe, the app, the Discord mod or a hotkey is a vulnerability. It is not meant to stop the PC's owner: anyone signed in to the Windows account can delete `lock.json` (the documented reset) or edit `config.json`.

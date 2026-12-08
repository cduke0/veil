@AGENTS.md

## Notes for Claude Code

- Read the doc for the area you're touching before editing: `docs/architecture.md` (engine and pipeline), `docs/detection.md` (veil-core), `docs/discord-integration.md` and `docs/compatibility.md` (mod, inject), `docs/ipc-protocol.md` (anything crossing the pipe).
- Contract files are listed in AGENTS.md. If a task needs one changed, change both mirrors and the doc together, and say so in your summary.
- Don't inject into a real Discord install or start a live stream without asking first. Prefer unit tests and the engine's practice mode.

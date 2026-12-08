<!-- Title: a Conventional Commit, e.g. "feat(app): add a pause hotkey" or
     "fix(engine): cover toasts on a second monitor". It becomes the commit on
     main and decides the next release (CONTRIBUTING.md#pull-requests). -->

## What changed

<!-- What this PR does and why. Link the issue if there is one. -->

## How it was tested

<!-- Commands you ran (cargo test --workspace, pnpm --filter @veil/mod test, ...)
     and anything you checked by hand. Describe what you saw; don't attach
     screenshots or recordings of a real desktop or Discord account. -->

## Checklist

- [ ] No real screenshots, tokens or personal data in tests or fixtures: everything is synthetic, and fake secrets are obviously fake.
- [ ] If this touches capture or detection: it still fails closed. When anything is unknown, slow, crashed or stalled, viewers get a covered, frozen or black frame, never the raw screen.
- [ ] Nothing new leaves the PC (no network calls or telemetry; the update check is the only connection) and nothing private is logged.
- [ ] Docs in `docs/` are updated if behaviour they describe changed; contract files (see AGENTS.md) are changed on both sides.
- [ ] If users will notice this change: a highlight is added to the `unreleased` entry of `app/src/changelog.json` (what changed and what it does for them, in plain words).

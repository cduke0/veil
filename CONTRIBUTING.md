# Contributing

Thanks for helping. Read [AGENTS.md](AGENTS.md) first: it has the non-negotiable rules (fail closed, nothing leaves the PC, no private data in logs), the repo map, and which files are shared contracts.

## Setup

```powershell
rustup toolchain install   # installs the toolchain pinned in rust-toolchain.toml
pnpm install
cargo test --workspace
pnpm --filter @veil/mod test
```

## Working on detection

Detectors live in `crates/veil-core/src/detect`. Each one needs:
- positive and negative unit tests with synthetic data (never real secrets; use obviously fake values),
- an entry in [docs/detection.md](docs/detection.md),
- a stable detector id.

## Working on the Discord mod

- `pnpm --filter @veil/mod watch` rebuilds `mod/dist` on change. Reload Discord with Ctrl+R.
- `pnpm dev:inject` points your Discord installs at this checkout. `pnpm dev:uninject` removes it.
- Match Discord internals by shape and CSS classes by prefix, never by hashed names.

## Pull requests

- Keep PRs focused. Include tests. Update docs that describe changed behaviour.
- Give the PR a [Conventional Commit](https://www.conventionalcommits.org/) title: `type(scope): summary`, lower case, imperative, no full stop. PRs are squash-merged, so the title becomes the commit on `main`, and the release tooling reads it. The **PR title** check tells you if it's off.

  | Type | For | Releases? |
  |---|---|---|
  | `feat` | something new users can do | yes, next minor version |
  | `fix` | a bug fix | yes, next patch version |
  | `perf` | faster or lighter, same behaviour | yes, patch |
  | `refactor` | code changes with no visible change | no |
  | `docs` | documentation only | no |
  | `test`, `build`, `ci`, `style`, `chore` | tests, build setup, workflows, formatting, upkeep | no |
  | `revert` | undoing an earlier commit | yes |

  The scope is optional and names the area: `app`, `engine`, `core`, `capture`, `sense`, `inject`, `mod`, `update`, `setup`, `cli`, `deps`. Examples: `feat(app): add a pause hotkey`, `fix(engine): cover toasts on a second monitor`, `docs: explain the update key`. A breaking change adds `!`: `feat(protocol)!: rename the pause message`. Commits inside your branch can be anything; only the title lands.
- Fill in the PR template's checklist. Tests and fixtures use synthetic data only, and anything touching capture or detection must still fail closed.
- CI ([`.github/workflows/ci.yml`](.github/workflows/ci.yml)) must pass before merging. It runs on Windows:
  - **Rust**: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked`;
  - **JS**: `pnpm install --frozen-lockfile`, `scripts/check-version.ps1`, then typecheck and tests for `@veil/app` and `@veil/mod`, and both builds.

  Run the same commands locally first. `--locked` and `--frozen-lockfile` mean a dependency change must come with its updated `Cargo.lock` or `pnpm-lock.yaml`.
- Don't change version numbers. Release Please bumps them on its release pull request.
- If users will notice your change, add a highlight to the `unreleased` entry at the top of [`app/src/changelog.json`](app/src/changelog.json): a short title and a sentence or two on what it does for them. The app shows these as What's new after updating, and every release needs them ([docs/releasing.md](docs/releasing.md#changelog)).

## Releases

[Release Please](https://github.com/googleapis/release-please) keeps a release pull request open that collects everything merged since the last release: the next version (from the PR titles), every manifest bumped to it, and the `CHANGELOG.md` entry. A maintainer merges it to release; that tags the merge, and the release workflow builds `VeilSetup-<version>.exe` onto a draft GitHub Release for review. The full process, the checks it runs and code signing are in [docs/releasing.md](docs/releasing.md).

# Releasing Veil

Veil ships as one file, `VeilSetup-<version>.exe`, attached to a GitHub Release with `SHA256SUMS.txt` and a signed update manifest, `latest.json`. People install the first time by hand; after that the installed app updates itself from the newest published release (see [app.md](app.md#updates), and [Update signing](#update-signing) below). Every version comes with its **What's new** ([Changelog](#changelog)), shown in the app after the update and at the top of the release notes.

Releases are driven by [Release Please](https://github.com/googleapis/release-please). Pull requests are squash-merged with [Conventional Commit](https://www.conventionalcommits.org/) titles (`feat(app): ...`, `fix(engine): ...`; see [CONTRIBUTING.md](../CONTRIBUTING.md#pull-requests)). From those, Release Please keeps one **release pull request** open with the next version and its `CHANGELOG.md` entry. Merging it tags the release; the release workflow then builds and checks everything onto a **draft** release, which the owner reviews and publishes.

## Workflows

| Workflow | Runs on | Does |
|---|---|---|
| [`ci.yml`](../.github/workflows/ci.yml) | every pull request, pushes to `main`, manual runs | **Rust**: `cargo fmt --check`, `cargo clippy --workspace --all-targets --locked -- -D warnings`, `cargo test --workspace --locked` (GPU and window tests stay `#[ignore]`d). **JS**: `pnpm install --frozen-lockfile`, the manifest version check, typecheck and tests for `@veil/app` and `@veil/mod`, the app frontend build and the mod build. **Installer** (pushes to `main` and manual runs only): `scripts/package.ps1`, then `scripts/check-installer.ps1`, and uploads `VeilSetup.exe` as a workflow artifact kept 14 days. |
| [`release-please.yml`](../.github/workflows/release-please.yml) | pushes to `main`, manual runs | **Release pull request**: [release-please](https://github.com/googleapis/release-please) opens or updates the release pull request ([`release-please-config.json`](../release-please-config.json)), names the What's new after its version (`scripts/name-release-notes.ps1`) and starts `ci.yml` on it. When the merge of that pull request is pushed, it tags the merge, opens a draft release with the `CHANGELOG.md` entry, and calls `release.yml` with the tag. |
| [`release.yml`](../.github/workflows/release.yml) | called by `release-please.yml`, pushing a `v*` tag by hand, manual runs | **Verify** the tag against every manifest and the changelog → **Checks** (calls `ci.yml` on the tagged commit) and **Build installer** (then code signing, the signed update manifest `latest.json` and `SHA256SUMS.txt`) in parallel → **Draft release** once all of them pass: attaches the files to Release Please's draft (or creates the draft) and puts the version's What's new and the download section above the notes. |
| [`pr-title.yml`](../.github/workflows/pr-title.yml) | pull requests (opened, edited, pushed to) | **Conventional title**: the title must be `type(scope): summary` with a known type, since it becomes the squash-merge commit. |

All jobs run on `windows-latest` except the ones that only talk to the GitHub API (release pull request, draft release, PR title), which run on `ubuntu-latest`.

Runner prerequisites, and how the workflows meet them:

- **Rust**: `rustup toolchain install` reads [`rust-toolchain.toml`](../rust-toolchain.toml) (stable, rustfmt, clippy, `x86_64-pc-windows-msvc`).
- **MSVC and the Windows SDK**: preinstalled on `windows-latest`. The linker needs them, and `veil-setup`'s build script uses the SDK's `rc.exe` for the icon and version info.
- **Node 26 and pnpm**: Node is pinned to 26 in the workflows (`package.json` asks for `>=22`; vitest and jsdom need 22.12+, pnpm 11 needs 22.13+). pnpm's version comes from `packageManager` in `package.json`.
- **No NSIS, WiX or WebView2 at build time**: Tauri bundling is off (`bundle.active: false`, `tauri build --no-bundle`); the installer is our own `veil-setup` crate with the payload embedded. WebView2 is only needed to *run* `Veil.exe`.

## Cutting a release

1. **Merge pull requests with Conventional Commit titles.** After each push to `main`, Release Please updates the release pull request, **"chore: release 0.2.0"**. The version comes from the titles since the last release: any `feat` → next minor, otherwise `fix`, `perf` or `revert` → next patch (while Veil is below 1.0, a breaking `!` also bumps the minor). Only `docs`, `chore` and the other types: no release pull request. In that pull request, release-please:
   - sets `[workspace.package] version` in `Cargo.toml` (every crate inherits it), the workspace crates' entries in `Cargo.lock`, `app/package.json`, `mod/package.json` and `.release-please-manifest.json` (the files are listed in [`release-please-config.json`](../release-please-config.json));
   - adds the version's section to [`CHANGELOG.md`](../CHANGELOG.md), written from the `feat`, `fix`, `perf` and `revert` titles.

   The workflow then names the `unreleased` What's new in `app/src/changelog.json` after the version, and starts CI on the pull request.

2. **Finish What's new.** Read the release pull request's `app/src/changelog.json` against what it releases, and make it say what users will notice (see [Changelog](#changelog)). Change it on `main` with an ordinary pull request (e.g. `docs(changelog): ...`), not on the release branch: release-please rewrites that branch on every push to `main`. Without notes, CI on the release pull request fails.

3. **Merge the release pull request** when you want to release and its CI is green. Release Please tags the merge (`v0.2.0`), opens a draft release with the `CHANGELOG.md` entry, and calls the release workflow.

4. **Watch the Release workflow** in the Actions tab (it runs inside the Release Please run). The build starts from clean caches, so it takes a while. Without the `VEIL_UPDATE_SIGNING_KEY` secret it warns "No update manifest" and the draft has no `latest.json`.

5. **Review the draft** under Releases ("Veil v0.2.0"):
   - it has `VeilSetup-0.2.0.exe`, `latest.json` and `SHA256SUMS.txt`;
   - the notes start with What's new from the changelog, then the download section, then the `CHANGELOG.md` entry; edit them as needed (the app shows the changelog, not these notes);
   - download the installer, check its hash against `SHA256SUMS.txt`, install it on a clean Windows VM or test account and run a quick smoke test;
   - with an older version installed on that VM, publish, then press Check now in General: it should download the new version, ask to restart, install it and show What's new.

6. **Publish.** Prereleases come pre-marked; a normal release becomes "Latest". Publishing is what starts the updates: installed copies ask `releases/latest`, which only ever serves the newest **published, non-prerelease** release, so drafts and prereleases are never installed automatically. Keep "Set as the latest release" ticked for a normal release.

### Choosing the version yourself

Release Please picks the version from the titles. To pick it yourself (for `1.0.0`, or a prerelease such as `0.2.0-beta.1`), set `"release-as": "1.0.0"` on the `"."` package in `release-please-config.json` in a pull request (`chore: release 1.0.0`); the release pull request then uses it. Remove the line again after that release, or every later release pull request keeps that version. Versions with a `-` suffix become GitHub prereleases, which installed copies never update to by themselves.

### If something is wrong

- **Before publishing**, nothing is public. Re-running failed jobs is safe: if the draft already exists, the run replaces its files and its header (Actions → Release → Run workflow with the tag also rebuilds it). If the code itself is wrong, delete the draft, merge the fix as a `fix:` pull request and release it through the next release pull request (`0.2.1`). Release Please counts `0.2.0` as released once it is tagged, and a skipped version number harms nobody.
- **After publishing**, never move, delete or reuse the tag. Release a new patch version instead. Installed copies may already have downloaded it; a newer release is the only way to move them on (they never downgrade). Copies that already downloaded a bad release still install it when they restart; a newer release replaces a download that hasn't been installed yet, so ship the fix quickly. (Without release immutability you could also delete the bad release's `latest.json` so checks fail quietly until then; with it, the files can't change.)

### Dry runs and manual runs

Actions → Release → Run workflow:

- **Tag empty**: a dry run of the selected branch. It checks the manifests against each other, runs all CI checks, builds the installer and uploads `VeilSetup-<version>.exe` and `SHA256SUMS.txt` as the `release-assets` artifact. Nothing is released or signed.
- **Tag set, "dry run" ticked**: the same, for the tagged commit.
- **Tag set, "dry run" not ticked**: builds the existing tag and creates (or refreshes) its draft. Useful when the tag-push run failed for a reason outside the code.

The workflow definition comes from the branch you run it from; the code it builds comes from the tag.

## How verification works

- **Tag format.** The tag must be `v` + SemVer. It is checked before it is used anywhere: as a ref, in file names or in output.
- **Manifests.** [`scripts/check-version.ps1`](../scripts/check-version.ps1), with its logic in [`scripts/lib/versions.ps1`](../scripts/lib/versions.ps1), finds the manifests from the Cargo workspace `members` and `pnpm-workspace.yaml`, so new crates and packages are covered automatically:
  - `Cargo.toml` `[workspace.package] version` is the source of truth;
  - every crate inherits it (`version.workspace = true`) or carries the same version;
  - a `tauri*.conf.json` next to a crate must match if it has a `version`; today it has none, so Tauri uses the `veil-app` Cargo version;
  - each workspace `package.json` (`app`, `mod`) must match; the private root `package.json` has none;
  - `Cargo.lock`'s entries for the workspace crates must match, which catches a crate missing from `release-please-config.json`;
  - `.release-please-manifest.json` must hold the same version;
  - `app/src/changelog.json` must have an entry for that version ([Changelog](#changelog));
  - with `-Tag`, the tag must be exactly `v` + that version, and no `unreleased` notes may be left (they'd be in this build but not in its notes).

  CI runs the same script, without a tag, on every pull request, the release pull request included. A new crate or `package.json` with its own version needs adding to the `extra-files` in `release-please-config.json`; this check fails on the next release pull request otherwise.
- **Same checks as CI.** The release workflow calls `ci.yml` on the exact commit the tag points to (recorded once, so a tag moved mid-run can't change what is built). `--locked` and `--frozen-lockfile` make sure the committed lockfiles are the ones used.
- **Installer contents.** `package.ps1` only warns when the app fails to build and would ship an installer without `Veil.exe`. [`scripts/check-installer.ps1`](../scripts/check-installer.ps1) fails instead. It checks that the payload holds `Veil.exe`, `veil-engine.exe`, `veil-cli.exe`, the payload-less `VeilSetup.exe` and the mod's `main.js`, `preload.js` and `renderer.js`. It also checks that the final installer is larger than the payload-less one (so the payload is embedded), and that `veil-engine --version` and `veil-cli --version` report the tag's version.
- **Clean build.** The release build uses no Rust or pnpm caches.
- **Integrity.** `SHA256SUMS.txt` is written after signing, and the draft-release job checks the files against it before uploading.
- **Draft only.** Nothing is published automatically. The draft appears only when verification, checks and build have all passed.
- **Least privilege.** The workflows default to `contents: read` (`release-please.yml` and `pr-title.yml` to nothing). Only the release-pull-request job (the release branch, tag, draft and labels, and starting CI) and the draft-release job get write access; the build job adds `actions: read` for the optional SignPath step. Release Please uses the workflow token, not a stored personal token. Every third-party action is pinned to a full commit SHA (Dependabot keeps the pins current). Event data such as tag names reaches scripts only through environment variables, never interpolated into a script.

## Changelog

[`app/src/changelog.json`](../app/src/changelog.json) is Veil's What's new. The app shows it once after each update (the highlights of every version newer than the one the user last saw) and from General any time; the release workflow puts the version's highlights at the top of the release notes. It ships inside the build, so the app never fetches notes.

```json
{
  "releases": [
    {
      "version": "unreleased",
      "highlights": [
        {
          "title": "Pause with a hotkey",
          "body": "Press Ctrl+Shift+P to pause your stream on a still picture, and again to come back.",
          "page": "hotkeys"
        }
      ]
    },
    {
      "version": "0.1.0",
      "highlights": [
        { "title": "Protected screen sharing", "body": "Share Veil's protected window in any app.", "page": "home" }
      ]
    }
  ]
}
```

- **Newest first.** One entry per version, SemVer, each once. `unreleased` may only be the first entry: it collects the next version's notes as pull requests land, and the Release Please workflow renames it to the new version on the release pull request (`scripts/name-release-notes.ps1`).
- **Highlights**: 1 to 6 per version. `title` is a few words (60 characters at most), `body` one or two plain sentences on what changed and what it does for the user (300 at most), `page` optionally the app page "Show me" opens (a page id from `src/engine/types.ts`: `home`, `protection`, `integrations`, `general` and so on). Plain text only: no markdown, HTML or internal names. Write for someone who streams, not for a developer; a fix counts if users would notice it.
- **Every pull request** that users will notice adds its highlight to `unreleased` (the pull request template asks). Agents follow the same rule ([AGENTS.md](../AGENTS.md#conventions)).
- **Checks.** `app/test/changelog.test.ts` (CI's app tests) checks the format, the order and that the app's version has an entry. `scripts/check-version.ps1` (CI on every pull request, and the release's verify job) fails when the manifest version has no entry, and, for a tag, when `unreleased` notes are left over. So a release pull request without notes can't pass CI. The draft release fails if the version has no highlights.

## Update signing

Installed copies of Veil install a new version only if its `latest.json` is signed with the **update key**, an Ed25519 key that is separate from any Authenticode certificate. The app has the public half compiled in (`RELEASE_PUBLIC_KEY` in `crates/veil-update/src/lib.rs`); the private half lives in two places only: the repository secret `VEIL_UPDATE_SIGNING_KEY` and the owner's offline copy.

**What gets signed.** `veil-cli update-sign` hashes the final (Authenticode-signed) installer and signs `veil-update\n<version>\n<sha256 hex>`. It writes:

```json
{ "version": "0.2.0", "url": "https://github.com/cduke0/veil/releases/download/v0.2.0/VeilSetup-0.2.0.exe", "sha256": "<64 hex>", "signature": "<128 hex>" }
```

The release workflow runs it after code signing and before `SHA256SUMS.txt` (which lists `latest.json` too), for real releases only, and attaches `latest.json` to the draft. If the secret isn't set it adds a "No update manifest" warning and attaches nothing: the release works, but nothing updates to it by itself. The app asks `https://github.com/cduke0/veil/releases/latest/download/latest.json`, and GitHub's `releases/latest` only serves the newest **published, non-prerelease** release, so a draft or a prerelease is never offered.

**Set up once.**

1. On a trusted PC, generate the key (it refuses to overwrite a file):

   ```powershell
   cargo run -p veil-cli -- update-keygen --out C:\Users\<you>\.veil-release\update-signing-key.txt
   ```

   It prints the public key. The file holds the private key as `veil-update-secret-key-v1:<64 hex>`. Keep it out of every repository.
2. Put the public key in `RELEASE_PUBLIC_KEY` and commit (a test checks it parses).
3. Add the whole line from the file as the repository secret `VEIL_UPDATE_SIGNING_KEY` (Settings → Secrets and variables → Actions).
4. Keep an offline copy of the file (a password manager or an encrypted USB drive). Anyone with it can sign updates that every installed Veil accepts.

**Signing by hand** (if the workflow can't): `veil-cli update-sign --key-file <file> --version 0.2.0 --file VeilSetup-0.2.0.exe --url https://github.com/cduke0/veil/releases/download/v0.2.0/VeilSetup-0.2.0.exe --out latest.json`, then attach `latest.json` to the release.

**Losing or leaking the key.** There's no way to revoke it from afar. If it's **lost**, installed copies can't be told about a new key: generate a new one, ship a release with the new public key, and tell users to install that release by hand (their old copies check for the old key's signature only); updates resume from there. If it **leaks**, do the same at once, and delete the secret; until users install the new release by hand, whoever holds the old key could sign an update their copies accept (they'd still need it served from this repository's releases). **Rotating** on purpose needs no manual install: sign the one release that carries the new public key with the old key (by hand, or with `--allow-other-key` added to the workflow's `update-sign` for that release, since that build's `veil-cli` only trusts the new key), then switch the secret to the new key for the releases after it.

## Code signing

The installer is **not signed today**. Windows SmartScreen therefore warns ("Windows protected your PC", unknown publisher) until the file builds up reputation, and the release notes say so automatically while releases are unsigned.

The build job has optional signing steps. They run only for real releases (never dry runs) and only when their secrets are configured; otherwise they are skipped. If both providers are configured, SignPath is used. A signing step that runs but doesn't produce a valid signature fails the build.

What gets signed: the downloaded `VeilSetup-<version>.exe`, which is the file SmartScreen checks. The binaries inside its payload (`Veil.exe`, `veil-engine.exe`, `veil-cli.exe`) stay unsigned. Signing those too means signing between `package.ps1`'s build and pack steps, a later change.

Signing doesn't make warnings vanish at once: SmartScreen reputation still builds with downloads, so the first signed releases may warn too.

### SignPath Foundation (free for open source)

[SignPath Foundation](https://signpath.org/) signs open-source releases for free with its own certificate, vouching that the binary was built from the public repository. The publisher shown is SignPath Foundation, not you. Check their current terms. Expect an OSI-approved license (Veil is MIT), a public repository, builds that run entirely on GitHub-hosted runners (SignPath verifies this for open-source projects) and usually a manual approval per release.

1. Apply on signpath.org. Once accepted, set up the project in SignPath:
   - link the predefined **GitHub.com** trusted build system;
   - create a signing policy (e.g. `release-signing`);
   - create an artifact configuration. The workflow uploads a zip holding the single `VeilSetup-<version>.exe`, so the root element is `<zip-file>`. A starting point, to check against SignPath's artifact configuration docs:

   ```xml
   <?xml version="1.0" encoding="utf-8"?>
   <artifact-configuration xmlns="http://signpath.io/artifact-configuration/v1">
     <zip-file>
       <pe-file path="VeilSetup-*.exe">
         <authenticode-sign />
       </pe-file>
     </zip-file>
   </artifact-configuration>
   ```

2. In the GitHub repository (Settings → Secrets and variables → Actions):
   - secret `SIGNPATH_API_TOKEN`: the API token of a SignPath CI user that may submit to the signing policy;
   - variables `SIGNPATH_ORGANIZATION_ID`, `SIGNPATH_PROJECT_SLUG` and `SIGNPATH_SIGNING_POLICY_SLUG`.

The workflow waits up to an hour for the signing request, so there is time to approve it in SignPath.

### Azure Artifact Signing (formerly Trusted Signing): paid

Microsoft's managed signing service. **It is not free**: it is a monthly subscription (the Basic tier was around US$10 a month when this was written; see Azure's pricing page), and there is no open-source tier. It requires identity validation of you or your organization, and individual developers can only use it in some countries; check current eligibility. Signatures carry your validated name; the short-lived certificates are managed by Microsoft and every signature is timestamped.

1. In Azure: create an Artifact Signing account, complete identity validation and create a public-trust certificate profile. Register an app (service principal), give it the certificate profile signer role on the account and create a client secret for it.
2. In the GitHub repository:
   - secrets `AZURE_TENANT_ID`, `AZURE_CLIENT_ID` and `AZURE_CLIENT_SECRET`;
   - variables `AZURE_SIGNING_ENDPOINT` (the account's regional endpoint, e.g. `https://eus.codesigning.azure.net/`), `AZURE_SIGNING_ACCOUNT` and `AZURE_CERTIFICATE_PROFILE`.

## Repository settings

Set these on GitHub once; the workflows can't do it themselves.

- **Pull requests**: allow squash merging only, with the **pull request title** as the commit message and a blank body (Settings → General → Pull Requests). Release Please reads those titles.
- **Protect `main`** (a ruleset or branch protection): require a pull request and require the status checks **Rust** and **JS** to pass (on the release pull request they come from the CI run the Release Please workflow starts). Don't require **Installer**: it doesn't run on pull requests. Don't require **Conventional title** either: it can't run on the release pull request. Block force pushes and deletion.
- **Protect release tags**: a tag ruleset for `v*` that only maintainers and the **GitHub Actions** app (bypass list) can create, update or delete. Release Please creates the tags with the workflow token.
- **Actions → General**: workflow permissions "Read repository contents and packages permissions" (the workflows ask for more only where needed), with **"Allow GitHub Actions to create and approve pull requests"** on: Release Please opens its release pull request with the workflow token. Require approval before running workflows from outside contributors' forks, and require actions to be pinned to a full-length commit SHA.
- **Releases**: turn on release immutability, so a published release's tag and files can't change afterwards.
- **Security**: enable private vulnerability reporting (SECURITY.md relies on it), Dependabot alerts and Dependabot security updates. Version updates come from [`.github/dependabot.yml`](../.github/dependabot.yml): weekly, with minor and patch updates grouped per ecosystem.
- **Update signing**: the secret `VEIL_UPDATE_SIGNING_KEY` ([Update signing](#update-signing)). Without it releases have no `latest.json` and nothing updates by itself.
- **Signing** (optional): the secrets and variables above.

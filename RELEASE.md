# Release Process

Releases use [changesets](https://github.com/changesets/changesets) and run automatically from
`main`. Nobody tags or bumps versions by hand.

## Overview

```
PR + .changeset/*.md ──merge──▶ main ──changesets.yml──▶ "Version Packages" PR
                                                          (package.json, deno.json, Cargo.toml,
                                                           Cargo.lock, CHANGELOG.md)
Version Packages PR ──merge──▶ main ──changesets.yml──▶ release.yml (workflow_call)
                                                          ├─ build Rust binaries (Linux, macOS x2, Windows)
                                                          ├─ publish TypeScript CLI to JSR
                                                          ├─ create tag + GitHub release
                                                          │    (body = CHANGELOG.md section)
                                                          └─ dispatch publish-packages.yml
```

## 1. Every PR adds a changeset

```bash
npx @changesets/cli          # choose patch / minor / major and write a user-facing summary
npx @changesets/cli --empty  # for CI, docs, tests or refactors that should not release
```

The `changeset check` workflow fails PRs that have none. The summary is copied into `CHANGELOG.md`
and into the GitHub release body, so write it for users.

`@changesets/changelog-github` adds the PR link, the commit and a "Thanks @author" to each entry. To
credit a different PR (for example when you add a changeset after the fact), start the summary with
these lines:

```text
---
"@nsyte/cli": patch
---

pr: #171
commit: 1971555
author: @dskvr

What changed, for users.
```

## 2. The Version Packages PR

On every push to `main`, `.github/workflows/changesets.yml` runs `changesets/action`. If changesets
are pending, it opens or updates a PR titled **Version Packages** on `changeset-release/main`. That
PR runs `npm run version-packages`, which:

1. `changeset version`: bumps `package.json`, writes `CHANGELOG.md` and deletes the consumed
   changesets.
2. `scripts/sync-version.ts --from-package` copies the version into `deno.json`, `Cargo.toml` and
   the `nsyte` package entry in `Cargo.lock`.
3. `deno fmt CHANGELOG.md`.

The PR is opened with `GITHUB_TOKEN`, so GitHub does not start CI on it. To run CI anyway, close and
reopen the PR.

## 3. Merging releases

When the Version Packages PR is merged, `changesets.yml` runs again. No changesets are pending, and
`deno.json` holds a version with no `v<version>` tag, so it calls `release.yml` with that version.
`release.yml` calls `build-binaries.yml` to build and verify native executables for Linux x86-64,
macOS Intel and Apple Silicon, and Windows x86-64. The JSR job publishes the TypeScript package from
`src/cli.ts`. The release job creates the tag on the merge commit and the GitHub release. The
release notes come from `scripts/changelog-section.ts <version>`, followed by the install
instructions. Finally it dispatches `publish-packages.yml` (AUR, Homebrew, Scoop, winget, Nix).

On any push where the `deno.json` version is already tagged, nothing is released.

## Version source of truth

`deno.json` remains the CLI release version and JSR manifest. Changesets uses the private
`package.json` to calculate the next version. The sync script updates the Cargo package version and
lockfile without upgrading dependencies. Check all four files with `deno task version --check`.

Keep the root `package.json` free of dependencies so Deno's lockfile stays free of release-only
tooling. The changesets packages are pinned in `changesets.yml` and `changeset-check.yml`
(`@changesets/cli@2.31.1`, `@changesets/changelog-github@0.5.2`). Locally, use
`npx @changesets/cli`. To run `npm run version-packages` locally, first run
`npm install --no-save --no-package-lock` with the same two packages.

## Local release checks

Use a clean checkout with stable Rust, Cargo and Deno 2.x. These commands exercise the native build
and check the JSR package without publishing.

```bash
deno task version --check
cargo test --locked
cargo build --locked --release
./target/release/nsyte --version
deno task test:deno
deno task test:packaging
deno task check-doc-drift
deno publish --dry-run
```

On Windows use `.\target\release\nsyte.exe`. To verify the Nix flake with Nix installed, run
`deno task nix:check`. After changing the pinned `rustic-applesauce` revision in `Cargo.lock`, run
`deno task nix:update` to refresh the Git output hash and check the flake.

## Manual fallbacks

For a real release, select the commit whose checked-in version matches the requested version. The
workflow can override the version for a trial build. Source packages and Nix use the files from the
tagged commit, so a build-time override alone would leave them on the old version.

- **Verify packaging** with the `dry_run` input to `release.yml`. It builds the artifacts and
  prepares release notes without publishing to JSR, creating a release or dispatching package jobs.
- **Re-run a failed release:** re-run the failed jobs of the `changesets` run, or run **Actions →
  build & release → Run workflow** with the version (`replace_release` replaces an existing GitHub
  release).
- **Tag push:** pushing a `v*` tag still triggers `release.yml`.
- **Package managers only:** run `publish-packages.yml` with the tag and the package manager.

See `docs/RELEASING.md` for package-manager secrets and troubleshooting.

## Tasks

| Command                     | Purpose                                                   |
| --------------------------- | --------------------------------------------------------- |
| `npx @changesets/cli`       | Add a changeset to the current branch.                    |
| `npm run version-packages`  | What the Version Packages PR runs. Rarely needed locally. |
| `deno task version --check` | Verify the CLI, changesets and Cargo versions agree.      |
| `deno task version <ver>`   | Sync `deno.json` and Cargo versions for recovery.         |

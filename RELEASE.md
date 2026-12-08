# Release Process

Releases use [changesets](https://github.com/changesets/changesets) and run automatically from
`main`. Nobody tags or bumps versions by hand.

## Overview

```
PR + .changeset/*.md ──merge──▶ main ──changesets.yml──▶ "Version Packages" PR
                                                          (package.json, deno.json, CHANGELOG.md)
Version Packages PR ──merge──▶ main ──changesets.yml──▶ release.yml (workflow_call)
                                                          ├─ build binaries (linux, macOS x2, windows)
                                                          ├─ publish to JSR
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

```md
---
"@nsyte/cli": patch
---

pr: #171 commit: 1971555 author: @dskvr

What changed, for users.
```

## 2. The Version Packages PR

On every push to `main`, `.github/workflows/changesets.yml` runs `changesets/action`. If changesets
are pending, it opens or updates a PR titled **Version Packages** on `changeset-release/main`. That
PR runs `npm run version-packages`, which:

1. `changeset version`: bumps `package.json`, writes `CHANGELOG.md` and deletes the consumed
   changesets.
2. `scripts/sync-version.ts --from-package`: copies the version into `deno.json`.
3. `deno fmt CHANGELOG.md`.

The PR is opened with `GITHUB_TOKEN`, so GitHub does not start CI on it. To run CI anyway, close and
reopen the PR.

## 3. Merging releases

When the Version Packages PR is merged, `changesets.yml` runs again. No changesets are pending, and
`deno.json` holds a version with no `v<version>` tag, so it calls `release.yml` with that version.
`release.yml` builds and uploads the binaries, publishes to JSR, then creates the tag on the merge
commit along with the GitHub release. The release notes come from
`scripts/changelog-section.ts <version>`, followed by the install instructions. Finally it
dispatches `publish-packages.yml` (AUR, Homebrew, Scoop, winget, Nix).

On any push where the `deno.json` version is already tagged, nothing is released.

## Version source of truth

`deno.json` is the version the CLI reports (`src/version.ts` imports it) and the version JSR
publishes. `package.json` is private and exists only for changesets. The `version-packages` script
keeps the two in step, and `changesets.yml` fails if they ever disagree.

`package.json` deliberately has no dependencies. If it had any, Deno would record them in
`deno.lock`, and the Nix build (which only sees `deno.json`, `deno.lock` and `src/`) would reject
the lockfile. The changesets packages are pinned in `changesets.yml` and `changeset-check.yml`
instead (`@changesets/cli@2.31.1`, `@changesets/changelog-github@0.5.2`). Locally, use
`npx @changesets/cli`. To run `npm run version-packages` locally, first run
`npm install --no-save --no-package-lock` with the same two packages.

`deno.json` sets `"nodeModulesDir": "none"` so that the root `package.json` does not switch Deno to
a local `node_modules` directory.

## Manual fallbacks

- **Re-run a failed release:** re-run the failed jobs of the `changesets` run, or run **Actions →
  build & release → Run workflow** with the version (`replace_release` replaces an existing GitHub
  release).
- **Tag push:** pushing a `v*` tag still triggers `release.yml`.
- **Package managers only:** run `publish-packages.yml` with the tag and the package manager.

See `docs/RELEASING.md` for package-manager secrets and troubleshooting.

## Tasks

| Command                    | Purpose                                                   |
| -------------------------- | --------------------------------------------------------- |
| `npx @changesets/cli`      | Add a changeset to the current branch.                    |
| `npm run version-packages` | What the Version Packages PR runs. Rarely needed locally. |
| `deno task version <ver>`  | Set the `deno.json` version by hand (recovery only).      |

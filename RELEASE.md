# Releasing nsyte

**Stable** is the production CLI. **Next** is the opt-in Rust preview. These names describe CLI
release channels. Both channels support the same nsite protocols.

|               | Stable                                                    | Next                                                                 |
| ------------- | --------------------------------------------------------- | -------------------------------------------------------------------- |
| Source        | `main`, TypeScript/Deno                                   | `rust`, native Rust                                                  |
| Version       | `vX.Y.Z`                                                  | `vX.Y.Z-rust`                                                        |
| GitHub        | Regular release, eligible for Latest                      | Prerelease, explicitly excluded from Latest                          |
| Downloads     | [Installer](https://nsyte.run/), packages, JSR            | [Direct downloads](https://nsyte.run/next/) and checksums            |
| Documentation | [/docs/](https://nsyte.run/docs/)                         | [/next/docs/](https://nsyte.run/next/docs/), excluded from indexing  |
| Automation    | `changesets.yml` → `release.yml` → `publish-packages.yml` | `rust.yml`, `rust-build.yml`, `rust-coverage.yml` and `rust-nix.yml` |

## Stable owns the version

Follow the [Stable release process](https://github.com/sandwichfarm/nsyte/blob/main/RELEASE.md) for
changesets, the Version Packages PR, Deno binaries, JSR and package publishing. The Stable installer
continues to use `releases/latest`. Its location, command and install paths stay the same.

Keep the reference source, lockfile, imports and base version aligned with the commit recorded in
`.github/next-base`. Follow [Syncing from main](CONTRIBUTING.md#syncing-from-main) after Stable
changes. A new Next build is published once for each corresponding **published** Stable release.
Additional pushes validate the branch and refresh the preview site without replacing existing
binaries.

## Next release sequence

1. Open a PR into `rust`. Next tests the reference CLI, enforces native coverage, tests and builds
   the four native targets, assembles the assets and builds the site. PRs have read-only access. The
   Nix matrix checks packaging changes independently.
2. On a push to `rust`, the same checks run before release. When the
   [owner-approved Mac build](#owner-approved-apple-silicon-builds) is enabled, GitHub builds the
   other three targets. Each disposable build checkout appends `-rust` to the base version before
   compiling. The suffix appears in the tag, filenames and output of `nsyte --version`. Keep
   committed versions unsuffixed.
3. `scripts/release.sh --publish` confirms this is the current `rust` tip and that GitHub Latest
   matches the recorded Stable version. The Stable tag must be an ancestor of the pinned main
   snapshot. A stale run or pending Stable release skips publication.
4. The workflow uses `GITHUB_TOKEN` to create a
   [GitHub prerelease](https://cli.github.com/manual/gh_release_create) at the tested commit with
   `--prerelease --latest=false`. No JSR publish, package dispatch, standard tag or Stable badge
   update is part of this job. An existing tag is never moved.
5. Before each upload, including a deployment retry, the read-only verification step checks the
   current branch tip, Stable tag and public prerelease with all nine assets again. The job uploads
   the tested site artifact under `nsyte/next/` on Bunny and purges only
   [the preview prefix](https://bunny.net/docs/cdn/purge-cache). It uses the repository's
   `BUNNY_STORAGE_PASSWORD` and `BUNNY_ACCESS_KEY`. The Stable site and nsite mirrors link to the
   canonical preview URL. Their deployments remain under `main`.

There is one standard file and one compressed variant for each platform. For example, the Linux
files for `v0.29.2-rust` are `nsyte-linux-0.29.2-rust` and `nsyte-linux-compressed-0.29.2-rust`.
`SHA256SUMS` covers all eight files. Linux targets glibc 2.28. Linux and Windows fall back to the
regular executable when UPX or its startup test fails. Both macOS names serve the regular file.

## Owner-approved Apple Silicon builds

By default GitHub hosts all four builds. Set the repository variable `NEXT_LOCAL_MAC` to `true` to
use the owner's Mac for Apple Silicon on pushes to `rust`. PRs and forks still use GitHub-hosted
runners. The public repository has no access to the private runner group.

1. Configure the GitHub environment `next-mac` for the `rust` branch only, with `dskvr` as its
   required reviewer and administrator bypass disabled. The owner can review their own push.
2. Open the **Next** run and check its full commit, build scripts, dependency changes and lockfiles.
   Approve **next-mac** under **Review deployments** only for the commit you intend to run. The
   Apple Silicon import job waits up to 70 minutes after approval.
3. On the owner Mac, run `./runnerctl nsyte PUBLIC_RUN_ID FULL_SHA` from the private controller. The
   controller checks the GitHub approval and branch tip before starting a disposable guest. Each
   approval authorizes one build. The guest runs the native tests, builds the executable and checks
   its architecture, version and help output.
4. The owner stages the checked binary in an unpublished draft named `next-mac-PUBLIC_RUN_ID`. The
   Linux import job verifies the owner, commit, file, architecture and digest before adding both
   Apple Silicon filenames to the standard artifact checks. Only the import and publish jobs have
   `contents: write`, which GitHub requires to list drafts. The Mac guest receives no publishing
   credentials. The publish job removes the matching temporary draft after verifying the release.

If an approved transfer stops, resume the same private build from the controller while the public
import is still waiting. Never publish a temporary draft. A new VM requires a new push and approval.
Re-running only failed hosted jobs reuses successful uploads. Unset `NEXT_LOCAL_MAC` to return
future builds to the fully hosted matrix.

## Verification and recovery

```bash
./scripts/check-next-base.sh
deno task version --check
deno task test:packaging
deno task site:build
node --test scripts/next-site.test.mjs
./scripts/release-status.sh
```

- **Pending Stable release.** After the Stable tag is public and marked Latest, rerun the Next
  workflow on the current `rust` tip. If Stable has advanced, sync that release first.
- **Failed build.** Fix the failing test or build, or retry a transient runner failure. No tag is
  created until the checks and artifact assembly pass.
- **Missing or incomplete release.** Inspect the tag and release in GitHub before retrying. A
  partial upload can leave a draft. Verify its target and checksums against the run artifacts. Keep
  published files immutable. Never turn a Next prerelease into a regular release.
- **Failed deployment.** Rerun the failed job while the site artifact is available. If it has
  expired, rerun the whole workflow on the current tip. An existing complete release is reused.
  Confirm the site links use `/releases/download/vX.Y.Z-rust/` and Stable's installer still selects
  the unsuffixed tag.
- **Bad preview.** Withdraw the affected download links, point testers to Stable and deliver the fix
  with the next synchronized version. Keep `/docs/` and the installer in place.

## Eventual cutover

Keep the channels separate until maintainers explicitly approve the switch. Review reports from
testers, command and terminal parity, storage migration, platform coverage and rollback first. For
the cutover, use a dedicated PR against `main` to change the regular release builder and the public
docs together. Preserve install paths, package names, project configuration and existing tags.
Retire preview automation and direct old preview URLs to the appropriate Stable pages after the new
release is verified. Decide the future of JSR separately.

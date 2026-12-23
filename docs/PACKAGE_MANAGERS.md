# Package Manager Publishing

The registry availability notes below reflect checks from 2026-06-11. The native packaging
instructions describe this source tree.

This document tracks the package-manager surfaces that are wired from
`.github/workflows/publish-packages.yml`, plus the registries that still require a human account
handoff.

## Native distributions

`build-binaries.yml` builds the Rust executable with Cargo. Homebrew, Scoop, WinGet and `nsyte-bin`
use the release assets. The source AUR packages and Nix build Rust from the checkout. The shell
installer uses the same GitHub assets directly. The separate `jsr:@nsyte/cli` package runs the
TypeScript implementation with Deno.

The shell installer checks the executable at `/usr/local/bin/nsyte` on Linux and macOS or
`$HOME/bin/nsyte.exe` on Windows. During an unattended upgrade, it keeps any separate executable
earlier on `PATH` and prints the path of the copy it installed.

### Linux release builds

The Linux x86-64 download targets glibc 2.28, matching the Debian template. The release workflow
uses [cargo-zigbuild](https://github.com/rust-cross/cargo-zigbuild#specify-glibc-version) with
[Zig 0.15.2](https://pypi.org/project/ziglang/0.15.2/). Before staging the binary,
`scripts/build-native.ts` checks the required symbol versions with `readelf --version-info`. CI then
runs the CLI with `--version` and `--help`.

To reproduce the release build on x86-64 Linux, install stable Rust, Deno, GNU binutils and Python
with venv support. From the repository root, run

```bash
python3 -m venv .venv
. .venv/bin/activate
python -m pip install --only-binary=:all: cargo-zigbuild==0.23.0 ziglang==0.15.2
CARGO_ZIGBUILD_ZIG_PATH=$(python -c 'from importlib.resources import files; print(files("ziglang") / "zig")')
export CARGO_ZIGBUILD_ZIG_PATH
deno run --allow-run=cargo,readelf --allow-read --allow-write=dist scripts/build-native.ts linux-portable
./dist/nsyte-linux --version
```

For local development, `cargo build --locked --release` and `deno task compile:linux` use the local
toolchain. Those builds can require a newer glibc.

## Current State

| Surface                           | Status                                            | Evidence                                                                                                                            |
| --------------------------------- | ------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------- |
| AUR `nsyte`                       | Prepared and existing upstream                    | Public AUR repo exists; local `packages/aur/nsyte/PKGBUILD` generated `.SRCINFO` for `0.27.1` and passed `namcap`.                  |
| AUR `nsyte-bin`                   | Prepared and existing upstream                    | Public AUR repo exists; local `packages/aur/nsyte-bin/PKGBUILD` generated `.SRCINFO` for `0.27.1` and passed `namcap`.              |
| AUR `nsite-git`                   | Prepared, blocked on first authenticated AUR push | Public AUR package page returns 404; local `packages/aur/nsite-git/PKGBUILD` generated `.SRCINFO` for `0.27.1` and passed `namcap`. |
| Homebrew                          | Live tap created and seeded                       | `https://github.com/sandwichfarm/homebrew-nsyte` exists, has `Formula/nsyte.rb` for `0.27.1`, and has a write deploy key.           |
| Scoop                             | Live bucket created and seeded                    | `https://github.com/sandwichfarm/scoop-nsyte` exists, has `bucket/nsyte.json` for `0.27.1`, and has a write deploy key.             |
| Nix                               | Reproducible source package plus CI verification  | `nix/package.nix` builds the native binary from `Cargo.lock` and pins the Git dependency's output hash.                             |
| WinGet                            | Bootstrap PR opened; update job prepared          | `microsoft/winget-pkgs#386658` adds `sandwichfarm.nsyte` `0.27.1`; future releases need `WINGET_FORK_TOKEN` after that PR merges.   |
| Chocolatey, Snap, Flatpak, Debian | Local packaging templates refreshed               | Templates live under `packages/`. Publishing requires registry accounts and package-specific review.                                |

## Required GitHub Secrets

Configured:

- `HOMEBREW_TAP_SSH_KEY` - private deploy key for `sandwichfarm/homebrew-nsyte`
- `SCOOP_BUCKET_SSH_KEY` - private deploy key for `sandwichfarm/scoop-nsyte`

Still required:

- `AUR_SSH_PRIVATE_KEY` - an unencrypted CI key whose public key is registered on the AUR account
- `WINGET_FORK_TOKEN` - classic GitHub PAT with `public_repo` for `wingetcreate --submit`

`release.yml` creates releases with the repository's `GITHUB_TOKEN`, then explicitly dispatches
`publish-packages.yml`. No long-lived release PAT is required.

WinGet bootstrap PR: https://github.com/microsoft/winget-pkgs/pull/386658

## Manual Workflow Dispatch

`publish-packages.yml` supports targeted manual runs:

```bash
gh workflow run publish-packages.yml -R sandwichfarm/nsyte \
  -f tag=v0.27.1 \
  -f manager=homebrew
```

Valid manager values are `all`, `aur`, `homebrew`, `scoop`, `winget`, and `nix`.

## AUR Bootstrap

The local `~/.ssh/aur` key exists but is passphrase-protected and was not usable non-interactively:

```bash
ssh -i ~/.ssh/aur -o IdentitiesOnly=yes -o BatchMode=yes aur@aur.archlinux.org help
# aur@aur.archlinux.org: Permission denied (publickey).
```

Use one of these paths:

1. Create a dedicated unencrypted CI key, register its public key in the AUR account, and store the
   private key as `AUR_SSH_PRIVATE_KEY`.
2. Unlock the existing key in an agent for local pushes, then create and push `nsite-git` manually.

Prepare all three AUR package workdirs locally:

```bash
scripts/prepare-aur-packages.sh 0.27.1
```

After AUR SSH works, clone, commit, and push all three AUR repos with:

```bash
scripts/prepare-aur-packages.sh 0.27.1 --clone --push
```

After that first push, `publish-packages.yml` will update `nsyte`, `nsyte-bin`, and `nsite-git` on
each release.

## End-user Install Commands

Homebrew:

```bash
brew tap sandwichfarm/nsyte https://github.com/sandwichfarm/homebrew-nsyte
brew install nsyte
```

Scoop:

```powershell
scoop bucket add nsyte https://github.com/sandwichfarm/scoop-nsyte
scoop install nsyte
```

AUR:

```bash
yay -S nsyte
yay -S nsyte-bin
```

`nsite-git` becomes available after the first authenticated AUR push described above.

Nix with flakes enabled

```bash
nix run github:sandwichfarm/nsyte -- --version
nix profile install github:sandwichfarm/nsyte#nsyte
```

For a local build run `nix build .#nsyte`. Use `deno task nix:check` to check the flake and print
the native version. After changing the `rustic-applesauce` revision in `Cargo.lock`, run
`deno task nix:update` to refresh its output hash.

## Extended Package Manager Handoffs

These managers are prepared locally but are not wired to the automated release workflow because each
requires external account ownership, manual moderation, or a packaging model that is a weaker fit
than the primary surfaces above.

### Chocolatey

Prepared files:

- `packages/chocolatey/nsyte.nuspec`
- `packages/chocolatey/tools/chocolateyinstall.ps1`
- `packages/chocolatey/tools/chocolateyuninstall.ps1`

Current template version: `0.27.1`.

Manual publish path:

```powershell
choco pack packages\chocolatey\nsyte.nuspec
choco push nsyte.0.27.1.nupkg --source https://push.chocolatey.org/ --api-key $env:CHOCOLATEY_API_KEY
```

Blocked on: a Chocolatey maintainer account/API key and community moderation.

### Debian

Prepared files:

- `packages/debian/DEBIAN/control`
- `packages/debian/DEBIAN/postinst`
- `packages/debian/DEBIAN/prerm`
- `packages/debian/build-deb.sh`

First create `dist/nsyte-linux` using the [Linux release build](#linux-release-builds) above. The
Debian script packages that file and takes the version from `deno.json` unless `VERSION` is set. If
the file is absent, the script builds with the local toolchain, which can raise the glibc
requirement.

```bash
VERSION=$(deno eval 'console.log(JSON.parse(Deno.readTextFileSync("deno.json")).version)')
VERSION="$VERSION" packages/debian/build-deb.sh
sudo dpkg -i "packages/debian/nsyte_${VERSION}_amd64.deb"
nsyte --version
```

Publishing requires a Debian repository or PPA and a signing process.

### Snap

Prepared file: `packages/snap/snapcraft.yaml`.

Current template version: `0.27.1`.

Manual publish path:

```bash
cd packages/snap
snapcraft pack
snapcraft upload --release=stable nsyte_0.27.1_amd64.snap
```

Blocked on: Snapcraft account ownership and likely confinement review. `nsyte` needs filesystem and
network access; classic confinement may require Canonical approval.

### Flatpak

Prepared files:

- `packages/flatpak/org.github.sandwichfarm.nsyte.yaml`
- `packages/flatpak/README.md`

Current template version: `0.27.1`.

Manual local build:

```bash
cd packages/flatpak
flatpak-builder build-dir org.github.sandwichfarm.nsyte.yaml --force-clean
```

Blocked on: Flathub repository creation/review and sandbox fit. A filesystem-heavy CLI is not an
ideal Flatpak target, so this remains a prepared handoff rather than primary automation.

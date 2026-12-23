#!/usr/bin/env bash
# Exercise the release tooling with isolated files and simulated downloads.
set -euo pipefail

cd "$(dirname "$0")/.."
project=$PWD
mkdir -p test-output
work=$(mktemp -d "$PWD/test-output/packaging.XXXXXX")
trap 'rm -rf -- "$work"' EXIT
mkdir -p "$work/scripts"
cp Cargo.toml Cargo.lock deno.json package.json "$work/"
cp scripts/{sync-version,build-native,generate-coverage-badges,update-nix-hashes}.ts "$work/scripts/"
cp -R nix "$work/"
cd "$work"

deno task version --check
deno task version v10.11.12-rc.1
grep -Fq 'version = "10.11.12-rc.1"' Cargo.toml
grep -Fq 'version = "10.11.12-rc.1"' Cargo.lock
if deno task version --check > /dev/null 2>&1; then
    echo "Expected a mismatch with the original package.json" >&2
    exit 1
fi
deno task version --from-package
if deno task version '1.2.3/invalid' > /dev/null 2>&1; then
    echo "Invalid version was accepted" >&2
    exit 1
fi
for file in Cargo.toml Cargo.lock deno.json package.json; do
    cmp "$project/$file" "$file"
done

# The native Windows runner may check out text files with CRLF endings.
for file in Cargo.toml Cargo.lock; do
    awk '{printf "%s\r\n", $0}' "$project/$file" > "$file"
done
deno task version --check
deno task version 12.0.0-beta.2+test
grep -Fq 'version = "12.0.0-beta.2+test"' Cargo.lock
cp "$project"/{Cargo.toml,Cargo.lock,deno.json} .

mkdir -p static test-output
printf 'SF:rust/main.rs\nLH:7\nLF:10\nBRH:0\nBRF:0\nend_of_record\n' > test-output/coverage.lcov
deno task coverage:badge
grep -Fq 'coverage: 70.0%' static/coverage-badge.svg
grep -Fq 'branches: N/A' static/coverage-branches-badge.svg
if deno task coverage:badge --require-branches; then
    echo "Missing branch measurements passed the branch gate" >&2
    exit 1
fi
printf 'SF:rust/main.rs\nLH:7\nLF:7\nBRH:3361\nBRF:3362\nend_of_record\n' > test-output/coverage.lcov
deno task coverage:badge
grep -Fq 'branches: 99.9%' static/coverage-branches-badge.svg
if deno task coverage:badge --require-branches; then
    echo "Incomplete branch coverage passed the branch gate" >&2
    exit 1
fi
printf 'SF:rust/main.rs\nLH:7\nLF:7\nBRH:2\nBRF:2\nend_of_record\n' > test-output/coverage.lcov
deno task coverage:badge --require-branches
grep -Fq 'branches: 100.0%' static/coverage-branches-badge.svg
deno fmt --check static/coverage*.svg

# Cargo normally reports an absolute executable path, which can include spaces.
mkdir -p stubs "custom target"
cat > stubs/cargo <<'STUB'
#!/usr/bin/env bash
set -eu
[[ "$2 $3" == "--locked --release" ]]
target=host
if [[ "${7:-}" == "--target" ]]; then target=$8; fi
if [[ "$target" == "x86_64-unknown-linux-gnu.2.28" ]]; then
    [[ "$1" == zigbuild ]]
else
    [[ "$1" == build ]]
fi
out="$PWD/custom target/nsyte"
if [[ "$target" == "x86_64-pc-windows-msvc" ]]; then out+=.exe; fi
printf '#!/bin/sh\necho %s\n' "$target" > "$out"
chmod +x "$out"
echo '{"reason":"compiler-artifact","target":{"name":"nsyte"},"executable":null}'
printf '{"reason":"compiler-artifact","target":{"name":"nsyte"},"executable":"%s"}\n' "$out"
STUB
cat > stubs/readelf <<'STUB'
#!/usr/bin/env bash
set -eu
[[ "$1 $2" == "--version-info --wide" && -x "$3" ]]
if [[ "${STUB_GLIBC:-}" == missing ]]; then
    echo "No version information found in this file."
    exit 0
fi
echo '  0x0010:   Name: GLIBC_2.2.5  Flags: none  Version: 2'
echo '  0x0020:   Name: GLIBC_2.9    Flags: none  Version: 3'
echo "  0x0030:   Name: GLIBC_${STUB_GLIBC:-2.28}   Flags: none  Version: 4"
STUB
cat > stubs/nix <<'STUB'
#!/usr/bin/env bash
set -eu
[[ "$1 $2 $3" == "flake prefetch --json" ]]
[[ "$4" == github:hzrd149/rustic-applesauce/* ]]
printf '{"hash":"sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA="}\n'
STUB
cat > stubs/gh <<'STUB'
#!/usr/bin/env bash
echo "$*" >> gh.log
STUB
chmod +x stubs/{cargo,nix,gh,readelf}
export PATH="$work/stubs:$PATH"
bash "$project/scripts/release.sh" --draft v1.2.3 > log
bash "$project/scripts/release-status.sh" > log
grep -Fqx 'workflow run release.yml -f version=1.2.3 -f draft=true' gh.log
grep -Fqx 'run list --workflow=release.yml --limit 5' gh.log
deno run --allow-read --allow-write --allow-run=nix scripts/update-nix-hashes.ts
grep -Fq 'sha256-AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA=' nix/package.nix
deno task compile
deno task compile:all:production
[[ "$(dist/nsyte)" == host ]]
[[ "$(dist/nsyte-linux)" == x86_64-unknown-linux-gnu ]]
[[ "$(dist/nsyte-macos)" == x86_64-apple-darwin ]]
[[ "$(dist/nsyte-macos-arm64)" == aarch64-apple-darwin ]]
[[ "$(dist/nsyte-windows.exe)" == x86_64-pc-windows-msvc ]]

# Keep the two macOS compatibility assets runnable even with UPX installed.
cat > stubs/upx <<'STUB'
#!/usr/bin/env bash
set -eu
[[ "$1 $2" == "--best --lzma" ]]
echo "$3" >> upx.log
STUB
chmod +x stubs/upx
deno task compress:all
printf '%s\n' dist/nsyte-linux-compressed dist/nsyte-windows-compressed.exe | cmp - upx.log
for arch in macos macos-arm64; do
    cmp "dist/nsyte-$arch" "dist/nsyte-$arch-compressed"
    [[ -x "dist/nsyte-$arch-compressed" ]]
done
deno task compress
cmp dist/nsyte dist/nsyte-compressed

build_portable_linux() {
    deno run --allow-run=cargo,readelf --allow-read --allow-write=dist scripts/build-native.ts linux-portable
}
build_portable_linux
[[ "$(dist/nsyte-linux)" == x86_64-unknown-linux-gnu.2.28 ]]
for requirement in 2.29 2.100 3.0 ABI_DT_RELR missing; do
    if STUB_GLIBC="$requirement" build_portable_linux > log 2>&1; then
        echo "Accepted an incompatible Linux binary requiring GLIBC_$requirement" >&2
        exit 1
    fi
    grep -Eq 'Incompatible with glibc|no glibc version requirements' log
done

# Test the installer without writing to system directories or using the network.
sed "s|/usr/local/bin|\$HOME/bin|g" "$project/scripts/install.sh" > install.sh
cat > stubs/uname <<'STUB'
#!/bin/sh
if [ "$1" = -s ]; then echo "$FAKE_OS"; else echo "$FAKE_ARCH"; fi
STUB
cat > stubs/curl <<'STUB'
#!/bin/sh
set -eu
if [ "$1" = -s ]; then
    printf '{"tag_name":"v%s","name":"release"}\n' "$FAKE_VERSION"
else
    echo "$4" >> "$HOME/downloaded"
    if [ "${CORRUPT:-}" = yes ]; then
        printf '#!/bin/sh\nexit 1\n' > "$3"
    else
        printf '#!/bin/sh\necho nsyte %s\n' "$FAKE_VERSION" > "$3"
    fi
fi
STUB
chmod +x stubs/{uname,curl}
export HOME="$work/home" TMPDIR="$work"
export PATH="$work/stubs:$HOME/bin:/usr/bin:/bin"
export FAKE_OS=Linux FAKE_ARCH=x86_64 FAKE_VERSION=1.2.3
mkdir -p "$HOME/bin"
bash install.sh > log
grep -Fq 'nsyte init' log
grep -Fqx 'https://github.com/sandwichfarm/nsyte/releases/download/v1.2.3/nsyte-linux' "$HOME/downloaded"
bash install.sh > log
grep -Fq 'already up to date' log
FAKE_VERSION=1.2.2 bash install.sh > log
grep -Fq 'newer than latest' log
[[ "$(wc -l < "$HOME/downloaded")" -eq 1 ]]
FAKE_VERSION=1.2.4 bash install.sh > log
grep -Fq 'upgraded from 1.2.3 to 1.2.4' log
if CORRUPT=yes FAKE_VERSION=1.2.5 bash install.sh > log; then
    echo "Installer accepted a corrupt artifact" >&2
    exit 1
fi
[[ "$(nsyte --version)" == "nsyte 1.2.4" ]]
# An unrelated, newer nsyte may be first on PATH in CI. The installer must
# upgrade its own copy without reading stdin or deleting the other executable.
mkdir -p "$HOME/other"
printf '#!/bin/sh\necho nsyte 9.9.9\n' > "$HOME/other/nsyte"
chmod +x "$HOME/other/nsyte"
PATH="$HOME/other:$PATH" FAKE_VERSION=1.2.5 bash install.sh </dev/null > log
grep -Fq "Keeping existing installation at $HOME/other/nsyte" log
grep -Fq 'upgraded from 1.2.4 to 1.2.5' log
[[ "$("$HOME/bin/nsyte" --version)" == "nsyte 1.2.5" ]]
[[ "$("$HOME/other/nsyte" --version)" == "nsyte 9.9.9" ]]
printf 'yes\n' | PATH="$HOME/other:$PATH" bash install.sh --force > log
grep -Fq "Keeping existing installation at $HOME/other/nsyte" log
[[ -x "$HOME/other/nsyte" ]]
[[ "$("$HOME/bin/nsyte" --version)" == "nsyte 1.2.3" ]]
bash install.sh --force --compressed > log
grep -Fq '/v1.2.3/nsyte-linux-compressed-1.2.3' "$HOME/downloaded"
FAKE_OS=Darwin bash install.sh --force > log
grep -Fq '/v1.2.3/nsyte-macos-x64' "$HOME/downloaded"
FAKE_OS=Darwin FAKE_ARCH=arm64 bash install.sh --force > log
grep -Fq '/v1.2.3/nsyte-macos-arm64' "$HOME/downloaded"
FAKE_OS=Darwin bash install.sh --force --compressed > log
grep -Fq '/v1.2.3/nsyte-macos-x64-compressed-1.2.3' "$HOME/downloaded"
FAKE_OS=Darwin FAKE_ARCH=arm64 bash install.sh --force --compressed > log
grep -Fq '/v1.2.3/nsyte-macos-arm64-compressed-1.2.3' "$HOME/downloaded"
rm "$HOME/bin/nsyte"
PATH="$HOME/other:$PATH" bash < install.sh > log
grep -Fq "Keeping existing installation at $HOME/other/nsyte" log
[[ "$("$HOME/bin/nsyte" --version)" == "nsyte 1.2.3" ]]
[[ "$("$HOME/other/nsyte" --version)" == "nsyte 9.9.9" ]]
rm "$HOME/bin/nsyte"
FAKE_OS=MINGW64_NT bash install.sh > log
grep -Fq '/v1.2.3/nsyte-windows.exe' "$HOME/downloaded"
[[ -x "$HOME/bin/nsyte.exe" ]]
echo "Packaging checks passed"

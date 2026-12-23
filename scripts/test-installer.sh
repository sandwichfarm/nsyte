#!/usr/bin/env bash
set -euo pipefail

project=$(cd "$(dirname "$0")/.." && pwd)
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT
cd "$work"
mkdir stubs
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
    [ "$2" = https://api.github.com/repos/sandwichfarm/nsyte/releases/latest ]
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
if FAKE_VERSION=1.2.3-rust bash install.sh > log; then
    echo "The Stable installer accepted a Next release" >&2
    exit 1
fi
[[ ! -e "$HOME/downloaded" ]]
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
echo "Stable installer checks passed"

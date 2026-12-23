---
title: Install Next
description: Download the nsyte Next preview for macOS, Linux or Windows and test it alongside Stable.
---

# Install Next

Next is a preview of the Rust rewrite. Use **[Stable](https://nsyte.run/docs/installation/)** for
production. The channel tells you which CLI you are running. Both channels support the same nsite
protocols.

## Download the preview

1. Open [Next downloads](https://nsyte.run/rust/) and choose your platform. The tag and filename
   both end in `-rust` before any file extension.
2. Save the binary and the linked `SHA256SUMS` file in an empty directory. Check the digest for the
   filename you downloaded.
3. Keep your existing `nsyte` command. Run the new binary from this directory as `nsyte-next`.

| Platform            | File for a release tagged `vX.Y.Z-rust` |
| ------------------- | --------------------------------------- |
| macOS Apple Silicon | `nsyte-macos-arm64-X.Y.Z-rust`          |
| macOS Intel         | `nsyte-macos-x64-X.Y.Z-rust`            |
| Linux x86-64        | `nsyte-linux-X.Y.Z-rust`                |
| Windows x64         | `nsyte-windows-X.Y.Z-rust.exe`          |

The following commands assume the directory contains just one downloaded binary. Stop if the digest
differs from the checksum for that filename.

::: code-group

```bash [macOS / Linux]
shasum -a 256 nsyte-*-rust
cat SHA256SUMS
# After checking the digest
mv nsyte-*-rust nsyte-next
chmod +x ./nsyte-next
./nsyte-next --version
./nsyte-next --help
```

```powershell [Windows PowerShell]
Get-FileHash .\nsyte-windows-*-rust.exe -Algorithm SHA256
Get-Content .\SHA256SUMS
# After checking the digest
Get-Item .\nsyte-windows-*-rust.exe | Rename-Item -NewName nsyte-next.exe
.\nsyte-next.exe --version
.\nsyte-next.exe --help
```

:::

A downloaded preview prints `nsyte X.Y.Z-rust`. Examples in these docs use `nsyte` for brevity.
Substitute `./nsyte-next` or `.\nsyte-next.exe` when running them. The program needs neither Deno
nor Cargo at runtime.

The GitHub prerelease also offers compressed files. Linux and Windows use UPX when the packed
executable passes its startup check. macOS always uses the standard executable.

## Try a local project

Use a test directory and test credentials. Stable and Next read the same `.nsite/config.json` and
can access the same [stored connections](./guides/security-platforms.md). A separate executable does
not isolate credentials. For an isolated credential store, use a separate OS account.

```bash
mkdir -p example-site
echo '<h1>Hello from Next</h1>' > example-site/index.html
./nsyte-next scan ./example-site
./nsyte-next serve --dir ./example-site
```

Open `http://localhost:8080` and press Ctrl+C to stop the server. See
[Local development](./guides/local-setup.md) for deployment previews. To report a difference,
[open an issue](https://github.com/sandwichfarm/nsyte/issues/new) with your OS, the output of
`--version` for both channels and a minimal example. Remove secrets and private URLs.

## Update or return to Stable

Download the new preview into an empty directory and verify it again. The standard installer,
package managers and JSR track Stable. To stop testing, delete the preview executable and run
`nsyte --version`. Leave your configuration and credential store in place.

If you replaced the Stable binary, restore it using your original installation method. For an
installation managed by the shell script, force a reinstall even if the numeric versions match.

```bash
curl -fsSL https://nsyte.run/get/install.sh | bash -s -- --force
nsyte --version
```

## Building from source

Install Git, [stable Rust with Cargo](https://rustup.rs/) and a C compiler and linker. Checkout
builds use the base version. The release workflow adds the `-rust` suffix in its build directory.

```bash
git clone --branch rust https://github.com/sandwichfarm/nsyte.git nsyte-next-src
cd nsyte-next-src
cargo build --locked --release
./target/release/nsyte --version
```

The Windows executable is `target\release\nsyte.exe`. To run the branch using Nix flakes, use
`nix run github:sandwichfarm/nsyte/rust -- --help`.

## Verification and troubleshooting

- Check `which -a nsyte` on Linux or macOS and `where.exe nsyte` on Windows to find Stable.
- Check that the selected architecture matches your machine and the file is executable.
- Read [security troubleshooting](./guides/security-troubleshooting.md) for credential and keychain
  issues.

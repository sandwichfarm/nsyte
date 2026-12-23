---
title: Installation Guide
description: How to install nsyte on different platforms
---

# Installation Guide

For a standalone `nsyte` command, use the install script, a package manager, a
[release binary](#pre-built-binaries) or [build with Cargo](#building-from-source). These paths use
the native Rust CLI. They do not require Deno at runtime.

The [JSR package](#using-deno) runs the TypeScript CLI under Deno 2.x. Both use `.nsite/config.json`
in your project and the same command name. If switching installations, check which `nsyte` your
shell finds before deploying.

## Quick Install (Recommended)

The easiest way to install nsyte is using the install script. It downloads the appropriate
pre-compiled binary from the GitHub releases page for your platform and architecture.

::: code-group

```bash [curl]
curl -fsSL https://nsyte.run/get/install.sh | bash
```

```bash [wget]
wget -qO- https://nsyte.run/get/install.sh | bash
```

:::

The script will:

- Detect your operating system (macOS, Linux, Windows) and CPU architecture
- Download the matching pre-compiled binary from the latest GitHub release
- Place the binary in a directory on your PATH (`/usr/local/bin` on Linux/macOS by default)
- Verify the binary runs

The script does not use Homebrew, apt, dnf, pacman, AUR helpers, Scoop, or Chocolatey. It always
uses the direct binary download path. Package-manager installs are available separately where noted
below.

## Package Managers

### Homebrew

```bash
brew tap sandwichfarm/nsyte https://github.com/sandwichfarm/homebrew-nsyte
brew install nsyte
```

### Scoop

```powershell
scoop bucket add nsyte https://github.com/sandwichfarm/scoop-nsyte
scoop install nsyte
```

### AUR

Choose one package. `nsyte` builds from source with Cargo and `nsyte-bin` installs the release
binary.

```bash
yay -S nsyte
# or
yay -S nsyte-bin
```

`nsite-git` is prepared for AUR but is not public until the first authenticated AUR push is
completed.

### Nix

With flakes enabled, run the CLI directly or install it in your profile.

```bash
nix run github:sandwichfarm/nsyte -- --help
nix profile install github:sandwichfarm/nsyte#nsyte
```

To build from a local checkout, run `nix build .#nsyte` and use `./result/bin/nsyte`.

## AI Agent Skill

If you use an AI coding agent (Claude Code, Codex, Cursor, OpenCode, Copilot, Gemini CLI, …),
install the nsyte [Agent Skill](https://skills.sh/sandwichfarm/nsyte) so the agent knows how to set
up, deploy, inspect, and troubleshoot nsites:

```bash
npx skills add sandwichfarm/nsyte
```

See the [Agent Skills guide](guides/agent-skills.md) for options and manual installation.

## Universal Installation

### Using Deno

Install [Deno 2.x](https://deno.com/) and use this command to install or update the TypeScript CLI
from JSR.

```bash
deno install -A -f -g -n nsyte jsr:@nsyte/cli
```

This creates a global command named `nsyte` (`-g -n nsyte`), replaces an existing Deno installation
of that name (`-f`) and grants all Deno permissions (`-A`). Keep Deno installed to run it.

To pin a specific release, append the version to the package name.

```bash
deno install -A -f -g -n nsyte jsr:@nsyte/cli@0.26.0
```

See [JSR releases](https://jsr.io/@nsyte/cli/versions) for the list of published versions.

### Pre-built Binaries

Choose a file for your platform on the [Releases](https://github.com/sandwichfarm/nsyte/releases)
page. The file names also work with the `releases/latest/download/` URL.

| Platform            | Release asset       |
| ------------------- | ------------------- |
| Linux x86-64        | `nsyte-linux`       |
| macOS Intel         | `nsyte-macos-x64`   |
| macOS Apple Silicon | `nsyte-macos-arm64` |
| Windows x86-64      | `nsyte-windows.exe` |

The installer accepts `--compressed` on all platforms. Linux and Windows offer smaller downloads
when the compressed executable passes its startup check. The macOS download names both serve the
standard executable because forcing UPX compression can prevent the CLI from starting.

**Linux/macOS Manual Installation**

1. Run the command for your platform.

::: code-group

```bash [Linux x86-64]
curl -fsSLo nsyte https://github.com/sandwichfarm/nsyte/releases/latest/download/nsyte-linux
```

```bash [macOS Intel]
curl -fsSLo nsyte https://github.com/sandwichfarm/nsyte/releases/latest/download/nsyte-macos-x64
```

```bash [macOS Apple Silicon]
curl -fsSLo nsyte https://github.com/sandwichfarm/nsyte/releases/latest/download/nsyte-macos-arm64
```

:::

2. Make the binary executable:

```bash
chmod +x nsyte
```

3. Move the executable to a directory on your `PATH`. For a system-wide install, use
   `sudo mv nsyte /usr/local/bin/`. To install for your user, run

```bash
mkdir -p ~/.local/bin
mv nsyte ~/.local/bin/
export PATH="$HOME/.local/bin:$PATH"
```

Add the `export` line to your shell profile if needed for future sessions.

4. Verify the installation:

```bash
nsyte --version
```

**Windows Manual Installation**

1. Download `nsyte-windows.exe` from the
   [releases page](https://github.com/sandwichfarm/nsyte/releases)

2. Rename the file:
   - Rename `nsyte-windows.exe` to `nsyte.exe`

3. Choose installation location:
   - **Option A**: System-wide (requires admin)
     - Move to `C:\Program Files\nsyte\`
     - Add `C:\Program Files\nsyte` to system PATH

   - **Option B**: User installation
     - Create folder `%USERPROFILE%\bin`
     - Move `nsyte.exe` to this folder
     - Add `%USERPROFILE%\bin` to user PATH

4. Add to PATH (Windows 10/11):
   - Open Settings → System → About → Advanced system settings
   - Click "Environment Variables"
   - Under "User variables" or "System variables", find "Path"
   - Click "Edit" → "New"
   - Add your chosen installation directory
   - Click "OK" to save

5. Verify installation (open new Command Prompt):

```cmd
nsyte --version
```

## Building from Source

Install Git, [stable Rust with Cargo](https://rustup.rs/) and the platform build tools for a C
compiler and linker. From the repository root, Cargo fetches dependencies pinned in `Cargo.lock` and
builds the native CLI.

```bash
git clone https://github.com/sandwichfarm/nsyte.git
cd nsyte
cargo build --locked --release
```

Run `./target/release/nsyte --version` on Linux or macOS and `.\target\release\nsyte.exe --version`
in Windows PowerShell. To install on your Cargo path, run

```bash
cargo install --locked --path .
nsyte --version
```

On Linux and macOS, you can also copy the binary directly to your existing location, for example
`sudo install -m 755 target/release/nsyte /usr/local/bin/nsyte`.

### Existing Deno build commands

`deno task compile` invokes Cargo and writes `dist/nsyte` (`dist/nsyte.exe` on Windows). On Linux
and macOS, `deno task install` builds the same executable and installs it at `/usr/local/bin/nsyte`.
You need write access to that directory.

The `compile:linux`, `compile:macos` (Intel), `compile:macos:arm64` and `compile:windows` tasks
build specific targets. Each target requires its Rust toolchain, linker and platform SDK. Use
`deno task compile:all` only on a host configured for every target.

See [Local Development Setup](./guides/local-setup.md) for running and testing a checkout.

## Verification and Troubleshooting

### Verify Installation

After installation, verify nsyte is working correctly:

```bash
# Check version
nsyte --version

# View help
nsyte --help
```

### Common Issues and Solutions

**Command not found**

- Ensure the installation directory is in your PATH
- Restart your terminal or reload your shell configuration
- For user installations, check `~/.local/bin` is in PATH

**Permission denied**

- Linux/macOS: Ensure the binary has execute permissions: `chmod +x $(which nsyte)`
- Windows: Run as administrator if installed system-wide

**Version mismatch**

- Multiple installations may exist, check with:
  ```bash
  # Linux/macOS
  which -a nsyte

  # Windows
  where.exe nsyte
  ```
- Put the preferred installation first on `PATH`. Cargo normally installs into `~/.cargo/bin` and
  Deno into `~/.deno/bin`.

**Network issues during installation**

- Check your internet connection
- Try using a different installation method
- For corporate networks, check proxy settings

**Missing dependencies**

- Deno installation requires network access to download the JSR package
- The native CLI runs without Deno or Cargo. On Linux, system keyring integration uses
  `secret-tool`. See [Platform Security](./guides/security-platforms.md) for storage details.

### Getting Help

If you encounter issues:

1. Check the [security troubleshooting guide](./guides/security-troubleshooting.md)
2. Search [existing issues](https://github.com/sandwichfarm/nsyte/issues)
3. Open a [new issue](https://github.com/sandwichfarm/nsyte/issues/new) with:
   - Your operating system and version
   - Installation method used
   - Complete error messages
   - Steps to reproduce

## Next Steps

Now that nsyte is installed, you're ready to start publishing to the decentralized web:

- **[Quick Start Guide](./usage/index.md)** - Initialize and deploy your first site
- **[Configuration Options](./usage/configuration.md)** - Customize nsyte for your needs
- **[Deployment Strategies](./guides/deployment.md)** - Learn best practices for production
  deployments
- **[CI/CD Integration](./guides/ci-cd.md)** - Automate your deployments

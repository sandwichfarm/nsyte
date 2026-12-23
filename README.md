<div align="center">

![nsyte screen demo](./static/nsyte-readme-header.png)

## **Publish static websites on Nostr and Blossom with nsyte. [Learn about nsites](https://nsite.run/#what)**

[![Stable build](https://github.com/sandwichfarm/nsyte/actions/workflows/release.yml/badge.svg)](https://github.com/sandwichfarm/nsyte/actions/workflows/release.yml)
[![Doc Drift Gate](https://github.com/sandwichfarm/nsyte/actions/workflows/doc-drift.yml/badge.svg)](https://github.com/sandwichfarm/nsyte/actions/workflows/doc-drift.yml)
[![Stable docs](https://github.com/sandwichfarm/nsyte/actions/workflows/docs.yml/badge.svg)](https://github.com/sandwichfarm/nsyte/actions/workflows/docs.yml)
[Next workflow runs](https://github.com/sandwichfarm/nsyte/actions?query=branch%3Arust+workflow%3ANext)
[![AI Slop Score](https://img.shields.io/endpoint?url=https%3A%2F%2Fraw.githubusercontent.com%2Fsandwichfarm%2Fnsyte%2Fmain%2F.github%2Fbadges%2Faislop-score.json)](https://github.com/sandwichfarm/nsyte/actions/workflows/aislop-badge.yml)

[![skills.sh](https://skills.sh/b/sandwichfarm/nsyte)](https://skills.sh/sandwichfarm/nsyte)
![Coverage](./static/coverage-badge.svg) ![Line Coverage](./static/coverage-lines-badge.svg)
![Branch Coverage](./static/coverage-branches-badge.svg)

![mirrors:](https://img.shields.io/badge/mirrors:-red?labelColor=red)
[![mirror 1](https://img.shields.io/badge/mirror-1-red?labelColor=black)](http://npub1nsyte9neefm3jle7dg5gw6mhchxyk75a6f5dng70l4l3a2mx0nashqv2jk.nsite.lol/)
[![mirror 2](https://img.shields.io/badge/mirror-2-red?labelColor=black)](http://npub1nsyte9neefm3jle7dg5gw6mhchxyk75a6f5dng70l4l3a2mx0nashqv2jk.nwb.tf/)
[![mirror 3](https://img.shields.io/badge/mirror-3-red?labelColor=black)](http://npub1nsyte9neefm3jle7dg5gw6mhchxyk75a6f5dng70l4l3a2mx0nashqv2jk.nsite.cloud/)
[![mirror 4](https://img.shields.io/badge/mirror-4-red?labelColor=black)](http://npub1nsyte9neefm3jle7dg5gw6mhchxyk75a6f5dng70l4l3a2mx0nashqv2jk.nsite.run/)

<!-- [![mirror 5](https://img.shields.io/badge/mirror-5-red?labelColor=black)](http://npub1nsyte9neefm3jle7dg5gw6mhchxyk75a6f5dng70l4l3a2mx0nashqv2jk.shakespear.to/) -->

![gateways:](https://img.shields.io/badge/gateways:-violet?labelColor=violet)
[![nsite.lol](https://img.shields.io/badge/😂-nsite.lol-violet?labelColor=black)](https://nsite.lol)
[![nwb.tf](https://img.shields.io/badge/😾-nwb.tf-violet?labelColor=black)](https://nwb.tf)
[![nsite.run](https://img.shields.io/badge/🌐-nsite.run-violet?labelColor=black)](https://nsite.run)

![frenz:](https://img.shields.io/badge/frenz:-purple?labelColor=purple)
[![nostr](https://img.shields.io/badge/☠️_sov-eng-purple?labelColor=black)](https://sovereignengineering.io)
[![nostr](https://img.shields.io/badge/🦩-nostr-purple?labelColor=black)](https://nostr.com)

</div>

## Release channels

**Stable** is the recommended CLI. The installer, package managers and
[documentation](https://nsyte.run/docs/) follow `main`.

**[Next](https://nsyte.run/next/)** is our Rust rewrite in progress on the
[`rust` branch](https://github.com/sandwichfarm/nsyte/tree/rust). Try a `-rust` prerelease in a test
project and [report differences](https://github.com/sandwichfarm/nsyte/issues/new) with your OS and
`nsyte --version`. Read the [Next docs](https://nsyte.run/next/docs/) before testing. Both channels
use the same nsite protocols.

## Key Features

- 🚀 **Fast & Efficient** - Concurrent uploads with smart diffing
- 🔍 **Discoverable** - Publish valid profile, relay list, and server lists so your nsite is
  discoverable.
- 🔐 **Secure Authentication** - Support for NIP-46 bunkers and private keys
- 🛡️ **Secure Key Storage** - Platform-specific secure storage for sensitive data
- 🤖 **CI/CD Ready** - Revocable key support and non-interactive command line for CI.

### Additional Features

- 🎯 **NIP-89 App Handler** - Announce which event kinds your nsite can handle

> nsyte is a fork of [nsite-cli](https://github.com/flox1an/nsite-cli) by florian
> [github](https://github.com/flox1an)
> [npub](https://njump.me/npub1klr0dy2ul2dx9llk58czvpx73rprcmrvd5dc7ck8esg8f8es06qs427gxc). nsyte
> was rewritten in TypeScript for Deno. Development of the native Rust preview continues on `rust`.

## Quick Start

```bash
# Install Stable
curl -fsSL https://nsyte.run/get/install.sh | bash

# Run these from your site project after building it into ./dist
nsyte init

# Preview the manifest, then deploy
nsyte deploy ./dist --dry-run
nsyte deploy ./dist
```

## Table of Contents

- [Installation](#installation)
- [AI Agent Skill](#ai-agent-skill)
- [Core Commands](#core-commands)
- [Authentication Methods](#authentication-methods)
- [Security](#security)
- [CI/CD Integration](#cicd-integration)
- [Configuration](#configuration)
- [Advanced Usage](#advanced-usage)
- [Development](#development)

## Installation

Use the [Stable installation guide](https://nsyte.run/docs/installation/) for the regular
executable, package managers and JSR. The installer above selects Stable and keeps the existing
`nsyte` command and install path.

### Try Next alongside Stable

Choose your platform on the [Next download page](https://nsyte.run/next/). Check the digest in
`SHA256SUMS`, then follow the [Next installation guide](https://nsyte.run/next/docs/installation/)
to run the file as `nsyte-next` or `nsyte-next.exe`. Its version ends in `-rust`. Both channels use
`.nsite/config.json` and can access the same credential store. Start with a test project and test
credentials. Keep Stable for production.

### Build Next from source

Install [Rust and Cargo](https://rustup.rs/) and your platform's build tools.

```bash
git clone --branch rust https://github.com/sandwichfarm/nsyte.git nsyte-next-src
cd nsyte-next-src
cargo build --locked --release
./target/release/nsyte --version
```

On Windows the executable is `target\release\nsyte.exe`. Local checkouts use the base version. The
release workflow adds `-rust` to the distributed preview.

### Using Deno

The [JSR package](https://jsr.io/@nsyte/cli) runs the Stable TypeScript CLI and requires Deno 2.x.

```bash
deno install -A -f -g -n nsyte jsr:@nsyte/cli
```

## AI Agent Skill

nsyte ships an [Agent Skill](https://skills.sh/sandwichfarm/nsyte) that teaches AI coding agents
(Claude Code, Codex, Cursor, OpenCode, Copilot, Gemini CLI, and others) how to install, configure,
deploy, inspect, and troubleshoot nsites correctly. Install it with the
[skills CLI](https://skills.sh):

```bash
npx skills add sandwichfarm/nsyte
```

Add `-g` to install for your user instead of the current project, or `-a claude-code` (etc.) to
target specific agents. The skill source lives in [`skills/nsyte`](skills/nsyte/SKILL.md); see
[`skills/README.md`](skills/README.md) for manual installation and how the skill is kept in sync
with the CLI.

## Core Commands

| Command                    | Description                                                           |
| -------------------------- | --------------------------------------------------------------------- |
| `nsyte`                    | Show help                                                             |
| `nsyte init`               | Initialize configuration                                              |
| `nsyte config`             | Interactive configuration editor                                      |
| `nsyte deploy <dir>`       | Deploy a directory                                                    |
| `nsyte announce`           | Publish app handler events                                            |
| `nsyte list [path]`        | Show the current manifest and file tree                               |
| `nsyte sites`              | List all published sites for a pubkey                                 |
| `nsyte status [path]`      | Show manifest history, relay coverage, and Blossom server coverage    |
| `nsyte get <remote-path>`  | Download one file from a site                                         |
| `nsyte put <local> <path>` | Upload one file and update an existing manifest                       |
| `nsyte browse`             | Interactive TUI browser for files                                     |
| `nsyte download -o <dir>`  | Download a site to a directory                                        |
| `nsyte snapshot`           | Create an immutable snapshot event for the current root or named site |
| `nsyte run`                | Run resolver server for nsites                                        |
| `nsyte serve`              | Serve local nsite files from the current directory                    |
| `nsyte debug <npub>`       | Debug an nsite by checking relays and servers                         |
| `nsyte validate`           | Validate configuration file                                           |
| `nsyte scan`               | Scan a directory for secrets before deploying                         |
| `nsyte delete`             | Selectively remove published files                                    |
| `nsyte undeploy`           | Completely remove a deployed site                                     |
| `nsyte ci`                 | Generate CI/CD credentials (nbunksec)                                 |
| `nsyte bunker <action>`    | Manage NIP-46 bunkers                                                 |

### Deploying Files

```bash
# Basic deploy
nsyte deploy ./dist

# With options
nsyte deploy ./dist --force --concurrency 8 --verbose

# Sync missing blobs across all servers
nsyte deploy ./dist --sync

# With metadata publishing
nsyte deploy ./dist --publish-profile --publish-relay-list --publish-server-list

# With NIP-89 app handler
nsyte deploy ./dist --publish-app-handler --handler-kinds "1,30023"
```

### Inspecting a Site

Use `list` when you want the current file tree. Use `status` when you want propagation and storage
details.

```bash
# Show the current manifest and file tree
nsyte list

# List only one subtree
nsyte list blog/

# Show relay coverage, manifest history, and Blossom server summaries
nsyte status

# Show the full per-file view
nsyte status --full

# Inspect a named site
nsyte status --name blog
```

### Getting and Putting Single Files

Use `get` to download a single file from a published site, and `put` to upload one file and write a
new manifest.

```bash
# Print a remote file to stdout
nsyte get /index.html

# Save a remote file locally
nsyte get /assets/app.js --output ./app.js

# Download from a named site
nsyte get /feed.json --name blog

# Upload one file to an existing site
nsyte put ./dist/index.html /

# Upload one file to a nested path
nsyte put ./dist/app.js /assets/app.js

# Update a named site
nsyte put ./dist/feed.json /feed.json --name blog
```

### Deleting Files

The `delete` command removes published files from relays and optionally from Blossom servers:

```bash
# Delete root site (interactive confirmation)
nsyte delete

# Delete a named site
nsyte delete -d blog

# Delete site and its blobs from Blossom servers
nsyte delete --include-blobs

# Non-interactive delete (skip confirmation)
nsyte delete --yes
```

> **Note**: `purge` still works as an alias but is deprecated. Please use `delete` instead.

#### Delete Options

- `--include-blobs`: Also delete blobs from Blossom servers
- `--name <name>`: Site identifier for named sites
- `--yes`: Skip confirmation prompts
- `--relays <relays>`: Override relays to use (comma-separated)
- `--servers <servers>`: Override Blossom servers to use (comma-separated)

**Note**: The delete command creates NIP-09 delete events. Some relays may not honor delete
requests, and it may take time for deletions to propagate.

### Debugging nsites

The `debug` command helps diagnose issues with nsite setup by checking various components:

```bash
# Debug current project's nsite
nsyte debug

# Debug a specific npub
nsyte debug npub1abc123...

# Debug with custom relays
nsyte debug --relays wss://relay1.com,wss://relay2.com

# Verbose output with detailed information
nsyte debug --verbose
```

The debug command checks:

- **Profile (kind 0)**: Verifies user profile exists on relays
- **Relay list (kind 10002)**: Finds user's preferred relays
- **Blossom server list (kind 10063)**: Discovers blob storage servers and tests availability
- **site manifest events (kinds 15128, 35128)**: Checks for uploaded files via site manifest events
- **App handler events (kinds 31989, 31990)**: Looks for app announcements
- **Blob integrity**: Downloads random files to verify hash correctness

### Local Development

```bash
# Serve local files for development
nsyte serve

# Run resolver server for nsites
nsyte run
```

The `serve` command previews local files. The `run` command starts a resolver server that can serve
nsites locally (e.g., `npub123.localhost` for root sites, `{base36pubkey}{dtag}.localhost` for named
sites).

## Authentication Methods

nsyte supports three ways to authenticate:

### 1. Generated Private Key

Create and use a new nostr key pair.

### 2. Existing Private Key

Use your own nostr private key.

### 3. nostr Bunker (NIP-46)

Recommended for maximum security - keep keys on a separate device.

```bash
# Connect to bunker...

# interactively
nsyte bunker connect

# non-interactively
nsyte bunker connect 'bunker://pubkey?relay=wss://relay.example&secret=xxx'
# or
nsyte bunker connect --pubkey <pubkey> --relay <relay> --secret <secret>

# List bunkers
nsyte bunker list

# Rebuild the bunker index using the current project's bunkerPubkey
nsyte bunker migrate
```

#### Bunker Migration (macOS)

On macOS, nsyte uses a two-tier storage system for bunkers:

- **Keychain**: Stores actual credentials securely
- **Index**: Tracks which bunkers are available (for listing)

If you see warnings about rebuilding the keychain index, run:

```bash
# Automatically discover and migrate all bunkers
nsyte bunker migrate

# Migrate specific bunkers if auto-discovery fails
nsyte bunker migrate <pubkey1> <pubkey2>
```

## Security

Keep private keys out of `.nsite/config.json`. A configured bunker uses a public key reference
(`bunkerPubkey`) in the project file. For local key signing, use `--prompt-sec`.

**Bunker credentials**

The native CLI stores saved NIP-46 connections in the macOS Keychain, Windows Credential Manager or
Linux Secret Service. On Linux, desktop integration needs a running keyring, a D-Bus session and
`secret-tool`. When the system keychain is unavailable, nsyte can use an encrypted `secrets.enc`
file. The file also holds the index for keychain-backed connections.

| Platform | Credential directory                          |
| -------- | --------------------------------------------- |
| Linux    | `$XDG_CONFIG_HOME/nsite` or `~/.config/nsite` |
| macOS    | `~/Library/Application Support/nsyte`         |
| Windows  | `%APPDATA%\nsite`                             |

If nsyte finds a legacy `secrets.json`, it tries to migrate the entries. The native CLI retains that
file when migration is incomplete and never creates new plaintext credentials there. Keep the
directory private and check `nsyte bunker list` after switching installations.

See [platform storage](docs/guides/security-platforms.md) and
[credential troubleshooting](docs/guides/security-troubleshooting.md) for details.

## CI/CD Integration

Generate secure credentials for CI/CD environments:

```bash
# Generate CI/CD credentials (interactive)
nsyte ci

# This will:
# 1. Guide you through bunker connection
# 2. Generate an nbunksec string for CI/CD use
# 3. Display the nbunksec (shown only once!)

# Add the nbunksec to your CI/CD secrets (e.g., NBUNK_SECRET)
# Then use in your pipeline:
nsyte deploy ./dist --non-interactive --sec "$NBUNK_SECRET"
```

**Security Best Practices:**

- Generate dedicated nbunksec for CI/CD (don't reuse personal credentials)
- Rotate nbunksec periodically
- Restrict bunker permissions to only required event kinds
- Store nbunksec securely in your CI/CD platform's secret manager

### GitHub Actions Example

This production example uses the Stable Linux binary on an x86-64 runner and the relays and servers
from `.nsite/config.json`. Replace the build comment with the steps for your site.

```yaml
on:
  push:
    branches: [main]

jobs:
  deploy:
    runs-on: ubuntu-latest
    steps:
      - uses: actions/checkout@v7
      # Build the site into ./dist here.
      - name: Install nsyte
        run: |
          curl -fsSLo "$RUNNER_TEMP/nsyte" https://github.com/sandwichfarm/nsyte/releases/latest/download/nsyte-linux
          chmod +x "$RUNNER_TEMP/nsyte"
          echo "$RUNNER_TEMP" >> "$GITHUB_PATH"
      - name: Deploy
        env:
          NBUNK_SECRET: ${{ secrets.NBUNK_SECRET }}
        run: nsyte deploy ./dist --non-interactive --sec "$NBUNK_SECRET"
```

## Configuration

Configuration is stored in `.nsite/config.json`. A complete
[JSON Schema](src/schemas/config.schema.json) is available for validation and editor support.
Replace the sample relays and servers with your own endpoints. Use `nsyte bunker use` to link a
saved signing connection.

```json
{
  "$schema": "https://nsyte.run/schemas/config.schema.json",
  "fallback": "/index.html",
  "publishProfile": false,
  "publishServerList": true,
  "publishRelayList": true,
  "publishAppHandler": true,
  "relays": ["wss://relay1", "wss://relay2"],
  "servers": ["https://server1", "https://server2"],
  "profile": { "name": "My Site", "about": "Description" },
  "appHandler": {
    "id": "my-viewer",
    "kinds": [1, 30023],
    "name": "My Event Viewer",
    "description": "Views notes and articles"
  }
}
```

### Configuration Validation

Validate your configuration file:

```bash
# Validate the current project config
nsyte validate

# Validate a specific config file
nsyte validate --file path/to/config.json

# Show schema location
nsyte validate --schema
```

### Ignoring Files (`.nsyte-ignore`)

Similar to `.gitignore`, you can create a `.nsyte-ignore` file in the root of your project (the
directory where you run the `nsyte` command) to specify files and directories that should be
excluded from uploads.

- Create a file named `.nsyte-ignore`.
- Add patterns using standard [glob syntax](https://en.wikipedia.org/wiki/Glob_(programming)), one
  pattern per line.
- Lines starting with `#` are treated as comments.
- Directories should usually end with a `/`.
- The patterns are matched against paths relative to the directory where `nsyte` is executed.

**Default Ignore Patterns:**

By default, `nsyte` ignores the following patterns:

```
.git/**
.DS_Store
node_modules/**
.nsyte-ignore
.nsite/config.json
.vscode/**
```

**Example `.nsyte-ignore`:**

```
# Ignore build artifacts
dist/
*.log

# Ignore specific config files
secrets.json
```

### NIP-89 App Handler

nsyte supports [NIP-89](https://github.com/nostr-protocol/nips/blob/master/89.md) app handler
announcements, allowing your nsite to be discovered as a viewer for specific Nostr event types.

**Configuration:**

- `publishAppHandler`: Enable app handler announcements
- `appHandler.id` identifies the handler and is required when publishing one for a root site
- `appHandler.kinds`: Array of event kind numbers this nsite can display
- `appHandler.name`: Optional display name for your handler
- `appHandler.description`: Optional description
- `appHandler.platforms`: Platform-specific handler configurations (web, android, ios, etc.)

**Command Line:**

```bash
# Publish app handler for specific event kinds
nsyte deploy ./dist --publish-app-handler --handler-kinds "1,30023,30311"
```

When enabled, other Nostr clients can suggest your nsite when users encounter the specified event
types.

## Advanced Usage

### Bunker Command Options

```bash
# Connect to a bunker (interactive)
nsyte bunker connect

# Connect with bunker URL
nsyte bunker connect 'bunker://pubkey?relay=wss://relay.example&secret=xxx'

# Connect with individual parameters
nsyte bunker connect --pubkey <pubkey> --relay <relay> --secret <secret>

# List all stored bunkers
nsyte bunker list

# Import an nbunksec string
nsyte bunker import

# Export bunker as nbunksec
nsyte bunker export <pubkey>

# Configure project to use specific bunker
nsyte bunker use <pubkey>

# Remove a bunker
nsyte bunker remove <pubkey>

# Rebuild the bunker index using the current project's bunkerPubkey
nsyte bunker migrate
```

### Deploy Command Options

```
--force            Force re-upload all files, bypassing server preflight checks
--sync             Check all servers and upload missing blobs
--verbose          Show detailed progress
--concurrency <n>  Number of parallel uploads (default: 4)
--fallback <file>  HTML file to use as 404.html
--sec <string>     Secret for authentication (nsec, nbunksec, bunker URL, or hex)
```

### Deep Linking in SPAs

For client-side routing (React, Vue, etc.):

```bash
nsyte deploy ./dist --fallback=/index.html
```

## Troubleshooting

### Linux Credential Storage Issues

If credentials aren't persisting on Linux:

1. **Check keystore availability**
   ```bash
   nsyte bunker list
   command -v secret-tool
   ```
   From a source checkout with Deno 2.x, `deno run -A scripts/debug-linux-keystore.ts` also tests
   storing, retrieving and deleting a test credential.

2. **Install libsecret** (recommended):
   ```bash
   # Ubuntu/Debian
   sudo apt-get install libsecret-tools gnome-keyring

   # Fedora
   sudo dnf install libsecret gnome-keyring

   # Arch
   sudo pacman -S libsecret gnome-keyring
   ```

3. **Using encrypted file storage**:
   - If libsecret isn't available, nsyte automatically uses encrypted files
   - Check `~/.config/nsite/secrets.enc` exists after storing credentials
   - Ensure consistent hostname and username (used for encryption key)

4. **Force encrypted storage** (for testing):
   ```bash
   # Using environment variable
   export NSYTE_FORCE_ENCRYPTED_STORAGE=true
   nsyte bunker connect

   # Or using CLI argument
   nsyte bunker connect --force-encrypted-storage
   ```

### Common Issues

- **"Bunker connection lost"**: Check relay connectivity and bunker availability
- **"Failed to store credential"**: Ensure keyring service is running or encrypted storage is
  writable
- **"No such interface" (Linux)**: Start GNOME Keyring or KDE Wallet service
- **Credentials lost after reboot**: Check if system attributes (hostname, username) changed

## Development

Target `main` for Stable changes. Target `rust` for Next-specific fixes, tests and documentation.
See [Contributing](CONTRIBUTING.md) for branch sync and verification.

### Native CLI

Use stable Rust (edition 2024) with your platform's C toolchain and linker. Cargo reads the pinned
dependencies in `Cargo.lock`, including `rustic-applesauce` for Nostr relay connections.

```bash
cargo run --locked -- --help
cargo test --locked
cargo fmt --check
cargo clippy --locked --all-targets
```

### Deno and documentation

Deno 2.x runs the TypeScript CLI in `src/`, the compatibility tests and the repository's task
shortcuts. The VitePress site build uses Node.js and pnpm with `docs/pnpm-lock.yaml`.

```bash
deno task dev:deno --help
deno task test:deno
deno task check-doc-drift
deno task docs:dev
deno task docs:build
deno task site:build
```

See [Contributing](CONTRIBUTING.md) for testing both implementations and
[Release Process](RELEASE.md) for versioning and packaging.

## Resources

- [nsite.run](https://nsite.run)
- [awesome-nsite](https://github.com/nostrver-se/awesome-nsite)

## License

[MIT License](LICENSE)

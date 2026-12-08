# AGENTS.md

## Project Overview

**nsyte** is a CLI tool for managing and browsing Nostr-based websites (nsites). It deploys static
sites to the Nostr network and Blossom blob storage servers for decentralized, censorship-resistant
hosting.

**Tech Stack**: TypeScript/Deno, Nostr protocol, Blossom storage, Cliffy CLI framework, Applesauce
Nostr libraries

## Build/Test/Lint Commands

### Running Tests

```bash
deno test                                    # Run all tests
deno test --allow-all --no-check             # Run with full permissions (standard)
deno task test                               # Run all tests (uses task config)
deno task test:unit                          # Run only unit tests
deno task test:integration                   # Run only integration tests

# Run a single test file
deno test --allow-all --no-check tests/unit/logger_test.ts

# Run tests matching a pattern
deno test --allow-all --no-check tests/unit/*_test.ts

# Run with coverage
deno task coverage
deno task coverage:report                    # Generate coverage badge
```

### Building

```bash
deno task compile                            # Compile for current platform
deno task compile:all                        # Compile for all platforms
deno task compile:linux                      # Compile for Linux
deno task compile:macos                      # Compile for macOS
deno task compile:windows                    # Compile for Windows
```

### Linting & Formatting

```bash
deno fmt                                     # Format all files
deno fmt --check                             # Check formatting without changes
deno lint                                    # Lint all TypeScript files
deno lint --rules                            # List available lint rules
```

### Running Locally

```bash
deno task dev                                # Run with standard permissions
deno run --allow-all src/cli.ts [command]    # Run with full control
```

## Code Style Guidelines

### Formatting

Use `deno fmt` for all formatting. Run `deno fmt` before committing.

- **Files**: kebab-case (`config-validator.ts`, `browse-loader.ts`)
- **Functions**: camelCase (`createLogger`, `getUserOutboxes`)
- **Types/Interfaces**: PascalCase (`ProjectConfig`, `FileEntry`)
- **Constants**: UPPER_SNAKE_CASE for true constants (`NSYTE_BROADCAST_RELAYS`)
- **Private module vars**: camelCase with descriptive names

### Error Handling

- **Network operations**: Use try/catch blocks
- **User-facing errors**: Provide clear, actionable messages
- **Error utilities**: Use `getErrorMessage()` from `error-utils.ts` for unknown errors
- **Logging**: Log debug info when `LOG_LEVEL=debug`

```typescript
try {
  await uploadFile(file);
} catch (error) {
  const message = getErrorMessage(error);
  log.error(`Upload failed: ${message}`);
  throw new Error(`Failed to upload ${file.path}: ${message}`);
}
```

### Async/Await

- Use async/await for all asynchronous operations (no raw promises/callbacks)
- Yield to event loop during long operations: `await new Promise((r) => setTimeout(r, 0))`
- Don't block the event loop in UI code

### Logging

- Create logger per module: `const log = createLogger("module-name");`
- Use appropriate levels: `log.debug()`, `log.info()`, `log.warn()`, `log.error()`
- Debug logs only appear when `LOG_LEVEL=debug`
- In progress mode, use `setProgressMode(true)` and `flushQueuedLogs()`

### Documentation

- **JSDoc comments** for exported functions and complex logic
- Mark deprecated functions with `@deprecated`
- Command reference pages live in `docs/usage/commands/<command>.md`; the agent skill lives in
  `skills/nsyte/SKILL.md` (installable via `npx skills add sandwichfarm/nsyte`)
- `deno task check-doc-drift` gates source ↔ docs ↔ skill alignment (commands, flags, env vars,
  bundled config schema). Run it after changing anything in `src/commands/`, `src/schemas/`,
  `docs/usage/commands/`, or `skills/`

## Architecture Patterns

### Project Structure

```
src/
├── commands/       # CLI command implementations
├── lib/           # Core functionality (nostr, config, auth, files, etc.)
├── ui/            # Terminal UI components (progress, status, formatters)
└── types.ts       # Shared type definitions
tests/
├── unit/          # Unit tests
└── integration/   # Integration tests
docs/usage/commands/   # One reference page per command (checked by the drift gate)
skills/nsyte/          # Agent skill (SKILL.md + references/ + assets/config.schema.json)
```

### Key Patterns

- **Commands**: Export `registerXCommand(program: Command)` function
- **State management**: Module-level state with clear initialization
- **Signer factory**: Use `createSigner()` for authentication abstraction
- **Display manager**: Use `getDisplayManager()` for interactive/non-interactive modes
- **Secrets storage**: Use `SecretsManager` for secure credential storage (keychain on
  macOS/Windows, encrypted files on Linux)

### Security

- **Never log private keys or secrets**
- Use `truncateString()` when displaying pubkeys/hashes
- Store sensitive data in secure storage (SecretsManager)
- Clear sensitive data from memory when done

## Pull Requests & Changesets

Every PR must include a changeset. The `changeset check` workflow fails a PR without one.

```bash
npx @changesets/cli          # choose patch / minor / major, then write the summary
npx @changesets/cli --empty  # CI, docs, tests or refactors that should not be released
```

- Commit the generated `.changeset/*.md` file with the PR.
- The summary goes verbatim into `CHANGELOG.md` and the GitHub release body. Write it for users:
  what changed and why they care, not how it was implemented.
- Bump rules (pre-1.0): `patch` for fixes and small behaviour changes, `minor` for new commands,
  flags or notable features, `major` only for an intentional 1.0 or breaking release.
- Don't edit `version` in `deno.json` or `package.json`, and don't edit `CHANGELOG.md` by hand. The
  Version Packages PR does that.
- To credit a different PR, commit or author than the one that adds the changeset, start the summary
  with `pr: #123`, `commit: abc1234` and `author: @name` lines, one per line.

## Release Procedure

Releases are automated (see `RELEASE.md`):

1. PRs with changesets merge to `main`. `.github/workflows/changesets.yml` opens or updates a
   **Version Packages** PR. That PR bumps `package.json`, syncs `deno.json` and writes
   `CHANGELOG.md`.
2. Merging the Version Packages PR releases. The same workflow sees that the `deno.json` version has
   no tag and calls `release.yml`. That workflow builds the binaries, publishes to JSR, creates the
   tag and the GitHub release (whose body is the `CHANGELOG.md` section), and dispatches
   `publish-packages.yml`.

Don't tag or push releases by hand. `deno.json` stays the version source of truth for the CLI.
`package.json` exists only so changesets can track the version, and `deno.json` sets
`"nodeModulesDir": "none"` so Deno ignores it.

## Publishing & Compatibility

- Ensure `deno publish --dry-run` passes before merging a Version Packages PR
- Support latest Deno 2.x
- Test cross-platform (Linux, macOS, Windows)
- No `deno.land/x` imports (breaks JSR)
- Applesauce core 7.1 supplies `nostr-tools ^2.26.0` for large NIP-44 bunker signing payloads. Keep
  `tests/unit/nip44_large_payload_test.ts` passing when updating dependencies.

# AGENTS.md

## Project Overview

**nsyte** is a CLI tool for managing and browsing Nostr-based websites (nsites). It deploys static
sites to the Nostr network and Blossom blob storage servers for decentralized, censorship-resistant
hosting.

Stable ships from `main`. This branch tracks the Next preview. Base Next work on `rust` and target
`rust` in PRs. Shared changes land on `main` first. See [CONTRIBUTING.md](CONTRIBUTING.md) to sync.
The current production installer and package managers select Stable.

`rust/` contains the native CLI (Rust 2024, Tokio, rustic-applesauce). `src/` contains the
TypeScript CLI published to JSR (Deno, Cliffy, Applesauce). Keep the command names, aliases,
options, exit codes, terminal output, project files and event formats consistent across both. The
native binary must run without a JavaScript runtime.

## Build, test and lint

### Rust CLI

Use stable Rust with Cargo, rustfmt and Clippy. Keep `Cargo.lock` checked in.

```bash
cargo run --locked -- --help
cargo build --locked --release               # target/release/nsyte (.exe on Windows)
cargo test --locked
cargo test --locked --lib manifest::         # one module
cargo test --locked --test parity            # reference help and argument parsing
cargo test --locked --test offline           # reference output and preview files
cargo test --locked --test documentation     # native CLI vs. docs and examples
cargo fmt --check
cargo clippy --locked --all-targets
```

Use temporary project directories, disposable credentials and local test servers for network tests.
The native CLI accepts comma-separated `NSYTE_DISCOVERY_RELAYS`, `NSYTE_BROADCAST_RELAYS` and
`NSYTE_DEFAULT_SERVERS` to override the built-in lists. An empty value disables that list. These
overrides do not replace URLs in a project's configuration or explicit flags.

### Deno tasks and compatibility CLI

Use Deno 2.x for repository tasks, reference tests and JSR. The `dev`, `test` and `compile` tasks
target Rust. Use the `:deno` tasks for the TypeScript implementation.

```bash
deno task dev:deno --help
deno task test:deno
deno task test:unit:deno
deno task test:integration:deno
deno task test:packaging
deno test --allow-all --no-check tests/unit/logger_test.ts
deno task coverage:deno
deno task check-doc-drift
deno fmt --check
deno lint
```

## Code Style Guidelines

### Rust

- Use `cargo fmt`, snake_case modules and functions, and PascalCase types.
- Return errors with context. Preserve CLI exit codes and keep diagnostics out of binary stdout.
- Keep command handlers asynchronous. Reuse shared argument parsing, signing, relay, file and
  terminal helpers.
- Place unit tests alongside the module and process-level tests under `tests/`.

### TypeScript

#### Formatting

Run `deno fmt` on changed TypeScript, JSON and Markdown files before committing.

- **Files**: kebab-case (`config-validator.ts`, `browse-loader.ts`)
- **Functions**: camelCase (`createLogger`, `getUserOutboxes`)
- **Types/Interfaces**: PascalCase (`ProjectConfig`, `FileEntry`)
- **Constants**: UPPER_SNAKE_CASE for true constants (`NSYTE_BROADCAST_RELAYS`)
- **Private module vars**: camelCase with descriptive names

#### Error Handling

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

#### Async/Await

- Use async/await for all asynchronous operations (no raw promises/callbacks)
- Yield to event loop during long operations: `await new Promise((r) => setTimeout(r, 0))`
- Don't block the event loop in UI code

#### Logging

- Create logger per module: `const log = createLogger("module-name");`
- Use appropriate levels: `log.debug()`, `log.info()`, `log.warn()`, `log.error()`
- Debug logs only appear when `LOG_LEVEL=debug`
- In progress mode, use `setProgressMode(true)` and `flushQueuedLogs()`

### Documentation

- Use Rust doc comments or JSDoc for exported functions and complex logic
- Mark deprecated functions with `@deprecated`
- Command reference pages live in `docs/usage/commands/<command>.md`; the agent skill lives in
  `skills/nsyte/SKILL.md` (installable via `npx skills add sandwichfarm/nsyte`)
- Run `deno task check-doc-drift` for command, flag, environment and schema changes. It checks the
  TypeScript reference against the command pages and skills. Run
  `cargo test --locked --test documentation` to check the native CLI against the docs.

## Architecture Patterns

### Project Structure

```
rust/
├── main.rs        # Native binary entry point
├── lib.rs         # Module exports and shared services
├── cli.rs         # Argument parsing and command dispatch
├── cli/           # Command declarations, parser and help output
├── model.rs       # Shared file, config and event types
└── *.rs           # Command implementations and shared services
src/               # TypeScript reference and JSR package
├── commands/       # CLI command implementations
├── lib/           # Core functionality (nostr, config, auth, files, etc.)
├── ui/            # Terminal UI components (progress, status, formatters)
└── types.ts       # Shared type definitions
tests/
├── *.rs           # Native CLI integration tests
├── unit/          # TypeScript unit tests
└── integration/   # TypeScript integration tests
docs/usage/commands/   # One reference page per command (checked by the drift gate)
skills/nsyte/          # Agent skill (SKILL.md + references/ + assets/config.schema.json)
```

### TypeScript Patterns

- Export `registerXCommand()` from each command module.
- **State management**: Module-level state with clear initialization
- **Signer factory**: Use `createSigner()` for authentication abstraction
- **Display manager**: Use `getDisplayManager()` for interactive/non-interactive modes
- Use `SecretsManager` to store credentials through the configured platform backend.

### Security

- **Never log private keys or secrets**
- Use the UI truncation helpers when displaying pubkeys and hashes
- Store sensitive data through the platform storage backend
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
- Stable version bumps belong on `main`. On `rust`, synchronize the base version with
  `deno task version --from-package` after a sync.
- To credit a different PR, commit or author than the one that adds the changeset, start the summary
  with `pr: #123`, `commit: abc1234` and `author: @name` lines, one per line.

## Release Procedure

Follow [RELEASE.md](RELEASE.md). Only `main` runs the Stable release process. The Next workflow runs
on PRs into `rust` and on pushes there. A checked push can publish a single `vX.Y.Z-rust` prerelease
for a matching Stable tag. Keep the suffix out of tracked manifests. Never dispatch JSR, package
manager or main site jobs for a preview.

Next publishes only `/next/` and `/next/docs/`. Keep the preview pages out of search indexes. Run
`deno task site:build` and `node --test scripts/next-site.test.mjs` for site changes. Use
`deno task test:packaging` to exercise the installer, release and deployment offline.

## Publishing & Compatibility

- Ensure `deno publish --dry-run` passes before merging a Version Packages PR
- Support stable Rust and the latest Deno 2.x for the JSR package
- Test cross-platform (Linux, macOS, Windows)
- No `deno.land/x` imports (breaks JSR)
- Applesauce core 7.1 supplies `nostr-tools ^2.26.0` for large NIP-44 bunker signing payloads. Keep
  `tests/unit/nip44_large_payload_test.ts` passing when updating dependencies.

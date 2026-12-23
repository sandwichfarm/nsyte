# Testing in nsyte

## Native CLI

Run these commands from the repository root with stable Rust and Cargo. Unit tests live beside their
implementation in `rust/`. Integration tests use Rust files at the top level of `tests/`.

```bash
cargo test --locked
cargo test --locked --lib
cargo test --locked --lib manifest::
cargo test --locked --test parity
cargo test --locked --test offline
cargo test --locked --test documentation
cargo test --locked --test network
cargo test --locked --test terminal
```

The `parity` and `offline` suites compare the native CLI with fixtures captured from the TypeScript
reference. They run without Deno. Check help, aliases, exit codes, stdout, stderr and preview files
independently when updating fixtures. The `documentation` suite checks the command pages against the
native CLI, loads complete configuration examples and checks installer snippets.

The `network` suite uses local relay and Blossom fixtures. The `terminal` suite drives the
executable through a pseudoterminal. Exercise both terminal and redirected output for interactive
changes.

Run `deno task test:packaging` with Node.js 22, Git, Bash, jq and Deno to test the Stable installer,
version sync, Next prereleases and deployment. The tests use disposable repositories, mock GitHub
and Bunny responses and isolated install directories. Run `deno task site:build` followed by
`node --test scripts/next-site.test.mjs` to verify the generated links, directory aliases,
compressed pages and search indexing directives.

For Rust coverage, install `cargo-llvm-cov` and the `llvm-tools-preview` Rust component. Run
`deno task coverage` to write `test-output/coverage.lcov` and print the summary. Use
`deno task coverage:report` to regenerate the coverage badges as well.

Check every instrumented native line and function after a stable coverage run with
`cargo llvm-cov report --fail-uncovered-lines 0 --fail-uncovered-functions 0`. Stable Rust does not
emit branch counts for this build, so a badge produced from that report shows `N/A` for branches.

CI measures branches with a pinned nightly toolchain. The check fails for missing branch counts or
any uncovered line, function or branch. LLVM reports region coverage separately. To reproduce the CI
check and regenerate all three badges, run

```bash
rustup toolchain install nightly-2026-12-18 --profile minimal --component llvm-tools-preview
RUSTUP_TOOLCHAIN=nightly-2026-12-18 deno task coverage:branches
```

Normal builds and release tests use stable Rust.

Use temporary working directories and test credentials. For local network fixtures, supply explicit
relay and server arguments or a temporary project config. The native CLI also accepts
comma-separated `NSYTE_DISCOVERY_RELAYS`, `NSYTE_BROADCAST_RELAYS` and `NSYTE_DEFAULT_SERVERS`. Set
a list to an empty string to disable those built-in defaults. Explicit URLs from the config, flags
or test data still apply.

## TypeScript reference

On macOS, use `TMPDIR=/private/tmp deno task test:deno`. The reference dry-run tests expect a path
containing `/tmp/`, and file-ignore fixtures compare paths with the physical working directory after
`chdir`. The usual `/var/folders/…` and symlinked `/tmp` can fail these fixtures.

Deno 2.x runs the JSR CLI tests in `tests/unit/` and `tests/integration/`. Name new files
`*_test.ts` and mock external dependencies.

```bash
deno task test:deno
deno task test:unit:deno
deno task test:integration:deno
deno test --allow-all --no-check tests/unit/logger_test.ts
deno task coverage:deno
```

Run `deno task check-doc-drift` when changing command names, flags, environment variables,
configuration schema, documentation or agent skills. This checks the TypeScript declarations against
the docs and skills. Run the native parity suite as well when the CLI changes.

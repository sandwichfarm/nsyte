# Contributing to nsyte

## Choose a branch

| What you are changing                                         | Start from and target                                     | Public documentation                 |
| ------------------------------------------------------------- | --------------------------------------------------------- | ------------------------------------ |
| Stable CLI, shared behavior, production installer or homepage | [`main`](https://github.com/sandwichfarm/nsyte/tree/main) | [Stable](https://nsyte.run/docs/)    |
| Native CLI, Next downloads or preview docs                    | [`rust`](https://github.com/sandwichfarm/nsyte/tree/rust) | [Next](https://nsyte.run/next/docs/) |

Shared fixes land on `main` first. Port them to `rust` in a follow-up PR and link the original
change. The TypeScript source in `src/` is the reference for that comparison. For a difference
specific to the Rust implementation, fix it directly on a topic branch based on `rust`.

## Getting started on Next

Fork the repository on GitHub, then use a topic branch. Replace `YOUR_USERNAME` with your login.

```bash
git clone https://github.com/YOUR_USERNAME/nsyte.git
cd nsyte
git remote add upstream https://github.com/sandwichfarm/nsyte.git
git fetch upstream rust main
git switch -c feature/your-feature-name upstream/rust
```

Install Git, [stable Rust with Cargo](https://rustup.rs/) and your platform's build tools for a C
compiler and linker. Use Deno 2.x for repository tasks and the TypeScript reference. The native
executable runs independently of Deno.

```bash
cargo run --locked -- --help
cargo build --locked --release
cargo test --locked
deno task dev:deno --help
deno task test:deno
```

On macOS, use `TMPDIR=/private/tmp deno task test:deno` for the
[reference fixtures](tests/README.md).

Cargo writes `target/release/nsyte` or `target\release\nsyte.exe` on Windows. Run this file directly
to keep your installed Stable copy in place. The `dev`, `compile` and `test` Deno tasks invoke Cargo
on this branch. Their `:deno` counterparts run the reference CLI or tests.

## Making changes

- Match aliases, flags, help, output streams, exit codes, config files and terminal behavior.
- Add unit tests to the affected Rust module and process-level tests under `tests/`. Use temporary
  directories, test credentials, loopback relays and Blossom servers. Check the same case in Stable.
- Run `cargo fmt --check` and `cargo clippy --locked --all-targets -- -D warnings`. Keep
  `Cargo.lock` current. Use `deno fmt` on changed Markdown and TypeScript and `deno lint` on
  TypeScript.
- Run `cargo test --locked --test parity --test offline --test documentation` for CLI changes. See
  [testing](tests/README.md) for network, terminal and coverage checks.
- Edit `docs/` on the relevant branch. Keep `noindex, nofollow` on all Next pages. Run
  `deno task docs:dev` for live edits. See [documentation setup](docs/README.md).
- Update `skills/nsyte/SKILL.md` when the command surface changes. If you change the schema on
  Stable, also sync `src/schemas/config.schema.json` to `skills/nsyte/assets/config.schema.json`.
  Run `deno task check-doc-drift`.

## Syncing from main

Maintainers use a fresh branch for each sync. The commands below assume `origin` is the canonical
repository. The repository uses squash merges. `.github/next-base` records the main snapshot already
reviewed, including changes whose original commit IDs are absent from `rust`.

```bash
git fetch origin main rust --tags
git switch -c sync/latest-main origin/rust
./scripts/sync-main.sh
git diff --cached --stat
```

The helper stages the net change since the recorded commit, leaving pending Stable changesets on
`main`. It reports changes to `CONTRIBUTING.md` and `RELEASE.md` separately. Review those by hand to
keep the two branches' release instructions distinct. The helper never pushes, tags or merges a PR.
To sync through a specific published tag, pass it as the argument, for example
`./scripts/sync-main.sh v0.29.2`.

1. Review the diff, including the CLI, tests, imports, help and public configuration. Resolve any
   conflicts. Preserve the Next tasks, release boundaries and docs paths. If the patch failed,
   inspect `git diff <old-base> <target>` for any unapplied changes before writing the full target
   SHA printed by the helper to `.github/next-base`.
2. Run `deno task version --from-package` to copy the Stable base version into the manifests and
   Cargo lockfile. Port changed behavior and command pages. Verify reference changes before updating
   parity fixtures. Include a regression test for each difference.
3. Run the checks below. Review the staged changes and add a changeset. Submit the sync to `rust`,
   citing the main commits, outstanding differences and test results. A matching Stable release must
   be public before a new [Next prerelease](RELEASE.md) can be published.

```bash
./scripts/check-next-base.sh
deno task version --check
deno task test:deno
cargo test --locked
deno task check-doc-drift
deno task test:packaging
deno task site:build
node --test scripts/next-site.test.mjs
```

## Mac builds

Pull requests run on GitHub-hosted machines. No contributor needs to register a runner or approve a
deployment. A maintainer can opt into
[owner-approved Apple Silicon builds](RELEASE.md#owner-approved-apple-silicon-builds) for the
release after merge. Keep the public workflows independent of the private runner group.

## Submitting changes

1. Add a changeset. Use `npx @changesets/cli` for user-facing behavior or
   `npx @changesets/cli --empty` for CI, docs, tests or a sync with no new behavior. Commit the
   generated file under `.changeset/`. Only `main` produces a Version Packages PR.
2. Write a concise commit message starting with a verb. Reference related issues where relevant.
3. Push your branch to your fork, for example `git push origin feature/your-feature-name`.
4. Open a PR into `rust` for Next work. Check the base branch, describe the user impact, link
   related issues, attach screenshots for UI changes and report the checks you ran. Address review
   feedback on the same branch.

## Reporting issues

Search [existing issues](https://github.com/sandwichfarm/nsyte/issues) first. Include the channel,
OS, architecture, installation method, `nsyte --version`, steps to reproduce, expected and actual
behavior and the result of the same steps on Stable. Remove credentials, private URLs and sensitive
data from logs and screenshots.

For feature requests, describe the use case and how it fits nsyte. Open an issue or ask in the
relevant pull request. Welcome newcomers, assume good intentions and keep feedback constructive.

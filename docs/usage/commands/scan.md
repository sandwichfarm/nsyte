---
title: scan
description: Scan a directory for secrets before deploying
---

# scan

Scan a local directory for accidentally committed secrets (API keys, tokens, private keys, and
similar credentials) before publishing it. This is the same secrets pre-check that
[`nsyte deploy`](deploy.md) runs by default; running `scan` explicitly is useful in CI or as a
standalone audit. The command exits with status `1` when at least one finding is reported and `0`
when the directory is clean.

## Usage

```bash
nsyte scan [folder] [options]
```

## Arguments

- `[folder]` — Directory to scan. Defaults to the current working directory.

## Options

- `--scan-level <level>` — Scan sensitivity level: `low`, `medium`, or `high` (default: `medium`).
  Unknown values fall back to `medium`.
- `-q, --quiet` — Show the summary only, without the list of findings (default: `false`)
- `-v, --verbose` — List every finding, with all the places each one appears (default: `false`)

## Output

Findings are grouped: the same value found in many files (for example a hash embedded in every page)
is reported once, on a single line, with a file count and the first location. Each line shows a
partially redacted copy of the value (such as `API_KEY=dem…` or `e3b0c4…b855`) so you can tell what
matched without the full secret being printed.

The default report lists up to 10 value groups and always shows high-severity groups, sensitive
filenames, and unreadable files. If only one value group would be hidden, it shows that group too.
When groups are hidden and both input and output are terminals, the report waits for one key. Press
`e` to show the rest or any other key to continue. For automation that allocates a terminal, set
`CI=1` or `NSITE_DISPLAY_MODE=non-interactive` to skip the prompt. Use `--verbose` to list every
group without a prompt.

![Scan results from a test project containing dummy credentials](../../assets/rust/scan.png)

## Examples

Scan the current directory at the default sensitivity:

```bash
nsyte scan
```

Scan a specific build directory at high sensitivity, summary only (CI-friendly):

```bash
nsyte scan dist --scan-level high --quiet
```

List every finding and every file it appears in:

```bash
nsyte scan ./public --verbose
```

## See Also

- [`nsyte deploy`](deploy.md) — Deploy a directory; `scan` runs as a pre-check by default. Pass
  `--skip-secrets-scan` to disable.

Inherits global options. See [global options](_global-options.md).

# @nsyte/cli

## 0.30.0

### Minor Changes

- [#181](https://github.com/sandwichfarm/nsyte/pull/181)
  [`e07ff01`](https://github.com/sandwichfarm/nsyte/commit/e07ff01462adc9799eda0e16da640c9f6b99bad1)
  Thanks [@hzrd149](https://github.com/hzrd149)! - Add `--bunker <pubkey|npub|nip05>` to `deploy`,
  `put`, `create`, `snapshot`, `announce`, `delete`, and `undeploy` to sign with a bunker already
  stored by `nsyte bunker connect` or `import`, without a `bunkerPubkey` in `.nsite/config.json` or
  a secret on the command line (it also works with `deploy --no-config --non-interactive`).
  `nsyte bunker list` now prints each stored bunker's full npub to pass to `--bunker`.

- [#181](https://github.com/sandwichfarm/nsyte/pull/181)
  [`e07ff01`](https://github.com/sandwichfarm/nsyte/commit/e07ff01462adc9799eda0e16da640c9f6b99bad1)
  Thanks [@hzrd149](https://github.com/hzrd149)! - Add `nsyte create` to publish an empty root or
  named site, and let `put` run without `.nsite/config.json` (sign with `--sec` or `--prompt-sec`,
  with new `--relays` and `--servers` options); both now print the public gateway URL. `put` also
  accepts `-d` for the site name, like `create`, `get`, `ls` and `delete`. A new `nsyte-files` agent
  skill covers managing single files on an nsite this way.

- [#181](https://github.com/sandwichfarm/nsyte/pull/181)
  [`e07ff01`](https://github.com/sandwichfarm/nsyte/commit/e07ff01462adc9799eda0e16da640c9f6b99bad1)
  Thanks [@hzrd149](https://github.com/hzrd149)! - `nsyte delete` can now remove specific files from
  a site, for example `nsyte delete /old.html -d notes`, by publishing an updated manifest without
  them instead of deleting the whole site. `delete` also no longer needs `.nsite/config.json`: it
  runs with `--sec` and flags alone, and `--include-blobs` falls back to the manifest's servers.

### Patch Changes

- [#181](https://github.com/sandwichfarm/nsyte/pull/181)
  [`e07ff01`](https://github.com/sandwichfarm/nsyte/commit/e07ff01462adc9799eda0e16da640c9f6b99bad1)
  Thanks [@hzrd149](https://github.com/hzrd149)! - Use the Blossom server root consistently for
  uploads, downloads, checks, and deletions. A trailing slash in the server URL can no longer cause
  a blob deletion to report a missing file while leaving it online.

- [#181](https://github.com/sandwichfarm/nsyte/pull/181)
  [`e07ff01`](https://github.com/sandwichfarm/nsyte/commit/e07ff01462adc9799eda0e16da640c9f6b99bad1)
  Thanks [@hzrd149](https://github.com/hzrd149)! - Commands that look up a pubkey (such as `ls`,
  `status` and `sites`) now fail with a clear error when no `--pubkey`, `--sec` or configured bunker
  is given and no terminal is attached, instead of waiting on an interactive key picker.

## 0.29.2

### Patch Changes

- [#172](https://github.com/sandwichfarm/nsyte/pull/172)
  [`aa2dc8b`](https://github.com/sandwichfarm/nsyte/commit/aa2dc8bbc7085f83198c9dfd4069462533d88fc9)
  Thanks [@hzrd149](https://github.com/hzrd149)! - When a relay cannot return every event at a
  pagination boundary, nsyte now warns about the partial sync and keeps the events it received
  instead of treating the relay as failed.

- [#172](https://github.com/sandwichfarm/nsyte/pull/172)
  [`aa2dc8b`](https://github.com/sandwichfarm/nsyte/commit/aa2dc8bbc7085f83198c9dfd4069462533d88fc9)
  Thanks [@hzrd149](https://github.com/hzrd149)! - Upgrade Applesauce to the latest 7.x releases
  (core 7.1, loaders 7.4, relay 7.2, signers 7.3) and the Noble and Scure crypto libraries to 2.4.
  Applesauce versions are now patch ranges instead of exact pins.

## 0.29.1

### Patch Changes

- [#171](https://github.com/sandwichfarm/nsyte/pull/171)
  [`1971555`](https://github.com/sandwichfarm/nsyte/commit/1971555) Thanks
  [@dskvr](https://github.com/dskvr)! - Make secrets scan findings readable. Identical values are
  now grouped into one row with a file count, each row shows a partly hidden value (`API_KEY=dem…`,
  `e3b0c4…b855`), and findings fit on one line at the terminal width. The default list is capped at
  10 rows (high-severity rows are never hidden); press `e` on a TTY to see the rest, or use `-v` to
  list every location. The summary now explains in plain language which findings look like real
  secrets and which are probably hashes or pubkeys. Exit codes and deploy gating are unchanged.

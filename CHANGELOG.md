# @nsyte/cli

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

# @nsyte/cli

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

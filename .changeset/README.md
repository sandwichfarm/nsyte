# Changesets

Every pull request that changes nsyte needs a changeset: a short markdown file in this folder that
says how the version should change and what users should know about it.

```bash
npx @changesets/cli          # pick patch / minor / major and write a summary
npx @changesets/cli --empty  # for changes that need no release (CI, docs, refactors)
```

The summary becomes the entry in `CHANGELOG.md` and the body of the GitHub release, so write it for
users: what changed and why they would care.

See `RELEASE.md` for how changesets turn into releases.

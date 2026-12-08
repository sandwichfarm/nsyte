---
"@nsyte/cli": patch
---

When a relay cannot return every event at a pagination boundary, nsyte now warns about the partial sync and keeps the events it received instead of treating the relay as failed.

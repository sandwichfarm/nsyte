import { assertEquals } from "@std/assert";
import { extractChangelogSection } from "../../scripts/changelog-section.ts";

const changelog = `# @nsyte/cli

## 0.30.0

### Minor Changes

- abc123: Add a thing

## 0.29.1

### Patch Changes

- def456: Fix a thing

## 0.29.0
`;

Deno.test("extractChangelogSection - returns the body between headings", () => {
  assertEquals(
    extractChangelogSection(changelog, "0.30.0"),
    "### Minor Changes\n\n- abc123: Add a thing",
  );
  assertEquals(
    extractChangelogSection(changelog, "v0.29.1"),
    "### Patch Changes\n\n- def456: Fix a thing",
  );
});

Deno.test("extractChangelogSection - undefined for missing or empty sections", () => {
  assertEquals(extractChangelogSection(changelog, "0.29.0"), undefined);
  assertEquals(extractChangelogSection(changelog, "1.0.0"), undefined);
  assertEquals(extractChangelogSection(changelog, "0.29"), undefined);
});

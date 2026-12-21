import { assert, assertEquals } from "@std/assert";
import { createSiteManifestTemplate, type FilePathMapping } from "../../src/lib/manifest.ts";
import {
  assessManifestSize,
  RELAY_COMMON_MAX_EVENT_BYTES,
  RELAY_COMMON_MAX_EVENT_TAGS,
} from "../../src/lib/manifest-size.ts";

function makeFiles(count: number, pathLength = 20): FilePathMapping[] {
  return Array.from({ length: count }, (_, i) => ({
    path: `/${String(i).padStart(pathLength, "f")}.html`,
    sha256: i.toString(16).padStart(64, "a"),
  }));
}

Deno.test("assessManifestSize", async (t) => {
  await t.step("small site is within relay limits", () => {
    const result = assessManifestSize(createSiteManifestTemplate(makeFiles(10), undefined, {}, 1));
    assertEquals(result.pathCount, 10);
    assertEquals(result.exceedsLimits, false);
    assertEquals(result.reasons, []);
  });

  await t.step("byte count matches the signed event JSON exactly", () => {
    const template = createSiteManifestTemplate(makeFiles(3), "blog", { title: "Ünïcode" }, 1);
    const signed = {
      id: "f".repeat(64),
      pubkey: "e".repeat(64),
      created_at: template.created_at,
      kind: template.kind,
      tags: template.tags,
      content: template.content,
      sig: "d".repeat(128),
    };
    assertEquals(
      assessManifestSize(template).eventBytes,
      new TextEncoder().encode(JSON.stringify(signed)).length,
    );
  });

  await t.step("flags a site whose event exceeds the common byte limit", () => {
    // ~120 bytes per path tag: 700 paths is well under 2000 tags but over 64 KiB
    const result = assessManifestSize(createSiteManifestTemplate(makeFiles(700), undefined, {}, 1));
    assert(result.tagCount < RELAY_COMMON_MAX_EVENT_TAGS);
    assert(result.eventBytes > RELAY_COMMON_MAX_EVENT_BYTES);
    assertEquals(result.exceedsLimits, true);
    assertEquals(result.reasons.length, 1);
    assert(result.reasons[0].includes("KiB"));
  });

  await t.step("flags a site whose tag count exceeds the common tag limit", () => {
    const tags = Array.from({ length: RELAY_COMMON_MAX_EVENT_TAGS + 1 }, () => ["t", "x"]);
    const result = assessManifestSize({ kind: 15128, created_at: 1, content: "", tags });
    assertEquals(result.exceedsLimits, true);
    assert(result.reasons.some((r) => r.includes(`${RELAY_COMMON_MAX_EVENT_TAGS + 1} tags`)));
  });

  await t.step("hashtree manifest of the same site stays within limits", () => {
    const template = createSiteManifestTemplate(makeFiles(5000), undefined, {
      hashtreeRoot: "b".repeat(64),
      omitPaths: true,
    }, 1);
    const result = assessManifestSize(template);
    assertEquals(result.pathCount, 0);
    assertEquals(result.exceedsLimits, false);
  });
});

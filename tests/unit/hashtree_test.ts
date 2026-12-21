import { encodeHex } from "@std/encoding/hex";
import { assertEquals } from "@std/assert";
import { describe, it } from "@std/testing/bdd";
import type { NostrEvent } from "applesauce-core/helpers";
import {
  buildHashtreeDirectoryBlobs,
  encodeHashtreeManifest,
  HASHTREE_DIRECTORY_MEDIA_TYPE,
  HASHTREE_LINK_BLOB,
  HASHTREE_LINK_DIR,
  HASHTREE_LINK_FANOUT,
  HASHTREE_LINK_FILE,
} from "../../src/lib/hashtree.ts";
import {
  createSiteManifestTemplate,
  createSnapshotTemplate,
  getManifestHashtreeRoot,
  getOrComputeManifestAggregateTag,
  NSITE_NAME_SITE_KIND,
} from "../../src/lib/manifest.ts";

async function sha256Hex(bytes: Uint8Array): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", bytes as BufferSource);
  return encodeHex(new Uint8Array(digest));
}

describe("Hashtree NIP-5A manifest encoding", () => {
  it("matches published hashtree-spec test vectors byte-for-byte", async () => {
    const emptyBytes = encodeHashtreeManifest({ l: [], t: HASHTREE_LINK_DIR });
    assertEquals(encodeHex(emptyBytes), "82a16c90a17402");
    assertEquals(
      await sha256Hex(emptyBytes),
      "0218ed9a4fbb0993757f17e5d08d089cb0c6ac851928ba1ba82d337d76c41c0c",
    );

    const singleBytes = encodeHashtreeManifest({
      t: HASHTREE_LINK_DIR,
      l: [{ h: "ab".repeat(32), n: "test.txt", s: 100, t: HASHTREE_LINK_BLOB }],
    });
    assertEquals(
      encodeHex(singleBytes),
      "82a16c9184a168c420ababababababababababababababababababababababababababababababababa16ea8746573742e747874a17364a17400a17402",
    );
    assertEquals(
      await sha256Hex(singleBytes),
      "16121fa792b3afc72ec8bfc1dc85060518b6adba1429973ecc12891165cbe67e",
    );

    const chunkedFileBytes = encodeHashtreeManifest({
      t: HASHTREE_LINK_FILE,
      l: [
        { h: "aa".repeat(32), s: 100, t: HASHTREE_LINK_BLOB },
        { h: "bb".repeat(32), s: 50, t: HASHTREE_LINK_BLOB },
      ],
    });
    assertEquals(
      encodeHex(chunkedFileBytes),
      "82a16c9283a168c420aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa17364a1740083a168c420bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbba17332a17400a17401",
    );
    assertEquals(
      await sha256Hex(chunkedFileBytes),
      "559b726c38295aa0ecbbaef43d438cc86dd63324a0c3e9426dc5f1d0285f483f",
    );

    const fanoutBytes = encodeHashtreeManifest({
      t: HASHTREE_LINK_FANOUT,
      l: [
        {
          h: "11".repeat(32),
          m: { count: 2, first: "a.txt", last: "b.txt" },
          s: 30,
          t: HASHTREE_LINK_DIR,
        },
        {
          h: "22".repeat(32),
          m: { count: 1, first: "c.txt", last: "c.txt" },
          s: 40,
          t: HASHTREE_LINK_DIR,
        },
      ],
    });
    assertEquals(
      encodeHex(fanoutBytes),
      "82a16c9284a168c4201111111111111111111111111111111111111111111111111111111111111111a16d83a5636f756e7402a56669727374a5612e747874a46c617374a5622e747874a1731ea1740284a168c4202222222222222222222222222222222222222222222222222222222222222222a16d83a5636f756e7401a56669727374a5632e747874a46c617374a5632e747874a17328a17402a17403",
    );
    assertEquals(
      await sha256Hex(fanoutBytes),
      "6626ab03b5468f417d888fa25fa22b48f5bcb7dfafb88eef34c638d167afc0a3",
    );
  });

  it("builds deterministic nested trees independent of input order and splits fanout above maxLinks", async () => {
    const fileA = { path: "/docs/guide.html", sha256: "aa".repeat(32), size: 20 };
    const fileB = { path: "/index.html", sha256: "bb".repeat(32), size: 10 };

    const built1 = await buildHashtreeDirectoryBlobs([fileA, fileB]);
    const built2 = await buildHashtreeDirectoryBlobs([fileB, fileA]);
    assertEquals(built1.rootHash, built2.rootHash);
    assertEquals(built1.blobs.length, 2);
    assertEquals(built1.blobs[0].contentType, HASHTREE_DIRECTORY_MEDIA_TYPE);

    const manyFiles = Array.from({ length: 5 }, (_, i) => ({
      path: `/file-${i}.txt`,
      sha256: String(i).repeat(64),
      size: 10 + i,
    }));
    const fanoutBuilt = await buildHashtreeDirectoryBlobs(manyFiles, 2);
    // 3 child dir batches + 1 root fanout (level=3 > maxLinks=2 -> 2 sub-fanout + 1 root)
    assertEquals(fanoutBuilt.blobs.length, 6);
    assertEquals(fanoutBuilt.blobs.some((b) => b.sha256 === fanoutBuilt.rootHash), true);
  });

  it("emits x/hashtree without path tags and preserves it in kind 5128 snapshots", async () => {
    const rootHash = "16121fa792b3afc72ec8bfc1dc85060518b6adba1429973ecc12891165cbe67e";
    const template = createSiteManifestTemplate(
      [{ path: "/test.txt", sha256: "ab".repeat(32), size: 100 }],
      "docs",
      {
        title: "Docs",
        servers: ["https://blossom.example"],
        hashtreeRoot: rootHash,
        omitPaths: true,
      },
      1_727_373_475,
    );

    assertEquals(template.kind, NSITE_NAME_SITE_KIND);
    assertEquals(template.tags.some((t) => t[0] === "path"), false);
    assertEquals(getManifestHashtreeRoot(template), rootHash);

    const sourceEvent: NostrEvent = {
      ...template,
      id: "e".repeat(64),
      pubkey: "f".repeat(64),
      sig: "0".repeat(128),
    };
    assertEquals(await getOrComputeManifestAggregateTag(sourceEvent), [
      "x",
      rootHash,
      "hashtree",
    ]);

    const snapshot = await createSnapshotTemplate(sourceEvent, 1_727_373_500);
    assertEquals(snapshot.kind, 5128);
    assertEquals(snapshot.tags.some((t) => t[0] === "path"), false);
    assertEquals(
      snapshot.tags.filter((t) => t[0] === "x"),
      [["x", rootHash, "hashtree"]],
    );
  });
});

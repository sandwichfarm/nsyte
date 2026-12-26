import { decodeHex, encodeHex } from "@std/encoding/hex";
import { assertEquals, assertRejects } from "@std/assert";
import { describe, it } from "@std/testing/bdd";
import type { NostrEvent } from "applesauce-core/helpers";
import {
  buildHashtreeDirectoryBlobs,
  decryptHashtreeBlob,
  encodeHashtreeManifest,
  encryptHashtreeLeaf,
  HASHTREE_DIRECTORY_MEDIA_TYPE,
  HASHTREE_ENCRYPTED_MEDIA_TYPE,
  HASHTREE_LINK_BLOB,
  HASHTREE_LINK_DIR,
  HASHTREE_LINK_FANOUT,
  HASHTREE_LINK_FILE,
  HASHTREE_MAX_LINKS,
} from "../../src/lib/hashtree.ts";
import {
  createSiteManifestTemplate,
  createSnapshotTemplate,
  getManifestHashtreeRef,
  getManifestHashtreeRoot,
  getOrComputeManifestAggregateTag,
  NSITE_HASHTREE_NAME_SITE_KIND,
  NSITE_HASHTREE_ROOT_SITE_KIND,
  NSITE_HASHTREE_SNAPSHOT_KIND,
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

  it("emits kind 15138/35138 Hashtree manifests with optional key and preserves them in kind 5138 snapshots", async () => {
    const rootHash = "16121fa792b3afc72ec8bfc1dc85060518b6adba1429973ecc12891165cbe67e";
    const rootKey = `01${"ab".repeat(32)}`;
    const template = createSiteManifestTemplate(
      [{ path: "/test.txt", sha256: "ab".repeat(32), size: 100 }],
      "docs",
      {
        title: "Docs",
        servers: ["https://blossom.example"],
        hashtreeRoot: rootHash,
        hashtreeKey: rootKey,
        omitPaths: true,
      },
      1_727_373_475,
    );

    assertEquals(template.kind, NSITE_HASHTREE_NAME_SITE_KIND);
    assertEquals(template.tags.some((t) => t[0] === "path"), false);
    assertEquals(template.tags.filter((t) => t[0] === "x"), [["x", rootHash]]);
    assertEquals(template.tags.filter((t) => t[0] === "key"), [["key", rootKey]]);
    assertEquals(getManifestHashtreeRoot(template), rootHash);
    assertEquals(getManifestHashtreeRef(template), { sha256: rootHash, key: rootKey });

    const rootSiteTemplate = createSiteManifestTemplate(
      [{ path: "/index.html", sha256: "ab".repeat(32), size: 100 }],
      undefined,
      { hashtreeRoot: rootHash, omitPaths: true },
      1_727_373_475,
    );
    assertEquals(rootSiteTemplate.kind, NSITE_HASHTREE_ROOT_SITE_KIND);

    const sourceEvent: NostrEvent = {
      ...template,
      id: "e".repeat(64),
      pubkey: "f".repeat(64),
      sig: "0".repeat(128),
    };
    assertEquals(await getOrComputeManifestAggregateTag(sourceEvent), [
      "x",
      rootHash,
    ]);

    const snapshot = await createSnapshotTemplate(sourceEvent, 1_727_373_500);
    assertEquals(snapshot.kind, NSITE_HASHTREE_SNAPSHOT_KIND);
    assertEquals(snapshot.tags.some((t) => t[0] === "path"), false);
    assertEquals(snapshot.tags.filter((t) => t[0] === "x"), [["x", rootHash]]);
    assertEquals(snapshot.tags.filter((t) => t[0] === "key"), [["key", rootKey]]);
  });

  it("matches published hashtree-spec chk-deflate-v1 and rnd-deflate-v1 vectors and encrypts compressible leaves with suite 03", async () => {
    const helloRepeat = new TextEncoder().encode(
      "hello hello hello hello hello hello hello hello",
    );
    const chkDeflateBytes = decodeHex("979b95402c9eb35316c7a5173276f6d55b2f4b37d8ba7b9857b583");
    const chkDeflateKey = "033b5a6262aa129244644e8ce77744dd42d99838642cb52d5e2c3efe0761db9ab7";
    assertEquals(
      await decryptHashtreeBlob(chkDeflateBytes, chkDeflateKey, {
        expectedSize: helloRepeat.length,
      }),
      helloRepeat,
    );

    const rndDeflateBytes = decodeHex(
      "000102030405060708090a0bf0ccdeb85d379ab8c1a33824d3ba52af95a8aeec6a0ef8a5d1727a",
    );
    const rndDeflateKey = `04${"04".repeat(32)}`;
    assertEquals(
      await decryptHashtreeBlob(rndDeflateBytes, rndDeflateKey, {
        expectedSize: helloRepeat.length,
      }),
      helloRepeat,
    );

    await assertRejects(() =>
      decryptHashtreeBlob(chkDeflateBytes, chkDeflateKey, { expectedSize: helloRepeat.length - 1 })
    );
    await assertRejects(() => decryptHashtreeBlob(chkDeflateBytes, chkDeflateKey, { maxSize: 16 }));

    const small = new TextEncoder().encode("short text");
    const smallEnc = await encryptHashtreeLeaf(small, { compress: true });
    assertEquals(smallEnc.key.slice(0, 2), "01");
    assertEquals(
      await decryptHashtreeBlob(smallEnc.bytes, smallEnc.key, { expectedSize: small.length }),
      small,
    );

    const compressible = new TextEncoder().encode(
      "<html><body>hello hashtree</body></html>\n".repeat(200),
    );
    const compEnc = await encryptHashtreeLeaf(compressible, { compress: true });
    assertEquals(compEnc.key.slice(0, 2), "03");
    assertEquals(compEnc.bytes.length < compressible.length / 4, true);
    assertEquals(
      await decryptHashtreeBlob(compEnc.bytes, compEnc.key, { expectedSize: compressible.length }),
      compressible,
    );

    const tree = await buildHashtreeDirectoryBlobs(
      [{
        path: "/index.html",
        sha256: compEnc.sha256,
        key: compEnc.key,
        size: compressible.length,
      }],
      HASHTREE_MAX_LINKS,
      { encrypt: true },
    );
    assertEquals(tree.rootKey?.slice(0, 2), "01");
    assertEquals(tree.blobs[0].contentType, HASHTREE_ENCRYPTED_MEDIA_TYPE);
  });
});

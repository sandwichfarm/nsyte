// Import test setup FIRST to block all system access
import "../test-setup-global.ts";

import { stub } from "@std/testing/mock";
import { NEVER, of, throwError } from "rxjs";
import { pool } from "../../src/lib/nostr.ts";
import { assertEquals, assertRejects } from "@std/assert";
import { describe, it } from "@std/testing/bdd";
import {
  createPublishRelays,
  formatCreateSuccessOutput,
  hasExistingManifest,
} from "../../src/commands/create.ts";

// deno-lint-ignore no-control-regex
const stripAnsi = (line: string) => line.replace(/\x1b\[[0-9;]*m/g, "");

describe("formatCreateSuccessOutput", () => {
  it("includes the manifest id, relays, URL, and a put hint", () => {
    const lines = formatCreateSuccessOutput({
      siteType: 'named site "docs"',
      manifestId: "event123",
      servers: ["https://b1.example"],
      successfulRelays: ["wss://r1.example"],
      urls: ["https://abc.nsite.lol/"],
    }).map(stripAnsi);

    assertEquals(lines, [
      'Created empty named site "docs"',
      "Manifest: event123",
      "Servers: https://b1.example",
      "Relays: wss://r1.example",
      "URL: https://abc.nsite.lol/",
      "The site has no files yet. Add one with 'nsyte put <local-file> <remote-path>'.",
    ]);
  });

  it("explains the Blossom-list fallback when no servers are recorded", () => {
    const lines = formatCreateSuccessOutput({
      siteType: "root site",
      manifestId: "event123",
      servers: [],
      successfulRelays: [],
      urls: [],
    }).map(stripAnsi);

    assertEquals(lines[2], "Servers: none (uses your Blossom list)");
    assertEquals(lines[3], "Relays: none");
  });
});

describe("create overwrite protection", () => {
  const relay = "wss://one.example/";
  const other = "wss://two.example/";
  const pubkey = "a".repeat(64);

  it("includes discovery, broadcast and outbox destinations by default", () => {
    const defaults = createPublishRelays([], [other]);
    for (
      const url of [
        "wss://purplepag.es/",
        "wss://nostr.wine/",
        "wss://relay.snort.social/",
        "wss://relay.nsite.lol/",
        other,
      ]
    ) {
      assertEquals(defaults.includes(url), true);
    }
    assertEquals(createPublishRelays([relay], [other]), [relay, other]);
  });

  it("requires every relay to finish, even when one returns no events", async () => {
    using _empty = stub(
      pool.relay(relay),
      "req",
      () => of({ type: "EOSE" as const, from: relay, id: "1" }),
    );
    assertEquals(await hasExistingManifest([relay], pubkey), false);
    using _failed = stub(pool.relay(other), "req", () => throwError(() => new Error("offline")));
    await assertRejects(() => hasExistingManifest([relay, other], pubkey), Error, other);
  });

  it("rejects a stalled named site lookup", async () => {
    using stalled = stub(pool.relay(relay), "req", () => NEVER);
    await assertRejects(() => hasExistingManifest([relay], pubkey, "docs", 10), Error, relay);
    assertEquals(stalled.calls[0].args[0], {
      authors: [pubkey],
      kinds: [35128],
      "#d": ["docs"],
      limit: 1,
    });
  });
});

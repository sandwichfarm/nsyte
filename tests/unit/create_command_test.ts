// Import test setup FIRST to block all system access
import "../test-setup-global.ts";

import { assertEquals } from "@std/assert";
import { describe, it } from "@std/testing/bdd";
import { formatCreateSuccessOutput } from "../../src/commands/create.ts";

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

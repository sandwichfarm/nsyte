// Import test setup FIRST to block all system access
import "../test-setup-global.ts";

import { assertEquals } from "@std/assert";
import { describe, it } from "@std/testing/bdd";
import { formatCreateSuccessOutput } from "../../src/commands/create.ts";

describe("formatCreateSuccessOutput", () => {
  it("includes the manifest id, relays, URL, and a put hint", () => {
    const lines = formatCreateSuccessOutput({
      siteType: 'named site "docs"',
      manifestId: "event123",
      servers: ["https://b1.example"],
      successfulRelays: ["wss://r1.example"],
      urls: ["https://abc.nsite.lol/"],
    });
    const text = lines.join("\n");

    assertEquals(text.includes("event123"), true);
    assertEquals(text.includes("https://b1.example"), true);
    assertEquals(text.includes("wss://r1.example"), true);
    assertEquals(text.includes("https://abc.nsite.lol/"), true);
    assertEquals(text.includes("nsyte put"), true);
  });

  it("explains the Blossom-list fallback when no servers are recorded", () => {
    const text = formatCreateSuccessOutput({
      siteType: "root site",
      manifestId: "event123",
      servers: [],
      successfulRelays: [],
      urls: [],
    }).join("\n");

    assertEquals(text.includes("Blossom list"), true);
  });
});

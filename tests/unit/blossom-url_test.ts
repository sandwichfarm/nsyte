import "../test-setup-global.ts";
import { assertEquals } from "@std/assert";
import { blossomUrl } from "../../src/lib/blossom.ts";

Deno.test("Blossom endpoints use the server root and preserve the port", () => {
  const origin = "http://localhost:8080";
  const hash = "a".repeat(64);
  for (const suffix of ["", "/", "//", "/prefix/", "/prefix?key=value#fragment"]) {
    const server = origin + suffix;
    assertEquals(blossomUrl(server), origin + "/");
    assertEquals(blossomUrl(server, "upload"), origin + "/upload");
    assertEquals(blossomUrl(server, hash), origin + "/" + hash);
  }
});

Deno.test("a malformed manifest hash cannot change the Blossom host", () => {
  const url = blossomUrl("https://cdn.example", "/other.example/file");
  assertEquals(new URL(url).host, "cdn.example");
});

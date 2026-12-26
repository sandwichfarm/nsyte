// Import test setup FIRST to block all system access
import "../test-setup-global.ts";

import { assertEquals, assertMatch } from "@std/assert";
import { describe, it } from "@std/testing/bdd";
import { npubEncode } from "applesauce-core/helpers";
import { hexToBytes } from "@noble/hashes/utils.js";
import { buildSiteGatewayUrls, getSiteHostLabel } from "../../src/lib/site-url.ts";
import { encodePubkeyBase36 } from "../../src/lib/nip5a.ts";

const PUBKEY = "266815e0c9210dfa324c6cba3573b14bee49da4209a9456f9484e5106cd408a5";

describe("getSiteHostLabel", () => {
  it("uses the npub for the root site", () => {
    assertEquals(getSiteHostLabel(PUBKEY), npubEncode(PUBKEY));
    assertEquals(getSiteHostLabel(PUBKEY, ""), npubEncode(PUBKEY));
  });

  it("uses base36 pubkey + identifier for named sites", () => {
    const label = getSiteHostLabel(PUBKEY, "blog");
    assertEquals(label, `${encodePubkeyBase36(hexToBytes(PUBKEY))}blog`);
    assertMatch(label, /^[a-z0-9]{50}blog$/);
  });
});

describe("buildSiteGatewayUrls", () => {
  it("defaults to nsite.lol and the site root", () => {
    assertEquals(buildSiteGatewayUrls(PUBKEY, undefined), [
      `https://${npubEncode(PUBKEY)}.nsite.lol/`,
    ]);
  });

  it("points at a file and encodes the path", () => {
    const [url] = buildSiteGatewayUrls(PUBKEY, "docs", ["gw.example"], "/my report.html");
    assertEquals(url, `https://${getSiteHostLabel(PUBKEY, "docs")}.gw.example/my%20report.html`);
  });

  it("adds a leading slash and falls back when no hostnames are given", () => {
    const [url] = buildSiteGatewayUrls(PUBKEY, undefined, [], "page.html");
    assertEquals(url, `https://${npubEncode(PUBKEY)}.nsite.lol/page.html`);
  });
});

import { npubEncode } from "applesauce-core/helpers";
import { hexToBytes } from "@noble/hashes/utils.js";
import { encodePubkeyBase36 } from "./nip5a.ts";
import { normalizeSiteIdentifier } from "./site-identifier.ts";

export const DEFAULT_GATEWAY_HOSTNAMES = ["nsite.lol"];

/**
 * Build the gateway host label for a site: `<npub>` for the root site, or
 * `<base36-pubkey><identifier>` for a NIP-5A named site.
 */
export function getSiteHostLabel(pubkey: string, identifier?: string | null): string {
  const siteId = normalizeSiteIdentifier(identifier);
  if (siteId) {
    return `${encodePubkeyBase36(hexToBytes(pubkey))}${siteId}`;
  }
  return npubEncode(pubkey);
}

/**
 * Build public gateway URLs for a site, optionally pointing at one file inside it.
 */
export function buildSiteGatewayUrls(
  pubkey: string,
  identifier: string | null | undefined,
  gatewayHostnames: readonly string[] = DEFAULT_GATEWAY_HOSTNAMES,
  path = "/",
): string[] {
  const label = getSiteHostLabel(pubkey, identifier);
  const normalizedPath = path.startsWith("/") ? path : `/${path}`;
  const hostnames = gatewayHostnames.length > 0 ? gatewayHostnames : DEFAULT_GATEWAY_HOSTNAMES;
  return hostnames.map((hostname) => `https://${label}.${hostname}${encodeURI(normalizedPath)}`);
}

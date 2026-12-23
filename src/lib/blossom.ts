import { encodeBase64 } from "@std/encoding/base64";
import type { ISigner } from "applesauce-signers";
import { createLogger } from "./logger.ts";

const log = createLogger("blossom");

/** BUD-01 endpoints live at the server root. Keep manifest hashes in one path segment. */
export function blossomUrl(server: string, endpoint = ""): string {
  return new URL("/" + encodeURIComponent(endpoint), server).href;
}

/**
 * Create a Blossom delete authorization for a single blob
 */
async function createDeleteAuth(blobSha256: string, signer: ISigner): Promise<string> {
  log.debug(`Creating delete auth for blob ${blobSha256}`);
  const currentTime = Math.floor(Date.now() / 1000);

  const authTemplate = {
    kind: 24242,
    created_at: currentTime,
    tags: [
      ["t", "delete"],
      ["x", blobSha256],
      ["expiration", (currentTime + 3600).toString()],
    ],
    content: "",
  };

  log.debug(`Signing delete auth event for blob ${blobSha256}`);
  const authEvent = await signer.signEvent(authTemplate);
  log.debug(`Delete auth event signed successfully for blob ${blobSha256}`);

  const encodedEvent = encodeBase64(JSON.stringify(authEvent));
  return `Nostr ${encodedEvent}`;
}

/**
 * Delete a blob from a Blossom server
 * @returns true if deleted successfully, false otherwise
 */
export async function deleteBlob(
  server: string,
  blobSha256: string,
  signer: ISigner,
): Promise<boolean> {
  try {
    log.debug(`Starting delete operation for blob ${blobSha256} on server ${server}`);
    const authHeader = await createDeleteAuth(blobSha256, signer);

    const url = blossomUrl(server, blobSha256);
    log.debug(`Sending DELETE request to ${url}`);
    const response = await fetch(url, {
      method: "DELETE",
      headers: {
        "Authorization": authHeader,
      },
    });

    log.debug(`DELETE request completed with status ${response.status}`);

    if (response.ok) {
      log.info(`Successfully deleted ${blobSha256} from ${server}`);
      return true;
    } else if (response.status === 404) {
      log.debug(`Blob ${blobSha256} not found on ${server}`);
      return true; // Consider not found as success
    } else {
      const errorText = await response.text().catch(() => "");
      log.error(`Failed to delete ${blobSha256} from ${server}: ${response.status} ${errorText}`);
      return false;
    }
  } catch (error) {
    log.error(`Error deleting blob from ${server}: ${error}`);
    throw error;
  }
}

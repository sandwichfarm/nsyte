import { decodeNbunksec } from "applesauce-signers/helpers";
import { normalizePubkeyInput } from "../nip05.ts";
import { SecretsManager } from "../secrets/mod.ts";

/**
 * Resolve a user-supplied bunker identifier (hex, npub, nprofile, or NIP-05) to the pubkey it is
 * stored under. Bunkers are keyed by either the user's pubkey or the remote signer's pubkey
 * depending on how they were added, so fall back to matching the remote signer pubkey inside
 * each stored nbunksec. Returns the normalized pubkey unchanged if nothing matches.
 */
export async function resolveStoredBunkerPubkey(input: string): Promise<string> {
  const pubkey = await normalizePubkeyInput(input);
  const secretsManager = SecretsManager.getInstance();
  const storedPubkeys = await secretsManager.getAllPubkeys();
  if (storedPubkeys.includes(pubkey)) return pubkey;

  for (const storedPubkey of storedPubkeys) {
    const nbunkString = await secretsManager.getNbunk(storedPubkey);
    if (!nbunkString) continue;
    try {
      if (decodeNbunksec(nbunkString).pubkey === pubkey) return storedPubkey;
    } catch {
      // Skip unreadable entries; they can't match
    }
  }

  return pubkey;
}

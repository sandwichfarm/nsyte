import type { ISigner } from "applesauce-signers";
import { PrivateKeySigner } from "applesauce-signers/signers";
import { npubEncode } from "applesauce-core/helpers";
import { getErrorMessage } from "../error-utils.ts";
import { createLogger } from "../logger.ts";
import { importFromNbunk } from "../nip46.ts";
import { createNip46ClientFromUrl } from "../nostr.ts";
import { SecretsManager } from "../secrets/mod.ts";
import { detectSecretFormat } from "./secret-detector.ts";
import { resolveStoredBunkerPubkey } from "./stored-bunker.ts";

const log = createLogger("auth");

/**
 * Options for creating a signer
 */
export interface SignerOptions {
  /** Unified secret parameter (auto-detects format: nsec, nbunksec, bunker URL, or hex) */
  sec?: string;
  /**
   * Stored bunker selected per invocation with `--bunker` (hex pubkey, npub, or NIP-05).
   * Takes precedence over the config `bunkerPubkey`; mutually exclusive with `sec`.
   */
  bunker?: string;
  /** Bunker public key from config */
  bunkerPubkey?: string;
}

/** Injectable dependencies, for tests. */
export interface SignerFactoryDeps {
  /** Turns a stored nbunksec into a connected signer (default: importFromNbunk) */
  importNbunk?: (nbunksec: string) => Promise<ISigner>;
}

/** Error returned when both a secret (--sec/--prompt-sec) and --bunker are given. */
export const SEC_AND_BUNKER_CONFLICT_ERROR =
  "Cannot use --bunker together with --sec or --prompt-sec. Choose one signing method.";

/**
 * Options that select how a command signs: an explicit secret, a prompted secret, or a stored
 * bunker. Used to reject ambiguous combinations before any prompt or network access.
 */
export interface SignerSelectionOptions {
  sec?: string;
  promptSec?: boolean;
  bunker?: string;
}

/**
 * Throw when more than one explicit signing method was requested on the command line.
 * `--sec`/`--prompt-sec` and `--bunker` are mutually exclusive.
 */
export function assertSingleSignerSelection(options: SignerSelectionOptions): void {
  if (options.bunker && (options.sec || options.promptSec)) {
    throw new Error(SEC_AND_BUNKER_CONFLICT_ERROR);
  }
}

/**
 * Create a signer from a bunker previously stored with `nsyte bunker connect` / `import`.
 *
 * `input` may be a hex pubkey, npub, nprofile, or NIP-05 identifier. The stored entry may be
 * keyed by the user's pubkey or by the remote signer's pubkey; both are matched.
 * Never includes secrets in returned error messages.
 */
export async function createStoredBunkerSigner(
  input: string,
  deps: SignerFactoryDeps = {},
): Promise<SignerResult | { error: string }> {
  const trimmed = input.trim();
  // A 64-char hex string is a pubkey here; only reject unambiguous secret formats
  if (/^(nsec1|nbunksec1|bunker:\/\/)/i.test(trimmed)) {
    // Don't echo the value: it is a secret passed to the wrong flag
    return {
      error:
        "--bunker expects the pubkey, npub, or NIP-05 of a stored bunker, not a secret. Pass secrets with --sec instead.",
    };
  }

  let storedPubkey: string;
  try {
    storedPubkey = await resolveStoredBunkerPubkey(trimmed);
  } catch (e: unknown) {
    return { error: `Invalid --bunker value: ${getErrorMessage(e)}` };
  }

  const npub = npubEncode(storedPubkey);
  const nbunkData = await SecretsManager.getInstance().getNbunk(storedPubkey);
  if (!nbunkData) {
    return {
      error: `No stored bunker found for ${npub}. Run 'nsyte bunker list' to see stored ` +
        `bunkers, or 'nsyte bunker connect' to add one.`,
    };
  }

  try {
    log.info(`Using stored bunker ${npub.slice(0, 12)}... (from --bunker) for signing...`);
    const bunkerSigner = await (deps.importNbunk ?? importFromNbunk)(nbunkData);
    const pubkey = await bunkerSigner.getPublicKey();
    return { signer: bunkerSigner, pubkey };
  } catch (e: unknown) {
    return { error: `Failed to use stored bunker ${npub}: ${getErrorMessage(e)}` };
  }
}

/**
 * Result of signer creation
 */
export interface SignerResult {
  signer: ISigner;
  pubkey: string;
}

/**
 * Create a signer based on the provided options and priority order
 *
 * Priority order:
 * 1. sec parameter (auto-detects format)
 * 2. stored bunker selected with --bunker
 * 3. stored bunker from config
 *
 * Passing both `sec` and `bunker` is an error.
 *
 * @param options - Signer options
 * @param deps - Injectable dependencies (tests only)
 * @returns Signer instance or error
 */
export async function createSigner(
  options: SignerOptions,
  deps: SignerFactoryDeps = {},
): Promise<SignerResult | { error: string }> {
  if (options.sec && options.bunker) {
    return { error: SEC_AND_BUNKER_CONFLICT_ERROR };
  }

  // Priority 1: sec parameter (unified secret parameter)
  if (options.sec) {
    const detected = detectSecretFormat(options.sec);
    if (!detected) {
      return {
        error:
          `Invalid secret format. Expected nsec, nbunksec, bunker:// URL, or 64-character hex string.`,
      };
    }

    try {
      switch (detected.format) {
        case "nbunksec": {
          log.info("Using NostrBunker (nbunksec from --sec) for signing...");
          const bunkerSigner = await importFromNbunk(detected.value);
          const pubkey = await bunkerSigner.getPublicKey();
          return { signer: bunkerSigner, pubkey };
        }
        case "bunker-url": {
          log.info("Using NIP-46 bunker URL (from --sec) for signing...");
          const { client, userPubkey } = await createNip46ClientFromUrl(detected.value);
          return { signer: client, pubkey: userPubkey };
        }
        case "nsec":
        case "hex": {
          log.info("Using private key (from --sec) for signing...");
          const privateKeySigner = PrivateKeySigner.fromKey(detected.value);
          const pubkey = await privateKeySigner.getPublicKey();
          return { signer: privateKeySigner, pubkey };
        }
      }
    } catch {
      log.debug("Failed to use --sec parameter.");
      return {
        error: "Failed to use secret from --sec parameter.",
      };
    }
  }

  // Priority 2: stored bunker selected per invocation with --bunker
  if (options.bunker) {
    return await createStoredBunkerSigner(options.bunker, deps);
  }

  // Priority 3: stored bunker from config
  if (options.bunkerPubkey) {
    try {
      log.info(`Using stored bunker for ${options.bunkerPubkey.slice(0, 8)}... from config`);
      const secretsManager = SecretsManager.getInstance();
      const nbunkData = await secretsManager.getNbunk(options.bunkerPubkey);

      if (!nbunkData) {
        return {
          error:
            `No stored bunker found for pubkey ${options.bunkerPubkey}. Please re-authenticate.`,
        };
      }

      const bunkerSigner = await (deps.importNbunk ?? importFromNbunk)(nbunkData);
      const pubkey = await bunkerSigner.getPublicKey();
      return { signer: bunkerSigner, pubkey };
    } catch (e: unknown) {
      return { error: `Failed to use stored bunker from config: ${getErrorMessage(e)}` };
    }
  }

  return {
    error:
      "No signing method provided. Please provide --sec with nsec, nbunksec, bunker URL, or hex key, or --bunker with the pubkey of a stored bunker.",
  };
}

/**
 * Get authentication info for display
 */
export function getAuthInfo(options: SignerOptions): { method: string; details?: string } {
  if (options.sec) {
    const detected = detectSecretFormat(options.sec);
    if (detected) {
      switch (detected.format) {
        case "nbunksec":
          return { method: "NostrBunker (nbunksec)", details: "from --sec" };
        case "bunker-url":
          return { method: "NIP-46 Bunker", details: "from --sec" };
        case "nsec":
        case "hex":
          return { method: "Private Key", details: "from --sec" };
      }
    }
  }

  if (options.bunker) {
    return { method: "Stored Bunker", details: "from --bunker" };
  }

  if (options.bunkerPubkey) {
    return {
      method: "Stored Bunker",
      details: `${options.bunkerPubkey.slice(0, 8)}...${options.bunkerPubkey.slice(-4)}`,
    };
  }

  return { method: "None" };
}

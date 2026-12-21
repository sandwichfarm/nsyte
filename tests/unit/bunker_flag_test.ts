// Import test setup FIRST to block all system access
import "../test-setup-global.ts";

import { assert, assertEquals, assertRejects, assertStringIncludes } from "@std/assert";
import { afterEach, beforeEach, describe, it } from "@std/testing/bdd";
import { restore, stub } from "@std/testing/mock";
import { npubEncode } from "applesauce-core/helpers";
import type { ISigner } from "applesauce-signers";
import { PrivateKeySigner } from "applesauce-signers/signers";
import { resolvePromptSec } from "../../src/lib/auth/prompt-secret.ts";
import {
  assertSingleSignerSelection,
  createSigner,
  createStoredBunkerSigner,
  SEC_AND_BUNKER_CONFLICT_ERROR,
  type SignerFactoryDeps,
} from "../../src/lib/auth/signer-factory.ts";
import { clearNip05Cache } from "../../src/lib/nip05.ts";
import { encodeBunkerInfo } from "../../src/lib/nip46.ts";
import { SecretsManager } from "../../src/lib/secrets/mod.ts";

const SEC_KEY = "5555555555555555555555555555555555555555555555555555555555555555";
const LOCAL_KEY = "4444444444444444444444444444444444444444444444444444444444444444";
const OTHER_PUBKEY = "3333333333333333333333333333333333333333333333333333333333333333";

// Two signers stand in for two different users' bunkers
const flagUser = PrivateKeySigner.fromKey(
  "6666666666666666666666666666666666666666666666666666666666666666",
);
const configUser = PrivateKeySigner.fromKey(
  "7777777777777777777777777777777777777777777777777777777777777777",
);

describe("--bunker signer selection", () => {
  let FLAG_PUBKEY: string;
  let CONFIG_PUBKEY: string;
  let SEC_PUBKEY: string;
  let stored: Map<string, string>;
  let signersByRemote: Map<string, ISigner>;
  let imported: string[];
  let deps: SignerFactoryDeps;

  beforeEach(async () => {
    clearNip05Cache();
    FLAG_PUBKEY = await flagUser.getPublicKey();
    CONFIG_PUBKEY = await configUser.getPublicKey();
    SEC_PUBKEY = await PrivateKeySigner.fromKey(SEC_KEY).getPublicKey();

    // Each stored nbunksec names its user's pubkey as the remote signer
    stored = new Map([
      [
        FLAG_PUBKEY,
        encodeBunkerInfo({ pubkey: FLAG_PUBKEY, local_key: LOCAL_KEY, relays: ["wss://r.test"] }),
      ],
      [
        CONFIG_PUBKEY,
        encodeBunkerInfo({ pubkey: CONFIG_PUBKEY, local_key: LOCAL_KEY, relays: ["wss://r.test"] }),
      ],
    ]);
    signersByRemote = new Map<string, ISigner>([
      [FLAG_PUBKEY, flagUser],
      [CONFIG_PUBKEY, configUser],
    ]);

    imported = [];
    deps = {
      importNbunk: (nbunksec: string) => {
        const [pubkey] = [...stored.entries()].find(([, v]) => v === nbunksec) ?? [];
        if (!pubkey) throw new Error("unexpected nbunksec");
        imported.push(pubkey);
        return Promise.resolve(signersByRemote.get(pubkey)!);
      },
    };

    stub(SecretsManager, "getInstance", () =>
      ({
        getAllPubkeys: () => Promise.resolve([...stored.keys()]),
        getNbunk: (pubkey: string) => Promise.resolve(stored.get(pubkey) ?? null),
      }) as unknown as SecretsManager);
  });

  afterEach(() => {
    restore();
  });

  describe("precedence", () => {
    it("--bunker wins over the config bunkerPubkey", async () => {
      const result = await createSigner(
        { bunker: FLAG_PUBKEY, bunkerPubkey: CONFIG_PUBKEY },
        deps,
      );
      assert(!("error" in result), "error" in result ? result.error : "");
      assertEquals(result.pubkey, FLAG_PUBKEY);
      assertEquals(imported, [FLAG_PUBKEY]);
    });

    it("config bunkerPubkey is used when --bunker is absent", async () => {
      const result = await createSigner({ bunkerPubkey: CONFIG_PUBKEY }, deps);
      assert(!("error" in result), "error" in result ? result.error : "");
      assertEquals(result.pubkey, CONFIG_PUBKEY);
    });

    it("--sec wins over the config bunkerPubkey", async () => {
      const result = await createSigner({ sec: SEC_KEY, bunkerPubkey: CONFIG_PUBKEY }, deps);
      assert(!("error" in result), "error" in result ? result.error : "");
      assertEquals(result.pubkey, SEC_PUBKEY);
      assertEquals(imported, []);
    });
  });

  describe("conflicts", () => {
    it("createSigner rejects --sec together with --bunker", async () => {
      const result = await createSigner({ sec: SEC_KEY, bunker: FLAG_PUBKEY }, deps);
      assert("error" in result);
      assertEquals(result.error, SEC_AND_BUNKER_CONFLICT_ERROR);
      assertEquals(imported, []);
    });

    it("assertSingleSignerSelection rejects --prompt-sec or --sec with --bunker", () => {
      for (const opts of [{ promptSec: true }, { sec: SEC_KEY }]) {
        let message = "";
        try {
          assertSingleSignerSelection({ ...opts, bunker: FLAG_PUBKEY });
        } catch (e) {
          message = (e as Error).message;
        }
        assertEquals(message, SEC_AND_BUNKER_CONFLICT_ERROR);
      }
      // Single selections are fine
      assertSingleSignerSelection({ bunker: FLAG_PUBKEY });
      assertSingleSignerSelection({ sec: SEC_KEY });
      assertSingleSignerSelection({ promptSec: true });
    });

    it("resolvePromptSec fails before prompting when --bunker is also given", async () => {
      await assertRejects(
        () => resolvePromptSec({ promptSec: true, bunker: FLAG_PUBKEY }),
        Error,
        SEC_AND_BUNKER_CONFLICT_ERROR,
      );
    });
  });

  describe("resolution", () => {
    it("accepts a hex pubkey", async () => {
      const result = await createStoredBunkerSigner(FLAG_PUBKEY, deps);
      assert(!("error" in result));
      assertEquals(result.pubkey, FLAG_PUBKEY);
    });

    it("accepts an npub", async () => {
      const result = await createStoredBunkerSigner(npubEncode(FLAG_PUBKEY), deps);
      assert(!("error" in result));
      assertEquals(result.pubkey, FLAG_PUBKEY);
    });

    it("accepts a NIP-05 identifier", async () => {
      stub(
        globalThis,
        "fetch",
        () => Promise.resolve(Response.json({ names: { alice: FLAG_PUBKEY } })),
      );
      const result = await createStoredBunkerSigner("alice@example.com", deps);
      assert(!("error" in result));
      assertEquals(result.pubkey, FLAG_PUBKEY);
    });

    it("rejects input that is not a pubkey", async () => {
      const result = await createStoredBunkerSigner("not-a-pubkey", deps);
      assert("error" in result);
      assertStringIncludes(result.error, "Invalid --bunker value");
    });

    it("rejects a secret without echoing it", async () => {
      const nbunksec = stored.get(FLAG_PUBKEY)!;
      const result = await createStoredBunkerSigner(nbunksec, deps);
      assert("error" in result);
      assertStringIncludes(result.error, "not a secret");
      assert(!result.error.includes(nbunksec));
      assertEquals(imported, []);
    });
  });

  describe("missing stored bunker", () => {
    it("names the npub and suggests bunker list/connect", async () => {
      const result = await createStoredBunkerSigner(OTHER_PUBKEY, deps);
      assert("error" in result);
      assertStringIncludes(result.error, npubEncode(OTHER_PUBKEY));
      assertStringIncludes(result.error, "nsyte bunker list");
      assertStringIncludes(result.error, "nsyte bunker connect");
    });

    it("does not fall back to the config bunker", async () => {
      const result = await createSigner(
        { bunker: OTHER_PUBKEY, bunkerPubkey: CONFIG_PUBKEY },
        deps,
      );
      assert("error" in result);
      assertStringIncludes(result.error, npubEncode(OTHER_PUBKEY));
      assertEquals(imported, []);
    });

    it("never prints the stored secret", async () => {
      const result = await createSigner({ bunker: OTHER_PUBKEY }, deps);
      assert("error" in result);
      for (const secret of stored.values()) {
        assert(!result.error.includes(secret));
      }
      assert(!result.error.includes("nbunksec1"));
      assert(!result.error.includes("bunker://"));
    });
  });
});

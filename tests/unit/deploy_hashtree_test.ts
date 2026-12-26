import "../test-setup-global.ts";
import { assertEquals, assertMatch, assertNotEquals, assertStringIncludes } from "@std/assert";
import { join, relative } from "@std/path";
import { assertSpyCall, assertSpyCalls, stub } from "@std/testing/mock";
import type { EventTemplate } from "applesauce-core/helpers";
import { registerDeployCommand } from "../../src/commands/deploy.ts";
import nsyte from "../../src/commands/root.ts";

Deno.test("deploy --dry-run selects the manifest format before building the tree", async (t) => {
  registerDeployCommand();
  const dir = await Deno.makeTempDir();
  const site = join(dir, "site");

  async function preview(kind: number, ...flags: string[]) {
    const output = await Deno.makeTempDir({ dir });
    using exit = stub(Deno, "exit");
    using _stdout = stub(console, "log");
    using stderr = stub(console, "error");
    await nsyte.parse([
      "deploy",
      relative(Deno.cwd(), site),
      "--non-interactive",
      "--no-config",
      "--sec",
      "unused-in-dry-run",
      "--servers",
      "https://blossom.example",
      "--relays",
      "wss://relay.example",
      "--dry-run",
      "--dry-run-output",
      output,
      ...flags,
    ]);
    assertSpyCalls(exit, 1);
    assertSpyCall(exit, 0, { args: [0] });
    const json = await Deno.readTextFile(join(output, `manifest-${kind}.json`));
    const event: EventTemplate = JSON.parse(json);
    assertEquals(event.kind, kind);
    const tags = (name: string) => event.tags.filter((tag) => tag[0] === name);
    const warnings = stderr.calls.map(({ args }) => args.join(" ")).join("\n");
    return { tags, warnings };
  }

  try {
    await Deno.mkdir(site);
    await Deno.writeTextFile(join(site, "index.html"), "compressible content\n".repeat(200));

    await t.step("auto keeps a small root site flat", async () => {
      const { tags, warnings } = await preview(15128, "--auto-hashtree");
      assertEquals(tags("path").length, 1);
      assertEquals(tags("x"), []);
      assertEquals(warnings, "");
    });

    await t.step("encryption takes precedence over auto and respects --no-compress", async () => {
      const encrypted = await preview(15138, "--auto-hashtree", "--encrypt");
      const uncompressed = await preview(15138, "--encrypt", "--no-compress");
      for (const { tags, warnings } of [encrypted, uncompressed]) {
        assertEquals(tags("path"), []);
        assertMatch(tags("key")[0][1], /^01[0-9a-f]{64}$/);
        assertEquals(warnings, "");
      }
      assertNotEquals(encrypted.tags("x"), uncompressed.tags("x"));
    });

    // Exceed 64 KiB with ordinary paths and cross the directory fanout threshold.
    for (let i = 0; i < 750; i++) {
      await Deno.writeTextFile(join(site, `page-${i}.html`), "");
    }

    await t.step("oversized flat preview warns without switching by default", async () => {
      const { tags, warnings } = await preview(35128, "--name", "docs");
      assertEquals(tags("path").length, 751);
      assertStringIncludes(warnings, "Your site has 751 paths");
    });

    await t.step(
      "auto and explicit Hashtree publish the same root with the new kinds",
      async () => {
        const named = await preview(35138, "--name", "docs", "--auto-hashtree");
        const root = await preview(15138, "--hashtree");
        assertEquals(named.tags("d"), [["d", "docs"]]);
        assertEquals(named.tags("x"), root.tags("x"));
        assertEquals(named.tags("x").map((tag) => tag.length), [2]);
        assertMatch(named.tags("x")[0][1], /^[0-9a-f]{64}$/);
        assertEquals(named.tags("path"), []);
        assertEquals(named.tags("key"), []);
        assertStringIncludes(named.warnings, "--auto-hashtree");
        assertEquals(root.warnings, "");
      },
    );

    await t.step("encrypted large sites skip the warning and keep their key", async () => {
      const { tags, warnings } = await preview(
        35138,
        "--name",
        "docs",
        "--encrypt",
        "--auto-hashtree",
      );
      assertEquals(tags("key").length, 1);
      assertEquals(tags("path"), []);
      assertEquals(warnings, "");
    });
  } finally {
    await Deno.remove(dir, { recursive: true });
  }
});

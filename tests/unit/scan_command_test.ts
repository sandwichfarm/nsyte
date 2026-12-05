import { assertEquals } from "@std/assert";
import { join } from "@std/path";
import { stub } from "@std/testing/mock";
import {
  displayScanReport,
  formatFindings,
  formatGroupLines,
  formatSummary,
  formatVerdict,
  groupFindings,
  MAX_VISIBLE_GROUPS,
} from "../../src/commands/scan.ts";
import { scanContent, type ScanFinding, type ScanResult } from "../../src/lib/scanner/mod.ts";

// deno-lint-ignore no-control-regex
const ANSI = /\x1b\[[0-9;]*m/g;
const plain = (line: string) => line.replace(ANSI, "");

const HEX_A = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
const HEX_B = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";

function finding(overrides: Partial<ScanFinding>): ScanFinding {
  return {
    filePath: "index.html",
    line: 1,
    patternId: "hex-64",
    patternName: "64-char Hex String (potential private key)",
    severity: "medium",
    matchPreview: "e3b0...",
    ...overrides,
  };
}

/** Findings produced by really scanning content, so fingerprints are realistic. */
function scanFiles(files: Record<string, string>): ScanFinding[] {
  return Object.entries(files).flatMap(([path, content]) => scanContent(path, content, "medium"));
}

function result(findings: ScanFinding[]): ScanResult {
  return { findings, filesScanned: 280, filesSkipped: 0, scanLevel: "medium", duration: 19 };
}

Deno.test("groupFindings", async (t) => {
  await t.step("collapses the same value across many files into one group", () => {
    const files: Record<string, string> = {};
    for (let i = 1; i <= 240; i++) files[`docs/page-${i}.html`] = `<a data-hash="${HEX_A}">`;
    const groups = groupFindings(scanFiles(files));

    assertEquals(groups.length, 1);
    assertEquals(groups[0].fileCount, 240);
    assertEquals(groups[0].value, "e3b0c4…b855");
  });

  await t.step("keeps different values of the same pattern apart", () => {
    const groups = groupFindings(scanFiles({ "a.js": `"${HEX_A}"`, "b.js": `"${HEX_B}"` }));
    assertEquals(groups.length, 2);
  });

  await t.step(
    "deduplicates locations and files separately and sorts locations naturally",
    () => {
      const groups = groupFindings([
        finding({ filePath: "page-10.html", line: 2 }),
        finding({ filePath: "page-2.html", line: 10 }),
        finding({ filePath: "page-2.html", line: 2 }),
        finding({ filePath: "page-2.html", line: 2 }),
      ]);

      assertEquals(groups[0].fileCount, 2);
      assertEquals(groups[0].locations, [
        "page-2.html:2",
        "page-2.html:10",
        "page-10.html:2",
      ]);
    },
  );

  await t.step(
    "keeps identical PEM headers in separate groups by location",
    () => {
      const header = "-----BEGIN RSA PRIVATE KEY-----";
      const groups = groupFindings(
        scanFiles({
          "first.txt": `${header}\n${header}`,
          "second.txt": header,
        }),
      );
      assertEquals(groups.map((group) => group.locations), [
        ["first.txt:1"],
        ["first.txt:2"],
        ["second.txt:1"],
      ]);
    },
  );

  await t.step("keeps distinct env values apart even when their 4-char previews match", () => {
    const groups = groupFindings(
      scanFiles({
        "config.js": "API_KEY=first-value-1\nAPI_KEY=other-value-2",
      }),
    );
    assertEquals(groups.length, 2);
  });

  await t.step("groups filename findings by pattern, not by file", () => {
    const groups = groupFindings([
      finding({ filePath: join("certs", "a.pem"), line: 0, patternId: "pem-file" }),
      finding({ filePath: join("certs", "b.pem"), line: 0, patternId: "pem-file" }),
      finding({ filePath: join("certs", "c.key"), line: 0, patternId: "pem-file" }),
    ]);
    assertEquals(groups.length, 1);
    assertEquals(groups[0].kind, "file");
    assertEquals(groups[0].value, "*.pem, *.key");
    assertEquals(groups[0].fileCount, 3);
  });

  await t.step("orders high severity first and widely repeated values last", () => {
    const files: Record<string, string> = {
      "notes.txt": "nsec1vl029mgpspedva04g90vltkh6fvh240zqtv9k0t9af8935ke9laqsnlfe5",
      "one.js": `"${HEX_B}"`,
    };
    for (let i = 1; i <= 5; i++) files[`page-${i}.html`] = `"${HEX_A}"`;
    const groups = groupFindings(scanFiles(files));
    assertEquals(groups.map((g) => [g.severity, g.fileCount]), [
      ["high", 1],
      ["medium", 1],
      ["medium", 5],
    ]);
  });
});

Deno.test("formatGroupLines", async (t) => {
  const files: Record<string, string> = {
    ".env": "API_KEY=demo_4f8a1c92be7d3e05\nDB_PASSWORD=hunter2hunter2",
    "notes.txt": "nsec1vl029mgpspedva04g90vltkh6fvh240zqtv9k0t9af8935ke9laqsnlfe5",
    "config/signer.txt": `bunker://${HEX_B}?relay=wss://relay.example.com&secret=a1b2c3d4`,
  };
  for (let i = 1; i <= 240; i++) {
    files[`some/deeply/nested/directory/structure/page-${i}.html`] = `"${HEX_A}"`;
  }
  const groups = groupFindings(scanFiles(files));

  for (const width of [60, 80, 120, 200]) {
    await t.step(`renders exactly one line per group within ${width} columns`, () => {
      const lines = formatGroupLines(groups, width);
      assertEquals(lines.length, groups.length);
      for (const line of lines) {
        assertEquals(line.includes("\n"), false);
        assertEquals(plain(line).length <= width, true, `${plain(line).length} > ${width}`);
      }
    });
  }

  await t.step("shows partially redacted values, never the full secret", () => {
    const text = formatGroupLines(groups, 200).map(plain).join("\n");
    assertEquals(text.includes("nsec1vl029m…fe5"), true);
    assertEquals(text.includes("API_KEY=dem…"), true);
    assertEquals(text.includes("DB_PASSWORD=hu…"), true);
    assertEquals(text.includes("bunker://9f86d0…"), true);
    assertEquals(text.includes("hunter2hunter2"), false);
    assertEquals(text.includes("a1b2c3d4"), false);
    assertEquals(text.includes(HEX_A), false);
  });

  await t.step("summarises repeated locations", () => {
    const hexLine = plain(
      formatGroupLines(groups, 200).find((line) => line.includes("+239 more"))!,
    );
    assertEquals(hexLine.includes("240 files"), true);
    assertEquals(hexLine.includes("page-1.html:1 +239 more"), true);
  });
});

Deno.test("formatFindings", async (t) => {
  const files: Record<string, string> = {};
  for (let i = 1; i <= 30; i++) files[`assets/chunk-${i}.js`] = `"${HEX_B}"`;
  const findings = scanFiles(files);

  await t.step("default view is one line per group", () => {
    assertEquals(formatFindings(findings).length, 1);
  });

  await t.step("verbose view lists locations under each group, capped", () => {
    const lines = formatFindings(findings, { verbose: true, width: 120 }).map(plain);
    assertEquals(lines.length, 1 + 20 + 1);
    assertEquals(lines[1].trim(), "assets/chunk-1.js:1");
    assertEquals(lines[21].trim(), "… 10 more");
  });

  await t.step("returns empty array for no findings", () => {
    assertEquals(formatFindings([]).length, 0);
  });
});

Deno.test("formatSummary", async (t) => {
  await t.step("headline counts distinct items, not occurrences", () => {
    const findings = [
      finding({ filePath: "a.html", matchFingerprint: "x" }),
      finding({ filePath: "b.html", matchFingerprint: "x" }),
      finding({ filePath: "c.html", matchFingerprint: "x" }),
    ];
    const text = plain(formatSummary({ ...result(findings), filesSkipped: 3 }).join("\n"));
    assertEquals(text.includes("1 thing to review"), true);
    assertEquals(text.includes("280 files scanned (3 binary skipped)"), true);
    assertEquals(text.includes("medium level"), true);
    assertEquals(text.includes("19ms"), true);
  });

  await t.step("clean scan", () => {
    const text = plain(formatSummary(result([])).join("\n"));
    assertEquals(text.includes("No secrets found"), true);
  });
});

Deno.test("formatVerdict", async (t) => {
  await t.step("explains each kind of group in plain language", () => {
    const groups = groupFindings([
      finding({ patternId: "nsec-key", severity: "high", matchFingerprint: "1" }),
      finding({ filePath: "a.html", matchFingerprint: "2" }),
      finding({ filePath: ".env", line: 0, patternId: "dotenv-file", matchPreview: ".env" }),
    ]);
    const text = formatVerdict(groups).map(plain).join("\n");
    assertEquals(text.includes("1 looks like a real secret — remove it before deploying"), true);
    const deployText = formatVerdict(groups, "deploy").map(plain).join("\n");
    assertEquals(deployText.includes("add the files to .nsyte-ignore"), true);
    assertEquals(text.includes("1 may be a secret — 64-char hex is usually a hash"), true);
    assertEquals(text.includes("1 file has a sensitive name"), true);
  });
});

Deno.test("displayScanReport", async (t) => {
  async function capture(fn: () => Promise<unknown>): Promise<string[]> {
    const original = console.log;
    const lines: string[] = [];
    console.log = (...args: unknown[]) => lines.push(plain(args.join(" ")));
    try {
      await fn();
    } finally {
      console.log = original;
    }
    return lines;
  }

  const many = Array.from(
    { length: 14 },
    (_, i) => finding({ filePath: `f${i}.js`, matchFingerprint: `v${i}` }),
  );

  await t.step("caps the list and prints a non-blocking hint when not interactive", async () => {
    const lines = await capture(() =>
      displayScanReport(result(many), { interactive: false, width: 100 })
    );
    const rows = lines.filter((line) => line.startsWith("  MED"));
    assertEquals(rows.length, MAX_VISIBLE_GROUPS);
    assertEquals(lines.some((line) => line.includes("4 more — run with -v")), true);
  });

  await t.step("never hides high-severity groups", async () => {
    const highs = Array.from({ length: 12 }, (_, i) =>
      finding({
        filePath: `k${i}.txt`,
        patternId: "nsec-key",
        severity: "high",
        matchFingerprint: `h${i}`,
      }));
    const lines = await capture(() =>
      displayScanReport(result([...highs, ...many]), { interactive: false, width: 100 })
    );
    assertEquals(lines.filter((line) => line.startsWith("  HIGH")).length, 12);
  });

  await t.step(
    "keeps sensitive filenames and unreadable files outside the cap",
    async () => {
      const files = scanFiles({
        ".env": "",
        "certs/key.pem": "",
        "credentials.json": "",
      });
      const unreadable = finding({
        filePath: "private.txt",
        line: 0,
        patternId: "unreadable-file",
      });
      const lines = await capture(() =>
        displayScanReport(result([...many, ...files, unreadable]), {
          interactive: false,
          width: 100,
        })
      );
      assertEquals(
        lines.filter((line) => line.startsWith("  MED")).length,
        MAX_VISIBLE_GROUPS,
      );
      assertEquals(lines.filter((line) => line.startsWith("  FILE")).length, 4);
      assertEquals(
        lines.some((line) => line.includes("4 more — run with -v")),
        true,
      );
    },
  );

  await t.step(
    "uses the default report width when a terminal reports zero columns",
    async () => {
      using _terminal = stub(Deno.stdout, "isTerminal", () => true);
      using _size = stub(Deno, "consoleSize", () => ({ columns: 0, rows: 0 }));
      const lines = await capture(() => displayScanReport(result(many), { interactive: false }));
      assertEquals(lines.some((line) => line.endsWith("f0.js:1")), true);
    },
  );

  await t.step("does not collapse when only one group would be hidden", async () => {
    const lines = await capture(() =>
      displayScanReport(result(many.slice(0, 11)), { interactive: false, width: 100 })
    );
    assertEquals(lines.filter((line) => line.startsWith("  MED")).length, 11);
    assertEquals(lines.some((line) => line.includes("more —")), false);
  });

  await t.step("verbose shows every group", async () => {
    const lines = await capture(() =>
      displayScanReport(result(many), { verbose: true, interactive: false, width: 100 })
    );
    assertEquals(lines.filter((line) => line.startsWith("  MED")).length, 14);
  });

  await t.step("quiet shows summary and verdict only", async () => {
    const lines = await capture(() =>
      displayScanReport(result(many), { quiet: true, interactive: false, width: 100 })
    );
    assertEquals(lines.some((line) => line.startsWith("  MED ")), false);
    assertEquals(lines.some((line) => line.includes("14 things to review")), true);
    assertEquals(lines.some((line) => line.includes("14 may be secrets")), true);
  });
});

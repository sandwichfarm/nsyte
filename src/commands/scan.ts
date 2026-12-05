import { colors } from "@cliffy/ansi/colors";
import { basename, extname, normalize } from "@std/path";
import nsyte from "./root.ts";
import { getDisplayManager } from "../lib/display-mode.ts";
import {
  scanDirectory,
  type ScanFinding,
  type ScanLevel,
  type ScanResult,
} from "../lib/scanner/mod.ts";

/** Number of value groups shown by default, before accounting for high severity. */
export const MAX_VISIBLE_GROUPS = 10;

/** Maximum number of locations listed under a group in verbose mode. */
const MAX_VERBOSE_LOCATIONS = 20;

/** Fallback width when the terminal width is unavailable. */
const DEFAULT_WIDTH = 80;

/** Whether a group describes a secret-looking value or a file that was flagged by name. */
type GroupKind = "value" | "file" | "unreadable";

/**
 * Findings that share a pattern and an identical matched value (or, for
 * filename findings, the same pattern), collected across every file.
 */
export interface FindingGroup {
  kind: GroupKind;
  patternId: string;
  severity: ScanFinding["severity"];
  /** Short human-readable label, e.g. "64-char hex" */
  label: string;
  /** Partially redacted value, or the flagged filename(s) */
  value: string;
  /** Unique `file:line` (or `file`) locations, in natural order */
  locations: string[];
  /** Number of distinct files the group appears in */
  fileCount: number;
}

const SHORT_LABELS: Record<string, string> = {
  "nsec-key": "Nostr private key",
  "nbunksec": "Bunker secret",
  "bunker-url": "Bunker URL",
  "hex-64": "64-char hex",
  "env-secret": "Secret assignment",
  "pem-private-key": "PEM private key",
  "high-entropy": "Random-looking string",
  "dotenv-file": ".env file",
  "pem-file": "Key / certificate file",
  "credentials-file": "Credentials file",
  "unreadable-file": "Unreadable file",
};

const SEVERITY_RANK: Record<ScanFinding["severity"], number> = {
  high: 0,
  medium: 1,
  warning: 2,
  low: 3,
};

const KIND_RANK: Record<GroupKind, number> = { value: 0, file: 1, unreadable: 2 };
const locationOrder = new Intl.Collator("en", { numeric: true });

function groupKind(finding: ScanFinding): GroupKind {
  if (finding.patternId === "unreadable-file") return "unreadable";
  return finding.line === 0 ? "file" : "value";
}

function plural(count: number, singular: string, pluralForm = `${singular}s`): string {
  return `${count} ${count === 1 ? singular : pluralForm}`;
}

/**
 * Describe the files in a filename-only group: the shared filename,
 * or the distinct extensions when the names differ (e.g. `*.pem, *.key`).
 */
function describeFiles(filePaths: Set<string>): string {
  const names = [...new Set(Array.from(filePaths, (path) => basename(path)))];
  if (names.length === 1) return names[0];
  const extensions = [...new Set(names.map((name) => extname(name)).filter(Boolean))];
  if (extensions.length > 0 && extensions.length < names.length) {
    return extensions.map((ext) => `*${ext}`).join(", ");
  }
  return names.join(", ");
}

/**
 * Group findings so that the same value found in many files is reported once.
 *
 * - Value findings group by pattern + fingerprint.
 * - PEM headers group by location because a header cannot identify a key.
 * - Filename findings (line 0) group by pattern.
 *
 * Groups are ordered so the most likely real secrets come first: by kind
 * (values, then filenames, then unreadable files), by severity, and then by
 * how widely the value is repeated (a value in 240 files is most likely a
 * hash or public id, so it sorts last).
 */
export function groupFindings(findings: ScanFinding[]): FindingGroup[] {
  const groups = new Map<
    string,
    {
      group: FindingGroup;
      files: Set<string>;
      locations: Set<string>;
      order: number;
    }
  >();

  findings.forEach((finding, index) => {
    const kind = groupKind(finding);
    const identity = finding.patternId === "pem-private-key"
      ? `${finding.filePath}:${finding.line}`
      : kind === "value"
      ? finding.matchFingerprint ?? finding.redactedMatch ?? finding.matchPreview
      : "";
    const key = `${finding.patternId}\u0000${identity}`;
    let entry = groups.get(key);
    if (!entry) {
      entry = {
        group: {
          kind,
          patternId: finding.patternId,
          severity: finding.severity,
          label: SHORT_LABELS[finding.patternId] ?? finding.patternName,
          value: finding.redactedMatch ?? finding.matchPreview,
          locations: [],
          fileCount: 0,
        },
        files: new Set(),
        locations: new Set(),
        order: index,
      };
      groups.set(key, entry);
    }
    const location = finding.line > 0 ? `${finding.filePath}:${finding.line}` : finding.filePath;
    entry.locations.add(location);
    entry.files.add(finding.filePath);
  });

  return [...groups.values()]
    .map(({ group, files, locations, order }) => {
      group.fileCount = files.size;
      group.locations = [...locations].sort(locationOrder.compare);
      if (group.kind === "file") group.value = describeFiles(files);
      if (group.kind === "unreadable") group.value = "could not be read";
      return { group, order };
    })
    .sort((a, b) =>
      KIND_RANK[a.group.kind] - KIND_RANK[b.group.kind] ||
      SEVERITY_RANK[a.group.severity] - SEVERITY_RANK[b.group.severity] ||
      a.group.fileCount - b.group.fileCount ||
      a.order - b.order
    )
    .map(({ group }) => group);
}

/** Shorten text to `max` columns, ending with an ellipsis. */
function truncateEnd(text: string, max: number): string {
  if (text.length <= max) return text;
  if (max <= 1) return "…".slice(0, max);
  return text.slice(0, max - 1) + "…";
}

/** Shorten a path to `max` columns, keeping its end (the file name and line). */
function truncateStart(text: string, max: number): string {
  if (text.length <= max) return text;
  if (max <= 1) return "…".slice(0, max);
  return "…" + text.slice(text.length - (max - 1));
}

/** Describe where a group was found, fitted into `max` columns. */
function formatWhere(locations: string[], max: number): string {
  if (locations.length === 0) return "";
  if (locations.length === 2) {
    const both = `${locations[0]}, ${locations[1]}`;
    if (both.length <= max) return both;
  }
  const rest = locations.length - 1;
  const suffix = rest > 0 ? ` +${rest} more` : "";
  return truncateStart(locations[0], Math.max(1, max - suffix.length)) + suffix;
}

function severityTag(group: FindingGroup): string {
  if (group.kind !== "value") return colors.dim("FILE");
  switch (group.severity) {
    case "high":
      return colors.red("HIGH");
    case "medium":
      return colors.yellow("MED ");
    case "warning":
      return colors.yellow("WARN");
    default:
      return colors.dim("LOW ");
  }
}

function labelColor(group: FindingGroup): (text: string) => string {
  if (group.kind !== "value") return (text) => text;
  if (group.severity === "high") return colors.red;
  if (group.severity === "low") return colors.dim;
  return colors.yellow;
}

/**
 * Format groups as aligned rows, exactly one terminal line each.
 * Columns: severity · label · redacted value · file count · locations.
 */
export function formatGroupLines(groups: FindingGroup[], width = DEFAULT_WIDTH): string[] {
  if (groups.length === 0) return [];
  const counts = groups.map((group) => plural(group.fileCount, "file"));
  let labelWidth = Math.min(22, Math.max(...groups.map((group) => group.label.length)));
  let valueWidth = Math.min(24, Math.max(...groups.map((group) => group.value.length)));
  let countWidth = Math.max(...counts.map((count) => count.length));
  const fixed = () =>
    2 + 4 + 2 + labelWidth + 2 + valueWidth + 2 + (countWidth ? countWidth + 2 : 0);

  // On narrow terminals, give the locations column room: first drop the file-count
  // column (the "+N more" suffix already conveys it), then shrink value and label.
  const minWhere = 26;
  if (width - fixed() < minWhere) countWidth = 0;
  while (width - fixed() < minWhere && valueWidth > 14) valueWidth--;
  while (width - fixed() < minWhere && labelWidth > 12) labelWidth--;
  const whereWidth = Math.max(1, width - fixed());

  return groups.map((group, index) => {
    const label = truncateEnd(group.label, labelWidth).padEnd(labelWidth);
    const value = truncateEnd(group.value, valueWidth).padEnd(valueWidth);
    const count = countWidth ? `${colors.dim(counts[index].padEnd(countWidth))}  ` : "";
    const where = formatWhere(group.locations, whereWidth);
    return `  ${severityTag(group)}  ${labelColor(group)(label)}  ${value}  ${count}${where}`;
  });
}

/**
 * Format findings as grouped rows.
 * Verbose mode lists each group's locations underneath it.
 */
export function formatFindings(
  findings: ScanFinding[],
  options: { verbose?: boolean; width?: number } = {},
): string[] {
  return formatFindingGroups(groupFindings(findings), options);
}

function formatFindingGroups(
  groups: FindingGroup[],
  { verbose = false, width = DEFAULT_WIDTH }: {
    verbose?: boolean;
    width?: number;
  },
): string[] {
  const rows = formatGroupLines(groups, width);
  if (!verbose) return rows;

  return groups.flatMap((group, index) => {
    if (group.locations.length < 2) return [rows[index]];
    const shown = group.locations.slice(0, MAX_VERBOSE_LOCATIONS);
    const extra = group.locations.length - shown.length;
    return [
      rows[index],
      ...shown.map((location) => colors.dim(`          ${truncateStart(location, width - 10)}`)),
      ...(extra > 0 ? [colors.dim(`          … ${extra} more`)] : []),
    ];
  });
}

/**
 * One-line scan header: what needs review, plus scan statistics.
 */
export function formatSummary(
  result: ScanResult,
  groupCount = groupFindings(result.findings).length,
): string[] {
  const skipped = result.filesSkipped > 0 ? ` (${result.filesSkipped} binary skipped)` : "";
  const stats = colors.dim(
    ` · ${
      plural(result.filesScanned, "file")
    } scanned${skipped} · ${result.scanLevel} level · ${result.duration}ms`,
  );
  const headline = groupCount === 0
    ? colors.green("No secrets found")
    : colors.bold(`${plural(groupCount, "thing")} to review`);
  return [`  ${headline}${stats}`];
}

/**
 * Plain-language verdict explaining what the groups mean and what to do.
 */
export function formatVerdict(
  groups: FindingGroup[],
  context: "scan" | "deploy" = "scan",
): string[] {
  const values = groups.filter((group) => group.kind === "value");
  const likely = values.filter((group) => group.severity === "high").length;
  const maybe = values.length - likely;
  const flaggedFiles = new Set(
    groups.filter((group) => group.kind === "file").flatMap((group) => group.locations),
  ).size;
  const unreadable = groups
    .filter((group) => group.kind === "unreadable")
    .reduce((total, group) => total + group.fileCount, 0);

  const lines: string[] = [];
  if (likely > 0) {
    lines.push(
      `  ${
        colors.red(likely === 1 ? "1 looks like a real secret" : `${likely} look like real secrets`)
      } — remove ${likely === 1 ? "it" : "them"} ${
        context === "deploy" ? "or add the files to .nsyte-ignore." : "before deploying."
      }`,
    );
  }
  if (maybe > 0) {
    const hasHex = values.some((group) => group.patternId === "hex-64");
    const hasEntropy = values.some((group) => group.patternId === "high-entropy");
    const hint = hasHex
      ? "64-char hex is usually a hash, pubkey or event id."
      : hasEntropy
      ? "long random-looking strings are often bundled hashes or ids."
      : "check whether they are real credentials.";
    lines.push(
      `  ${colors.yellow(maybe === 1 ? "1 may be a secret" : `${maybe} may be secrets`)} — ${hint}`,
    );
  }
  if (flaggedFiles > 0) {
    lines.push(
      `  ${
        colors.dim(
          `${plural(flaggedFiles, "file")} ${flaggedFiles === 1 ? "has a" : "have"} sensitive name${
            flaggedFiles === 1 ? "" : "s"
          }`,
        )
      } — check ${flaggedFiles === 1 ? "it is" : "they are"} meant to be public.`,
    );
  }
  if (unreadable > 0) {
    lines.push(
      `  ${
        colors.dim(`${plural(unreadable, "file")} could not be read`)
      } — the scan is incomplete for ${unreadable === 1 ? "it" : "them"}.`,
    );
  }
  return lines;
}

/** Terminal width, or a fixed fallback if the width is unavailable. */
function getOutputWidth(): number {
  try {
    if (Deno.stdout.isTerminal()) {
      const { columns } = Deno.consoleSize();
      if (columns > 0) return columns;
    }
  } catch {
    // Fall through to the default width
  }
  return DEFAULT_WIDTH;
}

/** Whether a single keypress can be read without blocking a script or CI job. */
function canReadKeypress(): boolean {
  if (getDisplayManager().isNonInteractive() || Deno.env.get("CI")) return false;
  try {
    return Deno.stdin.isTerminal() && Deno.stdout.isTerminal();
  } catch {
    return false;
  }
}

/**
 * Show the "press e to expand" footer and wait for one key.
 * Returns true if the user asked to see the hidden groups.
 */
async function promptExpand(hiddenCount: number): Promise<boolean> {
  const encoder = new TextEncoder();
  await Deno.stdout.write(encoder.encode(
    `  ${colors.dim(`… ${hiddenCount} more`)}  ${colors.inverse(" e ")} ${
      colors.dim("show all   any other key: continue")
    }`,
  ));

  const buffer = new Uint8Array(8);
  let key: number | null = null;
  Deno.stdin.setRaw(true);
  try {
    const bytesRead = await Deno.stdin.read(buffer);
    key = bytesRead ? buffer[0] : null;
  } finally {
    Deno.stdin.setRaw(false);
    await Deno.stdout.write(encoder.encode("\r\x1b[2K"));
  }

  if (key === 0x03) {
    // Ctrl+C while in raw mode
    Deno.exit(130);
  }
  return key === 0x65 || key === 0x45; // "e" or "E"
}

/**
 * Options for {@link displayScanReport}.
 */
export interface ScanReportOptions {
  /** Show the header and verdict only */
  quiet?: boolean;
  /** List every group, with each group's locations */
  verbose?: boolean;
  /** Allow waiting for a keypress to expand collapsed groups (default true; still requires a TTY) */
  interactive?: boolean;
  /** Override the output width (defaults to the terminal width, or 80) */
  width?: number;
  /** Which command is reporting; tailors the advice in the verdict */
  context?: "scan" | "deploy";
}

/**
 * Display the scan report and return its groups for callers that need the counts.
 *
 * High-severity, filename and unreadable-file groups are always shown in the
 * default list. An interactive terminal waits for one key when other groups
 * are hidden. In other modes the report prints a hint to rerun with `-v`.
 */
export async function displayScanReport(
  result: ScanResult,
  options: ScanReportOptions = {},
): Promise<FindingGroup[]> {
  const { quiet = false, verbose = false, interactive = true } = options;
  const width = options.width ?? getOutputWidth();
  const groups = groupFindings(result.findings);

  console.log("");
  for (const line of formatSummary(result, groups.length)) console.log(line);

  if (groups.length === 0) {
    console.log("");
    return groups;
  }

  if (!quiet) {
    console.log("");
    if (verbose) {
      for (
        const line of formatFindingGroups(groups, { verbose: true, width })
      ) {
        console.log(line);
      }
    } else {
      const rows = formatGroupLines(groups, width);
      const values = groups.filter((group) => group.kind === "value");
      const highCount = values.filter((group) => group.severity === "high").length;
      let visible = Math.max(MAX_VISIBLE_GROUPS, highCount);
      // Hiding a single row saves nothing; just show it.
      if (values.length - visible <= 1) visible = values.length;

      for (const line of rows.slice(0, visible)) console.log(line);
      for (const line of rows.slice(values.length)) console.log(line);
      const hidden = rows.slice(visible, values.length);
      if (hidden.length > 0) {
        if (
          interactive && canReadKeypress() && await promptExpand(hidden.length)
        ) {
          for (const line of hidden) console.log(line);
        } else {
          console.log(
            colors.dim(
              `  … ${hidden.length} more — run with -v to list everything`,
            ),
          );
        }
      }
    }
  }

  console.log("");
  for (const line of formatVerdict(groups, options.context)) console.log(line);
  console.log("");
  return groups;
}

/**
 * Register the scan command
 */
export function registerScanCommand(): void {
  nsyte
    .command("scan")
    .description("Scan directory for secrets before deploying")
    .arguments("[folder:string]")
    .option(
      "--scan-level <level:string>",
      "Scan sensitivity level (low, medium, high)",
      { default: "medium" },
    )
    .option("-q, --quiet", "Show the summary only, without the list of findings", {
      default: false,
    })
    .option("-v, --verbose", "List every finding, with all the places each one appears", {
      default: false,
    })
    .action(
      async (
        options: { scanLevel: string; quiet: boolean; verbose: boolean },
        folder?: string,
      ) => {
        const targetDir = normalize(folder || ".");
        const level = validateScanLevel(options.scanLevel);

        console.log(
          colors.cyan(
            `Scanning ${targetDir} for secrets (${level} level)...`,
          ),
        );

        const result = await scanDirectory(targetDir, {
          level,
          verbose: options.verbose,
        });

        await displayScanReport(result, {
          quiet: options.quiet,
          verbose: options.verbose,
        });

        // Exit code 1 if findings, 0 if clean (D-10)
        if (result.findings.length > 0) {
          Deno.exit(1);
        }
      },
    )
    .error((error) => {
      console.error(colors.red(`Error scanning for secrets: ${error.message}`));
      Deno.exit(1);
    });
}

/**
 * Validate and normalize the scan level string.
 * Defaults to "medium" for invalid input.
 */
function validateScanLevel(input: string): ScanLevel {
  const level = input.toLowerCase();
  if (level === "low" || level === "medium" || level === "high") {
    return level;
  }
  console.log(
    colors.yellow(`Unknown scan level "${input}", defaulting to "medium".`),
  );
  return "medium";
}

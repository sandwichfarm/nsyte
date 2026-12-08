import { basename } from "@std/path";
import { expandGlob } from "@std/fs/expand-glob";
import { normalize, relative } from "@std/path";
import {
  BUNKER_URL_PATTERN,
  getPatternsForLevel,
  getSuspiciousFilenamesForLevel,
  SECRET_ASSIGNMENT_PATTERN,
} from "./patterns.ts";
import { shouldSkipFile } from "./filter.ts";
import type { ScanFileEntry, ScanFinding, ScanLevel, ScanOptions, ScanResult } from "./types.ts";

/**
 * Truncate a matched string for safe display.
 * NEVER shows the full secret — only first 4 chars + "..."
 */
export function createMatchPreview(match: string): string {
  if (match.length <= 4) return match.slice(0, 2) + "...";
  return match.slice(0, 4) + "...";
}

/** Prefixes that identify a secret's type but are not themselves secret. */
const PUBLIC_PREFIXES = ["nbunksec1", "nsec1"];

/**
 * Reveal a small, length-scaled slice of a secret value.
 * Short values reveal at most a character or two; values under 5 chars reveal nothing.
 * Long values (32+) also reveal a short tail so distinct values can be told apart.
 */
export function redactValue(value: string, keepTail = true): string {
  const length = value.length;
  if (length < 5) return "…";
  const head = Math.min(6, Math.floor(length / 6)) || 1;
  const tail = keepTail && length >= 32 ? Math.min(4, Math.floor(length / 16)) : 0;
  return value.slice(0, head) + "…" + (tail > 0 ? value.slice(-tail) : "");
}

function redactAssignment(assignment: Record<string, string>): string {
  const { prefix, quote, openingQuote, quotedValue, unquotedValue } = assignment;
  return prefix + (quote ?? openingQuote) + redactValue(quotedValue ?? unquotedValue, false);
}

function bunkerAddress(url: string): string {
  return url.split(/[?#]/, 1)[0];
}

/**
 * Build a partially redacted, display-safe version of a pattern match.
 * Keeps non-secret context (key names, bech32 prefixes, PEM headers) readable
 * and redacts only the secret part.
 */
export function redactMatch(patternId: string, match: string): string {
  switch (patternId) {
    case "pem-private-key":
      // The PEM header itself is not secret
      return match;
    case "bunker-url": {
      // Never reveal the tail: the query string carries the secret
      const body = bunkerAddress(match).slice("bunker://".length);
      return "bunker://" + redactValue(body, false);
    }
    case "env-secret": {
      const assignment = SECRET_ASSIGNMENT_PATTERN.exec(match)?.groups;
      return assignment ? redactAssignment(assignment) : redactValue(match, false);
    }
  }
  for (const prefix of PUBLIC_PREFIXES) {
    if (match.startsWith(prefix)) return prefix + redactValue(match.slice(prefix.length));
  }
  return redactValue(match);
}

/**
 * Fingerprint a match so identical values can be grouped across files.
 * cyrb53 — a fast, non-cryptographic 53-bit hash. Never displayed or logged.
 */
export function fingerprintMatch(patternId: string, match: string): string {
  const input = `${patternId}\0${match}`;
  let h1 = 0xdeadbeef;
  let h2 = 0x41c6ce57;
  for (let i = 0; i < input.length; i++) {
    const ch = input.charCodeAt(i);
    h1 = Math.imul(h1 ^ ch, 2654435761);
    h2 = Math.imul(h2 ^ ch, 1597334677);
  }
  h1 = Math.imul(h1 ^ (h1 >>> 16), 2246822507) ^ Math.imul(h2 ^ (h2 >>> 13), 3266489909);
  h2 = Math.imul(h2 ^ (h2 >>> 16), 2246822507) ^ Math.imul(h1 ^ (h1 >>> 13), 3266489909);
  return (4294967296 * (2097151 & h2) + (h1 >>> 0)).toString(36);
}

/**
 * Create the finding fields derived from a matched string.
 */
function matchFields(patternId: string, match: RegExpExecArray) {
  const text = match[0];
  const assignment = patternId === "env-secret" ? match.groups : undefined;
  const identity = assignment
    ? `${assignment.key}\0${assignment.quotedValue ?? assignment.unquotedValue}`
    : text;
  return {
    matchPreview: createMatchPreview(text),
    redactedMatch: assignment ? redactAssignment(assignment) : redactMatch(patternId, text),
    matchFingerprint: fingerprintMatch(patternId, identity),
  };
}

/**
 * Calculate Shannon entropy of a string.
 * Used for high-level scan to detect high-entropy strings.
 * Returns bits per character.
 */
export function shannonEntropy(str: string): number {
  if (str.length === 0) return 0;
  const freq = new Map<string, number>();
  for (const char of str) {
    freq.set(char, (freq.get(char) || 0) + 1);
  }
  let entropy = 0;
  for (const count of freq.values()) {
    const p = count / str.length;
    entropy -= p * Math.log2(p);
  }
  return entropy;
}

/**
 * Scan a single file's content for secret patterns.
 *
 * @param filePath - Relative file path (for display and filename checks)
 * @param content - File text content
 * @param level - Scan level
 * @returns Array of findings for this file
 */
export function scanContent(
  filePath: string,
  content: string,
  level: ScanLevel = "medium",
): ScanFinding[] {
  const findings: ScanFinding[] = [];
  const patterns = getPatternsForLevel(level).map((pattern) => ({
    ...pattern,
    regex: new RegExp(
      pattern.regex.source,
      pattern.regex.global ? pattern.regex.flags : pattern.regex.flags + "g",
    ),
  }));
  const bunkerUrls = new RegExp(BUNKER_URL_PATTERN.source, "g");
  const filenamePatterns = getSuspiciousFilenamesForLevel(level);

  // Check suspicious filenames
  const filename = basename(filePath);
  for (const fp of filenamePatterns) {
    if (fp.pattern.test(filename)) {
      findings.push({
        filePath,
        line: 0, // Filename match, not a line match
        patternId: fp.id,
        patternName: fp.name,
        severity: fp.severity,
        matchPreview: filename,
        redactedMatch: filename,
      });
    }
  }

  // Scan content line-by-line
  const lines = content.split("\n");
  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    // URL findings already cover their credentials. Other patterns could
    // otherwise reveal pieces of the query string in their own previews.
    const text = line.replace(bunkerUrls, bunkerAddress);
    const assignments: Array<{ start: number; end: number }> = [];

    for (const { id, name, severity, regex } of patterns) {
      const input = id === "bunker-url" ? line : text;
      let nextAssignment = 0;
      let match: RegExpExecArray | null;
      while ((match = regex.exec(input)) !== null) {
        if (id === "high-entropy") {
          while (
            nextAssignment < assignments.length && assignments[nextAssignment].end <= match.index
          ) {
            nextAssignment++;
          }
          // More specific assignment findings use prefix-only redaction.
          const assignment = assignments[nextAssignment];
          if (assignment && assignment.start < regex.lastIndex) continue;
          if (shannonEntropy(match[0]) <= 4.5) continue;
        }
        if (id === "env-secret" && level === "high") {
          assignments.push({ start: match.index, end: regex.lastIndex });
        }
        findings.push({
          filePath,
          line: i + 1,
          patternId: id,
          patternName: name,
          severity,
          ...matchFields(id, match),
        });
        // Prevent infinite loop on zero-length matches
        if (match[0].length === 0) regex.lastIndex++;
      }
    }
  }

  return findings;
}

/**
 * Scan a list of files for secrets.
 * Used by deploy integration where the file list is already available.
 *
 * @param files - Array of file entries with relative and absolute paths
 * @param options - Scan options (level, verbose)
 * @returns Aggregated scan result
 */
export async function scanFileList(
  files: ScanFileEntry[],
  options: ScanOptions = {},
): Promise<ScanResult> {
  const level: ScanLevel = options.level || "medium";
  const startTime = Date.now();
  const allFindings: ScanFinding[] = [];
  let filesScanned = 0;
  let filesSkipped = 0;

  for (const file of files) {
    // Check if binary
    if (await shouldSkipFile(file.path, file.absolutePath)) {
      filesSkipped++;
      continue;
    }

    // Read and scan content
    try {
      const content = await Deno.readTextFile(file.absolutePath);
      const findings = scanContent(file.path, content, level);
      allFindings.push(...findings);
      filesScanned++;
    } catch {
      // File unreadable — record as a warning finding so users know the scan was incomplete
      filesSkipped++;
      allFindings.push({
        filePath: file.path,
        line: 0,
        patternId: "unreadable-file",
        patternName: "Unreadable file",
        severity: "low",
        matchPreview: "(file could not be read — scan incomplete for this file)",
      });
    }
  }

  return {
    findings: allFindings,
    filesScanned,
    filesSkipped,
    scanLevel: level,
    duration: Date.now() - startTime,
  };
}

/**
 * Scan a directory for secrets.
 * Used by the standalone `nsyte scan` command.
 *
 * @param dirPath - Directory path to scan
 * @param options - Scan options (level, verbose)
 * @returns Aggregated scan result
 */
export async function scanDirectory(
  dirPath: string,
  options: ScanOptions = {},
): Promise<ScanResult> {
  const normalizedDir = normalize(dirPath).replace(/\/$/, "");
  const files: ScanFileEntry[] = [];

  for await (
    const entry of expandGlob("**/*", {
      root: normalizedDir,
      includeDirs: false,
      extended: true,
      globstar: true,
    })
  ) {
    const relativePath = relative(normalizedDir, entry.path);
    files.push({
      path: relativePath,
      absolutePath: entry.path,
    });
  }

  return scanFileList(files, options);
}

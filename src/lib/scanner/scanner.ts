import { basename } from "@std/path";
import { expandGlob } from "@std/fs/expand-glob";
import { normalize, relative } from "@std/path";
import { getPatternsForLevel, getSuspiciousFilenamesForLevel } from "./patterns.ts";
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
      const body = match.slice("bunker://".length).split("?")[0];
      return "bunker://" + redactValue(body, false);
    }
    case "env-secret": {
      // Keep the key and any opening quote; redact only the value itself, which
      // ends at the first quote or delimiter. Scaling the reveal to the whole
      // regex span (e.g. `"hunter2",user:"bob"`) would expose short secrets.
      const assignment = match.match(/^(.*?[=:]\s*["'`]?)(.*)$/);
      if (!assignment) return redactValue(match, false);
      const value = assignment[2].split(/["'`,;#&)}\]<>\s]/)[0];
      return assignment[1] + redactValue(value, false);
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
 * Widen an env-style match to the full variable name for display and grouping,
 * e.g. a `PASSWORD=…` match inside `DB_PASSWORD=…` becomes `DB_PASSWORD=…`.
 */
function displayMatch(patternId: string, line: string, match: RegExpExecArray): string {
  if (patternId !== "env-secret") return match[0];
  let start = match.index;
  while (start > 0 && /[A-Za-z0-9_]/.test(line[start - 1])) start--;
  return line.slice(start, match.index) + match[0];
}

/**
 * Create the finding fields derived from a matched string.
 */
function matchFields(patternId: string, match: string) {
  return {
    matchPreview: createMatchPreview(match),
    redactedMatch: redactMatch(patternId, match),
    matchFingerprint: fingerprintMatch(patternId, match),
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
  const patterns = getPatternsForLevel(level);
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

    for (const pattern of patterns) {
      // For high-entropy pattern, use Shannon entropy check instead of just regex
      if (pattern.id === "high-entropy") {
        // Find all long strings on this line
        const longStringRegex = /[A-Za-z0-9+/=_-]{40,}/g;
        let match;
        while ((match = longStringRegex.exec(line)) !== null) {
          const entropy = shannonEntropy(match[0]);
          // Threshold: > 4.5 bits/char indicates likely random/secret data
          if (entropy > 4.5) {
            findings.push({
              filePath,
              line: i + 1,
              patternId: pattern.id,
              patternName: pattern.name,
              severity: pattern.severity,
              ...matchFields(pattern.id, match[0]),
            });
          }
        }
        continue;
      }

      // Standard regex pattern matching — loop to catch all matches per line
      const regex = new RegExp(
        pattern.regex.source,
        pattern.regex.flags.includes("g") ? pattern.regex.flags : pattern.regex.flags + "g",
      );
      let match: RegExpExecArray | null;
      while ((match = regex.exec(line)) !== null) {
        findings.push({
          filePath,
          line: i + 1,
          patternId: pattern.id,
          patternName: pattern.name,
          severity: pattern.severity,
          ...matchFields(pattern.id, displayMatch(pattern.id, line, match)),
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

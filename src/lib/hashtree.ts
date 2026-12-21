/**
 * Zero-dependency canonical Hashtree directory/fanout manifest encoder
 * matching https://github.com/mmalmi/hashtree-spec (directory-manifests.md
 * and chunked-files-and-fanout.md).
 */

import { encodeHex } from "@std/encoding/hex";

export const HASHTREE_DIRECTORY_MEDIA_TYPE = "application/vnd.blossom.directory+msgpack";
export const HASHTREE_LINK_BLOB = 0;
export const HASHTREE_LINK_FILE = 1;
export const HASHTREE_LINK_DIR = 2;
export const HASHTREE_LINK_FANOUT = 3;
export const HASHTREE_MAX_LINKS = 174;

export interface HashtreeLink {
  h: string;
  m?: Record<string, string | number>;
  n?: string;
  s: number;
  t: 0 | 1 | 2 | 3;
}

export interface HashtreeManifestNode {
  l: HashtreeLink[];
  t: 1 | 2 | 3;
}

export interface HashtreeBlob {
  sha256: string;
  bytes: Uint8Array<ArrayBuffer>;
  contentType: string;
}

export interface BuiltHashtreeSite {
  rootHash: string;
  blobs: HashtreeBlob[];
}

export interface HashtreeFileInput {
  path: string;
  sha256: string;
  size?: number;
}

const utf8Encoder = new TextEncoder();

function compareUtf8(a: string, b: string): number {
  const ab = utf8Encoder.encode(a);
  const bb = utf8Encoder.encode(b);
  const len = Math.min(ab.length, bb.length);
  for (let i = 0; i < len; i++) {
    if (ab[i] !== bb[i]) return ab[i] - bb[i];
  }
  return ab.length - bb.length;
}

function concatBytes(parts: Uint8Array[]): Uint8Array<ArrayBuffer> {
  let total = 0;
  for (const part of parts) total += part.length;
  const out = new Uint8Array(new ArrayBuffer(total));
  let offset = 0;
  for (const part of parts) {
    out.set(part, offset);
    offset += part.length;
  }
  return out;
}

function encodeUnsignedBigEndian(value: bigint, width: number): Uint8Array {
  const out = new Uint8Array(width);
  let n = value;
  for (let i = width - 1; i >= 0; i--) {
    out[i] = Number(n & 0xffn);
    n >>= 8n;
  }
  return out;
}

function encodeUint(value: number): Uint8Array {
  if (!Number.isSafeInteger(value) || value < 0) {
    throw new Error(`Expected non-negative safe integer, got ${value}`);
  }
  if (value < 128) return new Uint8Array([value]);
  if (value < 256) return new Uint8Array([0xcc, value]);
  if (value < 65536) return new Uint8Array([0xcd, (value >> 8) & 0xff, value & 0xff]);
  if (value < 4294967296) {
    return concatBytes([new Uint8Array([0xce]), encodeUnsignedBigEndian(BigInt(value), 4)]);
  }
  return concatBytes([new Uint8Array([0xcf]), encodeUnsignedBigEndian(BigInt(value), 8)]);
}

function encodeHeader(
  length: number,
  smallLimit: number,
  smallPrefix: number,
  mediumPrefix: number,
  largePrefix: number,
): Uint8Array {
  if (length < smallLimit) return new Uint8Array([smallPrefix + length]);
  if (length < 65536) {
    return concatBytes([
      new Uint8Array([mediumPrefix]),
      encodeUnsignedBigEndian(BigInt(length), 2),
    ]);
  }
  return concatBytes([new Uint8Array([largePrefix]), encodeUnsignedBigEndian(BigInt(length), 4)]);
}

function encodeString(value: string): Uint8Array {
  const bytes = utf8Encoder.encode(value);
  if (bytes.length < 32) return concatBytes([new Uint8Array([0xa0 + bytes.length]), bytes]);
  if (bytes.length < 256) return concatBytes([new Uint8Array([0xd9, bytes.length]), bytes]);
  return concatBytes([encodeHeader(bytes.length, 0, 0, 0xda, 0xdb), bytes]);
}

function hexTo32Bytes(hex: string): Uint8Array {
  if (!/^[0-9a-f]{64}$/.test(hex)) {
    throw new Error(`Expected 64-char lowercase hex SHA-256 hash, got ${JSON.stringify(hex)}`);
  }
  const out = new Uint8Array(32);
  for (let i = 0; i < 32; i++) {
    out[i] = parseInt(hex.slice(i * 2, i * 2 + 2), 16);
  }
  return out;
}

function encodeBin(bytes: Uint8Array): Uint8Array {
  if (bytes.length < 256) return concatBytes([new Uint8Array([0xc4, bytes.length]), bytes]);
  return concatBytes([encodeHeader(bytes.length, 0, 0, 0xc5, 0xc6), bytes]);
}

function encodeArray(items: Uint8Array[]): Uint8Array {
  return concatBytes([encodeHeader(items.length, 16, 0x90, 0xdc, 0xdd), ...items]);
}

function encodeMap(entries: [string, Uint8Array][]): Uint8Array<ArrayBuffer> {
  return concatBytes([
    encodeHeader(entries.length, 16, 0x80, 0xde, 0xdf),
    ...entries.flatMap(([k, v]) => [encodeString(k), v]),
  ]);
}

function encodeMetadata(meta: Record<string, string | number>): Uint8Array {
  const entries = Object.keys(meta)
    .sort(compareUtf8)
    .map((key): [string, Uint8Array] => {
      const value = meta[key];
      if (typeof value === "string") return [key, encodeString(value)];
      return [key, encodeUint(value)];
    });
  return encodeMap(entries);
}

function encodeLink(link: HashtreeLink): Uint8Array {
  const fields: [string, Uint8Array][] = [["h", encodeBin(hexTo32Bytes(link.h))]];
  if (link.m !== undefined) fields.push(["m", encodeMetadata(link.m)]);
  if (link.n !== undefined) fields.push(["n", encodeString(link.n)]);
  fields.push(["s", encodeUint(link.s)]);
  fields.push(["t", encodeUint(link.t)]);
  return encodeMap(fields);
}

/** Encodes a Hashtree manifest node into its canonical MessagePack bytes. */
export function encodeHashtreeManifest(node: HashtreeManifestNode): Uint8Array<ArrayBuffer> {
  const links = node.t === HASHTREE_LINK_DIR
    ? [...node.l].sort((a, b) => compareUtf8(a.n ?? "", b.n ?? ""))
    : node.l;
  return encodeMap([
    ["l", encodeArray(links.map(encodeLink))],
    ["t", encodeUint(node.t)],
  ]);
}

async function sha256Hex(bytes: Uint8Array): Promise<string> {
  const digest = await crypto.subtle.digest("SHA-256", bytes as BufferSource);
  return encodeHex(new Uint8Array(digest));
}

interface DirBuilder {
  files: Map<string, { sha256: string; size: number }>;
  dirs: Map<string, DirBuilder>;
}

function createDirBuilder(): DirBuilder {
  return { files: new Map(), dirs: new Map() };
}

function validateSegment(segment: string): void {
  if (segment.length === 0 || segment === "." || segment === ".." || segment.includes("\0")) {
    throw new Error(`Invalid Hashtree path segment: ${JSON.stringify(segment)}`);
  }
}

/**
 * Builds canonical unencrypted Hashtree directory (`t = 2`) and directory fanout
 * (`t = 3`) manifest blobs for a set of site files.
 */
export async function buildHashtreeDirectoryBlobs(
  files: readonly HashtreeFileInput[],
  maxLinks = HASHTREE_MAX_LINKS,
): Promise<BuiltHashtreeSite> {
  const root = createDirBuilder();

  for (const file of files) {
    const normalized = file.path.replace(/^\/+/, "");
    const segments = normalized.split("/").filter((s) => s.length > 0);
    if (segments.length === 0) continue;

    let current = root;
    for (let i = 0; i < segments.length - 1; i++) {
      const segment = segments[i];
      validateSegment(segment);
      if (current.files.has(segment)) {
        throw new Error(`Path collision between file and directory at segment "${segment}"`);
      }
      let next = current.dirs.get(segment);
      if (!next) {
        next = createDirBuilder();
        current.dirs.set(segment, next);
      }
      current = next;
    }

    const leaf = segments[segments.length - 1];
    validateSegment(leaf);
    if (current.dirs.has(leaf)) {
      throw new Error(`Path collision between directory and file at segment "${leaf}"`);
    }
    current.files.set(leaf, {
      sha256: file.sha256,
      size: typeof file.size === "number" && file.size >= 0 ? file.size : 0,
    });
  }

  const blobMap = new Map<string, HashtreeBlob>();

  async function storeManifest(node: HashtreeManifestNode): Promise<string> {
    const bytes = encodeHashtreeManifest(node);
    const sha256 = await sha256Hex(bytes);
    if (!blobMap.has(sha256)) {
      blobMap.set(sha256, {
        sha256,
        bytes,
        contentType: HASHTREE_DIRECTORY_MEDIA_TYPE,
      });
    }
    return sha256;
  }

  async function finalizeDir(
    dir: DirBuilder,
  ): Promise<{ sha256: string; type: 2 | 3; totalSize: number }> {
    const entries: HashtreeLink[] = [];

    for (const [name, file] of dir.files) {
      entries.push({
        h: file.sha256,
        n: name,
        s: file.size,
        t: HASHTREE_LINK_BLOB,
      });
    }

    for (const [name, subDir] of dir.dirs) {
      const built = await finalizeDir(subDir);
      entries.push({
        h: built.sha256,
        n: name,
        s: built.totalSize,
        t: built.type,
      });
    }

    entries.sort((a, b) => compareUtf8(a.n!, b.n!));
    const totalSize = entries.reduce((sum, entry) => sum + entry.s, 0);

    if (entries.length <= maxLinks) {
      const sha256 = await storeManifest({ l: entries, t: HASHTREE_LINK_DIR });
      return { sha256, type: HASHTREE_LINK_DIR, totalSize };
    }

    // Split large directories into canonical t = 3 fanout layers.
    let level: Array<{
      h: string;
      t: 2 | 3;
      s: number;
      count: number;
      first: string;
      last: string;
    }> = [];

    for (let i = 0; i < entries.length; i += maxLinks) {
      const batch = entries.slice(i, i + maxLinks);
      const batchSize = batch.reduce((sum, entry) => sum + entry.s, 0);
      const batchHash = await storeManifest({ l: batch, t: HASHTREE_LINK_DIR });
      level.push({
        h: batchHash,
        t: HASHTREE_LINK_DIR,
        s: batchSize,
        count: batch.length,
        first: batch[0].n!,
        last: batch[batch.length - 1].n!,
      });
    }

    while (level.length > maxLinks) {
      const nextLevel: typeof level = [];
      for (let i = 0; i < level.length; i += maxLinks) {
        const batch = level.slice(i, i + maxLinks);
        const batchHash = await storeManifest({
          t: HASHTREE_LINK_FANOUT,
          l: batch.map((child) => ({
            h: child.h,
            m: { count: child.count, first: child.first, last: child.last },
            s: child.s,
            t: child.t,
          })),
        });
        nextLevel.push({
          h: batchHash,
          t: HASHTREE_LINK_FANOUT,
          s: batch.reduce((sum, child) => sum + child.s, 0),
          count: batch.reduce((sum, child) => sum + child.count, 0),
          first: batch[0].first,
          last: batch[batch.length - 1].last,
        });
      }
      level = nextLevel;
    }

    const rootHash = await storeManifest({
      t: HASHTREE_LINK_FANOUT,
      l: level.map((child) => ({
        h: child.h,
        m: { count: child.count, first: child.first, last: child.last },
        s: child.s,
        t: child.t,
      })),
    });

    return { sha256: rootHash, type: HASHTREE_LINK_FANOUT, totalSize };
  }

  const built = await finalizeDir(root);
  return {
    rootHash: built.sha256,
    blobs: Array.from(blobMap.values()),
  };
}

// ---------------------------------------------------------------------------
// Decoding & traversal
// ---------------------------------------------------------------------------

const utf8Decoder = new TextDecoder("utf-8", { fatal: true });

/** Minimal MessagePack reader covering the subset emitted by Hashtree manifests. */
class MsgpackReader {
  private offset = 0;
  private readonly view: DataView;

  constructor(private readonly bytes: Uint8Array) {
    this.view = new DataView(bytes.buffer, bytes.byteOffset, bytes.byteLength);
  }

  get done(): boolean {
    return this.offset >= this.bytes.length;
  }

  private need(n: number): void {
    if (this.offset + n > this.bytes.length) {
      throw new Error("Truncated Hashtree manifest");
    }
  }

  private u8(): number {
    this.need(1);
    return this.bytes[this.offset++];
  }

  private uint(width: 1 | 2 | 4 | 8): number {
    this.need(width);
    let value: number;
    if (width === 1) value = this.view.getUint8(this.offset);
    else if (width === 2) value = this.view.getUint16(this.offset);
    else if (width === 4) value = this.view.getUint32(this.offset);
    else {
      const big = this.view.getBigUint64(this.offset);
      if (big > BigInt(Number.MAX_SAFE_INTEGER)) {
        throw new Error("Hashtree manifest integer exceeds safe range");
      }
      value = Number(big);
    }
    this.offset += width;
    return value;
  }

  private take(n: number): Uint8Array {
    this.need(n);
    const out = this.bytes.subarray(this.offset, this.offset + n);
    this.offset += n;
    return out;
  }

  read(depth = 0): unknown {
    if (depth > 16) throw new Error("Hashtree manifest nesting too deep");
    const b = this.u8();
    if (b <= 0x7f) return b;
    if (b >= 0x80 && b <= 0x8f) return this.readMap(b & 0x0f, depth);
    if (b >= 0x90 && b <= 0x9f) return this.readArray(b & 0x0f, depth);
    if (b >= 0xa0 && b <= 0xbf) return utf8Decoder.decode(this.take(b & 0x1f));
    switch (b) {
      case 0xc0:
        return null;
      case 0xc2:
        return false;
      case 0xc3:
        return true;
      case 0xc4:
        return this.take(this.uint(1)).slice();
      case 0xc5:
        return this.take(this.uint(2)).slice();
      case 0xc6:
        return this.take(this.uint(4)).slice();
      case 0xcc:
        return this.uint(1);
      case 0xcd:
        return this.uint(2);
      case 0xce:
        return this.uint(4);
      case 0xcf:
        return this.uint(8);
      case 0xd9:
        return utf8Decoder.decode(this.take(this.uint(1)));
      case 0xda:
        return utf8Decoder.decode(this.take(this.uint(2)));
      case 0xdb:
        return utf8Decoder.decode(this.take(this.uint(4)));
      case 0xdc:
        return this.readArray(this.uint(2), depth);
      case 0xdd:
        return this.readArray(this.uint(4), depth);
      case 0xde:
        return this.readMap(this.uint(2), depth);
      case 0xdf:
        return this.readMap(this.uint(4), depth);
      default:
        throw new Error(`Unsupported MessagePack type 0x${b.toString(16)} in Hashtree manifest`);
    }
  }

  private readArray(length: number, depth: number): unknown[] {
    const out: unknown[] = [];
    for (let i = 0; i < length; i++) out.push(this.read(depth + 1));
    return out;
  }

  private readMap(length: number, depth: number): Record<string, unknown> {
    const out: Record<string, unknown> = Object.create(null);
    for (let i = 0; i < length; i++) {
      const key = this.read(depth + 1);
      if (typeof key !== "string") throw new Error("Hashtree manifest map key must be a string");
      out[key] = this.read(depth + 1);
    }
    return out;
  }
}

function isUint(value: unknown): value is number {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0;
}

/** Decodes canonical Hashtree manifest bytes into a manifest node. */
export function decodeHashtreeManifest(bytes: Uint8Array): HashtreeManifestNode {
  const reader = new MsgpackReader(bytes);
  const raw = reader.read();
  if (!reader.done) throw new Error("Trailing bytes after Hashtree manifest");
  if (!raw || typeof raw !== "object" || Array.isArray(raw)) {
    throw new Error("Hashtree manifest must be a map");
  }
  const map = raw as Record<string, unknown>;
  const t = map.t;
  if (t !== 1 && t !== 2 && t !== 3) throw new Error(`Unsupported Hashtree node type ${t}`);
  if (!Array.isArray(map.l)) throw new Error("Hashtree manifest is missing link list");

  const links: HashtreeLink[] = map.l.map((rawLink, index) => {
    if (!rawLink || typeof rawLink !== "object" || Array.isArray(rawLink)) {
      throw new Error(`Hashtree link ${index} must be a map`);
    }
    const link = rawLink as Record<string, unknown>;
    if (!(link.h instanceof Uint8Array) || link.h.length !== 32) {
      throw new Error(`Hashtree link ${index} has an invalid hash`);
    }
    if (!isUint(link.s)) throw new Error(`Hashtree link ${index} has an invalid size`);
    if (link.t !== 0 && link.t !== 1 && link.t !== 2 && link.t !== 3) {
      throw new Error(`Hashtree link ${index} has an invalid type`);
    }
    if (link.n !== undefined && typeof link.n !== "string") {
      throw new Error(`Hashtree link ${index} has an invalid name`);
    }
    const decoded: HashtreeLink = { h: encodeHex(link.h), s: link.s, t: link.t };
    if (link.n !== undefined) decoded.n = link.n as string;
    if (link.m !== undefined && link.m && typeof link.m === "object") {
      decoded.m = link.m as Record<string, string | number>;
    }
    return decoded;
  });

  return { l: links, t };
}

/** Fetches raw blob bytes by sha256; returns null when unavailable. */
export type HashtreeBlobFetcher = (sha256: string) => Promise<Uint8Array | null>;

export interface HashtreeResolvedFile {
  path: string;
  sha256: string;
  size: number;
}

export interface ResolvedHashtreeSite {
  files: HashtreeResolvedFile[];
  /** Hashes of every directory/fanout manifest blob in the tree (including the root). */
  treeBlobHashes: string[];
}

function validateDecodedName(name: string | undefined): string {
  if (name === undefined) throw new Error("Hashtree directory entry is missing a name");
  validateSegment(name);
  if (name.includes("/")) {
    throw new Error(`Invalid Hashtree path segment: ${JSON.stringify(name)}`);
  }
  return name;
}

/**
 * Walks a Hashtree directory tree starting at `rootHash`, verifying the
 * SHA-256 of every fetched manifest blob, and returns the flattened file list
 * plus every manifest blob hash in the tree. Throws when any manifest blob
 * cannot be fetched, fails verification, or contains unsupported entries.
 */
export async function resolveHashtreeDirectory(
  rootHash: string,
  fetchBlob: HashtreeBlobFetcher,
  limits: { maxFiles?: number; maxDepth?: number; maxNodeVisits?: number } = {},
): Promise<ResolvedHashtreeSite> {
  const maxFiles = limits.maxFiles ?? 1_000_000;
  const maxDepth = limits.maxDepth ?? 64;
  const maxNodeVisits = limits.maxNodeVisits ?? 100_000;
  hexTo32Bytes(rootHash);

  const files: HashtreeResolvedFile[] = [];
  const treeBlobHashes = new Set<string>();
  // Identical subtrees share a hash; fetch and verify each node only once.
  const nodeCache = new Map<string, Promise<HashtreeManifestNode>>();
  let nodeVisits = 0;

  function loadNode(hash: string): Promise<HashtreeManifestNode> {
    let node = nodeCache.get(hash);
    if (!node) {
      node = fetchAndVerifyNode(hash);
      nodeCache.set(hash, node);
    }
    return node;
  }

  async function fetchAndVerifyNode(hash: string): Promise<HashtreeManifestNode> {
    const bytes = await fetchBlob(hash);
    if (!bytes) throw new Error(`Hashtree manifest blob ${hash} could not be fetched`);
    const actual = await sha256Hex(bytes);
    if (actual !== hash) {
      throw new Error(`Hashtree manifest blob hash mismatch: expected ${hash}, got ${actual}`);
    }
    treeBlobHashes.add(hash);
    return decodeHashtreeManifest(bytes);
  }

  async function walk(hash: string, prefix: string, depth: number): Promise<void> {
    if (depth > maxDepth) throw new Error("Hashtree directory nesting exceeds limit");
    if (++nodeVisits > maxNodeVisits) throw new Error("Hashtree contains too many nodes");
    const node = await loadNode(hash);
    if (node.t === HASHTREE_LINK_FILE) {
      throw new Error("Chunked Hashtree file nodes (t = 1) are not supported as directories");
    }

    for (const link of node.l) {
      if (node.t === HASHTREE_LINK_FANOUT) {
        if (link.t !== HASHTREE_LINK_DIR && link.t !== HASHTREE_LINK_FANOUT) {
          throw new Error("Hashtree fanout node may only link to directory or fanout nodes");
        }
        await walk(link.h, prefix, depth + 1);
        continue;
      }

      const name = validateDecodedName(link.n);
      const path = `${prefix}/${name}`;
      if (link.t === HASHTREE_LINK_BLOB) {
        files.push({ path, sha256: link.h, size: link.s });
        if (files.length > maxFiles) throw new Error("Hashtree contains too many files");
      } else if (link.t === HASHTREE_LINK_DIR || link.t === HASHTREE_LINK_FANOUT) {
        await walk(link.h, path, depth + 1);
      } else {
        throw new Error(
          `Chunked Hashtree file entries (t = 1) are not supported (at ${path})`,
        );
      }
    }
  }

  await walk(rootHash, "", 0);
  files.sort((a, b) => compareUtf8(a.path, b.path));
  return { files, treeBlobHashes: Array.from(treeBlobHashes) };
}

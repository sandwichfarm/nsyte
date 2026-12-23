// The private runner returns a single owner-uploaded draft asset. Never execute it here.
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import {
  appendFileSync,
  lstatSync,
  mkdirSync,
  readdirSync,
  readFileSync,
  writeFileSync,
} from "node:fs";
import { join } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { pathToFileURL } from "node:url";
import { nextRelease } from "./next.mjs";

const repository = "sandwichfarm/nsyte";
const repositoryId = 956644924;
const mib = 1024 * 1024;
const sha256 = /^sha256:[0-9a-f]{64}$/;
const owner = (user) => user?.id === 299465 && user.login === "dskvr";
const validId = (id) => Number.isSafeInteger(id) && id > 0;

class HandoffError extends Error {}
class TemporaryError extends HandoffError {}
function requireCheck(ok, message) {
  if (!ok) throw new HandoffError(message);
}

function checkPush(env, head) {
  requireCheck(
    env.GITHUB_REPOSITORY === repository && env.GITHUB_REPOSITORY_ID === String(repositoryId) &&
      env.GITHUB_EVENT_NAME === "push" && env.GITHUB_REF === "refs/heads/rust" &&
      /^[1-9]\d*$/.test(env.GITHUB_RUN_ID) && validId(Number(env.GITHUB_RUN_ID)) &&
      /^[0-9a-f]{40}$/.test(env.GITHUB_SHA) && env.GITHUB_SHA === head && env.GH_TOKEN,
    "The Mac handoff requires the checked-out rust push in sandwichfarm/nsyte.",
  );
}

// GitHub can serve the bytes directly or send a redirect to time-limited storage.
// Keep credentials on the GitHub API origin. Never log the redirect or response bodies.
function apiClient(token, request, remaining, sleep) {
  async function once(path, { download, remove, optional }) {
    const signal = AbortSignal.timeout(Math.min(90_000, remaining()));
    let response = await request(`https://api.github.com/repos/${repository}/${path}`, {
      redirect: "manual",
      signal,
      method: remove ? "DELETE" : "GET",
      headers: {
        Authorization: `Bearer ${token}`,
        Accept: download ? "application/octet-stream" : "application/vnd.github+json",
        "X-GitHub-Api-Version": "2026-03-10",
      },
    });
    if (optional && response.status === 404) return null;
    if (download && response.status === 302) {
      const url = URL.parse(response.headers.get("location"));
      requireCheck(
        url && !url.username && !url.password &&
          ["https://release-assets.githubusercontent.com", "https://objects.githubusercontent.com"]
            .includes(url.origin),
        "Unexpected GitHub release storage redirect.",
      );
      response = await request(url.href, { redirect: "manual", signal });
    }
    const message = `GitHub handoff request failed (HTTP ${response.status}).`;
    if ([502, 503, 504].includes(response.status)) {
      await response.body?.cancel();
      throw new TemporaryError(message);
    }
    requireCheck(response.status === (remove ? 204 : 200), message);
    if (remove) return;
    return download ? readExecutable(response.body, download) : response.json();
  }

  // Retry a dropped connection or gateway error twice, including interruptions
  // while reading the body. Never replay a DELETE or retry an invalid handoff.
  return async function api(path, options = {}, retries = 2) {
    try {
      return await once(path, options);
    } catch (error) {
      const transient = error instanceof TemporaryError || error instanceof TypeError ||
        error.name === "TimeoutError";
      if (!transient || options.remove || retries === 0) throw error;
      await sleep(Math.min(5_000, remaining()));
      return api(path, options, retries - 1);
    }
  };
}

async function findDraft(api, tag) {
  let draft, releases;
  let page = 1;
  do {
    releases = await api(`releases?per_page=100&page=${page++}`);
    requireCheck(Array.isArray(releases) && releases.length <= 100, "Invalid release list.");
    for (const release of releases) {
      if (release.tag_name !== tag) continue;
      requireCheck(!draft, "Duplicate Mac handoff.");
      draft = release;
    }
  } while (releases.length === 100);
  return draft;
}

function checkDraft(draft, { tag, sha, file, started }) {
  requireCheck(
    validId(draft.id) && draft.tag_name === tag && draft.target_commitish === sha &&
      draft.draft === true && draft.prerelease === true && draft.published_at === null &&
      owner(draft.author) && Array.isArray(draft.assets) && draft.assets.length <= 1,
    "Unexpected Mac draft, author, revision or asset count.",
  );
  const [asset] = draft.assets;
  if (!asset) return;
  // Release created_at can be the commit date. Check when the actual bytes were staged.
  requireCheck(
    validId(asset.id) && asset.name === file && owner(asset.uploader) &&
      Date.parse(asset.created_at) >= started,
    "Unexpected or stale Mac upload.",
  );
  if (asset.state === "starter") return;
  requireCheck(
    asset.state === "uploaded" && Number.isSafeInteger(asset.size) &&
      asset.size >= mib && asset.size <= 100 * mib && typeof asset.digest === "string" &&
      sha256.test(asset.digest),
    "Invalid Mac upload state, size or digest.",
  );
  return asset;
}

async function readExecutable(stream, asset) {
  const bytes = Buffer.alloc(asset.size);
  let length = 0;
  for await (const chunk of stream) {
    requireCheck(length + chunk.length <= bytes.length, "Mac download exceeds the declared size.");
    bytes.set(chunk, length);
    length += chunk.length;
  }
  requireCheck(
    length === bytes.length &&
      `sha256:${createHash("sha256").update(bytes).digest("hex")}` === asset.digest,
    "Mac download size or SHA-256 mismatch.",
  );
  // mach_header_64 in little-endian order, CPU_TYPE_ARM64 and MH_EXECUTE.
  const commands = bytes.readUInt32LE(16);
  const commandBytes = bytes.readUInt32LE(20);
  requireCheck(
    bytes.readUInt32LE(0) === 0xfeedfacf && bytes.readUInt32LE(4) === 0x0100000c &&
      bytes.readUInt32LE(12) === 2 && commands > 0 &&
      commandBytes >= commands * 8 && commandBytes <= bytes.length - 32,
    "Expected a native arm64 Mach-O executable.",
  );
  return bytes;
}

/** Import the approved binary or retire its exact temporary draft after publication. */
export async function importNextMac(args, {
  env = process.env,
  cwd = process.cwd(),
  head = execFileSync("git", ["rev-parse", "HEAD"], { cwd, encoding: "utf8" }).trim(),
  request = fetch,
  sleep = delay,
  now = Date.now,
} = {}) {
  checkPush(env, head);
  const [mode, id, digest] = args;
  const cleanup = mode === "--cleanup";
  requireCheck(
    (args.length === 0 && env.GITHUB_OUTPUT) ||
      (cleanup && args.length === 3 && /^[1-9]\d*$/.test(id) && validId(Number(id)) &&
        sha256.test(digest)),
    "Usage: node scripts/import-next-mac.mjs [--cleanup DRAFT_ID sha256:DIGEST]",
  );
  const deadline = now() + 70 * 60_000;
  function remaining() {
    const ms = deadline - now();
    requireCheck(ms > 0, "Timed out waiting for the approved Mac build.");
    return ms;
  }
  const api = apiClient(env.GH_TOKEN, request, remaining, sleep);
  const release = nextRelease(JSON.parse(readFileSync(join(cwd, "deno.json"), "utf8")).version);
  const { file, compressed } = release.downloads.find((target) => target.arch === "Apple Silicon");
  const run = await api(`actions/runs/${env.GITHUB_RUN_ID}`);
  const started = Date.parse(run.created_at);
  requireCheck(
    validId(run.id) && String(run.id) === env.GITHUB_RUN_ID && run.event === "push" &&
      run.path === ".github/workflows/rust.yml" && run.head_branch === "rust" &&
      run.head_sha === head && run.repository?.id === repositoryId &&
      run.head_repository?.id === repositoryId && Number.isFinite(started),
    "The Mac request does not match the Next push.",
  );
  const expected = { tag: `next-mac-${run.id}`, sha: head, file, started };
  async function checkTip() {
    const ref = await api("git/ref/heads/rust");
    requireCheck(ref.object?.sha === head, "The rust branch has moved. Skipping the Mac handoff.");
  }
  await checkTip();

  if (cleanup) {
    const path = `releases/${id}`;
    const draft = await api(path, { optional: true });
    if (draft === null) return;
    const asset = checkDraft(draft, expected);
    requireCheck(
      draft.id === Number(id) && asset?.digest === digest,
      "Mac handoff changed before cleanup.",
    );
    await api(path, { remove: true });
    return;
  }

  for (;;) {
    const draft = await findDraft(api, expected.tag);
    const asset = draft && checkDraft(draft, expected);
    if (!asset) {
      await sleep(Math.min(30_000, remaining()));
      await checkTip();
      continue;
    }
    const bytes = await api(`releases/assets/${asset.id}`, { download: asset });
    const current = await api(`releases/${draft.id}`);
    const verified = checkDraft(current, expected);
    requireCheck(
      current.id === draft.id && verified?.id === asset.id && verified.digest === asset.digest &&
        verified.size === asset.size,
      "Mac handoff changed during download.",
    );
    await checkTip();
    const out = join(cwd, "artifacts");
    mkdirSync(out, { recursive: true });
    requireCheck(
      lstatSync(out).isDirectory() && !readdirSync(out).length,
      "Expected an empty artifact directory.",
    );
    for (const name of [file, compressed]) writeFileSync(join(out, name), bytes, { flag: "wx" });
    appendFileSync(env.GITHUB_OUTPUT, `handoff_id=${draft.id}\ndigest=${asset.digest}\n`);
    return;
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  try {
    if (process.argv.length === 2) console.log("Waiting for the approved Apple Silicon build.");
    await importNextMac(process.argv.slice(2));
  } catch (error) {
    console.error(error instanceof HandoffError ? error.message : "Mac handoff failed during I/O.");
    process.exitCode = 1;
  }
}

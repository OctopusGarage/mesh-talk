import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { createReadStream, readdirSync, readFileSync, writeFileSync } from "node:fs";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import { getReleaseByTag } from "./release-api.mjs";

export function validateReleaseTag(tag, nightly = false) {
  assert.match(tag, nightly ? /^v\d+\.\d+\.\d+-nightly\.[1-9]\d*\.[1-9]\d*$/ : /^v\d+\.\d+\.\d+(?:\.[1-9]\d*)?$/, "invalid release tag for publication mode");
}

export function requireNightlyRef(ref, tag, sha) {
  assert.match(sha, /^[a-f\d]{40}$/);
  assert.equal(ref.ref, `refs/tags/${tag}`, "unexpected Nightly tag");
  assert.equal(ref.object?.type, "commit", "Nightly tag must point directly to a commit");
  assert.equal(ref.object.sha, sha, "Nightly tag source changed. Tags are immutable.");
}

export function draftSnapshot(release, tag, nightly = false) {
  validateReleaseTag(tag, nightly);
  assert.equal(release?.prerelease === true, nightly, "release prerelease state must match publication mode");
  assert.ok(release?.draft === true, "release must still be a draft");
  assert.equal(release.tag_name, tag, "release tag changed");
  if (!nightly) assert.equal(release.name, tag, "Stable release title must equal its version tag");
  assert.ok(Number.isSafeInteger(release.id), "invalid release ID");
  assert.ok(Array.isArray(release.assets), "missing release assets");
  if (nightly) assert.match(release.target_commitish ?? "", /^[a-f\d]{40}$/, "Nightly release must target an exact source commit");
  const names = new Set();
  const assets = release.assets.map(({ id, name, size, digest }) => {
    assert.ok(Number.isSafeInteger(id) && Number.isSafeInteger(size) && size > 0, "invalid release asset");
    assert.ok(typeof name === "string" && !names.has(name) && !/[\\/]/.test(name), "duplicate or invalid asset name");
    assert.match(digest ?? "", /^sha256:[a-f\d]{64}$/, "missing release asset digest");
    names.add(name);
    return { id, name, size, digest };
  }).sort((a, b) => a.name.localeCompare(b.name));
  return { id: release.id, tag, prerelease: nightly, ...(nightly ? { source: release.target_commitish } : {}), assets };
}

export function requireSameDraft(release, snapshot, nightly = false) {
  assert.deepEqual(draftSnapshot(release, snapshot.tag, nightly), snapshot, "release or asset identities/digests changed since verification");
}

async function fileDigest(path) {
  const digest = createHash("sha256");
  for await (const chunk of createReadStream(path)) digest.update(chunk);
  return `sha256:${digest.digest("hex")}`;
}

async function main() {
  const [mode, tag, directory, workflowDirectory] = process.argv.slice(2);
  const repo = process.env.SOURCE_REPO;
  assert.match(repo, /^[\w.-]+\/[\w.-]+$/);
  const nightly = process.env.RELEASE_NIGHTLY === "true";
  validateReleaseTag(tag, nightly);
  assert.ok(["guard", "record", "verify", "publish"].includes(mode), "unsupported release-state operation");
  const release = getReleaseByTag(repo, tag);
  if (nightly) {
    if (release !== null) assert.equal(release.target_commitish, process.env.SOURCE_SHA, "Nightly release source changed");
    // Even a first upload must find the immutable ref created before compilation.
    const ref = JSON.parse(execFileSync("gh", ["api", `repos/${repo}/git/ref/tags/${tag}`], { encoding: "utf8" }));
    requireNightlyRef(ref, tag, process.env.SOURCE_SHA);
  }
  if (mode === "guard") {
    if (release === null) return;
    draftSnapshot(release, tag, nightly);
    return;
  }
  assert.ok(release !== null, "release not found");
  if (mode === "record") {
    const snapshot = draftSnapshot(release, tag, nightly);
    assert.deepEqual(snapshot.assets.map((asset) => asset.name).sort(), readdirSync(directory).sort(), "downloaded release asset set changed");
    assert.deepEqual(snapshot.assets.map((asset) => asset.name).sort(), readdirSync(workflowDirectory).sort(), "workflow/release asset sets differ");
    for (const asset of snapshot.assets) {
      assert.equal(await fileDigest(join(directory, asset.name)), asset.digest, "downloaded release asset digest changed");
      assert.equal(await fileDigest(join(workflowDirectory, asset.name)), asset.digest, "release asset differs from verified workflow output");
    }
    assert.match(process.env.SOURCE_SHA, /^[a-f\d]{40}$/);
    writeFileSync("verified-draft.json", JSON.stringify({ source: process.env.SOURCE_SHA, repository: repo, snapshot }, null, 2));
    return;
  }
  const evidence = JSON.parse(readFileSync("verified-draft.json", "utf8"));
  assert.equal(evidence.source, process.env.SOURCE_SHA, "verification source changed");
  assert.equal(evidence.repository, repo, "verification repository changed");
  assert.equal(evidence.snapshot.tag, tag, "verification tag changed");
  requireSameDraft(release, evidence.snapshot, nightly);
  if (mode === "verify") {
    assert.deepEqual(evidence.snapshot.assets.map((asset) => asset.name).sort(), readdirSync(directory).sort(), "downloaded release asset set changed");
    for (const asset of evidence.snapshot.assets) {
      assert.equal(await fileDigest(join(directory, asset.name)), asset.digest, "downloaded release asset digest changed");
    }
    return;
  }
  execFileSync("gh", ["api", "--method", "PATCH", `repos/${repo}/releases/${evidence.snapshot.id}`, "-F", "draft=false", "-F", `prerelease=${nightly}`, "-f", `make_latest=${!nightly}`], { stdio: "inherit" });
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) await main();

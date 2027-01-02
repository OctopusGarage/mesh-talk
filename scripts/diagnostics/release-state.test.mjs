import assert from "node:assert/strict";
import test from "node:test";
import { spawnSync } from "node:child_process";
import { createHash } from "node:crypto";
import { existsSync, mkdirSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { delimiter, join, resolve } from "node:path";
import { draftSnapshot, requireSameDraft } from "../release/release-state.mjs";
import { releaseFromPages } from "../release/release-api.mjs";

const release = { id: 100, tag_name: "v0.1.6", name: "v0.1.6", draft: true, assets: [{ id: 1, name: "package.zip", size: 10, digest: `sha256:${"a".repeat(64)}` }] };

test("release listing finds drafts across pages and rejects duplicate tags", () => {
  assert.equal(releaseFromPages([[{ tag_name: "v0.1.5" }], [release]], "v0.1.6"), release);
  assert.equal(releaseFromPages([[release]], "v0.1.7"), null);
  assert.throws(() => releaseFromPages([[release], [release]], "v0.1.6"), /multiple releases/);
  assert.throws(() => releaseFromPages([{ releases: [release] }], "v0.1.6"), /invalid release list page/);
});

test("release-state CLI binds downloaded bytes and refuses changed publication evidence", { skip: process.platform === "win32" }, (t) => {
  const root = mkdtempSync(join(tmpdir(), "mesh-talk-release-state-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  for (const folder of ["bin", "draft", "workflow"]) mkdirSync(join(root, folder));
  const bytes = "verified package";
  const current = { ...release, assets: [{ ...release.assets[0], size: Buffer.byteLength(bytes), digest: `sha256:${createHash("sha256").update(bytes).digest("hex")}` }] };
  const api = join(root, "release.json");
  writeFileSync(api, JSON.stringify(current));
  writeFileSync(join(root, "bin", "gh"), `#!${process.execPath}\nconst fs = require('node:fs'); const args = process.argv.slice(2); if (args.includes('PATCH')) fs.writeFileSync(process.env.PATCH_LOG, JSON.stringify(args)); else if (args.some(arg => arg.includes('/releases/tags/'))) { console.error('gh: Not Found (HTTP 404)'); process.exit(1); } else process.stdout.write(require('node:child_process').execFileSync('jq', ['-cr', args[args.indexOf('--jq') + 1]], {input:JSON.stringify([JSON.parse(fs.readFileSync(process.env.RELEASE_API))]),encoding:'utf8'}));\n`, { mode: 0o755 });
  const script = resolve("scripts/release/release-state.mjs");
  const env = { ...process.env, PATH: `${join(root, "bin")}${delimiter}${process.env.PATH}`, SOURCE_REPO: "owner/repo", SOURCE_SHA: "a".repeat(40), RELEASE_API: api, PATCH_LOG: join(root, "patch.json") };
  const run = (mode, extra = {}) => spawnSync(process.execPath, [script, mode, "v0.1.6", join(root, "draft"), join(root, "workflow")], { cwd: root, env: { ...env, ...extra }, encoding: "utf8" });
  for (const folder of ["draft", "workflow"]) writeFileSync(join(root, folder, "package.zip"), bytes);
  for (const folder of ["draft", "workflow"]) {
    writeFileSync(join(root, folder, "package.zip"), "tampered");
    const result = run("record");
    assert.notEqual(result.status, 0, result.stderr);
    assert.equal(existsSync(join(root, "verified-draft.json")), false);
    writeFileSync(join(root, folder, "package.zip"), bytes);
  }
  assert.equal(run("record").status, 0);
  const verified = run("verify");
  assert.equal(verified.status, 0, verified.stderr);
  assert.equal(existsSync(env.PATCH_LOG), false);
  for (const name of [undefined, "Mesh-Talk v0.1.6", "0.1.6", "v0.1.5"]) {
    writeFileSync(api, JSON.stringify({ ...current, name }));
    for (const mode of ["guard", "record", "verify", "publish"]) {
      const result = run(mode);
      assert.notEqual(result.status, 0, `${mode} accepted noncanonical title ${name}`);
      assert.match(result.stderr, /title/);
      assert.equal(existsSync(env.PATCH_LOG), false);
    }
  }
  writeFileSync(api, JSON.stringify(current));
  writeFileSync(join(root, "draft", "package.zip"), "tampered");
  assert.notEqual(run("verify").status, 0);
  writeFileSync(join(root, "draft", "package.zip"), bytes);
  writeFileSync(join(root, "draft", "unexpected.zip"), bytes);
  assert.notEqual(run("verify").status, 0);
  rmSync(join(root, "draft", "unexpected.zip"));
  assert.notEqual(run("verify", { SOURCE_SHA: "b".repeat(40) }).status, 0);
  assert.notEqual(run("verify", { SOURCE_REPO: "other/repo" }).status, 0);
  writeFileSync(api, JSON.stringify({ ...current, assets: [{ ...current.assets[0], id: 99 }] }));
  assert.notEqual(run("verify").status, 0);
  assert.notEqual(run("publish").status, 0);
  assert.equal(existsSync(env.PATCH_LOG), false);
  writeFileSync(api, JSON.stringify(current));
  assert.notEqual(run("publish", { SOURCE_SHA: "b".repeat(40) }).status, 0);
  assert.equal(existsSync(env.PATCH_LOG), false);
  assert.equal(run("publish").status, 0);
  assert.ok(JSON.parse(readFileSync(env.PATCH_LOG, "utf8")).includes("repos/owner/repo/releases/100"));
});

test("verified release snapshots require a draft and content digests", () => {
  draftSnapshot(release, "v0.1.6");
  assert.throws(() => draftSnapshot({ ...release, draft: false }, "v0.1.6"), /draft/);
  assert.throws(() => draftSnapshot(release, "v0.1.7"), /tag/);
  assert.throws(() => draftSnapshot({ ...release, assets: [{ ...release.assets[0], digest: null }] }, "v0.1.6"), /digest/);
});

test("publication rejects release state or asset replacement after verification", () => {
  const snapshot = draftSnapshot(release, "v0.1.6");
  requireSameDraft(release, snapshot);
  for (const replacement of [
    { ...release, draft: false }, { ...release, id: 101 },
    { ...release, name: "Mesh-Talk v0.1.6" },
    { ...release, assets: [] },
    { ...release, assets: [{ ...release.assets[0], id: 2 }] },
    { ...release, assets: [{ ...release.assets[0], digest: `sha256:${"b".repeat(64)}` }] },
  ]) assert.throws(() => requireSameDraft(replacement, snapshot));
});


test("Nightly snapshots require explicit mode and retain prerelease metadata", () => {
  const tag = "v0.1.6-nightly.123.2";
  const nightly = { ...release, tag_name: tag, prerelease: true, target_commitish: "a".repeat(40) };
  assert.throws(() => draftSnapshot(nightly, tag), /tag|Nightly/);
  const snapshot = draftSnapshot(nightly, tag, true);
  assert.throws(() => requireSameDraft({ ...nightly, prerelease: false }, snapshot, true), /prerelease|identities/);
  assert.throws(() => draftSnapshot({ ...release, prerelease: true }, release.tag_name), /prerelease/);
});

test("technical Nightly tags are pinned to the exact source and never force moved", async () => {
  const { prepareNightly } = await import("../release/prepare-nightly.mjs");
  const sha = "a".repeat(40);
  const tag = "v0.1.6-nightly.123.1";
  const main = JSON.stringify({ ref: "refs/heads/main", object: { type: "commit", sha } });
  const calls = [];
  prepareNightly("owner/repo", tag, sha, (args) => {
    calls.push(args);
    return args.includes("POST") ? JSON.stringify({ ref: "refs/tags/" + tag, object: { type: "commit", sha } }) : main;
  });
  assert.deepEqual(calls, [
    ["repos/owner/repo/git/ref/heads/main"],
    ["--method", "POST", "repos/owner/repo/git/refs", "-f", "ref=refs/tags/" + tag, "-f", "sha=" + sha],
  ]);
  const existing = (object) => (args) => {
    if (args[0].endsWith("/heads/main")) return main;
    if (args.includes("POST")) throw new Error("already exists");
    assert.deepEqual(args, ["repos/owner/repo/git/ref/tags/" + tag]);
    return JSON.stringify({ ref: "refs/tags/" + tag, object });
  };
  prepareNightly("owner/repo", "v0.1.6-nightly.123.1", sha, existing({ type: "commit", sha }));
  assert.throws(() => prepareNightly("owner/repo", "v0.1.6-nightly.123.1", sha, existing({ type: "commit", sha: "b".repeat(40) })), /immutable/);
  assert.throws(() => prepareNightly("owner/repo", "v0.1.6-nightly.123.1", sha, existing({ type: "tag", sha })), /directly/);
});

test("Nightly refuses stale main before writing and preserves a denied create when readback fails", async () => {
  const { prepareNightly } = await import("../release/prepare-nightly.mjs");
  const sha = "a".repeat(40), tag = "v0.1.6-nightly.123.1";
  const main = { ref: "refs/heads/main", object: { type: "commit", sha } };
  for (const stale of [{ ...main, ref: "refs/heads/fork" }, { ...main, object: { type: "commit", sha: "b".repeat(40) } }]) {
    const calls = [];
    assert.throws(() => prepareNightly("owner/repo", tag, sha, args => {
      calls.push(args);
      return JSON.stringify(stale);
    }), /main/);
    assert.deepEqual(calls, [["repos/owner/repo/git/ref/heads/main"]]);
  }
  const denied = new Error("HTTP 403");
  assert.throws(() => prepareNightly("owner/repo", tag, sha, args => {
    if (args[0].endsWith("/heads/main")) return JSON.stringify(main);
    if (args.includes("POST")) throw denied;
    throw new Error("HTTP 404");
  }), error => error === denied);
  assert.throws(() => prepareNightly("owner/repo", tag, sha, () => JSON.stringify(main)), /tag/);
});

test("Nightly pin CLI rejects another ref or attempt before contacting GitHub", () => {
  const env = { PATH: "", RELEASE_NIGHTLY: "true", GITHUB_REF: "refs/heads/main",
    GITHUB_RUN_ID: "123", GITHUB_RUN_ATTEMPT: "2", ARTIFACT_TAG: "v0.1.6-nightly.123.1" };
  for (const [ref, expected] of [["refs/heads/feature", /requires main/], ["refs/heads/main", /run and attempt/]]) {
    const result = spawnSync(process.execPath, [resolve("scripts/release/prepare-nightly.mjs")],
      { env: { ...env, GITHUB_REF: ref }, encoding: "utf8" });
    assert.notEqual(result.status, 0);
    assert.match(result.stderr, expected);
  }
});

test("Nightly CLI publishes only the verified pinned prerelease and never changes latest", { skip: process.platform === "win32" }, (t) => {
  const root = mkdtempSync(join(tmpdir(), "mesh-nightly-state-"));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  for (const folder of ["bin", "draft", "workflow"]) mkdirSync(join(root, folder));
  const tag = "v0.1.6-nightly.123.1";
  const sha = "a".repeat(40);
  const bytes = "verified nightly package";
  const current = { ...release, tag_name: tag, prerelease: true, target_commitish: sha, assets: [{ ...release.assets[0], size: Buffer.byteLength(bytes), digest: `sha256:${createHash("sha256").update(bytes).digest("hex")}` }] };
  const api = join(root, "release.json");
  writeFileSync(api, JSON.stringify(current));
  writeFileSync(join(root, "bin", "gh"), `#!${process.execPath}\nconst fs = require('node:fs'); const args = process.argv.slice(2); if (args.includes('PATCH')) fs.writeFileSync(process.env.PATCH_LOG, JSON.stringify(args)); else if (args.some(arg => arg.includes('/git/ref/'))) process.stdout.write(JSON.stringify({ref:'refs/tags/${tag}',object:{type:'commit',sha:process.env.TAG_SHA}})); else process.stdout.write(require('node:child_process').execFileSync('jq', ['-cr', args[args.indexOf('--jq') + 1]], {input:JSON.stringify([JSON.parse(fs.readFileSync(process.env.RELEASE_API))]),encoding:'utf8'}));\n`, { mode: 0o755 });
  for (const folder of ["draft", "workflow"]) writeFileSync(join(root, folder, "package.zip"), bytes);
  const env = { ...process.env, PATH: `${join(root, "bin")}${delimiter}${process.env.PATH}`, SOURCE_REPO: "owner/repo", SOURCE_SHA: sha, RELEASE_API: api, PATCH_LOG: join(root, "patch.json"), TAG_SHA: sha, RELEASE_NIGHTLY: "true" };
  const run = (mode, extra = {}) => spawnSync(process.execPath, [resolve("scripts/release/release-state.mjs"), mode, tag, join(root, "draft"), join(root, "workflow")], { cwd: root, env: { ...env, ...extra }, encoding: "utf8" });
  writeFileSync(api, JSON.stringify({ ...current, tag_name: "other" }));
  assert.equal(run("guard").status, 0);
  assert.notEqual(run("guard", { TAG_SHA: "b".repeat(40) }).status, 0, "a changed tag must block even the first draft upload");
  writeFileSync(api, JSON.stringify(current));
  assert.notEqual(run("record", { RELEASE_NIGHTLY: "false" }).status, 0);
  assert.equal(run("record").status, 0);
  assert.notEqual(run("publish", { TAG_SHA: "b".repeat(40) }).status, 0);
  writeFileSync(api, JSON.stringify({ ...current, target_commitish: "b".repeat(40) }));
  assert.notEqual(run("publish").status, 0);
  writeFileSync(api, JSON.stringify({ ...current, prerelease: false }));
  assert.notEqual(run("publish").status, 0);
  assert.equal(existsSync(env.PATCH_LOG), false);
  writeFileSync(api, JSON.stringify(current));
  const result = run("publish");
  assert.equal(result.status, 0, result.stderr);
  const args = JSON.parse(readFileSync(env.PATCH_LOG, "utf8"));
  for (const value of ["draft=false", "prerelease=true", "make_latest=false"]) assert.ok(args.includes(value));
  writeFileSync(api, JSON.stringify({ ...current, draft: false }));
  assert.notEqual(run("guard").status, 0, "published Nightly identities cannot be overwritten on rerun");
});

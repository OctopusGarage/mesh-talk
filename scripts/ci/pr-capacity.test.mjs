import assert from "node:assert/strict";
import test from "node:test";
import { capacity, snapshot } from "./pr-capacity.mjs";

const head = "a".repeat(40);
const pr = { event: "pull_request", head_sha: head };
const page = (...runs) => ({ total_count: runs.length, workflow_runs: runs });

test("only PR fan-out changes, with room for earlier work and trusted publication", () => {
  assert.deepEqual(capacity([page(pr, pr), page()], head), { windows: 5, asan: 5, macos: 3, chromium: 4 });
  const other = { ...pr, head_sha: "b".repeat(40) };
  assert.deepEqual(capacity([page(pr), page(other)], head), { windows: 3, asan: 3, macos: 2, chromium: 2 });
  const third = { ...pr, head_sha: "c".repeat(40) };
  assert.equal(capacity([page(other, other), page(other)], head).macos, 2);
  assert.equal(capacity([page(other, third), page(pr)], head).macos, 1);
  for (const run of [
    { event: "push", head_branch: "main" }, { event: "merge_group" },
    { event: "push", head_branch: "maintenance/v1" },
    ...["release", "prepare-stable", "release-maintenance"].map(name => ({
      event: "workflow_dispatch", path: ".github/workflows/" + name + ".yml",
    })),
  ]) {
    assert.deepEqual(capacity([page(other, run), page()], head), { windows: 2, asan: 2, macos: 1, chromium: 2 });
  }
  assert.equal(capacity([page(pr), page()], head, "2").chromium, 2);
  assert.equal(capacity([page(pr), page()], head, "20").chromium, 4);
  assert.equal(capacity([page(other), page()], head, "1").chromium, 1);
});

test("truncated, ambiguous and unavailable snapshots cannot grant a quiet pool", async () => {
  for (const bad of [null, {}, { ...page(pr), total_count: 101 }, page(null), page({}), page({ event: "pull_request" })]) {
    assert.equal(capacity([page(), bad], head).macos, 1);
  }
  assert.equal(capacity([page()], head).macos, 1);
  assert.equal(capacity(null, head).macos, 1);
  assert.equal(capacity([page({ event: "push", head_branch: 1 }), page()], head).macos, 1);
  assert.equal(capacity([page(pr), page()], head, "invalid").chromium, 1);
  const calls = [];
  const read = async (url, options) => {
    calls.push(url);
    assert.equal(options.redirect, "error");
    assert.ok(options.signal instanceof AbortSignal);
    return { ok: true, json: async () => page(pr) };
  };
  const env = { GITHUB_REPOSITORY: "octo/repo", PR_HEAD_SHA: head, GH_TOKEN: "test" };
  assert.equal((await snapshot(env, read)).macos, 3);
  assert.deepEqual(calls.sort(), ["in_progress", "queued"].map(status =>
    "https://api.github.com/repos/octo/repo/actions/runs?status=" + status + "&per_page=100"));
  for (const fail of [async () => { throw Error("offline"); }, async () => ({ ok: false })])
    assert.equal((await snapshot(env, fail)).macos, 1);
  for (const override of [{ GH_TOKEN: "" }, { GITHUB_REPOSITORY: "wrong/../owner" }, { PR_HEAD_SHA: "" }])
    assert.equal((await snapshot({ ...env, ...override }, read)).macos, 1);
  assert.equal(calls.length, 2);
});

test("public forks can use a bounded anonymous inventory and never send a token", async () => {
  const env = { GITHUB_REPOSITORY: "octo/repo", PR_HEAD_SHA: head, PUBLIC_FORK: "true" };
  const requests = [];
  const read = async (url, options) => {
    requests.push({ url, options });
    return { ok: true, json: async () => page(pr) };
  };
  const quiet = await snapshot(env, read);
  assert.equal(quiet.asan, 5);
  assert.deepEqual(await snapshot({ ...env, GH_TOKEN: "unused" }, read), quiet);
  assert.equal(requests.length, 4);
  assert.equal(requests[0].options.signal, requests[1].options.signal);
  for (const { url, options } of requests) {
    assert.match(url, /^https:\/\/api\.github\.com\/repos\/octo\/repo\/actions\/runs\?status=(queued|in_progress)&per_page=100$/u);
    assert.equal(options.redirect, "error");
    assert.deepEqual(options.headers, { Accept: "application/vnd.github+json" });
  }
  for (const flag of ["false", "", undefined])
    assert.equal((await snapshot({ ...env, PUBLIC_FORK: flag }, read)).asan, 2);
  assert.equal(requests.length, 4);
  for (const response of [{ ok: false }, { ok: true, json: async () => ({ ...page(pr), total_count: 101 }) },
    { ok: true, json: async () => page({ event: "merge_group" }) }])
    assert.equal((await snapshot(env, async () => response)).asan, 2);
  assert.equal((await snapshot(env, async () => { throw new DOMException("deadline", "TimeoutError"); })).asan, 2);
});

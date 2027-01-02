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

test("capacity fallback distinguishes missing evidence without logging untrusted details", async () => {
  const secret = "private-input";
  const env = { GITHUB_REPOSITORY: "octo/repo", PR_HEAD_SHA: head, GH_TOKEN: secret, UI_LINUX_MAX_PARALLEL: "1" };
  const ok = value => ({ ok: true, json: async () => value });
  for (const [read, reason] of [
    [() => ({ ok: false, status: 403, statusText: secret }), "queued HTTP 403"],
    [() => ({ ok: false, status: secret }), "queued HTTP error"],
    [() => { throw Error(secret); }, "request failed"],
    [() => { throw new DOMException(secret, "TimeoutError"); }, "deadline exceeded"],
    [() => ({ ok: true, json: async () => { throw SyntaxError(secret); } }), "invalid JSON"],
    [() => ok({ workflow_runs: secret }), "invalid inventory"],
    [() => ok({ ...page(pr), total_count: 101 }), "page limit exceeded"],
    [() => ok({ ...page(pr), total_count: 2 }), "inventory count mismatch"],
    [() => ok(page({ ...pr, head_sha: secret })), "missing PR identity"],
  ]) {
    const reasons = [];
    const result = await snapshot(env, async url => url.includes("status=queued") ? read() : ok(page(pr)),
      message => reasons.push(message));
    assert.deepEqual(result, { windows: 2, asan: 2, macos: 1, chromium: 1 });
    assert.deepEqual(reasons, ["incomplete snapshot (" + reason + ")"]);
  }
});

test("an expired untouched feature push cannot permanently throttle the PR matrices", () => {
  const created = "2026-10-07T15:08:49Z";
  const stale = { event: "push", path: ".github/workflows/ci.yml", head_branch: "fix/old", status: "queued",
    run_attempt: 1, conclusion: null, run_started_at: created, created_at: created, updated_at: created };
  const limit = Date.parse(created) + 35 * 86400_000;
  const evaluate = (patch, now = limit + 1) => capacity([page(pr), page({ ...stale, ...patch })], head, "", now);
  assert.deepEqual(evaluate({}), capacity([page(pr), page()], head));
  const reasons = [];
  capacity([page(pr), page(stale)], head, "", limit + 1, reason => reasons.push(reason));
  assert.deepEqual(reasons, ["single candidate (expired queued pushes excluded: 1)"]);
  assert.equal(evaluate({}, limit).asan, 3);
  assert.equal(capacity([page(stale), page(pr)], head, "", limit + 1).asan, 3);
  for (const stamp of ["0", "2025-02-31T12:00:00Z", "unavailable"])
    assert.equal(evaluate({ created_at: stamp, updated_at: stamp, run_started_at: stamp }).asan, 3);
  for (const change of [{ status: "in_progress" }, { run_attempt: 2 }, { updated_at: "2026-10-08T15:08:49Z" },
    { run_started_at: null }, { created_at: "unknown" }, { path: ".github/workflows/other.yml" }])
    assert.equal(evaluate(change).asan, 3);
  for (const change of [{ head_branch: "main" }, { head_branch: "maintenance/v1" },
    { path: ".github/workflows/release.yml" }, { event: "merge_group" }])
    assert.equal(evaluate(change).asan, 2);
  assert.equal(capacity([page(pr), { ...page(stale), total_count: 2 }], head).asan, 2);
  assert.equal(capacity([page(pr), page(stale, { ...pr, head_sha: "b".repeat(40) })], head, "", limit + 1).asan, 3);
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

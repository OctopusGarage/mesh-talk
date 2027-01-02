// Run manually from a trusted checkout. Only GETs, never write protection.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";
import { requireMergeGroupEvidence } from "./required-checks.mjs";

const read = path => JSON.parse(execFileSync("gh", [
  "api", "--method", "GET", "repos/OctopusGarage/mesh-talk/" + path,
], { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 }));
export function verifyLiveGroup(head, get = read) {
  assert.match(head, /^[a-f0-9]{40}$/u);
  function inventory(path, field) {
    const page = get(path + "&per_page=100");
    assert.ok(Array.isArray(page[field]) && page[field].length === page.total_count, "incomplete queue evidence inventory");
    return page[field];
  }
  const protection = "branches/main/protection/required_status_checks";
  const tip = branch => get("git/ref/heads/" + branch).object.sha;
  const base = tip("main");
  assert.match(base, /^[a-f0-9]{40}$/u);
  const policy = get(protection);
  const runs = inventory("actions/runs?event=merge_group&head_sha=" + head, "workflow_runs");
  const refs = new Set(runs.map(run => run.head_branch));
  assert.equal(refs.size, 1, "missing or ambiguous queue ref");
  const [ref] = refs;
  assert.match(ref, /^gh-readonly-queue\/main\/pr-\d+[\w.-]*$/u);
  assert.equal(tip(ref), head, "queue tip superseded");
  const comparison = get("compare/" + base + "..." + head + "?per_page=1");
  assert.equal(comparison.status, "ahead", "queue head must include main");
  assert.equal(comparison.merge_base_commit?.sha, base, "queue base is stale");
  const checks = inventory("commits/" + head + "/check-runs?filter=latest", "check_runs");
  assert.equal(requireMergeGroupEvidence({ head, policy, runs, checks }), ref);
  assert.deepEqual(get(protection), policy, "protection changed during audit");
  assert.equal(tip(ref), head, "queue tip changed during audit");
  assert.equal(tip("main"), base, "main advanced during audit");
  return policy.checks.length;
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const [head, ...extra] = process.argv.slice(2);
  assert.ok(!extra.length && /^[a-f0-9]{40}$/u.test(head), "Usage: verify-merge-group.mjs MERGE_GROUP_SHA");
  console.log("Verified " + verifyLiveGroup(head) + " app-bound checks for main merge group " + head);
}

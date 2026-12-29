// Run manually from a trusted checkout. Only GETs, never write protection.
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { requireMergeGroupEvidence } from "./required-checks.mjs";

const [head, ...extra] = process.argv.slice(2);
assert.ok(!extra.length && /^[a-f0-9]{40}$/u.test(head), "Usage: verify-merge-group.mjs MERGE_GROUP_SHA");
const read = path => JSON.parse(execFileSync("gh", [
  "api", "--method", "GET", "repos/OctopusGarage/mesh-talk/" + path,
], { encoding: "utf8", maxBuffer: 16 * 1024 * 1024 }));
function inventory(path, field) {
  const page = read(path + "&per_page=100");
  assert.equal(page[field]?.length, page.total_count, "incomplete queue evidence inventory");
  return page[field];
}
const policy = read("branches/main/protection/required_status_checks");
const runs = inventory("actions/runs?event=merge_group&head_sha=" + head, "workflow_runs");
const checks = inventory("commits/" + head + "/check-runs?filter=latest", "check_runs");
requireMergeGroupEvidence({ head, policy, runs, checks });
console.log("Verified " + policy.checks.length + " app-bound checks for main merge group " + head);

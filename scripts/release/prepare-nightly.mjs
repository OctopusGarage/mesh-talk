import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { pathToFileURL } from "node:url";
import { requireNightlyRef, validateReleaseTag } from "./release-state.mjs";

// Create a lightweight technical tag at the verified source, never move a ref.
export function prepareNightly(repo, tag, sha, api = (args) => execFileSync("gh", ["api", ...args], { encoding: "utf8" })) {
  assert.match(repo, /^[\w.-]+\/[\w.-]+$/);
  assert.match(sha, /^[a-f\d]{40}$/);
  validateReleaseTag(tag, true);
  const main = JSON.parse(api([`repos/${repo}/git/ref/heads/main`]));
  assert.ok(main.ref === "refs/heads/main" && main.object?.type === "commit" && main.object.sha === sha,
    "Nightly source is no longer the main tip. Start a new run on main.");
  let response;
  try {
    response = api(["--method", "POST", `repos/${repo}/git/refs`, "-f", `ref=refs/tags/${tag}`, "-f", `sha=${sha}`]);
  } catch (creationError) {
    // A lost response may leave an exact pin. Do not mask a denied write with a secondary 404.
    try {
      response = api([`repos/${repo}/git/ref/tags/${tag}`]);
    } catch {
      throw creationError;
    }
  }
  requireNightlyRef(JSON.parse(response), tag, sha);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  assert.equal(process.env.RELEASE_NIGHTLY, "true", "Nightly mode required");
  const { GITHUB_REF, GITHUB_REPOSITORY, GITHUB_SHA, GITHUB_RUN_ID, GITHUB_RUN_ATTEMPT, ARTIFACT_TAG } = process.env;
  assert.equal(GITHUB_REF, "refs/heads/main", "Nightly publication requires main");
  assert.ok(ARTIFACT_TAG?.endsWith(`-nightly.${GITHUB_RUN_ID}.${GITHUB_RUN_ATTEMPT}`), "Nightly tag must match this run and attempt");
  prepareNightly(GITHUB_REPOSITORY, ARTIFACT_TAG, GITHUB_SHA);
}

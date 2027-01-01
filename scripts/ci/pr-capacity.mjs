// A point-in-time scheduling hint only. Never select tests, accept evidence,
// change a runner label or block a trusted push on the Actions API.
import { appendFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

// Limit the four largest matrices to 17 slots even when a single PR is
// visible. Independent jobs and other repositories still share the pool.
const quiet = { windows: 5, asan: 5, macos: 3, chromium: 4 };
const shared = { windows: 3, asan: 3, macos: 2, chromium: 2 };
const reserved = { windows: 2, asan: 2, macos: 1, chromium: 2 };
const pageSize = 100;
const sha = value => typeof value === "string" && /^[0-9a-f]{40}$/u.test(value);

// GitHub's workflow execution limit includes time spent waiting for a runner.
// Only disregard an untouched first-attempt feature push in the queued page.
// Keep protected work, retries, recent activity and incomplete snapshots conservative.
function expiredPush(run, now) {
  if (run.event !== "push" || run.path !== ".github/workflows/ci.yml" ||
      run.status !== "queued" || run.conclusion !== null || run.run_attempt !== 1 ||
      typeof run.created_at !== "string" || run.created_at !== run.updated_at ||
      run.run_started_at !== run.created_at) return false;
  const created = Date.parse(run.created_at);
  return Number.isFinite(created) && new Date(created).toISOString().replace(".000Z", "Z") === run.created_at &&
    now - created > 35 * 86_400_000;
}

const incomplete = reason => ({ limits: reserved, reason: "incomplete snapshot (" + reason + ")" });

function budget(pages, head, now) {
  if (!sha(head) || !Array.isArray(pages) || pages.length !== 2) return incomplete("invalid input");
  let limits = quiet, expired = 0;
  const otherHeads = new Set();
  for (const [index, page] of pages.entries()) {
    const runs = page?.workflow_runs;
    if (!Array.isArray(runs) || !Number.isSafeInteger(page.total_count) || page.total_count < 0)
      return incomplete("invalid inventory");
    if (page.total_count > pageSize) return incomplete("page limit exceeded");
    if (page.total_count !== runs.length) return incomplete("inventory count mismatch");
    for (const run of runs) {
      if (!run?.event || run.event === "merge_group" ||
          (run.event === "push" && (typeof run.head_branch !== "string" || !run.head_branch || run.head_branch === "main" ||
            run.head_branch.startsWith("maintenance/"))) ||
          /^\.github\/workflows\/(release|release-maintenance|prepare-stable)\.yml$/u.test(run.path))
        return { limits: reserved, reason: "protected or unknown work" };
      if (index === 1 && expiredPush(run, now)) {
        expired++;
        continue;
      }
      if (run.event === "pull_request" && !sha(run.head_sha)) return incomplete("missing PR identity");
      // The same PR starts several independent suites for one head.
      if (run.event === "pull_request" && run.head_sha !== head) otherHeads.add(run.head_sha);
      if (otherHeads.size > 1) return { limits: reserved, reason: "multiple other PR heads" };
      if (run.event !== "pull_request" || otherHeads.size) limits = shared;
    }
  }
  return { limits, reason: (limits === quiet ? "single candidate" : "shared pool") +
    (expired ? " (expired queued pushes excluded: " + expired + ")" : "") };
}

function applyLimits({ limits, reason }, uiLimit, report) {
  report?.(reason);
  const ceiling = !uiLimit ? limits.chromium : /^[1-9]\d*$/u.test(uiLimit) ? Number(uiLimit) : 1;
  return { ...limits, chromium: Math.min(limits.chromium, ceiling) };
}

export function capacity(pages, head, uiLimit, now = Date.now(), report) {
  return applyLimits(budget(pages, head, now), uiLimit, report);
}

// Only a fixed inventory state and a numeric status may reach the job log.
class InventoryHttpError extends Error {}

export async function snapshot(env, read = fetch, report) {
  const { GITHUB_REPOSITORY: repo, GH_TOKEN: token, PR_HEAD_SHA: head, UI_LINUX_MAX_PARALLEL: ui } = env;
  const anonymous = env.PUBLIC_FORK === "true";
  if ((!token && !anonymous) || !sha(head) || !/^[\w.-]+\/[\w.-]+$/u.test(repo) || repo.includes(".."))
    return applyLimits(incomplete("missing access or invalid input"), ui, report);
  let pages;
  try {
    const signal = AbortSignal.timeout(5000);
    const headers = { Accept: "application/vnd.github+json" };
    if (!anonymous) headers.Authorization = "Bearer " + token;
    pages = await Promise.all(["in_progress", "queued"].map(async status => {
      const response = await read(
        "https://api.github.com/repos/" + repo + "/actions/runs?status=" + status + "&per_page=" + pageSize,
        { signal, redirect: "error", headers },
      );
      if (!response.ok) {
        const code = response.status;
        const safeCode = Number.isInteger(code) && code >= 100 && code <= 599 ? code : "error";
        throw new InventoryHttpError(status + " HTTP " + safeCode);
      }
      return response.json();
    }));
  } catch (error) {
    const reason = error instanceof InventoryHttpError ? error.message :
      error?.name === "TimeoutError" ? "deadline exceeded" :
      error instanceof SyntaxError ? "invalid JSON" : "request failed";
    return applyLimits(incomplete(reason), ui, report);
  }
  return capacity(pages, head, ui, Date.now(), report);
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const limits = JSON.stringify(await snapshot(process.env, fetch, reason => {
    console.log("PR capacity decision: " + reason);
  }));
  console.log("PR matrix parallelism limits: " + limits);
  appendFileSync(process.env.GITHUB_OUTPUT, "limits=" + limits + "\n");
  appendFileSync(process.env.GITHUB_STEP_SUMMARY, "PR matrix parallelism limits (all shards remain required) `" + limits + "`\n");
}

// A point-in-time scheduling hint only. Never select tests, accept evidence,
// change a runner label or block a trusted push on the Actions API.
import { appendFileSync } from "node:fs";
import { pathToFileURL } from "node:url";

// Limit the four largest matrices to 17 slots even when a single PR is
// visible. Independent jobs and other repositories still share the pool.
const quiet = { windows: 5, asan: 5, macos: 3, chromium: 4 };
const shared = { windows: 3, asan: 3, macos: 2, chromium: 2 };
const reserved = { windows: 2, asan: 2, macos: 1, chromium: 2 };
const sha = value => typeof value === "string" && /^[0-9a-f]{40}$/u.test(value);

function budget(pages, head) {
  if (!sha(head) || !Array.isArray(pages) || pages.length !== 2) return reserved;
  let limits = quiet;
  const otherHeads = new Set();
  for (const page of pages) {
    const runs = page?.workflow_runs;
    if (!Array.isArray(runs) || page.total_count !== runs.length) return reserved;
    for (const run of runs) {
      if (!run?.event || run.event === "merge_group" ||
          (run.event === "push" && (typeof run.head_branch !== "string" || !run.head_branch || run.head_branch === "main" ||
            run.head_branch.startsWith("maintenance/"))) ||
          /^\.github\/workflows\/(release|release-maintenance|prepare-stable)\.yml$/u.test(run.path))
        return reserved;
      if (run.event === "pull_request" && !sha(run.head_sha)) return reserved;
      // The same PR starts several independent suites for one head.
      if (run.event === "pull_request" && run.head_sha !== head) otherHeads.add(run.head_sha);
      if (otherHeads.size > 1) return reserved;
      if (run.event !== "pull_request" || otherHeads.size) limits = shared;
    }
  }
  return limits;
}

export function capacity(pages, head, uiLimit) {
  const limits = budget(pages, head);
  const ceiling = !uiLimit ? limits.chromium : /^[1-9]\d*$/u.test(uiLimit) ? Number(uiLimit) : 1;
  return { ...limits, chromium: Math.min(limits.chromium, ceiling) };
}

export async function snapshot(env, read = fetch) {
  const { GITHUB_REPOSITORY: repo, GH_TOKEN: token, PR_HEAD_SHA: head, UI_LINUX_MAX_PARALLEL: ui } = env;
  const anonymous = env.PUBLIC_FORK === "true";
  if ((!token && !anonymous) || !sha(head) || !/^[\w.-]+\/[\w.-]+$/u.test(repo) || repo.includes(".."))
    return capacity([], head, ui);
  try {
    const signal = AbortSignal.timeout(5000);
    const headers = { Accept: "application/vnd.github+json" };
    if (!anonymous) headers.Authorization = "Bearer " + token;
    const pages = await Promise.all(["in_progress", "queued"].map(async status => {
      const response = await read(
        "https://api.github.com/repos/" + repo + "/actions/runs?status=" + status + "&per_page=100",
        { signal, redirect: "error", headers },
      );
      if (!response.ok) throw Error("Actions snapshot unavailable");
      return response.json();
    }));
    return capacity(pages, head, ui);
  } catch {
    // A missing or partial inventory cannot justify the highest concurrency.
    return capacity([], head, ui);
  }
}

if (process.argv[1] && import.meta.url === pathToFileURL(process.argv[1]).href) {
  const limits = JSON.stringify(await snapshot(process.env));
  appendFileSync(process.env.GITHUB_OUTPUT, "limits=" + limits + "\n");
  appendFileSync(process.env.GITHUB_STEP_SUMMARY, "PR matrix parallelism limits (all shards remain required) `" + limits + "`\n");
}

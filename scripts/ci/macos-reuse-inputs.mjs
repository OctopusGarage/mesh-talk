import { execFileSync } from "node:child_process";
import { appendFileSync } from "node:fs";
import { pathToFileURL } from "node:url";
import { developmentPush, isProseChange, parseRawDiff } from "./docs-scope.mjs";

// Keep an independent main run for changes outside the excluded desktop Host, renderer and ordinary
// prose. In particular, first-pass Rust acceptance has diverged on identical trees.
export function eligibleMacosInputs(before, after, cwd = process.cwd()) {
  if (![before, after].every(sha => typeof sha === "string" && /^[a-f0-9]{40}$/u.test(sha))) return false;
  const raw = execFileSync("git", [
    "diff", "--raw", "--no-abbrev", "--no-renames", "--no-ext-diff", "-z", before, after, "--",
  ], { cwd, encoding: "utf8", timeout: 10000, maxBuffer: 4 * 1024 * 1024,
    env: { ...process.env, GIT_NO_REPLACE_OBJECTS: "1", GIT_OPTIONAL_LOCKS: "0" } });
  return eligibleMacosDiff(raw);
}

export function eligibleMacosDiff(raw) {
  const records = parseRawDiff(raw);
  const unrelatedWorkflowFiles = new Set([
    ".github/workflows/pages.yml", ".github/workflows/e2e-ui.yml",
    "scripts/diagnostics/ui-shard-orchestration.test.mjs",
  ]);
  return records.length > 0 && records.every(record => isProseChange(record) || (
    record.newMode === "100644" &&
    ((record.status === "M" && record.oldMode === "100644") || (record.status === "A" && record.oldMode === "000000")) &&
    ((record.status === "M" && unrelatedWorkflowFiles.has(record.path)) ||
    /^frontend\/e2e\/(?:[A-Za-z0-9_-]+\/)*[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*\.ts$/u.test(record.path) ||
    /^frontend\/src\/locales\/[A-Za-z0-9_-]+\.json$/u.test(record.path) ||
    /^site\/(?:architecture\/[A-Za-z0-9_-]+\.(?:html|json|css)|locales\/[A-Za-z0-9_-]+\.json|[A-Za-z0-9_-]+\.(?:html|css|js))$/u.test(record.path) ||
    /^src-tauri\/src\/(?:[A-Za-z0-9_-]+\/)*[A-Za-z0-9_-]+\.rs$/u.test(record.path) ||
    /^frontend\/src\/(?:[A-Za-z0-9_-]+\/)*[A-Za-z0-9_-]+(?:\.[A-Za-z0-9_-]+)*\.(?:css|tsx?)$/u.test(record.path)) &&
    !/[\r\n]/u.test(record.path)
  ));
}

if (import.meta.url === pathToFileURL(process.argv[1]).href) {
  let eligible = false;
  try {
    eligible = eligibleMacosInputs(process.env.PUSH_BEFORE, process.env.GITHUB_SHA) ||
      await developmentPush(process.env.PUSH_BEFORE, process.env.GITHUB_SHA);
  } catch {
    console.log("Running fresh macOS tests because the changed inputs could not be verified.");
  }
  appendFileSync(process.env.GITHUB_OUTPUT, `eligible=${eligible}\n`);
}

/** Local replay selects one existing portable fixture. Never execute recorded arguments. */
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { readFile } from "node:fs/promises";
import path from "node:path";
import { requiredBrowserPaths } from "../evals/browser-report.mjs";

export function inventory() {
  const rows = requiredBrowserPaths("extended").map(parts => ({
    id: createHash("sha256").update(JSON.stringify(parts)).digest("hex").slice(0, 12), parts,
  }));
  assert.equal(new Set(rows.map(row => row.id)).size, rows.length);
  return rows;
}
export function selectCase(id) {
  const row = inventory().find(entry => entry.id === id);
  assert.ok(row, "Unknown scenario. Use scenario list for current IDs.");
  const escape = value => value.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&");
  return { ...row, args: [escape(row.parts[0]) + "$", "--grep", "^" + escape(["chromium", ...row.parts].join(" ")) + "$"] };
}

export async function readRun(root, id) {
  assert.match(id, /^\d{13}-[a-f0-9-]{36}$/u, "Invalid run ID");
  const report = JSON.parse(await readFile(path.join(root, "target/validation/browser", id, "scenario.json"), "utf8"));
  assert.ok(report.schema === 1 && report.run === id && report.mocked === true && report.native === false);
  assert.deepEqual(report.parts, selectCase(report.id).parts, "Scenario path mismatch");
  return report;
}

export function difference(before, after) {
  assert.equal(before.id, after.id, "Different scenarios");
  assert.deepEqual(before.parts, after.parts, "Different fixture paths");
  const changes = {};
  for (const key of ["status", "runtime"]) {
    if (key === "runtime" && before.runtime && after.runtime) {
      for (const name of new Set([...Object.keys(before.runtime), ...Object.keys(after.runtime)])) {
        if (before.runtime[name] !== after.runtime[name])
          changes[name] = [before.runtime[name] ?? null, after.runtime[name] ?? null];
      }
    } else if (before[key] !== after[key]) changes[key] = [before[key], after[key]];
  }
  return { before: before.run, after: after.run, observable: !!before.runtime && !!after.runtime, changes };
}

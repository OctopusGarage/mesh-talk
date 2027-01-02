#!/usr/bin/env node
import { readFileSync, realpathSync, statSync } from "node:fs";
import { resolve, sep } from "node:path";

import { requirements, runtimeStatuses } from "./pwa-runtime.mjs";

const root = resolve(import.meta.dirname, "../..");
const suiteFile = "docs/evals/mobile-pwa-ai-eval-suite.json";
const suite = JSON.parse(
  readFileSync(resolve(root, process.argv[2] ?? suiteFile), "utf8"),
);
const coverage = JSON.parse(
  readFileSync(
    resolve(
      root,
      process.argv[3] ?? "docs/evals/mobile-pwa-evidence-coverage.json",
    ),
    "utf8",
  ),
);
const errors = [];

// This inventory describes where to look. Verdicts belong to individual runs.
const statuses = {
  source_review: ["available"],
  ...runtimeStatuses,
  screenshot_review: ["available"],
  human_review: ["required"],
  native_device: ["missing"],
};
const types = Object.keys(statuses);
if (coverage.version !== 1 || coverage.suite !== suiteFile)
  errors.push("invalid coverage version or suite");
if (
  !Array.isArray(coverage.evidence_types) ||
  coverage.evidence_types.length !== types.length ||
  !types.every((type) => coverage.evidence_types.includes(type))
) {
  errors.push("evidence_types must declare each required type exactly once");
}

function indexCases(cases, label) {
  const index = new Map();
  if (!Array.isArray(cases) || !cases.length) {
    errors.push(`empty ${label} cases`);
    return index;
  }
  for (const item of cases) {
    if (typeof item?.id !== "string" || !item.id.trim())
      errors.push(`missing ${label} ID`);
    else if (index.has(item.id))
      errors.push(`duplicate ${label} entry ${item.id}`);
    else index.set(item.id, item);
  }
  return index;
}

function isScript(path) {
  if (typeof path !== "string" || !/^scripts\/[\w/-]+\.mjs$/.test(path))
    return false;
  const file = resolve(root, path);
  return (
    statSync(file, { throwIfNoEntry: false })?.isFile() &&
    realpathSync(file).startsWith(root + sep)
  );
}

const expected = indexCases(suite.cases, "suite");
const actual = indexCases(coverage.cases, "coverage");
for (const id of expected.keys())
  if (!actual.has(id)) errors.push(`missing coverage entry ${id}`);
for (const [id, item] of actual) {
  const scenario = expected.get(id);
  if (!scenario) {
    errors.push(`unknown coverage entry ${id}`);
    continue;
  }
  if (item.name !== scenario.name) errors.push(`${id} name differs from suite`);
  for (const type of types) {
    const entry = item[type];
    if (!statuses[type].includes(entry?.status)) {
      errors.push(`${id} invalid ${type}.status`);
      continue;
    }
    if (
      "requires" in entry &&
      (entry.status !== "mapped" || !requirements.includes(entry.requires))
    )
      errors.push(`${id} invalid ${type}.requires`);
    if (
      ["required", "missing", "unmapped", "not_applicable"].includes(
        entry.status,
      )
    ) {
      if (
        typeof entry.reason !== "string" ||
        !entry.reason.trim() ||
        "evidence_owner" in entry
      ) {
        errors.push(`${id} ${type} requires a reason without a script owner`);
      }
      continue;
    }
    const field = type === "source_review" ? "runner" : "evidence_owner";
    if (!isScript(entry[field])) errors.push(`${id} invalid ${type}.${field}`);
    if (
      entry.status === "mapped" &&
      (typeof entry.assertion !== "string" || !entry.assertion.trim())
    ) {
      errors.push(`${id} missing ${type}.assertion`);
    }
  }
  if (
    !Array.isArray(scenario.captures) ||
    JSON.stringify(item.screenshot_review?.captures) !==
      JSON.stringify(scenario.captures)
  ) {
    errors.push(`${id} screenshot captures differ from suite`);
  }
}

if (errors.length) {
  console.error(errors.join("\n"));
  process.exitCode = 1;
} else {
  const counts = Object.fromEntries(types.map((type) => [type, {}]));
  for (const item of actual.values()) {
    for (const type of types) {
      const status = item[type].status;
      counts[type][status] = (counts[type][status] ?? 0) + 1;
    }
  }
  console.log(JSON.stringify({ suite_cases: expected.size, counts }, null, 2));
}

#!/usr/bin/env node
import { readFileSync } from 'node:fs';
import { resolve } from 'node:path';

const root = resolve(import.meta.dirname, '../..');
const suitePath = resolve(root, process.argv[2] ?? 'docs/evals/mobile-pwa-ai-eval-suite.json');
const coveragePath = resolve(root, process.argv[3] ?? 'docs/evals/mobile-pwa-evidence-coverage.json');
const suite = JSON.parse(readFileSync(suitePath, 'utf8'));
const coverage = JSON.parse(readFileSync(coveragePath, 'utf8'));
const expected = new Map(suite.cases.map((item) => [item.id, item]));
const actual = new Map(coverage.cases.map((item) => [item.id, item]));
const errors = [];
for (const id of expected.keys()) if (!actual.has(id)) errors.push(`missing coverage entry ${id}`);
for (const id of actual.keys()) if (!expected.has(id)) errors.push(`unknown coverage entry ${id}`);
for (const item of coverage.cases) {
  if (!expected.has(item.id)) continue;
  for (const type of coverage.evidence_types) {
    if (!item[type] || typeof item[type].status !== 'string') errors.push(`${item.id} missing ${type}.status`);
  }
  const captures = expected.get(item.id).captures ?? [];
  if (JSON.stringify(item.screenshot_review?.captures ?? []) !== JSON.stringify(captures)) {
    errors.push(`${item.id} screenshot captures differ from suite`);
  }
}
if (errors.length) {
  console.error(errors.join('\n'));
  process.exitCode = 1;
} else {
  const counts = Object.fromEntries(coverage.evidence_types.map((type) => [type, {}]));
  for (const item of coverage.cases) for (const type of coverage.evidence_types) {
    const status = item[type].status;
    counts[type][status] = (counts[type][status] ?? 0) + 1;
  }
  console.log(JSON.stringify({suite_cases: expected.size, counts}, null, 2));
}

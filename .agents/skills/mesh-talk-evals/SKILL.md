---
name: mesh-talk-evals
description: Run or interpret Mesh Talk product evaluations, investigate PWA and linked-device regressions, compare evaluation runs, or calibrate the AI judge. Use for product quality and release evidence, including requests such as 评测当前版本 or 检查产品退化.
---

# Mesh Talk evaluations

Run from the repository root. Use [product regressions](../../../docs/evals/README.md#product-regressions) for prerequisites and evidence limits. For a recurring review, use the [product evaluation goal](../../../docs/evals/prompts/recurring-optimization-goals.md#product-evaluation-and-regressions).

## Choose the smallest useful run

- For an existing report, inspect `summary.md` and `summary.json` first. For raw enrollment results use `node scripts/evals/product.mjs review REPORT`. A comparison takes two raw files of the same engine via `node scripts/evals/product.mjs compare BASE CANDIDATE`. Reuse supplied evidence unless new execution is requested or necessary.
- For changes to the evaluator, run `make eval-smoke` and `node --test scripts/test-ai-eval.mjs scripts/evals/product.test.mjs scripts/evals/run.test.mjs`. For a product change, inspect `make test-plan` and select the affected tests. These checks alone do not run the product matrix.
- For an explicit product evaluation, build the node and protocol for the candidate as documented. Use synthetic accounts. Run `node scripts/evals/run.mjs --out tmp/evals/NEW_RUN --capture`, replacing NEW_RUN with a fresh name. Add `--baseline PREVIOUS_DIR` when the previous run is available. Keep failed attempts. Do not compare screenshots or reports from different run settings as equivalent.
- For a specific source review, discover case IDs with `node scripts/ai-eval.mjs --list-suites`. Preview the selected suite with `--suite PATH --list`. Only use a model when requested or configured for the task. Run `node scripts/ai-eval.mjs --suite PATH --case ID --report OUTPUT` for the selected case. Use `node scripts/evals/product.mjs calibrate OUTPUT` for the separate blind controls. Keep raw conversations and credentials out of prompts and reports.

## Interpret the evidence

Report revision, dirty status, profile, executed and missed checks, failures and artifact paths. Distinguish product assertion failures from setup, cleanup or missing evidence. If the UI says sent, check the recipient count independently. Custody does not prove recipient delivery.

For each new failure, open the owning assertion from the review and link the regression ID if present. Reproduce before changing code or proposing new controls. If the task includes a fix, rerun the affected scenario under the same profile. Keep synthetic agreement, human labels, accessibility review and physical-device acceptance separate. A local result cannot approve a release.

# Merging a pull request

1. Branch from an up-to-date `origin/main`. Run the affected tests and open the PR with `./scripts/create-pr.sh -- <gh pr create options>`. Record what you tested and which checks still need CI.
2. Wait for review and the protected checks on the current candidate. If the base advances, update the branch or let the configured merge queue test the new combination. A previous head's green checks do not authorize a merge.
3. Inspect the first failing job. Fix a source or fixture defect on the PR. For a confirmed infrastructure failure, rerun the affected jobs and inspect their new results. Squash merge after the current candidate satisfies protection.
4. Follow the push workflows for the resulting main SHA. Open the UI scope job summary to see whether desktop Chromium ran again or refers to a verified PR run. The linked run owns its validated desktop report. Linux coverage, Health and the main UI gate stay fresh. See the per-workflow rules below.
5. For Stable, wait for all required main evidence on the intended commit and follow the [release procedure](updates.md). The PR result alone cannot authorize publication.

## Desktop Chromium reuse

A same-repository PR can supply its 16 macOS and four Windows Chromium shards after a single squash merge. The verifier checks the PR number, latest successful UI workflow, full-candidate checkout, ordered base and head parents, identical Git tree, and retained Chromium report. If the latest PR workflow is still finishing, the verifier checks the same run and attempt up to six more times at 15-second intervals. A replacement or unsuccessful run selects fresh desktop tests. Evidence expires after 24 hours. Missing, ambiguous or unavailable evidence selects fresh tests. PRs, merge groups, scheduled runs and manual runs continue through normal scope selection.

The repository Actions variable `DESKTOP_UI_REUSE` controls rollout. Its default records eligibility while running both sets. Compare the linked PR report with the fresh main results before setting it to `enabled`. Set it to `off` to force fresh execution without a lookup. Investigate any divergent result before enabling or expanding reuse. A manual UI dispatch runs fresh tests for diagnosis. Release eligibility remains tied to the main push workflow.

See [CI maintenance](ci-maintenance.md) for scope and runner policy and [Git standards](../specifications/git_standards.md#pull-request-merge-strategy) for merge strategy.

## Post-merge test results

On a single, non-forced squash push to main, CI and Backend E2E can verify a
successful first-attempt PR workflow against the actual checkout and identical
Git tree. The verifier checks a full-candidate receipt, executed steps and
retained result artifacts for the selected jobs. A missing receipt, expired
artifact, failed or retried candidate, different tree, or unavailable API
selects the original execution path. The accepted result links to the original
PR run. Main never downloads or runs a PR executable through this mechanism.

| Main workflow | Eligible PR evidence | Fresh main work |
| --- | --- | --- |
| CI | macOS remaining-workspace results for eligible renderer, prose or isolated CI changes, accepted by the main collector | Linux and Windows workspace execution and coverage, native macOS Host coverage |
| Backend E2E | Windows and Intel macOS backend processes and large-folder tests | Native UI on all three platforms |
| UI E2E | Desktop Chromium under its existing switch. A full UI receipt and first-pass lane evidence can cover Firefox or the WebKit and optional-pack group independently | Linux shards and merged coverage, Health and the final main gate |
| Sanitizers | Audit only | Build and execute the instrumented archive and all eight partitions |
| Mutation Testing | None | The pinned runner contract. Deep mutation samples run on schedule or dispatch |
| CodeQL, Gitleaks, Scorecard | None | Publish main security analysis, scan pushed history, or assess repository state respectively |

macOS remaining-workspace reuse additionally requires the entire push diff to
contain only eligible ordinary prose or additions/edits to regular TypeScript,
TSX and CSS files under `frontend/src`, or regular-file edits to the Pages workflow, UI E2E workflow or its shard-orchestration test. Rust, other workflow, dependency, toolchain,
deletion and mixed changes retain fresh macOS execution. A first-pass PR
previously passed on the same tree as an independently failing main macOS
shard. Exact-tree checks establish source identity; they cannot establish that
two hosted images, runtime schedules or toolchain binaries were identical.
Purely scoped PRs that did not execute the full suite cannot supply its receipt.

A retry elsewhere in the PR UI workflow is acceptable only if the final gate verifies the candidate and each reused portable producer and its required collector succeeded on attempt one. Firefox additionally requires its executed suite, report validation, upload and a live report artifact. Missing evidence runs the corresponding lane on main.

Site deployment is path-triggered and publishes the main site. Dependency
Review and AI Eval have their own PR or manual triggers; they add no ordinary
main push repeat. The main failure responder only allocates diagnostic work
for an unsuccessful upstream run.

`MAIN_CI_REUSE` defaults to enabled for the new result paths. Set it to
`observe` for a fresh comparison or `off` to force fresh execution.
Additional UI reuse also requires enabled desktop reuse. Direct pushes without
verified PR provenance and merge groups retain fresh execution. PR checks,
release builds and tag authorization remain under their existing owners.

## ASan reuse pilot

The weekly sanitizer workflow samples the five most recent main push sanitizer
runs; supply explicit merge SHAs to inspect other runs locally:

```sh
node scripts/ci/asan-reuse-audit.mjs MAIN_MERGE_SHA
```

Use an authenticated GitHub CLI with read access. Each row checks the squash
parents and tree, the successful full PR union, and retained reports from all
eight producing attempts. It records first-attempt and latest main conclusions
separately so a successful retry does not erase a discrepancy. PR shard runner
minutes exclude the archive build, queue and unsuccessful attempts. Final tail
minutes measure how far the sanitizer workflow finished after all other push
workflows on that commit, including reruns. A pending workflow leaves the
metric unknown. This retrospective estimate does not model changed queue
contention. Expired or unavailable evidence yields an unverified observation.
PR metadata and artifact names alone cannot certify identical host or compiler
binaries across runs. Main continues to execute the full sanitizer acceptance.

## macOS archive reuse audit

Run the read-only comparison while both one-day binary artifacts remain available.
It requires GitHub CLI read access and `unzip`.

```sh
node scripts/ci/asan-reuse-audit.mjs --macos MAIN_MERGE_SHA
```

The audit binds the tested PR merge parents and Git tree to the squash commit.
On each side it selects the metadata and binary artifact from the same successful
archive producer attempt, verifies GitHub's digest for the downloaded metadata,
and reads the producer's OS build and runner image version from job setup.
The output compares the manifest's compiler, architecture, build configuration,
inventory, debug symbol and archive identities. Build seconds cover the sealed
archive production step. They exclude queues and transfer, and do not measure
critical-path savings. Missing or ambiguous evidence selects a fresh main build.

The audit reads only metadata and logs. Its archive hashes are producer claims,
and matching version strings cannot attest compiler executables or transitive
native tools. Cross-run executable reuse requires a producer trusted for main.
Keep the existing main build and its same-workflow consumers even when all
recorded fields match.

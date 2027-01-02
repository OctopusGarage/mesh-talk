# Merging a pull request

1. Branch from an up-to-date `origin/main`. Run the affected tests and open the PR with `./scripts/create-pr.sh -- <gh pr create options>`. Record what you tested and which checks still need CI.
2. For a [draft against main](../ci-maintenance.md#pull-request-admission-and-capacity), mark it ready to start protected platform verification. Wait for review and the protected checks on the current candidate. If the base advances, update the branch or let the configured merge queue test the new combination. A previous head's green checks do not authorize a merge.
3. Inspect the first failing job. Fix a source or fixture defect on the PR. For a confirmed infrastructure failure, rerun the affected jobs and inspect their new results. Squash merge after the current candidate satisfies protection.
4. Follow the push workflows for the resulting main SHA. Inspect the job summaries to identify each accepted PR result and any lane that executed again. Coverage is published against the main commit. See the per-workflow rules below.
5. For Stable, wait for all required main evidence on the intended commit and follow the [release procedure](../updates.md). The PR result alone cannot authorize publication.

## Desktop Chromium reuse

On main pushes UI E2E only publishes frontend coverage. The verifier checks
the latest same-repository PR run, exact candidate tree and parents, first-pass
unit job, five Linux Chromium shards, collectors and retained reports.
Evidence expires after 24 hours. The candidate collector seals the unit LCOV
and browser LCOV together after validating the unit provenance. Verify the
artifact ID and digest against that job and check both file and line maps.
Stage the pair for this push before skipping either producer. Missing,
invalid or unstaged evidence runs both producers. A failed publication
fails the coverage check.

`DESKTOP_UI_REUSE` and `MAIN_CI_REUSE` default to enabled. Setting either
to `off` forces fresh coverage. PRs, merge groups, scheduled runs, dev pushes
and manual runs retain their existing suites.

See [CI maintenance](../ci-maintenance.md) for scope and runner policy and [Git standards](git-workflow.md#pull-request-merge-strategy) for merge strategy.

## Post-merge test results

On a single, non-forced squash push to main, CI can verify
successful first-attempt PR jobs against the actual checkout and identical
Git tree. The verifier checks a full-candidate receipt, executed steps and
retained result artifacts for the selected jobs. A missing receipt, expired
artifact, failed final candidate, different tree, or unavailable API
selects the original execution path. The accepted result links to the original
PR run. Main never downloads or runs a PR executable through this mechanism.

| Main workflow | Eligible PR evidence | Fresh main work |
| --- | --- | --- |
| CI | Linux default and ignored partitions, and Windows workspace partitions, when their complete report sets can be published for the main SHA. macOS remaining partitions use the additional input rule below. | Linux headless node build and idle measurements, instrumented macOS Host; fresh platform tests when verification or coverage import fails |
| UI E2E | Verified unit and Linux Chromium LCOV pair | Publish both reports, rerun unit and Linux shards on a miss |
| CodeQL, Gitleaks | None | Publish main security analysis or scan pushed history |
| Scorecard | None | Weekly and branch-protection posture assessment (scheduled or manual, not main-push-coupled) |

Backend E2E, Sanitizers and Mutation Testing have no ordinary main
push trigger. Their PR and merge-group checks remain required where configured.
Backend core runs the standalone CLI on Windows and Ubuntu. The historical
`backend-core-macos-26-intel` artifact label remains for compatibility. Read the actual platform from the
execution report.
Scheduled and manual runs retain their own checks.

macOS remaining-workspace reuse additionally requires the entire push diff to
contain only eligible ordinary prose or additions/edits to regular TypeScript,
TSX and CSS files under `frontend/src`, Playwright TypeScript under `frontend/e2e`, renderer locale JSON, public site pages and their styles, scripts, diagrams and translations, desktop Host Rust files under `src-tauri/src`, or regular-file edits to the Pages workflow, UI E2E workflow or its shard-orchestration test. Shared Rust, other workflow, dependency, toolchain,
deletion and mixed changes retain fresh macOS execution. A first-pass PR
previously passed on the same tree as an independently failing main macOS
shard. Exact-tree checks establish source identity; they cannot establish that
two hosted images, runtime schedules or toolchain binaries were identical.
Purely scoped PRs that did not execute the full suite cannot supply its receipt.

A change to a verification workflow, one of its called workflows, a shared local Action
or a CI helper selects fresh work for the affected workflow. Incomplete change
lists also select fresh work. The first merge of new verification code exercises
its fresh path. Measure reuse on a subsequent eligible merge.

For Rust CI, a successful partial rerun on an unrelated platform can retain
first-pass evidence. GitHub may copy jobs under new IDs. Compare the original
and latest successful steps, run, head SHA and start and finish timestamps for
every required job on that platform. A changed interval, unsuccessful first
attempt, or incomplete job list requires fresh execution. Linux includes the
separate static checks and both archive and idle evidence. Windows includes all
eight partitions. Both require the shared frontend producer. The final gate
must still certify the exact candidate and the additional macOS input rule
still applies.

Rust coverage imports use immutable artifacts from the successful PR jobs,
check the archive and coverage digests, and read only the receipt and LCOV
data. Each platform falls back independently if its reports cannot be validated
and published to Codecov for the main commit. With verified Linux coverage, main builds only the headless node from the locked workspace for its idle measurement. The Linux producer only restores the frontend and installs Tauri dependencies on the fresh path. Crash diagnostics still require both pinned Cargo tools on a reuse hit.
Security analysis, deployment and release authorization retain their main workflows.

Site deployment is path-triggered and publishes the main site. Dependency
Review runs on PRs and merge groups. AI Eval runs scheduled or manual
product checks separately from its PR contracts. Neither repeats on a main push. The main failure responder only allocates diagnostic work
for an unsuccessful upstream run.

`MAIN_CI_REUSE` defaults to enabled for the new result paths. Set it to
`observe` for a fresh comparison or `off` to force fresh execution.
Direct pushes without
verified PR provenance and merge groups retain fresh execution. PR checks,
release builds and tag authorization remain under their existing owners.

## ASan reuse pilot

With a main push trigger restored, the ASan verifier could accept first-pass results for frontend, site, desktop Host source and resources, prose and explicitly isolated workflow changes. The verifier checks every actual instrumentation control, partition and report plus the union. Scheduled and manual runs execute the complete cohort.

Weekly runs exercise the real archive, all eight shards and the union.
The local comparison reads historical push runs only. With no arguments it
inspects the last five. To select an older merge, supply its full SHA.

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
binaries across runs. The audit counts only independently executed main runs as comparisons.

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

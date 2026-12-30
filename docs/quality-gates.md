# Quality gates and release evidence

The gate verifies outcomes, not just process exit codes. A successful compiler,
high line coverage, or a browser mock is not proof of a correct native release.
Keep implementation plans and transient verification logs outside the repository.

## Change review

Prefer independently reviewable PRs with one feature or mechanism. Record the exact
tested commit, executed commands, failing-baseline evidence, native runner links,
and limitations in the PR. Follow the [validation stages](testing-feedback-loop.md#validation-stages-and-agent-responsibilities)
for affected feedback and boundary evidence; comprehensive local preparation is
optional, and current-candidate protected CI remains required before merge.
Use the existing [PR preparation entry point](testing-feedback-loop.md#fast-pr-creation-and-optional-full-local-preparation)
when comprehensive local evidence is needed. The full health gate builds frontend
assets before Tauri compilation, including on a fresh checkout.

[CI maintenance](ci-maintenance.md) owns efficiency and reliability decisions.
Gate scope, evidence requirements and release acceptance remain owned here;
an optimization proposal does not itself authorize reducing them.

For each applicable scenario, assert externally observable outcomes. A test should
fail with the old implementation or a deliberate incorrect mutation. Do not weaken
assertions to accommodate unexplained failures.

| Change                 | Required scenarios in addition to the happy path                                                                               |
| ---------------------- | ------------------------------------------------------------------------------------------------------------------------------ |
| Persistent state       | Reopen/restart, append after torn record, read/write failure, owner isolation, no memory-only success after failed persistence |
| Permissions/privacy    | Allow and deny, revocation after existing session, restart recovery, unknown peer/device, group vs direct-message boundaries   |
| Async UI/media         | Account switch/logout while request is pending, late response rejection, failed save and retry, media cleanup                  |
| Multiple devices/files | Every destination, one logical history record, sender restart before recipient download, revoked access                        |
| Platform/native UI     | Real Tauri IPC and window/process state on the affected OS, negative control, runner/desktop/GPU limitations                   |
| CI/release scripts     | Real fixture files, missing/partial evidence, tool failures, changed source and stale artifacts                                |

Rust unit/integration, real multi-process backend E2E, browser UI tests, and native
desktop tests answer different questions. A VM/Xvfb/software-renderer pass does not
establish that a reported physical GPU or VMware compositor fault is fixed.

A clean exact-current-main promotion into dev may use the
[trusted main synchronization proof](ci-maintenance.md#synchronizing-an-accepted-main-source-into-dev)
for PR preparation. Its source must already satisfy the existing complete trusted
main-push acceptance owner, and dev still requires its own integration checks.
Ordinary source changes retain the configured local patch coverage target.

## Test quality and evidence

`node --test scripts/diagnostics/*.test.mjs` runs in three-platform CI and the health
gate. Python 3.11+ is required for archive regressions; CI pins Python 3.12. The
diagnostic suite includes actual release-script execution with deliberate verifier
failures, real ZIP corruption fixtures, and release-state changes after verification.
Full health requires cargo-deny, cargo-machete, typos, Gitleaks, ShellCheck and
actionlint; missing tools fail rather than being silently skipped. CI installs them
explicitly. `--fast` remains a clearly labeled partial local check.

For full-scope candidates, Health runs inside the UI orchestrator for every PR and
merge candidate, and independently on its weekly/manual triggers. All three
platform diagnostic suites remain mandatory. The complete frontend unit suite
runs once with coverage on Linux; its platform branches use explicit mocks,
while real browser/native behavior retains the platform matrices. Source-only
formatting, type/lint and dependency policy run once. The Linux coverage producer seals
its line map for same-run UI consumers; source, workflow, run, attempt and digest
must all match. Superseded PR and merge candidates are cancelled automatically. Every main push
has its own verification group, preserving pending commits for release evidence.
Health uses a distinct caller-workflow/event namespace, so independent manual or
scheduled runs cannot cancel the UI caller or its same-run evidence producer.

Inert documentation PRs may omit unrelated product execution only after the
[documentation scope owner](ci-maintenance.md#documentation-only-pr-scope)
proves eligibility against the exact tested merge. Required check identities
remain present and validate that decision; their success means the product work
is not applicable, not that its tests ran. Applicable documentation and security
checks still run. Failed selection, mixed changes and authority inputs cannot
qualify. Main pushes, merge groups, schedules and manual runs retain complete
execution. Release consumers require checks from the owning successful trusted
main-push workflow suite, never PR-only scope decisions.

Main branch protection requires direct execution checks instead of runner-backed
copies of their aggregate result. `scripts/ci/required-checks.mjs` owns the direct
release policy and replacement mapping. Development-only dependency profiles use the
[exact-merge CI scope owner](ci-maintenance.md#dependabot-development-acceptance)
and retain the existing `dev` required `verify` compatibility context, whose Linux
producer requires actual selected npm acceptance. That exception cannot authorize
main or release acceptance. Source and all platform checks are
individually required for main; Windows requires its build producer and all archive
consumers. Release acceptance requires the exact-source workspace CI, Gitleaks and CodeQL
checks listed in the [release policy](updates.md#publish-nightly-builds). A newer failed, pending or
missing check still rejects the exact source. Stable repeats this strict check
immediately before public container upload and final release publication, after
lengthy preparation; Nightly retains its final strict recheck. To inspect a migration, run
`node scripts/ci/migrate-required-checks.mjs OWNER/REPO main PR_NUMBER --plan`.
Use `--apply` only after the replacement checks pass on the current PR head. The
command validates each bound GitHub App, rejects a changed candidate/policy,
preserves strictness and unrelated checks, and verifies the readback. A missing
old context before migration is pending, never permission to bypass a gate.
Diagnostics run on the actual native test machine; a probe on another VM cannot
certify that machine's network capability. Windows gates explicitly use Bash;
opening a script through a file association does not establish execution.

Mutation testing uses pinned cargo-mutants 27.1.0 and examines all Rust workspace
members on daily and manual runs. PR, push and merge-queue runs validate the pinned
runner with real fixture crates; they do not sample product mutations. See the
[mutation execution policy](testing-feedback-loop.md) for ownership and budgets.
Each broad run rotates through one of 256 round-robin samples. The existing
[mutation evidence owner](../scripts/release/mutation-evidence.mjs) partitions
that exact selected set into bounded chunks; worker count may grow without
changing the sample. Each worker retains one in-place mutation process,
incremental compilation, the symbol-free `mutants` Cargo profile and the existing
workspace-root cache. Every mutant still tests the complete workspace through the
pinned cargo-nextest runner. Scheduling and deadlines belong to that owner, the
[Nextest profile](../.config/nextest.toml) and the workflow rather than duplicated
numeric assumptions in documentation.

Deep runs execute one complete unmutated workspace baseline before admitting
workers. Its receipt must attest actual successful execution, complete inventory,
source, configuration and tool identities. Workers verify the immutable artifact
against trusted current-run producer outputs before skipping their own inline
baseline. A successful producer from an earlier attempt of the same run may be
reused by a failed-only rerun; another source or run cannot qualify it. Raw
cargo-mutants reports in this mode must contain no inline `Baseline` outcome;
never fabricate one. Shared execution uses the Linux kernel owner for separately grouped tool work;
normal exit, cancellation and build cleanup must verify complete retirement before
any baseline or worker result is sealed. Missing acknowledgment is incomplete
evidence. Ordinary portable inline baseline execution remains supported.
Empty selections validate selection/tooling only and do not constitute baseline
evidence. Assess the baseline receipt and every planned worker report together.

Selected counts, completed outcomes, baseline evidence, tool exits and summary
counts must agree. A zero selection is recorded explicitly and may have no report;
a stale report is rejected. Real dependency-free fixtures exercise the pinned CLI,
caught/advisory outcomes, baseline failure, empty selection, hanging mutations
and shared-baseline rejection through
`node --test scripts/release/run-mutants.test.mjs`. Individual process watchdogs
remain distinct from the complete-suite deadline: intentional hanging-mutant
controls retain the pinned tool's caught classification, while a failed baseline
or inconclusive tool-level timeout never qualifies acceptance.

Survivors remain advisory and must be triaged in review. Unviable mutants are not
caught mutants. Timeouts, usage/diff/internal errors, absent reports and incomplete
sweeps fail the job: they are inconclusive, not successful validation. The full sweep
still has a runtime budget; a timed-out sweep is not represented as complete.
Report formats and exit codes follow [cargo-mutants documentation](https://mutants.rs/mutants-out.html)
and [the pinned exit-code definitions](https://github.com/sourcefrog/cargo-mutants/blob/v27.1.0/src/exit_code.rs).

Coverage remains a signal, not a substitute for assertions or mutation review. Do
not count test-module lines as production-only coverage, unviable mutants as killed,
or skipped/inconclusive native scenarios as passed.

## Release workflow

Tag pushes and dispatches with `publish_release=false` build and verify a draft:

`preflight → 6 desktop target jobs → aggregate verification → draft upload → downloaded-draft verification`

A dispatch with `publish_release=true` reuses that verified build:

`preflight → resolve verified build → download evidence and draft → re-verify → current-source CI and container checks → final snapshot guard → publication`

Preflight rejects version/tag mismatches, tags not already merged into main and
published releases. Workflow runs for the same ref are serialized. A branch dry run
uses `v<version>-ci.<run-id>` archive names and never writes a GitHub release.

Each platform signs its ZIP and records build provenance. Builds only upload workflow
artifacts; they cannot independently publish or update a release. The aggregate job
requires exactly 12 ZIPs (six desktop target archives and six headless
archives), 12 signature bundles and one nonempty CycloneDX SBOM: 25 release assets.
Native builds reuse the Tauri CLI installed by `npm ci` from the committed lockfile,
instead of compiling an unpinned latest CLI independently on every runner.

The gate verifies signatures against the exact repository, workflow and source ref,
and provenance against the exact source commit on GitHub-hosted runners. It checks
ZIP members before extracting individual installers for native inspection: duplicate
or unsafe members, symlinks, unexpected formats, blank/partial/duplicate/wrong
checksums and empty installers are rejected.
The macOS ZIP contains the DMG and checksum manifest; the app is inside the DMG.

Metadata inspection never executes or installs application binaries:

- macOS: inspect actual DMG UDIF structure and embedded app with 7-Zip; check its
  version and executable architecture.
- Windows: inspect PE version and bootstrapper architecture, MSI ProductVersion and
  target-specific x64/Arm64 Template. An x86 NSIS bootstrapper installing a native app is valid.
- Linux: inspect Debian/RPM version and architecture, AppImage format and embedded ELF.
  Use `unsquashfs -cat` at the runtime's validated ELF-derived filesystem offset,
  without executing AppImage; 7-Zip codec support differs across operating systems.
  The offset calculation follows the [official Type 2 runtime](https://github.com/AppImage/type2-runtime/blob/main/src/runtime/runtime.c).
  AppImage has no application-version metadata; bind its `.text` and `.rodata` to the
  versioned Debian executable, normalizing only Tauri's fixed-width bundle-type markers.
  Any other code/constants difference fails.

This is artifact correctness verification, not proof that installation, OS trust
prompts, every desktop/GPU, or every application feature works. Native functional
tests remain necessary. The SBOM is checked for inventory and byte equality between
workflow and draft; it does not have a separate signature bundle.

Only after all workflow assets pass are they centrally uploaded to a draft. Draft
status is rechecked immediately before upload. The actual draft is re-downloaded and
re-verified; its bytes must equal workflow output and GitHub asset digests. Evidence
binds the repository, source SHA, release ID and each asset ID/size/digest.

Tag pushes keep releases as drafts. To explicitly publish a verified stable tag:

```sh
gh workflow run release.yml --ref vX.Y.Z -f publish_release=true
```

The publishing dispatch does not compile again. It resolves the latest eligible
successful build for the exact repository, source commit, stable tag and release
workflow, including successful downloaded-draft verification. A newer failed or
incomplete build blocks publication; an older success cannot mask it. Missing,
expired or ambiguous verification evidence also blocks publication.

The dispatch downloads that build's `verified-release-evidence` and container
artifacts, then downloads the current draft. It re-verifies signatures, provenance,
installer metadata and the recorded snapshot, including repository/source/tag,
release and asset IDs, sizes, digests and actual file bytes. It then requires
current-source CI, every direct Health check, UI/backend E2E, Gitleaks, Scorecard, all
three CodeQL languages and no unresolved main code-scanning alerts, plus container
smoke tests before publishing relay images. Missing, running, skipped or failed
checks stop publication. The latest check run is used; an older success cannot mask
a newer failure.

Immediately before publication, the gate rechecks draft state and all bound asset
identities/digests, then publishes by the verified release ID, not just a mutable tag
lookup. If checks are pending, wait and rerun the publishing dispatch after they
complete; no duplicate compilation or manual cancellation is needed. Do not manually
publish, edit assets or move tags while a release workflow is active: GitHub does not
provide one atomic transaction covering asset writes and publication, and workflow
concurrency cannot lock external administrator actions. Published versions are never
rebuilt or overwritten by this workflow; use a new version for corrections.

The `verified-release-evidence` workflow artifact and job summary retain source and
asset hashes. A failed build, verifier or metadata tool leaves the release unpublished.

To run the gate locally (requires cosign, gh, Python 3.11+, exiftool, msiinfo, dpkg-deb,
rpm, rpm2archive from `rpm2cpio`, 7zz/7z and unsquashfs from `squashfs-tools`; the directory must contain only the 37 release assets):

```sh
bash scripts/release/verify-release.sh /path/to/assets vX.Y.Z X.Y.Z \
  OctopusGarage/mesh-talk refs/tags/vX.Y.Z <exact-source-commit>
```

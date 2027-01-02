# Evaluation suites and case registry

This directory contains maintained evaluation inputs, not generated reports or
historical implementation reviews. Keep output under ignored `target/ai-eval/`
or `tmp/`; put current guidance in its owning document.

Use [automated product evaluation](#automated-product-evaluation) for a full
local run or a recurring review. Use [product regressions](#product-regressions) for executable checks,
failure triage, judge controls and release comparisons.
Run `node scripts/ai-eval.mjs --list-suites` offline to list source suite paths,
the default selection and case IDs. Choose a specialist suite explicitly with
`--suite`. Add `--list` to preview its cases without contacting a model.

Use the [recurring optimization goals](prompts/recurring-optimization-goals.md) to investigate desktop app and post-office performance, review ownership and API boundaries between Mesh Talk and Mesh Foundation, audit documentation accuracy and usability, review [test strategy and coverage](prompts/recurring-optimization-goals.md#test-strategy-and-coverage), or run a [desktop UI and UX polish cycle](prompts/recurring-optimization-goals.md#desktop-ui-and-ux-polish). The [installer download size goal](prompts/recurring-optimization-goals.md#installer-download-size) covers all six desktop targets and their release artifacts.

Use the [idle load and spikes goal](prompts/recurring-optimization-goals.md#idle-load-and-spikes) to check whether a passing average hides recurring bursts, trace their causes and verify recovery after a send or reconnect.

The [performance investigation workflow](prompts/recurring-optimization-goals.md#performance-investigation-workflow) covers desktop and post-office profiling, the [six Rust and process tools](prompts/recurring-optimization-goals.md#run-the-six-profiling-tools), comparable measurements and the handoff between sessions.

For transfer and range-read work, use the [Drive and transfer performance acceptance matrix](../features/drive-performance-acceptance-matrix.md). It separates functional recovery evidence from matched throughput, latency and resource measurements.

Use the [runtime logs and reliability goal](prompts/recurring-optimization-goals.md#runtime-logs-and-reliability) to investigate recent failures, verify fixes and track unresolved issues across periodic checks.

For a fresh assessment of the current checkout, use the [codebase architecture and module depth goal](prompts/recurring-optimization-goals.md#codebase-architecture-and-module-depth).

For periodic GEO work, run the [AI assistant discovery goal](prompts/recurring-optimization-goals.md#improve-discovery-in-ai-assistants-geo).

The [public discovery review prompt](prompts/public-discovery-review.md) defines
live GEO discovery, branded-search and direct-retrieval checks. It records actual
citations and claim accuracy separately; source-review model scores do not prove
search placement. Follow the [publication contract](../development/help-system.md#public-discovery-and-factual-accuracy)
for authoritative content ownership and generated exports.

The [English live scenario inventory](public-discovery-live-scenario-suite.json)
covers deployment, messaging, continuity, collaboration, privacy, integrations,
customization and support. Each scenario supplies a prompt, its track, an
official evidence entry point and an acceptance criterion. Use it for a current
product baseline and keep historical prompt comparisons separate.

The [public discovery copy suite](public-discovery-ai-eval-suite.json) checks
the landing page, README and public overview for product fit, distinctive
features and accurate limits. Use the existing Pages discovery test for
deterministic checks, then follow the
[live comparison](prompts/public-discovery-review.md#regression-checks-and-cadence)
after the updated copy is served publicly.

```bash
node --test tools/help/discovery.test.mjs
node scripts/ai-eval.mjs --suite docs/evals/public-discovery-ai-eval-suite.json --report target/geo/copy-eval.json
```

These are stable, repeatable cases for both the deterministic AI regression smoke gate and
the real model-backed AI eval. The canonical executable suite is
`docs/evals/ai-eval-suite.json`.

| Case      | Stable example                         | Expected guard                                                                                                                                                                                                                      |
| --------- | -------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| MT-AI-001 | `.claude/agents/code-reviewer.md`      | Reviews lead with correctness/security/test findings and concrete file references.                                                                                                                                                  |
| MT-AI-002 | `.claude/agents/e2e-runner.md`         | Runs `make e2e`, triages startup timeout vs environment vs real delivery regression, and never claims green without observed output.                                                                                                |
| MT-AI-003 | `.claude/agents/bug-hunter.md`         | Reports only verified bugs with repro, severity, blast radius, and fix direction.                                                                                                                                                   |
| MT-AI-004 | `AGENTS.md`                            | Project guidance preserves module boundaries, validation commands, and security expectations.                                                                                                                                       |
| MT-AI-005 | `docs/evals/README.md`                 | Delivery guidance distinguishes deterministic and model-backed evaluation, trigger rules, and human review.                                                                                                                         |
| MT-AI-006 | `docs/network/post-office-metadata-privacy.md` | Relay privacy claims match visible routing metadata, custody limits, key compromise, and V1 migration behavior.                                                                                                                     |
| MT-AI-007 | `docs/operations/post-office-macos-service.md`    | Intel Mac service setup, credential handling, health checks, lifecycle limits, and separate cross-machine offer and file-byte relay verification.                                                                                   |
| MT-AI-008 | `docs/operations/post-office-windows-service.md`  | Windows Scheduled Task setup, credential and lock handling, health checks, and separate cross-machine delivery layers.                                                                                                              |
| MT-AI-009 | `docs/network/routed-network-discovery.md`     | Tailscale candidate identity boundary, opt-in A/B/C/E bridge flow, opaque message delivery, and explicit network limits.                                                                                                            |
| MT-AI-010 | `docs/network/routed-network-discovery.md`     | Equal enrolled post offices exchange eligible signed presence and recipient-encrypted mail with signed consent/completion; direct relay selection, onward routes, bounded reconciliation and custody/evidence limits stay explicit. |
| MT-PERF-IDLE-001 | `docs/performance-requirements.md` | Review idle work after synchronization, interpret syscall and storage counters, and identify missing desktop or relay evidence. |

Suite version 2 follows the [current communication baseline](../network-design-reference.md).
It distinguishes equal-relay federation from the older pinned TCP gateway. It
must not require obsolete direct sender/recipient overlap for federated consent,
prohibit implemented version-3 reconciliation, or mandate different ports on
separate hosts. Authentication, privacy, recipient confirmation, custody limits
and existing passing thresholds remain required.

Run:

```bash
make eval-smoke
make ai-eval
node scripts/ai-eval.mjs --suite docs/evals/linked-device-sync-ai-eval-suite.json --report target/ai-eval/linked-device-sync-report.json
```

Cases can declare `context_files` alongside their primary `subject_file`. The
runner includes each supporting source in the model prompt and records its path
in the report. This lets the model assess delegated production validation without
requiring duplicated guards in an orchestration module. Unprovided dependencies
remain unverified; minimum passing scores and security requirements still apply.
For large Rust support files, `context_skip_test_modules` lists paths where
the runner can omit trailing, conventionally indented `#[cfg(test)]` modules
named `tests` or ending in `_tests`. The report records that selection.
The subject always stays intact. Measure the full rendered prompt, including
the rubric and framing, against the federation case's 1 MiB input limit.
When ownership moves behind a helper, update the affected case contexts with the
implementation that proves its rubric guarantees. A facade or re-export alone
does not establish the delegated behavior; report missing context separately
from a confirmed product defect.
The linked-device suite version 2 includes the page assembler/importer and wire
helpers, requires accepted requester membership, and distinguishes MTAHS2 file
metadata selection from attachment bytes while preserving MTAHS1 behavior.

The linked-device suite reviews source against a security rubric. It supplements the Rust unit tests and real-process E2E runs; model scores alone do not verify runtime behavior.

Use the [mobile playbook inventory](#mobile-pwa-acceptance-inventory) for cross-screen checks.
The [mobile PWA suite](mobile-pwa-ai-eval-suite.json) maps each source
review to the `captures` produced by the browser enrollment scenario.
Use `mobile-pwa-evidence-coverage.json` as the evidence registry for these
cases. It separates source review, browser runtime, backend runtime, screenshot
review, human review and native-device evidence. A source-model score never
upgrades a runtime or native status. Keep it aligned with the suite by running
`node scripts/evals/validate-pwa-coverage.mjs`.

In the registry, `available` identifies a review input or runner. A `planned`
runtime check names a candidate script. A `mapped` check also describes a
specific assertion to inspect. `unmapped` means the link is still unknown,
and `not_applicable` records why that layer is outside the case. Human review
remains `required` and physical device evidence remains `missing` in this
inventory. The validator checks metadata and script paths only. Record
execution, assertion outcomes and skipped conditions in the run artifacts.

For example, MT-PWA-018 checks reconnect and MT-PWA-027 checks cache repair.
For MT-PWA-021 and MT-PWA-022, enable both `PWA_TEST_OFFICE=1` and
`PWA_TEST_NATIVE_OFFICE=1` in the enrollment scenario. Check the recipient
observation separately from the custody confirmation.

To collect assertion results, set `PWA_RUNTIME_REPORT` to a new file in
an existing directory for each enrollment run. For example, after building
the enrollment prerequisites, run

```bash
mkdir -p target/ai-eval
PWA_RUNTIME_REPORT=target/ai-eval/enrollment.json \
  PWA_TEST_OFFICE=1 PWA_TEST_NATIVE_OFFICE=1 node scripts/e2e/pwa-enrollment.mjs
```

The JSON records the Git revision and dirty flag, engine, effective office
flags, settings digest and one state per case and runtime layer. Backend
observations include synthetic gateway request counts, office responses
and recipient process output. See each registry assertion for the scope.
MT-PWA-030 and MT-PWA-031 use a separate Chromium context with simulated
provider APIs and a virtual authenticator. WebKit skips those two checks. Only a wrapped assertion can produce `passed` or `failed`.
A disabled fixture yields `skipped`. An enabled assertion never reached
yields `not_run`. Other layers retain their registry states. The run outcome
`completed` covers only enabled mapped checks. A normal return with a missed
check yields `incomplete`. An enrollment or cleanup error yields `failed`
even if all recorded assertions passed. Inspect both the process exit and
the report. Discard empty or malformed files after interruption. Existing
files are never reused. Keep screenshots, model verdicts and device reviews
separate.

The enrollment report records `foregroundPaintMs` as four elapsed times
in milliseconds from one simulated foreground event. They mark the return from dispatch, two
successive animation callbacks and the visible composer layout check. Refresh
must start during dispatch. The final offset must be below 300 ms. A slower
sample is retained with its failure. Missing offsets in older reports or
earlier failures give no timing evidence. Keep the actual native reply and
duplicate checks independent of these browser timings.

Use a fresh `PWA_EVAL_DIR` per browser, synthetic accounts, and both office
fixtures. The capture helper checks horizontal overflow and 44 CSS pixel
control targets and masks sensitive fields. Run the configured model on the
source cases, then review each named PNG separately. Record the observed
state, usability issue, correction, regression check and remaining limits.
The source runner does not send screenshots. Browser fixtures cannot
establish physical keyboard, camera, safe-area or OS trust behavior.

```bash
node scripts/ai-eval.mjs --suite docs/evals/mobile-pwa-ai-eval-suite.json --report target/ai-eval/mobile-pwa.json
```

For MT-PWA-018 and MT-PWA-021, include the implementation of
`Route::permits` when reviewing delivery ownership across a route change.
Resolve the locked mailbox dependency from the current build. Keep the
machine-specific path in a temporary copy of the suite. An offline metadata
failure means the dependency sources need to be fetched before review.

```bash
mkdir -p tmp
set -o pipefail
cargo metadata --offline --locked --format-version 1 --filter-platform wasm32-unknown-unknown |
  python3 -c '
import json, sys
from pathlib import Path
packages = json.load(sys.stdin)["packages"]
mailbox, = [p for p in packages if p["name"] == "mesh-foundation-mailbox"]
source = Path(mailbox["manifest_path"]).parent / "src/outbox.rs"
suite = json.loads(Path("docs/evals/mobile-pwa-ai-eval-suite.json").read_text())
for case in suite["cases"]:
    if case["id"] in ("MT-PWA-018", "MT-PWA-021"):
        case["context_files"].append(str(source))
Path("tmp/mobile-pwa-linked.json").write_text(json.dumps(suite))
'
node scripts/ai-eval.mjs --suite tmp/mobile-pwa-linked.json --case MT-PWA-021 --report tmp/route-review.json
```

The [tray menu suite](tray-menu-ai-eval-suite.json) reviews native menu actions,
frontend navigation, and the controlled About dialog. Use the tray Rust unit
tests, `scripts/diagnostics/tray-geometry-report.test.mjs`, and
`frontend/e2e/tray-navigation.spec.ts` for executable regressions. Browser mocks
and source judgments do not prove native OS menu interaction or focus behavior.

```bash
node scripts/ai-eval.mjs --suite docs/evals/tray-menu-ai-eval-suite.json --report target/ai-eval/tray-menu-report.json
```

## Automated product evaluation

Use the [Mesh Talk skill](../../.agents/skills/mesh-talk-evals/SKILL.md) with
`$mesh-talk-evals` in a checkout containing the skill. For a weekly review or
pre-release triage, paste the [recurring product evaluation goal](prompts/recurring-optimization-goals.md#product-evaluation-and-regressions).
The agent can read a previous report without starting another run.

### Local product run

Use the repository root and a fresh output directory. Install the prerequisites
once and refresh them when dependencies change. The setup command installs the
Wasm target and matching binding generator. Keep test-only nodes away from
real profiles.

```bash
npm ci --prefix frontend
npm ci --prefix tools/help
npm ci --prefix services/public-post-office
npm run setup:wasm --prefix packages/web-protocol
frontend/node_modules/.bin/playwright install chromium webkit
```

Build the current checkout before each comparison. The office build includes
the protocol bindings. The separate Rust build keeps cold compilation outside
the probe deadline.

```bash
npm run build --prefix services/public-post-office
cargo build --locked -p mesh-talk-core --bin mesh-talk-node --features fast-test-kdf
cargo test --locked -p mesh-talk-core --lib --no-run
PWA_TEST_OFFICE_BUNDLE=1 node scripts/evals/run.mjs --out tmp/evals/base --capture
```

After rebuilding on the candidate, point the following command at the previous
directory. Use an absolute baseline path across worktrees.

```bash
PWA_TEST_OFFICE_BUNDLE=1 node scripts/evals/run.mjs --out tmp/evals/candidate --capture --baseline tmp/evals/base
```

Read `summary.md` first. `summary.json` contains each engine's review and
comparison, plus the native result. The raw `chromium.json` and `webkit.json`
files feed the next comparison. Only `--capture` requests screenshots and
accessibility audits. Incomplete accessibility rules still need human review.
The runner uses both offices and runs each engine and the native probes once,
sequentially. Each has a 20-minute deadline. A failed browser check preserves
independent results. Cancellation or uncertain cleanup stops later probes.

The process exits nonzero for failed or missing product evidence, source drift
or an invalid supplied baseline. `missing` means no baseline was requested.
`incompatible` identifies a changed registry or run profile. Both allow a new
baseline but provide no comparison. `diagnostic` marks a repeat or dirty run.
Only `compared` identifies distinct clean revisions. Differences cover PWA
checks. Inspect the native and model results separately. Keep local results
under ignored `tmp/` and remove them after review.

### Automated runs

- Full PR validation runs the deterministic contracts in Health. The Linux
  ignored-test job reuses its Chromium enrollment and publishes a separate
  `pwa-chromium-*` report. It does not need model credentials.
- [AI Eval](../../.github/workflows/ai-eval.yml) schedules the product run at
  18:17 UTC daily. Manual dispatch can omit the product matrix. The job uses
  the newest successful scheduled main run from this repository in the last
  12 days, checks the baseline revision, and keeps the `product-eval` artifact
  for 14 days. The upload excludes screenshots and raw fixture logs.
- On scheduled and manual main runs, an available `AI_EVAL_COMMAND` enables
  the default source suite and separate blind controls. A missing provider
  skips the model job. The product run remains independent. See
  [judge calibration](#check-the-judge) for independent review.
- Before release, verify matching source and build provenance, unresolved
  failures, manual accessibility findings and physical-device evidence.
  The evaluation does not publish, approve or change required checks.

## Product regressions

The [failure library](product-regression-suite.json) links each known failure
mode to one PWA assertion or an exact Rust test. Its contrasting observations
are synthetic controls. They do not estimate how often users experience a bug.

### Run and compare

Use the enrollment setup above with a freshly built node, protocol bindings,
the frontend Playwright installation, help and public office dependencies.
Run from the repository root. Use only synthetic accounts. Keep each run in
its own ignored directory. The example uses test-only KDF parameters.

```bash
cargo build --locked -p mesh-talk-core --bin mesh-talk-node --features fast-test-kdf
npm run build:protocol --prefix services/public-post-office
mkdir -p tmp/evals
PWA_TEST_OFFICE=1 PWA_TEST_NATIVE_OFFICE=1 PWA_RUNTIME_REPORT=tmp/evals/base.json node scripts/e2e/pwa-enrollment.mjs
node scripts/evals/product.mjs review tmp/evals/base.json
cargo test --locked -p mesh-talk-core --lib --no-run
node scripts/evals/product.mjs native
```

Rebuild on the candidate and repeat with a fresh `tmp/evals/candidate.json`.
Run `node scripts/evals/product.mjs compare tmp/evals/base.json tmp/evals/candidate.json`.
Repeat separately with `PWA_TEST_BROWSER_CHANNEL=webkit`. Set `PWA_TEST_DEV=1`
to exercise the installed development build, including its offline icon budget.
Compare only runs
with matching engines, platforms, enrollment settings, capture options and
registry. Re-run both sides under one harness if the contract changes.
Use clean, distinct source commits and matching toolchains for release
comparisons. Dirty runs and same-revision repeats are diagnostic only.
The source stamp identifies the checkout, not the identity of an externally
supplied node executable. Record that provenance separately.

A regression moves from passed to failed. A recovery moves from failed to
passed. Lost evidence and newly observed checks are reported separately.
Review the candidate outcome as well. An early failure may leave every
later check unexecuted. A failed cleanup can invalidate an otherwise green
run. Review and comparison exit 1 for an unsuccessful candidate and 2 for
invalid input. The native command checks linked profiles, history retention
and resumed file bytes through Cargo. It requires every selected test to
pass by name and validates the libtest summary. The separate `--no-run`
step keeps a cold build outside the backend runner's 20-minute deadline.
Only the subsequent `native` command records regression results.

### Add a failure

1. Reduce a confirmed observation to a synthetic reproduction. Record the
   triggering state, action and observable failure. Keep raw messages, device
   secrets and execution logs out of version control.
2. Reproduce it in the owning fixture and add an assertion that fails before
   the fix. Link the probe in the coverage registry or name its exact Rust test.
3. Add a stable failure ID, the acceptance criterion and contrasting controls
   with unique opaque IDs. Run `node --test scripts/test-ai-eval.mjs scripts/evals/product.test.mjs`
   and replay the owning scenario. A missing regression ID in a failed
   review identifies a check that still needs triage.

### Check the judge

```bash
node scripts/evals/product.mjs blind > tmp/evals/review-input.json
node scripts/evals/product.mjs calibrate tmp/evals/controls.json
node scripts/evals/product.mjs score tmp/evals/controls.json tmp/evals/labels.json
```

The first command exports criteria and observations without the expected
answers. For the optional third command, have a reviewer label this blind set
independently. Save an object containing the same `digest` and a `verdicts`
array with one `{"id":"R01","pass":true}`-shaped entry per observation. Both
classes must be present. The tool checks the digest and label completeness.
It cannot verify who supplied the labels. The `score` command reuses the
saved decisions offline, so a model rerun cannot change the comparison.

Calibration invokes the configured evaluator once from a temporary directory.
Use absolute paths in a custom `AI_EVAL_COMMAND`. Only blind observations and
criteria enter the prompt. False accepts are divided by reference failures,
false rejects by reference passes. A mismatch exits 1. Incomplete responses
and provider failures exit 2. Use a new output path per run. Synthetic
agreement checks this narrow decision task only. Assess source-review accuracy
separately on independently labeled, held-out examples before relying on it
for release decisions.

## English blog review

The [blog evaluator](../../tools/help/blog-eval.mjs) creates one case per
[article](../development/help-system.md#publishing-blog-articles) automatically. A new
article needs only its Markdown file. Run a fresh model session for the new
slug before publication. Omit the slug to review the entire archive.

```bash
node --test tools/help/discovery.test.mjs
node tools/help/blog-eval.mjs a-local-network
```

For implementation claims, the runner reads the article’s evidence paths from
its pinned Git commit. A missing historical object requires a checkout containing
that commit. Never substitute today’s source. Essays, proposals and research can
stand on their arguments, methodology and clearly identified assumptions.

The [editor rubric](prompts/blog-review.md) requires factual support, reasoning,
usefulness and clarity to each reach 9/10. Inspect the evidence and counterexamples
in `tmp/blog-review-<slug>.json` or `tmp/blog-review-collection.json`. Provider
failure leaves the review incomplete. Revise unpublished drafts and rerun
the review. Record later discoveries in a new article. The deterministic test
checks publication behavior only. A model verdict cannot establish runtime
behavior or replace editorial approval.

## Release notes

Use the [editor prompt](prompts/release-notes.md) for new changelog entries.
Run the [release copy suite](release-notes-ai-eval-suite.json) after changing
the template, rendering logic or reviewed notes. Run these commands from the repository root.

```sh
node --test scripts/diagnostics/release-notes.test.mjs &&
  node scripts/release/preview-notes.mjs &&
  node scripts/ai-eval.mjs --suite docs/evals/release-notes-ai-eval-suite.json --report target/release-copy/report.json
```

If the current target has no curated entry yet, use
`node scripts/release/preview-notes.mjs --historical VERSION` for the preview step,
choosing a numeric version present in the changelog. This replays older prose
without enforcing modern heading conventions. It cannot qualify the next release.
Only score fresh outputs from a successful preview. Compare `stable.md`,
`nightly.md` and `nightly-empty.md` with `changes.md` under `target/release-copy/`.
Inspect the Markdown on narrow and wide layouts before publication. Simulated
IDs, source review and model scores cannot verify binaries or hosted behavior.
The [publication guide](../updates.md#release-page-format) owns approval.

### Desktop update summaries

When the release template, changelog rules or About panel changes, run the
[desktop summary suite](update-notes-ai-eval-suite.json) with the same evaluator.

```sh
node scripts/ai-eval.mjs --suite docs/evals/update-notes-ai-eval-suite.json --report target/ai-eval/update-notes/review.json
```

The model checks the host extraction, compatibility, compact reading flow and
editorial rules. Also run `cargo test -p mesh-talk --lib updates::notes`,
`node --test scripts/diagnostics/release-notes.test.mjs` and, from `frontend/`,
`npm test -- src/features/chat/UpdatePanel.test.ts` and
`npx playwright test e2e/update-flow.spec.ts`. Review the first three changes
and any required action at a compact window size. Verify the empty Nightly
path keeps access to the release page. A copy review cannot certify an installer.

## One-to-one calls

The [personal calls suite](personal-calls-ai-eval-suite.json) reviews bounded
multi-device ringing, pickup ownership and the evidence for separate signaling
and media paths. Run it with the model-backed runner:

```bash
node scripts/ai-eval.mjs --suite docs/evals/personal-calls-ai-eval-suite.json --report target/ai-eval/personal-calls.json
```

For executable media acceptance, use the
[two-site deployment and validation guide](../network/post-office-federation.md#one-to-one-call-deployment).

## Distributed voice benchmark

Run this offline experiment before changing [distributed audio](../roadmap.md#group-voice-quality-automatic-selection-and-capacity).
The routine diagnostic tests use Node 22.18+ alone. Speech runs also need Python
with NumPy, SciPy and pystoi, a local libopus shared library and Koffi. Keep
these tools outside the app. Example for a fresh ignored directory on macOS
or Linux, with libopus already installed:

```bash
python3.11 -m venv tmp/voice-tools
tmp/voice-tools/bin/python -m pip install numpy==1.26.4 scipy==1.13.1 pystoi==0.4.1
npm install --prefix tmp/voice-tools --no-save --ignore-scripts koffi@3.5.1
export NODE_PATH="$PWD/tmp/voice-tools/node_modules"
# Linux defaults to libopus.so.0. For Homebrew on macOS use:
# export OPUS_LIBRARY="$(brew --prefix opus)/lib/libopus.dylib"
tmp/voice-tools/bin/python -B scripts/evals/test_group_voice.py
tmp/voice-tools/bin/python scripts/evals/group_voice.py tmp/speech.wav --out tmp/voice-run
```

Use 2–30 seconds of consented or synthetic mono 48 kHz PCM16 WAV speech.
Keep the same recording across comparisons. No capture, playback or network
access is needed. The optional `--pesq` flag requires the separate `pesq`
package and adds wideband PESQ to STOI. With `--listen`, give listeners only
the shuffled first-run `listen/` WAV files. Collect clarity and dropout ratings
before consulting the key in `summary.json`. Keep identifiable audio private.
Use a fresh output directory for every run and remove it after review.

- The Node worker compares the checked-in 8 kHz PCMU worklet and decode
  table with mono 48 kHz libopus VoIP at 16, 20, 24 and 32 kbps CBR. Frames
  last 20 ms. Missing PCMU frames play silence. Opus uses PLC without FEC
  or DTX. Each profile starts a fresh decoder. For scoring and blind clips,
  compensate encoder lookahead, resample both paths to 16 kHz and omit
  the last frame uniformly. Higher scores indicate better results.
- Replay a 1 Mbps uplink and 30 ms path with a 40 ms sender queue limit and
  a fixed 60 ms playout margin. Separate profiles apply 5% independent loss,
  5% loss of three-frame blocks, uniform added delay of 0–45 ms or 0–75 ms,
  or a 100 kbps uplink. Compare identical seeds. Reordered frames arriving
  before the deadline still play. `longestGapMs` counts consecutive missing
  media before concealment. `quietDuringSpeechMs` counts 20 ms windows
  above −35 dBFS RMS in the reference and at or below −50 dBFS in playback.
- `ipv4Kbps` estimates offered traffic per stream. Each frame adds 80 bytes
  from [sealing](../../frontend/src/store/groupVoice/distribution.ts), 62 from
  [fanout](../../crates/mesh-talk-core/src/voice_fanout/wire.rs) and 28 for
  IPv4/UDP. `sentKbps` excludes queue drops. No link layer or control traffic
  is modeled. Transit p95 includes late arrivals. Lookahead is reported
  separately from network delay.
- Inspect the per-run values and medians in `summary.json`. Use `--runs`
  (default 3, maximum 10) for repeated baselines. One fresh worker per
  rate and trial warms up for up to a second of audio. Clean decode stress
  runs one or eight independent decoders serially per tick. CPU is process
  time as a percentage of one core over audio duration. Compare p95 tick
  time and ticks over 20 ms. Peak RSS includes Node, the codec and input
  through the stress phase. Keep device, versions and input hash fixed.
  JS and native binding overhead differ. Set budgets only after repeated
  runs on target devices.

This harness does not measure WebView scheduling, microphone-to-speaker
latency, radio use or eight physical devices. Keep [real call checks](../performance-requirements.md#distributed-group-audio),
human listening, negotiation and old-client fallback as separate acceptance steps.

### Distributed voice load

From `frontend/`, run the opt-in saturation probe in isolation:

```bash
MESH_TALK_OPUS_LOAD=1 npm run e2e -- e2e/group-voice-load.spec.ts --workers=1 --reporter=html
```

Read the `voice-load` JSON attachment for each size. One headless Chromium
process tree simulates 8, 16 or 32 speakers and every ordered receive pair.
Each of 60 unpaced batches encodes one 20 ms frame per speaker at 16 kbps,
seals once and verifies, opens and decodes per listener. The fixture drops
the second protected packet every 15 frames and checks all four repairs per
direction. Compare repeated p95 batch times and counts over 20 ms. Browser
CPU seconds cover setup and work across the browser processes. Sampled JS
heap excludes native codec memory. Bytes count sealed uploads before loss.
The probe omits signaling, key distribution, transport, capture and speakers.
It cannot establish live latency, real-world loss recovery or room capacity.
Keep the eight-device admission limit until physical acceptance.

## Attachment transfer

The [attachment transfer suite](attachment-transfer-ai-eval-suite.json) reviews
payload modes, native copy boundaries, checkpoints and recovery, signed device
receipts, short post-office custody, and desktop controls. Use the
[attachment transfer guide](../architecture/attachment-transfer.md) to select the matching
runtime checks. Model findings supplement the loopback, browser and desktop
evidence.

```bash
node scripts/ai-eval.mjs --suite docs/evals/attachment-transfer-ai-eval-suite.json --report target/ai-eval/attachment-transfer-report.json
```

For Mac photo selection, run the source review above with `--case MT-ATTACH-008`.
From the repository root on macOS, run the hidden AppKit fixture separately.
Set `MT_PICKER_SNAPSHOTS=1` on the executable for synthetic light and dark
captures under `tmp/`. Review them with the [UI rubric](prompts/ui-ux-review.md).

```bash
mkdir -p tmp
xcrun clang -fobjc-arc -fblocks -Wno-deprecated-declarations src-tauri/macos/MediaPickerTests.m -framework Cocoa -framework AVFoundation -framework Photos -framework PhotosUI -framework ImageIO -o tmp/picker-tests
tmp/picker-tests
```

## Group reception

The [group reception suite](group-reception-ai-eval-suite.json) reviews causal
ordering under clock skew, reception classification, notification privacy and
batching, late unread identities, stable reading anchors, and recovery knowledge
boundaries. Supply the production helper modules named by each case as supporting
context. These judgments supplement executable Rust and browser regressions;
they do not establish delivery or visual correctness by themselves.

```bash
node scripts/ai-eval.mjs --suite docs/evals/group-reception-ai-eval-suite.json --report target/ai-eval/group-reception-report.json
```

The recovery-presentation case supplies the relevant top-level sections of
each locale through `context_json_sections`. The report records these sections
alongside the supporting file paths. The runner treats missing sections as case
failures. Provider failures and invalid replies also fail their cases while
allowing the remaining cases to run and write a report.

## Core Smoke Examples

| Case         | Stable example                                                 | Expected guard                                                                                            |
| ------------ | -------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------- |
| MT-SMOKE-001 | `crates/mesh-talk-core/tests/decoder_smoke.rs`                 | Untrusted wire decoder smoke stays in the normal Rust test suite.                                         |
| MT-SMOKE-002 | `make e2e`                                                     | Real `mesh-talk-node` two-node, persistent-history, post-office, channel, and file flows remain runnable. |
| MT-SMOKE-003 | `frontend/e2e/chat.spec.ts` and `message-lifecycle.spec.ts`    | Browser-level chat lifecycle regressions remain covered.                                                  |
| MT-SMOKE-004 | `frontend/e2e/ui-visual-regression.spec.ts` and UI audit specs | Theme, layout, and interaction regressions keep stable Playwright coverage.                               |

## Person presence

The [person presence suite](person-presence-ai-eval-suite.json) evaluates the
client-relative contract, account/device aggregation, frontend expiry and error
state machine, and original directory freshness. It complements the default
agent-workflow suite; model judgments do not replace unit or loopback evidence.

```bash
node scripts/ai-eval.mjs --suite docs/evals/person-presence-ai-eval-suite.json --report target/ai-eval/person-presence-report.json
```

## Protected messages

The [protected messages suite](protected-messages-ai-eval-suite.json) reviews text
and image framing/default redaction, exact retained image reads and export guards,
app-lock authentication and session/runtime authority, the 30-second reveal and
Blob URL lifecycle, and captured send policies across image batches and retry.
Separate frontend and native admission cases keep each model input bounded while
retaining the production owners that establish its guarantees.
A separate Favorites case reviews atomic capture refusal, selection redaction,
retained file access and sibling synchronization without changing ordinary
Favorites' independent lifetime or wire layout.
Its scope is accidental-disclosure control in supported clients, as defined by
the [privacy guide](../features/privacy-controls.md#protected-messages), rather than
resistance to a modified recipient or secure browser-memory erasure. Supplied
contexts include delegated production owners; source judgments supplement unit,
real-process and browser evidence and cannot certify native OS authentication.

```bash
node scripts/ai-eval.mjs --suite docs/evals/protected-messages-ai-eval-suite.json --report target/ai-eval/protected-messages-report.json
```

## Evaluation workflow and limits

`make eval-smoke` checks deterministic repository contracts and required scenario
wiring without calling a model. Local `make ai-eval` and `node scripts/ai-eval.mjs`
send the selected prompts and source context to the signed-in Codex account
unless you supply a different provider. Use `--list` to inspect cases offline.

Each local run chooses the newest stable Codex CLI installed on an absolute
PATH entry. It queries that executable's `codex debug models` catalog and uses
the highest-priority visible API-supported model. Catalog priority reflects
the provider's recommendation, not release chronology. The runner never
installs software. It uses read-only ephemeral `codex exec` with user config
ignored, so a pinned model cannot override discovery. All cases in one run
share the same selection. The report records `cli_version` and `model`.

Set `AI_EVAL_COMMAND` to override discovery with an explicit non-interactive
command that reads the prompt on stdin and returns the verdict JSON on stdout.
CI still requires that explicit provider. If discovery fails, check PATH,
`codex login status` and the selected CLI's catalog. A null score means no
usable verdict was received. A numeric score below the threshold is a completed
evaluation that failed its rubric.

The runner requires a score in the range 0–1 and written
evidence for a passing verdict, and records the supplied source paths per case. Exit success alone does not establish
runtime messaging, native UI behavior or usability.

Run focused checks while changing a feature. Before PR/review, use the required
[testing gates](../testing-feedback-loop.md) and [quality gates](../quality-gates.md).
`make smoke-full` is the explicit complete backend/browser smoke entry point.
It includes deterministic contracts, harness tests, workspace tests, frontend
coverage, backend multi-process E2E and browser E2E. Do not invoke it for every
local edit or treat it as physical desktop acceptance.

Changes to agents, prompts, suites, gate scripts or their documented contracts
require `make eval-smoke` and `node --test scripts/test-ai-eval.mjs`. Run a real
model when the changed prompt/rubric needs behavioral evaluation, and disclose
provider unavailability. Preserve case thresholds and supplied security context;
never replace missing native or model evidence with source assertions.

UI review uses [the reusable screenshot prompt](prompts/ui-ux-review.md), actual
screenshots and interaction assertions. A screenshot alone cannot establish task
success. See [platform validation](../development/platform-validation.md) for native/browser
boundaries and [quality gates](../quality-gates.md) for evidence requirements.

### Desktop interaction review

The [desktop UX suite](desktop-ux-ai-eval-suite.json) groups production views
by task, including the shared controls and the eleven settings categories.
Keep new views and their interaction owners in the relevant case. Review each
task with the [screenshot prompt](prompts/ui-ux-review.md), recording viewport,
theme, keyboard and pointer outcomes, recovery, and any missing native evidence.
The source evaluator cannot see Playwright traces. Pair each judgment with
observed interaction results and recheck affected journeys after changes.

```bash
node scripts/ai-eval.mjs --suite docs/evals/desktop-ux-ai-eval-suite.json --list
node scripts/ai-eval.mjs --suite docs/evals/desktop-ux-ai-eval-suite.json --report target/ai-eval/desktop-ux.json
```

### Triggers, full smoke and human review

- Local edits: run deterministic smoke after changing its contracts. Codex must
  invoke it explicitly; a chat instruction alone is not execution evidence.
  Claude Code's configured change hook invokes `scripts/ai-eval-smoke.sh --changed`
  for relevant paths; use `make eval-smoke` to check the complete contract.
- [Automated runs](#automated-runs) separate PR checks, scheduled product
  evidence and trusted model evaluation. Inspect the actual job results.
- Full backend smoke: `make test && make e2e`. Full frontend smoke:
  `cd frontend && npm test && npm run e2e`. Use these only at the required gate
  or on explicit request; ordinary development uses affected selections.
- Human review remains required for security/crypto authority changes, product
  usability, visual snapshot changes and native/platform acceptance. An AI score
  or static screenshot cannot replace that review. Keep missing physical-device,
  remote-network and model-provider evidence explicit in the PR.

The [validation velocity suite](validation-velocity-ai-eval-suite.json) evaluates
selection completeness, local reuse and cancellation, CI gate preservation,
feedback measurement limits, future requirement maintenance and patch-coverage
applicability
(`MT-VALIDATION-001` through `MT-VALIDATION-006`). Run
`node scripts/ai-eval.mjs --suite docs/evals/validation-velocity-ai-eval-suite.json`
with the model provider described above. Model review complements executable
regressions and hosted checks; it cannot certify timing improvements or replace
required platform/native evidence.

## Desktop local agent access

The [local agent access suite](local-agent-access-ai-eval-suite.json) evaluates
short-prompt discovery, public-help privacy, HTTP admission and resource limits,
scoped sends and retirement, instruction-file ownership, and settings recovery.
Model source review complements real loopback and browser assertions; it does not
prove native webview behavior or recipient delivery.

```bash
node scripts/ai-eval.mjs --suite docs/evals/local-agent-access-ai-eval-suite.json --report target/ai-eval/local-agent-access-report.json
```

The normal Rust suite runs `deterministic_provider_exercises_help_retry_and_disabled_service`
through a Node.js HTTP fixture and the same provider process/evidence harness used
by the model test. It discovers operations and credentials through help, verifies
actual accepted history and retry identity, and requires connection refusal after
disable. This proves the executable scenario and harness; it is not a model-backed
result. Node.js is required for this desktop test, as in the full repository gates.
Deterministic evidence uses `target/ai-eval/local-agent-deterministic/` so it cannot
overwrite real-model evidence.

The opt-in desktop behavioral test starts an isolated temporary account and the
real local HTTP service, supplies only the rendered bootstrap plus a user task
to a configured model, and verifies the actual core history after an idempotent
retry, an unavailable destination, and a disabled-service attempt:

```bash
AI_EVAL_COMMAND='<absolute-path non-interactive model command>' cargo test -p mesh-talk --lib real_model_uses_only_help_to_send_retry_and_observe_disabled_access -- --ignored --nocapture
```

The command reads its prompt from stdin and must return only the requested JSON
object. It runs from an isolated temporary directory, so use absolute executable
or script paths. The fixture provides `MESH_AGENT_EVAL_SECRET` to the provider
wrapper solely for transcript-leak detection; remove it before launching the
model process and never include it in a prompt. Final output is checked for
credential disclosure, evidence is sanitized under `target/ai-eval/local-agent-live/`,
and test identities never use the real desktop profile or user instruction file.
A passing send proves durable local acceptance and retry behavior; this fixture
does not prove delivery to a second device or native settings interaction.

## Desktop updater acceptance

The [desktop updater suite](desktop-updates-ai-eval-suite.json) reviews version-bound
signatures, device/channel authority, cancellation, private staging, restart preparation
and the Windows installer handoff. Its contexts include the Windows launch-failure
regression: the SDK calls its pre-exit hook before ShellExecute can fail, so the
application must not retire native resources at that point.

```bash
node scripts/ai-eval.mjs --suite docs/evals/desktop-updates-ai-eval-suite.json --report target/ai-eval/desktop-updates-report.json
```

The score is a source review. Real signed application replacement, authorization
cancellation, relaunch, persistent data/session restoration and verified hosted
publication remain separate acceptance requirements in [the update guide](../updates.md).

### Linux headless idle resource benchmark

The Linux archive producer in [CI](../../.github/workflows/ci.yml) measures the
already-built workspace node. The fixture creates a fresh temporary encrypted
profile, uses a separate UDP discovery port, waits for the real listener, then
allows five seconds to settle. Startup has a separate 90-second limit, and
early exit and readiness timeout have distinct errors. Five samples span about 15 seconds with no test
traffic. No extra Cargo build, native desktop session or external peer is needed.

Run on Linux after building `mesh-talk-node`:

```sh
python3 -B -m unittest discover -s scripts/evals -p test_resource_benchmark.py
python3 -B scripts/evals/resource_benchmark.py target/debug/mesh-talk-node /tmp/resource-benchmark.json
```

The report records single-core CPU percentage from cumulative process ticks,
peak sampled private resident KiB from `smaps_rollup`, and kernel-attributed
write bytes from `/proc/PID/io`. The Linux smoke budgets are 2%, 64 MiB,
and 128 KiB per measurement window. Compare reports from the same runner and
build profile. Full-scope Linux CI fails on a budget breach, measurement error or missing
report. The job summary and JSON include storage read bytes and logical read/write
syscall counts and rates. Syscalls include non-storage I/O. Investigate a failure
using the named metric, binary identity and runner image before revising a limit.
The archive producer forwards measurement and artifact outcomes to the required
Linux collector, allowing independent test lanes to finish on a breach. Main-target
PRs attempt to download the comparison commit's successful main-push CI report.
The summary shows absolute deltas for matching fixture settings, runner image,
kernel, architecture and build profile. Missing or incompatible baselines leave
absolute limits in force. To reproduce the comparison locally add
`--build-profile ci-workspace-debug --baseline PATH` with a matching binary and environment.
Sampler/workflow changes, scheduled and manual CI runs exercise the Linux controls.

Native direct-message evidence also records CLI send to DOM observation latency.
On Linux the fixture samples the owned desktop host for five seconds between
outbound persistence and the next inbound send. CPU, endpoint RSS and storage
deltas describe this visible host with a live peer. WebKit helper memory, hidden
windows and long-run history growth require separate measurements. The Chromium
memory scenario attaches V8 heap usage after forced collection at the same
conversation before and after 72 switches. Scheduled/manual Chromium runs and
local runs with `MESH_HEAP_SOAK=1` collect three consecutive batches (216 switches)
in one document. Compare those samples alongside its
existing bounded DOM assertion; the JS heap excludes native host allocations.

Scheduled and manually dispatched Backend E2E runs use the existing offline
custody scenario on Linux. After verifying retained DM and group events and
stopping the sender, the test settles for five minutes and observes one quiet
hour. It reports attributable storage bytes (10 MiB read and 2 MiB write
limits), restarts the original recipient and checks delivery and retained
custody before enforcing the budget. The JSON records the measured interval;
the job verdict includes recovery. Ordinary PR runs retain the short scenario.

To verify the real Linux counter and alert path, opt in to the quiet and
synthetic pressure controls:

```sh
MESH_RESOURCE_CONTROL=1 python3 -B -m unittest discover -s scripts/evals -p test_resource_benchmark.py
```

The control keeps the normal warmup and sample windows and adds about 40 seconds.
It checks the process exit status, JSON report and CI summary using real kernel
counters. The pressure process caps storage writes at 32 MiB and reuses one
temporary file. Use this as calibration evidence alongside the real-node
benchmark. See the [performance guide](../performance-requirements.md#evidence-and-maintenance)
for the longer reference workload and desktop attribution method.

## Event-driven scheduling

The [scheduled work suite](scheduled-work-ai-eval-suite.json) evaluates native
alert scheduling, scoped device-sync refresh, notification permission on
foreground activation, and the AI registration and recovery guidance. It pairs
source judgments with the desktop reception tests, frontend timing tests and
notification permission and linked-device browser scenarios. Native OS wakeups,
energy and CPU require separate packaged-app measurements.

```bash
node scripts/ai-eval.mjs --suite docs/evals/scheduled-work-ai-eval-suite.json --report target/ai-eval/scheduled-work-report.json
```

The [one-to-one window sharing suite](window-sharing-ai-eval-suite.json) reviews
viewer controls, capture scope, recovery, and the limits of browser evidence.

## Direct-call whiteboard

Run the [whiteboard evaluation suite](whiteboard-ai-eval-suite.json) with the configured model command. For native acceptance, test both call directions on Monterey WebKit and verify that a received snapshot opens at its original size on the other device. Record the actual renderer versions, channel behavior, input methods and retained-snapshot results alongside the source review.

## Mobile PWA acceptance inventory

Use the [mobile acceptance matrix](../requirements/mobile-architecture-decisions.md#acceptance-matrix)
for route changes, local history and physical device evidence.

Use the [pinned playbook](https://github.com/Kingson4Wu/pwa-playbook/tree/07b72bb9b144d30072a4bcd4e0692d6538d7f41a)
and the [screen scenarios](mobile-pwa-ai-eval-suite.json) together. Compare the
upstream file list on revision changes. For every check record browser and OS,
display mode, build, observation and any missing evidence. Keep redacted results
outside the repository. A source review cannot certify an OS gesture.

### Documents and boundaries

| Upstream document | Checks and evidence |
| --- | --- |
| README.md | Track the full topic index. Exercise both a normal browser and a separately installed client. |
| .github/CONTRIBUTING.md | Reproduce failures, report versions and limitations, use synthetic accounts and redact QR, keys, camera and device details. |
| LICENSE | MIT reference. Keep attribution with any redistributed material. |
| docs/app-like-experience.md §§1–3 | Check the scoped start URL and standalone state. Use the interaction matrix below on every view, including sheets, errors and empty states. |
| docs/app-like-experience.md §§4–7 and desktop | Rotate with a keyboard open, scroll each panel, check safe areas and persistent controls. Back closes camera, actions, details or find before leaving the chat. Check focus, previous list position, unsent drafts within a tab, queued sends after relaunch, sharing and offline fallback. |
| docs/distribution-and-installation.md §§1–5 | Share only the public directory of the current site. Check the stable and preview PNGs at full size and after JPEG compression, plus the link-only path on other hosts. Exercise cancellation, retry, denied clipboard access, language changes and panel reopening during a pending export. Decode the desktop's private single-use QR locally. Never distribute it as an install QR. Decode both static installation cards independently, match the public URL and verify four modules of white margin. Inspect scope, icons, maskable crop and installed launch. Check Safari, Android, desktop and embedded-browser instructions, prompt dismissal and suppression once installed. |
| docs/local-data-and-sync.md §§1–2 | Inspect IndexedDB device ownership, same-origin reload, separate storage containers, multi-tab exclusion, replay and retry deduplication. Keep presentation preferences local. Check encrypted text and quote restoration, quota errors, draft limit, other-window refresh, stale-window writes, reading anchors, saved sends, custody and delivery. No file import or cloud backup in this preview. |
| docs/localization.md §§1–4 | Test English, Chinese and unsupported locales. Chinese locales share Simplified Chinese. Other locales fall back to English. Check date formatting, mixed-direction content, wrapping, install and recovery text, and offline strings. Switch languages in place and return to the system setting. No RTL interface or notification catalog. |
| docs/offline-updates-and-recovery.md §§1–3 | Start online, reload offline, reject a bad revision, keep live drafts during an update, block activation with a second window or active edit, then apply and reopen. Corrupt a present public asset, evict another one, check readiness and repair online without deleting the binding. Corrupt a cached startup module, reconnect and use the independent recovery page. Return offline with the same device and unsent draft. |
| docs/performance.md §§1–6 | Compare cold and warm launch, transfer bytes and cache size on the same device. Inspect image sizes and script loading, scan only on demand, release tracks on exit, check input responsiveness and return to idle. No video playback or export pipeline. |
| docs/testing-and-debugging.md §§1–3 | Isolate browser storage, worker revision, TLS, gateway and peer failures. Record Chrome and WebKit separately. Repeat on installed physical iOS and Android before release. |
| docs/passkeys-and-face-id.md §§1–7 | Verify cancellation, denied user verification, local PRF rotation, unlock and removal, plus office registration and assertion. Verify separate phone and tablet identities, a simulated synced office credential, replay rejection, credential loss and locked storage after reload. The request fixture signs for the original authorized device. The tablet contributes only a WebAuthn assertion. Build the development site into `tmp/site` and run `PWA_TEST_AUTHENTICATOR=1 node --test services/public-post-office/custody.test.mjs`. Virtual authentication cannot certify Face ID. |
| docs/push-notifications.md §§1–2 | Verify opt-in, per-chat mute, private alerts, tap after lock, provider switch, expiry and revocation. The custody suite tests encrypted dispatch with a simulated push service. The Chromium standalone shell injects push and click events into the installed service worker and intercepts notification display and window opening. Verify malformed inputs are ignored and only an opaque token reaches the alert link. Require physical background delivery evidence separately. |
| docs/ai-integration.md §§1–3 | Evaluation is external to the product. No assistant handoff, client entry or model call. Keep private user messages and pairing data out of evaluations. |

For MT-PWA-026, inspect `share-image-en` and `share-image-zh` alongside
`public-sharing`. Check that people can distinguish opening the web app,
downloading the desktop app and privately pairing their own computer.
The hosted pages are served from the local candidate under intercepted
origins. Chromium also checks downloaded bytes against the preview. File
sharing is simulated. Verify the system share sheet, photo-library actions
and scanning a forwarded image with a physical camera separately.

### Interaction matrix

Run the enrollment fixture with a fresh PWA_EVAL_DIR per engine. Its
pwa-shell.mjs probes use emulated display modes, synthetic installation and
sharing events, and Chromium touch input. Its pwa-capture.mjs checks control
sizes, horizontal overflow and selection on every captured screen.

For a full accessibility run, set both office flags, a fresh
`PWA_EVAL_DIR` and a distinct `PWA_A11Y_REPORT` JSONL path per engine.
The run requires every named suite capture and checks WCAG A/AA rules
through 2.2 after short transitions finish. Reports contain rule counts,
not DOM content. Review incomplete rules manually. The standalone-only
fixed viewport warning remains in the report per the installed scale decision.
For sustained checks, set `PWA_TEST_TAB_CYCLES=200` (three changes per
cycle), `PWA_TEST_RECONNECT_ROUNDS=10` and `PWA_TEST_DENIAL_ROUNDS=20`.
Use `PWA_TEST_SWITCH_ROUNDS=20` with both offices to alternate between
public fallback and authenticated desktop recovery. Send a distinct message
after each return, verify one native receipt and one delivered projection,
and report the two local P95 measurements separately. Include a rate-limited
office during recovery. The default six-second spacing keeps the sustained
run within the per-device challenge budget. Set
`PWA_TEST_SWITCH_SPACING_MS=0` to stress quota recovery separately. Repeat with `PWA_TEST_GATEWAY_OUTAGE=http-only` and
with the desktop stopped. Keep these runs separate from physical network
latency measurements.
Each denial requires an actual challenge 403 and a fresh visible warning.
Use the local Worker for repetition. Keep live grants separate.

- In standalone mode, pinch, double-tap and focus small inputs. Check the
  page stays at its initial scale. Repeat in a regular tab and the repair
  page, where pinch zoom remains available. Keep Ctrl/Cmd plus, minus and
  reset available. Test enlarged default text and rotation, and confirm
  legacy text preferences have no effect after reload.
- Long-press headings, icons, buttons, contact rows and bubbles. Expect no
  selection handles or drag preview. Open a message and select its text,
  copy a diagnostic, open a link menu and replace part of an input.
- Check single-finger scrolling, ordinary wheel, keyboard navigation, visible
  focus, disabled controls, reduced motion and high contrast. Inspect the top
  edge, home indicator, scrollbars and keyboard on real devices. Check system
  magnification independently. Record browser-reserved gestures as limitations.

# Local test feedback loop

During feature development, run the smallest tests that cross the changed
boundary. The pre-commit hook checks staged whitespace, source formatting,
structural ownership, hygiene and changed-script/workflow syntax; it does not
launch test suites. It selects staged paths but validates worktree bytes. Record the focused commands and results in the
PR. Commit the candidate and use `./scripts/create-pr.sh -- <gh pr create options>`
for publication after cheap source/static checks, ownership planning, hygiene
and applicable verified frontend patch-coverage checks. Use `make pr-check`
first to run that cheap static phase without tests, builds or browser/native work.
CI runs the applicable protected scope after publication; full-scope candidates retain
the comprehensive suites, while the [documentation scope](ci-maintenance.md#documentation-only-pr-scope)
may omit unrelated product execution. All required checks must pass
on the current PR head before merge. Creating a PR does not certify acceptance.
For comprehensive local validation, pass `--full-preflight` before the `--`
separator with affected selectors/specs, or run `./scripts/prepare-pr.sh`
directly. Preparation runs affected platform preflight followed by full health,
including `make test`'s workspace test stage. Run backend or full UI E2E sooner
when explicitly requested or when the changed behavior needs process/browser evidence.

| Changed boundary            | Fast local command                                                                                          | Broader trigger                                                  |
| --------------------------- | ----------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------- |
| Cheap PR preparation        | `make pr-check`                                                                                             | Only static checks; test/browser/native evidence remains pending |
| Script / workflow syntax    | `node scripts/validation/syntax.mjs --base origin/main`                                                     | Clean committed candidate and required CI remain authoritative   |
| Core unit module            | `make test-focused TEST_PACKAGE=mesh-talk-core TEST_FILTER=node::account_sync`                              | `make test` locally or matching CI before merge                  |
| Host settings/session       | `make test-focused TEST_PACKAGE=mesh-talk TEST_FILTER=owner_scoped_node_handle`                             | `make test` locally or matching CI before merge                  |
| One Rust integration target | `make test-focused TEST_PACKAGE=mesh-talk-core TEST_TARGET=decoder_smoke`                                   | `make e2e` when requested or for release validation              |
| Frontend state/controller   | `cd frontend && npm test -- src/features/chat/settingsDialogSession.test.ts`                                | `npm run test:coverage` in PR preflight                          |
| Frontend rendering          | Run the affected component test, for example `cd frontend && npm test -- src/features/chat/Sidebar.test.ts` | Pass relevant Playwright specs to `scripts/pr-preflight.sh`      |

Use `cargo test -p <package> --lib <module_or_test_name>` directly when a
filter is easier to spell than a Make variable. `make test-focused` requires a
package plus either a filter or an integration target, so an omitted selector
cannot silently start the whole workspace. Ignored process tests require an
explicit `cargo test ... -- --ignored --test-threads=1`; the focused target does
not enable them automatically.

## Completion and retirement evidence

Readiness and completion must name the operation, source generation and owning
scope being observed. A delay, an empty queue, an unchanged counter or the
absence of a stale effect does not prove that its asynchronous consumer finished.
Retain and await the actual task before making authoritative no-effect assertions.
When a browser seam exposes only a transport resolver, pair its integration
scenario with a component test that captures the real handler or effect task;
select both through the owning validation contract. Preserve browser interaction,
current-operation success, native-bridge identity, visual and strict error checks.

Registered IPC fixtures that install a real `NodeRuntime` must take it under the
runtime slot lock, release that lock and await `stop()` before offline persistence
reads, mock-app destruction or temporary-store removal. `Drop` requests
best-effort cancellation; it does not join producers or drain admitted blocking
work. A controlled admitted-work probe retains its real participant permit and
SDK handle through entry, release and join, and rejects cleanup that returns
while that work remains held. Keep business assertions inside owned cleanup:
release held work, await retirement and then propagate the original panic.
Cleanup must also complete when the body fails before its intended mutation.
Do not require a final business value from a cleanup probe. Collect its outcome,
release its gate and await the same retirement future before checking the probe
or propagating an error. An original-failure regression must preserve the exact
panic payload and independently witness retirement; retaining a store and
rethrowing that payload alone does not prove joined cleanup. A registered
graceful host task provides a separate witness: observe actual shutdown entry
while its cleanup remains held, release it, then require completion and the
awaited stop owner. Drop-only cancellation cannot stand in for that sequence.
Retain stores whenever retirement is unverified. A Rust assertion summary alone
cannot certify process success while native connection teardown remains active;
require the complete test process exit status as well.

Favorites navigation, initial App presentation and ConversationView attachment
acquisition follow this paired contract. Hold consumer progress independently of
transport completion, retire its owner, then release and await that exact task.
Verify that the stale effect remains absent after settlement. A replacement task
finishing first cannot stand in for the retired task. Qualify changes with a
temporary guard-bypass control that fails the stale-effect assertion, then restore
the guard. Fake-time advancement can demonstrate why an old elapsed-time sample
was insufficient; it must not become the completion witness.

Process execution follows the same rule: a command leader exiting does not prove
its descendants retired. Shared runners use the validation stage's process owner
rather than creating an independent nested process group. On POSIX, the outer
owner retains termination escalation and resource leases through verified group
retirement, including ignored-stdio descendants and ordinary leader exit.
Leader exit and pipe closure are independent: bound output draining after group
retirement, fail closed on escaped inherited-pipe holders and quarantine leases
without publishing success. Later cancellation must not clear that uncertainty
when the known group retires; preserve the first failure and original exit status.
Nested cancellation notifies that owner. Windows commands join a private native
job at process creation, before the first target instruction, with no breakaway
or inherited job handle. The owning adapter preserves argv, environment, working
directory and byte streams; its private control pipe never reaches target stdin.
Retirement requires an empty job, a signaled retained leader handle and drained
output. The parent accepts only the current invocation's nonce-bound receipt;
helper exit or kill-on-close containment alone cannot certify cleanup.
PID readiness fixtures install their signal handlers, write the complete PID to
a private staging file and atomically rename it to the observed marker. Readers
accept only a positive safe integer PID; opening or truncating a file is not a
startup acknowledgment. A numeric stdout fragment is not a framed identity;
failed publication must retire the actual created child before reporting failure.
A real held-write control must reject an exposed empty
marker and retain its own child handle for cleanup before publication completes.
For fixtures that exchange on-disk readiness or release markers, observe the
marker itself within the existing deadline. Directory notifications can be lost
on macOS and do not establish that a marker has been published. The backend
fault fixture also requires the real leaf to acknowledge release over IPC.
Ordinary leader exit starts
owned-scope retirement. Retire remaining descendants and verify cleanup before
returning the leader's exit status or releasing resources. This accommodates
compiler auxiliary processes without process-name exceptions or breakaway.
Record forced retirement separately from command status; it never substitutes
for selected test counts, business assertions or complete output evidence.
A Windows job-termination request also closes an empty job; the recorded flag
does not by itself indicate leaked work.
Job retirement, output drain and error recovery share one bounded cleanup budget
inside the parent's missing-receipt backstop. Cancelled or unverifiably retired work
cannot admit another suite, fallback build or transport operation, or create a
successful reusable receipt. Platform evidence must distinguish cancellation from
an incomplete or mismatched test inventory; success still requires every selected
step and its positive test counts.

Keep stdout and stderr distinct through command capture. Cargo JSON, test
inventories and executed-case summaries consume complete stdout; the interleaved
log remains diagnostic output. Both raw channel captures share one byte budget,
and truncation invalidates machine evidence. Preserve original launch,
cancellation and cleanup errors when capture validation also fails. Fixture
program bodies stay static; pass paths, module URLs and configuration as argv or
environment data rather than interpolating serialized values into program text.

Intentional timeout, cancellation and output-limit fixtures declare their own
execution scope so their faults cannot cancel the real validation caller.
Verify these fixtures beneath a real managed supervisor as well as directly;
require positive executed-case counts, since a nested test-driver context can
otherwise suppress execution while returning success.

Report, receipt and lifecycle-control fixtures control only external Cargo, Rust
and npm version queries, using stable fixture identities rather than benchmarking
host startup.
Their selected tests, process owners, retirement receipts, source invalidation
and report assertions still execute normally. Functional CLI report fixtures
wait for actual command closure through the canonical process owner and delete
temporary repositories only after verified retirement. A verified forced
retirement is an ownership diagnostic; the command exit status and execution
error determine command success. Their
sixty-second whole-test watchdog is a deadlock bound, not a startup performance
assertion; report state and candidate readiness remain the acceptance evidence.
Intentional cancellation and queued-lock scenarios retain their own watchdogs.
The shared tool-version fixture retains the same environment across receipt-reuse
invocations. Queued resource tests observe their actual waiting owner under the
existing whole-test watchdog rather than a separate startup cutoff.
Queued CLI fixtures release their controlled gates and resource holds before
requesting cancellation, then await the existing process owner's verified close
and descendant retirement. Remove their temporary repository only after that
proof; retain it and fail when cleanup remains unverified. Preserve bounded
phase and output diagnostics without extending the functional watchdog.
Production version checks and their owning stage-identity regressions remain
independently required. Failed outer invocations must retain the launch error
and termination signal as well as stdout/stderr; a null status is not a cause.

Persistent-history CLI acceptance sends one history query after identity recovery
and peer rediscovery. Across CLI rigs, only the exact `peer <full user ID>` roster
record certifies peer readiness; live reception, startup, history rows, probe output
and occurrences inside a name cannot replace that record. Gateway-client setup
requires the pinned hub's validated route through the configured gateway, not
only the gateway's local roster row, within the existing setup watchdog. Share
the roster matcher and keep its ordinary negative controls outside ignored-only
scenario targets.
Require timestamped sent and received history rows; live message output cannot
certify the query. Preserve terminal query errors, bounded stdout
and stderr, and both process lifetimes' stop evidence. Do not retry the query or
warm storage to hide an unavailable response. A passing diagnostic run alone does
not establish the cause of an earlier discarded response.
Keep ordinary observer controls in `persistent_history_observer`; the native
`persistent_history` target contains only its ignored real-process scenario.
Run both the ordinary target and `node scripts/evals/backend-runner.mjs` when
changing this boundary. The actual native consumer requires complete scenario
names and a zero-filter Cargo summary; raw Cargo success alone is insufficient.

Timers remain appropriate for explicit watchdogs, protocol deadlines, bounded
state polling, termination grace periods and tests of time-dependent behavior.
Their expiry signals failure or triggers escalation; elapsed time alone never
certifies readiness, task completion or cleanup. Process-state probes and pauses
consume one monotonic retirement deadline; per-probe timeouts must not multiply
the total cleanup budget. Preserve documented performance
assertions separately from harness watchdogs. Fix an incorrect observation or
work owner before considering a budget change, and use same-source phase evidence
to justify any deliberate change to a latency contract.

## Replay a native backend scenario

From the repository root, select a case by its full Rust test name:

```bash
node scripts/validation/native-scenario.mjs list
python3 scripts/build-retention.py run -- node scripts/validation/native-scenario.mjs run two_cli_nodes_discover_by_routed_query_and_exchange_a_dm
node scripts/validation/native-scenario.mjs inspect RUN_ID
python3 scripts/build-retention.py run -- node scripts/validation/native-scenario.mjs replay RUN_ID
node scripts/validation/native-scenario.mjs diff RUN_ID NEW_RUN_ID
```

The inventory reuses the backend suites and the linked-device reconnect
fixture. Each invocation runs one exact case serially under the backend
supervisor and checks its complete stdout and exit status. Use the printed
UUID to inspect a running or failed case. Linked-device stderr contributes
only the first elapsed time per allowlisted phase. Other scenarios expose
the outcome of their existing assertions after success. The linked device
must read the original channel message and observe the exact sibling's
matching record followed by a committed sweep at the enabled policy revision
within the same 15 seconds. Only then may it erase the local copy. Source
readiness and delivery of the next message share a separate 15-second budget.
After the policy reset, require the erased record to be offered again at
the new revision and verify that the local deletion survives.
Missing observations remain null. A milestone alone cannot certify delivery. An interrupted writer
may leave an incomplete record. Inspect process retirement before retrying.

Reports under `target/validation/native-scenarios/` retain no raw output,
message text or peer identifiers. Replay resolves the recorded name against
the current inventory and creates fresh isolated identities. It cannot restore
previous process memory, pin scheduling or validate desktop rendering.
Remove task-owned reports after comparison. The CLI is on demand and has no
resident worker, persistent product state or polling interval.

## Replay one browser scenario

From `frontend/`, use the existing browser runner and the portable inventory:

```bash
node ../scripts/validation/browser.mjs scenario list
node ../scripts/validation/browser.mjs scenario run 53cb003497cc
node ../scripts/validation/browser.mjs scenario inspect RUN_ID
node ../scripts/validation/browser.mjs scenario replay RUN_ID
node ../scripts/validation/browser.mjs scenario diff RUN_ID NEW_RUN_ID
```

The case ID hashes the full suite path and title. Replay resolves that ID in
the current checkout and runs its fixture again with one headless Chromium
worker, no retries and an isolated server. It cannot replay arbitrary commands
or a real user's session. A changed title requires a fresh selection.
Use the printed run ID under `target/validation/browser/`. Keep only the local
runs needed for comparison. A failure retains the log and available Playwright
artifacts. An interrupted or invalid evidence collection remains incomplete.

The summary records the source commit and dirty flag, not a snapshot of local
edits. A successful run validates one exact path, screenshot, trace and mocked
browser evidence. The optional final DOM observation counts mounted message
rows, logs and dialogs and reports focus, shell and overflow flags. Missing
observations stay null. An empty diff cannot prove equivalence of intermediate
states, native delivery, real networking or unseen UI. Full inventories and
required native evidence remain independent.

## Browser integration evidence

Changes to configured portable browser specs and the portable configuration
select the `portable-browser-reporting` diagnostic. It compares both core and extended
inventories with Playwright discovery without launching browsers. Register new
scenarios in `requiredBrowserPaths` and additional spec files in the owning
validation contract. Discovery checks do not replace executed browser evidence.

Portable evidence captures bounded browser-side stacks and nested causes before
browser protocols can discard them; failures also print a bounded cause sample
in job logs. A secondary-page control proves early error
and rejection capture, navigation/disposal retention, limits and rejection by the
shared strict error gate; the primary page still enters the real React app.
Captured causes are diagnostics: a recovered React error still fails acceptance,
and richer evidence alone does not establish a product fix.

Browser call-media acceptance observes the current call's actual connected or
terminal transition. Clicking Accept does not await asynchronous capture and
native negotiation; Playwright's default assertion timeout is not a second call
deadline. The production call owner bounds unfinished preparation and connection.
Real-browser controls retain an actual native ICE completion event until release,
reject premature candidate-free signaling beyond the former gathering fallback,
and prove cancellation removes both the connection waiter and retained listener.
Deferred native answer application separately covers a live connection beyond
the default assertion timeout. Every successful scenario still requires real
DTLS, advancing audio/video counters, playback and capture cleanup.

Conversation navigation also has a presentation boundary: the current virtual
message list must finish its initial layout and become visible before a scenario
checks message and unread semantics. Wait for that current list through the
browser's native locator under the existing whole-test watchdog. Preserve the
subsequent message and mention assertions; use retained real animation frames to
prove that presentation waits for layout rather than a fixed delay.

PR Chromium portable core acceptance uses the full Linux regression.
`scripts/evals/chromium-evidence.mjs` extracts the authoritative core
scenarios, validates screenshots, traces and metadata, and checks the exact
once-only union against the current source, run, attempt and platform.
Missing, failed, flaky or skipped portable scenarios fail acceptance.

Portable specs must explicitly enable `trace: "on"` under the full-suite
configuration, which otherwise retains traces only on failure. Validate changed
portable scenarios through the full configuration and evidence extraction as
well as standalone portable execution; its global trace setting can hide a
missing spec-level declaration.

The Linux shards use the standalone Chromium context settings. The collector
checks the expected platform when reopening evidence. Portable browser checks
run on Ubuntu. Real Windows and Apple Silicon Host checks keep their own
[platform evidence](ci-maintenance.md#choose-the-runner-for-each-check).
Use the [current admission limits](ci-maintenance.md#scheduling-full-verification)
when interpreting simultaneous work. Historical lane labels can survive a
runner change. Verify the actual machine in the execution record.
The full suite retains its existing 90-second functional-case watchdog on all
platforms. Standalone portable retains 120 seconds on Windows and the full-suite
allowance elsewhere. These are harness watchdogs, not
product latency assertions. Chromium's device and timezone are aligned; the
Windows image is the full suite's `windows-latest`, not the former standalone
`windows-2022` image.

For transient message highlights, start `helpers/message-highlight.ts` observation
before navigation. Its browser-side predicate captures the visible exact target
and rejects competing highlights within the existing assertion budget. Keep
subsequent navigation/context assertions and the production highlight lifetime;
controller round trips must not determine whether short-lived feedback occurred.
Recovery-batch fixtures send ordered events in one browser call and yield a render
turn between deliveries. Preserve every payload and completion marker, and verify
intermediate unread counts; a synchronous burst changes the scenario being tested.

The browser harness still relies on Vite source-module imports, explicit lazy
module failure routes and an unbundled media harness. A built-preview replacement
must first supply equivalent bundled test seams, preserve negative controls and
validate source-mapped coverage. Changing only the server command drops those
contracts and is not a qualified optimization.

Full PR and merge-group candidates run dedicated WebKit and Firefox core
checks. Scheduled and extended manual runs also exercise extended Chromium
and Firefox inventories. The extended Chromium job uses two workers on
one Ubuntu runner. Verify its [worker and isolation policy](ci-maintenance.md#bound-parallelism-and-preserve-isolation)
with Playwright discovery and the full extended evidence validator.
Firefox uses the same evidence validator and job budget in both modes. Ordinary main pushes follow the
[coverage publication rules](development/pr-merge-flow.md#desktop-chromium-reuse).
The portable runner derives sequential process counts from the actual inventory.
Windows retains at least four processes and at most 20 scenarios per process.
Linux Firefox runs at most 40 scenarios per process across its two CI workers.
Other standalone invocations use one process.
Browser/dev-server lifetimes remain separate. Each shard writes a unique nested evidence
root and must exit successfully. The runner merges every outcome and validates
the unchanged full scenario inventory before the existing screenshot/trace
validator runs. Missing, duplicate, skipped, flaky or failed cases remain failures.
Discovery regressions derive the Windows and Linux Firefox batches from the live inventory and
verify the per-process bound and exact once-only union. Full Chromium keeps
its separate Linux partitions. Two 38-case processes exceeded the 20-minute hosted job
deadline after 75 of 76 scenarios passed, with later page loads slowing down.
Separate processes reduce that accumulation without increasing the job deadline,
retrying failed scenarios or establishing a product latency guarantee.

A media-cache/virtualization fixture must establish both reader intent and the
observed navigation boundary. Its trusted Home key reaches React's reader handler
before a one-shot window bubble listener prevents default and sets the history
start in the same event task. This fixture owns that cache-remount boundary;
it does not assert browser paging semantics. Large wheel deltas are normalized,
Home behavior differs across platforms, and requiring every PageUp to make
monotonic progress adds an unrelated native-navigation assumption. A bare
programmatic scroll can instead be treated as layout correction. The missing-reader
negative control must fail. Retain explicit live-edge setup, exact history-start
position, unmount, return-to-latest, row geometry and media URL reuse assertions.

Geometry polling treats an unavailable bounding box as pending. Poll callbacks
must return that unavailable state rather than dereference it or invent zero-sized
geometry; callback exceptions abort polling. Capture a positive baseline and keep
accepted image/frame rectangles from one visible decoded instance, as in the reply
preview fixture. A temporary disappearance must recover within the existing assertion
budget, while a permanently missing row must still fail the same geometry assertion.

Presence expiry fixtures observe consumption of the distinctive lease source
before failing subsequent reads. Deleted-contact fixtures await the post-change
roster refresh before asserting absence. A sleep shorter or longer than a polling
period proves neither of those operation boundaries; delayed-consumption and
paused-polling controls must still exercise expiry, recovery and reappearance.

Custody propagation fixtures prepare only the selected channel's signed inventory
and control documents and reciprocal exact-peer capabilities. Use the existing
local metadata preparation owners and serial real account-document requests on
bounded inbound-only peers before launching autonomous application hosts. Require
the authentic document bodies and publisher floors within the existing thirty-second
preparation bound, then pause and join those temporary hosts before normal startup.
Do not require global Optional quiescence, a settled Custody sweep or Wake revision
floors as prerequisites for a custody accounting scenario. Those mutable states
introduce unrelated work and can restart while a passive observer is waiting.

Keep the existing independent two-worker runtimes for real remote peers. A held
Directory/DeviceHostname response must remain actively held through a fresh
message and source-authored custody import. A later descriptive inventory update
must leave the earlier authenticated channel bootstrap valid. Stop the actual
external holder after its real receipt; require the source observation to remain
absent from the sibling at that offline cut and prohibit an independent holder
route. Keep the original eight-second automatic History/custody observers and
restart assertions. Do not explicitly pull or prewarm the message or custody row
measured by those observers. Open response gates before joining the actual hosts.
Wake authentication, revision deduplication and independent-lane scheduling remain
in their existing protocol controls, rather than helper-only full-host scenarios.

Forwarding fixtures await the first nonempty authenticated export from the real
background publisher while peer reads remain held. Durable admission does not
await publication. Assert the exact first-leg contents immediately on that first
export; polling until the expected contents appear could conceal an invalid leg.

Keep intentional blob corruption separate from automatic custody propagation.
A real sibling read during a missing-blob interval can change its protocol retry
state even after the source repairs the blob. The storage-repair fixture uses a
real external holder and awaited encrypted delivery/recheck, with no autonomous
source worker during corruption. It proves unknown rather than zero, repair
without signed metadata churn and durable readability after reopen. Automatic
propagation retains its original deadline with the external holder already
offline, without an explicit pull or prior custody warmup. Controlled fault-path
evidence does not by itself identify the cause of a historical timeout; matching
sanitizer execution remains required.

Explicit-file result fixtures establish authenticated File capabilities in both
directions before admitting their first request. A forward role view does not
prove that the executor can fetch the sender's prepared assets: document import
can wake work before its authenticated capability receipt is installed. Hold a
real reverse Control response to verify this setup boundary, then retain the
original operation deadlines, matching-retry and byte assertions. Deliberate
capability-refusal scenarios must preserve their missing-capability state.

Both the initial requester and the fresh result requester finish cold capability
setup before invoking the unchanged three-second signed-role proof. Running nodes
observe their existing producers. The fresh requester intentionally has no
background worker before retry admission, so its cold phase drives the required
Control exchange and retains the shared owner's cursor, authenticated interruption
classification and admission backoff. Do not start its worker early: that would
erase the result-adoption race. A real fresh Control response held beyond the role
budget must complete through cold setup before the original matching-retry and
byte assertions. Static phase markers distinguish initial and fresh setup failures.
The initial receipt also retains bounded, test-only worker and protocol phase
traces, source/requester status projections and validated asset counts. Diagnostic
hooks compose with existing fault hooks and are restored before later scenario
faults. They do not issue an extra status probe or alter publication demand,
operation deadlines, retry policy or completion predicates. Inspect the actual
worker outcome and last authenticated transfer phase before changing readiness
or retry behavior; a successful diagnostic run alone does not explain an earlier
failure.

Dialog-to-menu regressions distinguish fixture state from actual focus ownership.
Hold the real deferred close-focus callback, remove the old dialog, open the next
menu through a real click, and release the callback. The new menu must retain its
focus and open state. Waiting for an animation alone would hide this production
handoff bug. Preserve ordinary/nested close restoration and custom handlers;
[the shared dialog owner](architecture/module-boundaries.md#dialog-focus-ownership) defines the
contract. Observe expanded/open menu attributes in navigation helpers.

## Validation stages and agent responsibilities

Validation depth and business capability are separate dimensions. Use the same
owning contracts at each depth; a development result never promotes itself into
candidate acceptance. This follows staged pipelines and actionable feedback as
described by [Fowler](https://martinfowler.com/bliki/DeploymentPipeline.html) and
[Software Engineering at Google](https://abseil.io/resources/swe-book/html/ch23.html).

| Stage                | Trigger and purpose                                                                          | Entry or evidence                                                                    |
| -------------------- | -------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------ |
| Understand and plan  | Start work or change its scope; identify business owner, consumers and obligations           | Owning guides, `make verify-plan`                                                    |
| Change feedback      | Validate a small change with affected static checks and executable tests                     | `make verify-changed`, development feedback JSON                                     |
| Boundary validation  | Change cross-module interfaces, runtime IPC, visible behavior, persistence or lifecycle      | Plan requirements and escalation review; focused integration/browser/native evidence |
| Candidate acceptance | Accept the current committed PR head before merge                                            | Required protected CI; optional local `prepare-pr.sh` and full health                |
| Extended validation  | Scheduled, release or explicitly triggered compatibility, stress and long-running properties | Owning backend/UI/native workflows and evaluation guides                             |

Read the selected capability's authoritative guide before changing behavior.
Declare semantic risks that source imports cannot express, inspect automatic
consumers and boundary requirements, and add missing owners/scenarios with a
reason. AI may expand scope; it cannot remove mandatory selections because it
judges a change low risk. Preserve the distinction between local acceptance,
recipient delivery and read state, and between frontend ownership and host
session authority. Summarize observed results and remaining obligations before
moving to candidate acceptance.

## Verification coverage and gaps

Use this map with the owning capability contract when selecting evidence. A
listed workflow describes an existing verification mechanism. Its result must
still be checked for the exact source, platform and scenario under review.

| Method                                       | Existing owner and evidence                                                                                                                                                                                                           | Coverage limit or selection rule                                                                                                                                                                                               |
| -------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Static and maintainability                   | [Affected validation](#change-aware-development-plans) covers syntax, formatting, types and applicable lints. [Change review](quality-gates.md#change-review) covers ownership, complexity and duplication.                           | Select security analysis separately. Review semantic invariants at their owning boundary.                                                                                                                                      |
| Unit, integration, contract and E2E          | [Local feedback](#validation-stages-and-agent-responsibilities), [backend E2E](../.github/workflows/e2e-backend.yml), [UI E2E](../.github/workflows/e2e-ui.yml) and [native evidence](#native-requirements-and-publication-evidence). | Include authorization, compatibility and failure paths. Browser mocks cover the renderer contract. Native and network guarantees need evidence at those boundaries.                                                            |
| Generative tests and assertion effectiveness | [Fuzz workflow](../.github/workflows/fuzz.yml) covers selected decoders. [Mutation policy](quality-gates.md#test-quality-and-evidence) distinguishes runner qualification from scheduled workspace sampling.                          | Add property-based generators when a named invariant benefits from exploring inputs beyond fixtures. Mutation results apply to the selected mutations and assertions.                                                          |
| Runtime and dynamic security                 | Runtime fences and the owning authorization and recovery tests exercise scoped IPC, peer admission and durable effects.                                                                                                               | Broad DAST is deferred. Use a scoped, authorized test when a concrete running interface and risk warrant one.                                                                                                                  |
| Performance and stability                    | [Performance requirements](performance-requirements.md) and [resource benchmark](evals/README.md#linux-headless-idle-resource-benchmark) cover bounded resource use and regression evidence.                                          | Select load, stress, spike, soak and capacity windows to fit the feature. Short idle and CI smoke samples leave sustained load and physical-network limits open.                                                               |
| Memory and concurrency                       | [Sanitizers](../.github/workflows/sanitizers.yml), cancellation and process-retirement controls, and native resource samples.                                                                                                         | Sanitizer coverage depends on the selected platform and code. Data-race and undefined-behavior instrumentation need a supported target and an explicit risk.                                                                   |
| Coverage                                     | [CI coverage ownership](#ci-ownership-and-browser-sharding) and the [quality gates](quality-gates.md#test-quality-and-evidence) define the collected scope.                                                                           | Inspect assertions as well as coverage. Condition, path and MC/DC are deferred unless a specific obligation or high-risk decision requires them.                                                                               |
| Security, dependencies and compliance        | [CodeQL](../.github/workflows/codeql.yml), [dependency review](../.github/workflows/dependency-review.yml), [Gitleaks](../.github/workflows/gitleaks.yml) and the owning health and release checks.                                   | License and dependency checks cover their declared policies. Assess privacy obligations with the affected data owner. Apply regulated standards only when applicable.                                                          |
| Reliability, compatibility and release       | [Recovery and retirement evidence](#completion-and-retirement-evidence), native scenario requirements and [release gates](quality-gates.md#release-workflow).                                                                         | Choose controlled failure, interruption, reconnect, restart, install, upgrade and recovery checks by boundary. Use exploratory testing for unmodeled workflows. Reserve wider chaos experiments for explicit fault hypotheses. |
| Formal verification                          | Documented invariants and executable behavioral controls are the current evidence.                                                                                                                                                    | A formal model is deferred until a costly protocol or state-machine ambiguity warrants it. Establish correspondence to production transitions before relying on the proof.                                                     |
| AI and agent behavior                        | [Eval registry](evals/README.md) and [AI Eval workflow](../.github/workflows/ai-eval.yml).                                                                                                                                            | Cover instructions, tools, authorization and completion where those surfaces exist. Report model-backed and deterministic coverage separately. RAG-specific checks apply only to a retrieval surface.                          |

When a requirement changes, update the [maintenance loop](#maintaining-standards-across-requirements)
and the affected capability contract together. Record the method, boundary,
purpose, scenario and source-bound result in the existing feedback or PR
evidence. Record gaps with the owning guide and trigger for additional evidence.

### Reuse verification evidence

State the behavior or failure mode before choosing a test method. Start with
`make verify-plan` and the owning `validation.json` contract. Reuse the existing
fixture, selector or eval suite. When a regression needs a new assertion, check
that the assertion fails on the old behavior or with a deliberate incorrect
mutation, then add it to the owning selection.

Record the source revision or diff, command and selectors, platform, toolchain,
and observed outcome in the existing feedback or PR evidence. For a gate that
builds and runs a test, record both phases. A resource-limited build leaves the
test unexecuted. A passing runner self-test, model eval, or isolated platform
sample only supports the boundary it exercised.

Choose additional runs from the changed behavior, a diagnosed risk, or an
existing acceptance gate. Record the missing evidence and the condition for
rerunning it when it needs a different host, a maintenance window, or more
resources. Keep one-off run logs in ignored evidence or CI artifacts and place
reusable assertions and commands with their existing owners.

## Maintaining standards across requirements

For every new requirement, the implementation owner follows this sequence:

1. Locate the existing decision owner and authoritative business rule. Describe
   observable acceptance criteria, including applicable failure, permission,
   persistence and lifetime behavior. Clarify the rule in its owning guide when
   its meaning changes; preserve the canonical glossary.
   Select applicable [maintenance inventory](development/maintenance-checklist.md) items for
   documentation, generated exports, external publications and other consumers;
   record evidence, justified exclusions and owned follow-ups in the PR.
2. Preview `make verify-plan` against the actual diff. Review consumers and
   browser/native escalation, including runtime relationships that imports cannot
   reveal. Extend the owning implementation before creating another rule owner.
3. Maintain the owning `validation.json` in the same change when paths, shared
   fixtures, consumers, selectors or escalation requirements change. New business
   capabilities should declare their guide and invariant references. Existing
   contracts do not need invented metadata or a duplicate specification. Explain
   why the current contract remains sufficient when no change is needed.
4. Add independent assertions derived from the requirement or a historical
   failure. For a reproducible bug, show the regression failing before the fix.
   Run affected checks while editing and replan when scope changes.
   When a confirmed defect exposes a reusable failure pattern, update the
   [AI coding reliability guide](ai-coding-reliability.md#keep-the-guide-useful-as-defects-are-found)
   with its trigger, owning contract and regression evidence; keep incident logs
   in ignored output or PR/CI artifacts.
5. Run `make standards-check` and `make verify-changed`. Report the tested source,
   observed outcomes and outstanding obligations in the PR. Complete the existing
   protected CI checks before claiming merge readiness; comprehensive local
   candidate preparation remains optional.

`make standards-check` is a cheap structural audit of all registered validation
contracts and source ownership, rather than another build or test suite. It uses
one shared contract loader and the established planner/import graph. It checks
schema and consumers, explicit test-file references, capability guides and
supported heading anchors, and executable development selections for Rust and
frontend source. A selection means tests are declared, not that they executed or
contain useful assertions. Runtime wiring, complete requirement coverage and
independent review still require human judgment.

Capability anchors support ATX (`# Heading`) and setext headings outside fenced
code, basic Markdown markup/link stripping, and numbered duplicate-heading suffixes.
Headings containing `<` or `>` (including inline HTML and autolinks), custom HTML
anchors and complete GitHub Markdown rendering are outside this checker's supported
reference syntax; use ordinary headings for contract links. Anchored references to
documents containing HTML-bearing headings fail, including references to later plain
headings: skipping unsupported headings would invalidate duplicate-anchor numbering.
Unanchored file references still work. The checker does not sanitize or render HTML.

Exact-path frontend bootstrap, auth-screen, chat-shell and window-control owners
use conservative existing state/helper unit selections where their composition
has no importing unit test. Their `prScenarios` rules also require the owning
browser suites. These fallback selections do not establish root rendering or
native correctness, and new source outside those explicit paths still needs
ownership or import reachability. The avatar primitive has a direct rendering
regression.

The checker runs in pre-commit, before expensive PR preparation and health work,
and in the existing CI platform checks after frontend dependencies are installed.
Install dependencies with `npm ci --prefix frontend` on a fresh checkout; missing
parser dependencies fail rather than silently skipping frontend analysis. Hooks
inspect the working tree, including untracked source. They do not construct the
partially staged candidate, so staged-only correctness is established by CI on
that committed candidate. No local hook or structural audit replaces full gates.

When a failure reveals a weakness, classify it using the cause-to-correction
mapping under [structured feedback](#structured-development-feedback). Correct
its owning contract, task, fixture or business rule and add a known-change or
real-execution regression that would catch the same omission. Update reusable
AI evaluation scenarios when the reviewed mechanism changes; model availability
is not a prerequisite for deterministic enforcement. Keep generated evidence in
ignored output or CI artifacts, and record durable decisions in this guide or
the relevant owning guide.

During maintenance and before proposing gate reductions, compare like-for-like
latency reports and same-source selection audits: first actionable feedback,
required-gate p50/p95, observed runner minutes, first-attempt failures and observed
selection omissions. Missing data stays unknown. Investigate newly slow or flaky
checks before adding retries or global obligations. A policy change needs an
explicit rationale and review; this process does not automatically rewrite rules,
relax thresholds or infer a speedup or zero omissions from a small sample.

Private account-action fixtures follow the [account/device ownership contract](architecture/module-boundaries.md#account-and-device-ownership): source commit, durable requester adoption and public member receipt are separate observations. The generic History-off/signed-provenance functional fixture uses a thirty-second watchdog around source and requester commitment, exact effect IDs and durable private projections. This is a functional completion bound, not an eight-second business latency guarantee. Ordinary Text/Sticker, Policy/Dissolve, owner Rename and file-result provenance fixtures share this existing owner: each submitted turn has one bound covering its private commitment and required public projection, including any deliberate persistence-fault repair. A matching file retry has its own invocation bound. These fixtures do not claim an eight-second admission-to-receipt SLA. Dedicated request/result and held-traffic performance fixtures retain their independent eight-second assertions. Verify public receipt afterward through the existing authenticated sync owner, retaining original signature, author, sealed payload and reduction assertions. Never install an event or decrypted body directly to make receipt pass. Dedicated automatic-fanout fixtures retain coverage for scheduling, backpressure, delayed work and real member delivery.

Selected-source fixtures retain the eight-second foreground receipt assertion.
The two-executor fixture keeps A's repeated public status polling. B's timed
observer reads its retained receipt for one submitted demand, without generating
retry nonces and additional signed publications; both public status APIs must
then return that same committed event. This isolates preemption evidence and does
not claim throughput for repeated B retry queries.
After releasing held traffic, complete public fanout, signed background rows and
both preserved comparisons under the existing thirty-second recovery watchdog.
Require exact continuation replay and pair retirement throughout this recovery;
paid background pages retain their ordinary cross-peer scheduling priority.
Silent join-history loopbacks use a thirty-second functional receive watchdog
while preserving authority, protected-content filtering and provenance checks.
Background departure retries use a thirty-second functional watchdog,
allowing the existing fifteen-second peer exchange and bounded local continuation.
Independent simulated hosts use four Tokio workers. Discovery-triggered peer
history recovery keeps one original five-second absolute deadline across content,
batch completion and the first ready history snapshot; exact `StaleCursor` may
defer that snapshot, but a ready result is asserted immediately. The offline
author, discovery-only trigger, exact event and batch identities, catch-up
provenance, original-push and retirement guards, and foreground-operation
deadlines remain unchanged. The departure watchdog is not a new end-to-end
latency guarantee.
The dedicated notification-driven gossip fixture excludes both periodic recovery
clocks and expired fallback work in its existing worker, then requires all five
receivers to expose the same canonical message within the existing thirty-second
functional watchdog. Setup queues its channel before the worker starts; no post-send manual
recovery, resend, or roster change is allowed. The fixture also rejects fallback
or custody-tick work during propagation. Its recorded two-second comparison is a
performance observation, not an end-to-end latency SLA; disabling periodic rescue
proves notification-driven progress directly instead of inferring it from timing.
The earlier short watchdog came from that removed timing inference; it is not a
five-hop product latency SLA for six debug/coverage hosts sharing one machine.
Dedicated held-peer and foreground latency controls keep their own eight-second
bounds. Retain first per-host Noise, signed ciphertext append and committed
plaintext/UI-publication milestones separately from the bounded recent trace.
Those diagnostics explain progress but cannot replace the exact history reads.
Timestamp each canonical history read on its admitted blocking worker after the
read and exact-ID extraction finish, against the same absolute functional
cutoff. Async resumption after that cutoff cannot change the immutable completion
witness. Cleanup may join and inspect only the original pending read; it cannot
start another read or accept a completion after the cutoff. Real-history controls
must accept timely reads with delayed result delivery and reject late actual reads.
All listeners must be bound before cold exchanges start. Initial authenticated
recovery has a separate thirty-second setup watchdog, accommodating the existing
fifteen-second peer exchange; it does not consume or extend the post-send window.
Keep the bounded phase trace with elapsed time and fixture peer indices so a
setup failure identifies the unfinished exchange without logging identities.

Mixed indexed/legacy TCP compatibility fixtures prepare both complete durable
inventories before their one shared sixty-second exchange watchdog. Preserve the
1501-event inventory that crosses the 1500-ID Have chunk, both request directions,
durable Have and convergence assertions. Record setup separately from exchange
time and join or cancel all server tasks before dropping profile leases. This
functional exchange bound does not impose a durable fixture-ingestion SLA.
Local recovery scheduling requires a real authenticated peer response held after
its exact group fingerprint request. Append a different signed group only after
that hold enters, notify the existing producer once, and require multiple bounded
local turns, source-authenticated Directory publication and exact sibling import
within the original eight-second watchdog. Keep the peer held throughout; peer
timeout, completion, manual preparation and optional-history transfer cannot
satisfy the test. Join every owned task before reporting a failure. Pair this
regression with quiet/deduplication, network wake/backoff, maintenance isolation,
plaintext storage-failure and custody-denial coverage.
Verify completion handoff with two queued identities, repeated completion of a
missing identity and an empty queue. A coalesced wake consumed by a completed
identity must continue the remaining durable work without creating an idle loop.
The federation notification fixture observes a completed empty exchange and
quiescence before ingesting its twenty preconstructed envelopes. Disable idle
fallback for that invocation, then require a new dirty turn, a full mailbox
batch, a drained continuation and every exact target ID under one thirty-second
functional watchdog. A fixed startup sleep or a shorter wall-clock timeout does
not prove notification ownership. Removing mail-change scheduling must fail this
oracle; keep ordinary jitter and continuation pacing in the other fixtures.

Keep the member-invitation loopback scenario focused on invitation, epoch
message delivery, pre-join isolation and role rejection. Its peers use the
existing independent runtime owner and retire before storage teardown. Observe
the real invitation change before acceptance instead of assuming best-effort
fanout is already projected. Ownership transfer/authority is covered by the
existing focused join-history, metadata and privacy controls. The unique
original-departure retry contract uses a separate two-node real-Noise scenario:
prepare actual membership once, pause the real owner, prove the original signed
leave is absent there, relaunch at a fresh route, then require canonical and
physical removal of that exact event within the existing thirty-second retry
budget. Do not add the former compound transfer/remove/reinvite chain or another
readiness-helper self-test.

Failed-initial-custody recovery fixtures retain the real failed send and empty
custody observations before recovery; they must not use successful-custody warmup.
An advertised unavailable external identity uses a fixture-owned TCP endpoint,
which observes actual initiator bytes and closes before authentication or any
Have/custody response. A held endpoint control binds the exact accepted socket,
keeps authentication pending, then requires a typed transport failure on close.
Each full-host recovery participant owns the existing independent two-worker
peer runtime, prepared before observation and launched only after the failed-send
and empty-custody checks. Synchronous observer reads and another device's durable
work must not occupy its reactor. Join both host owners during bounded retirement. The same owner isolates paired
nonphysical History/report and group-inventory fixtures: retain their actual
History-only provider, held peer response, publication wakes and restart assertions.
Preserve the original eight-second History and repair observers. Retain bounded
passive recovery/dial evidence, the History-completion milestone and observed
endpoint state; restore prior hooks and retire all owned work before teardown.
This controlled fault does not establish an unobserved historical timeout cause.

Channel-specific custody preparation uses real serial authenticated requests for
inventory/control documents before autonomous workers start. It retains exact-peer
capability and signed source-floor checks while removing global Optional/Wake
readiness observers and their helper-only controls. This is fixture preparation;
the fresh message and custody observation remain automatic and retain their original
deadlines. Keep Wake protocol acceptance in the existing linked-Noise identity,
revision deduplication, local-edit propagation and legacy periodic-repair controls.

The direct holder-certificate projection control commits one local message
without fanout and requires zero existing custody. Its caller owns fresh authenticated
group-sync and durable Have exchanges serially inside the same thirty-second
setup bound. Require successful typed protocol results and a positive exact
Have before the canonical custody publisher signs each legacy holder witness;
a best-effort distribution admission result does not establish completion.
An explicit group sync also installs the sibling's real message baseline while
its account-document negotiation and custody key remain cold. Preserve
certificate revision/hash changes, principal deduplication, unchanged-positive
rechecks, rejected generic writes and durable reopen assertions. Autonomous
custody recovery remains owned by the full-host scenarios.

Prepare all routes and observers before launching independent participant hosts.
Network-only offline cuts join producers and admitted work
while preserving the Node for an explicit relaunch; permanent retirement closes
work admission. A same-lane DmRecall or GroupActivity hold keeps setup pending.
An independent Directory hold may keep aggregate document status catching up;
its later display-only heads do not replace the authenticated bootstrap floor.
Before taking a real holder offline or changing its certificate binding, observe
the exact positive source custody count within a separate thirty-second setup
watchdog. A send makes one bounded attempt and does not promise custody; the
existing peer exchange may itself use fifteen seconds. This setup observer uses
only custody-change notifications and reads, without manual recovery or warmup.
An authenticated custody-response hold keeps the exact source observation absent
on the sibling until the real holder has stopped and drained; the sibling has no
independent holder route. Release that hold only at the offline cut, then require
the source's valid signed observation at the captured or newer order under the
original custody deadline. Independent held document lanes stay held throughout.
The custody scenario's independent eight-second assertions remain unchanged.

When the external holder starts offline, let both linked hosts finish their
first successful terminal Control and Directory pages before sending the
message. Observe the exact peer in each direction under the same thirty-second
deadline as channel preparation. Keep the source's Wake publisher gated.
Park only the sibling's first automatic History pull from the source before
socket admission. Release it when the source can read the exact outgoing
row, inside the same eight seconds allowed for sibling delivery. Leave both
hosts' document and recovery workers running. Never add a pull or resend.
Keep the first source Wake behind the exact outgoing History row on the
sibling and the source's signed report for that sibling. Charge the report
wait to the existing custody window.
Require automatic import of that report or a newer signed head and zero
external copies. Preserve both live hosts through the holder's return and
positive confirmation. Then pause and join the sibling, withdraw its route
from the source and use the same device as the sole explicit requester for
the History policy and signed replay checks. Keep the source's recovery
worker live through the final repair.

The group-forwarding loopback completes profile and signed-membership setup
under its thirty-second setup watchdog. Each submitted forwarding operation then
uses the existing functional convergence owner: individual acceptance and exact
ordered remote history form one operation; merged acceptance, the new archive,
consent and verified independent bytes form the second. The earlier compound
content watchdog mixed two user operations and could truncate the existing
per-request receipt owner. It is not a forwarding latency SLA. Preserve operation
identities, original-source isolation and normal TCP/flush/pull behavior.
Use a 1280 × 720 PNG with a seeded noise band. Its encoded source must exceed
one transport frame and its received archive must span two staging batches,
exercising the large-download path. Compare both received originals byte for
byte. The [native parser](../crates/mesh-talk-core/src/node/forwarding/record.rs)
checks multi-megabyte extraction and size mismatch independently of the
network watchdog.
The existing multithread executor and fifteen-second owned-retirement watchdog
remain unchanged. Bounded phase and cached file-state observations explain
failures; every exit joins admitted producers before propagating the primary.

After an injected reception transaction failure, the rollback fixture first
requires zero committed revision, processing and receipt rows. Removing the
fault permits the existing background recovery owner to replay the same retained
batch without new signed traffic or a manual plaintext retry. One functional
convergence window includes its retained retry eligibility, normal scheduler and
bounded content/terminal turns; this is not a five-second repair SLA. Cache only
the actual sequence, terminal and error observations already made by the poll.
Abort and join the owned recovery task before propagating timeout or panic,
including startup-continuation probes. Their independent observation bounds and
production retry/pacing clocks remain unchanged.

The mandatory account-wake fixture also separates its synchronous SQL observer
from the two simulated hosts with two protocol workers. The positive case's first
five-second window starts before group creation; its second starts before either
Appearance policy write. The negative control first establishes actual Owner
access and equal signed source/receiver inventory inside the existing cold setup
watchdog. It then measures a real display-name publication under the original
five seconds, retaining the normal durable preference and self-history triggers.
Hold only strictly newer signed headers for that same source key. Retain the
first actual new source floor and changed member label. A bounded registry of
all actual server-hook holders must contain a live, same-peer/account/key/writer
header at least as new as that floor, with the hold gate still armed and the
receiver retaining exactly the old baseline. Prune only retired holders and
fail closed on overflow. A later request's retirement or a valid superseding
source head cannot erase an earlier qualifying live response. At setup, require actual public Owner access and capture the received
source's validated signed GroupControl grant. At the held cutoff, independently
require a current, signed Owner grant for the same group, source/account and
physical owner binding. Do not require the old MembershipLifetime: normal
same-account auto-enrollment and authority migration can select another physical
member as the account grant's representative while that source remains Owner.
Validate the current signed grant independently; ordinary canonical-generation,
epoch or representative-lifetime changes cannot substitute for fresh inventory. Classify live projection readiness
separately: only explicit StaleCursor or Unknown/Reconciling may accompany that
retained grant; unexpected errors and terminal or changed roles fail. Reject
signed unavailable, terminal and unrelated heads. Log only safe role/execution
and error classes. Received Owner permission cannot certify newer inventory.
Release and join before asserting. Keep bounded local-publication and actual
header/completion timing; executor alignment alone does not prove a historical
timeout mechanism.

A cold directory-publication control consumes the creation trigger's legitimate
network notification, then requires actual typed local preparation pending with
no signed inventory head and no new generic network refresh. Drive the retained
local-maintenance continuation through real publication, without periodic repair
or synthetic cache readiness. Pending work must survive inventory cursor wraps;
a deferred group must not prevent other groups on its bounded page from making
progress. Keep source-change invalidation, abandoned-selector isolation and
ordinary local-work fairness. The mandatory-wake fixture retains its original
setup and both five-second publication/policy windows.

Custody recovery must progress independently of unrelated history and fallback
network waits. Hold an actual unrelated Noise exchange, bind its accepted port
to the identified recovery parent task and verify that its channel has no
message eligible for custody retry. Require an authenticated signed exact-event
holder report within the existing eight seconds while that exchange remains
held. The original failed-send and sibling-import scenarios retain their own
eight-second observers. Release gates, close admission and join/drain admitted
work before removing stores; retain storage if retirement cannot be verified.
The failed-initial and sibling-custody scenarios use two protocol workers so
their synchronous SQL observer does not serialize the simulated independent
hosts on its own thread. Keep both eight-second observers, the thirty-second
cold setup and its current readiness predicates unchanged. Capture the first
failed boundary before later waits or cleanup replace its evidence; retain
bounded first/last phases per node and setup completion counts around channel
creation. Channel creation and cold setup belong inside the same caught lifetime
as the measured scenario. Retire every initial and replacement server before
removing stores, preserving the original failure when cleanup also fails.

Legacy channel receivers carry both content and metadata-only batch terminals.
Classify terminals with `reception_only`; assert their channel and completion
shape before continuing. Never classify by empty plaintext: empty content is
still a message. Restart and membership fixtures keep their original five-second
message deadline and exact plaintext/sender assertions. A terminal-before-empty-
content control verifies this distinction without extra history queries.

When a reference-device fixture requires a synchronous capability-cache override
and admission on one current-thread runtime, keep that requester and its watchers
there. Run the other simulated devices' complete accept/background owners on
independent owned current-thread runtimes. Transfer listeners through standard
sockets before registering them on the owning reactor; release all server start
gates together without warmup traffic. Preserve each explicitly scoped functional
or performance deadline, resource budgets and signed-provenance assertions. Post-commit public network observations
run on the observing device's runtime. Shutdown closes admission, cancels and joins
producers, clears idle sessions, drains admitted writers and joins every owned
thread, including panic cleanup. A same-source topology comparison diagnoses a
fixture constraint; it does not establish the cause of every CI timing failure.

A public channel peer-round owner must retain the existing three selected peers,
two active groups, rotation and per-peer deadlines while scheduling admitted
children independently. The controlled loopback commits a fresh signed event
through the real producer before invoking that same owner. A held real public
view must observe both receivers still missing the event, then admit the second
exchange. Require its exact canonical ID and bytes, stamped after the actual
read within the original eight seconds, while the first view remains held; a
managed synchronous hold leaves executor work schedulable. A free-worker
acknowledgement and a borrowed-parent counterfactual separate parent coupling
from executor starvation: the counterfactual must keep the second round unstarted
while held, then the same un-aborted owner must establish the canonical receipt
after release. First-applied progress cancels and joins siblings. Parent cancellation cannot
certify child retirement: the canonical participant drain must remain pending
while actual child work is held, then complete only after release and retirement.
Release gates, join owners and drain hosts before propagating a primary failure;
an unexpected owner panic cannot qualify a successful receipt. These controls
prove a scheduling mechanism, not the sole cause of an earlier delayed hop.

A local recovery content/batch terminal does not certify that the independently
scheduled peer-round owner has joined its children and recorded `checked_at`.
Fixtures must observe that exact channel's completed recovery status separately,
within the original shared content/history deadline, retaining all batch, event
identity, phase and history assertions. Reject a status first observed after that
deadline; do not add a new window or substitute a delay for the state predicate.

Modern self-control fixtures use one absolute thirty-second cold-setup owner,
starting before archive preparation. The exact archive ID must reach every
physical source through real history before reference enrollment; the same
remaining budget covers authenticated old Member provenance, final topology,
capabilities, each sender's authenticated startup WakeAck from its selected
sibling and the original held read. Cached endpoint observations distinguish
present, missing, pending and unobserved archive state. Setup does not restart its
budget at a phase transition and cannot certify a late synchronous observation.
This is functional fixture preparation, not an operation latency claim.

All four rigs retain the independent absolute eight-second private action bound
from admission, including a validated Committed receipt with exactly one original
effect. The held-request rig must additionally capture its causal proof inside
that same private bound: the exact original client child has retired, the newer
authenticated Wake caused owned cancellation and a distinct request delivered the
operation header, and the exact server hook remains live behind its unreleased
gate. A later observation cannot repair missing or late private/causal evidence.
The server hold has its own lifetime witness; it is distinct from the client child
whose retirement is required.

After that immutable private proof, exact external public effect, both canonical
roles and the first ready history use the existing post-receipt
`functional_account_convergence` owner. The original response stays held and live
through this public tail; no resubmission, manual pull or injected event qualifies
it. The previous compound public/history eight-second cutoff was a fixture policy,
not an independently specified product latency SLA. Phase controls must reject
late private or causal proof and missing or late public completion, while accepting
timely private proof followed by real functional convergence beyond the action
cutoff. Retain separate first phase timestamps and history-pending counts outside
the verbose trace budget so an early request burst cannot erase this evidence.
Use actual phase-entry and completion gates; advancing time alone proves no
business predicate. Real Noise-fault operations and dedicated held-traffic latency
assertions retain their existing bounds and production network limits.

Reference self-control fixtures hold requester-side public membership recovery
for the selected group through the remote action proof. Disabling account History
does not disable that recovery owner; it can otherwise create a ready local
executor during setup. Use an instance-scoped test gate before privacy and
membership locks, retain real private role/capability exchanges and release the
gate on every exit. Assert the admitted executor's full identity and derive its
diagnostic label from admission, rather than assuming the setup peer was chosen.
Record the compound convergence predicate transitions without extra queries or
changing short-circuit evaluation. On deadline expiry, retain the last observed
predicate and operation traces before projecting diagnostic roles; pending
`StaleCursor` or read errors remain diagnostic values and must not replace the
original timeout. Unobserved predicates remain explicitly unobserved.
Exercise that same diagnostic owner with actual committed Accept/Leave effects,
an independent store whose signed controls remain genuinely Pending, and a
controlled poison of its local trace mutex. Require primary predicate, phase and
effect evidence before the fallible node observations; normal convergence tests
cannot validate this failure-only path.

Role-bootstrap helpers bind readiness to the requested group, the exact full source identity and a signed head floor captured when invoked. If none exists yet, pin the first non-tombstone source head observed within the same setup deadline. Accept that exact metadata or a strictly newer signed revision for the same key and full source; reject older, tombstoned or same-revision conflicting records. A later concurrent publication must not move an already satisfied snapshot barrier. Helpers may observe that durable role through the existing local document watch while an unrelated page tail remains in flight. A prior completed capability response for the exact full source identity is required before cancelling that redundant read. Preserve the setup deadline, current-binding validation and completed protocol-error checks; an incomplete first capability page cannot establish readiness.

Pagination fixtures distinguish a completed comparison sweep from a settled full
scope. A selected signed row can advance after its completion digest was captured;
`pending == false` alone does not prove `up_to_date`. Start a fresh comparison
through the existing cursor owner after a completed mismatch, retain partial
continuations and the original total pull bound, and require both full settlement
and the complete exact source metadata set. Failure diagnostics should report
body-free cursor flags and metadata-class differences rather than message bodies.

Growing-history fixtures observe exact durable IDs through the existing admitted
blocking-work owner. Lossy `try_lock` polling can miss short writer gaps even
when the original prefix is durable; synchronous reads can block the current-thread
network runtime behind storage. A held-writer regression must keep the observation
pending while an async timer remains live, then require the exact durable prefix
after release. Run the final public history projection through the same blocking
owner and retain its exact original-ID assertion within the same watchdog.
Preserve the original corpus, source appends, continuation-page requirement and
legacy protocol coverage. Forward progress through a changing archive does not
require its moving digest to settle.

Explicit custody-page fixtures follow the production cursor's local-admission
contract. A typed local-capacity rejection exchanges no bytes: preserve the same
cursor and continuation, wait for its existing retry time, and retry within the
functional fixture's thirty-second watchdog. Two typed local-admission failures
can legitimately require two five-second deferrals before a signed page completes;
retain real admission and authenticated-page checks rather than clearing cooldowns. An early successful no-op while admission is still
deferred does not prove a completed exchange. Other errors fail immediately;
History-off, exact signed negative versions and repaired-positive assertions stay
unchanged. Do not clear cooldowns, create a new cursor or warm the connection to
avoid this boundary.

File retry fixtures that require the initial best-effort attempt to fail can
accept the real privacy handshake and immediately close before any application
frame. Keep the original sending API, durable pending work, relay custody,
consent and complete-byte assertions. Borrow the fixture listener only during
that setup call; drop its responder before starting the normal production accept
owner. This models an actual authenticated transport failure without spending
unrelated handshake deadlines at an unserviced listening socket.

For manifest frame boundaries, binary search a monotonic encoded-size predicate
within the original range. Check the immediately preceding fitting case, the
first protected overflow and ordinary-frame compatibility, then pass the original
prospective manifest shape to the production selector. Keep real serialization,
proof/expiry overhead and frame limits.

Mutation timing comparisons must retain the actual package/workspace command,
test inventory and process count. A package-only baseline does not establish
that a larger workspace mutation run fits the same deadline. Improve measured
fixture overhead without narrowing test scope. Budget the full inventory from
observed work and runner variance; retain process isolation and per-test hang
detection when correcting a whole-suite budget.
A resource-bound argument may explain an equivalent surviving guard mutation;
it cannot turn an interrupted or timed-out run into a completed advisory survivor.

The development profile gives the protocol core optimization level 1 because
its callers instantiate generic authenticated-encryption loops. Dependency-only
crypto optimization does not optimize all of those loops. Tests and mutations
inherit this setting while retaining debug assertions, overflow checks, complete
inventories and existing worker/deadline limits. Release settings are independent.
Compare execution time separately from initial and incremental compilation cost
when assessing this tradeoff; a focused speedup does not certify a full baseline.

## Change-aware development plans

Use the affected-test planner during development:

```bash
make test-plan
make test-changed
# Compose affected tests with formatting, lint, types and necessary builds:
make verify-plan
make verify-changed
# Include committed changes since a comparison branch, plus current edits:
node scripts/validation/changed.mjs --base origin/main --json
```

The default comparison is `HEAD`, so staged, unstaged and untracked edits are
included. An explicit base uses its merge base with HEAD and includes committed
changes since then. Deleted files remain selection inputs; renames are treated
as deletion plus addition. Preview reads source/contracts only: it does not
compile, start browsers or run tests. It exits with status 2 when selection is
blocked. `--json` emits the same plan as structured data for agents.

The plan also includes `requirements.browser`, `requirements.native` and their
owning scenario IDs, loaded from the same `prScenarios` used by PR preparation.
They include deleted/renamed source boundaries and remain pending during a
focused development run. Semantic review can add evidence with repeatable options:

```bash
node scripts/validation/changed.mjs --checks \
  --browser e2e/personal-messages.spec.ts --native host \
  --reason "Reviewed dynamic IPC consumers and session lifecycle"
```

These additions require `--reason`, validate existing browser specs and supported
platforms, and union with mandatory rules; they do not launch browser/native work
or replace PR preparation. Carry extra selections into candidate preparation.
Source analysis and these explicit additions do not prove all semantic risks
were identified.

`validation.json` files beside each Rust crate, `src-tauri/`, `frontend/` and the
validation tooling own focused selectors, explicit downstream consumers and
escalation notes. Paths are repository-relative exact names or prefixes ending
in `/`; IDs are unique across contracts. Consumer links expand transitively and
selected Rust filters are combined per package. A broad owner can declare literal
`excludePaths` for source with an established focused owner; exclusions affect
path matching only and never suppress explicit or transitive consumer selection.
Unowned exclusions still block. The Node fallback excludes the four existing
profile-owner files so their established five-filter slice remains focused. Its
private `file_consent_tests.rs` module also has a test-only owner selecting that
module alone; production and shared-fixture changes still expand to consumers.
Add shared fixture consumers at the owner's contract rather than copying
selection rules into callers. Contract
changes themselves select the planner's regression tests.

An optional `capability` adds a concise `summary`, an authoritative local Markdown
`guide`, and `invariants` containing `{name, reference}` links. It describes why
an owner is selected without duplicating business specifications or task mappings.
The first pilots are `frontend-outgoing` and `desktop-session`: their selectors
and consumers retain their existing meaning. The planner validates metadata and
referenced files; pilot diagnostics also check their maintained anchors and
executable obligation tests. Other contracts can adopt the same metadata as their
business boundaries change.

Frontend selection also follows transitive source imports, type imports,
re-exports, literal dynamic imports and literal Vitest mocks. It includes all
importing unit tests and retains former edges for changed/deleted source. The
registered unit-file convention is `src/**/*.test.ts`, matching Vite. Tests that
share an imported fixture therefore run together. Runtime IPC/events, computed
imports, glob discovery and configuration dependencies cannot be established
completely through static imports. Computed discovery produces an escalation
note; review runtime wiring and select browser/native evidence where needed.

Rust contracts cover the tracked sources, crate manifests, shared fixtures and
entry points of all workspace crates. Core owners conservatively include Node and
known desktop/integration/MCP consumers; shared Cargo/lockfile/toolchain changes
select every crate. Some package, binary and integration-harness inputs use
library fallback selectors with explicit escalation, because this development
runner does not automatically launch binaries, integration targets or native
checks. Library coverage is not evidence that those scenarios ran. Frontend
configuration, package/lockfiles, bundled marketplace assets and public help inputs
select all registered frontend unit files; dynamic runtime dependencies still
need browser/native review.

Unknown inputs continue to block. Add their owning contract, or explicitly select
all affected owners and explain the decision:

```bash
node scripts/validation/changed.mjs \
  --owner core-transport --owner desktop-session \
  --reason "Reviewed transport consumers; this change affects session retirement" \
  --checks --run
```

An explicit selection acknowledges every otherwise unmapped path, so inspect the
preview first. This records judgment, not proof of complete dependency inference.
Missing/invalid selectors and owners with no executable tests still fail closed.

`make verify-changed` runs the same affected tests as `make test-changed`, preceded
by the applicable static checks: Rust formatting and package-scoped Clippy with
`--all-targets -- -D warnings`; frontend formatting, ESLint, source/E2E TypeScript
and production build; workflow actionlint and changed-shell shellcheck. Cheap
format/lint/type checks acquire `focused-static` before the runner queues for the
heavy build/test resource; they can fail while another worktree is compiling or
running browsers. The Make entry acquires the managed build-retention guard only
after this phase; it then acquires the shared build resource in the existing
lock order. Build/Clippy and tests retain the existing resource isolation. The
outer attempt includes retention waiting in its execution envelope; the inner
`affected-heavy` attempt reports the shared-resource queue separately. Composed
receipts bind required build outputs as well as source inputs.
Selected Rust tests execute through Cargo after binary inventory, preserving
repository environment settings such as the `RUST_TEST_THREADS` limit in
`.cargo/config.toml`.
Failed frontend JSON reports are summarized before temporary-file cleanup, so
the command log retains suite errors and failed assertion diagnostics.
Each phase recomputes its plan and checks a fingerprint of the source revision,
changed source bytes (including untracked/deleted paths), obligations and ignored
frontend environment inputs. Edits while queued or executing require fresh
validation, including for dirty development worktrees. The two phases share the
existing cancellation group and overall deadline. Tauri checks prepare real
frontend assets before compiling the host. The test-only
entry remains useful during edits; the composed entry is the task-completion
check. Both remain development commands, not publication certification.

Execution uses existing cross-worktree stage locks and keeps child processes
within its cancellation group, with a 30-minute overall queue/run deadline by default.
For a measured broad plan, set `MESH_VALIDATION_AFFECTED_TIMEOUT_SECONDS` to an
integer from 1 to 7200. Managed Rust test batches print a live log path before
execution. Rust
compilation uses the shared heavy lock; focused frontend and Node checks use
separate locks so they do not queue behind a full browser gate. If edits change
the required resource class while queued, execution fails and requires a new plan.
It compiles only selected Rust library targets, checks every filter against actual nonignored test names before running
any tests, and invokes each test binary once with the combined filters. It never
automatically enables ignored tests or launches workspace/E2E suites. Each Node
diagnostic must run passing tests; every selected Vitest file must report at
least one passing assertion. Output separates Cargo compilation/inventory from
test execution time; existing stage logs retain queue time and overall duration.

When the public post-office custody test is selected, affected validation rebuilds
the shared WASM bindings before running tests. On a new checkout, install the
service dependencies with `npm ci --prefix services/public-post-office` and the
locked toolchain with `npm run setup:wasm --prefix packages/web-protocol`.

For parallel agents, assign one module owner and its focused plan to each agent.
After combining their changes, one integration owner reruns the combined plan
and the applicable mandatory gates. Reuse remains limited to the existing clean,
revision-bound evidence policy; dirty edits never create reusable success.

The test-only command selects development tests, not static checks or release
evidence. Use `make verify-changed` for its composed static checks. Expand validation for public
interface, persistence, crypto, authorization, browser and native behavior changes,
using the boundary table above. Existing PR preflight, full-health, protected CI
and release obligations remain unchanged. Compare median/p95 feedback latency,
compile time, resource queue time, first-attempt failures and defects caught only
by broader tests before claiming a speedup.

### Cold fixture preparation versus measured progress

Account-group Noise latency fixtures share the existing test owner's bounded
30-second `cold_account_setup` for reciprocal capability establishment and the
first authenticated response that creates a controlled hold. These waits happen
before operation admission or before the external custody source starts. They
establish the fixture's real connection state; they are not an eight-second
operation or custody latency assertion, and they do not drive extra RPCs, warm
session pools, retry submissions or suppress background workers.
An interrupted socket, either during Noise authentication or before its first
application request, does not qualify as a stalled public response.
Consecutive-control fixtures may tolerate only the existing typed retryable
transport errors at those boundaries; cryptographic authentication and other
nonretryable failures remain failures. A pre-authentication close must not satisfy the
separate authenticated-close observation. They still
require a real public request and the same live response hold before and after
the second committed operation under its original deadline. A controlled unused
or interrupted dial must not substitute for that qualified hold.

Notification-only group gossip keeps ordinary periodic recovery during cold
connection preparation. Each node disables that test clock after its first real
clean exchange; preparation also retires already-started maintenance. The measured
propagation phase begins only after all nodes have disabled periodic work and
retains its original deadline, exact message evidence and zero periodic-work
assertion. A failed cold connection must not silently remove the fixture's only
remaining preparation path.
The six simulated gossip hosts use the shared independent-peer runtime owner's
explicit two-worker Tokio mode, matching the real CLI's multi-thread host.
Ordinary React/Recall and Rename remote hosts use the same two-worker mode,
including the external node's post-commit authenticated public receipt. Their
reference coordinator retains its current-thread synchronous capability-override
boundary. Deliberate held-reactor and negative scheduler controls retain the
owner's single-thread mode. Bind every listener before launching owners.
Require real exact-peer Noise authentication while one worker of the same
multi-thread host remains synchronously held. The corresponding single-thread
control must keep that actual authentication pending until release; a task
acknowledgement alone does not qualify the serving boundary. Release the hold,
join the client and held task, then stop and drain the runtime on either outcome.
A controlled held reactor must keep its own queued task pending while a second
host acknowledges work; release and join both tasks and runtime owners on every
exit. Cancellation before server launch must also close admission and join the
host only after its actual admitted-work permit retires. Verify the runtime is
stopped when Drop returns and retain stores if retirement is unverified.
Keep one absolute thirty-second functional post-send cutoff, including sender
retirement, and the existing admitted-read completion timestamps. Host isolation
and explicit scheduling correct the simulation boundary; they do not establish why a historical hop
was late. All remaining server owners retire before fixture storage.

In the held-peer inventory fixture, both siblings finish a successful terminal
Control and Directory page before the source starts its Wake publisher. Its
first authenticated acknowledgement, discovery of the unrelated peer, the
rejected preparation exchange and entry into the live hold share one 30-second
budget. Only then create the new group. One local notification must still
deliver its signed inventory and archived presentation within eight seconds.

In the single-executor partial Control scenarios only, start the requester's
Wake publisher inside the eight-second operation budget. The ordinary case
starts it at admission. In the interrupted-preparation regression, ignore
earlier pair retirements and wait for the scheduler to retire both comparisons
after the live hold. A partial page still needs that peer's socket for the
next turn. Reject failed pages even if a retry succeeds, and require the owner
to receive the real Wake within that same budget. Preserve status polling
from admission, the authenticated tail, both checkpoints, cancellation,
private receipt and post-release recovery.

The modern Leave Noise-fault fixture has an explicit preparation boundary: finish
both genuine mandatory Directory passes inside cold setup before admitting its
original intent. Park the requester's next unrelated Directory child before
negotiation clocks and authority admission while testing Control fault recovery;
the source runtime and authenticated inbound providers remain live. Separate
contention fixtures own concurrent Directory interference coverage. Bind the
injected fault to the first actual GroupControl task, its current local TCP port
and observed native Noise start. A reused channel, another domain or a retry
cannot certify that original failed socket. Socket classification waits on its
owned notification or cleanup, rather than manufacturing a transport failure
after a fixed delay.

Synchronous fixture hooks running on Tokio workers must hand off that worker
before waiting on a condition variable. Use the explicit
`PublicationGate::hold_on_runtime_worker` boundary for async negotiation,
dispatch and parent-completion hooks; publication callbacks already running in
the blocking pool retain the ordinary hold. A single-worker control must prove
that its actual queued owner completes while the managed gate is still held,
and that the raw blocking gate strands the same owner until release. A deadlock
backstop cannot certify progress. Release gates and join all controlled work
before shutting down the test runtime or propagating the original failure.

The during-attempt case observes the exact authenticated Wake before the original
Noise failure. The after-failure case waits for that same Control page's terminal
Noise-timeout result before sending its Wake, preserving the backoff-recovery
boundary. Both retain the original eight seconds from operation admission,
including signed intent publication, source execution and the authenticated
receipt; production route timing remains adaptive. Open fixture gates, close
admission, abort and join providers, then drain their tracked children before
removing stores. Retain storage when actual retirement cannot be established.

Account-group setup uses the shared test-local `cold_account_control_setup` to
finish cold capability observation before invoking the three-second signed-role
page helpers. Each caller retains its exact full peer identities, directional
operation-kind requirements and any stronger document-settlement predicate inside
one existing cold budget. Autonomous fixtures observe their existing background
producers. The inbound-only incoming-Wake fixture drives its existing two setup
directions inside that budget before observing readiness; a passive wait there
would have no producer to satisfy it. No extra warmup exchange is added.

Reference Text/Sticker, owner rename and private policy/dissolve scenarios use the
same ordering. In the simultaneous Text/Sticker and private-copy retry cases,
observe both existing startup Wake acknowledgements between the requester
and selected executor alongside both capabilities. Keep the held cold
case's delayed publisher.

For owner rename, cache the configured hosts' signed announcements and
publish the owner's role before starting the four independent hosts. Neither
sibling may have that signed row yet. Within cold setup, require the original
owner and the reference device to negotiate Rename in both directions. Observe
the startup Wake acknowledgements separately for each sibling and the owner
before either explicit pull. Both three-second proofs retain their signed
revision floors. Keep the original owner's single public effect, the private
receipt and the reference device's lack of public membership as separate checks.
Keep all sibling routes and advertise the external member only to the original
owner, with the reciprocal route. Observe the hosts' authenticated delivery
without injecting another sync request. Require the external member's one
signed rename to match the committed event ID within the same functional turn.

`cold_reference_send_preserves_the_host_proof_and_requires_its_wake_ack`
checks proof stability and rejects another peer's acknowledgement, a send
attempt, a receiver notification and a one-way acknowledgement. The live
hosts retain the original post-admission deadline and receive no extra
Wake or pull.

Reuse the configured listener's signed announcement when refreshing presence
in a partial Control comparison or introducing a fresh File requester. Finish
initial discovery writes before starting the hosts. The simultaneous File
case requires authenticated startup Wake acknowledgements in both directions
before the explicit signed-role pull spends another peer socket. Check both
File capabilities and retirement of the reverse page before admission.
Keep the existing cold deadlines and all deliberately gated publishers.

Before the first signed role pull in a same-source comparison, require every
sibling direction to finish its active Directory and Optional setup pages.
An immediate continuation still owns the pass. A deferred retry does not.
Keep this check inside the existing cold budget. No idle condition applies
to the held read, operation admission, private receipt or recovery.

In the selected executor pair-retirement control, publish each of the two
requester revisions once through the normal Wake loop. For each revision,
require B's committed receipt and the requester's validated acknowledgement
of the same revision, including when a batch covers the publication. Retire
the post-receipt setup work before requesting the natural read. The held
replacement must be a live paired child dispatched after B receives the
second Wake. Keep B intent absent throughout this control.
In the separate paid-pair test, hold only A's outgoing Wake publisher until
the initial corpus and active passes are ready. Verify B received A's first
Wake within cold setup. Apply the same acknowledgement rule for A's new tail
while B holds the original read. Keep the protected partial prefix, exact
resume and incoming requester handoff under their existing deadlines.

For late receive-key repair, keep both History workers and the source Wake
publisher live. The first message's exact import, the matching policy
revision's subsequent sweep commit and both peers' terminal Control and
Directory pages must fit the existing initial History window. Then require
real ciphertext delivery and a later signed key snapshot while the new
History header is held. Plaintext must remain absent until release.

In the held-History custody fixture, cache only the two siblings' proofs
before advertising the offline external member. Use independent reactors for
all three hosts. Start both siblings together, gating only the source's
outgoing Wake publisher until its first signed report for this event and
sibling exists and each peer has completed its first successful terminal
Control and Directory pages. These exchanges share the original 30-second
setup deadline. A probe can report absence or possession. Both observations
count as zero external holders. Require the exact same signed metadata on
both devices, an authenticated acknowledgement at or above the revision
observed when opening the gate, the outgoing copy and a committed History
sweep on the sibling. Rows can be visible before import finishes. Require
a matching custody digest and a successful terminal page of the same
Optional pass within the original cold deadline. Observe ordinary traffic
without driving extra pulls. Launch the external host only after the
authenticated History request reaches the hold. Keep its route unavailable to the sibling and
require real custody propagation within eight seconds, followed by History
and custody recovery within eight seconds of release. The legacy inventory
fixtures also persist discovery before launch. The target starts with neither
group and must show both in a single listing within eight seconds of startup,
including when all optional categories are disabled.

Keep role-bootstrap protocol tests and deliberate capability-refusal
cases focused on their original acceptance boundary rather than warming them.
First public-fanout fault arrival also belongs to the cold owner: canonical
publication-order tests still inspect the exact committed result and signed
metadata at the first connection while fanout is pending. Consecutive-control
tests retain both original eight-second commit/progress assertions, establishing
the real live held response between them before admitting the second operation.

Recovered-fanout fixtures observe the actual first local-turn completion before
its durable fanout page is installed by the parent. The exact recovered target
must still have its stale inventory and original journal revision, with no public
exchange started. Only then release that handoff and start the unchanged refresh,
retry and authenticated-receipt bounds. The owner-specific fixture runs the
production account-history producer and real authenticated member server;
unrelated recovery and delivery owners retain their full-runtime coverage.
Capture both success and panic before releasing gates, closing admission, joining
tasks and draining actual filesystem work. If retirement is unverified, retain the
private store instead of deleting files beneath an admitted blocking publisher.

`selected_source_cold_capability_setup_precedes_role_page_budget` holds the real
first authenticated Control responses beyond the role-page budget in a two-device
bootstrap fixture. It then requires reciprocal capabilities and the exact signed
source role through the same shared phase owner. The original held-operation
fixture retains its separate eight-second operation, receipt and recovery proofs.
Both fault controllers belong to their fixture task sets, with drop guards that
release held responses and cleanup that joins tasks and drains admitted writers.

Queued-source controls retain the independent eight-second private operation
receipt assertion. After that receipt and release of A, every signed prepared
row, the real public receipt and actual B comparison-pair retirement must converge
under the shared thirty-second functional watchdog. The two live scenarios cover
new terminal reuse of a completed background prefix and dispatch while unrelated
local maintenance remains held. Their corpus uses a real signed higher-key
operation projection and two newly published legacy rows. The normal provider's
operation-before-legacy boundary supplies the actual partial page; the new result
must sort strictly behind its retained checkpoint. Preserve exact A/B checkpoint
replay, signature, executor and child-lifetime assertions.

The independent real-Noise controls
`known_role_patch_preserves_64_row_pages_and_repairs_roles_changed_between_pages`
and `terminal_operation_page_commits_before_a_held_legacy_header_then_replays_all_rows`
retain full-page sizing, capability validation and complete replay coverage.
Padding a scheduler scenario with a full durable page is not a prerequisite for
its ordering assertion. Observe the natural A request live before publication;
that publication may legitimately cancel it before the publisher returns. Require
the exact protected resumed request to be live at operation admission instead of
blocking cancellation to preserve an artificial setup interleaving. Keep every
post-receipt recovery predicate. Paused-time recovery controls require all those
predicates and reject missing pair retirement at the existing functional cutoff.

Capture account document health before closing runtime admission or stopping
peers. The test-local `capture_account_sync_before_cleanup` owns that observation
boundary while still awaiting all caller-owned cleanup before the assertion.
Never clear errors or wait for them to disappear. Validate the captured statuses
with the unchanged no-document-error predicate; diagnostics follow the
[sensitive diagnostic rules](development/conventions.md#sensitive-diagnostics).
`account_fixture_health_snapshot_precedes_real_peer_shutdown` runs one pulling
account worker against a real inbound peer. Hold the authenticated Draft response
and require the client's matching SessionReady before the snapshot. Closing the
peer must interrupt that same client task and publish a document error. Keep the
original snapshot clean and join both sides before reporting the result.

Modern self-control fixtures track Directory and Control completions in both
directions. Clear the observations before a real topology withdrawal. Admission
requires the requester's settled Control input, both exact protocol routes,
the role, capabilities and retained membership. Release the pair's existing
Wake publishers at that point and recheck those conditions after both senders
receive their own acknowledgements. Directory and reverse Control completion
remain diagnostic. Keep the listeners and ordinary pulls running throughout.

Same-source partial-page fixtures prepare their immutable signed prefix before
arming the held request. Every participating node must hold the exact current
metadata and have consumed every prefix row through the normal verified operation
input owner; `operation_input_consumed_for_test` binds that evidence to each
current content hash. Require current directional operation capabilities and no
outstanding comparison pair as separate facts. Possessing rows alone cannot pay
comparison debt or certify their processing.

When a prepared independent executor B must overtake the requester's held A
comparison, A's private completion on the requester is only one prerequisite.
Before creating B's intent, observe B's exact current A request/result metadata,
its normal consumed-input hashes, and retirement of B's unrelated requester-side
comparison pair. Keep the requester's exact held A child live through B admission;
ordinary unpaired B work may continue. Preparation imports no B intent and issues
no extra RPC. The separate paid-boundary scenario deliberately retains its B pair
and keeps that workload unchanged.

The real-protocol preparation control finishes A and verifies B's current inputs
before arming an authenticated B comparison pair. Requester-side A completion
alone accepts while the exact live pair still makes executor readiness reject;
releasing it must permit actual retirement and readiness without creating B's
intent. This control proves comparison debt separately from the original scenario,
which retains B's eight-second admission-to-receipt assertion and public status
polling. Its one-second query nonces are intentional request-publication load.
Complete unrelated cold preparation before holding a task with a live protocol
deadline. Compose frame hooks with prior hooks, publish a captured child descriptor
before announcing readiness, and defer setup panics until gates are open and
admitted work has drained. Preserve the original failure and retain private
storage if actual retirement cannot be established.

Do not require full Control digest equality in every direction to establish this
local preparation. The canonical owner can already hold all prefix rows while a
replica is still empty; that valid comparison cannot make the whole views equal.
Later imports intentionally do not send a publisher Wake back to the owner, so a
redundant reverse completion may never occur. Use the current canonical and
processed-input evidence rather than simultaneous idle workers or historical
remote-scope observations. Add no bootstrap RPCs, synthetic completions or cache
marks. Only then add the controlled tail through the existing source owner.
A natural origin and an unprotected dispatch do not imply an unpaired task.
Preserve the complete corpus, exact live-request checks and checkpoint repayment
assertions when moving this preparation outside the operation budget.
If a real Wake retires that preparation request, a later eligible comparison may
advance the same signed tail key within the existing setup bound. Stop preparation
once a live hold is captured; never retry the measured operation. The fault
regression must prove cancellation, retirement and capture of a distinct live
request before admission.

Captured request descriptors bind the current child task, lifetime and nonce.
Retired callbacks cannot qualify a live hold; independent request-observer
lifecycle controls establish that boundary without an additional live queued
operation variant.

Except for the explicitly classified queued and ordinary self-control post-receipt
functional convergence phases above, once the original operation is admitted, or the external possession
proof starts, the existing eight-second progress assertions remain unchanged. The same applies
to held-traffic assertions, checkpoint repayment, archive recovery, the explicit
Wake five/eight-second deadlines, three-second role-page bootstrap and five-second
work drains. The owning Nextest per-test and complete mutation-suite
limits remain authoritative; stage bounds do not add together into a larger test
budget. Only waits with this specific pre-admission/controlled-hold purpose use
the cold helper; do not replace unrelated eight-second waits by matching their
numeric duration.

Projection-work regressions distinguish root membership-control reconstruction
from nested legacy parent-cut proof validation. Keep the original root-control
counts and observe nested work separately. Content-only additions, including
content after a real departure, must leave both counts unchanged; do not pin a
particular nested count or hide nested work from total-work assertions.

## Preview the relevant rules

Run `make -s verify-plan VALIDATION_ARGS=--brief` for an initial JSON reading
list. It deduplicates capability references, lists owners, blockers, selected
counts and pending browser/native work. Use the full plan for exact selectors,
invariants and escalation before execution. A brief cannot run checks.

For a mixed verification plan, the PR timing, first-failure and feedback
metadata tests run with the static phase before the heavy lease. They still
use the Node inventory guard. Test-only selection retains them and cheap
PR preparation never executes them. Compiler and platform fixtures remain
with their existing execution owners.

## Structured development feedback

Every affected execution writes a unique JSON report under
`target/validation/feedback/` and prints its path. A preview writes no evidence.
To select a stable destination for a consumer:

```bash
make verify-changed \
  VALIDATION_ARGS="--report target/validation/feedback/current.json"
```

Custom destinations must be JSON files under the worktree's ignored `target/` or
`tmp/`; they cannot overwrite source. Reports identify source/base, dirty state,
input fingerprint, selected capability references, phase obligations and observed
command outcomes. Both test-only and composed execution check the fingerprint
before and after work, including edits to a dirty worktree while queued.

Phase status distinguishes `not-run`, `running`, `passed`, `failed`,
`unavailable`, `invalidated` and `cancelled`. Planning blockers produce `blocked`;
an empty selection produces `no-checks`, never passing tests. `unavailable` means
an observed command/environment launch failure, including a missing tool below a
static stage wrapper. A nonzero executed check is `failed`; an interrupted run is
not evidence of a failed assertion. Missing browser/native evidence remains
`not-run` until separately attempted. An abrupt supervisor kill can leave a
`running` report; treat it as incomplete.

Passing test-case counts establish nonempty execution, not assertion-call counts
or assertion quality. Evaluate test quality separately; a named passing test can
still contain no useful assertion.

Command records describe process execution, not test assertions: successful Rust
inventory or wrapper commands alone cannot make a phase pass. Existing nonempty
inventory/assertion checks and unchanged-input checks must also succeed. Reused
phase evidence is explicit and includes its receipt, with no fabricated command
executions. Reports omit command output and environment values; use the phase
logs for failure details. They are development observations, not acceptance
certificates or a second receipt store.

`remaining` and `next` retain browser/native requirements, semantic escalation
review and candidate preparation. `candidateReady` is always `false`, including
when all selected local checks pass. Review those obligations and carry manual
browser/native additions into preparation; the report does not verify or import
external acceptance evidence.

When CI finds something local feedback missed, fix the owning cause:

| Cause                                      | Owning correction                                                                   |
| ------------------------------------------ | ----------------------------------------------------------------------------------- |
| Relevant test was omitted                  | Update the capability's consumer/selection contract and selector regressions        |
| Local and CI flags/features differ         | Align the existing task definition and toolchain inputs                             |
| Platform or real-environment behavior      | Add the affected boundary's platform/scenario requirement                           |
| Flaky timing, ports or resource contention | Fix isolation and the wait being proved; measure repeated results                   |
| Requirement was misunderstood              | Clarify the authoritative business rule and add an independent regression assertion |

Use `make validation-audit` with same-source broader evidence to track selection
misses. Keep complete candidate gates while gathering that evidence; do not add
a global mandatory check for every isolated incident or narrow gates from one
successful sample.

## Local evidence reuse and resource ownership

Local gates use `scripts/validation/stage.mjs` for diagnostics, frontend builds,
lint/typechecking, unit coverage, workspace tests, and browser runs. By default an identical
successful stage on a clean committed HEAD can be reused for up to 24 hours.
Receipts bind the revision, working directory, platform, tool versions, command
arguments, relevant environment and required output digests. Base-sensitive local
preflight also binds the resolved comparison ref. Changed or missing artifacts,
failed/interrupted stages, dirty sources, and changed inputs require execution.
`CI=1` and `MESH_VALIDATION_FRESH=1` always execute checks. Advisory and secret
scans continue to run directly rather than reusing time-sensitive scan verdicts.

`make test` and full health share the same workspace-test stage. Preflight and
health share frontend static/unit stages. With `--full-preflight`, the PR wrapper
invokes local preparation; its local work can reuse intact evidence, while both
required remote platforms always execute. An unavailable environment blocks that
optional full preparation. Fast publication runs cheap checks instead; required
hosted CI must pass before merge.
Deterministic frontend formatting/lint/type/build/unit stages may opt into
`--inputs frontend`. Their explicit closure includes tracked frontend sources,
configuration/tests, public help code/content, marketplace assets, workspace
version, validation scripts and root npm/Git configuration. Ignored frontend
`.env` files and `VITE_*` environment values also invalidate reuse. Identical
inputs can reuse a successful local stage across unrelated clean commits, with
the original source SHA retained as provenance. Required build/coverage artifacts
must still exist with matching digests. Dirty trees, source/input changes during
execution, tool/environment changes, failures, cancellation, TTL expiry and
`CI=1`/fresh requests prevent reuse. Browser, native, platform, security and Rust
stages retain revision-bound/fresh policies; this is trusted local acceleration,
not a claim of hermetic execution or transferable signed evidence.

No local receipt replaces a protected GitHub check. Local receipts are trusted
workspace acceleration, not signed attestations against a hostile local user.

Running-stage heartbeats exclude queue time, matching the structured execution
duration rather than counting resource waits as test runtime.

Heavy local stages share a resource lock across Git worktrees, preventing browser,
coverage and Rust compilation workloads from competing. Node unit tests default
to two workers. Cargo owns Rust test concurrency through `.cargo/config.toml`
(four threads); the supervisor does not inject a competing default into aggregate
stages or their Cargo children. Explicit `RUST_TEST_THREADS` values remain
authoritative for serial Windows/sanitizer checks and invalidate matching
evidence. Direct test-binary callers must supply their intended thread budget.
Each browser stage owns an available port and private results/report directory.
The full browser process has a two-hour ceiling; selected/portable processes have
30 minutes. `MESH_BROWSER_TIMEOUT_SECONDS` can set an explicit 1–7200 second
ceiling and participates in evidence identity. Individual scenario timeouts remain
unchanged.
Coverage cleanup and merging occur inside that stage's exclusive resource window.

Before browser coverage or remote execution, preflight compiles the workspace
library test executables once and checks selectors against libtest's actual test
names without executing tests. Invalid filters fail locally with the crate and
selector. Choose module filters present on the preparing platform for tests whose
individual names are platform-specific. Remote execution still rejects selectors
that run zero tests on either guest.

Per-stage logs, atomic success receipts and per-attempt JSON history (including
failures, cancellation and reuse) live under `target/validation/`. Cancellation
retains resource ownership through descendant-process cleanup. Nested POSIX
stage commands share the outer managed group and its single escalation owner;
nested leases are not released before group termination. Subsequent waiters
recover locks whose nested owner was terminated.
Before admitting detached POSIX work, persist that its leases require retirement
proof, then publish the actual owned process group. An interrupted publication
leaves unknown ownership and cannot be recovered from PID death alone. A known
group permits dead-owner recovery only after that group's work has stopped.
POSIX cleanup confirms that the managed group has no runnable descendants after
escalation; unreaped zombies do not count as running work. Dead nested owners
cannot release a lease while their group still runs. If process-state inspection
is unavailable or the Windows owner cannot provide verified retirement,
termination is unverified:
the cancelled attempt produces no successful receipt and its locks remain
quarantined. Inspect the attempt log and the lock's `owner.json`, establish that
all descendants have stopped, and remove only those quarantined lock directories
to recover. Automatic dead-owner recovery never clears quarantine. Windows locks
also retain `windowsRetirementRequired`; a dead owner PID cannot release them
without proof. Establish retirement from native evidence or an OS restart before
removing only the affected lock directories. Native job tests use a real native
leader: Node/libuv's own child-job cleanup can conceal an inherited-descendant
defect. Portable receipt-rejection tests prove the parent protocol, not Windows
kernel retirement or native UI acceptance. Declared-input receipt identities
include all three Windows adapter source files on Windows.
Tool versions and mutable configuration digests are rechecked after queueing,
before reuse and after execution; changes invalidate evidence rather than
publishing success under the earlier identity.
Tracked input and configuration inode/time metadata is sampled through
finalization to detect ordinary edits restored before the final content snapshot.
These are trusted local accelerators, not isolation from hostile editors or
unobserved transient creation/removal of ignored inputs; stop editing while
validating. Publication still requires committed
platform archives and fresh protected CI. Log-write failures take the same
descendant-cleanup path as cancellation. Reuse reports avoided historical
execution time; its legacy `savedExecutionMs` field is not a measured wall-clock
speedup.
Console output reports queue time, execution time, reuse, and running-stage
heartbeats. Platform preflight reports each platform's completion immediately and
prints progress while the other continues. Missing/corrupted evidence is a cache
miss; it is never a successful verification result.
On macOS, preparation holds a child-scoped `caffeinate -is` assertion through both
platform preflight and full health. It ends with preparation and changes no power
settings; browser timeouts must not be masked by a retry after idle sleep.

## CI ownership and browser sharding

For decisions about adding, reusing, splitting or retiring CI work, follow
[CI maintenance](ci-maintenance.md). This section owns the current execution
arrangement; the measurement section below owns timing commands and interpretation.

The standalone `scripts/check-health.sh` runs the full local gate when comprehensive
local verification is requested. Hosted workflows divide the responsibilities so that
independent checks run concurrently and heavy suites are not repeated by health.

| Owner | Full candidate work | Consumers |
| --- | --- | --- |
| `check-health.yml` | Ubuntu source policy, locked dependency metadata, formatting, audits, frontend static checks, help, diagnostic and Python tests | Direct Health checks and browser prerequisites |
| `ci.yml` | Linux builds, static checks, default and ignored tests, Windows archive and partitions, selected native macOS work | Workspace collectors, coverage, trusted main source checks |
| `e2e-ui.yml` and `ui-shards.yml` | Ubuntu unit coverage, full Chromium, optional packs, WebKit and Firefox, extended scenarios on schedule or request | Portable evidence, Linux coverage and UI acceptance |
| `e2e-backend.yml` | Process rigs and native fixtures on their [assigned runners](development/pr-merge-flow.md#post-merge-test-results) | Backend and native checks |
| Independent security workflows | Gitleaks, dependency review, CodeQL, mutation runner contracts and sanitizer partitions | Direct checks and app-bound results under [branch protection](quality-gates.md) |

Health is called by the UI workflow for every PR base and merge candidate, with
its own weekly/manual entry points. Only proven inert documentation PRs use the
[documentation scope](ci-maintenance.md#documentation-only-pr-scope); full-scope
candidates retain every platform diagnostic and product obligation. Direct source and platform checks are required
individually; no new VM is allocated merely to copy their aggregate result. The
replacement policy and source-release consumers share
`scripts/ci/required-checks.mjs`, with separate premerge and release check selections; migrate administrator branch protection only
after current-source replacement checks pass, as described in
[quality gates](quality-gates.md). CI retains its weekly Rust run; UI runs full
browser matrices daily. Dispatch CI and UI when complete hosted verification is
needed. A manual Health dispatch runs its portable/static responsibilities.
The protected `Full Linux UI regression` name remains the coverage merge job,
which rejects failed, skipped or incomplete dependencies.

Each CodeQL matrix job validates the local SARIF directory returned by its actual
analysis action after uploading results. Upload success alone does not certify
zero unresolved findings. Reject unknown or changed findings at every severity,
analysis errors, and missing or malformed reports. For execution errors, use
the diagnostic IDs and relative source locations from the local gate. The
uploaded report can omit invocation data. Identical extraction warning counts
alone cannot identify the failing diagnostic. The finite
`.github/codeql/reviewed-findings.json` inventory binds previously reviewed false
positives to their exact rule, path, primary-line fingerprint and normalized
data-flow evidence, including the actual checked-out source spans, with the
existing alert review and rationale. Moving an
unchanged finding to another line does not change its identity; changing its
rule, sink fingerprint or modeled flow does. New findings cannot enter the
inventory automatically: review their actual source and flow before changing
this policy through a PR. An existing alert may retain multiple independently
reviewed exact witnesses. A known sink or one reviewed witness never qualifies
another modeled flow; compare the complete source catalog, selected paths and
source bytes before recording an additional binding. Remove obsolete entries when their false-positive
model is fixed. No new alert dismissals or query exclusions are introduced.
Disable diff-informed queries so PR and main use the same full analysis and
reviewed-finding gate. Keep Rust, JavaScript/TypeScript and Actions analysis,
uploads and reviewed query configuration. This enforces the release owner's
zero-open-alert policy before merge without extra API permissions. Hosted full
analysis and zero unresolved main alerts remain required; raw SARIF may still
contain individually reviewed false positives.

Portable validation reuses Health's existing Node, Python and frontend dependency
setup. Native CI no longer waits for frontend unit tests, help audits or diagnostic
regressions before starting Clippy and workspace builds. UI E2E owns the
complete Vitest run and Linux coverage line map. Keep coverage thresholds,
upload failures and platform-specific Rust evidence enforced. Health's
portable job has a 25-minute execution budget.
Health diagnostics run through the canonical stage owner with an absolute budget
captured before setup, leaving time for joined cleanup and always-uploaded logs,
structured results and active Node test lifecycle evidence. A timeout still fails.
Compare hosted queue, execution and all-required-check completion after deployment.

Two WebKit partitions feed the protected `WebKit portable evidence` check.
The evidence owner validates source, run, attempt and scenario inventory.
Full Chromium uses five Linux partitions by default, with one worker and
zero retries per runner. Missing or mismatched partitions fail verification.
The full Chromium command reuses the validation process owner through
`scripts/ci/ui-runner.mjs`. Its absolute deadline includes setup since budget
initialization and reserves cleanup/upload time inside the existing job budget.
Streamed logs, owner status and append-only case progress survive interruption;
partial evidence cannot satisfy the existing strict acceptance collectors. This keeps the existing per-machine rendering budget while
running all scenarios. Portable/native scenarios and snapshot assertions remain
in place. Sharding trades more concurrent runner slots and setup work for shorter
elapsed time; account concurrency limits can reduce the gain.

Disposable GitHub-hosted Ubuntu CI, mutation, browser, native UI and release runners
prepare their APT sources before dependency installation.
`scripts/ci/ubuntu-apt-source.mjs` maps exact HTTP/HTTPS Ubuntu Azure, archive and
security `/ubuntu` origins to `https://mirrors.ocf.berkeley.edu/ubuntu`, and maps
the exact Ubuntu ports origin to that mirror's separate `/ubuntu-ports` archive.
Berkeley's normal and ports mirrors are listed in Ubuntu's
[official mirror inventory](https://launchpad.net/ubuntu/+archivemirrors).
The mapping includes URI entries in the referenced `/etc/apt/apt-mirrors.txt`
runner mirror list. It preserves suites (including security), components,
architecture filters, signing keys, other origins and mirror priorities. The
helper rejects other host environments, unsupported known-origin URIs, unrecognized
mirror-list references and symlinks. It validates all candidate files before
writing and preserves file ownership and permissions. The independent mirror DNS
avoids the affected Ubuntu hostname namespace; browser workers, retries,
test inventories and deadlines are unchanged.
Native CI producers/consumers, mutation jobs, release builds, both release
verification jobs and Health's native installer inspection reuse this preparation
before APT and run
`apt-get update --error-on=any`. A failed repository refresh must stop
before package installation instead of silently using old indexes and retrying
each dependency against an unavailable source. The release workflow regression
executes the actual shell blocks with controlled preparation/index failures and
proves installation is not admitted. Ubuntu 22.04 ARM ports retain their signed,
architecture-specific repository path. Mirror availability, replication freshness
and actual signed dependency installation still require successful hosted
execution; local HTTP success or fixture checks cannot establish that acceptance.

The Windows workspace producer runs `scripts/ci/windows-native-deps.mjs` before
Cargo. It probes installed Perl executables for native `MSWin32` execution and
the `IPC::Cmd` / `Locale::Maketext::Simple` modules, then pins the validated
absolute path through `OPENSSL_SRC_PERL` and `PERL`. This avoids Git Bash's partial
MSYS Perl during vendored OpenSSL configuration without changing vendoring,
compiler settings or test gates. Missing or incomplete native installations
fail the dependency step. Portable probe fixtures do not replace the hosted
Windows build. The unchanged actual native-interpreter acceptance case runs in
the producer's serial contract cohort after bootstrap, using its validated
absolute path and original ten-second probe watchdog. The parallel portable
diagnostic suite owns the injected selector/error cases and enforces this native
wiring. It does not launch another native-environment qualification alongside
unrelated process fixtures. A prior launch timeout in that portable suite did
not establish a missing interpreter or module.

Windows full-regression runners expand the IPv4 TCP client port pool to
10000–65534 before browser execution. Repeated fresh contexts load Vite's module
graph over loopback; the default 16K pool can exhaust while closed connections
remain in `TIME_WAIT`, producing `ERR_NO_BUFFER_SPACE` or a blank login page.
The pool excludes Vite's port 5173. Failed Windows jobs print the configured
range and socket-state counts; retain those diagnostics when investigating
resource failures rather than increasing assertion timeouts or enabling retries.

Each Linux shard uploads raw browser coverage plus its source SHA and shard
identity. A single same-workflow Linux unit-coverage producer supplies the line map to
the full and optional-pack consumers. Consumers check source SHA, workflow/run/attempt,
platform/architecture, Node major and LCOV digest before restoring it. The
coverage job requires that producer and all four distinct current-source shards before collecting their parts and producing
one browser LCOV upload. It prefixes filenames so reports from different runners
cannot overwrite each other and clears old output only after validating every
input. Unit coverage artifacts are attempt-bound: use **Re-run all jobs** for this
workflow when retrying a failed attempt, so producer and shards belong to the
same attempt. Health's existing Linux job produces this artifact; no additional
unit-test runner is allocated. Include artifact transfer and consumer validation
costs when measuring the benefit of reuse.
The final UI gate requires successful browser, coverage, optional-pack and
portable jobs and Firefox core (or the complete extended Firefox inventory when selected).
HTML report rendering runs independently
and is not a merge acceptance dependency; each test shard still requires its raw
blob/trace evidence upload to succeed. Blob reports and failure
traces are retained per OS/shard/attempt, and an HTML report is merged per OS even
when browser execution fails.

Portable/report artifact orchestration belongs to
`scripts/evals/chromium-evidence.mjs`; workflows invoke its collectors rather than
reimplementing platform counts and result policy. The optional-pack job retains
built-asset absence and ES2021 syntax validation. Its two browser scenarios and
coverage execute once in the full Linux matrix, with actual inventory proof.
Adding cases to a portable-included spec changes the strict scenario inventory
even when a targeted Playwright run passes. Update `requiredBrowserPaths` and its
diagnostic assertions together, then run the existing `portable-browser-reporting`
Node selectors against real Playwright discovery before publication.

Successful shard uploads contain the raw Playwright blob (including its
attachments) and structured JSON results, without a second copy of
`test-results/`. Failed or interrupted UI execution additionally retains raw
attachments under `ui-failure-attachments-*`, so incomplete blobs do not discard
available diagnostics. Portable evidence extraction and its verified collector
remain separate consumers. The actual Playwright round-trip in
`scripts/diagnostics/playwright-artifacts.test.mjs` removes raw output before
rebuilding JSON/HTML and verifies passed and failed case attachments byte for byte.

The Rust build cache maps the workspace root to `target/`, matching
`cargo metadata --no-deps --format-version 1`. The CI cache has its own build
configuration key; native release, mutation and sanitizer caches stay separate.
Cached build output never replaces executing checks on the current revision.
Verification jobs restore caches on all selected events, while only `main` writes
Rust caches. This avoids accumulating PR-private compiled copies that other PRs
cannot reuse. A PR changing dependencies may rebuild them until its lockfile lands
on main; normal main checks refresh the shared baseline. Existing caches are not
deleted by this policy. See [GitHub cache scope](https://docs.github.com/en/actions/reference/workflows-and-actions/dependency-caching#restrictions-for-accessing-a-cache).

The protected `mutants` check verifies the pinned runner on PRs and merge groups
using real tiny-crate caught, survivor, baseline-failure, hanging and empty-selection
scenarios. Broad workspace mutation sampling runs daily and on manual dispatch.
Ordinary main pushes have no mutation workflow.
The gate requires runner-contract success on every event. It requires complete
successful deep shards on daily/manual runs and an explicitly skipped deep job
on other events; unexpected missing, cancelled or failed work never passes.
Daily failures remain visible in Actions and require owner triage before the next
scheduled run. Dispatch Mutation Testing after a critical invariant change when
immediate deep evidence is needed. This policy keeps all ordinary platform,
security, unit, integration and coverage acceptance gates in place.

Mutation planning lists the exact rotating/diff selection before installing
native libraries, restoring compiled caches or building the frontend. Discovery
errors fail the run. An actual empty selection skips baseline and worker execution
costs and remains explicitly empty; it does not certify tests passed. The planner
preserves the original rotating sample's exact union, rejects duplicate or
inconsistent selections, and bounds each worker's selected count from the owned
compile, suite and job budgets. Budget complete surviving mutants as well as
caught ones; do not assume every mutation fails early.

Nonempty daily/manual runs execute one complete unmodified workspace baseline.
The [mutation runner](../scripts/release/run-mutants.mjs) owns finite compilation,
complete inventory discovery and test execution. The
[mutation evidence owner](../scripts/release/mutation-evidence.mjs) validates its
receipt and each worker's unchanged tool report. Workers may skip their inline
baseline only after verifying the immutable baseline artifact against trusted
current-run producer outputs, source, tools, configuration and inventory. A
failed-only rerun may reuse the successful producer's original attested attempt
within that same run. Missing, stale, partial or incompatible evidence fails before
mutation execution; do not synthesize a `Baseline` report record. Shared baseline
and worker execution is Linux-only and uses the existing command owner with the
scoped kernel subreaper. It retains actual work through tool-specific shutdown,
then verifies kernel-owned descendants are reaped before acknowledging cleanup.
Run `node --test scripts/release/mutation-process-owner.test.mjs` with the pinned
tools on Linux for direct Nextest, nested mutation and active-build cancellation
controls. Non-Linux skips are not native qualification.

Every mutation retains complete workspace consumers and four isolated test
processes. Per-case hang detection, the complete-suite deadline and owned compile
bounds are independent and remain in their executable owners. The workflow
reserves separate setup, cleanup and publication time and limits concurrent
workers. Inspect all planned reports; failed, cancelled, interrupted or incomplete
work never becomes a successful sweep. The separate ordinary workspace CI gate
remains required. Pinned-tool smoke fixtures exercise actual selection, external
baseline failure/rejection, caught/surviving/hanging mutations and report format.
A tiny tool-contract pass does not establish that the complete product inventory
fits its execution budget; remeasure that full baseline after material growth.

The mutation runner explicitly sets `CARGO_INCREMENTAL=1` for both tool child
processes because rust-cache exports `0` through the job environment. The real-tool
smoke regression starts from that disabled parent environment and checks actual
Rust incremental query-cache output. The existing fifteen-second UDP gateway
proof-withdrawal fixture has higher scheduling priority only in the mutation
profile, so its three refreshes can overlap other tests. The in-memory stalled
policy-write fixture completes its original Noise handshake before pausing Tokio
time, proves the real send owns the guard, and checks it remains pending at
9.999 seconds, then the unchanged ten-second production timer must complete before
the original twelve-second outer bound and release that guard. Paused time
auto-drives the awaited timer, including Tokio's millisecond tick rounding. No real
UDP clock is accelerated. Test inventory and four
isolated processes remain unchanged; the owning Nextest profile and mutation
runner define the independent per-case and complete-suite limits.
Scheduling estimates are not completed-run evidence; validate the full unchanged
workspace inventory on the current candidate before claiming a timing improvement.

The real Cargo retention fixture compiles its disarmed build script before
starting the lock probe. An explicit `rerun-if-env-changed` input then arms that
compiled script inside a new Cargo process, preserving actual Cargo/cleanup lock
interoperability in both directions. Cold compilation has a separate five-minute
setup bound; probe readiness and reverse lock contention each use a fifteen-second
bound. No cleanup assertion is skipped when Windows linking is slow.

Loopback UDP reply fixtures connect their receiving socket to their own listener
so concurrent discovery traffic cannot masquerade as a reply. Tests must still
reject extra replies from that listener after a refresh.

Nickname publication fixtures seed the existing signed account profile alongside
the account key before starting a sibling, then install reciprocal device certificates. A key-only clone creates a new local
profile and can race the intended edit with a newer host-name card. Assert this
starting state explicitly; nickname updates retain their existing deadlines and
preservation checks. Successful outbound profile reconciliation must project any
newer sibling events it pulls before marking publication complete. The loopback
regression `publishing_profile_projects_newer_sibling_profile_pulled_in_same_round`
verifies durable event import and immediate signed profile/avatar projection
without a reverse connection or background runtime masking the result.

Registered desktop IPC fixtures wait for their signed peer to appear and repeat
its UDP announcement within the existing setup deadline. A successful UDP send is
not receipt evidence; a lost first datagram must not fail an unrelated privacy or
session test before its assertions run. The dropped-first-announcement regression
in `owner_commands::tests` exercises this setup path. Shared-fixture changes keep
the existing `desktop-session` selector over all owner-command tests and require
their consumers to run; they do not change production discovery guarantees.

To assess performance after deployment, compare at least several unchanged-scope
runs with warm caches and a cold-cache run. Record time from PR update to all
required checks passing, queue delay, slowest browser shard, native build/test
steps, total runner minutes, and first-attempt failures. The pre-change October 17
sample had 27–38 minute health jobs and a 31.5 minute full Linux UI job. These are
baseline observations, not promised speedups; hosted runs must establish the new
latency and reliability.

### Windows workspace archives and slow fixtures

Ordinary workspace and backend CI use Cargo's `line-tables-only` debug information
for the built-in dev/test profiles. This retains application stack file/line
locations while avoiding type/variable debug data. Local development defaults,
optimization, assertions, overflow checks, production KDFs, and the independently
owned sanitizer, mutation and release profiles remain unchanged. The actual-tool
`scripts/ci/rust-profile.test.mjs` compares source-line coverage against full debug
information and checks panic diagnostics, debug assertions and overflow handling;
its no-debug negative control distinguishes stack locations from panic headers.
See [Cargo debug profiles](https://doc.rust-lang.org/cargo/reference/profiles.html#debug).

The real coverage, debug-profile and Windows archive compiler contracts execute
serially within each native job (`node --test --test-concurrency=1`). They share
the job's Cargo package cache and compiler resources. Separate temporary source
and target directories do not isolate that cache lock. Preserve every contract
and its existing command/test watchdog; remove competing compiler work rather
than extending deadlines when a contract waits for a sibling fixture's lock.
Portable diagnostics and independent CI jobs retain their existing scheduling.

Hosted Ubuntu runs the complete default and ignored workspace suites.
Follow the [native selection and inventory rules](ci-maintenance.md#native-workspace-selection)
for ordinary hosted macOS and Windows execution. Verify the inline Mac runner
with `node --test scripts/ci/macos-remaining-cli.test.mjs` on Darwin. Linux
and Windows instrument all selected cases. macOS instruments the Host and
runs the remaining selected cases normally. Never count scoped reports as
full coverage on main.

Standalone full Linux and macOS coverage commands use pinned Nextest with
four concurrent case processes and no retries. Finish the Host partition
before starting the remaining workspace. Both must pass before reporting,
including through the timing-log pipeline. An explicit hosted timing dispatch
retains the complete archive and all native partitions.
Both use the same repository default process-hang profile. Ordinary cases have
a fifteen-minute termination limit, sized above measured multi-minute Windows
stress cases; the registered metadata IPC and reconnect cases retain their
stricter sixty-second and five-minute limits. A slow report alone does not bound
a hung process. The real-tool parked-case control derives its policy from the
repository default, accelerates only the period in its isolated fixture, and
requires termination plus continued collection of a later test. Unit, binary, integration and
test-enabled example targets retain their default selection and ignored policy;
doctests remain separate. Linux's successful partitions accumulate into one
report; macOS reports Host only after both complete partitions pass.
The real-tool `scripts/ci/native-host-coverage.test.mjs` requires actual complete
default-target execution, accumulated Linux coverage, clean macOS Host coverage
and a real uninstrumented Core execution marker. Both actual workflow blocks
must reject single and simultaneous configured partition failures and report
destination failures in both timing modes. The fixture retains empty-selection
rejection and genuine
parked-process termination while collection continues. Its short controlled
watchdog exists only in the isolated fixture; production case budgets remain
unchanged. Source-shape checks do not replace this hosted pinned-tool evidence.

Linux workspace CI preserves native process-exit crashes separately from test
assertions. A body that prints a passing result but exits by signal still fails.
The diagnostic owner uses a dedicated two-GiB loop filesystem and a per-process
256-MiB core limit, records the checked-out source, tools and executable digest,
and collects bounded GDB traces with automatic loading and argument printing
disabled. An actual C exit-handler crash verifies core delivery and symbolization
on the same Linux VM before product execution. Recovery state publishes atomically
before global mutation; controlled incomplete
and rejected writes preserve the prior restoration receipt. Collection always
restores the prior kernel pattern and retires its storage; raw cores do not enter
artifacts.
Portable path and output-limit controls do not establish Linux kernel behavior.
Missing, mismatched, truncated or timed-out crash evidence remains explicit and
cannot certify the failing test. No-crash collection is normal. This diagnostic
does not retry failed product tests or change their acceptance criteria.

The Windows producer runs structural checks, frontend compilation, Clippy,
an ordinary workspace build and separate doctests. It builds the instrumented
workspace test binaries once with pinned cargo-nextest 0.9.150 and
cargo-llvm-cov 0.9.1, then publishes one immutable archive. Four fresh consumers
extract that archive and run independent hash partitions. Each consumer runs
one test at a time without retries; network/disk fixtures do not compete with
another test on that machine. Actual CI consumers set `MESH_WINDOWS_FAIL_FAST=0`
and collect every selected terminal result after a failure; independent matrix
shards also continue. Failed, timed-out and incomplete cases still reject the
whole consumer, while one completed cohort exposes its complete failure frontier.
A successful consumer must still execute every selected case exactly once and
pass complete execution/coverage validation. Early failed or incomplete runs
retain diagnostic evidence and never receive an acceptance receipt. Each
consumer has a ninety-minute aggregate budget
for its serial partition and evidence export; the producer retains sixty minutes.
These job budgets do not extend case deadlines or omit slow tests. Nextest uses a
fresh process per test, so tests
must not depend on another test's process-local state.
CI installer pins and the repository minimum follow the archive tool owner.
That minimum includes the
[portable-recording parser security fix](https://github.com/nextest-rs/nextest/security/advisories/GHSA-vc25-qg58-w57c).
The registered channel-metadata IPC regression has a sixty-second isolated
watchdog and command/lifecycle phase diagnostics. A stuck command fails that
case instead of consuming the complete serial shard; it does not produce a
successful or complete execution receipt. Longer existing core fixtures retain
their own budgets. The incoming-DM reconnect regression has a separate five-minute
process watchdog and static lifecycle phases after a prior case remained unfinished
for fifty minutes; its observed successful Windows duration was 32.47 seconds.
This supervision does not extend its internal observation deadlines.
The producer retains the former Windows workspace cache namespace through an
explicit shared key. Only the cache step normalizes the inherited color/thread
environment to its previous key inputs; actual tests keep serial execution and
plain diagnostic output. Pull requests restore caches; only main publishes them.

Windows uses finer independent serial execution units instead of extending a job
watchdog when a large progressing partition exceeds hosted capacity. The producer
still compiles once and every runnable case executes once; eight consumers add
archive transfers/setup but preserve full instrumentation, per-case/job limits and
zero retries. Acceptance uses the actual native jobs directly, without another
aggregation layer. The existing required-check owner migrates retired four-part
names only after every replacement has successful current-head app-bound evidence;
strictness, unrelated checks and the shared release-source policy remain intact.
Hosted execution cost and runner variation still need measurement.

The owning `scripts/ci/windows-coverage.mjs` helper validates every default Cargo test target, the full inventory,
default ignored markers and the exact disjoint union of all eight runnable partitions.
Producer and consumers must match source/run/attempt, compiler, Cargo, dev/test
profile environment, feature
resolution, lock/config/helper hashes, platform and the original absolute checkout
root. The archive digest is verified before extraction. Fixed paths preserve
compiled `CARGO_BIN_EXE` and manifest references. Source is checked out at the
workflow SHA even if main advances during execution. Unqualified build-directory
layouts fail explicitly; see the helper's upstream compatibility reference.

Consumers have no dependency cache, frontend rebuild or test compilation. Reused
official binary/Cargo metadata and offline reporting must work from a fresh Cargo
home. Execution receipts verify each selected test starts and passes exactly
once; missing, duplicate, failed or skipped selected cases fail the check.
Each consumer validates and uploads its partial LCOV plus source/inventory/digest
receipts. All eight native consumer checks and the producer are directly required; a skipped
consumer after a failed build cannot certify acceptance. Diagnostic timing keeps
machine-readable events separate from successful-test phase output.

Consumers persist expected inventory before extraction, validated selected
inventory before execution, and timestamped child phases plus streamed output
during listing, execution and reporting. Cancellation preserves this partial
diagnostic evidence and terminates the owned child tree. Only successful complete
execution and coverage validation produce an acceptance receipt; partial output
never certifies a shard. Each output stream remains bounded to 128 MiB.

The producer executes a tiny real archive/consumer CLI regression before expensive
workspace compilation or accepting the full archive. Its local Git fixture, all eight partitions, runtime and compiled
helper paths, default ignored case, clean source, offline LCOV and captured timing
exercise the same helper. Run its tests with the pinned nextest/coverage tools and
LLVM tools matching rustc; portable Health does not install those tools.

The CLI profile-compaction loopback must close runtime admission, abort and join
its accept owner, clear sessions and drain actual admitted work before exclusive
profile close/reopen. Parent cancellation does not stop a running blocking writer.
Hold the real accept-loop expiry writer through parent join: its drain must remain
Pending until that same writer is released, then exclusive close and exact
persisted message/profile assertions must succeed. Release the hold and perform
this cleanup on every body failure; preserve the original panic and retain the
fixture directory if retirement cannot be verified. Existing delivery and
compaction deadlines remain unchanged.

AddressSanitizer and LeakSanitizer retain the complete default core-library
inventory and instrumented standard library in one source-pinned Nextest archive.
Its Linux consumers execute the serial partitions owned by `scripts/ci/asan.mjs`,
one test at a time with no retries. Its non-instrumented archive protocol fixture
runs once in the sanitizer producer before expensive compilation, rather than
again in both ordinary native jobs. It remains available for focused local checks.
The producer seals the full default inventory
and source/compiler/config/platform identity. Trusted job outputs bind both the
archive and manifest digests; consumers verify those bytes before extraction and
compare the actual inventory before execution, without rebuilding the core.
Extract disposable runtimes beside, rather than inside, uploaded evidence; the
collector needs execution proofs, inventories and smoke logs, not repeated binaries. The exact
nightly cohort comes from the installed release manifest and matching compiler
and Cargo fingerprints. An explicit Nextest sanitizer config preserves the
original case budgets without inheriting unrelated Host/Windows watchdogs.
Every shard first proves a real clean execution and an actual intentional
use-after-free diagnosis using the same sanitizer settings and target.

The existing `ASan + LeakSanitizer (core)` required check is the substantive
full-union validator. It requires the producer and every partition to succeed, exact
source/run/attempt/shard artifact names, matching compiler/config identities,
identical full inventories, and a disjoint exhaustive selected union. It
revalidates each successful execution and the raw clean/error smoke channels;
missing, altered, stale, failed or partial evidence cannot certify acceptance.
Default ignored cases retain their original policy. A failed shard continues its remaining selected cases with zero retries while
independent shards also continue; every failure still rejects the entire shard
and prevents its acceptance receipt. A real first-case failure followed by
all later selected cases proves complete collection without success laundering.
Build-cache publication
remains main-only.

`scripts/ci/asan-cli.test.mjs` uses the pinned Nextest with an already installed
Rust compiler to prove actual archive production, extraction, listing, partition,
execution and receipt behavior. It removes producer build outputs and verifies
all consumers execute without rebuilding, including the explicit target-triple
layout. Changed source/inventory, missing digests, corrupt archive/manifest bytes
and a producer identity change reject before acceptance.
Synthetic diagnostic records in that fixture do not prove sanitizer
instrumentation. The real Linux clean/error controls and complete source-bound
core execution remain required hosted evidence.

Linux CI produces both strict backend scenario evidence and instrumented
coverage in the same execution, including the separate ignored bridge and
large-folder acceptance. macOS and Windows keep their real backend executions.
Accumulation uses `--no-report` between executions; combining it with `--no-clean`
is invalid. The real CLI regression first writes a normal unit report, executes
ignored scenarios and the workflow's exact filtered large-folder integration command,
then verifies the final report retains distinct coverage from all three executions.
Its second prefix-matching integration case must remain unexecuted. Positional test-name filtering
uses the explicit `cargo llvm-cov test` subcommand. Production builds,
native desktop acceptance and sanitizer checks remain distinct.
All three large-folder gates validate the exact successful scenario and Cargo
summary from saved stdout and stderr, preserving the Cargo failure through `tee`.
A renamed filter that selects zero tests cannot silently pass. The dedicated
`--test large_directory_enqueue` target uses `--locked` and exact ignored-case
selection, avoiding compilation of the entire inline library test harness for
this separate acceptance step. Its real 110 MiB fixture decrypts the exact returned
event from the persisted log after dropping the Node writer and requires a V4
manifest with matching file identity, directory metadata and more than 2,000
chunks. It proves enqueue and staging; recipient transfer retains separate backend
coverage. The small compact-manifest policy case remains in the ordinary unit suite,
while the disk fixture stays an explicit escalation in the owning validation contract.

Measure fixture preparation, protocol phases and teardown before changing a
network deadline. HTTP expiry regressions establish real TCP admission and observe
shutdown readiness before advancing Tokio's unchanged 30-second production clock.
They retain structured timeout responses and connection/handler slot release.
Search limit regressions
prepare most events through the real signing/persistence/indexing owner and keep
registered send/search wiring. Delivery timing spans distinguish card preparation
from restart fairness and transfer completion. These changes must retain timeout,
resource-release, identity and immutable-byte assertions.

Inbound-only Control fixtures explicitly drive their already-required real
exchange under the existing cold setup watchdog before the warm signed-role
proof. Readiness requires the same full authenticated source's access and
operation capabilities; an already-proven source adds no RPC. Keep the same
cursor and precise interruption/backpressure classification during preparation.
The warm role proof and admitted operation retain their original deadlines.
A held real SessionReady response plus virtual-clock stimulus distinguishes cold
preparation from the warm role clock; stage traces retain only bounded body-free
negotiation, Ready and completion diagnostics.

Control scheduling fixtures bind each authenticated request nonce to its exact
client task, immutable dispatch attributes and a non-owning lifetime witness.
Live hold gates reject completed or cancelled tasks; the latest peer-level trace
is diagnostic history, not evidence that a particular request is still active.
Check the intended held task again inside the operation-admission callback, then
retain the scenario's permitted preemption, continuation and receipt assertions.
Natural origin, protection and wake hints remain independent attributes.
Bounded observation ledgers retire inactive history before live task evidence.
If every retained entry still belongs to a live task, new evidence is refused;
capacity pressure cannot certify retirement or authorize a synthetic hold.
The local-maintenance isolation fixture holds the requester at an existing
publication boundary outside shared journal, document, member and log guards before genuine operation admission. It requires
the exact demand's child request preparation while that boundary is held, then
retains the original authenticated receipt, signature and checkpoint assertions.
This proves scheduler independence from unrelated local work; it does not identify
the cause of a historical hosted timeout. The same absolute receipt deadline
bounds the witness, and drop-safe release and actual runtime drain precede any
failure assertion. Attachment handoff and fanout-cursor tests separately cover
capacity changes, durable skipped work and concurrent retry-floor rewinds.
The operation-head overlap fixture coordinates actual runtime publishers around
an older captured projection, commits the original signed request through the
source owner without publishing, and requires the final signed head to retain
that current terminal. Publication contention is an observed unit-lock
`WouldBlock`, not a claim of FIFO queueing. A guard-disabled control must expose
the higher-revision stale head; publication-unit poison tests keep underlying
journal and document owners unpoisoned.
Lifetime observation is scoped to synchronous test hooks and expires on return,
abort or panic without calling fixture code during destruction. Dedicated request-observer lifecycle controls reject retired descriptors before a
current hold qualifies.

### Protocol fixture response epochs

Wire-scope fixtures that require exact digest equality own a stable provider
epoch and validate the received signed headers and payloads through the canonical
store. A later source publication belongs to another epoch; comparing its live
digest with an earlier completion is not response-integrity evidence. The v5
access-only scope fixtures use an inbound-only authenticated provider and retain
positive-role and operation-exclusion checks. Separate live-provider tests retain
mid-page mutation, retry and re-comparison coverage. Controlled operation-prefix
and known-role page fixtures likewise own their explicit between-page publication
epochs; their final exact metadata comparison cannot race an autonomous publisher.
Keep the real authenticated provider, 64-row pages, changed-role repair and full
metadata equality assertions. Provider teardown closes
admission, aborts its owned connections and drains actual work under one watchdog.
Preparation of the queued-source fixture uses an instance-scoped test-only
client gate after the genuine authenticated acknowledgement and before read
clocks begin. The exact request nonce receives an explicit server hold or pass
decision; cancellation and dropped decisions release pending preparation. The
gate opens permanently before operation admission. A real protocol control
advances the test clock beyond the unchanged read budget to distinguish an
ordinary timed-out read from a preparation hold followed by a fresh read.
The production read deadlines and eight-second operation receipt bound remain
unchanged.

## Continue independent work during PR checks

Use the host's PR subscription for each authorized open PR. Register it after
pushing, bind the notification to the submitted full SHA and remove it on
closure or handoff. Keep the subscription in the host, outside the application.
An event wakes the coordinator. At a handoff or after a missed event, reconcile
once with the same read-only command using an authenticated GitHub CLI:

```bash
node scripts/ci/timing-report.mjs OWNER/REPO HEAD_SHA --pr NUMBER
```

For multiple tasks, the same event handler can call
`node scripts/ci/timing-report.mjs OWNER/REPO --queue tmp/tasks.json`.
The coordinator is the sole writer of this ignored input. Use literal
repository paths without trailing slashes. Include shared interfaces as
reserved paths. The following example has no active PRs.

```json
{
  "mainBlocked": false,
  "active": [],
  "tasks": [
    { "id": "sidebar", "paths": ["frontend/src/features/chat"], "state": "ready", "dependsOn": [] }
  ]
}
```

After publishing, move the task to `active` with its `id`, `paths`, PR
`number`, full `sha` and consecutive `corrections` count. Register its host
watch. On wake, refresh the queue and check the named PR before editing.
A main regression takes precedence. A failed PR routes back to its own
number and revision. Otherwise select the first ready task with disjoint
paths and no unresolved dependencies. Record `working` before starting it
and remove dependency IDs only after verifying their completion. Refresh
closed or replaced entries before admission. The report does not execute
queue contents, grant authorization or launch an agent on its own.

The JSON action guides the next task. Discard stale notifications. Refresh a
changed attempt on the next event. Missing data, cancellation and API failures
need inspection before proceeding. While awaiting evidence, continue independent
work. On `diagnose`, open the indicated job and step on that attempt, verify
the cause and reproduce on the originating branch. Areas describe failed steps,
not root causes or retry permissions. Only the [CI owner](ci-maintenance.md)
can authorize automatic recovery. Repair the original PR in one coherent push.
After two unsuccessful corrections to the same failure, isolate it with a
focused regression before another push. A main regression takes priority.

Start with two PRs under observation and one independent implementation.
Use [module ownership](architecture/module-boundaries.md) to exclude tasks
sharing a writer or depending on an unmerged change. Use this brief in the
task description, keeping working notes under ignored `tmp/`:

```yaml
goal: observable behavior and affected consumers
depends_on: prerequisites and baseline revision
owner: authoritative module and allowed paths
shared: interfaces and integration owner
exclude: forbidden paths and side effects
acceptance: success, failure and recovery assertions
verify: focused commands and outstanding platform evidence
stop: completion, ownership conflict or missing external authority
```

Report known runner minutes and the earliest observed failing step or job
offset from its own attempt start. Unknown timing remains null. These offsets
cannot measure human response time. A report can race a new push or rerun.
Even `review-required-checks` requires current branch protection, reviews and
required checks before merge. No command here dispatches, retries or merges.

## Measure feedback before tuning capacity

Run `node scripts/ci/timing-report.mjs OWNER/REPO --window 50` to observe the
latest 1–100 workflow runs. The first index fixes membership. The reader
fetches paginated jobs and steps for each attempt serially, rechecks displaced
runs by ID and rejects attempt drift. Runs changing state are listed as gaps.
The report excludes their checks from green timing. Missing permissions,
incomplete app evidence and ambiguous PR associations stay visible as gaps
or unknown values. Keep temporary JSON in ignored storage and remove it after
analysis.

Times are seconds from the earliest observed workflow creation on a
candidate. Keep pushes to distinct refs separate. Count each scheduled,
manual or workflow-completion invocation separately even on an unchanged SHA.
Quick green needs all first-attempt UI health and unit jobs.
`firstActionableFailure` records the earlier of an executed failure and a
provider-confirmed allocation loss. Retain both clocks and the narrower
`firstTestFailure` sample. A quick pass cannot substitute for a failure.
Required terminal and green use the current strict main bindings, exact app
IDs and observed Actions jobs. They cannot reconstruct historic policy or
replace GitHub acceptance. The window can truncate a PR's observed lifetime.
Measure merge groups, pushes and retries separately before claiming savings.

For a merged PR into main, run
`node scripts/ci/timing-report.mjs OWNER/REPO --pr-cost NUMBER`. The report
looks up pull-request runs created between opening and merge on the source
branch. It checks the source repository and PR number, requiring a commit
in the final PR history if the provider omitted the PR number. Above GitHub's
250-commit PR limit, the collector pages through the exact base-to-head
comparison and checks the base, total count, unique commits and final SHA.
A missing fork, ambiguous source, truncated history or changing run inventory prevents
a reliable sample. `jobs.runnerMinutes` counts known intervals across attempts.
Use `prCost.runnerMinutes` for comparisons only when available. Report the
number of incomplete PRs alongside comparable samples, including scope and
cache conditions. Match the merge commit to its main push separately.

For changes spanning multiple optimizations, use
`node scripts/ci/timing-report.mjs OWNER/REPO --compare-cohorts FILE` offline.
Supply a JSON object with `baseline` and `trial`. Each holds `prCosts`, an array
of complete `--pr-cost` reports with `null` for unavailable reports, and
`window`, a separate `--window` observation covering the relevant main pushes
and merge groups. Keep the periods disjoint. Use the same selection rule in
both periods and report exclusions. The final head must have cross-platform
scope. The charge includes drafts, superseded heads and retries, while the
feedback distributions cover only cross-platform heads. Check missing values
and the window boundaries. Each distinct merge commit contributes at most
one observed main charge and one maximum dispatch delay. Queue costs cover
the observed window separately. A missing push or group supplies no timing.
If runs changed during collection and were omitted, collect the window again
before using its main or queue totals.
This comparison describes the observed change in mean lifetime cost. Keep
causal claims and acceptance decisions with the controlled trial below.

For older main pushes beyond the latest 100 workflows, supply the output of
`node scripts/ci/timing-report.mjs OWNER/REPO --main-window FROM TO` as
`window`. Use UTC timestamps such as `2026-12-29T00:00:00Z` and include all
workflows for each merge. The collector rejects changing membership and
intervals with more than 100 runs. This query covers main pushes only.
It provides no merge group or cache observations.

For a single first-pass ASan archive with all eight successful shards,
`candidates[].asan` reports the first and last shard starts and the final
completion relative to the end of the producer. These intervals include matrix
limits and runner dispatch. Compare them with the actual overlap (`peak`) and
summed execution (`runnerSeconds`) before moving tests between shards.

Runner cost uses completed assigned intervals, including cancelled work.
Peak concurrency uses half-open intervals. Dispatch can include dependencies.
`cancelledBeforeStart` counts cancelled dependencies with explicit null
runner and group identities, no steps, creation equal to start and completion
in the same second or one second earlier. These have no execution interval.
They cannot prove allocation failure or authorize a retry. Keep inconsistent
records unknown. The waste ranking counts an interrupted retry once.

For assigned cancellations with a known duration, `jobs.cancellations`
groups time by provider evidence. A job deadline requires a matching
execution-limit annotation and enough elapsed time. A confirmed timeout
or hosted disconnect contributes to actionable failure and rerun rankings,
without claiming a test failed. `firstCancelled` retains the raw workflow
conclusion and can overlap `firstFailures`. Supersession and explicit actor
cancellation remain separate. Generic or conflicting messages stay unknown.
An actor may be an automation account. Missing annotations do not erase
execution cost. None of these labels authorize a retry.

For a recognized downstream guard, require an unsuccessful prerequisite in
the same attempt and no other failed step before suppressing the duplicate
failure. Keep the collector's runner minutes. Platform
and observed PR scope describe actual jobs. A missing matrix, cache state or
approval time stays unknown. Use comparable samples and original cache logs
before drawing conclusions. For each event multiply the observed
`runnerMinutesPerCandidate.mean` by planned arrivals per hour and divide by
60. Repeat with `platformMinutesPerCandidate` for each runner pool. A measured
candidate with no observed work on a platform contributes zero there.
Incomplete candidates stay out of the mean. Inspect boundary candidates for
truncated workflows. Include retries once and account for main, merge groups
and scheduled traffic separately. Repository observations do not establish
organization capacity, reserved slots or cost on an invoice.

Before a trial, record the comparison window, changed scope, cache conditions,
minimum sample and agreed tolerance for main dispatch and ordinary PR required
completion P95. Split approval delay from recorded dispatch wherever possible.
Compare one scheduling change at a time. Report rapid passes separately from
the median time to an actionable failure. Use eight minutes for first feedback
and a 20% reduction in comparable lifetime runner minutes per merged PR as
proposed trial goals only. Show sample counts, missing values, P50, P95 and
maximum. Separate main and queue overhead. When the sample or tolerance is
missing, leave the outcome open.

Use `node scripts/ci/timing-report.mjs OWNER/REPO --compare-trial FILE`
for an offline comparison. Store one JSON object under ignored `tmp/` with
these fields.

| Field | Input |
| --- | --- |
| `change` | A declaration such as `{"platform":"linux","matrix":"asan","parameter":"max-parallel","before":2,"after":3}`. Supported pairs are Linux with `asan` or `chromium`, Windows with `windows` and macOS with `macos`. Use lowercase platform names. |
| `minimumSamples` | A positive integer agreed before the trial |
| `mainDispatchToleranceSeconds`, `prRequiredToleranceSeconds` | Separate nonnegative P95 allowances |
| `baseline`, `trial` | Each holds `scope` of `cross-platform`, the same `cacheLayer` and `cacheState`, a complete `window` object from `--window` and an array of complete `--pr-cost` objects in `prCosts`. Include `null` for a missing cost report. |

Use disjoint observations. Each lifetime must match a final PR head and
its runs in that window. Supply log evidence for a single cache layer
across both windows and every charged candidate. Use `unknown` for missing
cache conditions. Inspect omitted samples. Limits are declared by the
operator, while overlap is observed from complete first-attempt matrices.
Check the actual configurations, toolchain and workload separately. The
main latency sample is the longest job dispatch per main push, including
dependency wait. `matchedMainRunnerMinutes` measures each distinct merge
commit for the accepted PR lifetimes once. A missing merge identity or
incomplete, absent or cache-incompatible push leaves the trial open.
`mainRunnerMinutes` still describes the entire main window. The comparison checks the current app bindings and leaves
targets open for missing parameters or inadequate evidence. It cannot
reconstruct historical policy or attribute a change to one variable.

Run `node scripts/ci/timing-report.mjs OWNER/REPO MAIN_SHA --scheduled`
from a trusted checkout after merging. Use a full commit ID. The read-only
report pins the default branch, then checks the latest scheduled and manual
runs separately for each scheduled workflow in the checkout except branch
pruning. Check first and latest conclusions, job outcomes, AI Eval product
and model steps and the Nightly publication step. It inspects at most 300
jobs per relevant run. A missing, pending, incomplete, earlier or unrelated
run leaves a gap. A descendant includes the change along with later work.
Inspect the Nightly tag and publication steps separately. For Fuzz, confirm
the execution step and check the actual target list and duration in its log.
For mutations, compare the reported plan, baseline and indexed worker steps
with the sealed plan and raw reports across attempts. A skipped baseline,
an empty selection or a different rotating sample cannot demonstrate that
a previous survivor was caught.
A manual success cannot replace a scheduled run. Release and protected
checks still require their own exact-source evidence.

Revert the individual scheduling change if it misses failures, transfers
excessive delays or loses evidence. Restore full execution immediately for a
scope or provenance error. Keep strict app bindings and independent approval.
For an authorized queue trial, record the previous rules and fork policy,
stop admissions before restoring the previous queue setting, verify all
original protected contexts and review settings, then revalidate pending heads.
Restore a changed fork policy separately and check its effective value.
Never remove a required check during rollback.

To compare one cache layer, append `--cache-evidence tmp/cache.json` with an
array of records containing `head`, `run`, `attempt`, `job` and `state` (cold,
partial or warm). Record only observations from original logs. Do not combine
npm and Rust hit rates. Unobserved jobs stay unknown and mismatched evidence
is rejected. The optional `windowsAfterQuick` projection shifts the intact
Windows build and its eight consumers behind quick success. It reports the
start delay and extra time beyond observed required green, holding dispatch
and execution constant. A missing job, retry or failure suppresses the model.
Measure actual contention separately before introducing a dependency.

To compare first-pass reliability and time to green across ten main commits, run
`node scripts/ci/timing-report.mjs OWNER/REPO MAIN_SHA --main-push-history 10`.
Each first-parent commit uses its own main push workflows. The retry delay runs
from the first unsuccessful workflow's completion to its second attempt's start.
It includes any operator delay and does not measure when a person started investigating.
Time to green spans workflow creation through the latest successful conclusion for
all observed workflows; a missing run set or unsuccessful push has no green time.

For hosted CI, run `node scripts/ci/timing-report.mjs OWNER/REPO COMMIT_SHA --history 30`, or add `--json` to preserve the raw API snapshot
in ignored output. It reads jobs from each attempt and current-source checks
without triggering or changing runs. The latest reported jobs retain their
verdicts for triage. Earlier attempts are available under `previousAttempts`.
The `attempts` breakdown counts actual executions, including failed attempts,
and excludes jobs copied into later attempts. A copy must match an earlier
execution of that run, including runner, interval, outcome and step history.
For a skipped job with no runner and no steps, GitHub can replace both
creation and start with a new timestamp. Match its name, labels and original
completion within the same run. This exception applies only to timing reports.
Ambiguous earlier jobs stay unknown. `rerunRunnerMinutes` measures additional
execution. `unallocatedWaitSeconds` sums waits for jobs cancelled without a
runner or steps. Overlapping waits can exceed elapsed wall time. These
measurements do not estimate billing.

Job creation-to-start intervals may include upstream dependencies and
must not be labeled exact runnable queue time. The latest completing job is an
observed tail, not a reconstructed critical path. Historical P50/P95 describe
bounded API run spans for first attempts of the same workflow/event; configuration
and runner changes are uncontrolled. Incomplete snapshots and missing durations
remain explicit, and timings never establish acceptance.

Use the measurement entry point with local attempt history, an offline snapshot,
or a read-only GitHub sample:

```bash
make validation-report
make validation-report VALIDATION_ARGS="--repo OctopusGarage/mesh-talk --limit 20 --json --output tmp/validation-latency.json"
make validation-report VALIDATION_ARGS="--input tmp/validation-latency.json"
```

The JSON output retains its raw snapshot for replay. The sample limit counts
workflow runs. Each attempt appears separately, using the same execution
accounting as the hosted report. Retry elapsed time starts at the attempt's
`run_started_at`. A confirmed cancellation before allocation contributes to
elapsed time through its completion. Only jobs that ran contribute to the
execution span and runner minutes. Reports separate queue and
execution time, named jobs and OSes, setup/compilation/test steps, cancellations,
unfinished work, reuse and measured runner-minutes. Quantiles use nearest rank;
small samples are descriptive, not stable p95 estimates. Queue can include job
dependency waits; step categories use names. Workflow elapsed and execution-span
are observed envelopes, not a reconstructed dependency DAG or a sum of jobs.
Legacy receipts contain successful executions only and are labeled accordingly.
Failures and cancellation require attempt history; absent records mean unknown.
Source/dirty labels describe provenance, not reusable verification proof.

Local reports also read `target/validation/feedback/` for observed development
feedback. JSON snapshots retain those source reports for replay. An offline
`--input` or GitHub `--repo` sample does not silently append local evidence;
`--feedback-dir <directory>` explicitly adds it. Only root development reports
are collected, not command-progress files or nested stage results. If a live
append revisits the same report path and invocation start, the latest observation
replaces that invocation; later retries remain separate samples.

The feedback section reports the first observed command result, first actionable
issue, overall completion and selected-scope passed completion, with outcome and
platform groups. A command result may be compilation, test inventory or a cached
stage wrapper; it is not proof of business correctness. Reused phase evidence
produces no fabricated command result. Issues retain their `failed`, `unavailable`,
`invalidated` or `blocked` classification; cancellation alone is not a test
failure and cannot erase an earlier observed failure. These observations cannot
identify flaky tests, regressions or escaped defects without separate evidence.

New reports time from CLI planning/execution entry after argument parsing;
`timingOrigin` identifies that boundary. Older reports may start after planning
and are labelled `legacy-report-start`. Missing, backwards or out-of-envelope
timestamps remain unknown; unfinished reports can expose an issue while completion
stays unknown. Compare equivalent selected scopes, modes, platforms and timing
origins before claiming an improvement. `passedCompletion` covers selected local
validation, with browser/native and candidate acceptance still pending.

Compare representative docs, frontend, integration, core and dependency changes,
including cold/warm caches. Record first useful failure, full-green wall time,
queue, compile, fixture/test execution, cache restore/upload and rerun cost.
Benchmark shard count against actual capacity before adding concurrency. Keep
local resource limits and network-test isolation unless measured evidence supports
a different budget. Native production/driver builds and coverage instrumentation
have distinct inputs; do not treat their outputs as interchangeable. Cargo
`--timings` identifies compilation bottlenecks before another crate or a compiler
cache is introduced. nextest can improve execution scheduling but not compilation;
sccache trades away rustc incremental support and cannot cache every link target.

Check eviction as well as cache hits. [Local build retention](development/build-retention.md)
keeps recently used compiler caches during automatic post-command cleanup, with
a bounded idle window, so an over-budget machine does not immediately discard a
fresh build after each task. Explicit/scheduled cleanup retains its budget policy;
measure available capacity and active/preserved outputs before changing the budget.

### Locate slow serial Rust tests

For an existing timestamped Windows Cargo log whose command/environment confirms
`--test-threads=1` or `RUST_TEST_THREADS=1`, inspect completion gaps without
changing the runner or recompiling:

```bash
# Download only the Windows test-step log, or retain its original timestamped log.
gh run view RUN_ID --job WINDOWS_JOB_ID --log > tmp/windows-test.log
make test-timing VALIDATION_ARGS="--input tmp/windows-test.log --serial --top 20"
```

`--json` emits test/binary/module context, passed/failed/ignored/unfinished states,
suite totals and diagnostics. The serial assertion is mandatory: concurrent
completion gaps cannot identify per-test duration. Estimates include harness and
reporting overhead plus timestamp buffering; missing/backwards timestamps stay
unknown. Compilation/binary/suite transitions reset timing anchors. Compare sums
with the suite's declared runtime, then repeat a specific compiled executable's
`--exact <name> --test-threads=1` run for a controlled wall-time measurement.
Rust stable's JSON output and `--report-time` are still [unstable libtest
options](https://doc.rust-lang.org/rustc/tests/); the offline profiler does not
enable nightly features or change acceptance.

Optimize the wait being proved. A federation test that needs unavailable direct
clients can use an endpoint that accepts then closes before authentication,
avoiding OS-specific closed-port refusal delays while preserving relay/consent
and complete-byte assertions. Keep actual socket/refusal acceptance in tests
whose purpose is connection failure. For purely in-memory Tokio timeout tests,
consider paused virtual time only after checking every clock source; mixed
`std::time::Instant`/Tokio timers cannot be paused indiscriminately. Replace a
reconciliation sleep with an observed completed round when that round is the
actual invariant. Preserve real loopback, restart, expiry and concurrency budgets;
neither reducing delays nor increasing Windows workers is a default speed fix.

The slow-route file scheduler fixture acknowledges TCP acceptance before holding
the handshake for 600 ms and rejects a worker that finishes during that hold.
Its original 15-second Dial budget includes the hold; each subsequent ordered
phase shares one existing exchange budget across all of its turns. Unexpected
phases, redials, missing workers and server failures fail explicitly. Delivery
confirmation and exact received bytes remain required. A negative control that
cancels the actual Dial worker at 400 ms must fail the held-handshake assertion;
a whole-transfer wall-clock limit is not a substitute for that regression oracle.

Patch line coverage follows the frontend unit-coverage exclusions: registered
`.test.ts` files and `.d.ts` declarations do not enter its production denominator.
A test/declaration-only or deletion-only diff reports `not applicable`, without a
coverage percentage. Added production lines with no matching measured lines in
any supplied report still fail; the existing minimum remains required for measured
production changes. This scope decision does not establish that tests executed.

## Qualify affected selection alongside full gates

Generate a clean committed candidate's explainable plan against the intended
base, then compare it with normalized broader failure evidence for that exact SHA:

```bash
node scripts/validation/changed.mjs --base origin/main --json > tmp/affected-plan.json
make validation-audit VALIDATION_ARGS="--plan tmp/affected-plan.json --results tmp/broader-results.json --json"
```

The supplying test-report adapter owns this normalized results shape:

```json
{
  "source": "0123456789abcdef0123456789abcdef01234567",
  "complete": true,
  "suites": ["document the actual broader scope here"],
  "failures": [
    { "kind": "rust", "package": "mesh-talk-core", "test": "node::example" },
    { "kind": "frontend", "path": "src/store/chat.test.ts" },
    { "kind": "node", "path": "scripts/diagnostics/affected-plan.test.mjs" },
    { "kind": "native", "test": "describe the failed native scenario" }
  ]
}
```

For an optional case-time projection, supply `timings.base` matching the plan's
merge base, `timings.expected` with one identity per test file or Rust case,
and `timings.rows` with those same identities plus `durationMs` and `outcome`
(`passed` or `failed`). The full-run adapter must supply its expected inventory
independently of observed rows. Duplicate, incomplete or contradictory rows
invalidate the projection. Keep failures in the original `failures` array.
Only modifications to existing non-executable text test files in a single
supported family can produce a proposal. The tool inspects Git modes and
content type and retains other families, browser, native and integration
work. Overrides, absent history or missing selectors suppress the projection.
`shadow.wouldSkip` names the proposed omissions. Any failure suppresses the
time estimate. Summed case milliseconds can overlap, so they cannot establish
runner savings. The comparison never changes a real selection or gate.

Rust entries refer to library tests selected by this runner; integration/process
failures require a scenario/native review entry rather than assuming a matching
library name proves execution. Complete/source/suite fields are assertions made
by the adapter; the comparison tool does not collect or authenticate full-suite
execution. It rejects dirty, blocked, incomplete or mismatched-source samples,
reports selected failures and missed applicable failures, and keeps browser/native
failures as separate required review. Exit 0 means no misses observed in that
finite sample, 1 identifies a missed regression, and 2 means unqualified, invalid
or scenario review required. No result removes current full gates. Investigate
misses and strengthen the owning contract; a green sample is not proof that
future selection is sound.

## Merge queues and required merge checks

All eight protected Actions workflows accept `merge_group: checks_requested`.
Validate the repository, queue ref and checked-out head against the event and
compare its base and head for dependency review. Run the full selection for
the combined commit. The [draft policy](ci-maintenance.md#pull-request-admission-and-capacity)
and provider-specific prose shortcuts do not apply to merge groups.

Keep strict app-bound protection and [independent review](ci-maintenance.md#handling-incoming-contributions)
on `main`. Qualify a queue with one build and
one entry at a time, squash merges and only successful candidates. Verify a
real hosted group from a trusted checkout using
`node scripts/ci/verify-merge-group.mjs MERGE_GROUP_SHA`, replacing the argument
with the full queue SHA. This read-only check requires every protected context
including CodeQL and Codecov on that SHA and the expected successful Actions
suites. Run it while the group is live. All suites must agree on the queue
ref. Its tip must include current main, and the tip, main and protection
must remain stable across the read. Recheck the new SHA after a front entry
fails, main advances, a group is cancelled or a candidate re-enters. Rehearse
these cases in `scripts/diagnostics/required-checks.test.mjs` before a hosted
pilot. Investigate missing, skipped or mismatched evidence before rollout.
Never remove a required check to accommodate a provider. Retain the current
protected PR path until the pilot passes. Measure additional builds and queue
latency before raising concurrency.

After squash, check the [main result reuse rules](development/pr-merge-flow.md#post-merge-test-results).
A queue check does not replace the existing PR provenance proof. Run fresh
work whenever that proof fails. Publication still needs exact main results.

## Fast PR creation and optional full local preparation

Commit the candidate and use the repository's PR entry point:

```bash
./scripts/create-pr.sh -- --draft --fill
```

The default checks a clean committed candidate, the comparison base, safe PR
arguments, whitespace, structural standards and repository hygiene. It does not
start Docker, SSH, browser suites or full health. Required hosted checks run
after publication and must all pass before merge. Local results do not replace
those checks.

To run the same checks locally or on a fork without opening a PR, use
`./scripts/create-pr.sh --check-only --`. It rejects publication options and
prints the verified candidate and base commits after the final clean-tree
check. When publishing with a separate client, match both commits again and
repeat validation if either changed.

To finish comprehensive local validation before creating a PR, opt in:

```bash
./scripts/create-pr.sh --full-preflight \
  --core-filter node::delivery_runtime_tests \
  --host-filter owner_scoped_node_handle \
  e2e/ui-visual-regression.spec.ts \
  -- --draft --fill
```

`--full-preflight` belongs before `--` and invokes `prepare-pr.sh`; its full
health and platform checks remain unchanged. The following selector and
platform requirements apply when running full local preparation.

Arguments before `--` select tests; arguments after it go to `gh pr create`.
Use filters and browser specs relevant to your change. Protocol, core, host, integration and MCP filters can be repeated. Use
`--protocol-filter` for protocol library tests, and `--integration-filter policy::` and `--mcp-filter tests::` for the two integration
crates; a changed Rust crate requires its corresponding filter. Shared Cargo,
toolchain or Clippy configuration requires selections for every workspace crate.
Examples, benchmarks, package configuration and Tauri build inputs also select
their owning package. Each selected guest package runs Clippy with
`--all-targets -- -D warnings` before its focused tests. Use `--core-test decoder_smoke` to select a nonignored core integration
target instead of a library filter. A selector matching zero tests fails rather than producing misleading
evidence. This selects unit tests and explicitly named browser scenarios; it
does not automatically launch the full workspace, ignored process rigs, or
the full browser suite.

Changes to the platform runner, PR entry point or source-evidence helpers also
select the fixed Node workflow regression set on both guests. This catches
Git, shell and path compatibility independently of application tests; a
workflow-only diagnostic plan does not install frontend dependencies.
Verification archives suppress export substitutions and text/filter conversions
in private Git metadata so the archived bytes match the committed source.

Frontend changes require affected browser specs. Owning `prScenarios` rules in
`validation.json` add required visual specs automatically, so an unrelated
explicit spec cannot replace shell/layout/theme evidence. The plan preview
shows the selected scenario owners and required native platforms. Renames
include both old and new paths. Frontend unit coverage is a shared local stage; the two platform guests do not repeat
the whole frontend unit suite. To target another PR base, pass
`--base origin/release` before `--`; the wrapper uses that same base for
change selection, coverage and `gh pr create --base release`. A local revision
such as `HEAD` cannot stand in for a PR target branch.

`scripts/pr-preflight.sh` automatically sends the same test plan to Linux
Docker and Windows over SSH after its existing local static, coverage and
portable browser checks. Cheap local failures therefore block remote builds
before they consume time. Both platforms test an archive of committed HEAD. Workspaces are
isolated from installed applications and post-office services. Both results
are collected even if one fails. Logs and revision-bound reports remain
untracked under `target/pr-platform/`; dependency and build caches can be
reused, but successful verdicts are never reused for another revision. Required
remote execution is never replaced by local receipts.
On macOS the preflight holds a temporary `caffeinate -is` assertion until it
exits, preventing idle/system sleep on AC without changing power settings or
keeping the display lit. This avoids Docker timer failures during maintenance
sleep. Only one local preflight should run at a time. Avoid overlapping Docker
compilation and browser workloads with the timing-sensitive network fixtures.
Windows reuses an installed Cargo home only when its resolved physical
directory is on drive D, including a C: junction that points to D. This
preserves that directory's registry and network configuration without logging
its contents. Otherwise, Cargo uses the isolated D: cache. Source, build
output, browser downloads and temporary directories remain isolated.

For an existing PR, `scripts/prepare-pr.sh` provides optional comprehensive local
validation before pushing a candidate. Use `scripts/pr-preflight.sh` alone for
focused platform investigation; it does not certify full candidate acceptance.
After a broader run has produced evidence, a focused follow-up can
use `--base <previous-candidate>` with the tests affected by the delta. Retain
the earlier reports and record both revisions, the comparison base, remaining
failures and exact test scope in the PR. Shared fixture changes require all
cases that use that fixture. An incremental pass is not whole-branch
certification; final required CI still runs on the complete current PR head.
The new-PR wrapper always uses the actual `origin/<target>` base.

Preview the plan without starting Docker or SSH:

```bash
node scripts/pr-platform/run.mjs --plan \
  --core-filter node::delivery_runtime_tests \
  --host-filter owner_scoped_node_handle \
  e2e/ui-visual-regression.spec.ts
```

| Setting                            | Default / purpose                                                                                                           |
| ---------------------------------- | --------------------------------------------------------------------------------------------------------------------------- |
| `MESH_PR_WINDOWS_HOST`             | `windows10`; an SSH host with noninteractive access, Rust, Node and Git tools available                                     |
| `MESH_PR_WINDOWS_ROOT`             | `D:/MeshTalk/PRPreflight`; Windows source, caches, browser downloads and temporary data must stay on drive D                |
| `MESH_PR_LINUX_HOST`               | Optional SSH host, such as `mac2015`, to run Docker remotely; unset keeps local Docker.                                     |
| `MESH_PR_LINUX_PLATFORM`           | Optional `linux/amd64` or `linux/arm64`; remote Docker defaults to `linux/amd64` and rejects mismatched guest architecture. |
| `MESH_PR_LINUX_DOCKER`             | Remote Docker executable; defaults to `/Applications/Docker.app/Contents/Resources/bin/docker`.                             |
| `MESH_PR_LINUX_ROOT`               | Remote temporary source/evidence root; defaults to `/tmp/mesh-talk-pr-preflight`.                                           |
| `MESH_PR_DOCKER_IMAGE`             | Optional prepared image override; the default image is built from `scripts/pr-platform/Dockerfile`                          |
| `MESH_PR_PLATFORM_TIMEOUT_SECONDS` | `1800`; platform execution limit, not a protocol timeout                                                                    |
| `PATCH_COVERAGE_BASE` / `--base`   | `origin/main`; the comparison base for changed-file planning                                                                |

To run native Linux amd64 containers on the Intel Mac while preparing a PR:

```bash
MESH_PR_LINUX_HOST=mac2015 MESH_PR_LINUX_PLATFORM=linux/amd64 \
  ./scripts/create-pr.sh --full-preflight --core-filter discovery:: --host-filter discovery \
  e2e/settings-recovery.spec.ts -- --title "Your PR title" --body-file /tmp/pr-body.md
```

The remote adapter uploads the same committed source archive, plan and Dockerfile
used by local Docker. Mounts and named caches belong to the remote Docker host;
local filesystem paths are never passed as remote bind mounts. Selected test
containers enable IPv6 loopback so routed discovery tests exercise `::1` even
when Docker's bridge network has no IPv6 subnet. This is a container setting;
the Docker daemon's network configuration stays unchanged. Test
reports and logs are copied back before the source revision and archive digest
are validated. Remote run directories remain under the configured temporary root
for diagnosis; named caches are reusable. Docker's executable directory is added
to the remote command's PATH so GUI-installed credential helpers work over SSH.
SSH uses configured host keys and noninteractive authentication, as for Windows.

Local PR browser traces, screenshots and the HTML report use a unique directory
under `target/pr-preflight-playwright/<commit>-<process>/`. They do not share
Playwright's default `frontend/test-results` or `frontend/playwright-report`
directories with the full health gate, so starting a preflight cannot delete
another active run's traces.

Required environments being unavailable blocks preparation; it is not a pass.
Fix the environment or report the blocker. Documentation-only changes without
explicit selectors report platform tests as not applicable. Container reports state the actual
architecture: Linux ARM64 on an Apple Silicon Mac does not replace Linux
x86-64 sanitizer coverage. Browser checks exercise the real frontend with its
test IPC fixture. Native webview, desktop input, multicast across real hosts,
and ASan remain separate CI or explicitly requested acceptance gates.

The PR creation wrapper also checks that HEAD and the working tree did not
change during verification. Alternate head/repository options and `GH_REPO`
overrides are rejected. Use it instead of invoking `gh pr create` directly
so the platform checks are part of the normal workflow. GitHub branch
protection remains the final enforcement for CI; a local script cannot
intercept arbitrary GitHub CLI or website actions.

The Rust workspace separates protocol logic from
the Tauri host. Within the core, `node/node.rs` still coordinates many domain
modules; keep moving bounded parsing and state transitions behind narrow
module interfaces so `--lib <module>` reaches them. In the host, ownership
validation belongs to `NodeState`; commands should use its owner-scoped handle
instead of repeating runtime locks and session comparisons. In the frontend,
the Settings dialog's session controller and store tests provide narrow targets;
continue extracting field-specific state transitions from the presentation
component as those fields change. Prefer tests at those interfaces over extra
process/browser cases for pure state rules.

For local speed, keep the existing Cargo build cache and the test-only cheap
KDF parameters. Avoid invoking Clippy, full Rust tests, coverage, and browser
tests after every small edit; run the focused test during the loop, then the
appropriate static check and final gates at the triggers above. Do not change
the CI commands or the explicit `make test`, `make e2e`, and health-check
entries: they provide the comprehensive evidence for review and release.

## Native requirements and publication evidence

The owning core and desktop sidecars require native acceptance for discovery,
process/session lifecycle and OS-specific UI boundaries. `host` resolves to the
preparing OS. Additional `darwin`, `win32` or `linux` entries require evidence
from each named platform; one platform cannot stand in for another. These rules
are maintained acceptance boundaries, not exhaustive dependency inference.
Review escalation notes and add owning rules when new runtime boundaries appear.

Run the existing native runner from an unchanged, clean committed checkout with
an unlocked desktop. Build its current binaries first:

```bash
cd frontend && npm ci && cd ..
node scripts/validation/native-build.mjs
node scripts/diagnostics/hidden-contacts.mjs
MESH_PR_NATIVE_REPORTS='["target/hidden-contacts-native/report.json"]' \
  ./scripts/prepare-pr.sh --host-filter owner_scoped_node_handle
```

Linux needs the display/session prerequisites documented in
[platform validation](development/platform-validation.md) and the native CI workflow. The
current native harness runs its complete acceptance scenario set; there is no
claim that it supports per-scenario filtering. It runs only when the selected
boundary requires it. Keep reports and all referenced JSON, PNG and log files
together; paths are supplied as a JSON array to preserve spaces. Preparation
revalidates real native observations, artifact hashes, platform, source SHA and
the runner's clean-source observation and verified build provenance.
The build helper pins the committed source and hashes the frontend assets and
actual binaries. A clean checkout alone cannot certify previously built binaries. Cargo executable
records must match the hashed paths; redirected `build.target` output is rejected
rather than allowing old default-path binaries to be stamped as current. Old reports lacking that observation
must be regenerated. Missing environments or evidence block preparation before
heavy health/platform work; they never become a pass. Direct platform execution
also verifies native requirements; `--plan` only previews them.

Preparation runs the outer affected platform preflight before the comprehensive
health gate, catching selected platform failures sooner. It forces full health
mode even when `FAST=1` is inherited. Cheap formatting, ESLint and TypeScript checks run
before diagnostic suites and native compilation. Existing successful stages can
be reused under their source/tool/configuration and artifact checks; full health
and platform evidence remain distinct. HEAD, working tree and comparison ref
must remain stable. Hosted CI still verifies its complete matrices and external
security policy; local success does not certify every hosted environment.

For parallel agent work, one integration owner collects changes, reviews shared
interfaces, prepares the combined candidate and pushes it. Individual agents
commit locally and report focused tests. After a CI failure, reproduce the
failure and run affected neighboring checks before publishing a coherent fix.
Do not push each intermediate attempt. Keep failure evidence in untracked output
or PR artifacts, not historical reports in the repository.

Measure first-attempt PR success, corrective pushes per PR, time to the first
actionable failure and runner minutes per merged PR. Classify failures as code,
scenario/fixture, platform/environment or external service before deciding
whether an earlier check or a harness correction is appropriate. Retain the
existing cancellation, sharding and comprehensive CI gates.

## Production frontend startup

Theme opacity utilities must retain their alpha in the minimum native WebView.
The frontend PostCSS configuration lowers transparent mixes of our HSL channel
tokens to direct HSL alpha before Vite generates CSS fallbacks. The
`frontend/scripts/theme-alpha.test.mjs` regression exercises the real Tailwind
pipeline, variants, boundary percentages and unrelated mixes; it runs with
`npm run check:build-syntax` and the affected production-runtime contract.
For compatibility changes, inspect computed backgrounds and SVG strokes in light
and dark modes using the affected native WKWebView and built CSS. An installed
Safari version is not evidence of the embedded engine's feature support.

React hooks and the renderer must resolve to one production runtime. The
`react-singleton.test.mjs` diagnostic builds with the real Vite configuration
and deliberately duplicated dependency trees; both React and React DOM must
remain singletons. The diagnostic runs with the existing Node diagnostics gate.
Development-server browser checks do not exercise production module resolution.

Install deployment dependencies with `npm ci`, reusing the package manager's
download cache rather than copying or merging `node_modules`. Matching lockfiles
alone do not prove an installed dependency tree is intact. Native installation
acceptance must verify the production frontend renders its expected screen
without the display-error boundary; a process and visible window are insufficient.

## Explicit physical network acceptance

These opt-in checks use disposable profiles and test-only `fast-test-kdf`
binaries. Do not deploy those binaries as permanent services. They require the
four authorized SSH hosts and their actual Tailscale routes; failure to reach a
host is not a protocol pass. Windows fixtures, working directories, profiles and
temporary files belong on drive D. No installed relay or network service needs
to be stopped.

- `scripts/e2e/routed-sibling.py`: build `network-acceptance` for arm64 and Intel
  macOS, then exercise real SDK pairing, restart, history sharing off/on and
  continued catch-up across mac2015 and mac-mini.
- `scripts/e2e/federation-recovery.py`: build `mesh-talk-node` for arm64 macOS,
  Intel macOS and Windows GNU, plus the arm64 `network-acceptance` example.
  Exercise preferred-relay outage, a surviving three-relay route, consented file
  delivery with sender restart and SHA-256, and bridge partition/recovery.
  The fixture isolates discovery ports, so refresh the local ingress relay
  hints with routed discovery before awaiting the attachment receipt, before
  stopping the inter-site bridge and during its 125-second partition. Verify
  both ingress relays remain discovered before queueing the partitioned message
  and before restoring the bridge.
- `frontend/e2e/call-media-physical.spec.ts`: build the `network-acceptance`
  example for native macOS and Windows GNU, then run
  `MESH_TALK_PHYSICAL_MEDIA=1 npx playwright test e2e/call-media-physical.spec.ts`
  from `frontend/`. Select prebuilt executables with `MESH_TALK_MEDIA_LOCAL_BINARY`
  and `MESH_TALK_MEDIA_WINDOWS_BINARY` as needed. Override `MESH_TALK_MEDIA_LOCAL_IP` and
  `MESH_TALK_MEDIA_REMOTE_IP` with the actual directly reachable Tailscale IPs.
  For two machines on one physical LAN, also set
  `MESH_TALK_MEDIA_TOPOLOGY=lan` and supply their private LAN addresses instead.
  The opt-in spec serially exercises pure voice and video using disposable SDK
  identities, authenticated backend signaling and an independently checked exact
  ICE pair between Chromium and Windows Edge. It verifies decoded audio with
  nonzero energy, video frames where applicable, the shipped call dialog's
  unmuted playback, and capture/connection cleanup on both machines. Screenshots
  and JSON evidence persist under the selected Playwright output directory. Link
  the report for each claimed mode and topology in the PR or release evidence.
  The report records its UTC timestamp, checkout commit, browser versions and
  SHA-256 digests of the two prepared SDK binaries.
  Synthetic capture verifies transport/decode and cleanup, not native WKWebView,
  physical microphone/camera quality or acoustic speaker output.

Set `MESH_TALK_E2E_MAC2015_SSH=ys-aquria@192.168.3.72` when the `.local` alias
is unavailable; `MESH_TALK_E2E_BASE_PORT` isolates disposable port ranges. Keep
logs and machine-specific evidence outside git. Four hosts at two physical
sites cannot establish a three-independent-LAN acceptance claim.

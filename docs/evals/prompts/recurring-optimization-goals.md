# Recurring optimization goals

Choose the outcome you want to review and paste its goal into a new session. Specify the branch, available targets and any time budget. The table suggests when to run each goal. It does not schedule runs. For a repeat run, include the previous evidence and the checks still outstanding.

| Review focus | When to run |
| --- | --- |
| [Post-office log review](#post-office-log-review) | Weekly, after deployment, or when delivery stalls |
| [Post-office performance](#post-office-performance) | Relay changes, idle-budget overruns or a fleet check |
| [Desktop app performance](#desktop-app-performance) | Desktop or SDK changes, battery drain or slow interactions |
| [Idle load and spikes](#idle-load-and-spikes) | Weekly, after background work changes or when averages hide bursts |
| [Runtime logs and reliability](#runtime-logs-and-reliability) | Weekly, after an upgrade, or when delivery, stability or idle activity changes |
| [Desktop UI and UX polish](#desktop-ui-and-ux-polish) | Monthly, before a release, or after a change to a frequently used workflow |
| [Installer download size](#installer-download-size) | Monthly, after a size increase, or after a dependency or packaging change |
| [SDK and application boundaries](#mesh-foundation-sdk-and-application-boundaries) | SDK upgrades or changes to communication paths |
| [Codebase architecture and module depth](#codebase-architecture-and-module-depth) | Architecture reviews and changes that span multiple modules |
| [Test strategy and coverage](#test-strategy-and-coverage) | Monthly, after an escaped regression, or when a capability or validation gate changes |
| [Product evaluation and regressions](#product-evaluation-and-regressions) | Weekly, before release review, or after a failed nightly evaluation |
| [Documentation accuracy](#documentation-accuracy-and-usability) | Changes to product behavior, commands or contributor workflows |
| [Architecture diagram maintenance](#architecture-diagram-maintenance) | Periodically, or after a material capability, behavior or source-reference change |
| [Discovery in AI assistants](#improve-discovery-in-ai-assistants-geo) | Monthly or after changes to the public site or product positioning |
| [CI feedback time and reliability](#ci-feedback-time-and-reliability) | Every one or two weeks, after runner or matrix changes, or when PR checks repeatedly stall or need reruns |

The performance goals share the [performance investigation workflow](#performance-investigation-workflow) and its [six profiling tools](#run-the-six-profiling-tools). Paste one goal block directly into a session with repository access.

## Product evaluation and regressions

Use the [evaluation workflow](../README.md#automated-product-evaluation) and the
[project skill](../../../.agents/skills/mesh-talk-evals/SKILL.md). The daily job
collects evidence. Paste this goal to investigate changes since the last review.

```text
Use $mesh-talk-evals to check Mesh Talk for regressions since the last reviewed run. State the candidate revision and baseline. Inspect the last seven days of available runs, including failed attempts. If there are no previous reports, establish a first baseline and mark the comparison unavailable. Use the current checkout for a fresh product run if matching evidence is missing. Use synthetic accounts only.

Compare like-for-like runs separately for Chromium and WebKit. Check the native linked-device, history and file results. Trace any new failure or loss of evidence to its assertion, fixture or missing prerequisite. Prioritize lost or duplicate messages, revoked-device access, restored deleted history and byte mismatches. Check performance outliers and accessibility findings even when a retry passed.

Reproduce the highest-impact new failure. If it is confirmed, add a minimal regression to the owning fixture and failure library, verify the failing behavior and rerun the affected check after any scoped fix. Keep human labels independent from synthetic controls. Do not lower thresholds, replace a failed baseline silently or claim device acceptance from a browser.

Return a short decision on readiness, the evidence paths, unresolved risks and the next check for each gap. Stop when there are no new regressions to reproduce or the agreed time budget expires. Do not publish or deploy.
```

## Post-office log review

```text
Review the deployed Mac 2015, Mac mini and Windows post offices using the "Runtime logs and reliability" section in docs/evals/prompts/recurring-optimization-goals.md. Default to read-only analysis since the last checkpoint, or the last 24 hours on a first run. Follow docs/ARCHITECTURE.md#operational-logging-and-diagnostic-exports and the platform service guides. Do not restart nodes, deploy changes or contact users without explicit scope.

Use node scripts/diagnostics/relay-review.mjs service on stdin with one host's previous then active log in order. Keep separate runs even for identical listening seconds. A null start, missing first transition (first differs from episode), invalid record, sequence gap or conflicting duplicate requires manual review. Compare each run with its own prior sequence, retaining unresolved episodes even after rotation. Recheck gaps on the next pass because emission can be out of order. Never advance a failed host's checkpoint.
For desktop evidence pipe each volume separately into the same script with client, then all three oldest first with client YYYY-MM-DDTHH:MM:SS using the prior local window end (exclusive). Check missing volumes, clock changes, duplicate lines and partial windows before accepting totals. Keep the client watermark separate. Use a stable snapshot or retry if rotation overlaps collection.

1. On each host record clock offset, process start, running revision or binary fingerprint and listener ownership. Compare the loaded launchd job or scheduled task with the installer. Confirm the configured private log directory and a listening record from this process where retained. Check both service volumes, earlier output and OS crash and log failure notices. Report gaps, rotation and dropped records separately. A prepared plist, an open socket or an empty log cannot establish health.
2. Split by node and process start. Order health transitions by sequence within each process. Match failures and recoveries by operation and episode. Use the latest cumulative count once per episode. Keep unresolved episodes and truncated boundaries explicit. Report duration, recurrence and worst bursts for custody writes, cleanup, maintenance and federation. Keep identifiers, addresses, credentials and raw records out of the report.
3. Correlate overlapping periods with authorized client evidence. Separate local acceptance, custody, exchange completion, recipient delivery and read state. Report repeated recovered bursts even when no episode remains open. Break down client failures, including sparse drain_stall_* and drain_resource_* phases and dropped observations. Treat phase counts as overlapping evidence. Later aggregate successes cannot close individual failures. Do not assign aggregate client timeouts to a specific relay. Compare CPU, memory, connections and physical I/O over matched intervals. Use the post-office performance goal for a verified quiet hour.
4. Save a dated sanitized summary under ignored evaluation output. Give each host a coverage checkpoint, impact, confidence, unresolved risks and next check. For authorized changes, preserve existing arguments and identity, update one node at a time and verify fresh listening, federation readiness and recovery before continuing. Report missing end-to-end evidence.
```

## Post-office performance

```text
Set a goal to verify and, where measurements justify it, improve Mesh Talk post-office performance on the requested branch. Start with the deployed Mac 2015, Mac mini and Windows nodes in scope. Record each running revision and use docs/performance-requirements.md as the acceptance standard. Follow the "Performance investigation workflow" in docs/evals/prompts/recurring-optimization-goals.md. Use all six tools across the investigation (samply, cargo-flamegraph, DHAT, tokio-console, Criterion and hyperfine). Run instrumented workloads on isolated fixtures. Report evidence or a specific gap for each tool.

1. Establish a per-node baseline with real clients connected and populated mailboxes. Distinguish startup and federation catch-up, active delivery, and return to idle. Confirm a quiet interval from custody, expiry and federation progress. Keep earlier windows and explain any bursts.
2. Measure one continuous quiet hour. Target CPU at or below 3% of one logical core on average, process-attributable physical reads at or below 10 MiB, and writes at or below 2 MiB per node. Report the highest rolling five-minute CPU and investigate excursions above 3%. Record memory, wakeups, network bytes, established sockets, new connections and authenticated pool hits. Identify the platform counters and their sampling intervals.
3. Trace the largest repeatable cost to its trigger and owner. For connection churn, distinguish client sessions, watches, and both legs of a gateway connection. Fix confirmed waste while preserving authentication, custody, delivery latency, expiry and federation convergence. Run focused regression and recovery checks, then repeat the same measurement on the candidate. Follow the deployment scope given for this run.
4. Check errors and recurring warnings, verify recovery and leave the workflow handoff. Finish with a per-node before/after table, revisions, workload, evidence links and remaining gaps. If the current build already meets the targets and profiling reveals no material waste, finish with the verified baseline. If the run ends early, record the next measurement or fix so a later session can resume.
```

The [headless performance checklist](../../performance-requirements.md#headless-post-office-nodes) also defines the tighter controlled-idle target. The [relay resource contract](../../network/post-office-federation.md#indexed-relay-runtime-and-resource-bounds) defines the behavior each optimization must preserve.

## Desktop app performance

```text
Set a goal to reduce Mesh Talk desktop CPU, wakeups and energy use while keeping private and group chat responsive in both directions. Use the requested branch and the macOS, Windows or Ubuntu desktops in scope. Read docs/performance-requirements.md and the "Performance investigation workflow" in docs/evals/prompts/recurring-optimization-goals.md. Use all six tools across the investigation (samply, cargo-flamegraph, DHAT, tokio-console, Criterion and hyperfine). Report evidence or a specific gap for each.

1. Recover the last evidence and open questions. Verify the actual running binary, app and SDK revisions, build flags, hardware, virtualization, populated signed-in profile, peers and network. Separate startup, catch-up, visible idle, hidden idle, active use and return to idle. Time the first actionable conversation and the expected message appearing separately.
2. For each deployed idle check, settle and warm up for five minutes, then measure one continuous 15-minute window in a recorded state. Target average CPU ≤5% of one logical core and process-attributable physical reads ≤0.8 MiB/min per desktop. Include the Rust host and its renderer, GPU and network helpers. Report all three five-minute intervals and attribute spikes. Record OS counter scope, including guest accounting on WSL2. Evaluate the tighter reference-fixture targets separately. Keep mixed or interrupted windows and report the gap.
3. Trace the largest repeatable cost to its trigger and owner. For renderer spikes check for hidden rendering and repeated IPC. Reproduce it with fixed input, add a failing regression for the wasted work, fix it at the application or SDK owner and rerun the same workload. Change one variable at a time. Compare reads, writes, retained memory, wakeups, power, CPU, network traffic and latency with profiling off.
4. Use controlled test peers to test private and group send and receive on baseline and candidate, both at rest and during catch-up. Record queue wait, connect, authentication, durable receipt and first display where observable. Distinguish local acceptance, office custody and recipient delivery. Exercise a stalled route alongside a healthy one, cancellation, reconnect and return to idle. Check the affected UI or attachment path too.
5. Verify the sustained result and inspect errors and recurring warnings using the workflow. Report each platform separately. Stop at a verified baseline if it already meets the targets and there is no material waste. Otherwise iterate within scope and leave a reproducible handoff for any unfinished work.
```

See [desktop acceptance](../../performance-requirements.md#desktop-acceptance), [event-driven design](../../architecture/event-driven-design.md) and [scheduled work](../../architecture/scheduled-work.md).

## Idle load and spikes

Use this goal when the app looks idle but resource use varies. Run it weekly
or after a change to sync, storage, scheduling or rendering. Supply the branch,
targets, time budget and last comparable evidence. The first run establishes
a baseline. Each later run checks whether the previous improvement held.

```text
Set a goal to find out how much work Mesh Talk does while the user is inactive, what causes recurring bursts and whether the system returns to quiet operation. Reduce confirmed waste within the authorized scope. A passing average alone cannot establish smoothness.

1. Read docs/performance-requirements.md and the "Performance investigation workflow" in docs/evals/prompts/recurring-optimization-goals.md. Select the desktop or post-office goal there for the deployed workload, duration and checks. Record the actual running build and recover the last comparable trace. Before sampling, fix the workload, warmup, observation window, sampling interval and spike threshold per resource. State the threshold source. If none exists, use a matched baseline's P95 as an exploratory marker and keep its numeric value fixed for comparisons. Keep these markers separate from acceptance limits.

2. Capture a continuous low-overhead timeline without profilers. Aim for one-second counter deltas, record actual elapsed time and gaps, and retain the longer budget windows. Separate startup, catch-up, visible focused, visible unfocused, hidden and converged headless operation where applicable. Include a controlled send or reconnect and trace recovery through the last required commit and the next full quiet window. Preserve failed retries and report failure to settle. Split on build, process family or state changes. Flag competing host work, sleep and sampling overhead.

3. Measure CPU as a percentage of one logical core for the whole app family and each process. Align wakeups/s, physical reads and writes/s, business commits, network bytes/s, dials, connection occupancy, queue depth, retries and useful completions. Include GPU and energy where available. Track settled memory median, peak and growth across repeated cycles. Mark missing counters explicitly. For CPU and other bursty rates report sample count, elapsed-time mean, standard deviation, P50/P95/P99 and maximum. Count consecutive above-threshold intervals as one burst. Break at gaps and phase boundaries. Report bursts per observed minute, time above threshold, longest duration, spacing and share of total CPU seconds or bytes in bursts. Show a time plot with phase changes and the worst burst alongside a quiet interval.

4. Explain the largest and most frequent bursts separately. Compare what woke, what waited, what ran and what changed. For example, identify TCP slot holders and waiters by operation, then check whether group repair, file custody or mailbox sync actually advanced. Match SQL preparation, page scans, commits and checkpoints to I/O. A timeout near a peak is a lead. Confirm causality with on-CPU samples and a controlled replay that varies one trigger. Use the shared tool guide as relevant: samply and cargo-flamegraph for hot paths, DHAT for allocation churn, tokio-console for wakes and stalls, Criterion for a function and hyperfine for a finite end-to-end operation. Keep diagnostic runs separate from acceptance.

5. Rank repeatable waste by total cost, worst pause and impact on delivery. For a confirmed cause, reproduce it in a focused regression, fix one owner at a time and repeat matched runs with instrumentation off. Verify unchanged input, useful progress on new input, failure, cancellation, reconnect and interactive send/receive under contention. Check that savings persist across retry cycles without shifting work to another process, resource or later phase. If no waste is confirmed, retain the baseline and specify the next discriminating measurement.

6. Return one row per target, phase and metric with budget and source, baseline, candidate, change and evidence. Give separate verdicts for compliance (pass, fail or insufficient evidence), smoothness relative to matched runs and recovery time. Report run-to-run variation and unresolved peaks. Never extrapolate hourly writes from a shorter run or infer whole-app gains from a microbenchmark. Leave the shared handoff with redacted evidence, the fixed thresholds and the next repeat trigger.
```

## Performance investigation workflow

Use this workflow with any performance goal. Keep the workload and the
[measurement criteria](../../performance-requirements.md#qualifying-a-measurement)
fixed across builds. Use the current branch when none is specified.
Deploy only to authorized targets.

### Establish what ran

- Record the app and SDK commits, local patches, build profile, executable identity, PID, start time and helper membership. Verify the loaded image again at the end. On macOS compare the running image UUID with the built executable and the installed file. A replacement on disk can leave the old process running. Split results on a restart or helper change.
- Record a monotonic timeline and align it with application log timestamps. Capture focus, visibility, user activity, pending work and peer changes throughout. Verify that background queues have settled even when the user is inactive. Keep catch-up and recovery costs, the time to the last required commit and any failure to settle.
- Divide counter changes by actual monotonic elapsed time. If the sampler stalls, schedule the next sample from the new observation instead of collecting missed ticks back to back. Preserve the raw peak and its duration, report gaps and short intervals, and check the largest comparable interval before attributing a spike to application work. Compare physical reads during intervals with and without same-process swap-ins. Do not subtract swap counters from physical reads.
- Keep short samples (for example, ten seconds) alongside five-minute averages. Report the mean, peak and number of samples above the target with the denominator. Distinguish process energy estimates from whole-device power, physical I/O from logical database work and unavailable counters from zero. Extend the run to cover repeated retry cycles when investigating long backoff. Observe a full hour for hourly claims.

### Run the six profiling tools

Check installed versions and existing harnesses first. Install missing
tools within scope and isolate benchmark-only dependencies. Run all six
across the investigation on the same representative operation where practical.
Use a separate optimized build with symbols or opt-in instrumentation as
needed. Keep production allocators, logging, dependencies and release flags
unchanged for profiling. Record the actual command, version, fixture, build,
duration, artifact and finding for each tool. If blocked, record the exact
platform, permission or build limitation, collect available fallback evidence
and leave the missing check open. Installation alone proves no measurement.

| Tool | What to measure | Evidence to retain |
| --- | --- | --- |
| [samply](https://github.com/mstange/samply) | Sample on-CPU stacks in a quiet period and during a reproducible spike. Verify symbols and process coverage. | Hot threads and call paths by phase, sample counts and losses. |
| [cargo-flamegraph](https://github.com/flamegraph-rs/flamegraph) | Run `cargo flamegraph` on a bounded Rust workload with the same input before and after. | Comparable flame graphs, sampling event and the caller responsible for the hot path. |
| [DHAT](https://docs.rs/dhat/latest/dhat/) | Profile heap allocations in an isolated Rust harness that exits cleanly. | Allocation sites, count, total bytes, peak live bytes and bytes still live at exit. Measure process memory separately. |
| [tokio-console](https://github.com/tokio-rs/console) | Observe an instrumented Tokio runtime locally during a wake, stall and recovery. | Task polls, wakes, busy time, scheduling delay and tasks still active after cancellation. Correlate with CPU stacks. |
| [Criterion](https://bheisler.github.io/criterion.rs/book/) | Benchmark the identified function with fixed data, including unchanged, changed and growing inputs. | Baseline and candidate distributions, sample sizes, uncertainty and correctness checks. |
| [hyperfine](https://github.com/sharkdp/hyperfine) | Repeat a finite end-to-end command with a defined completion signal. Reset mutable state between trials and separate cold and warm runs. | Command timings, repetitions, warmups and failed exits. Measure GUI readiness independently of launcher exit. |

On macOS, use `sample` for additional stack context, `vmmap -summary` for
memory and bounded `fs_usage` traces for unexplained I/O when permitted.
For each verified family member, align `ri_diskio_bytesread` and `ri_pageins`
deltas with `TASK_VM_INFO` swap-in and decompression counters when available.
Use the read-only task name from `task_name_for_pid` for `task_info` where
permitted. Check the returned count in natural-sized units before reading
each field, especially `ledger_swapins`. Treat inaccessible counters as
unknown and release each Mach port when sampling ends. Split read bytes by
intervals with page-ins, swap-ins, both or neither. Keep the full OS read
total for acceptance. Coincidence does not identify a file or prove which
bytes came from swap. Record host memory pressure and concurrent builds,
then repeat on a settled host before attributing a change to code. Waiting stacks
cannot establish CPU share. Use the [performance measurement guidance](../../performance-requirements.md)
for platform-specific collection. Repeat acceptance on the normal release
build with profilers and extra tracing disabled.

### Explain and remove repeat work

1. Correlate the spike with the [operational logs](../../ARCHITECTURE.md#operational-logging-and-diagnostic-exports). On desktop, match `host_work_v1` windows to host CPU and separate helper costs. Check dropped observations, skipped windows and rotation. SQL guard calls, elapsed query time and IPC dispatches alone cannot establish CPU cost. Add bounded aggregate counts at the owning boundary when attribution is missing.
2. Follow one wake through scheduling, admission, useful work and completion. Compare attempts with actual changes, rows, bytes or deliveries. For historical routes, distinguish scheduled probes, TCP connect failures, repeated failures, slot eviction and generation or network resets. Counters overlap. Count skipped scans separately from actual TCP attempts. Separate local capacity, remote failure and cancellation.
3. Prefer event-driven invalidation, coalescing at the owner and bounded repair through the existing scheduler. Preserve fair progress, cancellation and prompt recovery on fresh evidence. Check that first-choice work starts without a redundant timer and that background work leaves capacity for both sending and receiving. Measure queue pressure before changing socket limits.
4. For repeated reads, compare versions at the authoritative owner. Bound retained entries and bytes, define eviction and test source, scope, membership and permission changes. Reuse prepared SQL with fresh bindings. Verify unchanged work with operation counts and changed work with real results. For shared mechanisms follow the [SDK boundary](../../architecture/sdk-business-boundary.md#choosing-an-owner-for-new-or-changed-mechanisms) and verify the consumer actually uses the candidate SDK.

For desktop mailbox bursts, feed one build's retained host logs oldest first
to `node scripts/diagnostics/relay-review.mjs client`. Compare the two
`consentWindows` groups only where the build supports the counters.
Report excluded windows and gaps. For each nonempty group use
`1000 × mailboxGuards / workMs` for mailbox database operations per second
and `100 × cpuMs / hostMs` for host CPU. Check the watch causes, history
checks, consent misses and independent visibility and disk traces before
attributing a spike. A guard may execute several statements.

Use the same client report to [classify historical dials and publication
receipts](../../ARCHITECTURE.md#operational-logging-and-diagnostic-exports).
Count completed historical failures once with `historical_spec_failed` plus
`historical_standard_failed`. Report skips and backoff separately. Phase,
schedule and prior-failure counts can overlap. Compare `probe_account` with
`probe_account_budgeted` before attributing a burst to scheduled recovery.
Compare `publication_refused` with `publication_reserved` and storage errors.
One local receipt can contribute to both counters. Check the emitting build
before treating a zero for a sparse counter as evidence of inactivity.

Start with `ownerWindows.noIpcOrFileProbe`. Divide each `byOwner` count by
`workMs / 1000` and compare with the other three activity groups. Check
visibility, inbound work and scheduler activity before describing a window
as idle. Compare `fileDispatchWindows.withEpoch` and `withoutEpoch` using
`priorWindows`, `priorProbes` and `dmProbes`. Report `lossWithEpoch` and
`lossWithoutEpoch` separately. Use one build with these counters per run.
Check the relay's retention and delivery evidence before inferring a cause.

Use `backgroundWindows` on a build with the corresponding counters to
separate windows with negative custody replies from account or control
replay probes without misses. Include `other` and `incomplete` when
reconciling the window count with `ownerWindows.noIpcOrFileProbe`. Compare
per-owner guards per second and page advances in the same groups. Inspect
inbound dispatches and availability replies even with no outbound file
probes. A negative reply may precede a repair in a later window.

For suspected group history replay, isolate a diagnostic run with
`MESH_TALK_TRACE_WORK=1`. Compare the deltas of `replay_repeat_probes`
and `replay_probes` separately from `replay_repeat_acked_parts` and
`replay_acked_parts` in successive `receive_work` records from the same
node lifetime. Check for interrupted turns, relay resets and lost observations.
The [bounded trace](../../ARCHITECTURE.md#operational-logging-and-diagnostic-exports)
can miss repeats. Do not infer repeated uploads from negative replies, or
count the two parts of a segmented message as two messages.

For budgeted account fanout, compare the corresponding `account_`
counters, `account_misses_after_ack` and `shared_recovery_probes` with
page advancement, resets and office restarts. A shared observation can
span two sampling windows. Do not assume that a miss identifies a retry.
Use `relay-review.mjs client` to compare the `replay_roster` and
`replay_maintenance` input counts with `replay_paced` where available.
Report `replay_full`, `replay_quiet`, `replay_scoped` and `replay_retry`
separately. Inputs may coalesce and one sweep can visit many groups.
For budgeted cursor resets compare `budget_reset_plan`, `budget_reset_stale`,
`budget_reset_shared` and `budget_reset_reopen` with the total. A nonzero
`budget_cursor_refreshed` belongs to kept progress. Older builds omit these
details. Match selection row changes to each owner before attributing a burst.

For inbound work, compare the [frame and callback counters](../../ARCHITECTURE.md#operational-logging-and-diagnostic-exports)
by tag over the same complete windows. Report dispatches separately from
database callbacks. One frame can cause zero or many callbacks and straddle
a window boundary. Exclude windows with lost observations when estimating
callbacks per dispatch. On builds without `frames_*` counters, report the
dispatch count as unavailable.

### Finish or resume

Report comparable before/after windows, focused test commands and results,
delivery evidence and remaining regressions. Investigate each system error
and verify zero system errors in the final observation window. Classify
recurring warnings and verify recovery without suppressing diagnostics. Report missing coverage explicitly. Keep raw profiles private and link redacted evidence outside tracked docs.
Stop task-owned profilers and clean disposable fixtures. On interruption,
save this handoff with the evidence. Verify live state before resuming.

```text
Branch and app/SDK revisions, build flags, installed and running identities
Fixture, peers, phase, warmup and observation windows, exact reproduction
Baseline and candidate measurements, spikes, sample losses and log coverage
Tool commands and artifacts, confirmed cause, competing explanations
Changes, regression and delivery checks, uninstalled or unverified work
Next experiment, expected result under each explanation and stopping condition
```

## Runtime logs and reliability

Copy this goal for one cycle. Optionally specify hosts, time range, previous report, time budget and whether the run is analysis only.

```text
Set a goal to find and fix user-visible failures and avoidable background work in Mesh Talk using recent runtime evidence. Start with the installed desktop app. Include other hosts only when in scope. Follow AGENTS.md, docs/ARCHITECTURE.md#operational-logging-and-diagnostic-exports and docs/performance-requirements.md.

1. Establish coverage. Review the interval since the last check, defaulting to the last 24 hours on a first run. Record actual retained times, time zone, process starts, versions, binary identity and candidate revision. Separate restarts, builds, test processes and hosts. Include rotated logs and active and archived OS crash or hang reports. Flag missing intervals, dropped samples and uncertain source matches. Keep message content, secrets, identities, addresses and raw logs out of reports.
2. Revisit previous findings and scan for new patterns across all levels, including informational counters. Look for crashes, stalls, storage errors, timeouts, queue pressure, authentication and protocol failures, stuck sends or transfers, repeated rejection, sync without progress and unexpected resource use. Check rare severe events as well as frequent ones. Compare rates and worst bursts across comparable windows. Decode counter resets, overlapping categories, sampled summaries and denominators before adding counts.
3. Trace user impact. Follow docs/architecture/communication-channels.md to distinguish local acceptance, relay custody, recipient delivery and read state. Separate attempts from unique operations, background probes from interactive sends, and recovered retries from terminal failures or unknown outcomes. Check pending age and eventual progress where observable. Silence alone cannot establish success. Report what evidence would resolve an unknown outcome.
4. Correlate spikes with startup, catch-up, active use, visible or hidden idle and return to idle. Check CPU, memory, physical reads and writes, wakeups, connections and database work against actual progress. Verify quiet conditions before making idle claims. For slow operations, locate timer boundaries and distinguish queue or lock wait, work under lock and commit. Use bounded profiling or isolated fixtures to test competing explanations. Mark hypotheses separately from confirmed causes.
5. Prioritize data loss, crashes and blocked user actions, then recurring latency and wasted work. For each selected issue, trace the trigger to the owning code and callers, define an acceptance check and reproduce the failure. In analysis-only mode, report the proposed fix and verification plan. Otherwise fix confirmed defects at their owner within budget. Preserve authorization, delivery evidence, retry recovery and resource bounds. Avoid hiding symptoms by suppressing logs, relaxing deadlines or skipping necessary checks.
6. Run focused regressions and affected verification via make verify-plan and make verify-changed. Exercise failure, recovery and return to idle. Repeat matched measurements on the candidate and check for costs shifted elsewhere. Use isolated test peers. Restarting or replacing an installed app and contacting real users require explicit scope. Restore temporary diagnostics. Distinguish tested source from verified deployment.
7. Report coverage, user impact, severity, evidence, cause and confidence, changes, executed checks and comparable before/after figures. Mark previous findings resolved, recurring or unverified. If nothing actionable is confirmed, keep the baseline and explain its limits. Save a dated, sanitized summary in ignored evaluation output or an authorized artifact. Include the last covered timestamp, unresolved risks and the next discriminating check for the following run.
```

Use the [desktop](#desktop-app-performance) or [post-office](#post-office-performance) goal for sustained performance measurements.

## Desktop UI and UX polish

Use the [desktop visual system](../../../frontend/DESIGN.md) for design decisions, the [screenshot review prompt](ui-ux-review.md) for visual critique and the [validation guide](../../testing-feedback-loop.md) for selecting checks.

```text
Set a goal to make Mesh Talk’s everyday tasks easier to discover, complete and recover from. Complete one review, improvement and verification cycle across the desktop app. Start from the requested revision, defaulting to a freshly fetched origin/main. Record the commit, available platforms and run budget. Preserve unrelated working-tree changes.

1. Map the journeys before choosing a fix. Cover sign-in and recovery, finding a conversation, composing and retrying a message, search, received files, settings and help. On repeat runs, revisit previous gaps and changed shared components, then rotate into a less recently reviewed journey. Record which surfaces you actually exercised.
2. Walk the selected tasks as a new user and a returning keyboard user. Apply frontend/DESIGN.md and docs/evals/prompts/ui-ux-review.md. Examine spacing, typography, grouping, labels, action priority, focus and motion in context. Include the relevant empty, loading, failure or recovery state. Choose stressful conditions suited to the task, such as a short window, 200% zoom, a long translated label, reduced motion or a dense result list.
3. Rank up to five findings by user impact and frequency. For each, identify the task, the observed friction and a reproducible acceptance check. For example, can a returning user reach backup recovery at 760×520? Can someone distinguish the current app icon from the action to browse packs? Can they leave 84 search results in one keyboard step, read a long filename’s extension, or retry a failed message without creating a duplicate? Use these as examples and investigate fresh problems on each run.
4. Fix the highest-impact reproducible findings within the run budget. Extend the owning component or shared primitive and check its other consumers. Use the existing type, color and spacing tokens. Remove redundant copy, preserve meaningful status and trust information, and check translated labels and accessible names. Keep motion purposeful and respect reduced motion. Preserve existing loading, cancellation and idle behavior when changing previews or pickers.
5. Repeat each acceptance check on the candidate with the same data, locale, viewport, theme and input method as the baseline. Compare screenshots for visual changes and exercise the actual interaction for behavioral claims. Run the affected checks via make verify-plan and make verify-changed, plus the relevant browser scenarios. Check OS-specific behavior in the native app when available. Identify browser engine, mocked IPC, automated accessibility results and any outstanding native or assistive-technology checks. Inspect screenshot differences before updating a baseline.
6. Finish when the selected tasks meet their acceptance checks or the remaining work reaches a documented limit. If the review finds no material friction, keep the verified baseline. Report the revisions, before/after observations, executed checks and evidence links. Leave the next run a specific unresolved task or unreviewed surface. Store screenshots and run-specific findings in ignored evaluation output or PR artifacts.
```


## Installer download size

The [package size budgets](../../updates.md#manual-package-size-budgets) define the comparison units, format limits and release checks.

```text
Set a goal to reduce the bytes users download and install for Mesh Talk while preserving native installation, updates and runtime behavior. Follow docs/updates.md#manual-package-size-budgets.

1. Start with the latest published Nightly. Record its tag, source commit and artifact hashes. Cover macOS, Windows and Linux on ARM64 and x86_64. Compare each artifact with the previous verified release of the same platform, architecture, format and role. List manual archives, native installers, updater payloads and headless post-office packages separately. Use the release asset list to identify which formats ship for each target. Record the first verified baseline when a comparable earlier artifact is unavailable.
2. Measure download bytes and installed bytes separately. Unpack each format and rank the largest contributors: executable code and embedded frontend, libraries and runtimes, icons and other resources, symbols, and nested or repeated payloads. Identify the path and build step responsible. For a suspected unused dependency, trace its enabled features and production callers, then confirm the effect in the linked binary. Label estimates where compression or static linking prevents exact attribution.
3. Test the largest credible saving first. Build the baseline and candidate from the same source and toolchain with only the proposed change, or repack identical inputs for a compression-only experiment. Compare bytes and percentage saved. Time installation or startup when compression changes. For dependency changes, exercise the capability that used the old dependency, such as opening an existing encrypted database or negotiating a supported TLS key exchange.
4. Validate through the affected native entry points. Mount the DMG, install the macOS app and launch it, exercise Windows install, upgrade, MSI repair and uninstall, and install DEB/RPM or launch AppImage as applicable. Verify signed checksums, updater acceptance and rejection of a damaged payload through the existing release checks. For each check, record the OS, CPU architecture, command and result. Label evidence from cross-builds, extraction and native execution separately.
5. Finish with one row per target and artifact showing baseline and candidate bytes, installed footprint, cause of the delta and verification result. Keep a change when the saving is reproducible and the affected checks pass. A verified baseline is a valid outcome when no worthwhile change survives testing. Record unavailable native checks, rejected candidates and the next measurement in the run artifact so the next review can resume.
```

## Mesh Foundation SDK and application boundaries

```text
Review how Mesh Talk uses Mesh Foundation on the requested branch. Use the current branch if none is specified. Use docs/architecture/communication-channels.md to match each business caller to its audience, operation and completion evidence. Check for callers that independently select routes, seal payloads or schedule retries. Follow docs/architecture/sdk-business-boundary.md and docs/architecture/module-boundaries.md. Record the consumer commit and the SDK versions and features selected by Cargo. On the first run, map the production communication paths. On later runs, start with changed paths, SDK APIs and previously deferred candidates. State what you reviewed and what remains unexamined.

Trace each selected path from its production entry point through the application adapter to the released SDK operation or local implementation. Include discovery, direct sessions, relay and federation paths in the initial inventory. Identify what each layer owns. Distinguish active writers, historical readers and test fixtures. Answer four questions:

1. What belongs in Foundation now? Identify the duplicated or exposed low-level operation, its invariant and failure behavior, and an independent consumer or neutral fixture that could exercise it.
2. Can the application customize the released SDK through its public APIs? Trace one real adaptation through success and rejection or retry. Where composition fails, name the API tried, the work the caller must reproduce and the smallest compatible SDK change.
3. What should mature in Mesh Talk first? Name the application owner, the unsettled behavior and a concrete trigger for reassessment. Identify enduring product policies separately.
4. Can a maintainer change or extract the mechanism in isolation? Trace dependencies, authorization, resource limits and commit or cancellation ownership where relevant. Identify the smallest useful boundary change and the test that would detect a regression.

Report findings in priority order with source locations, the ownership decision and the evidence for it. For a proposed transfer, name the affected compatibility and failure cases and the consumer test selector that reaches the operation. Follow the cross-repository acceptance procedure in the owning guide when validating a candidate. Distinguish executed checks from proposed checks. If the evidence supports the current division, record why and finish. Keep run-specific findings in the session or ignored evaluation output.
```

## Codebase architecture and module depth

Use this prompt for a fresh architecture assessment of the current checkout.

```text
Assess the architecture of the project as it exists today. Give it a score out of 100 and identify which improvements, if any, would be worth making.

1. Record the revision and working-tree state. Use the project's domain vocabulary and design decisions to map its main modules, production entry points and dependencies.
2. Sample representative user flows and areas where changes span multiple modules. Trace success and failure or recovery through real callers. Identify decisions that callers must repeat and modules that already hide complexity well.
3. Award up to 20 points each for module depth, change locality, reuse across callers, seams supported by real adapters, and testing through public interfaces. Explain each score with evidence from the current source.
4. Report the total, the paths examined and any material gaps. Rank worthwhile improvements by impact and effort. For each, cite the relevant code, explain what would become easier to change, and name a behavior that would verify the improvement. If the current design is sufficient, explain why.
```

## Test strategy and coverage

Run monthly, after an escaped regression, or when a capability or validation gate changes.

```text
Set a goal to assess how well Mesh Talk's verification methods detect failures that matter to users and operators. Follow docs/testing-feedback-loop.md for test selection and evidence reuse, docs/ci-maintenance.md for CI cost, and docs/evals/README.md for agent evaluations. Record the revision, working-tree state, available platforms and review budget. On the first run, map the methods below to the capabilities they protect. On repeat runs, reuse applicable evidence and revisit changed capabilities, escaped defects, skipped checks and the next unreviewed area.

For each capability under review, identify the failure, verification method, scope (unit, integration or end to end), purpose and quality target. For example, a mixed-version delivery test should establish that the old peer participated in the exchange before checking its durable history. Use this inventory to assess applicability:

- Static verification: syntax, type and semantic checks; lint and static analysis of data flow, control flow and complexity; static application security testing (SAST); and formal verification through model checking, abstract interpretation or proofs for suitable invariants.
- Dynamic correctness: unit, integration, end-to-end and contract tests; property-based testing of invariants and operation sequences; fuzzing of input boundaries; mutation testing of assertion strength; and runtime assertions, preconditions, postconditions and monitoring.
- Operational behavior: authorized dynamic application security testing (DAST) on disposable fixtures; benchmarks and load, stress, spike, soak and capacity tests; memory and concurrency checks for leaks, undefined behavior, races and deadlocks; fault injection, degraded operation, recovery and controlled chaos experiments.
- Cross-cutting quality: statement, function, branch, condition and path coverage, including modified condition/decision coverage (MC/DC) where justified; maintainability through review, complexity and duplication checks; dependency and supply-chain analysis (SCA), secret scanning, and applicable license, coding-standard and data-protection obligations.
- AI/ML and agents, where applicable: data quality, fairness, robustness and model regressions; prompt and output-format contracts, tool selection and arguments, multi-turn completion, factuality and hallucinations, authorization boundaries, retrieval quality and citation accuracy, and end-to-end task evaluations. Record whether the evidence used a deterministic fixture or a real model.
- Lifecycle objectives: smoke, regression, acceptance and exploratory testing; compatibility across supported platforms and versions; install, upgrade and rollback; recovery after interruption; and resilience under injected faults.

For each applicable method, cite its owner, selector or CI job, trigger, actual assertion and latest relevant result. Distinguish verified behavior, configured checks lacking execution evidence, genuine gaps and methods outside the capability's scope. Explain exclusions briefly. Rank gaps by failure impact, likelihood and existing detection. Prefer one focused improvement in the highest-risk boundary that fits the run budget. Demonstrate that the check catches the failure and passes on the intended behavior. Record its runtime and any added CI cost before promoting it to a recurring gate.

Finish when the selected gap has been rechecked, the budget is reached, or the evidence supports keeping the current tests. Summarize verified coverage, remaining uncertainty and the specific regression, change or missing measurement that would justify another run. Keep run-specific evidence in the session or ignored evaluation output. A review with no code changes is a valid result.
```

## Documentation accuracy and usability

```text
Set a goal to bring Mesh Talk's documentation and implementation into agreement on the requested branch and make each maintained guide easier to use. Use the current branch if none is specified. Follow docs/development/documentation-guidelines.md for audience and ownership.

1. Record the revision and working-tree state. Inventory the tracked documentation, including contributor instructions, user help, site sources, crate guides, specifications and operational runbooks. On repeat runs, start with changed behavior, its readers and previous gaps, then cover the remaining inventory. Track coverage by document and capability.
2. Check both directions. Trace each current behavioral claim to its production entry point, configuration, script or test. Trace implemented user and operator workflows back to instructions a reader can find. Walk examples as written: check prerequisites, flags, defaults, data paths, expected results and recovery. Give particular attention to commands that create state and to the distinction between local, CI and release gates.
3. Resolve discrepancies against the owning requirement or recorded decision. Correct stale guidance. When production behavior violates a settled contract, fix the owning implementation and verify the failure and recovery paths. If the intended behavior is undecided, record the precise decision needed. Keep proposed capabilities and historical measurements clearly identified.
4. Edit for the reader's task. Consolidate repeated rules in their owning guide, replace copies with precise links and add descriptive headings where readers struggle to locate an answer. Remove superseded material after checking inbound references and preserving applicable compatibility rules, operational evidence and release provenance.
5. Run the affected checks. Verify paths and heading anchors, exercise changed instructions where feasible, and run help, structural or behavior tests as applicable. Recheck each fix and search other entry points for the same discrepancy. Finish when a follow-up pass finds no further evidence-backed corrections in the reviewed scope. If coverage or runtime evidence is incomplete, identify what remains and where the next run should resume.
6. Confirm the checked-out branch matches the branch reviewed before committing verified, task-owned changes there. If no changes are warranted, report that result. Summarize the revision, scope, findings, commands actually run and remaining gaps in the session. Keep run-specific reports out of the maintained guides.
```

## Architecture diagram maintenance

```text
Set a goal to keep the Mesh-Talk architecture gallery aligned with the current implementation
and maintained documentation. Review the project overview, the featured core
and distinctive capabilities, and the categorized diagram catalog.

1. Record the revision under review. If the previous reviewed revision is
   available, use the intervening source and documentation changes to prioritize
   the review. If it is unavailable, compare the current capability index and
   owning guides with the gallery inventory.
2. Check relevant diagrams against the current code and owning guides. Verify
   who performs each action, arrow direction and order, permissions, prerequisites,
   alternate paths, and what counts as completion. Distinguish confirmed issues
   from intentional simplifications and open questions.
3. Use Archify to fix misleading diagrams, update changed behavior or stale
   evidence, and add diagrams for important uncovered capabilities. Reuse
   existing pages for related explanations when that keeps the diagram clear.
   Leave accurate diagrams in place. If there are no material gaps or errors,
   record that outcome and finish without changing files.
4. For each changed diagram, update the definition and its verified source
   references, regenerate the standalone HTML, and apply the gallery maintenance
   instructions in docs/development/documentation-guidelines.md. Check the overview, featured links and catalog
   when adding, renaming or moving a diagram. Build the public site and run the
   applicable discovery and browser checks. Verify that changed diagrams render
   clearly on desktop and mobile and that cited sources remain accessible.
5. Finish with a brief summary of the reviewed revision, diagrams added or
   corrected, validation run and any remaining gaps. Keep review evidence in
   ignored output or the associated PR, and use the existing review and
   publication workflow for any release.
```

Start with the [capability index](../../implementation-status.md), the
[network design reference](../../network-design-reference.md), and the
[architecture guide](../../ARCHITECTURE.md). Follow each diagram's references
to the implementation or guide that owns the behavior being checked.

## Improve discovery in AI assistants (GEO)

Run a broad review monthly or after a material product or positioning change.
Run a focused comparison after deploying a GEO change. Supply the previous
artifact and any authorized search surfaces if available. Use the
[public discovery review](public-discovery-review.md) for scoring and the
[publication contract](../../development/help-system.md#public-discovery-and-factual-accuracy)
for content ownership.

Use [seo-audit](https://github.com/coreyhaines31/marketingskills/blob/e3c5fbbd53ff1d45fd9e868025a78f23064383e3/skills/seo-audit/SKILL.md)
for the publication audit and [ai-seo](https://github.com/coreyhaines31/marketingskills/blob/e3c5fbbd53ff1d45fd9e868025a78f23064383e3/skills/ai-seo/SKILL.md)
for answer and citation diagnosis. Consult
[seo-geo](https://github.com/AgriciDaniel/claude-seo/blob/b209a0976b2bf5b1363c537c2505a53c2680316f/skills/seo-geo/SKILL.md)
for crawler or entity ambiguity and
[geo-citability](https://github.com/zubair-trabzada/geo-seo-claude/blob/989cae01e8ebbc42a9ec798eb9e7cb423f5ec89c/skills/geo-citability/SKILL.md)
for an official passage that assistants repeatedly misread. Use the reviewed
skill files as reference when they are unavailable locally. Audit scores help
prioritize work. Live answers supply recommendation evidence.

```text
Set a goal to improve discovery of Mesh-Talk for open-source LAN messaging and factual accuracy about its capabilities. Complete one evidence-backed cycle using docs/evals/prompts/public-discovery-review.md.

1. Resume from the previous artifact and identify the current source SHA, last successful Pages deployment SHA, published documentation version, latest Stable tag and local candidate. Fetch any previously changed passage from its public URL. Carry pending deployment or recrawl forward explicitly. If the candidate is unpublished, retain the live result as a baseline and label candidate results separately.
2. Audit publication with seo-audit. Check the organization host's robots policy by crawler purpose, the project sitemap and its canonical HTML targets, the no-JavaScript entry points, and the Markdown alternates. Check representative topic links and anchors, HTTP status, media type and visible version attribution. Review Search Console or Bing citation data when authorized. Record HTTP access, observed index coverage and AI retrieval independently.
3. Sample live answers with ai-seo. For a broad review, use or refresh docs/evals/public-discovery-live-scenario-suite.json against the current product and Stable release. Run fresh English sessions for unbranded discovery, branded research, direct retrieval and unsupported-fit controls. Keep evidence URLs out of unbranded prompts. For a focused comparison, use exactly the same affected prompts and provider settings, with at least three fresh sessions per comparison question. Separate consumer interfaces from API or CLI samples and mark unavailable surfaces as not run.
4. Diagnose the gap before editing. Track attempts, usable answers, official URLs surfaced in recorded traces, correct project mentions, citations, supported recommendations and material claim errors. Identify whether the failure was publication, retrieval, passage selection, factual accuracy or release attribution. Use branded search or direct retrieval to isolate the failure. Consult seo-geo or geo-citability only when that diagnosis calls for it. Record quota limits, empty answers and missing traces explicitly.
5. Fix the highest-priority supported gap at the authoritative page or build owner. Check the current implementation and applicable release before adding claims. Prefer self-contained answers, precise links and existing canonical sources. Run affected checks, inspect generated HTML and Markdown, and run the existing copy evaluation when its provider is available. Report candidate checks separately from live results. A cycle can finish with a verified diagnosis and no source edit.
6. Save a dated artifact under ignored tmp/ or target/geo/, or in retained PR artifacts. Include the exact prompts and answers, retrieved and cited URLs, per-scenario scores, provider settings, source and deployment evidence, changes and executed checks. Summarize comparable before and after counts with denominators by provider and scenario. After deployment, verify the public change and repeat the matched cases. Mark indexing or recommendation impact as unverified until directly observed.
```

## CI feedback time and reliability

Use this goal every one or two weeks, after a runner or matrix change, or when ordinary PRs repeatedly wait for the same job or need a rerun. Supply the branch, previous baseline and time budget when available.

```text
Set a goal to shorten the time to trustworthy PR feedback and improve first-attempt reliability. Keep local gates lightweight and cross-platform acceptance in CI. Start with the branch in scope and its comparison base. Follow docs/ci-maintenance.md and docs/testing-feedback-loop.md.

1. Sample recent comparable PR heads and main pushes, including failures and cancellations. Record source, event, change scope, runner class, cache state when known, and sample size. Measure time to first actionable failure, first-attempt completion, final green, first-attempt pass rate and runner-minutes. Separate dependency waits, dispatch, execution and delay before rerun. Count an unassigned cancelled job as waiting. Trace the critical path from timestamps and dependencies.
2. Map expensive jobs to their evidence: behavior, platform/runtime, build features, instrumentation, assertions and consumers. Look for repeated installation, compilation, browser setup and equivalent journeys. Compare relevant upstream desktop workflows and official tool guidance, accounting for hardware and acceptance scope. Use make validation-report and make validation-audit where applicable before proposing a narrower gate.
3. Investigate the most costly repeatable bottleneck or failure. Distinguish infrastructure loss, test setup races and product defects from logs and artifacts. Change one variable at a time. Keep fast affected checks local and retain required Linux, Windows and macOS coverage, native integration, security checks and product deadlines. Qualify any consolidation against an equivalent inventory and the failures it must still detect.
4. Verify the candidate through normal entry points and the affected hosted workflows. For artifact or sharding changes, exercise a partial rerun: prove each required test ran, receipts match the same source and producer, and missing or failed shards still block acceptance. When a merge is in scope, verify only the designated `main` push workflows and avoid re-running heavyweight suites that already passed on the exact PR candidate unless a documented guard requires a fresh run.
5. Compare equivalent runs before and after, reporting wall time and resource cost separately. Include run links, failure signatures, coverage differences and uncertainty. Finish with a verified improvement or a measured baseline if evidence does not justify a change. Leave the next discriminating measurement for the next cycle. Keep run-specific results in PRs or evaluation artifacts.
```

See [CI maintenance](../../ci-maintenance.md) and the [validation feedback loop](../../testing-feedback-loop.md).

## Template for future items

```text
Set a goal to improve [component and user-visible outcome] under [representative workload]. Follow [owning guide]. Measure [baseline and acceptance thresholds], trace the largest confirmed cost, and verify any fix against [correctness and recovery checks]. Finish when [measurable stopping condition]. Report comparable evidence and the next step for any unresolved gap.
```

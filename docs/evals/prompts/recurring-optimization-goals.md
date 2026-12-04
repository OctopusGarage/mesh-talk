# Recurring optimization goals

Choose the outcome you want to review and paste its goal into a new session. Specify the branch, available targets and any time budget. For a repeat run, include the previous evidence and the checks still outstanding.

| Review focus | When to run |
| --- | --- |
| [Post-office performance](#post-office-performance) | Relay changes, idle-budget overruns or a fleet check |
| [Desktop app performance](#desktop-app-performance) | Desktop or SDK changes, battery drain or slow interactions |
| [Installer download size](#installer-download-size) | Monthly, after a size increase, or after a dependency or packaging change |
| [SDK and application boundaries](#mesh-foundation-sdk-and-application-boundaries) | SDK upgrades or changes to communication paths |
| [Documentation accuracy](#documentation-accuracy-and-usability) | Changes to product behavior, commands or contributor workflows |

## Post-office performance

```text
Set a goal to verify and, where measurements justify it, improve Mesh Talk post-office performance on requirements-work. Start with the deployed Mac 2015, Mac mini and Windows nodes. Record each running revision and use docs/performance-requirements.md as the acceptance standard.

1. Establish a per-node baseline with real clients connected and populated mailboxes. Distinguish startup and federation catch-up, active delivery, and return to idle. Confirm a quiet interval from custody, expiry and federation progress. Keep earlier windows and explain any bursts.
2. Measure one continuous quiet hour. Target CPU at or below 3% of one logical core on average, process-attributable physical reads at or below 10 MiB, and writes at or below 2 MiB per node. Report the highest rolling five-minute CPU and investigate excursions above 3%. Record memory, wakeups, network bytes, established sockets, new connections and authenticated pool hits. Identify the platform counters and their sampling intervals.
3. Trace the largest repeatable cost to its trigger and owner. For connection churn, distinguish client sessions, watches, and both legs of a gateway connection. Fix confirmed waste while preserving authentication, custody, delivery latency, expiry and federation convergence. Run focused regression and recovery checks, then repeat the same measurement on the candidate. Follow the deployment scope given for this run.
4. Finish with a per-node before/after table, revisions, workload, evidence links and remaining gaps. If the current build already meets the targets and profiling reveals no material waste, finish with the verified baseline. If the run ends early, record the next measurement or fix so a later session can resume.
```

The [headless performance checklist](../../performance-requirements.md#headless-post-office-nodes) also defines the tighter controlled-idle target. The [relay resource contract](../../post-office-federation.md#indexed-relay-runtime-and-resource-bounds) defines the behavior each optimization must preserve.

## Desktop app performance

```text
Set a goal to keep the installed Mesh Talk desktop app responsive during use and inexpensive at idle on requirements-work. Use the deployed macOS, Windows and Ubuntu desktops in scope. Follow docs/performance-requirements.md for the controlled reference fixture, resource budgets and desktop acceptance policy.

1. Identify the running release-build commit and binary on each target. Record hardware, native or virtualized environment, profile size, connected peers and window state. Use a signed-in, populated profile. Distinguish startup, catch-up, visible idle, hidden idle and return to idle after activity.
2. For the deployed idle check, let the app settle, warm up for five minutes, then sample one continuous 15-minute window in a recorded window state. Target average CPU ≤5% of one logical core and process-attributable disk reads ≤0.8 MiB/min per desktop. Include the Rust host and its renderer, GPU and network helpers. Report the three five-minute intervals and identify which process contributed each spike. Use OS disk counters and record their scope, including guest accounting on WSL2. Report missing counters, process restarts or user activity as gaps and retain the affected window. Evaluate the tighter visible and hidden reference-fixture targets separately.
3. Trace the largest repeatable cost to a business operation and the event, timer or query that woke it. Use existing counters first. Change one variable per comparison. Coalesce duplicate work at its owner, suspend invisible rendering, or use the existing scheduler for bounded retries when the trace supports it. For a cache or history-window change, measure reads, retained memory and work on unchanged history together.
4. Exercise the affected user path on the baseline and candidate under comparable conditions. For example, time the first actionable conversation, send and receive a message during catch-up, or reopen an attachment and return to idle. Verify delivery, history and recovery where affected. Check for costs shifted into latency, memory growth, writes, wakeups or network traffic. Follow the owning guide's observation period for any hourly claim.
5. Report per-platform before/after measurements, revisions, process attribution, focused test results and evidence links. Finish with the verified baseline if it meets the targets and no material waste is evident. For a missed target, identify the remaining gap and the next discriminating measurement. Keep individual runs in evaluation artifacts.
```

See [desktop acceptance](../../performance-requirements.md#desktop-acceptance), [event-driven design](../../event-driven-design.md) and [scheduled work](../../scheduled-work.md).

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
Review how Mesh Talk on requirements-work uses Mesh Foundation. Use docs/communication-channels.md to match each business caller to its audience, operation and completion evidence. Check for callers that independently select routes, seal payloads or schedule retries. Follow docs/sdk-business-boundary.md and docs/module-boundaries.md. Record the consumer commit and the SDK versions and features selected by Cargo. On the first run, map the production communication paths. On later runs, start with changed paths, SDK APIs and previously deferred candidates. State what you reviewed and what remains unexamined.

Trace each selected path from its production entry point through the application adapter to the released SDK operation or local implementation. Include discovery, direct sessions, relay and federation paths in the initial inventory. Identify what each layer owns. Distinguish active writers, historical readers and test fixtures. Answer four questions:

1. What belongs in Foundation now? Identify the duplicated or exposed low-level operation, its invariant and failure behavior, and an independent consumer or neutral fixture that could exercise it.
2. Can the application customize the released SDK through its public APIs? Trace one real adaptation through success and rejection or retry. Where composition fails, name the API tried, the work the caller must reproduce and the smallest compatible SDK change.
3. What should mature in Mesh Talk first? Name the application owner, the unsettled behavior and a concrete trigger for reassessment. Identify enduring product policies separately.
4. Can a maintainer change or extract the mechanism in isolation? Trace dependencies, authorization, resource limits and commit or cancellation ownership where relevant. Identify the smallest useful boundary change and the test that would detect a regression.

Report findings in priority order with source locations, the ownership decision and the evidence for it. For a proposed transfer, name the affected compatibility and failure cases and the consumer test selector that reaches the operation. Follow the cross-repository acceptance procedure in the owning guide when validating a candidate. Distinguish executed checks from proposed checks. If the evidence supports the current division, record why and finish. Keep run-specific findings in the session or ignored evaluation output.
```

## Documentation accuracy and usability

```text
Set a goal to bring Mesh Talk's documentation and implementation into agreement on requirements-work and make each maintained guide easier to use. Follow docs/DOCUMENTATION_GUIDELINES.md for audience and ownership.

1. Record the revision and working-tree state. Inventory the tracked documentation, including contributor instructions, user help, site sources, crate guides, specifications and operational runbooks. On repeat runs, start with changed behavior, its readers and previous gaps, then cover the remaining inventory. Track coverage by document and capability.
2. Check both directions. Trace each current behavioral claim to its production entry point, configuration, script or test. Trace implemented user and operator workflows back to instructions a reader can find. Walk examples as written: check prerequisites, flags, defaults, data paths, expected results and recovery. Give particular attention to commands that create state and to the distinction between local, CI and release gates.
3. Resolve discrepancies against the owning requirement or recorded decision. Correct stale guidance. When production behavior violates a settled contract, fix the owning implementation and verify the failure and recovery paths. If the intended behavior is undecided, record the precise decision needed. Keep proposed capabilities and historical measurements clearly identified.
4. Edit for the reader's task. Consolidate repeated rules in their owning guide, replace copies with precise links and add descriptive headings where readers struggle to locate an answer. Remove superseded material after checking inbound references and preserving applicable compatibility rules, operational evidence and release provenance.
5. Run the affected checks. Verify paths and heading anchors, exercise changed instructions where feasible, and run help, structural or behavior tests as applicable. Recheck each fix and search other entry points for the same discrepancy. Finish when a follow-up pass finds no further evidence-backed corrections in the reviewed scope. If coverage or runtime evidence is incomplete, identify what remains and where the next run should resume.
6. Commit verified, task-owned changes on requirements-work. If no changes are warranted, report that result. Summarize the revision, scope, findings, commands actually run and remaining gaps in the session. Keep run-specific reports out of the maintained guides.
```

## Template for future items

```text
Set a goal to improve [component and user-visible outcome] under [representative workload]. Follow [owning guide]. Measure [baseline and acceptance thresholds], trace the largest confirmed cost, and verify any fix against [correctness and recovery checks]. Finish when [measurable stopping condition]. Report comparable evidence and the next step for any unresolved gap.
```

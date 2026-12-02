# Recurring optimization goals

When engineering time or tokens are available, choose one item and paste its goal into a new session. Add a branch, deployment scope or time budget when the run calls for one.

## Post-office performance

Use this goal after a relay change, when a node exceeds its idle budget, or for a periodic check on the deployed fleet.

```text
Set a goal to verify and, where measurements justify it, improve Mesh Talk post-office performance on requirements-work. Start with the deployed Mac 2015, Mac mini and Windows nodes. Record each running revision and use docs/performance-requirements.md as the acceptance standard.

1. Establish a per-node baseline with real clients connected and populated mailboxes. Distinguish startup and federation catch-up, active delivery, and return to idle. Confirm a quiet interval from custody, expiry and federation progress. Keep earlier windows and explain any bursts.
2. Measure one continuous quiet hour. Target CPU at or below 3% of one logical core on average, process-attributable physical reads at or below 10 MiB, and writes at or below 2 MiB per node. Report the highest rolling five-minute CPU and investigate excursions above 3%. Record memory, wakeups, network bytes, established sockets, new connections and authenticated pool hits. Identify the platform counters and their sampling intervals.
3. Trace the largest repeatable cost to its trigger and owner. For connection churn, distinguish client sessions, watches, and both legs of a gateway connection. Fix confirmed waste while preserving authentication, custody, delivery latency, expiry and federation convergence. Run focused regression and recovery checks, then repeat the same measurement on the candidate. Follow the deployment scope given for this run.
4. Finish with a per-node before/after table, revisions, workload, evidence links and remaining gaps. If the current build already meets the targets and profiling reveals no material waste, finish with the verified baseline. If the run ends early, record the next measurement or fix so a later session can resume.
```

The [headless performance checklist](../../performance-requirements.md#headless-post-office-nodes) also defines the tighter controlled-idle target. The [relay resource contract](../../post-office-federation.md#indexed-relay-runtime-and-resource-bounds) defines the behavior each optimization must preserve.

## Template for future items

```text
Set a goal to improve [component and user-visible outcome] under [representative workload]. Follow [owning guide]. Measure [baseline and acceptance thresholds], trace the largest confirmed cost, and verify any fix against [correctness and recovery checks]. Finish when [measurable stopping condition]. Report comparable evidence and the next step for any unresolved gap.
```

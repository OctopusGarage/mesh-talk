# AI coding reliability guide

Use this guide before implementing or reviewing a change, especially a bug fix,
refactor, merge resolution or optimization. Its purpose is to turn recurring
failure modes into concrete design questions and executable checks. Compiling,
adding a timeout or passing a happy-path test does not establish reliability.

This guide owns the cross-cutting review method and reusable failure patterns.
[Module ownership](architecture/module-boundaries.md) owns implementation boundaries;
[architecture](ARCHITECTURE.md), [network contracts](network-design-reference.md)
and feature guides own behavior and resource limits. The
[testing workflow](testing-feedback-loop.md) owns commands, selection and gates.
Link to those owners instead of copying their changing contracts here. When code
and a contract disagree, resolve the intended behavior rather than documenting
the regression as the new rule.

For cross-origin gateways, cover early rejection paths with both the allowed
origin and an unrelated one. A missing CORS header can turn a permission
denial into an apparent outage and trigger an incorrect route change.

For compatibility claims, exercise the affected path against an independent
build of the oldest supported peer. Verify the peer's normal send and reply
entry points, including retries after lost responses. A same-build fixture
can silently depend on a new recipient protocol.

## Check public versions at the remote tag boundary

Use the [Stable version owner](../scripts/release/version.mjs) for public tags,
including maintenance revisions. Keep three-part parsing scoped to native package
versions. Exercise both absent and existing refs through the real Git lookup in
[version automation tests](../scripts/diagnostics/version-automation.test.mjs)
so draft creation and recovery accept the same identities as preflight.
Use the same exact remote tag lookup for post-publication maintenance.
Reading a full commit to obtain its SHA can overflow a subprocess buffer on
large merges. Exercise the maintenance command with a response larger than 1 MiB.

## Verify publication across filesystem and database commits

An attachment card proves the reference was captured. Require independent
evidence for retained bytes, observed replicas and inclusion in a completed
backup. Verify a missing source and an equal-size wrong import after clearing
history. The [Favorites owner](features/favorites.md#lifetime-and-files) exercises these
boundaries in `retained_copy_retries_verify_bytes_enforce_budget_and_survive_migration`.

A saved path is evidence of a specific publication. When a confirmed overwrite
and its database receipt have different commit boundaries, exercise process
exit on each side of the filesystem operation with an identical file already
at the destination. Reopen twice. Check object identity, receipt and source
availability separately. Recovery must preserve external edits and the ordering
of subsequent user actions. The [attachment export contract](ARCHITECTURE.md#device-local-attachment-exports)
owns the relevant native regressions.

An export owns its staging object only after an exclusive reservation. Test
with an unrelated file at the old predictable staging path and with an existing
destination. Verify that failure removes only the operation's own temporary.
The attachment export owner exercises both plaintext and encrypted inputs in
the `plain_tcp_and_encrypted_16mib_loopback` regression.

An explicit device choice must constrain acquisition before opening a stream.
Do not use the default camera to discover another source or silently substitute
one after disconnect. The camera dialog test waits for explicit retry after
track loss. Verify the hardware indicators on a real device separately.

Before an IPC staging call returns a path, the native writer owns cleanup.
Keep the isolated directory guarded through file creation and the entire write.
The desktop `failed_media_staging_reclaims_only_its_own_partial_write`
regression injects both open and partial write errors alongside a successful
same-name staging operation.

Treat free-space admission as a snapshot. Check the volume that will own
each write before accepting an offer and again at publication. Preserve the
last durable checkpoint on write failure and surface the shortfall in the
existing attachment card. Test recovery without another consent record or
duplicate export. A partial relay reservation can advertise only verified
ranges and must never produce a complete custody receipt.

A separately stored attachment extent must reach disk before its durable
database reference. Test rollback tails, duplicate delivery, altered
ciphertext, process restart and last-reference deletion. Test peak database
and WAL sizes during cleanup of old inline records as well as new external
payloads. The [attachment performance contract](performance-requirements.md#outgoing-file-preparation)
owns these checks.

A coarse retention sweep must preserve an earlier explicit revocation.
The plaintext custody owner makes a signed withdrawal immediately eligible for
existing maintenance, preserves active native handle ownership, and retains the
authority tombstone against re-admission. The
`plain_tcp_post_office_survives_sender_shutdown_and_relay_restart` loopback
checks physical reclamation after restart and preserves an unrelated attachment.

## Validate the data that authorizes a durable cursor

When independent writers share a conversation, a numeric offset from
one writer cannot represent progress at another. Let each source recheck
access on every page. Order eligible prefixes under the projection owner
and verify continuation after adding and withdrawing an owner, including
a restart, in the [federated custody regression](../services/public-post-office/custody.test.mjs).

For signed office snapshots, check each retained capability against the
destination's current role and capacity rules before publishing the cursor.
Exercise correctly signed, inadmissible rows followed by a valid import
into the same empty destination in the [custody tests](../services/public-post-office/custody.test.mjs).

When a cursor also excludes pre-consent records, enforce that boundary
by stable identity if a relay can readmit an event under a later ordinal.
The [office replay case](../scripts/validation/pwa-native-office-fixture.mjs)
distinguishes excluded envelopes from legitimate concurrent receipts.

For a crossed first send, verify the peer, conversation, authenticated text
and account route before replacing an initial session. Commit its cursor,
pending receipt and replacement outbox entries in one transaction. Exercise
damaged ciphertext and an established session in
`browser_and_native_exchange_authenticated_dm_bytes`, then interrupt the first
replacement deposit and reload both directions in the phone-pair fixture.

A native receipt checkpoint accepts the complete bounded ledger before publishing
its cursor. Perform validation and staging off the runtime executor. Recheck
session, cursor range and commit authority at publication. Exercise a valid
in-range cursor paired with an invalid ledger through the registered IPC, then
reopen the previous checkpoint. The regression lives in
`native_profile_commits_markers_and_receipt_ledger_across_runtime_reinstallation`.

## Check service options against the startup path

For service updates, compare effective resource limits across builds before
stopping the current process. Unchanged service arguments can hide a reset
compile-time limit. Exercise an unchanged budget, accidental downgrade,
intentional change and missing startup evidence in the
[relay review tests](../scripts/diagnostics/relay-review.test.mjs).
The [office deployment check](network/post-office-federation.md#verify-the-indexed-office-budget)
also applies to direct executable replacements.

For a multihomed listener, check which interface completes the handshake.
Rejecting an ineligible peer after accept can still prevent the client from
trying another address. Check the same machine as well as remote clients.
An interface-bound listener may silently drop the loopback SYN for its own
hostname. Verify the listening socket's interface, local fallback and
shared admission limit. Retain per-connection authorization.
See `development_phone_scopes_the_listening_socket_before_accept`
and `development_phone_ignores_usb_and_never_guesses_between_lans`.

When adding a headless role with an early return, trace which listeners and
owners it actually starts. Reject incompatible listener options during argument
parsing, before opening a keystore or binding a port. Exercise each valid role,
the conflicting combinations and supported co-hosting in
`cli_browser_gateway_requires_an_interactive_node`.

Enforce one writer before opening stateful mailbox owners and arming their
alarms. The startup owner holds the lock through process retirement and
leaves its file in place. Test replacement against the real executable:
reject a concurrent process, terminate the writer, then reopen the same
directory and verify acknowledged custody. The
[Node office fixture](../services/public-post-office/custody.test.mjs)
exercises this boundary for self-hosted offices.

When indexing delegated access by resource, retain the identity of each
granting principal. The native office checks the current bridge grant
again under the denial writer before publishing a phone directory or
committing mail. The [custody fixture](../services/public-post-office/custody.test.mjs)
issues a signed request, withdraws its bridge, then checks refusal before
and after restart while a separate direct grant continues to work.
When a role requires a live route, verify it at the storage boundary even
for duplicate requests. Exercise both read and deposit before phone
activation. The public custody route tests advance past expiry after a
bridge read and verify that only the phone can renew the route.
Choose wake recipients from the committed resource and its active
subscriptions. The writer's grant alone cannot identify every interested
reader. The [upstream fixture](../scripts/validation/pwa-office-upstream.mjs)
deposits through an exact mailbox grant and checks delivery to a different
account bridge without an inventory refresh.

Decide user-visible alerts separately from transport wakes. Preserve an
authenticated disposition through retries and every ingress. A quiet control
must neither schedule a new alert nor suppress one already queued. Compare
equal-size messages and controls in [browser conformance](../scripts/validation/pwa-wasm.mjs)
and both arrival orders in the [office fixture](../services/public-post-office/custody.test.mjs).
Exercise the original text producer on every platform, including a message
with a recall grant. A pre-marked test envelope alone misses a producer
that never requests quiet replies. Race the device's own receipt against
its bridge echo in both orders. Count signed deliveries, inbox commits
and OS presentation separately. Delay the private label lookup beyond
a warm start and verify that it can never display a second alert.
Run the worker with IndexedDB and Web Locks independently unavailable.
Exercise subscription replacement, expiry, opt-out and directory denial.
An absent API and an explicit deletion have different privacy semantics.

Separate a live subscription's proven scope from the next desired view.
In the [office tests](../services/public-post-office/custody.test.mjs),
switch past the recent list, deliver an old primary hint, check that a watch
alone cannot start a call and repeat during backoff. Count socket creations
and verify ownership again after replacing the device.

## Use on every change

1. **Locate the owner and consumers.** Read the owning implementation, callers,
   existing tests and relevant guide before adding another helper or state owner.
   Include callbacks, IPC handlers, retries, startup, shutdown and recovery paths;
   an import graph alone cannot reveal all consumers.
2. **State the invariant and select risks.** Describe what must remain true on
   success, failure, cancellation and replacement. Use the table below to select
   applicable rules. A small diff can change lock order or lifetime semantics.
3. **Trace the failure path before editing.** For concurrency work, sketch who
   owns each lock, permit, task and mutable state; what it waits for; and who
   releases it. For a reproducible bug, construct a focused failing regression.
   Record unresolved hypotheses as hypotheses, not confirmed defects.
4. **Implement at the existing boundary.** Preserve authority, durable acceptance,
   compatibility and resource budgets. Recheck invariants after moving work
   outside a guard. Evaluate the proposed fix for new races and deadlocks too.
5. **Verify the changed boundary and report evidence.** Run affected checks and
   required boundary scenarios under the testing workflow. Explain results,
   exclusions and unresolved evidence. Update this guide when the defect exposes
   a reusable failure pattern; follow the maintenance procedure below.

Accessible message summaries are consumer contracts. When photo, expression or
file naming changes, update browser selectors and the owning `prScenarios`
selection together; retain payload, privacy and receipt assertions instead of
restoring implementation-specific names for tests. The inline-media owner uses
`screenshot-portable.spec.ts` and `automatic-delivery.spec.ts` to cover screenshot
sending and group custody alongside the presentation scenarios.

Keep the risk explanation proportional to the change. A documentation edit does
not require a new concurrency test. A changed async callback does require a
lifetime review even when the diff is one line. Put task-specific reasoning and
results in the PR or ignored local evidence, not a new permanent report.

Cross-cutting idle budgets, demand-driven work and accumulation rules belong to
[performance requirements](performance-requirements.md). Apply them alongside the
correctness rules below; a smaller resource chart does not prove preserved recovery.

## Select rules by the changed boundary

| Change or symptom                                                        | Read at least                                                                                                                                         |
| ------------------------------------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------- |
| Locks, callbacks, synchronous dispatch, UI freezes                       | [R01](#r01-lock-order-and-reentrant-calls), [R02](#r02-thread-and-scheduler-progress), [R10](#r10-evidence-that-exercises-the-failure)                |
| Background work, native providers, logout, shutdown or cancellation      | [R02](#r02-thread-and-scheduler-progress), [R03](#r03-actual-work-owns-its-lifetime), [R06](#r06-exact-authority-and-stale-completions)               |
| Network requests, retries, polling, queues or batches                    | [R03](#r03-actual-work-owns-its-lifetime), [R04](#r04-deadlines-cover-the-whole-operation), [R05](#r05-bounded-work-must-also-make-progress)          |
| A paged worker keeps running but never reaches the end | [Unfinished pages and fairness across turns](#unfinished-pages-and-fairness-across-turns) · [Repeated preparation and finite recovery](#repeated-preparation-and-finite-recovery) |
| A passing test misses the failure seen in production | [Fixtures that bypass production paths](#fixtures-that-bypass-production-paths) · [Test selection and browser observations](#test-selection-and-browser-observations) |
| React effects, IPC reads, dialogs, optimistic updates or mutation status | [R06](#r06-exact-authority-and-stale-completions), [R07](#r07-observation-is-not-mutation-ownership), [R10](#r10-evidence-that-exercises-the-failure) |
| Storage, settings, imports, deletion or recovery                         | [R06](#r06-exact-authority-and-stale-completions), [R08](#r08-durable-state-and-failure-semantics), [R09](#r09-bound-input-and-resource-use)          |
| IPC/API inputs, files, media or protocol changes                         | [R06](#r06-exact-authority-and-stale-completions), [R08](#r08-durable-state-and-failure-semantics), [R09](#r09-bound-input-and-resource-use)          |
| Merge resolution, shared helper or dependency changes                    | Revisit the affected callers and all applicable rules; a clean textual merge does not establish compatible ownership or semantics.                    |

These are starting points, not permission to ignore another reachable boundary.
Do not add a global lock, retry loop, timeout or shared abstraction solely to make
the local symptom disappear.

For changes to frontend stores, caches or native persistence, first
[choose the storage owner](#choose-the-storage-owner).

A frozen UI may result from a lock cycle, blocked event thread, starvation, lost
wakeup, unbounded work or stale loading state. Identify the mechanism and the
missing progress condition before selecting a fix; these need different evidence.

## R01: Lock order and reentrant calls

**Failure pattern:** one path takes A then B while another takes B then A; or a
helper/callback reacquires a nonrecursive lock its caller already holds. The
second case can deadlock on a single thread. Nested reads also need review when
a queued writer can prevent a new read from completing.

Trace actual acquisition order through callees, authorization callbacks,
destructors and error cleanup. Include main-thread dispatch and task joins as
wait dependencies, not just mutexes. A typical UI cycle is:

```text
background task: holds session guard -> waits for main-thread callback
main thread:     handles UI event    -> waits for session guard
```

Use the owning module's order; do not invent one universal order for unrelated
subsystems. Make whether a helper acquires a guard or requires one explicit.
Account archive snapshots, history projections and delivery recovery share the
plaintext-sidecar order: sent, received, then received files. Recovery must not
hold received while waiting for sent: an archive has no delivery guard and can
otherwise hold sent while waiting for received. The real recovery regression
`recovery_does_not_hold_received_while_waiting_for_sent` in the
[recovery owner](../crates/mesh-talk-core/src/node/delivery_runtime.rs) holds sent,
probes received at the actual acquisition boundary, then releases contention and
joins the worker before asserting replay and progress.
Archive revision snapshots must read and release device-sync policy before
acquiring plaintext sidecars. Attachment commit holds delivery and policy while
checking the live received-file card; an archive holding received files while
waiting for policy creates a cycle and can also block erasure behind delivery.
Keep archive-key revalidation after indexing and page selection so a changed
policy still invalidates the export. The regression belongs to the
[account archive owner](../crates/mesh-talk-core/src/node/account_sync/archive.rs)
and must qualify progress while the competing policy/sidecar boundary is held,
then release and join both owners before asserting the outcome.
The same boundary applies to file-proof revisions: identity import holds the
proof store while validating received-file rows. Archive snapshots must read and
release proof metadata before taking sidecars, and retain proof revision in the
final archive-key validation. Its separate held-proof regression qualifies the
actual archive path; policy-only coverage does not establish this lock order.
Do not build a revision array from chained mutex temporaries: guards can survive
until the entire array statement ends. Snapshot each value in a completed
statement before acquiring the next metadata lock. The archive's held-identity
control must also prove suppression is free, preserving the identity-then-
suppression order used by file-row visibility checks.
For batched authority reads, limit the guarded page and restrict matching
to exact keys in caller-owned memory. Check the owner on each page and the
source for each row. Release the guards before preparing stale input. Count
both kinds of check, including a short page, in
`membership_pages_stop_at_first_match_and_recheck_every_group_on_a_miss`.
Avoid invoking arbitrary callbacks while guarded. Where a commit callback must
run inside an authority guard, keep that contract narrow and inspect its complete
call chain. Queue presentation without retaining a guard needed by the UI;
validate captured authority when the queued callback executes.

Rust [temporary scopes](https://doc.rust-lang.org/reference/destructors.html#temporary-scopes)
can keep guards alive through the complete statement, including struct literals
and tuples. Read repeated owner scalars under one explicit short guard,
then release it before constructing a value that could acquire the owner again.
Check the actual temporary scope before declaring a cycle: each operand of a lazy
Boolean expression has its own temporary scope. An explicit short block can make
an observation boundary clearer without changing an already-released guard.

Count database admissions through the complete decision, including conditional
defaults. Exercise explicit choices and failed fallback reads separately.
When a required read and an optional lookup share a connection guard, run
the required read first. Keep a failed hint distinct from a miss and let the
database classify both errors before returning nested results. Exercise
`optional_read_keeps_failure_and_connection_fault_boundaries`.
For a scalar lookup followed by a routing check on the same connection,
check both the callback count and the SQL executed inside the guard.
Keep source retirement and active account checks on every attempt. Only
read a conditional fact when its absence could change the decision.
Exercise these boundaries with
`scalar_offer_routing_reads_one_guard_and_propagates_storage_errors` and
`incremental_receive_own_profile_transport_mapping_survives_fresh_operation_and_reopen`.
After another owner handles completion, recheck a retained event's active
scope. Combine it with the file binding only on the same connection and
release both guards before decoding. Exercise independent profiles,
read faults and retirement in
`group_file_incoming_control_reuses_exact_retained_manifest_and_preserves_read_failure`.
See `consent_publication_reads_current_policy_once_per_offer` in the
[file consent store](../crates/mesh-talk-core/src/node/file_consent_store/indexed.rs).

**Evidence:** exercise both competing paths and the real authorization variant.
An ordinary admission fixture does not cover a sensitive proof that itself locks
app state. Assert that the other operation progresses, not just that the first
eventually returns. See `checked_at_lock_revision` in
[runtime admission](../src-tauri/src/runtime_admission.rs), the verified-login
regression in [shared login tests](../src-tauri/src/shared_account_login/tests.rs),
and queued notification tests in [runtime state](../src-tauri/src/chat_commands/state.rs).

Account security mutations follow the same boundary: hold namespace serialization through preparation and publication, but acquire session and app-lock authority only around the prepared atomic replacement. Never retain the enrollment pending mutex while acquiring namespace or session authority. Same-seed imports retain local recovery consumption; verification metadata must not mutate shared configuration. Regression owners are identity account-security persisted tests and runtime-admission security publication tests.

Collect a bounded page before taking a database guard when a caller supplies
an iterator. Advancing that iterator can reenter storage. Keep short-circuit
order for missing, foreign and retiring records. Exercise the page boundary
and injected read failures as in
`group_presence_batches_scope_checks_without_skipping_failures`.

When a list filters by time, fetch deadlines for the selected keys and
compare against the current clock after the read. Keep a missing row
distinct from a failed page. A list can lose visibility without any write.
Check expiry and recovery on a short final page as in
`temporary_chat_listing_pages_live_deadlines_and_retries_storage_errors`.

When prefetching one-to-many results, bound both selected keys and returned
rows. Never interpret a truncated set as an absent fact. Recheck the owning
revision under its lock before consuming a prefetched value, as covered by
`custody_repair_page_rechecks_mutations_and_never_consumes_partial_sets`.

A mixed-scope selection page must keep a slot for each missing or repeated
ID. A writer consuming it after the guard ends must check live scope again
before merging. Exercise retirement between selection and publication in
`custody_scope_page_preserves_positions_and_rechecks_before_publish`.

## R02: Thread and scheduler progress

**Failure pattern:** an `async` function performs blocking disk, crypto, OS-provider
or process work; a blocking worker retains a globally needed guard; or the parent
scheduler awaits optional work before polling unrelated ready operations.

Identify the executing thread and scheduling owner, not just the function's
signature. Move blocking work through the existing admitted worker boundary.
Inspect React render/effect/subscriber feedback loops and large synchronous data
transforms too; moving I/O off the UI thread does not bound those CPU costs.
When applying a remote page synchronously notifies the local writer, test
with a real subscription or a fixture that emits the same notification.
Coalesce that signal through the scan, including a yield between bounded
batches. Test an entry on the first page after the yield, a failure or
opt-out there, and an independent edit while existing entries await coverage. See the [linked receipt tests](../frontend/src/lib/linkedDevices/readReceipts.test.ts).

Subscribe to status-only observations at the smallest presentation owner. A
parent chat subscription can rerender its virtualized message viewport for every
peer-check timestamp even when the rows are unchanged. The mounted
[conversation idle regression](../frontend/src/features/chat/ConversationViewIdle.test.ts)
requires live status updates without viewport renders, while new messages and
conversation replacement remain live. A seeded glyph must finish deriving its
geometry and tints before rendering. The [mounted avatar test](../frontend/src/components/ui/avatar.test.ts)
checks the same identity across repeated renders and after a seed change.
Check changed transport fields and reordered arrays as well as identical
snapshots. Compare what the consumer displays. Two devices on one account
can exchange positions and change the fallback name. Keep the full roster
for actions. The [sidebar test](../frontend/src/features/chat/Sidebar.test.ts)
measures commits and the [name resolver test](../frontend/src/lib/displayIdentity.test.ts)
checks the first eligible contact, rebinding and removal.
When a dialog releases data used to filter private content, retire the
dependent rows in the same render. An exit animation can keep the portal
mounted until after effects run. The [search test](../frontend/src/features/chat/SearchDialog.test.ts)
checks every closing commit for a hidden account identified by device.
Apply the same semantic boundary to native effects: the mounted
[chat shell regression](../frontend/src/features/chat/ChatAppIdle.test.ts) requires
unchanged notification context through peer freshness and ordering changes,
while real conversation/device-set changes, session replacement and unmount
retain publication and cleanup. Native revision admission still fences stale calls.
Native previews must project names and typed content rather than render transport
identifiers. Prepare alias/profile/group lookups on the bounded reception worker,
then retain only sanitized presentation text through main-thread authority checks.
The [preview owner](../src-tauri/src/events/presentation.rs) and its
`notification_preparation_uses_aliases_group_names_and_safe_unknown_fallback`
regression cover missing identity metadata, group files and contact aliases;
protected-content controls must also reject filenames and sticker metadata.
Prepare bulk data outside shared commit guards, then reacquire the required
guards and revalidate before atomic publication. Keep critical sections small
without splitting a transaction or permitting stale side effects. Replacing a
mutex with an async mutex alone does not repair ownership or lock order.

For file-keyed publication and cleanup, retain the exact file claim across
filesystem work and release the shared claim-map lock before stat, rename,
sync or unlink. Revalidate the claim before reporting readiness. Recall
invalidates a pending publication and keeps the file reserved until cleanup
finishes. The [direct receive regressions](../crates/mesh-talk-core/src/node/raw_receive_store.rs)
hold publication and both recall cleanup paths while checking unrelated
admission and progress. They also let recall finish during a cache read and
require the earlier observation to be discarded.

Evaluate authoritative cheap decisions before expensive fallback work. An exact
accepted identity binding or direct current policy grant must not first scan
unrelated history to establish an alternative grant. If policy can change,
recheck at the write owner; release its guard before obtaining missing fallback
evidence. The [privacy admission tests](../crates/mesh-talk-core/src/node/privacy_runtime_tests.rs)
require real certified-sibling SessionReady while unrelated histories are held,
and exercise policy tightening with and without genuine shared-group authority.
Treat scheduling digests as storage work when they acquire a repository or
history guard. Account-channel and custody observations use the existing serial
repair worker and release its capacity before network work. The maintenance
regression `scheduling_input_waits_for_history_without_blocking_its_reactor`
holds real history while probing the observer's own reactor, then releases and
joins both owners before checking the unchanged digest. A separate full-host
SessionReady test retains the real network boundary and its original deadline.
Metadata installation must release the channel book before waiting for a busy
history log, then reacquire both in commit order and read the current snapshot.
Otherwise control replay can block a transport worker on the channel book.
When several wake sources consume one snapshot, classify the changes before
advancing it. Exercise both wake orders with unrelated and relevant inputs,
including a shared change during cooldown. See `direct_control_routes_`.
Keep an immediately eligible metadata notification independent of the
concurrent route's retry clock. For a broadcast of invalidations, test
duplicates already queued and a fresh change to that same key during work.
Drain only a bounded backlog before the read and retain later signals
(`control_metadata_coalesces_backlog_and_keeps_changes_during_preparation`).
For candidate discovery, test an unrelated
address through qualification before expiring successful comparisons.
Exercise `account_maintenance_unrelated_route_preserves_successful_inventory_deadlines`.
Separate an event's immediate pass from its effect on the next timer.
Test repeated events during a blocked workload against the same clock
without events. Verify both immediate wakes and the exact repair times.
When an atomic revision invalidates a sleeping worker's retry, publish
the wake at the revision owner. Cover writes during an exchange and
count wakeups in the eligible but idle state, even when no request leaves
the process. See `access_worker_parks_until_an_observed_sibling_is_certified`.
An operation can generate its own recovery event. Exercise the first
connection with a queued wake as well as a warm connection. Cover only
the evidence used by that request and retain changes during the response
wait. See `empty_signed_window_paces_only_the_unchanged_background_source`.
Compare the inputs each observer can actually use. For a participant with
an unchanged listener, test another report of that same socket and the
addition and withdrawal of a directory introduction. Exercise both the
initial wake decision and a later selection after a confirmed exchange.
Keep relay eligibility, binding changes, real address changes and expired
leases independent. See `profile_publisher_direct_delivery_survives_redundant_routes`
and `profile_owner_dependency_cache_inputs_persist_without_heartbeat_work`.
Test both ends of a retry decision. Count shared discovery passes as well as
targeted attempts. A correctly scoped retry can still invalidate every
settled source if another timer treats the same deadline as fresh input.
Exercise both the early retry and the eventual full repair in
`failed_group_repair_does_not_revisit_a_quiet_group_before_its_deadline`.
A filtered wake can still reach
the network through another queue's notification. Feed the same
directory changes to the receive wait and the per-source check. Keep
senders that rank offices sensitive to introductions. Exercise
`file_producer_ignores_directory_churn_until_a_listener_changes`,
`file_producer_empty_queue_watches_offices_and_retains_fresh_demand`
and `empty_signed_window_paces_only_the_unchanged_background_source`.
When one observation feeds several workers, test their decisions
independently. Exercise the account owner through a settled turn,
change only the introducing office, then move the listener. Check both
`unchanged_roster_heartbeat_does_not_admit_local_maintenance` and
`sibling_wake_retry_only_reopens_for_a_changed_participant_listener`.
For a direct exchange, share the roster's listener comparison and count
requests at the receiving socket throughout cooldown. Check the failure
status and recovery on a new listener in
`access_known_route_preference_renewals_preserve_backoff_and_current_dial`.
Check observers of the same device in different roles. An ordinary
participant's directory entry can change while every office endpoint
stays fixed. Exercise the settled custody loop and a deferred member
connection with that input in
`channel_custody_member_introductions_keep_settled_repair_asleep` and
`group_recovery_local_pressure_defers_repeat_wakes_without_losing_route_change`.
A bounded page can only claim coverage after checking its lookahead and
source limits. Keep a prompt retry for incomplete scans and preserve an
earlier deadline across interruptions. Advance only the next deadline when
a prompt retry is needed. Test repeated partial passes separately, since a
shorter interval can restart a whole retry sequence. See
`route_passes_preserve_the_blocked_queue_deadline`,
`partial_route_passes_advance_one_repair_without_restarting_backoff` and
`receive_repairs_respect_publication_local_work_and_partial_pages`.
Include the actual persistence path in these tests. A directory-wide
revision can otherwise defeat per-device selection after a snapshot save.
Check a proof-only change and an endpoint-only change separately. A failed
save or identical observation must leave the writer's cursor unchanged.
Retain a deferred change's scope through cooldown. Test duplicate IDs,
disjoint IDs, an already pending broad change and overflow when merging with
ready work in `direct_control_routes_coalesce_only_affected_groups_during_cooldown`.
Top-level channel plaintext, join-history and metadata discovery share the
serial repair owner. A notification received during remote work retains one
local turn and one dirty follow-up; the remote future remains polled while the
local turn waits for storage. Bounded network metadata preparation uses tracked
leaf workers under its existing control/fanout owner, independently of the
serial maintenance slot. Never hold repair capacity across a network exchange
or make a network leaf wait for unrelated top-level maintenance.
When the owner itself drains invalidations, enqueue them without issuing
a second wake to the same consumer. Count both the targets and the local
sweeps after the owner parks again. Inject a new change after the first
batch was taken, as in
`local_channel_owner_consumes_metadata_once_and_keeps_changes_during_work`.
Keep external notifications eligible during the remote turn.
Keep foreground channel acceptance independent of that serial background queue.
The host admission regression holds an unrelated producer while sending; the
channel regression separately holds actual repair capacity. Both retain their
200 ms progress bound and join the held owner before asserting the result.

Check that the UI event loop, accept loop and control scheduler can still make
progress while the worker is paused. Offloading a scan does not help other
branches of a scheduler if that scheduler still waits for the entire scan inside
one completion branch. Synchronous final persistence can still block; document
that boundary instead of claiming a timer can preempt it.

Trace guards inside a helper named `blocking`, not only the caller. A read-only
image decode must not hold the global session/app-lock guard throughout its CPU
work. The [preview owner](../src-tauri/src/chat_commands/files.rs) retains the
runtime in a detached parent until its actual worker joins, checks one admission
deadline before queued work starts, and revalidates lock revision before
publication. Its held-worker regression checks unrelated session progress and
that observer timeout does not release worker capacity or runtime ownership.

Branches of one `select!` share a task; adding runtime workers does not let a
blocked branch poll another branch of that same future. Independently scheduled
work must keep an explicit parent cancellation owner and retain the actual
child's retirement permit. The [inbound serving owner](../crates/mesh-talk-core/src/node/serving.rs)
is exercised by the real maintenance-hold Noise regression in
[account action tests](../crates/mesh-talk-core/src/node/account_group/tests/message_action_reference.rs),
alongside stalled-handshake retirement and the single-worker negative control.
Custom protocol and failed-initial-custody recovery fixtures must retain that
same independent host and retirement owner, including separate reactors for both
full-host participants and the synchronous history observer. For both
[failed initial custody cases](../crates/mesh-talk-core/src/node/account_documents/tests.rs),
finish authenticated channel metadata preparation before creating the message.
Retire the preparation listeners. Accept and observe the first dial without
answering Noise, then close that stream after the failed send and before
handing the same listener to recovery. Verify the real failed send, an absent
sibling event and empty observations on both devices before automatic recovery.
Keep History and custody deadlines separate. Desktop diagnostics likewise
keep caller-thread inventory observations on the observer while each actual
participant and its network commands retain their own two-worker reactor.
For normal desktop quit, keep the event loop responsive while the installed
node and its workers stop. Keep profile installation closed until the process
exits. Native acceptance must observe both the last required history read and
a clean process exit; a renderer callback alone cannot prove safe teardown.

Keep real probes, original deadlines and actual shutdown/join evidence; this
qualifies execution ownership without identifying every historical OS send stall. Manual-probe IPC
controls own their UDP destination and decode the actual query at the requested
port; an `Ok` send to an unrelated service cannot witness that boundary. Keep
Core signed-response checks separate, preserve the send/peer deadlines and bound
the additional wire witness. Disclosure denial must match its specific Core
error rather than accepting an unrelated timeout. The single-participant
connection-limit/retirement fixture likewise uses the production two-worker host;
retain its seven-slot saturation, original admission/retirement bounds and actual
socket closure checks, alongside the held-worker positive and single-thread
negative controls. This qualifies fixture capacity without attributing every
historical late admission to scheduler starvation. A source's synchronous durable append must not run on the receiver's
reactor. The growing-history regression in
[account sync tests](../crates/mesh-talk-core/src/node/account_sync/selection_tests.rs)
holds the actual source writer until a receiver page imports, then measures
continuation progress separately from setup and checks advancing cursors.
Full-host file fixtures retain a separate two-worker reactor for each simulated
application. The [linked reconnect fixture](../crates/mesh-talk-core/src/node/node_tests.rs)
also uses that owner at its original offline/online cuts and joins admitted work
before reopening a profile, on failure as well as success. This separates device
accept and maintenance loops; direct observer queries and public sends, including
caller-owned idle-expiry tasks, can still run on the observer reactor. A timer on
that reactor cannot bound a synchronous stall. Preserve the observation budget
and do not infer a particular deadlock or complete watchdog independence from an
unpolled timer alone. This includes the explicit account File result/retry rigs: use the
existing independent peer owner for source, requester, recipient and the launched
fresh sibling, keeping inactive retry phases and every byte/manifest assertion.
Release fault helpers before joining hosts, and preserve body failure after
actual retirement. Each online sender needs its normal delivery recovery owner
and an advertised address bound to its real listener. Local acceptance followed
by one best-effort flush cannot prove recovery after a transient exchange failure.
The [fresh-handshake and own-copy controls](../crates/mesh-talk-core/src/node/delivery_runtime_tests.rs)
exercise recovery of the same accepted message without resending; the latter
holds both sibling workers after its durable copy completes and requires target
confirmation while they remain held; unrelated devices cannot share that stall.
Also exercise the gap between committing a manifest and opening it. In
`account_file_own_copy_first_recovers_when_consent_precedes_manifest_open`,
hold reception until the sender observes the pending decision for that offer.
Then open the same offer and require automatic recovery within the original
deadline. A successful first query cannot exercise this ordering.
In `two_nodes_exchange_a_channel_message_over_loopback_tcp`, keep the receiver
on its own peer runtime while the observer drives the sender. Verify the
receiver retained the exact signed membership and key events and projected
the owner before clearing the sender's pool. Hold shared TCP
permits on both sides through the first content notification so that the
five-second check still exercises reserved send and inbound capacity.
Exercise the earlier authentication queue separately. Hold the exact endpoint
through the ordinary admission deadline and verify that only the live fanout
keeps waiting, without taking TCP permits. Cancel it and verify fresh admission
in the [fanout tests](../crates/mesh-talk-core/src/node/channels.rs).
The sender-restart control closes work admission, joins producers, clears pooled
sessions and drains admitted reception work before reopening the profile. A
recipient receipt certifies delivery while that cleanup may still own its lease.

**Evidence:** pause actual expensive work after admission and assert availability
of the unrelated guard or operation. Release the pause and verify the final data.
See the attachment preparation and document-scheduler regressions in
[account sync tests](../crates/mesh-talk-core/src/node/account_sync/selection_tests.rs).

Reuse an immutable certificate binding through the owner that validated it on
admission and reopen. A hot membership query must not clone/sort the full roster
and reverify signatures per row/page. Keep exact account and exchange-key checks,
and retain current policy/revocation fences. The
[roster regressions](../crates/mesh-talk-core/src/node/account_devices.rs) count
actual verifier calls through `Node::certified_sibling` while rejecting forged
admission/reopen records and substituted exchange keys.

A request that commits an outgoing message outside the desktop composer must
invalidate the desktop history projection on first acceptance. Keep the
first delivery attempt with the durable worker when an HTTP request can end
earlier. The [phone submission test](../crates/mesh-talk-core/src/node/browser_access/account.rs)
checks the pending claim, visible history and unchanged revision on retry.

Test lease expiry before account fanout separately from retry after sibling
confirmation. A durable mailbox destination must survive the loss of a live
route without authorizing a new device from discovery alone. The
[account reply test](../crates/mesh-talk-core/src/node/delivery_runtime_tests.rs)
checks the offline device can decrypt each copy and excludes a sessionless
introduction. The [directory tests](../crates/mesh-talk-core/src/node/peer_directory.rs)
cover presence renewal, restart and conflicting account roots.

Async discovery observers must use the existing owned asynchronous peer-cache
snapshot and preserve persistence errors. The synchronous desktop convenience
snapshot writes storage and converts errors to an empty roster; polling it can
block the observer's reactor or misreport failed persistence as discovery latency.
Native queries release the runtime slot before awaiting that owned work and
recheck the exact installed Node before publishing; a replaced or removed runtime
cannot supply the new session's peers. The [peer-query controls](../src-tauri/src/chat_commands/account.rs)
exercise real cache failure/recovery through the managed command and separately
hold its observer boundary to verify slot progress and stale-result rejection.
The [account-login fixture](../src-tauri/src/shared_account_login/tests.rs) retains
an exclusively bound loopback socket through runtime startup. Its single signed
probe must identify the source device and account within the existing deadline.
A real cache-path failure must preserve the cache API's error chain rather than time out. This
control proves error visibility, not the cause of an earlier hosted timeout.

When a discovery test distinguishes a cached endpoint from a new explicit
target, give each receiver its own bound UDP port. Verify the signed device
and exact socket address before testing route policy. The [invisible restart
test](../crates/mesh-talk-core/src/node/runtime_privacy_tests.rs) checks the
persisted loopback route without live presence before testing refusal and
subsequent delivery.

Bounded background traffic can still starve interactive work through a shared
kernel send queue. Keep Linux subnet sweeps off the discovery listener. Verify
the source port separation with
`fallback_sweep_leaves_linux_routed_sender_independent` and exercise a routed
query during a sweep on a sparse LAN. Retain per-packet visibility checks.

Freeze coverage for a watched pass. A shared retry cursor can move during an
await and cannot prove that a captured set was visited. Test a partial last
batch with a competing cursor writer in
`watched_drain_freezes_start_and_never_wraps_a_partial_batch_twice`.
When a relay invalidates a subset, map the sorted scope order back to exact
peer positions. Retain the absolute repair deadline across notifications and
require a new baseline on local or membership changes. Exercise both mailbox
forms, replacement stores and the highest mask bit in
`watch_deltas_preserve_scope_owners_and_never_extend_full_repair`.
Check delayed local invalidations against the starting epoch of a completed
pass. A pending timer can outlive the change it represents. Keep the remote
notification and repair deadline intact when the completed pass covers it.
Verify a later commit, an active pass and an unavailable writer fence in
`local_repair_preserves_only_watches_covering_the_committed_source`.
An async timeout cannot preempt synchronous preparation within a poll.
Before starting network work, check whether that preparation consumed a
previously live idle deadline. Preserve the earlier timer owner and test
both local expiry and a slow remote response with `drain_budget_tests`.
When a suspended future and its timer are both ready, check the deadline
before polling work that can dispatch another request. Exercise the late
poll explicitly with a paused clock and preserve any earlier renewal.
Use the route timing owner's `poll_before` for deadline-bound network turns.
Keep the original start when a control budget grows. Whole-dial expiry must
drop queued routes without attributing a remote timeout or initiating a new
connection. Exercise both outcomes with the `dial_deadline_` regressions.
Include the transition from negotiation through lease admission and receipt
loading, and first and retry GETs after local binding checks. Verify zero remote
body reads on expiry and one on recovery in
`incremental_receive_batches_retained_prefix_and_fetches_new_tail`.
Cover an empty control queue and a completed mailbox separately. A terminal
save can exhaust the local allowance without undoing the commit. Exercise
`incremental_receive_batches_retained_prefix_and_preserves_completed_drain`
on a fresh clock when a real socket owner derives its deadline from
`std::time`. Resuming a paused runtime keeps earlier clock advances.

Distinguish a worker slot becoming free from a source becoming dirty.
Check for an unread suffix in the same snapshot as the page. Preserve
overflow and a concurrent rewind until the queue can accept more. Exercise
`account_fanout_retirement_does_not_rescan_a_settled_journal` and
`stale_fanout_handoff_preserves_concurrent_overflow_rewind`. Count queued
and active owners together when limiting borrowed capacity. Test a fast
refill between two worker returns and a newer revision after an admission
gap with `journal_refill_cannot_borrow_again_while_the_first_group_runs`
and `journal_refill_refreshes_pending_revisions_past_an_admission_gap`.
Repeat the same return order through the next deadline and verify that
both the unread tail and the returned revision eventually run.

Distinguish a consumed cleanup budget from remaining work. A producer may
need to yield after its final mutation even when the maintenance consumer
can go idle. Check exact budget boundaries and rollback of the retirement
marker with `selection_retirement_wakes_local_cleanup_without_network_source_change`
and `selection_retirement_recovers_when_cleanup_rolls_back`. Reuse the
cleanup owner's continuation decision only when later arrivals have an
independent wake. Read flags alongside their publication authority before
cleanup. Recheck flags that the cleanup itself can change before going
idle. Count probes on an actual owner turn in
`quiet_profile_turn_checks_cleanup_and_empty_retry_cut_once`.
When derived progress is isolated from source notifications, return an
explicit continuation even for a cleanup page that leaves the cursor
unchanged. Restrict writes at the database boundary and test rollback
of a trigger crossing that boundary. See
`profile_scan_checkpoints_are_local_until_publication` and
`profile_scan_reopens_and_stale_work_is_cleaned_within_budget`.

Separate an idle deadline from a fairness cap when validated work can span
multiple exchanges. Report accepted progress at its owner before any later
await, including when a batch replaces individual reads. Exercise both
deadlines with `drain_budget_tests` and contrast an entirely retained page
with an empty delta in `incremental_receive_batches_retained_prefix_and_fetches_new_tail`.
Keep deadline observation separate from permission to extend it. Pass
the same deadline through receive-only variants so local preparation
can stop before network I/O. Exercise expiry and successful retry in
`phone_mailbox_without_presence_imports_once_after_restart`.

An empty discovery snapshot admits no blocking cache task. A relay drain with
no relay candidates must return before consulting historical peer proofs. A
retirement fixture that holds the cache writer must seed a signed peer so it
exercises real owned work. The relay discovery and runtime retirement tests
cover these two paths separately.

Charge repeated background wakeups before expensive shared preparation
when only a blocked destination could benefit. Preserve independent
member routes, policy changes and uncertainty about the change history.
An empty replay can spend no credits. Also limit its preparation before
the credit check, with no periodic wake when inputs settle. Exercise both
available and exhausted credit and a fixed deadline. Test changes from
both sources in one observation as well as on separate wakes. A single
watch notification can cover work with different scopes. Classify each
committed change while both versions are available. A consumer may
skip work only with an unbroken history and its own cursor. Retain
the full revision for other consumers. Check the authority revision
regardless of which wake arrived first, as in
`direct_control_routes_policy_changes_bypass_roster_cooldown_and_preserve_the_first_reason`.
See
`office_endpoint_bursts_coalesce_without_postponing_members_or_role_changes`
and `direct_control_routes_scope_persisted_proofs_and_endpoint_changes`.

Sharing a read must not join unrelated latency dependencies. The roster owner
shares only peers and people; conditional group metadata runs outside session
and runtime-slot guards through participant-owned work. The held-metadata and
cancelled-observer controls in [owner commands](../src-tauri/src/owner_commands.rs)
require unrelated identity/peer progress and retirement to await the actual
worker. Frontend roster tickets belong to one invalidation, preserve original
evidence age and never carry a result into another runtime generation.
The same rule applies to [channel custody reads](../src-tauri/src/chat_commands/channels.rs).
Their held-read regression checks that both a transient app lock and same-owner
replacement can proceed while the batch is held and can fence its result.

## R03: Actual work owns its lifetime

A pooled connection can outlive its last page. Keep the selection pinned
while a cursor still needs it. After the final reply, test that a second
consumer can check out the same qualified work before disconnect, as in
`exhausted_recent_page_returns_warm_range_before_disconnect`.

Treat callback identity as a lifecycle input when a library uses it to
attach listeners or measure DOM geometry. Check ordinary rerenders with the
[actual virtualizer](../frontend/src/features/chat/useConversationViewport.test.ts),
then replace its element and verify cleanup and fresh measurement. A mocked
viewport cannot detect listener replacement inside the library.

A hold shortcut survives focus moving from its trigger to the active control.
The input owner should observe key release and actual window deactivation.
A capturing window blur listener also sees descendant focus changes and can
cancel its own operation. Exercise the focus transfer, continued work and
release in a real browser. Retire the gesture when capture ends, including at
a deadline. A delayed key release must never stop review, retries or a later
take. A busy renderer or a late browser observation can skip a displayed
second. Check exact ticks with the controlled clock in
[VoiceCaptureDialog.test.ts](../frontend/src/features/chat/VoiceCaptureDialog.test.ts).
In a live browser, require a valid timer to reach the minimum elapsed time
within the assertion deadline. The timer shows whole seconds while file
metadata rounds elapsed time. Compare the saved previews to prove the new
take is longer and verify restoration after a failed send too.
See [voice input](../frontend/e2e/voice-message.spec.ts).

Exercise related operations together when claiming that a live socket
eliminates polling overhead. Sequential requests can hide contention for
the same slot. Count fallback calls as well as frames, cancel the waiting
caller and retire the connection before a late reply. The
[office custody tests](../services/public-post-office/custody.test.mjs)
cover paired renewals. For directory fan-out, compare the identities
observed on a complete page with a partial page and expired evidence.

For bridge cursor handoff, stop the subscription, local polls and retry
chains together. Wait for the admitted storage and network work to retire
before reporting that the replacement may start. Guard cursor publication
when a custody reply can outlive its session. The
[public office custody suite](../services/public-post-office/custody.test.mjs)
holds an acknowledged deposit through shutdown and checks the original
event ID and cursor after restart.

Separate successful completion from cancellation when intermediate events
can be coalesced. Apply the final value on success. On cancellation, release
only resources still owned by that operation without replaying stale state.
For linked input, pair `normal_and_interrupted_drags_release_once` with both
[non-posting native fixtures](requirements/remote-control-requirements.md#experimental-desktop-input).
Check a different final position, a partial post and a local cursor move.
Acquire and verify local pointer capture before committing a remote press.
Exercise [capture refusal and cleanup](../frontend/src/features/chat/linkedInputEvents.test.ts)
and check the host input log in the direct media fixture. A failed capture
must leave no unmatched press even when the release happens elsewhere.

Verify each native termination entry before global resource cleanup. The
desktop exit owner must join storage users while the main loop can still
dispatch callbacks. A final exit notification is too late to start an async
join. Pair `competing_exit_requests_join_one_stop_and_hold_the_profile_fence`
with [the native window fixture](../src-tauri/examples/native-window-reopen-eval.rs)
using a disposable absolute root, `--hidden --native-quit`. Require
`native quit waiting for runtime reader` before `native quit reached Exit`
and verify the process status.

A native range operation can consult an implicit handle cursor even when it
accepts an explicit offset. Reserve the cursor across submission and actual
completion when the API can do this, and set the native position before each
request. A cancelled overlapped operation still owns its handles and request
storage until the operating system acknowledges cancellation. The Windows
[direct attachment loopback](../crates/mesh-talk-core/tests/raw_file_transfer.rs)
sends from a snapshot whose writer left the cursor at EOF, verifies transfer
from offset zero, corrupts a later batch and then checks resumed offsets and
exported bytes.

When retirement joins graceful producers, their startup wait must also observe
the shutdown signal. A rejected installation can start retirement while its
caller still owns the readiness sender. The
[`rejected_installation_preserves_reception_scope_and_joins_waiting_producers` regression](../src-tauri/src/runtime_bootstrap.rs)
exercises that rejection through the desktop publication owner and checks that
the earlier reception scope survives.

Keep concurrency capacity with the same actual owner as retirement admission.
Cancelling a scheduler must not release a serial maintenance slot while its
blocking worker or captures remain alive. Acquire only at top-level local-work
entries, outside business guards; keep network waits and leaf calls independent.
The `shared_local_repair_actual_owners` regressions hold real Profile work,
require account-local queuing, verify foreground Noise progress and retain dirty
follow-up or cancel the queued owner during retirement. The RuntimeWork
`local_repair_capacity_outlives_blocking_captures_and_panic` control checks capture,
output and panic cleanup before releasing capacity.

Before reopening a profile, consume and await `NodeRuntime::stop`; dropping the
runtime requests cancellation but does not join its actual storage owners. Keep
exclusive-open failures fatal rather than retrying around a live owner. The
profile lease's versioned diagnostic record distinguishes OS-lock writers from
legacy bare-PID writers. A saved PID alone cannot prove ownership across process
exit or reboot: unrelated processes can reuse it. Keep the kernel lock as the
authority for versioned records, preserve conservative legacy compatibility and
never unlink a lock path to recover. The
[profile lease regressions](../crates/mesh-talk-core/src/storage/profile.rs)
exercise reused live PIDs after simulated crash release, actual child-process
termination, real contention and malformed records without mutation. The
[cached-route restart fixture](../crates/mesh-talk-core/src/node/runtime_privacy_tests.rs)
awaits both original runtimes before asserting that an offline cached route is
not fresh presence; retirement's held-writer controls retain lease exclusion.
Take a final prepared-view cut after admitted producers and workers join: they
can publish views after the initial cancellation cut. Await that final cleanup;
`Drop` must not start new storage-owning work after an awaited stop has returned.
Release each guarded channel, including one that already returned EOF, before
closing its profile. The [I/O admission check](../crates/mesh-talk-core/src/node/privacy_runtime.rs)
captures privacy state and its storage handle. Rebinding a local channel
variable can keep the earlier handle alive until the end of the scope.
The [discussion restart test](../crates/mesh-talk-core/src/node/forum/tests/discussions/exchange.rs)
exercises a revoked connection and a second interrupted transfer before reopen.
Direct Node fixtures must also close work admission, join their accept owners,
drain actual admitted children/blocking captures, and consume `close_profile`
before reopening storage. Aborting and joining only the accept-loop parent does
not certify that its children released the profile. The
[retired-metadata recovery fixture](../crates/mesh-talk-core/src/node/unrestricted_messages_tests.rs)
retains durable history/search/backup assertions across that exact boundary.

A UI read watchdog retires observation, not the native operation. Coalesce a
same-owner/query refresh against the original promise until settlement, retaining
one valid follow-up; reset or query replacement must not let stale work publish
or block a new intent. The [Favorites store tests](../frontend/src/store/messageFavorites.test.ts)
hold the actual list promise beyond its UI deadline before requesting refresh.
The [serial view reader tests](../frontend/src/features/chat/useSerialPoll.test.ts)
apply the same lifetime rule to recovery timers and event coalescing, including
hidden views and a follow-up admitted after all 64 read slots were occupied.
The [notification permission tests](../frontend/src/lib/notify.test.ts) also
cover two foreground observers after the watchdog expires. Both share the
original native read until settlement, then the next activation may read again.
[Favorite attachment tests](../frontend/src/features/chat/favorites/FavoriteAttachment.test.ts)
exercise this rule for a shared file key and retain a pending invalidation across timeout.

Consume the canonical process owner's result contract rather than deriving a new
verdict from a diagnostic flag. Windows atomically terminates its owned job even
when empty, so verified `forcedRetirement` alone does not mean work leaked or a
successful test failed. Preserve the actual exit status and error, cancellation,
timeout and cleanup-verification results. The empty-job owner control and UI
runner outcome controls exercise that distinction.

Keep cancellation attached through owned log finalization. After command
closure, cancel unfinished log publication through the stream owner; partial
logs fail independently of the original exit status. Still join process-group
cleanup or verify the helper receipt: log closure cannot certify retirement.

POSIX process-group retirement proves only that group. A browser framework may
launch its web server in another group; use the actual tool's teardown protocol
and retain independent server-retirement controls in the UI command owner. Missing
cooperative teardown evidence cannot become verified cleanup merely because the
CLI exited or its group disappeared.
Tools such as Nextest and cargo-mutants create independently grouped children.
Killing their supervisor can close captured output while a real test remains
alive. Trace the tool's actual child ownership and shutdown protocol; neither
pipe closure nor the original group's disappearance proves retirement. The
[Linux mutation owner](../scripts/release/mutation-process-owner.py) uses a kernel
subreaper, pidfd-verified direct-child authority and one reaping loop across
normal exit and cancellation. If descriptor allocation fails, only a sole reaper
may signal a kernel-verified direct child whose status remains unreaped; consuming
that status before signalling would lose the identity guarantee. Child enumeration supplies candidates, not absence
proof; only kernel `ECHILD` after reaping establishes no owned descendants.
Missing, invalid or incomplete retirement acknowledgment keeps cleanup unverified.
Reserve the owner's bounded teardown window without changing ordinary callers'
defaults or using process names, stale PIDs or broad group sweeps as authority.
Actual direct-tool, nested-tool and active-build cancellation controls retain an
unrelated sibling and require acknowledged test retirement before returning.

Leader exit and output-pipe closure are separate lifecycle events. Bound draining
after owned-group retirement: an escaped descendant can retain inherited pipes
forever. Close only the owner's read ends, retain unverified cleanup and quarantine
its lease; the real detached-pipe natural-exit and cancellation controls exercise
this failure in the validation process owner.
Cleanup uncertainty is monotonic across cancellation and draining: successfully
retiring one group cannot clear an earlier unverified escaped-process boundary.
Retain the first failure while still awaiting every known retirement owner.

**Failure pattern:** cancelling an awaiter releases serialization or capacity while
its blocking worker, process or native provider continues; retries overlap, old
work writes into a new session, or shutdown waits for a worker while holding a
guard that worker needs to finish.

Name the owner of every task, timer, listener, subprocess, socket and permit.
Transfer required ownership into the actual work. Dropping an observer or timing
out a future is not evidence that external side effects stopped. Retain mutation
serialization and cleanup responsibility until real completion; bound admission
so repeated user retries cannot accumulate detached work.

In a retirement test, keep the parent alive while checking admission for a
blocked child. Closing admission can end a dispatch loop on its next spawn
and cancel its children. The [account network regression](../crates/mesh-talk-core/src/node/account_sync/selection_tests.rs)
drives the parent until the peer receives a request, holds the parent while
drain must wait, then drops it and requires drain to finish.

A permit declared inside a blocking closure drops before the closure's remaining
captures. When those captures retain Node or storage handles, waking retirement
at that point can make close-before-reopen fail. Use the existing blocking work
owner in [runtime work](../crates/mesh-talk-core/src/node/runtime_work.rs) for
[file/media maintenance](../crates/mesh-talk-core/src/node/participant_runtime.rs),
so captures and undelivered results are destroyed before admission is released.
Keep the direct capture-drop ordering regression, queued cancellation and
undelivered-output controls, and the real native observer Node-release assertion;
do not narrow that assertion to conceal another producer retaining the profile.

A same-profile restart fixture must consume the existing retired storage close
before constructing its replacement. Joining producers through `stop()` alone
is not the fixture's proof that all Node and storage handles have closed. Keep
`stop_for_storage().await.close()` failure visible, including retained-handle
rejection, and preserve the subsequent durable reopen assertions. The shared
settings projection/restart scenario exercises this boundary with its old weak
application token still present; do not replace closure with a sleep or remove
the restart tail.

Follow the existing retirement protocol: close admission, signal cancellation,
release guards needed for completion, join owned tasks and drain admitted work.
Uncancellable native work needs an explicit ownership boundary: retain the
operation's serialization ownership, but not unrelated runtime/session guards across
the provider call. Revalidate publication and compensate stale effects through
the owner. A timeout is not permission to abandon durable work or reuse its slot.
Revoking authorization must not erase the active worker's ownership token before
its matching completion releases runtime bookkeeping. Discard inactive scheduling
hints separately from retiring actual work and its permits.

**Evidence:** cancel the caller while work is paused; confirm retirement progress
where promised, retained serialization, eventual cleanup and absence of stale
publication. Include repeated cancellation and a successful noncancelled case.
See [shared login tests](../src-tauri/src/shared_account_login/tests.rs) and the
runtime lifecycle boundaries in [module ownership](architecture/module-boundaries.md).

## R04: Deadlines cover the whole operation

When a route stops replying after a commit, keep the authenticated
acknowledgement and the sender's timeout distinct. Before shortening the
wait, prove another route can accept this exact queued item. Exercise a
half-open connection after real custody in the
[phone office fixture](../scripts/validation/pwa-native-office-fixture.mjs)
and check the recipient copy and signed confirmation.

For optional request fields, test omission through the form, host and actual
wire format. If a service requires a value, keep discovery and the confirmation
probe inside one setup deadline. Never replay user content to infer defaults.
The translation host covers both paths in
`translation::relay::tests::optional_model_is_resolved_only_during_setup`,
with the blank-field flow in `frontend/e2e/minimum-window.spec.ts`.

**Failure pattern:** each route or phase has a timeout, but queueing, admission,
serial alternatives or retries make the complete user operation effectively
unbounded. A generic timeout error also triggers the wrong retry/recovery path.

Use the existing owning budget for the whole logical operation, including permit
waits and all alternatives; carry its remaining time into subordinate work where
needed. Distinguish observation deadlines, admission refusal and transport failure.
A mutation may retry immediately only when its owner establishes that admission
ended before staging or commit, or provides an idempotency guarantee. Preserve
the same scope and bound consecutive attempts. The [desktop reception tests](../frontend/src/store/chat.test.ts)
cover delayed admission, no premature ACK, replacement errors and logout.

Scope a failed integrity check to the independently verifiable range.
For [Drive repair](features/mesh-drive.md#resumable-repair), retry a holder only after
the verified offset advances. Transport failure retires the holder for the
operation. The [storage loopback](../crates/mesh-talk-core/src/node/drive/stores.rs)
checks both complementary corruption and exhaustion at one offset, including
preservation of the destination.

Preserve the owner-defined retry policy and original operation identity. Do not
reset the overall budget on every attempt or increase it just to hide a hang.
The [linked-adoption admission regression](../src-tauri/src/runtime_admission.rs)
holds the initial node lock through the deadline and checks that releasing it
cannot launch the expired request.

For a permission that depends on a refreshed snapshot, keep one deadline
across coalesced reads. Reject late results even if a suspended renderer
processes the reply before the timer. Release the dependent permission on
timeout while keeping the native read counted until it settles. The
[linked view tests](../frontend/src/store/linkedView.test.ts) cover a stalled
refresh during sharing and an invalidation that requires a second read.

Before opening a system permission prompt, check the live session and the
exact displayed snapshot in the user gesture. Invalidate the snapshot
synchronously so a click before React commits cannot reuse it. The
[remote access settings tests](../frontend/src/features/chat/settings/NotificationSettings.test.ts)
exercise that click, a delayed read and explicit recovery.

For time-limited permissions, check wall time and monotonic elapsed time
at the point of use. A suspended clock or a system time correction can make
either measure alone undercount elapsed time. The
[linked view tests](../frontend/src/store/linkedView.test.ts) advance each
clock independently before a delayed timer and check rollback at admission.

For a renewable heartbeat, test silence **before** a message refreshes the
deadline. Recheck queued actions at dispatch. Accept each pong only once
for an outstanding ping. Keep socket liveness separate from request health.
Bind renewable projections to the subscription and verified snapshot that
produced them. Invalidate before accepting a replacement and recheck after
asynchronous proof verification. The [desktop freshness test](../services/public-post-office/custody.test.mjs)
races a signed renewal against a directory change and rejects a different
subscription nonce. A revoked subscriber may never reconnect. On loss of a
live subscription, invalidate its projection and recheck a visible directory
once. The [revocation scenario](../scripts/e2e/pwa-enrollment.mjs) requires
the directory itself to reject the phone and clear the rows.
The [phone diagnostics check](../scripts/validation/pwa-shell.mjs) interleaves
a service error, a heartbeat and a successful request. Only the last can
clear the failed request. The [foreground heartbeat tests](../services/public-post-office/custody.test.mjs)
advance the monotonic clock ahead of the timer queue and close the listener
from inside a readiness callback. The [linked control tests](../frontend/src/store/linkedControl.test.ts)
deliver a recent challenge reply after silence but before the next tick,
and vary wall and monotonic time independently while input waits.

Immediate best-effort sends must reuse the bounded delivery exchange owner;
wrapping only the background retry leaves the public send waiting indefinitely
after a peer authenticates but stops replying. Direct and relay alternatives
must progress independently, with one network deadline across the immediate
fanout. Deadline cancellation drops unfinished channels without confirming or
discarding the accepted intent. The `immediate_delivery_` regressions in
[delivery runtime tests](../crates/mesh-talk-core/src/node/delivery_runtime_tests.rs)
hold real authenticated requests, require relay custody before releasing the
direct peer, then qualify socket closure and restored capacity after expiry.
Their virtual clock advances only the network deadline; synchronous recovery
and storage lookups remain outside that interruptibility evidence.
When moving a caller onto this shared exchange, revalidate its file consumers.
The consented-file relay fallback in the same test owner rejects receipt control
after failed payload custody, keeps the accepted card pending, then verifies the
real relayed offer, consent, encrypted chunks and final recipient bytes.

When a logical request can settle from the first successful route, do not delay
its durable checkpoint until other routes finish. The owning task must stop
losers, release their permits, and recheck the exact captured demand before
retiring it. A fixed outer deadline must not silently override a progress-aware
transfer budget. The [group file custody regression](../crates/mesh-talk-core/src/node/group_file_delivery_tests.rs)
stalls an alternative relay while a healthy relay confirms the requested data.
When live source checks straddle network waits, separate immutable decoding
from current availability. Exercise same-length body corruption, binding
replacement, recovery and a new attempt in
`group_file_attempt_rechecks_bytes_without_redecoding_unchanged_chunk_manifests`.
When two committed withdrawal markers share a profile, read both against
the same host and event in a single snapshot. Never reuse the result across
a network wait or substitute it for logical alias resolution. Test each
marker independently on a warm attempt and reject cross-host matches in
`group_file_warm_offer_rechecks_both_local_marks_in_one_read`.
When a repository fills short pages from the start of a rotating queue,
clip the result to the current sweep before loading dependent data. A full
page can contain only previously examined keys. Test the exact page size,
one additional key, a missing boundary and a failed first lookup. The
[channel repair owner](../crates/mesh-talk-core/src/node/channels.rs) checks
these cases with the `channel_custody_batch_`, `channel_custody_cursor_`
and `channel_custody_retry_turn_` regressions.
Before advancing a batch cursor, allow time to finish the next unit and
acknowledge the batch under the original deadline. A short batch can still
have pending work. Preserve its continuation separately from the actual
completion count. In the [relay tests](../crates/mesh-talk-core/src/postoffice/federation/indexed/reusable.rs),
`slow_mailbox_finishes_before_resuming_on_the_same_socket` checks a delayed
reply, the next selected mailbox and the return to idle.
For a batched transfer, count inventory exchanges and payload frames separately.
When a selection crosses a network wait, distinguish the evidence required
to transfer selected data from the evidence required to certify convergence.
Inject an append between selection and staging. Verify the exact durable IDs,
reject an expanded selection, and require fresh confirmation before skipping
the next comparison. The [federation regressions](../crates/mesh-talk-core/src/postoffice/federation/indexed/conditional/tail.rs)
exercise both boundaries.
When a paged inventory races an append, test both a retained digest and
an overwritten one. A result from the original boundary can advance the
current exchange only if its exact revision and epoch are still provable.
Check the follow-up and return to idle in
`full_inventory_sends_the_captured_digest_then_delivers_the_late_append`.
When removing duplicate scope reads, preserve version evidence across
the transition to an empty scope. Compare actual statement executions
separately from guard counts in `mailbox_version_reads_reuse_the_validated_scope`.
When a lifecycle rule omits a local entry from a comparison, distinguish
temporary ineligibility from absence before requesting the remote entry.
Exercise an unrelated transfer while the first entry is retiring and retry
after cleanup in `retiring_mailbox_does_not_abort_other_federation_rounds`.
Losing a final acknowledgement can leave two valid local checkpoints at
different revisions. Exercise that asymmetric state on a populated store.
When the responder retains a prior comparison, bind its exact stamp pair to
its own checkpoint, validate the entire intervening range and bound eviction.
Measure write amplification as well as eventual delivery with
`missed_equality_ack_keeps_the_last_shared_append_base`.
Disconnect the receiver after a committed prefix, then check exact missing IDs,
order and reservation release on reconnect in
`budgeted_federation_reconciles_chunk_frames_in_bounded_bursts_after_disconnect`.
For durable range transfers, let new payload work advance through bounded
network and checkpoint operations. Bound ordinary and parked control waits
separately from final verification and receipt delivery. A repeated range or
replayed checkpoint does not renew the sender's wait. Keep any scheduler slice
explicit with a durable resume boundary.
The [PlainTcp protocol tests](../crates/mesh-talk-core/src/node/session/raw_file/parallel.rs)
exercise delayed verification, range replay and recovery from a failed lane.
The [sender deadline tests](../crates/mesh-talk-core/src/node/session/raw_file/deadline_tests.rs)
also cover a large silent source and a receipt that arrives after the scan budget.

Check cancellation cleanup and late completion as well as elapsed time. Async
timers cannot interrupt a thread blocked in a synchronous mutex, native call or
filesystem syscall. Such a path also needs R01–R03. Budget values remain in the
[network contracts](network-design-reference.md#8-resource-budgets-compatibility-and-performance)
and implementation, rather than a second set of constants here.
Browser observations carry the caller's remaining budget into the browser, then
use a monotonic deadline before and after DOM sampling. A delayed timer cannot
make a late visible sample timely. The [group preparation controls](../frontend/e2e/group-reception.spec.ts)
and [memory controls](../frontend/e2e/memory.spec.ts) reject expired callers and
samples that consume the remaining time; clock overrides stay in synthetic
protocol controls, separate from application journeys.

When a receiver checks a remote issue time against its local consent or restart
time, define the allowed clock skew together with the replay boundary. Exercise
both signs of skew and a pre-revocation packet delivered immediately after
re-enrollment. The [relayed call tests](../crates/mesh-talk-core/src/node/call/relayed.rs)
cover these cases before a device accepts an offer.

**Evidence:** stall admission and a later network phase separately, use multiple
candidate routes, and verify permits/socket owners are released. Check that an
expired preflight has no partial durable mutation. Examples live in
[privacy runtime tests](../crates/mesh-talk-core/src/node/privacy_runtime_tests.rs)
and [group invitation tests](../crates/mesh-talk-core/src/node/account_group/tests.rs).

Keep required verification inside the operation's deadline. A renderer
probe that repeats the same network work before submission bypasses that
budget. Exercise a dropped handshake followed by a successful retry in
`new_account_group_retries_a_dropped_handshake_without_claiming_an_old_client`.
The [creation dialog tests](../frontend/src/features/chat/CreateChannelDialog.test.ts)
check that a batch failure preserves the selection without assigning blame
to every participant.

For request/reply negotiation over periodically refreshed routes, budget each
delivery leg and remote processing separately from media stall detection.
Exercise a valid reply after both refresh waits. The group voice fanout browser
scenario checks that two listeners bind to the resulting downstream grant.

## R05: Bounded work must also make progress

Bound the work between two opportunities to reconsider queued arrivals.
An individual request limit still lets a chain of presence, download and
upload operations monopolize a paced writer. Preserve the ordinary scan
position independently of urgent work and test both directions with a
continuously eligible backlog. The account connector regression
`pushed_read_and_live_upload_interrupt_but_never_erase_the_repair_turn`
checks this interleaving without relying on wall-clock speed.

When racing transfers, identify what each success proves before cancelling
the other work. A storage acknowledgement can arrive before the transfer
most likely to reach the recipient. In the delivery worker,
`relay_custody_preserves_only_an_inflight_origin_for_a_bounded_turn`
checks both early cancellation and the upper limit on retaining a stalled
transfer. Preserve the outer deadline and prohibit new work after success.

When prioritizing an item outside a page, advance the resume cursor only
through the contiguous prefix. The mailbox regression
`cancelled_early_target_keeps_the_first_ordinary_history_row_pending`
interrupts the transfer immediately after the early upload and verifies
that the entire original selection remains recoverable.

Check both the member eligibility time and the parent worker wake time.
A short local deferral can inherit another group's long failure backoff.
`group_recovery_pressure_deadline_survives_unrelated_failure_backoff`
checks the earlier wake, repeat pressure and retirement on a clean pass.

For pipelined requests, bind each reply to its position and exact scope.
Retire the stream after a partial or mismatched response. The mailbox test
`cold_publication_bounds_tcp_probe_windows_and_repairs_missing_rows`
replays a reply and checks recovery on a fresh connection.

Normalize storage markers before using counters for scheduling. A pending
test notification uses a negative marker until the first send. The
[office alert test](../services/public-post-office/custody.test.mjs) checks
the first retry delay and the terminal attempt count through the storage adapter.

Check the serialized size at the narrowest delivery boundary, including
text encoding, signatures and envelopes. For replaceable signed state, test
that a previously stored oversized record cannot block a later valid update.
The avatar loopback regression exercises both publication and peer receipt.

When a preflight check can stop a producer, verify that recovery does not
depend on the refused operation reaching a later admission gate. Exercise the
boundary with no further writes from that producer, including reopen and an
idle check after recovery. The indexed relay regression
`full_attachment_budget_recovers_before_another_append` covers this case.

When independent queues share worker slots and retry timestamps, check each
queue can wake without entries in the others. A failed explicit group file
copy can remain eligible with optional attachment history disabled.
`explicit_data_retry_wakes_without_a_sibling_attachment_page` checks the
earliest deadline across pages, admission at expiry and return to idle.

A recovery deadline must survive unrelated demand changes on a shared timer.
[Desktop identity recovery](architecture/scheduled-work.md#desktop-identity-recovery) exercises
this with continuous group updates in `repairs failed boot despite group churn`
and checks transient pressure and revocation in `bounds running identity recovery`
in [chat tests](../frontend/src/store/chat.test.ts).

For WebRTC setup, a slow interface can keep ICE gathering after a usable
relay candidate arrives. The foreground call owner may send the authorized
candidate within the original deadline. Require a candidate and verify the
selected pair, advancing audio in both directions and track cleanup with
TURN blocked in `scripts/validation/pwa-live-call.mjs` using `PWA_TEST_TURN=1`.

In isolated browser LANs, prove the [gateway path](../frontend/e2e/helpers/turn-network.ts)
with translated flows and return packets on both sides. A route in the client
and a listening TURN process do not prove that an internal bridge passes
traffic. Compare the zero-flow direct attempt with the relay-only call.

### Separate account completion from per-device evidence

When one device confirms during fanout, evaluate each in-flight result
against its exact destination and evidence source. The delivery worker may
stop redundant relay uploads on custody. Only the recipient can supply its
own confirmation. Exercise the actual worker after the first confirmation
in `account_dm_mailbox_retry_keeps_second_receipt_after_first_device_confirms`.
A store-only test misses retirement performed by the worker.

### Wake consumers at the commit that creates their work

A retry that reuses a committed record can skip every first-append action.
Publish the local wake before awaiting another destination and bind any
durable notification to its own ticket. Stall an independent copy, fail
it, then retry the same envelope. Check one record and one wake per
eligible path in the public custody test
`a stalled direct copy cannot suppress committed mailbox wakes`.
For bidirectional forwarding, freeze inventory and exercise each ingress
through its actual commit owner. Check
`upstream_return_reaches_participant_during_frozen_inventory` and
`upstream_chain_requires_participant_and_rechecks_after_ready`.
Do not let imported replicas initiate another search.
When a broad repair and a fresh arrival share a wake, preserve both
obligations through the producer, wire format and consumer. Interrupt
the first notification, commit a second envelope, then check the read
priority and the legacy repair signal in
`a pending transit wake keeps the new mailbox urgent without losing repair`.

### Share a writer between live mail and catch-up

A changed mailbox can preempt a backlog only if the next ordinary turn
retains its independent scan position. Respect retry deadlines in both
lanes. Commit a paced export before yielding. Exercise sustained changes
at one hot mailbox while all other mailboxes remain pending in
`new_mail_preempts_history_without_moving_the_fair_cursor_or_bypassing_retry`.

Test an entire backlog of changed mailboxes, including the case where
all have already requested expedited work. An exact live ID and a pushed
read must still overtake repair. See
`directed_mail_overtakes_all_changed_repair_routes_and_keeps_scan_fair`.
Race the two admission paths in both orders. When a repair wins,
deduplicating the durable write must still allow a verified live offer
to wake the exporter once. Repeat that exact offer and require no second
wake. See `trusted_sql_relays_reconcile_actual_opaque_events_over_tcp_noise`.
When restoring service, publish only current, activated routes without
waiting for each historical exchange. Exercise absent, gated and foreign
checkpoints in
`restored_authorized_outlet_does_not_wait_for_history_or_reopen_a_phone_gate`.

For live transport failures, exercise both recovery from a single
disconnect and sustained failures with more than one mailbox. Assert
the exact-ID acknowledgement before a repair round can rescue it. Keep
a failure marker past its first retry deadline so another mailbox
cannot reset the shared penalty. See
`upstream_return_reconnects_after_authenticated_transport_loss` and
`a_failing_neighbour_only_gets_one_fast_probe_across_mailboxes`.

A request deadline begins after dispatch. Test waiting time separately
by holding all slots while new work arrives. Require both the newest
eligible item and the existing head to advance. Repeat with negative
replies on every recent turn to catch retries displacing ordinary work.
See `recent_misses_leave_the_oldest_eligible_offer_in_place` and
`fresh_live_mail_overtakes_a_burst_during_frozen_inventory`.

### Admission and retry deadlines

When a fixture drives recovery without its scheduler, count eligible
attempts and include any wait in the original deadline. In
`group_chain_waits_for_sharing_and_recovers_after_bridge_partition`, a
restored listener at the same address can retain its retry deadline.
Observe the upstream member's remaining delay for the current route
before driving another pull. Preserve the partition and require both
original messages downstream after recovery. Keep the restored listener
runnable during local projection work. Check that both messages reached
the bridge and neither reached either downstream peer before restoring it.

A rate limit per retry can still cause repeated network reads for an unchanged
rejection. Check actual body reads through the backoff ceiling and interrupt the
longest wait with changed policy. The mailbox regression
`incremental_receive_paces_unchanged_rejection_without_consuming_pending`
keeps the ID pending and tests both the reset and the next short deadline.

For multi-step deliveries, separate readiness for the next frame from
completion of the whole attempt. Preserve failures across a successful dial
and intermediate frames on unchanged routes. Exercise fail, reconnect, clean
frame and fail again with a synthetic clock. Check both immediate continuation
and increasing delay in `file_scheduler_preserves_candidates_and_clean_same_phase_boundaries`.
At retirement check both notification streams. A private destination affects
sender progress only after commit and cannot reopen group file discovery.

When an online transition is consumed once, retain the selected device and scan
cursor across transient local errors. Exercise recovery with the original device
still online and two pending items. Reconnecting the fixture can hide lost work.

When a read refreshes an expiry timer, apply the same live-entry filter to
the rendered rows and the next deadline. Storage may return an expired row
again. [Drive access](../frontend/src/features/chat/drive/DriveAccess.tsx)
checks both pages at one observation time. Its [regression](../frontend/src/features/chat/drive/DriveActions.test.ts)
returns unchanged stale rows across expiry and asserts the read count after
returning to idle. When a deadline and foreground activation coincide, handle
expiry once before admitting a refresh. Test both events together and cancel
queued callbacks on retirement, as in [Drive scheduling](../frontend/src/features/chat/drive/driveScheduling.test.ts).

An expired retry deadline is not runnable work while all actual slots are occupied
or its required source is unavailable. Wait for capacity release, a relevant
change or a future deadline; repeatedly selecting a past timer can otherwise spin
without admitting work. Anchor failure cooldown to actual read/attempt completion,
including after a held operation. The [profile publisher owner](../crates/mesh-talk-core/src/node/runtime.rs)
and [runtime controls](../crates/mesh-talk-core/src/node/runtime_routed_tests.rs)
retain real held connections, pending retries, storage recovery and a fixed repair
that continuous irrelevant observations cannot postpone. When several paths
can finish one job, retain the successful path if it determines which changes
invalidate the result. Exercise a mixed set of successful, failed and running
jobs on the same wake in `profile_republish_relay_change_reopens_only_dependent_work`.
Replacing an attempt owner must fence late completion. Give reusable local
preparation its own dependency check and retain its original age across
replacements. Count body reads even when the durable ID is unchanged, as in
`profile_publisher_relay_only_retries_keep_the_prepared_contact_pair`.
The [badge writer tests](../frontend/src/lib/badgeSync.test.ts)
check both the native call limit and the absence of scheduled retries while every
slot is occupied. A bound on call count alone can conceal periodic empty wakes.

Test capacity isolation with competing sockets still open. A separate FIFO
cannot guarantee progress when active owners already hold all permits.
SessionPool owns the class permit through actual socket and reception release.
Exercise simultaneous send, mailbox and inbound admission in
`background_saturation_preserves_send_mail_and_inbound_until_socket_drop`
and stalled direct delivery in
`immediate_delivery_uploads_while_authenticated_direct_sync_is_stalled`.
Keep retained retries and idle reuse from inheriting reserved capacity.
Derive saturation from the classes eligible for the operation. An inbound
listener uses common and inbound permits even when directional headroom
remains. Pair `saturated_idle_authenticated_inbound_sessions_do_not_block_a_fresh_control_peer`
with `linked_view_checks_the_noise_account_before_sending_an_offer` to
exercise idle retirement and chat admission during a live handshake.
Drop each rejected test channel before starting an independent rejection
case. A receive error alone does not release its local socket permits.

Select serialized admission budgets with the caller's error and deadline contract.
Bounded delivery can explicitly wait through one valid slow authentication owner,
but short account negotiation must first receive local backpressure and retain
its verified progress. A global longer wait can instead let the outer deadline
misclassify local contention as a peer failure. Keep admission policy separate
from queue priority, retain outer deadlines and consume no TCP permit while
queued. The [session pool regressions](../crates/mesh-talk-core/src/node/session_pool.rs)
exercise both default local backpressure and explicit route-progress handoff;
account document/history controls require retained digests, pending demand and
recovery without a false sync error. The same module retains bounded saturation,
cancellation and priority-fairness controls.

For a read-only probe that waits on local socket pressure, fill the peer's
slots and observe rejection before releasing one. Check that the same turn
can send the exact query. Replace the route during the wait and require
the old turn to retire. Close the connection after reading the query to
check that no reply is inferred or query replayed. See
`missing_sibling_custody_report_` in the
[channel recovery tests](../crates/mesh-talk-core/src/node/channels.rs).

For [device pairing](../crates/mesh-talk-core/src/node/pairing_selection_tests.rs),
exercise the real endpoint gate before the first request. Hold it past
ordinary backpressure, verify that the invitation and TCP capacity remain
untouched, then require one authenticated exchange. Also hold it through
expiry and check the next waiter's admission. In the [desktop login tests](../src-tauri/src/shared_account_login/tests.rs),
a login collision must reach the specific preflight rejection. A connection
failure can leave local storage intact without testing any collision rule.

Classify a disconnect consistently at request, receive and cursor recovery.
The [GroupControl tests](../crates/mesh-talk-core/src/node/account_documents/sync.rs)
cover host-aborted sockets, retained page deadlines and rejection of malformed
input. A local abort says nothing about optional protocol support. Keep
authorization and terminal page validation in force across interruptions.

Exercise capability recovery with a pending operation after its publisher has
returned to idle. A status query can itself wake the publisher. In
[`old_operation_source_never_receives_an_unsupported_send_body`](../crates/mesh-talk-core/src/node/account_group/tests/messages.rs),
hold the authenticated response through the first signed publication, then
require the same request to appear in the next signed document with periodic
repair and status polling disabled. Check that a plain renewal stays idle.

When an owner streams retained history through a smaller transport envelope,
handle permanently unrepresentable records separately from retryable storage
errors. The mailbox-only DM recovery test starts with an oversized parent held only by its sender. It requires
relay custody, recovery of the exact signed parent, and recipient confirmation
for both messages.

The participant relay owner distinguishes local resource deferral, a stale
store cursor and local channel admission denial from relay failure. These
outcomes preserve relay health and stay under the operation's retry pacing.
Route failures still activate the relay cooldown. The
[candidate ranking regression](../crates/mesh-talk-core/src/node/delivery_runtime.rs)
requires a measured healthy relay to stay eligible after each local deferral.
Preserve typed admission errors through the caller that records relay health.
Exercise `delivery_pull_local_socket_pressure` through the actual pull
and custody paths. Exhaust local peer sockets and check that work stays
pending. Release the sockets and verify immediate retry. Change the privacy
generation while a custody reply is in flight. Reject the obsolete reply,
keep the message pending and allow a fresh operation on the same relay.
A remote authentication failure must still trigger the cooldown.
Classify an unreachable endpoint by connection phase, elapsed time and
admission class before recording a slow route. Check both sides of the
threshold in `slow_route_cooldown_` and preserve the separate historical
probe policy. When a backoff can outlast failure memory, test the first
eligible retry after the longest delay. Use the actual scheduled expiry
to age the streak. Skips cannot extend it. Exercise
`slow_connect_retry_bounds_one_hour_of_repeated_speculative_tcp_failures`.

For a live direct send, occupy every socket for the exact device while
leaving global capacity available. Release one after the first local
admission failure. Require the original send to reach the peer without
another discovery event. The `live_payload_resumes_after_same_peer_capacity_returns`
loopback test separates remote storage from recipient confirmation.
Also hold the sockets beyond the bounded wait. Clear queued presence
events and release capacity after both dial scopes have failed. Require
the claimed original to arrive without a new send or discovery edge in
`claimed_live_payload_recovers_after_peer_wait_expires_without_new_presence`.
A wake cannot restore a consumed queue entry by itself.
Exercise both claimants. An immediate flush can win the same claim as the
worker. Verify the handoff with `immediate_flush_returns_busy_payload_to_worker_once`
before treating worker-only saturation coverage as sufficient.

Distinct direct receipt and message-history scopes need independent polling
inside their existing delivery owner; shared opaque-mailbox pulls remain serial. Serial receipt-first ordering merely
reverses a dependency: a held receipt query must not prevent a fresh original
from arriving. An early empty control round can precede creation of the new
receipt; preserve bounded post-original recovery before parking exact custody
as quiet. Preserve the immediate best-effort flush's payload-custody-before-control
ordering; that caller must not start a control exchange after its payload fails.
Retained automatic recovery independently polls receipt-eligible originals,
including manifest cards whose bytes still await recipient consent. Card receipt,
download consent and complete-file custody remain distinct evidence.
Distinguish the actual signed-receipt publication owner from original delivery.
When the original range already is the receipt conversation, process its
reception once. The two-node
`actual_durable_receive_sends_control_receipt_without_chat_callback`
regression observes an exact positive Have and counts subsequent requests.
Completed custody of that immutable control can retire its publication queue
without waiting for a stalled direct alternative; original custody still cannot
establish recipient delivery. Select this behavior through the receipt worker's
explicit context, preserve its normal completed-exchange checks, and retain the
queue when both alternatives fail. The receipt recovery regressions require
exact opaque relay storage, stalled-route recovery and no-holder retention.
Keep both recovery scopes under the same cancellation/deadline owner, without
retaining store guards or increasing TCP capacity. The real inbound-only
[receipt-scope regressions](../crates/mesh-talk-core/src/node/delivery_runtime_tests.rs)
require a genuine pre-existing authenticated receipt through held ordinary
history, fresh plaintext through held control history without false Delivered,
and first-send confirmation after a deliberately early empty control round.
A positive original Have must also allow its authenticated stream to collect
its own receipt while an independent early probe remains held. Awaiting that
probe's completion before the follow-up recreates the serial dependency inside
otherwise concurrent futures. The held-early-probe regression requires the exact
signed receipt and Delivered before releasing the other connection, while the
held-all-receipts control still requires Awaiting despite positive custody.

Keep a denied record distinct from a failed eligibility read. Both must
withhold content, but a read error cannot certify a page or advance its
digest. Exercise the failure at sender and receiver and retry without
changing the source, as in the [Favorites exchange](features/favorites.md#synchronization).

Do not encode failed, unchanged and completed work as one empty-result boolean
when their retry policies differ. A qualified unchanged result needs fresh exact
source and authority evidence after all awaited stages; a denied or incomplete
round cannot earn it. Preserve existing callers' result meaning through an
additive internal observation, and keep delivery/custody proof independent. The
same profile publisher controls exercise warm relay publication with unavailable
direct delivery; mailbox controls retain source-change and relay-reset recovery.
When work targets a few records inside a shared export, retain the exact
prepared IDs and require evidence for that set on each destination. Interrupt
an older cut before appending the targets. Completing the old cut must leave
the newer request pending. Conversely, completing just the targets must leave
unrelated history eligible. Exercise both directions with
`profile_publication_preserves_older_cursor_without_reporting_false_success`
and `profile_publication_targets_only_current_records_in_both_long_mailboxes`.
Do not discard a sync error while returning a successful byte count to the
distribution owner. Whole-history `NoProgress` or local `Store(StaleCursor)` can
coexist with an exact retained message. A stale source view invalidates the
history comparison, not the remote holder's independent evidence. Preserve the
failed control revision and its existing backoff while a fresh authenticated
exact-have query independently qualifies that copy within the
original deadline. Retire the old protocol connection and actual reception
admission before redialing. The [confirming-fanout regression](../crates/mesh-talk-core/src/node/channels.rs)
and [exact-custody failure-path regressions](../crates/mesh-talk-core/src/node/session/paged_tests.rs)
exercise authenticated closure, incomplete reconciliation, real local policy
invalidation and positive/negative answers on the replacement connection.
Include file-message records in the same accepted-event confirmation path and
bounded custody cursor even when their chunks have a separate transport owner.
Keep record custody distinct from complete file-byte availability in UI details.
For mixed-kind indexed pages, bound each covering range before merging so a
small status page cannot sort the whole retained history.

### Independent cursors on a shared worker

When one cursor requests another turn, check whether each sibling cursor still
has work. Measure the reads of a settled sibling across multiple pages.
A worker that continues past a failed head must revisit the skipped prefix
before marking the scan complete. Account maintenance covers this with
`failed_profile_page_cannot_acknowledge_a_partial_pass`.

### Missed wakes and incomplete observations

For presentation hints discarded by a hidden consumer, check visibility at
the producer before scheduling and again after waiting. Use successful window
transitions since a hidden launch can receive no blur event. Verify recovery
from the authoritative snapshot and exercise a hide during dispatch delay in
`roster_watch_skips_hidden_renewals_and_checks_visibility_at_dispatch`.
A row can remain in the viewport while the native window is minimized.
Test a full queue, minimize before a slot opens, then restore with fewer
rows. Check admission and listener cleanup in the
[contact preview tests](../frontend/src/features/chat/sidebar/ConversationRow.test.ts).

When readiness shares a wake with ordinary changes, retain the dependency's
publication epoch across the attempt. Recheck it on failure and on the wake.
Release only a matching wait, including after a wake raced completion.
Keep unrelated retry counters intact. Alternate real failures and readiness
changes through saturation and check the cumulative pacing with
`preparation_churn_does_not_erase_pressure_or_spin`. Exercise
the original deadline and unrelated changes with
`committed_preparation_releases_only_its_own_wait` and
`local_preparation_wait_is_cleared_before_transport`.

A successful partial round can still leave the same work pending. Alternate
local failures with full and deferred batches through the backoff cap. Verify
that only a drained round resets both histories and another peer stays ready
in `local_failures_and_unfinished_batches_keep_independent_backoff_until_drained`.

A queued page can be a continuation past the data that changed. When a
certified sibling publishes a change, preserve one follow-up even if the
worker has returned the unfinished comparison to the queue. Keep its
page, digest and retry deadline. In
[`queued_wake_revisits_an_earlier_document_after_local_deferral`](../crates/mesh-talk-core/src/node/account_sync/document_comparison_tests.rs),
publish an already compared draft, require a real Wake acknowledgement and
verify the signed row after the queued pass without periodic repair.

Separate participant continuity from current route evidence. Exercise short
lease gaps with and without an intervening observation, a fresh directory
masking direct loss, and a first lease that expires before work is consumed.
Use `online_retry_edges_` to verify that coalescing preserves pending work
without letting stale evidence authorize it.
When multiple workers depend on route repair, preserve independent wakeups.
Exercise a failed transfer followed by recovery at the same address before
the first retry timer. Verify the saved bytes as in
`file_producer_retries_accepted_download_on_same_address_recovery`.
Compare the prior public deadline with current private evidence before
installing a refreshed public lease. The sibling availability tests pair
`refreshed_same_endpoint_after_public_expiry_pulls_without_tick` with
`continuous_same_endpoint_heartbeats_do_not_restart_history_after_original_lease`
to cover recovery and steady-state work on the same address.

Trace every notification consumed by the same worker. One transition sent
through both a watch and a Notify can schedule two turns even when each
channel coalesces its own events. Record demand before the wake. Test both
startup and a second recovery without a timer, then issue an independent
request in `private_evidence_wakes_account_maintenance_once_and_preserves_independent_pulls`.

When discovery precedes a usable route, exercise the delivery worker after
consuming the directory edge. Require an authenticated receipt on the later
direct path without another presence transition. Scope storage hints to the
holder that supplied them. See `online_retry_direct_route_after_consumed_directory_edge`
and the [delivery owner](architecture/scheduled-work.md).


A watch can observe only the scopes captured at subscription. When a verified
directory introduction adds a mailbox, wake the receiver after the eligibility
change commits, even if the relay address is unchanged. Exercise the first
introduction, renewal and re-entry after expiry in
`directory_renewals_only_wake_delivery_for_usable_changes`.

Offline recovery must work after ephemeral presence expires. Derive the
receive set from durable authority and invalidate it on membership or policy
change. Exercise a cold receiver with no sender announcement, no direct
repair and no upload rights in the `phone_mailbox_without_presence_` tests.

When replacing fast polling with sparse recovery, preserve the progress that the
old poll accidentally supplied. A completed record is not active demand, but a
failed read, deferred capacity, unfinished page or invalidation arriving during a
held read is. The [group-operation coordinator](../frontend/src/store/accountGroupOperations.ts)
retains that demand and publishes completion to the existing timer owner. Its
[store controls](../frontend/src/store/chat.test.ts) and
[coordinator controls](../frontend/src/store/accountGroupOperations.test.ts)
exercise terminal quietness, activation, pagination, capacity release and lost-wake
recovery without dropping receipts or bypassing session authority.

For a queue of boxed receive attempts, move the peer record into the drain
and attach its completion key with a future combinator. Awaiting a large
abortable drain inside another async block can exceed the Clippy frame limit
even when the queue boxes that block. Run workspace Clippy with warnings
denied and keep cancellation and connection replacement in the watch tests.

For change-driven receive, subscribe before observing the predicate and retain
that observation until all captured work is handled. A notification invalidates
quietness; it must not cancel valid unrelated work or acknowledge delivery. Keep
one coalesced follow-up for changes during a drain. Only a fully processed
prefix of the same source and remote incarnation may absorb a notification.
Never substitute a fresh snapshot taken after the last processed page.
Exercise both an arrival inside that page and another beyond its cutoff in
`modern_relay_receive_folds_consumed_revision_and_wakes_for_next_arrival`.
Observation tokens may outlive
a connection: do not hold an idle socket across many individually bounded steps
whose aggregate exceeds its between-request deadline. After a lost wait, reset
the subset and recheck coverage before rearming on the old predicate.
Charge replacement time against the fallback delay. In the disconnect
loopback, require the arrival to trigger a watch delta so a later fallback
poll cannot satisfy the test by itself. The
[receive owner](../crates/mesh-talk-core/src/node/serving/mailbox_watch.rs) and
[loopback receive regressions](../crates/mesh-talk-core/src/node/delivery_runtime_tests.rs)
cover quiet preparation, prompt arrival and local policy invalidation; the
[watch protocol tests](../crates/mesh-talk-core/src/node/session/mailbox_watch.rs)
cover timeout, reconnection predicates, EOF and bounded capacity. Keep their
acceptance limits distinct from measured native CPU and power.

For grants based on a mutable roster, observe changes before the first read
and recheck after local approval. A failed membership check during a visit
must retire the owning grant. Keep delayed revocation scoped to its original
owner. The [prepared view](../frontend/src/store/preparedView.ts) and
[grant regressions](../frontend/src/store/linkedView.test.ts) cover changes
during reads and prompts, admission failure and replacement.

When a state publication reschedules an actual-deadline timer, already-due work
must not depend on another timer tick after the original callback is cancelled.
Dispatch the due work after the current state notification, coalesce repeated
publications, and recheck the owning lifetime before mutation. The
[chat expiry regressions](../frontend/src/store/chat.test.ts) cover a due deadline
interrupted by state publication and cancellation before its queued dispatch.

Distinguish a fully checked no-work outcome from missing evidence, deferred
preparation and failure before parking repeated work. Learn scheduling-only
absence after source guards release and exact before/after inputs match; keep
fresh direct reads and bounded repair. Negative hints must not displace useful
confirmed work. The [consent owner](../crates/mesh-talk-core/src/node/file_consent.rs)
returns only its explicit pending/no-published-control outcome; the
[mailbox regressions](../crates/mesh-talk-core/src/node/opaque_relay/incremental_tests.rs)
and [bounded hint pressure tests](../crates/mesh-talk-core/src/node/opaque_relay/incremental/controls.rs)
retain decision changes, direct Pending reads, failures, scope changes and the
positive cache's existing capacity.

Separate a scheduling deadline from the time a prior interval can inform
backoff. A due entry cannot suppress work. Extend the interval only after
checking live inputs and obtaining fresh positive evidence for the exact
item. Keep changed inputs immediately eligible and reclaim overdue history
before evicting live entries. Exercise a full rotation across several
deadlines, mixed lifetimes and pressure in
`quiet_consent_only_fresh_encrypted_have_can_extend_a_due_repair` and
`quiet_consent_reclaims_due_history_before_live_offers`.

An incomplete retry flag is not evidence that another immediate scan can
progress. Retain per-target deadlines for unchanged unsuccessful exchanges;
continue ready targets and local pages, and invalidate waits on meaningful
changes without claiming completion. The custody owner in
[channel recovery](../crates/mesh-talk-core/src/node/channels.rs) exercises failed
peer backoff, independent group pagination and prompt new-generation recovery.
Apply the same deadline to targeted and fallback entry points. The
`group_recovery_closed_exchange_paces_repeat_wakes_and_allows_reconnect`
loopback test checks both against one closed session and a new network generation.
Exercise shared wire prefixes through the real listener dispatch, including
the second request on a retained connection. A codec-only fixture bypasses
other handlers that can intercept a valid frame. The range owner checks
`production_pull_finish_is_acknowledged_and_stream_remains_reusable` with
the attachment owner's `frame_offer_round_trips`.
Keep the retry budget with the logical operation across checkouts. Prove a
replay-safe protocol boundary before replacing a closed stream. An empty apply
count alone cannot establish that the peer has done no work. Exercise closure
after checkout in `group_recovery_reused_close_tries_one_fresh_exchange`.
When a turn can negotiate twice, a phase label alone cannot establish replay
safety. Retain the first reply across both scopes. Exercise the second probe
and revoked access in
`mailbox_probe_never_replays_a_later_generation_or_invalid_exchange`.
Keep jitter within both retry bounds even at saturation, as checked by
`capped_retry_spreads_keys_without_shortening_fixed_cooldowns`.
Local admission timeouts can still trigger immediate duplicate work. Keep
a finite local pause separate from negative route evidence and verify both
repeat wakes and fresh-route admission with
`group_recovery_local_pressure_defers_repeat_wakes_without_losing_route_change`.
A failed or incomplete cycle must not erase its scheduling observation merely
because it cannot acknowledge success. Ordinary unchanged notifications still
respect its retained retry deadline, before routing or eligibility preparation;
fresh semantic inputs and failed observations remain live. Explicit drivers and
event-only owners cannot park behind a timer that does not exist.
When admission consumes a ready entry, a wake alone cannot resume that work.
Exercise claim, completion and selection of the exact event, including exhaustion
of its continuation budget, as in `claimed_destination_more_returns_exact_event_to_admission`.
File scheduler
admission likewise checks retained relay/consent holds before route and consent
preparation; its owning scan handles expiry and accepted-consent release. The
`file_scheduler_cooldown_skips_route_work_until_scan_releases_hold` regression in
[delivery runtime](../crates/mesh-talk-core/src/node/delivery_runtime.rs) counts
actual route preparation during holds, repeated queued and running selections,
and fresh admission after release. An empty queue ignores unrelated roster
changes; durable demand and its missed-wake repair still wake the owner.
For consent reads around network exchanges, count statement steps separately
from connection admissions. Exercise a second writer, a manifest switch and
account adoption after warming the exact lookup. Keep the owner check and
any volatile fallback live. See
`relay_decision_reuses_only_one_unchanged_manifest_and_follows_other_writers`.
For an append notification, distinguish the last observed version from
the last verified copy. Coalescing repeated probes cannot advance a receipt,
postpone the repair deadline or outlive an unsuccessful fresh attempt.
Check a burst followed by a full pass at the same revision in
`unrelated_relay_mailbox_keeps_send_only_consent_quiet`.
Count database callbacks as well as worker starts during backoff. Capture
the file generation before the consent read and carry it across completion.
A changed generation or failed observation must force fresh evidence.
`failed_file_routes_release_capacity_and_do_not_retry_on_unrelated_wakes`
checks the read boundary, deadline, refusal and new endpoint.
When two signals describe one route transition, exercise both arrival
orders. Capture what the next pass covers before work starts and preserve
changes during that pass. Exercise the repair-first order with
`file_producer_coalesces_repair_and_route_but_keeps_the_next_endpoint`.
For clean file continuations, remove the scheduling hint before worker
handoff. Verify that unchanged reservations skip redundant reads while
the worker still observes refusal. Cover the scheduler with
`file_scheduler_continuation_rechecks_changed_inputs_and_live_refusal`
and live authority with
`retained_relay_file_exchange_rechecks_signed_consent_and_relay_role`.

When a reader consents to forward a reviewed revision, bind that choice
to the signed object separately from mutable routing information. Exercise
the [same text under a different signature](../crates/mesh-talk-core/src/node/forum_store/tests/relay.rs)
and a provider change with identical evidence. Pause a prepared frame at
I/O admission, stop forwarding and select the same copy again. Check that
the [old body and a later image chunk](../crates/mesh-talk-core/src/node/forum/tests.rs)
still send zero bytes while the connection remains authorized.

A successful ownership check over installed rows can survive deletion and
matching insertions under the same store lock. Every insertion must extend or
invalidate that proof; reopening starts with an unqualified store. Pending WAL
intents retain their own recovery check. The delivery store regression
`unchanged_outbox_owner_skips_rewalk_and_rechecks_foreign_rows_and_journal`
counts full scans and exercises mismatched owners, rows and journal intents.
When a completed subgoal installs a wait, retain its pre-work event baseline and
compare current inputs before parking. An event already consumed while work was
active must still cause follow-up, rather than become the new quiet baseline.
Subscribe before observing, mark a watch generation seen before its snapshot,
and retain later changes. Refresh ignored lease renewals without extending the
original repair deadline; exact peer observations are scheduling hints, not grants.
The deferred
channel regression in [account maintenance](../crates/mesh-talk-core/src/node/channel_account_maintenance.rs)
counts entry into actual eligibility work, with due, changed-input and timer-disabled controls.
Also count admission before that check. A queue can stay empty between
expensive observations under sustained input. Exercise spaced notifications
and eventual delivery without another wake, as in
`account_maintenance_paces_followup_without_sliding_under_churn` in
[the channel owner](../crates/mesh-talk-core/src/node/channels.rs).
Separate a domain-wide paging ordinal from a mailbox revision. Invalidate
work according to what the remote change can affect. The send-only mailbox
regressions cover another mailbox growing and a real append to the same one.
The latter requires a fresh custody check for a confirmed control. An unchanged
local offer still awaiting its first decision and publication can stay quiet.
Preserve reset handling, the original expiry and a single predicate for
diagnostic classification and ordinary scheduling.

Do not interpret an unavailable dependency or a generic stale-cursor error as
proof of finite preparation progress. Preserve an explicit finite-preparation
outcome at the local decision boundary instead of erasing it into a generic
stale error and then treating it as blocked. Preserve the launch deadline when no rows,
edges or preparation phase advanced. Register dependency waiting before probing,
so a concurrent readiness notification cannot be overwritten by the attempt.
After consuming readiness, reserve the active network attempt's cancellation
deadline before awaiting; an earlier wake must not erase its backoff.
Publish scoped readiness hints after installing the state consumers observe and
releasing source and cache guards; the next attempt still validates authority.
Readiness has discovery consumers before job admission. Retain their notification
even before a waiter is registered; waking only existing jobs can strand completed
preparation. Fence racing probes so an older failure cannot reinstall the wait.
Warm observations are not readiness transitions.
Failed preparation retains a sparse, nonrenewing retry deadline at its bounded
view owner. Exclude held views from immediate-work demand and oldest-first
selection so one persistent storage error cannot monopolize healthy scopes.
Discovery and queued jobs must preserve that same hold; installing a job's wait
cannot overwrite a checkpoint wake that already cleared the view's failure.
An unchanged reception completion is not dependency publication and must not
clear a blocked deadline. Keep queue-continuation booleans distinct from state
change evidence: completing the last queued lane can still publish readiness.
The
[group-file authorization regression](../crates/mesh-talk-core/src/node/group_file_authorization_tests.rs)
holds a real stale checkpoint, checks quiet backoff, then drives the actual
checkpoint owner and verifies continuation before the deadline expires.

### Shared budgets and eligibility checks

When batching a resource charge, verify it against the actual retained rows
after each page, including replacements and independent namespaces. Keep
the charge and admitted writes in one transaction. The range storage test
`cache_charge_covers_sql_range_rows_without_recharging_replaced_nodes`
forces an accounting failure and checks rollback before retry and rebuild.
For conflict-tolerant inserts, count actual new rows per table. A repeated
key in one table can still be new in another. The selection writer in
`selection_retention_checks_are_bounded_and_preserve_the_resume_point`
checks the independent receipt, a repeated page and charge failure before
retry. Keep every writer inside the same accounting rule.

Carry fairness through the last shared admission queue. The session pool's
`short_receive_keeps_one_ordinary_turn_ahead_under_tcp_pressure` fills every
outbound slot, queues competing callers and releases one slot at a time.
Check cancellation and timeout before reusing the full budget. Exercise the
caller too. The privacy runtime's `tcp_pressure_` tests require a real
recipient handshake past queued ordinary work and bound a three-address
dial under saturation. A different endpoint may bypass a route gate but
cannot replenish the same exhausted socket pool. Include the outer deadline
in wake pacing. The group recovery whole-attempt timeout regression stalls a
real encrypted probe, checks socket retirement and an immediate duplicate
wake, then restores eligibility through a network change. For independent
mailbox scopes, keep verified results when another projection is stale and
withhold quietness until the scan is complete. The group file test
`mailbox_discovery_keeps_current_groups_when_another_projection_is_stale`
checks the partial result and membership after repair.

Bound work across owners as well as inside a page. One physical mailbox must not
be rescanned by every outgoing attachment merely because its export conversation
differs. The [publication regression](../crates/mesh-talk-core/src/node/group_file_authorization_tests.rs)
drives actual indexed file and immediate group-control custody and requires zero
unrelated receive steps, unchanged
old duplex receipt bytes, renewed custody after relay replacement, and refusal
processing through the independent drain. Its history-publication intent retains
identity supplements and fresh authority/remote checks under existing quotas;
legacy duplex behavior remains separate. A private-file dispatch already has its
manifest key; its regression `file_dispatch_sends_only_the_requested_manifest_identity`
checks the receiver's mailbox with a second eligible file for the same recipient.
Prefer a purpose-specific local hint
namespace over letting an outgoing worker rewrite incoming runtime or repair
bindings in a shared envelope.

**Failure pattern:** taking the first N entries every turn permanently excludes
older pending work; failed items pin a cursor; unbounded retries flood a queue;
or a completion signal arrives between checking a condition and registering a
waiter, leaving work asleep indefinitely.

A presentation cache gate must include every semantic input to its eligibility
rule, including online/offline transitions when presence overrides automatic
expiry. Retained routing or historical expiry alone cannot establish current
visibility. The [contact expiry owner](../src-tauri/src/contact_policy/expiry.rs)
checks live presence, offline grace and attributable history before reclaiming
its pending record; the
[chat roster regressions](../frontend/src/store/chat.test.ts) require online
restoration, offline grace/deletion and no account reload on unchanged heartbeats.

A producer revision gate must precede expensive routing filters and projection
hydration. Computing that gate must not repeatedly materialize unchanged metadata.
Use the admitted descriptive header when a projection needs just one field.
The group inventory publication regression counts profile body reads while
checking the actual member name and lock boundary. Count connection guards
and SQL executions too. A header-only lookup per device can still repeat the
same account query. Test duplicate devices, missing rows, a later name change
and a failed page before considering an account projection settled.
When publishers use the same document inputs, share the invalidation rule
and keep independent non-document inputs and repair deadlines. In scheduler
tests, change an input the publisher actually consumes. Also commit a
private edit and assert both continued sync notification and zero unrelated
body reads. See `private_device_and_personal_changes_leave_group_publication_asleep`
and `local_publication_tracks_profiles_proofs_documents_policy_and_newer_dirty_work`.

Within a publication, count body reads across the initial check, merge and
dependent projections. Reuse the check only for the exact complete head
under the owner lock. Preserve repair of missing side records and test
replacement between steps, as in the
[group activity tests](../crates/mesh-talk-core/src/node/account_documents/group_activity.rs).
Keep a bounded canonical digest at the existing content owner, invalidate it with
all successful semantic mutations, and preserve separate live-authority and route
observations. The [roster](../crates/mesh-talk-core/src/discovery/roster.rs),
[device registry](../crates/mesh-talk-core/src/node/account_devices.rs) and
[group inventory](../crates/mesh-talk-core/src/node/account_documents/inventory.rs)
controls compare mutation sequences against fresh canonical content and count warm
rebuilds; failed persistence and rejected input cannot advance content identity. A completed last item cannot acknowledge earlier failed or deferred
items: require matching settled evidence for the whole selected cycle. The
[channel maintenance regressions](../crates/mesh-talk-core/src/node/channel_account_maintenance.rs)
exercise multi-channel deferral, failed capability cooldown and a new peer behind
a quiet cursor. Check both the completion gate and the next deadline when
a failed page retains a continuation. Preserve the cursor while waiting,
exercise independent ready work and verify that the next due poll resumes
in `failed_sibling_page_parks_its_cursor_until_the_retry_is_due`.
Sparse integrity repair rotates one bounded page. Only new demand
may drain the available backlog, as checked by
[local maintenance](../crates/mesh-talk-core/src/node/account_sync/local_maintenance.rs).

Keep retry scope equal to the observed success scope: one destination's custody
cannot quiet a peer's other queued destinations. The
[delivery runtime](../crates/mesh-talk-core/src/node/delivery_runtime.rs) owns
peer failure pacing separately from bounded exact-destination quiet hints;
its real relay-replacement regression keeps both prequeued events eligible.
For account fanout, preserve each unconfirmed device’s retry across another
device’s receipt. Exercise both ordinary journal replay and compacted state
in the [delivery store regression](../crates/mesh-talk-core/src/node/delivery_store_tests.rs).
Apply the same scope to failures. In group recovery, a failed member keeps its
own retry eligible while a quiet member waits for fresh work or full repair.
The [mixed-member regression](../crates/mesh-talk-core/src/node/channels.rs)
counts actual exchanges and fetches a fresh signed update after reconnect.
Test the negative edge through the same production notification source.
In `group_recovery_unrelated_routes_leave_quiet_groups_parked`, wait for
the owner to consume a stranger's announcement and return to its idle wait,
then prove that an actual member still reaches a loopback listener.
Preserve an event's group key through coalescing. A narrow successful turn
must leave other retries and their deadlines intact. A failed one must not
hide a previously armed full repair. The control metadata tests cover both
outcomes and receiver lag.
When scoping a route wake, follow each destination selected by the sender.
Test an unrelated device, a real recipient and a shared relay separately.
When two workers share a roster, test the same endpoint change against both
workers. In `channel_custody_relay_endpoint_changes_leave_member_repair_settled`,
control publication observes the route and member repair skips the scan.
Changing the signed role must still admit fresh work.
An ineligible device can still hide an eligible fallback. Vary its address
and remove the device separately. Count membership checks before any
inventory reads, as in `account_maintenance_ignores_only_relay_address_changes`.
A transport retry must leave healthy groups parked and preserve pending work.
When an unrelated endpoint changes before a timed retry, requalify routes
without advancing an unfinished cursor or acknowledging its work. Exercise
`deferred_account_maintenance_requalifies_routes_without_settling_or_sliding`
and verify that explicit drivers and due retries still advance.

Local admission pressure is a deferral, not remote failure or successful
progress. Preserve learned failures while releasing only the exact reservation;
only actual success or changed routes/authority may clear that evidence. The
[private probe owner](../crates/mesh-talk-core/src/node/privacy_routing.rs) and
[retry schedule tests](../crates/mesh-talk-core/src/node/delivery_retry.rs) cover
contention after repeated failures, bounded deadlines, immediate route recovery
and rejection of stale completion tokens.

Per-producer limits cannot protect a shared socket pool when several owners dial
the same historical inventory. Classify speculative work at shared admission,
retain exact identity/endpoint/generation and finite freshness for positive hints,
and leave capacity for current routes. A busy speculative lane must not hide later
fresh peers or permanently rewind the same failed prefix. The real TCP regression
in [privacy runtime tests](../crates/mesh-talk-core/src/node/privacy_runtime_tests.rs)
starts independent producers against stalled listeners and requires bounded
historical sockets plus a healthy Noise/sync round within its original deadline.
The [session pool tests](../crates/mesh-talk-core/src/node/session_pool.rs) cover
actual owner cancellation and bounded, expiring, scoped hints.

An unchanged remote delta does not by itself suppress repeated local control
construction. Qualify individual already-confirmed items before historical body
and file checks, using a conservative local mutation token plus exact fresh
remote evidence and a finite external-state fallback. Keep the rotating selector
running; a memo for one batch cannot certify its unexamined suffix. Such hints
are runtime work suppression, never reusable authorization or custody. The
[incremental control tests](../crates/mesh-talk-core/src/node/opaque_relay/incremental_tests.rs)
require zero repeated offer checks/HAVE requests under unchanged inputs, immediate
policy-change publication and reconstruction after replacement behind the same
relay identity; [hint tests](../crates/mesh-talk-core/src/node/opaque_relay/incremental/controls.rs)
cover expiry without renewal, exact scope and bounded eviction.

Match a mutation token to the data that actually owns the result. A connection's
total SQL change count includes in-memory TEMP work; a MAIN file version can
advance even for a zero-row UPDATE. Neither alone proves changed
producer data. Within one open, exclusively leased writer connection and a finite
hint lifetime, pair the MAIN version with the non-reset pager dirty-write count;
recompute when both change. Unsupported observations or a faulted owner cannot
supply unchanged evidence. This is not a multi-writer or durable revision scheme.
The [database observation test](../crates/mesh-talk-core/src/storage/database.rs)
requires unchanged evidence after reads, TEMP work, zero-row MAIN updates, invalidation after real dirty-page writes
(including indexed same-value updates), and rejection under the fault
fence. The real control exchange above injects TEMP work and a no-op MAIN update
between unchanged rounds.

To preserve cached results across an unrelated commit, prove the write
scope under the connection guard and compare the old stamp before the
commit. Copying the latest stamp alone can hide an earlier write. A keyed
writer must also invalidate the target and every displaced key in all
cache generations, including cached misses. If it cannot account for
every side effect, discard the cache. Test an intervening write, an
indirect mutation and rollback after eviction with the
[mailbox writers](network-design-reference.md#incremental-opaque-mailbox-synchronization)
in `wrapper_writers_do_not_hide_prior_changes_or_learn_failed_evictions`
and `wrapper_and_retention_writers_reject_cross_table_and_indirect_changes`.

When coalescing notifications, measure connection callbacks separately
from statement steps. An unchanged statement count can hide callbacks
that still contend for the writer. Limit any source-only hint to the
scheduling decision. Test a changed source, busy owner and a fresh due
observation as in [account channel invalidations](performance-requirements.md#account-channel-invalidations).

Concurrency limits do not suppress duplicate retries across independent producers.
Keep actual failed-endpoint pacing at the shared authentication owner, scoped to
the full device binding and recovery generations; never cool untried routes or
interpret local capacity as remote failure. A caller's cancellation must release
its own reservation without modifying a replacement. The real TCP cross-caller
regression in [privacy runtime tests](../crates/mesh-talk-core/src/node/privacy_runtime_tests.rs)
requires one failed connection under repeated ordinary callers and immediate
recovery on network or fresh signed discovery changes. Session-pool tests cover
bounded hints, mapped endpoints, cancellation and late reservation retirement.
Repeated expected background failures should use bounded diagnostic aggregation;
reporting must neither change retry state nor require an idle reporting timer.

When several tasks share a storage site, count completed work by the
initiating task and preserve an explicit unknown bucket. Never infer ownership
from the most expensive call sites. Exercise nested scopes and untracked
spawns in `node::runtime_work::blocking_result_tests` and check independent
wait and work totals in `storage::work_summary::tests`.
When different storage modules share a basename, test their rendered
labels at the same line number. Use only fixed aliases and exercise the
unknown-directory fallback in
`probe_intents_reconcile_and_colliding_sites_use_only_static_labels`.

Idempotent retirement requires an unchanged-value predicate at the SQL owner.
Setting an indexed status to its current value can dirty pages, even if a later
cache compares page-write counts correctly. Restrict retirement to active rows;
reopening or releasing the last lease must not rewrite already-retired facts.
The [channel checkpoint tests](../crates/mesh-talk-core/src/node/channel/checkpoint/tests.rs)
require abandoned-query recovery, zero warm-open changes with 1,024 retired rows,
and no indexed page writes when a completed query's final lease is dropped.
Opt-in diagnostic emission must also work in production log configurations;
verify the target filter and real release output rather than relying on INFO
macros that can be compiled out.

Exercise both return orders when concurrent requests share a cache slot.
A later return can discard more advanced work. Match the full scope and
captured cut, keep issued tokens and checkpoints with their selection, and
check receiver progress independently. The `range_source_reuses_qualified_index_after_ordinary_append`
and `range_partial_preparation_survives_reconnection` regressions cover
reverse completion and checkpoint ownership.

Cache checkout establishes ownership and current authority, not preparation
completion. A retained range selection may contain unfinished work. The session
backend must prepare both cached and newly opened views before a compatibility
exchange or exact-custody query reads them; protocol responders must use that
prepared entry point rather than taking a raw cache shortcut. Keep bounded turns
and cancellation at their existing owners. The `cached_partial_view_` regressions
in [paged session tests](../crates/mesh-talk-core/src/node/session/paged_tests.rs)
require preparation to finish and an authenticated exact-custody response to
succeed without collecting event IDs or bodies. Reactivating a parked selection
must also verify that its SQL owner is still live; reacquiring a runtime permit
does not revive retired work. Ordinary cached checkout treats `StaleCursor` as
a miss and prepares a fresh view, while storage failures remain errors. The
`participant_durable_have_stale_derived_cache_is_a_miss` regression in the
[participant adapter](../crates/mesh-talk-core/src/node/privacy_sync/network.rs)
retires derived work while retaining the durable message, then requires fresh
authorized custody qualification. Range-service interceptors follow the same
rule: a retained token identifies an earlier root and cannot certify readiness
or current custody after resumed preparation or later appends. Reuse only a
currently qualified prepared view; otherwise hand the query to the prepared
responder while retaining range continuation ownership. The
`stale_range_token_does_not_qualify_unprepared_exact_custody` regression in
[range session tests](../crates/mesh-talk-core/src/node/session/range_sync.rs)
covers the authenticated handoff with a real participant store.

Carry an exact positive custody answer through its enclosing publication call.
A selected message ID alone cannot communicate whether the current exchange
already obtained that answer. Keep dispatch progress scoped to the ordered
source and authenticated mailbox. Test both the complete caller and an append
after cache eviction by counting actual relay requests. See the
[mailbox regressions](../crates/mesh-talk-core/src/node/opaque_relay/incremental_tests.rs).

When an exact lookup can lead to repair, count preparation across the whole
request. Compare a hit and a miss in the bounded membership memo against the
same missing remote part. Keep the view lease through the repair, recheck
authority at consumption and cancel during the final acknowledgement in
`cancelled_ready_history_confirmation_releases_unrelated_scope_capacity`.

Reject stale completion separately from any independently verifiable progress.
Before replacing a checkpoint or warming a default, interrupt recovery between
the load and the first network response. Verify that a retry can still qualify
the old ranks against current inputs. See
`sparse_history_publication_reuses_only_acknowledged_selections`.

### Unfinished pages and fairness across turns

When identities outlive pending work, measure a full backlog, a nearly
retired account and a settled retry. A row limit can still sort a whole
join or scan all retired identities. Seek from the owning durable cursor
and order by the indexed side of the join. Check actual VM steps and
sorts in the production selectors, as in
`reception_page_and_retirement_start_at_their_own_frontiers`. An ACK
alone cannot prove that a separate cleanup transaction committed.

When a background allowance can shrink, preserve all existing reservations.
Test expiry with more occupied slots than the new limit in every affected
queue, including the work needed on reconnect. Check changes of pace using
actual protocol responses. See
`control_history_budget_repair_expires_without_resetting_either_lane`.

When pacing depends on progress, use only the acknowledged prefix from
the validated order. Charge the current batch at its projected release
time. Test a transition with staggered admissions, followed by the exact
tail, and count distinct confirmations across reconnects. See
`control_history_budget_paces_only_long_dense_continuations` and
`control_history_budget_visits_a_long_held_prefix_once`.

Test rotation as well as a single long job. If each short job can
restart a burst, measure cumulative work under the shared scheduler.
Apply any shared pace only to eligible background continuations. Check
that an interrupted batch cannot count as completed work, a quiet gap
restores the initial pace and an actual repair can still use the burst.
See `control_history_budget_paces_sustained_held_pages_across_groups`.

Separate a shared capacity release from a single group's voluntary wait.
Test the last ineligible and first eligible page, recent upload expiry
and competing failure paths. A sibling can use the shared release and
new work can preempt the local wait. See
`control_history_budget_parks_only_held_background_continuations`,
`account_fanout_held_history_keeps_one_local_deadline_until_new_work`
and `control_retry_targets_held_history_does_not_park_other_groups`.
Test simultaneous limits when two attempts pass preflight before
either reserves work. Preserve the later applicable deadline on the
refused attempt without extending shared backoff. Exercise a concurrent
direct failure and a fresh first page in
`control_history_budget_combines_simultaneous_middle_page_limits`.

When recovery regularly spans multiple budgets, test a full close and
reopen after a successful prefix. In-memory retries alone can hide a
restart that spends the next allowance on the same prefix. Fill competing
receipt stores before the interruption. A restart hint that requires a
free completion slot can stop working exactly when backlog is largest.
Keep partial
acknowledgements separate from completion and exercise cache pressure,
source rollback and outstanding work. See
`control_history_budget_reopens_after_confirmed_prefix_without_claiming_completion`
and the [publication limits](performance-requirements.md).

When inventory order differs from dependency order, admit dependencies already
present in the bounded response before their dependants. Exercise a reversed
parent/child pair through the admission gate, including inverted signed clocks.
The [bounded synchronization guide](architecture/bounded-sync.md#stored-ranges-and-repair)
owns the range-page contract and external-parent recovery.

A deferred cursor with no remote continuation still owns local work. Retain it
in the scheduler queue beneath its exact retry deadline; retaining a timestamp
in an unreachable checkpoint loses recovery. The account document contention
regression in [document tests](../crates/mesh-talk-core/src/node/account_documents/tests.rs)
requires one attempt under repeated blocked wakes and automatic recovery after
admission is released, with unchanged recovery deadlines and joined fixture work.

A coalesced demand observation can cover more durable entries than one query
page. Capture its upper bound, process pages in cursor order, and continue
without another signal until the bound is reached or the owner admits its
selected work. Verify a burst larger than the page and a later observation.
When the scheduler itself allocates tickets, capture the demand boundary
after discovery and before rotation in the same transaction. Inject a
failure during rotation and check that discovery, revisions and the ticket
counter all roll back. See `download_claim_rotation_failure_preserves_queue_and_counter`.
Attachment coverage lives in
[`download_demand_pages_do_not_skip_tickets_in_a_coalesced_burst`](../crates/mesh-talk-core/src/node/filebook/indexed.rs)
and the [receive scheduler loopbacks](../crates/mesh-talk-core/src/node/serving.rs).

Priority displacement may defer a job within a pass, but its original worker
must retire before the pass can admit it again. The attachment burst loopback
holds a second bulk connection open while the displaced job reclaims a free
slot on its original durable ticket.

Bounded caches must preserve useful unfinished work between turns. Protecting
only actively borrowed entries lets rotating demand evict every partial owner,
retire its SQL selection and restart it on the next attempt. Defer new admission
while admitted owners make progress; reclaim completed, revoked or genuinely
stalled work through a finite progress deadline. Access, validation and repeated
unchanged responses do not renew that deadline. Drop evicted owners outside
cache guards when destruction can retire database work. Treat a contended entry
as unavailable during admission rather than waiting for its SQL worker while
holding the global cache guard. Classify lightweight receive/control demand
separately from heavy historical preparation so productive bulk work cannot
reserve every admission slot needed for incoming messages. The fifth-scope pressure
and stale-progress controls in the
[mailbox owner](../crates/mesh-talk-core/src/node/opaque_relay/incremental_receive_tests.rs)
qualify the actual selection identities, write commits and eventual completion.

Pending work in one lane is not successful progress in another. A failed exchange
must retain demand and a future retry deadline rather than inherit a continuation
from unrelated favorites or documents. Ordinary notifications cannot bypass that
deadline. The real, tick-disabled [account history failure regressions](../crates/mesh-talk-core/src/node/account_sync/selection_tests.rs)
combine favorites failure with authenticated EOF or negotiation timeout, then
assert quiet backoff and eventual retained-work recovery.

Retaining a failed completion does not justify notifying its own retry waiter.
The media completion regression in
[delivery runtime tests](../crates/mesh-talk-core/src/node/delivery_runtime_tests.rs)
fails the actual persistence owner, preserves the exact pending revision and
requires backoff until a real consent event wakes recovery. Keep received-byte
progress notifications separate from unsuccessful completion attempts.

Review fairness across successive turns, not only the batch size. Use the existing
cursor, coalescing and admission owners; distinguish independent lanes where
needed. Failed publication must not indefinitely prevent later eligible work.
Distinguish volatile discovery progress from durable acceptance. Rotating an
unchanged historical page must not require a durable write on every poll. Where
a cursor is only a replay hint, bound checkpoint frequency while preserving
fairness across restarts, exact owner fences and retry after checkpoint failure.
An in-memory cursor must not acknowledge a failed required checkpoint or override
a newer durable cursor written by another owner.
Exercise the initial build and incremental update of a paged index separately.
Measure write commits per input page on both paths. When rows share an identity,
each replacement decision must observe earlier writes from the same page. The
[account history regression](../crates/mesh-talk-core/src/node/node_tests.rs)
checks the commit count after first open and after a batch of new messages.

For page-triggered placement, rotate on actual attempts, including failures.
Retire unstarted jobs when navigating away, preserving the native operation
that already owns the slot. The [drive dialog test](../frontend/src/features/chat/drive/DriveDialog.test.ts)
holds an upload across navigation and checks that a failing first batch
cannot starve later eligible files.

A failed listing cannot establish an empty collection. Count discovered
sources separately from returned items. The [Drive network tests](../frontend/src/features/chat/drive/DriveActions.test.ts)
cover an empty success, failure, watchdog expiry and account replacement.
Revalidate the same identity on reconnect and drain the retired read before
admitting a fresh request. When resuming a paged listing, keep the saved
scroll offset until the anchor is resolved or the reader navigates. A row
still mounted from the previous listing may disappear during revalidation.
The prioritized network page regression removes that row across two bounded
passes and checks the original offset on the same pane.

Observing a completed projection must not manufacture and immediately retire
durable work on every poll. Qualify quiet reads against the owning source and
generation, while preserving durable demand before any preparation can mutate
or yield. Cover source changes between preparation and installation, not only
an unchanged single-threaded read. Historical membership cuts must retain their
completed indexed fact lease rather than rebuilding per-event checkpoints for
unchanged roots. The [causal checkpoint owner](../crates/mesh-talk-core/src/node/channel/checkpoint/causal.rs)
qualifies bounded completed cuts by repository binding, exact canonical source,
root set and inclusion mode; every hit rechecks the account lifetime and source.
The `channel_completed_causal_cut_` regressions assert quiet SQL mutations,
source and account invalidation, failed-construction retry and borrowed eviction
leases. Current caller authorization and discovery proofs remain fresh.
Compaction and replication must not form a feedback loop: freeze the eligible
commit cut for each destructive epoch so later rehydration cannot repeatedly
reopen the same deletion work. Fresh semantic demand must advance and fence the
cut even when the request already exists. Keep parent-reference checks current;
processed presentation is not retained raw custody. The automatic-maintenance
round-trip regression in the [participant network owner](../crates/mesh-talk-core/src/node/privacy_sync/network/incremental_tests.rs)
qualifies legacy replay, eventual quiet and a new Profile epoch. Completed
[media GC](../crates/mesh-talk-core/src/node/media_store.rs) also remains quiet
until a new schedule, including after completion failure and retry.
A clean network exchange is not evidence of new data. The
[delivery runtime](../crates/mesh-talk-core/src/node/delivery_runtime.rs) keeps
advanced, quiet and deferred reconciliation distinct: empty success must not
reset a fast progress deadline, and a failed route still cooling must not become
quiet success. Retain successful framing/session reuse separately. Qualify
quiet deadlines with the admitted route and policy generation; refreshing an
unchanged subscription must not invalidate them. The real Noise
`clean_delivery_reconciliation_is_quiet_and_later_remote_data_advances` regression
covers empty success, later data, unchanged replay and deferred relay recovery;
`quiet_pull_deadline_and_changed_admission_do_not_requeue_as_progress` covers
actual scheduling policy. A repeated positive custody proof is also not fresh
progress while the durable delivery destination still awaits its receipt. The
`unchanged_direct_custody_does_not_keep_destination_retry_hot` regression drives
the real delivery loop, retains awaiting state, bounds repeated positive
confirmations and admits another new message before the first receipt arrives.
A successful idempotent commit is not a presentation change. Publish status
notifications only when the owning durable fact changes; compare its runtime
revision under the same guard as the commit, then notify after releasing it.
Preserve independently changed document notifications and failed-write recovery.
The `channel_custody_noop_` loopback regressions in the
[channel](../crates/mesh-talk-core/src/node/channels.rs) and
[relay](../crates/mesh-talk-core/src/node/serving.rs) owners cover repeated positive
and negative probes, journal-only repair, changed shared witnesses and rejected
relay policy without inventing recipient-delivery evidence.
New retry demand belongs to durable intent acceptance, not successful polling
or idempotent reacceptance of an existing pending intent. Settled reception
retirement suppresses same-value
writes inside its existing transaction while preserving cleanup after a committed
ACK and failed retirement, as covered by the
[reception-effect tests](../crates/mesh-talk-core/src/node/reception_effects/tests.rs).
Separate due retries, cooled jobs and unfinished discovery or preparation.
Reserve a retry deadline before cancellable work and retain its wake through the
existing scheduler. Scope each reservation to the exact attempt and eligible route;
a late completion must not cool or release its replacement, including after a
route changes away and back. Bound retained reservations without evicting active
or unexpired entries to admit new work. Start failure backoff from completion,
and distinguish a successful clean protocol step from an unchanged phase name.
For an immediate decision with no alternate work, test the first poll under
uncontended admission. Also hold the exact endpoint gate when a cooldown
already determines the outcome. A speculative dial must defer on its first
poll without delaying a policy writer or a viable alternate. Recheck after
any actual wait. A generous wall-clock timeout can hide an extra timer
wake. Separately exercise the alternate route with a stalled first choice.
Keep the last completed remote failure separate from reservation deadlines.
Test that repeated scans, local pressure and cancellation cannot slide a longer
speculative delay or impose it on protected receive work.
When a shared retry floor and a longer advisory pause coexist, fill the
inventory with mixed ages. Verify that reclaiming an expired slot preserves
longer active pauses when possible, as in
`historical_churn_reclaims_expired_before_extended_probe_backoff`.
Also rotate more distinct keys than fit in the active budget. Verify the
second visit can learn a longer delay and returning dormant keys cannot
bypass active admission. See
`historical_rotation_keeps_first_failure_until_extended_pacing_starts`.
Settled maintenance needs an explicit outcome, distinct from unfinished pages,
blocked dependencies and failed cleanup. Subscribe before the first pass and
retire only observations captured before admitted work; changes during that work
must remain pending. A finite retry sweep must admit a new bounded suffix when
later discovery creates work beyond its cut. Arm a final-release wake under the
same mutex that observes a blocking lease. A lease acquired and released between
maintenance inspections creates no new work. Private proof or route commits and
actual policy changes need retained wakes, including after partial persistence failure. Keep lease expiration and contended cleanup on their
own deadlines. The `profile_owner_` regressions in the
[Profile maintenance owner](../crates/mesh-talk-core/src/node/profile_io.rs)
cover quietness, late discovery, blocked-prefix fairness, dependency recovery and
expiry; its existing worker admission continues to own cancellation.
A future deadline must not force fast polling; expired
deadlines must not create zero-delay spins. Finite discovery still needs short
turns while admission capacity remains, even when every queued job is cooling.
Recheck conditions with the synchronization primitive's correct waiter protocol;
a notification alone is not the durable condition. Admission must observe both
permit release and transitions that make retained resources reclaimable. A one-time
pressure check can miss a busy connection becoming idle after the waiter starts.
The [session pool](../crates/mesh-talk-core/src/node/session_pool.rs) owns this
handoff: idle eligibility requests retirement, while the actual connection keeps
its permits until destruction. Preserve startup, wake,
shutdown and missed-notification recovery behavior.
Delivery fixtures reuse the register-before-check durable-status observer in
[delivery runtime tests](../crates/mesh-talk-core/src/node/delivery_runtime_tests.rs),
not periodic polling that competes with protocol and persistence workers. Keep
the exact message predicate and original deadline; the late exact-receipt
regression rejects unrelated wakeups, and the oversized-message regression also
retains pre-acceptance rejection and unchanged ratchet state.
When a fixture isolates receipt-driven retirement, establish its route
provenance before admitting work and verify the same held connection is live
before sending the unrelated wake. First authentication can change the
scheduler's route inputs and legitimately retire an earlier attempt.

Keep independent reasons for continuing work separate. A worker can finish a
history page and then fail an optional favorites exchange; reporting that error
must not discard unfinished history or a refresh received during the exchange.
Consume a coalesced wake only when its follow-up remains scheduled after every
error branch. A failure without pending work must still avoid a busy retry loop. Acknowledge
watch generations before reading an asynchronous eligibility predicate, never
afterward: a concurrent enable must retain a follow-up rather than certify an
older disabled observation. The participant regression
`routed_inventory_disclosure_change_during_read_remains_pending` holds that read
and advances activation before releasing it.

### Pending demand and unavailable dependencies

An open settings dialog waits for the chat store’s startup outcome before its first account-scoped read. Readiness wakes the view once. Failed startup retains error recovery, and closing the dialog invalidates outstanding reads. The [settings controller tests](../frontend/src/features/chat/settings/useSettingsController.test.ts) cover opening during startup and recovery after failure.

Separate remembered routes, fresh availability and synchronization demand. A
certificate or cached endpoint permits neither an assumption of online presence
nor endless bulk retries. Scope private authenticated availability to the exact
identity, current authority and a finite deadline; public invisibility must not
disable authorized private recovery. A repeated live heartbeat is not new data,
while expired-to-fresh evidence at the same endpoint is a reconnect. Preserve
the previous lease deadline and refresh it on unchanged observations too; a
sampled online boolean alone can miss the intervening expiry. Count scheduling reader entries
as well as completed scans. The settled channel custody test checks both on
unchanged heartbeats. Every semantic hash dependency needs a subscribed
producer, including policy-only changes.
The real accept-owner controls in [channel recovery](../crates/mesh-talk-core/src/node/channels.rs)
cover these edges and metadata progress while actual control I/O remains held.
Preserve
receiver-owned partial comparisons while offline, and renew productive work only
from admitted current-scope evidence. Local publication should hint receivers,
not restart pulls from every sibling. The availability and local-notification
regressions in [account sync tests](../crates/mesh-talk-core/src/node/account_sync/selection_tests.rs)
exercise this separation alongside the sparse-repair owner.

A nonempty pending queue does not certify that its dependency is available.
Keep local paginated preparation prompt, but let blocked file work back off;
meaningful route, availability, group metadata and consent changes wake the
existing producer. Subscribe before work so changes during an exchange survive
until its wait, and treat a lagged group subscription as missed invalidation.
The blocked-receive, group-wake and lag regressions in
[participant runtime tests](../crates/mesh-talk-core/src/node/participant_runtime_tests.rs)
cover these boundaries alongside heartbeat filtering and the original deadline.
Discovery cursors are not consent or delivery evidence: cyclic old-input rotation
must not checkpoint a lower watermark. The monotone rotation and failed-write
regressions in [file consent storage](../crates/mesh-talk-core/src/node/file_consent_store/indexed.rs)
preserve quiet rotation, restart progress and exact owner fencing.

Scope negative capability evidence to the exchange that produced it. A history
cooldown must not bypass acknowledgement of a document page. The
`document_pre_ack_close_preserves_history_and_retries_only_with_session_ready`
regression in [account document tests](../crates/mesh-talk-core/src/node/account_documents/tests.rs)
checks two interrupted negotiations, independent history recovery and a signed
Draft import while the history cooldown is active.
For an inferred downgrade that spans domains, repeat the same fault before
and after an authenticated capability exchange. In
[`dm_control_closes_keep_custody_live_for_a_proven_group_peer`](../crates/mesh-talk-core/src/node/account_documents/sync.rs),
both runs must retain the DM cooldown. Only the proven group peer can
compare channel custody on the same Optional sweep.

Keep independent retry budgets with their failure owners. In the
[federation scheduler](../crates/mesh-talk-core/src/bin/mesh-talk-node/federation_runtime.rs),
`route_failures_do_not_inflate_local_federation_backoff` exercises a failed route,
local deferrals through an alternate route, the cap and a successful reset.

Retain demand throughout backoff. A future retry deadline makes queued work
temporarily ineligible; it does not consume that work. Wake the existing scheduler
at the earliest retained deadline when a worker is available, without relying on
periodic repair. A queued deadline must not spin while its worker is occupied.
The `account_history_capacity_backoff_retains_demand_without_periodic_repair`
regression in [account sync tests](../crates/mesh-talk-core/src/node/account_sync/selection_tests.rs)
checks real admission contention, retained work and the unchanged history backoff.
When only preferences can transfer on that lane, cover one short local retry,
sustained pressure and reset on progress with
`preference_only_admission_has_one_short_retry_until_progress`.
When independently committed records share a response, interrupt the
dependent selection and check both results. In
[`fresh_preferences_survive_an_invalidated_history_export`](../crates/mesh-talk-core/src/node/account_sync/selection_tests.rs),
a local suppression changes the archive during export. The opted-in theme
must arrive, the history page must fail and the retry must respect the erasure.

When a local reservation can consume an entire delivery window, test transient
and sustained pressure separately. The
`directory_admission_bounds_inventory_retries_then_preserves_backoff` regression in
[document sync](../crates/mesh-talk-core/src/node/account_documents/sync.rs)
holds real authentication capacity, checks the first and repeated deadlines,
and verifies that the saved page completes after release. Only mandatory group
inventory gets a second short local admission retry (500 ms after the first
250 ms delay). Sustained pressure returns to five seconds on the same cursor.
A wake cannot reset the counter or add a worker.

Distinguish a closed transport before the first inventory header from
local admission pressure. Exercise a real authenticated Directory request,
close it before the header and require the same page and digest to survive.
Verify both recovery and repeated closure with
`directory_retries_one_headerless_close_before_inventory_cooldown`. Check the
deadline on the [worker checkpoint](../crates/mesh-talk-core/src/node/account_sync.rs)
after its exchange backoff runs. A correct inner cursor deadline can still
be overwritten before the scheduler sees it. Exercise the same checkpoint on
Optional control and custody replies. Keep the mixed-version fallback test
and the eight-second sibling delivery bounds.

Keep count, byte, task and concurrency budgets intact. Fair scheduling does not
guarantee a successful write into a full store, justify eviction of durable intent
or permit increasing capacity without reviewing consumers.

A completed negative decision can be reusable work too. Prove that the mutation
preserves its inputs and can only move its threshold farther from eligibility;
rebind it atomically with that mutation. Include indirect dependencies: referencing
a protected leaf can change which older leaf is protected. Carry unfinished
work across a revision only if its ordering, eligibility and staged results
remain valid. Require a fresh token and check current thresholds before apply.
Exercise an intervening write in `profile_scan_checkpoints_once_per_bounded_run`.
A fresh upper bound can postpone a rebuild without validating any old
candidates. Include the full request set and recheck the live denominator
before waiting. Reclamation can lower it without another source revision.
Exercise overflow, equality and reopen with `profile_background_budget_`.
Stale jobs and completed positive decisions keep their invalidation rules.

Create durable demand from changes to its actual inputs, not from a callback that
can also report an unchanged round. Commit required demand before acknowledging
discovery, and preserve idempotent retry across either commit failing. When older
cursors did not certify the new obligation, supply a bounded, one-time backfill
without discarding completed facts. The unchanged-conversation callback and
request-before-cursor regressions in
[node tests](../crates/mesh-talk-core/src/node/node_tests.rs) and atomic bootstrap
regression in the [receive owner](../crates/mesh-talk-core/src/storage/profile/profile_receive.rs)
exercise this boundary.
An empty receive queue must not update an unchanged fair-turn ticket either.
When a bounded lookahead proves that the entire scoped queue was selected,
rotating all unfinished rows preserves the same order and needs no durable
mutation. Test item and byte limits separately. If the next item fits
a fresh turn but exceeds the remaining bytes, rotate the attempted prefix
and leave that item first. Caching the prefix as complete can starve the
suffix. Exercise both purposes in
`receive_retry_rotates_when_the_remaining_bytes_cannot_fit_the_next_event`.
Retain partial-page rotation, including individually oversized attempts, and
terminal deletion. The complete-page and partial-page regression in the
[receive repository tests](../crates/mesh-talk-core/src/eventlog/repository/tests.rs)
checks fairness and SQL/commit/body-read costs together. The settled ordinary and
control callback regression in [node tests](../crates/mesh-talk-core/src/node/node_tests.rs)
checks SQL mutations, committed writes and body reads together.

Reusing a pending ID page can still reopen every body once per relay. When
a verified event cannot open, tie any retry hint to the exact immutable ID,
public binding, eligible receive paths and the session commit owner. Check
both ordinary and sibling commits, expiry, overflow and restart. Exercise
at least two complete rotations at capacity plus one. FIFO eviction can
cause every item in a cyclic read to miss. Count reads
across several quiet offices, then install missing state and require one
real delivery. See the [receive budgets](performance-requirements.md#preserve-interactive-send-and-receive-capacity)
and `deferred_dm_rechecks_a_real_reply_after_the_sender_session_is_installed`.
Count every control type sharing the queue. A receipt can depend on a
different author binding and outbox index from an ordinary message. Force
a proof change, a new receipt and a referenced-body read failure before
accepting a negative retry hint. Check `retained_receipt_wait_keeps_fresh_evidence_eligible`
and `authenticated_receipt_retirement_irrelevance_preserves_status_and_remaining`.
When both the scoped queue and its undiscovered commit suffix are empty, check
the current owner and return through indexed reads. On the next wake, an append
must enter bounded discovery even when the preceding poll found nothing.
When source validation spans several pages, exercise changes to scratch
membership and retirement without a source commit. Assert both the scope
query count and current membership in the [parent page test](../crates/mesh-talk-core/src/eventlog/repository/selection/preparation.rs).
Within one operation, traverse a shared bounded source once rather than
reconstructing its SQL iterator for every candidate peer. Retain only the
already-bounded candidate metadata; do not collect historical scopes or turn
advisory selection into a grant. Keep fallible pages, current membership and
replica checks, and final exchange authority. Match unordered metadata by
exact key, including holes. A failed batch must preserve the original error
order and resumable prefix. Exercise this at the discovery boundary in
`group_file_sparse_repair_batches_authored_headers_in_transcript_order`
and `group_file_repair_keeps_prefix_before_retiring_header`.
Trace each downstream lookup after a batch. Closed decisions can hide
per-recipient storage reads in a test. Exercise a whole page of open,
already settled recipients. Change the bound values and assert owner checks,
indexed work and zero SQLite statement recompilations in
`group_file_refill_shares_one_consent_read_per_bounded_set_of_pairs` and
`group_custody_dispatch_queries_seek_the_exact_offer_and_file`.
The [file recovery regressions](../crates/mesh-talk-core/src/node/serving.rs)
count real offer/scope queries across multiple peers and retain direct fallback,
read failure recovery, replica opt-out, membership removal and source rotation.

### Repeated preparation and finite recovery

Account for the inventory before reserving space for a request and reply.
If every turn repeats the same inventory, it can exhaust the budget before
any work commits. Check a peer that already has all content, an interruption
at a turn boundary and a fresh reader. The [forum scale fixtures](../tools/forum-prototype/tests/relay/scale.rs)
also check that an overfull partition cannot masquerade as a complete one.

Keep invalidation as narrow as the evidence being reused. A private write
can leave an outgoing catalog intact while a local eviction invalidates
incoming coverage. Commit each invalidation with the mutation it describes.
When splitting an oversized range, count rows reread across descendants.
The [adaptive inventory tests](../tools/forum-prototype/tests/relay/adaptive_tests.rs)
exercise a failed index transaction, failed reader receipt and long shared
prefixes. Bound the temporary branch cache as well as each wire frame.

Exercise a full sweep wider than the progress cache. A repeated scan in
the same order can evict each next checkpoint just before use. Require
zero writes for unchanged complete short streams, then remove a required
body or header and verify the optimization falls back to normal repair.
See the [forum prefix controls](../crates/mesh-talk-core/src/node/forum_store/discussion/tests/exchange/limits.rs)
and [high-cardinality sweep](../crates/mesh-talk-core/src/node/forum_store/discussion/tests/exchange/limits/scale.rs).

Measure cold and repeated exchanges immediately below and above each
inventory switch. A compact summary can still trigger a separate request
for every occupied partition. When packing a page, leave the entire
incomplete prefix for the next request and verify each included prefix.
The [multi-source fixtures](../tools/forum-prototype/tests/relay/multisource_tests.rs)
check the switch costs, a damaged page and a single prefix larger than a page.

When a request can consume only a fraction of an inventory page, count
repeated suffix bytes across the entire cold transfer. A narrower page
must preserve the first unchecked item after interruption. When omitting
a redundant pass, require evidence across all pages in the same generation.
Exercise an empty final page after an earlier match, as in the
[selective relay regression](../crates/mesh-talk-core/src/node/forum/tests/discussions/exchange/carrier/selective/capacity.rs).

Check repeated work at both ends of a continuation. A quiet scheduler can
still repeat a local scan in the response handler or when dequeuing the
next page. Count actual work across a batch boundary and inject new input
to verify recovery. When the peer keeps returning a preparation status,
exercise the batch after the first delay too. Check that scheduling
distinguishes it from forward and reverse comparison progress. See `group_recovery_continuation_skips_both_local_scans_until_fresh_input`
in [channel recovery](../crates/mesh-talk-core/src/node/channels.rs).

Before starting an ordering transaction on a local retry, check for a
published order and a complete projection on the same database connection.
Bind the read to the live account and source revision. Only a clean
projection can certify an empty queue. Revalidate the revision at cleanup
and recheck the queue after repair. Count read guards for repeated work and
exercise a late dirty marker, mismatched database and invalid work budget in
`settled_channel_projection_checks_one_current_order_and_reopens_dirty_work`.

Measure empty receiver callbacks with writes disabled. Unchanged row and
commit counts can hide a repeated scheduling UPSERT. Exercise each queue
independently, including cleanup with no eligible body. See
`empty_message_turn_rechecks_each_work_queue_and_the_source` and
`completed_channel_receive_callbacks_are_quiet_and_new_messages_resume`.

Check pending readers separately from execution queues. A terminal operation
can still require local cleanup. Keep it visible until that evidence arrives
without re-admitting execution. Count candidates before cloning and exercise
commit, cleanup and reopen as in
`group_cleanup_waits_for_committed_leave_and_survives_reopen`.

When bounded retention evicts a body, distinguish it from unseen work while
the same capacity boundary still excludes it. Exercise repeated inventory,
then free a slot and prove eligibility returns. Apply visibility before
offset and page counts. Include a whole hidden page between visible rows.
If a bounded scan filters rows after selection, expose a continuation based
on the last examined row. A page with no visible results can still have a
successor. Exercise both the [native cursor](../crates/mesh-talk-core/src/node/forum_store/discussion/tests.rs)
and [reader navigation](../frontend/src/features/chat/nearby/DiscussionPanel.test.ts).
See `moments_visible_pages_evictions_and_submission_receipts` in
[forum tests](../crates/mesh-talk-core/src/node/forum/tests.rs).

Force simultaneous eviction of the heavy owner and optional disk hint when
testing repeated work. The mailbox regression
`completed_publication_survives_view_and_checkpoint_eviction` opens a fresh
authenticated connection after both losses. It checks that a still-qualified
publication skips history and a changed source resumes selection. A scheduling
hint must never advance a receive cursor or substitute for custody evidence.
Test local freshness independently of remote changes. Advance a mailbox
while its local producer stays fixed, then change the decision during a
negative HAVE. Check the exact probes and local reads, absence of stale
uploads and the original expiry. See
`duplex_control_miss_rechecks_a_replaced_consent_before_upload` and
`quiet_consent_recheck_updates_only_the_live_confirmation_without_renewing_it`.
For ordered probe windows, verify frame order on a guarded TCP connection.
Check the last reply failing after a valid prefix and reconnect against
the same source. Share a final source check only after validating the
whole window. Each miss must reopen its current binding at its own upload
turn. The consent regression
`unrelated_relay_mailbox_keeps_send_only_consent_quiet` covers truncation,
duplicate replies and two independent repairs.
Exercise mixed capacity as well as complete exhaustion. Alternate two keys
through the last primary slot, clear the runtime owner and count replay on
the next authenticated requests. See
`publication_rotation_uses_spare_reserve_before_replaying_history`.

Compare repeated exact queries with their first preparation too. A metadata-only
probe cache does not eliminate selection reconstruction in a different request
path. Reuse an exclusively owned, bounded prepared view only under its complete
current qualification; recompute mutable answers and preserve durability and
authority checks. The exact-custody regression in the
[participant network adapter](../crates/mesh-talk-core/src/node/privacy_sync/network.rs)
checks unchanged present/missing queries, unrelated and same-conversation appends,
authority revocation and selection release on disconnect. The ordinary Request
regressions in the [paged session tests](../crates/mesh-talk-core/src/node/session/paged_tests.rs)
require unchanged warm requests to perform no SQL mutations or commits, while
source appends, changed remote Have and revoked authority remain fresh. Model
production lifetimes: keeping a fixture's adapter or socket alive can hide
request-local or connection-local preparation churn. The requester regressions
create fresh adapters and fresh authenticated sockets while the source stays
unchanged. Exercise budget exhaustion with a history that cannot fit in one
connection. The bounded legacy probe regression in the same suite reconnects
until the ordered selection and its fingerprint finish, then checks both against
the original events. Count the preparation of the fingerprint within the budget.
Node-owned indexes are checked out exclusively under complete version
and authority qualification; parked indexes have a separate bounded budget and
cannot consume or bypass active query admission.
For cached scalar answers, copy a candidate by principal and direction
before observing the authoritative version. An empty slot cannot provide
an answer. Leave qualification to the fallback in that case. Release the
cache lock before checking every live dependency. Keep both observations inside the exact
stamp. This shortcut cannot qualify a leased selection across validation
or I/O. A cached stamp alone may suppress redundant admission only if
the caller validates and returns its own finite result independently.
The `participant_probe_metadata_` regressions check the read budget,
changed authorization, appends and fresh transport sessions.
When checking for a file scope, read one validated offer under the same
account lease as the revisions. Check presence even when revisions are
cached. Preserve errors and keep the full authorization traversal separate.
Count preliminary and live offer queries separately. Exercise an unchanged
request, a different key and an ordinary scope read. A preliminary hit cannot
stand in for the live check. Verify the query budget across fresh sessions in
`signed_availability_loopback_reuses_the_export_on_fresh_stores`.
Exercise removal and recovery in
`participant_network_chunk_export_checks_live_offers_and_fails_closed`.
A filtered response can skip selection only when the authoritative unfiltered
range is empty at the same finite cutoff. Bind every predicate and check the
committed source across both reads. A candidate row always needs the original
authorization path. Never turn a read failure into absence or reuse an empty
answer across requests. Check both sides of the range and verify that an append
immediately becomes eligible in
`signed_availability_empty_cut_rechecks_policy_storage_and_new_chunks`.
Treat a selected availability bitmap as provisional until the session checks
the participant after releasing the store lock. Exercise the policy race in
`participant_network_chunk_bitmap_requires_one_admission_and_a_final_live_check`.
The selection-owner regression
checks quiet park/reactivation, preserved capacity and rejection by another
repository owner. Runtime retirement closes publication before extracting cached
plans and owns their real SQL cleanup through the final work-permit release. Protocol success also does not
imply received data. The production-serving metadata regression preserves a
pending, not-yet-decryptable file queue and verifies that a fingerprint query
cannot rotate its tickets; accepted/duplicate events publish a consumable reception
signal and invalid events do not. Consume the signal outside its store guard
before invoking message/file/profile owners. A failed batch can still contain an
accepted prefix: dispatch its actual conversation scopes on error as well as
success. Cancellation cleanup must retain both runtime retirement ownership and
the original connection capacity until reception finishes; a retirement counter
alone does not bound concurrent workers. The partial-Followup regression in the
[paged session tests](../crates/mesh-talk-core/src/node/session/paged_tests.rs)
injects a real second-record storage failure, while the
[serving controls](../crates/mesh-talk-core/src/node/serving.rs) hold reception work
through cancellation, timeout and dropping outside the runtime context. Apply this
to both transport roles: a file-manifest requester can durably import a chat reply
before checking download consent. The [delivery regression](../crates/mesh-talk-core/src/node/delivery_runtime_tests.rs)
requires automatic plaintext and the exact recipient receipt after that real
bidirectional exchange, without a history read or another payload healing it.
Ordinary delivery/profile, verified-pull and channel requester paths need that
same reception owner before their first response. An outgoing receipt can retire
the awaiting attempt after it has imported a reverse-direction message; post-success
callbacks cannot own this accepted work. The delivery-runtime
`cancelled_requester_rounds_dispatch_reverse_dm_already_received_in_response`
regression establishes real persisted ratchets, cancels after the exact response
ingest, checks incoming plaintext and joins actual retirement before dropping
storage. Capture the operation's existing arrival classification in the same
owner so Drop cannot promote catch-up channel messages to live notifications;
`requester_reception_scope_preserves_channel_arrival_on_dispatch_and_drop` checks
real accepted channel content through both paths. Drain before pooled reuse;
preserve separate quiet-recovery decisions when no new accepted scope was dispatched. Reuse
completed export preparation under its current source stamp. Require exact Have
when ancestor closure depends on it; an independent plan may instead rebind its
cursor digest and apply the fresh Have as a read filter, without persisting query
IDs or rebuilding flags. The real TCP regression alternates Have sets and requires
correct fresh responses with zero SQL mutations. Unprepared or closure-dependent
views retain their existing staged preparation. In every case,
authority-only view validation deliberately permits a finite old source cutoff.
The same selected page may be saved repeatedly without advancing its resume
context. Keep source and view checks inside the owning transaction, but update
the stored context only when its value changes. The selection preparation
regression checks zero additional mutations/commits and rejects a retired view
even for a matching context.
Do not leave a completed lookup reconstruction classified as protected unfinished
bulk work. Retire a selection created only for that finished lookup without
marking bulk coverage complete or discarding a preexisting partial upload. The
[six-scope mailbox regression](../crates/mesh-talk-core/src/node/opaque_relay/incremental_tests.rs)
resolves a target outside the bounded recent-target memo across more scopes than
heavy view slots; actual unfinished-upload pressure retains its separate oracle.
Retain an ordinary responder view only after all response frames succeed, and
test terminal-send failure and cancellation while its store remains alive.
A reconnect or lost runtime memo must not manufacture another immutable event
for unchanged content. Randomized sealed ciphertext cannot establish plaintext
equality, and the sender may no longer possess the ephemeral decryption secret.
Keep any bounded sender fingerprint and canonical event in the same transaction;
recheck the retained original, full identities and required dependency on reuse.
The [profile publication regression](../crates/mesh-talk-core/src/node/account_profile_io_tests.rs)
compares actual retained IDs and source revisions across retries and reopen.
Count avatar signing on the retry path as well. Test matching and conflicting
bytes at the same revision before reusing a signed projection.
Measure repeated cryptographic work separately from writes: stable event IDs and
zero SQL mutations do not prove quiet CPU. A positive intrinsic verification memo
must bind the complete verification input, including every signature, and be bounded
independently of retained history. Read current ownership and selected data before
lookup; recheck requested identities and mutable authorization on every use.
The [indexed consent tests](../crates/mesh-talk-core/src/node/file_consent_store/indexed.rs)
count real signature invocations and cover same-ID tampering, requested identity
changes, fixed-capacity eviction and re-verification, alongside policy and owner
recovery tests.
The [announcement owner](../crates/mesh-talk-core/src/discovery/announce.rs) applies
this rule to complete public proofs, including the account certificate signature.
A cached intrinsic fact never renews presence, authorizes an account or validates
a fresh transport challenge. Bind a one-time challenge to its issuing scope
on consumption as well as on issue. Test two scopes that both admit the same
device, then a valid request and a replay. The [office custody suite](../services/public-post-office/custody.test.mjs)
checks the mailbox boundary separately from grant denial. When a shared
connection carries discovery and account mail, exercise a different
viewer and carrier account. Assert an authenticated positive match and
a denied mail scope independently, as in the [upstream fixture](../scripts/validation/pwa-office-upstream.mjs).
For a federated directory, observe publication and import before the first
viewer query. Keep the viewer out of local mailbox grants. Otherwise a
fixture may hide a deployment that only works when the viewer happens to
be admitted by the connected relay. An acknowledged subscription alone
provides no evidence of a return path.
For WebAuthn,
submit a response for the wrong operation before the intended one. Only the
matching operation may consume the challenge, before verifying the response.
Bound actual retained allocations; oversized inputs,
cache contention and poison preserve the original verification path. Test real
cryptographic call counts, every changed field and fixed-capacity recovery.
Apply the same rule to empty selected federation slices: validate session,
completion and resource authority, but do not rewrite unchanged session/global
charges. The raw-selection regression in the
[federation staging owner](../crates/mesh-talk-core/src/postoffice/storage/federation/tests.rs)
checks mutation and commit counts while preserving framing and revoked-session
rejection.
A durable version must not be invalidated solely by a new process identifier.
Qualify reuse through the current durable policy version and exact payload;
legacy versions without that qualification need a deliberate migration boundary.
Preserve policy ABA and direct-override invalidation rather than treating equal
payloads alone as unchanged permission. The eight-offer reopen, legacy-marker
and publication-rollback controls in the
[consent owner](../crates/mesh-talk-core/src/node/file_consent_store/indexed.rs)
exercise this boundary.
A cached SQL statement can still execute on every packet. Measure VM steps
for repeated unchanged lookups as well as recompilations. In the
[history validation tests](../crates/mesh-talk-core/src/node/privacy_sync/network.rs),
exercise independent owner mutations, unavailable tables and recovery
before relying on a versioned scalar read.
An indexed plan and fewer VM steps can still hide recompilation on a
second bind. Exercise both read orders and a sparse input on the same
connection in `dense_wrapper_page_avoids_scattered_index_leaves`.
When a tail shares one prepared statement across lengths, rebind the
endpoint and every padding slot on each use. Exercise a shorter page
after a longer one and the reverse. Check holes, duplicates and corrupt
interior values before publishing any result.

Keep costly permission lookups inside the branch that consumes them.
The [legacy membership reducer](../crates/mesh-talk-core/src/node/privacy_sync/principal/legacy.rs)
uses a deferred decision and tests that ordinary rows never request a genesis
owner proof. Preserve current authorization where required.
When skipping a run of ordinary headers, the participant still charges every
rank against both budgets. The repository validates the order before cache
access and rejects gaps and cutoff crossings. Cover a warm-to-cold transition
and a membership boundary in the [rank tests](../crates/mesh-talk-core/src/eventlog/repository/order/tests.rs).

For dependent rows, resolve each parent against persisted membership and
earlier accepted decisions. A prefetched parent may still fail policy. Test
a missing root, excluded author, narrow edge budget, mixed content and a
departure followed by a control that must resume individual processing
with `participant_network_future_run_obeys_bytes_rows_and_membership_boundary`.

Count view checks at the public operation boundary. Nested preparation can
reuse an entry check within one synchronous turn only. Preserve observations
after work and fresh validation after a yield, as covered by
`range_preparation_reuses_entry_check_and_revalidates_after_work`.
When moving final validation into a bounded read, keep the stale check before
the first fact on every page. A connection guard alone does not establish a
single snapshot across statements. Test a change during the last page and
unavailable version evidence. Count both guards and SQL executions. Exercise
empty input and unequal page counts in
`legacy_member_pages_preserve_sparse_facts_and_source_guards` and
`legacy_member_final_page_rejects_old_and_changed_sources`.
On a negative custody reply, exercise the first body read as well as the
positive path. In `cached_history_miss_shares_the_body_read_admission`,
count view checks and database guards from the actual reply to the next
send. Revoke at that reply and require a stale result before any new frame.
When the final read check also covers local preparation, keep that work
free of publication and waits. In
`participant_history_upload_id_pages_are_bodyless_and_exact_fetch_is_budgeted`,
change the generation during preparation and require the result to be
discarded. When borrowing a ready selection, also resume the original
publisher in `contact_profile_reuses_paused_history_without_taking_its_cursor`.

Check for overlapping queries in fallback paths. Once durable hints have
been checked, restrict the fallback to session progress. Verify repeated
positive and negative lookups, replacement, and retirement with the
[mailbox cache tests](../crates/mesh-talk-core/src/node/opaque_receive_cache/checkpoints.rs).
Always validate the current storage barrier before reusing a sealed mapping.
When the bucket owner maintains usage counters, compare the final charge
after eviction with the original charge inside the write transaction. Skip
only unchanged accounting. Test equal-size replacement, resizing, balanced
FIFO eviction and rollback of a failed cross-bucket move in the same suite.
For append-only hint pages, preserve input order and account for successful
insertions once per transaction. A duplicate can follow the last free slot.
Exercise full capacity, conflicting duplicates and rollback of the accounting
update in the receive owner's `retained_hint_page_` tests.

Match cache persistence to its actual lifetime. Runtime-only hints should not
pay durable WAL commits when restart deliberately invalidates their evidence.
Keep volatile metadata bounded, preserve current-owner checks and prevent cache
hits from becoming custody. The runtime-hint regressions in the
[opaque receive owner](../crates/mesh-talk-core/src/node/opaque_receive_cache.rs)
deny persistent hint writes and exercise TEMP rollback, retry and configuration
failure while retained evidence remains independently durable.
Nonempty retry queues can also be unchanged: rewriting the numeric tickets of
an already selected global suffix does not advance fairness. Prove the exact
account-wide order with a bounded metadata read before skipping rotation;
matching only the maximum ticket misses interleaved conversations. Keep byte
admission, completed-row deletion and fresh ownership checks. The idle-tail and
interleaved-conversation regressions in the
[file receive owner](../crates/mesh-talk-core/src/node/filebook/indexed.rs)
measure actual SQL changes and committed writes while preserving new-work turns.
Apply this rule at shared lower owners too: terminal export polling must retain
current selection/authority checks without republishing the same cursor for each
ID page. The direct and mailbox consumers share that rule in
[selected export](../crates/mesh-talk-core/src/eventlog/repository/selection/export.rs).
For an active page, keep reusable statements inside the authorized transaction.
A negative decision on the first parent must not mask a later read error.
Check that the flags and both cursor positions roll back together.
For batched membership checks, preserve repeated input positions and
distinguish an expired owner from an absent item. Inject a missing ID
past a valid page and verify rollback of rows, receipts and cursor in
`selection_retention_checks_are_bounded_and_preserve_the_resume_point`.
Count SQLite statement runs separately from connection acquisitions.
When measuring completed work, first assert its durable queue lane is absent;
an existing lane can make insertion idempotent while hiding recreate/retire
churn. The settled account-maintenance regression exercises actual reception
drain before repeating maintenance and checking changed-source recovery.

Finite preparation must survive unrelated ordinary appends without relaxing its
authority fences. Compare the owner's complete control and destructive revisions;
an unfinished derived index cannot certify a concurrent append. Capture completed
index readiness so later turns can progress. The ordinary-append and pending
observation regressions in [participant network selection](../crates/mesh-talk-core/src/node/privacy_sync/network.rs)
exercise progress alongside capability, proof, roster and file-policy invalidation.

**Evidence:** create more eligible items than one batch, put pending work behind
terminal history, and include a failed item, cancellation and newly arriving work.
Assert progress and budget preservation across turns. Count records examined
as well as results returned. A bounded result can still scan terminal history.
For a projection defined by explicit links, drive the query from those
links. Include an empty link set above unrelated terminal history and
verify ordering and rotation beyond both request and result windows.
Verify failed append, compaction and replay against the same pending set.
See source selection and publication rotation tests in the [group journal](../crates/mesh-talk-core/src/node/account_group/operations/journal.rs).
The `account_history_after_favorites_*` regressions in
[account sync tests](../crates/mesh-talk-core/src/node/account_sync/selection_tests.rs)
cover successful and failed optional exchanges, retained refreshes, unfinished
history pages and failure without pending work.
The `quiet_file_consent_rotating_iteration_has_bounded_checkpoint_writes` and
`rotating_offer_checkpoint_*` regressions in the
[file-consent store](../crates/mesh-talk-core/src/node/file_consent_store/indexed.rs)
check real multi-page rotation, restart progress, checkpoint failure, competing
writers and bounded cursor eviction.
The [group-file retry regressions](../crates/mesh-talk-core/src/node/group_file_authorization_tests.rs)
cover missing routes, cancellation, failed refill, full capacity and unfinished
discovery alongside cooled jobs. The private-file scheduler regressions in
[delivery runtime](../crates/mesh-talk-core/src/node/delivery_runtime.rs) and the
shared [retry owner](../crates/mesh-talk-core/src/node/delivery_retry.rs) cover
unrelated wakes, cancelled reservations, replacement attempts, completed-step
progress and capacity churn without retaining file payloads in cooldown hints.

A scheduling readiness predicate must represent completed negative results as
well as materialized positive output. A completely projected, current-source
channel can prove that the local device never joined and therefore intentionally
has no presentation row. Requiring that row recreates demand on every unchanged
observation. Reuse the existing account/source/full-count evidence at the
[metadata demand owner](../crates/mesh-talk-core/src/node/channel/checkpoint/presentation.rs);
keep current membership and plaintext admission at their original consumers.
The nonlocal-demand regressions in the
[checkpoint tests](../crates/mesh-talk-core/src/node/channel/checkpoint/tests.rs)
cover unchanged read-only demand, a later signed membership, stale sources and
retired participant generations. Absence of a current row or a partially prepared
reducer is not equivalent negative evidence. A never-created source can be
quiet only after checking that no pending, projected or retirement owner needs
work. Keep this absence check off the ordinary prepared-source path; recheck it
on each demand and retain the normal committed-source discovery recovery.

For expedited mail, keep live eligibility independent of historical page
progress. The upstream writer can acknowledge one verified item ahead of
a blocked scan only under its current scope. Never jump over earlier rows
or suppress their export to another upstream. If inventory commits an
item before live handoff, wake the same eligible exporter on that commit.
A duplicate must never be the only source of a wake. Verify downstream
acceptance at each hop before returning success. Exercise
`live_chain_requires_terminal_outlet_deduplicates_and_preserves_age`,
`live_handoff_requires_current_outlet_and_preserves_history_and_origin`
and the [handoff contract](network/post-office-federation.md#directed-live-handoff).

If a committed arrival is the only wake, an empty set of usable routes
must not consume that wake during temporary backoff. Keep the work under
the existing owner with a fixed lifetime, bounded capacity and an explicit
next wake. Distinguish a negative reply from failure to contact a peer.
Verify the original ID progresses after backoff without a second arrival
and that full slots cannot schedule a busy loop. Exercise
`route_backoff_delays_but_does_not_discard_committed_mail` and
`offline_hints_have_a_hard_bound_and_retire_without_extending_the_deadline`.

## R06: Exact authority and stale completions

When an indexed fallback validates the source on its own connection, avoid a
separate preflight read for that same answer. Keep the check on local returns,
including rejected proofs. Test guard counts and executed source statements
on hits and misses, then invalidate the source and repeat both paths. See
`authority_probes_validate_once_and_reject_stale_memory_and_indexed_answers`.

A cheap revision check may rule out a redundant update. Never use its
positive result to authorize a write or advance a receipt. Release the guard
before eligibility work and check the revision again at commit. Exercise a
newer decision arriving between checks, as in
`relay_consent_rechecks_sequence_after_offer_lookup`.

When a publication names its source revision, validate that exact revision
while copying bounded dependent rows. Release the guard before reentrant work
and recheck authority afterward. Test independent loads separately from
published reads, as in the [channel membership budget](performance-requirements.md#current-channel-membership-reads).

Separate foreground reconciliation from blocking the visible UI. For desktop
app lock, only use the unobscured path with loaded, matching settings that
exclude independent background locking. Hold the native read open in the
[App tests](../frontend/src/App.test.ts) and [portal scenario](../frontend/e2e/privacy.spec.ts)
to check focus preservation, protective coverage and failure handling.

When a visible status has a freshness limit, schedule its retirement through
the owning store even if no new events arrive. Recheck the latest observation
at expiry and clear the previous identity's state on replacement. The
[chat tests](../frontend/src/store/chat.test.ts) exercise staggered retries,
return to idle and account replacement in the same runtime.

Scope an explicit preview request and its decoded content to the same session,
resource and uninterrupted availability. Require a new click after replacement
or recovery. The [record preview tests](../frontend/src/features/chat/forwarding/ForwardedRecordPreview.test.ts)
check the read count as well as dialog visibility.

Retain the initiating feature lease across resource retries. A host guard
can retire the feature before invoking its commit callback. Recheck inside
that callback before publishing the staged file. Exercise reactivation at
publication and disabled access to a single-use link in
[the Drive loopback test](../crates/mesh-talk-core/src/node/drive/tests.rs)
(`loopback_lists_only_granted_files_and_rechecks_on_download`).

A browser can select a word during a secondary click. Capture the intended
range at pointer down, check the clicked position and revalidate the source
before copying. Keyboard menus can use the current range. Exercise both
unselected and highlighted text with real pointer events in WebKit, as in
the [portable message Copy test](../frontend/e2e/portable-core.spec.ts).

Clipboard feedback and fallback focus belong to one open surface, one value
revision, the requested range and the latest request. A selection can collapse
before selectionchange. Validate the range inside the action and preserve edits
made while permission is pending. Identical text can recur in another message
or a later reveal. Invalidate success, failure and reset timers on replacement
or dismissal. Exercise denial after success and late completion after reopening
in the [recovery key test](../frontend/src/features/recovery/BackupRecoveryKey.test.ts)
and [phone enrollment fixture](../scripts/e2e/pwa-enrollment.mjs).

A failed refresh provides no evidence of deletion. Keep the last authorized
view on transient failure or invalid proof. Require complete authenticated
membership before removing rows. Quarantine a denied snapshot across restart
and replica fallback until a fresh authorized read succeeds. Exercise all
four transitions in the [phone enrollment fixture](../scripts/e2e/pwa-enrollment.mjs).

Live and cached recipient selection share one admission check. Resolve history,
route and pending work before replacing the active editor or remembered recipient.
The [offline selection regression](../scripts/e2e/pwa-enrollment.mjs) checks a
duplicate click, a failed read and restoration of the controls.

An online check at admission can expire while a directory exchange waits for
a lock or signs a challenge. Recheck at the transport boundary for every
request, including replicas started by a route save. The
[phone pair fixture](../scripts/validation/pwa-phone-pair.mjs) disconnects
after the challenge and verifies both the absence of a late request and
successful recovery. The [office fixture](../scripts/validation/pwa-native-office-fixture.mjs)
also disconnects during route persistence.

Keep explicit navigation choices authoritative during asynchronous rendering.
The public language owner in `site/i18n.js` carries the requested URL language
through reader links while the first dictionary loads. The displayed language
changes only after validation. Exercise navigation before releasing the response
with storage blocked, as in the [reader shortcut test](../frontend/e2e/help-website.spec.ts).

A hidden React Activity retains refs and DOM while disconnecting effects.
During a workspace switch, DesktopWorkspaces must resolve focus by the selected
destination. A retained pane can still carry its previous active marker during
layout. The [workspace switching regression](../frontend/e2e/macos-titlebar.spec.ts)
checks focus and text selection after revisiting Drive and Favorites.
Use a distinct visit token for work that must end on hide. A boolean that
becomes true again on return can revive an earlier result. Check the token
before creating object URLs or continuing native operations. Route native
drops by visible pane bounds. The [Favorites preview regression](../frontend/e2e/message-favorites.spec.ts)
releases a pending read after reopening and checks that no URL was created.

A paginated list owns its visible rows. Only an explicit edit decision or
retirement of the owning runtime should discard an active edit. Preserve the
original write precondition when a refresh replaces the page. Independently
remove reader content that loses visibility. The forum regressions in
[NearbyDialog.test.ts](../frontend/src/features/chat/nearby/NearbyDialog.test.ts)
exercise both cases.

When a signed projection accompanies an independently valid identity, enforce
the projection proof at the endpoint that requires it. Exercise removal of
all projected fields together with their signature. The [phone enrollment
fixture](../scripts/e2e/pwa-enrollment.mjs) strips the desktop profile and
checks rejection before restoring the authentic contact list.
Also sample the list during a refresh. Keep the same view's verified rows
visible but disabled until the current owner replaces them together.
Clear them on rejected evidence or view retirement. A stable row count
after a refresh alone misses transient empty lists during navigation.

Browser permission prompts can outlive their originating session. Before
attaching a returned media stream, recheck the foreground owner and its
transport generation. Stop all tracks on a stale result even if the UI
already closed. The [PWA audio test](../scripts/validation/pwa-live-call.mjs)
holds a permission result across socket loss and checks both endpoints.
For a shared socket, distinguish a failed connection from deliberate replacement.
Only the former schedules reconnect. Check the session and one-use receiver
again after verification, including the rejection path. The [office socket
tests](../services/public-post-office/custody.test.mjs) cancel before and after
acknowledgment and replace a visit during signature verification.

When sibling editors reset with the same session, distinguish their React
keys by role as well as session identity. The [linked PC settings cases](../frontend/e2e/personal-messages.spec.ts)
mount both the capture and media check controls, check for duplicate keys
and verify focus returns to the originating device list button.

When cancellation can overtake asynchronous admission, checking only the
active slot loses an early cancellation. Have the commit owner remember
the canceled operation in the same bounded replay set used for admission.
Release that state with its parent grant. The [native visit tests](../src-tauri/src/linked_input.rs)
cover both orderings, duplicate cancellation, exhaustion and an unrelated
active drag. The [controller tests](../frontend/src/store/linkedControl.test.ts)
check closure before either a successful or rejected reply.

When a grant depends on a live source and a per-session copy, check both
before committing queued work and before reusing the grant. A missing or
delayed change notification cannot extend authority. Detach callbacks
before intentional cleanup and ignore callbacks from a retired copy.
The [linked viewing tests](../frontend/src/store/linkedView.test.ts) cover
queued input and replacement visits. The [capture-loss browser case](requirements/remote-control-requirements.md#input-admission-and-verification)
ends the sending track without an event during a drag.

Separate resource teardown from identifying who ended a visit. A transport
close can precede an authenticated stop. Release input immediately. The
prepared host may correct only a retained interruption for the same peer,
grant and visit. Cover a replacement visit, cleared activity and revocation
in the linked viewing tests. Check both endpoints in the
[physical browser fixture](../frontend/e2e/call-media-physical.spec.ts).

Keep the authority of a negotiated account decision independent of the device
that delivered it. Bind the decision to the exact proposal, make cancellation
terminal across reordered imports and check the original grant at use. Defer
automatic confirmation until the last page of a sibling exchange, so a
later cancellation in that exchange takes precedence. The
[recall policy tests](../crates/mesh-talk-core/src/node/recall/policy/tests.rs)
exercise offline cancellation, stop and linked devices with history disabled.

Gate only the action that depends on an optional grant. Group sends preserve
normal membership checks while the policy index catches up. Never attach a
grant from a partial index. See `ordinary_send_does_not_wait_for_recall_index`
and the [recall UI tests](../frontend/src/features/chat/RecallMode.test.ts).

For scoped lookups, capture the result and its authorization scope from the
same record under one read guard. Release the data lock before checking live
authority for that scope. The integration service's
`scoped_group_send_retries_and_narrowed_status_are_enforced` exercises scope
narrowing and the core's `outgoing_request_retries_are_durable_and_conflicts_are_rejected`
checks the retained receipt across restart.

When projecting account roles into device-shaped display fields, derive the
representative from the current validated account membership. A historical
legacy device owner cannot describe a transferred account role. Keep exact
account/device validation and bounded-snapshot inclusion together at the
[inventory publisher](../crates/mesh-talk-core/src/node/account_documents/inventory.rs);
the real modern and legacy transfer regressions in
[owner target tests](../crates/mesh-talk-core/src/node/account_group/tests/owner_targets.rs)
check readable inventory while preserving grants and the legacy owner field.

**Failure pattern:** work authorized before an await or queue delay commits after
logout, same-user relogin, account replacement or a policy off/on transition.
Comparing only the username or current Boolean value misses changed authority.
A conversation key can also survive runtime replacement. Bind a deferred
viewport jump and its result to the active runtime and conversation, and clear
the old pending jump when the user selects a new target. The [unread navigation
regressions](../frontend/src/features/chat/ConversationViewIdle.test.ts) cover
both replacement cases.

A remote call ID can recur across local call lifetimes. The [personal call
store](../frontend/src/store/calls.ts) creates its cancellation signal before
requesting pickup or media. A retired media request releases tracks returned
late and cannot retry capture or fail the next call. The [call store
tests](../frontend/src/store/calls.test.ts) defer capture success and rejection
across same-ID replacement for both caller and callee.

Capture the owner's exact session/runtime installation and relevant revision at
entry. Revalidate through the existing atomic commit seam before side effects
and before publishing private results. Treat frontend generation guards as UI
ownership, not host authorization. Read commands can expose stale private data too.
For library imports, capture the owner before reading the selected file or
starting the download. Recheck it before handing bytes to the installer, which
captures its own commit authority. The [pack manager regression](../frontend/src/components/PackManager.test.ts)
holds a file read across an account change and verifies both retirement and a
fresh import.
When a selected recall needs both the logical ID and aliases, resolve their
shared binding once. Preserve the requested ID on a miss or foreign scope
and derive aliases only from a verified bundle. The [file identity tests](../crates/mesh-talk-core/src/node/file_message_identity.rs)
cover sibling offers and the connection guard count.
When consolidating repeated database reads, keep reuse inside the current
synchronous connection owner. Preserve identity/generation error precedence and
retirement-job integrity before reading capability metadata, and repeat live
session/deadline validation at its final owner. The repository network validator's
[regressions](../crates/mesh-talk-core/src/eventlog/repository/network/tests.rs)
count executed scope reads and retain stale-view, corruption and capability-change
controls; a prepared-statement compilation count does not measure executed reads.
For warmed SQLCipher authorization queries that seek indexed binary ranges, use
explicit SQL BLOB casts for the bound values. Verify the
[relay session compilation regression](../crates/mesh-talk-core/src/postoffice/storage/federation/tests.rs)
across repeated sessions with different bounds. A cached statement can still
recompile when SQLite plans a range from the bound values.
Bind session effects to exact owner/generation rather than a replaceable display
object. Cosmetic profile refreshes must not restart inactivity timers, republish
call state or count as user input. The mounted [App regressions](../frontend/src/App.test.ts)
exercise metadata updates, actual input and same-owner session replacement.

**Foreground list recovery.** Test the sequence of visible row identities
across suspension, overdue expiry and a delayed read. Equal final counts can
hide a temporary collapse. Keep live status expiry independent of any bounded
layout hold. Cover failure and owner retirement in the
[presence tests](../frontend/src/store/presence.test.ts) and check node reuse,
focus and reduced motion in the [sidebar tests](../frontend/src/features/chat/Sidebar.test.ts).

**Compact sidebar labels.** Reserve space for adjacent actions and constrain
the label to one line when wrapping would move those controls. Keep the full
accessible name and expose truncated text on hover. The
[sidebar layout test](../frontend/e2e/sidebar-row-layout.spec.ts) checks the
minimum width with both normal and widened text to cover font differences.
After a viewport change, check actionability and measure both edges in one
browser evaluation so the comparison cannot mix frames during reflow. See the
[Drive dialog regression](../frontend/e2e/mesh-drive.spec.ts). When changing the
shortcut row, verify Tab order and focus restoration in
[message favorites](../frontend/e2e/message-favorites.spec.ts) and all supported
languages at minimum width in the [shell audit](../frontend/e2e/ui-audit-shell.spec.ts).

<a id="stable-dialog-frames"></a>
**Stable dialog frames.** Choose a shared `DialogContent` frame for asynchronous
collections and give the same frame to `deferredView` for lazy loading. A maximum
height alone still lets short content move a centered dialog. Reserve space
before the first read and keep long results scrollable at minimum window size.
When the opener disappears, give the loading dialog the same scoped focus
destination as the loaded view. Distinguish explicit cancellation from handing
off to the loaded view. Hold the import and test Escape before and after loading
as in [delivery recovery](../frontend/e2e/automatic-delivery.spec.ts).
Debounce typing independently of opening. Preserve only owner- and query-matched
rows while refreshing. The [Favorites scenario](../frontend/e2e/message-favorites.spec.ts)
holds a list invocation at the mock boundary and compares bounds across
loading, results, empty search and detail. Extend the
[dialog audit](../frontend/e2e/ui-audit-dialogs.spec.ts) for new collection surfaces.

Keep a pairing QR, its quiet zone and the code cancellation action visible on
first paint at the minimum window size. Check scrollport intersection as
well as square bounds with a long site name in the
[sidebar pairing regression](../frontend/e2e/audit-fixes.spec.ts).
Initialize countdown text when its portal mounts. In the
[dialog tests](../frontend/src/features/chat/LinkDeviceDialog.test.ts),
delay issuance across the deadline and check that no stale code appears
and focus returns to the trigger. When cancellation targets a runtime,
keep outstanding issuance and stops above all launchers for that runtime.
The login owner must reconcile sync writes across launchers, whether
issued by a category switch or by code generation. Resolve the old read
last and also replace the launcher before the write returns. Verify all
saved categories against the host and the next invitation's preparation
without revealing the retired code.
Replace the launcher before each reply and verify that a new code waits
for late issuance and its cleanup. Reject cleanup after the display deadline
and verify that both invitation panes replace the pending status with the
unconfirmed warning until the host deadline. Also delay a visible code,
fail cancellation on user request and automatic expiry and check that
crossing the earlier display deadline cannot release the host guard.
Fail a collapsed gateway recheck and expose Retry without another read.
Reject private invitation material before publishing a gateway edit to
another launcher. Test with a synthetic fragment and check field values,
accessible names and host calls after closing and reopening both entry points.
Also resolve the read with a stopped service or incomplete inventory.
Test recovery from the returned state as well as a thrown error. Cancel
replacement after expiry and verify that the public certificate fingerprint
remains available while the one-time credential stays absent.
During issuance, allow gateway reads and
verify that saving and disabling LAN access stay unavailable.
Test QR entry with and without
site choices and tab from the title to the first available control.
Remove the launcher with a visible invitation. Expect one stop for its
original runtime and none for a replacement login or runtime. Suspend draft
saving, remove and restore the selected source, then check that account
adoption requires fresh confirmation. Supply sites in a different order
from the issued URL and compare the selector, QR and browser shortcut.
A validation failure also invalidates a gateway
inventory read that started earlier. Hold the read across that failure, then
return stale success and stale error in separate runs. Keep issuance blocked
until a fresh read settles and only display the new grants.

**Restored focus and hints.** Keep [dialog focus ownership](architecture/module-boundaries.md#dialog-focus-ownership)
separate from hint activation. In the [dialog tests](../frontend/src/components/ui/dialog.test.ts),
exercise deferred close with the real trigger and assert both restored focus
and a closed tooltip. In the [shell audit](../frontend/e2e/ui-audit-shell.spec.ts),
verify that subsequent hover and keyboard navigation still disclose the hint.
For native phone dialogs, a tap can leave focus on the document body.
Focus the actual trigger without scrolling before opening the dialog. Test
touch and keyboard separately, including browser Back, in the
[phone enrollment scenario](../scripts/e2e/pwa-enrollment.mjs).

**macOS overlay controls.** Keep interactive targets clear of both the native
window buttons and the top resize border. The [titlebar regression](../frontend/e2e/macos-titlebar.spec.ts)
checks the four-point inset and target edges. A DOM hit can still land on
AppKit's window frame. Check native hit testing separately from DOM geometry
and report physical dragging separately from drag-region attributes.

<a id="desktop-choice-rows"></a>
**Desktop choice rows.** Popovers can autofocus a checked radio even when a
pointer opens the menu. A label-level `focus-within` ring then frames the entire
description. Keep the label clickable and flat. Use the radio or checkmark for
selection, subtle hover feedback and a visible `:focus-visible` indicator on
the control itself. Preserve forced colors and native keyboard behavior.
WebKit can activate a label without focusing the radio. Use the shared Radio
control so the next arrow key stays in that group, including when the engine
retains pointer modality. Check focus immediately after the label click.
In the [composer browser test](../frontend/e2e/composer-layout.spec.ts), check
computed row borders, shadows and outlines on open, after a label click and
after arrow navigation. Check focus on the control and Escape restoration too.
AppSelect moves focus asynchronously on arrow keys. Before pressing Enter,
assert that the intended option has focus and the field still holds its old
value. Check the committed value after reopening, as in the
[group attachment settings test](../frontend/e2e/attachment-approval.spec.ts).
Check the trigger as well as the options. Native select focus can draw an
outline on automatic focus or after Escape, even when option rows are flat.
The shared AppSelect and popover styles use a visible fill in normal colors.
Verify computed outline and shadow on open, Tab and focus restoration in
the workspace navigation check below.
When an opening menu focuses a control with a tooltip, suppress automatic
tooltip activation during focus restoration. Check that one Escape dismisses
the menu and returns focus without closing the underlying workspace. See the
[workspace navigation check](../frontend/e2e/ui-audit-shell.spec.ts).
For a nested confirmation, dispatch Escape from the first focus event as
well as after mount. The outer dialog may still own the document listener.
It must leave its own panel open and return focus to the confirmation trigger.
The [device dialog test](../frontend/src/features/chat/LinkDeviceDialog.test.ts)
exercises this handoff before changing account identity.
After an asynchronous retry or reset, verify both keyboard focus and visibility
inside the scrollable panel. A focused control can remain clipped when focus
restoration suppresses scrolling. The [minimum window test](../frontend/e2e/minimum-window.spec.ts)
checks the translation target and service at 760 × 520 with a 20 px root font.

A parked workspace can briefly reconnect an old control before a local read
recreates it. Restore a stable row key and input range after the read, only
while the pane still owns focus. The [Forum browser test](../frontend/e2e/nearby-posts.spec.ts)
checks the search selection after returning from Chat and the separator on collapse.

When multiple buttons open the same choices, anchor the popover to the button
that opened it. A hidden toolbar trigger has no layout box. The
[composer regression](../frontend/e2e/message-expiry.spec.ts) collapses the
toolbar and checks placement and Escape focus for both summary buttons.
Use the shared popover and hint primitives to hide detached content. A
virtualized row can remain mounted outside its scroll container. For transient
row actions, dismiss the menu when its anchor leaves view and release any
observer on close. The [message log regression](../frontend/e2e/ui-audit-message-log.spec.ts)
checks that scrolling back does not reopen the picker.

Background refresh must not replace settled content with a loading placeholder
on each invalidation. Keep presentation scoped to the same owner and resource,
and gate dependent actions on the latest result. In the
[attachment menu test](../frontend/e2e/composer-layout.spec.ts), hold the
device lookup open and compare the menu rectangle before, during and after
an unchanged result. Exercise reversed responses and runtime replacement in
`ComposerAdmission.test.ts`.

A closing popup's delayed cleanup can outlive a newer popup's focus ownership.
Default restoration may act only while focus is neutral or still belongs to the
closing content. Reuse the [shared focus owner](architecture/module-boundaries.md#dialog-focus-ownership)
for dialogs and context menus; preserve consumer cancellation and ordinary trigger
restoration. The real Radix controls hold old unmount cleanup until a newer
popover owns focus, then require that popover and its action to remain usable.

An element with negative tabindex can receive pointer focus and gain a
browser outline on the next keystroke. Keep message rows and the log's
fallback container flat. In WebKit a click can leave focus on that container,
so focus the actual button before dispatching a synthetic menu event.
The [message row regression](../frontend/e2e/media-scroll.spec.ts) checks
computed outlines after a gutter click and keypress, then verifies the
visible button and bubble indicators when Escape closes their menus.
For a right-click on a message, locate the original row and target its
`[data-context-menu]` bubble. The row center can land in the gutter on wide
windows. The [follow-up journey](../frontend/e2e/chat.spec.ts) checks that
Undo restores the flag and the open menu offers completion before using it.
When an optional action appears after a message commits, keep its width and
gap outside the text budget. The [compact row test](../frontend/e2e/ui-audit-message-log.spec.ts)
measures the space available to text and existing actions before checking
the new control. Keep the theme snapshots as a separate check for wrapping.

When adding a new message body, check every projection that copies selected
history. Reject an unsupported body before projecting it into empty fields.
Exercise mixed selections at the canonical source and renderer, as in
`typed_record_is_never_projected_as_empty_favorite_or_forward` and the
[Favorites selection tests](../frontend/src/features/chat/favorites/selection.test.ts).

For media that crosses a message size boundary, verify retained bytes and
rendered geometry separately. Use a source larger than one frame, compare
recipient bytes to the original and measure the decoded image and its bounds
before and after zoom. The [forwarding owner](features/message-forwarding.md#merged-record-format)
pairs `forwarding_to_group_delivers_ordered_text_and_independent_merged_file`
with `frontend/e2e/forwarding.spec.ts`. Check the encoded archive size against
the actual download batch boundary. Image dimensions alone cannot prove which
path a compressed fixture takes. Include multi-megabyte input in parser tests
so validation itself cannot exhaust the call stack.

A routing or capability preview must not become a second admission owner. When
the canonical reader reports a typed stale projection, preserve its existing
bounded preparation path before deciding authorization. Any cached local candidate
still needs full identity and current authority checks at the real commit seam.
The [forwarding owner](features/message-forwarding.md#source-admission-and-lifecycle) tests a
signed rename that needs preparation, plus dissolution and same-user/different-key
controls that must never produce a message or send receipt.

A current parent preparation can retain a child cursor whose stricter source
revision has expired. Retire and clear only that cached child under the parent's
current guard and exact-pointer comparison, then recompute through its existing
bounded owner. Repeatedly propagating the same stale child is not recovery, and
loosening the child's fence is not authorization. The
[decision ancestry controls](../crates/mesh-talk-core/src/node/channel/checkpoint/tests.rs)
cover safe appends, missing scratch, genuine positive/negative answers and
rejected query scopes; the existing real self-control Noise scenarios retain
their original operation deadline.

An asynchronous prepare/commit API must revisit mutable prerequisites after
expensive staging yields. A later synchronous commit allowance cannot finish an
arbitrary intervening control tail. Recheck cheap expiry and caller admission
before resuming the existing bounded preparation owner; check expiry again after
that await and preserve final atomic authorization. The
[channel file staging regression](../crates/mesh-talk-core/src/node/files.rs)
commits a real signed rename tail during chunk progress and requires exactly one
manifest; the sidecar recovery regression retains ordinary/protected acceptance
and rejects any authorization after its durable WAL commit.

Account for reentrant store subscribers and callbacks that can retire an owner
synchronously during publication. Lock once when combining sensitive proof and
revision checks. If a guard must be released around preparation, reacquire it and
check all invalidating conditions; an earlier successful check is insufficient.
Compensation must identify the stale operation's own effects and must not erase
newer valid state.

Scope presentation readiness and failure flags to the resource that produced
them, too. A component-wide decode failure can suppress a replacement image,
and a retired load callback can publish stale geometry. The
[inline media owner](architecture/module-boundaries.md#inline-media-presentation) binds both
outcomes to the current URL and session; the replacement-source and retired-load
regressions in [MediaPreview tests](../frontend/src/features/chat/MediaPreview.test.ts)
exercise recovery and rejection of stale callbacks. A failed derivative
cannot establish original playback failure. The same suite forces a missing
poster, opens the player, dispatches a real player error and retries.

**Evidence:** pause at the real commit seam; replace the session with the same
owner, change the relevant policy revision, or remove the source; then resume.
Assert no stale mutation or plaintext publication, plus a valid positive path.
The [desktop session owner](architecture/module-boundaries.md#2-feature-owners-and-shared-decisions)
and [runtime admission](../src-tauri/src/runtime_admission.rs) define the shared seam.

Bind host-relative directory hints to the authenticated socket. Test a direct
request that succeeds over a different, proxied endpoint, including channel
reuse. Attribute observations to the winner while keeping the attempted
address separate for scheduling. Authentication
identifies the responder but cannot prove a forwarding host exposes the
responder's other ports. Exercise direct and proxied directory replies with
the same member and gateway assertions in the bridge client loopback tests.

## R07: Observation is not mutation ownership

**Failure pattern:** a never-settling read leaves the UI busy forever; a timeout
is treated as failed durable mutation; clearing a busy flag allows duplicate
submission while the original native write continues; optional hydration hides
a known successful commit.

Use existing bounded read/observation helpers, retire stale listeners/timers and
offer a recoverable UI state. Preserve the actual mutation's ownership, ordering
and exact operation ID until its real outcome is known. Unknown admission must
remain unknown; reconcile or retry according to the owning idempotency contract.
Process a late definite refusal without fabricating a protocol terminal state.

In the phone offline installer, a failed first install can discard the worker
registration. Reacquire the registration on recovery and observe the active
worker. In the [enrollment fixture](../scripts/e2e/pwa-enrollment.mjs), serve
a mismatched asset, verify no partial cache survives, and reconnect twice.
Check one new registration, the same live document and a verified offline
launch. Also exercise failed updates with a usable prior version.
An update request can finish while a replacement is waiting for the repair
window itself. Remove the old homepage across versions, hold a second editor
open, reject an incomplete update and require verified control and a
same-device offline restart after closing only the other window.

Keep navigation independent of network submission. In the
[tablet fixture](../scripts/validation/pwa-shell.mjs), hold the submission
lock through reconnect, open the settings pages, switch editors and release
the lock. Only the current submission may change its editor, route or status.
Keep the queued send under its existing delivery owner.

In a transient action sheet, bind asynchronous results to the opening and
the specific action. Capture an explicit text selection at activation. A
denied copy must preserve that range or a newer user selection. Closing and
reopening the same message invalidates the previous request, including its
focus and status updates. Exercise both outcomes in the phone enrollment
fixture (`MT-PWA-004`).

For anchored controls, measure and constrain the same visible viewport.
During browser pinch zoom, layout width can stay constant while actions overflow.
Recheck the menu after zooming in and restoring scale in `MT-PWA-004`.
Measure its source again after the final layout and scroll adjustment.
Exercise an open menu across both a column change and a reduced height.
For an installed notification tap, verify the selected conversation in
the receiving document, including reuse of an existing window with a
draft. A captured launch URL alone cannot prove navigation. See
[`verifyTablet`](../scripts/validation/pwa-shell.mjs).
For a panned keyboard viewport, verify hit targets as well as rectangles.
An ancestor can clip a correctly positioned control. Exercise both the header
and composer with a nonzero viewport offset in `MT-PWA-008`.
The shell must release keyboard geometry when its editor disappears.
In `verifyTablet`, leave search for Settings without a resize, then replay
the stale viewport on resume. Check both the first action and the dock.
The system can composite an effect beyond the CSS safe area. Exercise both
zero and nonzero insets, including both tablet columns, keyboard dismissal
and a browser tab in [the installed shell fixture](../scripts/validation/pwa-shell.mjs).
Verify text clarity on the installed device separately. A page screenshot
does not capture the system status bar.
For directional gestures, test a reversal across many small movements as well
as one large movement. Check the computed stationary cue under reduced motion
in `MT-PWA-032`, since focus styles can override it.
Check the actual scroll port against the header after scrolling and after
keyboard or orientation changes. Top padding can protect the first paint
while later rows still scroll behind a translucent header. In `MT-PWA-003`,
insert content before the reading anchor during search and check the original
message and offset on exit. Wait for the app shell to adopt the new visual
viewport before taking a reading baseline. Resizing the browser can return
before the app's next layout frame.
Do not turn failed readback into an empty successful save or resend an accepted
message because optional roster, preview or notification work failed.
For browser device enrollment, read the committed identity back through the
same path used after restart before enabling pairing. A readable public key
alone cannot establish that its signing and exchange keys survived storage.
The [enrollment regression](../scripts/e2e/pwa-enrollment.mjs) reloads a device
with a missing private key and verifies that pairing stays unavailable.
Claim local submission ownership synchronously before starting asynchronous
work. A React state update can render the busy indicator after a second input
has already arrived. The [composer screenshot regression](../frontend/src/features/chat/ComposerScreenshot.test.ts)
dispatches two Enter events in one turn, verifies a single attachment admission,
and verifies that a rejected admission releases ownership for retry.
Preserve independent successful observations in presentation. Member custody and
post-office custody can both exist; a fallback expression must not hide one when
the other becomes positive. The [delivery footer regressions](../frontend/src/features/chat/deliveryFooter.test.ts)
cover simultaneous confirmations and absent relay evidence; the mounted
[status disclosures](../frontend/src/features/chat/DeliveryDetails.test.ts) cover
late confirmation, independent explanations and removal of stale relay status.
Durable local erasure must classify its target from canonical identity, not an
enumeration of display projections. A ready history observation is not a lease
on subsequent projection readiness, and a generic mutation retry can repeat work
that already committed. The [local erasure owner](../crates/mesh-talk-core/src/node/lifecycle.rs)
checks a real pending archived projection, unrelated DM/unknown targets,
suppression failure without erasure, and retained suppression after reopen.
Do not attach unrelated global projection work to a narrow mutation. Text
erasure has no file keys to revoke; a full file-book reconciliation can fail on
unrelated reads or concurrent acceptance after suppression already committed.
The `owned_read_failure_text_erasure_does_not_reconcile_unrelated_files`
regression in [delivery tests](../crates/mesh-talk-core/src/node/delivery_runtime_tests.rs)
qualifies the real read failure, verifies text removal and suppression, and
retains the unrelated live file. File erasure still revokes its keys before
physical removal, and reconciliation still rejects stale revisions.

Native permission observations and the operation they describe must share the
same application identity and native provider. Do not query one notification API
while sending through another that can substitute a process-wide bundle identity.
The [notification owner](../src-tauri/src/notifications.rs) shares the macOS center
between observation, explicit prompting and delivery; its unavailable-identity
and request-content regressions cover rejection and distinct delivery IDs.
Contradictory native fields must remain unknown, not an inferred grant or denial.
The macOS status regression includes enabled alerts alongside denied/undetermined
authorization, and the opt-in bundled control observes permission and actual
Notification Center delivery as independent assertions.
The [hosted notification control](../scripts/ci/notification-native.mjs) runs the
current instrumented Host test from an isolated bundle without authorization
requests. Its raw native before/after authorization and delivery assertions remain
separate: not-determined authorization does not establish Notification Center
absence. Compare product delivery against an independently built native reference
in the same observation window; reject either asymmetric result, and observe both
absent through the original deadline. Neither fixture may reuse the other's request
builder as its oracle. The prompt guard must reject forbidden intent before invoking
the native API.
A portable metadata/signing fixture is not OS authorization evidence.
The [native completion adapters](../src-tauri/src/notifications/mac_callbacks.rs)
keep callback completion separate from permission grants and retain only their
reply sender. Real block invocations cover native errors and successful completion,
plus late replies after observer retirement and release of the captured sender;
these unit tests never request OS permission or submit an OS notification.
Packaged authorization, revocation and actual alert presentation still require
native evidence; neither a dismissed banner nor a valid signature proves permission.

Keep inspection affordances separate from mutation permissions, and propagate
the containing view's restrictions into nested inspectors. Opening a reader must
not restore mutation authority. A bounded projection may omit existing data;
follow its owner's pending/remainder state rather than treating an empty visible
slice as an empty collection. The [reaction-summary contract](ARCHITECTURE.md),
[MessageBubble regressions](../frontend/src/features/chat/MessageBubble.test.ts)
and [inspector flows](../frontend/e2e/reaction-summaries.spec.ts) exercise these
boundaries with incomplete inline rows and read-only contexts.

When a committed group file still needs history metadata, reconcile the
pending send at the shared history publication point. An automatic invalidation
can supersede an explicit reload. Match the account, group, operation and public
event ID, keep the history position, and never retry based on a missing row.
The [chat store tests](../frontend/src/store/chat.test.ts) delay the matching
row until an automatic refresh and include same-name files on either side.
Observe each published list, including when history precedes the submit reply.
For a new outgoing file during an unresolved send, reuse the bounded operation
observer. Match only committed identities before exposing the list. Two sends
of the same photo retain distinct client IDs through out-of-order refreshes.
Show outgoing attachments in the message log as soon as the local intent owns
the source. Release the staged composer batch at handoff. If a new outgoing
group file appears before either the submit response or the matching operation
status, collapse unresolved previews to an inline sending status without
assigning an event or discarding a retry source. Exercise conversation switches,
subsequent drafts and delayed replies in [automatic delivery](../frontend/e2e/automatic-delivery.spec.ts).
Use measured progress only while active and never infer transfer from missing metadata.

**Evidence:** hold IPC unresolved beyond the observation deadline, attempt a
duplicate action, then settle the original call with success and with refusal in
separate cases. Switch sessions during the wait. Assert bounded UI observation,
no overlapping mutation and correct late settlement. See
[group operation tests](../frontend/src/store/accountGroupOperations.test.ts),
[outgoing intent tests](../frontend/src/store/outgoingIntent.test.ts) and
[coordinated state owners](architecture/module-boundaries.md#coordinated-state-owners).

## R08: Durable state and failure semantics

Key the authenticated subtree by the login that established it. A request
counter can advance for an unrelated nickname change, including a failed
one. Remounting on that counter discards editor state and pending cleanup.
Test both rename outcomes with a hidden edit and verify that a pending
revocation still blocks issuance after unlock in `device-enrollment.spec.ts`.

Before signing out from a secondary action, check the session’s unsaved
editors, including hidden workspaces. React Activity can disconnect their
effects while retaining input. A failed save must keep the editor available.
Acknowledge the native write before releasing a saved draft. Check that
the acknowledged write is still the last one and no dirty keys remain at
handoff. Completing a send can clear its pending flag and queue a new write
while the earlier save is in progress. Delay that save and reject the
queued clear in `LinkDeviceDialog.test.ts`. Exercise a
hidden edit, rejected save and successful retry in `device-enrollment.spec.ts`
and a background publication in `moments.spec.ts`.

When an operation publishes durable data before starting a session, retire
the request at the commit point. Preserve distinct outcomes for a namespace
conflict, a failed write and a saved profile awaiting sign-in. Only a
confirmed conflict can instruct the user to resolve a duplicate name.
Before a single-use transfer, check whether the target already has that
account by stable account ID. A matching name alone cannot distinguish
a returning user from a collision. Use hints only for navigation. Test
different aliases, ambiguous matches, corrupt bindings and a concurrent
installation in `identity::account_login::tests::`. Confirm a returning
login consumes a fresh invitation only after confirmation. Verify the
authorized credential against the existing encrypted account binding and
keystore, retain second-factor checks and test that storage identity and
history policy are unchanged. Compare both inventories before and after
repeated returns. Never register a temporary login peer. A first installation
confirms local publication on the original channel before source registration.
Reject stale selections before publication. A failed second factor retries
only local verification, with the original authorization deadline. Explain
a saved profile after verification expires and show missing source
confirmation separately from successful local login. In
`LinkDeviceDialog.test.ts`, replace the launcher during cleanup and deliver
the original receipt after an inconclusive stop. Require one notice and
unchanged focus in the new view.
Separate dismissal from withdrawal. Closing a progress view discards
secrets, but a missing pending request may indicate an earlier commit.
Retain an opaque operation identity for its terminal result. Exercise
both receipt orders, dismissed retries and replacement sessions in
`LinkDeviceDialog.test.ts`. A timer can offer recovery but cannot prove
cancellation. Test an unpublished, a busy and a missing ticket separately.
If a stop targets a ticket, never reuse it for a retry after transfer
failure. A late stop can reach the native owner before its reply reaches
the UI. Delay the stop across the next submission in
`DeviceEnrollmentDialog.test.ts` and verify the new ticket wins. If that
ticket also owns a later factor challenge, a negative stop may have
discarded the challenge after publication. Test both response orders and
two pending stops. Recover the saved account without submitting proof to a
retired challenge or inferring remote confirmation from local sign-in.
A synchronous confirmation can outlive a deadline while timers cannot
run. Recheck ownership and expiry after confirmation, immediately before
writing sensitive text. Exercise a delayed confirmation in
`LinkDeviceDialog.test.ts` and both clipboard paths in
`sensitiveClipboard.test.ts`.
Scope optional history consent to the selected signed account. On a
rescan, accept only the same account after reselection. In
`DeviceEnrollmentDialog.test.ts`, replace the account behind a reused
selection ID and verify the submitted request excludes history.
When discovery grants a temporary choice, invalidate it at rescan start,
including on invalid input. Recheck the exact selection at publication.
Exercise the native boundary in `device_enrollment::tests::` and verify
recovery without resubmission in `DeviceEnrollmentDialog.test.ts`.

When a fixture models device removal, retire all owners of its disposable
SQLite database before removing the database and any remaining WAL and
shared-memory files. Verify the replacement starts with empty authority
and storage. Reopening an existing profile tests a different boundary.
The [relay survival tests](../tools/forum-prototype/tests/relay/survival_tests.rs)
exercise both replacement and restart after a private save.

When a store reserves space to replace a live record with terminal
evidence, protect that replacement from unrelated admission failures.
Classify known targets across inventory pages and commit their proofs
before admitting new rows. Ordering statements within a shared transaction
still lets a later quota rejection roll back the deletion. The
[forum prototype regressions](../tools/forum-prototype/tests/relay/failures.rs)
exercise a full store with a new reply and with unseen proofs sorted
before a known target. Check the retained proof and absence of the body
before retrying the rejected work.

When reclamation changes granularity, exercise both the remaining rows
and the last row that triggers mailbox retirement. Check the lifecycle
before starting federation, then check each eligible and evicted ID after
the exchange. See `retiring_mailbox_does_not_abort_other_federation_rounds`
and `pressure_recovery_stays_quiet_when_the_retained_set_fits_again`.

When a storage rejection controls a client's next action, preserve its
typed meaning at the responding boundary. The native browser-office adapter
maps relay pressure to the [custody quota response](network/post-office-federation.md#browser-access-and-public-post-office).
Cover the mapping and the storage decision separately. Verify that valid
growth receives no receipt until admission commits and that a duplicate
retains its previous receipt while the event remains eligible. Exercise
full-store replacement, rollback and replay after restart. A retired copy
must neither displace fresh mail nor block a later item in a relay batch.
Check receiver history independently of office custody. A normal return from a
storage transaction can commit even when the response reports rejection.
Defer dependent writes until admission succeeds. In the public office quota
test, query bridge inventory after a rejected phone deposit to verify that
the transaction published no new route.

Prove forwarding for the exact authorized account. A live discovery socket
or a valid custody receipt cannot establish that account's import path.
Exercise two independently authorized accounts against one pinned service,
including a second account with a working directory but no bridge, then
verify both transfer directions and isolation after admission. Keep a
recipient receipt as the only delivery evidence. See the
[upstream fixture](../scripts/validation/pwa-office-upstream.mjs).
For cross-protocol custody, compare the original signed expiry on both
sides of a round trip. Reject a missing or changed deadline before advancing
the local cursor. Exercise stale changes from a second installation and
prove that changing a default cannot expose older deposits in the
[custody suite](../services/public-post-office/custody.test.mjs).
On a client, scope fallback to a verified target and a transient outage.
The [phone fixture](../scripts/e2e/pwa-enrollment.mjs) must reject altered
identity, denial and missing recipients even if earlier rows remain visible.

A status change can resize a scroll viewport without changing the rows.
Capture the reading position before inserting a notice. Keep a pinned tail
visible and leave readers of older messages in place. Repeat the same
failure and assert zero visible text replacements, then recover while
scrolled up. Keep transient gesture styles out of message comparisons.
Finish an unchanged read between touch movement and release and verify
that the original bubble completes the quote, as in the
[phone enrollment fixture](../scripts/e2e/pwa-enrollment.mjs).

Separate refresh failure from loss of already published content. The
[history owner](../frontend/src/store/conversationHistory.ts) retries only
typed checkpoint conflicts within the original deadline and rechecks session,
selection and request identity before retrying. A late success can trigger
one fresh read, never publish its expired result. Downstream observer errors
cannot revoke a committed snapshot. Cover these boundaries in the
[history tests](../frontend/src/store/conversationHistory.test.ts) and check
cached rows, draft focus and empty-history recovery in the
[chat scenarios](../frontend/e2e/chat.spec.ts).

When a verified export rejects a derived transfer cache, confirm source
corruption before invalidating it. Hold the same logical owner as receive
publication, persist the replacement demand before removing the cached bytes,
and prevent a stale completion from acknowledging that new demand. A failed
destination write or an existing user export remains separate evidence.
The [attachment export regression](../crates/mesh-talk-core/src/node/files.rs)
checks the corrupt-cache recovery and the preserved destination.

A saved chat or an empty inbox does not establish who sent the first encrypted
message. Derive the initial ratchet direction from actual message progress.
Authenticate a first inbound event before persisting its receiver state.
Never reset an active session after a decryption failure. Exercise first contact
with the second device offline and verify reply and reload in the
[paired profile regression](../scripts/validation/pwa-phone-pair.mjs).

### Reset creation intent together

Filtering recipient choices must preserve the selected identity. Keep unset
and explicit bearer access distinct through submission. See the nonmatching
link search regression in [DriveActions.test.ts](../frontend/src/features/chat/drive/DriveActions.test.ts).

A creation form owns its audience, title and retention choice together.
Cancel or restore all three as a unit. Recheck the selected accounts before
submission so a disappearing contact cannot silently change the audience or
the membership rules. Exercise cancellation and roster churn in
`CreateChannelDialog.test.ts`.

### Choose the storage owner

During design and review, trace one write from the user action to its
acknowledgement and one read from a fresh WebView. Ask what the user would lose,
what private content could become visible, or what work would repeat if the
renderer disappeared immediately after reporting success.

Apply nested settings patches to the latest acknowledged fields under the
native writer. Migration defaults belong to legacy reads. Omitted choices
in a patch must keep their current values, particularly sharing permissions.
Exercise disabling, reloading and partially re-enabling through the same
patch path as the UI. See `optional_features_are_local_and_drive_sharing_stays_paused`
in [desktop settings](../src-tauri/src/settings.rs).

| What the value represents | Where it belongs | Review question |
| --- | --- | --- |
| A user decision, user-created content, installed asset, or progress needed to resume work | The existing Rust domain owner or native profile store, accessed through scoped IPC | Can the native owner restore the action and its dependent data with browser storage empty and account sync disabled? |
| A disposable copy, such as a refetchable catalog or thumbnail | A bounded renderer cache when caching has a concrete benefit | Which source rebuilds it, how is a stale copy invalidated, and is eviction safe for privacy and correctness? |
| A temporary interaction, such as an open menu, selection, or current hover | Component or session memory by default | At what point should it reset? If the user expects it back after restart, reassess its lifetime and owner. |

Measure remote work for the complete authenticated read, including admission,
indexes, quota counters and cleanup. An empty page can still cause persistent
writes. Test cold replacement between challenge and use, replay, rate
exhaustion, and a working identity endpoint with unavailable storage. The
[office regressions](../services/public-post-office/custody.test.mjs) cover
idle signed reads and a second approved office during a storage outage.
Count preparatory HTTP calls even with a healthy push subscription. Exercise
an established socket with HTTP disabled, a stale identity reply, a scope
mismatch and reconnection to a peer without the negotiated capability.

Test skipped upgrades against each shipped storage layout, including
different key formats under one schema version. In the
[browser launch fixture](../scripts/validation/pwa-shell.mjs), hold another
window open, retry, compare the public identity after reload and read
encrypted records through new indexes. Verify the old version and original
identity remain intact after an incompatible upgrade aborts. Exercise native
and wrapped exchange keys through both device restore and encrypted session
restore. Verify non-exportability and public identity across two launches.

The standalone phone PWA has no native profile IPC. Its local encrypted
IndexedDB records belong to that installation. Compare a draft revision
inside the same transaction that consumes it. A stale window must never
delete a newer edit. If a final draft write fails but enqueue succeeds,
retire the superseded revision in the enqueue transaction. Invalidate lifecycle
flushes queued behind that commit for the same edit. Verify a clean
relaunch and a competing edit. Treat a paused submission separately from
inbox eligibility. Test a new inbound message before tapping Retry and
check the original outbox ID and recipient count. For reload tests, wait for the exact committed value
or anchor and offset. A prior record may already exist. For a restart after
closing nested dialogs, wait for each underlying history entry as well as
the visible controls. The [office fixture](../scripts/validation/pwa-office-fixture.mjs)
checks the saved recipient across restart and requires the composer to return
without navigating back into a conversation. Check the restored UI and a
second writer in `scripts/e2e/pwa-enrollment.mjs`. When a preview
changes under an active search, verify both row visibility and the empty
state after an external create, edit and deletion. Reconstruct
retry eligibility from the durable queue including any explicit pause.
Save the send intent before any route probe. Only an unattempted desktop
intent can switch to its authorized backup. Before custody, retry an existing
multi-office envelope only within both its original and current approvals. Freeze the desktop route before sending,
or atomically replace the pending entry with its office envelope and ratchet
checkpoint. Exercise page loss during route selection as well as response loss.
For restart before submission, intercept acquisition of the submission lock
after enqueue and verify the pending row has no custody receipt. A live
WebSocket can carry the deposit before the first HTTP challenge.
A recent-message display window can evict pending rows. Test a hidden
queued item, a denied submission and a forged response across reloads.

For an offline app shell, a matching cache key or HTTP success does not establish a consistent
release. The site builder records each asset digest before publication.
The service worker validates the complete candidate cache before activation
and preserves the active cache on failure. Exercise a stale asset served
with HTTP 200 and recovery on the next load in
`scripts/e2e/pwa-enrollment.mjs`. Never clear device keys to repair the shell.
Keep the recovery entry and its dependencies outside the failing cache.
Test a damaged boot module while the worker is still active, a cache miss
during rollout and an offline return with the original draft and identity.

Choose the scope separately from durability. A “hide on this device” decision
survives restart in the matching native profile and stays on that device. Use
the existing account sync path only when other devices should receive the
change. Credentials and cryptographic keys follow their existing protected
storage contract. Apply the same classification to a persisted field inside a
larger store and to bytes referenced by a record, such as an installed pack's
archive. A durable catalog entry alone cannot restore missing bytes.

Restore each record through the owner that originally committed it. A signed
proof may reference a log frontier without occupying a sequence in that log.
Exercise two independent records at the same frontier during a restore;
the [recovery tests](../crates/mesh-talk-core/src/node/recovery.rs) cover this
for personal file cards.

Keep one authoritative writer. The native owner validates the scope and full
record and commits it before the UI reports success. Persist a receipt ledger
and its cursor before retiring acknowledged work. When moving legacy browser
data, import only the matching scope. A committed empty value or deletion takes
precedence. Clear the old copy only after the native commit succeeds.

Exercise the relevant failure through the feature's normal entry point. For
durable state, reopen the same profile with empty WebView storage and check the
user-visible result. For a cache, evict it and verify reconstruction. When
changing scope or migrating data, also cover an owner switch and an interrupted
write or retry. Record the owner and recovery evidence in the existing feature
contract when its behavior changes. See the
[desktop storage decision](decisions.md#keep-recoverable-desktop-business-state-in-its-native-profile).

### Stored data compatibility and recovery

When a legacy field encodes a deadline, apply the same interpretation on
ingest and on reconciliation of existing rows. Compare equal inventories
in both directions with distinct local arrival times. Verify expiry and a
genuine correction separately. The indexed office regressions are
`short_attachment_wire_horizon_does_not_restart_an_equal_exchange` and
`earlier_known_origin_invalidates_sent_snapshot_then_bounded_retry_converges`.
Treat a compiled retention limit as deployment state. Check it before
replacement and after startup, then test repeated recovery with no new
input under both constrained and restored capacity.

Keep unfinished replication independent of the visible history window.
Transfer ownership from the delivery queue in the same transaction that
commits the verified receipt. Retire each copy only after its destination
confirms import. Exercise eviction, restart and a lost acknowledgement in
the [phone](../scripts/validation/pwa-phone-pair.mjs) and
[office](../scripts/validation/pwa-native-office-fixture.mjs) fixtures.
Keep notification health separate from request outcomes. A lost socket
can still leave HTTPS usable. Require a failed request or a verified route
improvement before switching, and preserve the submission owner after an
ambiguous response. The [native office fixture](../scripts/validation/pwa-native-office-fixture.mjs)
checks a lost custody response with notifications unavailable.
Persist verified custody and narrow the eligible office set before starting
a sibling history upload. In `scripts/validation/pwa-office-fixture.mjs`, check
that the outbox transaction has completed when the first history checkpoint
is written. A history completion must not recreate a row removed by a
concurrent recipient receipt.
Exercise failures both before and after custody. A verified contact receipt
can wake the computer mailbox writer after commit. Replay only the matching
checkpoint, without resending to the contact or acquiring the submission
lock while holding the conversation lock.

Before skipping a previously consumed page, check for outbound work committed
with its cursor. In the [phone pair fixture](../scripts/validation/pwa-phone-pair.mjs),
interrupt receipt submission, reload, replay the same head and lose the
first custody response. Require the same receipt ID, one verified delivery
at the sender and no further mailbox traffic on a duplicate hint.

Exercise both arrival orders when a desktop history row and a verified
delivery share a logical ID. Merge before applying the window bound and
keep the delivery times. Reopen an older mixed checkpoint with a distinct
ID carrying the same text and time in the
[installed shell fixture](../scripts/validation/pwa-shell.mjs).

When one stream carries independently encrypted event kinds, verify the
envelope before dispatch. Advance the shared cursor for authenticated controls
without consuming a chat key or generating a message receipt. Exercise a
control before the first encrypted text, a forged signature, an out-of-order
delivery and a reload in the [phone pair fixture](../scripts/validation/pwa-phone-pair.mjs).

When delivery ownership changes, exercise the old pending queue through
acceptance, restart and the next send on the original transport. A successful
handoff does not publish an event to the original author's log. Verify that
the next event has resolvable parents and that the recipient sees each message
once. The HTTP-only upgrade case in `scripts/e2e/pwa-enrollment.mjs` covers
this boundary with the native office enabled.

When a fixture forwards a buffered HTTP body with fetch, let the outgoing
client set the authority and body length. Preserve the browser's origin and
preflight headers. The [office proxy regression](../services/public-post-office/custody.test.mjs)
checks the bytes received over loopback and rejection of an unrelated origin
with the Worker runtime loaded.

For background HTTP delivery, exercise the configured runtime through its
outbound request boundary. A mock replacing `fetch` can accept options the
host rejects before dispatch. The [office alarm test](../services/public-post-office/custody.test.mjs)
intercepts the provider outside the Worker. It requires encrypted requests
for an explicit test and a fresh deposit, including a redirect that must
never receive a second request at the new location.

Treat positional bincode fields and enum discriminants as persisted identifiers,
including nested records. A default on an inserted field cannot recover an
untagged sequence. Freeze the previous writer's bytes independently of the new
struct and reopen an encrypted log with both generations. Verify pending
transactions, explicit modes, rejection of malformed records and unchanged
bytes after read-only replay. The delivery store owns this regression in
`legacy_file_cards_reopen_without_rewriting_the_outbox`. Keep extensions
after the entire legacy record, including any optional suffix. For encrypted
backup receipts, `backup_status_is_private_durable_and_reports_corruption_without_changing_the_key`
covers both aggregate-only and per-file records.

Before replacing an installed application, fetch and compare the intended source
base with the current integration branch and inspect persisted schema compatibility.
A locally successful build can still downgrade an installed reader. Never delete
or recreate a newer database to make an older reader start. The
[pack storage owner](../frontend/src/store/packs.ts) and its
[storage regressions](../frontend/src/store/packs.test.ts) own catalog migration;
verify installed appearance and retained library contents after replacement,
not only a clean-profile startup. Keep source freshness and schema compatibility
as separate evidence from signature validity and notification authorization.

**Failure pattern:** a read-modify-write race loses another update; optimistic
success precedes durable acceptance; retries duplicate writes; a failed/corrupt
read is silently treated as empty state; cleanup after a partial failure destroys
recoverable user data.

Validate the shape of parsed local data before caching or using it as an IPC
argument. In a recoverable lookup cache, preserve well-formed sibling entries
when one value is invalid. The [saved download regression](../frontend/src/lib/savedDownloads.test.ts)
checks that a valid path remains available while malformed entries are ignored.

Identify the commit point, serialization owner and restart/replay behavior.
A fallible range-reader turn must commit overlap counts together with its
comparison frontier after every required read succeeds. Retaining the prefix
while keeping partial counts makes its retry double-count known IDs and can
misclassify cold repair as warm. The
[range index regression](../crates/mesh-talk-core/src/eventlog/sync/range/index.rs)
injects a mid-leaf read failure, retries that same prefix and checks the public
repair classification, alongside remote cancellation and authority rollback.
Keep local ingress evidence separate from message authorship and arrival timing.
Capture it from the authenticated application peer at raw acceptance; transfer
it with the canonical transcript commit, never infer it from a catch-up flag or
copy another device's route during history import. Preserve an unknown first
alias instead of borrowing a later alias's known source. Frontend receipt times
cover only its observed subset; even a known logical-message ID need not be the
first retained alias. The native canonical history projection owns both known
and unknown ingress. The [reception reconciliation regressions](../frontend/src/store/reception.test.ts)
omit the first alias from the ledger and retain the later alias's timestamp,
unread state and identity while accepting the native source, including unknown. The
[history reload tests](../frontend/src/store/conversationHistory.test.ts) also seed
an existing message cache so presentation reconciliation cannot restore a
superseded source while preserving local arrival timing. The
[origin owner regressions](../crates/mesh-talk-core/src/node/reception_effects/origins.rs)
cover rollback, duplicate stability, canonical DM relocation, reopen, account
replacement and cascaded reclamation; real receive-loop assertions cover sender,
member and post-office paths.
Optional ingress projection must do no writes when there is no captured source.
Standalone plaintext reception must not acquire a raw-event repository dependency
through a child table's foreign keys. The [transcript installation regression](../crates/mesh-talk-core/src/node/transcript_repository/tests.rs)
omits that raw owner, requires an unknown source and proves its intended failure
injection is reached before checking rollback; an earlier SQL error cannot stand
in for that boundary.
Prepare expensive work separately, then compare expected revision and lifetime
under the owning commit guard. Preserve operation IDs, ordering, atomic replacement
and existing compatibility rules. Multi-store changes are not automatically one
transaction; define recovery or compensation for every partial commit boundary.
Use established error types and distinguish absent, unavailable and corrupt data.
The [desktop settings owner](../src-tauri/src/settings.rs) exercises first use,
truncated or unreadable files and repair in
`unreadable_account_settings_retire_login_and_preserve_recoverable_file`.
The same [JSON reader](../src-tauri/src/config_store.rs) protects favorites,
trust, and login transitions. A failed read must precede nickname publication,
credential application or marker replacement. A descriptive field may
suppress a no-op only if the consumers already agree. Require the verified
source before changing either credential or runtime state. Check
`own_profile_name_repair_reads_no_unchanged_bodies_and_verifies_changes`
and `signed_account_nickname_persists_emits_and_rejects_retired_owner`.
A repair timer cannot consume a racing commit notification. Let the
watch receiver mark the selected revision seen in its own change branch.
Exercise `profile_repair_leaves_a_racing_commit_for_full_verification`.
Optional notification display
can omit an unavailable alias. The `corrupt_favorites_survive_local_and_linked_edits_with_notification_fallback`
and `corrupt_login_markers_prevent_credential_and_sync_policy_application` tests
exercise these boundaries.
During a storage migration, an existing destination takes precedence on retry.
Finish attributable source cleanup even when publication succeeded before a
lost reply. The [message concealment tests](../frontend/src/store/messageConcealment.test.ts)
cover interrupted cleanup, owner retirement and a later removal at the destination.
Render new body types inside the same concealment branch as ordinary text.
The [bubble visibility regression](../frontend/src/features/chat/MessageBubble.visibility.test.ts)
checks that hiding removes the trigger and ends a temporary view even when
its contents are mounted in a dialog portal.

Retire successfully handled controls from derived receive work, including controls
encoded as ordinary Message events. Define recovery across effect and scheduling
commits before discarding the effect's authentication inputs. A terminal no-op
classification may retire only work that a matching durable, monotone state can
never require again; it must not grant authority or manufacture success. The
[receipt owner](../crates/mesh-talk-core/src/node/delivery_runtime.rs) and
`authenticated_receipt_retirement` regressions cover quiet replay, failed marker
persistence after delivery, restart without the original body, current ownership
and ordinary-message isolation. See the [state contract](network-design-reference.md#state-and-concurrency-contract).

Separate authoritative durability from disposable SQL query progress. The
[selection owner](../crates/mesh-talk-core/src/eventlog/repository/selection.rs)
uses the existing connection's encrypted temporary pager for derived ranks and
cursors; reopening rebuilds them from current MAIN records. Failed preparation
cannot become a receipt, custody or permission. Preserve MAIN transaction
and replay guarantees while measuring its actual writes independently of scratch
mutations. The `disposable_selection_prepare_export_and_drop_leave_main_storage_unchanged`
regression checks selected/exported results and MAIN write evidence together.

Distinguish filesystem publication durability from later database mutations.
The [history source publisher](../crates/mesh-talk-core/src/node/transcript_repository/publication.rs)
synchronizes the barrier file and, where supported, its renamed parent directory
before SQL marks a source published. Retrying a failed initial sync must finish that ordering without
replaying a committed import. Once published, every write still validates the exact
barrier, while SQL FULL transactions own row durability; unchanged directory entries
must not be synchronized for each row mutation. The publisher's
`initial_history_barrier_sync_failure_requires_retry_before_publication` regression
and the opaque checkpoint owner's
`changed_cache_sql_writes_do_not_republish_barrier` and
`failed_checkpoint_sql_write_preserves_previous_value_and_retries_after_reopen`
regressions retain initial-sync retry, barrier rejection and SQL rollback/reopen
evidence independently of the directory-sync budget.

Scope destructive invalidation to actual dependencies while retaining a global
fence for cross-conversation authority. The
[repository classification owner](../crates/mesh-talk-core/src/eventlog/repository/selection/metadata.rs)
subtracts only atomically classified, unreferenced Profile leaf compaction from
that global fence; each affected conversation still invalidates its own physical
epoch and exact history binding. Do not exempt raw appends, real parent retirement,
erasure or unknown/corrupt classification. The
[participant network regressions](../crates/mesh-talk-core/src/node/privacy_sync/network.rs)
check unchanged dependent file exports and retained manifest/proof/ancestor facts,
own-view rejection, classifier rollback/retry, corrupt or missing metadata, and
logical parent retirement before physical deletion.
For bounded maintenance, persist the cursor and its protected rows together
at the transaction boundary. Intermediate progress may stay local only
while the same transaction owns both the source snapshot and staged rows.
Fail the final cursor save, verify rollback and retry the same page as in
`profile_scan_checkpoints_once_per_bounded_run`.

An ordinary active participant view must exclude physical Profile compaction
before capturing its finite cut, including preparation turns that yield before
the response is sent. Reuse the existing count-only compaction lease; release it
when parking an idle custody/prepared plan and reacquire before checkout
validation. Keep SQL/cache guards outside lease destruction. Dormant history
uploads retain their separate binding/refresh owner and cannot pin reclamation.
The unchanged `accept_loop_compacts_received_profiles_without_desktop_runtime`
loopback regression covers the real serving path; the participant incremental
`active_views_defer_profile_compaction_and_idle_plans_release_it` control checks
active preparation, idle release, stale checkout and abandoned-view cleanup.
Privacy and destructive authority changes must still reject an active view.
For a synchronous range preparation step, let `range_prepare` validate
at entry. Avoid an identical check immediately before the call. Keep
separate checks after preparing a root, before sending a response and
after any yield between file fragments. Test both the check count on a
warm continuation and immediate rejection after a policy change.

For a candidate selected by scope, separate the captured source cutoff from
the live checkout decision. Avoid computing a fresh stamp on release when
checkout discards it. Keep the release validation and test that the next
checkout observes live authority even on a hit. Count actual read guards
separately from optional fingerprints. Change privacy while parked and
require rejection before any continuation is returned. See the participant range
regression `range_partial_preparation_survives_reconnection`.

When adjacent steps qualify the same source, combine them only if the
existing owner can finish both under one synchronous lease. A ready view
does not imply that it has an export plan for this request. Exercise an
absent plan, a repeated request from a fresh store and a policy change while
parked. Keep live checks at disclosure and after network waits. See
`ready_file_export_shares_only_the_final_checkout_stamp`. A file response can
finish after a new append or a sibling checkout. Skip the release fingerprint
only when checkout independently verifies the original cutoff. Check vacancy
and insert under the same cache lock. Test an intervening append, a late
return and revocation in
`returned_file_export_rechecks_appends_and_preserves_a_newer_checkout`.

For a capability reply that carries no history, let the role owner check
availability once. A disposable view can become stale between creation and
validation even when the capability remains available. Test first arrival
in that gap and expiry before the data request. See
`mailbox_probe_qualifies_once_and_first_delivery_needs_no_stable_view`.

Version the private hash domain when a persisted derived fingerprint changes
meaning, even if its serialized fields and wire layout remain identical. Changing
from a full destructive counter to a classified counter can otherwise let an old
completion proof regain validity after a real retirement reuses its numeric value.
The participant network
`participant_history_sync_stamp_never_aliases_legacy_full_counter_after_parent_retirement`
regression reconstructs the exact legacy serializer and exercises that collision
through actual compaction and parent retirement. Invalidate only the obsolete
completion qualification; preserve compatible receive cursors and pending work.

Keep routing revisions distinct from the inputs to live authorization.
Classify a refresh only after verifying the signed device pair and binding,
and publish its revision only after the owner commits. A role change and
its reversal must invalidate earlier views. The peer directory regression
`participant_network_proof_rehome_invalidates_without_source_mutation`
also checks that a live selection can survive a rename while the persisted
history stamp still observes the complete directory revision.
Test the same refresh after returning the selection to its owner and
after caching a scalar result. Revalidate the complete source before
advancing a paired directory revision. A stale observer cannot overwrite
a replacement or hide a concurrent append. Enable the real directory in
the fixture and assert that the full stamp changes. Exercise a signed
update both before the last owner returns a plan and after it is parked.
Keep the interrupted publication cursor and remote confirmations separate
from the complete local plan. Verify a cold receipt by checking replacement
and reloading the persisted result. Evict both owners before asserting a
cold selection rebuild. Check the first rotation as well as steady
state. When a publisher extends a selection, race a second append
between observation and resume. The earlier stamp must never qualify
the later cutoff. Exercise
`control_history_budget_keeps_a_parked_page_across_unrelated_route_refreshes`,
`ready_history_retention_rechecks_only_unrelated_device_refreshes`,
`history_publication_relay_eviction_reuses_the_exact_ready_selection`,
`history_publication_extension_rejects_a_stamp_from_a_racing_append`,
`incremental_mailbox_six_scope_rotation_stays_metadata_and_network_quiet`,
`participant_probe_metadata_rechecks_only_proven_unrelated_refreshes`,
`participant_probe_metadata_replaces_superseded_scoped_revisions` and
`returned_file_export_rechecks_appends_and_preserves_a_newer_checkout`.
Keep any narrower replay decision separate from the flag that credits
a profile or certifies a quiet round. Determine whether an explicit target
was requested before choosing a transport priority. An ordinary mailbox
can carry a confirmation without setting a priority target. Cover the warm
and cold paths and explicit HAVE in
`control_history_replay_keeps_confirmation_and_authority_checks_after_a_route_change`
and the parked-page test in the [performance guide](performance-requirements.md).

When maintenance invalidates a global cursor, check whether independently
verified facts would be downloaded and written again. Scope reuse to the exact
transaction owner and test a real deletion between two cleanups. The
`incremental_receive_exact_consent_mapping_survives_reopen` and
`incremental_receive_processed_profile_transport_mapping_survives_fresh_operation_and_reopen`
tests check relay body reads and forced recovery across that boundary.

After a completion owner reclaims temporary bytes, replay the original input
through the transport boundary. Verify that completed output stays available
without resurrecting the transient input. Then remove the output in the fixture
and check recovery after rewind. See
`incremental_receive_completed_media_replay_keeps_repair_epoch_and_restores_missing_bytes`.

Keep presentation availability separate from transport availability. A local
managed copy can satisfy UI progress/export after signed ciphertext is reclaimed,
while network custody still requires retained signed chunks and the original final
header. The group-file regression
`managed_plaintext_without_retained_ciphertext_cannot_authorize_group_custody`
checks valid local export, zero relay attempts and no false custody after raw
retirement, then restores the original signed chunks through the owning queue.
Apply the same separation to the receiving queue. A restored media file can
be exportable before the recipient has verified the original chunks. Exercise
an unavailable source and unrelated wakes before the signed pull, completion
and removal of that download after rediscovery. Count source admissions,
check that a skipped turn preserves the pending revision and restore a live
endpoint during the wait. See
`cached_group_media_without_completion_recovers_signed_chunks_and_retires_work`.

Separate a queue wake from the scope of a change. A single attachment
decision must invalidate outstanding publication checks and schedule its
own file atomically. Keep the policy scan position only if it covered the
previous generation. Check rollback, unrelated history and an intervening
preference change in `one_attachment_decision_does_not_rediscover_other_offers`.

Scope a negative availability result to the exact source and requested
window. Validate the reply and finish any required fallback before pacing
the next attempt. An unavailable extension, unclaimed lane, timeout or
cancelled pull cannot establish absence. Exercise continuous unrelated
wakes through the full idle interval. A shorter shared send cap can
multiply empty attempts while a different transfer is active. The receiver may lengthen a
local wait only after another confirmed empty round. Check that this does
not penalize the peer or move the deadline on a skip in
`empty_file_source_skips_do_not_slide_the_deadline_or_block_new_work`.
Check that explicit demand bypasses
a wait for that file, a decision on a different file preserves the wait,
and a restored source completes the pending transfer in
`empty_signed_window_paces_only_the_unchanged_background_source`.
When a transfer has an independent fallback, count attempts on both paths.
A fallback can stay eligible while a previously empty direct source waits.
Check explicit retry and withdrawal of consent in
`empty_signed_window_paces_large_source_without_parking_short_custody`.
Keep live eligibility checks on the skipped path and defer transfer-only
work such as checking free space until a path can run. Count manifest reads
in `download_admission_selects_the_source_once_and_rechecks_after_dial`.

When a metadata page already carries the keys needed to match peers,
measure total read guards as well as page counts. One page can still hide
one extra lookup per candidate. Match against the current roster in the
same pass, fail on a missing page and repeat selection after withdrawal.
See `attachment_recovery_scans_file_scopes_once_for_multiple_peers`.

Give finite buffer dispatch an explicit settled state. A remote buffer's
capacity eviction or replacement must not silently become perpetual receiver
demand for all retained source history. The
[group-file owner](../crates/mesh-talk-core/src/node/group_file_delivery.rs)
records actual accepted dispatch against the retained offer, full recipient and
exact receiver action; the file-book foreign key removes scheduling metadata with
that offer. A committed new request survives an older upload's completion, and a
failed settlement commit retains retry. The real mailbox publisher regression
covers actual HAVE, failed persistence, relay replacement, a new signed request,
duplicate requests, the completion race and independent incoming traversal.
Qualify receiver actions per file: an unrelated account policy generation must
not manufacture new demand, while current policy still fences publication.
The same distinction applies to send-only historical publication: remote buffer
retirement cannot rewind an unchanged source dispatch. The
[mailbox owner](../crates/mesh-talk-core/src/node/opaque_relay/incremental.rs)
preserves duplex receive reset and repair, while explicit targets require fresh
durable HAVE and current selected export before a missing target is republished.
The real replacement-store regression covers a cold dispatch owner, selective
target recovery, transport failure and retry, and changed local source input.
Keep genuine file requests distinct from archival publication: the file owner
must redispatch every signed chunk, under a separately qualified send-only key.
Temporary ready confirmation views retain their admission lease through
cancellation cleanup; partial preparation keeps its existing protection. The
four-scope cancellation regression requires real unrelated admission before the
ordinary unfinished-work timeout, without increasing the view budget.

Keep UI observations distinct from durable progress: phase/check timestamps
must not rewrite a reception ledger. An unchanged committed cursor can reuse its
successful commit only while the exact owner has no dirty durable state; failed
saves must retain that dirtiness and block ACK. The
[reception owner](../frontend/src/store/chat.ts) and its chat regressions cover
observation-only wakes, epoch changes, batch progress and quota-failure retry.

An unchanged deferred revision must retain its failure history across worker
admission, with capped retry spacing and a real dependency wake. Identical
observations must not reset cooldowns; a newer committed revision or dependency
change during active work must survive its older completion. Bound retry metadata
to pending/active work and exclude active deadlines from timer selection. The
[account fanout owner](../crates/mesh-talk-core/src/node/account_sync/fanout.rs)
checks capped spacing, revision replacement, wake races, overflow cleanup and
success deduplication; the real source-invalidation fanout regressions retain
original event/sequence authority through repeated failure and recovery.

When retries share a rolling allowance, record which attempts actually
stopped for lack of capacity. Check the current release before scheduling
the next timer and before starting work. An older deadline can expire
while a sibling consumes the next window. Preserve unrelated direct work
and explicit wakes. Check the reason before fetching metadata, even
when the per-recipient cache is full. Exercise
`account_fanout_parked_groups_follow_the_shared_history_deadline`,
`account_fanout_direct_retry_survives_a_second_history_refusal` and
`control_retry_targets_recheck_history_before_preparing_parked_groups`.

A validated durable fallback must warm the existing bounded runtime owner even
when no subsequent mutation occurs; otherwise fresh adapters can repeatedly
verify unchanged evidence. Normalize runtime binding only after rejecting retired
session-only evidence, and preserve cold repair reset and actual lease ownership.
A busy adapter does not exclude maintenance: compare its captured receipt under
the same owner guard used to publish warming, so a concurrent repair rewind
cannot be restored by stale initialization. Equality of two empty values does not
prove no invalidation occurred: capture and recheck the owner's reset epoch too.
Optional work evidence must record under the same invalidation order and decline
when its actual lease or captured generation was retired.
The [mailbox checkpoint regressions](../crates/mesh-talk-core/src/node/opaque_relay/incremental/checkpoints.rs)
cover fresh adapters without signature reopens, SQL commits or directory syncs,
retired-runtime rejection and repair progress under its live owner.

Classify retained custody, durable semantic processing and session-only handling
separately. A successful immutable identity import or qualified monotonic control
fact can preserve receive progress without retaining its raw event. Keep account
and repair fences and legacy exchange progress. When reusing a cursor across
a restart, reclassify every volatile exception under current authority or
rescan from the beginning. Never warm a failed read as an empty checkpoint.
Test a rotation wider than the active owner limit. Count actual lookup
executions, exercise a full queue and failed admission, and verify that
the first arrival still reaches the receiver after displacement. See
`rotating_receive_cursors_avoid_reopening_idle_checkpoints` and
`receive_cursor_handoff_is_bounded_and_excludes_unfinished_work`.
Exercise interruption before the first save and recovery after the storage
barrier returns in `validated_cold_receipt_warms_existing_owner_without_writes`.
Before persisting an empty result, test which useful entry it can evict.
A generation counter can survive retirement even after the final event
is gone. Distinguish a first empty probe from a reset or an empty page
after real progress. Fill the budget, probe twice, deliver and reopen in
`incremental_receive_vacant_mailbox_preserves_durable_progress` and
`incremental_receive_retired_mailbox_preserves_durable_progress`.
Only fresh proof can release a deferred retry. Keep the same recipient
scope from admission through replay. Test two signers with different
decisions for one manifest so a unique-row assumption cannot silently
discard valid progress. Semantic evidence must never
enter HAVE or custody. The
[incremental receive regressions](../crates/mesh-talk-core/src/node/opaque_relay/incremental_receive_tests.rs)
retain the actual checkpoint through reopen instead of deleting it before testing.

When a batch stops before an individual operation, distinguish an examined
miss from a budget boundary or read error. A competing writer may fill a
miss between the probe and the claim. Transfer the exact claim while the
probe is still current or repeat the lookup. Exercise contention and expiry
before retry in `incremental_receive_reuses_probed_miss_only_under_exact_body_claim`.

Bound total work at the owner that can start the next batch. A connection
window alone cannot bound replay across members or retries. Reserve an
entire request window before sending, then revalidate authority on replies.
On interruption, preserve only acknowledged ranks with the same owner,
selection, order and relay evidence. Exercise a selection gap, cancellation,
resume and a subsequent append in
`sparse_history_publication_reuses_only_acknowledged_selections`. Test
admission across consecutive windows with `control_history_budget_`.
Stagger selection and probe expiry. When reconnecting discards an unfinished
page, test the cost of selecting its suffix again. Preserve active grants,
zero-row confirmations and the refused attempt's original deadline.

Test a stale durable completion alongside newer unfinished work. Disconnect
twice on the replacement, once with the owner hot and once across eviction.
Validate the cursor against its own source before resuming, and keep the
old proof out of the new result. Exercise
`stale_file_completion_does_not_rewind_replacement_progress`.

When several targets share one receipt, cycle back through them after
evicting the in-memory owner. A last-target retry alone cannot detect
replacement of earlier evidence. Advance an unrelated local epoch, then
cancel before remote validation. Count both retained predecessors and
fresh target requests on reconnect in
`file_dispatch_sends_only_the_requested_manifest_identity`.

When one item uses a shared history, keep the requested item separate from
previously acknowledged neighbors. Re-evaluate selection on an authority
change. Interrupt after one neighbor, complete on a new stream and evict
the hot view. Check that a fresh selection retains acknowledgements from
both streams. On a replacement store verify both ends of the causal cut.
Earlier dependencies must arrive and later rows must see no probes or uploads.
Switch targets without changing the source and repeat after cache eviction in
`file_dispatch_sends_only_the_requested_manifest_identity`. Publish a scope
revision only after the owning transaction reports an actual insertion.
Cover failure, success and duplicate replay in
`sent_scope_repair_failure_installs_no_permission_and_retry_recovers`.

For a scoped metadata page with a lookahead, check the final row before
accepting the terminal cursor. Avoid an extra empty read when the same
owner still holds the scope. Exercise empty, full, continued and expired
tails in `file_deadlines_check_the_last_header_without_an_empty_tail_read`.
For an ordered, permission-filtered page, stop at the first eligible
successor. Resume after the last returned ID and apply current permission
again, including to any previously skipped IDs after the cursor. Failure
during lookahead cannot establish completion. Exercise
`group_page_checks_only_to_the_first_eligible_successor_and_rechecks_on_resume`.

A bounded queue may share a global discovery result within one retry pass.
Keep independent per-item authorization and observation of later commits.
Exercise an empty tail across multiple items, a full page followed by more
work and a cursor rewind in `receive_discovery_rechecks_new_commits_rewinds_and_full_pages`
and `receive_discovery_empty_tail_is_shared_by_eight_conversations`.

Keep retry scheduling distinct from durable progress. A bounded volatile order
may replace repeated ticket writes, but must reconcile current pending rows,
retain oversized attempts and publish only after the database operation succeeds.
The [file receive queue](../crates/mesh-talk-core/src/node/filebook/receiving.rs)
uses a shared bounded runtime owner with indexed durable fallback. Its inline
file-book regressions cover blocked cross-conversation fairness without commits,
capacity shrink, failed cleanup, stale owners and oversized/reopen recovery.

Profile receive uses immutable durable admission tickets with independent bounded
runtime cursors for scoped callbacks and global recovery. A blocked nonempty
queue must rotate fairly with zero SQL changes, write commits or dirty MAIN pages;
reopening can repeat checks but cannot lose pending/processed facts. The owning
`blocked_profile_retry_rotation_is_read_only_and_reopen_preserves_pending`
regression checks those costs rather than only the empty-queue case.

A cleanup cursor is not a deletion receipt. Checkpoint one bounded page rather
than every protected-file read; retain fresh references, exact revisions and
durability for each real deletion. On failure/reopen, recheck the bounded page
without skipping unresolved entries. The
[media owner](../crates/mesh-talk-core/src/node/media_store.rs) tests a full
protected page's commit count and safe replay through a fresh profile owner.

A profile-wide physical write stamp is a conservative invalidator, not a semantic
revision: disposable query preparation can otherwise invalidate its own work
hints. Exclude derived writes only inside the connection owner's guarded table
boundary. Observe prior ordinary writes before the same-lock derived interval;
permit TEMP scratch but reject business-table writes through direct SQL, cached
statements or triggers, and restore default authority on success, failure and unwinding. Schema and
source/authority indexes keep conservative invalidation. The database work-clock
regressions and the real incremental-mailbox consent exchange cover independent
selection preparation/retirement, transport checkpoint advancement, actual
authority invalidation and rollback. Optional transport hints have their own
closed table set; they cannot acquire selection or business-write authority.

A source write may preserve a narrower scheduling decision only if the
writer proves which operation ran and observes its complete write set.
Keep source notifications and full invalidation for all other comparisons.
Observe earlier writes under the same guard. On an unexpected trigger or
schema change, let the business operation run and invalidate the decision.
Exercise this distinction with
`profile_publication_preserves_only_settled_offers_under_exact_writes` and
`incremental_mailbox_revalidates_only_the_selected_consent_offer`.

Selected reaction queries follow the same rule with a separate six-table
allowlist. Check account ownership inside both the read and write guards and
repeat lookup after moving from a read miss to a write. Exercise the warmed
cursor, a real removal and trigger rejection with
`reaction_query_writes_stay_local_and_real_appends_wake_receivers` and
`reaction_query_guard_rejects_cached_and_indirect_source_writes`.

A directed lookup must select its target before hydrating every cached peer or
consulting unrelated group authority. Preserve live-roster precedence and the
existing cached-route order; recheck the selected target's policy and keep dial
admission independent. Drop the roster guard before entering the cached-policy
fallback. The [routing owner](../crates/mesh-talk-core/src/node/privacy_routing.rs)
regressions hold unrelated owners to check lookup isolation, then verify target
revocation, cached ordering and missing results.
Progress in one mailbox must not invalidate every settled consent offer merely
because both happen to share the same encrypted database.
Queue references until the next wire turn can actually use a decision.
Inject a failure on the second offer, admit the first, then change policy
before retrying the second. In
`incremental_mailbox_revalidates_only_the_selected_consent_offer`, count
admissions, verify actual custody and separately check revocation after
selection. Capacity tests must include mixed priorities and a pending sweep
one item larger than its eligible victim set.
A full cached page proves only its own range. Test an overlapping cursor
and one at the last returned row before reusing a cached prefix. The
[file book regression](../crates/mesh-talk-core/src/node/filebook/indexed.rs)
also checks invalidation after removal. Only a short page read from the
beginning proves completeness. Exercise a short suffix followed by a wrap
in `consent_discovery_never_treats_a_short_suffix_as_complete`. Check the
live durable position before collapsing a stationary scan into one guard.
Share a cursor guard with a bounded page read only for the same profile,
owner incarnation and connection outside a transaction. Recheck the
position after releasing that guard before advancing the cursor.

Treat derived-index cache retirement as a storage mutation when its destructor
marks/deletes SQL rows. Fully version-qualified plans must not expire only because
no request used them recently; enforce capacity and owner/authority invalidation
instead. The encrypted paged-request idle-gap regression measures actual changes
and commits, including across new connections. Cache an absence only after a
complete current selection proves it; errors, unavailable payloads and unknown
versions must remain retryable. Six-mailbox confirmation rotation checks zero warm
SQL work and recovery when the previously absent event arrives.

Preserve accepted intent when presentation fails. Report what actually committed;
do not relabel a committed change as rejected because later best-effort work
failed. Avoid empty catches, blanket defaults or unconditional retries that hide
the distinction. Follow the owning feature guide for rollback and durability.

When bounded discovery and compaction share a source, discovery may not have
visited an item before its raw bytes are removed. Record the exact authorized
retirement fact with deletion in the same transaction; a volatile cache or a
later scan cannot supply that evidence. Keep source-account attribution separate
from the current account and from presentation or custody. The rollback, adoption
and undiscovered-profile regressions in the
[profile receive owner](../crates/mesh-talk-core/src/storage/profile/profile_receive.rs)
exercise this boundary.

**Evidence:** fail before and after the commit point, interleave a second writer,
retry with the same identity, and restart using retained data. Verify acknowledged
state survives, stale cleanup cannot delete a newer write, and partial outcomes
are reported honestly. See [development conventions](development/conventions.md)
and the feature-specific owners in [module ownership](architecture/module-boundaries.md).

For policies that depend on whether something has **ever** happened, current
cardinality is insufficient. Clearing or pruning history must not convert a
previously established conversation into a never-used contact. The transcript
conversation index owns the sticky historical fact; automatic contact expiry in
`src-tauri/src/contact_policy/expiry.rs` uses its existence rather than message
counts or decrypted previews. `ever_history_metadata_survives_clear_for_sent_received_and_files`
qualifies the sent, received and file-card boundaries. When reusing a batch
statement, bind unused positions to NULL and probe the live index each time
for expiry. A phone directory must check previously absent keys against
the same open database's committed source under a read guard before
publishing results. Use both the writer epoch and MAIN version. Schema
changes may affect no row counts. A shared check requires a side-effect-free
pass, one source and expiry, and a bounded fallback on invalidation. Count
guards even when no statement ran, as in
`signed_contacts_verify_warm_offline_misses_once_per_page`.
For a bounded negative index, prove that the query ended before its
limit. A saturated result can hide a matching row beyond the last key.
Requalifying negative answers after a write needs the complete keys for
the predicate. Equal counts or matching prefixes can conceal a replacement.
Exercise unrelated writes during a large signed directory selection in
`phone_history_sparse_page_survives_unrelated_writes_without_replaying_batches`.
Test collisions, a cleared key beyond the cap and a commit immediately
after the batch that built the index. The transcript repository owns
`phone_history_rejects_same_prefix_replacement_during_page`,
`phone_history_full_index_sample_never_hides_the_tail` and
`phone_history_final_sample_is_checked_even_without_a_following_batch`.
Never infer permission from a miss or reuse it for expiry.
`phone_history_rechecks_misses_after_commit_and_schema_failure` checks
statement execution, the first write, missing metadata and recovery.
`ever_history_batches_reuse_plans_without_reusing_keys_or_answers` alternates
full and partial batches and checks that a prior miss changes after a write. Completed expiry remains
settled across wall-clock rollback and restart; `expiry_remains_consumed_after_clock_rollback_and_restart`
qualifies its durable marker independently of the original deadline. A failed index or clock
read must preserve presentation rather than authorizing expiry.
For desktop eligibility, apply current positive call evidence before
expanding transcript keys. Exercise removal and caller attribution in
`account_ever_history_attributes_recovery_origins_in_bounded_metadata_batches`.
Verify wide desktop lookup against a cleared conversation among many
unrelated device pairs. A complete prefix set can exclude absent keys
only within that read. Check a colliding prefix, a new commit and a
saturated sample in `ever_history_roster_sample_rejects_stale_exclusions`.
When paging an authenticated device directory, deduplicate only the keys
for account history. Preserve per-device alternatives until a live proof
passes. Filter both device sources with the signed cursor before deriving
keys or emitting rows. Resolve only the guaranteed page prefix early and
reuse the results within the same request. Cover a missing primary proof,
a valid alternate and call history in `signed_contacts_keep_verified_history_without_routes_and_respect_host_policy`.

## R09: Bound input and resource use

**Failure pattern:** peer/UI-controlled data expands into unbounded allocation,
recursive traversal, decode work, fanout or task creation; a file path crosses its
allowed namespace; a convenient new IPC endpoint bypasses the existing admission
or authorization owner.

When a native lookup fills a caller-owned record and buffer, check the
return status and record identity before using any output. Derive strings
from bounded slices of the live buffer. Test an error with a non-null result,
a different record, out-of-range offsets and an unterminated value.

Check a bounded reader's overflow sentinel before discarding ineligible rows.
Filtering a truncated prefix cannot establish that the full result is valid.
The [marketplace tests](../src-tauri/src/marketplace.rs) cover a discarded DNS
answer at the limit and an extra answer beyond it.

Count packed progress only within the active object's declared layout.
The attachment reader must ignore padding and trailing bytes, treat missing
bytes as gaps and reserve terminal progress for verified publication. Exercise
a partial last byte and a full unpublished checkpoint in
`raw_progress_ignores_padding_and_waits_for_publication`.

When a paged reader consults a second index, count the secondary lookups
across a full page and a short tail. The attachment selector checks 257
missing manifests in nine media index reads. Keep filesystem checks outside
the database guard and exercise stale and ambiguous locators in
`indexed_media_presence_checks_files_and_falls_back_for_ambiguous_names`.
Separate completed migration from integrity repair. An independent change
in a projection may fill a missing mapping. After a complete scan proves
every source row has a superseding head, keep the repair deadline and stop
restarting migration for that projection. Never use migration coverage as
live delivery evidence. Exercise later history arrival and changed journal
inputs in `migrated_custody_ignores_projection_churn_but_repairs_and_follows_missing_history`.
When the live writer also updates a compatibility journal, invalidate
migration only for changes that still need conversion. Require the primary
write to finish first. Inject failures on both sides of publication and
retry the same key. Check an older uncovered change and the repair clock with
`published_custody_updates_refresh_live_readers_without_restarting_migration`.
During private replay, derive projections from the verified body before
dropping it and defer whole-set digests until the last row. Verify that a
missing history floor still stops startup and a live read sees subsequent
damage. See `personal_reopen_reads_once_and_preserves_the_archive_cut` and
`indexed_document_open_batches_locators_and_rechecks_live_bytes`.

When a decision needs both valid rows and evidence that none were unreadable,
derive both from one guarded traversal before filtering. Count durable body
reads independently of cache hits and decode counts, as in
`group_control_repeated_access_reuses_intrinsic_validation`.
If publication needs that same local head again after releasing the document
lock, compare its full signed metadata against the newly selected row before
reusing it. Reattach the current private receipt and check live bindings.
`access_publication_reads_local_control_once_per_turn_and_rechecks_repair`
counts actual reads and exercises missing, corrupt and restored bytes on
successive turns.

For filtered ordered scans, distinguish examined rows from acknowledged work.
Test an excluded first row, eviction, append and later eligibility of the gap.
The publication owner must avoid repeating acknowledged rows without losing
the newly eligible row, as in
`sparse_history_publication_reuses_only_acknowledged_selections`.

For repeated ordered scans, test a second and third sweep at capacity,
capacity plus one and a larger working set. An entry bound alone can hide
a complete miss cycle. For direct mapping, include distinct IDs that
share a slot, verify full identity after growth and compare against an
independent result, as in
`sql_range_reuses_singletons_past_the_first_byte_and_releases_scratch`.
Check useful reuse alongside invalidation and expiry,
as in `quiet_consent_repeated_scans_keep_confirmations_without_extending_expiry`
in the incremental mailbox control owner. For batched SQL, count both
preflight calls and distinct keys when alternating owners exceed capacity
by one page, as in `retained_hint_rotation_keeps_alternating_mailboxes_warm` in
the opaque receive cache. Cross the limit in the middle of a mixed page
and immediately replay it. A replacement must account for earlier hits
evicted by the same admission. See
`retained_hint_rotation_keeps_the_just_confirmed_mixed_page_warm`.
For paged lookups, spreading individual cold
keys across many otherwise warm pages can still require a lookup on every
page. Count affected pages as well as keys and keep a page of new admissions
usable across replacement counter wrap. See
`history_wrapper_replay_avoids_cyclic_page_misses_after_overflow`.
Count distinct new keys when admitting a mixed page. Reread that page
immediately and check reuse of unrelated keys that still fit, as in
`session_progress_keeps_mixed_page_and_does_not_charge_duplicates`.

When a page filters an ordered index, bound the candidate range before
limiting the result. Reuse that range for local maintenance and listing.
Discard excluded rows before copying metadata. Count visits for empty
domains beside a full unrelated domain. Compare cursor results with an independent full filter, including
domains split across key variants, as in
`recovery_ranges_preserve_cursors_gaps_and_incomplete_digests`.

When reusing a paginated observation, require one valid domain revision
from the first through the terminal page. A resumed suffix alone cannot
establish coverage. When a first page carries a domain digest, check how
many items cross the boundary on a hit. On a miss, apply the probe item
and resume from its cursor. Test mixed revisions, incomplete markers, failed pages
and consent changes as in the
[linked receipt tests](../frontend/src/lib/linkedDevices/readReceipts.test.ts).
Track local publication separately. Test an unchanged ledger, a replaced
snapshot with a missed notification and a failed write against the same
snapshot. When one import spans independent stores, inject failure in the
second store after the first commits. The [contact tests](../frontend/src/lib/linkedDevices/contacts.test.ts)
verify that retrying the import cannot echo the successful batch as a local edit.

Validate at the owning trust boundary before allocation and side effects, using
existing frame, file, count, depth and byte limits. Preserve exact account/device
bindings and path/consent checks. Display metadata and frontend validation are
not authorization. Bound queues and retained retry state as well as active work;
do not remove backpressure to make a benchmark look faster.

An in-flight operation limit and an outbound transport queue are separate
bounds. Where the transport exposes queued bytes, check the next encoded frame
before enqueueing it, including notifications and heartbeats. Retire a saturated
connection and let the existing reconnect path reconcile committed work. The
[Node office custody suite](../services/public-post-office/custody.test.mjs)
checks the queue boundary and continued operation of a healthy connection.
When a native notification can preserve access, validate its identifier,
payload size and complete typed value before accepting it. The
[Windows display fixture](../src-tauri/windows/LinkedInputTests.c) sends
an unknown state with the same low byte as the allowed state, a short
payload and a different setting identifier through the observer window.

Enforce a cache budget when a result is published or its active exemption ends.
The [history cache regressions](../frontend/src/store/conversationHistory.test.ts)
exercise a delayed page and the last active page becoming inactive.

When distributing temporary media keys, check which recorded envelopes
become readable if a long-term device key leaks later. Expiry limits delivery
and cannot erase a retained ciphertext. The shared-route audio owner wraps
keys before signaling. Exercise wrong-recipient, changed-scope and retirement
cases in [distribution](../frontend/src/store/groupVoice/distribution.test.ts) and [fanout](../frontend/src/store/groupVoice/fanout.test.ts).

Presentation classifiers shared with history/IPC consumers must tolerate absent
legacy fields before calling string methods. A frontend static type does not
validate older or partial projections. Keep unknown input as the existing
nonmatching/fallback result, rather than throwing during unread reconstruction.
The code-block classifier owns this check in
[`codeBlock.ts`](../frontend/src/lib/codeBlock.ts); its absent-text regression and
`chat.test.ts`'s persisted-identity lock/unlock scenario protect the boundary.

Apply cheap exact-ID rejection before per-row export queries without skipping
current view, owner, budget or cursor checks. Reuse compiled fixed SQL through the
existing bounded statement cache; always execute it against current parameters
and rows. The [repository regressions](../crates/mesh-talk-core/src/eventlog/repository/tests.rs)
`peer_known_export_ids_skip_sql_membership_and_preserve_unknown_authority` and
`hot_scalar_revision_statements_reuse_compilation_and_keep_values_fresh` count
actual SQLite preparation work while preserving unknown-item authorization,
fresh revisions and corruption failures. A cached statement can still recompile
when SQLite STAT4 considers a changed indexed parameter during planning. At fixed
identity/cursor lookups, typed parameter expressions must preserve the owning
BLOB/INTEGER comparisons and indexed query plan while avoiding that repeated
work. Validate actual reprepare counts and `EXPLAIN QUERY PLAN`, alongside the
existing revision, corruption and federation mismatch controls; retaining a VM
alone does not prove compilation reuse. For ordered pages, include a late
hit and an absent key before planner statistics exist. An account-wide
index walk can report zero full scans even with a one-row limit. Bound
VM steps and sorts as in
`offer_pages_seek_past_unrelated_files_without_recompiling`.
Test global and scoped lookups independently. A unique scoped plan can
remain stable while the ordered alias search recompiles on every bind.
Alternate keys and misses on the actual cached statements and delete the
first alias in `received_lookup_alias_and_conflicts_remain_exact`.
Also vary the bound limit and cursor independently. A cached range query
may recompile on a budget change even before planner statistics exist.
Exercise both a hit and an empty continuation as in
`file_selector_is_scoped_metadata_and_deleted_ordinals_cascade`.
After collecting statistics on a single dominant scope, bound the VM
steps of a miss again. A rowid range walk can still report zero full scans
as in `metadata_page_misses_seek_past_concentrated_history`.
When the caller already knows the event
scope, check exact membership through the existing covering index while retaining
the surrounding custody and expiry checks. The indexed plan and warmed statement
regressions cover session-scoped and ordinary post-office reads.
Count statement executions inside a shared guard. Each completed autocommit
statement can end a WAL read even when the connection mutex stays locked.
Include schema validation and fallback receipt reads in warm measurements.
Within an open profile, recheck the schema version under the same guard as
the lookup. Exercise a missing companion table and retry after repair.
For selectors with different control sets, share only the raw observations
and recheck the committed source at each use. Replay the actual order of
keys across consecutive passes. Repeated reads of one key can hide complete
eviction on the next pass. Measure a full page, one extra key and a write
between passes. When sharing a connection guard, prove owner identity
beforehand and exercise distinct owners without nesting their locks. Use
`warm_group_views_check_each_source_once_and_refuse_stale_publication`,
`group_selection_reuses_one_publication_page_without_hiding_source_changes`
and `published_generation_observes_committed_source_and_retirement`.
When a consumer advances only through a consecutive prefix, stop dependent
lookups at its first gap. A sequence of one-item advances can reread every
suffix of an eagerly loaded page. Count executions across the entire sequence
as in `retained_prefix_stops_mapping_reads_at_first_missing_event`.
When a recovery scan reuses that proof, stop before an explicit dependency.
Preserve the pending owner and recheck its lease and scope before saving
each uninterrupted run. Exercise a stale mapping, restart and a late
parent in `incremental_receive_repair_skips_retained_prefix_and_keeps_pending_child_across_restart`.
Test paired cache misses separately from a hit on just one side. Reuse
only facts actually read under the current authority, never a frozen
cursor's earlier metadata. A read path that installs a write authorizer
can expire unrelated statements even with zero changed rows. Test a
retained statement's reprepare count with a positive control, as in
`empty_selection_cleanup_preserves_cached_read_plans`.
When a length prefilter overlaps common content, exercise short ordinary
rows, mixed markers and tight budgets. Count both guards and separate
row lookups on cold and warm runs. A marker mismatch cannot supply
permission or prove a different marker absent. Exercise
`participant_network_future_run_obeys_bytes_rows_and_membership_boundary`.
Share immutable membership facts only within one bounded selection step.
Check parent acceptance in order even if a child's fact is already available.
Test a rejected parent and a changed source with
`participant_network_modern_page_keeps_parent_and_authority_fences`.
When grouping indexed lookups, bind the input position and validate each
slot independently. Equal total counts can hide an extra edge in one slot
and a missing edge in another. Exercise both defects and the switch between
scalar and grouped execution in `selection_lookup_plans_reuse_indexed_statements`.
A cache hit removed before batching can leave a gap in an otherwise
ordered request. Compare cold pager misses with exact lookups after
omitting an interior key and interleaving another writer. Matching
endpoints never certify interior rows. Exercise misleading endpoints,
duplicates, absent keys and failed reads before caching any part of the
batch in `split_wrapper_pages_recheck_each_prediction_before_publication`.
Adjacent checks may coincide only when no effect or suspension intervenes.
Exercise withdrawal both during a reply and across a yield before reusing
an admission check, as in the private file history continuation tests.
When an operation requires an upload, abort on the first failed permission
read. Treating the stage as empty lets a later successful check certify
skipped work. Refuse once during selection and once before sending, then
retry with a fresh transfer in
`file_dispatch_sends_only_the_requested_manifest_identity`.
When a hint covers several parts, compare the actual request sequence
on each partial hit across all intents. Repair the missing part in the
current exchange after revalidating both reconstructed IDs. Restarting
the pair on fallback would repeat already answered probes. Distinguish
preflight queries from confirmations of
new writes, as in `file_dispatch_segment_probes_recheck_each_reply_before_progress`.
For a fixed set of latest ranks, keep one bounded seek per kind in the same
statement. Check missing kinds, independent replica activity and VM steps
with skewed data as in `channel_rank_queries_bound_execution_and_keep_replica_separate`.
For a card or event lookup that joins account-scoped tables, an indexed
account prefix can still visit every unrelated dispatch. Measure virtual
machine steps for misses and changed demands against a populated account.
Seek the file or event before matching recipient rows and recheck the binding
inside the write transaction. See the file book `group_custody_dispatch_` tests.

A retry for one failed member should not reopen all successful routes.
Apply the scheduler's bounds to every background caller, including replay
of a persisted request with a target ID. Only a live request can grant
interactive priority. Exercise shared budget exhaustion before the first
item, during an item and between items. Record the end of a finite
traversal as well as its next position. Rotation alone can revisit completed
work forever if each window holds fewer items than the list. Check repeated
refusals, a concurrent failure and a new revision on the owning queue. See
`account_recovery_budget_resumes_a_finite_relay_suffix`
and `control_history_budget_limits_account_recovery_even_with_a_confirmation_target`.
Test sustained load across independent groups as well as repeated
attempts on one group. In
`control_history_budget_spaces_middle_pages_across_rotating_held_groups`,
count grants over a fixed interval and check fresh work on the same
worker, the other worker, a competing retry and an acknowledged repair.
Check priority work independently of ordinary cursor progress. Reconnecting
can keep spending a shared allowance on the same priority item while the
cursor advances. Count actual requests across a change of target and require
fresh final confirmation in
`account_budget_resumes_without_repeating_the_same_priority_probe`.
The group control owner keeps bounded, expiring scheduling progress by
device and by transport path. Validate the original target set, clear
progress on fresh inputs and retain the normal repair path. Verify with
`control_retry_targets_` that a healthy socket stays idle across another
member's failure and becomes eligible again on invalidation. Exercise
overflow and a failure backoff as long as the hint lifetime. Keep rotation
independent of completion so that every unfinished group and member gets
a first position even when the entire budget fits just one turn.

Before testing a withdrawal during export, require an exportable source.
In `group_attachments_in_both_modes_complete_without_a_post_office` keep
the outer deadline, count progress after each pull and report stalled
chunks separately from an export that ended before the callback.

For ordered exact lookups, test a missing key and a continuation with cold
and skewed statistics. A namespace-only range can scan every unrelated name
without incrementing SQLite's full-scan counter. Bound VM steps and sorts as
in `exact_file_page_seeks_past_unrelated_names_without_statistics`. For commit
cursors, interleave a sparse conversation with a busy one. Test a cutoff
inside the gap, the next matching record and an exhausted tail, as in
`sparse_order_seeks_skip_unrelated_commits_before_and_after_analyze`.
For filtered catalogs, fill the same account and grant with private rows.
Measure the negative permission and hold lookups as well as the final page.
The forum regression `private_saves_do_not_expand_empty_relay_seeks`
checks the actual startup, offer and target statements with cold and
analyzed statistics.

An idempotent update can still allocate an entire collection before returning
unchanged. Perform borrowed no-op, identity and capacity checks before copying;
prepare one bounded exact-identity lookup per synchronous decision. The
[route cache](../crates/mesh-talk-core/src/node/privacy_routes.rs) counts actual
record clones, and [discovery snapshot controls](../crates/mesh-talk-core/src/node/privacy_runtime_tests.rs)
preserve full device/account matching, current invisible policy and real storage
failure/recovery. No-op optimization cannot skip a changed binding or publish
an uncommitted mutation.

Select device candidates before consulting group authority. A live or persisted
snapshot winner excludes its cached fallback. Multiple IPs share one decision
within that lookup. Recheck after eviction or policy changes. Exercise
`invisible_cached_group_routes_do_not_hydrate_stamp_inputs` with a live winner
and a cached fallback, and keep alternate addresses available to the dialer.
When the consumer already checks every candidate for membership, include
fallback devices in the same pass. Preserve the distinction between an
optional hint and a required decision on a partial read. Exercise both
origins with `account_maintenance_resolves_live_and_cached_members_in_one_pass`.

When a page stops on an optional candidate, publish only examined slots.
A deferred sibling must remain unknown through cache rotation. If the
candidate fails validation, look up the sibling under its own key. Exercise
`semantic_page_defers_consent_without_caching_an_absence_on_rotation`
and `semantic_pair_reopens_consent_after_unusable_profile`.

Filter impossible candidates before canonical history or protection projection;
an empty attachment query must not build an unrelated history index. Keep current
protection and final eligibility checks for selected candidates. The
[Favorites capture regressions](../crates/mesh-talk-core/src/node/favorites/capture_tests.rs)
count changed rows and commits for empty queues and unrelated file lookups, with
protected and corrupt canonical sources still denied.

When enumerating a current roster, use its membership directly. A nested
membership search makes each historical-device check quadratic. Acceptance
facts alone can outlive a replaced roster. Exercise pending invitations,
departures and snapshot replacement in
`recipient_filter_preserves_roster_order_and_account_acceptance`.

Share existing bounded intrinsic-proof verification within one repair turn,
not just within its public batch API. Retain fresh witness and permission reads
per item. The [custody recovery regression](../crates/mesh-talk-core/src/node/channels.rs)
counts verification across real witnessed rows through the actual retry turn;
complete-certificate keys and bounded retention keep their existing controls.

Check read granularity as well as file size: streaming JSON parsers can turn
each byte into an OS read. Use bounded buffering for files, as required by the
[serde_json reader contract](https://docs.rs/serde_json/latest/serde_json/fn.from_reader.html),
while preserving fresh reads and authority checks. The
[contact policy tests](../src-tauri/src/contact_policy.rs) own size, corrupt-file,
failed-read and persistence semantics; native I/O traces qualify the read-call cost.

Remote rejection does not itself invalidate qualified local preparation. An
existing bounded cache may retain it after a completed protocol outcome, with
current source and authority checks on reuse; this never certifies remote
acceptance. Best-effort hint maintenance must not replace the original failure.
The [paged-session regressions](../crates/mesh-talk-core/src/node/session/paged_tests.rs)
own rejection, source/privacy invalidation and transport/cancellation cleanup.
A quiet remote comparison must distinguish equal inventories from a proved
remote subset. A zero-applied result alone cannot qualify reuse: policy rejection
or duplicate wire events may still represent unfinished work. Restrict subset
reuse to receiver-only export semantics, a unique advertised set already covered
locally, complete zero-wire exchange and an exact current source/authority stamp.
Revalidate after the awaited probe, preserve the remote intersection count and
expire without renewing hits. Retain the shared cache and inventory allocation
bounds; SDK defaults and duplex requests must follow their ordinary paths. The
`guarded_pull_only_remote_subset_` regressions exercise the real Noise exchange;
a skipped Have stream is neither durable possession nor recipient delivery.
Local selection membership and remote custody have different lifetimes: relay
replacement must not discard valid local target preparation, and local reuse
must never substitute for a fresh remote custody probe. The
[incremental mailbox tests](../crates/mesh-talk-core/src/node/opaque_relay/incremental_tests.rs)
repeat selected and absent targets after eviction, replacement and invalidation.

A bounded page is still expensive if an unchanged timer keeps rescanning it.
Gate repair scans with pre-work semantic input, retain short continuation until
a complete fair sweep, then park until a relevant event or sparse fallback.
Independent expiry/recheck clocks must not admit the full scan. Actual-owner
quiet, continuation and recovery controls live in the
[channel custody tests](../crates/mesh-talk-core/src/node/channels.rs).

Separate known-peer lease renewal from unknown-host discovery. Sparse subnet
recovery must not expire established peers, miss visibility restoration or truncate
a large known-target tail. Gate hidden producers before OS inventory work and
retain per-send disclosure checks. Real UDP and target-budget controls belong to
the [discovery owner](../crates/mesh-talk-core/src/discovery/service.rs).
Independent signed discovery can suppress an optional transport probe only for
the same full binding and endpoint, with enough lease remaining for recovery.
Reserve the handshake budget in an actual deadline; a coarse timer can otherwise
wake after the safe start time. The real periodic-worker and slow authenticated-only
controls in [privacy runtime tests](../crates/mesh-talk-core/src/node/privacy_runtime_tests.rs)
own both avoided handshakes and timely recovery.

A sparse deadline below a fast loop does not make that loop quiet. Observe entry
into the real business owner, including queries before inner revision gates.
Before removing its timer, expose finite continuations and failed-work deadlines;
test arrivals behind a captured cursor, after its upper cut and while remote work
is held. Immediate continuation must not manufacture a new dirty input. The
[local recovery owner](../crates/mesh-talk-core/src/node/channels.rs) and its actual
periodic-worker controls own this boundary; helper-only empty selection tests do
not establish that the producer stopped running. A bounded cache miss is not a
new durable fact: publish readiness from the source-checked materialization
transition, not from read-only hydration. Exercise more valid groups than the
cache can retain, and preserve a distinct UI wake after actual failed-read recovery.

Trace every consumer of a scheduling projection: relay-control retries, file
continuations, profile publication, account access and receive maintenance must
share canonical endpoint semantics. Equal projections preserve owners, completion
and backoff; new attempts still read current transport choices. Raw observations
continue to refresh liveness. The
[delivery retry tests](../crates/mesh-talk-core/src/node/delivery_runtime.rs),
[publication tests](../crates/mesh-talk-core/src/node/runtime_routed_tests.rs) and
[account-access tests](../crates/mesh-talk-core/src/node/account_access.rs) own
these consumer boundaries.

Coalescing must preserve semantic scope as well as queue size. Reusing a value
must not claim a new read observation or suppress a pending result for another
resource; retain independent publication order for peers and account metadata.
Retain bounded invalidation domains through pending-page ACKs; do not turn a roster pulse,
progress update or empty read into a global refresh. The native reception gate
and registered IPC tests, together with the [chat consumer](../frontend/src/store/chat.test.ts),
exercise quiet pages and changes arriving during acknowledgement.
Keep scope through the whole producer-to-consumer path: renaming a narrow event
to a generic auxiliary notification can restore the same broad query fan-out.
Use cumulative domain revisions rather than the last event kind, capture the
subscription baseline before installation waits, and retain conservative repair
for unknown inputs. Actual document/status producer controls, the native reception
gate and chat/document consumers must prove both quiet unrelated reads and prompt
mixed changes; preserving legacy observers is a separate compatibility obligation.

Check both the wake predicate and the work selected by its owner. A quiet
migration can still cause a neighboring publisher to reopen unchanged bodies.
Deliver a classified change through the real owner and count its downstream
reads, listings and follow-up work. Check the positive consumer, an unknown
change and the original repair deadline in the same regression. See the
[account custody and publication checks](performance-requirements.md).

Filter lightweight metadata before cloning large payloads. An empty final result
does not prove that a query avoided full-record reads. Persistent indexes of
authoritative records must migrate and update in the same transaction as those
records; failed commits cannot acknowledge work. Disposable query indexes retain
bounded row turns and admission while spilling through the encrypted temporary
pager, rather than collecting history in Rust. Its 8192 KiB page-cache setting is
a target, not a process-memory cap. The
[query pager controls](../crates/mesh-talk-core/src/storage/database/query_scratch.rs)
exercise spill encryption, rollback and restoration of TEMP storage before hint
initialization; connection close discards plans without discarding source facts. The customization storage regression in
[packs tests](../frontend/src/store/packs.test.ts) and real
[IndexedDB browser scenario](../frontend/e2e/customization-pending-storage.spec.ts)
checks empty pending reads, old-data migration and failed writes.

For each attachment chunk, query the retained author index when checking who
owns the stream. If a commit or recovery requires verification of all signed
bodies, consume one bounded page at a time. Exercise both admission and commit
on a real multi-gigabyte fixture; a compact manifest alone exercises neither.
The [file transfer budgets](performance-requirements.md#outgoing-file-preparation)
cover send, receive and export.

Read-only retry selection must not renumber a queue that already fits one turn.
Retain authority checks and exact-revision completion; rotate durably only when
contention changes fair order. The [filebook regressions](../crates/mesh-talk-core/src/node/filebook/indexed.rs)
assert zero changed rows and write commits for all-fit claims, plus ninth-item
progress and atomic rollback under contention.

Closed UI is not demand loading if its static imports still initialize documents
or inactive feature trees. Separate lightweight navigation from payload producers.
Keep the dialog/controller owner stable while scoped imports settle or fail; test
close, owner replacement, retry and eventual control focus. The [help reader](../frontend/src/features/help/HelpDialog.test.ts)
and [settings page](../frontend/src/features/chat/settings/SettingsPage.test.ts)
regressions exercise these lifetimes without weakening mutation ownership.
A metadata catalog must exclude image/archive payloads, including snapshots held
by long-lived subscriptions and registration receipts. Shared hydration qualifies
each reader before queued disk admission, and a canceled observer cannot release
an admitted worker slot. The [pack demand regressions](../frontend/src/lib/packDemand.test.ts)
cover queued retirement, surviving shared demand and finite admission.
Background source preparation must also be demand-owned: an installed catalog is
not a request to decode every asset into a bounded native cache. Read the existing
pending owner without claiming its work, preserve continuation through filtered
pages and hydrate only selected artwork. Before opening a pending page, check
whether the scoped library can supply anything. Distinguish unloaded metadata
from an empty catalog. Wake on newly usable sources, including remote edits
that suppress publication, and cover a late catalog read during a pack sweep. Do not let a successful registration
receipt suppress later demand after cache eviction. The
[installed source controls](../frontend/src/lib/installedStickerSources.test.ts)
and [pending file projection](../crates/mesh-talk-core/src/node/filebook/indexed.rs)
own zero-demand reads, serial lifecycle and read-only continuation evidence;
[sticker recovery](../crates/mesh-talk-core/src/node/sticker_media_tests.rs) retains
authenticated missing-body reconstruction and ordinary-transfer fallback.

A bounded work item can still be unnecessary work. Classify demand from the
owning source before constructing a derived index; stale queue entries alone
must not classify its domain. Preserve later valid demand while retiring stale
work. The ordinary-DM and delayed-membership regressions in
[group metadata tests](../crates/mesh-talk-core/src/node/group_metadata_tests.rs)
check that channel recovery does not prepare ordinary private conversations.

Do not regenerate an immutable signed self-binding on every group query or in an
eager fallback expression. The Node lifetime owns one proof derived only from
its fixed device/account keys; account adoption creates a new owner. Initializing
that proof must not acquire group, privacy or log owners. Current authority checks
still run on every use. The [account-group access regression](../crates/mesh-talk-core/src/node/account_group/access.rs)
counts actual proof construction and checks isolation across different accounts
using the same device.

Separate background work classes when one class's continuation can restart
another class's failed work. A shared notification or retry clock can defeat
otherwise correct backoff. Keep each producer's retained wake, meaningful
invalidation subscriptions and cancellation owner explicit. The
`isolated_file_lane_` regressions check that outgoing queue admission neither
wakes receive repair nor shortens its sparse deadline.

Batch limits do not bound repeated expensive validation within each row. Trace
the complete consumer path, including helpers that repeat another public query.
Project related columns from the same row observation. Count journal queries
and body reads at the full batch entry point. Check partial failures separately
for each column, including a readable member with a missing relay witness in
`unreadable_channel_custody_blob_is_repaired_without_version_churn`.
Request-local reuse may retain intrinsic certificate verification under a bounded
complete cryptographic key; it must not retain mutable membership, holder bindings,
document availability or final counts. Verify actual crypto invocation counts and
mutate authority or stored observations between rows. The custody batch regressions
in [node tests](../crates/mesh-talk-core/src/node/node_tests.rs) cover this boundary.
Trace the actual read owner's guarantee before sharing a verified object:
encrypted legacy replay need not verify signatures as indexed reads do. Exact
equality with an owner-validated durable record can reuse intrinsic verification,
but must preserve current erasure checks and failed durability retries. The
[group-file controls](../crates/mesh-talk-core/src/node/group_file_authorization_tests.rs)
count real body reads and signatures, retain nonempty signed decisions and test
read failure/recovery. Return the already-authenticated decoded value to callers
instead of discarding it and reopening its signed event; the warm terminal
recipient regression counts real consent signature calls across repeated queue
reconstruction. [Delivery-store controls](../crates/mesh-talk-core/src/node/delivery_store_tests.rs)
cover identical, conflicting, forged, reopened and erased reservations.
When the next key comes from a verified body, a fixed batch of known keys
alone leaves a linear chain at one query for scope per event. Let the retained
event owner discover keys inside a bounded page. Check the actual conversation
on each row, renew visibility on each guard and verify every body. Keep
preflight and journal recovery independent. Exercise a long chain with
overlapping roots, an excluded effect, a failed middle read and retirement in
`causal_parents_page_a_chain_and_reject_stale_or_incomplete_views`.

Hot point reads should reuse bounded compiled statements without retaining
results or weakening source checks. The [event repository regressions](../crates/mesh-talk-core/src/eventlog/repository/tests.rs)
count actual VM executions for repeated hit/miss reads and keep domain binding,
new appends and schema failure/recovery observable. Body authentication and
retirement checks still run after compilation reuse. The current-avatar
`avatar_revision_reuses_sql_compilation_but_reads_current_values_and_errors`
regression counts real SQL compilation and retains changed values, invalid rows
and schema failure/recovery after warming the scalar statement.

A single file-identity selection should retain its verified immutable event and
decoded identity through the existing decision instead of independently decoding
for account, alias and row predicates. The selected opaque-control regression
`incremental_selected_identity_control_rechecks_current_binding` counts one
verification and preserves fresh policy, erasure, malformed-proof and source-read
failure checks. This transient value grants no permission beyond that call.

Intrinsic signature memos must key every verification input and retain no body
or permission. Current reads, canonical/content checks and source errors still
precede reuse. The [repository regressions](../crates/mesh-talk-core/src/eventlog/repository/tests.rs)
cover unchanged reads, forged signatures, repeated negative results, content
tampering, retirement, reopen and bounded eviction.
A selected peer-directory record may reuse the exact proof verified at admission
or authenticated replay; recheck current linked-account bindings before returning
an unchanged result. The peer-directory regression
`identical_selected_proofs_reuse_verification_but_keep_linked_binding_checks`
counts certificate verification and covers changed bytes, linking and reopen.
A live roster may reuse its already-verified announcement only on full value
identity, including both public keys, every advertised field, certificate and
signature. Keep current account bindings, route scope and presence updates
outside that reuse; forgotten/evicted announcements lose live-roster evidence
and must re-enter the current verification boundary. An independent bounded
intrinsic memo may still reuse the deterministic signature fact. The
[roster regressions](../crates/mesh-talk-core/src/discovery/roster.rs) distinguish
verification requests from certificate math and exercise tampering, renamed
proofs, binding transitions and live-proof retirement.
When two verified announcements disagree on display, tie any source
preference to the exact winning proof and its own live endpoint. Recheck
expiry without extending it on relay or socket activity. Exercise changed
ports and a returning previously used port in
`relayed_display_yields_only_to_the_current_fresh_direct_proof`.
Keep exact signature bytes in the verification key. After successful
verification compare the actual announcement fields before invalidating
metadata or rewriting a proof. Exercise a second valid signature and a
rejected signature over unchanged fields in
`discovery_snapshot_resigned_contents_preserve_the_encrypted_directory`.

For a rotating owner pool with a bounded queue of reusable hints, decide
admission before taking the incoming hint and take it before publishing
the victim. Otherwise a full queue can evict the exact hint about to be
used on every rotation. Test both refusal with all owners leased and the
successful handoff of the oldest hint in
`full_publication_queues_reclaim_the_requested_scope_before_retirement`.
Cancel between admission and first use, evict again and check the original
position. When a cursor also needs a cached plan, exercise both owners.
Let another destination consume the same logical input between attempts.
In `control_history_budget_resumes_without_reprobing_or_certifying_a_partial_page`,
the first destination must resume on its own selection and the second must
establish its own progress.

When multiple destinations can use the same prepared input, test them
with interleaved budget refusals. A completed local selection can have
several readers even while each delivery remains incomplete. Revalidate
the exact source and authority on checkout, keep progress per destination
and require exclusive ownership for mutation or retirement. Count both
preparation work and actual requests, as in
`interleaved_control_replays_share_preparation_but_keep_independent_receipts`.

An in-flight selection can be parked between two calls that validate it.
Test a routing-only change on both sides of eviction as well as a real
authority change. Match the exact cut before reusing a cursor. A live
finite prefix can survive an append even when it no longer covers the
current source. Count metadata rows as well as probes in
`control_history_budget_keeps_a_parked_page_across_unrelated_route_refreshes`.
For a bounded change journal, test both a single gap beyond capacity and
a sequence of covered intervals that together exceed capacity. Keep the
original completion evidence separate from the last checked position.
Include work done before refusal. A scheduling hint may predict that a
page cannot fit only from a committed, gap-free export of the same order.
Invalidate on reset and test rollback and filtered ranks in
`export_reuses_statements_and_resumes_at_each_parent`. Always admit again
against the actual page before dispatch.
For independent flags, bound the update by the last rank decoded under
the same transaction. Never infer that rank from a row count or advance
a contiguous prefix across a gap. Keep the per-parent cursor when earlier
decisions affect later rows. Exercise malformed columns and another view
in `independent_export_bounds_sparse_ranks_and_publishes_only_validated_flags`.

Separate cache admission priorities when recomputable work can displace receive
progress and repeatedly restart unchanged synchronization. Preserve shared hard
budgets and plan eviction before mutation when a class may refuse admission. The
[checkpoint pressure regressions](../crates/mesh-talk-core/src/node/opaque_receive_cache/checkpoints.rs)
check receiver retention and atomic refusal under count/byte pressure; the signed
cold-receipt loopback regression checks recovery without new writes. Reject
impossible optional cache admission before entering a guarded write transaction:
changing a SQLite authorizer expires prepared queries even when no rows change.
Distinguish the data that wakes a reader from the data that invalidates a
specific scheduling decision. A media locator publication must still wake
source readers without restarting settled attachment checks. Check allowed
actions and columns, rejected trigger and cached writes, prior business
writes and rollback in
`media_locator_guard_preserves_source_wakes_and_rejects_unrelated_writes`.
Measure the next real mailbox round as well as the original transaction.
Give derived TEMP receive progress its own guarded write purpose. Ordinary
`total_changes` notifications would wake the source consumer for its own
cache updates. Sharing a generation with durable checkpoints would discard
exact comparisons on each cursor advance. Fence both directions, including
trigger writes and cached statements, as tested in
`session_progress_has_a_private_temp_write_clock`.
Read exact unchanged, bounded pages before
installing that authorizer. The
[receive-cache regressions](../crates/mesh-talk-core/src/node/opaque_receive_cache.rs)
check source-watch silence, real append/retirement wakes, session recovery and
unchanged cached-statement plans. For a TEMP comparison reused across calls,
capture the writer generation before reading. A concurrent commit must make
the evidence cold even if it lands before cache admission. Test another run
retiring the same key with
`session_progress_rechecks_after_another_run_retires_the_same_key`.
Keep the actual mutation guard and capacity recheck; a racing capacity release
may miss an optional hint until retry, never authorize eviction. The byte-pressure
regression checks zero `RePrepare` after both refused insertion and refused growth,
unchanged rows/accounting, and successful admission after capacity is released.
Eviction of a large work owner is not a source change. When losing its small
completed-work facts restarts an unchanged scan, retain bounded scheduling
fingerprints independently of the heavy data. Bind reuse to the exact authenticated
state, runtime and policy; keep authority checks at use, cap retained metadata and
preserve a nonrenewable repair deadline. Restart, corruption and missing evidence
must recover normally. The [mailbox receipt regression](../crates/mesh-talk-core/src/node/opaque_relay/incremental/checkpoints.rs)
`completed_repair_keeps_quiet_work_across_bounded_owner_eviction` exercises actual
fixed-capacity admission after a completed repair; the adjacent fingerprint tests
cover changed inputs, capacity and the original deadline. This evidence never
restores a compaction lease, cached parent body or permission.
Consult completed negative work before downloading its blocked child again, not
only before the subsequent historical scan. Bind the hint to local dependency/source
revisions captured before the attempt and rechecked at publication, as well as
remote revision, pending witness and current policy. An unrelated checkpoint save
must not absorb a concurrent parent arrival into a new quiet baseline. The
`incremental_receive_restart_preserves_child_pending_and_repairs_missing_inner`
[loopback regression](../crates/mesh-talk-core/src/node/opaque_relay/incremental_receive_tests.rs)
requires zero unchanged child-body fetches, retained pending recovery across restart,
and prompt recovery after local or remote parent arrival.

Apply the same rule to terminal preparation: check the live selection, source
and actual export cursor before entering a write guard. The
`ready_history_upload_id_pages_do_not_rewrite_terminal_export_progress` regression
checks zero `RePrepare` for both upload and direct-network consumers, alongside
zero commits/body reads and rejection after authority changes. A no-op SQL UPDATE
is insufficient when installing its guard invalidates unrelated read plans.
Count connection acquisitions even when all SQL lookups hit revision caches.
The same regression requires 32 reads for 32 ready history validations.
When a broader wake can leave a narrower source unchanged, validate live
authority before comparing that source. Defer replacement work until the
comparison misses. Count both early returns and changed-source reads.
Exercise retirement and broken retirement metadata in
`history_stamp_reuses_only_current_conversation_binding`.
Count authority observations as well as view checks inside a preparation
step. A final view check can duplicate a standalone observation even when
the view check count is correct. Require both order checks and exercise
the first control revision separately in
`history_preparation_checks_authority_twice_after_control_backfill`.
For a ready page, check the live SQL export cursor alongside its selected
ranks. Require three reads including both authority checks. Regress a
rewound or deleted cursor even when the in-memory ready flag is set.
Release preparation and file locks before taking the log and database guards.
Repeat validation after each network wait, including successful custody probes.

When a drained turn must be read-only, unchanged row and commit counters
can miss write attempts. Exercise the settled path with SQLite
`PRAGMA query_only=ON` on the isolated test connection. Check that deferred
work and terminal records still resume when present, as in the
[attachment receive regressions](performance-requirements.md#attachment-receive-discovery).

Exercise an append while the publisher is interrupted as well as after
completion. A new stamp can invalidate a target hint while the same finite
view still owns its acknowledged ranks. Check both the old cutoff and the
new tail before evicting the view.

For paged publication, exercise the next append after cancellation, resume
and eviction. A continuation cursor may advance correctly while losing
evidence that all earlier ranks were acknowledged. Count actual custody
requests after reopening the completed checkpoint, as in
`interrupted_publication_keeps_contiguous_dispatch_across_append`.

Reuse compiled static SQL through the existing bounded connection cache rather
than caching authorization results. Every execution must still bind the current
parameters and perform the original source, account and lifetime checks. Warming
a statement must not freeze a read snapshot, retain old bindings or suppress an
absence or storage error. Exercise changed parameters and retired owners after
warming the actual production queries. The transcript
`warm_metadata_reads_reuse_statements_and_observe_current_rows` regression checks
actual VM reuse, read-only metadata, changed bindings, append/deletion and schema
recovery without loading bodies. Intrinsic document memos similarly exclude
receipt-derived publication authority even when the signed payload is unchanged.

A bounded result page must not repeat a history-wide setup scan for each item.
The [attachment selection owner](../crates/mesh-talk-core/src/node/account_sync/attachment_selection.rs)
prepares its account lookup context once per decision, lazily on a media miss.
Keep per-file eligibility, row/author and recall reads fresh and propagate their
failures. Do not reuse that scheduling context for final publication: the
attachment commit owner must build fresh context under its existing fences.

When sharing a projection within a page, obtain its source identity in the
same guarded read as each item's visibility. Match the account, generation,
channel, source job and revision. Reject a changed source during hydration.
The [group consent regression](../crates/mesh-talk-core/src/node/group_file_delivery_tests.rs)
pairs independent decisions, a mismatched file and a stale publication.

For recurring reconciliation, count database entries for a full unchanged
page as well as hydrated bodies. Bound the lookup by the selected keys, keep
missing slots distinct and verify that repairing one missing receipt leaves
the other heads untouched. See the
[contact repair regression](performance-requirements.md#account-contact-reconciliation).

Within one connection transaction, reuse a fresh observation through its owning
role helpers instead of querying the same row again. Retain validation order,
owner/lifecycle/cutoff checks and storage failures; do not extend the observation
past the guard or across an await. The post-office
`network_validation_reads_arrival_once_without_weakening_current_checks`
regression counts actual SQL executions for absent and populated mailboxes and
checks current source failure/recovery and changed-arrival invalidation.
For retained bodies, count header statement executions inside the guard.
The repository owns the open cursor, byte admission and integrity checks.
Test the first oversized event, a partial page and retirement on the next
read. Exercise `network_cursor_binding_and_budget_preflight_precede_body_fetch`
and `byte_limited_body_prefix_and_zero_budgets_never_fetch_the_tail`.
When a manifest alias qualifies a file, select the canonical body by file
order. Gate projection on the declared and stored byte lengths. A malformed
body must surface as corruption even when a later alias is valid. Test SQL
execution counts as well as guard entries in
`exact_offer_manifest_checks_one_owner_before_reading_the_body`.
When an attachment decision already traverses every signed offer, collect
one routing candidate during the traversal. Keep the ordering rule specific
to the caller. Finish checking the entire page sequence before using the
result. Re-evaluate after dialing, including the authenticated peer's full
identity. Exercise `download_admission_checks_every_equivalent_offer_before_routing`
and `download_admission_selects_the_source_once_and_rechecks_after_dial`.
For file consent, the publication owner reads the signed body and action marker
together under one database guard. Only a matching marker makes a sequence
authoritative. A missing sequence under that marker must fail closed. Keep
`consent_publication_reads_each_offer_once_and_rejects_missing_action` with the
legacy-marker and stale-policy tests.

Suppress unchanged producers before entering those verified reads. A publication
gate must cover every effective input owner, retain the selected pre-work stamp
through bounded pages and leave newer changes dirty. Sparse integrity repair and
owned failure deadlines remain necessary; a failed pass is not completion.
The [local publication regressions](../crates/mesh-talk-core/src/node/account_sync/local_maintenance.rs)
count actual body reads and cover profile/proof/control changes, in-flight
invalidation, failed writes and timer-driven recovery without periodic peer polls.
Also send unrelated document changes through the same notification owner.
Verify both observer delivery and quiet publication with an unmoved repair deadline.
Comparing unchanged publication after loading its encrypted old payload is still
repeated work. Delivery retries must evaluate the durable reference and current
retry deadlines before hydrating the event body. The real direct-custody
regression in [delivery runtime tests](../crates/mesh-talk-core/src/node/delivery_runtime_tests.rs)
observes actual retry completion, then requires unchanged repository body-read
counters while custody is parked; new demand and real recipient receipts remain
prompt. Ordinary/legacy operation publishers qualify at most 128 runtime
metadata/projection pairs under the exact verified own-head hash. Retain the
five-minute repair check. Only an ordinary head observed on one stable indexed
file across a successful integrity check may use matching file metadata at
that interval. Fix the next full check at thirty minutes from verification.
No observation may extend it. Direct reads always verify the payload.
Settled ordinary Text/Sticker/File
results can qualify before body materialization only with complete current journal,
source/destructive and File row/suppression/recall metadata, observed unchanged
before and after materialization. Pending/query/forwarding decisions and unsupported
Recall or expiring File inputs retain live projection. Both absolute and first-seen
expiry require live evaluation. Changed heads, missing verification, missing or
changed files and due full checks still re-read. Count bytes buffered
separately from reads. A repair of an exact verified projection must consume the entire authenticated
document without rebuilding the old frame. Test a changed final byte,
short and oversized blobs, failed repair and retry in
`operation_repair_checks_every_chunk_without_buffering_the_old_head`
and `settled_file_publication_failed_repair_does_not_acknowledge_inputs`.
The [operation publication regressions](../crates/mesh-talk-core/src/node/account_documents/group_operations.rs)
count actual EventRepository body fetches/decodes for real committed Text and File
results as well as document reads and signatures; a Rename-only fixture or a
document-store counter cannot detect repeated event preparation. They also cover
changed inputs, File retirement, expiry, repair and replacement.
A single connection guard can still execute one statement per key. Count
executions on the cached statement across full and padded pages, as in
`event_mark_pages_rebind_keys_and_recheck_each_owner`.
Measure connection entries separately from body reads. For a bounded
metadata page, vary each key independently and check missing positions
so a batched lookup cannot transfer another row's suppression decision.
See `settled_publication_batches_file_inputs_and_rechecks_each_key`.
Explicit document reads continue to authenticate durable bytes; this scheduling
qualification never serves a payload or grants permission.

Callback-to-stream
adapters must reserve queue capacity before copying input. Closing admission must
also revoke buffered input and pending output; closing only the producer still
allows stale queued work to escape. The [BLE stream owner](../crates/mesh-talk-core/src/transport/ble.rs)
covers saturation/recovery and shutdown revocation in `transport::ble::tests`.

**Evidence:** test the limit and just beyond it, malformed or missing data,
wrong-owner requests, saturation and recovery after capacity returns. Include
real loopback assertions for changed networking/crypto boundaries as required by
the [network review matrix](network-design-reference.md#minimum-feature-review-matrix).
Physical execution resources need the same ownership discipline. A hosted runner
can exhaust disk while expanding a cache or compiling a second profile, before
it can publish failure logs. The [runner storage owner](../scripts/ci/runner-storage.mjs)
measures real capacity and reclaims only fixed disposable image SDK payloads;
[its filesystem controls](../scripts/diagnostics/runner-storage.test.mjs) protect
workspace/toolchain data, redirected paths and non-hosted environments.
Keep secrets and private payloads out of diagnostic logs and fixtures.
Project private API results into explicitly allowed fixed labels or bounded
scalar counts before logging, including failure-only test output. Do not
use `Debug` to log whole tuples or containers containing identifiers. The
[runtime restart control](../crates/mesh-talk-core/src/node/runtime_privacy_tests.rs)
retains delivery evidence without logging its private observation tuples.
The [queued-source hold control](../crates/mesh-talk-core/src/node/account_group/tests/selected_queued_source_control_latency.rs)
likewise projects wake observations to a receiving count at its hold-failure boundary;
retain the exact setup task and wake tokens for assertions, outside panic output.

## R10: Evidence that exercises the failure

### Failure injection and observable outcomes

When a test reads generated inputs, create them with the owning renderer in
an isolated directory. Run the check from tracked files alone and verify it
leaves existing previews untouched. The [offline evaluation inventory](../scripts/test-ai-eval.mjs)
exercises release subjects and supporting files without a prior release build.

For SQLite fault injection, check the driver's extended result code and
the durable outcome. [LogError](../crates/mesh-talk-core/src/eventlog/mod.rs)
removes SQL text from driver failures. Keep that conversion in isolated
fixtures. The [paired relay regression](../crates/mesh-talk-core/src/node/forum_store/discussion/selective/tests/management.rs)
checks the receipt trigger, both selections and the storage charges.

For independent fanout, hold one authenticated request open until a different
recipient's durable result is observable. Also cut the first connection and
check the other recipient's exact payload. An aggregate success or an empty
queue cannot establish either property. See the small-group relay tests
under `node::serving::custody_notification_tests::live_channel_relay_`.
For overlapping sends, stop after a burst and require the last payload
without another write to wake recovery. Sample each send's custody result
when its publication ends, even if arrival came first. Exercise cancellation,
overflow and unrelated recipients in
`node::channels::fanout_tests::live_channel_relay_`.

When several devices can accept a file, distinguish two pending decisions
from a late answer after withdrawal. In the
[direct file test](../crates/mesh-talk-core/src/node/direct_file/tests.rs)
`account_invitation_decline_does_not_veto_another_device`, queue both local
answers before the next network turn. Match the sender's selected device to
the only saved copy and check its bytes. Separately observe withdrawal of the
exact invitation and require a late answer to fail without creating a file.

For linked profiles, subscribe before sending and check the receiving store
for the target revision after each wake, within one deadline. A sender's
best-effort flush cannot prove receiver projection. The [loopback test](../crates/mesh-talk-core/src/node/node_tests.rs)
`account_profile_linked_device_pair_preserves_metadata_and_requires_card_parent`
also checks the full signed card and rejects a child without its parent.

When a fixture retires an authenticated probe, distinguish cancellation before
the first frame byte from a truncated header or payload. Only accept a platform
abort or reset when the frame reader preserves that distinction. Reject
wrapped partial-frame errors even when their cause is a permitted raw OS error. Keep normal request
errors fatal and require a subsequent valid request. The [policy fixture](../crates/mesh-talk-core/src/node/account_sync/selection_tests.rs)
covers both boundaries in `policy_fixture_` tests.

For a cold handshake expected to carry a signed row, establish the source
row before launching background exchanges and verify its absence at the
requester. The [file fixture](../crates/mesh-talk-core/src/node/account_group/tests/files.rs)
checks the imported role independently of reverse File capability negotiation.
A failed comparison can retire forward support after role import. Recheck it
under the reverse hold and request one real pull if missing, within the same
cold budget. In the cache and retry race fixtures, start requester Wake
after the reverse Control page retires and before submitting the file.
Keep both history workers live. Retain simultaneous startup in
`reference_file_and_fresh_sibling_retry_save_the_original_bytes_without_optional_history`.
The signed public chunk and matching retry cases must reach their respective
faults through a real initial File operation within the original deadline.
The [reference-only legacy leave](../crates/mesh-talk-core/src/node/account_group/tests/legacy_leave_reference.rs)
requires current support on both devices before admission. A signed role
on the requester alone cannot prove the executor has negotiated the reverse
operation. Keep the original commit deadline and verify the signed leave.
For [ordered reference forwarding](../crates/mesh-talk-core/src/node/forwarding/tests.rs),
wait for both authenticated Wake acknowledgements and the latest Control
child in each direction to finish. An in-flight comparison can still retire
support or read a newly published request. Under the same lock that records
new children, recheck Text and File support both ways and hold dispatch
before either peer opens a socket. Exercise missing, active and replacement
children in `forwarding_hold_requires_both_control_children_to_retire_before_checking_support`.
Verify that neither leg reached the executor, only the first leg was
published and both legs receive committed receipts in order after release.
Attach all participating listeners to their runtimes before starting outbound
work. Observe both directions separately, including the cold state.

For a synchronous notification shared by independent consumers, inject a failing
listener before a healthy one. The [invalidation tests](../frontend/src/lib/events.test.ts)
check delivery order and publisher progress; the [activation tests](../frontend/src/lib/recoveryRefresh.test.ts)
also check the next scheduled wake.

When parking display reads, exercise the same owner through invalidation,
retry, a queued microtask and a second request after an await. A paused
timer alone cannot cover those entry points. The
[media tests](../frontend/src/features/chat/mediaFileRead.test.ts) hide the
window before fallback. The [status tests](../frontend/src/store/fileAvailability.test.ts)
also exercise concurrent download demand, native settlement and a hide between
pages. On recovery, distinguish duplicate foreground hints from new input.

Cross-app selection must preserve the original input owner across the switch
to a helper panel. Revalidate the source and selection before dispatch, reject
stale replacements and retain a manual copy path. Check actual panel bounds
against the editor after resizing. Test short text in a wide field, a scrolled
end marker and a provider returning editor bounds for a single character.
Exercise delayed selection publication, shortcut delivery through the menu,
and cancellation during a passive read. Reserve clipboard exclusion for explicit
actions. A delayed observation must not suppress a newer user gesture.
For applications that draw their own highlight, test a missing accessible
selection and clipboard writes on either side of the key notification.
Keep showing a local action separate from granting access to inferred text.
Test that clicking starts only one translation and that dismissing the panel
during capture prevents late reads from submitting text.
Keep floating controls separate from their source coordinates. Test
overlapping windows, late arrivals, display edges and superseded placement
results without moving the click target while the pointer is pressed.
Do not treat the editor's trailing edge as the text endpoint. The [composer selection tests](../frontend/src/features/chat/ComposerSelectionAction.test.ts)
exercise cancellation and stale results. Native acceptance also requires a
real external editor, denied access and confirmation of the resulting text.

A terminal highlight alone cannot authorize editing. Revalidate the prompt,
window and caret before a destructive key. Require the expected echoed text
before the next write. Test delayed echoes, changed clipboard ownership and
stale focus with intercepted key pairs. Never retry an unconfirmed write.

Native key injection needs an observed matching press and release before another
key-dependent action. A helper exit or rendered frame does not establish release;
focus may move to `BODY` when the activated control unmounts. Validate the owned
application and its focused client before using global input on an isolated test
display. Visible PID matches include unmanaged tooltip windows; select the unique
visible, PID-owned client from the bounded window-manager client list, and require
its active and normalized focus IDs to agree. Missing, malformed, over-budget or
ambiguous ownership must reject input rather than fall back to enumeration order. Verify the normalized client without assigning raw focus to that
client: GTK may own keyboard focus through its input-only child. A foreground
check must not overwrite that widget focus, and foreign focus must reject input.
Keep both edges on the same input path: an explicit X11 target can change
transport when raw widget focus moves, while an inherited window stack can restore
that explicit target implicitly. Reject repeated presses, missing releases and
stale dispatch owners instead of retrying the key through a paging poll. The
[native input controls](../scripts/diagnostics/native-core-scenarios.test.mjs)
retain actual shell invocation, foreign-focus rejection, document-level release
and observer retirement; hosted native evaluation supplies the real WebView
acceptance. Every emitted named key must also be accepted by its platform owner.

Keep open contact confirmations with the session that owns the action. A roster
refresh can unmount a row when its contact moves between offline and visible
sections. The [contact deletion scenario](../frontend/e2e/delete-contacts.spec.ts)
waits for the original row to detach before checking the pending confirmation.

A dismissed modal may still own its closing focus scope. Before reopening a
confirmation or moving to another modal, wait for its trigger to regain focus as
well as for the old content and rendered closing modal surfaces to leave the DOM. A closing overlay
can outlive both content and returned focus. The [native privacy dismissal controls](../scripts/diagnostics/native-core-scenarios.test.mjs)
exercise mounted, focus-pending, closing-overlay and fully retired phases; a generic
click retry must not replace this lifecycle acknowledgement. The same handoff
applies to sequential popovers: content removal alone precedes deferred focus
restoration, which can dismiss an already opened successor. The Composer keyboard
regression in `ComposerAdmission.test.ts` waits for each closing popover's trigger
to regain focus before activating the next control, retaining image, camera and
screenshot action assertions without enlarging timeouts. When restoring a toolbar,
assert the location and availability of each action in addition to its callback.
Keep a less private transfer choice local to the open picker and capture it before
native selection. Test cancellation, reopening and retry independently in
`ComposerAdmission.test.ts` and `conversationIntake.test.ts`.

External publication metadata must follow the owning contract even when an API
accepts a mutation. Derive Stable titles from the validated version tag and check
the returned draft at preparation and publication boundaries. The existing
[version automation](../scripts/diagnostics/version-automation.test.mjs) and
[release-state CLI](../scripts/diagnostics/release-state.test.mjs) regressions
reject changed titles before dispatch or publication; a successful API call alone
does not establish that the visible result follows the release convention.

Timer-observation fixtures must own their held work independently of an
unreferenced diagnostic timer. A pending Promise and a test watchdog do not
necessarily keep the supported Node runtime alive. The [ASan observer controls](../scripts/diagnostics/asan.test.mjs)
retain an independently referenced work handle until the sampling limit is
observed, then verify timer retirement and real child failure/cancellation.
Qualify these lifecycle tests on CI's Node major; a newer local test runner can
mask missing work ownership.

Release preflight fixtures must own their version inputs and curated notes rather
than read the checkout's live changelog. The development target can legitimately
advance before Stable notes exist. The [preflight regression](../scripts/diagnostics/release-preflight.test.mjs)
provides exact-version fixture notes to reach published-release rejection, while
its independent missing-notes control must still reject before remote access or
build-output publication. An earlier unrelated rejection does not exercise the
intended release guard.

When replacing a background owner, inspect every producer started by the actual
runtime. A lower-level loop can become quiet while a legacy sibling keeps
scanning the same durable facts. Exercise the production parent with unchanged
sources across the old retry interval and verify actual business scans, then
retain event, failure, finite-tail and explicit-retry controls. The
[accept-owner regressions](../crates/mesh-talk-core/src/node/channels.rs) cover the
[serving runtime](../crates/mesh-talk-core/src/node/serving.rs), including the
absence of a duplicate producer and preservation of signed-control recovery.

Emit independently captured diagnostics before acquiring optional supplemental
owners. A busy lock is not corruption, and failure to read a repository page
must not discard already captured counters. Keep detailed tracing opt-in. Bound default
[desktop work summaries](ARCHITECTURE.md#operational-logging-and-diagnostic-exports)
and keep all observations free of authority changes. For async work, distinguish future construction
from actual first poll; a dropped unpolled future did no business work. The
[work-observation controls](../crates/mesh-talk-core/src/node/work_observation.rs)
exercise held-owner reporting, disabled hooks, cancellation and bounded static
call-site counts without adding a background task or reporting timer.

Preserve a scheduler's termination reason across observation boundaries.
A progressing mailbox turn that reaches its fairness limit must retry without
claiming quietness or a fault. Keep earlier lookup errors visible. Exercise
both deadline causes with `stalled_peer_and_busy_local_turn_expire_separately`
and verify the watched result with
`fairness_yield_interrupts_watch_without_masking_prior_errors`.

Before using a platform counter to make scheduling decisions, verify its
unit against an independent OS reading for the same PID and interval.
The [desktop process reader](../src-tauri/src/diagnostics/process_resources.rs)
owns clock conversion. Exercise non-unit ratios and unavailable counters
with `cpu_time_respects_host_clock_units` and
`missing_or_reset_counters_are_not_zero`.

For browser compatibility changes, inspect the actual embedded engine's feature
support and resolved production CSS. A JavaScript target or installed browser
version does not prove CSS compatibility. A fallback that loses alpha can make
a same-color SVG disappear even though its paths render correctly. The
[production frontend owner](testing-feedback-loop.md#production-frontend-startup)
and [theme alpha regression](../frontend/scripts/theme-alpha.test.mjs) preserve
HSL transparency through the real CSS pipeline; native light/dark computed-style
and visual checks remain separate acceptance evidence.

A successful package-index command can still report failed repositories and use
cached indexes. Release preparation must reuse the
[hosted Ubuntu source owner](../scripts/ci/ubuntu-apt-source.mjs), reject any index
refresh error before installing dependencies, and preserve repository signing and
architecture. Any download-mirror change belongs in that owner, with exact origin
validation and separate normal/ports paths. Include each exact hosted origin
observed in installation evidence (including regional EC2 sources), and exercise
direct sources and referenced mirror lists with lookalike-host negative controls;
a successful no-op preparation does not prove a source was covered. It must not
replace Ubuntu's signing authority or disable freshness checks. The [release workflow regression](../scripts/diagnostics/release-workflow.test.mjs)
executes its shell boundaries with preparation/index failures and proves that
installation does not follow. Fixture success does not establish runner DNS or
signed hosted release acceptance.

Dependency upgrades can change equivalent CSS serialization without changing the
interaction contract. Keep assertions narrow enough to reject wrong geometry and
scale while accepting equivalent omitted zero coordinates. The reset assertion in
[media preview tests](../frontend/src/features/chat/MediaPreview.test.ts) accepts
one-axis or two-axis zero translation while preserving the exact wheel-anchor,
drag-clamp and cancellation checks; reproduce the old assertion failure against
the upgraded DOM implementation before changing it.

A queue-priority fixture must stage competing authenticated source changes when
its setup requires one specific source to interrupt a live page. Otherwise a valid
same-source Wake can replace that page before the intended cross-source branch.
The [queued-control fixture](../crates/mesh-talk-core/src/node/account_group/tests/selected_queued_source_control_latency.rs)
holds A's real receiver before Wake commit, verifies its epoch/revision and live
original read, then releases it only after B's validated prefix and A's exact
protected resume exist. The same owned sender must receive its actual WakeAck
after release. Put the hold at the [Wake receiver](../crates/mesh-talk-core/src/node/account_sync/wake.rs)
shared by session and one-shot V2 requests. A capability cooldown can select
the latter without a SessionReady exchange. The
[loopback regression](../crates/mesh-talk-core/src/node/account_sync/selection_tests.rs)
`account_wake_gate_precedes_commit_and_ack_on_both_transports` requires one
hold per request, a pending acknowledgement and no recorded revision while
held. Release privacy admission during the hold and recheck it before commit
so a revoked sibling receives no acknowledgement.
Establish the authenticated receiving boundary before arming the
natural read, so preparation does not wait on transport admission while that
exact read must remain live. Give the original and resumed reads independent
server gates. Release the original responder when the scheduler has joined
its cancelled child, while keeping the protected resume held. Keep all
production hosts, page/terminal assertions
and deadlines;
a queued-frame observation is neither a committed Wake nor permission to skip work.
Request dispatch time does not identify the source snapshot it will read. A protected
request can already be in flight when a later corpus is published, then serve that exact
corpus. The queued-control fixture qualifies the live nonce/task, current source rows and
requester absence at the server boundary, then requires the client's validated partial
continuation. Its forced in-flight request regression retains all operation/receipt and
recovery assertions. Do not reject it solely because dispatch preceded publication
bookkeeping, or accept send attempts as received/validated bytes. Copy diagnostic mutex
values before panicking so the first failure does not poison observation state.

Local capacity can defer a selected Control request before it opens a socket.
The retry carries the same demand in a new child. In the queued-control fixture,
match the fresh response nonce to a live request for that demand. Hold the source
intent until the same child validates the partial page, then preserve its exact
continuation for replay. A deferred child, an unrelated completion or a failed
read cannot release the hold. See
`queued_foreground_accepts_only_the_validated_retry_after_local_deferral`.

Scope fixture transformations and assertions to the owning configuration table,
not globally unique text. Test the same valid value in an unrelated profile and
verify that it stays unchanged. The [Nextest fixture owner](../scripts/diagnostics/test-fixtures/nextest.mjs)
and [cheap CI policy regressions](../scripts/diagnostics/ci-latency.test.mjs)
protect this boundary; actual compiler fixtures still exercise native behavior.
For scanner false positives, validate the exact path/value combination with the
real pinned scanner and retain detecting controls for another path, expression
and credential-shaped value. Derive positive controls from fixed public input
so random entropy variation cannot change the expected result. Keep exceptions in the [scanner owner](../.gitleaks.toml).

When a CLI wrapper exposes an existing policy selector, forward its literal
arguments to the authoritative checker and keep unrelated consumer arguments
separate. Exercise the actual entry point in every supported preparation mode,
including repeated selections and failed checks; do not replace a blocked
selection with a silent default. The [PR creation regression](../scripts/diagnostics/create-pr.test.mjs)
protects explicit ownership forwarding without changing acceptance authority.

Cached certified discovery is not completion of a newly issued query. The
[privacy fixture](../crates/mesh-talk-core/src/node/runtime_privacy_tests.rs) requires
this invocation's nonce, exact endpoint and actually accepted device/account
binding before releasing later setup. A real stopped target with a warm cache
must fail; restart recovery must obtain a fresh response with the same identity.
Instance-owned, opt-in [discovery witnesses](../crates/mesh-talk-core/src/discovery/service.rs)
retain bounded public metadata with explicit omissions. Qualify real UDP
acceptance/rejection, disabled outcomes and listener retirement; traces do not
establish a historical failure stage that was never observed.

An explicit loopback exchange can accidentally share its UDP send capacity with
environment-dependent scans. Isolate those fixture producers through named task
ownership, preserving the actual listener and protocol admission. The
[participant owner](../crates/mesh-talk-core/src/node/participant_runtime.rs) aborts
all selected tasks before joining any and retains every join failure until cleanup
finishes. Per-instance first-poll and actual-join controls distinguish isolated
startup from ordinary ambient startup. This does not prove the cause of a past
send timeout or qualify production behavior under network pressure.

### Test selection and browser observations

Scope disclosure styles and browser locators to the owning `details > summary`.
An error can insert nested help after the initial render. Exercise both
controls in that state, as the [office fixture](../scripts/validation/pwa-office-fixture.mjs)
does with certificate help inside the add-office form.

Exercise the first populated row on the oldest supported native WebView.
An empty list can leave a renderer unexecuted, and a successful Vite build
can still ship regular expressions the system WebKit cannot parse. For
[forum previews](../frontend/src/features/chat/nearby/postPresentation.ts),
keep tag extraction and excerpt removal on one pattern without lookbehind.
Cover tag boundaries in [ForumBody.test.ts](../frontend/src/features/chat/nearby/ForumBody.test.ts)
and reopen a populated list on macOS 12, including a post without tags.

For a browser operation that can move between HTTPS and WebSocket, match
the reply to the same device and request scope on either transport. Check
the visible outcome while the evidence is current. The [native office
fixture](../scripts/validation/pwa-native-office-fixture.mjs) requires both
the recipient's live announcement and the online chat subtitle. Exercise
forced fallback separately when the transport itself is under test.

When independent browser scenarios share a rate-limited identity, account for
setup traffic on every transport and for reservations that survive a restart.
The [native office fixture](../scripts/validation/pwa-native-office-fixture.mjs)
uses the protocol window to separate setup from replica and transfer checks.
Keep pacing outside measured interactions. Exercise exhaustion and the exact
reset boundary with the [office tests](../services/public-post-office/custody.test.mjs).

Keep visible startup controls disabled until their handlers are installed.
Hold a real startup dependency and check both sides of readiness. The
[phone enrollment fixture](../scripts/e2e/pwa-enrollment.mjs) pauses device key
creation, checks the disabled settings button, then opens the dialog with one
click after releasing the key operation.

Test first paint separately from app readiness. Hold blocking styles and
scripts in the [phone shell fixture](../scripts/validation/pwa-shell.mjs).
Also abort a stylesheet and reload after recovery. A non-null sheet can
be a placeholder after a failed request. Verify that the independent repair
link remains usable and the application stays covered until styles are ready.
Then hold identity and directory reads separately in the enrollment fixture.
Check that the launch view covers private content until local restoration,
that verified cached rows are usable without a network reply and that an
unchanged reply preserves row identity. Hold a manual refresh too. Verify
the row accepts input, local search and unread state still work, and leaving
the view retires its pending response. Exercise an explicit denial separately
to ensure the stale directory cannot return through an offline fallback.
Browser navigation timings exclude
the OS launch screen. Verify that transition on an installed phone. Include
sequences where the OS first shows a recognizable destination. Check the
first web frame and the interval before any delayed decoration separately.
A blank cover or a translucent overlay can interrupt an otherwise fast restore.
Verify installed launcher artwork independently of the page build. A current
worker revision does not establish which image the OS has retained.

For asynchronous browser evidence, await each read and test its resolved
value. A pending Promise can satisfy a synchronous polling predicate before
a transaction commits. Keep alternate writers blocked until the expected
state is visible. The [office history fixture](../scripts/validation/pwa-native-office-fixture.mjs)
uses [waitForCommit](../scripts/validation/pwa-phone-pair.mjs) to check the
desktop copy before unlocking phone backfill.

For browser subscriptions, recheck the selected provider and conversation
after asynchronous lookup and before calling subscribe or unsubscribe.
Distinguish an unavailable API from a confirmed empty subscription. The
[mobile provider fixture](../scripts/validation/pwa-mobile.mjs) changes
the selected office during lookup and counts platform mutations on
cancellation, denied changes and retry.

Treat permission, a live browser subscription, an accepted device map and
an OS notification as separate observations. Lose the response after a
committed mute change and check that reopening settings reconciles the
existing revision. Also check the actual switch track in the dialog.
An ARIA state can be correct when a shared button rule hides its indicator.

Exercise notification privacy at the worker's display boundary. Inject
untrusted titles and bodies, an unknown token, unreadable storage and a
delayed lookup. In the [installed worker fixture](../scripts/validation/pwa-shell.mjs),
distinguish an absent database API, a present key with an empty or
uncloneable value and a deleted key. Run the display assertions inside
both installed engines. Replay an older encrypted view on the same
subscription after a rename and require the current publication to win or
fail closed. Fail a mirror write independently of the settings commit.
Assert one safe alert and an opaque tap target. In the
[mobile fixture](../scripts/validation/pwa-mobile.mjs), change the local
remark without changing membership and verify that muting, disabling and
denial retract the label without uploading it.

For session cache regressions, navigate through views where the feature is
unavailable. Also [unmount the entire page](../frontend/src/features/chat/useConversationTranslation.test.ts)
with work in flight and prove that changing the account retires pending writes.
Hold the refresh response while checking the returning view,
then count work at dispatch. Eventual visibility can hide a blank interval
or duplicate request. Keep composer undo scoped to the conversation and draft
revision, independent of temporary visibility and service availability. Bind
pending replacements and retries to the original selection as well. Verify that
moving the selection after a failure retires Retry without sending text. Native
language installation must never restart an online draft request. See the [translation navigation test](../frontend/e2e/minimum-window.spec.ts).

When a write returns a newer version and a conflict, distinguish learning the
version from permission to replace it. Verify implicit saves after navigation,
idle expiry and unrelated edits before exercising the explicit retry. The
[desktop draft store tests](../frontend/src/store/drafts.test.ts) cover this
boundary. A staged batch must also report the exact handed-off prefix on
interruption. Check [attachment intake](../frontend/src/features/chat/attachments/conversationIntake.test.ts)
across reads, staging and a return to the original conversation.

Test connectivity recovery with the observer absent during the transition
and with the first request after reconnection failing. Browser online state
alone cannot prove endpoint readiness. In the [phone enrollment fixture](../scripts/e2e/pwa-enrollment.mjs),
assert the original queue drains, the draft survives and the recipient sees
one message without manual intervention.

When injecting a fault into a reply, first observe the matching message at
the serving endpoint. Sender acceptance can precede delivery. The
[phone recovery fixture](../scripts/e2e/pwa-enrollment.mjs) waits for the
gateway's incoming message before corrupting a pull. Keep the browser's
recovery deadline and duplicate check independent of that prerequisite.

Recipient delivery and sender history replication have separate completion
evidence. In the [office fixture](../scripts/validation/pwa-native-office-fixture.mjs),
restore the paired computer after independent office delivery and check its
authenticated history by logical message ID. Replay must not enqueue another
contact delivery. Never use a relay cursor as a history acknowledgement.

When startup reads a new Tauri managed state, register it in mock hosts that
start or restart the runtime through IPC. A successful command response can
precede a background startup failure. Exercise a subsequent authenticated
operation, as in the [backup status regression](../src-tauri/src/google_drive/command_tests.rs),
and keep [restart coverage](../scripts/diagnostics/capability-contracts.test.mjs)
selected for changes to startup and trust installation.

For preloaded views, distinguish speculative failure from a failed user action.
A single aborted request may already have recovered before the click. In the
[settings recovery regression](../frontend/e2e/settings-recovery.spec.ts),
observe a failed hover while the current page remains visible, then verify
activation. For the retry path hold the dependency unavailable through the
visible error, restore it and verify one additional request from Retry.

When a sidebar and a dialog read the same command, wait for the sidebar's
initial result before injecting a failure. The dialog can read before its
portal appears and repeat that read on remount. Keep the fault active across
those reads. For [connection recovery](../frontend/e2e/connection-recovery.spec.ts),
restore the command before reopening and reject the held reads only after
fresh details appear.

Bind executable probes to the owning package, target kind and complete test
identity, and require exactly one runnable match. A matching binary basename is
not authority: Cargo can emit library and binary targets with the same name,
and metadata order can change. Assert the real probe executed its intended case;
a zero-test success cannot establish a negative control. The reordered ambiguous
metadata and archive-only missing-symbol controls in
[macOS archive qualification](../scripts/ci/macos-remaining-cli.test.mjs) protect
this boundary. Portable filesystem fixtures must construct native paths with the
platform path owner while retaining exact identity and escape checks; the
[archive diagnostics](../scripts/diagnostics/windows-coverage.test.mjs) own those
controls. Executable selectors must reuse that owner's supported Cargo layouts
instead of reimplementing a `debug/deps` assumption. The
[native notification protocol regression](../scripts/ci/notification-native.test.mjs)
qualifies Cargo v2 metadata, signed Mach-O execution and genuine counters from the
relocated binary, with malformed and escaping paths rejected. Local execution
does not replace actual Windows qualification.

Read transient browser state with one nonwaiting DOM snapshot when an outer
assertion already owns readiness. Attachment waits nested inside that assertion
can exhaust its budget before any decode or geometry observation. The
[media-scroll fixture](../frontend/e2e/media-scroll.spec.ts) establishes visible
preparation before releasing media and checks an absent row through a snapshot-only
observer; retain its exact geometry and cache assertions. Keep independent
negative controls outside the journey's active retention window.
For temporarily detached elements, avoid single-element assertions that collect
a full-page accessibility snapshot on each missing match. The
[tour regression](../frontend/e2e/site-motion.spec.ts) samples all matching
players in the reel, requires exactly one with the expected source, then checks
playback and visibility after rapid seeks and a switch.

When navigation changes, review every platform and font reference in the
[shell matrix](../frontend/e2e/ui-visual-regression.spec.ts), including themes
that still pass the pixel threshold. Assert the expected navigation mode and
full visibility of the Drive shortcut and composer before comparing pixels.
Fix the fixture clock for timestamped sends and verify keyboard retry after
the screenshot. Keep the comparison thresholds unchanged.
For a new action on a shared reference, assert its accessible name and full
visibility before capture, as in the no-peers welcome screen. Review the
reference even after a local pass. Font differences can put the same layout
change on opposite sides of the pixel budget across platforms.

For compact localized controls, page overflow alone misses words split inside
a button. Check the rendered text range against its button at desktop and
narrow widths with enlarged text. The [tour language checks](../frontend/e2e/site-language.spec.ts)
also verify the selected background when whole controls wrap.

For native lazy images, bring the image into the viewport before asserting the
selected resource. Offscreen prefetch distance varies by browser. Keep the
[responsive preview checks](../frontend/e2e/site-audit.spec.ts) on real
candidate URLs and decoded sizes without forcing eager loading.

For staged media, matching final frame sizes can hide a discarded loading
surface or a blank frame. The [image receipt fixture](../frontend/e2e/image-receiving.spec.ts)
holds the read and decode separately. Check continuity across both boundaries,
then compare the first and cached opens and the number of original reads.
Exercise geometry retention independently of pixel readiness. The
[preview tests](../frontend/src/features/chat/MediaPreview.test.ts) replace an
expired URL and require the same frame while the new image is still disabled.
DOMRect measurements are floating-point values. Preserve required dimensions and
row stability with explicit subpixel comparison precision rather than exact
numeric equality; do not widen the visible layout allowance or readiness deadline.
The [media-recovery fixture](../frontend/e2e/media-recovery.spec.ts) owns this
cross-browser geometry boundary together with its full-size image actions.
The [group reading-anchor fixture](../frontend/e2e/group-reception.spec.ts) also
samples the log and row through one nonwaiting page evaluation, returning pending
when either is absent. Keep its existing assertion budget and exact ID/offset,
focus and unread checks; a slow locator operation is not proof of absent rows.
Its initial history preparation observes exact identity, text and visible geometry
inside the browser with direct mutation checks and a frame fallback. Absent and
hidden rows must expire, and queued recovery with frames held must retire every
observer and callback. This qualifies readiness observation, not the cause of a
previous rendering delay.

Keyboard focus evidence must inspect resolved style, width and theme-token color,
not utility class names: class merging can retain `outline-style: none`. Wait
within the existing assertion budget for declared color transitions to settle.
Shared audit helpers must make teardown explicit when a later assertion still
needs the open menu; preserve default cleanup for other callers. The
[focus owner](architecture/module-boundaries.md#dialog-focus-ownership) retains real keyboard
navigation and activation controls in both themes.
Verify the computed vertical overscroll policy on the actual scroller, as in
the [profile and settings checks](../frontend/e2e/ui-audit-dialogs.spec.ts).
`contain` blocks scroll chaining but still permits local rubber-banding.
For dialogs with an independently scrolling body, keep the frame outside the scroll
chain. When a shortcut expands a section, reveal it inside the body after layout.
Check that its controls and the dialog close button are simultaneously reachable.
The [marketplace regression](../frontend/e2e/packs-empty.spec.ts) exercises both
appearance shortcuts and closes the dialog at narrow width.

When testing visibility-gated playback after navigation, verify the observed
element reaches its intersection threshold before asserting playback or pause.
A visible tab can control a diagram outside the viewport. Keep separate checks
for stopping on exit and resuming on reentry, as in the
[network flow regression](../frontend/e2e/site-network-flow.spec.ts).

Visibility during an exit animation does not certify an open popup. Check the
semantic open state and complete the new action; observing the transient shell
alone can accept an already dismissed interaction. Retire live call controls and players
when their session ends. A hidden WebView can suspend exit animation frames;
[the call dialog regression](../frontend/src/features/chat/CallDialog.test.ts)
checks that teardown removes its controls in the same React commit.

For repeated lifecycle or memory churn, distinguish cumulative input-driver waits
from the invariant being measured. The [memory guardrail](../frontend/e2e/memory.spec.ts)
keeps a trusted pointer round and final pointer navigation, then activates the
same DOM buttons through one browser-side journey for repeated replacement.
The [journey observer](../frontend/e2e/helpers/conversation-churn.ts) checks
committed DOM directly on mutations; animation frames are a fallback for layout-only
changes, not an extra prerequisite for already-visible state. Hold frames in a
browser control and verify success, the unchanged readiness deadline, observer/frame
cleanup and recovery. Keep per-activation timing diagnostics bounded and limited
to fixed fixture identities and elapsed times; aggregate timing does not identify
which rendering or scheduling dependency caused a hosted delay.
Require each exact visible active destination and loaded history, with bounded
readiness observers that retire their timers and callbacks. Retain the original
churn count, history size, watchdog and DOM bound. Do not replace UI activation
with direct store mutations; repeated DOM activation does not qualify trusted
input latency. An injected extra-bubble negative control must still fail the bound.
Successful progress before
a timeout does not establish why an individual driver operation was slow.

Keep extracted runtimes outside diagnostic artifact roots on failure as well as
success. Stage under an owned directory on the destination filesystem, retire it
in the extraction owner's cleanup path, and preserve unrelated build outputs. Diagnostic preparation has the same
ownership obligation: even empty directories can violate a later fresh-target
admission contract. Record directories actually created, remove only those that
remain empty, and preserve pre-existing files and trees on setup or execution
failure. The [Linux crash selftest lifecycle controls](../scripts/ci/linux-crash-diagnostics.test.mjs)
exercise this composition without weakening archive admission.
The [Linux archive fixture](../scripts/ci/linux-workspace-cli.test.mjs) rejects
extraction after real binary materialization and checks diagnostics stay free of
runtime binaries; successful-path cleanup alone does not prove this boundary. Bind archive-only application stack
file:line evidence separately from panic-header locations; Linux qualification
strips a copied ELF's debug sections as a negative control. Environment discovery
must return successfully before evaluating shell exports. The Linux wrapper
failure control rejects a real nonzero discovery status before admitting any
consumer, while strict aggregate collection retains every original default and
ignored receipt and genuine coverage cohort.

Source-integrity fixtures must not ignore tool output that production leaves
untracked. Keep generated evidence outside the source checkout and assert the
checkout stays clean after real tool execution; also prove unrelated untracked
source is still rejected. The [shared mutation controls](../scripts/release/run-mutants.test.mjs)
own this regression without weakening the production cleanliness gate.

Keep unrelated tool-version startup outside process-lifecycle assertions. The
[supervisor isolation regression](../scripts/diagnostics/windows-process-owner.test.mjs)
uses the existing version fixture while retaining real stage and output-limit
children, original watchdogs and verified completion receipts. Confirm the probes
were used; do not replace the process behavior under test. Check nested budgets
before treating an outer timeout as evidence that the inner operation hung.
When the [stage test](../scripts/diagnostics/validation-stage.test.mjs)
calls a stage directly, isolate version probes in the process that performs
them and restore the original spawn function after the test. Pass the
fixture environment to any nested stage CLI that repeats those probes.
Keep a real toolchain control and the cold-start deadline test independent.
Recovery must reclaim the same lease, execute the real child and retire the
lease.

For a restart test that reopens persistent state, keep one executable for
the lifetime of that profile. A concurrent Cargo build can replace a shared
debug path with a different KDF profile. The [PWA enrollment fixture](../scripts/e2e/pwa-enrollment.mjs)
copies the gateway into its private directory before pairing. Only an explicit
upgrade test should switch binaries during recovery.

Check name, App identity and source SHA alone do not establish execution scope.
A documentation eligibility decision is not product-test evidence, even when its
required job succeeds. Consumers must also validate the event, trusted repository,
branch and owning workflow/run. The release source owner binds checks to the
latest successful main-push suite; its PR-only, wrong-owner and stale-success
controls prevent a lightweight decision from authorizing publication.
Provenance is an additional constraint: filtering to a trusted suite must not
discard a newer failed or pending check that previously blocked acceptance.
When one job chooses a compiler for another, verify selection inside the
checkout. A tool installation can succeed while a repository override selects
another version. The [mutation workflow controls](../scripts/diagnostics/mutants-workflow.test.mjs)
cover both consumers and retain the runtime identity check.

Process-lifecycle fixtures must distinguish leader exit from group signal
permission. Observe the fixture-owned leader's process state when synchronizing
post-exit cancellation; a Darwin `EPERM` from a group signal probe does not prove
that leader is still running. The escaped inherited-output-pipe cases in
`scripts/diagnostics/validation-stage.test.mjs` own this regression and retain
separate assertions for cancellation, unverified pipe cleanup and escaped-child
retirement.

Source-order contracts must assert that each required command exists before
comparing its position. A missing substring returns a sentinel such as `-1` and
can otherwise make an ordering assertion pass vacuously. Match the canonical
command owner and keep actual execution controls for behavior beyond routing.
Negative controls must prove their intended input reached that boundary. For Git
scope tests, assert the real path and mode; a host that ignores executable bits
can otherwise produce an empty delta whose rejection passes the wrong assertion.

Browser fixtures must make hydrated backend settings agree with the intended
frontend state before navigation; a later settings response must not silently
remove the capability under test. The call-readiness fixture owns that setup.
Zero pending IPC calls does not prove that scheduled startup recovery has finished.
Before measuring idle event handling, drive the real owned startup callback with
the browser clock and observe its completion; keep the subsequent call-count
assertions intact. The resource-idle fixture covers this startup boundary.
For exact search, a transient highlight alone cannot prove navigation. A tall
preceding row may push the target out of the rendered range during measurement.
Check that the selected identity reaches the viewport. The
[viewport tests](../frontend/src/features/chat/useConversationViewport.test.ts)
exercise a single range correction and verify that reader input cancels it.

For saved reading positions, exhausting bounded animation-frame polling does not
prove geometry is ready: retain the conversation-owned target and resume on
geometry changes, cancelling observers on cleanup and reader intent. Keep one
owner for automatic scroll correction, including library subscriptions that can
retain navigation across later measurements; a second writer can override valid
reader input even when the application owner rejects it. A delayed scrolling-stop
callback must preserve the last reader-owned anchor instead of sampling shifted
geometry. Layout restoration must retire the preceding gesture window, so its
own delayed scroll events cannot become fresh reader intent. Pending new input
still takes priority. At scroll stop, use the wheel-direction guard only while
the anchor retains the same virtual item index; when older history changes that
index, restore the exact reader offset despite the last wheel direction. Also
limit that guard to the active interaction window: a later layout correction at
the same index must not inherit stale wheel direction. The
`restores the reading anchor after layout changes outlive the last wheel gesture`
regression covers that boundary. This distinguishes a geometry correction from
new rows inserted ahead of the reader. The viewport regressions exercise both
stop directions and shifted virtual indices, alongside insertion corrections
inside the old gesture window. A
virtualized predecessor can mount
after scrolling stops; image load capture must restore the existing position and
select the current first visible row before decode, even after an earlier stop
capture. The late-predecessor regression rejects anchoring a later row while the
first visible image grows. A stationary row must keep its original offset across
repeated loads and scroll stops. Exercise fractional row changes with a truncating
`scrollTop` setter in the viewport tests. Check each correction against the
original position so small errors cannot accumulate across measurements.
Decode readiness does not imply that deferred display
geometry has committed: virtualized remounts during a gesture must retain the
last displayed frame in the existing bounded decode owner, then settle to the
actual ratio after scrolling. In MediaPreview tests, assert visibility and activation
alongside the exact frame before and after settlement. A correct final ratio
alone can miss a visible resize. Cover pending and already-settled remounts.
Start geometry deferral at input admission, before the virtualizer's movement notification, and retain it through the owning quiet
deadline. Keep one replaceable deadline, use current read-visibility rules at
settlement, and prove zero retained timers after idle, conversation change and
unmount. Completed disclosure
activation must cancel a retained reading anchor before the child expands,
without recording expansion-induced scroll as fresh reading intent; otherwise a
later browser reveal can be undone after the input window expires. Pointer/touch
preparation can become a swipe or canceled click, so preserve its reading intent
until activation completes. Preserve wheel and navigation-key anchoring over the
same control. The viewport unit regressions cover delayed geometry, disclosure
reveal and insertion/resize pinning under reader intent; real browser delivery
and media scenarios qualify the virtualizer interaction. In the media-scroll
browser suite, wait for the newest row to be both visible and in the viewport
before scrolling. The list can measure hidden rows during initial positioning.
Capture the historical reading anchor only after the viewport leaves the live edge.
For cold variable-height
rows, track a shared visible message across consecutive frames in the direction
of the wheel gesture. Before replacing a reading anchor on a wheel scroll,
check that the retained row moved in the requested direction. Also exercise
a virtual predecessor mounting between scroll events with unchanged list height.
A resize notification need not arrive before the shifted row is painted.
Exercise a virtualizer size update after the viewport has already corrected
for an image resize. The same height change can move the scroll position
twice without mounting a row. Also unmount and remount the resized predecessor
while the list still uses its old estimate for offscreen padding.
In the [viewport regressions](../frontend/src/features/chat/useConversationViewport.test.ts),
check the retained row before another scroll event or frame, including
when fresh input is pending.
Exercise both
continuous input and resumption after the gesture deadline in the media-scroll
browser suite. A constant image height alone misses reversals caused by
the list correcting its estimate for a newly mounted offscreen row. Image layout
acceptance must also compare the visible image bounds with its frame. Preserving
a guessed placeholder height after dimensions arrive can hide a padding defect
behind passing stability assertions. Exercise local optimistic sends, late
metadata, legacy decode and remount through the inline-media regressions.

### Fixtures that bypass production paths

For native bridges, test the signed host under its actual library validation
policy. A standalone loader can succeed while the hardened application rejects
the same library. For Mac translation, run
`translation::tests::linked_bridge_matches_system_availability` and verify
the [direct chat entry point](features/settings.md#desktop-chat-translation)
in the installed app. Check the executable's weak framework dependencies
when supporting systems that predate the API.

For synthetic file pastes, verify the file count on the dispatched event and
that the composer prevented default handling. Firefox can drop the supplied
files when constructing a synthetic clipboard event. Restore the transfer on
that event only and keep the real paste handler and send flow under test.
See the [private and group photo scenarios](../frontend/e2e/automatic-delivery.spec.ts).

When multiple devices can answer account discovery, resolve the acting device
from the committed grant before exercising a device-bound action. Fixture order
does not identify the authorized device. The [temporary chat transition test](../crates/mesh-talk-core/src/node/account_group/tests/owner_targets.rs)
keeps both siblings eligible and accepts on the signed invitation target.

Retained attachment bytes and a committed offer do not establish receive consent.
Exercise the same sender in private and group contexts through the
[group delivery fixture](../crates/mesh-talk-core/src/node/group_file_delivery_tests.rs).
Check pending status, ingress and signed replies together. For automatic
exports, remove author evidence both before and after publication. Only an
already published, verified object may recover a receipt without approval.
Before testing export publication or recovery, record acceptance through the
normal receive decision path. When a case injects a failure after publication,
assert the intended failure reason or the published output so an earlier consent
error cannot satisfy the test. The [indexed file export fixtures](../crates/mesh-talk-core/src/node/files.rs)
exercise both the pending-consent rejection and the accepted export path.

Conversely, consent and a successful video HEAD request establish no byte
availability. For the [registered window reader](../src-tauri/src/owner_commands.rs),
subscribe to file changes before checking local readiness and bound the wait.
Keep the first GET and tail range assertions strict. Pair this with
[`progressive_reads_are_ephemeral_bound_and_revocable`](../crates/mesh-talk-core/src/node/serving/progressive.rs)
to prove authenticated remote reads before download, zero receipt progress
and rejection after revocation.

Raw storage injection in concurrency fixtures must publish through the normal
owner notification before requiring a peer's unrelated scope to settle. Preserve
the protected in-flight page, exact inventory assertions and original latency
bounds; the same-source control fixture owns this preparation contract. Finish
unrelated readiness preparation before dispatching a timed network read. A
protected task can still reach its genuine idle deadline. Test barriers belong
before I/O, inside the owned child, with cancellation releasing their futures;
post-send hooks must not hide that deadline. Do not repeat long preparation waits
inside the measured held-read window.
Install a test's client read gate and its matching server decision observer before
starting participants or capability warmup. Attaching only the read gate to an
already acknowledged request can wait forever for a server callback whose boundary
has passed. The queued-source fixture installs both owners before its full hosts;
its preparation decision/drop/lifetime controls retain actual child retirement.
Historical scope completion does not prove an existing child or pair has retired.
When a fixture requires a natural unpaired read, establish it through receiver-owned
demand before publishing the Wake that deliberately creates its replacement; observe
the exact setup task, page completion and pair retirement before arming the next hold.
A consumed input and retired receiver page do not retire the producer's debounced
Wake. The queued-source fixture joins its exact setup sender, observes the
receiver's committed revision, and retires the resulting post-Wake child and pair
before arming the natural hold. A SessionReady or an earlier comparison cannot
prove that producer-to-consumer boundary; preserve the later publication's own
exact partial-page evidence. Join the later publication’s authenticated Wake
under the existing setup deadline in both queued-source variants. Its WakeAck
cannot substitute for the protected partial page or the exact A resume.
When A's terminal page leaves the digest unsettled, request one comparison
after child and pair retirement. Require actual settlement before opening A.
Keep the Wake fixture and the production sender on the same
[account session admission path](../crates/mesh-talk-core/src/node/account_session.rs).
When startup work competes for a bounded resource, exercise its first poll
between timer ticks. An interval scheduled for now can still yield to other
ready owners. In `account_wake_admits_the_initial_revision_before_the_first_timer_turn`,
the sender must own real work before the clock advances and release it on
cancellation. This proves local admission only.
Only local peer socket pressure before the first write permits one bounded
wait for that device. Release global permits first, then repeat authenticated
admission with the same account, epoch and revision under the original deadline.
The fixture must verify the exact WakeAck without adding its own retry.
Exercise both a matching release and sustained saturation in the
[Wake tests](../crates/mesh-talk-core/src/node/account_sync/selection_tests.rs).
If a probe can fall back to a fresh one-shot request, saturate the peer
between those dials. Exercise both an available and a spent wait with
`legacy_wake_shares_one_peer_wait_with_the_rejected_session_probe`. Require
the original identity and revision and keep the total allowance at one.
For a legacy rejection test, distinguish a local admission failure from an
authenticated peer closing an unsupported request. Establish the initial
history exchanges in both directions before releasing the publisher. Count
the actual Wake at the peer and observe the sender suppressing the later
publication under remote cooldown. A successful periodic pull can precede
the end of the publication window and cannot prove suppression on its own.
Keep the original deadline around setup, rejection and recovery in
`legacy_sibling_rejects_optional_wake_once_and_periodic_history_still_repairs`.
Keep bootstrap input evidence scoped to the named corpus. The queued-source B
padding check requires exact current metadata, consumed operation input, a real
successful terminal Control page, its exact child lifetime retirement and no
outstanding pair debt. Other owners can change the global Control digest after
that padding input is ready. Whole-domain digest convergence is a separate
contract. Keep the current weak child reference and original request dispatch
time per peer. Another peer can fill the bounded trace while this one is quiet.
Replace both on the next comparison and require the matching decoded request
for the post-Wake check. A missing record cannot establish retirement.
Exercise [the queued-source fixture](../crates/mesh-talk-core/src/node/account_group/tests/selected_queued_source_control_latency.rs)
past trace capacity with both live and retired children.
Before arming A, let B's in-flight Directory and Optional setup pages
and immediate continuations release their sockets. A gap between pages can
expose a free slot while the pass still has work queued. In the selected
executor fixture, both directions share the peer socket budget. Observe both
before publishing the setup Wake and again before holding the natural read,
all within the same cold setup deadline. Keep the hold free of unrelated waits.
`executor_setup_waits_for_both_directions_before_the_natural_hold` covers
an immediate continuation and a deferred retry. When the normal publisher
owns a setup revision, a second direct send competes for the same sockets
and can acknowledge the hint while the publisher still has work pending.
Observe the receiver commit and the publisher's matching acknowledgement
for that peer. Use the commit time to order the resulting comparison, which
can start before the acknowledgement returns. See
`executor_setup_requires_the_publishers_matching_wake_ack`. Retain strict A setup
and the later measured A-to-B result and checkpoint ordering. If the resumed
read cannot obtain local admission, verify its protected retry and unchanged
deadline with `interrupted_control_keeps_resume_priority_only_through_local_deferral`.
Also compare the admitted protocol version, continuation and both digests.
Local capacity failures carry no evidence about remote capabilities. Exercise
the next authenticated page with `control_admission_preserves_negotiated_scope_and_both_digests`.
Distinguish a lost acknowledgement from loss of negotiated support. Drop
the authenticated stream before `SessionReady` once and twice. Check the
next request on the wire and prove that failed attempts retire operation
authority in `negotiated_control_keeps_its_page_through_one_pre_ack_close`.
Exercise both sides of a cross-peer interruption. Refuse the replacement's
first admission after its Wake hint is consumed. Check eligibility and ordering
at the shared deadline and let the interrupted peer progress under sustained
pressure. See `deferred_wake_replacement_precedes_only_its_interrupted_peer_on_the_first_retry`.
Keep the real queued Control test's validated partial page and live resume.
A cross-source cancellation request can lose to the exact child's successful final poll.
Preserve its terminal result in either event order and require actual child
retirement before readiness. Same-source replacement still
owes its paired comparison. Partial, pending, failed, actually aborted, wrong-task,
stale/unconsumed input and live-child/pair controls must reject bootstrap readiness.
A reference self-control requester must consume the executor's signed role input
and negotiate exact identities, routes and capabilities in both directions.
Before that requester creates an operation, reverse whole-Control convergence is
not an admission input; retain canonical authority and the actual request/result
assertions instead of waiting on that unrelated digest.
In the [self-control fixtures](../crates/mesh-talk-core/src/node/channels/account_self_control.rs),
discovery must advertise the listener's signed proof. Start the selected pair's
Wake publishers after those final routes and capabilities are ready. Require
both exact Wake acknowledgements within the same cold deadline. A successful
pull can coexist with a failed outgoing Wake whose cooldown outlasts the action.
A prepared inventory can become dirty before or during an exchange.
In the linked browser fixture without a digest worker, keep both listeners
alive for `PreparationPending` and `Store(StaleCursor)`. Let the requester
prepare both offices again.
Limit each direction to three attempts. Propagate other exchange failures
immediately. See `relay_call_fixture_retries_only_transient_inventory_misses`.
Canonical channel presentation and selected metadata fields have separate bounded
continuations. The two-full-parent control fixture in
[channel tests](../crates/mesh-talk-core/src/node/channels.rs) completes field-query
readiness before measuring quiet replay; one presentation turn cannot certify a
ready field index. Acceptance also permits account maintenance to append
the signed authority after both control owners have parked. Require both
published projections to identify the same nonempty authority event before
checking field readiness and simultaneous idle. Keep the three-second
unchanged-source window independent of setup. See
`two_full_accept_owners_settle_signed_controls_without_replay_feedback`.
When setup can outlast public presence, keep signed observations
live while the real owners converge. Stop refreshes before taking the baseline
and require each expected peer's lease to cover the full observation window.
The `accept_owner_slow_setup_keeps_presence_until_idle_only` regression exercises
that boundary. Preserve the measured source and control-work equality checks.

For browser overflow assertions, compare scroll and client widths on boxes
with a scroll area. Inline text can have zero client width even when it fits.
Check each inline fragment against the containing region, including wrapped
lines, as in the [delivery details scenarios](../frontend/e2e/automatic-delivery.spec.ts).

Concurrent actual-tool fixtures must own output directories, not only source
and temporary data. A second Playwright invocation can otherwise clean a running
suite's traces. The browser command owner retains live logs and case progress,
joins descendants before reporting and fails on timeout or uncertain retirement.

Keep a test's observation scope equal to its named requirement. A live
transport-authorization fixture must first qualify actual authentication and
clean channel reuse outside the measured attempt, then change authority only
after the measured mailbox callback is admitted. A pre-dial check does not
prove a live exchange or a missing post-revocation check. The
[group file authorization fixture](../crates/mesh-talk-core/src/node/group_file_authorization_tests.rs)
retains its production and measured watchdogs, requires multiple post-authentication
checks and labels the failing mutation and phase. If reuse is a setup requirement,
a fixture must authenticate the same signed role it advertises in the roster;
identity-only Noise cannot stand in for an authenticated post-office role.
Keep the matching presence, actual pool checkout and owned server retirement
rather than weakening the production role-binding check.
Match the service binary's certificate mode, too. Verify the actual signed
listener response in [the CLI fixture](../crates/mesh-talk-core/tests/indexed_relay_cli.rs)
and count connections to both current and legacy listeners in
`mailbox_probe_reuses_a_certified_office_only_with_session_presence`.
A multi-stage online fixture must own signed discovery heartbeats through every
presumed-online stage. One seeded route can outlive its public presence lease;
a later policy change also invalidates private availability from the old policy.
Retain the ordinary lease and business deadlines. Start publication only for live
hosts, capture no Node/profile owners, and stop and join it before host/profile
retirement on success or panic. The linked-device reconnect fixture and private
availability policy/reannouncement control own this boundary.
For multi-page physical transfers, keep the control-channel announcement as
the expected peer identity. Require fresh datagrams on the data network.
The [forum LAN fixture](../crates/mesh-talk-core/src/node/forum/tests/physical.rs)
uses the discovery sender on each live leg of `physical_selective_capacity`
and retires it with the paired listener before reopening the carrier.
Allocate the ephemeral TCP and UDP ports independently and exchange the
bound endpoints. A TCP allocation can fall in a UDP exclusion range on
Windows. Exercise both the initial pairing and a second pairing on reopen.
For manually driven recovery without discovery, renew signed presence on the
original live edges before each bounded recovery window. Exclude stopped bridges
and outsiders. The three-LAN group chain tests check exact message arrival, a
sharing barrier and partition recovery without creating extra routes.
When live hosts already own delivery, observe the signed effect on the
intended member. An extra fixture request competes for peer sockets and
can close independently of delivery, even on a fresh connection. The
[owner rename regression](../crates/mesh-talk-core/src/node/account_group/tests.rs)
gives the external member only the original owner as a route and matches
the single public event to the private receipt within the same deadline.
In `selected_same_source_control_latency`, renew the same signed endpoints
before A admission, B preparation and held-page release. The 15-second
presence lease can expire within the 30-second setup budget. Keep the
8-second receipt bound and require current Control settlement.
Use the existing per-direction page observer before the initial signed role
pull. Even a retired pair and an authenticated capability can coincide with
an active Directory or Optional setup page. Check immediate continuations
and deferred retries separately in
`executor_setup_waits_for_both_directions_before_the_natural_hold`.
The
growing-history fixture measures exact durable originals during continuation,
then checks the full public
projection after retiring its continuously appending peers. Its projection read
must not compete with an endless writer inside the continuation latency bound.
Paused-clock maintenance tests wait for actual retry attempts and assert minimum
backoff spacing; real measured database duty time cannot imply a fixed number of
attempts inside an arbitrary virtual-time window. Preserve cancellation, other
maintenance-class progress and the no-early-retry assertions.
Scheduler yields do not join blocking work. In native transfer tests, receiving
bytes does not prove the sender has finished its overlapped write. After the
last expected payload, acquire and release the sender's admission gate before
advancing a virtual control deadline. Keep the real write timeout active while
waiting, as in `legacy_plaintext_can_finish_after_the_control_idle_deadline`.
Consume the named owner's completed
input/cycle before advancing a paused clock; qualify unchanged-input observations
before asserting quiet, and drain admitted workers after cancelling the fixture.
Classify the injected storage failure and its quiet retry boundary before moving
time; a generic idle marker does not prove either. Account for the timer's actual
resolution at fractional deadlines without permitting an early retry or advancing
to an unrelated repair deadline.

Prefer one qualified scenario for a requirement over repeated whole-host
variants with weaker preparation. The same-source control receipt owner retains
its five prepared partial-corpus Noise scenarios, including the exact live child
at admission, both preserved checkpoints, unchanged eight-second receipt,
cancellation and post-release recovery. Its former empty-corpus duplicate could
lose a natural read between setup notification and admission; removing that
variant does not qualify a separate fresh empty-corpus timing boundary. Keep the
retired-child observer and interrupted-preparation controls rather than adding
sleep, suppressing publication or accepting a stale child to rescue setup.
Its test-only dispatch gate must classify the actual owed parked pair credit,
not the shared resumed trace label. Capture that one-shot child before waiting
for its later projection; retain exact private-receipt evidence before release.
The paid-pair classifier regression rejects foreground resumes and unprotected
turns while the real Noise scenarios retain admission and recovery assertions.
In the [second executor setup](../crates/mesh-talk-core/src/node/account_group/tests/selected_same_source_control_latency.rs),
a new natural read invalidates prior settlement even when the signed tail matches.
Once both publisher inputs are consumed and neither pair is outstanding, B can
request one fresh comparison for that exact invalidated corpus. Keep the original
setup deadline and require current settlement before releasing the paid read.
If B holds newer rows, first let A import them. Matching stores after that
import can authorize the one forward comparison after the previous child
retires. Only its actual scope completion can certify the new tail.
For [selected-source receipts](../crates/mesh-talk-core/src/node/account_group/tests/selected_source_control_latency.rs),
arm the hold on a nonce tied to a live client task. Compare the very next
request, including its operation cursor, without searching for a later match.
That second request proves arrival only. Invalidate startup completion
at the hold and require a validated Control completion from that sibling.
Observe both peers before startup. Require their clean status and any matching
profile recovery within the existing Inventory window, then snapshot before
teardown. Use one recovery predicate for incoming requests and receipts.
A Directory transport error can survive a successful Control page even when
neither profile was interrupted. Require both status rows to clear that error
inside the same deadline.
In `account_fixture_health_snapshot_precedes_real_peer_shutdown`, a linked device
already has a status row before its first exchange. Isolate the pull direction,
observe the server hold and client acknowledgement, then match the interrupted
page to that client task. Never wait for a pre-existing error to clear.
For [incoming request preemption](../crates/mesh-talk-core/src/node/account_group/tests/selected_source_request_latency.rs),
start the reverse Wake publisher after the executor imports the exact request
inside the held window. Retain Control failures independently of aggregate peer
status. A pre-header transport close with a pending GroupControl retry
requires a later validated Control completion on the same peer. Keep other
failures sticky. Require interrupted profile exchanges to recover independently
within the existing observation window.
For the paid pair, arm the requester observer before sending Wake and require
both the authenticated acknowledgement and scheduler readiness while the
resume is held. Acknowledgement alone can coexist with a retry deadline.
In that control only, start the source publisher after the initial passes
and verify its first Wake reached the executor before role bootstrap.
Let the normal Wake publisher advertise the source's changed tail once.
Match the executor's receipt with that publisher's acknowledgement before
releasing the protected prefix. In the paid-pair fixture, release the obsolete
responder once the replacement starts and the original child's lifetime has
ended. A cancellation announcement precedes the abort. Holding that responder
until the new request arrives makes the replacement depend on a socket the
fixture itself can still occupy.
In the [held cold message test](../crates/mesh-talk-core/src/node/account_group/tests/messages.rs),
start the requester Wake worker after cold Control setup. Keep the ordinary
and private-copy retry variants on the full simultaneous host startup path.
Use the same signed announcement for discovery, role bootstrap and the
configured listener. Changing even the display name replaces a cached proof
during authentication. Preserve that proof across
[presence renewals](../crates/mesh-talk-core/src/node/account_group/tests/selected_same_source_control_latency.rs)
and [fresh File retries](../crates/mesh-talk-core/src/node/account_group/tests/files.rs).
The [held History test](../crates/mesh-talk-core/src/node/account_group/tests/optional_custody_latency.rs)
checks both cached sibling proofs before advertising the offline holder.
A signed custody report can be ready while both devices are still negotiating
their mandatory pages. Gate only the source Wake publisher until the report
exists and each direction has completed a successful terminal Control and
Directory page. Use the same page evidence as held-peer inventory. A failed
first Wake can cool the route beyond the entire setup budget.
Require an acknowledgement
covering the revision observed at release and identical signed metadata for
the exact event and sibling, including a signed negative. Imported rows can
be visible before digest verification. Require the sibling's first committed
History sweep and the completion of the same Optional pass
that compared custody with the source. A new pass or custody request
invalidates the earlier comparison. Check the outgoing copy and zero
external holders independently.
Keep the external holder offline through setup and the original eight-second
limits for progress under the hold and recovery after release. See
`held_history_wake_requires_the_report_and_both_mandatory_directions` and
`held_history_setup_requires_a_current_custody_comparison`.

A successful pull cannot certify an outgoing Wake. Before the explicit role
pull in simultaneous message, File and queued-source fixtures, observe each
publisher's acknowledgement from its exact sibling under the existing cold
deadline. The requester's acknowledgement alone cannot prove the result path.
For two sources sharing a requester, verify both routes and restore the
requester's original observer in reverse installation order. The
`queued_setup_requires_both_startup_routes_on_the_shared_requester` test
checks peer isolation and observer cleanup. Keep observing both directions
through queued-source setup. Acknowledged startup can overlap later Directory
and Optional work on the same peer sockets. Before explicit role pulls and
setup Wakes, let active pages and immediate continuations finish inside the
existing setup budget. Release observers before the protected hold. Exercise
this distinction in
`queued_setup_wake_waits_for_both_directions_after_startup_acknowledgements`.
For idle publication tests, admit the real startup Wake before the sibling's
cold History work can compete for its socket. Keep the acknowledgement and
initial convergence inside one setup budget. Verify the subsequent publication
under its own five-second deadline without periodic repair. See
`idle_publication_pair_receives_startup_wake_before_cold_history`.
Both single-executor partial-page cases keep the real owner Wake and exclude
requester Wake during prefix setup. The ordinary case starts the requester
publisher at admission. In the interrupted-preparation case, a completed
prefix can still owe a resume and suffix on the same peer socket. Use the
scheduler's pair retirement after the live hold to release the publisher.
Preserve failures of either comparison and require actual Wake reception
and the exact private receipt within the original eight seconds from
admission. Multi-executor cases keep concurrent requester startup.
For [late receive keys](../crates/mesh-talk-core/src/node/channel_account_maintenance.rs),
plaintext can become visible before the History worker commits its sweep.
Match the first record by sibling, channel, event and policy revision.
Require a subsequent sweep commit at that revision and both directions'
mandatory pages before publishing the ciphertext that needs repair.
The [linked reconnect fixture](../crates/mesh-talk-core/src/node/node_tests.rs)
uses the same [History observer](../crates/mesh-talk-core/src/node/test_support.rs)
before a local erase can invalidate an in-flight export. Snapshot the matching
offer at sweep completion. A later record cannot qualify a previous sweep,
and a policy reset requires a fresh offer of the erased event.
When a protected continuation takes the initial demand for a natural read, renew
that demand at most once after the observed unpaired child retires. An older
page, missing lifetime, or outstanding pair cannot establish this condition.
Only an actual live natural read can open the hold.
When inventory ordering selects a different continuation path, construct canonical
signed fixture events with noncolliding deterministic identifiers and assert the
actual persisted key ordering. Distinguish durable commit, completed publication
and recipient installation in timing evidence; a publication-begin trace is not
proof of completion. Preserve bounded owner-phase diagnostics through recovery
without extending the measured deadline or warming away the required cold work.

### Test deadlines and workload size

For a serial sweep with a fixed duration per target, check the full manifest
against the outer job limit. Reserve cold compilation, setup and cleanup
time separately. The [CI inventory test](../scripts/diagnostics/ci-inventory.test.mjs)
uses the real target count and workflow default. Verify completion on a
hosted runner before claiming the budget fits.

When a fixture imitates production package names, identify expensive work by
its actual build inputs before taking a shared compiler slot. Verify a small
fixture can finish with all slots occupied while another production package
still waits. The [retention tests](../scripts/test_build_retention.py) cover
this distinction and lease release after compiler termination.


When a maintenance owner derives its next eligible time from measured SQL cost,
a paused-clock functional test should advance to the deadline the owner armed.
Bound the number of polls by fixture size and assert the required work occurred.
The post-office regression `actual_role_gc_supplies_free_pages_for_physical_progress`
checks two vacuum attempts, page reclamation and pacing between slices.

A progressing serial test partition can exhaust its job watchdog without a hung
case. Equal case counts do not imply equal cost when a runner groups cases by
worker options before sharding. The [Chromium inventory owner](../scripts/evals/chromium-evidence.mjs)
and UI runner spread macOS cases before those groups form, validate the real CLI's
selected identities, and preserve source/shard metadata. Prove the complete
once-only union and keep failure/cancellation evidence; listing success alone
does not qualify hosted execution or merged reports.
The Windows archive owner uses eight native serial execution partitions,
with direct required checks and the existing sealed once-only inventory contract.
Exercise actual pinned archive consumers and omission/duplication/failed-execution
controls. Preserve watchdogs, product assertions and full coverage. The existing
protection migration owner requires every successful current-head app-bound
replacement before retiring oversized partition names; skipped or partial runs
cannot qualify. Account for additional archive/setup cost and hosted variation.
The shared union verifier takes the caller-owned partition count; Windows capacity
changes must not alter the independent eight-part ASan contract. Run both real-tool
protocol fixtures and their missing/duplicate/failed-receipt controls. ASan
compilation reuse must bind the source, platform, compiler, exact test profile
and archive/manifest digests through trusted producer outputs. Exercise both
optimization and codegen-unit drift in the [archive protocol test](../scripts/ci/asan-cli.test.mjs). Reject changed bytes and inventories
before running archived tests; fresh-consumer controls must prove execution
without producer build outputs. Successful executable exit does not prove that
failure diagnostics survived relocation. Preserve the selected runtime and debug
artifacts, and require actual application stack frame file:line evidence after
removing producer outputs; a panic header alone is insufficient. Retain the
missing-symbol negative control in the existing
[archive fixture](../scripts/ci/macos-remaining-cli.test.mjs) and the
[CI archive contract](ci-maintenance.md). Retain real instrumentation checks on each runner.

A total functional browser-case watchdog is not a product performance SLA.
Trace the failed interval: when several individually successful cold-load,
rendering and interaction steps exhaust the total, use the existing generous
functional allowance consistently across platforms. Preserve individual
assertion bounds and explicit latency contracts. The real Playwright watchdog
control derives the actual source configuration and accelerates only the
deliberately parked case. Later cases keep the normal source allowance; inject
latency beyond the accelerated bound to verify that isolation. Require timeout
failure plus later-case execution with joined descendants; never disable the
watchdog or use retries to qualify a failure.

Transport reuse must not force file-card presentation onto conversation media.
Keep stickers unobscured. A small corner ring on a photo or video may show
measured preparation or upload progress. Keep delivery in the footer.
Local previews and completed byte counts never establish recipient receipt. Removing a visible progress widget must not retire authoritative
approval, byte or custody observation after an early file-offer receipt. The
[media rendering controls](../frontend/src/features/chat/MessageBubble.media.test.ts)
and [actual photo/file journeys](../frontend/e2e/file-send-progress.spec.ts)
qualify both unobscured media and continued measured file progress. Keep compact
expression preview/fallback/decode geometry consistent and preserve incoming
consent, unavailable, retry and protected/read-only access through the existing
[inline-media owner](architecture/module-boundaries.md#inline-media-presentation).

When projecting device decisions to an account, require agreement across
external destinations. Keep mixed outcomes visible by device. An early offer
acknowledgment or a complete progress counter cannot settle the payload.
The [direct delivery regressions](../crates/mesh-talk-core/src/node/delivery_runtime_tests.rs)
exercise split decisions and an early card acknowledgment.

For group attachments, distinguish verified local export from the sender's
last signed observation. A refresh without a route can retain acceptance
without live progress. The [LAN attachment regression](../crates/mesh-talk-core/src/node/group_file_delivery_tests.rs)
uses inbound-only servers when driving file turns explicitly. Starting a full
participant loop per listener also starts delivery and recovery workers, even
on a replacement port. Check cached decline or acceptance while unreachable
and require signed completion in both modes without another download.

Attachment save status follows the last successful local outcome. A receipt never proves current filesystem availability. The [shared reveal action](../frontend/src/lib/attachmentSave.ts) checks the exact destination at activation, distinguishes missing paths from access failures and rechecks ownership after confirmation. Cover deletion, remount, cancellation and a racing replacement in [save tests](../frontend/src/lib/attachmentSave.test.ts) and the registered download command. A verified saved path takes precedence over an earlier automatic-write error, including recovery through Save as. Both the conversation card and received-files view use that precedence. The [download recovery browser fixture](../frontend/e2e/download-remembered.spec.ts) covers explicit retry and saving to a different destination.

Browser diagnostics fixtures must check the native command arguments. For manual discovery, the React adapter separates a user-entered endpoint into the host and optional discovery port expected by IPC. A bare IPv6 address stays intact. The [connection recovery browser scenario](../frontend/e2e/connection-recovery.spec.ts) checks the IPC payload and the query-sent state. The native diagnostics test observes the UDP query at a bound endpoint. Both boundaries are needed to validate manual discovery.

When history introduces outgoing IDs during a receipt query, queue a bounded follow-up for that conversation. Repeated snapshots with the same IDs must coalesce. The [history regression](../frontend/src/store/conversationHistory.test.ts) holds the first reply until history has added a second outgoing row.

Independent message kinds should have independent browser scenarios. The
[automatic delivery fixture](../frontend/e2e/automatic-delivery.spec.ts) checks
text, sticker and file-card Awaiting/explicit projection separately; keep the
file disclosure and keyboard assertions in its file case. Three unrelated send
journeys can exhaust one functional watchdog before their final assertion.
Update the authoritative browser inventory alongside the split, retaining strict
trace/error evidence and every kind's confirmation predicate.

Functional browser scenarios should use the smallest data set that exercises
all named state transitions. Recovery-batch navigation needs distinct partial
and terminal deliveries plus concurrent live and duplicate signals; repeated
extra rows only multiply traced render work. Keep the separate large-history
window case and deterministic announcement-coalescing/deduplication tests in
[conversation reception](features/group-conversation-reception.md).

When capture and playback capabilities differ, assert each direction independently.
The [call media scenarios](../frontend/e2e/call-media.spec.ts) require the participant
without a camera to decode the remote video in both caller and callee roles.

For calendar-dependent UI assertions, anchor the browser clock before
navigation in the configured time zone. The [message log audit](../frontend/e2e/ui-audit-message-log.spec.ts)
checks same-day timestamp grouping and crosses local midnight within the
same five-minute window to isolate the calendar boundary.

### Deterministic stalls and recovery

Use barriers, deferred promises, injected provider/storage stalls and controlled
clocks at the actual boundary. Prefer an observable progress assertion to an
arbitrary sleep or a test that checks only that a timeout helper was called.
Verify successful behavior, failure, cleanup and replacement through the same
production owner; a mock that bypasses the problematic lock proves little.
Install response holds before admitting background producers, and observe the
actual held handler before publishing the state that must remain unavailable.
Arming after launch cannot stop an earlier request that already passed the hook
from reading later state. The exact-peer hostname hold in
`channel_custody_converges_while_directory_is_held` in
[account document tests](../crates/mesh-talk-core/src/node/account_documents/tests.rs)
preserves that ordering while measuring independent custody progress.

For held-peer group inventory, finish authenticated Control and Directory
pages in both directions before releasing the source Wake publisher. Require
its first acknowledgement before introducing the third peer. A failed,
partial or deferred page cannot prove readiness. Exercise this ordering in
`inventory_setup_requires_both_sibling_directions_before_the_source_wake`.
The group-inventory held-peer fixture rejects a real authenticated setup
exchange before admitting its independent publication measurement. Snapshot
exact-peer/group begin and end counters only after the actual Fingerprint hold
enters; require exactly one live round, unchanged counters and an open transport
through the original eight-second publication bound. A setup failure is not a
measured-window completion. A server task parked after client EOF is not a live
hold; observe transport retirement and join it on cancellation. The owner is
`group_inventory_publication_progresses_while_unrelated_peer_sync_is_held` in
`account_documents/tests.rs`, selected by core-account-group validation.

A clean recovery round covers the peers it selected. Another live neighbor
can still be cooling down. Before measuring notification-only group gossip,
require a completed authenticated exchange with each adjacent peer and let
route-specific backoff expire inside setup. Keep the roster fixed and periodic
repair disabled after sending. See `gossip_setup_requires_both_directions_at_each_bridge`
and `background_group_gossip_reaches_end_of_chain_without_sender_or_roster_changes`
in [group chain tests](../crates/mesh-talk-core/src/node/group_chain_tests.rs).

Give connection setup and capability negotiation their own bounded watchdog.
Start a progress deadline only after the required stalled operation is admitted,
and prove the competing work is still incomplete at that point. Release only
that work's barrier while retaining the stall. Measure cancellation separately
from setup and history progress; preserve each behavior's required bound.
An independent safety observer must also distinguish its pre-arm setup from
post-arm admission. Starting both deadlines when its thread is created lets slow
setup release the controlled gate before the asserted blockers enter. Keep each
phase bounded, begin its deadline at the corresponding handshake, and exercise
that transition with a controlled clock. The profile-rewrite retirement fixture
in `runtime_retirement_tests.rs` owns this observer regression. Install bounded
readiness and task-origin observers before starting producers: unchanged input
may never repeat an already completed transition. Arm blocking test gates after
bootstrap so observation cannot create a setup dependency cycle. The selected-source
and queued-source controls in `node/account_group/tests/` retain the real page,
live-child and settlement predicates rather than substituting aggregate status.
For a held Control page followed by Inventory recovery, cache the configured
listener proofs before the owner signs the initial Inventory. The Directory
includes member proofs, so replacing one at first contact can change the
signed head. Use the bounded [source fixture](../crates/mesh-talk-core/src/node/account_documents/tests.rs)
to finish pending Directory preparation and read back the signed document
before starting readers. The [selected-source Control
fixture](../crates/mesh-talk-core/src/node/account_group/tests/selected_source_control_latency.rs)
checks the external member's cached proof and compares the exact owner and
receiver metadata and name before and after the operation. Compare private
documents in memory and use fixed failure messages. CI captures panic output,
including the operands printed by equality assertions. Keep document keys,
names and revisions out of that output.
If the baseline is missing after role setup, request one receiver pull before the hold.
Republishing an unchanged head need not schedule another read.
An inbound-only source cannot converge a bidirectional union digest through
one-way reads. Keep the required receiver owners live during preparation, or
finish symmetric repair after all initial publications before measuring. Bind
partial-page proof to the measured publication, exact live request and validated
completion; startup pages cannot satisfy a later phase's continuation condition.
Post-login browser notice, retry and backup assertions first await the existing
[chat-shell readiness owner](../frontend/e2e/helpers/session.ts). Lazy startup
uses its existing platform budget; content and action assertions retain their
original behavior deadlines after that boundary.
Reapply that same readiness boundary after cold reload and sign-in, including
the [hidden-contact persistence scenario](../frontend/e2e/hidden-contacts.spec.ts);
readiness from the previous document cannot qualify the restarted chat shell.

Negative idle assertions must consume startup JoinSet results and retained wakes,
then invalidate the old idle marker when the target event is observed. Await the
owner's new idle boundary before counting admitted work; a retired worker or one
cooperative poll cannot certify that its parent handled the event. The
[account maintenance owner tests](../crates/mesh-talk-core/src/node/account_sync/local_maintenance.rs)
exercise the actual roster observation and post-event scheduling boundary.

A periodic probe can miss readiness between its last check and the deadline.
Use [R05](#r05-bounded-work-must-also-make-progress)'s waiter protocol to recheck
the actual condition on a transition, retaining the original deadline and bounded
fallback. A snapshot taken after timeout is diagnostic evidence, not success.
Separate dev-server transforms from interaction deadlines. For screenshot
staging, prepare only the encoder module on the test server. Keep the real
browser worker, clipboard gesture, image preview and original deadline.
Screenshot dismissal acceptance uses a browser-local MutationObserver under its
original five-second monotonic deadline, instead of driver-side count polling.
The [screenshot confirmation observer](../frontend/e2e/helpers/screenshot-confirmation.ts)
records actual timely DOM commits even when the driver consumes the result later.
Its real-browser controls in [screenshot scenarios](../frontend/e2e/screenshot-portable.spec.ts)
reject missing and late transitions, retain cleanup checks and preserve the crop,
clipboard and staging assertions. The canonical browser inventory selects this
control alongside both Retina viewport journeys.
An isolated DOM control retires its observers and timers before restoring real
application content for shared screenshot capture. A passing test on a blank
document is not meaningful visual evidence; retain the strict PNG rejection.
For a browser journey that reopens the application, compare the navigation
and view readiness spans in its trace with earlier cases in the same process.
The remaining journey budget can expire before the view assertion's own
deadline. When bounding process lifetime, check the [portable runner's](../scripts/evals/portable-runner.mjs)
actual shard discovery against the full inventory in [both tiers](../scripts/diagnostics/browser-eval-report.test.mjs).
Preserve the real second navigation, the original timeouts and every outcome.
A manual-recovery fixture must keep its provider failure active until the real
recovery gesture. One failed call does not hold an error state while automatic
timer or focus retries remain live. The [unread badge scenario](../frontend/e2e/unread-badge.spec.ts)
keeps those retries enabled, rejects synthetic recovery and requires the trusted
retry to write the current cleared count before retiring its controlled fault.

The metadata-hold and repair-body-hold controls in the
[opaque mailbox regressions](../crates/mesh-talk-core/src/node/opaque_relay/incremental_receive_tests.rs)
qualify separate setup and admitted repair cancellation: setup cannot consume the
progress budget, and that budget must still cancel actual owned work.

A storage fault fixture must fail the currently selected persistence owner and
observe that failure before asserting recovery. An unchanged cached proof is a
valid no-write result, so a disk fault must precede a genuinely new certified
identity or changed commit. The real UDP/cache fixture in
[desktop peer queries](../src-tauri/src/chat_commands/account.rs) warms the old
proof, preserves its no-write result, then injects a new signed proof and verifies
its exact identity after storage recovery. A hook on a neighboring journal
cannot certify the actual commit failed merely because both use the same logger.

A bounded positive observer may keep waiting on the owning API's explicit pending
state. Match only that state; storage, authorization and unexpected failures stay
fatal. Preserve the original deadline and exact outcome assertions. Prior readiness
is not a lease: live sibling attachment recovery can invalidate a canonical history
projection between polls. The existing `ready_history` owner in
[`node_tests.rs`](../crates/mesh-talk-core/src/node/node_tests.rs) preserves
`StaleCursor` as pending and distinguishes a ready empty history; its storage and
authorization controls remain fatal. Indexed queries on an acquired projection
can themselves become stale after a concurrent append; propagate those results
through the same pending-state classifier instead of unwrapping inside a match
guard. The [account self-control fixture](../crates/mesh-talk-core/src/node/channels/account_self_control.rs)
checks chat list visibility on both devices within the same public convergence
deadline as role and history. A ready list result must immediately match the
expected visibility, including after an ordinary departure.
The [channel sticker fixture](../crates/mesh-talk-core/src/node/sticker_media_tests.rs)
requires both members in the receiver's signed channel state before the send.
Observe this setup independently of offer arrival and verified byte recovery.
The [native contact-policy fixture](../src-tauri/src/contact_policy/native_mesh_tests.rs)
observes the member and departed roles before issuing each deletion command
once. A stale read can defer observation, but an IPC failure remains fatal.
If departure reports a stale projection, require current membership before
retrying within the same deadline. A current departed role prevents replay.
For contact hiding, [empty-contact expiry](../src-tauri/src/contact_policy/expiry.rs)
and [incoming delivery status](../src-tauri/src/owner_commands.rs), a signed
route alone cannot prove a working DM session. Reconcile an empty manifest
within the discovery deadline, verify expiry and status fixtures still have
no history, then send once and observe incoming history without a repair pull.
Query the exact received message ID and require no outgoing delivery claim.
Keep real checkpoint invalidation/reacquisition and automatic/manual
departure recovery controls alongside the linked-device reconnect and
classification tests.
The source's positive message observation uses the same pending-state owner;
source readiness and sibling delivery share the original delivery deadline.
Custody fixtures identify the exact outgoing body and sender through that owner:
source identification shares the existing holder-setup deadline or the already-offline
sibling-delivery deadline. A successful read while producers remain live is a
snapshot; retain its witnessed rows for the immediate assertion rather than
unwrapping a fresh read. Joined producer retirement is a different boundary.
Self-control Noise setup likewise waits for the source archive marker through
`StaleCursor` within its existing shared cold deadline, before measuring the action.
The [two-parent control fixture](../crates/mesh-talk-core/src/node/channels.rs)
also preserves the metadata publisher's precommit source guard: only its explicit `StaleCursor` can retry during the original setup
deadline. Keep revision conflicts, storage and authorization failures fatal, and
retain the later signed-value and unchanged-source/work assertions.
An authenticated completion describes its response epoch, not a permanently
frozen source. Exact metadata comparisons in the
[control-page fixtures](../crates/mesh-talk-core/src/node/account_documents/sync.rs)
own their controlled publication epochs under the
[protocol fixture contract](testing-feedback-loop.md#protocol-fixture-response-epochs);
retain separate live-provider mutation and re-comparison coverage.
Timeout diagnostics retain pending/error results instead of unwrapping another
history query and masking the primary failure.

### Connection state and fixture preconditions

To assert a failed request, trigger it while foreground reads can run.
A standby route can lack a live socket without a failed request. The
[native office fixture](../scripts/validation/pwa-native-office-fixture.mjs)
checks replies after custody settles and before opening connection settings.
Verify a saved key with an authorized chat read before enabling a route. Exercise
denial followed by a standby wake. A refusal must not raise network cost.
For browser captures, bound the wait for live transitions. Replaced animations
can leave a stale completion promise pending after the view has settled.

A stable cursor does not freeze the lifetime of queued mail. In
`services/public-post-office/custody.test.mjs`, shorten retention during peer
verification and compare the remote deadline. Revalidate the deadline and
consent immediately before dispatch, rebuilding stale proofs before retry.

Repeated file references can share a retry policy. In `conversationIntake.test.ts`,
interrupt the second occurrence and change the composer mode. Retire protection
only after the final pending occurrence has been handed off.

For a cached contact, establish fresh presence for the exact device before
testing an outbound handshake. Keep offline and cold-start phases free of
synthetic online state. When the peer must stay hidden, let it initiate the
connection to a visible listener and verify the receiver's roster stays empty.
Pair the [private sibling authentication test](../crates/mesh-talk-core/src/node/channel_account_maintenance.rs)
with the [offline dial rejection test](../crates/mesh-talk-core/src/node/privacy_routing.rs).

An offline fixture that needs prompt connection failure must own and observe
actual transport closure; reserving a TCP port does not guarantee refusal or
retire a pending dial. The [own-copy fixture](../crates/mesh-talk-core/src/node/delivery_runtime_tests.rs)
qualifies real accept-and-close behavior, joins its unavailable-endpoint owner,
then hands the same listener to the cold application without changing its
confirmation budget.

When an interaction opens a policy-bound channel during startup, exercise it
while the saved settings still differ from the runtime defaults. Let the
[settings owner](../src-tauri/src/settings.rs) finish the guarded policy change
before opening the channel. Verify that a concurrent lock, owner replacement
or newer revision still prevents disclosure.

A direct protocol fixture must own its cold-start preconditions. Starting every
background repair loop can negotiate or import the claimed first request before
the explicit operation and consume its transport capacity. Reuse the bounded
[inbound connection owner](../crates/mesh-talk-core/src/node/serving.rs) when the
scenario drives requests directly; keep full-host recovery tests separate. The
[certificate refresh fixture](../crates/mesh-talk-core/src/node/account_documents/tests.rs)
requires no prior sibling negotiation or imported custody key, then positively
witnesses its real explicit negotiation and durable projection. It commits its
baseline without fanout and explicitly drives each real sync/Have exchange before
observing custody. A passive observer cannot advance pending work when the
fixture deliberately has no autonomous recovery owner.
In `nonphysical_history_sibling_can_supply_a_read_only_zero_custody_report`,
the History receiver's startup pull can predate a signed absence. Once the
source has signed it and History is visible, request one receiver pull if the
views still differ. Require the exact shared report and verified count within
the original deadline. After installing the originals, observe the explicit
query's own authenticated reply separately from the published document. Only
an unanswered query allows the fixture's one retry. Wait for peer capacity
inside the original deadline before spending it. An authenticated absence
ends the query. Keep automatic propagation scenarios free of such pulls.
Manual requesters must also retain the normal reception scope and drain every
accepted conversation before pooled reuse; a DM-only callback cannot project
channel controls. The [reference message-action fixture](../crates/mesh-talk-core/src/node/account_group/tests/message_action_reference.rs)
retains authenticated public recall and reaction projection even when its
explicit pull receives the signed effect before competing peer fanout.

Check each executor's current support for the requested operation immediately
before each submission. A refresh can invalidate earlier observations while a
test waits for a public effect. The reference action fixture clears the first
author's cached support after adding a reaction. Before removing it, the fixture
requires authenticated support from both devices and requests at most one
pull for each missing capability. Keep the temporary override and submission
synchronous. Preserve the original receipt deadline.

For a single-shot permission assertion, complete the real signed-discovery cache
before starting the listener. Adding a peer to the live roster alone does not
stabilize the persisted proof revision observed by finite sync views. The
`joined_group_protocol_snapshot_is_stable_before_single_shot_sync` control runs
the actual cache owner at view capture and requires an unchanged revision;
the original full-host scenario retains group access and DM/call rejection.
Keep genuine authority-change invalidation intact rather than retrying over it.

A retained range continuation may legitimately keep a finite cut after an append.
An independent custody or legacy Have request must separately qualify source
freshness before using that same selection. A valid retained lease does not prove
that its answer includes a newly accepted record. Cover both boundaries together:
the original continuation stays valid, while a fresh custody query sees the append.

For separate live channel arrivals, wait for the receiver's callback and
match its event ID to stored history before sending the next message. Send
completion only guarantees local acceptance. Two decryptable messages in
one [receive preview](ARCHITECTURE.md#storage-replay-and-query-budgets) form
a catch-up batch. Keep the paired preview and terminal assertions in
`channel_checkpoint_budget_yield_preserves_live_and_catch_up_provenance`.

When a test asserts that deletion cancels a pending retry, keep the original
write failure active until deletion commits. Inject the fault at the operation
being retried so the deletion can still write. Then restore writes and exercise
recovery. The channel history regression
`channel_messages_are_forward_secret_and_history_comes_from_stores` covers
both conversation clearing and retention pruning.

Keep fixture validation at the narrow boundary it owns. A full-host scenario
whose only assertion concerns another test helper adds unrelated synchronization
and scheduling prerequisites without a product oracle. Reuse the real protocol
and business scenarios instead: [Wake authentication and recovery controls](../crates/mesh-talk-core/src/node/account_sync/selection_tests.rs)
own linked identity, revision deduplication and notification-driven convergence;
[custody scenarios](../crates/mesh-talk-core/src/node/account_documents/tests.rs)
own authenticated preparation, held-domain independence and durable custody.
Custody accounting preparation uses serial real channel-document requests on
inbound-only peers before autonomous workers start. A mutable whole-Optional or
Wake-settled snapshot is not a prerequisite for that accounting contract: it can
restart and create unrelated capacity contention while an observer waits. Remove
the global observer and its helper-only full-host tests; retain signed channel
floors, exact-peer capabilities and the real automatic custody/offline controls.
Qualify custody completion through the exact holder's durable reception witness. Durable ciphertext custody does not prove
that the independent plaintext projection is visible. Observe that projection
within the same existing functional deadline and retain unrelated protocol holds
through its business assertions. Preserve completed setup evidence for unchanged
peers and corpus; invalidate it before an actual topology withdrawal, rather than
discarding a completed comparison after reannouncing the same routes.
For `channel_custody_never_counts_sender_sibling_as_other_member`, retire the
initially offline holder and withdraw its route from both linked observers
before starting their workers. Initial document requests can compete with
the first message for the same sockets. Before sending, observe the first
successful terminal Control and Directory pages in each linked direction
within the channel setup deadline. Keep each completion even as another
pass begins. A duplicate from one peer cannot qualify the other. When a
fixture withholds the source Wake until the receiver imports the message,
the receiver can finish its initial History pull before the message exists.
Hold that peer's first automatic History request before socket admission
until the exact outgoing row is readable at the source. Include this read
in the original delivery deadline and keep the linked document workers
live. A local zero count can predate any signed report. Let the source
publish its first Wake after observing its signed report for the exact
event and sibling.
Require automatic import within the original deadline. After the returning
holder confirms, join the sibling's workers and withdraw its route before
the explicit policy and replay checks.
Concurrent background pulls can consume the same peer sockets or import the
asserted version on behalf of the explicit requester.
When a [simulated peer](../crates/mesh-talk-core/src/node/test_support.rs)
keeps its Node across a pause, release idle sockets before draining work.
An admitted exchange can still return an authenticated socket during drain.
Clear those returns after the old runtime exits and before handing the Node
back. The [pool regression](../crates/mesh-talk-core/src/node/session_pool_tests.rs)
holds a completed exchange across the first eviction and requires a new
authenticated connection on the next runtime.
Arm both Directory and custody holds before the first route is visible.
A startup comparison can finish before publication, so installing the custody
hold at send time can miss the only request. The held-directory custody and
reference self-control fixtures own these boundaries.
A best-effort retry turn can return `None` after deferral or an exchange error;
keep the existing recovery owner and functional convergence budget while
preserving shared-negative, journal-migration and distinct-member count oracles.
For retirement during file preparation, let the account worker reach the
preparation hook under its functional convergence budget, including normal
transfer backoff. Have the hook signal after closing admission and measure
drain from that close. The regression
`retired_file_copy_cannot_publish_a_prepared_managed_cache` must still reject
both published bytes and durable copy completion.
Do not add a clock switch solely to rescue a helper's self-test. Keep a loopback
business scenario focused on its named behavior. The member-invitation proof
ends after epoch delivery, pre-join isolation and role rejection. Existing
focused transfer/authority controls own ownership changes; the small two-node
departure proof owns actual offline pause/relaunch and retry of the original
signed event and parent cut. Do not chain unrelated controls and reconnection
requirements onto an already complete invitation scenario.

Use the desktop account-owned channel factory for the
[cloud archive command](../src-tauri/src/google_drive/command_tests.rs),
[follow-up IPC fixture](../src-tauri/src/reception_host/ipc_tests.rs) and
[silent join-history loopback](../crates/mesh-talk-core/src/node/join_history_tests.rs).
Assert the owner account before seeding content. Keep the real file, archive
and restart checks in the desktop regression. Local creation of a device-only
group authorizes background migration. It can invalidate a history read before
the follow-up command resolves the exact message, or change the invitation
proof between preparation and commit. Exercise that transition separately in
[`account_maintenance_rejects_inflight_legacy_invitation_after_migration`](../crates/mesh-talk-core/src/node/channel_account_maintenance.rs).
Require rejection without a grant, then verify that a fresh invitation remains
pending until acceptance.

A fixture with a live authoritative identity observer must not simulate account
replacement by changing only a derived UI store. A later valid backend observation
can restore that store. Keep the [startup browser proof](../frontend/e2e/theme-picker.spec.ts)
focused on startup and real logout/relogin; the [scoped pack](../frontend/src/store/packs.test.ts)
and [linked appearance](../frontend/src/lib/linkedDevices/appearance.test.ts) controls own
replacement and stale callbacks. A browser test of an actual account transition
must change its authoritative identity boundary consistently.

Keep a scheduling control's corpus at the protocol boundary it needs. The
[queued-source controls](../crates/mesh-talk-core/src/node/account_group/tests/selected_queued_source_control_latency.rs)
use a normal short partial page and retain strict result/checkpoint ordering;
separate real-protocol tests own full-page durability and replay. Qualify request
liveness before its cancellation trigger and the actual resumed owner before
admission. A cancellation-triggering publication need not leave the old request
alive after the publisher returns.
The queued A-side paired hold must bind the scheduler's actual `paid_resume`
dispatch to its exact live child task. Same-source foreground replacements can also carry
the resumed/protected trace labels; those labels cannot certify a paid parked
turn or trigger its before-B ordering assertion. Retain the classifier's negative
foreground control and the real queued Noise scenarios under core-account-group
validation. A cross-peer interrupted unpaired continuation retains its distinct
live/resumed/protected admission proof; it does not spend paired resume credit.

Keep browser lifecycle fixtures at the smallest valid corpus that exercises their
contract, with separate inventory coverage for full archives. The
[sticker removal fixture](../frontend/e2e/stickers.spec.ts) imports one unchanged
animated asset through the real ZIP path, verifies its sent bytes before and
after removal, and checks persisted removal after one cold navigation. Its
installation and panel scenarios retain the complete pack. Avoid a redundant
reload immediately before a helper that already navigates; preserve the scenario
deadline and the persistence assertion.

Browser device options express intent; they do not observe native input state.
Establish the required device mode through the browser's supported emulation
owner, then verify actual media queries and touch capabilities before measuring
responsive hit areas. Do not replace `matchMedia` with a JavaScript mock. The
[touch fixture](../frontend/e2e/touch-targets.spec.ts) exercises controlled native
state loss, actual CSS target sizes and a real tap through that same owner.
A negative control must observe the capability it removes; disabling touch does
not require every host to become hover-capable or shrink its CSS targets.

Before holding unrelated work in a full-host regression, observe the listener's
actual accept admission. Spawning a child is not proof it has been polled; work
in a scheduler-local slot may remain unavailable to other workers. Keep startup
readiness separate from the measured held-work progress condition.

### Bounded diagnostics and reproducible evidence

Record elapsed offsets before enforcing a timing budget so the first failed
attempt remains diagnosable. Keep the original trigger, last observation and
deadline. Validate ordering and emit only bounded fields. The
[foreground paint check](../scripts/validation/pwa-shell.mjs) and its
[report controls](../scripts/evals/run.test.mjs) exercise a slow frame,
an absent composer and malformed or contradictory timing evidence.

When extending sparse host work counters, check the [relay review reader](../scripts/diagnostics/relay-review.mjs)
against the emitting labels. Exercise a mixed success and failure window in
[its tests](../scripts/diagnostics/relay-review.test.mjs) so an omitted phase cannot
silently look like zero observations. Keep arbitrary log fields out of exports.
Reconcile exclusive owner counts against the aggregate before using a
window for attribution. Check the emitter's labels in the reader tests.
Exclude contradictory or duplicated counters from baseline rates and
keep lossy observations visible separately.
When introducing a subset, retain its parent and exercise an older window
that contains only the parent. Distinguish frame admission from a sent
reply, including absence of a requested bitmap and a bitmap with no hits.
Exercise `chunk_replies_require_an_inbound_map_and_do_not_count_as_requests`.

When projecting a document into a short UI summary, bound the source at
ingress, select the intended section, then apply the display budget to
complete items. Test a preamble longer than the entire display budget,
missing or ambiguous boundaries and a wrapped final item. The
[update notes owner](../src-tauri/src/updates/notes.rs) exercises these
cases against the release template. The [About panel tests](../frontend/src/features/chat/UpdatePanel.test.ts)
check that collapsing ordinary items keeps upgrade notices visible.

A deadlock regression must not hang its own runner: bound coordination, arrange
fixture release even when assertions fail, and use an isolated process with an
outer deadline when a synchronous lock cycle cannot be safely unwound. An async
timeout inside the blocked thread is not sufficient. Avoid port-selection races
and process-global fixtures that assume serial execution; respect the repository's
test environment and resource controls.
For an ephemeral UDP endpoint, let the real socket owner bind port zero and
report the selected port. A released reservation is not ownership; reusable
discovery sockets can silently share the selected port with another runtime.
Participant preparation owns the actual IPv4/IPv6 port, and
`runtime_zero_discovery_port_owns_a_reachable_assigned_endpoint` in
[routed runtime tests](../crates/mesh-talk-core/src/node/runtime_routed_tests.rs)
requires distinct assigned endpoints and a real signed discovery response.

Intentional cancellation and output-limit controls need an independent process
owner. Inheriting the real runner's owner marker can terminate the enclosing
validation instead of only the synthetic command. The
[process-owner fixture](../scripts/diagnostics/windows-process-owner.test.mjs)
checks both the retained output-limit failure and successful enclosing supervisor
through an actual nested execution. When an assertion parses a child test report,
select its reporter explicitly; terminal detection must not change the machine
contract between TAP and human-readable output.

Isolate disposable discovery identities as well as their storage. A shared
announcement can trigger real peers to publish profiles and persist records.
Use a separate discovery port across restarts and secondary relays. When testing
an installed relay, observe only its signed announcements on the shared group
without replying. The LAN fixture and `passive_relay_requires_signed_pinned_role_and_never_replies`
cover both sides of this boundary.

Executable process fixtures must copy their image and assert independent file
identity; a hard link aliases the live harness outside the child process owner.
The process-owner and release-reuse fixtures share bounded filesystem cleanup
after verified retirement, with a Windows held-image control that still rejects
a persistent lock and succeeds only after release.

Treat a lock-order suspicion, a reproduced bug and a passing regression as
different evidence. A stack sample or total suite duration alone does not prove
one test is deadlocked. Inspect the active operation, its duration and the actual
wait dependencies. Preserve required assertions when fixing flaky setup; do not
hide a failure with retries, larger sleeps, skipped tests or weaker selectors.

Saved-login verification controls must select a complete credential policy, including
failed-login cleanup and migration compensation. A mock that skips biometric reads
does not prove the OS will not ask to authorize a changed application binary. The
[desktop credential owner](../src-tauri/src/session_store.rs) and
[startup policy](../src-tauri/src/settings/startup.rs) keep convenience recovery away
from Keychain on success and failure. Their controls cover stale local passwords,
retired writes and locking during provider replacement; native acceptance additionally
requires two packaged builds with different code identities. Verify actual prompts,
not merely the absence of an explicit authentication call.

Validate documented bootstrap commands from a clean source checkout, without
ignored build assets or ambient global tools. Dependency setup must not compile
a consumer before its generated inputs exist. The [source build owner](operations/deployment-guide.md#gui-version-deployment)
and `standards-wiring.test.mjs` cover dependency preparation and local CLI dispatch;
real development launch and package generation remain separate acceptance evidence.

For a builder shared by independent npm installations, run each consumer with
only its declared dependencies available. The [public site builder](development/help-system.md#public-discovery-and-factual-accuracy)
uses `site-dependencies.test.mjs` to check the locked minifier. The Pages build
and frontend-only browser fixtures exercise module resolution in each direction.

On macOS, run [native updater tests](../src-tauri/src/updates/native.rs) through
the physical executable path. When a checkout shares a symlinked Cargo target,
set `CARGO_TARGET_DIR="$(realpath target)"` for the validation command. Tauri
rejects symlinked executable paths during installer preparation, before signature
verification. Keep that protection enabled. Check
`signed_updates_reject_tampering_relabelled_versions_and_untrusted_keys` and
`updates::native::native_https_tests::` with the same binary and target directory.

For native installation, verify the final user-facing launcher entry, bundle
identity and icon after replacement; a directly launched binary can hide stale
shortcuts or duplicate legacy identities. Structural signature validity also
does not establish entitlement authorization at process launch. A feature whose
availability depends on bundled native resources must be exercised through the
standard packaging entry point. A separately assembled fixture can pass while
ordinary downloads omit the feature. The [macOS icon owner](features/customization-packs.md#built-in-defaults-on-macos)
requires the common Tauri hook, complete launcher/plug-in resources and matching
native/updater kit identity; `macos-icon-package.test.mjs` and the release asset
fixtures reject signed hosts that omit the kit. The
[macOS installation owner](operations/deployment-guide.md#installing-and-verifying-the-macos-app) requires
recoverable replacement, actual installed launch and package comparison. Repair
only qualified stale records while preserving unrelated launcher data and layout;
keep real target-machine evidence separate from build or mocked IPC results.

Dependency preparation needs its own deadline inside the job envelope and
retained phase diagnostics before any test starts. A library's per-socket timeout
or internal retries do not bound lock waits, flowing transfers, extraction and
retirement. The [UI command owner](../scripts/ci/ui-runner.mjs) records pinned
installer/browser provenance and separate bounded setup logs; its real child
controls in `ui-runner.test.mjs` require cancellation/timeout retirement and reject
uncertain cleanup. Standalone process fixtures must clear an inherited outer
process-group ownership marker in their own child environment. Nested execution
intentionally retains its lease until that outer owner retires; a fixture that
keeps the outer test runner alive cannot also await its retirement. Exercise the
fixture CLI through the real outer stage, as Health does, without changing the
parent environment or weakening production nested ownership.
Keep browser-catalog provenance fixtures independent of installed system packages:
on Linux the pinned installer's `--with-deps --dry-run` audits package availability
and can fail before an otherwise valid catalog check. Retain `--with-deps` in
actual installation and its command-contract test.
Missing historical logs cannot identify the stalled phase;
a successful dry run proves argument/provenance handling, not hosted availability.

Record the tested source, command, environment, count and outcome. Reassess
consumers after merging new callers or changing a shared helper. Execute the
existing affected plan's consumer selections, including standalone stores; a
manually narrowed owner suite does not establish the complete affected gate.
Static scans,
passing unit tests and browser IPC mocks do not establish native OS behavior or
the absence of every deadlock. Cancelled, interrupted, empty and unavailable runs
remain distinct from passes. Completed individual commands do not turn a cancelled
parent run into a passing full gate. Verification collectors must release cancelled workflows while still rejecting
upstream failures. An unconditional collector can retain a cancelled candidate
and block its replacement in the concurrency group. The
[CI maintenance guide](ci-maintenance.md) owns this scheduling rule;
[merge-queue regressions](../scripts/diagnostics/merge-queue.test.mjs) exercise
eligibility after failure and ineligibility after cancellation. A skipped job
may satisfy a required check. Defer work under a distinct draft name and test
promotion, conversion back to draft and reruns of the same commit. Validate
the [protected apps and queue suites](../scripts/diagnostics/required-checks.test.mjs)
against the actual queue head. Follow the
[validation protocol](testing-feedback-loop.md#validation-stages-and-agent-responsibilities)
and keep unresolved native, cross-platform and stress obligations explicit.

An empty selector output can mean its producer never finished. Check the
producer result before interpreting that output or requesting native runners.
Keep the required failure visible on a cheaper runner. Start a dependent
matrix only after its build succeeds, as in the
[Windows checks](../scripts/diagnostics/ci-latency.test.mjs).
An unexpanded skipped matrix records that consumers never started. Preserve
that distinction when deciding whether to retry an unallocated producer.
The [PR recovery tests](../scripts/diagnostics/pr-first-failure.test.mjs)
and [manual main recovery tests](../scripts/diagnostics/main-first-failure.test.mjs)
require the same provider evidence for a lost macOS archive and reject
conflicting execution records. Preserve each workflow's separate trigger
and source checks.

Bounded subprocess output discovery must fail on truncation, not infer an empty
patch from a saturated buffer. Size Git diff transport for the supported source
boundary and exercise a real committed patch above the default buffer. Accepted
source promotion requires the existing exact main-push evidence owner plus live
source revalidation, not a local reference, PR-only green status or a coverage
threshold waiver. The [CI maintenance owner](ci-maintenance.md#synchronizing-an-accepted-main-source-into-dev),
`patch-coverage.test.mjs` and `pr-main-promotion.test.mjs` own these controls.

For result reuse, trace the tools called by every retained diagnostic and
collector on both the fresh and reused paths. Compare coverage inputs per
producer before comparing percentages. Exercise missing and malformed inputs
and require fresh execution when evidence cannot be verified. For paginated
job history, exercise later pages and reject a truncated history even if each
required job appears once. A later page can change which attempt is authoritative.
The [archive tests](../scripts/diagnostics/windows-coverage.test.mjs) cover
this check for Linux and macOS. The
[workflow checks](../scripts/diagnostics/ci-latency.test.mjs) and
[coverage transfer tests](../scripts/diagnostics/verified-desktop-ui.test.mjs)
cover these dependencies.

For CI measurements, distinguish the latest reported verdict from the execution
that produced it. A partial rerun can give an old job a new ID. Check execution
identity within the same workflow run before adding runner time. A copied
skip can carry a synthetic start later than its completion. A confirmed
wait without a runner can extend elapsed time without adding execution.
The [timing report](../scripts/diagnostics/ci-timing-report.test.mjs)
and [latency report](../scripts/diagnostics/validation-latency.test.mjs)
exercise overlapping pages, repeated executions and ambiguous intervals.

Dependency verification scope must bind identity to the actual tested merge and
consumer boundary, not only a bot author or version label. Independently revalidate
reduced profiles and require every selected producer's terminal success. External
coverage publication is a separate permission boundary from test execution; never
make missing bot credentials look like a product regression. The
[CI maintenance owner](ci-maintenance.md#dependabot-development-acceptance) and
`ci-docs-scope.test.mjs` / `ci-latency.test.mjs` own exact-source, mixed/native,
lockfile and failed/cancelled/missing-result controls.

Native failure evidence must include the actual release logger, not only captured
stdout. The [native capture owner](../scripts/diagnostics/native-capture.mjs) reads
bounded private file-log tails only after child retirement, preserves the original
failure when diagnostics are unavailable and rejects linked paths. Its filesystem
controls retain quotas, current-log priority and cutoff redaction. A responsive
failure screenshot or generic IPC timeout alone cannot identify a backend lock or
startup error; keep missing evidence distinct from a confirmed mechanism.

## Review record

For applicable risks, make these answers reviewable in the PR or task result:

- **Owner and invariant:** which implementation and authoritative rule apply?
- **Risks:** which rule IDs apply, and what reachable failure path was checked?
- **Progress and lifetime:** what can wait, what stays available, and who owns work
  after cancellation, retirement or retry?
- **Commit and authority:** what becomes durable, what invalidates permission,
  and how are stale or partially completed effects handled?
- **Evidence:** which regression/scenario exercised the boundary on which source,
  and what actually passed, failed or remained unverified?

Use concrete paths, operations and assertions. “Thread safe,” “handles errors,”
“tests pass” and checked boxes without evidence are not sufficient explanations.
For a nonapplicable risk, a short reason is enough; do not manufacture tests or
ceremonial reports for unrelated concerns.

## Keep the guide useful as defects are found

The author of a confirmed defect fix owns the corresponding guidance update;
the reviewer checks it alongside the regression and owning contract. Follow the
[requirement maintenance loop](testing-feedback-loop.md#maintaining-standards-across-requirements).

1. Identify the missing general decision, not just the incident's file or symptom.
   Strengthen an existing rule when it already covers the mechanism.
2. Add a new stable rule ID only for a distinct, reusable failure pattern. Include
   **trigger, failure mechanism, required approach, authoritative owner and
   observable regression evidence**. Add its route to the selection table.
3. Update the owning implementation/guide and affected `validation.json` selectors,
   consumers or scenarios when needed. A prose reminder cannot replace the test
   or make an unselected regression part of future checks.
4. Maintain example links when code moves; update rule references when rules merge
   or retire. Do not silently reuse an ID for a different meaning. Remove obsolete
   advice rather than appending conflicting exceptions or dated status updates.

Keep this a compact set of reusable decisions. Do not add test-count histories,
commit diaries, machine-specific commands or a parallel copy of feature contracts.
Unconfirmed suspicions belong in an issue or ignored investigation notes. This
guide supports engineering judgment and executable validation; it cannot make
unreviewed generated code reliable by itself.

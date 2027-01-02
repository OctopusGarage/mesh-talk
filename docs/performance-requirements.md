# Performance requirements

Read this before changing background work, synchronization, storage, caches or UI
state. Mesh Talk should cost little while waiting, load data when needed and stay
bounded as history grows. This guide owns cross-cutting performance requirements;
[module ownership](architecture/module-boundaries.md), [network budgets](network-design-reference.md#8-resource-budgets-compatibility-and-performance)
and [reliability rules](ai-coding-reliability.md) own their implementation contracts.

## Bound recovery after scoped changes

Group repair may wait up to 25 ms behind an ordinary caller when shared
capacity remains. Keep the peer deadline, release the turn before dialing
and defer immediately on saturation. Exercise both paths with the paused
clock in `session_pool::tests`. A new download demand generation with work
still pending may advance one receive pass to 500 ms. Resume normal backoff
after that pass. Empty queues retain the five-minute repair interval.
Check `participant_runtime_tests` and the three-second stalled-relay photo
test. Neither path starts another worker or adds an idle timer.

When an invalidated group is absent from both the prior list and the first
readable result, or that read fails, coalesce one recheck per drain. Join
queued work or wait 250 ms on the shared deadline owner. Keep the 256-key
limit and four member readers. Session retirement and personal invalidation
supersede the recheck. Never schedule it for deletion of a known row or idle
full refresh. See `channelRefresh.test.ts`.

For an Appearance read with History, Attachments and Contacts off, a full
peer socket budget may delay the first V2 dial by up to two seconds within
the existing five-second negotiation. Release all dial permits before
waiting. Use the same admission owner as Wake. The scheduler retains one
500 ms retry per preference-only cursor after local pressure. A second
denial waits five seconds. A successful page, route replacement or policy
change restores the allowance. Bulk history keeps immediate peer denial.
The `preference_only_history_` tests cover release and saturation without
an extra worker, socket or idle timer.

For a mixed first page with no known digest, use the existing connection
to send each enabled preference once before archive selection. Keep one
snapshot for the combined digest. Preserve the unchanged-digest shortcut,
continuation rules, page deadline and history backoff. A failed archive
must not schedule an additional preference pull.

For the dedicated Directory cursor, a v4 transport close before the first
header permits one more page turn after 250 ms on the existing worker deadline.
A second close retains the five-minute compatibility cooldown. A successful
page restores the allowance. No extra idle work, worker or timer is needed.

For a directed sibling refresh during a queued document comparison, resume
the saved page no earlier than its existing deadline and coalesce
demand into at most one follow-up pass. Keep the same worker and queue entry.
Completion, policy replacement or loss of certification retires the
pending refresh.
The [queued Wake regression](../crates/mesh-talk-core/src/node/account_sync/document_comparison_tests.rs)
checks three requests during one deferral, two completed passes and an
empty queue without periodic repair.

On the Optional cursor, a DM control cooldown still suppresses the custody
probe for an unproven peer. For a device with authenticated GroupControl
support, retain the ordinary custody page in that sweep. Keep the existing
single 250 ms retry and five-minute backoff for custody itself. See the
[document retry contract](network-design-reference.md#person-presence-contract).

## Preserve interactive send and receive capacity

Keep the [TCP reservations](network-design-reference.md#8-resource-budgets-compatibility-and-performance)
available throughout startup, catch-up, idle and active use. Background work
cannot borrow them while the window is hidden. Classify each operation at its
trigger. Carry immediate priority through direct and relay alternatives without
promoting later repair, attachment traffic or unrelated work on the same peer.

For a newly accepted chat message in a group of at most five members,
order the existing recipient list by current presence, keeping ties stable.
Retain every offline recipient. Start the next mailbox publication on
completion or after a two-second wait, with at most two active per message.
That wait overlaps slow requests without resetting their network deadlines.
Reuse normal socket admission and each recipient's sequential office choices.
Cancellation drops both futures and the wait. This adds no startup work,
idle poll, retry queue or persistent state. The `live_channel_relay_`
tests cover the concurrency limit, presence expiry and independent encrypted
delivery when another recipient's request stalls or fails.

For overlapping small-group sends, give the previous publication for the
same group and full device identity up to two seconds to finish before
dialing. Keep at most 32 weak turn references per node and four waiters per
turn. Overflow or timeout uses ordinary admission. A waiter holds no TCP
permit, upload view or store guard. Cancellation releases its place and the
last participant drops the turn. Reclaim dead references on registration.
Keep the four history views and their unfinished-work protection unchanged.
Test a five-message burst and check the final message after sending stops.
Measure exact arrival separately from the eventual number of office holders.

For phone directory identity checks, run at most two challenges concurrently
with a three-second network timeout per host. Share the batch guard with
certificate groups. Stop taking hosts on dialog close, directory replacement,
lock, loss of visibility or disconnection. No startup probe, idle timer or
persistent result is needed. Exercise an unavailable office alongside a
verified desktop in the enrollment fixture.

For explicit device pairing, hold authentication admission for the exact
endpoint past two seconds. The queued request must consume no TCP capacity
or code attempt. Require one authenticated exchange after release. Under
sustained contention the wait is bounded by the route's authentication
budget plus two seconds, inside the existing 20-second dial and 25-second
pairing limits. General calls and account negotiation keep their original
wait. No work starts at launch or idle. Cancellation and timeout drop the
waiter without scheduling a retry.

For a sibling Wake, start the publisher between timer ticks with a reachable
certified sibling. Require sender admission on the first poll and retirement
on cancellation. Use the existing two senders and a single five-minute
repair interval without a duplicate startup tick.
Hold all four peer sockets and release one after the first local rejection.
Require the original revision's authenticated reply
without a second publication. Under sustained pressure, the single wait ends
at two seconds within the five-second exchange. The two existing senders
hold no global TCP or authentication permits while waiting. Cancellation
drops the wait. Startup and idle add no task, scan or recurring timer.

For a live direct payload under same-device pressure, check that waiting
uses no global TCP permits. Exercise cancellation, unrelated device activity,
the two-second limit and one matching release with four sockets occupied.
The wait ends with its caller and adds no periodic work at startup or idle.
After expiry, park one exact retry in the existing ready map. Reuse the
active delivery cadence without holding a worker, a socket or a materialized
payload during backoff. Exercise sustained saturation, a competing relay
wake and the return to ordinary repair after the single retry.

Test both direct and relayed group messages with common capacity occupied.
Hold an authenticated member after its first sync frame. Require exact relay
custody before releasing that member, and verify the stalled member has no
copy credit. Independently check the receiving node's direct content event
and durable mailbox import. Measure decryption and UI visibility separately
from relay acceptance. A passing timeout guard alone gives no latency percentile.

For a deferred Control page, occupy all four peer sockets after negotiating
v7. On the next eligible turn, verify that the first admitted request uses
v7 with the saved cursor and both digests. Local pressure requires no extra
capability round trip, worker or idle timer. Keep the original retry schedule.

For a cross-peer [Control replacement](network-design-reference.md#g-linking-and-ongoing-account-synchronization),
verify that only the interrupted background resume shares the first 250 ms
deadline. A second refusal must leave that peer eligible during the longer
backoff. Check that explicit selection can still proceed and that the
replacement state retires on admission, remote failure or identity loss.

Exercise new account-group operations through their journal executor as
well as the ordinary channel send entry. A retry or reopened journal must
not regain a spent live admission. Test repeated local contention through
the ceiling, a route change and progress. Include waits that defer before
socket allocation when evaluating useful progress.

For group operation preflight and journal recovery, reconstruct the saved
causal cut only when validating that operation. Fetch each distinct ancestor
once per validation. The indexed reader shares one retirement lookup within a
same-conversation page of at most 16 verified events. End the page after
ciphertext and parent IDs reach 256 KiB, allowing the last body to cross
the threshold. Check 33 small events in three guards and three scope queries,
plus an empty cut with zero guards, in
`causal_parents_page_a_chain_and_reject_stale_or_incomplete_views`.
The projection still retains the exact ancestor set for this operation.
No idle scan, persisted cache or extra retry is needed.

For settled group operation publication, take one guard for the paired
source revisions. For committed files in the existing 16-result limit,
use one additional guard per owner for headers, suppression and recalls.
Keep exact indexed lookups and release each owner before the next. No
file page is needed for text alone. Discard all page buffers after computing
the input. This adds no startup scan or idle schedule. Exercise
`settled_publication_batches_file_inputs_and_rechecks_each_key` with
four committed files and independent suppression changes. The guard
budget drops from 14 to four while each file still gets three point checks.
Count SQL executions separately. Each mark owner runs one indexed SELECT
per nonempty page, with one EXISTS column per slot. At 16 files the two
owners issue two statements instead of 32. Cache only SQL text for the
eight power-of-two widths through 128 keys, rebind every slot and discard
answers after use. Verify padding, duplicates, scope and live changes in
`event_mark_pages_rebind_keys_and_recheck_each_owner`.

On an unchanged ordinary group operation head, spend at most two additional
indexed locator lookups around a due verified body read to qualify one regular
file. Release the index guard before checking the file. Retain its locator
revision, size, modification time and Unix file identity where available in
the existing 128-entry process-local publication map. Startup, eviction and
missing evidence use the original read path. No extra timer or persisted
state is needed. At each five-minute check one matching observation can skip
the payload. An ambiguous, missing or changed file requires a real read.
A metadata match cannot postpone the full check due thirty minutes after
verification. Silent damage preserving all observed metadata may wait until
that check on the next publication turn. Direct reads always verify bytes.
Legacy heads keep their five-minute body check. Exercise
`settled_operation_file_checks_skip_bodies_but_expiry_and_loss_force_repair`
for five forced stable checks after qualification (five body reads down to
zero), direct access, expiry and loss. Exercise
`operation_file_check_reopens_same_length_damage_and_retries_failed_writes`
for replacement and retry after a failed repair.

For a due full check of an exact previously verified operation head,
materialize the live projection as usual. When it still matches,
read the durable blob once through the authenticated media reader. Check
the full length and content hash without accumulating an old frame in
memory. On success renew that qualification. On failure leave
repair due and use the ordinary replacement path. New or changed heads,
eviction, missing verification and reopen keep their normal decode paths.
In `operation_repair_checks_every_chunk_without_buffering_the_old_head`,
exercise a 400 KiB payload plus a short tail and count the full reads,
including retries. Explicit document reads still return the entire body.
This saves temporary memory and old frame decoding, with no reduction
in required repair bytes, added cache, startup scan or timer.

For each legacy group departure projection, visit the existing child links
once and look up only entries whose parent names that group. No links means
zero entry lookups. The journal guard covers link and child checks and
selects the latest 16 source results. Release it before rotating the
eight-request window by parent nonce. Pending requests share the journal's
128-intent limit. Keep the signed-head check and repair even on an empty
projection. No new index, timer or replay pass is needed. Exercise
`legacy_leave_projection_skips_unlinked_history_and_preserves_both_windows`
and `unchanged_local_operation_publication_does_not_repeat_signature_verification`.

For an exact file offer, check device-local suppression and recall together
in one read of the current profile. Keep both indexed point predicates live
during custody retries and original chunk export. Retain no result across
checks and schedule no idle or startup work. Exercise both marks and a
different host in `group_file_warm_offer_rechecks_both_local_marks_in_one_read`.
For a group offer, read these marks and current visibility under one
profile guard. A withdrawn offer must decode zero channel states.
For a visible local offer with a matching peer proof, capture the two reducer
rows under this guard only on a page miss. Keep the state body behind source
and recall checks. Decode outside the guard and revalidate the exact
publication on the last [member page](#current-channel-membership-reads).
Exercise page hits, lost publication and one member page in
`visible_projection_shares_capture_and_rechecks_the_published_row`.
Eight warm custody checks must use at most 104 database read guards and
still read all eight manifest bodies in
`group_file_attempt_rechecks_bytes_without_redecoding_unchanged_chunk_manifests`.

Automatic reaction summaries pace pending preparation across all batches
of one demand. Start at 8 ms and double to 160 ms, leave native admission
free between pages and recheck ownership before continuing. Under immediate
pending responses allow at most 12 reads in the first second. Inspecting
one message remains independently actionable. This bounds request rate,
not the number of turns required to prepare a large history.

Once schema and source indexes are ready, a new selected reaction target may
write bounded query pages but must publish zero source wakes. Reopening a
ready page with no cleanup pending must perform zero writes and leave cached
statements valid. Retain the 64 active queries and one bounded cleanup step
per request. Verify a real reaction removal invalidates the result and wakes
receivers with `reaction_query_writes_stay_local_and_real_appends_wake_receivers`.

Bound empty probes as well as hydrated rows. A reaction target scan may visit
eight physical aliases in one turn. Stop at the first source page, even when
filtering removes every row, and save one revision-checked cursor. On the
64-target empty fixture, allow at most 22 device DM calls and 30 account DM
calls including preparation and output. Exercise the last target and both
sides of a batch boundary with
`empty_reaction_targets_share_bounded_turns_and_preserve_account_documents`.
The empty channel fixture retains its ten-call ceiling.

Selected history and direct reaction continuations resolve file aliases once
per page of up to 64 requested IDs. Count zero binding reads for empty input,
one for 64 IDs and three for 129. Preserve input order, repeated targets and
foreign-conversation misses. Load no identity bodies for this translation.
A new request must see a late identity import. Exercise
`selected_logical_ids_batch_each_page_and_see_late_alias_imports`.
This bounds metadata reads per call. The number of IPC requests, verified
recall checks and background synchronization have separate budgets.

Exercise a restored profile with slow peers, busy file transfers, channel
recovery and mailbox history. Saturate common capacity before sending. Require
four immediate sends, two mailbox retrievals and two inbound admissions without
releasing background leases. Verify cancellation, stale route rejection,
successful background resumption and return to idle. Count unresolved and
timed-out requests alongside successful samples. Report actual pending work,
socket occupancy, disk bytes, CPU and visibility over the entire window.
A retry loop with no useful progress fails the quiet workload criterion.

For healthy routes, investigate p95 local admission above 50 ms, durable local
acceptance above 100 ms, LAN receipt above 500 ms or relayed receipt above two
seconds. Measure each separately. These are investigation thresholds, not
network guarantees. Include queueing and authentication in the trace. A
post-office hold cannot stand in for recipient confirmation. Investigate
shared storage locks, executor saturation and bandwidth if socket admission
is prompt but delivery still stalls. Bound history scans by page and work
turn, reuse unchanged verified results and defer unchanged failures through
the existing retry owner. Never add a polling loop to reclaim capacity.

For repeated network observations, keep one lazy 32-byte membership digest
per live channel state. Include the genesis owner and every public key pair,
including pending invitations. Discard the digest on member replacement,
addition, departure or genesis change. A restored checkpoint starts cold.
An unchanged observation must neither copy nor sort the roster again.
Exercise `established_digest_tracks_full_keys_and_genesis_across_projection_changes`.
Always observe current storage, policy and proof owners independently.

When checking out an exact ready history upload, keep both source stamps
and activation. Validate the participant and captured order together once
after checkout. The settled fixture uses six connection reads, including
both pairs of stamp observations. Exercise
`ready_history_upload_owner_retirement_reuses_exact_principal_selection`.

On return and on exclusive checkout, a complete local history plan can
also survive a proven unrelated directory update. Check the original
binding with both source observations before activating the selection.
Repeat the exact stamp after activation and validate the live order and
participant before using the plan. Never transfer remote acknowledgements
or priority between offices. Keep interrupted cursors on their own path.
In `ready_history_retention_rechecks_only_unrelated_device_refreshes`,
alternate eight updates across return and checkout. Require the original
selection, six checkout reads, nine reads through readiness, no rebuilt
rows and no commits on each pass. Reject a gap of 33 changes. In
`history_publication_relay_eviction_reuses_the_exact_ready_selection`,
rotate six offices through four hot slots. The fifth and sixth use the
same local identities, including across a rename. Verify each new office
still checks and stores every previously uploaded wrapper.

After extending eight records to nine and evicting the original publisher,
allow nine ID rows and zero rebuilt selection rows at the next office.
Binding the extension spends zero additional reads. Reject a mismatched
cutoff after a concurrent append. Check
`history_publication_reuses_the_extended_selection_after_relay_eviction`
and `history_publication_extension_rejects_a_stamp_from_a_racing_append`.
For an old target outside the 64-entry hint, permit one cold preparation
for 128 records and zero additional preparation rows during the first
six-scope rotation. Check each remote target independently in
`incremental_mailbox_six_scope_rotation_stays_metadata_and_network_quiet`.
Cancellation still releases the lease and temporary view.

Validate the participant view once before and once after each history upload
preparation step. Keep the captured logical order check at both boundaries
and compare policy and source observations across the work.
With known control revisions, require two authority observations per
selection step, including the one that finishes preparation. The outgoing
export remains a separate phase. When a cold index first publishes its
control revisions, check the unchanged source before accepting readiness.
Exercise `history_preparation_checks_authority_twice_after_control_backfill`.

Each validation of a ready history upload should acquire the shared database connection once
for the view, published order, network authority and file scope revisions.
A delivery stamp can change without changing that conversation. For 32
unchanged upload resumptions, require 32 live validations and 32 additional
connection reads to compare the finite view's source binding (formerly 128
reads in total). Only a changed binding requires opening a replacement
view and reading its logical order. Capture both under that comparison guard.
For an already prepared history page, use three shared connection reads.
Check the participant before and after reading the export cursor and ranks
together. A missing or unfinished cursor must prevent publication. The
ordinary range inventory keeps its separate preparation path.
Do not carry a guard or assume unchanged authority across a network wait.
Exercise
`ready_history_upload_id_pages_do_not_rewrite_terminal_export_progress`.
Only the repository's committed view facts can be shared between upload
ID, membership, body and rank reads. On the same leased connection and
unchanged MAIN version, eight repetitions of all four reads must execute
zero additional scope queries. For each exact upload lookup, read the
live selection owner and outgoing flag in one statement. Recheck on every
call, including after scratch-only updates. A missing or retired selection
returns a stale cursor even when the requested ID is absent. A new required protocol
capability invalidates the old view even when the requested row is absent.
For both body paths, match the actual conversation and revalidate the
leased view while the retained header row is open, before copying a body.
Never reuse this result for an unrelated event or an ordinary lookup.
Exercise `upload_body_revalidates_its_exact_scope_under_the_header_cursor`.
Exercise `upload_pages_share_committed_facts_but_recheck_selection_and_capabilities`.

For a bounded event read, require one live scope query even when the body
fits. A clock-ordered page of eight events needs zero extra point header
queries and two visibility checks, at page binding and inside its first
admitted row. Check the stored length and budget before each body copy.
Both network export orders allow one header lookup per candidate requiring
byte admission. A full page must leave the next body unread. Exercise
`bounded_selected_body_and_kind_count_admit_before_blob_fetch`,
`byte_limited_body_prefix_and_zero_budgets_never_fetch_the_tail` and
`network_cursor_binding_and_budget_preflight_precede_body_fetch`.
These are SQL execution counts within existing connection guards.
No new startup work, idle wake or retained state is needed.

When a safe append invalidates both the view check and the published
order, use the current conversation metadata read during capability
validation under the same committed source and guard. Across 16 checks
allow one scope lookup and no standalone metadata lookup. A warm view
with a cold order still needs fresh metadata. Exercise withdrawal,
rebuild and retirement in
`published_generation_observes_committed_source_and_retirement`.

Use one indexed statement per selected event, file author or cache charge.
Each read needs an active permit and a live row for the exact selection,
owner and domain. A retired view must fail even for a missing event. A
missing charge must never count as zero. Registering an author needs only
an idempotent insert. Eight park and checkout cycles with all three reads
allow eight standalone ownership checks at checkout and none in the
point reads, with no writes or recompilations of a retained control statement.
Exercise `parked_selection_preserves_active_capacity_owner_and_quiet_checkout`
and `empty_selection_cleanup_preserves_cached_read_plans`.

A partial range preparation on either side validates its view once on entry
and checks the resulting observation and policy again after preparation.
An ordered repair page on a completed export validates before and after
reading. Exercise `range_preparation_reuses_entry_check_and_revalidates_after_work`
including retirement after a successful read. Even an adapter without
range support must validate the view once before declining preparation.
A revoked view fails before fallback, with no custody probe. Exercise
`default_range_preparation_validates_once_even_without_range_support`.
At the end of a forward range turn, check the owned participant view once
to read the ordered cursor and offer the same view for retention. Move the
checkpoint into the view without copying its pending IDs. A stale checkpoint
must still fail the turn unless accepted records invalidated the view.
Recheck authority on the next checkout, including before reverse transfer.
Exercise `range_partial_preparation_survives_reconnection` with and without
an ordered cursor, and with privacy revoked before and after parking.
With a ready selection, constructing a three-page index over 96 IDs requires
two live view checks for the source and three for the receiver (including its
metadata read). Bound the synchronous turn with entry and exit checks. Keep
selection ownership and finite-cut checks on each SQL page. A standalone
inventory or have page still needs its own entry and exit checks. Never
reuse the turn's validation across a yield or a network wait.
For a history sync stamp, take two independent observations of the conversation
binding, authority and file revisions. Share one guard within each observation.
Keep runtime checks outside the guard and reject a cold control index.
Exercise `participant_history_sync_stamp_is_metadata_only_and_exact` on cold
and warm bindings, unrelated appends, local changes and retirement.
A fresh receipt binding must invalidate its own control view and leave an
unrelated prepared or in-progress view usable without another selection.
Keep up to 32 process-local revision entries. On overflow invalidate all
views, as for changed replacements and rebindings. Equal bindings stay
quiet. Check `participant_network_control_publication_invalidates_view_opened_after_privacy_bump`
and `node::delivery_store::control_index_tests::`. Keep the full receipt
revision in the persisted history fingerprint.

For a scalar fingerprint probe, copy the candidate from the existing
128-entry projection cache by full principal and direction. With no candidate,
eight probes require zero stamps and zero database guards. The fallback
qualifies a view independently. For a candidate, release the lock before
calculating one complete current stamp. A mismatch, missing
binding or cold index cannot authorize a hit. Eight warm probes require
eight stamps and 16 database reads, with no new timer or stored state.
When returning metadata from the ready finite view itself, validate the
view on every call. Eight repeat admissions of the same stamp add zero
production stamp reads. Release the projection lock before qualifying a
new entry. Keep the test-only diagnostic stamp separate from this budget.
Exercise `participant_probe_metadata_rejects_cold_and_appended_finite_views`
and `participant_probe_metadata_loopback_reuses_without_selection_commits`.
An independent checkout may reuse a scope validated by the preceding
history stamp under the same committed version, repository and conversation.
Check the epoch, retirement status, wire capabilities and logical order.
A busy hint or an uncommitted transaction takes the live path. After an
unrelated append require one scope query across the stamp and validation in
`network_validation_reuses_only_the_current_history_scope`.
For a bound session checking out an unchanged, complete ordinary range,
compute one exact history stamp after activation and validate the participant
once. Share that stamp only within this synchronous checkout. A fallback
observation cannot replace it. Requalify after resuming a changed cut and
never store checkout evidence on a parked selection. Exercise
`range_source_reuses_qualified_index_after_ordinary_append`.
For an independent request with an unchanged ready selection, checkout
takes two exact history stamps bracketing one participant check under a
single synchronous store lease. Each stamp retains both independent
observations. Recheck after validation even if the finite view permits an
append. Keep partial or obsolete cuts on the fresh preparation path. Exercise
`independent_custody_refreshes_retained_range_cut_after_incoming_append`.

While preparing or serving a participant view, alternate an unrelated
known device's signed name and nonzero port. Require zero restarts from
those updates, with one runtime revision per directory and no new reads,
tasks or timers. The full history stamp must still change. New devices,
role changes even if immediately reversed, and account rehomes must reject
old views. Exercise
`participant_network_proof_rehome_invalidates_without_source_mutation`.
Count view rejections separately from directory writes and empty group
pages. One update can affect multiple views.

Keep the directory revision paired with its exact stamp on the existing
64 prepared selections and 128 scalar cache entries. A finite view with
a known stamp owns one boxed pair and updates it in place. Scalar entries
keep it inline. This requires no independent timer, stored index or extra
database observation. On a changed stamp, check at most 32 committed
proof changes and compare the entire original stamp with only its directory
revision restored. A gap, either endpoint, new binding, role change,
policy edit or append cannot qualify as an unrelated refresh. An exclusive
ordinary checkout may adopt the new stamp before its usual live checks.
Never promote a partial selection.
For a scalar probe, copy the candidate before validation and advance only
the same entry without replacing newer metadata or changing FIFO order.
Exercise `participant_probe_metadata_rechecks_only_proven_unrelated_refreshes`
over 35 successive updates with two reads and zero commits per hit. An
unobserved 33-update gap requires a miss. In the signed availability
loopback alternate populated and empty windows across eight name or
port updates. Keep the unchanged 12-read budget and zero write commits
for each warm reply. These are connection visits, independent of the
desktop physical read budget.

For export reuse, first check for an actual prepared answer. An absent
answer needs one live validation and zero metadata stamps. A candidate
needs one exact stamp with two source observations followed by one live
validation before the prepared selection is used. Release the plan mutex
before either operation. Keep Have binding, later page checks and
independent checkout validation. Exercise
`participant_export_reuse_checks_only_completed_plans_and_revalidates_authority`.
For signed file requests, qualify a cached empty-Have plan under the same
store lease as independent checkout. Its final stamp supplies the two
observations for export reuse. Keep both live participant checks. An
unchanged node-owned selection takes seven connection reads through plan
qualification, including activation. For a window containing any local row,
the fresh-store availability loopback requires 12 connection reads, two exact
stamps and five live checks per warm request. Keep the post-send live check. Return only the original selection to a vacant slot
within the existing cache limits. Never cache the answer or schedule a
refresh. Exercise `ready_file_export_shares_only_the_final_checkout_stamp`,
`signed_availability_loopback_reuses_the_export_on_fresh_stores` and
`returned_file_export_rechecks_appends_and_preserves_a_newer_checkout`.
A signed file availability request reads up to 32 consecutive sequence
slots in one repository read, preserving gaps and per-event outgoing
authority. Check the participant once before selection. Release the storage
and store guards before the session performs the final live check, including
an absent result. Keep the separate checks on actual chunk export.
For a prepared participant, read at most one offer row for scope presence
under the same authority guard. A cached revision still requires the live
probe. The published file book may retain one positive file key with that
revision pair for the next chunk request's preliminary check only. Require
the live owner, matching file, MAIN version and writer epoch. An unavailable
stamp, a changed source or a busy cache falls back to reading the row.
Discard the key with the pair or on a failed or negative probe. There is
no timer, startup scan, stored bitmap or negative cache. Two unchanged
warm loopback requests, one empty and one populated, must each execute
one offer query each. Ordinary file scope queries always read the live row.

For a signed availability window, share the preflight connection with one
indexed existence probe for the exact domain, file, author and sequence range.
If no row exists and the committed source stays fixed through cutoff capture,
the fresh-store loopback takes four connection reads and zero selection
writes. Check the cut and live offer during authority capture, then check
the view separately before and after sending. A fresh empty cut has no
reusable export stamp.
Only the repository's existing history binding can skip the retirement
query. In `chunk_window_reads_sparse_outgoing_headers_once_and_rechecks_retirement`,
opening and validating three empty ranges in the same unchanged file costs
at most one scope query. Require a live range probe per request and reject
a new empty cut immediately when retirement starts.
An uncertain source or any row, even one excluded by policy, requires ordinary
outgoing selection. After a body export the connection can remember one file
key until the next availability request or disconnect. A match uses ordinary
selection directly, avoiding the extra probe during continuous transfer.
A miss, cancellation or lost hint cannot grant access or replay a response.

Selection itself takes two reads for the bitmap and four for a chunk body
including its own final check. No answer survives the request. After live
validation, an unchanged source needs zero further scope queries for either
a populated or an empty selection. Keep both range queries free of scans,
sorts and recompilation. Recheck selection retirement, changed outgoing flags
and a new destructive epoch even for a missing chunk. Exercise
`signed_availability_empty_cut_rechecks_policy_storage_and_new_chunks` for
changes between requests, including restoration after storage failure.
Exercise
`participant_network_chunk_export_checks_live_offers_and_fails_closed`,
`participant_network_chunk_bitmap_requires_one_admission_and_a_final_live_check`,
`chunk_window_reads_sparse_outgoing_headers_once_and_rechecks_retirement`
and `exact_chunk_lookup_requires_outgoing_authority`.
During ranked history preparation, a stable committed source and logical
order job should cost one scope validation across repeated reads of a view.
Keep only the last successful check on the leased view. Revalidate on a
changed job, connection or source, or when a committed version is unavailable.
Check each rank against its requested cutoff and keep recipient policy live.
Exercise `rank_header_reuse_rechecks_finite_cutoff_and_current_order` with
a warm view, a mismatched job and removal of the current order.
When resuming before a warm suffix, trim both cached ends of the run.
Keep at most one indexed query between them. A cold first rank followed
by 31 cached ranks costs one header fetch. Validate cutoffs in visit order
and reject a gap before a known higher rank.
For the legacy membership prepass, read up to 32 consecutive ordinary headers
under one guard, bounded by the remaining row, byte and finite order allowances.
Stop at the first membership, ownership, acceptance or departure event and
process it individually. Charge skipped headers to the turn. Keep per-event
authorization in the subsequent selection pass. Exercise
`rank_header_run_charges_one_guard_and_stops_before_control_work` and
`participant_network_future_run_obeys_bytes_rows_and_membership_boundary`.
If the legacy reducer excludes content after departure, removal or dissolution,
use the same limits and check its skip rule on each header. Stop at the first
required control. The same regression covers 40 excluded rows in four guards
with constrained budgets, without parent reads, and retains acceptance.
Public selection can read up to 32 consecutive content headers per guard
within the same rank, row and byte limits. Content includes messages, edits,
deletions, reactions, read markers, profiles and file manifests. Only lengths
96 through 608 can pass the strict receipt decoder. Verify this with
`receipt_wire_length_prefilter_covers_every_strict_envelope_size`.
For either public or private selection, inspect at most eight candidate
prefixes per guard. Charge 40 bytes plus 32 bytes per parent even on reuse.
Stop before a matching marker, any other kind, a wider candidate or an
insufficient budget. Resume the marker through full authenticated body and
receipt checks. Never advance a parent or admit the marker on length alone.
The existing 256 ranked slots may each exclude one static marker on the
same committed database version, job and rank. The additional bounded
metadata costs at most 8 KiB on 64-bit hosts. Never retain body bytes or
SQLite row locations. Live policy, retirement and cutoff checks still apply.
In `participant_network_future_run_obeys_bytes_rows_and_membership_boundary`,
eight ordinary short records previously took 16 read guards and eight row
lookups. Require one guard and zero separate row lookups on a fresh rank
scan and an unchanged repeat. A header cached without classification may
need a fresh row lookup. Also check 30 ordinary rows in three guards under
changing budgets, a deferred prefix and a marker after a negative prefix.
Outside the legacy prepass, non-public selection reads up to 16 consecutive
content rows with at most one parent each under one guard. Reserve one
edge and its 64 bytes per row before admission. Charge actual edges and all
examined rows, including rejections. Stop before matching receipt markers, skipped
legacy rows, other kinds and wider graphs. A single row keeps the resumable
first-parent page path. Apply order, cutoff and selection ownership checks on
every run. Release the guard before applying policy in rank order. A child may
depend only on a persisted or already accepted parent. Discard the run before
returning. Exercise `rank_header_and_first_parent_page_share_one_guard_with_live_selection`
and `participant_network_future_run_obeys_bytes_rows_and_membership_boundary`.
For a non-closing Modern run, load historical authorization facts under one
additional source guard with at most 16 event IDs on the stack. Each candidate
still costs one indexed lookup. Skip unreachable parent chains. A parent denied
by that lookup can have up to 15 children already checked in the same run.
Reapply parent acceptance in order before admitting any child.
`participant_network_modern_page_keeps_parent_and_authority_fences` requires
two read guards for eight eligible rows and one for an unreachable run.
Group eight to sixteen ordinary headers into one parent statement. For
eight or more reachable IDs, issue one historical permission statement.
Both plans drive exact key searches from at most sixteen input slots and
skip unused slots. The parent query stops after seventeen results so
an extra edge cannot disappear at the limit. Keep scalar queries for
shorter inputs and for resumable or receipt-specific work. Check statement
runs and query plans separately from guard counts and physical disk reads.
After warming the view, 128 parent page reads must add zero scope queries
on an unchanged version. Check current selection ownership, retirement,
pending edges and receipt membership every time. Exercise
`parent_pages_reuse_view_checks_but_observe_membership_and_retirement`.
For channel custody scheduling, reuse only the two message and manifest
maxima for the same committed source and exact list of at most 16 groups.
Replace the prior list on a miss. Larger lists retain global invalidation
and cold indexes retain source fallback. Keep the global revisions intact.
In `idle_resource_kind_metadata_terminal_is_read_only_and_appends_advance`,
16 unchanged observations must add zero VM steps to the scoped kind lookup.
An admitted observation still enters the database guard to verify the version.
In `settled_channel_custody_waits_for_semantic_change_instead_of_three_second_scan`,
16 same-proof heartbeats across known routes must admit zero projection
reads before the deadline. Recheck on a new route, changed proof or message.
Retain one deadline per roster identity until the next snapshot or shutdown.
Dropping a fully reclaimed participant selection must emit zero maintenance
or network wakes. Share one 512-row retirement allowance across tables and
leave a continuation when another view or a partial page remains. Cover the
last row, startup migration and cancellation with
`participant_selection_retirement_shares_one_limit_across_all_tables`,
`legacy_and_runtime_selection_retirement_share_one_allowance` and
`selection_retirement_wakes_local_cleanup_without_network_source_change`.

For ranked headers, both parent membership checks and retention checks
in selection batches, run
`selection_lookup_plans_reuse_indexed_statements` against analyzed tables.
Changing the bound rank, child or cutoff must incur zero SQLite reprepares, retain
indexed searches and return the correct row without a temporary sort.
Do not retain membership results across policy changes.
In the same transaction as the selection rows, receipts and cursor, verify
retention for 8 to 16 input slots per statement. Use scalar queries for
shorter tails. Check the domain, conversation and exclusive commit cutoff for
each slot, including repeated IDs. A 128-row turn must use eight retention
statements and zero scalar checks. This still performs 128 indexed lookups.
Exercise `selection_retention_checks_are_bounded_and_preserve_the_resume_point`
for a failed second page and retry. In the same fixture, 128 new selection
rows use 16 insert statements, each binding eight rows with independent
flags and ranks. A turn with a partial eight-row group uses the scalar
insert throughout. Reuse the receipt statement within the transaction and
charge only new rows and receipts. The 128 rows and 64 new receipts with
a shorter cursor require 194 SQLite changes
instead of 385. Count the charge update and cursor once each. Repeating
the batch with the same cursor requires zero changes. A new receipt for
an existing row requires two changes. These are runtime scratch changes.
Measure disk traffic separately.

When neither parent closure applies, stream at most the lesser of the
row budget and the byte budget divided by 64. Use scalar lookups for
budgets below eight rows. A 16-row page with room
to observe the end requires one ranked scan and one flag update in place
of 17 rank lookups and 16 updates. Count these two statements separately
from validation and cursor publication. Change only differing flags in
the visited rank interval of the current selection. Check sparse ranks,
a short byte budget, malformed data, a second selection and a full final
page in `independent_export_bounds_sparse_ranks_and_publishes_only_validated_flags`.
No new timer, retained page or startup scan is needed.

For parent closure, prepare the next-rank and flag-update
statements once. Prepare the parent query only if a candidate needs closure.
Release all three before the selection authorizer changes. Stream parent
edges in order and preserve the edge cursor on a full page. Verify statement
reuse, error rollback and resumption in
`export_reuses_statements_and_resumes_at_each_parent`.

Scalar channel authority lookups reuse one parameterized statement in the
connection cache.
Each lookup checks the current source under the same guard. Exercise a miss,
a subsequent insert and a stale revision in
`legacy_member_pages_preserve_sparse_facts_and_source_guards`.
For a control, device binding, revocation existence check or grant origin,
check the source once for the answer, including a memory hit or miss. A
modern group without legacy candidates needs one source check and no origin
scan for its legacy closing basis. A qualifying omitted departure shares
one scan for genesis and later origins. Each indexed origin or revocation
page checks its own source, seeks by account and exclusive key, and returns
at most 64 grants. Inspect one extra row for existence only. End even a full
terminal page without scheduling an empty read. Keep graph predicates on
their separate one-fact budget.

The `channel_account_authority::facts::tests` fixtures require five source
checks for five probes and eight guards for 512 grants. With another 512
keys preceding the target account, a one-grant page at the head or tail
must take fewer than 150 SQLite VM steps and no sort. Verify stale sources,
empty and exact pages, and corruption immediately after a page boundary.
These are per-query limits. Measure idle wake frequency separately.

While preparing legacy membership, read up to eight grant revocations and
eight distinct member lifetimes per source guard. Page these sets independently.
For each full group of four grants run one statement with four indexed
revocation seeks. Use scalar lookups for a shorter tail. Seventeen grants
require four batched statements and one scalar statement. No statement may
scan the table or sort the page.
Seventeen grants with seventeen lifetimes or with no lifetimes require three
guards. Reject malformed revocation facts and stale sources without trusting
partial results.

Use one fresh group membership projection to authorize the requesting device
and filter a binding transition page. A settled join history retry checks
local membership against its own projection. Keep source checks before
publication and restore fresh authority on the next page or retry. Count
restores with `binding_transition_page_restores_one_current_projection_per_request`
and `join_history_retry_without_live_offers_reads_no_historical_bodies`.
For both one and 80 retained messages, allow one additional database
read after membership restoration on a settled retry. Check the account,
current publication, replay revision, control rank and cached send decision
under that guard. An absent publication, pending replay or changed account
generation must fail closed. Exercise
`channel_hot_source_queries_reuse_prepared_vms_and_read_fresh_state`.

When requesting binding transitions, stop at the first eligible shared
group in ID order. With 128 eligible groups, require one membership check
per choice. If no group qualifies, check each candidate at most once.
Exercise `binding_rotation_checks_only_until_a_live_member_and_scopes_the_page_cursor`.

After the local recovery owner parks, three queued metadata changes for
one removed group and one change during dispatch must yield two targeted
turns and two history sweeps. No additional timer or self-notification
is needed. Exercise
`local_channel_owner_consumes_metadata_once_and_keeps_changes_during_work`
and `local_channel_owner_notify_advances_local_work_without_restarting_held_remote`.

Group mailbox discovery skips the roster entirely without candidate devices.
Filter exact device key pairs before deriving IDs or copying recipients.
While iterating the roster, check account acceptance directly in its
accepted set. Derive at most one ID per matching device and never rescan
the roster for each member. Preserve order and legacy invitation behavior
with `recipient_filter_preserves_roster_order_and_account_acceptance`.
Use the same single pass for channel information, group presence and
recovery. Derive each matching device ID once and look up its acceptance
in the current roster. Information snapshots include pending device rows.
Recovery excludes them even in legacy groups. A targeted retry filters by
both device keys before deriving IDs. Check the roster regression above and
`group_recovery_route_scope_coalesces_and_keeps_fresh_group_work` for
coalesced route changes, mixed keys and pending invites. Check isolated retries in
`early_retry_only_contacts_the_failed_member_of_a_mixed_group`.

Resolve the remaining candidates in one shared membership pass.
When ordinary DM intake already covers both device keys, keep the initial
projection and pending-repair checks. For a group with every candidate
covered by the current DM selection, require zero further projection
restores over six unchanged discoveries. Keep at most 64 group IDs per
node (2 KiB of IDs) under the same work stamp for five minutes from the
first check. Hits never extend that deadline. Recheck missing or changed
evidence, any uncovered device and stale membership. Verify expiry in
`covered_mailbox_groups_expire_from_the_original_check`.
Skip the second membership lookup
for that device. Require zero additional state restorations in the covered
one-group case and one after DM eligibility is removed in
`mailbox_discovery_reuses_dm_coverage_but_keeps_pending_group_repair`.
With no eligible peers, read no current group states.
With one distinct candidate in each of two current groups, restore two
states even with duplicate announcements. A stale group must not suppress
proven peers or establish watch coverage. Exercise
`mailbox_discovery_keeps_current_groups_when_another_projection_is_stale`
and `batch_membership_checks_distinct_device_keys_with_one_checkpoint_read`.

After complete watched mailbox coverage, a change for one of 64 otherwise
stable peers should schedule one peer exchange. Keep at most one bounded
mapping per watch, drop it with the watch, and retain the five-minute full
repair deadline. Measure full and delta passes separately from message delivery.
At the one-second local repair deadline, use one nonblocking source check
and zero SQL. A completed watch covering that source needs no additional
drain. In-flight drains retain at most one follow-up. Exercise busy, stale
and covered epochs in
`local_repair_preserves_only_watches_covering_the_committed_source`.
For repeated revision changes to the same peer set under the same source,
allow one second from rearming after a delta. Spend no socket, drain slot,
SQL callback or extra task on this wait. Keep only the existing observation.
Verify immediate first and changed-peer wakes, a retained notification,
local invalidation and the absolute repair deadline with
`repeated_watch_delta_keeps_the_pending_tokens_and_fixed_deadline` and
`watch_deltas_preserve_scope_owners_and_never_extend_full_repair`.
Keep at most one temporary index and revision per scope during a delta,
up to 64 pairs. An advance needs one nonblocking source fence per pass,
zero additional SQL and no new request, timer or persistent state. In
`modern_relay_receive_folds_consumed_revision_and_wakes_for_next_arrival`,
append again between WAIT and the first delta request. Require one delta
for both revisions, no repeat through the pacing interval and prompt
delivery of the next message. Measure `drain_watch_consumed` per scope.
Compare `drain_watch_paced`, `drain_watch_covered`, `drain_delta` and mailbox
callbacks over complete desktop windows. Record added receive latency
separately from the reduction in preparation work.

On disconnect from a negotiated watch, keep the next ordinary full pass.
A successful replacement can avoid the remaining repeated full passes
during the 30-second cooldown. Spend at most one existing receive interval
rearming, with no extra timer, worker, scope map or startup work. Drop partial
coverage on interruption and clear recovery on cancellation. Exercise
`disconnected_watch_requires_full_coverage_and_one_valid_reply_before_reuse`
and `modern_relay_receive_rearms_after_disconnect_and_catches_gap_arrival`.
Measure watch errors and full passes separately. Aggregate errors alone
cannot identify retryable disconnects or establish disk savings.

### Message time disclosure

Use the existing 256-ID account status projection and at most eight verified
destination times per message. Only the open disclosure can request a single
local status refresh and an indexed save time for an existing file path.
Dismissal drops the view and ignores stale replies. No timer, network fetch,
startup history scan or idle subscription is added for time details. Bound
save times by the same 500 local download paths and phone times by the last
32 session rows. Exercise `account_dm_mailbox_retry_`, the native download
receipt test and the delivery footer disclosure tests. Real device latency
under large history loads remains a native measurement.

### Participant mailbox and DM recovery

When preparing a local profile for delivery, reuse the avatar owner's
signed projection for the same account, revision and avatar bytes. Preserve
a newer projection and sign the card's avatar during repair of an older
or conflicting projection. Repeated publications must perform zero extra
avatar signatures on a hit, including after reopen. Exercise
`publication_avatar_reuses_exact_projection_and_repairs_conflicts` and
`unchanged_profile_publication_reuses_retained_events_across_retries_and_reopen`.
This saves preparation work independently of retained event lookup.

Direct profile delivery must establish the authenticated route before
loading the signed card and avatar projection for transmission. Each failed
dial must fetch and decode zero retained bodies during the direct attempt.
Keep durable preparation and relay recovery independent. With no eligible
pair, reconcile on the unused channel. After a failed push, discard the
channel before compatibility fallback. Exercise
`unavailable_profile_route_skips_retained_bodies` and
`setting_an_avatar_propagates_to_a_peer_account_over_loopback`.

When receive checkpoints prevent another outgoing checkpoint, repeat
attempts on the same committed profile revision must not rescan all 512
rows. Keep one count and byte total. Verify renewed admission after
capacity changes with `publication_refusal_scans_once_until_capacity_changes`
and compare [checkpoint counters](ARCHITECTURE.md#operational-logging-and-diagnostic-exports)
against measured desktop reads. A missing row alone does not prove pressure.

Exercise runtime rotation with all four history owners occupied and both
queues full (128 completions and 64 continuations). A refused admission must
consume neither hint. On success the requested head moves to its owner before
the victim fills that slot. A second eviction before first use must
preserve the original cursor within the same capacity. Exercise
`full_publication_queues_reclaim_the_requested_scope_before_retirement`.

When another completed publication would evict a primary hint, consult
reserve usage and at most one exact key under the current read guard.
Prefer an available reserve slot, including a replacement that fits both
limits. With 511 receive cursors and two alternating mailboxes, require
zero repeat custody probes and zero history rows after clearing runtime
state. Exercise `publication_rotation_uses_spare_reserve_before_replaying_history`.

After primary refusal, bound sealed send-only completions to a separate
128-row, 2 MiB FIFO on encrypted disk. Open reads scalar usage only. A repeat
with unchanged authority and the same qualified remote should select zero
history rows after losing the runtime cache. Exercise
`completed_publication_skips_history_after_cold_lookup_with_full_receive_store`,
`publication_reserve_reopens_and_reclaims_only_its_own_fifo` and
`publication_reserve_move_rolls_back_on_accounting_failure`. Compare first
population writes, restart reads and settled writes independently.
Use one connection guard for a primary lookup and any reserve fallback.
A same-size replacement changes one payload row per bucket and an identical
retry changes zero rows. Exercise
`publication_lookup_uses_one_guard_for_both_buckets` and
`same_size_replacements_touch_only_payloads_and_keep_usage_exact`.
Count guard entries, SQL row changes and physical writes separately. A guard
can execute several statements and a row change does not predict disk bytes.

Targeted delivery races at most two uploads. With a preferred public transfer,
a fresh zero-hop introduction takes the remaining initial LAN slot. Keep the
other candidates in ranked fallback order. After custody, allow only the
already scheduled priority transfer to finish. Allow up to three seconds
for the preferred public upload. Otherwise allow the introducing office
750 ms unless a recent successful measurement warrants up to three seconds.
The delivery task owns that timeout and drops it on cancellation. Startup and
idle require no new work. With paused time,
`relay_custody_preserves_only_an_inflight_origin_for_a_bounded_turn`
checks 10 ms custody, 200 ms and 1,500 ms origin completion, stalled
origins ending at 760 ms and 3,010 ms, and zero new uploads after success.
`origin_grace_ignores_failures_and_stale_observations` excludes penalties
and expired samples. This bounds scheduling overhead
under the test clock and gives no physical-network latency guarantee.
After account confirmation a relay hold cancels the retry deadline for that
copy. Preserve its existing bounded completion reference for the device's
own receipt. Add no timer or new persisted record type. Exercise
`account_dm_mailbox_retry_keeps_second_receipt_after_first_device_confirms`
and `targeted_relay_rank_balances_origin_distance_and_responsiveness`.

For a cold federated publication, check at most one explicit target against
the ready selection before dispatching older rows. Reuse the same connection
and keep at most one additional inner/outer pair for this exchange. No timer,
idle work or persisted cursor is added. In
`federated_target_precedes_cold_history_without_advancing_the_prefix`,
the requested tail of 33 records arrives first and the next settled pass
uses fewer than ten frames. The cancellation fixture retains all 19 records
after resuming. These are order and completeness checks, not WAN timings.

For budgeted recovery, charge an early probe once across consecutive
qualified continuations for the same target. Keep at most one target ID per
pending dispatch, with no additional queue or wake. In
`account_budget_resumes_without_repeating_the_same_priority_probe`, split
51 rows over four streams. Require both distinct targets to go first once,
all 51 ordinary checks in order and a separate final custody check.

For modern incremental history, the background group control worker
shares two rolling 30-second limits
across member devices, both mailbox generations, office changes and retries.
Admit at most four pages worth of selected IDs (64) and separately reserve
at most 64 pre-upload history HAVE probes. Reserve a whole pipeline or segmented
pair before sending. A failed attempt consumes its reservation. Keep at
most 128 monotonic admission times, one retry deadline and the time of the
last acknowledged upload. Reuse the
existing scheduler. No timer runs for an empty worker. Count explicit
targeted sends separately. The legacy full exchange and identity controls
are separate from these incremental history checks. A new upload requires a
durable acknowledgement per part. It uses the same opcode but confirms a
write and does not spend a second existence probe. Verify the exact four
responses for two missing parts in
`control_history_budget_reserves_one_pair_for_cold_and_cached_segment_repairs`.
At startup and after 30 seconds without an acknowledged history upload,
each background worker queue allows up to 32 selections and 32 probes.
Only an actual upload acknowledgement enables four pages for that queue
for the next 30 seconds. A positive existence check, failed upload, route
change or retry cannot extend this allowance. Keep all prior admissions on
both transitions. A held backlog can take twice as many windows to visit.
Verify 71 already held items across 32, 32, 7 and 0 probes, and the same
size history needing writes across 64, 7 and 0 in
`control_history_budget_paces_held_rows_but_keeps_upload_capacity`.
Exercise expiry with both lanes still above 32 in
`control_history_budget_repair_expires_without_resetting_either_lane`.
Use the limit at the proposed release time. Do not coalesce across a rate
drop or block a new attempt after a sibling upload frees a full page of
capacity. Check both transitions in
`control_history_budget_keeps_a_usable_release_before_the_repair_deadline`.

For a long contiguous traversal, reduce the selection allowance to one
16-row page per rolling 30 seconds after two full repair allowances (128
acknowledged ranks). This allows four quiet windows at the initial rate.
Apply the lower allowance only to full nonterminal pages without a priority
target. Use the validated prefix of the current order and the existing
selection queue. Keep the probe allowance for segmented rows and reserve
the entire batch. No additional timer, cache, database read or startup
work is needed. A successful upload still opens the 64-row repair window.
In `control_history_budget_visits_a_long_held_prefix_once`, require 183
distinct confirmations over 32, 32, 32, 32, 16, 16 and 23 probes, followed
by zero. Count all metadata visits, including refused pages. On a ready,
unchanged, fully outgoing selection require 183 visits in total. Reading
the next page before checking capacity took 279 visits and 476 database
read guards. Preflight reduced this fixture to 458 guards without changing
the confirmations. The final seven fit alongside a full page. This costs one extra
30-second wait compared with six windows at the initial rate. Exercise
staggered release, full probe pairs and accelerated repair in
`control_history_budget_paces_only_long_dense_continuations`.

Check the same allowance across groups sharing a worker. After eight
full nonterminal dense pages finish without uploads, admit a full
continuation only when it fits the one-page selection limit, even for a
short prefix. The first page retains the normal allowance. Count only
completed recovery pages outside a repair burst. Keep one saturating
count and its last progress time per worker. An acknowledged upload
clears the count immediately. Forget it lazily after 90 seconds without
another such page, longer than the two-window group wait. No group
identifiers, new wake, extra read or persisted evidence are needed.
In `control_history_budget_paces_sustained_held_pages_across_groups`,
share one worker across three independent 71-row histories. Require
32, 32, 7 and 0 probes for the first two and 16, 16, 16, 23 and 0 for
the third. Accept one extra 30-second wait for that history. Check
metadata visits, distinct confirmations, independent workers, expiry
and upload recovery. The first two loopback histories each used 185
read guards across all turns. The third used 192, with 44 on its first
turn instead of 79. The extra stream costs seven more guards over the
whole traversal. These are fixture counts, not physical reads. Sparse
rows, first pages and other work still use their own allowances.

For a single quiet account or control history, allow one 16-row middle
page per minute after 256 contiguous acknowledgements. Only a refused
preview after progress on this stream can delay that group by one extra
30-second window beyond the shared release. Require more than 32 ranks
left, no writes on the stream and no upload by the worker in the last
60 seconds. Keep one flag on the refused attempt. Other groups can spend
the available capacity. A new revision or route can preempt the wait.
The rule adds no timer, scan, per-row state or startup work. Keep the
usual retry for a concurrent failure or other unfinished work.
In `control_history_budget_parks_only_held_background_continuations`,
visit all 311 held ranks once, with extra waits after 256 and 272.
The final 23 keep the usual pace. This costs 60 seconds of additional
scheduled delay in that fixture. It does not reduce the total evidence
needed for completion or impose a process-wide I/O limit.

After a worker acknowledges 16 consecutive full pages without an upload,
space ordinary middle-page reservations at least 60 seconds apart, even
when groups alternate. Require a prior prefix and more than 32 remaining
ranks including the next page. In
`control_history_budget_spaces_middle_pages_across_rotating_held_groups`,
30 attempts at 30-second intervals admit 15 pages (240 IDs instead of
480) in steady state. This can double catch-up time for that portion of
the backlog. Keep one volatile deadline per worker and no additional
timer. Preserve first pages, explicit targets, sparse work, short tails
and the independent probe lane. Clear the deadline on an acknowledged
upload. Inactivity clears the count as above. Measure actual connections
and physical reads separately.
When two groups pass preflight before either reserves a middle page,
the second attempt can hit both limits. Keep the existing 60-second
deadline for that continuation. A 30-second retry would still be
ineligible. Do not extend the shared release, add timers or delay
a concurrent direct retry. In
`control_history_budget_combines_simultaneous_middle_page_limits`,
admit a fresh first page at 30 seconds and the queued middle page at
60 seconds on the same worker. This bounds one scheduling race and
does not establish its frequency in live traffic.

At saturation, a denied dense page of 16 on the account
or control path can combine later releases up to the current allowance. Require
space in the order and an existing release no later than 500 ms after the
first. Skip this adjustment on active priority targets, sparse pages,
short tails, profiles, file dispatch and probe refusals.
`control_history_budget_coalesces_only_whole_nearby_pages_at_saturation`
covers the 500/501 ms boundary, competing workers and partial capacity.
`control_history_budget_resumes_nearby_dense_pages_on_one_stream` staggers
four pages by 150 ms under a paused clock. After refusal a single retry
must check all 64 wrappers in order. This tests scheduling, not wall-clock
network speed. Measure checkouts, progress and transport failures separately.
Verify sliding expiry and interrupted
continuation with `control_history_budget_` and
`sparse_history_publication_reuses_only_acknowledged_selections`.
In the latter, advance the local epoch by dropping an unrelated conversation,
append one event, then cancel after loading the checkpoint and before the
first remote page. Require zero repeated HAVE requests for the 48 previously
dispatched events, delivery of the append and a fresh explicit target check.
When a probe reservation fails, compute the release for both the rejected
batch and the unfinished page using the existing admission times. Add no
timer or reservation. In `control_history_budget_waits_`, stagger the two
expirations by one second. With 40 of 55 dense ranks confirmed, eight
released slots cover the old suffix but the next page selects 15 IDs.
Require no reconnect until that page fits, without a sizing query.
A completed page needs no new selection credit. In the loopback case,
require 40, 15 and zero probes with no repeated confirmed wrapper.
These are local admission bounds. Measure time to catch up separately
for long histories, especially across churn and slow routes.

In `profile_republish_relay_churn_preserves_direct_completions`, 32 relay
roster changes after direct success for 16 devices must select zero repeat
targets. Require only the startup revision read across eight relay changes
in `profile_publisher_relay_only_wakes_skip_revision_reads`. Keep the same
live-recipient bound. Verify pending work, relay recovery and policy changes
with `profile_republish_relay_change_reopens_only_dependent_work`.
Exercise the real indexed pair in
`profile_publisher_relay_only_retries_keep_the_prepared_contact_pair`.
After one successful preparation, eight relay changes for the same recipient
must admit eight retries with zero additional event body fetches or decodes
during preparation (formerly 24 of each). An uncached preparation can
read the card twice, once as the avatar parent, and the avatar once. Check the original
300-second limit at admission, even after waiting for a slot. Require
fresh preparation for status and history-only work, changed policy or
recipient and expired evidence. See
`profile_publisher_relay_replacement_rechecks_status_history_and_queued_age`.
These counts exclude delivery, maintenance and operating-system reads.

After verified direct delivery, replay a heartbeat, authentication of the
same socket and four cycles of office introduction and withdrawal in
`profile_publisher_direct_delivery_survives_redundant_routes`. Require zero
revision refreshes, repeat targets and synchronous database read guards
across those ten observations (formerly nine, nine and 81). Adding a real
listener must admit work immediately. In
`profile_publisher_new_listener_retries_without_rereading_the_contact_pair`,
eight signed port changes must replace the attempt eight times with zero
extra body fetches or decodes during preparation (formerly 24 of each).
Keep the original five-minute limit. In
`profile_owner_dependency_cache_inputs_persist_without_heartbeat_work`,
require quiet maintenance for redundant sources and persistence for a
signed rename, changed port or additional address. Measure the share of
each trigger on the installed app separately using the profile owner counts.

In `discovery_snapshot_keeps_direct_display_durable_across_relay_refreshes`,
eight alternating relay and direct observations of conflicting names at the
same certified endpoint must cause zero further proof file replacements
after the initial direct save. Require a subsequent direct rename to survive
reopen. Keep at most one source and socket address alongside each live
announcement, discarded with it. No timer or stored address is added.
Exercise expiry, invalid input, route rollback and port reuse in
`relayed_display_yields_only_to_the_current_fresh_direct_proof`.

Require the same zero-replacement bound for eight rounds of competing
relay copies while the supplying route has a fresh public lease. Check
both leases, a rename by the supplier and takeover after expiry in
`discovery_snapshot_alternating_relay_names_preserve_a_fresh_proof`.
In `discovery_snapshot_resigned_contents_`, two independently valid
CryptoKit signatures over identical fields must leave the encrypted file,
directory revision and roster metadata epoch unchanged. Still admit
the second route. Invalid signatures never install a route or a record.
Measure the two cases separately from committed display updates. Neither
case adds a timer, a new proof cache or an additional persisted field.

Apply the same two rolling limits independently to the runtime profile
publisher. The two concurrent attempts share capacity across peers and
retries. A refusal keeps the current revision pending until the actual
release time without charging a transport failure. An unchanged profile
still requires a current proof. Exercise
`profile_publication_unchanged_relay_round_uses_quiet_deadline`,
`profile_publication_quiet_retains_recovery_and_rejects_stale_owner` and
`control_history_budget_resumes_without_reprobing_or_certifying_a_partial_page`.
The 71-row fixture checks 64, seven and zero pre-upload probes on successive
attempts. Repeat with an independent account allowance while the original
control window is still blocked. Require disjoint probes across both turns
on the same mailbox. Also evict all four upload owners after the first
64 probes. A different relay must check all 71 while the original relay
checks only its remaining seven if its exact plan is still cached.
Compare the sparse budget cursor counters with
admission counts, keeping distinct units for selections and probes.
The allowance bounds bursts. Long DM catch-up can span several windows.

For contact profile publication into a larger ready DM with no active
continuation, sample at most three selected IDs for a card and avatar,
four with a status or clear. Charge the sample and any extra target
lookups together, at most seven IDs per mailbox. Only two or three
profile records may reach wrapper dispatch in this path. Segmented
wrappers still pay for each part. Retain IDs only with the existing
per-peer revision. Release temporary views even on cancellation.
With a matching ready publication paused on another route, check its
live source and use that export without preparing the conversation again.
In `contact_profile_reuses_paused_history_without_taking_its_cursor`, the
two mailboxes together visit six sample rows for a card and avatar over
71 messages. The original publisher resumes after its own 16 rows.
The cold authorization and export preparation cost remains separate.
`profile_publication_targets_only_current_records_in_both_long_mailboxes`
checks a 71-message DM and subsequent ordinary catch-up.
`profile_publication_preserves_older_cursor_without_reporting_false_success`
checks a 16-row interruption before a profile append.

Only an active history publication can have a window of up to eight
outstanding exact checks on a host TCP stream. Keep the current page
and connection budgets. Do not enqueue payloads in the window or retain
answers between turns. In
`cold_publication_bounds_tcp_probe_windows_and_repairs_missing_rows`,
32 already stored single-part wrappers normally require four windows.
Count one full history validation per send plus one per complete window
(36 for four windows), retaining per-frame identity and permission checks.
Inject a duplicate answer, revoke on the first reply and invalidate the
database view on the eighth. Require retry from the first uncommitted row.
An empty office still receives every body. When either of the first two
rows requires individual handling, skip the window allocation and shared
wrapper cache lock. Count window lookups on an empty office as well as a
full one. On a relay holding alternate IDs, count write confirmations
separately from initial probes and the rechecks after gaps. A single
wrapper must receive at most two HAVE requests during this exchange.
These counts measure wire ordering on loopback. Actual peer latency depends on the
route, remote work and contention. No startup or idle task is added.

A completed mailbox receipt that still covers the captured source and remote
floor needs no second history stamp just to keep that receipt. Check current
authority before publishing any replacement. Prepare consent scope evidence
for duplex processing and observed profile publication only. Keep identity
selection and explicit custody checks live. The ordinary and federated cases in
`settled_history_publication_does_not_refill_replaced_relay_without_a_target`
require no replacement stamp reads or consent scope reads on warm publication.

A hot publication receipt retains the original directory revision and
the last continuously checked revision until eviction. Only a settled,
exclusively held background replay can advance the latter. Verify every
new interval against the 32-entry journal and compare the original stamp.
After checking one unrelated change, displace the view, then check 32 more.
Require zero history metadata rows, probes and SQL changes on that retry
and the next unchanged turn. A single gap of 33 still needs fresh selection.
Both revisions are absent on cold load.
No startup read, new task, database visit or timer is required. A mismatch
can cost one additional in-memory fingerprint and at most 32 journal entries.
In `control_history_budget_keeps_a_parked_page_across_unrelated_route_refreshes`,
require no additional database read guards compared with an unchanged
retry, no replacement checks or SQL changes and no metadata or HAVE
probes on a completed warm retry after an unrelated port change. In the
55-message fixture this removes 12 guards, one replacement check and two
SQL changes. These counts do not measure physical I/O. On a cold
receipt mismatch require a fresh replacement check and persisted update,
even if requalifying the parked SQL plan costs zero metadata rows.
Reload with both caches empty and require no replacement on the same cut.
After another change without either cache, require at least 55 metadata
rows and another independent check. Exercise a new device, a journal gap, an
append and an explicit ordinary mailbox target in
`control_history_replay_keeps_confirmation_and_authority_checks_after_a_route_change`.

For a warm explicit publication target, share the freshly captured source
only with an exact positive receipt lookup in the same synchronous turn.
Keep four history stamps per unchanged mailbox in
`confirmed_target_asks_each_unchanged_mailbox_once` covering completion,
target qualification and both sides of the mandatory remote probe. Misses
and negative results retain their independent checks. Reject a source
change in `history_publication_confirmation_rejects_source_change_during_positive_have`.
An evicted target pair and a memo hit should each need at most one export
preparation when the remote target is missing. Do not redo a terminal
export step. Compare metadata rows across four interrupted confirmations
and require immediate admission of a fifth scope in
`cancelled_ready_history_confirmation_releases_unrelated_scope_capacity`.

Stream indexed Profile headers in key order up to the remaining row and
byte limits of each transaction. Check parent references in the same query.
Stage at most two eligible leaves for the current author in memory. Save
the final pair, cursor and counters with the candidate inserts before commit.
A failed cursor update must roll back the whole batch. In
`profile_scan_checkpoints_once_per_bounded_run`, two full runs of 32
unreferenced leaves from one author require 33 and 37 SQLite row changes
respectively, including replacement of the first protected pair. Insert an
unrelated message between runs. The old token must fail and a fresh token
must advance from 30 to 62 candidates. The existing append statement may
advance one matching job row without any extra queries. A Profile parent must
still invalidate progress. Measure physical I/O independently because several
changes may share a page.

Limit background indexed Profile selection to 32 charged units (16 KiB of
logical work) per transaction. Let other users of the shared connection run
between steps. Preserve the existing continuation and idle scheduling.
Clear stale candidate keys in batches of at most 32 under the same row
and byte limits. Charge one unit for each deletion and another for resetting
the cursor after all old candidates are gone. Check the exact key seeks,
rollback and reopen in `profile_scan_reopens_and_stale_work_is_cleaned_within_budget`.
A quiet turn checks the selection cleanup queue once and reads an empty
retry bound once per sweep. Read participant publication authority, import
coverage and cleanup flags in one row under one guard. Check committed
flags again after maintenance, including recovery from a partial import.
Verify with
`quiet_profile_turn_checks_cleanup_and_empty_retry_cut_once`.
For a completed current snapshot below either apply threshold, stop after
one admission transaction. Count database calls, changed rows, pager writes
and physical bytes separately. During a multi-page scan, check that progress
commits leave source subscriptions and work hints unchanged. Compare mailbox
wakes with profile appends and scan pages in the same window. Verify the
write boundary and rollback with
`profile_scan_checkpoints_are_local_until_publication`.
These bounds cover scan work, with no wall-time guarantee for a single
statement, commit or atomic apply. Exercise
`background_profile_compaction_releases_the_database_and_resumes_after_reopen`.

Before rebuilding a stale completed Profile selection with at least
eight candidates, inspect at most 32 indexed requests. At most 31
active conversations with qualified cuts may defer. Use the full
conversation estimates, including unrelated events, as an upper bound.
A missing scope, a 32nd request or a sum reaching one eighth of the
current domain charge requires normal selection. Repeat the proof at
the existing pre-sleep guard. Neither check reads event bodies, writes
candidate rows, advances a revision or owns a new timer. Pending
requests stay durable and the stale selection cannot authorize a drop.
Verify zero scan steps, write commits and changed rows for a six-event
update over 832 staged keys in `profile_background_budget_`. Reopen,
lower the domain charge and require fresh selection and atomic apply.
Measure host bytes separately on installations with different scope sizes.

Use the relay ordering owner's recent route cost for mailbox observation,
rearming and the drain idle deadline. Clamp to 5–30 seconds. Start with five
seconds on LAN or 15 elsewhere without a sample. Admitted progress renews
only the idle deadline. Each drain turn ends within three allowances or
60 seconds, whichever comes first. Keep existing socket admission and
rotation. A verified nonempty retained prefix counts immediately, as does
an individual non-deferred entry. Empty deltas and pending retries never count.
Two completed drains of the same signed office inside the pool lifetime
should use one authenticated connection under available common capacity.
Exercise both an accountless office and a certified office with matching
session presence. A certified office running a device-only listener must
still support both drains with two fresh connections.
Require a fresh handshake if the signed role disappears and
check isolation in `mailbox_pool_preserves_identity_role_and_account_pins`.
A background batch of up to eight peers shares one replacement allowance
for an interrupted opening capability probe on a reused connection. Keep
the original peer deadline, cursor and mailbox admission. A successful turn
needs no additional dial, database check or timer. Exercise
`node::serving::post_office_drain_schedule_tests::mailbox_probe_` on loopback.
Require one fresh connection for a reused close, zero for a fresh close,
invalid reply, revocation or second mailbox, and no third socket across peers.
Sibling history shares the local deadline checks with duplex receive
and cannot renew its allowance. Require zero body GETs after local expiry,
one import on recovery and no extension on success in
`phone_mailbox_without_presence_imports_once_after_restart`.
After a full 16-ID retained prefix, leave two or more remaining IDs for
the next bounded step. A 32-ID retained page needs no individual receives.
Adding one missing tail needs one individual receive and one body GET.
Across batches, the live mailbox operation may keep
one conversation ID to probe the covering index for the next first ID.
Never persist the hint or reuse retirement authority. Check the exact
domain, conversation and event on every hit, recheck retirement under each
new read guard and fall back to scope lookup on a miss. Check
`retained_prefix_reuses_active_scope_only_within_one_read` and
`incremental_receive_batches_retained_prefix_and_fetches_new_tail`.
For a short batch ending at a confirmed miss, require zero repeated
retained reads while the receiver holds the exact body claim. In
`incremental_receive_reuses_probed_miss_only_under_exact_body_claim`,
check missing mappings, absent inner events, contention, expiry before
GET and recovery with one GET. A singleton after two full batches still
needs its own lookup. When the log and mappings share a connection, stop
both lookups at the first missing mapping or event under one guard.
For 16 mapped but no longer retained events consumed one at a time,
the 15 multi-ID turns must execute 15 mapping lookups and take 15 read
guards. Check SQLite execution counts and separate-owner fallback in
`retained_prefix_stops_mapping_reads_at_first_missing_event` and
`retained_prefix_checks_each_consumed_event_and_its_repository`.
For an active missing-parent scan, verify up to 16 consecutive unrelated
wrappers using the same retained-log check. Save one repair offset before
yielding. Keep the normal body path for a required parent, the owner, a
pending or deferred entry, a missing inner event and any uncertain lookup.
Do not advance the ordinary receive cursor. Exercise
`incremental_receive_repair_skips_retained_prefix_and_keeps_pending_child_across_restart`
on loopback, including a stale mapping and a late second parent.
For a mixed restart, recheck at most 64 exact volatile IDs before the
first 64-ID delta page without reserving pending slots or adding a timer.
Use the normal page save and release the exception queue as entries finish.

A cold receipt and its mandatory local revision check take one connection
guard on a shared profile and two on independent owners. Count checkpoint
SQL separately. Rotating three relay keys for one federated mailbox takes
three initial checkpoint queries and zero on the next twelve admissions.
Retain two active receive owners and up to eight displaced positions
(at most 4 KiB of entries and key data per node). No new disk records,
background tasks or timers. Exercise
`cold_receipt_runtime_normalization_preserves_validation_and_repair_reset`,
`mailbox_checkpoint_shares_only_the_exact_database_and_preserves_errors`,
`rotating_receive_cursors_avoid_reopening_idle_checkpoints` and
`receive_cursor_handoff_is_bounded_and_excludes_unfinished_work`.
Measure process reads separately under the desktop acceptance procedure.

A first probe with no receive progress must use zero durable slots for
both never-created and fully retired mailboxes. At 512 occupied slots,
preserve the oldest receipt and reuse the exact empty cursor in memory.
Require one GET on first arrival and none after reopening in
`incremental_receive_vacant_mailbox_preserves_durable_progress` and
`incremental_receive_retired_mailbox_preserves_durable_progress`.
Skip identity authorization work for file dispatches without an identity
control. Check history and any actual upload under current authority.

For a shared file offer, select one signed row by account, manifest and
recipient. Never enumerate the other recipients to decide whether to reuse
this wrapper. Require zero additional GETs after reopening with conflicting
decisions from two devices in
`incremental_receive_shared_manifest_reuses_only_the_exact_device_decision`.
In `incremental_receive_mixed_unknown_control_keeps_restart_repair`, require
zero repeated retained lookups for 32 retained IDs, one authenticated GET for
the unknown control and no more GETs on an unchanged warm exchange. Compare
with the legacy receipt on the same mailbox. Count index hits separately
from physical I/O. The opt-in [origin breakdown](ARCHITECTURE.md#operational-logging-and-diagnostic-exports)
can distinguish recovery from new deltas, but only a separate deployed idle
sample can establish the effect on CPU and disk traffic.

A first or retry GET whose local preparation exhausts the live idle
allowance must cost zero relay body reads. Leave the ID eligible for a
fresh attempt. The paused-clock `drain_budget_tests` exercise stall, late
scheduler resumption and yield. Check the existing absolute deadline once
per attempt poll without creating another timer or background task.
Classify a mailbox transport failure once, before dropping its channel.
Use one of 17 fixed phase slots and derive the total in the existing host
window. Keep zero counters out of the log. The change requires no SQL,
new wake, network request or per-peer state. Verify rollover, saturation
and independent resource and stall counts in
`mailbox_transport_total_shares_the_phase_window_and_excludes_stalls`.
Use the [relay review tests](../scripts/diagnostics/relay-review.test.mjs)
to check mixed desktop versions and repeated log volumes.
Keep the offline owner and file comparisons bounded to fixed counters per
group. Reconcile the emitted owner names and guard totals, separate IPC
and file probes, and keep lossy samples out of baseline rates. Exercise
duplicate fields, truncated owner totals, overlapping predecessor probes
and retained cursors in the same reader tests. Analysis must add zero
database, network or timer work to a running participant or relay.
For slow database operations, compare only fields in the same
[`slow_hold` sample](ARCHITECTURE.md#operational-logging-and-diagnostic-exports).
Retain at most one per existing window without additional timers or queries.
A newer authentication may raise the route cost above a previous control
sample. A faster dial alone cannot erase a slow exchange. Exercise the
5 to 30 to 5 second transition in
`failed_relay_retains_its_deadline_while_modern_watches_park`.

Reuse the roster's eight-route bound for participant continuity. Check
`online_retry_edges_` with 31 directory registrations separated by simulated
20-second gaps. Expect one full online event and zero directory-only repairs.
No extra timer runs at startup or idle. Foreground phone renewals use one
turn every seven seconds including network time, with at least one second
after a stall. Apply improvements as offices reply and reject retired turns.
Check the foreground lease and routed presentation tests in the office
custody suite. Bound the phone projection to 65 accounts, one visible list
deadline and at most one pending paint per frame. Follow the
[person presence windows](network-design-reference.md#person-presence-contract)
without renewing a proof, persisting observations or adding requests.
A failed foreground read can try at most two ranked backup offices per turn,
with a five-second request signal per candidate. A foreground sender with
another approved outlet for the same envelope shares a five-second budget
across an unwatched office's introduction and deposit. Check the interval
from a withheld successful LAN response to arrival at the next office in
the [native office fixture](../scripts/validation/pwa-native-office-fixture.mjs).
No idle probe is needed. Physical phone suspension
and routed loss still require device measurements.

Direct recovery and visible DM demand use the [delivery scheduler](architecture/scheduled-work.md).
Do not scan conversations at startup or add idle polling. Bound cooldown state
by live roster membership. Check `online_retry_`, `empty_delivery_worker_parks`
and the desktop conversation header tests. A foreground pull inherits the
existing protocol's page and exchange limits, which do not guarantee an
age cutoff on remote events. Real routed latency and return-to-idle resource
use still require native measurement.

## Budgets and measurement

These are initial project targets, **not industry standards or claims that the
current application meets them**. Establish a production-build baseline on each
supported platform. Reference fixture: 4 logical CPUs, 8 GiB RAM, SSD, 100 contacts,
20 groups and 100,000 stored messages; no pending transfers, calls or animations.
Separate cold start, warm start, catch-up, visible idle and hidden idle. Measure a
quiet five-minute window after warmup; record build, runtime, profile and workload.
Warm startup restarts the process with OS caches retained; cold startup records
its uncached/first-launch conditions. Usable means an actionable list or
conversation, not a blank shell; report human authorization waits separately.
The empty-shell comparison keeps the same backend, runtime, process membership
and window settings, with user payloads absent.

| Resource                | Initial target for the reference fixture                                                                                                                                                            |
| ----------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Idle CPU                | Visible desktop: ≤1% of one logical CPU; hidden desktop: ≤0.25%; headless node: ≤0.5%, averaged over the window.                                                                                    |
| Retained memory         | Headless node: ≤64 MiB private commit. Desktop: compare settled whole-family memory against the same populated workload on the same platform and runtime. Report the empty-shell delta separately.                              |
| Memory growth           | Repeated navigation/media cycles reach a bounded plateau. Tenfold stored history must not require tenfold startup reads or retained UI payloads.                                                    |
| Idle writes             | Zero business-data commits for unchanged inputs. Target ≤5 MiB/hour OS-observed attributable storage writes per application family after warmup; measure the full hour before claiming this target. |
| Background wakeups      | No application maintenance timer without pending work, a real deadline or a documented recovery purpose. Noncritical recovery defaults to ≥5 minutes and coalesces activation.                      |
| Startup and interaction | Median launch to actionable conversation list: ≤4 s warm / ≤6 s cold. Median launch to visible local message: ≤5 s warm / ≤8 s cold.                  |

CPU means `100 × process CPU seconds / wall seconds`, summed over the full app
family; divide by logical CPU count only when reporting whole-machine percent.
Report Rust host **and** renderer/GPU/helpers. Distinguish private commit, private
resident memory, shared pages and live JS heap; on Linux use PSS for shared-page
attribution. Logical I/O includes IPC/network activity and is not physical disk
I/O; OS disk events also do not measure physical NAND write amplification. CPU alone does not establish battery/power efficiency: inspect wakeups, GPU,
network and actual energy where supported. Keep metrics collected in different
windows separate. Store measurements in PR/CI artifacts, not this guide.

### Qualifying a measurement

- **Idle CPU and return to idle.** For visible and hidden runs, record actual focus
  and visibility throughout each measurement window, pending work and connected peers.
  On a restored profile, check whether group recovery or delivery work is still
  executing. Report CPU consumed during that work with the recovery workload,
  even when the window is minimized and the user supplies no input.
  A focus check at launch or at the start of the phase cannot establish a full-window
  result. Report mixed visibility separately and distinguish visible unfocused time.
  Choose the warmup and sample
  windows before the run. After a send or reconnect, retain the entire recovery
  trace, including time to the last required commit. Evaluate steady idle in a
  separate quiet window. If work keeps retrying or the process never settles,
  report that outcome instead of restarting the clock until a quiet sample appears.
- **Desktop memory.** Use the median of simultaneous whole-family samples in each
  five-minute settled window. For a change, compare baseline and candidate
  using the same populated profile, visible page, window geometry, visibility
  and peer state. Repeat a suspected increase with the build order reversed
  and report individual runs to distinguish it from run-to-run variation.
  Opening an empty account measures shell overhead. Subtracting it from a
  populated account includes the sidebar and open message view. To measure
  stored-history scaling, compare the same build with 100,000 and 1,000,000
  stored messages while keeping the same accounts, group inventory and visible
  message page. Verify that the expected page opens in both profiles. Keep the
  platform metric fixed: private commit on Windows, physical footprint on macOS
  and PSS on Linux. Report the peak for each run separately. An isolated peak
  delta measures transient demand; a rising post-navigation baseline measures
  retention. For repeated navigation use the same final conversation, page and
  attachment workload after each cycle. Establish a numeric platform ceiling
  only from repeatable paired runs with healthy history reads.
- **Disk and wakeups.** Count unchanged business commits separately from OS
  storage bytes. Use the stricter relay budget for a converged populated post
  office. A short post-recovery write burst cannot establish an hourly rate.
  Measure idle wakeups against the same platform and topology; an expiry or
  delivery deadline can legitimately wake sooner than the noncritical repair interval.
- **Active latency and throughput.** For sends, recovery, search and file transfer,
  compare the same operation, payload, route and completion event. Report
  successful work, failures, stalls and time to return to idle. Use paired
  platform baselines until a representative workload supports an absolute target.
  Keep protocol row, byte and concurrency limits in their owning contracts.

### Mac media selection

The default file dialog does no Photos work. Only opening the Mac Photos
library or changing its filter requests up to 48 recent
assets sorted by capture date. Use four background operations at most per
sheet and 256-pixel local thumbnails. Cancel queued work on dismissal or
filter changes. Reject stale results by generation. Keep at most 24 selected
thumbnails across filters. No startup scan, idle subscription, thumbnail
downloads or persisted index. Stage one chosen resource at a time with a
24-file, 2 GiB output cap and extra scratch space during conversion.
The hidden native fixture checks 24 locale/layout combinations using mock
assets. Measure actual library latency, peak memory, cloud retrieval and
return to idle separately on a signed Mac build.

### Session-only composer recovery

Keep pasted file references in the active draft session. Bound clipboard
admission across chats to 64 files and 2 GiB of declared file sizes. Never
read file contents to count them. Keep up to four rejected edits per chat.
Remove handed-off entries by identity, release capture previews on editor
retirement and drop recovery state on conversation discard or session reset.
This adds no timers, persistence, sync or startup reads. Verify chat switching
and handoff in `paste-files.spec.ts` and admission replacement in
`drafts.test.ts`. Declared sizes do not measure WebView resident memory.

### Camera recording

Open the camera only from the composer. Request 720p at up to 30 fps for
video and target 2.5 Mbps video and 96 kbps audio. Start the microphone and
clock only on Record. Stop at 60 seconds and reject clips above 48 MiB.
Pass binary data to the desktop on submission to avoid JSON byte arrays.
Release tracks and timers on stop or dismissal, revoke discarded preview URLs
and drop captured bytes when the draft is removed or handed off. Check peak
memory and return to idle on packaged desktops with repeated retakes.

### Attachment receive discovery

On an empty participant tail, one discovery check uses one database read
guard and skips header decoding and the cursor transaction. Eight blocked
conversations share one global discovery pass. Retain at most one page of
128 headers at a time and discard the end observation when the pass ends.
Exercise a full page, a later commit, a rewind and a missing cursor with
the `receive_discovery_` regressions in the serving module. This bound
covers discovery only. Measure event-body reads and candidate processing
separately.

An already published group checks for a dirty row with its current rank.
Validate the source in that read when clean. When dirty, validate again in
the deleting transaction. Exercise
`channel_projection_checkpoint_retires_already_projected_discovery`.

After current metadata installation, a fresh plaintext callback without a
live history continuation checks all pending work before releasing the
current-state row. Decode that row even for an empty queue. Eight unchanged
state and queue checks require eight read guards in total, with one account
and source validation per guard. A live continuation always enters its
regular owner. Seek runtime demand, admitted messages and recalls,
recall wakes, message retry chains, current-job history releases and the
account's message terminal. Keep publication checks and independent file
recovery. An empty callback must never try to write a scheduling cursor.
Exercise `empty_message_turn_rechecks_each_work_queue_and_the_source` and
eight read-only calls followed by fresh demand in
`completed_channel_receive_callbacks_are_quiet_and_new_messages_resume`.

Seek history releases strictly after the current job's receive cursor. A
rejected row at the cursor remains indexed and must cost no replay. A new
job starts before the first rank. Exercise both boundaries in the same
empty message turn test.

On a local group turn, check the live logical order, account, projection
rank and dirty marker together before starting an ordering transaction.
Eight checks of a settled projection take eight database read guards
(previously 16). Reuse the checked order for dirty cleanup under the
transaction's source fence. An unpublished order may cost one extra read
before its bounded ordering step. Keep network prefix preparation separate.
Exercise `settled_channel_projection_checks_one_current_order_and_reopens_dirty_work`
with invalid budgets, another repository and a late dirty marker.

After the file publication and receiver checks, a fresh file turn can
check the empty queue in that same projection read. Three turns after
drain use six read guards (previously 12), including three receiver checks.
Measure SQL statements and physical I/O separately. Probe the new and
deferred manifest indexes, retry chains and the account's pending file
terminal. Skip all three transactions (preview reset, page scheduling and
batch completion) only when every probe is empty. Do not retain the result
across turns or bypass a live preview. Check
`quiet_file_reception_after_drain_preserves_durability_without_writes` and
`empty_file_turn_rechecks_retry_chains_and_deferred_previews`.

### Installation details in Message Yourself

Read the local platform once on the runtime's blocking startup path. Accept
at most 256 bytes from an authenticated phone's existing gateway directory
request. Reuse the encrypted sibling inventory for one current report per
device (512 bytes maximum per payload). Identical intact reports keep their
revision and cause no writes or notifications. Include reports with names
in one account-scoped read. Keep list order only while open and discard the
directory on runtime change. Add no periodic work or per-row IPC. Exercise
`device_hostnames_use_encrypted_sibling_sync_with_optional_categories_off`
and `PersonalDevices.test.ts` for revision reuse, compatibility and retirement.

### Outgoing file preparation

An open multiple-device picker or expanded personal download queries at most
eight direct device labels per roster snapshot. Reordering peers alone must
not issue a new device query. Retain one display snapshot per open picker
while rechecking eligibility. Closed cards start no probes or timers.
A live invitation releases the losing sockets before the first
body block. Keep at most two manual personal downloads active in the desktop
process. Each direct pull uses one 512 KiB stream buffer per endpoint, a
verified export on the source and a private staging directory on the receiver.
Release temporary files on success, disconnect and verification failure.
Personal automatic downloads use the existing attachment scheduler, with up
to 128 explicit file requests persisted per local account. The loopback
control uses a 524,303-byte body and checks the final short block, export
identity and rejection after recall. It establishes no throughput or RSS bound.

File and folder choices create no idle work. Only a confirmed folder selection
starts packing. Within the existing staging worker, budget one temporary archive
(up to the directory limit) alongside the staged transfer. Drop the archive on
return or error. The same group operation must never pack an archive twice.

A send stages signed chunks on a blocking worker and checks retirement
before reading the next chunk. Opening, idling and finishing a chat
create no staging worker. Look up the final chunk through the event index and
validate the signed chain with bounded body pages. Group asset serving walks
header pages and fetches each selected body as needed. Receiving another chunk checks
the retained author index without reloading previous chunk bodies. Compute group asset
digests as encryption produces each chunk. Feed ciphertext directly into the event-ID
hash and preserve historical wire bytes and IDs. Measure local admission,
direct delivery and verified export separately with
`measure_direct_file_transfer_phases`. For bulk transfers, also measure
`measure_large_file_range_transfer_over_loopback` and record both wall time
and worker turns. A compatible file-range page admits at most eight signed
records and 448 KiB of encoded event data in bounded Noise frames. An
incomplete page cannot advance its checkpoint. Identify the route and build
profile for timing comparisons. On the separately negotiated original-author
path, derive the next chunk from the receiver's durable prefix and fetch
each body by author and sequence. Exercise the production route above the
200,000-chunk threshold with `twenty_gib_file_is_received_and_saved_over_noise`.
Measure sender staging, time to first received chunk, completion and verified
export independently. Include post-export chunk retirement in the save timing,
and sample the receiver's database, WAL and destination sizes through cleanup.
New participant attachment writes keep ciphertext in one append file per transfer.
On original-author pages, accept signed sequence numbers within the current
eight-slot window. Commit the contiguous prefix together when the page is
complete, the peer disconnects, or buffered data reaches the 200 ms flush
deadline. A gap can retain at most seven later frames until disconnect.
Ordinary encrypted direct pushes try these pages before legacy reconciliation.
Large sender staging
(over 256 chunks) overlaps one reader with the writer through a two-chunk queue.
Sender staging commits the first chunk immediately and batches up to eight
subsequent chunks per data sync and index commit. Verify a failed batch
leaves the prior committed prefix readable and retries without duplicating bytes.
A signed-chunk availability window covers up to 32 indices. Within a bounded
four-window turn, reuse the connection and adjust multi-source window sizes
from observed receive and checkpoint time. A retained count may advance the
cursor only when the original author's contiguous prefix is still qualified.
Otherwise use the existing bounded reconciliation.
For ordinary encrypted attachments, admit contiguous original-author records
in native pack transactions of up to eight events. Check each event's signature
and lineage and sync the pack before committing the corresponding index rows.
Flush received records if the peer stalls past the active window's 200 ms
deadline or closes mid-window. The deadline exists only with buffered records.
Restricted and out-of-order recovery retains per-event admission. The loopback
test `encrypted_signed_pull_commits_a_window_in_one_transaction` exercises
single-transaction reception, SQL rollback and retry with the same file.
The profile database stores the signed event metadata and extent offset. Check
both send and receive with `measure_direct_file_transfer_phases`. In the
repository regression, 24 MiB of ciphertext must use less than 1% of its size
for retained event bodies and less than 12 MiB for the sampled database plus
WAL. Exercise interrupted writes, verified export, cleanup and restoration of
old inline rows separately. Logical file bytes, WAL high-water marks and
cumulative physical disk writes are different measurements.

Compare identical synthetic payloads with the ignored paired loopback probes
`measure_media_transfer_phases` (1, 10, 30 and 50 MiB) and
`measure_large_media_transfer_phases` (500 and 2048 MiB). Record admission,
first observed progress, availability and verified export separately.
Sampling bounds the first progress observation to a polling interval plus
scheduler and query latency. Verify media copy presence independently.
These fixtures measure transport. Use real decodable media for preview and
playback latency. A cached poster must avoid reading the full clip on remount
until play. No new timer or worker should remain at idle.

A new video offer up to 50 MiB uses the existing receive scheduler and disk
admission. Changing its preference wakes the same policy scan. There is no
new idle polling or startup payload read. The preview cache retains at most
64 idle URLs totaling 32 MiB for 30 seconds. Manual cleanup releases idle
URLs and clears up to 64 posters and 64 negative entries without revoking
active players. Negative entries expire on access after 30 seconds without a
background timer. A durable media write temporarily needs both signed chunks
and the encrypted history copy (24 header bytes and a 16-byte tag per 64 KiB
chunk, including one tag for empty input). Stream verification on preparation
and completion. A 256 KiB playback range touches at most five encrypted chunks.
Verify idle reclamation with `mediaObjectUrlCache.test.ts`
and real codec playback separately. Measure sustained traffic and memory
under concurrent active video rows before increasing these limits.

For [incomplete media](architecture/attachment-transfer.md#preview-an-incomplete-attachment),
start work on visible, accepted offers only. Allow one thumbnail generator,
four concurrent desktop reads, at most two per reader, and sixteen window-bound
readers. Bound each response to 256 KiB and speculative video reads to 2 MiB
per reader before play. Cap a range request at ten seconds and an early
thumbnail at five.
An unused reader expires after four hours at most. Release the object URL
or reader on unmount and on leaving the viewport unless playing. Test
withdrawal, tail seeks and an offline author with
`progressive_reads_are_ephemeral_bound_and_revocable`,
`saved_channel_file_remains_downloadable_from_member_after_author_disconnects`
and `video-player-layout.spec.ts`. The browser fixture checks decoding over
multiple ranges with mocked IPC. Measure native WebView requests separately.

Keep synchronous plaintext storage operations inside the owning transfer turn
and outside the range allocation lock. On the multi-thread runtime, isolate
these waits from unrelated file jobs. Exercise a delayed storage operation
alongside independent async work, an authorized small arrival during a bulk
pass, and whole-file verification that outlasts the idle read deadline.
Count progress only after its data, proofs and bitmap commit.

#### Attachment performance baselines

Compare sender staging, receiver readiness and verified export separately.
Record first-byte time, retransmitted bytes and each source's useful contribution
alongside elapsed time, CPU, heap, RSS and I/O. Record the revision, build, OS,
file size, topology and sample count. Exercise a relay-free direct path before
testing optional custody. Test fast and slow sources together, concurrent small
and bulk downloads, and high group fanout separately.

**Encrypted CLI transfer over one LAN**

On 2026-12-13 an Apple M2 running macOS 15.4.1 sent files to an Intel
i5-5257U running macOS 12.7.6. The release builds of `mesh-talk-node` had
SHA-256 prefixes `a42b870b6f01` (sender) and `929633456f6d` (receiver).
The source revision was not recorded with these measurements.

The test ran three passes in one session, from smallest to largest file.
Each file repeated a fresh random 1 MiB block. Timing started at
`/sendfile`. The receiver issued `/receive` on the first offer and stopped
the timer when the CLI reported a successful save. All 15 saved files
matched the source SHA-256 in a separate check after timing ended.

| Size | Median time to offer | Median accept to save | Median total | Total range |
| --- | ---: | ---: | ---: | ---: |
| 1 MiB | 0.47 s | 1.16 s | 1.63 s | 1.39–2.80 s |
| 10 MiB | 0.76 s | 5.10 s | 5.93 s | 3.97–6.21 s |
| 30 MiB | 1.66 s | 14.91 s | 16.57 s | 11.66–19.75 s |
| 50 MiB | 2.69 s | 21.08 s | 23.14 s | 22.17–23.77 s |
| 500 MiB | 30.37 s | 214.28 s | 243.59 s | 242.02–287.46 s |

A separate 2 GiB transfer on the same pair passed the SHA-256 check.
The offer took 138.63 s and acceptance through save took 2794.94 s
(2933.57 s total). Treat this as one sample. An earlier run exceeded a
30-minute receive deadline. Include export time in the large-file budget
and inspect the sustained slowdown separately from time to first frame.

The phase medians need not add up to the median total. The range shows
the fastest and slowest total for each size. Both hosts were shared,
and the test issued control commands over SSH. These observations cover
the full encrypted file path.
They cannot establish an inline-media speedup, playback latency, a minimum
throughput or performance across sites.

The batch-receive revision `de6fbf9e` was measured on Apple M2, macOS 15.4.1,
with two optimized backend processes on loopback. These are medians of three
single-source private runs per size and mode, measured from enqueue through
verified export.

| File size | PlainTcp throughput | Encrypted throughput |
| --- | ---: | ---: |
| 16 MiB | 29.75 MiB/s | 6.43 MiB/s |
| 64 MiB | 40.34 MiB/s | 5.23 MiB/s |
| 256 MiB | 39.98 MiB/s | 7.29 MiB/s |

At 256 MiB, enqueue through verified export took 6.40 s for PlainTcp and
35.13 s for encrypted transfer.
Through readiness, combined process CPU was 4.17 and 27.73 CPU seconds.
Receiver Rust heap peak growth above startup was 0.36 MiB and 1.15 MiB,
with process peak RSS of 22.86 MiB and 37.80 MiB. Each saved copy was checked
against the source SHA-256. Revision `a11a57ea` has functional regression
evidence. A fresh matched benchmark is required for its throughput, and
WAN, group, multiple-source and post-office paths need their own samples.

A macOS release loopback run of the 20 GiB case staged in 955 s, received in
3,110 s and exported with retirement in 449 s. Five-second samples observed
at most 2.24 MiB of WAL per endpoint. After export, the receiver had zero
transfer-file bytes and 764 MiB of database plus WAL, including reusable
database pages. The receive phase sustained 6.6 MiB/s. Track that phase
separately from WAL size and exercise full-size WAN and group transfers
before claiming equivalent throughput on those paths.

### Manual attachment export recovery

One explicit save reserves private staging in the destination volume. An
unlocked profile open inspects its outstanding operations once on a blocking
worker. Limit the initial snapshot to 16 operations and no more reserved
bytes than one maximum-size directory export per local user, account and device.
Directory staging reserves space for both the archive and extraction. Unavailable volumes are retried on a later
open. A successful recovery releases its reservation and private staging.
Queue updates, receipt refreshes and idle sessions schedule no filesystem scan.
The [attachment export contract](ARCHITECTURE.md#device-local-attachment-exports)
owns the process-exit, recovery-order and capacity regressions.

### Local storage under mixed load

Only the installed desktop work collector samples the current thread's CPU
clock on supported hosts. Read it once on acquisition and again only for
holds of at least 100 ms. Retain one correlated slow sample in the existing
window. Add no task, timer, SQL statement or thread identifier. Exercise
`slow_hold_keeps_one_operation_together_and_resets` and compare collection
cost separately from wall time on a loaded host.

Group display and full account maintenance observations read the source and raw destructive
revisions in one snapshot. Each repository can retain one pair under the
existing committed MAIN version and source epoch. Unknown evidence or a busy
slot falls back to SQL. This scheduling hint does not replace policy, roster,
profile or document checks. `idle_projection_revisions_skip_unchanged_sql_and_follow_append_and_retirement`
requires zero extra statement steps for 32 unchanged reads per state.

Mailbox and network authority reads share one additional pair per repository.
Read the source and the destructive revision excluding classified compactions
in one statement. Keep the database guard on every observation. An unchanged
receipt followed by a policy read and 32 more receipt checks must add zero
steps to the binding statement. A busy hint or an uncommitted transaction
reads the live tables. Check append, erase, semantic compaction, rollback,
missing tables and invalid counters in `participant_receive_repair_revision_`.

Start with a repair-only read as well. It must populate the same pair.
Alternate 32 repair and receipt checks without additional binding statement
steps. Check fresh reads under contention and after another handle commits.

Use the reference fixture above and a tenfold history variant to evaluate a
storage or connection-model change. Use a production build with production key
derivation. Record database open, first actionable conversation, first history
page and catch-up completion separately. Compare foreground sends and history
reads alone, during offline catch-up, and during repeated recent-window searches
while messages arrive. Report P50/P95/P99 with sample counts, separating
connection wait, SQL execution and durable commit time. After an acknowledged
receive, restart and verify history, deduplication and sync resumption.

Measure an already migrated profile separately from a first open that imports
legacy history. For offline recovery, record both time to the first actionable
conversation and time until catch-up completes and resource use returns to idle.
Keep the same visible page and attachment workload across history sizes. Exercise
both an already indexed conversation and its first read after a large append.
Record index maintenance time separately from reading the requested bodies.
Candidate insertion and prefix checks share one transaction per nonempty page
of up to 128 selectors. An unsafe prefix still triggers a full rebuild.

To evaluate local deletion metadata, start with two copies of the same synthetic
profile. Apply the same number of suppression requests for one message ID in one
copy and for distinct IDs in the other. Record the exact marker count, database
and WAL bytes, lookup latency after reopening, and encrypted backup size against
each initial profile. Repeat with a stale linked-device offer and verify that each
deleted ID stays absent while an unrelated message can still arrive. A logical
key-byte count alone cannot predict disk use or archive size.

For desktop idle scaling, hold the visible conversation, connected peers, pending
work and expiry deadlines constant while increasing settled history tenfold.
After catch-up, unchanged wakes must not walk successive pages of that history.
Measure cumulative selected IDs, hydrated bodies, CPU and physical reads over the
same idle interval. A per-query row limit and bounded cache size alone do not
establish this property. Exercise a newly queued item, an old explicitly requested
item and return to idle separately. For outgoing history, warm more authenticated
relay/mailbox scopes than the active view cache can hold, append one message,
and count exact custody requests on the wire. Previously dispatched contiguous
ranks should add zero requests while the new message reaches each mailbox.
Repeat with a reordered event and verify that it arrives.

Document recovery must bound metadata visits before applying the page limit.
Seek within the requested variant for drafts, receipts, customization packs,
avatar overrides, group inventory and public profiles. Local inventory
listing must use the same range and exclude physical groups before
cloning metadata or loading bodies. The same bounds apply to incomplete
keys when deciding whether a digest is usable. No extra index or timer is
needed. In `ordinary_and_seen_metadata_caps_are_independent_and_never_evict_rows`,
an empty pack, avatar or group inventory range contains zero candidates
alongside 4,096 drafts and 65,536 receipts. Check page tails, foreign cursors, tombstones and
disjoint domains in `recovery_ranges_preserve_cursors_gaps_and_incomplete_digests`.
These are in-memory candidate budgets. Measure process I/O separately.

Linked receipt recovery reads at most eight pages per turn. Keep only the
current and last completed scan digests for this owner. In the
[24-page regression](../frontend/src/lib/linkedDevices/readReceipts.test.ts), a
repeat recovery wake with unchanged content needs at most one metadata
item. On a digest miss apply that item and resume at its cursor with the
usual 64-item limit. Startup and live notifications retain full pages.
Changed or incomplete domains still require traversal. Local publication retains one fully drained
ledger identity per session. The same snapshot needs zero entry visits on
repeat wakes. A replacement or an incomplete write pass remains eligible even
on a remote digest hit. Each write turn still admits at most 64 marks.
With synchronous ledger notifications, already covered IDs must cause zero
native marks, including when the match arrives on page nine. Yield every
eight pages and recheck consent. Hold a single reference to the original
immutable ledger during the bounded domain scan. Release it on completion,
failure, opt-out or owner retirement. On a page failure, retry pending local
work only under valid consent. A new local read during a pending page starts
publication without also submitting the original entries. See
[linked read receipts](../frontend/src/lib/linkedDevices/readReceipts.test.ts).
Measure physical reads independently on the installed app.

After the initial local baseline, [paused contact recovery](../frontend/src/lib/linkedDevices/contacts.test.ts)
checks policy without rereading favorites, hidden contacts or account
preferences. [Paused appearance recovery](../frontend/src/lib/linkedDevices/appearance.test.ts)
skips account records and retains the local settings check. On resumption,
test a changed value, an equal projection and a prior partial commit.

Contact history eligibility uses up to 128 conversation keys per profile
read. Reuse at most eight statement shapes in the existing connection cache.
For each supplied key, stop at the first matching transcript kind and avoid
a temporary distinct index. Keep only statement text across connections.
The transcript regression `ever_history_batches_reuse_plans_without_reusing_keys_or_answers`
checks the composite index, all batch lengths and rebinding after a full page.
For a desktop roster refresh, omit known and deleted accounts from the
same observation before deriving legacy keys. Exercise three verified peers
and 65 local signing identities in
`account_ever_history_attributes_recovery_origins_in_bounded_metadata_batches`.
A known and a deleted peer leave 65 of 195 legacy keys. An offline contact
with only cleared legacy history must still be found. Never reuse exclusions
for another read or bypass absent-contact reclamation checks.
When the remaining peer has call history, the desktop refresh must derive
zero transcript keys for these three peers. Removing that evidence restores
all 65 legacy checks on the next refresh. Keep call history in the existing
account document owner and release its lock before querying storage.

When more than 256 eligible account IDs or legacy device pairs need a
history check, the desktop can sample up to 128 four-byte conversation
prefixes from the transcript index. For account iterators with a lower
bound above 256, buffer at most 8,192 borrowed IDs per page for a retry
(128 KiB of references on a 64-bit host). Smaller or unknown-length
inputs keep streaming. With an empty index, skip deriving candidate
conversation IDs. The two pages of 10,624 absent accounts
in `account_ever_history_sparse_desktop_bounds_one_roster_observation`
must cost at most four connection reads with an empty index. The sample
uses at most 512 bytes of prefix data for one synchronous observation.
Discard the sample at the limit. Match possible hits in ordinary batches
and recheck the original writer epoch and MAIN version before publishing.
On a mismatch or missing version, run the exact selection once. Discard
the sample before the next refresh, including any new expiry check.
In the recovery-origin regression above, 162 devices and 65 signing
identities produce 10,530 pairs. With one cleared legacy match, require
at most three read guards instead of 83. A larger index falls back to
the existing exact reads plus one capped sample per wide selection.

An authenticated phone directory may retain up to 8,192 absent conversation
IDs per listener for up to 30 seconds of reuse from the first observation.
Allocate on demand and discard on the next lookup after expiry or source
change, or when the listener drops. No startup scan, timer or durable state.
A synchronous signed page can defer fully cached negative batches from
one observation. Verify the writer epoch, MAIN version and original expiry
once under the leased connection guard before returning the page. A known
writer change invalidates the listener memo. Only the complete page-local
index below can requalify exclusions across a change. On uncertainty or
expiry discard the page and retry once with per-batch verification. If
source evidence is unavailable or the memo is busy, run the index query.
Propagate storage errors. Keep checking live call history, account bindings,
exclusions and grants. Never reuse positive matches or contact decisions.
`phone_history_bounds_negative_keys_across_sparse_pages` requires 65 index
statements for 65 cold batches of 128 absent keys and one for an immediate
repeat across those separate pages.

Within one page, after exact batches have missed at least 256 uncached
keys, the next batch of at least 64 pending keys may read up to 128
full IDs from the conversation index once. Include all three
history kinds and cleared conversations. Stop at the cap and use exact
lookups for the rest of the page if reached. Only a complete set can
exclude keys, and any possible match still requires an exact lookup.
Keep at most 4 KiB of IDs for this pass, with no prefetch on startup,
retry or idle. Check the source on both sides of the sample and validate
the original source and expiry even when this batch is the last one.
If the source changed, allow one additional bounded read under the final
guard (up to 4 KiB of temporary IDs for comparison). Require equal full IDs
from a stable committed source before the original expiry. Never refresh
the listener memo from this comparison. In
`phone_history_sparse_page_survives_unrelated_writes_without_replaying_batches`,
12,544 candidate keys and two unrelated updates require one pass and four
read guards. A new transcript must still invalidate provisional answers.

In `signed_contacts_verify_warm_offline_misses_once_per_page`, 4,096
distinct absent accounts against empty history take five read guards
instead of 33 on a cold page and one on an unchanged repeat.
`phone_history_sparse_page_avoids_rebinding_every_absent_batch` requires
four guards, two exact statements and one bounded index read for 1,024
misses against a single conversation. The repeat takes one guard with
no exact statements. Check cap fallback, source races and prefix
collisions in the `phone_history_` tests. Measure live page distribution,
invalidations and physical reads separately from these fixture counts.

A phone directory page classifies only distinct accounts that can still
supply an offline row. Skip the signed cursor prefix, host exclusions and
restored contacts before deriving transcript keys. A call record avoids
both canonical and legacy probes. Start with the first 65 distinct
accounts in page order. Resolve roster proofs first, then batch only
unresolved offline candidates in this slice. Stop when 64 rows and one
continuation qualify. Refill gaps in order. When fewer than half of the
examined accounts qualify, double the batch width up to 128 accounts.
With one hit per 100 candidates, 4,096 candidates require 33 batches.
Exercise `signed_contacts_sparse_refills_keep_the_lookup_batch_across_occasional_hits`.
Keep all fallback devices together.
Build the legacy binding index at most once per signed page, only on a
legacy miss path. Recheck proofs and eligibility on each new request.
Exercise `signed_contacts_paginate_beyond_one_watch_batch` for zero keys
on both pages of a 67-account roster, no keys past a full first batch of
offline contacts and one binding snapshot across a refill. Exercise
`signed_contacts_keep_verified_history_without_routes_and_respect_host_policy`
with two devices for one account, a discovery-only peer and a cursor past
both accounts. The last case must issue zero transcript key lookups.

Roster-triggered desktop history reconciliation runs while the document is visible
and focused. Preserve queued conversations across blur and recheck focus between
native reads. Limit each turn to eight conversations and each lookup to the
latest 500 ranks and a ten-day message window. An old-only conversation uses the
transcript clock index before preparing history. Explicit archive navigation and
exact recovery of a missing delivery have their own demand and admission rules.

For a dedicated post office, overlap sustained custody admission with expiry.
Record throughput, checkpoint duration, peak WAL size and physical writes
through return to idle. A bounded vacuum slice can still trigger a checkpoint
over accumulated WAL frames. Use OS counters for the full idle-write window.
Query plans, VM steps and cold page-cache tests establish access costs for their
specific paths. End-to-end latency and disk-write claims require measurements
on the target platform.

### Desktop acceptance

Measure both startup milestones from process launch on an already migrated
reference profile with production key derivation. Record desktop lock state and
verify that the webview is visible and focused during the foreground trial. Report
a locked or hidden run separately, including any native read errors. Exclude time spent waiting for
human input and include credential processing. As soon as the list accepts input,
select a known conversation with retained local text. Stop the second clock when
the selected conversation shows the expected fixture message in the viewport.
Match its ID or unique text. Report background catch-up separately. Ordinary
interaction must keep blocking I/O, crypto and unbounded traversal off the UI thread.

For a mounted conversation, five unchanged rerenders must cause zero scroll
listener replacements and zero scroll-position reads by the binding. Measure
the real virtualizer in `useConversationViewport.test.ts`. Exercise replacement
of the list, hidden and minimized updates, and resumption separately. Count
observer callbacks and layout reads independently of process disk counters.

With mounted attachment cards, simulate five hidden minutes and ten
invalidation rounds in `fileAvailability.test.ts` and `mediaFileRead.test.ts`.
Require zero display status and media reads while hidden, including between
status pages and before fallback. Count download-only IDs separately.
Resume once on activation. A timed-out watcher holds one native request
until settlement, then admits one coalesced follow-up. Verify one empty
reception page and acknowledgement per combined activation in `chat.test.ts`.
Use `conversationHistory.test.ts` and `linkedAvatarOverrides.test.ts` to
check hidden live updates, visibility changes while waiting and retirement
of the active view. Keep explicit send reconciliation and downloads live.
These mock IPC counts do not establish native disk usage.

Compare warm and cold samples separately on each platform. Report sample counts,
individual timings and failed attempts alongside each milestone median. For each
milestone give the number reached out of the number attempted. Compute its median
from reached samples and report it as unavailable if none reached it. A single cold
observation is a sample; it cannot establish repeatability. During restored group
projection, a stale history cursor can mean membership or recall processing is
still pending. Record the initial observation and elapsed time to the expected
message under the original deadline. A missing conversation at the deadline, a
storage or authorization error, or an unresolved read fails the functional check
even when the list opens on time. Investigate any launch taking over 10 s to display the expected local message.

Use the desktop CPU and startup figures above as optimization targets. Evaluate
retained memory against the comparable populated baseline and the memory-growth
checks above. A desktop change can be accepted above a timing or CPU target when affected
functional and recovery checks pass, there is no known blocking defect, and
comparable measurements show no material regression against the platform's
established baseline. Record the build, measurement conditions, observed gaps
and any missing platform evidence in the PR or CI evidence.

Treat reproducible freezes, data loss, broken recovery, unbounded growth and
repeated work on unchanged inputs as defects. Investigate a sustained resource
regression and attribute it before accepting a baseline change. Keep headless
and post-office budgets in force. Migrations, catch-up and active media have
their own bounded work budgets and progress evidence.

### Mobile conversation checks

Device notifications reuse verified directory changes. Opening a chat or
reordering an unchanged directory must send zero subscription requests.
Keep at most 96 mailbox targets plus one test row per device within the
existing account quota. Use one pending local replacement, one account
transaction and the existing coalescing alarm. Reclaim removed rows on
replacement, unsubscribe or revocation. Never poll for push delivery or
start a passkey ceremony on an idle timer. The browser regression in
[mobile controls](../scripts/validation/pwa-mobile.mjs) counts requests
and checks response loss, subscription expiry and removal.

Classify a return envelope in its existing signature verification. A
[quiet receipt](network/post-office-federation.md#quiet-delivery-receipts)
adds zero wire bytes, alert rows, delivery requests, timers or idle polling.
Preserve custody expiry and live mailbox wakes. Compare the pending alert
and deadline before and after a receipt, duplicate and immediate text reply.
Test both native and Worker hosts, including return to idle.

A foreground audio call has one 20-second budget including any TURN request,
ICE gathering, signaling and microphone startup. Use at most one live grant
request per attempt. Send a usable relay candidate without waiting for every
interface. Mixed mode can use available direct candidates after two seconds.
Cancel the wait and remove both ICE listeners on retirement. Do no ICE work
while idle. Verify selected candidate types and stopped tracks in the
[phone call fixture](network/post-office-federation.md#foreground-phone-notifications).

Use the phone directory request for private nicknames. A desktop reads
at most one bounded favorites snapshot per page (8 MiB maximum) on the
existing blocking lane. Return at most 64 names of 256 characters and
1024 bytes each. Reuse the encrypted directory and the coalesced directory
wake on change. No additional idle reader or timer. The enrollment fixture
checks name lookup, edits, removal and no retained nodes after tab changes.

For notification names, use the existing subscription and directory events.
Keep one disposable record for at most 96 tokens and 48 Unicode code points
per name. On Apple installations prepare one subscription-bound projection
of at most 32 KiB plus 44 bytes. Commit it alongside the presentation and
mirror those bytes once in Cache Storage. An empty value or clone error
costs two additional lookups in the same read transaction for key existence
and the encrypted projection. Invalidate before replacement, expire after
seven days and bound preparation, including one retry on an empty
subscription, to 900 ms. Retry a failed publication on an explicit visit
to Notifications. Never refresh it on an idle timer.
Replacing a remark or changing the local choice adds no provider
request. Skip unchanged views within a session. A push reads one record
(32 KiB ciphertext limit) with a single 1,200 ms display budget including
one optional retry on a transient database error. Test a cold 350 ms
lookup, a blocked read, damaged data and exactly one display call. Never
fetch mail or start a polling loop to populate a notification. A visible,
unlocked page may expedite the existing inbox queue for at most two recent
targets. No new socket, subscription, or idle timer is needed. The mobile and installed
worker fixtures count network and display calls, including blocked storage.
Physical lock-screen appearance and OS delivery time need device checks.

On the phone, share identity restoration and a foreground database handle.
Close idle borrowed connections on hide. No background polling is required.
Scope queue queries to the account or conversation. Keep 32 visible messages
and at most 256 older encrypted records per conversation, read in pages of
32. Publish and evict archive records in the existing session transaction.
Defer worker startup to storage work. Serialize large jobs with one in-flight
worker request. Above 256 KiB a recoverable contact directory may use two
alternating OPFS files with independently authenticated 256 KiB chunks
up to 32 MiB per file. Keep the published slot until the replacement commits.
A damaged file remains an error on ordinary reads. A signed directory refresh
can rebuild it without a cached revision. Check the active view and enrolled
phone before sending each page, including a retry after a payload rejection.
The directory JSON still materializes in memory. This is not a streaming
attachment protocol. Exercise v4 upgrade, concurrent restore, failed pointer
publication, tampering and unchanged ciphertext across lock changes in
`scripts/validation/pwa-mobile.mjs`. Measure physical-device memory separately.

For the macOS development phone gateway, take one physical interface inventory
off the UI thread at listener startup. Scope the existing socket before listen.
Allow one additional IPv4 loopback socket only for an interface-scoped
listener. Keep one accept loop with 16 total in-flight connections and one
shutdown owner. No idle probes, extra TLS handshakes or DNS polling. Verify
the browser challenge on the host and over Wi-Fi with USB attached,
including after an address change. A same-Mac request must not wait for a
loopback timeout before trying Wi-Fi. Test an occupied loopback port too.

After an initial directory transport failure, consume the desktop ready
event through the existing refresh path. Allow one catch-up if ready arrived
during that first read. Do not loop on failure, on denial or while idle.
An explicit connection test sends one challenge without enrolling the device.
Exercise refusal and recovery in `verifyDesktopRecovery`.

The separate gateway directory considers at most 32 live LAN listener
identities in stable key order, plus eight configured suggestions. Keep the
signed 16-office directory limit independent of saved approvals and the four active office sockets. Use
two concurrent 200 ms queries per discovery owner and reuse a complete
batch for 30 seconds. An unchanged signed digest omits the directory.
Coalesce office membership changes for 500 ms and phone wake bursts for
1.2 seconds. Limit recurring desktop roster refreshes of gateway metadata
to one per ten seconds, with a trailing refresh. Reconnect and explicit
refresh can bypass this delay. Do not poll while idle. Each approved
office can hold one additional opaque hint row per installation within
the existing quota. Test removal, unchanged renewals, replay and recovery
without a conversation. Physical-device power and latency need separate
measurement.

An authenticated phone contact refresh can query up to eight locally
announced LAN offices, two at a time with 200 ms per attempt. Reuse one
in-memory batch for 30 seconds while the eligible addresses, keys and
privacy generation stay unchanged. Drop the batch with the gateway.
Sealed reads recheck eligibility without network work. No idle timer,
broadcast extension or persistent desktop cache. Exercise a routed-only
peer, cache reuse and policy withdrawal in the LAN contacts loopback test.

Per connected phone, deliver the first roster change immediately and at
most one roster hint every four seconds under continuous observation. Keep
one pending change across competing events. This leaves room for the phone's
1.2-second directory coalescing delay within a ten-second presence lease.
No roster changes means no timer or directory request from this path.
Message and private remark changes keep independent admission. Always
recheck phone authorization before publishing. With freshness negotiated,
compare a process-local stamp of the metadata epoch, devices, addresses,
roles, membership and current public evidence. Scan only the live roster
once per admitted hint. No history scan, storage access or contact lookup
is needed for an unchanged observation with an active projection. Retain
one stamp per subscription, one verified projection per foreground phone
and at most one pending verification per socket. Exercise
`phone_roster_hints_keep_the_last_change_across_other_events` and
`phone_directory_ignores_heartbeats_but_observes_rename_expiry_and_return`.
Measure phone HTTP requests separately from WebSocket operations and verify
that navigation returns to the same renewal cadence after use.

After an offline transition or offline startup, coalesce desktop readiness
through the existing directory timer. In chat, refresh the signed roster
once without rebuilding contact rows. Discard late results after suspension,
a view change or replacement of the linked device. The setup prompt uses the
existing directory response and adds no polling. Build the address list on
opening connection details and release the rows and downloads on close.
During manual contact refresh, keep one disabled list. A background
invalidation keeps verified rows usable and skips replacement when the
projection and source have not changed. Build at most one replacement
fragment after the signed read or authorized offline recovery. Replace the rows together. The enrollment fixture
samples pending rows and checks for zero DOM growth across tab changes.

Index at most 2,048 verified contact addresses per active installation.
Reuse unchanged identifiers across roster revisions. Derive only a mailbox
identifier for a new address and discard the index on suspension. Account
subscriptions do not require building the index to connect. Native watches
reuse the same socket on a name, sort order or avatar change. No additional
background timer is needed. Exercise the enrollment fixture's switch rounds
and the office capability tests before changing this budget.

Reuse the foreground heartbeat for desktop latency. Bound discovered
computers to the account roster of 64 and reuse failed connection slots
at their existing backoff deadlines. Exercise four desktop sockets
alongside four LAN and public office sockets. Exercise 26 approved offices
with one disabled, including a late low-latency candidate. Keep at most one
replacement per 30 seconds of healthy foreground heartbeats, with no new
idle timer. Keep recipient and forwarding hints only on current links.
Expire recipient evidence with its verified lease and forwarding evidence
after 15 seconds. Reuse foreground presence replies and the local socket
inventory without polling another partition. On the desktop share four watch permits and four HTTPS reader
permits across configured offices. Limit presence renewal and directory exchange to eight hosts per
pass, retaining the active route and ranking alternatives by observed cost. Reuse a failed slot within its own pool. A private gateway record is
bounded to 16 KiB. Group verified roots by fingerprint in connection details,
retire download URLs on close and check at most two hosts at once on demand.
Release all foreground connection timers on hide. See [connection budgets](network/post-office-federation.md#foreground-phone-notifications).

Across twenty covered chat changes, require zero extra account inbox sockets
and zero extra native inbox sockets with unchanged watches. Count legacy
reconnects separately. Require zero desktop recipient lookups to reopen a
signed contact with stored history. On return to idle, suppress repeat
automatic publication of a confirmed directory revision for five minutes
(up to sixteen entries) and successful passive note reads for thirty seconds
(up to 128 grant and endpoint entries). An explicit refresh rechecks both.
Recheck after expiry on the next ordinary trigger. These process-local
deadlines add no timers or durable state.

On the list or in a desktop chat with a verified contact, account grants
and a matching idle
`participantStream` socket, expect zero HTTPS identity, challenge and
presence requests for ordinary participant renewal. Count socket frames,
directory replication, legacy office traffic and desktop roster refreshes
separately. Exercise the negotiated viewer and socket lifetime test in
`services/public-post-office/custody.test.mjs`.

Start a single check on opening or resuming the active chat. Back off quiet
desktop reads from five to thirty seconds. Fetch at most 32 eligible text
rows. An approved office conversation renews its 15-second introduction on
a five to six second schedule after each check. Stop scheduling when hidden,
offline or in settings. Expire the visible result even if the next read stalls.
Keep only the latest volatile introduction per granted mailbox and discard
expired entries on access. Verify expiry and return to idle with the native
office fixture. Measure physical phone battery and directory load separately.

## Headless post-office nodes

An opt-in proxy listener shares the LAN office's shutdown owner and
mailbox work. Each listener admits up to 16 HTTP connections with a
30-second connection deadline. Upgraded sessions share the existing
office permit pool. Do no proxy polling. The phone keeps at most one
alternate address and one identity probe per paired office. Use foreground
connection failure and existing heartbeat evidence. Bound the probe to
3.5 seconds and space attempts by five seconds after failure or one minute
when checking a healthy remote route. Retire pending work on removal.

Share the existing signed discovery announcement across dedicated TCP
handshakes. The bounded presence extension adds no round trip, background
task, per-drain storage lookup on the relay or idle refresh. Release it
with the listener and its sessions. Verify the signed role, account, device
and port on all five CLI modes in `indexed_relay_cli`. Pair this with
`mailbox_probe_reuses_a_certified_office_only_with_session_presence` on the
participant and the existing legacy parser test. Measure deployed handshake
and reuse counts separately from the loopback connection budget.

For a [subscribed public viewer](network/post-office-federation.md#authorized-foreground-availability),
a renewal without an identity change must use one signed operation and
must not fan out deadline-only pushes. Test the first snapshot, changed
announcement, deadline-only delta, missing version, expiry and withdrawal
in the [public custody tests](../services/public-post-office/custody.test.mjs).
Resolve the union of legacy and direct account admissions once per policy
decision, without a database scan or a new timer. Count overlapping keys
once. Reject over-budget extensions without displacing legacy owners.
The network reader merges at most eight partition pages, each at most eight
records and 64 KiB. Only newly indexed positions write ordering state.
Recheck two owners across restart, a 13-event continuation and withdrawal
in the same suite. These bounds do not measure deployed RPC or SQL billing.

Charge each HTTPS challenge attempt durably on the JS office. Keep at most
128 unspent proofs per active account and
256 device counters in SQLite. Reuse an existing device row across UTC
minutes and reclaim stale rows on admission of a new device. Expire proofs
on demand. The steady-state read itself must write zero rows when there is
no expiry or alert to clear. The `idle signed reads` regression in
[office custody](../services/public-post-office/custody.test.mjs) measures
20 logical changes for 20 empty reads. In an isolated Workers runtime the
same run on a fresh scoped bridge measured 21 writes including the initial
device index entry. Production billing, fan-out and reconnect traffic need
separate observation.

Apply [ciphertext eviction](network/post-office-federation.md#ciphertext-eviction)
only on authenticated growth or an outstanding pressure request. Use the
existing expiry alarm or maintenance owner after startup and at idle. Keep
public admission scans within the 256 live rows for that account. The
indexed selector regression uses 10,000 expired scopes, fewer than 100 VM
steps per selector and no full scan or sort. Reclaim at most one independent
live head per pressure turn and sweep up to 64 expired ID markers. Test a
failed transaction, restart, a late replay and return to an empty work queue.
File reserves retain their own low watermark. A lab limit does not estimate
the production distribution of mailbox sizes or write latency.

Reserve up to four attempts on an authenticated socket. After a verified
inventory proof in the same device window, an inventory request can reserve
up to eight. All transports spend from the same 60-attempt allowance.
Discard up to seven unused attempts on writer eviction or invalidation.
The socket reservation tests measure five logical updates for twenty
ordinary socket challenges, three for twenty verified inventory challenges
and eight for sixty. Reject the sixty-first attempt even across transports.
With eviction before every inventory challenge, charge singly on resumption.
Verify 57 successful operations and three forfeited slots in that minute.
The [quota check](network/post-office-federation.md#check-public-office-usage)
queries the provider on demand without adding a Worker request or SQL write.

The existing inventory writer owns the HTTPS fallback deadline. During
a continuous socket outage with immediate inventory failures it admits
at most four attempts in the first minute and two per minute at steady
state, absent a new link or discovery signal. Verify the five-second
first retry, thirty-second cap and reset with
`unreachable_inventory_backs_off_but_new_connections_start_fresh`.
Count independent socket reconnects separately.

For the native [mailbox extension](network-design-reference.md#incremental-opaque-mailbox-synchronization),
an authenticated probe uses one policy transaction. On empty and populated
mailboxes without due expiry, require one arrival lookup, one durable
cutoff read, zero history view openings, zero body reads and zero row
changes. Opening and validating a finite view uses two arrival and cutoff
reads. Keep that stronger binding for history consumers. There is no new
startup or idle work, cache or connection. Verify the first delivery,
retention and storage failure with the `mailbox_probe_` regressions and
`short_attachment_expiry_reclaims_only_its_mailbox_and_cannot_be_replayed`.

Count HTTP requests through the entire challenge and response, including
identity verification. After the initial subscription, the negotiated
foreground fixture completes directory, presence, read and deposit work
with zero extra HTTP requests on an idle matching socket. An ordinary
authenticated operation still uses two request frames including the challenge.
Allow one complementary presence or availability frame to wait for the
existing in-flight slot under its own deadline. Drop it on cancellation
or session replacement. Check negotiated mailbox presence, inventory and
broadcast paths independently of the phone. No additional
connection, repeating task or persistent session cache is needed.

For a participating viewer, reuse the current signed directory page only
for accounts covered beyond the next foreground renewal. In six steady
seven-second turns with five mutually visible phones and three LAN offices,
the isolated Worker avoided 120 individual account lookups and all 62
extra phone HTTP requests. Verify 20 observations on every turn and check
missing, expired and revoked records separately. Allow at most one lookup
per uncovered authorized interest, with four in flight. Measure
startup, recovery, message volume and production duration separately.

On a [storage outage](network/post-office-federation.md#foreground-phone-notifications),
reuse the existing listener or delivery deadline. Retain at most sixteen
pause entries per browser runtime and one deadline per native pinned client.
Issue no identity probes to that endpoint while paused. Release a failed
socket slot to a waiting alternative. No startup data, durable retry record
or dedicated poll is required.

[Network forwarding](network/post-office-federation.md#forward-new-mail-through-a-trusted-network)
resolves one account default and at most 256 device overrides in the
existing account partition. Change the inherited generation on a signed
edit or withdrawal. Never fan out one write per installation on a read.
Keep the existing eight-envelope, 64 KiB wire page and verify at most
eight additional custody signatures per bridge page. Reuse the existing
expiry alarm, native mailbox retirement and change notifications. No
additional startup fetch or recurring settings work is required.

A public office stores at most four peer tickets per retained envelope
(1,024 per full 256-envelope partition). Tickets reference the original
ciphertext and retire on deletion or eviction. A due alarm takes at most
four envelopes and permits one identity check per distinct pin and one
transfer per ticket, with a shared six-second timeout per destination.
Four same-peer envelopes take five HTTP requests on a cold page and four
on a warm page. Keep at most four confirmed compact capabilities per
account in memory for 60 seconds from challenge start. Invalidate on
failure and refresh only on demand. Arm the first attempt immediately.
Measure source custody through verified peer receipt on the source clock,
separating scheduling, preparation and transfer from client delivery.
Binary framing saves one byte per envelope byte plus ten bytes of JSON.
Each account keeps at most 256 ephemeral outcomes in memory, with up to
60 seconds of positive evidence and 15 seconds of negative evidence.
A cold account has no hints. Reuse presence responses without extra reads
or probes. Do not infer end-to-end latency from request counts. Verify a redirect and a forged
receipt each retain one ticket, a valid retry leaves one copy and no ticket,
and withdrawal prevents another transfer. Idle offices do no peer polling.

A managed LAN office admits six upstream scopes across its CLI and profile.
Two services can each use one directory, one account and one transit session.
Keep one in-flight page per scope, independent reconnect backoff and the
existing shared 512-entry profile bound. Verify six accepted scopes and
rejection of a seventh. A manual phone connection check uses a single
identity check and scoped read flow without introducing a polling timer.

[Independent directory queries](network/post-office-federation.md#public-discovery-through-a-lan-office)
reuse the foreground renewal and inventory socket. With publication enabled,
use the native directory change watch, reconnect and a coalescing change
hint. An initial pull is allowed once per connection. Batch for 150 ms
and share the existing 1.1-second admission interval. Bound each exchange
to 32 announcements and 60 KiB per page, 128 pages per turn and two retries
five seconds apart after failure. A new origin or connection starts new
work. For a newer deadline on the same signed announcement, coalesce until
the earliest prior deadline has eight seconds left. Re-read the directory
when due. A new device, a newer changed announcement or a required pull
flushes the batch. Keep one pending wake and no queued payloads. The
steady-renewal test exchanges nine batches for sixty one-second changes
to a fifteen-second lease. Keep at most 2,048 device deadlines and their
verified 64-byte signatures per connector and 1,024 live
entries per pinned source at the public office. Reclaim expired entries
on access without writing a table or arming an idle poll. Verify fan-out
before a first viewer query and check that imports do not echo. Measure
high-cardinality convergence separately from the two-site check.

For legacy query forwarding, bound a carrier to 64
volatile viewer tickets, four pinned bridges, one dispatch per viewer
device per three seconds, 64 signed interests and 64 KiB of returned
records per page. Retire tickets on the next operation after their 15-second
deadline. Each native connector buffers at most eight 24 KiB requests,
verifies one at a time outside the socket reader and drops overflow until
the next lease. Idle and startup require no additional network requests,
timers or storage scans. Measure active forwarding separately from idle
mailbox reads. Verify a positive match with a different inventory account
and confirm that revoke or hide stops fresh observations.

Build indexed offices with the default 512 MiB or explicitly select
`MESH_TALK_INDEXED_RELAY_MIB=1024` at compile time. Use the same admission
and maintenance owners on startup, append, expiry and return to idle. No
new scans or timers are required. Allow for SQLite indexes, free pages and
WAL in addition to the estimated charge. Run
`indexed_capacity_preserves_count_and_byte_slack`,
`full_attachment_budget_recovers_before_another_append` and the plaintext
reservation tests with both settings. Check pressure retirements, failed
exchanges and recipient confirmation under comparable load before expanding
another office. A larger budget cannot guarantee convergence across offices
with different retained sets.

Verify the [effective budget](network/post-office-federation.md#verify-the-indexed-office-budget)
before a swap and once at managed startup. Reading a build constant requires
no storage query or recurring task. In
`pressure_recovery_stays_quiet_when_the_retained_set_fits_again`, exercise
three successive pressure retirements with no new client input. While
the other office offers the missing IDs, require zero new commits and
visibility changes on the evicting office. After the retained sets agree
and headroom recovers, require three exchanges with zero mismatched
mailboxes, additional event commits, visibility changes or retirements. Check
`short_attachment_wire_horizon_does_not_restart_an_equal_exchange`
in both directions and keep the exact expiry boundary. Distinguish mailbox
backpressure from inventory preparation in the service report.

For an active [conditional inventory](network/post-office-federation.md#unchanged-federation-refreshes)
with a changed stamp, recheck at most 16 additional commit ordinals once
before staging the selected page. Keep the existing session, deadline and
mailbox limits. No extra frames, persistent state, startup scan or idle
work are needed. Exercise the same-mailbox race over TCP, a different
mailbox and a 17-commit gap. Measure consecutive sends in each direction
separately from single messages and offline recovery.

In a full inventory page, inspect the append range only on the first
previously populated mailbox changed since view capture. Inspect at most
16 indexed commit keys per affected raw page, with no body reads, new
timer or persistent state. Verify one range scan for two changed mailboxes,
zero scans for an unchanged page and early rejection at 17 commits in
`full_inventory_keeps_the_exact_page_across_a_bounded_append_tail`.
Check retirement, cache replacement, delivery on the next exchange and
zero writes after settling in `full_inventory_rejects_a_retirement_between_appends`,
`selected_digest_is_append_stable_but_a_replaced_digest_retries` and
`full_inventory_sends_the_captured_digest_then_delivers_the_late_append`.
Verify a paced follow-up on the same connection in
`reusable_exchange_defers_an_append_between_inventory_pages`. Require zero
additional authority read authorizations on five warm passes in
`warmed_session_guards_and_network_reads_reuse_bounded_compilation`.

Carry at most one retiring ID from the current origin check, with zero
additional SQL statements. A blocked ID uses one of the 16 comparison
slots. It cannot prevent another selected mailbox from transferring or
start a retry loop of its own. Exercise a mixed round, a blocked-only
round and recovery after cleanup over TCP in
`retiring_mailbox_does_not_abort_other_federation_rounds`. Reach pending
retirement by reclaiming the last local envelope. Require recovery of the
other eligible ID in that mailbox while the evicted ID stays absent.

Use one validated scope observation for the retained count, lifecycle,
destructive epoch and revision within the same transaction. The fixture in
`mailbox_version_reads_reuse_the_validated_scope` checks 32 watch tokens
(eight empty), an unchanged delta and 24 inventory entries. Separate
version lookups previously ran 32, one and 24 times respectively. Require
zero repeats and zero body reads. After expiry and physical cleanup, the
watch token and delta cursor must agree on the surviving empty scope's
version in `watch_token_expiry_is_read_only_and_destructive_recreation_changes_identity`.
These statement counts do not establish fleet I/O savings or delivery time.

On a missed final equality acknowledgement, retain at most one additional
stamp pair and checkpoint per existing peer slot (256 slots). The responder
selects one exact base before reading any tail. No additional scan, worker,
frame or persistent write runs at startup or while idle. Check a single
subsequent mailbox transfer against 512 populated mailboxes. Require fewer
than 256 cumulative SQLite row changes across both endpoints, durable receipt
of the new event and zero changed rows on the next unchanged refresh after
convergence.

For scheduled V6 [inventory rounds](network/post-office-federation.md#unchanged-federation-refreshes),
bound work by both the existing mailbox count and remaining time. Track one
maximum duration per active round and a continuation flag per connection.
Keep the 30-second deadline and existing per-peer continuation delay of
100 ms to 5 seconds. No new idle timer, storage or startup work is needed.
Exercise two mailboxes with simulated 16-second reply delays, then clear the
delay and require both exact events on one connection and a drained refresh.

For active indexed federation, bound the requester to four Followup frames
per Have exchange. Each frame retains the existing 512-event, wire-size and
4 MiB allocation accounting limits. This allows up to 16 MiB of selected
event charges in one burst. It does not increase Have admission, create an
idle job or extend the exchange deadline. Verify ordered recovery after a
mid-burst disconnect with
`budgeted_federation_reconciles_chunk_frames_in_bounded_bursts_after_disconnect`.

Allow up to four outbound office owners per process. Each reuses its own
bounded socket, reconciliation and backoff. Stop all before joining them.
On admission of a new upstream envelope, check at most 512 export scopes
in the custody transaction. Do no periodic echo scans. Exercise a blocked
upgrade alongside a healthy office and verify independent restart cursors.

With a shared upstream writer, keep one urgency bit per admitted mailbox
and alternate eligible live changes with the ordinary scan. A first snapshot
uses the ordinary scan. Run one presence exchange, import page or export
slice per ordinary turn. Rotate even on failure, subject to authorization
and retry deadlines. Alternate pushed reads and directed arrivals when
both stay ready on one mailbox. Yield after a paced upload commits its
cursor if the page has more work. No idle scans or timers are added. Exercise 64
pending mailboxes with a continuously changing last mailbox and a delayed
retry. This measures scheduling fairness independently of network latency.

During signed inventory reconciliation, restore existing ungated export
eligibility in one bounded query across at most 512 scopes. This does
not start per-mailbox requests. Keep the eight-ID limit per route across
retries. One failed head can retain its place for one retry at the existing
five-second deadline. Overflow, disarm and removal retire retry state.
Exercise 64 changed routes, a pushed read during backoff, and the separate
scan cursor. Bulk history must wake the mailbox watch without filling the
64-ID arrival ring. At most 64 newly repaired IDs can be promoted once via
a verified terminal offer within 120 seconds. This volatile FIFO evicts
at capacity and checks expiry on use without an idle timer. Exercise the
race in `trusted_sql_relays_reconcile_actual_opaque_events_over_tcp_noise`
and the bound in `directed_repair_promotions_are_bounded_expiring_and_single_use`.

An open delivered DM can read its own timings once per
delivery wake with one in-flight read and one pending bit. Closing removes
the subscription without an idle timer.

[Directed handoff](network/post-office-federation.md#directed-live-handoff)
uses one volatile ring of 64 committed IDs, at most eight pending IDs per
admitted route, 256 learned next hops with a two-minute lifetime and no
periodic discovery work. Share 64 pending or active hints across two
outbound slots for both directions. Keep at most 256 recent participant
locators for two minutes. Each of the 64 existing watch sessions can
replace at most 64 volatile locators. Retire them with the connection.
Learn the previous hop on a committed export within the existing
256-entry path cache. A return lookup takes no additional network turn,
timer or storage write. Exercise competing participants through real
authenticated links in
`live_chain_requires_terminal_outlet_deduplicates_and_preserves_age`
and verify fallback and cooldown in
`upstream_prefers_the_export_sender_but_still_checks_each_candidate`.
An overlapping transit notification retains a single durable ticket
and one frame per eligible reader. It must preserve both current
mailbox priority and repair of the older work.
Retire an unsent hint after 120 seconds. When work remains, alternate an ordinary turn with
a turn for the newest eligible hint. Keep one bit of scheduling state
and inspect at most 64 queued positions per selection. At capacity,
replace the oldest parked hint or, with active work, the newest untried
waiting hint. Keep retry age and the ordinary head across bursts.
Exercise both occupied slots in
`a_full_live_queue_serves_new_mail_and_preserves_the_waiting_head`.
Require the exact latest ID by the third real handoff with eight older
deposits and no repair in
`fresh_live_mail_overtakes_a_burst_during_frozen_inventory`.
Fold the first route retry
or expiry into the federation loop's existing deadline. Never wake solely
for a busy slot. Rank at most two free candidates per direction in a
single pass over the edges per direction and dispatch decision. No idle
scan, extra task or durable route write is needed. Keep only the
retry and expiry instants per failed neighbour and direction. Exercise
one-second recovery and the 30-second repeated failure penalty across
mailboxes with `a_failing_neighbour_only_gets_one_fast_probe_across_mailboxes`.
Require the exact ID to arrive within five seconds after a single
authenticated disconnect on loopback in
`live_mail_reconnects_after_authenticated_transport_loss` and
`upstream_return_reconnects_after_authenticated_transport_loss`.
Exercise
`upstream_return_reaches_participant_during_frozen_inventory`,
`watch_scopes_retire_on_replacement_and_disconnect` and
`recent_participant_hints_are_bounded_and_expire_even_when_idle` and
`route_backoff_delays_but_does_not_discard_committed_mail`. Limit each
mailbox and neighbour to one slot. Allow at most two sequential attempts
of 1.2 seconds each, including retries after transport failure. Keep two
inbound handlers with a three-second handshake budget. Each inbound path probe considers at most
two of 256 authenticated neighbours seen within 120 seconds. Cap a path
at six offices and delegate at most seven further attempts per initial
probe, each with a 650 ms child deadline. A failed child transport cools
for five seconds. Never refresh a route on an idle timer. Regular inventory
retains its eight slots. On a foreground phone allow one extra reader for
a live hint while another conversation is busy. Serialize each chat.
Limit receipt recovery after a lost transport response to one extra upload
per foreground read pass. Reuse the envelope, refresh the proof and keep
normal retry ownership after another failure. An equal mailbox head with
pending work costs zero page reads. After custody a repeated head costs
zero network requests. Exercise both cases across a reload in the
[phone pair fixture](../scripts/validation/pwa-phone-pair.mjs).
Check `cold_discovery_can_offer_before_first_inventory_and_retry_another_peer_once`,
`occupied_peer_and_mailbox_do_not_block_a_second_direction`,
`live_chain_requires_terminal_outlet_deduplicates_and_preserves_age`,
`live_mail_overtakes_a_frozen_inventory_on_the_same_peer`,
`live_handoff_requires_current_outlet_and_preserves_history_and_origin`
and the Worker custody test for contiguous delivery without a read, gaps
and legacy notifications. These tests do not measure device wake time or
a sustained load percentile.

Apply the headless CPU and private-memory targets to the dedicated post-office
process, including its attributable helpers. A relay stays available to receive
connections, serve mailbox requests and maintain required protocol leases while
quiescent. Its steady idle work must remain bounded as retained ciphertext,
offline participants and configured federation peers grow. An empty store alone
cannot establish the retained-workload result.

- At startup, restore only the indexes, authority and bounded cursors needed to
  accept traffic. Keep migrations, backlog catch-up and recovery measurable
  separately. Report time to accepting requests, peak memory and I/O.
- In steady idle, wait for ingress, committed mailbox or topology changes and
  the next real expiry, lease or retry deadline. Unchanged federation inventories,
  empty drains and repeated unreachable peers must settle or back off. Sample
  both an empty relay and a populated relay after warmup, including CPU, memory,
  wakeups and disk writes. Observe the full hour to claim the write target.
- For a warmed, populated and converged post office, target at most 10 MiB of
  process-attributable disk reads and 2 MiB of writes in one full quiet hour.
  The same run records initial, sampled peak and final RSS and open descriptor
  counts at one-minute intervals to support post-load retention analysis.
  Use operating-system disk counters and check custody, expiry and federation
  progress over the same window. Report active work separately. A five-minute
  average above 3% of one logical CPU is a field investigation threshold;
  the controlled headless idle CPU target remains 0.5%.
- Under traffic, measure delivery and custody latency, queue depth, memory,
  CPU and I/O. Verify bounded batches, overload handling, restart recovery,
  federation convergence and return to idle. Keep receipt meanings, retention,
  authenticated scope and convergence guarantees intact.

Use the existing [relay resource contracts](network/post-office-federation.md#indexed-relay-runtime-and-resource-bounds)
and [event and scheduling owners](architecture/event-driven-design.md#schedule-work-by-purpose).
Record platform, binary, topology, load, sampling window and missing evidence
alongside every result.

### Desktop feature switches

Apply the local account policy before starting accept and replication tasks.
The node keeps five watch senders for forum, moments, status, Drive and Drive
sharing. A settings save wakes only changed gates. Reuse the saved-post
worker's coalesced notification to release subscriptions or reload watched
authors. No idle timer, background settings read or new network probe is needed.
Drop disabled workspace views and reject stale command leases after reactivation.
Exercise the sidebar switch regression, account settings round trip and forum
loopback rejection. Measure startup, idle and transfer cancellation separately
on a native host before claiming latency or memory improvements.

While reviewing Drive permissions, read the first access page and the visible
page together. Reuse one request on page zero. Keep at most two 50-row pages
and one [shared deadline](../frontend/src/features/chat/drive/driveScheduling.ts)
per visible review or generated link. Defer expiry refresh during revocation.
Hide and minimize cancel the deadline. Recompute absolute expiry on activation
before reading. The synthetic-clock regression checks 32 reviews sharing one
WebView timer, zero while hidden and zero after retirement.

Drive creates no reader at startup. In Network resources, render the first
page immediately and batch subsequent changes behind one fixed 80 ms deadline.
Flush the last change on completion. Park queued reads and automatic placement
between files while hidden. Retire waits on navigation without freeing an
in-flight native slot early. The 20-source regression checks the first result,
the 80 ms batch and the final result, then no extra reads over 60 idle seconds.
These are deterministic scheduling bounds. Native CPU, memory and network
latency still require device measurements.

On foreground activation or explicit copy, check one issued grant against
successive 50-row pages, stopping on the exact match, the last page or read
failure. Keep only the current page for this check. Do not poll for claims.
Local file listings return the validated breadcrumb and resolve at most 100
distinct parent names for search, trash or shared rows. These labels stay
off remote entry advertisements.
Check public-grant ordering across pages and revalidation before link creation.

### Device assistance settings

Keep four upload counters, two confirmation times and one pause deadline per
runtime. Charge only completed writes, without duplicating payloads. Read
snapshots on panel open, explicit refresh and pause changes. Use one
runtime-owned waiter with no recurring timer or disk writes. End its deadline
on resume or runtime retirement. Exercise the group chain, peer mailbox and
member media fixtures and the NetworkSettings refresh and owner-change tests.

The optional declared-sharer filter uses existing signed group preferences.
When disabled it adds no offer lookup. When enabled, capture at most 64
manifest scopes plus one overflow check per network view. Recheck the current
declaration in memory before export. Suppress cached bodies on overflow.
Do not add discovery traffic, contribution counters, polling or idle writes.
Exercise absent, enabled and withdrawn declarations in the group chain fixture.

Load permissions with the current local account settings before network launch.
Read the effective attachment cost on opening the automatic assistance panel,
after a temporary change or on explicit retry. Do not poll while idle. A
changed policy reuses group reconciliation and the existing file pull wakeup.
Keep forwarding admission bounded by the existing call limits, and retire
revoked routes without waiting for the meeting to end.

A client mailbox worker parks on settings while disabled. With no helper
route, wait for roster changes. With a route, allow one sequential receive
round per minute after the last round, up to 16 contacts, five seconds per
contact and 16 responses per contact. Reuse delivery retries for uploads.
Renew a 72-hour grant in its last day. Expire at access and sweep hourly
while hosting. Bound storage to 32 grants per recipient, 128 live envelopes
per recipient, 1,024 live envelopes and 16 MiB of encoded bodies per profile,
plus 1,024 short-lived duplicate markers. The byte budget excludes database
overhead. Exercise expiry, duplicate collection, quota refusal, restart and
three-party loopback. Track physical LAN wakeups and battery cost separately.

### Distributed group audio

Allocate a worker only for an admitted live track. Use one upstream subscription
per remote site, capped subscribers, datagrams and leases, with no persistent
media history. Limit the browser's outstanding encryption and playout work; only
monitor route health while peers participate. After leave, measure closed UDP
allocations and released capture. During an eight-device call verify all 56
receive directions and count cross-site packets independently of listener count.

Use the existing 2.5-second meeting health check for local forwarding. Allow
one outstanding status request per room. With no peers or consent, issue none.
Always-allow participants query activity only while hosting local tracks.
Automatic participation reserves at most eight remote listener copies across
speakers, counting each speaker's larger generation during replacement. The
existing two-generation bound limits transient overlap to sixteen copies.
Automatic participation requires five seconds of healthy observations. A
restricted or unknown network, failed observation or low power withdraws the
offer. After a slow authenticated bind (over 300 ms), UDP send failure, repeated
capture queue saturation, stalled playback or more than 12% loss in a qualified
three-second window, wait 20 seconds before qualifying again. Keep only recent
monotonic timestamps on each bounded track. Test withdrawal during setup and
verify that leaving stops sampling. Measure real uplink and power use separately
on each target system before claiming improvements.

## Phone launch and offline updates

Only the IndexedDB version-change transaction checks pre-v4 compatibility.
Read one local identity. If missing, inspect at most one key per store to
distinguish an empty install from orphaned data. Let IndexedDB build the
outbox indexes. Never replay history, copy message bodies or poll blocked
windows on startup. Normal launches and idle sessions incur no migration work.

Run touch feedback only during interaction. Bound a message gesture to one
hold timer and share one expiry for its shortcut or copy confirmation. Clear
them on exit or suspension. Highlight at most 64 matches in the active
result. A back gesture reuses the rendered directory while inert and
starts no reads or observers until committed. Verify drag, cancellation,
selection and recovery in the enrollment fixture. Keep blur on small
controls and provide opaque and reduced-motion fallbacks. On viewport
changes reuse the existing coalesced callback to constrain open controls
to the visible area, including browser zoom. Use declarative touch actions
on the installed surface and limit WebKit gesture cancellation to that mode.
Do not intercept every scroll event to keep the page scale stable. No polling
is needed. Load both UI sheets in parallel with startup. Release their startup
listeners on completion, including failure. Keep the inline recovery entry usable
when either sheet stalls. The first frame can schedule one check at 600 ms.
Only a frozen animation clock needs the remaining four-second repair deadline.
Cancel the pending deadline at load. Never keep a launch timer running on idle.
Reserve header space in layout. Keep the installed top edge opaque and
independent of the scrollers. Reuse the viewport frame for keyboard offsets
without extra observers, polling or per-scroll measurements. Check the
[installed edge](decisions.md#keep-the-installed-phone-layout-stable-during-touch-gestures)
before and after keyboard panning. Reuse that single frame on blur, window
resize, tab switch and resume. With no editor, an installed Apple window
must occupy the full CSS height even after a stale keyboard event.
Search reuses the bounded recent rows and
keeps one in-memory reading anchor only while open. Neither a directory
warning nor a delivery label schedules a read, retry or layout observer.

Use one directory and one editor across tablet and phone layouts. Resizing
must not open another message reader. Bind at most one pending notification
target to the current document and drain it on readiness events. While
offline with a local directory, repeated returns must make zero automatic
desktop challenge requests. Preserve local trust and note data. Verify
these transitions in the [shell fixture](../scripts/validation/pwa-shell.mjs).

Installed WebKit notification recovery runs at launch and on visible
transitions with permission. A displayed push can update one scoped
record containing two distinct opaque hints at most. Ignore hints after
three minutes, consume them once and replace them on subsequent activity.
No idle timer, network read or background chat decryption is needed.

Keep each mandatory offline shell, including development icons, within its
1 MiB regression budget. Check the worker file list with real protocol
bindings before deployment in `scripts/validation/pwa-wasm.mjs` and
measure uncontrolled and controlled navigation separately (under 2 s and
500 ms in the [enrollment fixture](../scripts/e2e/pwa-enrollment.mjs)).
Report the OS-selected startup image separately. It must not be required
for offline readiness. Recheck these budgets against measured startup and
repair cost when adding capabilities. Do not count all screen variants as
one installation or use an in-page mark to claim icon-to-frame latency.

Office setup must add no idle checks. A manual access check permits one
selected address with a six-second request budget. Discard results when the
view or account changes. Build QR codes only on the separate operator page,
outside the offline shell. With real bindings the setup flow measured
1,031,616 bytes for Stable and 1,043,755 for development. Chromium fixture
launches measured 293 ms cold and 41 ms controlled, with no warm transfer.
WebKit development launches measured 350 ms cold and 85 ms controlled.
These figures exclude camera and physical mobile network latency.

After verification the host can wait for one WebView preparation reply
for at most two minutes. Hold no session, runtime or resource-table lock
across that wait. A failed preparation creates no invitation. Once prepared,
a verified desktop issuance owns one pending code and one single-use local
receipt. Forward at most one authorization bit to its WebView. Release the
wait on consumption, withdrawal, replacement or the two-minute deadline.
Keep the existing countdown as a fallback if notification fails. Closing
the QR stops the countdown and uses the existing eight-second notice.
No watcher runs at startup or idle. Test canceled and expired invitations,
late receipts and successful dismissal without an extra stop command.
Conceal expired codes independently of any queued authorization result.
The visible sync and browser-grant lists read device labels on roster
changes and owner-scoped document invalidations. Coalesce changes during
a directory read into one follow-up after the original operation settles.
Do not poll for names or start reads while hidden. Retain the latest
revocation set in the current login and runtime on a failed refresh.
Replace that set on a successful read and discard it with its owner.
For an expanded web grant list, include one gateway inventory read in
the same tracked refresh on document changes, even for an empty list.
Keep settings edits intact. Suspend removal during the check and drop
unverified actions on failure. In `LinkDeviceDialog.test.ts`, three
invalidations during a held response require two inventory reads in
total, with zero reads for other owners or after collapse. During initial
inventory loading, capture document changes before the first result
can publish. Allow one serial reread. A second superseded inventory
must leave grant actions unavailable until a fresh verification.

During a signed-out transfer, one 30-second renderer timeout reveals an
explicit recovery action. Never poll, resend or infer failure on expiry.
A user request attempts one nonblocking cancellation of that exact ticket.
After ten seconds without a reply, show restart and sign-in guidance
without releasing the submission lock. Allow one explicit recheck of
the same withdrawal. At most two IPC requests can be outstanding for
the ticket. Either confirmed withdrawal wins and a negative result
cannot overrule a pending request. A factor challenge arriving after
stop goes to saved-account recovery. Discard the matching credential once
after the challenge arrives, waiting for a slot if both requests are still
outstanding. The native two-minute expiry also applies if neither replies.
Retire the one-shot timers when the
transfer ends or the cancellation resolves. Test both native outcomes with a held reply in
`DeviceEnrollmentDialog.test.ts`.

A signed-out discovery with results performs one blocking-worker namespace
scan for at most 64 signed source IDs. Empty results skip local storage.
Retain only matching sign-in hints with the visible results and discard
them on rescan or dismissal. Recheck the selected account once before dialing
and reuse the publication namespace scan at commit. Discovery adds no
startup or idle work, password derivation or persisted index. Only after
approval does a returning login authenticate the local envelope and read
the existing account keystore on a worker. It requests no history backfill
and creates no staged profile. A second factor retains at most one native
credential, for five attempts within a fixed two-minute deadline. Retries
reuse that deadline and contact no peer. Cancel or replacement clears the
credential. A new installation reuses the single pairing channel for a
publication receipt. The source waits at most 120 seconds after backfill
without a privacy lock. The receiver waits at most five seconds for the
reply, concurrently with activation. There is no idle retry or poll. Track
the remaining lost-receipt risk separately from successful local sign-in.
Stage at most one secret-free registration marker per new profile. Clear
it on confirmation or owner dismissal. When mounting the authenticated
account notice without an in-memory warning, check once for that owner's
marker on a blocking worker, including on normal login and renderer
restart. No directory scan, WebView persistence or background retry.
Exercise return, rescan and late publication in
`device_enrollment::tests::` and `DeviceEnrollmentDialog.test.ts`.

Only an explicit image paste or file selection on a visible pairing
screen may start a screenshot decode. The desktop sign-in form checks
both image dimensions against 4,096 pixels before allocating a bitmap.
It retires the decode on source change, rescan or dismissal. No startup
or idle clipboard read, decoder, discovery poll or camera is required. Allow one PNG or JPEG of
at most 4 MiB. Decode a frame with a longest side of at most 1,200 pixels
in the existing QR worker. Cancel on hide or navigation and release the
worker after five seconds. The desktop fixture checks that the image and
invitation stay local until the user confirms.

Bound updates to six simultaneous file checks or downloads. Reuse only
verified same-scope responses. Keep the old version available until activation,
discard failed candidates and retire old caches on activation. If the first
install loses its registration, coalesce reconnect and foreground signals
through the existing update control. Start at most one registration while
it is pending. Do not retry a discarded registration on the idle timer.
Use the matching active controller for local version and offline status
without waiting for a network check. During a submission retry, keep
settings and other conversations responsive. Hold the submission lock
across reconnect in the tablet fixture and verify navigation before release.
Bound automatic recovery returns to one per tab and app scope in 30 seconds.
Test a changed file, a missing file and a damaged file in one update, counting
actual network requests. Launch artwork is static at rest. Motion is finite, respects reduced
motion and must never delay interaction or add an idle timer.

## Apply to every feature

Before implementation, identify the owning producer, its meaningful trigger,
bounded work unit, retained resources and stop condition. Review all three phases,
including costs introduced in another process or on another device:

| Phase           | Required design and evidence                                                                                                                                                                                                                                                                                                                                                                                             |
| --------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Startup         | Load indexed summaries and the active conversation's bounded page first. Defer inactive history, attachment bytes and optional features until demanded. Avoid decrypting all history, rebuilding unchanged indexes or republishing unchanged state at each login. Measure time to usable UI, peak memory, bytes read and writes separately from catch-up; migrations need resumable bounded progress.                    |
| Idle            | With unchanged inputs, settle business producers and avoid business-data writes. Use scoped events and exact next deadlines; coalesce noncritical repair into the existing serial queue, normally at least five minutes apart. A heartbeat, read, empty reply or offline device must not restart historical work. Verify visible and hidden states, including renderer/helpers and remote work triggered by this client. |
| Active business | Bound each query, decrypt, decode, transfer and rendering turn by items and bytes. Drain real available work promptly with backpressure and cancellation; user interaction and reception must remain responsive. Measure latency, peak CPU/memory and I/O for send/receive, catch-up, search, media and navigation as applicable, then prove resources settle when work finishes.                                        |

For retained outgoing messages, query the recipient account for account DMs and the addressed device for existing envelopes, using the ten-day send-time window on its online transition. Reject expired references before reading message bodies. Receipt processing has its own trigger.

For explicit group data, keep one earliest cooldown wake across journal
pages. Consume it before rechecking the durable work. A retired candidate
can cause one final scan but cannot keep a timer alive. Share the existing
two attachment slots. After local admission contention, retain the worker
deadline through the next attempt so repeated contention cannot renew the
first 500 ms retry. Check the [retry owner](architecture/scheduled-work.md#choose-an-existing-owner)
with optional history disabled and no unrelated activity.

Gate optional reuse on both supply and demand. For [sticker delivery](features/customization-packs.md#sticker-message-delivery),
no local sources means zero pending-file pages, even on repair. Use the existing
account-scoped personal metadata load (up to 2,048 rows, 2 MiB) when there is no
pack. Never load artwork to decide whether to query demand. With sources, keep
32-row turns, serial registration and a bounded retry from the first page.

For [Control capability recovery](network-design-reference.md#g-linking-and-ongoing-account-synchronization),
use the current page result and selected peer set. A capability gain may set
the existing local maintenance bit once. Repeated positive probes must leave
it clear. Do not add journal scans on every reply or periodic refresh work.

Do not classify a permanently retrying historical queue as an unlimited active
workload. Distinguish actionable progress from blocked work, record its outcome
and retain a bounded retry deadline. Successful reads, metadata comparisons and
already-held custody are not new user data. Serializing unnecessary work or
lengthening a timer alone does not establish that its cost is justified.

For every affected phase, the PR must state the trigger and stop condition,
resource bound, selected regression and measured result or explicit evidence gap.
Exercise unchanged inputs, growing history, unavailable dependencies and owner
replacement where applicable. Compare the same workload before and after; verify
return to idle and memory reclamation after repeated use. Do not infer low power
from a quiet disk, fast startup from a blank window, or bounded memory from one
snapshot. Existing misses remain explicit follow-ups with an owning module and
reproduction; never describe a passing correctness test as performance acceptance.

### Desktop workspaces and forum refresh

Read navigation preferences in the existing settings snapshot. Use media
queries for pointer and split eligibility. One ResizeObserver on visible
chat tracks the 620 px list breakpoint and clamps the divider to keep 400 px
for chat and 420 px for the other page. Release the outside-pointer handler
and chat selection subscription when the temporary list closes. Resizing, opening a temporary menu and switching panes must not
write settings or start a polling loop. Admit at most one layout patch at a
time. Cancel the single 15-second feedback deadline on settlement or runtime
replacement. A manual readback is single-flight and never releases a pending
writer. Detach the shortcut and media listeners on unmount. Retain the same
chat and workspace elements when the bar changes. At 1040 CSS pixels the
72 px bar and 6 px divider leave 962 px to split, and hiding the bar leaves
1034 px. Check long-history frame times and native title-bar hit testing on
the target platform separately from headless component geometry.

Keep one pending focus key per retained pane. Resolve it during the existing
local read completion without polling. Appearance settings keep at most one
current choice per language and theme and one acknowledgement per layout field.
Use the existing native writer and recovery events. Closing Settings adds no
refresh timer. At 970 × 630 CSS pixels the macOS Forum test checks a zero top
offset with the rail visible. Native traffic-light hit testing remains separate.

Load each auxiliary page on first use. Retain at most one view per destination
in the current runtime and up to eight pending text merges and sixteen unfinished Drive names. Disconnect hidden readers, native drops and page
subscriptions. Switching owners releases all retained views. Reopening a
page projects local state before network refresh. If the open post leaves the
current page, check at most two adjacent local summary pages per refresh.
If still displaced, request at most one author and post ID lookup against
the same visibility rules. Keep the reader independent of the list without
fetching another body or scanning more pages. Check long-post scroll,
native drop routing and late attachment completion after a hide and resume.

Route changes and catalog hints for an open Forum page share one 250 ms
deadline from the first event. Do not poll or extend the deadline on each hint.
A permission change bypasses that delay. Automatic reads leave manual progress
feedback alone. While hidden, finish the current exchange and defer remaining
devices until activation. Closing the page cancels the deadline and listeners.
The [Forum component tests](../frontend/src/features/chat/nearby/NearbyDialog.test.ts)
check zero extra IPC calls over 60 simulated idle seconds including 100 unchanged
contact snapshots. For a healthy, single-page board, 100 hints for one device
in one window produce one remote refresh and two local projections.
These counts do not measure native CPU, network bytes or idle memory.

The [forum exchange](architecture/communication-channels.md#optional-redistribution) uses
one serial index reader and leaves a second slot for bodies. A V2 snapshot
with one summary and no conditional lookups uses six application frames in
the loopback regression, including one bounded redistribution request and
reply. Reuse exact verified grants. Never poll for carriers. Inspect idle
CPU and retained memory separately on native platforms before claiming the
desktop budgets.

Post relay reuses the saved body and managed images. A reader's click
verifies one post and up to two images in the participant transaction.
Keep one selection state per observed permission, with no history of
providers or clicks. The [capacity regression](../crates/mesh-talk-core/src/node/forum_store/tests/relay.rs)
fills 32 slots across originals and reader choices, rejects a 33rd live
entry and reuses a withdrawal slot. Bound inactive permissions to 2,048
per local account and device. Initialize on first forum use and add no
idle task or polling.

In an isolated macOS SQLCipher store with a test key derivation cost,
opening and migrating 2,080 synthetic permissions took 35–80 ms in two
runs. The database grew by 344 KiB. Adding 2,048 more inactive permissions
and trimming preserved the selected post. Nine selections of the same
two 192 KiB JPEGs, including the first save, took 6–27 ms each and retained
393,216 image bytes throughout. These checks used tiny images with padded
JPEG comment segments. Measure full profile migration, decoding and writer
contention separately on release hardware.

### Direct discussion work

The [participant runtime](../crates/mesh-talk-core/src/node/forum/discussions/sync.rs)
subscribes before looking for device-local consent. An unused forum must
stay uninitialized. Without participation or carrying and an eligible
sharing scope, leave the queue empty. Changes coalesce into one wake.
Route refresh considers fresh roster entries and adds work for changed
routes. Keep one queued item per eligible device within the roster limit.
One outbound connection services at most two matches per turn, then yields
to other devices. Revisit backlogs after scanning the other offers.
A negotiated failure gets one delayed retry using delivery pacing.
Stop after 256 turns for a device in one run of queued work. Remaining
history can resume on a new event or explicit refresh. No repeating timer
runs when settled. A carrier wakes the queue once for a committed page of
new evidence or a newly committed closure. Duplicate pages and cursor
changes alone never trigger more work.

V3 adds one actor window of up to 32 entries per direction and match. Rotate
after a selected stream, including a partial one. Revisit unfinished actors
after the other streams have had a turn. Retain at most 1,024 in-memory
scan positions keyed by peer device and grant. A transient sweep ID skips
finished grants during the same queued work. Loss of this state can repeat
scans. A signed action, authorization or receipt never depends on it.
Older profiles rebuild at most one missing actor index per window under
the 4 MiB actor admission cap. This one-time repair can exceed a frame's
processing budget. Measure its worst-case wall time separately.

The [desktop discussion reader](requirements/forum-discussion-requirements.md#p4-desktop-discussions)
starts only for an open post. Use one local read in flight and one pending
refresh. Release the listener when the reader closes. Do not poll or wake
network work for a page read. The [store projection](../crates/mesh-talk-core/src/node/forum_store/discussion/views.rs)
limits each comment window to 32 rows plus one lookahead and one indexed
parent lookup per row. The legacy development format uses a materialized tally for unrestricted readers.
With personal restrictions examine at most 256 contributing actors plus
one lookahead in index order. Label a truncated result as partial. The
[boundary tests](../crates/mesh-talk-core/src/node/forum_store/discussion/tests.rs)
cover 256 and 257 actors, a filtered window and rollback. Measure cold
index creation, sustained invalidation cost and active reader latency
on large profiles in P5.

When a V3 carried tip lacks a matching source checkpoint, allow a bounded
local comparison for up to four records. Recompute the prefix only from
the actor's own ordered, admitted and complete evidence. Longer histories
still use normal inventory. Keep the 1,024-entry checkpoint limit. Exercise
a sweep above that limit under both [P5 layouts](requirements/forum-discussion-requirements.md#p5-release-limits).
The measured unit for unchanged actors is a complete local sweep. Report
network turns separately, including the quiet grant's first turn. A 3.2 s
idle observation covers the negotiated retry delay and cannot establish
sustained idle behavior or CPU consumption on deployed nodes.

Use the [exchange limits](requirements/forum-discussion-requirements.md#capacity-and-what-the-reader-sees)
and the shared 15-second forum deadline. Count plaintext application bytes
across both directions. A replay of a completed inventory must request no
records and leave the checkpoint unchanged. Verify this against the
[direct reader tests](../crates/mesh-talk-core/src/node/forum/tests/discussions/exchange.rs)
and [isolated visits](../crates/mesh-talk-core/src/node/forum/tests/discussions/exchange/carrier.rs).
Measure sustained cross-device fairness, peak storage including the WAL,
chat latency, lock contention and return to idle on native hosts separately.

#### Selective relay sizing

The [native R2 store](architecture/forum-selective-relay.md#native-selective-discussions)
initializes with the existing forum store. It has no startup scan of actions,
periodic work, headless post-office role or automatic refill. An explicit
pull reads at most four own journal entries per 32 KiB frame and retains at
most 256 source cursors per account. Export preview and manual reclamation
each return or release at most 32 items. Release the original supplier
charge on eviction. Preserve authored rows, pins, held bodies and proofs.
Use the shared 64 MiB logical discussion budget, 32 MiB per grant, 4 MiB per
actor in a grant and 8 MiB across grants per remote actor or supplier.
Reserve 1,536 bytes for each live target's deletion. These charges do not
bound database pages, WAL growth, latency or physical free space. Verify
real disk pressure, native idle recovery and sustained throughput separately.

The [R3 exchange](architecture/forum-selective-relay.md#direct-selective-exchange)
subscribes before checking indexed participant choices. Profiles without
the tables need no initialization. Explicit refresh, public export changes
and route or policy changes use the existing queue. No periodic work runs
at idle. A private save, duplicate import or cache trim schedules no refill.
V5 and legacy work alternate within one 256-turn limit per peer. Allow one
delayed retry after a negotiated failure. Each V5 connection has 15 seconds,
256 KiB of application frames and at most two matches. V6 is limited
to one receive-only match on manual fetch with the same deadline and byte
cap. Both versions share two inbound forum reader slots. Keep frames
within 32 KiB.

Offer 32 grants at a time out of at most 256 advertised. Per match and
direction, compare at most one page in each of three phases. Examine up to
256 candidate targets plus one lookahead per page, disclose at most 128 IDs
and transfer at most four objects per frame. V5 and removal passes have
one object frame per page. A V6 live request may stream up to 32 frames
for 128 positions without queuing a page of bodies. Keep 32 control bytes
in reserve after each full frame. Retain at most 1,024 disposable supplier
positions across peers and grants, with no durable delivery journal.
With 4,096 private saves in one grant, the [SQL regression](../crates/mesh-talk-core/src/node/forum_store/discussion/selective/tests/transfer.rs)
requires fewer than 500 VM steps and zero sorts per startup check, offer
query and empty target page, before and after collecting statistics.
The [queue regression](../crates/mesh-talk-core/src/node/forum/tests/discussions/exchange/carrier/selective.rs)
requires the quiet grant to progress on turn two while nine busy items
arrive in batches of four, four and one. Qualify larger inventories,
repeated suppliers, heap use, chat latency and return to idle on a real
release build before enabling adaptive comparison or releasing desktop discussions.

The [R4 controls](architecture/forum-selective-relay.md#desktop-relay-controls)
add no startup scan, idle timer or supplier log. Each open local projection
keeps one in-flight read and one pending refresh, including after a timeout.
Closing management releases its subscription. Page through pins and consent
separately with 32 rows and one lookahead. A manual pull spends one turn.
One trim removes at most 32 unpinned third-party live bodies, preserving
authored rows, holds and terminal evidence. Keep one selection receipt
per account and device. The [storage tests](../crates/mesh-talk-core/src/node/forum_store/discussion/selective/tests/management.rs)
check rollback, restart and independent retention. The [reader tests](../frontend/src/features/chat/nearby/DiscussionPanel.test.ts)
check read coalescing, closure, local management and explicit continuation.
Measure SQL work on heavily pinned profiles, native keyboard navigation,
active latency and return to idle on release hardware before rollout.

Budget the inventory itself on both endpoints. Test a large catalog,
a single change, a reader with no comparison state and a popular object
offered by many peers. Preserve room for useful work after the inventory
and check retained rows when restarting an interrupted exchange.

The [isolated scale fixtures](../tools/forum-prototype/README.md#selective-relay-at-scale)
use release builds, signed comments and disposable SQLite databases with
WAL and full synchronization. These reference sizes come from one Apple M2
run on macOS 15.4.1. File sizes include the profile, post and grant after
checkpoint. The WAL column gives the largest sampled carrier WAL length
during seeding. Traffic covers encoded application frames in both directions.

| Selected comments | Body | Carrier MiB | WAL MiB | Reader MiB | Initial MiB | Turns | Add one, bytes |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1,000 | 256 B | 0.57 | 3.65 | 0.55 | 0.53 | 3 | 9,217 |
| 10,000 | 256 B | 5.68 | 4.31 | 5.42 | 4.94 | 23 | 10,305 |
| 10,000 | 4 KiB | 44.77 | 4.31 | 44.66 | 41.58 | 184 | 14,337 |
| 100,000 | 256 B | 56.48 | 4.42 | 54.06 | 49.03 | 224 | 20,801 |

At 100,000 comments a new selection compared 365 IDs and fetched one body.
A deletion transferred 31,184 bytes including one proof. Reopening the reader
cost 3,244,698 bytes for reconciliation without a body fetch. A warm pull
with unchanged roots used one 158-byte summary and zero row mutations in
each of 100 trials. An unrelated cache write still caused a full source
index rebuild despite unchanged network traffic.

In the separate one-comment workload, 1,000 suppliers sent 135,320 bytes
in total with flat offers and 8,589,320 with fixed partition summaries.
Each reader stored exactly one comment. Retain the small-offer comparison
when evaluating larger catalogs. The experiment excludes production
encryption, media, authentication, physical network latency, actual disk
exhaustion and service fairness. Journal samples cannot establish peak
storage. No background worker runs between explicit pulls.

#### Selective relay capacity and fairness

Run `./scripts/forum-discussion-rehearsal.sh relay` with normal quotas.
Use the same Cargo build options for each comparison. This R5 workload
exercises the [direct selective path](architecture/forum-selective-relay.md#direct-selective-exchange).
It shares the [encrypted chat fixture](requirements/forum-discussion-requirements.md#p5-release-limits)
with P5. No startup job, idle timer, schema migration or post-office
participation is required. Keep the release gate closed pending native
measurements on an isolated LAN and a release desktop.

- The [loopback workload](../crates/mesh-talk-core/src/node/forum/tests/discussions/exchange/carrier/selective/capacity.rs)
  crosses the 256-candidate boundary with 260 signed comments. Compare
  first and unchanged pulls, restart a carrier with 192 selected items,
  stop the author and fetch only those selections. Recover the other 68
  from the returning author. Replace 64 bodies, deliver those proofs to
  an empty reader and reject stale copies. Count application bytes in
  both directions and receiver commits. Require zero commits for unchanged
  and stale pulls. A separate queue test requires progress on the quiet
  grant by turn two and no more turns or writes over 3.2 seconds.
- The [profile workload](../crates/mesh-talk-core/src/node/forum_store/discussion/tests/exchange/limits/scale/relay.rs)
  checks 1,000 supplier account keys for one object at the store boundary.
  Repeated offers must need no body. Replay duplicate admissions over
  the existing copy and retain one item, actor and supplier charge. Fill
  the 8 MiB supplier quota with independent authors and 4 KiB bodies.
  Check the refused target remains missing. Admit an independent supplier
  and a signed replacement, reclaim 32 cache items and retry. Reopen and
  check the private save, terminal proof and totals. Time a separate
  verification per attempt.
  Sample database and WAL lengths together during admission. Report
  actual concurrent chat samples because progress notifications coalesce.
- The [position test](../crates/mesh-talk-core/src/node/forum_catalog.rs)
  rotates three times the position limit. Evict before inserting at
  capacity. Measure the allocated entry space separately from process
  memory. Include verification buffers, SQLite and transport in native
  peak memory measurements.

These authenticated loopback scans used a 24 GiB Apple M2 host on macOS
15.4.1, the test KDF and an unoptimized core. Bytes cover both directions
including negotiation. The largest turn rose from 5,535 to 47,385 bytes
when the reader could request more short comments in one connection.
The maximum-length regression interrupts a stream before receipt and
requires all 64 comments of 4 KiB each to arrive across two bounded turns on
retry. Keep the no-write assertion on unchanged and stale pulls.

| Reader and source | New objects | V5 turns | V5 bytes | V6 turns | V6 bytes | Receiver commits |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Empty carrier, original author | 260 | 66 | 105,394 | 4 | 96,404 | 260 |
| Same pair, unchanged | 0 | 4 | 8,660 | 4 | 8,660 | 0 |
| Empty reader, restarted carrier while author offline | 192 | 48 | 78,808 | 2 | 71,114 | 192 |
| Same reader, returning author | 68 | 19 | 36,661 | 4 | 31,606 | 68 |
| Existing bodies, 64 replacements | 64 | 19 | 55,289 | 19 | 55,289 | 64 |
| Empty reader, 64 removals and 196 bodies | 260 | 66 | 129,210 | 19 | 121,435 | 260 |
| Updated reader, stale carrier | 0 | 2 | 6,318 | 2 | 6,318 | 0 |

The independent queue run served the quiet grant on turn two and
observed zero turns and receiver commits for 3.2 seconds after drain.
The position deque retained 1,024 slots (144 KiB) across 3,072 keys.
In an isolated comparison, inserting before eviction grew the same
entry layout to 2,048 slots (288 KiB). The four-node test process
peaked at 79,691,776 resident bytes as measured by `/usr/bin/time -l`.

The encrypted profile retained one 7,501-byte supplier charge after
1,000 sources offered the same comment. At saturation 1,118 comments
from 1,118 actors charged one supplier 8,386,118 bytes. The next refused
comment remained requestable. An independent source then supplied a saved
comment and one replacement proof. Trimming 32 and retrying left 1,088
items after restart. During admission the largest sampled database and
WAL lengths were 8,245,248 and 1,268,992 bytes, with a simultaneous
maximum of 9,514,240 bytes. These files include chat and the rest of the
profile. The process peaked at 80,904,192 resident bytes. The 1,118
separate evidence checks took 764 ms in total.

In this run 64 baseline messages had median enqueue and receipt times
of 75 ms and 1,668 ms. During 8.97 seconds of distinct admissions only
three messages were sampled, with medians of 63 ms and 2,180 ms. None
exceeded 20 seconds. The sample is too small to establish a latency
bound or attribute the difference to admission. Repeat with sustained
traffic on otherwise idle hosts. Measure physical LAN traffic and release
desktop memory separately. The 1,000 keys exercise duplicate handling
in the store, without creating 1,000 network connections.

##### Physical LAN acceptance

Run both [paired LAN scenarios](architecture/communication-channels.md#optional-redistribution)
with disposable profiles. Leave the 15-second public presence lease in
force. Each live leg owns one UDP socket alongside its TCP listener. The
existing discovery sender unicasts to one pinned peer. After its startup
burst it sends once every two seconds. Stop and join both activities before
opening the next leg. Check that the author process has exited before the
carrier reopens its profile and writes a reply to the privately saved parent.

The V5 baseline used a Windows 11 reader. V6 also exercised Windows as
a supplier. Both Macs (Apple M2 on macOS 15.4.1 and Intel on macOS 12.7.6)
used the same x86-64 binary per revision, with Rosetta on the M2.
In `physical_selective_capacity` the carrier retained 192 selections, one
private save and 67 cached comments from the original 260. Its new reply
accounts for the extra body on the second leg. The reader cleared its
comment cache after the carrier stopped supplying one selected original.

| Pull | New objects | V5 turns | V5 bytes | V6 turns | V6 bytes | Receiver commits |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Carrier from author | 260 | 66 | 105,394 | 4 | 96,404 | 260 |
| Repeat | 0 | 4 | 8,660 | 4 | 8,660 | 0 |
| Reader from reopened carrier | 193 | 49 | 79,294 | 2 | 71,519 | 193 |
| Repeat | 0 | 2 | 6,350 | 2 | 6,350 | 0 |
| Reader after Stop and cache reclamation | 192 | 48 | 78,842 | 2 | 71,148 | 192 |
| Repeat | 0 | 2 | 6,318 | 2 | 6,318 | 0 |

| Protocol | Author | Carrier | Reader | Initial pull | Author offline | After Stop |
| --- | --- | --- | --- | ---: | ---: | ---: |
| V5 | Intel Mac | Apple M2 | Windows | 13.48 s | 23.96 s | 27.03 s |
| V5 | Apple M2 | Intel Mac | Windows | 15.92 s | 16.56 s | 19.00 s |
| V6 | Intel Mac | Apple M2 | Windows | 1.489 s | 2.868 s | 3.036 s |
| V6 | Apple M2 | Intel Mac | Windows | 2.148 s | 2.793 s | 2.978 s |
| V6 | Intel Mac | Windows | Apple M2 | 3.736 s | 1.578 s | 2.726 s |
| V6 | Windows | Apple M2 | Intel Mac | 2.336 s | 1.291 s | 1.364 s |

The largest turn used 5,535 V5 or 47,419 V6 bytes. A V5 Windows carrier
also served a V6-capable reader after the unsupported probe closed.
The nine-comment scenario delivered four selections plus the reply,
then three selections plus the reply after Stop. Neither scenario
delivered the private parent. Counts exclude discovery, control,
post retrieval, Noise and TCP/IP overhead. Treat individual timings
from test builds with the test KDF on a shared LAN as observations.

Check inbound TCP separately on each supplier. On the Windows Public
LAN interface the same test listener timed out before and after an
opt-in firewall rule and accepted TCP while that rule was active.
The [controller](architecture/communication-channels.md#optional-redistribution)
limits that exception to the fixture and paired host for one leg.
Installed Windows desktop reachability, multicast discovery, sustained
chat under load, isolated-network timing and release desktop memory
remain unqualified.

#### Adaptive relay inventories

The [third-stage experiment](../tools/forum-prototype/README.md#restart-and-adaptive-partitions)
compares the fixed and adaptive exchanges on the same 100,000-comment
profiles. With one known deletion, the fixed exchange used 3,244,698
application bytes and 14 turns to recheck a reopened reader. The adaptive
exchange used one 158-byte summary, zero object lookups and zero row
mutations. It checked both endpoints again after reopening. A private
cache fill caused the fixed source to reindex 100,000 offers. The adaptive
source reindexed zero after the fill, private save and eviction. A new
selection before a restart still compared 365 IDs and delivered one body.

The source file grew by 24 KiB after installing the optional schema and
building the first index. Each slot carries 16 KiB of hashes plus metadata.
The reader remembers one supplier. A different supplier, loss of evidence
or a damaged receipt can trigger a new inventory. Include these costs and
the local summary reads when sizing a larger cache.

With 961 signed comments in a single top-level range, the adaptive path
compared 961 IDs and sent one additional body. The largest leaf carried 75
IDs. At 1,000 comments it carried 80. A subsequent deletion and contraction
to 960 offers preserved the proof and independently retained bodies. Keep
the 32 KiB frame and 256 KiB turn limits during subdivision. Splitting
bounds a leaf, while a changed top-level prefix can still require a full
walk of its descendants. The experiment assumes a single profile writer.
It does not measure competing databases, process crashes, filesystem
corruption, sustained background scheduling or physical network latency.

#### Multiple relay sources

The [fourth experiment](../tools/forum-prototype/README.md#multiple-suppliers-and-small-catalogs)
uses separate SQLite files on an Apple M2 with macOS 15.4.1. The release
fixtures count serialized application bytes in both directions. One
explicit visit does the work. Opening a profile or returning to idle
starts no timer, background scan or network task.

For 1,000 independent suppliers of the same signed comment, flat offers
used 135,320 bytes, the third stage used 8,625,320 and the fourth used
107,320. All three fetched one body. After the first supplier the third
stage changed 999 reader rows and the fourth changed zero. The fourth
reader file stayed at 45,056 bytes after checkpoint. Only the most recent
32 direct supplier and scope observations can contribute to availability.
All expired after 60 simulated seconds.

Each of 40 catalogs contained 256 common comments and one distinct extra
comment. The first sweep transferred 296 bodies. On reopening, the fourth
reader matched 32 sets and checked 12 IDs across the remaining eight.
It received no bodies. A separate reader with all the same content used
the third-stage single-supplier comparison for the baseline.

| Repeated sweep | Application bytes | IDs | Reader row changes |
| --- | ---: | ---: | ---: |
| Third stage | 1,576,660 | 10,280 | 40 |
| Fourth stage | 73,224 | 12 | 0 |

Keep up to 32 completed set keys per fixture profile, including at most
four detailed comparisons with 65,600 bytes of total encoded vectors.
This excludes table and index overhead, the sender index, journals and
content. The 32 short lists can retain up to 7,936 offers in memory,
separate from direct observations. A full cache can keep comparing
uncached sets until one contributes new content. Losing a single local
comment invalidates all durable reader comparisons in this fixture.

The size sweep uses readers that already hold all bodies. Cold means no
matching inventory, and warm means a second visit to the same set.

| Live offers | Flat bytes | Third stage cold | Fourth stage cold | Fourth stage warm |
| ---: | ---: | ---: | ---: | ---: |
| 1 | 135 | 8,625 | 107 | 107 |
| 4 | 234 | 9,141 | 206 | 206 |
| 5 | 275 | 9,313 | 367 | 100 |
| 16 | 654 | 11,205 | 730 | 100 |
| 64 | 2,334 | 18,901 | 2,314 | 100 |
| 248 | 8,774 | 38,649 | 8,386 | 100 |
| 249 | 8,815 | 38,681 | 8,453 | 134 |
| 960 | 33,694 | 74,173 | 31,916 | 134 |
| 961 | 33,735 | 74,345 | 39,401 | 134 |
| 1,024 | 35,934 | 76,501 | 41,417 | 134 |

At five offers the digest adds a round trip and 92 bytes over a flat
first visit. At 248 offers a warm digest still requires listing 248 rows
on the sender and rechecking membership and direct availability on the
reader. Packing complete prefixes limits repeated requests beyond 960
offers. The live hash vector still makes 961 and 1,024 cold offers more
expensive than flat lists. The experiment retains the 32 KiB frame and
256 KiB turn limits. Large mixed catalogs still walk proof and live
prefixes separately.

With 10,000 signed 256-byte comments, initial delivery took 5,147,147
bytes in 23 turns. An independent supplier of the same set needed 134
bytes and still indexed its own 10,000 offers on first use. Adding one
offer compared 33 IDs and transferred 10,189 bytes including one body.
Explicitly checking one live ID on a matching catalog raised the total
to 266 bytes. The tests exclude authentication, transport overhead,
real network latency, concurrent writers and production encryption.
Choose production cutoffs only after measuring the mix of first visits,
repeat visits, churn and local database work.

#### Relay propagation under churn

The [dynamic relay experiment](../tools/forum-prototype/README.md#propagation-across-changing-contacts)
uses 80 new readers per trace and one initial carrier. The post author
and comment author are offline. The initial carrier leaves after round
10 unless stated otherwise. Each device has at most one contact per
round. Opening a profile does no synchronization. With no contacts the
harness emits no frames, schedules no work and writes no business rows.
An active contact runs two directed pulls, each with at most one post
and one comment. This fixture caps the pair at 14 frames and 256 KiB
in total with the existing 32 KiB frame limit. All profiles and recorded
arrivals are disposable. There is no network-wide copy ledger.

Each line below combines the same eight contact traces. Counts are
first committed receipts out of 640 reader opportunities. Volunteers
are selected independently for each object. A reader can only act on
a choice after receiving that object. T90 is the first round in which
at least 72 of 80 readers have received the comment. The table counts
traces that met this threshold within 60 rounds.

| Post / comment volunteers | Posts by 60 | Comments by 10 | By 30 | By 60 | T90 reached | Application bytes |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 0% / 0% | 73 | 73 | 73 | 73 | 0/8 | 1,462,107 |
| 10% / 10% | 335 | 78 | 98 | 160 | 0/8 | 1,898,307 |
| 25% / 25% | 624 | 94 | 288 | 573 | 7/8 | 3,046,207 |
| 50% / 50% | 640 | 148 | 591 | 640 | 8/8 | 3,781,238 |
| 100% / 100% | 640 | 491 | 635 | 640 | 8/8 | 4,785,478 |
| 100% / 0% | 640 | 73 | 73 | 73 | 0/8 | 3,954,235 |
| 0% / 100% | 73 | 73 | 73 | 73 | 0/8 | 1,470,885 |

The sweep used 11,094 contacts per line, including empty inventories.
At 25% the final comment reach ranged from 39 to 79 readers per trace.
At 50% the median round to reach 90% was 28. At 100% it was 15.
Keeping the initial carrier through round 60 at 10% produced 462
comment receipts across 11,488 contacts. This changes the number of
meetings as well as the lifetime of the first copy.

Keeping the post volunteers fixed and having those same people select
the comment changed final comment reach from 160 to 335 receipts at
10% and from 573 to 624 at 25%. The 10% case still ranged from 8 to
69 per trace. These controls change which devices can carry a complete
discussion. Each selection remains explicit. A comment can also travel
separately once a reader has the grant.

At 50% with injected frame cutoffs, 997 contacts ended early and 639
readers received the comment. Replaying one of these traces on loopback
TCP matched the in-memory run for all arrival rounds, hop counts and
traffic. Its 1,363 contacts included 126 interruptions, 6,059 delivered
frames and 443,079 application bytes. Each reader received each body
once. The harness counts delivered application bytes in both directions,
excluding framing, discovery, connection setup and failed frame attempts.

In the two-group trace, no object reached the second group without
a meeting or when the traveler kept both objects private. With a
post-only traveler, 36 of 40 readers received the post and none
received the comment. With both selections, 36 received both.

These are deterministic workloads with small signed objects, serialized
contacts and simulated availability. A cutoff is injected at a frame
boundary. The tests do not establish a production relay percentage,
physical network latency, packet-loss tolerance, actual reading,
concurrent peer capacity or a global replica count.

#### Relay survival and storage pressure

The [sixth-stage fixtures](../tools/forum-prototype/README.md#replica-survival-and-loss)
replay eight contact traces. The original authors remain offline. The
initial carrier leaves after 24 rounds. Every period begins with local
retention changes followed by 12 contact rounds and one fresh reader.
The fixtures use separate SQLite files and encoded application frames.
The existing per-contact limits still apply. Replacing a profile closes
its database and removes its files. No background activity survives a
contact. Inventory scans and the list of participants belong only to
the test observer.

Each cell under a period counts traces with at least one eligible source
of each object after that period's retention changes. Sources can be
different and temporarily offline. The next two columns count fresh
readers that actually obtained both signed bodies. The last column counts
traces where the participants still held both bodies in any combination
of public, private and cached copies at the end.

| Scenario | Period 1 | 5 | 10 | 15 | 20 | Fresh receipts / 160 | Final receipts / 8 | Retained / 8 |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| No further changes | 8 | 8 | 8 | 8 | 8 | 160 | 8 | 8 |
| Clear caches | 8 | 8 | 8 | 8 | 8 | 160 | 8 | 8 |
| Stop relay | 8 | 8 | 8 | 5 | 3 | 81 | 0 | 8 |
| Uninstall | 8 | 8 | 7 | 4 | 3 | 83 | 1 | 3 |
| Stop and uninstall | 8 | 8 | 2 | 0 | 0 | 34 | 0 | 3 |
| Both with new volunteers | 8 | 8 | 8 | 8 | 6 | 119 | 4 | 8 |

Except for the first row, clear unpinned caches each period. Where
enabled, uninstall each device with probability 1/8 and stop serving
each remaining offered object with probability 1/8. Replacements
start empty. Only the last scenario gives each replacement a 1/2
chance per object of selecting it upon receipt.

In the combined case without new volunteers, the first loss of public
coverage occurred between periods 7 and 12 with a median of 9. Only
one trace ended with neither body on any participant. With volunteers,
two traces lost coverage in period 17 and six still had coverage at
the end. These six lifetimes are right-censored. No round has an
assumed duration in days. The workload gives no real-world loss rate.

After the initial carrier left, the unchanged control transferred 362
bodies and 4,874,746 application bytes. Clearing caches alone increased
that to 3,703 bodies and 6,079,946 bytes. Counts include the repeated
pulls of readers participating in the trace. They exclude connection
setup and transport framing. An inactive device does no polling.

**Four free pins per device.** Each trial has 64 comments and 16 devices
with four free pins each. Eight trials give 512 comment opportunities
and 512 pin slots. All four policies start with 2,162,428 application bytes of
identical input traffic. After the original suppliers go offline,
fresh readers fetch the following distinct comments. The first three
columns group results by the number of original suppliers. The last
column repeats retrieval after removing half the saving devices.

| Suggestion order | 12 sources / 64 | 4 sources / 192 | 1 source / 256 | Total / 512 | Eight devices / 512 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Arrival | 24 | 75 | 59 | 158 | 118 |
| Shuffled per device | 43 | 169 | 125 | 337 | 214 |
| Fewest observed sources | 0 | 113 | 200 | 313 | 198 |
| Two by scarcity, two shuffled | 34 | 162 | 147 | 343 | 216 |

Prioritizing scarce items in every slot lost all items originally
offered by every supplier when those suppliers left together. The
mixed order improved total recovery by six comments over shuffling
in this sample. It recovered fewer widely offered comments. This
small difference does not establish a universally optimal split.
The pin limit covers equal-size signed objects, with room to read
the full input. It does not model variable attachments, a byte quota,
filesystem exhaustion, secure erasure or a complete network census.

#### Discussion capacity reference

The [P5 workload](requirements/forum-discussion-requirements.md#p5-release-limits)
on an Apple M2 with macOS 15.4.1 used the test KDF and unoptimized core
(`opt-level=0`, `debug=0`) with unrelated builds running. Each fresh
encrypted profile received 100,000 distinct signed votes. The per-discussion
limit bound the concentrated case and the local account limit bound the
distributed case. Both include reversal reserves. Use these observations
for sizing this workload only.

| Measurement | One post | 64 posts |
| --- | ---: | ---: |
| Admitted / refused | 13,502 / 86,498 | 26,926 / 73,074 |
| All attempts including signing (s) | 185.9 | 315.9 |
| Main / WAL / simultaneous peak (MiB) | 24.55 / 1.21 / 25.76 | 46.30 / 1.21 / 47.51 |
| Profile reopen / first local page (ms) | 173 / 4.7 | 237 / 5.7 |
| Unchanged actor windows / sweep (ms) | 422 / 2,352 | 896 / 4,424 |
| One missing cancellation (ms) | 133.6 | 3.0 |
| DM enqueue P95 before / during (ms) | 59 / 118 | 236 / 158 |
| DM receipt P50 / P95 / P99 before (ms) | 503 / 928 / 1,127 | 883 / 1,261 / 1,475 |
| DM receipt P50 / P95 / P99 during (ms) | 584 / 1,072 / 1,135 | 621 / 1,642 / 3,025 |

Each chat phase verified 64 message bodies. Host contention varied even
between baselines. Repeat on an isolated release host before attributing
latency differences to discussion work. Reopening retained OS caches.
Both layouts retained 1,024 checkpoints, committed zero writes during
the unchanged sweep and fetched one cancellation from two offered IDs.
The separate two-peer loopback caught up 22 records in 12 turns (13,225
bytes, 194 ms), including the quiet vote on turn two. Unchanged and
one-record refreshes took two turns each (746 and 1,146 bytes). The
3.2-second idle interval had no extra turns or receiver commits. On a
48 MiB HFS+ image, ENOSPC preserved seven prior votes across reopen and
the failed page added one vote on retry.

### Causal order work under contention

On startup, catch-up and active history reads, the order engine checks a
10 ms slice between charged units alongside its item and byte limits. It
must make progress before yielding and keep unpublished ranks private.
One SQLite statement, commit or OS stall can exceed the slice. Verify
resumption with `elapsed_order_slice_commits_progress_and_resumes_without_partial_publication`.
On return to idle, repeating identical history input metadata must produce
zero changed rows and no source wake. Measure actual latency and disk I/O
separately on a populated profile.

## Design and review rules

For private account access, project only records for the current account
before releasing the roster lock and checking certified membership. With no
eligible route, arm no timer. After a successful exchange, require zero
timer wakes in 25 quiet seconds of the 30-second retry interval. A changed
privacy generation must immediately admit a new check. Exercise
`access_worker_parks_until_an_observed_sibling_is_certified` with a counting
waker and two loopback revisions. Preserve transient failure recovery in
`essential_exchange_retries_transient_close_without_five_minute_stall`.
Count timer wakes separately from database connection visits.
After an unsupported response, require zero additional exchanges on
preference renewals or directory introductions. Keep the original deadline
and failure count. A replacement listener must resume synchronization
within the three-second loopback deadline in
`access_known_route_preference_renewals_preserve_backoff_and_current_dial`.
Use the existing per-sibling retry entry and drop it on loss of membership.

Count presentation-only notifications at the sending boundary. Discarding a
hint in a hidden renderer still incurs delivery and JavaScript work. Require
zero WebView roster events for 30 hidden renewals and a batch interrupted by
hide. Check both [host and renderer recovery](architecture/scheduled-work.md#desktop-identity-recovery)
without deferring durable reception.

Thirty renewals with unchanged visible presence must cause zero extra
React commits in the direct-message header and closed verification dialog.
Keep the online edge for repair independent of the displayed dot and retain
live device changes for trust. Exercise
`ConversationHeadersSession.test.ts` and `VerifyContactDialog.test.ts`
with the presence store. Measure roster IPC separately.

Keep recording time independent of optional visualization. During a visible
recording allow at most one waveform sampler at 80 ms intervals. Release the
sampler and its AudioContext when hidden, when reduced motion is requested or
when the take ends. The [voice capture test](../frontend/src/features/chat/VoiceCaptureDialog.test.ts)
checks zero additional paints during each one-second suspension and continued
elapsed time. Fake timers do not measure native microphone energy use.

Screenshot confirmation owns at most one PNG encoder. Create it only after
a valid crop is confirmed. Transfer the bitmap to the worker, close it and
terminate the worker on success, failure, cancellation or editor teardown.
The worker has a 15-second failure watchdog. The separate interaction budget
in [the desktop overlay scenarios](../frontend/e2e/screenshot-portable.spec.ts)
is five seconds for dismissal at both tested Retina sizes. Retain the canvas
fallback on WebViews without worker encoding. Check clipboard rejection and
retry separately. Headless Chromium does not measure native clipboard latency.

1. **Trigger work from meaning.** Prefer committed changes, scoped invalidations,
   user navigation and foreground activation. Schedule the next actual expiry or
   retry deadline. Empty success is not progress and must not keep a fast retry
   hot. Coalesce duplicate wakes; retain bounded dirty work while a task is busy.
   Before adding a subscription or timer, use the [event-driven design guide](architecture/event-driven-design.md)
   to locate the owning event and scheduling mechanisms. Reuse scoped watch
   signals for projections that can read current state. Use the existing lifecycle owner for deadlines,
   throttling, retries and periodic repair. Document the trigger, cancellation
   boundary, missed-signal recovery and the reason for any recurring idle work.
   Native reception alerts follow the core UI-generation watch and reserve a
   one-shot delay only when a pending change arrives before the next allowed
   observation. Durable reception remains independent.
   Batch document locators only during private open. In
   `indexed_document_open_batches_locators_and_rechecks_live_bytes`, 65
   distinct healthy drafts require three index reads and 65 body checks.
   Release SQLite before touching files. Retry ambiguous, incomplete or
   stale pages through exact selection. Keep no hints after the batch.
   Restore personal controls from those same verified reads and compute the
   archive digest once before publication. Unreadable personal floors
   prevent opening the store. Ordinary damaged blobs remain eligible for repair.
   Inline previews select once and bound bytes from that same open file.
   These changes add no idle timer or live readability cache.
   Account document open may share successful custody blob checks across
   signed rows for the same bytes. Retain at most 256 hash and length pairs
   during open only. Excess distinct blobs take normal reads. Exercise 32
   observations sharing one blob, missing bytes and repair with
   `custody_reopen_shares_verified_bytes_but_not_live_readability`.
   For a live status batch, read the local held-peer journal once per
   eligible message and each positive witness once per row. Three rows
   with one member and one post office each require three journal lookups
   and six body reads with three unambiguous media locator queries in
   `channel_custody_retry_turn_verifies_shared_certificate_once_across_rows`.
   Repeat the work for duplicate IDs to observe intervening changes.
   These counts concern logical reads, independent of OS paging.
   During repair, clip a rotating page before any dependent peer lookups.
   For a cold sweep of 128 or 129 already confirmed messages, allow eight
   or nine journal queries respectively. Check the first wrap, removed
   boundaries and an unsuccessful first query without advancing past a
   failure. `channel_custody_batch_skips_already_checked_keys_when_a_page_wraps`
   counts those queries. Keep actual work outside the cursor preview.
   For background and interactive group access, read each current control
   head once per decision, even when its decoded representation is cached.
   `group_control_repeated_access_reuses_intrinsic_validation` checks nine
   decisions against one head. Neither path introduces recurring work.
   Count SQL statement executions separately from indexed key lookups.
   Exact media lookups seek by namespace, file ID and filename using
   `media_file_ids`. With 2,048 unrelated names, keep a miss below 100 SQLite
   VM steps and a 32-row continuation below 1,000, with no sort under either
   cold or skewed statistics. Filesystem validation still owns availability.
   Sibling attachment selection reads up to 32 media IDs per statement and
   at most 33 locators including the overflow sentinel. A 32-ID miss must
   stay below 1,500 VM steps without sorting in the same fixture. Release
   SQLite before filesystem checks. Duplicate or truncated results and
   lookup failures use existing point checks. Retain no presence facts
   between batches or after the selection. With 257 distinct absent files,
   `bounded_attachment_handoff_keeps_exact_total_and_rotates_past_page`
   requires nine media index reads. File statistics, recall and policy work
   are separate costs. Startup and periodic repairs share this selection.
   Add no idle wake, reservation or persistent cache.
   The live participant MAIN pager requests 20 MiB on demand. Keep the
   [connection policy](ARCHITECTURE.md) separate from the scratch pager.
   After reopening and warming 4,609 interleaved data pages, allow at most
   four additional SQLite cache misses on the second pass. Check
   `participant_interleaved_index_pages_stay_resident_on_reopen` and compare
   whole-family footprint and physical reads independently on a populated
   desktop. SQLite misses can be served from the OS cache.
   A wrapper page of up to 16 keys needs at most one statement for uncached
   positions and none for a fully cached page. Preserve duplicate positions
   and publish no partial results after a malformed row. Within one
   open profile, cache at most 512 exact sealed wrapper mappings or misses
   (256 bytes each for key and value). Check the publication barrier first.
   For a cold profile/consent pair, bind exactly two positions and spend
   fewer VM steps than the padded page on the same keys. Preserve both
   duplicate slots. Two outstanding keys on a longer page retain their
   original positions. Check `wrapper_reads_two_keys_skip_unused_page_slots`.
   For seven to sixteen entirely cold wrapper keys, use adjacent rowids
   only as hints. Keep one shared statement for tails of seven to fifteen,
   binding the last position and key in addition to the padded slots.
   One or two keys, shorter tails and mixed cache hits keep their existing
   paths. The seven-key cutoff keeps the extra VM work off small lookups.
   Check both endpoints and verify each key in one snapshot. Fall back to
   the unique index for holes or mismatches. A cold page of consecutive
   rows with scattered keys must incur at most half the indexed lookup's
   pager misses on the 4,096-row fixture, without scans, sorting or an
   automatic index. Check `dense_wrapper_page_avoids_scattered_index_leaves`
   and `full_wrapper_page_checks_every_key_before_reusing_or_publishing`.
   Exercise the production selector on a fresh connection and confirm
   it executed the intended statement for 7, 15 and 16 keys. Check the tail
   by candidate rowid so its unique-index leaf stays cold. Require zero
   SQL recompilations when rebinding a full page or changing the tail
   length on the same statement. Reversed and scattered pages may add
   at most two pager misses over that order's indexed baseline.
   Test a cached ID omitted before binding and another upload interleaved
   with the requested rows. Try at most two predicted rowids per key.
   Limit the extra span to 16 rows. For a stride of two, check the second
   key as well as the endpoints. In
   `split_wrapper_pages_recheck_each_prediction_before_publication`,
   require exact results even for misleading hints and no partial cache
   publication when a fallback reads a malformed value.
   On the same fixture, split and alternating pages must improve on
   indexed misses for seven keys and halve them for 15 and 16. Record VM
   steps too. With bundled SQLite, omitting one middle row reduced misses
   from 12, 20 and 21 to 7, 6 and 6 respectively. The 16-key page used
   810 VM steps versus 589 previously. Consecutive pages stayed at five
   misses with 365, 597 and 594 steps. A scattered 16-key page stayed at
   36 misses with 512 steps versus 589. These are cold fixture counts.
   Measure process physical reads and the layout mix separately.
   For exact target lookups, verify live membership before consulting
   the existing authenticated wrapper cache. A repeated selected target
   needs zero additional hint opens in
   `completion_does_not_promote_new_append_or_cancelled_final_probe`.
   Measure disordered pages separately. They still require exact seeks.
   At capacity, warming missing mappings must preserve the same page's
   authenticated hits, including their envelope shapes. Skip at most 15
   protected candidates per insertion. In
   `outbound_wrapper_lookup_keeps_hot_page_members_at_capacity`, revisit a
   mixed page and duplicate keys with zero additional storage reads.
   In `history_wrapper_replay_avoids_cyclic_page_misses_after_overflow`,
   replay 768, 769, 792 and 1,536 ordered 16-ID pages four times after
   filling the cache. Allow at most 0, 4, 96 and 1,300 pages respectively
   with any missing mapping per replay. Count lookup candidates separately
   from SQL statements and physical reads. Keep 12,288 mappings and slots,
   one replacement counter and constant work per eviction. No new startup
   or idle work. Check duplicate observations, counter wrap and envelope
   changes in `history_wrapper_cache_is_mailbox_scoped_and_duplicate_observations_are_bounded`.
   For runtime session progress, keep at most 128 confirmed comparisons per
   open receive cache. After cleanup and the first exact confirmation, a
   repeat within the same source and TEMP progress generations adds zero
   database guards, even across eight successive checkpoint and wrapper
   updates. Retire the set on generation change. On overflow, admit the
   distinct new comparisons. Rotate 16-slot groups without displacing any
   binding on the current page. Use one slot byte per key, an occupancy
   bitmap and one rotation counter after releasing the database guard.
   Add no startup or periodic work. In
   `session_progress_rotates_without_rechecking_the_entire_working_set`,
   allow at most 0, 32, 180 and 192 read guards per warm singleton sweep of
   128, 129, 230 and 256 exact bindings respectively. For eight-key pages
   allow at most 4 of 17 pages and 24 of 32 to require another guard.
   Check overlapping keys, duplicates, counter wrap, nullable bindings and a
   second run on the same connection with `session_progress_` in the opaque
   receive cache. These limits measure duplicate TEMP comparisons only.
   Verify physical reads separately on the packaged desktop.
   For sealed wrapper mappings, under the single leased profile guard, reuse the MAIN version and dirty-page
   write stamp. TEMP session progress and zero-row updates must keep warm
   hits and misses. Eight receipt updates and a removal must add zero
   mapping statements after warming one hit and one miss. After warming a
   16-key page, eight rounds of retained appends, unrelated mapping inserts
   and replacements must also add zero mapping statements on reread.
   Reuse the existing pre-commit and post-commit samples of the three
   [restricted writers](network-design-reference.md#incremental-opaque-mailbox-synchronization).
   Forget the changed key and each FIFO victim in both batches. Use the
   existing eviction query and at most one transient wrapper key (256 bytes).
   A warm exact key also avoids the separate value preflight. Eight equal
   retries, an observed absence and a replacement should run zero preflight
   statements in `wrapper_preflight_reuses_only_committed_hits_and_misses`.
   The writer still rechecks the actual row and capacity before any mutation.
   Any intervening or unclassified MAIN change invalidates both batches.
   Exercise `wrapper_reads_reuse_hits_and_misses_across_receipt_updates`,
   `wrapper_reads_keep_hot_page_during_independent_mailbox_progress`,
   `wrapper_fifo_forgets_only_victims_and_the_changed_slot` and
   `mailbox_checkpoint_rejects_wrapper_writes_and_retries_after_rollback`.
   Bypass reuse inside transactions or without a supported stamp. Rotate two
   256-key batches. A mixed page may hit the batch being discarded.
   Restore those positions from the validated page so an immediate repeat
   uses zero statements, even for duplicates and negative results. Verify
   with `wrapper_reads_survive_scratch_and_noop_but_refresh_on_committed_changes`,
   `wrapper_reads_keep_recent_page_across_capacity_boundary` and
   `wrapper_reads_keep_older_hits_and_misses_in_the_rotating_page`.
   A session fallback queries only TEMP after the durable check. Neither a
   cached mapping nor a session hit proves current retention or delivery.
   A successful single-part history upload can skip re-signing and the
   duplicate-write lookup only for the same mailbox, inner and outer ID
   already authenticated from storage or successfully recorded. Keep one
   flag per existing FIFO entry. Clearing or replacing the entry forgets
   this observation. A failed write must retry. Exercise 32 repeats with
   zero additional signing or write attempts, both lookup paths and barrier
   recovery in `repeated_single_upload_repairs_only_unrecorded_wrapper_hints`.
   Keep live authorization, existence probes and upload confirmation.
   A priority target still requires current selection membership. Look up
   its mapping once on the admitted page. Reuse both authenticated hits and
   page-local misses, without changing the ordinary cursor. An off-page
   target keeps the scalar fallback. Check the guard count in
   `outbound_wrapper_lookup_reuses_only_authenticated_mailbox_mapping`
   and delivery order in
   `federated_target_precedes_cold_history_without_advancing_the_prefix`.
   For two or more mapped IDs of unknown wrapper shape, use one indexed
   header query per selected page (at most 16 IDs) under one database guard.
   Check live conversation ownership before decoding each scope. Reuse only
   confirmed single-part sizes for the same mailbox, inner and outer ID.
   Missing or segmented headers keep the individual fallback. Verify zero
   body reads and no second batch on replay with
   `outbound_wrapper_lookup_batches_only_known_single_shapes`.
   With a pending mailbox admission rejection, count relay body reads across
   repeated drains. The initial fetch and first pending retry stay prompt.
   Further identical rejections wait 30, 60, 120, 240 and then 300 seconds.
   Include a wake over five minutes late, then another identical rejection.
   Do not delay new arrivals, changed policy or explicit parent repair.
   Within an open profile, suppress duplicate preflight reads for confirmed
   append-only mailbox and outer ID pairs. On mixed pages, preflight only
   distinct unconfirmed keys after the publication barrier. Charge only these
   keys against remaining capacity. For up to 128 new bindings, budget
   one quota read, one insert attempt per input and one charge update
   inside the transaction. When full, allow one exact page check for trailing duplicates.
   Verify first bindings, ordered partial admission and atomic rollback with
   `retained_hint_page_charges_only_new_bindings_once` and
   `retained_hint_page_commits_ordered_prefix_and_rolls_back_failed_charge`.
   Verify replay and overflow with
   `hints_require_retained_inner_and_exact_owner`. Keep at most 4,096 confirmed
   keys (256 KiB of key data plus 4 KiB of tags, excluding table overhead).
   When full, retire one dispersed group of 128 in a single table pass
   outside the SQL guard. In
   `retained_hint_rotation_keeps_alternating_mailboxes_warm`, require zero
   repeat preflights at 32 pages, at most three per replay across the next
   four 33-page sweeps and some reuse at 64 pages. In
   `retained_hint_rotation_keeps_the_just_confirmed_mixed_page_warm`,
   start with 4,095 keys and confirm two more among hits and duplicates.
   Immediate replay requires zero SQL preflights even for hits displaced
   by this admission. Verify a different mailbox still queries
   storage, and recheck inner retention on reads. Compare completed history
   skips with missing, unknown and changed stamps before attributing probes
   to idle retries. Count local admission pressure separately from group
   transport failures. Verify expired members stay quiet until rediscovery.
   Pending work still owns its retry deadline. Suppress unchanged ordinary wakes
   using scheduling evidence, independently of successful completion; preserve
   explicit drivers and event-only progress when no timer owns continuation.
   A retained blocked task is not evidence of progress: keep its recovery fact
   while backing off, and resume promptly on dependency changes. Local pagination
   and actual received bytes retain prompt continuation.
   Reconfirming an already-held relay copy is not new progress. Park unchanged
   successful reconciliation until sparse repair; keep authenticated recipient
   delivery and actual custody-loss recovery separate from that scheduling hint.
   Exercise send-only history and file dispatch after both view eviction
   and loss of the optional checkpoint. A qualifying runtime completion must
   traverse zero history rows on reconnect. Repeat after a source append and
   verify renewed traversal. Preserve the receive storage budget and exact
   target checks. Count foreground waits separately from this recovery cost.
   A file dispatch with a known manifest resolves its guarded identity once at
   send admission. Queued controls recheck their bindings when selected.
   Within one synchronous incoming consent decision, classify the offer and
   check verified range completion with the same validated file manifest.
   Read the binding body once per eligible offer, including warm requests.
   Never retain it across decisions or skip the exact signed event check.
   In `group_file_incoming_control_reuses_exact_retained_manifest_and_preserves_read_failure`,
   one exact retained group offer on a shared connection requires one read
   guard for both the binding and live event scope, down from two. Read one
   canonical manifest body. An independent event repository still needs its
   own guard and a missing binding needs no scope query. Check SQL execution
   and plan reuse in `manifest_body_statement_reuses_compilation_and_rechecks_current_binding`.
   During outgoing consent control preparation, spend one publication lookup per
   eligible offer (at most eight per batch), including missing and unchanged rows.
   In `consent_publication_reads_current_policy_once_per_offer`, eight offers
   use eight policy read guards, including implicit attachment and video
   preferences. Count the complete decision per offer. Read the generation,
   explicit action and any needed defaults on the same checked connection.
   Multiple SQL statements may share that guard. Reuse compiled statements
   only and recheck generation on publication. Retain no authorization.
   Read the policy and previous signed publication under one guard per
   eligible offer. Verify the publication barrier first, and share the live
   owner check only for the same profile database, account and adoption
   generation. Eight cold or settled offers use eight combined read guards.
   Exercise mismatched owners, distinct databases and fresh decisions in
   `consent_publication_inputs_share_only_the_checked_owner_and_guard`.
   Read the signed body and action provenance together.
   Count one signature verification per newly published control and no extra
   verification to queue an unchanged prepared decision for incremental upload.
   Preserve fresh checks on selection and the policy fence on replacement.
   Exercise
   `consent_publication_reads_each_offer_once_and_rejects_missing_action` and
   `incremental_mailbox_revalidates_only_the_selected_consent_offer`.
   When a duplex HAVE misses a known wrapper, recheck that exact identity
   or consent binding after the wait and before upload. A superseded
   decision must produce no upload or completion hint. Exercise
   `duplex_control_miss_rechecks_a_replaced_consent_before_upload`.
   In the incremental eight-offer loopback require eight live selections
   on the first send and on repair with positive HAVE responses. Unchanged
   confirmed offers require zero selections at 75 seconds. A missing HAVE
   costs one additional exact check. Stop at the first sendable offer and
   release all projections before waiting. A pending-only incremental page
   can use up to eight individual parent guards to avoid inspecting a future
   send. Full synchronous batches retain their single parent-page guard.
   Legacy file identity repair advances over at most 16 archive headers per turn.
   Read a manifest body only when its header matches the repair scope and its
   exact host and manifest still lack an identity. Preserve the page byte limit
   and the cursor across skipped rows. Remember an empty sweep only after
   contiguous coverage through EOF under one database work stamp and host scope.
   Keep at most 16 scopes per store. Uncertain or changed evidence resumes selection.
   Return healthy sync sessions after a complete consent reply through the
   existing bounded pool, so other work can reuse the authenticated connection.
   A bounded historical scan must also become quiet after its complete sweep;
   preserve prompt unfinished pages and separate lightweight claim rechecks.
   Qualify scan completion against current source and semantic inputs, before
   and after work. Failed discovery keeps a separate bounded wait; it cannot
   acknowledge EOF or repeatedly hydrate the same blocked item on observer wakes.
   At startup, after a host ACK and on repeated idle cleanup, validate
   current ownership before testing the fixed-consumer retirement cursor.
   Once caught up, issue zero pending-history selects. With 8,193 identities
   and a full backlog, select eight reception rows or a retirement batch
   of 128 plus one lookahead in under 3,000 SQLite VM steps each, with
   zero sorts. Check the one-row tail separately in
   `reception_page_and_retirement_start_at_their_own_frontiers`.
   With a group open, private delivery retries and file progress alone must
   issue zero channel custody queries and zero group operation refreshes.
   In the outgoing intent and chat store tests, ten invalidations of a
   hidden channel with 257 outgoing IDs must trigger zero copy count IPCs.
   A combined restore reads that active channel once, with batches of 256
   and one ID. Check late responses and a busy status reader. These mocked
   calls measure requests only. Verify native visibility and IO separately.
   Verify a concurrent group change still refreshes historical copy counts
   and an open private chat receives fresh delivery status. Include pending
   page acknowledgement, installation and legacy notifications in coverage.
   Preserve invalidation domains through batching and acknowledgement; a roster
   heartbeat must not reload unrelated settings or history.
   A hidden-contact snapshot must perform zero history enumerations, including
   after delete and reopen. Iterate personal account controls over saved policy
   and leave durable route discovery to the roster. Check
   `personal_snapshot_follows_delete_and_reopen_without_history_enumeration`.
   Empty pages do not imply a global change. Presentation metadata does not
   renew user activity.
   Repeated reception from an unmapped device is a scheduling hint, not proof
   that a new contact became eligible. Bound same-device rechecks with one
   trailing deadline while keeping first distinct devices prompt. A continuous
   same-source burst must not invalidate every in-flight read; publish an
   admitted snapshot and retain its bounded follow-up. The contact controls in
   `frontend/src/store/chat.test.ts` and `rosterRefresh.test.ts` cover settled
   bursts, sustained input and retirement.
   Chat expiry keeps one wake for the earliest known deadline and none
   for an empty schedule. Two five-minute clock checks before the first
   expiry must add zero message or ledger scans. Recompute on relevant
   state or policy changes, on activation and when due. Preserve an earlier
   clock check for the same deadline across intervening publications.
   Exercise clock changes in both directions and owner retirement in
   `frontend/src/store/rosterRefresh.test.ts` and `chat.test.ts`.
   Keep semantic scope through auxiliary listeners too: document and sync-status
   changes must not query every group, and status-only changes must not reload
   document inventories. Mixed changes retain every affected domain; unknown
   inputs use conservative repair rather than silently dropping work.
   Retry fairness is scheduling state, not durable progress. Use a bounded
   runtime order where possible; retain durable pending/completion evidence and
   an explicit capacity fallback. Rechecking blocked work must not itself renew
   durable tickets indefinitely.
   Compare canonical endpoint sets rather than preferred-route order. Renewing
   an already-known route must not restart synchronization; actual topology,
   role, account and privacy changes retain their invalidations.
   Apply that projection consistently across retry, continuation and publication
   consumers; otherwise an unchanged observation can still reset another lane.
   Advance semantic revisions only when their authoritative value changes.
   Emit presentation invalidations only for changed facts; successful idempotent
   confirmation must not restart UI reads or persistence. Capture change evidence
   inside the committing owner and notify after releasing its guard.
   Subscribe to high-frequency observations in their small status surface rather
   than the message viewport's parent. A changed peer-check timestamp must update
   its own label without rebuilding unchanged virtualized rows; message, expiry
   and conversation/session changes retain their independent subscriptions.
   Notification context subscribes only to the active conversation and canonical
   matching device set. Peer freshness, names and unrelated roster changes must
   not clear and republish the same native context or rerender the chat shell.
   Replacing an identical binding map is not invalidation; actual removal and
   later restoration must each invalidate their preceding observation.
   Subscribe before the initial read, retain one follow-up for changes during
   work, and gate settled credential reconciliation before secret decoding and
   applied-marker I/O. Pending, locked and failed work retain recovery; event
   hints never replace fresh authorization at application and commit.
   Reuse identical intrinsic signature facts in a bounded metadata owner, keyed
   by every verification input and signature. Cache successful facts only; keep
   live identity, policy, revocation and freshness checks at their owning boundary.
   A consumer of an immutable, repository-verified event may reuse its intrinsic
   signature result while still checking its current peer, account and purpose.
   The indexed attachment identity store may reuse the last four verified
   bundles after comparing the full signed event. Read the current alias,
   header and bounded body on each lookup. An altered signature must fail,
   and a deleted alias must disappear even when the bundle is warm.
   Keep raw wire events on the full verification path.
   Contended or unavailable caches must not introduce a blocking dependency.

2. **Use recovery deliberately.** Ordinary fallback maintenance should drain a
   bounded, coalescing queue serially through its existing lifecycle owner.
   Prefer one admitted worker; justify additional parallelism with a concrete
   latency or progress requirement. Queue only relevant dirty work or due repair,
   deduplicate by scope and skip missed timer bursts. Bound each turn and rotate
   unfinished work fairly; an unavailable peer must not monopolize the queue.
   Keep synchronous I/O/crypto off the UI/async event thread, and retain capacity
   until the actual worker finishes even if its observer is cancelled. Preserve
   independent deadlines for transport leases, active delivery and real expiry;
   trace dependencies before sharing a worker to avoid cross-lane wait cycles.
   Keep an empty delivery queue parked across unrelated roster announcements.
   Admit each file destination once while queued or running; the transfer owner
   checks current authority before I/O. Preserve the missed-wake repair deadline.
   During file failure backoff, 64 unchanged wakes across eight destinations
   per turn must issue zero remote decision reads after settling. Keep one
   optional file generation per reservation and parked retry, even after
   exhausting all candidates and releasing the socket.
   A changed generation, new endpoint or due retry must recheck consent.
   Within live transfer checks, the consent store may retain the last durable
   decision (including absence) for one manifest under the same committed
   MAIN version and source epoch. Check the live participant owner under
   the database guard every time. Discard on recapture, failure or replacement.
   Unknown version evidence runs the query. Volatile responses, destination
   and route checks remain live. For each of absent, accepted and declined
   decisions, 64 unchanged checks require zero additional decision statement
   VM steps. The guard count remains unchanged. See
   `relay_decision_reuses_only_one_unchanged_manifest_and_follows_other_writers`.
   For file completion, retain at most one manifest and committed source
   without a unique completion. Keep the publication barrier and owner check
   on each step. A different manifest, write, recapture, read failure or
   unknown version requires fresh selection. Keep no event body or positive
   completion. Across 64 unchanged negative reads, require 64 checked guards
   and zero extra recipient selection VM steps. Exercise new signed evidence,
   ambiguity, barrier replacement and account changes in
   `file_completion_reuses_only_an_unchanged_negative_lookup` and
   `indexed_file_consent_adoption_preserves_prior_work_and_fences_old_handles`.
   During a clean transfer, keep at most one optional file generation per
   admitted destination between steps. Compare current eligibility and the
   complete retry route set before reuse. Require zero scheduler decision
   reads over 64 unchanged continuations. Discard the hint before dispatch
   and on failure, eviction, cancellation or completion. Startup and redial
   always begin with a fresh observation. This adds no idle work.
   Exercise `file_scheduler_continuation_rechecks_changed_inputs_and_live_refusal`.
   For an active encrypted same-account copy or plain TCP transfer, allow
   one 500 ms recheck after the first pending reply without a signed decision.
   Release the socket and scheduling slot while parked. Further pending
   answers use the 30-second fallback. Add no timer or idle work. Verify
   `file_scheduler_rechecks_only_first_unconfirmed_plain_or_own_copy_pending`
   and `account_file_own_copy_first_recovers_when_consent_precedes_manifest_open`.
   See `failed_file_routes_release_capacity_and_do_not_retry_on_unrelated_wakes`.
   Require one file receive and media pass for a direct repair and the
   matching endpoint observation. A different endpoint inside the cooldown
   must wake a new pass. Exercise
   `file_producer_coalesces_repair_and_route_but_keeps_the_next_endpoint`
   and `route_change_during_file_work_survives_until_the_next_wait`.
   On a blocked receive queue with complete coverage, a route interruption
   costs one immediate pass. Reuse the pending deadline on the same worker.
   In a 900-second simulated window with instantaneous passes and an event
   every 20 seconds, require 44 route wakes and 8 deadline wakes, down from
   44 and 90. The deadline times must match the run without those events.
   Use one in-memory deadline and the existing queue lookahead without new
   database reads or subscriptions. A ninth job, fourth eligible source or
   incomplete inspection keeps a prompt continuation. With the same input
   and every inspection incomplete, require 44 route wakes and 46 deadline
   wakes. The first interruption at 20 seconds keeps the 21-second repair.
   Each later interruption advances one repair to three seconds after the
   pass. Exercise
   `route_passes_preserve_the_blocked_queue_deadline`,
   `partial_route_passes_advance_one_repair_without_restarting_backoff`,
   `receive_repairs_respect_publication_local_work_and_partial_pages`,
   `download_turn_checks_one_owner_and_keeps_the_pre_rotation_frontier`,
   `attachment_recovery_keeps_current_members_replica_policy_and_rotation` and
   `file_producer_retries_accepted_download_on_same_address_recovery`.
   Compare actual wake causes and file receive database calls on a settled
   host. Scheduling counts alone cannot predict physical reads.
   A duplicate installed file card must check erasure and binding without
   enumerating pending journal entries. For new cards, count distinct
   pending reservations only if the transaction count could fill capacity.
   A pending reservation still needs installation. Exercise
   `duplicate_group_file_reservation_does_not_resync_confirmed_outbox` and
   `incoming_file_wal_reserves_completion_and_erase_exactly_once_at_tight_cap`.
   Delivery recovery validates the installed outbox against the device and
   account once per replay. Qualify new message and receipt rows on insertion
   and pending journal intents on each recovery. Repeated idle recovery must
   cost the same regardless of how many already-qualified rows remain.
   Serial execution bounds peaks; unchanged inputs must still avoid the work.
   Retire superseded producers when consolidating maintenance. Check the actual
   runtime wiring: an unchanged legacy timer can keep duplicating an otherwise
   event-driven replacement. Durable historical facts do not themselves mean
   that another retry is due; scheduling owns its separate completion/deadline.
   A fallback repairs missed events; it is not the
   main data path. Back off failures, stop with the owner and refresh on return.
   A stored address or linked-device certificate is not current availability.
   A stale dependency is not preparation progress: retain its backoff instead
   of repeatedly making the item immediately runnable. Wake only matching
   waiters when the owning dependency publishes readiness; hints grant no access.
   Bound early retries across repeated readiness changes until business progress.
   Exercise mixed failures and unchanged idle socket expiry before relaxing a hold.
   Apply an existing retry hold before resolving routes or reading consent for
   work which cannot be admitted yet. Keep expiry and meaningful release at the
   scheduling owner; due admission and sends still require fresh authority.
   Completion of one subgoal need not complete a durable intent. After exact
   relay custody, retain recipient demand but park repeated reconciliation behind
   relevant availability changes and sparse repair. Capture event baselines
   before work and compare at completion; a change during work must not be
   absorbed into a fresh quiet baseline. Heartbeats cannot renew the deadline.
   Failed preparation must not monopolize the oldest unfinished scope. Retain a
   bounded error hold at the existing work owner, include its deadline in the
   scheduler, and let healthy scopes advance. Serialize hold installation with
   matching dependency wakes so a concurrent recovery cannot be lost. Repeated
   observations cannot renew the hold or turn it back into immediate work.
   Park offline peer work without discarding receiver progress; resume on fresh
   eligible evidence. Send bounded change hints to available siblings and let
   each receiver own its incremental pull. Local maintenance notifications and
   unchanged presence heartbeats must not restart every sibling's history scan.
   Track the previous public lease separately from private reachability.
   Recheck current private evidence before granting a reconnect pull on
   the same endpoint. Presentation tolerance must not mask a real lapse.
   A private recovery registers one of at most 64 directed demands before
   waking the account owner via its availability watch. A continuous lease
   renewal requires zero extra turns. Exercise the startup snapshot, a new
   lease and an independent pull without periodic repair in
   `private_evidence_wakes_account_maintenance_once_and_preserves_independent_pulls`.
   Separate expensive provider inventory reads from lightweight protocol lease
   probes; cached endpoint hints grant neither presence nor admission. Events
   refresh the inventory promptly; providers without topology events need an
   explicit sparse-repair discovery limit.
   Keep one next-wake decision in the existing owner, derived from eligible work,
   actual capacity, expiry and fixed repair. A due retry behind held capacity must
   wait for completion rather than spin on its past deadline.
   Derive refresh deadlines from entries still live at the read's observation
   time. In Drive access review, a repeated stale response must settle after
   one read at expiry. The fake-clock DriveActions test observes one initial
   read, one at expiry and no additional reads over the next minute. This
   bounds renderer requests, leaving native I/O cost to separate measurement.
   In the group operation journal, select local source turns and remote
   priorities from admitted nonterminal IDs. The pending budget is 128 across
   operations and reservations. Empty selection must visit zero retained
   operations even after restart. A pending status page may additionally
   inspect lookup records and committed leaves. Keep at most one derived
   ID per retained committed leave within the existing journal bounds.
   Never copy unrelated terminal statuses for that page. Verify with
   `source_selection_skips_terminal_history_after_failure_compaction_and_restart`
   and `group_cleanup_waits_for_committed_leave_and_survives_reopen`.
   Retained terminal records do not justify fast observation. Use actionable
   demand and unfinished cursors, retain failed or capacity-deferred work and
   changes arriving during reads, then fall back to sparse discovery when quiet.
   Native delivery, discovery leases, calls and real expiry retain their own
   timing contracts; never slow them merely to meet an idle chart.
   Reuse independent fresh discovery before optional authentication probes, with
   exact identity/endpoint qualification and a deadline that reserves the whole
   handshake budget. A skipped probe cannot extend presence or grant access.
   Gate quiet recovery before entering its business queries. Replace a blanket
   tick only after the owner exposes bounded continuation, failure retry and
   dependency-blocked outcomes; unfinished pages must still drain promptly.
3. **Read metadata before payloads.** Compare revision/digest/cursor and query
   pending keys before reading, decrypting, cloning or decoding bodies.
   Reject impossible attachment candidates before canonical history projection;
   selected candidates still require fresh protection and final eligibility.
   Select locally authored keys before resolving custody candidates. Empty
   pages and device-only rosters require zero full identity-history reads in
   `channel_custody_empty_page_and_device_only_roster_skip_history`. Check
   account acceptance in one pass over the current roster. Drop the temporary
   account and device sets after candidate selection.
   A custody repair page can rule out a transfer when every reachable eligible
   member already has a verified witness. Keep the report cursor moving and
   recheck policy and route before sending. Read receipts and display-only
   profile changes do not require restarting a custody sweep or historical witness
   migration. For up to 16 known groups, use their indexed message and manifest
   revisions to schedule custody work. Larger sets and incomplete indexes use
   the conservative domain revision. Group authority and destructive changes
   still invalidate the sweep. Member repair reads member witnesses, while
   displayed counts also check the readability of applicable relay witnesses.
   Count and route selection can share the same verified witnesses within one
   row. Across one background repair page of at most 128 messages, recheck each
   signed row and tombstone, and reuse at most 256 decoded holder bindings by
   authenticated content hash and length. Discard them at the end of the page.
   With reachable members, select local held peers for up to 16 keys in one
   indexed query. An unchanged 128-key repair turn needs at most eight such
   reads when each batch fits 256 held rows. Discard a partial batch and
   use exact reads on overflow or revision change. No page survives the turn.
   Exercise the actual turn in
   `channel_custody_retry_turn_verifies_shared_certificate_once_across_rows`.
   Display reads and subsequent repair pages check the stored bytes again.
   After settling, read receipts, drafts, private notes, device labels and
   information, call history, recall agreements, customization packs and
   avatar overrides alone must cause zero extra group publication body reads.
   Keep sync and UI notifications and the original repair deadline. Share
   the membership document revision without retaining documents, starting a
   timer or adding startup work. Require a fresh check on an unknown change,
   a public profile edit, a group control update or a due repair. Exercise
   `unchanged_local_publication_reads_no_document_bodies_after_settle`,
   `private_device_and_personal_changes_leave_group_publication_asleep`
   and `read_receipt_publication_only_invalidates_receipt_observers`.
   With three settled groups, a device rename and five private change
   notifications previously reopened nine bodies each. Require zero
   on each turn. Count physical file reads separately.
   An identical local publication still checks its durable bytes
   and repairs a missing or unreadable payload. A group access publication
   reads its unchanged local control document once per turn. Keep the signed
   revision floor if its body is missing or corrupt, and recheck on retry.
   A pending directory preparation checks the tombstone without opening the
   previous inventory body. Once ready, check the same revision before
   loading its signed bytes and receipt together. Verify pending turns in
   `group_inventory_directory_wide_frontier_receipt_is_atomic_and_recovers_after_merge`.
   With optional history enabled and no sibling sources, an unchanged
   directory publication reads one local inventory body and one activity
   body. A wide directory without its local receipt still needs the merge.
   Exercise `local_inventory_reads_once_with_activity_and_reopens_replaced_heads`
   and `group_inventory_restored_exact_wide_head_recovers_its_local_receipt`.
   For sticker proofs,
   compare the indexed chunk count with the manifest before opening chunk bodies.
   At startup, after file changes and on five-minute recovery, group file
   discovery looks up authored headers in batches of at most 16 within the
   existing transcript page. Do not fetch bodies for this step. Missing IDs
   cannot borrow another row's header. On error use ordered point reads.
   Stop at the first incomplete admission and discard unused results.
   In `group_file_sparse_repair_batches_authored_headers_in_transcript_order`,
   32 additional missing headers cost two additional database reads.
   Private destination retirement must leave the quiet deadline intact.
   Exercise stale, failed and committed retirement in
   `file_scheduler_preserves_candidates_and_clean_same_phase_boundaries`.
   When a new signed relay acceptance has no completion and its exact
   recipient job is queued, wake that job and publish progress. The next
   refill at a quiet EOF must read zero historical headers. Keep the scan
   wake for overflow, direct answers and other semantic changes. Exercise
   `group_file_quiet_discovery_reopens_for_semantics_and_exact_request`
   and `group_file_full_queue_request_survives_older_discovery_eof`.
   An inbound decision must leave the authored scan asleep. Sampling its
   inputs adds zero database reads beyond group authority. A preference
   change still wakes the scan through the existing file watch.
   Each download turn checks its owner once and selects at most eight jobs
   with one validated lookahead that must not grow the result buffer.
   Warm file selection, ticket ranges and rotation reads must reuse compiled
   statements as bounds change. Check actual execution and reprepare counts
   in `download_pages_reuse_prepared_queries_with_fresh_ticket_bounds`.
   A completed policy scan with zero to eight pending
   files changes no rows. A ninth requires one ticket counter update and
   eight row rotations. On policy changes, reserve tickets once per nonempty
   page of at most 128 offers. Keep manifest bodies and network work outside
   this transaction. Exercise `download_turn_checks_one_owner_and_keeps_the_pre_rotation_frontier`
   and `durable_download_work_is_bounded_fair_and_survives_reopen`.
   One explicit decision on a settled queue costs one write commit with one
   file ticket and zero unrelated rediscoveries. Read the policy generation
   inside the download turn with no separate read guard. Fail the ticket
   write and require no decision, generation advance or wake. A broad
   preference change that missed its wake must still revisit both offers.
   Exercise `one_attachment_decision_does_not_rediscover_other_offers`.
   Select a signed download source within one complete consent scan before
   dialing and one fresh scan afterward. Each scan keeps one candidate and
   a page of at most 128 offers. The warm single-offer fixture takes five
   connection reads per stage (down from nine), one metadata page and one
   manifest body. No additional writes, timers or retained decisions.
   Exercise `download_admission_selects_the_source_once_and_rechecks_after_dial`
   and `download_admission_checks_every_equivalent_offer_before_routing`.
   On a queued encrypted receive, count retained chunks even if a restored
   group copy makes UI progress complete. Recognize a concurrent verified
   save after chunk reclamation. Avoid reloading export rows to decide
   transport progress. For cached media below the short custody threshold,
   retain at most 256 file and peer retry hints in memory. Check only the
   existing three-source page. After two unchanged attempts, eight unrelated
   wakes inside the next minute must cause zero new source admissions.
   Explicit pulls, a new revision and fresh demand for that file each admit
   a new attempt. Keep up to 256 distinct file stamps on the existing watch.
   Repeated demand for one file uses one entry. Eviction can advance the
   fallback stamp. A late result must leave newer demand eligible. Exercise
   `file_download_demand_preserves_late_wakes_and_bounds_history`.
   With a returning sender, recover a three-chunk file in at most eight
   background turns and keep its download retired after rediscovery. See
   `cached_group_media_without_completion_recovers_signed_chunks_and_retires_work`.
   Share the same 256 entries with signed downloads using ordinary
   reconciliation, including files over 64 MiB. Keep range repair separate.
   In `empty_signed_window_paces_large_source_without_parking_short_custody`,
   two immediate background turns for an accepted large offer must make one
   direct attempt (previously two) and admit the office on both turns.
   An explicit pull must reach the direct source again. A decline must
   prevent both attempts. For an already paced single-offer download with
   no office fallback, the job after queue selection should take two
   manifest body reads and 11 connection reads (previously three and 14)
   in `download_admission_selects_the_source_once_and_rechecks_after_dial`.
   These fixture counts measure local admission only. Keep live consent
   and progress checks and check space before a transfer.
   Scope a confirmed empty result to one source.
   Leave the first 500 ms repair available. Eight unrelated wakes in the next
   three seconds must add zero admissions for that peer. A queued turn
   that discovers completion must read the active manifest once, as in
   `encrypted_signed_pull_commits_a_window_in_one_transaction`. Recheck
   progress and the original author prefix before each new request.
   On consecutive empty rounds, double the 3-second per-source delay up to the receiver's
   300-second idle repair interval without recording peer failures. In 9,000
   simulated wakes 100 ms apart, admit ten attempts (63 at the previous
   15-second cap). Ordinary wakes can be less frequent. Silent availability
   changes can wait up to 285 seconds longer for eligibility at the cap. Explicit pull, fresh demand, progress and
   route recovery bypass it. Selection of a new revision, author or retained
   count must require zero database reads from the pacing check. A fresh
   handshake observed between selection and the request can queue a recovery
   wake. Require one source attempt across the initial turn and that immediate
   wake, then a second after the publication grace. Verify that a fallback
   address and a route arriving during the exchange remain distinct without
   additional database reads. Exercise
   `empty_signed_window_paces_only_the_unchanged_background_source`,
   `empty_file_source_covers_only_the_route_used_before_the_request` and
   `empty_file_source_skips_do_not_slide_the_deadline_or_block_new_work`.
   Check the retained wait as well as source admission. Six directory
   additions and one more observation of an existing listener should cause
   zero download wakes. A new listener must wake the worker. With no
   download pending, 32 participant observations in two bursts should
   take zero database read guards. Preserve an office wake, new demand and
   the first new listener after resuming. Exercise
   `file_producer_ignores_directory_churn_until_a_listener_changes` and
   `file_producer_empty_queue_watches_offices_and_retains_fresh_demand`.
   Reuse the bounded roster and existing deadlines. Keep no extra
   participant list across waits, startup scan or durable state.
   Measure receiving and serving hosts separately when assessing live traffic.
   Peers running older downloaders can still issue repeated requests.
   During one group attachment admission pass, read the signed decision once per
   candidate and verify the retained file source once per manifest. Skip queued
   recipients. Check the publication file and participant owner once per
   16 manifest and recipient pairs, copying at most 32 KiB of signed bodies
   with indexed lookups. Group consecutive offers only for the same author,
   channel and ordered recipients. Release the database guard before verification.
   Four manifests for five peers need two checks per repair and none at a
   quiet end of scan. For open pairs, batch the exact dispatch lookups
   under a separate file-book owner check after releasing consent. The
   same 20 pairs need two dispatch reads instead of 20, with zero writes
   and zero reads for an entirely closed page. A page of 16 checks against
   64 offers must average fewer than 1,200 SQLite VM steps with zero
   statement recompilations across changed bindings in
   `group_custody_dispatch_queries_seek_the_exact_offer_and_file`.
   Exercise
   `group_file_refill_shares_one_consent_read_per_bounded_set_of_pairs` and
   `admission_page_bounds_pairs_and_isolates_errors_in_manifest_order`.
   Discard unused rows on suspension. Preserve per-recipient errors in scan
   order and reload on the next pass. A decline or completion ends admission
   before custody lookup. Each network attempt checks
   current consent, retained bytes and group membership again.
   A signed relay replay at or below the stored recipient sequence must
   hydrate zero group projections and write zero rows. Check the current
   account, manifest and device first. Direct answers keep their separate
   ordering rule. See
   `group_file_refused_and_completed_cold_recipients_skip_outgoing_preparation`.
   Within one group upload attempt, repeat checks of an unchanged encrypted
   chunk source rehash the live manifest and read current retention in the same
   database callback. Decode and compute its transfer binding once per attempt.
   Keep only the file ID and two digests. A new attempt starts cold. Verified
   range sources still reopen the replica against the validated manifest.
   Paginate changes; drain available pages promptly in bounded batches. A slower fallback
   must not delay each already-available page by another interval.
   A memo that still hydrates its input on every wake is not an I/O optimization.
   Check idempotent updates against borrowed current records before cloning a
   directory or serializing a replacement. Within one bounded snapshot, index
   complete device/account bindings once instead of repeating pairwise searches.
   A bridge directory reply persists only the identities it admitted. Renewing the
   same eligible routes updates presence without waking delivery. New endpoints
   and restored recovery eligibility wake the delivery owner immediately.
   Preserve fresh policy, exact-key checks and save-before-publication failures.
   Evaluate relay permission against the current mode and certified binding first.
   Only an unresolved invisible-mode binding needs a roster lookup. Release the
   roster before rechecking policy so a concurrent revocation takes effect.
   Compute bounded metadata content digests at their mutation owner, lazily after
   invalidation, rather than cloning and sorting unchanged inputs on every query.
   Retain only the digest; include complete canonical content and owner identity.
   For participant validation, cache the last historical announcement digest
   or absence under both public device keys in the roster. Drop it on any
   roster metadata invalidation or peer replacement. Eight unchanged checks
   must require one lookup, including a missing proof. Verify the canonical
   digest, conflict and authorized transition in
   `historical_digest_reuses_only_the_same_peer_and_unchanged_proof`.
   Continue to check live policy and all other authority revisions.
   For historical endpoints, share one digest of the full device keys and IP set
   across scheduling consumers. Invalidate it only after the encrypted save succeeds.
   Keep lease/route notifications, current permission and source checks independent.
   For route discovery, private probes and account fanout, select one candidate
   per cached device before proof and membership reads. A roster or persisted
   snapshot winner requires zero fallback checks. One device with eight IPs
   requires at most one shared-group decision per lookup, which can still visit
   multiple groups. After eviction, recheck current authority. The dialer must
   retain every verified alternate. Check
   `invisible_cached_group_routes_do_not_hydrate_stamp_inputs` and
   `routing_point_preserves_live_precedence_cached_ip_order_and_missing_results`.
   Poll the first candidate without waiting for a race tick. Check the
   first poll of a cooled route with both free and occupied endpoint admission in
   `historical_authentication_failures_are_paced_across_callers_and_fresh_discovery_recovers`.
   Keep the real fallback and cancellation cases for stalled handshakes.
   Reuse bounded endpoint history across producers. Skip fully cooled speculative
   work before launch and recheck at admission without a per-route timer.
   Test host and network unreachable at 1,999 and 2,000 ms, both sides of
   TCP establishment and protected admission in `slow_route_cooldown_`.
   For one unchanged speculative endpoint with a four-second failed TCP
   attempt and a producer every second, allow 18 to 21 attempts per
   simulated hour in `slow_connect_retry_bounds_one_hour_of_repeated_speculative_tcp_failures`.
   Check the successful connection reset, alternate endpoint and network,
   short handshake ceiling and expiry without new work. Keep the existing
   256 transient slots, without startup scans, persistence or extra timers.
   Test a stalled scheduled historical TCP connect against its eight-second
   limit within the ten-second round. Preserve the handshake budget on connect,
   and leave fresh, forced and ordinary dials outside this shorter limit.
   Exercise 5/10/20-minute pacing, cancellation, receive admission after the
   shared floor and immediate recovery on fresh discovery. Compare completed
   attempts and CPU over multiple intervals. A skipped scan is not a saved dial.
   Exercise a rotation longer than the shared cooldown. With 384 unchanged
   failing endpoints spaced 1.5 seconds apart, six rotations admit 1,152
   attempts. Keep at most 256 active slots and 1,024 total historical entries.
   Check full-table admission cost separately from startup and quiet reads.
   No periodic sweep should run just to reclaim these in-memory hints.
   Reject exact peer-known IDs before per-item export lookup or body hydration;
   still validate the current view/owner and charge examined rows/cursor progress.
   Use the existing bounded SQLite statement cache for fixed hot queries. Rebind
   parameters and read current rows each time; compiled statements are not cached
   authority values or permission decisions.
   Within one synchronous connection-owned validation, read shared scope and
   retirement state once and combine compatible indexed scalar observations.
   Repeat validation at the next operation and final live-authority boundary;
   transaction-local reuse must not become a cross-request permission cache.
   Check for an exact prepared-plan candidate before acquiring its maintenance
   lease or reading storage revisions. A miss uses normal fresh preparation.
   Place the cheap revision gate before routing filters, list hydration and
   authority projections. Mark a cycle settled only when every selected item
   has matching successful evidence; preserve continuation and retry deadlines.
   Reuse authenticated immutable input within one decision instead of reading
   and verifying it again down the call chain; keep current authority and read
   failure checks independent of that reuse.
   Prepare shared lookup context once per bounded decision, lazily when needed;
   do not rescan account history for every missing attachment. Keep per-item
   reads and recall/eligibility checks current and build fresh context at final
   publication. A scheduling snapshot is not commit authority or a durable cache.
   For cross-device attachment requests, look up the requested file's indexed
   transcript headers first. Check only matching hosts against current account,
   group, erasure and recall rules, including when reselecting a chunk.
   Keep this reuse inside the decision when metadata alone cannot establish
   that durable bytes still exist and pass integrity checks.
   Local selected/absent-target preparation may survive relay replacement under
   current source and policy fences; remote custody still needs its fresh probe.
   Reconnection is a delivery trigger, not a new content revision. Reuse a
   retained immutable publication only with exact, bounded sender provenance
   committed alongside that event. Do not infer plaintext equality from
   randomized ciphertext or timestamps; missing evidence uses normal recovery.
   Gate unchanged producers using complete input revisions; acknowledge the
   selected revisions, retain failed work and schedule sparse integrity repair.
   Separate volatile evidence from stable projections: refresh presence without
   rehydrating group history or rereading account rosters. Qualify reuse only after
   successful current publication within the runtime owner; failures remain retryable.
   Validate a complete reply before caching its token.
   Coalesce independent consumers of the same event at the actual read owner.
   Keep the observation lazy and scoped to that event and runtime, with only the
   latest pending invalidation retained. Separate expensive optional projections
   so they cannot block the shared cheap result. Preserve original evidence age,
   independent publication order and explicit errors; a cross-event TTL cache
   cannot replace fresh authority or presence.
   Distinguish failed work from a qualified unchanged round. Empty output alone
   proves neither. Recheck exact source and permission evidence after awaited
   stages; incomplete, denied or unknown work retains recovery. A quiet scheduling
   result is not delivery, durable custody or permanent completion.
   Unequal inventories are not necessarily unfinished work. A receiver-only
   comparison may reuse a completed zero-transfer result only with proof that
   every remote advertised ID is already local, exact current local authority,
   a fresh remote digest match and a bounded nonrenewing deadline. Preserve the
   remote intersection count; never infer equality, custody or delivery. Unknown
   or changed inputs use normal reconciliation. Keep the hint in the existing
   metadata quota and account for its hashing within owned inventory budgets.
   Apply already-authoritative metadata exclusions before body reads, including
   inventory rows that a physical local group would later discard.

4. **Bound every retained layer.** Budget bytes/pixels as well as entry count,
   concurrency and queues. Virtualized DOM is not a bounded data store. Keep a
   small active window; evict inactive payloads and load originals only on demand.
   Check allocated capacity on the first overflow and after repeated churn.
   For fixed-size progress queues, evict before insertion so a temporary
   extra entry cannot double the retained allocation. See the
   [forum scan positions](#selective-relay-capacity-and-fairness).
   Reapply the inactive budget at publication when an in-flight history page
   returns after navigation. Preserve the current page and unread evidence.
   Closed feature imports must not eagerly load their data through another caller;
   defer the producer as well as its component, with scoped cancellation and retry.
   Library catalogs and background registration receipts must not retain image
   URLs or archives. Scope point reads to content revisions, bound concurrent
   hydration and release inactive payloads; readiness belongs to the selected asset.
   A bounded native cache does not justify eagerly filling it from an entire
   library. Query existing pending metadata first, hydrate only matching assets
   and permit re-demand after eviction. Keep continuation through filtered pages;
   a row limit alone does not bound nested per-row history traversal.
   Bound negative caches as well as successful results; eviction permits a later
   retry instead of retaining every failed identifier until logout.
   Exercise ordered scans beyond capacity. In the incremental mailbox
   confirmation test, a 257-offer repeat must retain at least 250 hits
   at the 256-entry limit without renewing any hint. This bounds repeated
   preparation in the fixture. It does not guarantee a desktop hit rate.
   Legacy member lookups check the indexed source once per page of at most
   eight exact lifetimes. Keep candidate and authority jobs distinct and
   reject a stale source before reading that page.
   For fully version-qualified derived plans, elapsed idle time alone must not
   force durable cleanup/rebuild. Bound retained resources by entries and bytes;
   invalidate on authoritative change, capacity pressure or owner retirement.
   Time-based credentials, delivery deadlines and network leases remain subject
   to their own current expiry checks.
   Compressed file size is not decoded image memory. Avoid keeping archives,
   base64 strings, Blobs and decoded originals together without a measured need.
   Derive virtual-list height estimates from the message metadata already in the
   active history window. Loading feedback must settle without timers or recurring
   frame callbacks when bytes are delayed. Qualify cold upward scrolling by the
   movement of visible rows as well as the dimensions of the decoded image.
   Reuse the viewport mutation observer for wheel reversals and late virtual
   item measurements. Limit attribute observation to `data-known-size`.
   Check the retained row at most once per list mutation batch. A measurement
   alone must schedule no frame or timer. Match estimates to the
   virtualizer's rounded row measurements. On a fresh
   open, verify that reading starts at the newest rows without loading the
   oldest media to reach them.
   Reuse expensive unchanged presentation work with bounded semantic keys. Keep
   renderer collection and row references when a refresh yields the same facts,
   so store subscribers can skip rendering. Delivery projections still clear
   obsolete observations and preserve terminal receipts.
   Locale and fresh local calendar fields must still qualify date/time results; a cached
   formatter's original timezone must not pin later output. Cache display strings
   without retaining message identity or adding another timer.
5. **Write only durable changes.** No-op reads/heartbeats must not rewrite logs,
   snapshots or indexes. Checking a blocked retry must not persist another scheduling ticket.
   Keep immutable admission/completion facts and bound runtime retry cursors;
   scoped cursor eviction must preserve global recovery fairness. Changes to
   disposable query work, channel queue scheduling or optional transport checkpoints must not invalidate otherwise unchanged semantic work
   hints. Enforce that exclusion at the SQL table/transaction owner, preserving
   current authority, default write fences and rollback behavior.
   Attachment retirement may add at most two indexed revision observations
   per cleanup transaction and one fixed interval per repository. It adds no
   startup scan, background wake or durable write. Check zero additional relay
   body reads for already classified Profile and consent controls during cleanup.
   For one ordinary incoming envelope, a miss on both Profile and consent
   uses one read guard. Stop the pair statement on a Profile candidate and
   check it after release. Require fewer VM steps than stepping both arms
   on a cold Profile hit. A repeated warm Profile requires zero mapping SQL.
   Check `semantic_page_defers_consent_without_caching_an_absence_on_rotation`
   and `semantic_pair_reopens_consent_after_unusable_profile`. Keep both
   256-key batches, the existing invalidation rules and all live checks.
   On an unreadable pair, allow one independent lookup per key. Check warm and
   cold misses and a malformed sibling with
   `semantic_pair_misses_share_one_read_and_corrupt_consent_does_not_hide_profile`.
   Measure process writes separately under load and after returning to idle.
   Replaying completed incoming media must leave the retained chunk count
   at zero after reclamation. Check both single and multi-chunk files, no
   extra repair revision and no further GET on an unchanged follow-up. A
   missing managed copy must still permit ordinary recovery after rewind.
   Checkpoint replayable cleanup scans once per bounded page, retaining fresh
   reference/revision checks and durability for each actual deletion. A failed
   page may repeat its bounded reads without losing accepted data or skipping
   unresolved entries. Do not fsync a progress cursor for every protected file.
   Batch safe related mutations under the existing durable
   transaction; atomically update derived indexes. Bound WAL/log maintenance and
   preserve crash recovery and acknowledgment semantics when reducing flushes.
   Treat sync preparation as part of query cost: a fingerprint mismatch is not
   evidence that the local source changed. Reuse the existing exclusively owned
   authorization selection across query phases while its complete source and
   policy qualification matches; recheck current authority before exporting.
   Small authorization phases should consume the remaining allowance of one
   preparation turn rather than force a network continuation per phase. Keep
   aggregate rows, edges and bytes within the original turn budget, stop for a
   shared owner with no progress, and flush selected rows before fingerprinting.
   The `participant_small_dm_preparation_uses_remaining_turn_budget` regression
   in [participant network tests](../crates/mesh-talk-core/src/node/privacy_sync/network.rs)
   bounds cold one-message preparation to two default-budget turns. Completed
   export transitions debit the same remaining row/edge/byte allowance; a
   blocked or partial phase still yields. Charged ready preparation reserves an
   index operation slot before the next stage. The adjacent
   `participant_empty_range_does_not_defer_zero_work_export_phases` control
   requires an already-authorized empty range to avoid setup-only round trips.
   Own reusable derived indexes at the node/version lifetime; verify unchanged
   costs across fresh adapters and fresh sockets. Separate active-query admission
   from idle index quotas, discard finished reducers/payloads and retire extracted
   indexes outside cache locks. Close publication before joining actual cleanup.
   A successfully answered query is not received data. Dispatch reception from
   admitted payload changes; metadata, Have/custody queries and empty frames must
   not advance retry queues, refresh messages or schedule profile recovery.
   Reuse free database pages before compacting small temporary allocations;
   physical reclamation needs its own size/ratio trigger and low-duty budget.
   Zero changed SQL rows does not exclude vacuum or checkpoint writes.
   Discovery watermarks advance only over new input. Keep cyclic rediscovery
   positions volatile; elapsed checkpoint time cannot turn an old scan into new
   durable progress. Signed consent decisions retain their separate durability.
   Retry selection must not renumber an entire queue that already fits one turn;
   preserve fair rotation under contention and exact completion revisions.
6. **Plan for accumulation and deletion.** Give history, attachments, indexes,
   retries, diagnostics and deletion evidence an owner, quota, reclamation trigger
   and recovery rule; warn before configured capacity is exhausted. Reuse freed
   storage and batch compaction instead of rewriting the database after each delete.
   Evicting a cache must not resurrect deleted messages or lose
   unread/receipt evidence. Compact tombstones only when a durable floor/epoch or
   equivalent protocol proof prevents old replicas from reintroducing data.
7. **Make inactivity and retirement explicit.** Distinguish visible, hidden, call
   and stopped states. Release unused media and subscriptions. Prove reception,
   persistence and notifications survive before suspending a page. Actual work
   retains its permit until completion; stale owners cannot publish late results.
   On Windows, page visibility can remain visible after native minimization.
   Visible-only renderer polling observes the native window state and resumes
   on restoration. Durable reception retains its own lifecycle.
   Keep indefinite idle states such as discovery without peers visually static.
   Verify that they do not schedule continuous animation frames or compositor
   work. Use the [presence browser scenario](../frontend/e2e/person-presence.spec.ts)
   and native renderer sampling when the state is shown by a desktop WebView.
   For foreground list recovery, reuse a single session-scoped grouping input
   and the shared recovery scheduler. An unchanged order should trigger zero
   layout measurements or animations. Measure mounted rows only on structural
   changes in a visible window. Cancel motion on hide, minimize, retirement or
   reduced motion. Start zero sidebar preview reads while hidden or minimized.
   Reconcile each accepted presence snapshot in one pass. Renew deadlines
   without notifying subscribers when the displayed state is unchanged.
   Count online members once after applying all evidence to a group
   snapshot. Avoid temporary arrays of online members. Check a 256-member
   group, late metadata, expiry and replacement in
   `frontend/src/store/presence.test.ts`.
   Verify expiry, failure recovery and restoration with the
   [sidebar bounds](decisions.md#show-online-contacts-first-in-the-sidebar).

### Chat view loading

Keep a roster selector local to the mounted view. Reuse its result on an
unchanged input array. On replacement, compare effective labels and bindings
in one pass using the roster index. A route-only change must preserve the
transcript and distinct contact count even when the device order changes.
Preserve the first eligible account contact when resolving fallback names.
Use the current raw roster for calls. A group photo needs no device fallback.
For a montage, signed members keep their bindings and only the first nine
account tiles affect rendering.

Exercise twelve alternating route changes in `ConversationViewIdle.test.ts`
and ten route or order changes in `Sidebar.test.ts`. Require zero extra
viewport renders and sidebar commits with unchanged presentation. Check
renames, sibling devices, offline folding and signed account changes.
Search and invitation dialogs must open with current data after a renewal.
Compare equal numbers of roster requests in a visible unfocused WebView and
measure process CPU and physical reads separately. A React commit count
cannot establish the installed application's idle budget.

Keep conversation input, call controls and dialog triggers in the chat shell.
After a conversation becomes usable, schedule at most three code imports
(screenshot editor, voice message recorder and forwarding), one at a time.
Use the shared activation observer and deadline scheduler, allowing 350 ms
before each import and waiting for idle dispatch where available. Pause when
hidden or minimized. Retire pending work on session change or unmount and
unsubscribe when done. Already started imports can finish. The WebView retains
only module code across sessions.

Use menu, focus, pointer or call events for other optional views. Share pending
imports with an immediate open. Speculative loads must never mount components,
read account data, request permissions or initiate IPC. Keep failures local,
allow explicit retry and discard callbacks from retired views. Delay loading
feedback by 200 ms to avoid flashing on fast opens.

Check the production manifest against the same build configuration. Count
unique static JavaScript imports beyond the entry graph, then add the three
warm views once. Keep the chat chunk below 700 kB and check total JavaScript
separately. Bundle bytes do not measure native first interaction latency.
Use cold and warm desktop opens to verify focus, input responsiveness and
return to idle.

## Desktop resource monitor

The opt-in message counters include fixed elapsed-time buckets for durable
account acceptance, successful send and mailbox admission, successful chat TCP
connect and authentication, and completed direct and relay attempts. Upper
bounds in milliseconds are 50, 100, 250, 500, 1000, 2000 and 10000, followed
by overflow. These aggregate phases can overlap. A completed attempt can fail.
Use the existing receipt counters to qualify delivery. Keep message bodies,
event IDs and peer identities out of the samples.

Open Diagnostics from the tray or sidebar and enable sampling in the Overview
tab. Sampling uses the visible serial refresh owner at three-second intervals.
Closing or hiding the panel, minimizing the window or turning sampling off
releases its lease. An abandoned lease expires after five seconds without a
refresh. The feature adds no collector, persistence or probe traffic. Sample
baselines and traffic totals reset with each observation. The Overview also
shows the desktop host readiness duration and, when the renderer acknowledges
initial presentation, the elapsed time to that acknowledgement from the same
launch clock. The acknowledgement measures preparation of the initial surface,
which can be the sign-in screen. The ten-second visibility fallback produces
no acknowledgement. Measure the first actionable conversation separately in
startup acceptance. These startup milestones are available without sampling.

- **CPU and memory** cover the desktop host and up to 31 descendants identified
  by platform process data on macOS, Linux and Windows. CPU shows the change
  in summed CPU time relative to one logical core. Convert macOS rusage CPU
  ticks with the host Mach timebase before deriving milliseconds. A 24 MHz
  clock yields 1,000 ms for 24 million ticks. The panel needs two readings of
  the same process identities within six seconds. Resident memory sums process
  residency and can count shared pages more than once. OS-owned WebKit helpers
  outside the process tree are outside this attribution. The panel shows each
  observed process and retains one scalar peak for residency across complete
  samples in the current observation.
- **Writes** are cumulative for the currently observed processes. macOS and
  Linux expose attributed disk-write bytes. Windows exposes logical process I/O
  writes, which include other I/O. Missing counters display as unavailable.
- **Connections** count live authenticated channel objects owned by the app.
  Multiple channels can belong to a single peer. **Traffic** counts successful
  encrypted application frames and their length prefixes during the sampling
  lease. It excludes handshake bytes, discovery packets, media and TCP overhead.
- **Rates** use two existing samples and their monotonic native timestamps,
  captured after the sampler enters the blocking pool. Process write
  rates require matching process identities and monotonic counters. Transport
  rates require monotonic byte counters from the current observation. A
  missing baseline, counter reset or interrupted interval leaves the rate
  unavailable. The panel retains no time series.
- **Peer latency** uses the last successful signed routed-discovery
  request/reply measurement within its presence lifetime. The Peers tab
  displays the sample age, or indicates that no recent RTT is available.

The expandable **Message activity** view uses the same lease. Folded details
stay unmounted. The native snapshot reads direct backlog only while message
details are open. File receive observations reuse the manifest validated by the
commit owner. Local acceptance is
a newly committed outgoing intent. Outbox acceptance failures include validation,
capacity and journal errors. A failed desktop command is also shown separately
and can overlap an outbox failure. First authenticated direct receipts count
once per logical message.
Attempt timeouts and scheduled retries are exact-owner attempt outcomes; they
do not turn pending messages into failed messages. Route restarts count exact
active destinations cancelled on a changed route set. Direct storage and
post-office custody count observed storage outcomes, independently of recipient
receipts. The direct backlog covers the installed outbox. A busy writer or more
than 1,024 entries can make the
oldest age unavailable. Receipt latency uses the local message timestamp and
fixed buckets from 50 ms through 10 seconds, with an overflow bucket. Clock
rollback omits a latency sample.

Newly committed private and group receipts show counts and bytes by text,
sticker, media and attachment. Text uses body bytes, stickers use identifier
bytes, and attachments use manifest-declared size. Catch-up is a subset.
Recognized history and own-device arrivals roll into their own counters.
Previously processed direct events are counted at the delivery deduplication
boundary. Explicit attachment decisions count changes across equivalent signed
offers.
Verified incoming attachments use completed transfer evidence and verified
payload size; multiple cards for the same retained transfer do not multiply
it. The displayed verified throughput is bytes newly completed in the sample
window. It can be bursty for large transfers. No message content, account
identifiers or per-message sample history are retained. Group recipient delivery, route-specific delivery attribution and
network retransmissions have separate meanings and must not be inferred from
these aggregates.

## Core business metric coverage

Use the business owner below to choose the capture point. This inventory records
coverage and gaps. A proposed metric needs an executable test at its owning
boundary before it becomes a supported dashboard measure. The
[event contract](architecture/event-driven-design.md#choose-the-right-kind-of-signal)
distinguishes committed facts from coalesced wakes and observations.

| Business area | Existing diagnostic evidence | Metrics to add and event owner |
| --- | --- | --- |
| Startup and profile lifecycle | Desktop host ready and initial interface preparation | Login outcome and time, authenticated runtime install, first actionable conversation, hydration duration, lock, logout and owner retirement. Use authentication results and the active [runtime installation owner](../src-tauri/src/chat_commands/state.rs), then the renderer's first usable state. Time user authorization independently. |
| Routing, discovery and transport | Authentication channel count, encrypted application bytes, discovery RTT and route-related delivery cancellations | Successful and failed authenticated connects, reconnect duration, eligible route changes, presence lease expiry and time to recover. Record attempts at [session admission](../crates/mesh-talk-core/src/node/session_pool.rs) and route transitions at the authoritative [roster](../crates/mesh-talk-core/src/discovery/roster.rs). |
| Direct and group messaging | Local acceptance, direct receipts, failures at acceptance, retry timeouts, direct backlog, fixed receipt latency buckets and received volume by type | Capture final expiration or cancellation where the owning delivery record retires. Time a nonempty backlog episode from recovery start to empty. Group recipient delivery requires qualified recipient evidence. Route-specific delivery latency requires the path that produced the accepted receipt. See [delivery](../crates/mesh-talk-core/src/node/delivery_runtime.rs). |
| Attachments and inline media | Declared offer bytes, approval or decline, verified completions and interval volume | Transfer starts and terminal outcomes, retry or cancellation, active transfers, transfer age and time to verified completion. Use the transfer worker and [durable completion owner](../crates/mesh-talk-core/src/node/file_completion.rs). Keep network bytes, verified bytes and local save errors distinct. |
| Calls | Transport activity; call transport itself is outside encrypted application frame totals | Offer, ring, answer, connection, timeout, user cancellation and disconnect outcomes from the [call state owner](../frontend/src/store/calls.ts). If needed, sample WebRTC quality while connected using the active call's existing ownership. Retain setup-time and active-call quality separately. |
| Account and linked-device sync | Observed history, catch-up and own-device arrivals in the monitor | Accepted, unchanged, rejected or deferred pages and rows/bytes applied, catch-up/repair age, conflicts and retry counts. Capture from [account sync's apply boundary](../crates/mesh-talk-core/src/node/account_sync.rs). Record device linkage and key changes at their authenticated [linking owner](../crates/mesh-talk-core/src/node/linking.rs). |
| Local history, search and storage | Process write samples | Search latency and outcome, empty/cancelled requests, bounded result counts, history page hydration, committed writes and retention/expiry rows and bytes. Capture search completion in [owner search](../src-tauri/src/owner_commands/search.rs) and cleanup outcome in [expiry](../crates/mesh-talk-core/src/node/expiry_policy.rs). |
| Recovery and migration | Existing recovery validation and startup milestones | Backup/export/import and migration start, completion or failure, elapsed time, verified rows and bytes, resumptions and retired work. Reuse [recovery](../crates/mesh-talk-core/src/node/recovery.rs) results and validated progress checkpoints. |
| Post-office mailboxes | Existing bounded diagnostic [mailbox work observations](../crates/mesh-talk-core/src/node/work_observation.rs) | Accepted, duplicate, rejected, expired and reclaimed envelopes, bytes held, queue depth and oldest eligible age, pull outcome and time to drain. Use the durable custody and cleanup owners in [post office](../crates/mesh-talk-core/src/postoffice/mod.rs). Relay counters describe opaque envelopes. |
| Post-office federation | Relay work observations and existing reconciliation revisions | Session outcomes, committed pages and bytes, unchanged rounds, bounded retry age, expiry and convergence time. Use the [federation sync outcome](../crates/mesh-talk-core/src/postoffice/federation.rs) and existing history revision. Separate peer authorization failure from healthy idle. |
| Integrations and updates | Existing operation state, audit and updater progress | Integration requests by fixed operation, allow/deny, rate limiting and result; update checks, download/verification/install outcome and duration. Reuse [integration dispatch](../crates/mesh-talk-integrations/src/service.rs) and [desktop update outcomes](../src-tauri/src/updates.rs). |

### Capture and performance contract

- Record work only at an owner that knows its outcome. Existing revision or
  notification streams can wake a panel to read a summary, but their delivery
  and coalescing behavior cannot establish counts or business success.
- Reuse owner counters and monotonic elapsed times from completed operations.
  For current state, use an existing bounded snapshot. Avoid copying payloads,
  reopening databases, rescanning retained events or queuing one notification
  per operation merely to produce statistics.
- Keep fixed dimensions per process role and observation session. Useful
  dimensions include operation class, direct/group, outcome, and trusted route
  class when evidence provides it. Exclude contents, raw IDs and addresses.
  Long-lived results may retain a bounded histogram and sample count. Separate
  cancellations, retries, missing measurements and explicit failures.
- The existing desktop observation lock serializes frame counters and business
  totals while sampling is enabled. Treat it as a performance constraint before
  adding high-frequency owners. Benchmark same-build off/on comparisons before
  expanding the hot path. Prefer owner-local aggregation or batched publication
  when contention is measurable. A late update from a retired observation must
  not be applied to a new observation.
- Keep relay measurements on the relay and desktop measurements on the
  desktop. Reuse the existing visible serial refresh for desktop presentation
  and existing relay diagnostic output or an explicit snapshot for headless
  use. Do not start a background collector just to serve a dashboard.
- Validate idle, burst, failure, duplicate/replay, scope retirement and
  recovery. Measure disabled overhead and observer-on cost separately,
  including CPU, wakeups, memory and business tail latency. Count success
  against a correctness witness such as the authenticated receipt or verified
  recovered bytes. A synthetic microbenchmark measures a code path, not the
  cost of an entire installed app or relay.

## Evidence and maintenance

For unexplained idle CPU, correlate the [desktop work windows](ARCHITECTURE.md#operational-logging-and-diagnostic-exports)
with process-family CPU and an on-CPU stack profile. Separate startup,
visible idle, hidden idle, active exchange and return to idle. Report sample
losses and wall time separately. Reproduce the hot path with fixed data
before changing scheduling. Compare equivalent builds with profiling off.
Keep allocation and async instrumentation in isolated builds and exclude
private profiles from logs, support bundles and source control.

Before optimizing, identify the owner and capture the offending operation count
or allocation/CPU/write trace. Add a regression that fails on that mechanism,
then validate empty/no-change, growth, failure/retry, cancellation and recovery.
Isolate the native profile and the renderer's persistent storage together for
each desktop fixture. On Windows, select a task-owned WebView2 user-data folder
explicitly. Reusing browser storage with a copied or rolled-back native profile
can carry a saved reception cursor from a different run. Check that the
fixture's durable reception is healthy before classifying its work as idle.
For Linux desktop measurements in a VM or container, place the writable
profile and WebKit cache on a guest-native filesystem with free space.
Keep host-shared mounts for read-only fixture inputs and exported evidence.
Record the filesystem and cache conditions when comparing resource results.

Compare the same device/build/runtime/profile; include whole-family resource
measurements and a correctness witness. SQL affected-row counts do not measure
write amplification: attribute pager flushes separately when they cannot explain
OS-observed WAL activity. Keep such diagnostics opt-in, bounded and free of SQL
text, parameters and message content. IPC diagnostics count registered dispatch
attempts by bounded command name, without arguments or results; they do not prove
command completion or CPU attribution. Keep their collector and output disabled
by default, and emit after releasing observation guards without adding a timer.
During the [opt-in site breakdown](ARCHITECTURE.md#operational-logging-and-diagnostic-exports),
sample existing connection counters under the guard and report only after
release. Use at most four scalar status calls per measured guard and none
outside the site budget. Preserve the normal rankings, the 1,024-site bound
and observer loss accounting. Check cold and warm reads with
`pager_writes_distinguish_committed_updates_from_reads_and_noops` and
ranking and resets with `pager_details_keep_cache_activity_separate_from_call_frequency`.

Operational logging performs no idle sweep. Desktop retention uses two ordered archives
plus the active volume, and diagnostic reads consume at most 64 KiB of input across
those files. Desktop records are capped at 8 KiB and a failed write retains only a counter.
Managed macOS and Windows node output reclaims the previous volume on write,
with two 256 KiB volumes and a 4 KiB record limit. Relay health tracking retains
one episode for each of four local operations and one per existing federation
edge (at most 2,048 edges). Route aliases reuse their edge's episode. A subsequent failure can publish
a cumulative update once per minute per continuing episode. Recovery clears that
operation's state. Idle nodes create no reporting timer or storage queries.
Validate real writer rollover,
restart and failed rotation before adjusting these budgets. See
[operational logging](ARCHITECTURE.md#operational-logging-and-diagnostic-exports).
Record startup timings at their actual milestone. The desktop log records
`desktop_host_ready_ms` once when Tauri signals readiness after setup. Measure
first usable UI, authentication and account hydration separately.
For routine Linux feedback, use the [headless idle benchmark](evals/README.md#linux-headless-idle-resource-benchmark).
Full-scope Linux CI enforces the short-window fresh-profile smoke budgets. Inspect syscall rates alongside storage bytes when investigating frequent small operations. Compare the same runner and
build profile before tightening budgets or using results for release acceptance.
Use the [performance eval workloads](evals/README.md#linux-headless-idle-resource-benchmark)
to distinguish absolute Linux smoke limits, comparable base deltas, native
post-send observations and the weekly retained-relay storage and recovery check.

For macOS desktop attribution, confirm process membership from the launch
cohort and app-scoped WebKit evidence. Record host and helper counters over the
same elapsed interval. When tuning SQLite's page cache, compare builds that
differ only in the cache budget. Record peak footprint and physical reads for
the host and each WebKit role. Sample system swap-ins and swap-outs on the
same monotonic clock so changes in machine pressure are visible. Pager misses
measure database work; the desktop read budget covers the whole process family.
To explain a read spike, capture a bounded `fs_usage -w -f diskio` trace for
the host and its verified WebKit PIDs alongside the process counters. Sum read
bytes by operation and file class, including swap page-ins, the dyld shared
cache, application databases, journals and blobs. Keep raw paths private.
Collect a separate `filesys` trace for logical reads and correlate the files
with sampled business call stacks. Report traced bytes separately from process
counters and run acceptance with tracing off.
For a document cache, replay the same sequence of file opens with different
entry limits and expiry times. Count repeated opens and logical bytes separately.
Treat same-path hits as an upper bound until deletion, replacement and authority
changes pass through the real reader. Confirm any physical savings on the
installed app, then repeat the original configuration to check for drift.
Use `sample` to identify active Rust and WebKit stacks
and `vmmap -summary` to partition renderer memory into graphics, allocators and
other mappings. Waiting threads dominate wall-stack counts, so those counts
cannot apportion CPU time. Keep resident, compressed or swapped, and reserved
bytes separate. Collect an isolated same-build empty-shell comparison and
retaining paths before assigning renderer memory to specific application state.
Inspect automation components for work that remains active between commands.
The macOS WebDriver fixture installs a repeating main-run-loop pump for
off-screen automation. Use its resource counters for matched fixture diagnostics
and use the shipping entry point for the production idle budget.

Heap snapshots/retaining paths distinguish
leaks from stable bloat and allocation churn. Forced working-set trims, periodic
GC, cache deletion or moving pressure to disk do not prove a fix.

When a new defect exposes a reusable pattern, extend the relevant rule here and
its owning capability/test selector. Keep each addition to mechanism, requirement
and regression reference; do not append incident histories, benchmark diaries or
duplicate feature contracts. Follow the [validation protocol](testing-feedback-loop.md).

Primary references: [WebView2 performance](https://learn.microsoft.com/en-us/microsoft-edge/webview2/concepts/performance),
[Repeated locale formatting](https://developer.mozilla.org/en-US/docs/Web/JavaScript/Reference/Global_Objects/Date/toLocaleString),
[Edge memory diagnosis](https://learn.microsoft.com/en-us/microsoft-edge/devtools/memory-problems/),
[IndexedDB clone semantics](https://developer.mozilla.org/en-US/docs/Web/API/IDBObjectStore/getAll),
[SQLite WAL](https://www.sqlite.org/wal.html),
[SQLite reclamation](https://www.sqlite.org/lang_vacuum.html),
[Windows power efficiency](https://learn.microsoft.com/en-ca/windows/apps/performance/power),
[Apple timer guidance](https://developer.apple.com/library/archive/documentation/Performance/Conceptual/power_efficiency_guidelines_osx/Timers.html),
[Matrix incremental sync](https://spec.matrix.org/v1.19/client-server-api/#syncing),
[TDLib cache reclamation](https://core.telegram.org/tdlib/docs/classtd_1_1td__api_1_1optimize_storage.html).

### Compatibility group recovery budget

An unrelated roster edge must start zero joined-group pulls. A matching
member route can schedule only its groups. Keep one hint per retained
roster entry (at most 1,024), removing it on eviction or consumption.
Retain at most 4,096 temporary matches per selection and reuse the existing
4,096-group queue and eight-group turns. Beyond 256 narrow scopes or three
members in a scope, widen to the affected group. Full repair remains the
fallback for queue overflow. No timer or persistent state is added.
`group_recovery_unrelated_routes_leave_quiet_groups_parked` exercises the
real scheduler and loopback connection. After initial settlement, require
zero further plaintext, group metadata and join history scan entries on
both arrival and removal of an unrelated device. Both wakes must still
check sibling membership. A matching member must still receive a dial.
`group_recovery_route_scope_coalesces_and_keeps_fresh_group_work`
covers member selection and concurrent queue entries.

In `failed_group_repair_does_not_revisit_a_quiet_group_before_its_deadline`,
one refused loopback connection must retry its own group with zero new
plaintext discovery passes and zero join-history selections for a quiet
group after both scans settle. Advance through the five-minute deadline
and require both scans and the quiet group's own repair to run again.
Measure connection visits and physical reads separately on the desktop.

Production `node::session::request_sync_turn_paged` negotiates bounded range turns.
Only unsupported old peers use private `request_legacy_turn_paged`, capped at 200
transferred events, 1 MiB encoded bodies and eight steps. Preparation yields after
four bounded steps; mismatched Have inventory is limited to 2,000 IDs/eight frames.
Cached equal fingerprints can finish without exchanging Have. Oversized responses
are rejected before apply; interrupted legacy channels retire without completion
evidence. The public `request_round_paged` is an explicit legacy drain API and is
not the production default. Full repair eventually reconciles its authorized
retained set through bounded turns. The separate recent-history profile selects
at most 200 Message records with explicit continuation for older pages; it does
not age-filter authorization, key or control history. No seven-day cutoff is
implemented. Cold authorized preparation and index construction remain O(N) overall,
spread across bounded turns; subsequent qualified ordinary appends reuse prefixes.

When group repair cannot acquire local capacity, retain the earliest
member pause through the current sweep in one volatile deadline. Apply
it only to an already required retry. Repeated local pressure on the
same route backs off from three to sixty seconds. A clean sweep discards
the hint without adding an idle wake. Exercise
`group_recovery_pressure_deadline_survives_unrelated_failure_backoff`
and the loopback local pressure and whole-attempt timeout checks.

When a member exhausts four turns with More and no application, rejection
or reception, continue only that member through the existing recovery queue.
Coalesce up to three exact identities per group for up to 256 of the 4,096
pending groups. Broaden on overflow or any fresh group wake, in either order.
Take and retire the hint together with its queue entry. After joining peer
children, drain pending batches through the existing continuation deadline.
An internal comparison page must not notify local input or restart plaintext,
metadata, join history and membership work. Count both the final response
and the start of its queued continuation. Neither may rescan retained
messages or files solely for comparison progress. The loopback regression
requires one local pass across twelve empty preparation replies and a
second pass on fresh input even after the peer disappears.
The initial batch and its first continuation may run immediately. When
all four replies in a targeted continuation say the remote range is still
being prepared and there was no reception, defer that group's next narrow
turn for 500 ms on the existing scheduler. If the whole batch following
that delay again reports only remote preparation, require a three-second
wait before each further unchanged batch. Check both deadlines and the
local work count in
`group_recovery_continuation_skips_both_local_scans_until_fresh_input`.
A preparation reply can advance the remote index. Measure time to
convergence on large histories separately from callback reductions.
Skip delayed groups before selecting the eight ready groups. Fresh input, route repair and ordinary
comparison progress can advance the deadline. A local retry at the same
time still runs local work. Exercise
`group_recovery_continuation_paces_only_remote_preparation`.
Measure zero-apply continuations by preparation side and pending direction
using the [group counters](ARCHITECTURE.md#operational-logging-and-diagnostic-exports).
Use one existing collector update per turn, with no extra wake, storage read
or protocol round trip. Check `group_continuation_separates_forward_reverse_and_both_after_the_reply`
and `group_more_phases_are_sparse_and_reconcile_in_the_same_window`.
A fresh notification still
advances local work while a remote exchange is held. Recheck membership,
sharing, live presence and current routes before dialing. Preserve independent
periodic rotation and failure deadlines. Exercise `group_recovery_continuation`
with a quiet member, a stalled member, fresh input and bounded overflow.

### Indexed range preparation and continuation

Use [committed range ID and view counters](ARCHITECTURE.md#operational-logging-and-diagnostic-exports)
to distinguish initial preparation from extension. Compare source and receiver
lanes separately. Correlate retries with dropped samples and checkout outcomes
before attributing repeated work to eviction. Never infer distinct messages
or network traffic from SQLite changes. Check
`range_pages_separate_committed_ids_from_sql_changes_and_view_counts` alongside
the SQL rollback and reconnection regressions.

The new range profile owns no timer or perpetual task. Existing group recovery,
delivery, metadata and network-input owners schedule its explicit More/Limited
results. Source and receiver preparation each admit at most four pages with 250
examined rows and 32 index insertions per page: together eight pages, 2,000 scans
and at most 256 synchronous index insertions per host turn. These are operation
ceilings, not measured wall-clock latency promises. Principal and export
preparation share one original 64-row/512-edge/8 MiB allowance. Completed small
phases may use its remaining allowance; a partial stage always yields. If ready
preparation consumed work, it reserves one of the four source/receiver operation
slots and index construction gets only three pages. Thus preparation plus index
scans remain below the original 1,000-row ceiling per source/receiver; index
insertions and combined host ceilings do not increase. Zero-work ready probes
retain all four index pages.

Production authorized range indexes now live in encrypted, disk-spilling
participant SQL scratch, using its existing 8 MiB page cache instead of a full
Rust ID tree. Canonical compressed branching/leaf rows are bounded by 2*N-1.
In `range_source_reuses_qualified_index_after_ordinary_append`, the receiver
must serve the complete outgoing set in one call without building a second SQL
tree, including after an ordinary append. Release the lease with the snapshot.
Incomplete coverage, pending IDs and in-progress receiver builds keep their
own bounded preparation path.
In `exhausted_recent_page_returns_warm_range_before_disconnect`, a ready
recent page without a cursor must allow the next same-scope range checkout
to reuse its original token without rebuilding any pages. Retain the
snapshot for outstanding older-page cursors. Return a concurrent recent
page or unfinished range after a complete source for the same scope,
exact stamp and repository binding. Require the original range token when
the returning selection has no snapshots, checkpoint or unique receiver
progress. In `range_partial_preparation_survives_reconnection`, require
a returning remote checkpoint to survive instead. Preserve checkout
validation, cache charges and age.
Add no cache slots or timers.
In `production_pull_finish_is_acknowledged_and_stream_remains_reusable`,
a separate responder for the same peer must check out the completed index
as soon as the pull acknowledgement arrives. Require the same token and
zero additional preparation pages across repeated pulls on the open stream.
For bidirectional turns, release only after both sides report completion.
Keep partial and limited continuations pinned and revalidate on reuse.
For a new receiver checkpoint, read the pinned root once at construction.
Recheck a retained checkpoint before reuse. After a reply, validate the
reader again and use the matching root for a root reply only. Descendants
still require their own lookup. Preserve the retry frontier on read failure.
Exercise `failed_reader_does_not_consume_frontier_or_claim_equality` and
`reader_retry_does_not_double_count_overlap_or_mark_cold_repair_warm`.
For a SQL range point read, qualify the live view in the same statement
as the summary or membership test. Only a live view can yield an empty
result or require compressed path reconstruction. Exercise
`sql_range_distinguishes_missing_nodes_from_retired_views_in_one_lookup`.

A page inserts at most 32 IDs in one transaction; failure leaves the prior root
unchanged. Sort only the incoming page and insert its IDs. A fresh lane
gets both bounds from that page and needs no neighbor queries. Otherwise
read both lane bounds once inside the transaction. Use final neighbors and a page-local
stack of at most 31 left summaries to combine each touched branch once.
Only query untouched siblings. Bound left siblings by the predecessor and
right siblings by the successor observed after inserting the page. A close
neighbor on one side says nothing about the other side. Reuse the canonical
empty digest within the page and discard the stack at exit. In
`sql_range_matches_canonical_tree_and_rolls_back_failed_pages`, inserting a
neighbor of either extreme between the all-zero and all-one IDs must use
three stored-summary lookups and match the SDK root. At the exact bit where
a neighbor diverges, the predecessor is the left sibling's last ID and the
successor is the right sibling's first ID. Reuse that edge only within the
inserting transaction. If it is also the opposite lane boundary, both edges
are known and the extreme case needs zero extra edge reads. For an interior
neighbor, still read the far edge. At shallower splits, recheck both edges
of a compressed sibling. Always verify the stored summary.
After inserting the whole sorted page, reuse the preceding ID only when
its strict SQL successor equals the current ID. An intervening older ID
requires a fresh predecessor lookup. The interleaved five-ID fixture in
the same regression requires seven neighbor queries and the canonical root.

For a nonterminal page, stage at most 32 singleton results and publish them
only after commit. Each unfinished SQL lane starts with 256 direct-mapped
slots and doubles after 256 and 512 committed IDs. Charge the allocated
capacity to the prepared view, at most 1,024 slots (66,560 bytes of
element storage) per lane within the existing aggregate budget. Growth
redistributes earlier entries using more bits of the ID. Test different IDs
that share a slot and release at completion with
`sql_range_reuses_singletons_past_the_first_byte_and_releases_scratch`.
Reuse the depth-16 digest only after both live edges identify the same
full ID and the stored leaf matches the SDK leaf. Use the SDK's checked
lift for the remaining path. Deeper requests, collisions and changed rows
take the original path. Release the slots at the final page, reset or drop.
Check accounting and snapshot equality with
`sql_range_rebind_with_live_snapshot_preserves_binding_and_summary`.
Validate shuffled pages,
duplicate rollback and prefix equality against the SDK tree with
`sql_range_matches_canonical_tree_and_rolls_back_failed_pages`.
Compare `measure_sql_range_insert_pages` under the same compiler profile.
A faster cold build alone cannot establish idle CPU or delivery latency.
Selection retirement and failed-builder reset reclaim rows in bounded slices;
failed builders reuse their namespace instead of accumulating orphan generations.
The prior process-wide 32 MiB RAM index admission ceiling therefore does not apply
to production SQL indexes. The in-memory primitive still has explicit admission.

For parent traversal, reuse the connection's bounded prepared statement
cache for the selection owner check and the two parent query shapes.
Rebind the job inputs and recheck live authorization on every step.
Receipt-only traversal and ordinary traversal must keep separate membership
tables. Never memoize the result of either authorization check.

Recent pages select at most 200 authorized Message IDs with descending indexed
rank keysets and an immutable source cutoff, independently capped at 1,000 rows
examined and 60 KiB encoded bodies. No OFFSET or full-history sort is used. The
foreground action admits at most four preparation/page exchanges (eight RPCs)
and stops at the first page, never follows older pages automatically. Preparing
and missing-dependency states signal the existing recovery owner, not a new timer.
No cold-start O(delta), unlimited disk or immediate ancestor-free rendering claim
is made; source authorization preparation and causal repair remain required.

Validation selectors: `range_` (including real production GuardedSyncStore and
SecureChannel bidirectional/pool-refresh tests), `node::session::range_sync::tests`,
`turn_budget_tests`, `bounded_sync_retry_tests` and `delta_transition_tests`.

Legacy budget exhaustion can interrupt an old-peer exchange; that channel is
retired and follows the existing transport retry policy. It is not recycled as a
clean `Limited` range turn. New-profile `More`/`Limited` retain the explicit fair
continuation/sparse-repair behavior described above.

See [bounded synchronization verification](architecture/bounded-sync.md) for the
verified runtime scope, test profile and remaining cold-index limitations.

Retained range plans account heap separately from derived SQL storage: enforce
32 MiB idle heap, use a 512 MiB soft disk LRU and permit one oversized SQL plan
to progress. Cache charges must be indexed scalar lookups, not repeated COUNT
or SUM scans. Charge the ID and node tables once per nonempty committed
page. Count new rows at 256 bytes each, including the first leaf in every
lane. Replacing an ancestor adds no storage. Verify against actual row counts
on both lanes, including rollback and bounded clearing, in
`cache_charge_covers_sql_range_rows_without_recharging_replaced_nodes`.
Cap pending and blocked range frontiers at 4,096. Negotiated
ordered causal repair uses at most 32 dependency anchors and bounded ascending
source-rank windows; it must not replay an entire old prefix for every warm gap
or declare equality before a fresh Merkle check.
Cold authority replay may require many continuations when the fixture or real
source appends during preparation. Measure actual cursor advancement separately
from the number of More responses; increasing a test's convergence allowance
must never increase production per-turn limits.

Account-group fanout retains the original journal revision across successful
bounded turns. `More` uses the existing 500 ms continuation cadence without
spending failure backoff; local admission/source/session failures keep their
bounded exponential backoff, and `Limited` retains ownership for sparse repair.
A custody answer qualifies one event, not completion of the control/history turn.
Only the current owner schedules continuation, so account fanout does not also
wake generic group recovery for the same unfinished exchange. Phase coalescing
must yield before a remaining allowance falls below the next phase's minimum;
it must never turn a valid full budget into an invalid sub-budget.

After selecting the last journal page, require zero additional local
maintenance turns solely from fanout completion, deferral or retry. Inspect
at most 128 entries and one lookahead key per page. Retain one refill flag
for outstanding work until there is queue space. Exercise
`account_fanout_retirement_does_not_rescan_a_settled_journal`,
`account_fanout_refill_tracks_unread_pages_and_overflow_only_while_admissible`,
`journal_refill_cannot_starve_behind_unfinished_groups` and
`stale_fanout_handoff_preserves_concurrent_overflow_rewind`. Coalesce
ordinary refills across 32 released slots and count the two active workers
against the available space. The stalled queue exception keeps the same
128 queued and two active limits with one saturating deferral counter.
Bound their combined occupancy to 129 even across an independent dirty
turn. At the limit, require zero additional capacity-driven scans. Keep
the cursor at the first gap while still refreshing newer revisions of
pending groups within the same 128-row page.
Keep at most one return cursor across worker overflows. Exercise a second
deadline with 128 limited groups and require the next unseen group to run
before the first overflow retries.

On startup and during retries the two account workers together admit at
most 64 selected history IDs and 64 pre-upload probes per rolling 30 seconds.
This window is independent of the channel control worker. Apply the same
two-page background pace and upload rule. Keep two bounded timestamp queues,
one last upload time and one deadline for the account queue, one fixed-size
relay cursor per pending group and at most two active decisions. The cursor
retains a count and source binding for up to five minutes without renewal.
When 128 retries already depend on history and the first worker exhausts
the next window, admit zero of the other 127 on the old deadline. Select
the new release for the timer. Verify new revisions, route changes and
eventual resumption in
`account_fanout_parked_groups_follow_the_shared_history_deadline`.
A multi-recipient recovery can read one channel source before selection.
A refusal before selection must avoid even this read. No periodic work runs
for an empty queue. Grant live priority only to the original 15-second
request. A long recovery can take more windows. On budget refusal, resume at
the first unfinished recipient, including when the other worker exhausts the
window between recipients. A failed route yields its place. Neither position
grants authority or proves delivery. Check this separately from interactive
delivery. Exercise
`account_recovery_shares_history_limits_and_rotates_only_attempted_relays`
and `account_recovery_keeps_completed_prefix_when_another_worker_exhausts_the_window`
and `account_recovery_resumes_partial_recipient_beyond_view_capacity`.
Require a stable three-recipient traversal to visit only the remaining
three, two and one positions across budget interruptions in
`account_recovery_budget_resumes_a_finite_relay_suffix`. Keep the full
rotation on scope changes and failure. Run the loopback check
`control_history_budget_limits_account_recovery_even_with_a_confirmation_target`
alongside the interrupted publication and segmented repair fixtures.

Relay mailbox delta cutoffs use the mailbox's indexed maximum commit ordinal,
not the event domain's global ordinal. An append to another mailbox therefore
leaves a completed idle cursor unchanged without reading bodies or writing SQL.

An interrupted archival upload resumes after the last acknowledged event in its
validated selection page. Dropping and reopening a stream after fewer than one
page of acknowledgements must allow later rows to progress. A changed view
restarts selection. Explicit target confirmation still requires fresh custody.
Keep one pending contiguous rank and authenticated remote binding with each
existing upload owner or displaced prefix. Add no timers or per-event writes.
For a sparse completed publication retain at most 64 inclusive runs (1,024
bytes of endpoints) inside the existing 16 KiB receipt limit. Take ranks
from the same selected rows, with no extra SQL or idle wake. Overflow may
repeat work but must never bridge a gap. In
`sparse_history_publication_reuses_only_acknowledged_selections`, eviction
and one append after an excluded row and 48 acknowledged rows must produce
zero repeated probes of those 48 rows. Recheck explicit targets and allow
newly eligible rows. This bound covers probes, not selection scan time.
Repeat after deleting an unrelated conversation and appending a new row.
Require zero repeat probes for the 48 acknowledged rows and successful
publication of the append. The epoch change still discards the old completion.
Keep at most one attempt-local set of prior ranks under the existing receipt
limits until the first remote page. Add no persistent records or idle work.
Exercise source and epoch rollback, session and scope mismatch in
`publication_rejection_distinguishes_stale_proof_from_unreadable_bytes`.

For initial account and group control publications, keep at most one
optional partial hint per mailbox in a separate FIFO of 64 entries,
128 KiB total keys and values and 2 KiB per sealed value. Keep the
128-entry, 2 MiB completion reserve intact. Attempt one save only on budget refusal after at
least 16 acknowledged history rows in that stream on an established mailbox.
Use three sparse counters in the existing host work summary. Add no timer, startup
scan or per-row writes. Use one read guard across all three buckets
and one transaction for each promotion or removal. An identical save
must leave warmed SQL statements reusable. Exercise isolated eviction,
rollback and recovery in
`interrupted_publications_evict_only_prefixes_and_promote_atomically`
and `legacy_prefix_moves_only_if_the_validated_bytes_still_match`.
In `control_history_budget_reopens_after_confirmed_prefix_without_claiming_completion`,
stop at 64 of 71 rows and reopen the sender's profile. Fill all 128 reserve
slots in the upload case and check each one after reopening. Require seven
remaining probes, then zero on the completed retry. Check gaps, rollback
and cache pressure in
`interrupted_dispatch_cannot_certify_a_receipt_or_bridge_unacknowledged_ranks`
and `completed_publication_prefers_free_reserve_space_and_preserves_fifo_at_capacity`.

For optional history tracing, reuse the existing 1,024 custody slots and
nonblocking observer. Allow five flags per slot and eleven cumulative
counters. Add no persistence, wake or query. Check collisions and disabled
observation in `held_log_keeps_captured_work_counts_and_disabled_owner_emits_nothing`.
In `control_history_budget_reserves_one_pair_for_cold_and_cached_segment_repairs`,
require six probe admissions, two repeat probes after revocation, four
confirmed uploads across two relays and zero repeated confirmed uploads.
On the third relay require three account probes with one repeat, three
negative replies and two confirmed parts. A previous group observation
cannot establish a prior account upload. Count overlap only on the first
probe by the second recovery worker for the exact tuple in a resident slot.

Exercise `interrupted_publication_keeps_contiguous_dispatch_across_append`
with a break after 19 acknowledgements, completion, cache eviction and one
append. The new message must arrive with zero probes for the 37 older messages.
Repeat with the append between cancellation and resume in
`interrupted_publication_preserves_ranks_when_append_precedes_resume`.
Finish the old cut, publish the concurrent append, then evict and append again.
Require zero probes for the acknowledged prefix during recovery and for all
38 older messages after eviction. Keep the existing rank and receipt limits.

Ordinary signed-control replay also retains More/Limited in its existing pending
sweep. Clean continuation uses 500 ms without spending failure backoff; blocked
capacity uses sparse repair. A pass containing real failures keeps the existing
failure policy. Completion alone removes that group's pending control work.
For metadata wakes retain at most one active page of 32 group IDs and one
page of subsequent changes. Retire the selected IDs when the page finishes.
A single metadata wake after settling must dispatch only the named group.
Consume at most 256 notifications per wake. The `control_metadata_` tests
require one dispatch per distinct group in a queued burst, a second pass for
a change during preparation and one broad repair on lag or a 33rd group.
`accept_owner_metadata_replays_one_group_without_postponing_full_repair`
checks dispatch counts through the original five-minute deadline.
`control_metadata_keeps_unrelated_retry_and_broadens_on_lag` covers the
pending cursor and missed inputs. The owner adds no timer or database state.
Exercise both wake orders in
`direct_control_routes_keep_metadata_independent_of_roster_cooldown`.
An ordinary route change cannot consume the immediate metadata scope or
turn a retained group into a full replay.

Exercise `control_retry_targets_` for mixed healthy and failed members
and for 33 unfinished groups with 33 members across hint expiry. Keep
one numeric offset, a history dependency flag and an optional retry
deadline with each existing pending group. When another group spends
the next history window, require zero metadata preparations and zero
dispatches across 33 parked groups. Resume on release. Fresh inputs and
independent direct retries still run. A 500 ms continuation in one group must perform zero
preparations for another group on its five-minute limit, including when
the skipped IDs span a page. Expiry or overflow
may cause a fresh check, but cannot restart every sweep at the same peer.
A retry should make zero new connections to the completed direct peer.
A fresh sweep must reach it. The control worker can hold at most 1,024
device identities (64 KiB of keys), released with its bounded retry state.
Keep direct and relay work independent and rotate a blocked relay recipient
under the [existing scheduler](architecture/scheduled-work.md).

For direct control routes retain one endpoint observation per ordinary device
in the current bounded roster. Replace the snapshot on each observation.
Compare only changed routes against the in-memory book, with at most 32
groups per lock and 4096 group and member entries per wake. Fall back to
paged recovery on contention or overflow. An unrelated device must cause
zero control dispatches on an available book within budget.
`direct_control_routes_ignore_strangers_and_select_exact_recipients` and
`direct_control_routes_keep_scope_when_maintenance_observes_the_change_first`
check route scope and credit under both wake orders. The failed-control loopback test checks that
one member's return leaves the healthy group at its startup count.

Private proof and route writers each keep at most 32 changed device key pairs
in memory, 4 KiB of keys and at most 64 one-byte change tags in total.
Record them after successful commits only.
Retire old keys on overflow, shared invalidation or owner drop. A control
observation examines at most 64 changes and does no additional database I/O.
Keep custody's private route observation independent. For live roster changes,
exercise `channel_custody_relay_endpoint_changes_leave_member_repair_settled`.
Eight endpoint changes for one unchanged office must cost zero extra member
repair turns and zero blocking projection reads. Control publication still
observes each route change. A signed role change must reopen repair. Exercise
`direct_control_routes_scope_persisted_proofs_and_endpoint_changes` and
`route_changes_preserve_independent_cursors_and_report_gaps` with startup,
coalesced writes, identical observations and recovery after a gap.

Also exercise a stable ordinary participant with six added directory
addresses in `channel_custody_member_introductions_keep_settled_repair_asleep`.
Require zero extra projection reads and zero custody sweeps, down from
six of each, while control publication observes all six. A listener
move must still reopen repair. In
`group_recovery_local_pressure_defers_repeat_wakes_without_losing_route_change`,
require zero new connections after a directory introduction during local
deferral and a successful connection after a network change. Reuse the
bounded roster, current retry table and existing deadlines. Keep no
additional snapshot after computing the scheduling digest. These counts
measure work admission, not disk bytes.

Use the same journal to count writes under the existing guard. Retain
three counters per writer batch and six per summary window. Report at
most once per changed batch after releasing the guards, with no extra
storage reads. Verify duplicate and rejected proofs in
`discovery_snapshot_classifies_only_committed_proof_writes` and the
288-byte limit for all six fields in
`proof_writes_are_sparse_and_independent_of_sweep_admission`.

In `direct_control_routes_ignore_signed_renames_but_keep_simultaneous_endpoint_changes`,
eight rounds of sibling, member and office renames must yield 24 visible
directory revisions, no control work and no deadline. A simultaneous
member move selects its group. A gap after 33 writes requires full repair.
In `direct_control_routes_coalesce_known_sibling_ports_without_hiding_new_bindings`,
eight more signed sibling port changes and one observed by a group edit
share one follow-up at 30 seconds, within 1 ms. Keep the edit immediate.
A new IP or sibling binding bypasses this delay. Reuse the office deadline.
No additional startup scan, database read or worker is allowed.

During a blocked control history window, eight new cached addresses for
one office must require zero immediate group preparations and one full
repair at the original release. Include a ninth cached address in the
same maintenance notification as a direct member move. Select only the
member's group before release. Retain one pending deadline and one eligibility time
on the existing subscriber. Reuse its timer and clear pending work on
full invalidation, release or owner drop.

Exercise `office_endpoint_bursts_coalesce_without_postponing_members_or_role_changes`
with credits available. Start with an existing office. After the first
prompt address change, eight more live address or signed port changes
must trigger zero immediate full sweeps and a single follow-up at 30 s
(within 1 ms of timer resolution). A member move and one more address
change in the same roster notification still select only that member's
group immediately and leave the original office deadline unchanged.
A second office or role change must bypass this delay. After settling,
61 seconds without another input must produce no additional wake.
Use the existing control roster map, at most 1,024 entries including
offices. Keep only the account and online state for each office key.
Do no extra database reads or startup scans.

The control worker retains at most 32 additional group IDs (1 KiB of keys)
while roster work is delayed. Merge them at the existing deadline and
discard them on release or broad invalidation. The union with ready groups
must still fit one page. Overflow uses the normal full sweep.
`direct_control_routes_coalesce_only_affected_groups_during_cooldown`
checks that duplicates fit and a shared change cannot be lost.

Destination recovery separates positive remote storage evidence from signed
recipient confirmation. After a fresh exact-event Have, subsequent unfinished
receipt work uses the same bounded destination lane and scalar reference to pull
only the pairwise control scope. It must not rehydrate or resend the original
ciphertext just because a receipt turn is unfinished. Route-qualified storage
hints expire after their original finite repair interval; reading or polling a
receipt cannot renew that expiry. Quiet receipt polling must not park another
queued message on the peer lane. Only validated signed recipient evidence retires
recipient work as delivered.

An adapter's durable-admission notification may dispatch accepted reception work
before a protocol's final acknowledgement. Notifications coalesce; they do not
add a periodic scanner or publish uncommitted invitation ancestry. Dispatch takes
pending conversations after releasing the adapter guard, and cancellation keeps
the existing reception owner until cleanup completes. Successfully completed
framed turns update measured route timing before any separate custody probe;
learned timing stays within the existing control deadline ceiling.

Owner-authored invitations and policy controls retain a durable control replay
row as other signed membership controls do. Manual retry and the bounded replay
sweep use the same current-state eligibility rule. Clean More retains the existing
continuation; it cannot silently discard an owner's unfinished control push.

A fanout child can continue up to four clean bounded protocol turns on the normal
500 ms cadence inside its original 15-second peer deadline. Protocol row, edge,
record and byte limits remain per turn. Each peer progresses independently, so a
stalled sibling task cannot hold another peer's preparation behind the fanout
join. The finite batch returns More to its original owner when still unfinished;
Limited and real failures retain their sparse repair/backoff paths. Member pulls
use the same finite allowance only for preparation with no applied records; actual
metadata admission returns immediately to the existing group recovery owner.

A fresh exact Have uses completion-time presence/demand inputs when endpoints,
relays and policy generation still match its admitted route. Expiry of a discovery
heartbeat during a slow authenticated exchange must not immediately invalidate
newly observed storage. A real route or authorization change still fences the hint.
Accepted account-group devices retain signed-control retry eligibility separately
from legacy post-invitation message cutoffs; retry must not invent such a cutoff.

Measure SQL execution separately from statement preparation. After warming
the file book, 32 unchanged history checks must take zero SQL VM steps in
both the owner and file revision statements. A changed offer, sent scope or
account generation invalidates the pair. Missing storage fails closed and
restoring it allows the next read to retry. See
`participant_network_file_scope_revisions_follow_each_owner_and_reject_stale_account`.

History replay must not copy the peer directory for each event. In legacy
channels, look up the exact signing author only when a valid candidate for
unpinned genesis needs a current owner policy decision. Check ordinary rows,
pinned genesis, denial and later acceptance in
`legacy_owner_proof_is_requested_only_for_unpinned_genesis`.

When an ordinary range turn ends, validate the view and charge the retained
selection to the existing idle limits. Parking must perform zero additional
history stamp computations. Resuming partial range preparation takes two
read guards in the reconnect fixture, down from six. One reactivates the
selection and one revalidates its live authority. Compute no current
history stamps for this continuation. There is no additional startup or
idle work. Checkout takes the candidate by scope and
observes current history under a newly acquired compaction lease before
reuse. Preserve the captured cutoff and the existing append, revocation and
retirement checks. A candidate without a cache stamp cannot satisfy an exact
stamp lookup. Exercise both sides of the handoff in
`range_partial_preparation_survives_reconnection`.

When a second control mailbox for the same recipient and conversation
can use the first mailbox's completed selection, require zero additional
selection row inserts. Confirm both deliveries independently in
`control_history_reuses_the_local_selection_across_mailboxes`. Keep
the four upload slots and existing prepared view limits. Measure actual
replay traffic and physical reads separately from these fixture counts.

Exercise the same local history with two independent authenticated routes
while the first publication is still waiting for capacity. In
`interleaved_control_replays_share_preparation_but_keep_independent_receipts`,
start with a ready 39-row selection. Each route must check 16, 16, 7
and then zero wrappers. Count all metadata work, including candidate
pages examined before budget refusal. Allow at most 16, 16, 7 and zero
row visits per route. In the loopback fixture the second route's first
attempt takes 16 visits and 44 read guards. With a shared selection but
speculative lookahead it took 32 visits and 47 guards.
Both routes must discover a subsequent append without probing earlier
wrappers. Shared readers occupy existing slots and add no timer,
persistent hint or startup scan.

In `control_history_budget_keeps_a_parked_page_across_unrelated_route_refreshes`,
interrupt a 55-row publication after each of three 16-row pages. Evict all
four upload owners between attempts. Rename another device after parking
and change its nonzero port before the next eviction. Require exactly 16
metadata visits on each of the first three attempts without another
selection pass. A new device requires fresh preparation. Expect 16, 16, 16,
7 and zero remote probes. Exercise append, departure and physical erasure
on both ordinary and interrupted plans in
`ready_history_retention_revalidates_append_leave_and_physical_erase`.
Keep the existing scope and byte limits. No new worker, startup scan,
stored data or additional binding query is needed.

Preparing an already committed Ready selection is read-only. Parking may release
its in-memory reducers, but a subsequent no-op preparation must not serialize that
compact shell over the persisted classified/legacy resume capsule. Restoring a
parked owner reloads the committed capsule before extending its finite source cut.
Failed saves remain unready and follow the existing fail-closed reload path.

Group inventory and name-only UI lookups read the descriptive header installed
by signed profile admission. The desktop nickname repair reads one header
when both local names agree. Eight unchanged checks require eight connection
reads and zero profile bodies, with no new cache, timer or startup work. A
changed value must pass body verification before projection. Check
`own_profile_name_repair_reads_no_unchanged_bodies_and_verifies_changes`.
Publishing a member name loads zero profile bodies regardless of avatar size.
For the first 256 selected devices, resolve current bindings in member order.
Deduplicate accounts within this publication and read one indexed header
page per 64 distinct keys. A page uses one connection guard and one SELECT.
Empty input needs neither. Keep only seven SQL shapes, rebind all slots
and discard the answers at the end of the group. Use the original device
order and per-device fallbacks for missing names. A storage failure defers
the whole publication. No startup scan, maintenance timer or persistent
cache is added. In
`inventory_profile_names_deduplicate_accounts_and_recheck_each_publication`
256 occurrences of one account need one guard and 256 distinct keys need
four. Exercise the indexed plan, shorter padded page and storage recovery
in `inventory_profile_name_page_rebinds_and_recovers_after_storage_failure`.
Check the real publication, lock order, distinct names on two devices
of one account and their replacement by a signed profile in
`group_inventory_releases_channels_before_profile_lookup`.
Bindings for those members and a known custody holder
use exact identity lookups, preserving conflict and role checks as unrelated
discovery history grows. Mailbox watch setup derives only the locator; file
custody confirmation uses the ID of the exchange that supplied the outer event.

Before opening bodies, the receive repository may reuse up to eight complete
ID pages of at most 128 entries for the current source epoch. Match the
owner, conversation, purpose and both limits. In
`receive_retry_overflow_preserves_eight_unchanged_pages`, nine unchanged
requests in cyclic order require nine metadata selections initially and
one per subsequent pass, with zero body reads or write commits. Keep
excess requests eligible. On a changed source, select again.

After failed DM opens, keep at most eight volatile receive scopes of 128
immutable event IDs per node. Each scope records one peer's public identity,
sibling eligibility and a fixed 30-minute recheck deadline. On existing
receive wakes, skip a repeat only while these inputs and both session chains
are unchanged. A durable session advance, including a recovered send or a
sibling copy, releases that peer's hints. A new event bypasses the wait.
Expiration and restart return to ordinary admission. Never defer
on a storage error or infer processing, permission or delivery from a hint.

In `quiet_relay_pull_skips_only_blocked_sibling_messages_until_session_change`,
after the initial 57 reads, three quiet offices must add zero body reads
per turn (previously 171). Keep all 57 pending and recheck on session change.
In `deferred_dm_rechecks_a_real_reply_after_the_sender_session_is_installed`,
eight unchanged retries add zero reads and the first retry after commit
delivers the response once. Queue selection and control projection still run.
Measure actual host reads separately using the
[aggregate receive counters](ARCHITECTURE.md#operational-logging-and-diagnostic-exports).

When several relays return the same receipt work, consult one current author
binding per waiting conversation before reading any retained body. The delivery
owner can defer at most 128 exact IDs in each of eight conversations for up to
30 minutes from the first observation. Hold no payload or delivery authority.
Recheck on proof or account changes, original mapping changes, and delivery
or remaining-destination updates. Do not defer a failed storage operation,
an incomplete referenced event lookup, a new ID, or an incoming direct control.
Expiry and restart restore ordinary admission. Keep the pending queue
and its fair rotation. Only durable terminal evidence retires work.

Both receive owners use the same bounded admission rule, with independent
storage and invalidation. On overflow, process excess work normally and
leave unexpired waits intact. A cyclic scan of nine conversations with 129
IDs each should revisit only the 137 overflow entries on each warm pass.
Exercise `cyclic_overflow_rechecks_only_excess_work_and_reclaims_expired_pages`.

In `quiet_relay_pull_skips_only_blocked_sibling_messages_until_session_change`,
three quiet offices must add zero body reads for 44 previously examined
receipt envelopes. Check expiry, proof replacement, missing originals, fresh
evidence and errors in the `retained_receipt_` and `receipt_retirement` tests.
The test counts body loads separately from selection and control work.

Receipt collection can retain its authenticated stream across the same finite
four-turn continuation batch. It releases the stream on completion, Limited,
failure or cancellation, without reopening original-message history. Adaptive
control timing includes the actually authenticated preferred endpoint even when
the discovery winner still names an older route; the deadline ceiling is unchanged.

A sharing-disabled device can publish its current own signed public replica
preference as one existing Followup record, followed by an exact storage query.
This requests no inventory or history. Source identity, current group/account
membership, privacy and the canonical preference ID are checked; recipients still
validate signature, scope and causal parents. Missing ancestry or unsupported peers
leave work pending. Its storage answer never settles another group effect or
proves effective canonical preference. An unsupported reverse range export finishes
the forward MRF/MRA exchange and reports Limited rather than cycling through More.

### Handshake visibility

Both dial and accept read the live visibility flag under the disclosure
gate without cloning account lists. LAN-only disclosure releases privacy
state before interface enumeration. Keep the gate across authorization.
Use `visibility_check_releases_privacy_state_before_interface_inventory`
and `physical_scope_tcp_presence_preserves_lan_roster_and_hides_overlay_presence`.
The same constant state cost applies to startup, background and interactive
handshakes. No new polling, persistent state or per-route samples are needed.

### Selected message recall

Load the current logical key and verified file aliases under one identity
read guard per selected message. For 32 ordinary misses expect 32 guards
and no identity body fetch. Keep recall evidence and private author checks
separate. Exercise `selected_recall_lookup_binds_scope_and_authenticated_author`
and `recall_targets_logical_message_when_only_another_device_offer_is_retained`.
This bounds binding lookups only. It does not cap the number of history refreshes.

### Group evidence and direct offer reads

Use one read guard for the revision, kind index, published order and
destructive revision of a raw group selection and its derived receipt when
they share one connection. Release a separate source connection before
reading the receipt. On demand retain one page of up to 16 complete raw
observations per open repository (at most 8 KiB for the page and entries).
Check the exact conversation, writer epoch and MAIN version at every use.
Evict the oldest entry at capacity, clear the page before admitting a new
source and release it with the repository. Unavailable evidence requires
fresh reads. For the two ordered passes over 16 unchanged groups, require
16 then zero conversation metadata queries. One additional group must
evict only the oldest. Check retirement and independent owners in
`group_selection_reuses_one_publication_page_without_hiding_source_changes`.
Retain one schema version per open node after successful validation.
No startup scan, timer, persisted record or authorization decision is needed.

In `warm_group_views_check_each_source_once_and_refuse_stale_publication`,
eight warm directory reads including the final inventory checks must use
24 read guards. Eight authorization views with an inline
frontier must use eight with no schema validation transactions
or event body reads. Check [SQLite's schema version](https://www.sqlite.org/pragma.html#pragma_schema_version)
alongside the lookup. A missing companion table must still fail the read.
Preserve the separate receipt lookup for wide frontiers. Test a changed
raw control, retirement and repair. Across 16 unchanged repository source
checks, require a single metadata query including the cold observation.
Exercise index loss, order withdrawal and rebuild in
`published_generation_observes_committed_source_and_retirement`.
These limits cover synchronous local work. Attribute installed-app traffic
and physical I/O independently.

For a local group observation, reuse the directory proofs in history and
owner lookup. Check the visibility mode once under the privacy guard.
Keep only eligible roster additions and, in invisible mode, the full
identities of eligible owners. Drop this working set after the observation.
Exercise public, hidden, granted and revoked access in
`group_proof_snapshot_borrows_directory_proofs_and_rechecks_owner_visibility`.
An unchanged maintenance turn still reads zero document bodies after settling.
Repair and a change of inputs must re-evaluate the evidence.

A file offer can request either the first retained alias or an exact
conversation. Rebind each transcript header lookup to the current key.
In `received_lookup_alias_and_conflicts_remain_exact`, require zero
recompilations and sorts and fewer than 100 VM steps per lookup on
average for each shape, including misses. Deleting the first alias
must expose the next one. Check an indexed plan before and after
collecting statistics. This budget covers the header search only.

Exercise global, conversation and file header pages in
`file_selector_is_scoped_metadata_and_deleted_ordinals_cascade`.
Vary the page budget and seek past the final ordinal. Each page must run
the current query with no recompile, sort, full scan or body read.
The small alias fixture allows fewer than 150 VM steps per call on average.
In `metadata_page_misses_seek_past_concentrated_history`, a missing scope
among 2,048 headers must cost fewer than 100 VM steps before and after
planner statistics are collected.

Count zero-apply rounds by outcome before tuning recovery. Compare completed
rounds separately from continuation, limit and rejection counts. Exercise
`zero_apply_turns_partition_the_total_once_even_when_flags_overlap`.

For an unchanged author with ten offers, 32 repeated first-page requests
must execute zero additional offer selects. Continue checking the owner and
source on every request. Overlapping and trailing pages must see the suffix.
Exercise `consent_offer_scan_reuses_small_author_window_and_observes_changes`.
Seek the file or author ordinal index for a single-filter offer page.
Keep the combined file and author query eligible for its compound index.
Preserve the original row and byte limits.
In `offer_pages_seek_past_unrelated_files_without_recompiling`, require
fewer than 200 SQLite VM steps per unfiltered or single-filter query shape
across the 64-file fixture, no sorting or recompilation for those shapes,
and no manifest bodies for any shape. Check the last file,
absent keys, first and subsequent pages, and deletion on a warm connection.
The same bounds apply when starting or resuming a transfer after idle.

Single manifest reads copy at most one bounded body and its digests inside
the guard. Verify and decode the owned bytes after release. Keep page reads
bounded to one raw body at a time. Exercise
`manifest_body_statement_reuses_compilation_and_rechecks_current_binding`.
After the active owner check, use one indexed statement for the exact event,
canonical snapshot and bounded body. Return no body on an event mismatch
or an invalid size. In the 64-file fixture, a hit and miss together must
take fewer than 400 SQLite VM steps. Check the current
account, deletion, aliases and binding corruption with
`exact_offer_manifest_checks_one_owner_before_reading_the_body`,
`display_aliases_keep_the_established_file_transfer_binding` and
`account_adoption_fences_old_book_without_importing_former_account_offers`.

Changing file keys must not recompile either the manifest lookup or the
explicit decision query. Check SQLite's reprepare counter on the bundled
library with \`file_decision_reuses_the_plan_across_missing_offers\` and
verify live policy changes in \`consent_publication_reads_current_policy_once_per_offer\`.
Cache only the query plan. Preserve the current decision and repair deadline.

A receive turn reads download and local preparation demand under one
account guard. Empty or expired withdrawal queues require no per-office
lookups. Follow the transcript continuation without an extra terminal
file deadline read. Each media index can retain one inactive collection
observation until the next source commit or the five-minute repair
deadline. Check the writer fence without waiting. A busy fence falls
back to storage. An active empty page still requires durable completion.
Exercise `withdrawal_turn_skips_empty_and_expired_queues_but_checks_live_relay_receipts`,
`idle_gc_rechecks_after_repair_or_another_handle_schedules_work` and
`file_deadlines_check_the_last_header_without_an_empty_tail_read`.

For up to 128 pending file receives, size the runtime order to the pending
IDs. An empty queue allocates no ID slots. Listing conversations must skip
completion probes. Only the selected conversation checks its completions.
Keep fair rotation, cleanup rollback and the larger queue's indexed fallback.
Exercise `file_receive_empty_candidate_turns_do_not_commit_or_rewrite_scan`,
`file_receive_idle_tail_preserves_order_without_durable_rewrites` and
`file_receive_interleaved_tail_retains_cross_conversation_fairness`.

When comparing a group frontier, receipt or source proof, collect up to 32
IDs outside the connection lock. Check them in order under one read guard
per page. A missing ID stops the check. A foreign ID still requires its own
retirement check. Keep no permission memo across guards. The indexed test
`group_presence_batches_scope_checks_without_skipping_failures` compares
65 scalar guards with three page guards and checks that no bodies are read.
Each ID still needs a scope lookup.

Account custody migration may stop following projection changes only after
a complete journal revision maps every observation to a signed head without
a known missing blob. Revocations also supersede the legacy observation.
Retain only a revision and a coverage flag for settled work. Across 16
document invalidations require zero migration pages, certificate builds
and body reads. If event history is missing, keep following projection
changes and publish only uncovered rows when history arrives. Retain the
independent five-minute, one-page repair deadline across projection changes.
Only unbacked journal changes restart migration. An online confirmation or
revocation already has a signed document. Keep the journal revision for
live readers and track migration invalidation separately. After settling,
16 alternating live changes must add zero migration read guards, body reads
or certificate builds and must preserve the repair deadline. Before settling,
holder reports alone cannot supply missing history. Restart still checks
the journal and each repeated live confirmation checks the actual payload.
Exercise `published_custody_updates_refresh_live_readers_without_restarting_migration` and
`migrated_custody_ignores_projection_churn_but_repairs_and_follows_missing_history`.
Run the full local maintenance turn after each of the 16 changes. After
settlement it must read zero extra group document bodies and schedule no
follow-up inventory pass. A single holder change previously reopened three
bodies in this fixture. The publication owner adds one node-local 64-bit
revision. It retains no documents and creates no timer.
In `unchanged_channel_maintenance_does_not_rehydrate_projection_or_distributions`,
eight holder notifications previously caused eight extra group listings.
Require zero and preserve the parked deadline. Early wakes and due decisions
share the membership revision. Group inventory, control and unclassified
changes still invalidate it. A due repair still lists current groups.
Measure live report frequency separately before estimating disk savings.
After cold migration settles, compare `custody_live_changes` with
`custody_migration_pages` in complete desktop windows. Live changes alone
must produce zero new migration pages. Keep gap and periodic repair pages
separate. The four sparse counters add at most 176 bytes per summary.
Exercise `custody_work_separates_live_changes_from_nonempty_pages_and_resets`.

For account roster changes use one peer snapshot per observation.
After settling the account owner, six new introductions of an existing
device must admit zero extra local maintenance turns. Keep the sibling
retry deadline stable and allow a new listening port immediately. No
additional retained snapshot, timer, or storage lookup is needed. Verify
`unchanged_roster_heartbeat_does_not_admit_local_maintenance`,
`sibling_wake_retry_only_reopens_for_a_changed_participant_listener`
and `presence_return_wakes_without_an_intermediate_offline_observation`.
Measure live guard counts separately from admitted turns.

During account custody migration, select scopes for at most 32 journal rows
under one read guard. Preserve missing IDs and repeated holders in position.
Check retirement once per distinct scope under that guard. A failed selection
leaves the page cursor unchanged. Release storage before checking membership
or signing. Before a migration write, release the document lock, read live
event scope and retirement again, then compare the latest document head
under its own lock. An unchanged readable positive observation needs no
second scope read. Build the local observer certificate at most once per
page. Reuse successful body checks by content hash and length only after
checking each signed key, holder, role and completeness. Drop the evidence
at page exit or error. In
`sparse_custody_repair_visits_only_one_page_and_retains_failed_cursor`,
65 complete heads for one holder require three body reads and three
observer certificates across pages of 32, 32 and one. This keeps cold selection and the existing sparse repair
bounded without retaining evidence between turns. See
`custody_scope_page_preserves_positions_and_rechecks_before_publish`.

For a ready inbound range continuation, the participant adapter owns
the initial live check. A ready root requires three checks in total, at
entry, after preparing the root and after encoding the reply. An expired
policy must fail at the first check. See
`range_continuation_checks_entry_once_and_rejects_policy_changes`.

For inbound sync, skip unrelated extension decoders on ordinary frames.
Preserve the original range and file capability flags across all five
fingerprint versions. Check
`inbound_frame_routing_preserves_legacy_tags_and_rejects_trailing_data`,
`range_probe_preserves_versioned_capability_flags_and_strict_decoding` and
`inbound_frame_counts_are_sparse_subsets_of_the_same_guard_totals`.
Count each classified frame once at dispatch and each database callback
separately inside the existing work window. Allow zero or many callbacks
per frame across yields. Use five fixed frame counters with matching callback
counters and one nonblocking collector update per classified frame. Derive
chunk totals from availability and individual requests in the same window.
For a successful availability send in this scope, classify the existing
bitmap of at most 32 slots and make one nonblocking update after the send.
Never retain a copy of the bitmap. The three optional outcomes add at most
122 bytes per summary. In the same update, group empty responses by
[request shape](ARCHITECTURE.md#operational-logging-and-diagnostic-exports).
Compare at most 64 entries of three 64-bit tags. Allocate the table only
on the first empty response. Release it when detaching the window. The
five sparse counters add at most 195 bytes and no database work.
Exercise `chunk_replies_require_an_inbound_map_and_do_not_count_as_requests`
and `empty_chunk_observations_separate_peers_files_and_ranges_then_expire`.
Two additional counters track profile relay changes and retained direct
completions. Aggregate retained targets once per reconciliation. Record
no payloads, peer identifiers or extra database queries.
When live view validation fails, reuse its existing reason observations.
Keep nine fixed counters in the ordinary summary after site sampling ends.
Check independent checkout counts and per-window reset in
`view_validation_evidence_is_sparse_and_independent_of_checkout_counts`.

An empty duplex offer page needs no consent context. Keep the nonempty
page check before hint lookup and the second check before storing a result.
Require zero context reads during settled rotation of six empty scopes in
`incremental_mailbox_six_scope_rotation_stays_metadata_and_network_quiet`.
Check policy changes during preparation and a page with all hints present in
`incremental_pending_consent_without_publication_stays_quiet_until_decision_changes`.
After an append to that established mailbox, require one actual custody
probe for the confirmed control, with zero local offer preparations on
a positive reply and zero for the seven unpublished pending offers. Expire
only the first pending hint and append again. Require one local preparation
and one probe for the still-confirmed control. Check all eight previously
confirmed wrappers in
`unrelated_relay_mailbox_keeps_send_only_consent_quiet`.
On a guarded TCP drain with no competing work, send those eight probes
before consuming a reply. Require ten producer observations for the
all-positive case (discovery, eight selections and one final check),
one session progress page and no repeated probe at the same revision.
With cold session comparisons the loopback fixture measured ten read
callbacks across both peers in single-request mode and three in window
mode. Require at least seven saved callbacks on equivalent requests.
Retry all eight after truncation or a duplicate reply. Two misses cost
two fresh offer preparations and exactly two uploads while both decisions
remain live. Replace the second during the first upload and require only
one upload. No probe or repair renews the drain deadline. Count frames
and producer checks separately from SQL callbacks and physical disk reads.
Allow two IDs and a remote floor per live confirmation within the 512-offer
limit. Keep no bodies. Check replacement during a wait, independent floors
and the original five-minute deadline in
`quiet_consent_recheck_updates_only_the_live_confirmation_without_renewing_it`
and `duplex_control_miss_rechecks_a_replaced_consent_before_upload`.
Count successful in-place floor updates as `consent_rechecked`, separate
from fresh admissions and discovery misses. Check expiry across 64 appends in
`quiet_consent_mailbox_append_only_preserves_unpublished_pending_work`.

Keep at most one optional instant and two observed counters per offer
within the existing 512 entries. No extra task, store read or timer is
needed. On 90 successive one-second appends to a stable mailbox, require
three positive rechecks of a confirmed offer at seconds 1, 31 and 61 in
`quiet_consent_watch_burst_keeps_the_first_probe_and_fixed_repair_deadlines`.
An interrupted full pass, rollback, missing evidence, source change or
expiry must restore work. On real TCP, after eight successful rechecks
and a second append, require zero old HAVE requests and one producer
observation on the watch delta. A full drain of the same revision still
requires all eight probes. Compare with
`unrelated_relay_mailbox_keeps_send_only_consent_quiet`. Measure physical
I/O separately from the number of probes avoided.

When diagnosing repeated consent work, separate lookups from removals.
Compare `consent_absent` with expiry cleanup (`consent_pruned`) and
capacity removals (`consent_evicted`) across consecutive windows. Keep
these counts sparse and bounded in
`consent_hint_counts_are_sparse_bounded_and_reset_with_the_window`.

For consent hints, rotate 256, 257, 320, 512, 513, 640 and 1,024 offers
across eight exact scopes in
`quiet_consent_repeated_scans_keep_confirmations_without_extending_expiry`.
With 512 offers and 193-byte keys the three warm passes require zero
preparations instead of 394, 406 and 409 in the former inline layout.
This is a deterministic cache exercise. Count live misses and timeouts
separately. The 512-offer queue has a separate 128 KiB scope budget.
Exercise shared ownership and byte refusal with
`quiet_consent_shares_exact_scopes_and_reclaims_all_charges` and
`quiet_consent_scope_pressure_does_not_spend_live_confirmations_on_refusal`.
Keep the initial five-minute expiry and fresh send authorization. For an
established mailbox and a non-pending encrypted decision, back off only
after full selection and a fresh positive HAVE for the same due item under
unchanged authority. Recheck after 5, 10, 20 and then 30 minutes. A missed
signal can cost up to 25 more minutes before eligibility. Keep ordinary
checks for external files and unpublished or revoked pending decisions.
Allow one optional interval per offer within the existing 512 entries.
Only the first hour after a positive check can inform another interval.
Reclaim due entries first under pressure. Exercise
`quiet_consent_only_fresh_encrypted_have_can_extend_a_due_repair` and
`quiet_consent_reclaims_due_history_before_live_offers`.

In `incremental_mailbox_revalidates_only_the_selected_consent_offer`, run
12 loopback exchanges after the profile refresh, advancing only hint ages
by 301 seconds each time. For eight unchanged encrypted decisions, require
24 local selections and 24 HAVE requests (previously 96 each), zero uploads
and immediate recovery on relay replacement and policy changes. The fixture
measured 168 connection reads across the two participants, down from 528.
Measure host callbacks and physical disk reads independently. A background
turn may also process new messages or repair unrelated streams.
In `quiet_consent_pending_sweeps_keep_hits_without_displacing_confirmations`
reserve all but 7, 8 or 512 slots for confirmations and rotate one more
pending offer than each remaining capacity. Require at most four misses
per warm sweep and preserve each original confirmation and expiry.

Exercise a repeated private settlement in
`relay_held_quiet_deadline_repairs_actual_silent_custody_loss`. Preserve
five-minute recovery of a lost copy with no redundant progress notification.
For group files check the final pending transition, competing demand and
missing-offer handling in the authorization and file book tests.
Measure dispatch and card lookup steps against unrelated recipients and
files in the same account. Include absent events, NULL and changed demands.
A repeated settlement needs one owner check. A changed settlement needs a
second check inside its write transaction.

Writing encrypted media must not force a rescan of settled consent offers.
Reserve both streamed locators in one commit, then finish the destination
and retire the temporary locator in one commit after durable replacement.
No database guard spans encryption or filesystem sync. At capacity, failure
to admit the part must roll back the destination reservation. Exercise
`indexed_media_stream_reservations_roll_back_together_at_capacity` and
`indexed_media_failed_completion_flag_never_exposes_ciphertext_as_plaintext`.
In `incremental_mailbox_revalidates_only_the_selected_consent_offer`,
one unrelated media write followed by a settled eight-offer round previously
cost four index commits, eight selections and eight HAVE requests. Require
two commits and zero repeat selections or HAVE requests at 75 seconds.
Preserve source notifications, real policy changes and five-minute repair.
These counts cover one fixture. Measure disk activity independently.

On a warm database, appending an unrelated local profile must also keep
those eight offers quiet. In the same loopback at 75 seconds, repeated
preparations and HAVE requests each fell from eight to zero. The pending
case in `incremental_pending_consent_without_publication_stays_quiet_until_decision_changes`
needs one current scope read, down from two. Retain one extra generation
per work stamp and clock. Charge it to the existing scope byte limit.
Observe the publication under the existing connection guard, with one
temporary flag and no additional SQL or polling. First-time schema creation,
unexpected writes and reopening still invalidate the hints. A quiet lookup
cannot postpone the five-minute repair.

For a page of at most eight consent controls, restore a repeated group's
projection once per unchanged source. At most four groups can repeat.
Release the projections at page exit, including errors. Recheck each manifest's
visibility, exact file, sender, device and policy. The two-offer loopback in
`consent_page_shares_only_the_current_group_projection` counts restorations
on two consecutive pages and compares both controls with single-offer results.
The count excludes per-file validation and says nothing about physical reads.

One scalar offer route needs one database read guard, including parent
lookup. In `scalar_offer_routing_reads_one_guard_and_propagates_storage_errors`
eight direct offers on the group lookup path previously took 24 callbacks.
Require eight and preserve read errors and retirement. The incremental
consent owner also uses this route, with fresh checks after each wait.
A batch still reads one parent page. No routing evidence outlives the step.

For a signed local Profile echo retain the owner and repair revision checks.
Only foreign events require a processed fact. Across eight warm hits,
`incremental_receive_own_profile_transport_mapping_survives_fresh_operation_and_reopen`
requires zero VM steps on that fact statement. Its foreign counterpart
`incremental_receive_processed_profile_transport_mapping_survives_fresh_operation_and_reopen`
requires positive steps and a fresh fetch after removal. Both retain their
account check, so the guard count alone cannot distinguish them.

When preparing consent for a direct attachment, inspect membership events
and the local channel checkpoint together. A foreign profile fails closed.
`direct_offer_metadata_uses_one_guard_and_rechecks_membership` compares
16 guards with eight for eight direct offers and exercises a later membership
change. These counts exclude manifest lookup and all subsequent receive
policy checks. Neither path schedules work at startup or after demand ends.

Retain one indexed kind result per leased repository, including absence.
Reuse requires the exact conversation, kind, committed MAIN version and
source epoch. Keep the database guard and the direct offer's account and
local checkpoint checks. An unchanged sequence of 32 probes after warmup
must add zero scope queries and zero kind statement steps. Exercise busy
hints, uncommitted appends, rollback and retirement in
`kind_probe_reuses_only_committed_scope_and_kind`.

When classifying a scalar receipt candidate, resolve the retained event's
conversation and BLOB rowid in one cached statement before checking the
conversation lifecycle. A ranked scan can use its own joined rowid only
for the same validated conversation under the current guard. Keep both facts within the same read guard.
Require one lookup per prefix, no separate scope query and no full event
decode in `participant_ciphertext_prefix_resolves_the_live_scope_and_rowid_once`.
Keep the 64-byte limit and large-parent and attachment extent coverage.

For a scalar offer recheck, retain at most one active event and conversation
per repository. After reading the manifest, repeat the parent lookup under
a fresh guard. The same committed version must add zero conversation and
scope queries. Keep body verification and current file permissions live.
Never retain a missing result. Exercise contention, rollback, deletion,
replacement and retirement in
`event_conversation_reuses_only_a_committed_active_event`.

For a conversation with no file offers, an exhausted all-author lookup
also excludes sent scopes for that traversal. Require one offer read and
zero sent-scope reads per empty conversation. Recheck on the next traversal
and preserve error propagation. For one private offer and five live
candidates, read one offer page and one sent-scope page in two database
callbacks (previously seven). Removing the offer leaves one callback and
no source. Limit author matches to the current routing candidates and drop
them after the pass. Check both page counters and total reads in
`attachment_recovery_scans_file_scopes_once_for_multiple_peers`. After
validation, retire an erased DM manifest with its processing marker in
one transaction. A failed retirement must remain retryable. Verify that
a second retry after success performs zero writes and sends no receipt in
`erased_file_receive_retires_only_after_checked_commit`.

A discovery checkpoint can insert its own cursor or advance its ordinal.
Reject indirect writes and leave the transaction retryable on failure.
Only the guarded checkpoint may preserve a warm work stamp. In
`incremental_pending_consent_without_publication_stays_quiet_until_decision_changes`,
another peer advancing that cursor must cause zero extra offer preparations
for eight previously checked offers. A real decision still invalidates them.
Ordinary rotation of old positions adds no guard or statement reprepare.

The consent discovery cursor alone may wrap to the first eight offers.
For a warm, complete first page of zero to seven offers with no cursor
movement, budget one checked read guard per discovery, zero offer SELECT statements
and zero writes. `stationary_consent_discovery_shares_one_checked_cursor_guard`
exercises 32 repeats and removal. This counts callbacks, excluding later
control selection. Keep the separate cursor validation when moving. Test
tail order and wrapping with `consent_offer_scan_reuses_small_author_window_and_observes_changes`
and `consent_discovery_never_treats_a_short_suffix_as_complete`.
For the same checked owner, use two read guards per moving page, including
cold discovery, the two-offer tail and the wrap in the ten-offer case.
The first guard covers discovery and the second rechecks progress. An
exact eight-offer wrap still checks for a suffix but needs one guard when
the position is unchanged. Exercise that boundary and a distinct profile
in `consent_discovery_checks_full_wrap_and_declines_another_profile`.

For private attachment history with negotiation, remote delta and controls
already finished, run live admission immediately after the cooperative
yield, ahead of any payload or wire work. Preserve the checks at every
external boundary. A declined or failed check aborts the transfer.
`private_file_history_continuation_rechecks_consent_after_yield_before_io`
checks three consent reads on a cold single wrapper, two on a cached hit,
four on a cached miss and one on refusal after yielding. Recheck consent
at the HAVE reply. On a miss the selected body reader checks the history
view before loading and after local preparation. Wrapping adds no consent read. Check
both the view and live permission before sending and after acknowledgement.
A refusal or a stale view at the reply must leave the remote and the
cursor unchanged. For a two-part dispatch the head admission also
validates a positive tail reply. Exercise three checks on two positive replies,
missing parts and withdrawal with
`file_dispatch_segment_probes_recheck_each_reply_before_progress`.
A cached two-part dispatch sends two existence probes, one per part, on
file, publication and duplex paths. Count
write confirmations separately. Both parts held, only the tail held and
both parts missing require two, three and four HAVE requests respectively.
Charge the second existence probe even if a tail miss prepared the pair.
Check terminal custody independently.

In `cached_history_miss_shares_the_body_read_admission`, visit a second
office with a known wrapper and an empty mailbox. From the first individual
miss to the next send, require two history view checks and three database
read guards for one wrapper. Validate before reading the body and again
after synchronous wrapping. A cached segmented repair needs three checks
and four guards through the first send, including separate part admission.
Keep live sender permission at the reply and the send. No permission, body
or reply is cached across requests. Count a probe window separately.

For a private manifest, retain at most 64 acknowledged rank ranges in
the existing file dispatch receipt. Keep the selection page bounded even
when every rank is skipped. Interrupt after a neighbor is acknowledged.
The exclusive owner can retain up to 64 pending ranges, using the existing
bounded dispatch progress. After resumption, completion and cache eviction,
a fresh authority observation on the same relay must cause zero probes for
acknowledged neighbors from either stream and still check the requested
manifest. Replacing the store under the same key must recover both
predecessors when requesting the third manifest. On an empty store,
request the first, second, second again after eviction, then the third.
Require zero probes or uploads for later rows, zero replay for the completed
retry and durable confirmation of each new target. After each in-memory
eviction, cycling through the three completed targets requires zero
history probes. Delete an unrelated conversation, cancel after negotiation
and retry the last target. Require one target probe and zero probes for
its 18 predecessors. Keep one bounded hint per existing DM and relay scope
with the existing 64 target pairs and 64 rank ranges. Add no timers,
extra checkpoint reads or startup work.
Exercise this in
`file_dispatch_sends_only_the_requested_manifest_identity`.
Count an earlier DM row or the requested manifest once per admitted probe,
using the selected ID already in hand. Reconstruct the existing DM total
from both buckets. The earlier-row subset adds at most 41 bytes per
summary and no additional collector update. Exercise
`file_dispatch_has_a_distinct_publication_priority_key` and
`probe_intents_reconcile_and_colliding_sites_use_only_static_labels`.
When an old store's completion survives a replacement, check the interrupted
cursor against its own store, mailbox, epoch, first-seen marker and both
progress floors. For nine selected rows on the replacement require three
successive disjoint runs of three across a reconnect and a view eviction,
then zero history probes on the completed retry. Exercise
`stale_file_completion_does_not_rewind_replacement_progress`.
Record one cause for a discarded file completion in the existing summary
update. Compare only in-memory delta fields. The eight optional counters
add at most 312 bytes per window. Exercise
`file_clear_reports_the_first_changed_component` and
`file_clear_reasons_share_the_parent_window`.
Replaying an identical sent scope changes neither durable nor runtime
revision in `sent_scope_repair_failure_installs_no_permission_and_retry_recovers`.
These limits concern repeat probes and invalidations. A changed authorization
can still require a new local selection.

### Account channel invalidations

Within one eligibility turn, merge live and cached devices before checking
shared membership. Retain roster precedence even for post offices. Skip the
scan when only siblings remain. Resolve both device keys with one shared
preparation allowance. Two cached members of one current group require one
state decode, including when an unrelated live device shares a member's
account. Defer unresolved private hints on error. Propagate incomplete
required decisions to the usual retry owner. No membership decision
survives the turn or replaces pinned dial authorization. Exercise
`account_maintenance_resolves_live_and_cached_members_in_one_pass`.

Before an existing retry or refresh deadline, notification handling may
reuse the repository's last committed source and destructive revisions.
Copy the pair before trying the leased writer's in-memory epoch check.
Do not wait on the hint lock or call SQLite on a hit. A changed source,
busy writer, fault or missing hint takes the ordinary observation path.
Recompute policy, roster, device, document and capability inputs as before.
The hint cannot grant authority or acknowledge a cycle. Due work, explicit
drivers and completion still check MAIN. No additional cache, wake or timer
is needed. `account_maintenance_wakes_skip_storage_but_observe_live_changes`
requires zero database read callbacks for 64 unchanged warm notifications
and one for the next full observation.

Keep one additional 32-byte candidate digest per retained input. Before
the existing deadline, a new IP for an unrelated unchanged announcement may run
eligibility once but must cause zero local list reads, projection rebuilds
or earlier inventory polls if both observations agree after qualification.
Exercise `account_maintenance_unrelated_route_preserves_successful_inventory_deadlines`
and `unchanged_channel_maintenance_does_not_rehydrate_projection_or_distributions`.
The same endpoint change on a sibling must invalidate its capability.

After a failed sibling inventory continuation, use the existing 60-second
poll deadline. With local work settled and other lanes idle, require zero
extra eligibility scans and zero group state decodes on four early turns.
Hold only the existing cursor. A ready binding continuation or a channel
already in the queue can still advance. No startup work or new timer is
needed. Check the due loopback poll in
`failed_sibling_page_parks_its_cursor_until_the_retry_is_due`.

For an unfinished rotation, six unrelated address updates before the
retry previously caused six inventory body reads. Require zero and leave
the deadline and cursor unchanged. Qualify changed routes and keep the
cycle incomplete.
Check sibling, privacy, missing body, explicit and due turns in
`deferred_inventory_ignores_unrelated_routes_but_rechecks_live_sources` and
`deferred_account_maintenance_requalifies_routes_without_settling_or_sliding`.

Use current IDs for account maintenance without resolving display member
counts. With a verified ordinary archive and a sibling reference, eight
explicit listings previously read the inventory body eight times. Require
zero reads for those listings and one for a display query. Exercise
`maintenance_uses_archived_checkpoint_ids_without_rereading_display_inventory`
and `temporary_chat_rules_and_terminal_cleanup`. A sibling page stops
checking authority at the first eligible group beyond 64. Recheck that
candidate on resume. Ineligible IDs still require a decision and a sparse
page can visit every remaining candidate. Building the ordered ID list
still visits the current book, archive metadata and uncovered references.
Do not add a cache, timer or startup scan to maintain this list.

When listing channels for maintenance or display, the ordered IDs group
temporary chats by their common prefix. Skip dissolved temporary chats
and page the remaining temporary IDs by 32. Resolve only their deadlines
by primary key, then release the connection before checking the clock.
Ordinary channels require no deadline lookup. Preserve list order, omit
missing and expired rows and propagate a page error without returning a
partial list. Retain no visibility decisions across listings. At 0, 1, 32,
33 and 34 eligible temporary IDs require 0, 1, 1, 2 and 2 deadline reads
in `temporary_chat_listing_pages_live_deadlines_and_retries_storage_errors`.
This bounds work per page. It leaves the number of listings and the
cost of assembling the candidate list unchanged.

For archived metadata, filter in the ordered checkpoint query before
limiting the page to 32. Consume a short final page without an empty
follow-up query. With 0, 1, 32 and 33 archived groups, require 1, 1, 2
and 2 executions respectively. Exercise
`archived_metadata_short_tail_needs_no_empty_query`.

For a live post office, retain its identity, role and account in the existing
candidate digest. Omit its addresses from this worker's comparison. In
`account_maintenance_ignores_only_relay_address_changes`, four address
changes with three local groups previously ran four eligibility passes
and decoded twelve states. Require zero of both before the deadline.
A new ordinary address must still check all three groups for a non-member.
Removing the office must recheck eligibility because a cached participant
may become visible. This budget excludes changes to signed announcements,
private route storage and other inputs. Measure their frequency separately.

Use one initial scheduling observation for a burst of already queued
invalidations. Keep the retry deadline for incomplete work. No per-channel
queue survives the turn in this owner. Verify broadcast lag, overlapping
watch changes and an update during work with
`account_maintenance_coalesces_backlog_and_retains_inflight_changes`.
The independent control replay and custody subscribers retain their events.
Pace consecutive notification turns even when each signal arrives after
the prior read. The first wake after startup or a quiet interval is immediate.
Four more signals spaced 100 ms apart must cause no new observation in
those 400 ms and one by 501 ms in the paused-clock regression
`account_maintenance_paces_followup_without_sliding_under_churn`.
An earlier scheduled repair takes precedence. With no follow-up signal
there is no extra timer or database read.

### Account contact reconciliation

Local maintenance advances at most one 16-item page per direction. Publication
uses the accepted profile revision. Projection uses the public document update
counter and device policy revision. Unknown document scope invalidates projection.
An unrelated inventory continuation after settlement costs one scalar profile
read and no contact pages. Keep receipts authoritative, rescan on restart and
use the existing maintenance deadline for five-minute repair and five-second
failure retry. A failed cursor must wrap before it can certify a complete pass.
Exercise 32 custody changes in
`inventory_turns_skip_settled_profile_pages_and_reopen_on_changes` and partial
failure in `failed_profile_page_cannot_acknowledge_a_partial_pass`.

During repair, seek the next 16 accepted revisions plus one lookahead and
match only the selected account and source pairs against scoped receipts.
An unchanged full page requires two database read guards for publication
and one for projection, with zero profile bodies. Within each direction,
reuse one prepared statement for at most 16 exact receipt probes. Count
these probes separately from database guards and physical reads. Keep the locked
per-head checks on a miss or a failed batch. Exercise exact completion and
a missing middle receipt in
`periodic_publication_finishes_an_exact_sixteen_profile_page`. Check the
primary-key seeks in `publication_revisions_seek_a_single_page_and_one_lookahead`
and `receipt_page_seeks_exact_scoped_keys_and_preserves_sparse_slots`.

### Current channel membership reads

For device eligibility, inspect at most eight groups per log and database
guard. A full miss across nine ready groups takes two guards. In three
passes, require six guards (previously 27), six account checks and all 27
source validations and state decodes. A first-group hit reads one state.
Release the guards at a stale source and resume after that group using the
same bounded preparation allowance. No membership answer survives the call.
The scan still scales with the number of groups on a miss. There is no new
startup work, timer or idle scan. Exercise
`membership_pages_stop_at_first_match_and_recheck_every_group_on_a_miss`
and `current_group_membership_unapplied_leave_fails_closed_and_advances_boundedly`.

Read the published job, projection and authority rows under one guard with
account and exact source checks. Reuse the published revision only for this
read. Independent replay loads must resolve their own source revision. Decode
outside the guard. Read at most eight member lifetimes and eight revocations
per page. Validate the canonical source before reading each page. On the last
page, recheck the account and any required exact publication after the fact
queries. An empty publication still needs this guard. Only an unchanged
committed MAIN version and writer epoch on this connection allow the entry
source check to cover the final check. If either is unknown or changes,
repeat the canonical query. No permission survives the read.
Exercise stale entry, a change within the page and missing version evidence in
`legacy_member_final_page_rejects_old_and_changed_sources`.

The two-member fixture in
`channel_hot_source_queries_reuse_prepared_vms_and_read_fresh_state` checks
two guards per hit, one per miss, zero standalone revision queries on the
published path, one per independent load, append invalidation and owner turnover.
For visibility with capture, expect three canonical source queries across two
guards on an unchanged one-page hit in
`visible_projection_shares_capture_and_rechecks_the_published_row`.
For direct local membership checks, four hits and four misses must share
one compiled statement across eight executions with no recompilation.
Read the current account and source on every hit before decoding the row.
Use that same row for the receive name and publication. Finish each runtime
turn with one account check per guard, including an absent queue entry.
Repeat validation in the deletion transaction. Check eight quiet completions
against eight account statement executions in
`runtime_scheduling_keeps_work_hints_and_quiet_cached_plans_but_reopen_invalidates`.
No new cache, background wake or durable mutation is needed.

### Channel presentation ranks

When checking or rebuilding channel metadata, use one checked read guard
for the ten control kind probes and optional replica probe. Execute one
cached rank statement per stamp set, with one bounded index seek per kind.
Missing ranks remain -1. Startup, background refresh and active changes
share this bound and schedule no additional work. Keep the probes below
500 VM steps per set on average with 1,020 additional rows of the same
kind, without sorting, a table scan or recompilation. Check
`channel_rank_queries_bound_execution_and_keep_replica_separate` and
`presentation_stamps_share_one_checked_read_and_reject_stale_sources`.
On a prepared channel, each readiness check, history policy lookup or
presentation install uses one read guard including account, published
source, log revision and the required ranks. Decode outside the guard.
Recheck independently supplied sources and all writes. Check
`prepared_channel_reads_each_use_one_fresh_source` and the VM counts in
`channel_hot_source_queries_reuse_prepared_vms_and_read_fresh_state`.

A prepared presentation checks for residual work in the metadata lookup.
On a clean hit require one guarded read and no write transaction. Recheck
the source before deleting residual progress. Exercise both paths with
`prepared_channel_cache_avoids_empty_delete_and_retires_residual_work`.

Count the runtime scheduling decision in the same single read on a full
local presentation hit. Check the canonical tail and local membership with
the matching book, even when no runtime entry exists. A miss still runs
the scheduling check before any selector work or stale return. Exercise
`presentation_turn_keeps_repair_demand_on_incomplete_or_stale_projection`.

### Channel decision replacement

Within one header reduction, keep at most eight predicate keys with at most
160 bytes of key and cursor per entry. Larger entries and excess keys use the
existing guarded SQL path. On suspension, save the last fully examined cursor
or result for each buffered key in one transaction. Do not persist buffered
answers when committing the checkpoint. Exercise
`channel_decision_replay_flushes_only_when_suspended_and_rechecks_ownership`
for interrupted writes, retry and replacement, and
`channel_indexed_authority_tail_and_warm_turns_read_no_historical_bodies`
for single-turn replay.

During projection replay the same job and channel can advance to another
event. Retire any ancestry selection and remove old answers in bounded
steps. Once the last answers fit, reset the existing decision in place in
that transaction. A lost update must roll the step back. For one old answer
expect two changed rows, including the reset. This is a logical work budget,
not a disk byte estimate. Exercise
`channel_decision_replacement_rejects_old_predicate_publication`.

### Retained Favorite attachments

Open the encrypted volume setting with the existing profile. Do not hash the
library at startup or on an idle timer. Only an active copy displays progress,
sampling up to four selected file IDs per 500 ms visible turn. At most four
local preparation jobs run on a node. A push decoder buffers two 64 KiB blocks
between the decoder and media encryption. Sibling transfer queues hold four
16 KiB frames. Preview retains its separate memory limit. Size summaries are
requested by the storage view. The UI displays 20 rows per page. A configured
budget uses logical file bytes and must never trigger automatic eviction.
Exercise cancellation, offline storage, recovery and the large-file loopback
in the [Favorites contract](features/favorites.md#ownership-and-acceptance).

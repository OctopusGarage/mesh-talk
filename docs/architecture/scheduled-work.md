# Scheduled work and recovery

Use this guide when a feature needs work to run at a deadline, retry after a
failure, or reconcile after missing an event. The [event-driven design
guide](event-driven-design.md) owns event semantics and subscription rules.
The [performance guide](../performance-requirements.md) owns resource budgets.

The source can wait for one snapshot acknowledgement after verification.
Bound that wait to two minutes, retire the WebView request on failure or
timeout and revalidate the issuing session before changing policy.
The desktop [invitation receipt](event-driven-design.md#event-catalog-and-registration)
waits at most one code lifetime without holding a runtime guard. Dropping
the sender invalidates the code without a success message. The visible countdown still expires
if the WebView misses the signal. Never poll device inventory for completion.
A signed-out transfer owns one 30-second timer to reveal local recovery.
Clear it on completion or unmount. After an explicit stop, a ten-second
watchdog offers recovery instructions if the native reply is still missing.
It never retries or unlocks sign-in. One user-requested recheck may
repeat the exact withdrawal while the original reply is outstanding. Retire it on reply, completion or
unmount. Only the native owner's confirmation
of removing the selected unpublished ticket can release sign-in early.
A busy commit, missing ticket or unknown result cannot permit resubmission.

The private file scheduler checks current destination eligibility before
admission. With no retry deadline or cursor, defer route preparation to
worker reservation. During failure backoff, compare live routes with the
parked route set. Suppress another consent lookup only while the original
deadline, file change generation and successful custody observation match.
Recheck on changed inputs and before restoring a due cursor. Drop the
observation with the continuation, including on network reset and eviction.
Never use a scheduling observation to authorize a transfer.

Once the profile publication owner has selected a recipient, the relay path
revalidates that exact device and conversation against current signed
discovery and privacy policy. Keep full roster reconciliation at the
publication owner so individual attempts avoid enumerating unrelated peers.
Peer-name projection runs on roster changes, startup and the existing repair
deadline. A recently measured fast direct route gets a short head start of at
most 200 ms for profile publication. A direct failure starts the relay path
immediately, and unknown or slow routes use the existing concurrent paths.

Timed account-channel maintenance treats roster, network, UI, document,
availability and channel notifications as invalidations of the same input.
Acknowledge the pending generations and resubscribe past any channel backlog
before reading current state. Keep later changes pending through all waits.
After a notification-driven turn, a new notification may wait until 500 ms
after completion or the existing repair deadline, whichever comes first.
Further notifications cannot extend that wait. The owner waits only on
demand, holds no locks during the wait and drops it on cancellation.
An early wake may reuse its fresh scheduling input for admission. Completion
still checks current state independently. Event-only drivers keep their own
progress behavior.

The desktop browser gateway coalesces roster events within each existing
phone event stream. Only an observed change can arm a wait. A later
heartbeat cannot postpone its deadline. Keep the pending indication when
another socket event wins, and release it on disconnect. This preserves
presence renewal without changing other subscribers to discovery.

Group recovery schedules repeated remote preparation replies through its
pending member queue. Leave the initial four turns and first continuation
prompt. An entire continuation of preparation replies with no reception
earns a 500 ms wait. If the next four replies still say preparing, use
the ordinary three-second interval for subsequent unchanged batches.
The queued deadline carries this distinction without extra history.
A waiting group keeps its earliest deadline without holding a connection
slot or marking a failed route. A fresh group or route observation releases
that delay immediately. Keep this deadline separate from local retries so
a comparison wake cannot invalidate local state.

Ordinary device address changes wake account channel candidate selection.
An existing post office can hide a cached ordinary route for its device ID.
Track its identity, role and account even though this worker cannot use its
addresses. Keep private route cache changes and due repairs independent.
Keep successful inventory
deadlines and settled groups tied to admitted capabilities and their routes.
After qualifying candidates, a fresh matching observation can preserve
the original deadline. On an early timed wake, this also applies to a
deferred rotation. Preserve its cursor, pending work and lack of completion.
Due work, missing evidence and candidate overflow still run through the
normal maintenance turn. An explicit or event-only driver must advance an
unfinished rotation even before a retry deadline.

A signed holder report wakes live message custody and display observers.
It leaves the account channel membership and local directory publication
inputs unchanged. Both early and due membership checks use the same
document revision. Keep the independently scheduled repair and the
current visibility check for imported groups. A private device or personal
document change wakes its sync and UI readers without reopening settled
group access or inventory. The publication owner still checks group and
public profile changes, unknown changes and its own repair deadline.

For an incomplete local rotation, retain only the ordered IDs and scheduling
input for at most one pass or 30 seconds, whichever comes first. Skip retention
above 4,096 IDs (128 KiB of ID data). A matching input can select the next
physical, non-temporary group only while it remains in the channel book.
Recheck current authority at execution. Imported or temporary selections,
missing groups and changed inputs require a fresh list. Before acknowledging
a reused rotation, reread the list and require identical membership and order
in addition to the usual settlement and input checks. Exercise
`deferred_channel_is_not_acknowledged_by_another_channels_success` with one
deferred and one ready group. Eight stable turns should need at most four
full listings, and a privacy change must force a fresh listing.

Build the maintenance list in channel ID order. The channel book and
current archived checkpoints already supply ordinary IDs. A reference
alone still requires a readable inventory and a current source. For an
archived temporary group, the inventory may change the dissolution flag.
Apply the same expiry and visibility checks as the display list. None of
these IDs grants participation. Check current authority on the selected
group and recheck on every sibling request.

For a peer's binding transitions, resume the pending group or seek past
the last completed group ID. Wrap once, checking current membership until
the first eligible group. Only that same group may resume a device page.
A failed request retries its group from the first device after backoff.
A removed group cannot shift the rotation by changing an array offset.

When a group-control fanout is already waiting for repair, the first changed
member route can advance its existing retry. Further roster changes for the
same outstanding work coalesce for up to 60 seconds. An earlier ordinary
retry still runs. Account fanout retains this credit per pending group and
clears it on a newer journal revision. The retained channel-control worker
coalesces roster changes across its existing sweep. New control metadata,
network changes and explicit availability wakes keep their own admission.
Preserve up to 32 distinct group IDs during the roster cooldown. Combine
them with ready work at the original deadline. A deferred full sweep or
overflow stays broad. Unrelated devices neither consume nor renew credit.

Private sibling availability queues the directed pull before advancing its
watch. The account owner subscribes before its startup snapshot. The separate
local notification remains available for independent pull requests.

Both account fanout workers share one [history budget](../performance-requirements.md).
If a group stopped for history capacity, use the later of its own deadline
and the current shared release for both worker admission and the next timer.
A new journal revision or relevant route change can still schedule direct
work. Every history request retains its own admission check.
The channel control worker applies the same rule before loading group
metadata, even after its per-device hints expire. In both queues a
coincident direct failure retains its own retry when another group uses
the next window. Clear the previous reason before attempting preparation
so a busy session or failed lookup cannot inherit it.
Worker retirement releases queue capacity. Request another local maintenance
turn only for an unread journal suffix, a refused queue admission or a
concurrent cursor rewind. Check for the next key under the journal guard.
Keep one pending flag while the queue is full. An ordinary retry owns its
deadline without triggering inventory, profile or attachment selection.
For a known backlog, reserve one return slot per active worker and
coalesce ordinary refills until 32 slots are available. When all queued
work is cooling or 128 deferrals pass without fresh admission, allow
refill early. At capacity one active slot can then go to an unseen group.
Count that extra slot across both workers, including when the new group
starts running or another source notification arrives. The original
overflow rewind still protects the returning revision. With an unread
suffix, retain the earliest return point and rewind at the end of the
pass so the same deferred group cannot monopolize the extra slot. A gap blocks cursor
advancement but later rows in the same page can refresh pending groups.
New account operations, dirty inputs and repair deadlines remain independent.

Only a matching live request takes the immediate send path. A recovered
confirmation target can be old. After a local refusal, schedule the pending
revision at the rolling window's release without advancing failure backoff.
The account queue and channel control worker each apply the
[background history limits](../performance-requirements.md) when reserving
work. Recompute capacity from the last acknowledged upload at admission.
Do not arm a timer for the rate change or reset charges on a route wake.
A refused history probe ends its stream. Use the later release for the
probe batch and the expected selection on reconnect. A dense resume
starts after the acknowledged rank and can fill the page with later rows
up to the known order count. Use only the unfinished selection for sparse
pages. Count zero rows for confirmation after page completion.
The deadline is shared within the worker, so smaller retries can wait for
the interrupted batch. Recheck admission on retry because the selected
set or available capacity can change. Keep already admitted work running.
After a contiguous acknowledgement on the same stream, a ready export
with every rank outgoing can predict the next control page size. Use
the same rolling limit to refuse it before reading metadata. A successful
preflight consumes no capacity and authorizes no work. Select and admit
the actual page as usual. Skip prediction for different orders, gaps,
priority targets and unavailable evidence. Keep one counter per selection
and clear it on export reset. No speculative page or timer is retained.
Apply the worker's sustained history limit to both the preview and the
actual selection. Count a held page only after every row has advanced
the dense prefix and the upload entry lock has been released. Multiple
groups share the count. A partial page, a reservation or a preview can
never increase it. Reset on acknowledged upload and evaluate inactivity
at admission without scheduling an expiry wake.
After 16 full held pages, remember the next admissible middle page across
groups on that worker. Set this deadline only on actual reservation.
A refusal based solely on this deadline belongs to the attempted group.
Do not move the shared release or extend the deadline on a retry. The
ordinary first page, short tail, sparse and priority paths remain eligible.
When that preview refuses a long quiet continuation, use the existing
account retry or pending control deadline for the extra window. Leave
the shared release available to other groups. Clear the extra delay
when direct work also needs a retry. Fresh input still wakes the group,
and a held page alone consumes no failure backoff step.
A full dense page rejected at a saturated selection window can wait for
additional whole pages releasing within 500 ms of its first eligible time.
Use only the remaining rank bound and existing admission times. Keep the
original release when no additional page fits. No chained delay, future
reservation or new wake is permitted. Apply this only to background
account and group control recovery. An active sibling keeps its own
refusal time. A new live revision retains its immediate admission.
Resume the interrupted recipient after a budget refusal. Keep the end of
the same traversal so a rotation cannot requeue its completed prefix. Bind
the remaining count to the journal sequence, channel source, confirmation
target, ordered device keys and privacy, projection and bridge generations.
Only completed relay rounds advance this boundary. A requested confirmation
requires a positive result. A refusal before dispatch can carry the cursor
without consulting storage. Recheck the scope before using it.

Discard the suffix on failure, mixed direct and relay deferral, applicable
route wakes, broad refresh, overflow, retirement or after five minutes from
the original selection. A failed route still rotates to the next recipient.
A newer journal revision resets both position and delay while retaining the
shared limit. Carry no completed-member mask into a new account attempt.
Direct turns remain independent.

A channel metadata notification identifies one group. Before scheduling,
drain at most one broadcast buffer and deduplicate its IDs. On lag or
overflow, resubscribe before requesting full replay so changes during
preparation remain visible. Collect changed IDs
separately from failed controls, service them after the active cursor retires
and revalidate each group at dispatch. Keep the existing quiet deadline and
any earlier retry for other groups. When the metadata receiver lags, a
page overflows or a shared route changes, admit a broad replay.
When an ordinary device update coincides with metadata, queue its affected
groups under roster cooldown and admit the metadata independently.
A narrow pass cannot acknowledge deferred roster work.

On ordinary retries of an unfinished group, skip only completed legs of
the same replay. Match the whole ordered device list by both public keys.
A completed direct turn without rejections suppresses only that direct peer.
Successful publication suppresses only that recipient’s relay round.
Renew neither hint on retry. Drop both on a fresh group selection, broad
invalidation, changed list, completion or after 60 seconds. Reclaim expired
entries on the next sweep. Retain at most 32 groups of at most 32 devices
each, with two bitsets per group. Overflow falls back to ordinary dispatch
under the same worker allowance.

Keep the rotation order independent of these hints. Start the next broad
or pending sweep after the first unfinished group that attempted relay work,
then wrap once within the captured upper bound. Advance only that group's
numeric recipient offset. Advancing all groups together can repeatedly
skip the same member when an earlier group consumes the entire window.
Keep one offset per pending group until it leaves the pending set. It can
only change the order of the current list. Neither a delivery ACK
nor authority comes from these hints. Explicit confirmation and account
fanout are independent. Exercise `control_retry_targets_`.

Retain a deadline beside the rotation offset when a group reaches its
five-minute limit. A different group's 500 ms continuation may visit the
pending ID, but must skip the group before reading its state or preparing
metadata. Carry the earliest skipped deadline across pages and wraparound.
Keep the ordinary failure or capacity retry independent. A fresh scoped
selection can revisit that group immediately, and shared invalidation can
revisit all groups. Remove the deadline with the pending entry.

For a roster-only change, compare ordinary device routes by both public keys.
Classify the observed change even if a maintenance or availability notification
arrives first. All three subscribers advance the same route snapshot.
Match additions, changes, removals and renewed leases against the current
control recipients, including invitees and retained departure targets.
Skip an unrelated device without spending retry credit. Keep the existing
broad replay for post-office changes, shared policy changes, lost scope,
deferred broad wakes and unavailable or oversized book snapshots. Membership
and permission checks still run at dispatch. Custody observes all peers.

Use the same recipient scope for committed private routes and signed proofs.
The control observer reads each owner's last 32 device changes under one
privacy guard. Preserve every revision for other observers. Only the control
scheduler skips a signed display change on an existing certified device
with both keys, role, nonzero port and certificate unchanged. A missing
suffix, unknown binding, new office, browser change, new sibling binding
or IP, account transition or bulk pruning requires shared repair even
if the roster wakes first. A policy or sibling availability change bypasses
any pending roster cooldown. No scheduling hint survives restart.

A replay can prepare every group without consuming any history credits.
For endpoint-only changes on established offices and signed port changes
on established siblings, admit the first eligible broad wake and coalesce
further changes on the same deadline until the end of the 30-second
history window. Reuse the existing deadline, preserving the later of
the two initial constraints when history is also blocked. Later inputs
cannot slide a pending deadline. An eligibility time alone never arms
a timer. Full invalidation consumes the pending wake. Keep member changes
and metadata independent. Split a coalesced observation before dispatch.
A deferred refresh retains the original deadline while ordinary member
changes use their own group scope and cooldown. Even when a metadata
wake observes the refresh first, its group edit remains eligible immediately.
A missing or oversized scope still requires the full recovery path.

The control snapshot distinguishes office identity, account and online
state from interchangeable endpoints. A signed refresh for a known office
with both keys, role and certificate unchanged can use the same scheduling
path as its cached IP. Its full and selection revisions still advance.
New offices, recovered leases, changed accounts, role transitions and
uncertain input histories bypass the endpoint cooldown. Admission and
all existing history limits still apply.

The profile publisher reads its own profile revision on committed signed-profile
changes, legacy own-avatar changes, eligibility changes and repair. Unrelated
database commits supply no profile wake. A change only to the eligible relay
roster reconciles pending and relay-dependent targets against the last local
revision. It does not invalidate a successful direct exchange. A simultaneous
source, policy or recipient change still takes precedence, including revival
after the recipient's scheduling lease expired. Profile publication and
profile maintenance compare the participant's distinct listening addresses.
An additional report of the same address or a change to which office
introduced a device leaves that set unchanged. The current signed proof
still drives discovery persistence. At dispatch the live roster still
determines relay preference. Keep the full route sources for offices.

A changed listener or relay retry gets a new attempt owner. With unchanged
device, account, policy, presence and revision it may carry the contact
card and avatar event IDs for less than five minutes from their original
preparation. Check at slot
admission. A status can expire independently, and history-only work lacks
the exact pair. Prepare both afresh on route replacement. Retain no payload,
permission, receipt or timer for this optimization. Check the recipient
before using prepared IDs and keep both delivery paths' live checks.
Background profile relay attempts share one history window across contacts. On local exhaustion, use the
existing retry deadline. A direct success can still finish the attempt.
Preserve the owner check and revalidate any quiet proof after the last wait.

A broad local mailbox source hint can
unblock an unresolved parent, so the mailbox owner coalesces it for one second
without extending the first deadline. An arriving relay change and explicit
network or permission invalidation still use their existing immediate paths.
If the source changes during a successful drain, recheck immediately.
An empty, failed or locally deferred pass keeps its three-second retry
deadline for the same relay binding even when a source hint arrives during
the pass. A new endpoint remains independently eligible. Exercise
`post_office_drain_schedule_tests`.

For channel custody, compare ordinary device routes and leases, signed
roster metadata epoch, custody revision and sharing state before requesting
a blocking projection read on a roster wake. An existing post office's live
endpoint cannot serve as a member or sibling. Keep role changes visible via
signed metadata and leave control publication and the independent claim
recheck on their own schedules. Keep one pre-read hint after
success and replace the lease map on every observation. Never skip a due
deadline, a failed observation retry or another subscription. An unchanged
heartbeat cannot postpone repair. Scheduling hints grant no authorization.

For an ordinary member or sibling, compare distinct participant listeners
for custody and direct member deferral. Keep network and privacy
generations on the deferral. A directory introduction can change control
publication while the member's socket set stays the same. Preserve the
separate route observation for controls, the custody owner's private
route and proof revisions, and the independent group recovery queue.

The channel custody journal serves two readers. Live replication follows
every committed change. Account migration starts on open, follows unsigned
changes and watches membership and event history while mappings are missing.
An online observation already published its signed head. Preserve migration
progress and the independent five-minute repair deadline on that write.

Group recovery runs its local reception pass before the peer exchange and
skips a second pass after a clean peer turn with no applied events. A targeted
group wake does not reset the failure backoff of the broad repair sweep.
Between full repairs, retry the admitted members whose exchanges failed. Recheck
membership and routes at admission. A local repair failure retains group-wide
work; a route change or five-minute full repair can select healthy members again.

Keep the early retry on the fallback timer alone when periodic repair is
enabled. Retrying just failed members still runs reception and file repair
for each affected group. Leave completed plaintext discovery, metadata,
join history and sibling checks parked. A group-wide failure can include
local errors. Preserve local invalidation for it, a real local deadline,
new input and the first batch of a full sweep. Decide whether that sweep
is due before starting local work so a deadline crossed during a slow
turn remains eligible on the next wake.

The local recovery owner drains the roster's changed device set independently
of DM delivery. Resolve current identities against accepted group members on
the existing blocking repair lane, releasing the roster before taking the
channel book and releasing the book before queue admission. Coalesce matching
members with protocol continuations. A route hint still requires local repair
and control reconciliation. A fresh group wake in either order retains the
whole group. Recheck current authority and routes before dialing. Leave the
independent sibling invitation and acceptance checks eligible on both
arrival and withdrawal. Removal of a live peer can expose a cached route.
A roster wake alone leaves settled plaintext, metadata and join history
scans parked and preserves any pending local retry deadline.
Network changes, lagged metadata, failed selection or queue overflow retain
broad repair. A newly started full sweep consumes older roster hints.

The local recovery owner consumes at most one broadcast buffer of group
metadata per turn. Admit those targets directly to its pending set, even
if a continuation won the wait. Mark the current turn fresh and leave
later arrivals for the next turn. Only external producers need to wake
the owner for a new target. Keep the permit for external work that arrives
during a remote exchange.

## Desktop identity recovery

The main window starts hidden. Track successful native show and hide operations
independently of focus. While hidden, consume scoped roster renewals without
arming a timer or sending a WebView event. Check again under current session
authority before dispatch since a hide can occur during either wait. Restore
reads the current roster through activation. No queue of missed renewals is
needed. In `roster_watch_skips_hidden_renewals_and_checks_visibility_at_dispatch`,
30 hidden renewals and one interrupted batch emit zero events. A fresh renewal
after each show reaches the renderer. Runtime retirement still ends the watch.

The desktop host batches roster changes for one second. For the scoped
presentation event, an unfocused main window also spaces emissions at least
three seconds apart. The first batch after a quiet period keeps the ordinary
delay. Main-window focus releases the extra wait, never the ordinary batch.
Only pending changes start a wait. Keep this gate off the durable reception,
legacy state and internal discovery paths. Exercise the watch and runtime
replacement with `roster_watch_coalesces_outside_reception_and_rejects_retired_authority`.

For presentation-only roster notifications, a visible unfocused chat reads
the first snapshot immediately and combines later renewals into one trailing
read per three seconds. Use the shared refresh deadline and never postpone it
on further renewals. Recheck the runtime at dispatch. Discard pending hints on
hide, focus or stop. Activation refreshes the current snapshot. Keep durable
reception, delivery and explicit changes independent. In `chat.test.ts`, 30
one-second renewals produce 11 shared observations including the trailing read
and an intervening reception wake still reads its page immediately.

[Chat](../../frontend/src/store/chat.ts) retries a missed running identity observation
once after 500 ms in the existing roster lane. Each read has a ten-second limit.
Only local read pressure or a runtime admission timeout qualifies. The old native
read keeps its permit until it settles. Recheck ownership and observation order
before retrying. A second failure enters normal recovery. Authorization errors
skip the grace period. Track the installed runtime independently of whether it
uses bounded delivery.

Keep the boot repair deadline independent of group activity. After boot failure,
retry once every ten seconds. Foreground and owner reception hints can accelerate
one attempt per ten seconds while idle. Only a fresh identity can restore readiness.
Healthy sessions have no additional periodic work.

## Choose an existing owner

The [participant mailbox watch](../../crates/mesh-talk-core/src/node/serving/mailbox_watch.rs)
owns local repair coalescing and the short delay for repeated remote
notifications. Keep both within its cancellation lifetime. A retryable
watch disconnect may use the existing ordinary receive delay after a full
pass for one replacement. Keep the next receive deadline anchored to the
full pass. Follow the
[receive deadlines](../network-design-reference.md#event-driven-participant-mailbox-receive).

| Work | Existing entry point or reference | When to use it |
| --- | --- | --- |
| Exchange public discussion evidence | [Native queue](../../crates/mesh-talk-core/src/node/forum/discussions/sync.rs) and [work limits](../performance-requirements.md#direct-discussion-work) | Explicit opt-in. Rotate devices, offer pages and carried actors, retry interrupted turns within budget and stop after catch-up. |
| Batch desktop Forum route and catalog changes | [Forum reader](../../frontend/src/features/chat/nearby/nearbyReader.ts) and [shared renderer deadlines](../../frontend/src/lib/recoveryRefresh.ts) | Arm one short deadline on the first pending change. Keep dirty work while hidden. Activation with no pending work costs no reads. |
| Refresh visible data from a scoped event | [useSerialPoll](../../frontend/src/features/chat/useSerialPoll.ts) | A renderer view needs an initial read, event-driven refresh, a foreground catch-up and a visible fallback. The hook serializes actual reads, retains one pending invalidation and stops its timer while hidden. Select a supported invalidation scope and provide the feature's snapshot read. |
| Recheck an external setting on activation | [startRecoveryRefresh](../../frontend/src/lib/recoveryRefresh.ts) | A renderer owner needs a coalesced foreground check. Set the interval to null for activation-only recovery, as used for native notification permission. |
| Enforce a UI read deadline | [readWithDeadline](../../frontend/src/lib/readDeadline.ts) | The WebView needs to stop waiting for a read. Its shared admission limit stays occupied until the real native operation settles. Mutations and native cancellation have separate owners. |
| Retire expiring UI state | [Chat expiry](../../frontend/src/store/chatExpiry.ts) and [contact expiry](../../frontend/src/store/rosterRefresh.ts) | Data already supplies an expiry timestamp. Update the existing feature state so its owner can rearm the nearest deadline. The Host remains authoritative for business expiry. |
| Observe Host work after a runtime is installed | [NodeRuntime host-task registration](../../crates/mesh-talk-core/src/node/runtime.rs) | The task belongs to an authenticated runtime. Register it with the runtime so retirement closes admission and joins owned work. Use graceful registration for adapters that need asynchronous cleanup. |
| Rate-limit a pending Host observation | [Native reception alerts](../../src-tauri/src/reception_host.rs) | An existing watch is reliable. Await the watch and arm one delay only if a pending observation arrives before its next eligible time. |
| Refresh from a native event with a sparse safety check | [Network cost observer](../../src-tauri/src/network_cost/mod.rs) | Native inputs may be missed or unavailable. The Linux and Windows adapter serializes the initial query, change-triggered queries and five-minute repair. macOS uses its native callback path. |
| Project an account nickname into desktop credentials | [Account profile commit watch](../../crates/mesh-talk-core/src/node/account_profile_data/indexed.rs) and [Host runtime projection](../../src-tauri/src/runtime_bootstrap.rs) | The signed own-account profile is authoritative. Reconcile once on installation and wake on committed changes. Failed reads or credential writes retry after 500 ms. A five-minute repair deadline covers missed work. When runtime and session names agree, a matching header ends this repair. Installation, commit wakes, retries and changed names still use the signed card. |
| Reconcile private account access across linked devices | [Account access worker](../../crates/mesh-talk-core/src/node/account_access.rs) and [linked-device store](../../crates/mesh-talk-core/src/node/account_devices.rs) | Subscribe to roster and committed membership changes before the initial scan. Park without a timer when no certified sibling has an observed route. Otherwise sleep until the earliest absolute retry deadline. A privacy generation change leaves one permit for this worker, including during an exchange. Recheck identity, membership, routes and policy on wake. Compare distinct participant listeners for direct retries. Keep the deadline and failure count on preference renewals and changes to introducing offices. Dial with the current peer when due. |
| Resume pending attachment downloads | [Participant receive worker](../../crates/mesh-talk-core/src/node/participant_runtime.rs) | Subscribe before each pass. Observe the download demand generation before work. When it changes and a download remains pending after the pass, advance one repair to 500 ms. Progress alone cannot renew it. This queue-wide wake leaves other files’ source deadlines intact. Keep the latest demand per file for up to 256 distinct files. On eviction, allow a conservative retry for older untracked files. A reply can only cover demand observed before its pass began. A direct route recovery can interrupt backoff for pending work even when the address and visible presence are unchanged. Coalesce recoveries during a pass and reuse the roster’s one-minute per-device cooldown. Empty queues ignore this signal. Recheck consent and eligible sources on the next ordinary turn. For cached media outside short custody, the first unchanged background attempt allows a retry after 500 ms. Further unchanged attempts allow one retry per file and peer per minute on existing wakes. For other signed downloads using ordinary reconciliation, pace a direct source only after a valid empty availability window and a completed compatibility round with no applied records. This includes files over 64 MiB. Check short-lived post-office custody independently even when all direct sources are waiting. Skip the space check when no transfer remains eligible. Keep the 500 ms publication retry. On consecutive confirmed empty rounds for an unchanged file and source, double the 3-second wait up to the existing 300-second idle repair interval. The hint only gates existing wakes. Skips cannot extend it. New demand for this file, progress, revision or source changes and route recovery qualify a fresh attempt. A newly authenticated connection may cover its own recovery notice only on the same selected address and only after the empty round completes. Capture that evidence before the request. Leave other routes and later changes eligible. Explicit pulls bypass these hints. Neither policy adds a timer. |
| Retry explicit group files and invitation assets | [Account local maintenance](../../crates/mesh-talk-core/src/node/account_sync/local_maintenance.rs) | Select up to 128 durable candidates per page. A cooldown skip arms the earliest local deadline independently of optional attachment history. Recheck the journal and both shared worker slots on wake. A worker release requests another scan. Ordinary failures back off from ten seconds to five minutes. A retryable stream closure on the first failure shortens only the first delay to 500 ms and counts toward that backoff. On local socket pressure, retry once after 500 ms per worker key, then every ten seconds until recovery or route replacement. Local pressure never increases the failure count. |
| Watch authorized desktop mailboxes | [Participant mailbox owner](../../crates/mesh-talk-core/src/node/public_mailbox.rs) | Start only for a configured receive grant. One pending bit per office and correspondent drives one page consumer per office. Share four watch permits and four page-read permits. When oversubscribed, rotate groups through the FIFO watch queue after 60–74 seconds. Release the permit before backoff and on cancellation. A single writer shares a 60-second deadline across eligible offices, ranking by passive two-minute health samples without polling. Reconcile on startup, socket readiness, scope change, network restoration or a matching open conversation. Up to four sockets ping after 25 seconds and require a pong within 10 seconds. Retry disconnected groups on a five-second doubling schedule capped at 60 seconds, subtracting up to 999 ms of jitter. Omit denied mailbox challenges. A fully denied group waits for a policy or network change. Read one checkpoint on first use and save at most once per nonempty page. Retire listeners on policy change and stop all work with the participant. |
| Schedule retries for delivery | [Core delivery retry owner](../../crates/mesh-talk-core/src/node/delivery_retry.rs) and [file delivery scheduler](../../crates/mesh-talk-core/src/node/delivery_runtime.rs) | First acceptance admits one send per destination. A clean incomplete direct exchange may return that exact event to ordinary admission for one additional four-turn payload batch. A direct durable Have permits one four-turn receipt-only batch. Neither batch can rearm itself. A partial speculative receipt pull cannot admit another payload. New direct demand takes priority over queued continuations. Pending account text envelopes without confirmed mailbox custody also admit mailbox-only recovery when a permitted office returns or a retry deadline expires. The delivery owner admits up to 16 references per batch, starting at three seconds and doubling to one minute. Exact custody, cancellation or delivery retires that destination’s deadline. A sibling device’s confirmation preserves the remaining recipient devices’ mailbox retries; reopening reconstructs eligible pending work from the outbox. A later verified recipient online transition admits retained messages up to ten days old, in pages of 16 destination references. For account DMs, seek pending logical IDs by recipient account and send time. Prepare at most one missing device envelope per worker turn under the existing delivery journal, preserving the original logical ID. A changed or freshly recovered direct endpoint, recovered authentication and an online desktop DM opening each admit the newest 16 outstanding device references within that window, with separate one-minute cooldowns per live device. Only the latest foreground hint waits for the existing pull lane. Recheck public presence and existing verified or bridged pull authority before reconciling that peer. Opening a DM gives no new authority. Window focus, timer repair and uninterrupted heartbeats do not rearm those messages. A brief cross-network gap preserves [participant continuity](../network-design-reference.md#person-presence-contract). Late signed receipts remain eligible. Keep its destination keys, retry eligibility, worker limits and durable progress with that owner. After an empty successful scan with no admitted file/control work and no verified or bridged pull demand, rely on accepted-work and route signals with a five-minute repair deadline. Errors retain the normal recovery pace. |
| Combine multiple deadlines with changes | [Core profile publication loop](../../crates/mesh-talk-core/src/node/runtime.rs) | A runtime owner already has change subscriptions, pending operations and semantic deadlines. Await the nearest known deadline alongside those signals. |

Compare the inputs used by each attachment worker. The receive worker
observes distinct participant listening addresses, just as the direct
source retry does. Multiple observations of the same socket and changes
to the list of introducing offices alone cannot wake a download or reset
a confirmed empty result. Preserve the participant binding, lease
revival, direct recovery and independent office observations. Group
delivery uses introductions to rank offices and retains full route
observations. With no receive or preparation work, ordinary participant
route changes cannot start a pass. Actual office changes remain relevant
for pending custody withdrawals. Refresh the observed roster even on a
skip, and keep the original deadline and demand subscriptions.

Use one roster snapshot for account maintenance and group control
fanout. Fanout observes all member routes, including the offices that
introduce them. For local account work, compare signed proofs, bindings,
presence, direct route provenance and actual office endpoints. A new
introducer alone does not require a document or operation scan. Compare
distinct participant listeners when deciding whether to cancel a sibling
Wake or reopen a history, document or attachment retry. Preserve lease
recovery between observations and the independent network, publication,
availability and periodic repair signals.

One authenticated endpoint change can notify both the direct repair and
roster subscriptions. When repair wins, acknowledge the roster version
before capturing the routes for that pull. Preserve new observations that
arrive during work. A later observation of the same routes only refreshes
the lease.

The receive worker keeps one monotonic deadline for pending work. A route
change or direct repair runs a pass immediately. If it covers the queue and
eligible sources, keep that deadline and the next backoff interval. Use the
existing ninth-ticket lookahead and the size of the authorized source set
before truncation. A busy gate, failure to finish selection, another page,
unresolved native transfer or independent short-custody fallback can require
an earlier pass. In those cases keep the earlier of the interrupted deadline
and three seconds. Advance that one deadline without shortening the backoff
interval for later turns. Repeated incomplete passes share the same pending
deadline. Local preparation also bounds the wait at three seconds.
Fresh demand retains its 500 ms publication retry. Progress notifications,
network changes, sibling availability and channel policy changes restart
the ordinary schedule. Clearing the queue retires its deadline. Only the
deadline and backoff interval belong to this clock. Durable downloads remain
with the file book. Inspect live authority on every pass.

Reuse the entry point that already owns the business work. Reference examples
show the scheduling pattern to follow when a different lifecycle or authority
requires its own owner.

Drive progress registers a native wake with the serial view reader. A successful
registration switches to sparse repair after a catch-up read. Favorites display
and membership expiry use the shared renderer deadline timer while retaining
their own wall-clock and data authority. The Bridge Directory worker parks its
renewal tick while discovery policy disallows registration; policy and network
changes can still wake it, and eligibility restoration starts a wave immediately.

Linked-account adoption starts its 90-second deadline before acquiring the node
read lock. Preparation, runtime installation and credential application share
that deadline. A missing adoption record permits installation-only completion
for older pairing flows. A read or decoding failure stops the restart. Subscribe
before checking the snapshot so a commit during setup can wake the command.

## Component contracts for new registrations

These contracts define how a shared scheduling component should behave when
features with matching needs adopt it. The table above links to callable
interfaces in the current code. Each runtime keeps its own executor and task
ownership.

| Component contract | Register with | Wake and completion |
| --- | --- | --- |
| Keyed deadline | Owner, work key, next eligible time and operation | Replacing a pending key updates its due time. Cancellation removes pending work. Recheck authority and deadline before an admitted operation acts. Park when the owner has no deadlines. |
| Serial refresh with repair | Owner, scoped wake, snapshot read, publish callback and repair policy | Register before the initial read when changes can race startup. Run one real read at a time and retain one dirty indication. On foreground, subscription lag or a repair deadline, read current state once. |
| Keyed retry | Owner, operation key, retryable outcomes, backoff bounds and the earliest permissible time | Keep the original work pending and retry one admitted attempt. Success removes the retry. Terminal failure, expiry or retirement stops it. Allow a dependency event to accelerate retry only within the owning policy. |
| Active cadence | Owner, start/stop conditions and overdue policy | Tie ticks to the active session or interaction. Skip obsolete ticks after stalls or resume unless the protocol explicitly requires another behavior. |

A registration should declare:

- **Identity and lifetime.** Name the runtime, account, view or operation owner
  and the smallest useful key. Define whether registering the same key replaces
  its work or requests one follow-up. Return a disposal path or register the
  task directly with its lifecycle owner.
- **Time model.** Use monotonic time for delay, throttle and backoff. Derive a
  wait from authoritative wall-clock deadlines for persisted expiry or leases,
  then recompute against that authority after resume or clock adjustment.
- **Execution budget.** Bound the number of pending keys and active operations.
  Define capacity behavior, such as folding invalidations together or deferring
  work to an existing durable queue. Keep database and network work outside
  scheduler locks. Independently verify current authority before committing.
- **Recovery.** Define the source of truth and the event or failure the repair
  covers. Make boot, reconnect, foreground and overdue work explicit. After a
  long sleep, reconcile the current state once and rearm from the remaining
  work, unless the owning contract requires processing each missed deadline.
- **Cancellation.** Distinguish removing a timer from retiring admitted work.
  A caller timeout cannot free capacity that the native operation still owns.
  Cancel or join outstanding work through the runtime owner. Reject stale
  completions after account, runtime or view replacement.

For example, a settings panel that reads sync status should register with the
existing serial refresh hook and select the relevant invalidation. The feature
provides its scoped query and current-owner result handler. Device linking
subscribes to same-owner sync status and retains its five-second visible fallback
for time-derived availability changes. The independent account-login reader
wakes on the owner's account-profile event. It retains its own five-second
visible deadline for peer acknowledgements that do not change the profile.
Neither wake resets the other reader's deadline. The hook owns event
delivery, one in-flight read, foreground refresh, hidden behavior and cleanup.
A delivery retry instead registers with the Core delivery owner so it retains
durable work identity and the existing policy for eligible destinations.

## Refactor and verify a scheduling path

1. Record the current cadence, trigger, work per tick, overlap, stop condition
   and recovery guarantee. Count task wake opportunities separately from OS
   wakeups. Tokio timers and WebView timers run on their existing executors.
2. Convert revision-checking idle timers first. Next, compare duplicate
   foreground repair and deadline paths for matching lifecycle semantics. Trace
   Core account reconciliation before changing it. Its storage and reconnect
   recovery need explicit proof.
3. Test a quiet window and return to idle. Cover a change while work runs,
   replacement of a pending deadline, failure and later recovery, late
   completion after retirement, and the applicable sleep/resume behavior.
   Use simulated time for scheduling contracts and native measurements for
   wakeups, CPU and latency.
4. Move two consumers to a shared component only after their policies match.
   Keep first and second caller tests, and record the owning contract and
   measurements. Reuse timers within an owner before considering coordination
   across independent executors or processes.


The Profile maintenance loop owns the next bounded scan turn. A committed
intermediate page requests the existing continuation delay, including a
stale cleanup page that changes no cursor fields. Preserve concurrent source
notifications and independent lease, contention and repair deadlines. An
exhausted or invalidated page returns to ordinary admission for a fresh
check before any request or source mutation.

A completed stale Profile job can wait on existing source wakes and
the five-minute repair deadline while the full request set is provably
below the byte gate. Check again before sleeping. Losing that proof
keeps the ordinary retry, even when the source revision did not change.
A pending scan or incomplete migration retains its own continuation.

Retained receipt retries reuse the receive queue's existing wakes. Keep
the [bounded waits](../performance-requirements.md#preserve-interactive-send-and-receive-capacity)
with the delivery owner. A new proof, original or outbox transition releases
the relevant wait on the next selection. Expiration needs no separate timer.

Group file discovery retains its existing cursor, wake subscriptions and
repair deadline. Each bounded transcript page advances over all examined
ordinals and loads bodies only for indexed manifest candidates. The scheduler
still verifies the decoded manifest and current authorization before enqueueing.
Read historical dispatch facts only for open consent decisions on the same
bounded page. Discard the scheduling snapshot on suspension or a mismatch
in the offer or pending devices. The transfer rechecks live authority.
A blocked manifest retains the examined prefix for the next retry. Storage
rewrites and changed discovery authority invalidate that prefix. With a ready kind
index, ordinary message, reaction, read-marker and profile appends leave the
scan position intact. Control changes, file-change signals and destructive
revisions still reopen discovery. A cold index uses the full source revision.

Renderer recovery registrations share one monotonic deadline timer and window
lifecycle subscription per WebView. Use `useSerialPoll` for a serial snapshot
read and `startRecoveryRefresh` for an owner that already serializes its work.
Presentation-only registrations park on hide or minimize. Network inventory
readers can select `connectivity` to wake on browser online/offline changes.
Keep a visible repair deadline for SSID or interface changes that preserve
connectivity. The sidebar checks addresses every visible minute. For unchanged
addresses, space Wi-Fi name probes five minutes apart after a successful read
or two misses. Keep the previous name through one miss and retry after a
minute. Address changes retire the old name immediately. Connectivity events
can refresh the name even if the address is reused. Keep this hint in the
mounted sidebar and out of storage and logs.

Retiring a registration cancels its pending wake. In-flight native
reads retain their original admission and authority checks. Use `startTrackedRead`
when a shared key or serial reader needs both the UI result and native settlement.
Window activation batches deadline changes across all participating readers.
Replace a durable recovery deadline only when the visible activation is
delivered. Hiding the window, receiving focus while hidden or retiring a
queued activation must leave other recovery deadlines intact.
The scheduler regression measures one deadline scan and one timer rearm for a
focus transition with 10, 100 and 500 active registrations. Serial readers
coalesce foreground hints in one turn and while serving an activation. A business
invalidation during that read still requests a follow-up. Hidden attachment views
defer file and document checks until presentation resumes. Check visibility
at mounting, invalidation, page boundaries and before media fallback reads.
Only active automatic downloads retain background status demand for their
own IDs. Explicit save checks are independent. Keep one watcher slot through
native settlement, including after a UI deadline, then serve one pending wake.
Focus and visibility share the existing foreground reception catch-up. A real
incoming-message notification still wakes reception independently.
When a live message only changes the displayed history, retain one refresh
for the current account, runtime and conversation until activation. Check
visibility again when a queued read reaches the front. Preserve outstanding
send reconciliation, explicit navigation, inbox, unread and receipt work.
Linked avatar hints can wait for the activation digest check.

Only a visible active channel needs historical copy counts. Hiding or
minimizing the window cancels the rest of its page sequence and disqualifies
any pending response, even if the window returns before the response.
Use the existing presentation activation and serial status reader to catch
up the current channel once. A concurrent private status read keeps its
turn. Delivery reconciliation and reception keep their background deadlines.

The sidebar preview queue checks window visibility whenever a read slot
opens. While hidden or minimized, share one activation subscription across
waiting rows. Withdraw stale demand on row or owner change and unsubscribe
when the queue empties or both slots are occupied. In-flight reads retain
their slots until native settlement. Restoration drains only pending work.

## Mobile conversation replies

The existing foreground lease owner renews signed liveness every seven
seconds. With a negotiated [participant subscription](../network/post-office-federation.md#authorized-foreground-availability),
send one presence exchange for both roles. New announcements wake only
interested viewers. Deadline changes and gap repair use the same turn.
Keep one verifier and coalesce pending work by device up to 64 records.
Page hide, socket replacement or loss of authority invalidates any late
completion. No per-contact timer or persisted online cache is needed.

Phone linking opens the camera only on an explicit scan. Keep one 720 × 720
frame in flight in a local worker and wait at least 180 ms between attempts.
Stop capture on recognition, cancellation, backgrounding, error or timeout.
The contact picker reads once on entry or manual refresh and discards late
results on exit. It owns no presence timer or persistent roster.

On chat open, route change and completed submission, inspect the phone's
bounded outbox (at most 256 entries) for eligible work. Do not infer queue
state from the 32 visible messages. A denial or invalid proof pauses that
submission across reloads until explicit retry. Automatic recovery shares
the existing foreground timer. No idle outbox scans are added. Persist up
to four failed recovery submissions after crossing first sends. A denial
or invalid proof stops them sooner. Ordinary submissions skip unexpired
custody. Manual deposit can explicitly transfer the message to an office.

The PWA editor and history view each coalesce local changes with one
200 ms timeout. Input saves encrypted text and its quoted excerpt. The active editor broadcasts only a committed revision to same-installation windows. A matching revision requires no read. Coalesce overlapping changes into a trailing read, keep unsaved edits, and check again on foreground return. Close the subscription on page hide or conversation replacement. Scrolling or closing search
saves the visible message and its offset. Skip identical projections.
Leaving the chat or hiding the page flushes pending work where possible.
Neither timeout repeats or initiates a network request. The enrollment
fixture verifies persisted drafts and reading positions on reload.

The open PWA conversation owns one reply timer. Start when a verified chat opens,
check up to eight replies per pass, and back off from 5 to 10, 20 and 30 seconds
when unchanged on an HTTP-only route. A connected socket uses its wakeups
and a 60-second repair check. Only the transition from connected to disconnected
expedites the fallback check. Later failed socket retries keep the existing
deadline. With office presence enabled, cap the HTTP-only interval at six
seconds during active renewal. Reuse that pass for an authorized desktop
recovery read at most once every 30 seconds on backup, or on explicit refresh.
On desktop socket recovery reuse the authenticated standby read for return.
Losing notifications alone cannot disqualify a working HTTP route.
When the last ready socket drops, or the browser reports network recovery,
the foreground listener may advance one round of existing reconnect waits
per ten seconds. Leave the first retry, handshakes, heartbeats, unsupported
endpoints and office quota pauses alone. Reuse the existing slot rotation.
Keep failure counts until a valid greeting. Check this with the foreground
path loss test in `services/public-post-office/custody.test.mjs`.
Skip automatic return while any submission or receipt needs the office.
Coalesce nickname changes with directory hints. On foreground return,
refresh a missed projection through the existing reader once the desktop
listener is ready. Defer work while a sheet is open.
A failed read waits 30 seconds. During bounded automatic send recovery the
same timer drives the next attempt. Once attempts are exhausted or an
explicit retry is required, resume normal inbox checks without resubmitting
paused messages. Pause while sending, offline, hidden, in settings or
outside the conversation. Recheck visibility, connectivity, conversation and
route ownership after saving a fallback route and before reading it. No worker
polls in the background. Verify foreground receipt without a refresh in
`scripts/e2e/pwa-enrollment.mjs`.

Reopening the last successful conversation on the same route within five
seconds preserves the next read deadline. A route change, manual refresh,
network recovery or queued send does not wait for that window. Exercise
rapid reopening and encrypted full/conditional reads in the enrollment test.
The details sheet shares a pending check of the latest delivered office ID.
Reuse only a positive result for five seconds on the same binding, chat and
route. Refresh, backgrounding or disconnection invalidates it. A failure or
missing copy can be retried immediately.

The first unpublished sibling revision opens a fixed 500 ms window. Release
the newest revision at its deadline even during continuous changes. Roster
and completion events must not publish a newer revision early. Keep existing
retry and repair budgets. An idle batch owns no deadline. Test this with
`phone_history_burst_has_one_fixed_deadline_and_no_idle_timer`.

Sent-history recovery has no timer. Startup, foreground return and connectivity
recovery seek the first pending encrypted copy per peer. Receipts and trusted
desktop reads can retry the current conversation. Acknowledged IDs retire in
the same transaction as their conversation checkpoint. Pause between batches
when hidden or offline. See [phone history](../decisions.md) and the
[operator bridge](../network/post-office-federation.md#browser-access-and-public-post-office)
for separate storage and notification budgets.

The public account storage alarm owns [public peer forwarding](../network/post-office-federation.md#connect-two-public-offices).
Arm before source custody and include the earliest ticket deadline in
rearming. New tickets and overdue backlog are due immediately. Reuse
confirmed compact support for up to 60 seconds without extending the
deadline or scheduling a refresh. Retries require a new identity check.
Keep the transfer and acknowledgement independent per ticket. Reuse
foreground presence for expiring route hints. Retry temporary failures
after five seconds, doubling to one hour within the source lifetime.
Stop on signed custody, a permanent refusal, loss of permission or removal
of the original. Do not start an independent timer or periodic scan.

The federation loop owns the [live route retry](../network/post-office-federation.md#directed-live-handoff).
On the first transport error, allow one recovery attempt after one
second. Keep the per-neighbour and direction failure record through
that attempt. A repeated error backs off for 30 seconds. The record
expires after 120 seconds of quiet or a definite response. Consult it
only during dispatch and retain address backoff and slot limits.
Keep the original admission order and expiry on a retry so the
ordinary turn can make progress during a burst of negative replies.

For a native account writer, use the mailbox retry deadline for a failed
directed upload. Keep at most one additional expedited turn for that ID.
Permission denial retires that turn and requires authoritative inventory
recovery. A lost hint leaves the ordinary custody cursor available.
An empty writer has no extra deadline.

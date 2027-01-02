# Public forum discussions without an online author

**Implementation boundary.** The native [discussion session](../../crates/mesh-talk-core/src/node/forum/discussions.rs)
supports opt-in publication, discovery, joining from a known post, local
interaction, explicit linked-device pulls and [direct exchange](../../crates/mesh-talk-core/src/node/forum/discussions/direct.rs)
between ordinary participants, including [opt-in forwarding](#p3-indirect-exchange).
The [protocol](../../crates/mesh-talk-protocol/src/forum/discussion.rs)
and [participant store](../../crates/mesh-talk-core/src/node/forum_store/discussion/mod.rs)
own the P0 through P3 rules. The [desktop reader](#p4-desktop-discussions)
exposes opt-in controls and bounded local views. The [standalone prototype](../../tools/forum-prototype/README.md)
remains independent. The [P5 rehearsal](#p5-release-limits) exercises the
participant storage limits and native queue. Physical-network and
release-build qualification remain separate gates.

**Selective relay.** The [post path](../architecture/communication-channels.md#optional-redistribution)
now binds a reader's choice to one signed revision. The
[native R2 path](../architecture/forum-selective-relay.md#native-selective-discussions)
stores a choice for an individual comment or reply. The
[R3 direct exchange](../architecture/forum-selective-relay.md#direct-selective-exchange)
can retrieve a selected reply from a different device than the one serving
the post. [R4](../architecture/forum-selective-relay.md#desktop-relay-controls)
uses selective discussion on development desktops. The P0–P5 vote and
whole-discussion rules below document the earlier implementation and its
compatibility tests. They confer no authority on the new path.

## What a participant can expect

Alice publishes a post and enables public discussion. Bob, Carol and David
obtain a verified copy and its discussion grant. All of Alice's devices go
offline. Bob comments and Carol likes the post. Both save immediately on
their own devices. Bob offers the discussion to eligible peers. They can
exchange their own actions directly when they meet, even if
neither volunteers to distribute other people's actions.

In a separate scenario, Bob and Carol never meet. David opts into carrying
and advertising the discussion. He meets Bob on one LAN, restarts,
then meets Carol on another. Carol receives Bob's comment and replies.
David must meet Bob again, or find another eligible path back, for Bob to
see the reply. A new reader still needs a separately authorized post source.
If David stops carrying, the two isolated readers can keep writing but
their changes may remain local.

The goal is [authenticated eventual convergence](../adr/0005-eventual-convergence-and-session-contract.md).
Given equal verified inputs, replicas compute the same votes and comment
relationships. Getting those inputs requires retained evidence, enough
capacity, compatible policies and a sequence of permitted encounters in
the right order. Local filters can produce different visible lists. No
author acknowledgement, fixed relay, elected leader or quorum is required.

Start with post likes and unlikes, plain text comments, replies and deletion
by the commenter. Defer comment edits, reactions to comments, ranking,
remote moderation, restricted audiences and anonymous voting. Keep the PWA,
post offices, cloud replicas and backup format outside the first release.

## P0 permission and discovery

The stable post key is the author account plus post ID. For a new post the
author may sign one separate public discussion grant binding that key, the
initial signed revision identity, policy version, allowed actions and maximum
network scope. Publish the grant with the original in one commit. Its stable
ID travels with later authorized copies. An ordinary edit keeps the grant.
A valid author withdrawal permanently closes this post key. Conflicting
grants suspend exchange. A new discussion after closure needs a new post ID.

Require a verified live post and matching grant to join. Preserve the verified
binding for participants across reader-cache clears. A recipient may obtain
a later revision and the original grant without downloading old bodies.
Check the certified author and stable key for both. A grant alone never
authorizes serving a post body, preview or image. Keep existing per-revision
permissions, complete-copy checks and carrier choices intact. Legacy posts
remain readable with discussion disabled. No silent migration.

| Local choice | What peers may learn | What the device may send |
| --- | --- | --- |
| Read or privately save | No automatic interest announcement. An explicit fetch reveals interest to its provider. | A scoped request for a discussion offered by that peer |
| Participate publicly | Peers can identify the acting account and signing device. Recipients may redistribute public actions within policy. | The account's own signed actions and required proofs |
| Advertise this discussion | Even an unmatched offer reveals the association to an eligible recipient. | A bounded offer of the discussion ID |
| Carry interactions | The device can provide retained third-party records. | Verified, permitted evidence for other accounts |

Keep advertising, carrying interactions and carrying the original post
separate and off by default. A participant can answer a matched offer
without advertising a list. If neither side advertises, automatic matching
cannot occur. Never publish read history, favorites or arbitrary ID probes.
Do not add discussion IDs to device discovery. Joining a public discussion
does not prove the user read it. One account contributes at most one vote,
and one person may have several accounts.

An offline participant may write for a previously joined discussion.
Distinguish consent to publish from permission to transmit now. With
sharing off, keep the action local and show that publication is paused.
Recheck current permission on resumption. Never turn on sharing as a side
effect of liking a post. Explain when enabling advertising helps a first
participant find other readers. Allow a willing carrier with no actions
yet to advertise a joined discussion and receive its first contribution.

Check the grant, current local scope, authenticated endpoint, route, contact
policy, feature lease and the applicable choice on **each disclosure**.
This includes requests, summaries, replies and both directions of an outbound
connection. Apply actor and post-author restrictions as well as peer policy.
A LAN limit constrains each transfer. It cannot confine a portable copy to
the LAN where it originated. Explain onward sharing before publication.

Disabling participation stops sending the user's actions on that device.
Disabling carrying stops third-party supply. Stop advertising when disabled
or when no eligible offer remains. Invalidate in-flight work on policy change,
lock, logout or account switch, even across immediate reactivation. Preserve
committed actions. A user who wants to retract an action must issue a signed
unlike or deletion. Previously shared copies can survive elsewhere.

## P1 records and merge rules

Use a versioned, canonical signed envelope for each action. Bind the post
key, grant ID, actor account, certified signing device, fresh operation
identity, kind, exact references and payload or payload digest. Derive the
record identity from immutable signed content. Forward the original bytes.
The authenticated sender can differ from the signer. Reject bad bindings,
cross-post references, unsupported versions and malformed or oversized
inputs before publication. Duplicate delivery has no additional effect.

### Likes

Partition by grant and reacting account. Sign the desired boolean state
and the sorted unique IDs of all current actions the user reviewed that
have no accepted successor. These are the heads. An initial action may
have no parents. Every referenced parent must belong to this same partition.
Hold missing dependencies in a bounded queue and request them. A missing
parent never turns a child into a root.

Count the account once when the verified heads are nonempty and all say
like. An unlike wins against a concurrent like. After observing both, the
user can explicitly like again with both as parents. For example, a phone
cancels L1 with U1 while an offline laptop writes L2 from L1. The heads
U1 and L2 give zero. L3 from both gives one. Replaying U1 changes nothing.
A newly discovered concurrent U2 can change the result again.

If a signed, correctly scoped action names unavailable parents, mark that
vote unresolved and exclude it from the confirmed local tally until repaired.
Reject provably invalid edges and recompute the affected vote. An unverified
claim about another account cannot suppress its vote. Never infer an unlike
from a missing page. Peer totals and local arrival times cannot settle a vote.

### Comments and replies

Give each comment a signed immutable header binding a fresh ID, author,
discussion, optional parent comment ID and text digest. Validate the body
before display. A reply can stand on its own with a missing-parent
placeholder. Verify the parent belongs to the same discussion before
linking. Reject self-links and cycles. Use a stable sibling order with
the record ID as the final tie-breaker. Bound traversal and page the list.

Only the commenting account can sign deletion. Carry its proof with the
signed target header so a peer can validate ownership without receiving
deleted text. Hold unverifiable deletions pending without suppressing another
account's valid comment. A verified deletion is terminal. Remove the body
from serving and display, keep the proof and retain independently authored
replies under a deleted-parent placeholder. Do not embed the deleted body
in generated reply previews.

### Closing a discussion

Process a verified original withdrawal before ordinary actions. Persist
the closure even without a body, stop writes and serving, hide discussion
content and reject old grants or late pages. An eligible carrier may still
answer a peer's matching offer with the closure proof. Never require the
author to return to relay it. An isolated replica learns of closure only
after receiving evidence. Preserve private saves and personal records under
their separate retention rules. Local blocking changes the reader's view
without creating a global deletion.

## Local storage and recovery

The native forum store in the encrypted participant profile owns admitted
records, dependencies, control proofs, local choices and pending publication.
Keep the author's revision history and export cursors separate. Treat lists,
counts and indexes as rebuildable views. A fresh WebView reads a bounded
native snapshot. Clearing a reading cache cannot erase authored actions,
active replica evidence or the user's decisions.

Index immutable records by discussion and record ID, edges by missing or
present parent ID, and vote heads by discussion and actor. Separate comment
headers, bodies and deletion proofs. Keep an ordered local change index for
export and per-source progress for import. These local positions may be
rebuilt without changing a signature or a vote.

1. Capture a stable intent ID and the exact reviewed state. Recheck session,
   permission, closure, heads or target and available budget at commit.
   If the reviewed state changed, refresh before issuing an overriding action.
2. Commit the signed operation, projection update, intent result and durable
   publication work atomically. Only then report **saved locally**. Retry
   an ambiguous request by intent ID and reject reuse with different input.
   Resend the original bytes after a lost receipt.
3. The receiving store verifies, deduplicates and commits admitted data and
   corresponding progress together. Never wait on a peer inside a database
   transaction. **Stored by a peer** requires an explicit
   receipt for those records after commit. Pending evidence and hints do not
   qualify. A receipt says nothing about permanent retention or readership.

### P1 writer lifecycle and rollback

Keep the [profile lease](../../crates/mesh-talk-core/src/storage/profile.rs)
for exclusive local ownership. A copied directory has a separate lock.
Use fresh operation identities and explicit parent edges across restarts.
A restored branch with more writes can still be concurrent with a cancellation.
Wall clocks, database ordinals and device counters cannot establish ancestry.

Extend [linked-device history](../architecture/multi-device-sync-design.md)
only for eligible account-owned actions and required evidence. Use the same
merge rules on every ingress. Recheck certified sibling and history policy
before export and commit. Never use a sibling to bypass paused publication.
Do not inherit advertising, carrying, delivery receipts or private reading
lists. [Official recovery](../features/backup-recovery.md#restore-after-losing-a-device)
creates a new device and can leave the old one active. Missing local history
means unknown coverage. A fully rolled-back profile may show stale state
until it meets a replica with newer evidence.

## P2 exchange between ordinary devices

The native [V2 exchange](../../crates/mesh-talk-protocol/src/forum/discussion/exchange.rs)
uses the account bound to the authenticated device as the only eligible
interaction author in its direction. A certified sibling has a separate
history path. Enable local forum sharing and explicitly choose participation
or carrying on both peers. At least one party must advertise the discussion.
A carrier can receive records with participation off. The only third-party
control a carrier can return here is the post author's signed withdrawal for
an exact match. A conflicted grant cannot participate.

Each direction uses the same complete selection of account-owned records
for the life of this protocol version. The local journal is append-only
with no truncation. The grant, peer account, device and recomputed ordered
prefix identify the resumable history. A policy that changes this selection
or a replacement index with different ordering needs distinct progress.
Authorization is rechecked separately even for an unchanged prefix.

Use the [direct service owners](../architecture/module-boundaries.md) and a
separately negotiated discussion capability. Keep V1 and V2 post frames
unchanged. Unsupported peers retain normal post reads. An authorized
post source can supply the grant with an upgraded read. Keep grant
distribution independent of interest announcements.

1. On an eligible encounter, exchange only consented offers. Match locally.
   Check for closure or conflicting grants first. Prioritize deletions,
   cancellations and their missing dependencies before bulk history.
2. Treat the two directions as independent exports. A device with carrying
   off offers only its own eligible records. Build summaries from the
   authorized export selection. A private reader never sends a digest of
   its entire cache. A reply may request missing records without exposing
   unrelated holdings.
3. Resume a bounded delta page only for the same source, discussion, policy
   selection, index generation and verified prefix at the cursor. Recheck
   the export summary on reconnect even when cursor numbers agree. A restored
   index can reuse both a generation and a position for different contents.
4. On mismatch, expiry or lost progress, compare a pinned, ordered inventory
   of eligible IDs in bounded pages. Fetch missing headers and bodies by
   exact ID, including negative evidence. A first implementation can page
   IDs directly. Add range summaries only if measurements justify them.
   A reader tracks coverage of that source's snapshot. Bind the cursor to
   the receiver's retained coverage as well. Eviction invalidates a claim
   that the receiver still has the removed data, even if the source is unchanged.
5. Commit a page or preserve explicit gaps for repair. Resume fairly across
   peers and discussions. On interruption reuse only durable progress.
   An invalidated snapshot restarts selection. Keep local offline actions.
   A partial page, exhausted quota or missing dependency cannot finish a
   snapshot. Treat new-data hints as a reason to check, never as delivery.

The [native queue](../../crates/mesh-talk-core/src/node/forum/discussions/sync.rs)
coalesces local commits, eligible route or policy changes, activation and
resumption of interrupted work. The sender opens a two-way exchange directly.
No discussion IDs appear in presence or generic catalog hints. A host can
also request an explicit refresh.
Subscribe before reading the initial view. Closing a page retires its reads.
Only explicitly enabled native participation or carrying can continue with
the UI closed while the profile remains unlocked. Use the existing runtime
and retry owners. Never introduce one timer, task or broadcast per post.

## P3 indirect exchange

A device can forward retained public interactions only after negotiating
`MTFD` V3 and matching a grant. V2 keeps its original behavior. Each
direction first exchanges the sender's own records under participation
consent. Carrying then permits one additional actor stream. A carrier
with participation off can receive and forward other people's actions
without publishing its own. A new reader still obtains a verified post
and grant through the separately authorized revision provider.

The [carrier](../../crates/mesh-talk-core/src/node/forum/discussions/direct/carrier.rs)
excludes both endpoints' accounts and applies personal restrictions before
sending any third-party actor ID or prefix. The receiver may select one
eligible actor by index. A blocked actor can be skipped independently.
Bind the returned inventory to the offered tip. Recheck the actor and
discussion at disclosure and commit. Both the record and any accompanying
deletion evidence must belong to the selected actor. The carrier cannot
sign on the actor's behalf or report a vote total.

Keep each [actor stream](../../crates/mesh-talk-core/src/node/forum_store/discussion/streams.rs)
in admission order so verified parents precede their children. The original
journal key remains exclusive to local publication and linked-device history.
For an older profile with an unindexed actor, build at most one missing
stream per match and direction on the profile worker. Order the retained
graph by its verified edges. A cancellation may have arrived before its
parents. No startup graph replay is required.

Scope receiver progress by local account, grant, original actor and
authenticated supplying account and device. Reaching one carrier's tip
says nothing about another copy. A new supplier can reuse locally retained
records after checking the exact IDs. A closure can still travel in reply
to a matching offer after the author disappears. V3 confirms a closure
only after committing it. With no eligible encounter or matching offer
there is no delivery guarantee.

## P4 desktop discussions

The [post editor and reader](../../frontend/src/features/chat/nearby/NearbyContents.tsx)
offer a new post an optional signed grant for plain-text comments and replies.
It starts unchecked and defaults to LAN transfers when selected. The grant
does not enable sharing, participation or redistribution of the post.
The scope is fixed at publication. An edit cannot open an old post.

Opening a post reads the local profile. For an unjoined remote post, show
the disclosure before requesting its grant from the known source. An
unavailable source leaves the post readable and the request retryable.
The [panel](../../frontend/src/features/chat/nearby/DiscussionPanel.tsx)
exposes independent device choices for public participation, advertising,
private retention and relaying individual comments. Offer the exact post
as an unchecked additional choice only after showing its revision, byte
cost and grant disclosure. Require an atomic commit and separate Stop
controls. A manual fetch asks only one chosen device for one turn.
Sync requests enqueue reconciliation subject to existing
eligibility and work limits. A request cannot confirm peer delivery.

The [desktop command](../../src-tauri/src/chat_commands/nearby/discussion.rs)
binds the runtime owner, unlocked forum view and verified author key plus
post ID. Reject vote requests and never present an endorsement count.
Bind each retention change to the reviewed generation and prior choice.
Reuse the intent on an
exact retry after a lost response. Keep the unsent comment in the open
reader until commit. Switching posts discards that transient input.
Only the signing account may delete its comment. Confirm this separately
from withdrawing a post.

Read up to 32 comments ordered by record ID, with one lookahead. A cursor
advances across the scanned window even if all its actors are hidden.
Resolve at most one same-grant parent per reply and show at most 120
characters of its verified text. A missing or locally hidden parent leaves
a neutral placeholder. A verified deletion replaces both body and preview
while retaining independent replies. If a reply target disappears, require
explicit cancellation before posting the draft as a top-level comment.

Rebuild the current page after a committed change. Clear prior contents
on a local privacy change and ignore results superseded in flight. On
withdrawal or conflict hide all interaction content and controls. Keep
local Stop available from management after closure, blocking and cache
clearing. A private save never enables an offer.
The [reader tests](../../frontend/src/features/chat/nearby/DiscussionPanel.test.ts)
exercise these transitions. The [loopback test](../../crates/mesh-talk-core/src/node/forum/tests/discussions/exchange.rs)
rejoins the author last, then races a read against withdrawal.

## Capacity and what the reader sees

Keep signed evidence while accepting older records it can suppress.
Expire delta logs and per-peer cursors independently. Evict disposable
views first. Private browsing data is never an export source. Dropping a
temporary view also drops any claim of coverage. Retain known withdrawal
and deletion evidence across ordinary cache cleanup. Do not silently evict
an active discussion to make space for a popular one.

The native store uses logical admission charges. Each live positive vote
head or comment reserves 1,536 bytes for a reversal. A new discussion reserves
1,024 bytes for closure. Per-discussion and per-actor limits start at 32 MiB
and 4 MiB respectively. The dependency queue holds at most 64 pending records
per account. Each supplying account has an 8 MiB admission limit across
devices, discussions and actors. Charge newly retained bytes once to the
supplier, including on direct exchanges. Replays incur no additional charge.
The independent 8 MiB cross-discussion limit on each remote actor includes
its reversal reserves. Up to 1,024 direct and carried checkpoints combined
are kept per local account. Losing one restarts the ID scan. Deleting a retained action
invalidates that discussion's direct checkpoints in the same database. The UI can decline a new action without losing committed data.
These **trial budgets** require measurements against the [performance budgets](../performance-requirements.md#apply-to-every-feature).

| Boundary | Starting point | Behavior at the boundary |
| --- | --- | --- |
| Offers and transport | 32 offers per page, 32 KiB per encoded frame, 256 KiB total per bidirectional turn | Page or yield, preserving a fair continuation |
| Work | Four ordered IDs and up to three early control or dependency IDs per stream, at most one own and one carried stream per direction per match, 64 parents per vote, 4 KiB UTF-8 per comment | Bound scanned rows, signatures, pending bytes, retries and elapsed time as well. Reject oversize records before allocation. |
| Durable discussion data | 64 MiB per local account, with a minimum 8 MiB reserve for control evidence | Increase the reserve as obligations grow. Charge indexes and pending work. Cap each discussion, actor and sending peer separately. Keep physical journal headroom outside the logical budget. |
| Delta cache | Up to 10,000 changes or 30 days, whichever comes first | Discard only rebuildable progress. A stale peer can still request retained evidence. |

Before admitting a live object, charge for its data and the bounded cost of
an unlike, deletion or closure, including proof and index changes. For
100,000 accounts the entire 64 MiB allows about 671 bytes per account.
If each needs even a 64-byte signature and one 32-byte parent ID to cancel,
those fields alone consume about 9.16 MiB before indexes. A fixed
8 MiB cannot guarantee that load. Measure actual encoded and stored costs.

Stop new ordinary admissions before consuming the reserve. A reserve for
one reversal cannot cover unlimited concurrent branches. If required evidence
cannot fit, suspend the affected result and export, preserve the previous
durable state and withhold success and cursor advancement. Report the limit.
Retry from the last durable point after capacity returns. If a reviewed vote
has more heads than one action can reference, pause the write and report
the conflict. Do not discard a branch to make a vote fit.

Show **likes known to this device** and distinguish loading, gaps, paused
sharing, capacity limits and closed discussions. A partial count can rise
or fall when a missing like or unlike arrives. An empty new profile must
not claim zero global reactions. Never present a peer's tally as verified.
A valid old statement cannot reveal a withheld later cancellation.

Start by reading the indexed local summary and a bounded comment page.
When opening a large discussion, request the user's own vote, known
deletions and visible comment dependencies before bulk catch-up. Rotate
remaining work among discussions, then peers, so one popular post cannot
starve another. Do not replay the entire graph on startup, per click or
per incoming record. Update only affected heads and projections. An
unchanged exchange must settle with no new business writes or idle polling.

## P5 release limits

Run `./scripts/forum-discussion-rehearsal.sh scale` on a development host.
Pass Cargo build options after the mode, for example `--release` for an
optimized comparison. Record the build, platform, concurrent workloads,
sample counts and per-phase output. Keep the raw output outside the repository.
This opt-in run includes three independent boundaries.

1. The [encrypted profile workload](../../crates/mesh-talk-core/src/node/forum_store/discussion/tests/exchange/limits/scale.rs)
   issues one signed positive vote per distinct actor and device. Use the
   same 100,000 actors for one post and for 64 posts in round-robin order,
   with a fresh participant profile per layout. Each actor supplies its own
   page. Exercise the inbound page transaction under the normal quotas.
   Count refusals separately from admissions. An unexpected error fails the
   run. Check the projection before and after reopening and the bound on
   progress entries. Sample main and WAL file lengths after each attempt.
   Record the maximum simultaneous sum separately from individual peaks.
   Time durable account enqueue and end-to-end receipt separately before
   and during load. Run both peers' inbound and delivery workers over
   loopback, refreshing the synthetic routes before each send. Enqueue once,
   include any delivery retry in elapsed time and verify the exact received
   body. Count samples over 20 seconds. Fail at the control deadline.
   Progress notifications can coalesce, so report actual sample counts.
2. After reopening, time the first local projection and scan all admitted
   actor tips as an unchanged carrier without checkpoints. Require zero
   write commits. Then reconcile a single missing cancellation against the
   first actor, including fallback to an ID page after cursor eviction.
   Verify one requested record and the exact decrement. This exercises
   the full admission path and local comparison cost. It does not model
   100,000 simultaneous network connections.
3. The [native queue test](../../crates/mesh-talk-core/src/node/forum/tests/discussions/exchange/carrier/load.rs)
   uses authenticated loopback peers. Place 21 comments on the first grant
   and one vote on the next. Require the vote on the second turn, before
   finishing the first stream. Report catch-up, unchanged and one-missing
   turns, bytes and elapsed time. After draining, keep the worker and peer
   live past the maximum retry delay and require no more turns or receiver
   commits. This is a bounded observation of return to idle.

The [storage failure regression](../../crates/mesh-talk-core/src/node/forum_store/discussion/tests/exchange/limits.rs)
limits page growth on a temporary encrypted database. On macOS run
`./scripts/forum-discussion-rehearsal.sh disk-full` separately to fill an
isolated 48 MiB image until a file write returns ENOSPC. The test requires
the SQLite full error, no commit notification, and an unchanged count and
missing checkpoint after reopening. Free space, retry the same page and
check that replay cannot count it twice. Never run this experiment against
a user profile or shared volume.

Keep [mixed-load qualification](../performance-requirements.md#local-storage-under-mixed-load)
separate. Reopening a profile does not flush operating system caches.
File length samples exclude filesystem allocation overhead, write peaks
between observations and unrelated profile files. Large-scale network
catch-up, UI responsiveness and sustained behavior across physical hosts
require their own measurements. A quota refusal cannot count toward
100,000 retained votes.

## What can be discarded

| Candidate | Decision and reason |
| --- | --- |
| Full signed graph | Reference for the first release. Retain the evidence needed to bootstrap a fresh peer. This costs space proportional to admitted history. |
| Lossless local packing | Permitted only if exact signed bytes can be reconstructed. Prefer writing bounded segments and checking recovery over a whole-database rewrite. |
| IDs and live heads alone | Useful as a local view. A fresh peer cannot verify missing ancestors from IDs alone. |
| Version vectors | Defer. Reusing a writer after rollback can falsely dominate a cancellation. Fresh writers per active reopen accumulate coordinates. |
| Signed cancellation resolutions | Experimental alternative semantics. They can reproduce votes on complete honest inputs while retaining evidence per resolved cancellation. They cannot reconstruct the original graph. |
| Expiring votes or explicit resets | Defer. Time expiry loses long-offline votes. A reset can override unseen cancellations on another device. Never trigger either as garbage collection. |

## Selective relay prototype

The [isolated Rust experiment](../../tools/forum-prototype/README.md#selective-relay)
evaluates a different distribution policy for posts, comments and replies.
It leaves production V2 and V3 behavior unchanged. Each device chooses
specific signed objects to save and serve. Stopping relay keeps a private
copy. A new post revision needs fresh consent. Reading, saving, receiving a
reply or holding a discussion grant never selects other people's content.
No public reaction or per-user relay history is created.

Match the discussion grant before listing comments. A reader can obtain
the post and grant from one device and a reply from another while both
authors are offline. Reconcile the current authorized IDs, including
terminal evidence, independently of author sequence numbers. Recheck
authority at release and admission. Expire local observations of direct
sources independently of the saved objects.

Commit proofs replacing retained comments before spending capacity on
unseen targets or live content. Never mark a failed or partial exchange
complete. Keep proofs available to eligible peers even with an empty live
catalog. A missing offer alone cannot revoke a copy.

The [scale experiment](../../tools/forum-prototype/README.md#selective-relay-at-scale)
tests large selected sets and many independent sources of one comment.
Measure the cost of the inventory itself, including the first visit after a
reader restart. Check that the request and its reply fit before advancing
the turn. Use the [sizing reference](../performance-requirements.md#selective-relay-sizing)
when comparing small catalogs and partitioned inventories.

The [adaptive prototype](../../tools/forum-prototype/README.md#restart-and-adaptive-partitions)
tests restart, private cache changes and overfull ranges. Its saved comparison
is valid only for its bound endpoints, topic, grant, format and retained
evidence. It grants no publication rights. Failures must leave enough
information to retry. Verify both a split and a later merge, including
control proofs and independent copies held by other readers.

The [fourth experiment](../../tools/forum-prototype/README.md#multiple-suppliers-and-small-catalogs)
separates evidence of locally retained content from the current supplier's
authority. Reuse only complete matching sets or verified prefixes bound to
the reader, grant, topic and format. Recheck short lists against local rows.
Require fresh direct evidence for any availability observation. Exercise
source rotation beyond the cache limit, duplicate and overlapping catalogs,
both sides of each size transition and repair after local eviction. Keep
the [measured limits](../performance-requirements.md#multiple-relay-sources)
specific to the experiment.

The [dynamic experiment](../../tools/forum-prototype/README.md#propagation-across-changing-contacts)
starts with both authors offline and one selected copy of each object.
Count an arrival only after the destination confirms the committed body.
A fresh device must obtain the post and grant before accepting a comment.
Any later relay needs a separate local choice for that object. A failed
contact can leave a committed post and a missing comment. Retry against
retained rows and never count a proof as an available body. Compare
the same contact schedules with different consent, departure and
interruption conditions. Keep [propagation measurements](../performance-requirements.md#relay-propagation-under-churn)
separate from network-wide availability claims.

The [survival experiment](../../tools/forum-prototype/README.md#replica-survival-and-loss)
tracks the last eligible post and comment separately from cached or
privately retained bodies. Test a fresh reader after the initial carrier
leaves, after stopping relay and after losing devices. A repeated
download cannot restore cancelled relay consent. A saved private body
can return to the catalog through a new explicit choice. Confirm removal
of the final body independently of grants, proofs and historical receipts.
Compare [selection under storage pressure](../performance-requirements.md#relay-survival-and-storage-pressure)
at equal pin limits. Do not evict existing pins or infer consent from
the number of observed suppliers.

## Implementation boundaries and acceptance

Keep versioned records and frame validation in the protocol crate. Core owns
the grant, direct exchange, merge, encrypted store and linked-device policy.
Use existing [shared mechanisms](../architecture/sdk-business-boundary.md#choosing-an-owner-for-new-or-changed-mechanisms)
where applicable. Desktop commands bind the session and expose scoped views.
The UI reports committed outcomes. The [store tests](../../crates/mesh-talk-core/src/node/forum_store/discussion/tests.rs)
exercise transaction rollback, stale writers, out-of-order repair and reserve
exhaustion. The [discovery loopback](../../crates/mesh-talk-core/src/node/forum/tests/discussions.rs)
and [account loopback](../../crates/mesh-talk-core/src/node/account_sync/forum.rs)
exercise separate permissions. The [ordinary reader loopbacks](../../crates/mesh-talk-core/src/node/forum/tests/discussions/exchange.rs)
stop the author before writing, interrupt a negotiated page and reopen a
profile. The [admission tests](../../crates/mesh-talk-core/src/node/forum_store/discussion/tests/exchange.rs)
exercise missing parents, actor substitution, capacity failure and late pages.
The [carrier loopback](../../crates/mesh-talk-core/src/node/forum/tests/discussions/exchange/carrier.rs)
uses disjoint one-peer rosters and reopens the encrypted carrier profile
between encounters. It holds back an author-signed withdrawal and later
introduces that proof at just one reader.

| Gate | Required evidence before moving on |
| --- | --- |
| P0 authority | Reject forged grants, conflicting scopes, wrong accounts and cross-post replay. Prove private saves produce no offers. Disable sharing mid-frame and re-enable it. Old work stays cancelled. Legacy post reading still works. |
| P1 local state | Exercise concurrent unlike, reviewed re-like, missing parents, two certified devices, cloned profiles, lost receipts and failed transactions in the encrypted store. Clear WebView and reader data and reopen. |
| P2 direct exchange | Stop every author device before any interaction. Exchange likes in both directions with third-party carrying off. Interrupt a page, restart, replay and recover despite equal cursors with different history. |
| P3 indirect exchange | Keep the author offline. Two readers never connect. Restart a carrier between visits on isolated LANs. Deny a route, disable carrying and then permit both. Verify the return trip, new-reader bootstrap and closure propagation. |
| P4 comments and UI | Exercise reverse delivery of parent, reply and deletion, independent replies after deletion, local blocking and a withdrawal racing a fetch. Rejoin the author last as an ordinary replica. |
| P5 release limits | Compare 100,000 distinct accounts on one post with the same work spread over many posts. Simultaneously send chat messages. Measure cold open, one missing record, unchanged peers, full catch-up, disk and WAL peaks, actual disk failure and return to idle. Verify progress for a quiet discussion under load. |

Use loopback tests for protocol behavior and separate [physical and native
evidence](../development/platform-validation.md) for network and desktop
claims. A successful local model does not establish readiness to release.

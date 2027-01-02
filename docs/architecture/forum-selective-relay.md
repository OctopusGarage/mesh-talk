# Selective relay for public forum posts and comments

**Native architecture.** [Exact post selection](communication-channels.md#optional-redistribution)
and [native selective discussions](#native-selective-discussions) now feed
[direct selective exchange](#direct-selective-exchange) in core (R1–R3).
[Desktop controls](#desktop-relay-controls) use this path in development
and test builds (R4). [Capacity and fairness](../performance-requirements.md#selective-relay-capacity-and-fairness)
have a native rehearsal (R5). Release qualification remains pending.
A reader can keep one verified object on
this device and volunteer to supply it during eligible encounters. Publishing
an original is already a source. For other people's content, only an explicit
selection makes this device a source. No signed endorsement, account tally,
global replica directory or permanent delivery service is required.

The [discussion requirements](../requirements/forum-discussion-requirements.md)
describe the existing development implementation. The [six experiments](../requirements/forum-discussion-requirements.md#selective-relay-prototype)
run separately. This design changes the reader's post forwarding choice and
replaces the proposed public vote and whole-discussion exchange for new
discussions. The release gates below still apply.

## Native selective discussions

The [session API](../../crates/mesh-talk-core/src/node/forum/discussions/selective.rs)
creates revision one and its `MTFG` V2 grant in one participant transaction.
The signature binds the post key, creation time, original revision, audience,
signer and exact comment, reply and deletion permissions. The existing signed
record format binds each action to that grant. A vote fails validation even
with a valid signature. Join checks the local live post. An edit preserves the
grant, conflicting policies suspend it and signed withdrawal closes it.

The [participant store](../../crates/mesh-talk-core/src/node/forum_store/discussion/selective/mod.rs)
uses separate tables and reserves post keys across grant versions. Old votes,
offers, carry flags, favorites and history create no selective permission.
The desktop retains a local reader for the previous development format.
The local export
preview reads up to 32 targets from the participating account and this
device's explicit relay pins. A private save contributes no offer.

The V4 wire service is an explicit [linked history pull](communication-channels.md#native-discussion-sessions).
Both devices need the grant. A journal entry for a removed comment resolves
to the signed header and matching deletion without the text. Validate the page
before committing removals of known bodies separately. A later quota failure
cannot undo them or acknowledge the failed page. Replaying the page is safe.
On failed replacement, pause session exports and try to persist a hold on the
live target. The hold blocks exports after reopen until verified replacement.
If even that write fails, only the session pause is guaranteed.

A recovery owner that detects restore must call `retire_selective_exports`
before allowing publication. This stops the session, clears this device's
consent and relay flags, preserves private saves and discards progress hints.
After reopening, reconcile history and review choices again. There is no
automatic detection of an offline rollback in this layer.

## Direct selective exchange

Use the [selective probes and frames](../../crates/mesh-talk-protocol/src/forum/discussion/selective/relay.rs)
on an authenticated direct connection between participant accounts.
Join and automatic exchange use V5. Manual pulls probe V6. Only an EOF
while awaiting that probe reply permits a single V5 retry on a fresh
authenticated connection within the original deadline. Reject a wrong
reply or a failure after negotiation. V4 stays exclusive to linked devices.
There is no post-office fallback or conversion of legacy consent.

- On explicit join, [`join_selective_from`](../../crates/mesh-talk-core/src/node/forum/discussions/relay.rs)
  requests a grant from a known original or carrier. The request pins the
  revision, body digest and hash of the full signed summary. The supplier
  checks its current serving rights and the receiver rechecks the local
  revision in the grant transaction. This works independently of advertising.
- For a receive-only visit, `pull_selective` matches one joined grant against
  the supplier's advertised page. Continue with `next.inbound` when present.
  Retry from offset zero on `pending` after a match. The reader sends no
  offers, bodies or private grant IDs. Its choice of index and requests
  are visible to the supplier. Nearby sharing may stay off on the reader.
- With sharing enabled, `exchange_selective` can exchange in both directions.
  Participation or a current relay selection permits matching. Advertising
  is a separate choice. Advertising alone cannot start a transfer.
  `refresh_selective` wakes the same participant queue for eligible peers.
  A cached or privately saved item never becomes an advertised target.
- Check signed closure before pages. Compare removal targets first for
  local bodies and then for other missing proofs. Skip the second pass
  only if the entire first pass offered zero removal IDs. An empty last
  page or an empty request alone cannot justify skipping it. Compare live
  targets last. A request indexes one offered page on this connection.
  Recheck selection, route, session and policy before releasing evidence.
  Confirm only the delivered prefix after every object in it validates
  and commits.
  An interrupted page may leave verified rows but no page confirmation.
- A supplier keeps [scan positions](../../crates/mesh-talk-core/src/node/forum_catalog.rs)
  only in memory. A completed grant can skip repeated comparisons while
  other grants finish in this queue run. A new run, permission change or
  restart requires fresh checks. A scan position never grants access or
  proves delivery. A source can disappear or omit an object at any time.
- V6 accepts only a receive-only Start and one match. On the live page,
  request up to 128 missing positions in strictly increasing order with
  BatchNeed. Exchange consecutive Items frames of four, with a possible
  short last frame. An empty request gets one empty frame. After each
  frame both endpoints count plaintext bytes in both directions including
  negotiation. Stop when the request is complete or fewer than 32 KiB plus
  32 control bytes remain in the 256 KiB turn. Send one Stored for that
  prefix. If truncated, resume immediately after its last supplied ID.
  A disconnect before Stored leaves the supplier position unchanged.
- V5 and both V6 proof passes use Need for up to four items and one
  Items frame. Begin with up to 128 visible IDs. After the receiver requests
  the first four and confirms storage, offer up to four on the next page
  in this phase. A gap or a short request restores the wide page. If a
  full request leaves an unchecked suffix, resume just after the last
  requested ID. Filtered keys and these hints stay on the supplier. This
  changes neither the V5 wire format nor the authorization checks.

The [loopback scenarios](../../crates/mesh-talk-core/src/node/forum/tests/discussions/exchange/carrier/selective.rs)
exercise separate post and reply sources, cancellation after an offer,
proof-only transfer, bidirectional exchange and scheduling. See the
[resource limits](../performance-requirements.md#selective-relay-sizing)
and [release gates](#release-gates) for evidence required before rollout.

## Desktop relay controls

The [host](../../src-tauri/src/runtime_bootstrap.rs) registers its authorization
before enabling direct work. Registration shuts off public V1–V3 discussion
serving and queue selection. A missing authorization disables discussion
sessions, including on release desktops. Only an authorized board exposes
the controls. Old development grants remain local and read-only. The
[commands](../../src-tauri/src/chat_commands/nearby/discussion.rs) bind
the account, unlock state, feature and exact board visit through profile
work and network waits. Replacing the visit retires outstanding requests.

For an optimized local desktop rehearsal, set `MESH_TALK_FORUM_ACCEPTANCE=1`
when compiling the desktop with its normal `-dev` identity. The packaged
app does not read this variable at launch. Stable, hotfix and Nightly
builds remain closed even if the build environment inherited it. The same
lock authorization and sharing rules apply to an acceptance build.
Record the source revision and signed executable digest per architecture.
Check the running executable and its listener after installation. A numeric
package version alone cannot identify a development build. Verify the V6
probe separately from signed discovery, Noise authentication and post reads.

Opening the [reader](../../frontend/src/features/chat/nearby/DiscussionPanel.tsx)
reads a local page. Join contacts the known post source only on request.
Fetch contacts the selected device for one receive-only turn, including
when local sharing is off. Each continuation requires another click. A
participant or carrier can separately request a queue refresh. Advertising,
participation, a post selection and each comment selection stay independent.

For another account's comment, **Save privately** retains the signed object.
**Relay comment** first discloses the signed reference and deletion behavior.
Offer the optional post unchecked only after local verification. Report its
exact revision and additional logical content bytes (text and manifest images,
zero for the identical complete save). This estimate excludes SQLite overhead.
If the post is incomplete, the reader can choose the comment alone.

The [transaction](../../crates/mesh-talk-core/src/node/forum_store/discussion/selective/management.rs)
rechecks the grant, expected retention, selection generation, privacy,
post ticket, slot and data before committing either selection. Keep one
latest intent and input hash per account and device. An identical retry
can acknowledge that commit without writing again. A later change invalidates
the prior generation, even if the device returns to the same choices.
Randomize the generation on reopen and pass it as decimal text through IPC.
Read current state again after success or an uncertain result.

Open **Manage saved comments and relays** under forum sharing settings
to inspect local pins or discussion permissions without a post or route.
Stop keeps a private save. Remove releases the pin and ends its relay.
A deleted comment can supply only proof. Stop removes that proof selection
while retaining the terminal evidence. Hidden or closed entries keep a
local Stop control without showing text. Use the existing saved posts
view to stop a post independently. A user can clear one bounded batch
of unpinned comments at a time. Clearing the WebView changes no choices.

The [three-device regression](../../crates/mesh-talk-core/src/node/forum/tests/discussions/exchange/carrier/selective.rs)
exercises an offline author, a paired carrier and a receive-only reader.
The [registered commands](../../src-tauri/src/owner_commands.rs) cover
retired boards and owner changes. The [forum tests](../../frontend/src/features/chat/nearby/NearbyDialog.test.ts)
exercise a lost paired response and independent Stop through the board.

## Join through one source and read through another

1. Alice publishes post P1, allows redistribution of that signed revision
   and separately opens the discussion with grant G. Bob joins, publishes
   comment C and later reply R. Both authors go offline after others have
   obtained verified copies.
2. Mei saves P1, enables relay of P1 and holds G. Chen selects R only and
   explicitly advertises G. Chen has no permission to serve P1 or C.
3. Dana meets Chen first. An opaque offer of G cannot supply a missing
   post or join Dana to the discussion. Dana sends no list of interests.
4. Dana meets Mei, obtains the signed post and explicitly requests its grant.
   Dana verifies both and joins. On meeting Chen again, Dana can match G,
   fetch R, see a missing-parent placeholder and reply. No contact with
   Alice, Bob or Mei is required at that point.
5. Dana's copy of R is initially evictable. Saving it keeps it private.
   Selecting it adds a source. Stopping relay removes that source while
   preserving the save. Deleting R as Bob requires new signed evidence.

This path needs a reachable post **and** grant for a new reader, then an
eligible offer of each interaction. A comment can survive among participants
after the last post source disappears. A post can remain readable after the
last comment source leaves. A network partition can hide both.

## What the reader controls

| User action | Local effect after commit | What an eligible peer can obtain |
| --- | --- | --- |
| Read or refresh | Cache verified data within budget | No new offer. Requests disclose interest to the chosen source. |
| Save | Retain the complete object privately | No new offer |
| Relay this revision | Save the complete post, pin the reviewed revision and author permission | That version and its managed images. A separately joined, matching public grant can be requested with the post. |
| Relay this comment or reply | Save the signed header and body, pin this ID under its grant | This object during a match, including any parent ID already signed into it |
| Advertise discussion | Enable a device choice for one joined grant | The grant ID, even if the peer never matches it |
| Participate | Allow this device to publish the account's own actions | Authored comments, replies and valid deletions within scope |
| Stop relay | Clear the chosen export, invalidate pending sends and keep the save | No further data under that choice |
| Remove saved copy | Stop that relay and release the private reference atomically | No new export. Other devices keep their own choices. |

Keep participation, advertising and each object choice independent and
initially off. Selecting a comment discloses its ID and the ability to
supply it to a matched peer. A signed reply also discloses its parent ID,
even if the parent body is missing or hidden. Without an advertiser on
either side there is no automatic match. Explain what advertising would
disclose. Do not enable it when a reader selects a reply.

The [queue refresh](../../crates/mesh-talk-core/src/node/forum/discussions/relay.rs)
requires participation or carrying. Give a manual reader a single bounded
receive request for one joined discussion, tied to the open board lease.
Match only a current offer. Disclose that the match reveals interest.
Do not enable background reception or any export. Cancel on close.
Automatic pulls need explicit participation or an active relay choice.
Advertising alone permits an ID on an eligible exchange. It cannot start
a pull or authorize an object.

Offer **Also relay this post** unchecked when a comment has a verified,
redistributable parent post. Show its revision, additional bytes, grant
disclosure and both resulting selections. If either input changes or space
runs out, commit neither new choice. Let the reader choose the comment
alone. Never include the parent comment, adjacent messages or future edits.
Each choice can be stopped independently afterwards.

Show **Saved privately**, **Relaying**, **Paused**, **Review new revision**
or **Unavailable** from native state. Relaying means locally ready under
policy. It promises no recipient. Keep a local management view for stopping
relay after cache clearing, blocking, closure or loss of the original source.
Stopping local sharing cannot recall another device's copy. Distinguish
stopping, removing a save, deleting one's comment and withdrawing a post.

## Compatibility and ownership

Keep [post V1 and V2](communication-channels.md#optional-redistribution)
(`MTFP`) and their signed revision and redistribution proof formats.
Existing post-only peers can still read permitted posts. A device running
older software may keep forwarding subsequent versions under its own rules.
The new exact selection governs only upgraded readers.

Use **one public discussion path** for new grants. The branch's
[grant policy](../../crates/mesh-talk-protocol/src/forum/discussion.rs)
always allows well-formed votes, even with comments disabled. Its
[V3 streams](../../crates/mesh-talk-core/src/node/forum_store/discussion/streams.rs)
describe complete actor prefixes. Sending a chosen reply from that stream
would either reveal skipped actions or assert false coverage.

- Issue a separately versioned, author-signed grant for comments, replies
  and deletion only. Bind its distinct signing domain, stable post key,
  creation and initial revision identity, audience and permitted actions.
  Issue it atomically with revision one. An edit preserves G. A withdrawal
  closes the key. Conflicting valid grants suspend the key.
- Reuse the canonical signed comment and delete envelopes, certificate
  checks, digest checks and ID derivation. Factor issuance and validation
  through an authenticated grant of the right version. Reject a vote
  before storage on **every** ingress, including linked devices. Preserve
  historical encodings and test vectors. A record ID hashes the canonical
  signed fields. Never substitute a hash of the signature or text.
- Negotiate a dedicated, exact discussion capability (`MTFD` V4 for linked history)
  before any new grant request, offer, history pull or transfer. Unsupported
  peers retain the post path. Never downgrade a selective exchange, reinterpret
  old grants or send selected rows through V1–V3. Keep discussion IDs out
  of multicast discovery, post-office storage, PWA and cloud sync.
- Preserve the [existing direct communication boundary](communication-channels.md#native-discussion-sessions).
  The protocol crate owns bytes and validation. Core owns consent, profile
  transactions, views and scheduling. Tauri binds the active user and board
  lease. React sends reviewed intents and displays committed snapshots.
  No WebView cache, second database, relay daemon or new discovery service.

### Cutover

Check release tags, distributed builds and supported profile versions before
committing to a compatibility promise. The discussion implementation on the
feature branch alone gives no reason to ship two public exchange engines.
Prefer a single selective writer and reader, retaining the old decoders for
local inspection of existing development data. If supported deployments
already wrote votes, preserve their withdrawal and cancellation path under
their original policy as a separate compatibility requirement before rollout.

Keep old grants, actions and saves intact. Reserve their post keys. Never
synthesize a new grant for an existing post, translate a vote to a pin or
turn a whole-discussion choice into individual selections. Keep old exports
inactive during cutover. Separate new grant rows from legacy scans, including
linked history. A downgrade must see no enabled selection or undecodable row
in a legacy export table. Gate incompatible profile opens if isolation cannot
be guaranteed. Disabling the new feature stops its network work and retains
local data. It does not reactivate old exports.

## Local data and transactions

Use the existing encrypted participant database. Extend the
[forum store](../../crates/mesh-talk-core/src/node/forum_store.rs) with the
following logical relations. Index all rows by the local account. Include
the local device in every choice. Sharing a database or restoring an account
does not grant another device permission.

| State | Additional key | Authority and lifetime |
| --- | --- | --- |
| Original and favorite | Post author, post ID | Existing signed summary, saved body and referenced images. A favorite can follow updates. No second media copy for relay. |
| Observed redistribution permission | Device, post key, exact summary | Verified author proof. A provider is just a fetch hint. Bound inactive entries. |
| Post selection | Device, post key | Exact reviewed signed summary and reference to its verified permission. Retain evidence while selected. |
| Joined discussion | Post key, unique grant ID | Verified binding, grant, conflict or withdrawal. Survives reader eviction. |
| Comment and deletion | Grant, canonical record ID | One verified header and at most one body per comment, indexed by ID and parent. A terminal target references proof. |
| Retention and export | Device, grant, target ID | Private save and explicit relay choice. Relay requires retention. A later deletion can replace a selected live export with proof only. |
| Rebuildable state | Account, device, grant, kind, ordered target ID | Local page indexes, eligible candidates and bounded comparison hints. No supplier-by-object ledger. |

Keep the mutable export index separate from the append-only account
journal. Index eligible own actions and selected rows for an ordered
merge, with a direct lookup by grant and target for import. Removing a
selection removes its export index entry. A hole in this index says
nothing about the actor's history. Existing peer cursors attest to
complete prefixes, so they cannot acknowledge a selective page.

### Bind the post to what the reader reviewed

The [permission store](../../crates/mesh-talk-core/src/node/forum_store/carry.rs)
updates the observed summary, proof and provider. Only the signing device
uses the original enabled flag. Reader choices live in the
[selection table](../../crates/mesh-talk-core/src/node/forum_store/relay.sql).
[Refreshing a favorite](../../crates/mesh-talk-core/src/node/forum_store/favorites.rs)
can replace its saved revision. The [existing loopback](../../crates/mesh-talk-core/src/node/forum/tests.rs)
requires a fresh selection before revision two can travel. The
[store regressions](../../crates/mesh-talk-core/src/node/forum_store/tests/relay.rs)
cover identical text, signer replacement, restart and legacy upgrade.

Keep the author's permission to redistribute separate from the reader's
decision. On upgrade preserve author settings, saves and validated proofs
within the existing inactive permission budget.
Pause prior third-party flags for review because the stored row does not
prove which revision was selected. Disable their old export bits atomically.
Store new selections outside that mutable permission row. Include active
choices in retention and the existing 32-entry limit across both roles.

Require equality of reviewed, latest verified, authorized and completely
saved signed summaries, including signer and signature. Neither the post
key nor an unchanged body digest suffices. Check all managed images against
the manifest. A newer version or a replacement signed representation
invalidates selection before any new body or hint can become visible.
Stale input cannot restore it. A provider change alone leaves it intact.
A valid withdrawal can replace the selected version with authorized
withdrawal evidence. It cannot release an old image.

Use the same predicate for page rows, favorites, grant responses, carried
offers, body fetches and every image chunk. Bind the current selection
generation even on digest-only V2 requests. Preserve legacy refusal and
retry behavior when the selected copy changes mid-transfer.

### Commit a choice

1. Load a bounded native preview containing the exact object, current choice
   version, grant state, retained bytes and cost to complete. A click names
   the reviewed identity, expected state, desired state and intent ID.
2. Fetch any missing bytes outside the write transaction with explicit
   user intent. Verify signatures, policy, text digest and attachments.
   A lost route or partial fetch cannot produce a selection.
3. Recheck the active profile, lease, privacy, exact selection version,
   dependencies, closure and quotas in the existing serialized write.
   Commit retention, choice, accounting, export changes, generation and
   intent outcome together. Duplicate input returns its prior result plus
   current state. A stale retry after Stop cannot enable relay again.
4. Invalidate old send permits at the commit boundary. Notify local views
   and the existing network owner after commit. Keep Stop available offline,
   with sharing disabled or when the post has left the reading cache.
   Report a failed write and suspend affected exports on ambiguous state.

Only account-owned writes enter linked publication history. Reuse explicit
authorized sibling pulls with a versioned grant and the same merge checks.
A sibling learns no relay choices, third-party cache, private saves or
observations from this path. It needs its own participation choice to
publish. Recovery with a new device starts with no exports. An undetectable
full database rollback can restore stale choices and miss terminal evidence.
Require review on detected restore and reconcile before resuming. No local
counter can prove that an offline copy is current.

### Deletion and loss

- Verify a deletion as the signed target header plus a separately signed
  delete record from the **same account** under the same post and grant.
  Validate both IDs and the exact target. No deleted text is required.
  Index terminal state by target. One complete valid proof suffices even
  if two devices issue different delete records. Keep authored history for
  sibling recovery. Reject unpaired public proofs.
- Atomically remove the body from cache, saves, previews and live exports,
  retain the proof and keep independent replies. The relay confirmation
  covers serving the object's future removal proof. Stop ends that consent
  too. A verified withdrawal closes the entire discussion before handling
  replies and blocks every later live import. Offer closure only under a
   continuing explicit permission, even with an otherwise empty catalog.
   Explain at selection that this includes the signed discussion closure
   for a matched peer. Sending a post withdrawal through the post catalog
   still needs the author's redistribution proof for that withdrawal.
- Keep terminal evidence independently of export consent. Never expire it
  on a timer or infer deletion from an absent offer. A reader that missed a
  proof can still have stale text. Loss of all public sources is locally
  indistinguishable from a partition. A surviving private copy can rejoin
  only by explicit selection and only if no known terminal evidence forbids it.

## Exchange on a direct link

A source may withhold records or go offline at any time. Authenticate the
endpoint independently of each signed actor. A valid signature proves
origin. It says nothing about the completeness of the supplier's catalog.

### Establish the discussion

1. Keep post discovery and retrieval on the existing forum path. A reader
   explicitly requests G from a current source of that exact verified
   revision. Extend the [grant request checks](../../crates/mesh-talk-core/src/node/forum/discussions.rs)
   to the new capability. Require the original, an authorized hosted copy
   or an eligible selected post on the responder. A grant request cannot
   probe a random device. The source must hold the matching grant too.
2. Validate the post and grant independently and commit the joined binding.
   A saved post without G remains readable. A later eligible post source
   with G can complete the join. A stale revision requires a refresh.
   Never require the post author to countersign the join.
3. Exchange pages of up to 32 explicitly advertised grant IDs, within the
   existing 256-grant advertising limit. Match by page index under a current
   local binding. A participant that never advertises may answer an offer.
   Treat the directions independently. Check closure first for a matched G,
   including when a closed device is answering a live peer.
4. For each direction, project the union of publishable own actions and
   explicitly selected third-party IDs. Apply grant, session, sharing,
   actual route, authenticated peer, author and actor filters **before**
   exposing IDs, counts or digests. Maintain separate terminal and live
   sets. Never advertise a pin list, provider chain or private history.

### Fetch only missing objects

Use complete, sorted, unique target IDs within a matched grant. A deletion
entry names its target so the receiver can prioritize proofs replacing
retained bodies. A live entry names the signed comment itself.

1. Exchange control pages first. Process withdrawal, deletions affecting
   local bodies, then other admissible proofs. Use two bounded passes if
   necessary. Skip unknown targets in the first pass so a long list cannot
   consume the reserve before a known deletion. Persist each verified batch
   before requesting live bodies. A blocked required proof leaves the range
   incomplete. Isolate the affected match so another peer can progress.
2. Compare live IDs against committed rows. Request only missing bodies,
   never a locally deleted target. Request by index in the current offer.
   Reject an out-of-range index, repeats, unsolicited bodies and any
   response outside the offered grant, kind and generation. Resolve a
   parent only if independently available. Apply the
   [reply checks](../requirements/forum-discussion-requirements.md#comments-and-replies).
3. Revalidate before commit. A concurrent local deletion wins over a late
   response. Charge each new object once regardless of source. Keep partial
   successful batches. Advance only through verified, durably covered
   entries. A lost response may repeat a comparison without another insert.
   Never infer that every device has received the object.

For example, suppose a source has a deletion for C and only R available.
The receiver already holds C. It requests the proof by its control-page
index, verifies the C header and the deletion, removes C's text and commits.
If the link drops now, the next encounter skips the proven deletion and
can still request R. If the write failed, the receiver must request the
proof again. Neither outcome consumes an actor sequence number.

**First implementation.** Use bounded ordered pages for both sets. Try
up to 128 IDs per page (4 KiB of raw IDs), with a separate bound on rows
examined and up to four requested records per batch. Inline tiny catalogs.
Reserve space for request and worst permitted reply before advancing.
Seek after the last covered key on a stable catalog. Rotate partial matches
fairly. If filtering exhausts the scan allowance, keep the continuation
local and disclose no hidden key or unfiltered total. Bind offers to this
connection. Resume across turns from a local position only after rechecking
the projection. Re-scan changed ranges and wrap for earlier insertions.
Never treat reaching an end after a change as a complete snapshot.

**Scaling gate.** Measure re-enumeration against the
[multi-source fixtures](../performance-requirements.md#multiple-relay-sources)
before enabling large catalogs. Retain a paged path for any permitted size.
If repeated scans consume the contact budget, negotiate the
[adaptive inventory](../performance-requirements.md#adaptive-relay-inventories)
on the same exchange. Start comparisons with the prototype's 0–4 inline,
5–248 count and digest, then separate control and live roots with recursively
split prefixes. Re-measure the switch points with real frame overhead.
A count and root are useful only if building them also has bounded cost.
Fall back to filtered pages when a cached root includes inaccessible actors.

Cache a positive comparison only after recomputing the complete offered
set or prefix and verifying all required local rows. Bind it to the
reader, grant, post, format, kind, range, digest and evidence generation.
Local eviction, deletion or lost proof invalidates affected comparisons
in the same transaction. Identical content can avoid repeated work across
suppliers. Permission, offer indexes and availability never transfer between
suppliers. A missing comparison after restart costs work only.

### Cancellation and authority

Reuse the [session and direct send boundary](../../crates/mesh-talk-core/src/node/forum/discussions/direct.rs).
Capture profile, policy, route, grant and export generations while preparing
the bounded response. Prepare data on the profile worker. Never hold a
database transaction or policy lock across network waits. At the actual
transport commit, serialize the generation check with local invalidation.
A check followed by an unguarded asynchronous write is insufficient.
Apply this to grant responses, offers, requests, roots, proofs, bodies
and post chunks. Recheck admission under current policy inside the receiving
transaction. A stop cannot unsend bytes already committed to transport.

On stop, policy change, blocking, lock, logout or shutdown, invalidate
affected work before acknowledging the change. Cancel queued and in-flight
work, discard stale UI results and suppress automatic restart until eligible.
A temporary route loss preserves the choice. Re-enabling sharing cannot
restore a stopped choice. A failure to establish current authority denies
release. Remote errors disclose no hidden actor or private-save state.

## Bound work and retention

The cost of one popular comment on a reader is one verified body, its
header and local indexes. Adding another supplier of that same ID must
create **zero additional durable content or supplier rows**. Contact traffic
still grows with encounters. Ten thousand distinct comments have ten
thousand independent storage costs. An encounter count cannot predict
that footprint.

- **Startup and idle.** Extend the [participant queue](../../crates/mesh-talk-core/src/node/forum/discussions/sync.rs).
  Subscribe before reading an indexed existence check. No schema creation
  for unused accounts, replay of all posts, tree rebuild or unsolicited
  refresh on opening a page. With no enabled work, keep no pending timer.
- **Active work.** Keep explicit grant fetches scoped to the open reader.
  Refresh, committed changes to eligible exports, policy changes or new
  eligible routes can wake the owner.
  Coalesce by device. Share the [existing turn limits](../performance-requirements.md#direct-discussion-work)
  across directions and formats. Keep 32 KiB per encoded frame, 256 KiB per
  turn, at most two matches per turn, one delayed retry after negotiation
  and a 256-turn ceiling per device per run. Bound inbound concurrency,
  bytes, verification work, scanned rows and elapsed time independently.
  Requeue behind other peers. Stop on stalled progress. A new event can
  resume work. Keep post and media downloads on their existing budgets.
- **Storage.** Start within the [existing discussion limits](../requirements/forum-discussion-requirements.md#capacity-and-what-the-reader-sees)
  shared with retained legacy data. Charge the 64 MiB account, 32 MiB
  discussion, 4 MiB actor within a discussion and independent 8 MiB sender
  and remote actor limits. Keep the 8 MiB account control floor and grow
  reserves with outstanding obligations. Recalculate the cost of a full
  proof, closure, metadata, indexes and temporary writes before accepting
  data. The current 1,536 bytes per reversal alone would exceed 146 MiB
  for 100,000 live comments. The [large prototype](../performance-requirements.md#selective-relay-sizing)
  does not establish that such a catalog fits a participant profile.
- **Reclamation.** Charge a retained row once and release its sender and
  actor charges on actual reclamation. Reclaim comparison hints and
  unpinned third-party cache entries first. Evict whole live rows where
  possible, invalidate coverage and leave independently retained children
  intact. Never drop authored data, selections, saves or terminal proof to
  fit another body. Avoid cycling eviction and automatic re-download.
  Pause background live imports at the limit. Resume on freed space or
  explicit demand. Cache clearing itself schedules no refill.
- **Pressure.** Reserve removal capacity before admitting live rows and
  maintain separate headroom for SQLite and its journal. If a required
  proof cannot commit, roll back, suspend the affected export, report
  incomplete state and retry from committed evidence. On write failure
  that prevents recording the suspension, fail closed for that session
  and require recovery checks before resuming. Never claim durable
  suppression without durable evidence.
- **Return to idle.** Duplicate offers, unchanged bodies, comparison hits,
  expiry and progress alone cannot wake another exchange. Drop transient
  buffers after a turn. Bound comparison and scan caches per local device
  across all discussions and peers. Measure bytes as well as entry counts.
  Do not multiply one prototype's cache allowance by every joined grant.

### What availability means

Ship the first slice with local readiness and last successful retrieval
only. If a source indicator is added, label it **Recently observed sources
on this device**. Count distinct directly authenticated devices that
recently demonstrated the exact object in the current scope. Count several
devices of one account separately. A root match, forwarded claim, private
save or withdrawal cannot establish availability.

Try a single in-memory budget of 32 recent device, scope and object
observations for 60 seconds across the profile. Expire lazily on read,
clear on policy or session changes and show **Unknown** for no evidence.
Bounded observations can omit devices. No extra probe for a badge, stored
supplier history, public count, ranking or automatic pinning. A device
can keep a private copy long after every public offer disappears.
The [survival experiments](../performance-requirements.md#relay-survival-and-storage-pressure)
support user-controlled retention and replacement. They cannot provide a
real-world lifetime or establish that choosing the rarest items is best.

## Release gates

Keep the new path disabled until the relevant checks pass. Extend existing
capability selectors and owners with each change. Run the first three gates
together as the minimum end-to-end demonstration on real encrypted profiles
and direct authenticated loopback connections.

| Gate and owner | Required evidence |
| --- | --- |
| 1. Exact post selection in [carry](../../crates/mesh-talk-core/src/node/forum_store/carry.rs), [favorites](../../crates/mesh-talk-core/src/node/forum_store/favorites.rs) and [post serving](../../crates/mesh-talk-core/src/node/forum.rs) | Upgrade an enabled reader, preserve its save and pause export. Choose v1, refresh v2 with identical text, deny old and new sends until reselection. Race Stop with a queued body and a later JPEG chunk. Check withdrawals, private retention and compatibility with a post-only peer. |
| 2. Signed policy and [participant store](../../crates/mesh-talk-core/src/node/forum_store/discussion/mod.rs) | Reject vote, wrong grant, invalid delete and cross-post parent. Exercise duplicate intent, withdrawal, delete before body, crash between stages, full disk, reserve exhaustion, restart, linked-device pull, restore and downgrade. Show no legacy row becomes an export. |
| 3. Direct exchange in [discussion sessions](../../crates/mesh-talk-core/src/node/forum/discussions.rs) | Replay the two-source example with both authors offline and restart both carriers. Capture permitted IDs. Prove an unselected sibling, parent, blocked actor and guessed ID disclose no additional data. Reverse the contact order, stop the last source, then reselect privately saved content. Deliver a deletion from an empty live catalog and replay stale data. |
| 4. [Desktop commands](../../src-tauri/src/chat_commands/nearby/discussion.rs) and [reader](../../frontend/src/features/chat/nearby/DiscussionPanel.tsx) | Confirm local-only reads, full disclosure before a combined choice, independent Stop, cache clearing, UI closure, stale intent recovery, account switching and localized keyboard-accessible controls. No vote total or unsolicited grant request on the new path. |
| 5. [Capacity and fairness](../performance-requirements.md#selective-relay-capacity-and-fairness) | Compare first and repeated pulls, 1,000 sources of one object, overlapping sets, deletion storms, churn and real quota exhaustion. Measure SQL rows, bytes, WAL, memory, verification time, chat latency and return to idle. Repeat on isolated LANs and a release desktop. |

For a distribution decision, measure **new readers that committed the body**
and **fresh readers that can still obtain it after the first source leaves**.
Use identical contact schedules for separate and combined choices. The
[dynamic experiment](../performance-requirements.md#relay-propagation-under-churn)
found 160 versus 335 comment arrivals in 640 opportunities at 10% volunteer
selection. The paired choice merits a visible option. These simulated
encounters cannot justify selecting content on anyone's behalf.

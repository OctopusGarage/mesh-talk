# Project decisions

Use this log to recover conclusions from discussions, implementation and
verification when they affect future work.

This is a provenance log, not a second requirements manual. Current normative
behavior belongs to the owning architecture, network, performance, feature, or
module guide. Keep decision entries concise, preserve their headings for
existing references, and link to the current owner when an entry explains a
rule maintained elsewhere. Long-term, difficult-to-reverse trade-offs may also
have an ADR in `docs/adr/`.

See the [ADR index](adr/README.md) for the small set of decisions promoted to
long-term records.

## Recheck an encrypted own-device offer once while reception catches up

Another connection can acknowledge the manifest before local reception
opens it. Reuse the [file scheduler's first recheck](network-design-reference.md#ordinary-file-custody)
for this case. Keep explicit decisions and other accounts on their existing
schedule so a slow approval cannot cause frequent queries.

## Keep desktop installation separate from phone authorization

A phone can share a fixed [public download link](updates.md#public-website-downloads)
or show it as a QR code before a computer is ready. The PC chooses its own
package. No account data, installation callback or short-lived invitation is
needed. Only an explicit [pairing request](help/topics/link-devices.md#connect-a-phone)
on the signed-in computer can create a private code.

The [share image](help/topics/link-devices.md#reading-sharing-and-offline-launch)
uses the matching public or preview installation artwork and fixed localized
text. Drawing a PNG locally on demand keeps the current screen, invitation and
device data out of the image. Self-hosted sites retain their own link.

## Wait for a busy endpoint before sending a pairing proof

A device can start a [pairing dial](network-design-reference.md#g-linking-and-ongoing-account-synchronization)
while another local worker authenticates the same endpoint. Use the existing
bounded RouteProgress wait before opening the pairing socket. Keep the
original dial deadlines, Ordinary priority and one-time proof. Retrying an
exchange after sending could reuse a consumed code.

## Use RustSec for both Linux D-Bus dependency paths

[RustSec now recognizes the zbus 5.x backport](https://rustsec.org/advisories/RUSTSEC-2026-0724.html).
Retire the temporary exception and its paired version bans together. The
advisory check covers both major versions and the plugin serializer during
[Linux D-Bus dependency review](ci-maintenance.md#linux-d-bus-dependency-review).

## Separate draft feedback from merge evidence

[PR admission](ci-maintenance.md#pull-request-admission-and-capacity) keeps
security checks on drafts and defers platform matrices until review. Deferred
jobs cannot claim protected names. Runner pressure controls parallelism only.
Keep fork execution approval separate from review. Repository write access
determines review eligibility. Require one independent approval on the current
diff and dismiss stale approvals when that diff changes.
[Merge groups](testing-feedback-loop.md#merge-queues-and-required-merge-checks)
need complete verification of their own commit before enabling a queue.
Keep [capacity comparisons and scheduled observations](testing-feedback-loop.md#measure-feedback-before-tuning-capacity)
read-only. They have no role in recovery, review, merging or release authorization.
Keep provider-confirmed job timeouts visible even when the run was cancelled.
Match main costs to the actual merge commits before declaring trial savings.
Run historical ASan push comparisons on demand while no push producer exists.

[Schedule archive builds](ci-maintenance.md#scheduling-full-verification) by
their actual inputs. Windows compilation can overlap Linux compilation.
Native selection still needs the authoritative Linux inventory. Live test
annotations and mutation summaries are advisory. Neither authorizes a retry,
a narrower test selection or an early merge.

Keep Windows release and test-driver Cargo invocations separate. Verify
the test-only feature boundary from the actual compiler records. Tune
the example independently and [measure both commands](ci-maintenance.md#measure-the-bottleneck-before-choosing-the-optimization)
before attributing any improvement to a warm cache or parallel code generation.

## Group files by the task they support

The root README maps source and tools. The [documentation map](README.md)
owns the guide catalog.
Keep [development](development/) and [operations](operations/) guides together
by audience. Two links under `specifications/` still serve help bundled with
older desktop releases. Keep those links working when moving the guides.

## Prefer the last committed export path for a return

The newest inventory neighbour can be unrelated to the sender. On an
accepted export, remember only the authenticated previous hop for the
same opaque mailbox. Use that preference for [return offers](network/post-office-federation.md#directed-live-handoff)
subject to current routing, membership and terminal evidence. Preserve
the latest mailbox hint when a [transit wake](network/post-office-federation.md#forward-new-mail-through-a-trusted-network)
also needs reconciliation. Neither observation proves recipient delivery.

## Budget upstream renewals separately from live mail

Routine directory renewals used the same paced proofs as new mail. Coalesce
deadline-only advances and re-read the live directory before sending. Let
the writer reconsider pushes between each presence, import or export turn.
A verified inventory connection can precharge a larger block of attempts,
accepting bounded loss on eviction. Keep proof scope, revocation and durable
mail cursors unchanged. See the [relay budgets](performance-requirements.md#headless-post-office-nodes)
and [account quota check](network/post-office-federation.md#check-public-office-usage).

## Keep a network cursor independent of a conversation's account owners

Both devices can opt into the same opaque mailbox. Order only eligible
prefixes in the [network writer](network/post-office-federation.md), retain
the existing numeric cursor format and keep authorization at each source.
A shared ID alone cannot select a reverse destination.

## Attach foreground subscription recovery to the signed lease

Use one [versioned subscription](network/post-office-federation.md#authorized-foreground-availability)
per active viewer. Deliver new announcements over the authenticated socket.
Fold updated deadlines into signed liveness renewal and repair missed
changes with a snapshot. Keep separate exchanges for older peers.

## Reuse verified directory observations during phone renewal

A participating phone can accept a current, signed public observation for
an account it follows. Use the [event-fed directory](network/post-office-federation.md#authorized-foreground-availability)
first for those viewers. Query individual account owners for gaps. Keep
the original observation lifetime and reciprocal proof checks. Pair the
two foreground operations on the existing socket, and let account bridges
negotiate mailbox presence on their inventory connection. Reserve a small
number of challenge attempts before use so losing volatile state cannot
restore spent quota.

## Separate office identity from mailbox availability

Keep the attempt budget across JS office restarts and spend one-use proofs
in the active account writer. This bounds idle storage writes and requires
fresh proof after a lost exchange. A storage outage pauses only the affected
pinned endpoint. Select another approved route without transferring a
pending receipt or inferring authorization from a working identity endpoint.
On negotiated connections, carry a fresh office signature and nonce together
over the existing socket. Repeated authenticated reads and announcements
otherwise incur new HTTP requests even when push is healthy.
See [phone notifications and office admission](network/post-office-federation.md#foreground-phone-notifications).

## Separate live handoff from authorized repair

Prefer direct local reachability and a certified gateway for the user's
own traffic. An ordinary desktop may volunteer custody for others only
under separate explicit service and forwarding grants. An account device
does not inherit those grants. Use a [bounded live path](network/post-office-federation.md#directed-live-handoff)
through authenticated neighbours. For each opaque mailbox, route local
deposits to exporters and committed public imports to a participant's
office. An exporter alone cannot return a reply to the originating LAN.
Keep both searches independent of history repair. Keep the bounded
arrival ring for individual handoffs. Reconciliation updates the mailbox
change watch so a large history batch cannot evict incoming live IDs. Retain a bounded live
offer during discovery and transport backoff without spending an attempt
until a route is usable. Permit one early retry after transient transport
loss. Share the subsequent backoff across mailboxes at that neighbour
in the affected direction to bound retries during outages.
Alternate the newest and oldest eligible hints under load. Admission
order survives a retry. A transport timeout only starts after
dispatch. The path conveys no device reachability or
new grants. Preserve reconciliation, expiry and signed recipient evidence.
A foreground device may explicitly subscribe to
contiguous encrypted mail on an authenticated public socket.

## Preserve each receiving device after account confirmation

A relay hold ends the upload retry for that envelope. Keep the device
reference eligible for a late confirmation when another recipient device
has already confirmed. With one public upload in flight, use the remaining
initial LAN slot for a fresh zero-hop introduction. Reuse existing limits
and the [delivery owner](network-design-reference.md#delivery-clocks).

## Give an approved native office a second address

A loopback proxy can expose a restricted subset of the existing LAN office.
Both paths use one leased index, signing identity, denial set and cursor.
Keep the proxy allowlist separate. Require a current certified account and
exclude enrollment, bridge operations and private gateway discovery. Treat
alternate origins as paths to one office for automatic selection and
revocation. Allow office setup from installation settings and chat
settings. Verify the alternate against the existing key without changing
the selected chat or expanding account access. Keep mailbox grants and
manual transfers scoped to the open chat.
See [proxy ingress](network/post-office-federation.md#offer-a-second-address-through-a-proxy).

## Forward addressed custody directly between trusted public offices

A phone can use a different public office from its contact even when every
LAN connector is offline. Use one mutually pinned hop for new, addressed
envelopes with effective forwarding permission at each endpoint. Preserve
the original deadline and event ID. Keep imports out of both export paths.
The source owns retries until signed peer custody, withdrawal or expiry.
Arm the existing alarm immediately. Reuse a pinned peer's compact HTTPS
capability for up to 60 seconds after a successful exchange to avoid an
extra round trip on consecutive messages. Verify each signed receipt and
renegotiate on failure. Rank signed custody below verified contact reachability.
Keep forwarding evidence local to the sending device and mailbox.
See [public peers](network/post-office-federation.md#connect-two-public-offices).

## Trust each discovery office explicitly

Two public offices can serve the same account through one LAN relay. Keep
independent inventories and checkpoints, verify exclusions against the
issuing pin and apply a verified exclusion across the local account. Keep
the presence directory and transit network separate from personal grants.
See [account discovery](network/post-office-federation.md#discover-account-mailboxes-from-a-native-office).

## Separate approved offices from live connections

A saved address needs verified access before account-wide use. Keep all
approved choices available for selection, including those beyond one signed
directory page. Limit concurrent network work, rotate waiting watches and
retain the current sender during ambiguous custody. Keep pending delivery
authority, signed directory sizes and per-office cursors independent of the
live pool. Select each forwarding authority independently. Prefer verified
recipient paths and live forwarding over latency alone. An active network
watch does not prove delivery. See [phone routing](network/post-office-federation.md#foreground-phone-notifications)
and [desktop routing](network/post-office-federation.md#connect-a-signed-in-desktop-to-a-public-mailbox).

## Address eligible mail within one public office

Two certified clients on the same office can exchange opaque pairwise mail
without an always-online desktop or a LAN connector. Bind the intended account
and device to the sender's deposit proof. Check each account's authority
independently. Preserve the difference between a custody receipt and recipient
confirmation. See [same-office delivery](network/post-office-federation.md#address-mail-within-one-public-office).

## Keep route refreshes separate from live history authorization

A signed rename or nonzero port change on an existing ordinary device
updates routing without invalidating every in-flight participant selection.
The peer directory tracks the last change relevant to selection under its
existing writer lock. Exact roster checks and persisted completion stamps
keep their full evidence. See the [network contract](network-design-reference.md).

Classify signed display and port changes at the directory writer. Keep
all changes visible to independent observers. The control scheduler
can skip cosmetic changes and combine repeated port changes on known
siblings with a pending office refresh. Any lost suffix, new sibling
route or policy change still requires broad repair. Record the trigger
when a sweep starts so that merged inputs count once.

A completed background control replay may keep the original receipt when
each consecutive journal interval proves that only unrelated ordinary
routes refreshed. Keep the last checked revision on the same warm receipt.
Always compare the original revision when checking the completion stamp.
Recheck the original history inputs and remote floors. Never carry this
scheduling decision into explicit confirmation, profile credit or a new
completion. A cold receipt uses the full directory revision.

A relay can carry a different signed name from the one currently observed
directly. Prefer the complete direct proof for the same certified endpoint
during its public observation lease. Resolve the conflict in the roster
before persistence so an alternating directory copy cannot repeatedly
rewrite the encrypted proof file. Apply the same rule between two different
offices only while the current office has a committed public lease for
that peer. Accept an immediate rename from the supplying office. Independent
valid signatures can cover identical announcement contents. Authenticate
each new signature before comparing all other fields, including the exact
device certificate. Preserve the complete stored proof on equality.

## Pace historical checks by acknowledged uploads

Account and channel recovery use separate bounded sliding windows. Start
at two pages each. Once 128 contiguous ranks have been acknowledged, admit
one full middle page per quiet window. Keep the normal allowance for a
priority target, sparse work and the final page. Only an acknowledged upload
temporarily enables four pages. This trades longer traversal of large held
histories for fewer checks per minute. Never infer custody from rank or
from elapsed time. See the [limits](performance-requirements.md).

Rotation can keep a worker busy even when every group has a short
prefix. Apply the same middle-page limit after eight full held pages
across that worker. Forget this count on an acknowledged upload or
after three windows without another held page. Keep the first page
eligible and keep account and control recovery independent.

After 256 contiguous acknowledgements, a long group history with no
recent upload can yield one additional window to other groups. Keep the
delay on the interrupted group. Fresh input can wake it early. A shared
cooldown would also stall unrelated repairs.

Rotating groups can fill the intervening windows. After 16 full held
pages across a worker, space only ordinary long middle pages across
groups. Keep the next admissible time on the worker and the refusal on
the attempted group. An acknowledged upload immediately releases this
limit. See the [scheduler](architecture/scheduled-work.md).

An office route update cannot reopen the exhausted control window.
Merge those updates before preparing group history. Even with credits,
pace broad repairs for address churn on established offices. Keep the first
eligible change prompt and retain one follow-up in the same 30-second
window. A fixed deadline prevents starvation. If one observation includes
a member move and a deferred office refresh, schedule that member's groups
independently. Keep uncertainty, lease recovery and direct member changes
eligible through the
[control recovery owner](network-design-reference.md).

## Reuse local preparation without transferring mailbox progress

For history selections with known control revisions, let the final participant
and order check also validate preparation progress. Keep the extra source
check when establishing the first control revision. Ordinary range
preparation still owns its separate exit check.

A contact card and its avatar can use another paused publisher’s ready
selection for the same recipient and source. Keep both mailboxes’ probes,
receipts and cursors independent. For a single missing wrapper, the
selected body reader checks the view again after local wrapping. This
removes one database visit without carrying a permission across network
I/O. See [publication limits](performance-requirements.md) and the
[network contract](network-design-reference.md).

## Reuse completed local history across post offices

A temporary selection that resolved an old target can return to the
existing bounded owner. Keep each office's confirmation on its own
connection. An exclusively resumed export can refresh its local stamp
only when the extended cutoff matches the binding observed before
resume. Retain the live authority checks and require a completed export
before reuse. See the [history limits](performance-requirements.md).

## Preserve local preparation across unrelated device refreshes

Keep the full directory revision in the history stamp. A complete local
history plan, ready ordinary selection or scoped fingerprint can survive
a refresh of another known device when the complete proof journal excludes
both endpoints and reconstructing the old stamp matches every other input.
Check a history plan on both return and checkout. Preserve the identity
of the local selection independently of remote progress or a displaced
cursor. Keep the new exact stamp with its observed revision. A publication also
excludes its relay and keeps its own completion rules. Never infer
authorization, chunk presence or delivery from this comparison.
See the [local reuse limits](performance-requirements.md#preserve-interactive-send-and-receive-capacity).

## Qualify a ready file export during exclusive checkout

The final exact history stamp on an independent checkout also qualifies the
empty-Have export plan for that request. Keep the participant check after
that stamp. A missing or incompatible plan still needs bounded preparation.
No proof travels with the parked view or survives a store handoff. See the
[checkout limits](performance-requirements.md).

## Resolve selected file aliases a page at a time

History selections and direct reaction continuations can ask about the same
visible messages repeatedly. Resolve exact manifest keys in bounded pages
under the identity owner. Release its lock between pages and discard both hits
and misses after use so a late import is visible on the next call. Verified
recall evidence and delivery permissions remain independent checks.

## Keep exact group file requests local to their delivery job

A fresh relay acceptance identifies a durable request. Once the bounded
queue holds that job, waking it and reporting file progress preserves
quiet discovery. Keep overflow recovery and direct answer reconciliation
with the [existing scanner](performance-requirements.md).

## Share live conversation metadata within an authorization check

The finite participant view freezes a cutoff. Only the current capability
read can also supply the metadata for a cold order check under the same
committed source. Keep file author membership on the read path so a lookup
does not expire unrelated SQLite plans. File availability lookups can
reuse that view's committed scope under the same database lease. Always
read the live selection and outgoing flags because scratch changes can
leave the committed source unchanged. See the
[performance requirements](performance-requirements.md).

## Separate office membership from account delegation

[Trusted network forwarding](network/post-office-federation.md#forward-new-mail-through-a-trusted-network)
uses a distinct operator-pinned inventory. Only new eligible commits enter
the projection under a device's signed policy revision. Keep original custody
in the account partition. A relay key cannot enumerate private account data
or change a grant. Share one signed default per account at that authority
and preserve explicit device choices. Carry the [earliest expiry](network/post-office-federation.md#retain-the-earliest-custody-deadline)
across upgraded connectors using the existing receipt and v3 retention
origin. Legacy account connectors remain independently scoped.
Resolve the same bounded set of admitted account partitions for advertising
forwarding, signing policy, charging route capacity and finding eligible
mail. Direct delivery can admit an account without a legacy connector.
Neither admission path creates consent or gives a member account access.

## Consume group metadata in the current recovery turn

Admit observed groups directly to the recovery owner's existing queue.
Notifying that same owner during dispatch made one batch look like a new
invalidation. Keep later input visible and check the current publication
and cached history decision together on every retry. See
[scheduled work](architecture/scheduled-work.md) and
[performance requirements](performance-requirements.md).

## Share one export within an exact confirmation

An evicted target can need a fresh membership lookup followed immediately
by repair. Hold its ready export under the existing admission lease for
that request and revalidate the selected body after the network wait.
Drop it on failure or cancellation. See
[incremental mailbox synchronization](network-design-reference.md#incremental-opaque-mailbox-synchronization).

## Preserve qualified dispatch progress through interrupted recovery

An unrelated local deletion can invalidate a completion while leaving
the original delivery order intact. Keep its signed publication hint in
the existing bounded cache until replaced or evicted. Revalidate the
selection and relay before reusing any acknowledged rank on each retry.

Long initial group publications can outlive the process even when each
turn makes progress. Keep acknowledged ranks in an independent bounded
FIFO. A full completed receipt cache cannot block restart progress. A restart
still needs a live selection and authenticated relay evidence. Keep this
hint independent of completion and exact delivery confirmation. See the
[mailbox contract](network-design-reference.md#incremental-opaque-mailbox-synchronization).

## Keep public discovery independent of mailbox bridging

An approved, certified phone can renew [foreground participation](network/post-office-federation.md#authorized-foreground-availability)
from its verified contacts without a daily desktop projection. Participating
[offices exchange public announcements](network/post-office-federation.md#public-discovery-through-a-lan-office)
independently of viewer accounts. Keep the original lease through every
hop and match the phone's signed interests at the public office. Both
LAN and public offices originate and import opted-in announcements. Requiring
a mailbox grant for the viewer on a reachable LAN office coupled discovery
to unrelated access policy. Retain the old request path for mixed fleets.

## Admit both hosted PWA origins on every managed office

Keep the development and stable sites on the same
[managed office origin list](network/post-office-federation.md#serve-a-local-office-over-https).
Check each listener independently during updates. An aggregate reachability
test can succeed via fallback while an individual node rejects one site.

## Signed contact permissions are opt-in

Only request an audience projection for an approved office. Regular contact
pagination should not pay for a second contact history query. Keep the
[encrypted nickname journal](architecture/shared-client-office-architecture.md#directional-nickname-journals)
separate from the installation's roster. A grant to read a contact list
does not authorize one phone to write another phone's replica.

## Keep file approval specific to the receiving conversation

A private chat grant used to allow the same sender's files in every group.
Resolve [receipt preferences](features/settings.md#receiving-and-saving-files)
from the authenticated conversation. Preserve pre-upgrade requests to ask in
inherited groups so upgrading cannot silently grant permission. Require an
accepted offer for each new automatic publication. A verified receipt can
still recover an existing copy after the transfer data has been reclaimed.

## Preserve interrupted Control priority across local deferral

The [Control scheduler](network-design-reference.md#g-linking-and-ongoing-account-synchronization)
keeps the existing per-peer resume marker with the checkpoint. Dispatch can
return without obtaining a socket. Retain the marker across local deferral
only, preserving backoff and the separate paired comparison rules.
The document client also retains the negotiated v7 scope with the cursor
and digests. Local admission failure cannot establish a peer downgrade.
One transport close before `SessionReady` is also inconclusive. Retain the
negotiated page for one ordinary retry on the isolated Control lane. Retire
operation authority immediately and allow a fresh v5 probe on repeated loss.

## Allow live channel sends to reach reserved TCP capacity

An ordinary dial can spend the full two-second capacity wait owning the
endpoint. Use the existing [delivery admission budget](network-design-reference.md#session-reuse-contract)
for direct live channel fanout so it can follow that owner. Keep the peer
deadline, reservations and background repair policy unchanged.

Use [receiver evidence](ai-coding-reliability.md#connection-state-and-fixture-preconditions)
to separate live deliveries in loopback tests. A second send after local
acceptance can legitimately share a catch-up batch with the first.

## Replay existing fixtures without recording user sessions

[Native backend](testing-feedback-loop.md#replay-a-native-backend-scenario)
and [browser](testing-feedback-loop.md#replay-one-browser-scenario) runs
resolve registered test identities in the current checkout. Only bounded
observations enter comparison reports. Keep acceptance with the owning test
and its evidence validator. Never interpret a replay file as a command.

## Keep PR observations outside the desktop

The agent host owns [PR notifications and task handoff](testing-feedback-loop.md#continue-independent-work-during-pr-checks).
Reconcile the event SHA and attempt against GitHub before diagnosis. A timing
snapshot cannot authorize a retry or merge. This avoids an idle polling loop
and keeps the existing first-failure workflow as the only automated retry owner.

Use a fixed [workflow window](testing-feedback-loop.md#measure-feedback-before-tuning-capacity)
to separate active runner time from dispatch and recovery. Keep case-time
projections advisory and require an unchanged live queue ref, main and
protection when qualifying a group.

## Check scheduled inputs before spending runner time

[Source policy](ci-maintenance.md#reject-incomplete-discovery-and-generated-policy-drift)
resolves the detached lock on Ubuntu. The [version owner](updates.md#version-ownership-and-lifecycle)
keeps its local packages current. Check the weekly job budget against the
complete serial inventory and a cold build before accepting more targets.
Mutation workers select the planner's exact
compiler and verify its identity. [Nightly preflight](updates.md#publish-nightly-builds)
preserves active recovery without starting another four-hour wait for a stale
failed push. Each gate still requires its original evidence.

## Select private routing candidates by device

A cached device can have eight IPs. Merge it once, only when the captured
roster or persisted snapshot has no winner for its ID. Verify the full device
binding and current permissions on fallback. The pinned dial still owns
endpoint selection. During account maintenance, resolve all remaining
non-sibling devices in the same signed membership pass. A private fallback
without account permission is deferred on an incomplete read. An unresolved
live or account-allowed peer still requires a retry.
Account channel maintenance tracks the presence of a live post office
because it can hide a cached ordinary device. Only participant addresses
from the live roster can trigger a new membership scan on their own.
See the [routing limits](performance-requirements.md).

For group custody repair, expand the current roster only for accepted
external accounts and only when local messages need checking. The account
filter can exclude candidates. Current device and route checks still govern
selection and transfer.

## Distinguish live sends from journal recovery

A confirmation target survives the original interactive request. Give
background account fanout its own shared rolling history budget, including
targeted recovery. Resume at the first unfinished recipient on exhaustion
because another worker may consume the last slot between recipients.
Bound that continuation to the remaining recipients of the same traversal.
Starting at the next device alone can wrap back to already finished devices
on every retry. Invalidate the bound on changed inputs or failure.
Keep journal refills separate from network retries. An already selected
revision can retry without reopening unrelated local maintenance. Share
one extra admission across queued and active groups to prevent repeated
eviction and immediate redispatch when both workers defer.
The profile publisher keeps its own window. Remember whether the current
recipient completed directly or via a relay. A relay roster change can
restore a missed route, but cannot invalidate an unchanged direct exchange.
Retire both paths with their recipient and policy owner. Carry the prepared
contact record IDs through retries so a relay can check current membership
and publish them without replaying a long DM. An explicit status clear
is part of the publication. Only the history owner may advance DM ranks.
Compare participant listening sockets independently of the office that
introduced the device. A second observation of the same socket preserves
delivery and retry state. A changed socket gets a fresh attempt owner.
Only the unchanged contact pair can cross this change within the original
preparation deadline.
See the [relay contract](network-design-reference.md).
See [scheduled work](architecture/scheduled-work.md).

## Read saved group parents in bounded pages

Use the event log to reconstruct the exact ancestor set for saved group
operations. Share retirement checks only inside a guarded page, including
when a chain reveals one key at a time. Each operation validates its own
frontier, including the extra recall target. Recovery rebuilds the cut
after preflight releases the log. See the
[page limits](performance-requirements.md).

## Scope repeated authorization work to the current step

Read immutable event permissions together for a bounded run of content
that cannot change membership. Stop at controls and possible receipts.
Keep live checks on each device and dependent child. A relay reply may
share the next immediate admission check only before any effect or wait.
See the [selection and transfer limits](performance-requirements.md).

For a run of eight to sixteen content rows, use one indexed statement
for parent membership and one for historical permissions when at least
eight candidates are reachable. Short or sparse lookups keep the scalar
plan. Return results by input position so duplicate IDs, missing facts and
query order cannot change the decision. No answers survive the step.

## Separate private manifest recovery from chunk repair

A private manifest can depend on earlier messages and recall rules. Stop the
authorized causal order at the selected manifest before sending any probes
for later rows. A single bounded DM owner shares acknowledged ranks across
requests on the same relay. Changing targets discards unfinished progress.
Only an exact confirmed target under the current stamp can finish a retry.
Retain earlier confirmed targets in the existing bounded receipt while the
local stamp and relay evidence still qualify. A local deletion discards
those targets. A fresh selection can still skip acknowledged predecessors
whose logical order and remote storage are unchanged.
Use a separate local key so older builds cannot mistake a prefix for full
history. Chunk repair still covers every
requested chunk. A private dispatch must abort on the first authorization
failure, including during identity selection. Only a fresh turn can retry.
A negative custody reply requires live consent and a fresh selected body.
The body reader owns the history check at that point for a single wrapper
and for the first missing segment. Apply the same rule to ordinary history
and duplex repair. A positive reply, a prepared part and a completed probe
window still need their own validation.
A saved completion and an unfinished cursor can refer to different relay
stores after a reconnect. Reject a stale completion independently. Preserve
only the cursor qualified by the replacement's own evidence and the current
selection. Publish its new receipt only on completion.
Replaying an unchanged sent scope leaves projection revisions intact.
See the [dispatch limits](performance-requirements.md).

## Batch export flags only for independent decisions

Selection admission can group row inserts after checking retention for every
slot. Keep receipt inserts independent so an existing row can gain a receipt.
Without sibling or own-message parent closure, a row's eligibility already
determines both export flags. Apply those decisions to the exact ranked
page in the selection transaction. Keep ordered evaluation when children
depend on earlier flags. Both paths publish the in-memory prefix only
after commit. See the [performance requirements](performance-requirements.md).

## Keep interrupted uploads bound to their prepared selections

A recipient and conversation can have multiple relay attempts in flight.
Keep the exact selection of a displaced, unfinished upload in the
existing bounded plan cache. A competing relay can use an ordinary plan
without taking the selection needed by the interrupted cursor. While a
publication is paused, another control or account replay can read the
same ready local selection under a fresh source and authority check.
A completed idle owner can relinquish its selection directly. Only the
sole owner may extend or park it. Leave dispatch evidence
with the mailbox that earned it. A displaced cursor can resume its
original SQL selection across an unrelated route refresh after checking
the current source binding, policy, directory authority and logical order.
A committed export can record a contiguous outgoing prefix for scheduling.
When it covers the whole order, a stream with an acknowledged prefix may
decline work before rereading the next page. Admission, eligibility and
progress still require their ordinary checks.
Keep full directory revisions in completion stamps. A new device, role
change, source append or withdrawal still disqualifies the parked cut. Retain no
new durable state. See the [mailbox contract](network-design-reference.md#incremental-opaque-mailbox-synchronization).

## Repair cached file segments in one pass

For a known two-part file wrapper, continue at the missing part under
the same live selection. Reconstruct the pair once, match both IDs and
confirm each write independently. Starting the upload over repeats
custody probes and can undercount work. See the
[mailbox contract](network-design-reference.md#incremental-opaque-mailbox-synchronization).

## Select attachment work when the consumer needs it

Discovery queues bounded offer references. The incremental sender resolves a
signed decision when ready to use it and reopens the exact selection after a
missing HAVE. Repeated custody confirmation only wakes observers if dispatch
or the last pending group job changed. See the
[mailbox contract](network-design-reference.md#incremental-opaque-mailbox-synchronization).

Keep renderer attachment demand separate from automatic downloads. A hidden
card has no standing need for file status or media bytes. Restore it through
the [shared recovery scheduler](architecture/scheduled-work.md).

## Pace repeated mailbox notifications before preparing controls

An active mailbox can change again during a successful incremental pass.
Each new revision can require fresh checks of up to eight attachment offers.
Keep those checks at dispatch. Coalesce rapid changes for the same peers
and unchanged local source in the [receive owner](network-design-reference.md#event-driven-participant-mailbox-receive).
Use the original observation until a completed incremental receive proves
that the same mailbox has already been consumed through a later revision.
Only that prefix may advance the next wait. A fresh observation after
receiving would hide arrivals between the final page and rearming.

When every group candidate is already covered by both device keys in the
current DM selection, only the need for projection repair matters to
discovery. Remember successful checks under the node's work stamp for a
bounded interval. Recheck live group membership for any uncovered device.

## Resolve the file offer route alongside its parent

When one offer needs a fresh route, read the active manifest parent, account
and group indicators on the same participant connection. A checkpoint or
membership event requires full group checks even for a direct conversation
ID. Release the guard before checking live policy, reading the body or
restoring a projection. Keep batch parent lookup for full pages. See the
[offer and profile read budgets](performance-requirements.md).

## Separate media inventory from consent invalidation

Publishing encrypted bytes changes filename discovery. It leaves signed
attachment decisions, group membership and transcript identities unchanged.
Keep the source wake and restrict the work clock exemption to direct
[locator writes](network-design-reference.md#incremental-opaque-mailbox-synchronization).
Reserve the destination and part together so capacity refusal cannot strand
a new locator. Complete both after the durable rename.

## Keep settled attachment offers quiet across local profile publication

Publishing a profile changes retained history and wakes source observers.
It cannot change an existing attachment decision on its own. Preserve the
previous check time only for the same offer, relay and policy when the
repository proves an isolated append. Unknown writes force a fresh check.
Keep the full source comparison for new work, authorization and publication.
See the [mailbox work clock](network-design-reference.md#incremental-opaque-mailbox-synchronization).

## Check an attachment offer during chunk admission

Use the first live offer for the account and file to check scope presence.
Sent references alone cannot supply a scope. Limit preliminary chunk
checks to one positive file key on the same published book and committed
source. Recheck the owner on every request. Check the actual offer after
preparing the view, under its existing authority read, even on a cache hit.
Keep the full parent traversal for authorization and the final live check
before sending. See the [signed file read limits](performance-requirements.md).

After a signed file reply, retain the original selection only in a vacant
slot. A second source observation at release cannot qualify a future
request. Keep the post-send authority check and require exact, live
validation on checkout. A late reply cannot replace a newer selection.

For downloads, select the source during the full receive decision. Keep
the stable routing choice separate from the first exact offer of the
authenticated peer. Re-evaluate all offers after the dial before exchanging
identities. See [ordinary file custody](network-design-reference.md#ordinary-file-custody).

## Keep proof reuse local to one group observation

Group publication can inspect the same signed directory record as a
member, owner and source. Borrow that record within one snapshot and
copy only the evidence retained by the result. Each new observation
resolves current bindings and privacy again. A five-minute repair
deadline gives no permission to reuse a previous authorization.
See [group evidence](performance-requirements.md#group-evidence-and-direct-offer-reads).

## Share consent scope evidence across offers

An ordered attachment scan can exceed the offer limit while repeating a
small set of identical authorization observations. Share only those exact
observations. Keep an independent deadline for every offer and a separate
byte limit for distinct scopes. See the [mailbox limits](network-design-reference.md#incremental-opaque-mailbox-synchronization).

## Commit ordered custody replies as one window

An individual reply cannot advance an incomplete window. Keep per-send
source checks and per-frame permission checks, then validate the live
source once before applying any reply. A stale source can be detected as
late as the last reply. Timeouts discard the entire pending window.
See [incremental mailbox synchronization](network-design-reference.md#incremental-opaque-mailbox-synchronization).

## Validate repeated custody bodies within one migration page

Different event keys can point to the same content-addressed holder
observation. The [migration owner](../crates/mesh-talk-core/src/node/account_documents/custody.rs)
can share one local observer certificate and successful payload checks
within a page. It must still decide membership, scope, revocation and
incomplete storage separately for each key. See the [page limits](performance-requirements.md).

## Capture download demand before rotating tickets

The [download queue](network-design-reference.md#ordinary-file-custody) checks
the active owner, discovers one bounded page and selects work in one transaction.
Allocating ticket ranges there preserves queue order and makes scan advancement
and rotation roll back together. Consent and transfer checks stay with the worker.

## Retry an interrupted Directory page once

A lost v4 session can hide a newly published inventory from a current sibling
for the entire legacy cooldown. Keep one bounded retry on the dedicated
[Directory cursor](performance-requirements.md#bound-recovery-after-scoped-changes).
Mixed-version probes retain their existing fallback order.

## Preserve the replacement turn across local admission pressure

A sibling Wake can interrupt a read just as other lanes occupy the sender's
sockets. The [Control scheduler](network-design-reference.md#g-linking-and-ongoing-account-synchronization)
ties the interrupted resume to the replacement's first short retry. Repeated
capacity refusals must leave the interrupted peer free to progress.

## Distinguish Wake acknowledgement from Control eligibility

An authenticated Wake can arrive while the requester is still cooling down.
The [Control fixtures](ai-coding-reliability.md) observe scheduler readiness
within the operation deadline and track interrupted pages by peer and lane.
The queued-source fixture keeps the latest comparison evidence per peer so
one busy sibling cannot evict another sibling's proof of retirement.
After local admission defers a selected request, its retry runs in a new
child. Bind the foreground continuation to the child that validates the
nonce-matched response before releasing the source intent.
Its [Wake hold](ai-coding-reliability.md#failure-injection-and-observable-outcomes)
belongs at the shared receiver. A recent session rejection can route a
certified sibling's next Wake directly over a fresh authenticated socket.
The selected executor and queued-source fixtures let both directions finish
unrelated setup pages before the Wake and the natural read. Both directions
spend the same peer socket budget, even when only one owns the Control
comparison. Recheck after signed role pulls because the startup acknowledgement
remains valid while new pages occupy those sockets.
The pair-retirement and paid-pair controls use the [normal Wake publisher](testing-feedback-loop.md#cold-fixture-preparation-versus-measured-progress)
for replacement. A direct duplicate can finish while that publisher still
owes the same revision. The late receive-key control waits for the worker
to commit the first History sweep because plaintext is visible during import.
Use that same boundary before a linked device deletes the imported message.
An erase can invalidate an active export and trigger the ordinary retry
backoff. Keep the recovery budget and check the erase again on a fresh sweep.
An unsuccessful startup Wake can also leave the same route cooling down
across a later measurement. The held-History custody and held-peer inventory
fixtures share the same startup rule. Both directions must finish their
mandatory pages before the first source Wake. Custody also requires its
own signed report. Keep the [publisher ordering](testing-feedback-loop.md#cold-fixture-preparation-versus-measured-progress)
specific to each fixture. In the single-executor interruption control, the
requester starts its publisher after the scheduler retires the pair. A
successful partial page can still have a continuation competing for that
socket. The ordinary case retains concurrent startup at admission. Preserve
production cooldowns and never retry a measured operation.

In the [sibling custody scenario](ai-coding-reliability.md#connection-state-and-fixture-preconditions)
with the external holder initially offline, observe each sibling's first
terminal Control and Directory pages before the message competes for their
sockets. Use the original channel setup budget. Let the sibling's first
automatic History pull open its connection only once the exact outgoing
event is readable at the source. An earlier pull can finish against an
empty history, and live fanout only promises a best-effort attempt.
The first source Wake follows the signed report and the sibling's receipt
of the message. Keep automatic propagation and explicit replay checks
separate so background work cannot supply the result attributed to a
manual pull.
The simulated peer retains its profile across a pause. Its pooled sockets
belong to the retiring reactor, including any returned during shutdown.

A [document comparison](network-design-reference.md#g-linking-and-ongoing-account-synchronization)
can have passed the changed domain before queuing its next page. Retain
directed refresh demand through that gap using the same follow-up as an
active comparison. Restarting a partial sweep could starve later domains.

The [account session](network-design-reference.md#g-linking-and-ongoing-account-synchronization)
owns one bounded wait for a peer socket before the first Wake write. A
fixture-only retry would hide lost progress when an unchanged publication
otherwise waits ten seconds for reconciliation.
The publisher admits its startup snapshot on the first poll. Waiting for
the interval's initial tick can give competing document pulls the available
sockets. Simultaneous request and result publishers each need a real WakeAck
before an explicit fixture role pull. When two requesters share an owner,
[each pair qualifies independently](testing-feedback-loop.md#cold-fixture-preparation-versus-measured-progress).
Reference membership actions use the same two acknowledgements after the
final topology is ready. This preserves the real request and result paths
without spending the action deadline on an earlier route failure.
For selected-source receipts, [publish the signed Inventory](ai-coding-reliability.md#deterministic-stalls-and-recovery)
with the configured member proofs before the first Directory read. The role
exchange cannot establish which Inventory the receiver imported.
The periodic repair cadence and remote failure cooldown stay unchanged.

The [reference action fixture](ai-coding-reliability.md#connection-state-and-fixture-preconditions)
qualifies both executors before each admission. GroupControl can retire a
previously authenticated capability while the public effect is in flight.
Only a fresh authenticated observation can restore missing support.
When it does, the [Control owner](network-design-reference.md#g-linking-and-ongoing-account-synchronization)
must reconsider withheld requests for the selected executor even if no document
changed. Coalesce that work locally so recovery does not depend on UI polling.

## Keep first recovery within the active operation

A shared admission turn can briefly hide available session capacity. Let
group repair queue behind that turn within its peer deadline. For attachment
downloads, only new demand advances the first repair. Keep both bounds with
the [recovery budgets](performance-requirements.md#bound-recovery-after-scoped-changes).

## Preserve local admission deadlines during group recovery

A busy sibling can delay the first signed custody report for several
group backoff cycles even after History arrives. Use the session pool's
[bounded wait before the exact query](network-design-reference.md#d-group-creation-distribution-and-member-recovery)
so an available slot can serve the same turn without another exchange.

A peer deferred for local capacity can become eligible before an unrelated
failed-group sweep. Keep the earlier deadline on the existing recovery
worker and retain the member's own backoff. See the
[recovery budgets](performance-requirements.md#bound-recovery-after-scoped-changes).

## Scope new receipt bindings to the affected live selection

A fresh receipt binding can make one device pair's control visible.
Preserve unrelated live selections across that insertion. Replace or
retire authority conservatively across all views. Keep the serialized
history certificate unchanged. See the [selection contract](ARCHITECTURE.md)
and the [resource limits](performance-requirements.md).

## Limit background group history across retries

A small TCP window limits outstanding requests. Check that both leading
rows are candidates before taking the wrapper cache lock. A segmented
wrapper stays sequential and repairs missing parts within the current
exchange. Each write still needs a durable confirmation. A window alone
cannot bound a sequence of windows. The group control recovery worker shares a rolling allowance
across channels, recipients and post offices. It retains only admission
times. A refused history probe schedules its retry against both the probe
batch and the rows still needed on the interrupted page. Preserve
authenticated progress across a yield and keep foreground confirmation
independent. A worker can consume the next allowance while peers are
queued. Recheck the shared deadline before starting a group parked for
history. Preserve independent direct retries and new work.
If two workers pass preflight together, a refused middle page must
respect both the shared release and its existing page deadline. Only
the blocked continuation waits for the later time.
Arbitrary message age cannot prove a control or
parent is dispensable. When a dense run saturates the window,
reconnecting at each staggered page release can repeat setup for every
page. Combine nearby releases under the existing deadline only when the
order has room for more whole pages. Keep tail and probe deadlines exact. See the [mailbox budget](performance-requirements.md#participant-mailbox-and-dm-recovery).

For retries within one unchanged group, track clean direct turns and
completed relay rounds separately. A failed device must not force every
healthy device back through both paths. A new sweep, fresh group input,
membership change or expiry restores the original scope. This progress
can delay scheduling only. Keep numeric rotation independent of expiring
completion hints so a long outage or a large group cannot reset priority
to the first member. See [scoped retries](architecture/scheduled-work.md).

## Bound the round trips for existing mailbox copies

On an active publication, a client can check several previously selected
single-part wrappers on the same TCP connection before reading replies.
Read the terminal export cursor and selected ranks together for a ready
history upload. Keep the live authority checks around the read and each
network admission. Keep exact custody and canonical progress separate. See the
[mailbox exchange contract](network-design-reference.md#incremental-opaque-mailbox-synchronization).

On receive, carry a verified retained miss only with the exact body claim
acquired under the original cache and log guards. This closes the race with
a concurrent relay without retaining negative evidence across turns.

## Bound additional indexed relay capacity to ciphertext

Permit a dedicated office build to reserve more headroom for encrypted
mail without increasing event count, expiry, slack or the plaintext lease
limit. Keep the default unchanged. See the
[headless resource checks](performance-requirements.md#headless-post-office-nodes).

## Keep recovery priority with the interrupted publication

Once ordinary rows advance, a budgeted retry may remember the last ID that
went first. Reuse it only to choose order under the existing
[dispatch checks](network-design-reference.md#incremental-opaque-mailbox-synchronization).
Keep every custody answer on its original stream.

## Let relay-only delivery start crossing offices during publication

For a targeted send, publishing office-local history first delayed the only
copy that can reach another office. Use [route-aware mailbox ordering](network-design-reference.md#incremental-opaque-mailbox-synchronization)
within the existing worker. Dispatch a selected federated target ahead of
cold history without moving the canonical resume position. When the recipient registers directly at a
different office, [give its upload a bounded chance to finish](network-design-reference.md#c-relay-preference-failover-and-partitions)
even if a closer office confirms custody first. Extend this window only
from recent successful route evidence, never from a timeout penalty. In [federation](network/post-office-federation.md),
give one recent local mismatch an early turn without advancing the fair cursor.
Keep [scoped send status](features/bot-integrations.md#send-retry-and-inspect-acceptance)
separate from both local acceptance and post-office custody.

## Bound Linux browser partitions without extending deadlines

Four round-robin Chromium partitions left only 46 seconds for a group voice
journey previously measured at 53 seconds, with another case still queued.
Use five Linux partitions from the [shared CLI inventory](ci-maintenance.md)
and one worker per partition. Firefox uses two workers in its Linux job after
serial execution reached only 110 of 111 cases. Run at most 40 Firefox scenarios
per Linux process. Later navigations in a long run can consume most of a
two-login journey before its second chat view loads. Restart the browser
and Vite together between batches. Keep zero retries, the original job
deadlines and complete coverage and report collection.

## Share a verified group directory only within its publication

The [directory publisher](../crates/mesh-talk-core/src/node/account_documents/inventory.rs)
already reads the local body to preserve its signed floor. Reuse that check
for an identical publication and its activity summary while the exact
complete head remains current. A later pass must reopen the body to detect
damage. Keep [repair and read limits](performance-requirements.md) with the owner.

## Bound local admission retries for mandatory group inventory

Two consecutive authentication reservations could push the first inventory
page past the five-second wake window even after group access arrived. Allow
one additional early attempt on the existing directory cursor. Keep optional
pages, remote errors and sustained contention on their existing schedules.
See the [admission regression](ai-coding-reliability.md).

The document worker also preserves the cursor's one 250 ms retry when a
Directory inventory or Optional control or custody exchange closes before
the first reply. Applying the generic five-second delay here consumed the
entire mandatory wake window. Count the failure and retain the normal
cooldown for repeated closure. See the
[document retry rules](network-design-reference.md#person-presence-contract).

Repeated DM control closes can indicate a legacy device. Once that exact
sibling has completed GroupControl, copying the DM cooldown to channel
custody can suppress a supported exchange for five minutes. Keep the two
cooldowns independent for that sibling.

## Keep preference admission within the policy change window

A policy change clears the receiver's history cursor and digest. On that
fresh request, a concurrent archive invalidation could delay an independently
authorized preference through successive history retries. Send the
[preference frames](network-design-reference.md#g-linking-and-ongoing-account-synchronization)
before archive selection and keep the history retry budget unchanged.

When Appearance is enabled with History off, one local capacity rejection
could consume the entire five-second observation window. Give that peer one
500 ms retry on the existing history scheduler. Repeated pressure retains
the five-second delay. Ordinary history and remote failures keep their budgets.

Concurrent document transfers can occupy all peer sockets across that retry.
Let an Appearance-only V2 read wait once for an existing socket before
its first write, within the negotiation deadline. Reuse the Wake admission
owner. A Wake probing a legacy device shares one wait across the probe and
the permitted one-shot dial. See the
[sibling admission contract](network-design-reference.md#g-linking-and-ongoing-account-synchronization).

## Isolate delivery control scheduling state

Keep control-work keys, route snapshots, task ownership and retry completion
state in `node/delivery_runtime/delivery_control.rs`. The delivery runtime
continues to own network authorization, durable delivery and file transfer.
This boundary lets scheduling changes evolve without widening the transport or
storage interfaces. Core compilation is the minimum regression check for the
parent-child ownership contract.

## Centralize client compatibility guidance

Protocol capability failures use the stable `compatibility` command error and a
shared renderer reason model. Feature modules surface the same compatibility
notice with recovery actions appropriate to the operation. Account group
creation authenticates all targets once inside the core's shared deadline.
A missing route or an unanswered handshake cannot establish an old client.
Only an authenticated incompatible reply warrants version guidance. Never
attribute a batch failure to every selected account. Session observations
are advisory and successful creation clears them for the selected accounts.
The chat expiry scheduler removes observations after ten minutes even without
roster events. Replacing the local identity clears observations and notices.
New features must add their capability requirement to the shared model and provide an
explicit oldest-supported-client regression before blocking or downgrading an
operation. History paging rejection uses the same notice and update path, so
legacy peers receive upgrade guidance instead of an unexplained terminal state.

## Isolate session wire compatibility from reconciliation state

Keep versioned encoding, attachment tags, file request/response validation and
bounded `have` framing in `node/session/session_protocol.rs`. The session
module retains the reconciliation state machine and round orchestration. This
keeps wire compatibility changes local while preserving the existing node-local
API and strict decoding behavior.

## Pace empty attachment windows at the downloader

A peer with a valid offer can have no retained chunks in the requested
window. The participant receive worker may defer that peer after an empty
reply and a completed fallback with no progress. Keep only a bounded retry
deadline keyed by the file and peer, qualified by the revision, author,
retained count, file-specific demand, network and route. A fresh connection
may itself publish a recovery notice. Include the authenticated observation
of the selected endpoint made before the probe, preserving the original
demand and network generations. Other routes and later recoveries still
wake the worker. Continue to select eligible sources and check current
consent. Match current routing candidates to authors while traversing the
existing offer pages. Discard the matches at the end of the pass and keep
the usual membership, replica policy and post-dial authorization checks.

Keep the direct source's delay independent of short-lived
post-office custody. A large file can use both paths in one turn.
A waiting peer cannot block the office or acquire another attempt just
because the office is eligible. Explicit pulls bypass pacing. See the
[receive worker schedule](architecture/scheduled-work.md).

Commit an explicit decision and its file ticket together. The publication
generation still advances for every decision. Carry a matching download scan
forward without changing its position. A missing or older scan must still
cover outstanding preferences. A queue wake can preempt bulk work without
reopening unrelated source deadlines. The authored manifest scan observes
broad preferences through the existing file watch. Incoming decisions wake
the receiver and progress observers only.

## Bound replica repair to two distinct holders

The content source rotation tracks holder eligibility across retries. Drive
may read one adjacent segment ahead while the head is in flight. Only the
ordered verifier can advance the partial file. Dropping the repair drops
both requests. Compare only concurrent full segments after both authenticate.
Reserve a slower holder for a bounded number of verified advances and use it
immediately if the active set fails. Keep timing decisions local to the repair.
See [resumable repair](features/mesh-drive.md#resumable-repair).

## Checkpoint the ordered digest for replica retries

Foundation owns the in-memory stream checkpoint. Drive authenticates complete
frames against a tentative digest and restores the accepted prefix on any
segment failure. A checkpoint never replaces rechecking a saved partial file
or matching the final digest. See [resumable repair](features/mesh-drive.md#resumable-repair).

## Share only the durable part of repeated consent reads

Qualify the last manifest decision under the current participant owner and
the same committed database source. Never retain a combined authorization
result across network operations. Read the policy generation and latest
explicit action under one current owner guard per offer.
Revalidate the generation when replacing a publication.
Keep each database admission observable.
Retain one negative completion lookup for the exact manifest and committed
source. Recheck the source barrier and participant owner on every step.
Read a positive completion from the current unique signed control every time.
See [performance requirements](performance-requirements.md).

## Separate legacy custody migration from live holder checks

A complete journal revision with a signed head for every mapped observation
needs no further projection wake. Continue observing projections while any
row lacks a scope or complete head. Keep rotating repair independent and
validate current bytes on live observations. Coverage cannot grant custody.
The online writer publishes the signed observation before recording the
same event, holder and role in the compatibility journal. Its revision
invalidates live readers. Only changes lacking a signed publication can
restart migration. A holder report cannot fill a missing historical scope.
A holder report also leaves group membership, access publication and
directory contents unchanged. Track their scheduling inputs separately
from the live custody and display revisions. Group publication and
membership share the same document revision. Private device labels,
device information, calls, recall agreements, appearance preferences,
receipts, drafts and notes notify sync and interface readers without
reopening settled group documents. Public profile revisions, live device
proofs, policy and deadlines remain independent publication inputs.
Unknown document changes still wake all affected owners.
See [performance requirements](performance-requirements.md).

## Keep document locator batches private to account open

The media index can resolve a bounded page of filenames while the account
document store is unpublished. Each body still requires filesystem and
integrity checks. Restore history floors from the same verified bytes.
Live reads select again so replacements and damage remain observable.
See [performance requirements](performance-requirements.md).

## Share identity mechanisms while preserving application domains

Keep one compile-time identity profile per wire protocol. Foundation computes
the IDs and certificate input. Mesh Talk retains its existing prefixes and
rejects foreign certificates. Built-in services reuse the node's admission
and discovery paths. A valid signature or route alone cannot authorize a
resource. See [SDK ownership](architecture/sdk-business-boundary.md).

Bind the participant certificate to both keys of the authenticated session.
Capture a feature lease at dispatch for cancellable requests. Re-enabling
a service admits new requests without reviving old ones. Pass a
[read-only resource handle](architecture/module-boundaries.md#built-in-resource-services)
to each trusted consumer. Bind catalog subscriptions and page requests to
that same activation. Keep network and publication authority with the node.
Carry that activation through body retrieval and retries. A Drive transfer
also requires the host guard at publication, including after source fallback.

## Bound Drive custody by service and device

Keep two library slots. Serialize quota scans, reads, writes and removal per
authenticated device. Reserve outstanding upload suffixes across devices
before checking free space. Only a pre-body busy response permits automatic
retry. Keep the original transfer deadline and authorization checks.
See [standalone storage](features/mesh-drive.md#standalone-storage).

## Verify Drive byte streams independently of transport framing

Foundation checks declared length and SHA-256 across arbitrary splits, including
replayed prefixes. Drive owns framing, decryption and permission checks. The
office acknowledges custody only after the verified file is durably published.

## Bound local compiler memory across independent builds

Cargo jobs apply to one invocation. Independent target directories can still
run several multi-gigabyte compilers at once. Share two [compiler slots](development/build-retention.md#compiler-memory-budget)
per macOS user for managed builds. Tie each slot to the compiler lifetime
so cancelled jobs release capacity without manual recovery.

## Coordinate playback through durable chunk publication

When a signed download overlaps a [playback read](architecture/attachment-transfer.md),
share a bounded completion signal inside the node. The reader rechecks its own
offer and repository. Cancellation never transfers download ownership or
creates a preview receipt. Resource lists group copies inside one snapshot
and filter in discovery order before selecting a source.

## Share resource services across built-in features

Use the [built-in resource services](architecture/module-boundaries.md#built-in-resource-services)
for direct route eligibility, inbound probes, feature leases, catalog pages
and bounded content reads. Keep protocol versions, access grants, integrity
proofs and publication decisions with the feature. Drive can check a direct
link without constructing a forum session. Preserve the historical host guard,
network epoch and scope encoding. Only existing service requests drive work.

## Keep host authority across shared communication primitives

Use the [Foundation development interfaces](architecture/sdk-business-boundary.md#development-checkout-interfaces)
for connection admission, route observations, retry tokens, transient signals
and custody decisions. Host code selects the authorized endpoint and owns
durable completion. The browser shares header encoding and receive limits
without exporting private keys to WASM. Keep the reference codec for
independent wire checks.

## Share packed chunk progress across attachment receivers

Use Foundation Blob's bitmap operations for both single-source and parallel
range selection. Keep the existing low-bit-first bytes, authenticated digest
pages, staged writes and final publication in the [attachment owner](architecture/attachment-transfer.md).
A progress bit cannot authorize a chunk or replace whole-object verification.
The SDK sparse receiver needs a complete digest table, while this transport
verifies bounded pages independently. Pass each authenticated digest to
`BlobLayout::verify_chunk` for both live and staged ranges. Keep signed page
formats and whole-file publication checks in the host. Generate a checksum
only for legacy sources without a prior commitment. Verify every received
stream against its declared length and expected digest.

## Size range scratch by committed work

A fixed first-byte slot loses previously computed singleton summaries
when IDs share a prefix. Grow the [bounded scratch](performance-requirements.md#indexed-range-preparation-and-continuation)
only after successful nonterminal pages. Keep it local to the SQL lane.
Every hit still requires the full ID, live edges and the stored leaf.

## Charge range storage in the page transaction

Only the range builder inserts IDs and nodes. Every distinct ID adds an ID
row and a leaf. Each ID after the first also adds one branch. Use committed
lane progress to charge these rows once per page and retain the charge on
clear. A change in tree shape or a new writer must preserve the
[storage budget](performance-requirements.md#indexed-range-preparation-and-continuation)
and its row-count regression.

The selection writer also owns all inserts of selected IDs and receipt
IDs. Charge both tables once in the existing batch transaction. Count
successful inserts independently so a duplicate selection can still gain
a receipt. Keep the variable size of the resume cursor under its own rule.

## Reuse checked scope metadata within a committed source

A repository may reuse a history binding during network validation or
the last exact event-kind lookup for an unchanged conversation. Each
lookup checks the leased connection and committed version. Keep live
account, channel, policy and protocol checks with their respective owners.
For empty file windows, reuse the binding only between matching committed
source observations. Probe the requested range and capture a fresh cutoff
on every request. Check that cutoff and the live offer while capturing
participant authority. Keep separate checks immediately before and after
the send. Neither observation survives reopening the profile.

## Retain the pending child while advancing a repair scan

A repair page can encounter a run of wrappers already admitted locally.
Use the ordinary bounded retention check for unrelated entries, retry the
child and save one offset before yielding. Stop at the first uncertainty
or dependency. A transport-only hint cannot establish local retention.
The repair offset never advances the ordinary receipt cursor.

## Share the committed mailbox repair revision

Mailbox receipts and network authority use the same repair and source
revisions for a repository. Share the checked pair under the current
connection's committed source stamp. A receipt lookup does not require a
policy index. Display invalidation keeps its raw destructive revision
because it must also observe semantic compactions.

When a cold receipt uses that same database, check its publication barrier
before locking the log and read the required revisions and optional checkpoint
under one connection guard. Preserve separate failure handling, including
fatal errors from the optional lookup. Independent owners read separately.

Incoming repair and consent checks also use the repair component of this
pair. Classification writes still read both raw counters in the transaction.

## Check mailbox availability once per capability request

An extension probe answers a question about the current mailbox. Opening
and immediately validating an unused history view created a failure window
when the first delivery arrived between the two transactions. Use the
[mailbox policy owner](network-design-reference.md#incremental-opaque-mailbox-synchronization)
once per probe and qualify each later data request independently.

## Route sync frames before decoding optional probes

Both the opening request and subsequent sync frames use the same dispatcher.
The frozen tag narrows the set of handlers. A regular request, follow-up
or attachment must reach its normal decoder without speculative decoding
by unrelated history services. A live range can still serve a matching
custody probe. The selected handler owns full decoding and authorization.

## Reuse exact session progress only for duplicate writes

A session-only hint lives in TEMP. A MAIN pager stamp cannot detect its
replacement by another run on the same connection. Keep a bounded set of
successful comparisons per open receive cache. Invalidate it on ordinary
source writes or changes to the two TEMP progress tables. Give these tables
their own guarded write purpose so a durable cursor or wrapper save cannot
clear the comparisons. Retain the last validated page on overflow. Disperse
replacements across successive sweeps so one extra key cannot restart
the entire comparison pass. These hints have no authority over receipt,
consent, history or retransmission decisions.

## Keep intermediate Profile scan progress local

The background owner schedules its next bounded turn when it advances a
cursor or removes stale candidates. Publishing those writes as source changes
also wakes mailbox and expiry consumers and can immediately wake the scan
itself. Restrict intermediate commits to the job cursor, protected leaves
and candidates. Request changes, migration and publication keep ordinary
source notifications. Revalidate a completed negative result under the
database guard before skipping scan and apply. Preserve an unfinished
scan in the append transaction when the previous revision matches and
neither the new event nor any direct parent is a Profile. The scan inputs
are unchanged, so an unrelated message need not restart candidate collection.
Require a fresh token and use the current domain size for the deletion gate.

## Bound reception cleanup by the committed retirement cursor

The fixed consumers own their acknowledgements. The reception stream owns
metadata reclamation. Keep their cursors separate so interrupted cleanup can
continue and a settled retry can skip the permanent replay index. Use the
existing account and sequence index for both ordered readers. See the
[storage contract](ARCHITECTURE.md#storage-replay-and-query-budgets).

## Separate selection retirement progress from pending work

Admission yields after any reclamation page, including the final page.
Local maintenance continues only for unresolved work. The selection owner
checks both scratch schemas inside the cleanup transaction and notifies
after releasing the connection. The profile maintenance owner uses that
cleanup result directly. Its existing subscription retains later retirements
even when the completed turn saw an empty queue.
A failed cleanup can roll back its own
retirement marker, so try marking the same owned view once without deleting
rows. Reopening the runtime reconstructs scratch if the database is faulted.

## Qualify a retained selection once per independent checkout

An exact reuse result already verifies readiness, current authority and the
source cut. Return that view directly from the session helper. Preserve the
separate checks before export and after any wait. On an exact history
checkout, the upload check includes the participant and the captured
logical order. Construct the local owner before that check. A resumed
upload uses the repository view's own binding. Compare it after live
validation and before rebuilding the cutoff, capabilities or fingerprint.
Read the replacement and its current order together on change. Keep the
existing check after restoring a changed selection.
File availability checks one bounded window against the captured cutoff.
An empty raw range under an unchanged committed source can return all
slots unavailable after live admission and session validation. Skip building
or parking a selection only for that case. A possible match uses normal
outgoing membership. A body export lets the next same-file window prefer
that normal path. Keep the result local to the request. Validate retention in fixed pages
inside the selection transaction. An exact upload lookup may combine the
live selection and outgoing checks under the same guard. Never carry a
scratch result across a new request, even with unchanged MAIN. See the
[performance requirements](performance-requirements.md) for regression tests.

## Admit a retained body under its header cursor

Use the repository's live header row for allocation checks and the body
copy. Direct and ranked exports share the byte limits and leave an oversized
next row pending. A clock-ordered body page can reuse its own selected
headers through that cursor only. Keep the existing source, selection,
visibility and content checks. No header survives the read as authority.

## Separate contact work from inventory pagination

Account maintenance owns two independent [contact scans](performance-requirements.md#account-contact-reconciliation).
Only changed inputs, outstanding pages, retries and periodic repair require
contact work. Keep these observations in the worker and retain durable receipts
for recovery across restarts.

Within each repair page, compare accepted revisions and signed heads with
the exact scoped receipts in batches. Recheck pending heads under their
existing commit locks. Discard page observations after the turn.

## Bound account document recovery by key order

Use the existing ordered metadata and incomplete-key indexes for draft,
receipt, customization, avatar, group inventory and public profile pages.
Local group maintenance and listing also use the inventory range. Exclude
local groups before copying metadata. Each of these domains occupies one
key variant. Its exclusive upper bound is the first key of the following
variant. Recheck these bounds when changing key order. Directory and group
control each span disjoint variants and retain scope filtering across gaps.
See [recovery budgets](performance-requirements.md#bound-recovery-after-scoped-changes).

## Reuse complete linked receipt scans

Broad recovery wakes can repeat a full read of unchanged receipts. The
[receipt owner](../frontend/src/lib/linkedDevices/readReceipts.ts) checks History
consent and requests one metadata item on recovery when a completed
digest is available. A miss consumes that item and follows its cursor at
normal page size. It can skip further pages only after
observing the same complete domain digest throughout a prior scan in this
session. Local publication independently remembers the immutable ledger
snapshot it fully drained. Replacement, interrupted work and consent changes
still require reconciliation. Applying a remote page synchronously replaces
the ledger. Keep one immutable reference to the initial ledger while
the scan yields between batches. Reconcile existing entries when the scan
ends or a read fails, subject to current consent. New local reads can still
publish while existing entries wait for coverage by later pages.
See the [receipt budgets](performance-requirements.md#bound-recovery-after-scoped-changes).

## Reuse the signed avatar during publication preparation

The avatar owner already reconstructs the signed projection on reopen
and update. Compare its revision and bytes before signing again. Keep
[per-recipient event checks](performance-requirements.md#participant-mailbox-and-dm-recovery)
independent because a matching projection alone cannot authorize redelivery.

## Reuse contact history query plans

Contact expiry needs only existence across the sent, received and file-card
stores. Probe their composite key with a bounded set of [statement shapes](performance-requirements.md).
Keep expiry results local to each read so newly committed history protects
a contact immediately and unavailable metadata still fails closed.
Desktop roster classification excludes already established history and
deleted accounts before deriving legacy device pairs. Those exclusions
belong to this observation only. Keep unknown offline peers eligible.
Apply the same rule to committed call history before deriving either
account or legacy transcript keys. Attribute each batch to its host call
site using the existing [diagnostic labels](ARCHITECTURE.md#operational-logging-and-diagnostic-exports).

For large desktop rosters, use a complete, bounded sample of conversation
prefixes from the current profile to rule out absent account or legacy
conversations. Check possible matches exactly and verify the committed
source before accepting any exclusions. A full sample or a racing commit
requires an exact lookup. Discard the sample after use. See the [limits](performance-requirements.md#local-storage-under-mixed-load).

A signed phone directory page already has its candidate devices. Query
history only for their distinct accounts beyond the cursor, excluding
hidden and restored accounts. Try current roster proofs for the first
64 accounts and one continuation candidate before checking history.
Resolve missing rows within that batch before expanding any later accounts.
Reuse verified legacy device bindings only within this signed page request.
Roster heartbeats can repeat the same sparse directory. The listener may
remember only absent transcript keys, subject to the [bounded source
check](performance-requirements.md#local-storage-under-mixed-load).
For a synchronous page, verify negative batches from one observation
together before returning any rows. For a long run of cold misses, the
page may exclude absent keys using a complete bounded set of conversation
IDs. When another writer advances the source, an identical complete set
can requalify those exclusions for this page only. This avoids replaying
thousands of candidates on unrelated writes. Discard the set at the end
of selection. A saturated sample or possible match requires an exact lookup.
Discard an unverified page and retry once with normal per-batch checks.
Keep the selection free of external effects.
Keep call results, positive transcript matches and contact decisions local
to each batch. Desktop eligibility and phone presence grants retain fresh
index probes.
Keep all devices for fallback if a proof fails. A committed call also
qualifies its account for this observation. Recheck the current grant
and require a valid identity proof before disclosure.

For hidden-contact snapshots, overlay the authenticated personal account index
on the owner's saved policy. Only personal controls can override a local row.
The roster still enumerates durable routes for offline contacts and checks
history for expiry. Neither read belongs in the visibility overlay.

## Reject redundant relay decisions before loading a group offer

After checking the signed file decision and peer binding, compare the
recipient sequence in the existing consent store. An equal or older relay
decision cannot change the selection. A newer candidate still needs current
offer eligibility and a transactional sequence check. A direct reply can
supersede an observation at the same sequence. Keep mailbox acknowledgement
independent of this filter. See [ordinary file custody](network-design-reference.md#ordinary-file-custody).

## Share the consent publication check during group file discovery

Walk authored manifest IDs in transcript order. Resolve up to 16 event
headers together and match by exact ID, since the repository can return
an unordered subset. On batch failure resume point reads in order. Drop
the remaining hints whenever admission stops.

Private send completion updates the file progress stream. Keep the group
discovery generation unchanged because retiring a private destination and
reclaiming its private snapshot leave group offers and replicas intact.

Group file discovery checks the durable consent source once for up to 16
manifest and recipient pairs. Only adjacent manifests from the same group
and sender can share a page. Match the pending devices again at consumption.
Keep signed decisions and errors specific to each pair. Batch historical
dispatch checks for open pairs on the same page, matching the file, manifest,
both recipient keys and exact demand. Drop these hints with the admission pass.
Mailbox replay already knows the peer. Use that device and the
exact event ID to validate a decision even when other recipients have replied
to the same offer. A discovery result may enqueue work but cannot authorize a
network transfer. The transfer owner checks the latest consent, membership
and source again. Preserve the periodic repair for missed wakes.

Read the attachment policy and any earlier signed consent under one checked
participant connection. Reject a different database or owner generation.
Check the publication barrier before taking the database guard and retain
the independent generation check when committing a new decision.

For outgoing consent controls, reuse a membership projection only within one
synchronous page and only when the next manifest independently proves the same
current channel source. A sender or channel ID alone cannot establish this.
Never carry that projection into a transfer attempt or past a network wait.
Read the local suppression and recall marks with the offer's visibility
under the same profile guard. A withdrawn offer needs no state restoration.
On a page miss, capture the reducer rows while the visible local offer still
holds that guard. Restore members after release. If the publication changes
before the final check, schedule recovery and discard the result.

## Bind published membership rows to the publication revision

The checkpoint owner captures both bounded reducer rows under the same
account and exact source check as the publication. Release the connection
before decoding or paging members and revalidate before returning. Independent
loads retain their own revision lookup. See the
[membership read budget](performance-requirements.md#current-channel-membership-reads).

## Check authority facts at the point of use

When qualifying devices for shared groups, batch the local account check
across a bounded page. Each group still needs its own live source revision.
A stale checkpoint ends the page before repair. Match both device keys
without calling arbitrary code under the database guard. See the
[membership budget](performance-requirements.md#current-channel-membership-reads).

Use one current source check for each scalar answer or page. Recheck
independently after a yield. Seek historical grants through the existing
account index and request another page only when a successor exists.
Keep membership changes authoritative without retaining a permission cache
across calls. See the [query budgets](performance-requirements.md#preserve-interactive-send-and-receive-capacity).

## Reuse only complete receive selections

A row lookahead alone cannot prove that every eligible item fit the byte
budget. Rotate the attempted prefix when the next item needs a fresh turn.
For complete pages, keep the first eight exact requests until the source
changes. Serve excess requests normally so a ninth conversation cannot
evict the entire working set on each pass. See the
[receive budgets](performance-requirements.md#preserve-interactive-send-and-receive-capacity).

## Let the owner of missing input release a receive retry

Several quiet mailboxes can revisit the same retained DM page. Keep bounded
negative hints with the local session owner. Release them on either relevant
chain commit, recheck the peer binding and retain every pending event until
normal acceptance. For a confirmed empty attachment source, cap the delay at
the receiver's idle repair interval. Keep explicit demand and changed sources
immediately eligible. See [receive budgets](performance-requirements.md)
and the [worker schedule](architecture/scheduled-work.md).

## Check receiver queues before starting empty transactions

For a fresh group message callback, use [indexed queue checks](performance-requirements.md#attachment-receive-discovery)
to skip an empty receive turn. A missing scheduler entry alone cannot rule
out recalls, retry chains, history or an uncommitted terminal. Never carry
this observation across wakes or delete work that arrived after it.

## Check channel presentation ranks together

The checkpoint owner reads control and replica ranks under one current
source check. Run a fixed set of indexed seeks in one statement so every
rank uses the same SQLite snapshot and WAL read lock. Keep their values
separate so replica activity cannot change the control stamp. Revalidate
at publication and retain no result across
calls. See the [read budget](performance-requirements.md#channel-presentation-ranks).

A local presentation hit may also satisfy the adjacent scheduling check
when its projection covers the current log. Keep the separate checks across
canonical installation, and leave any queued receiver work with its owner.

## Save channel predicate progress only when replay needs to resume

A channel checkpoint reduction owns the answers for one event. Stage bounded
predicate progress until the decision suspends, then save it atomically under
the same source and event checks. A successful checkpoint retires its decision
without writing disposable answers. An interruption may repeat this bounded
turn. The published checkpoint and the retained event log remain authoritative.

## Read settled group operation inputs in projection order

Use the existing paired source and destructive revisions. Read file headers,
local suppression and recall marks once per owner for the selected result
page. Batch the indexed mark predicates into one statement per owner.
Preserve each event position even when its header is missing.
The caller still compares inputs across materialization and verifies the
published head. When a full read is due, stream the authenticated bytes of
an exact verified ordinary or legacy head through the existing length and
content checks. Reuse its known projection only after that read succeeds.
This bounds temporary memory without extending the repair deadline or
changing the durable format. See [performance requirements](performance-requirements.md).

## Separate file checks from full group operation verification

Reading a large unchanged group operation document at every idle repair
scales with history size. Keep the five-minute file check for a verified
ordinary own head. After a stable verified read, reuse only its file
observation until a change or the fixed thirty-minute integrity deadline.
This trades later background detection of damage with identical file
metadata for fewer idle reads. Direct consumers still verify the bytes.
See [performance requirements](performance-requirements.md).

## Select pending group operations from the installed journal

Keep an ordered set of unfinished operation IDs beside the journal entries.
Rebuild it during replay and update it on installation after successful append.
Source selection and executor priority use the set. Pending list reads also
include lookup records and committed leaves that may still owe local cleanup.
Index those leaves separately and check their document state after releasing
the journal. They consume no execution slots. Publication evidence and
incomplete file copies can outlive an operation and keep their own selection.

Use the installed legacy parent links to select departure requests and
results. An empty set of links needs no journal entry reads. The publisher
still checks the signed head and repairs it when required.

## Coalesce account-channel invalidations before observing state

The timed maintenance owner reconciles current state for all trigger types.
Use [one observation per queued burst](architecture/scheduled-work.md) and preserve
notifications produced while it runs. Bound repeated observations with a
fixed 500 ms follow-up window capped by the existing repair deadline.
An unchanged input still costs a storage read before the semantic check.
This does not apply to consumers
that need each channel identity or to event-only progress drivers.

## Share scope checks only inside a bounded database read

For a bounded receipt prefix, resolve the rowid with the stored conversation
and use it only after a live retirement check under that guard. A supplied
header can describe the slice but cannot authorize a stored row.
Ranked selection can use the joined BLOB location for that same read.
The bounded header cache may exclude a static receipt marker for the same
committed source. A matching marker still requires the full parser.

For account-group evidence, reuse an active scope only while the profile
connection excludes retirement. Recheck it on the next page. For direct
attachment offers, check both sources of group evidence on the same profile
connection. Neither shortcut authorizes a transfer. See the
[scope read limits](performance-requirements.md#group-evidence-and-direct-offer-reads).

Custody migration uses the same page limit for mixed groups. Treat a page as
selection only. A migration write still checks the event scope live and
reconsiders a concurrent change to the stored observation.

For group repair, read local held peers for up to 16 message keys together.
Consume each set only under the same custody revision. Keep signed observations
and replica policy live per row. See [repair budgets](performance-requirements.md#preserve-interactive-send-and-receive-capacity).

## Scope file discovery to one recovery pass

Observe the account cursor and the participant commit index under the same
read guard. A catch-up pass can share an exhausted result only while visiting
its selected conversations. A full page preserves the next discovery turn.
Live calls and the next pass start fresh. Per-conversation ownership checks,
rotation and the post-pull scheduling check remain independent.

## Resume pending attachment pulls when a direct route recovers

A participant can stay visible while a direct path fails and returns at the
same address. Let the [receive worker](architecture/scheduled-work.md#choose-an-existing-owner)
observe the roster's rate-limited recovery signal independently of DM delivery.
Keep the existing permission checks and sparse repair for unchanged routes.
A route change earns an immediate inspection. When that inspection covers
the pending download page and eligible sources, retain the original repair
deadline across the interruption. Repeated endpoint changes previously
restarted three-second retries for unrelated blocked downloads. When a
page could not cover a returning sender, bring one retry forward and keep
the next backoff interval intact.

## Preserve mailbox progress across isolated session-only controls

One volatile classification previously invalidated a whole receive cursor at
restart. The [signed receipt](network-design-reference.md#incremental-opaque-mailbox-synchronization)
can identify up to 64 such wrappers for fresh classification before new arrivals.
Keep the existing full recovery path when this list cannot prove complete coverage.
A temporary read error leaves the original checkpoint eligible for the next attempt.

Keep a first empty probe of a never-created or fully retired receive
mailbox in bounded runtime memory. A durable slot would displace real
progress without saving any replay work. Keep the full generation for
remote validation and resume normal admission on arrival or reset.

Three rotating receive scopes evict each other from two active positions.
Keep a small FIFO of settled cursors when displacing an idle owner. Recheck
the exact scope, runtime and revisions before the next remote delta. Leave
partial or pending work with its existing recovery path. The
[receive limits](performance-requirements.md) keep concurrency unchanged.

Separate checkpoint writes from wrapper updates. A guarded checkpoint
commit can keep exact wrapper hits and misses warm without weakening
the MAIN change check for any intervening writer. See the
[mailbox contract](network-design-reference.md#incremental-opaque-mailbox-synchronization).

## Keep mailbox request preparation expiry local

A background mailbox drain can spend its remaining idle allowance acquiring
a lease, loading or saving a checkpoint, selecting controls or checking
local state before a first or retry body GET. Defer that
work locally without cooling the relay. Recheck the deadline before resuming
a suspended drain. Charge a late scheduler yield locally only if it began
with time remaining. Preserve the deadline for a sent query and the fairness
cap for productive drains. See the [diagnostic contract](ARCHITECTURE.md#operational-logging-and-diagnostic-exports).

## Share the raw source of group control selections

Compute the conversation revision, event kind revisions, logical order and
destructive revision together. Group access and directory publication visit
the same sorted slice in separate passes. A single slot evicts every group
before the second pass can reuse it. Keep up to 16 complete observations
for one committed database source per open repository. Select each view's
own control kinds and read its receipt under the same guard when the two
owners share a connection. Release separate connections in sequence.
Keep the existing fallback key for incomplete orders or indexes, and check
the current source again before publication. The node can remember a
successfully validated authorization schema until the SQLite schema version
changes. See [group evidence](performance-requirements.md#group-evidence-and-direct-offer-reads).

## Resolve group inventory names by account

Preserve the selected device order and its independently verified bindings.
Group inventory reads descriptive headers for distinct accounts in bounded
pages, then applies device-specific fallback after releasing the profile
guard. Only SQL text survives a publication. No cached name can mask an
account change, missing profile or storage failure.
See [performance requirements](performance-requirements.md).

## Share the participant database during background Profile selection

A full query page can monopolize the shared connection while mailbox work
is waiting. Use a smaller [background scan budget](performance-requirements.md)
and resume the persisted selection on the existing maintenance turn.
Keep the final verified deletion atomic.

A stale completed selection with enough staged candidates for the count
gate can still be too small to reclaim anything. Before rebuilding, bound
the largest possible recovery by the current size of every requested
conversation. Use this proof only to postpone background work. Preserve
the stale token fence, request cutoffs and explicit compaction path.
See the [scan budget](performance-requirements.md).

## Qualify participant point reads in the query

Range nodes can grow after preparation and scratch views can retire
independently of committed history. Read each current charge or membership
through the live owner row. Keep checkout admission separate because a
caller may use the view before any point read. See the
[participant read budget](performance-requirements.md).

## Check parked range progress on checkout

For a scalar fingerprint response, the existing projection cache can
select one candidate per principal, conversation and direction. Return a
miss immediately when that scope has no candidate. Test a candidate's
stamp after releasing the cache lock. Only a matching live stamp can
return that answer. A validated finite view returns its own metadata. Its
captured stamp can skip redundant admission when the cache already has
that exact entry. Eviction during this check can only lose a warming opportunity.
Independent selection checkout still brackets its
participant check with two stamps because it can span an append.

Ordinary range repair checks out a candidate by scope. Keep the captured
metadata on the view and omit the unused second history stamp at parking.
Checkout reacquires the compaction lease and rechecks live authority.
Classify the owned selection before computing a current history stamp.
An incomplete range or active ordered repair continues its captured prefix.
Only completed answers need the current cutoff for independent reuse.
For the same scope, stamp and repository binding, a late unfinished return
preserves a parked complete source when it has no snapshot, checkpoint or
receiver work that only the returning selection owns.
The recent-history responder returns its selection after sending the last
ready page. A pooled connection owns outstanding cursors, not idle indexes.
Legacy preparation still requires an exact stamp at admission. See the
[participant preparation budget](performance-requirements.md).

## Defer duplex consent checks until offers exist

Discover file offer identifiers before building the consent context in a
duplex exchange. Check that context before using hints and again before
remembering results. Prepare only the prefix before the next possible
confirmation probe. Check the current producer again when that offer reaches
the front. A pending prefix cannot authorize a send or renew a confirmation.
An observed history publication can certify an empty
round, so its context still covers identity discovery.

## Disperse history wrapper replacements by page

An ordered sweep one page larger than the authenticated mapping cache
can evict the next page on every admission. Replace consecutive slots in
groups of one lookup page and alternate halves of the existing allocation.
An authenticated hit removed before a storage lookup can split a dense
run. For seven to sixteen cold keys, classify the endpoints once within
the query. Keep the dense lookup off the last index leaf. For a gap of
at most one page, try positions relative to both ends. For alternating
uploads, require a matching second position as well as the expected
span before using a stride of two. Verify each predicted key and fall
back to the unique index in the same snapshot. Longer gaps and reversed
pages skip the row predictions. The extra VM steps trade against fewer
scattered index pages. No cached mapping
authorizes an upload or proves custody. See the
[read budget](performance-requirements.md).

## Keep unchanged wrapper mappings warm during mailbox progress

One mailbox can make progress between two reads of another mailbox's
mapping page. Separate checkpoint, retained binding and wrapper writes
under the profile connection guard. Only the wrapper writer can change
mappings. It forgets the target and all displaced keys before mutation.
Carry other hits and misses past a successful commit only if the previous
stamp still matches. See the [writer rules](network-design-reference.md#incremental-opaque-mailbox-synchronization).

## Preserve confirmed mailbox keys across overflow

Retire one dispersed group of 128 keys when the open profile reaches
4,096 retained hint confirmations and another key arrives. Clearing the
set or retiring the next page in scan order can force every mailbox to
repeat SQL preflights. If a mixed page crosses the limit, retain its
previously confirmed keys through that rotation as well. Only successful preflights or committed writes
admit keys. Charge a retained page once inside its write transaction.
Keep input order for the prefix that fits and charge only successful new
bindings. Publication barriers and inner retention checks still apply.
A mapping can outlive its event. Resolve each mapping only as the shared
log validates the consecutive prefix. Release the mapping guard before
consulting a separate log owner.
See the [receive cache budget](performance-requirements.md).

## Resolve selected recall identity once

Keep logical IDs and verified alias selection in the file identity owner.
The recall owner checks each deduplicated target against current recall and
account evidence. No alias result survives the lookup. See the
[read budget](performance-requirements.md#selected-message-recall).

## Keep repeated consent scans within the existing budget

Keep the first eight offer identities for each of at most 16 authors under
the file book's existing revision checks. Only a short first page proves
completeness. A one-row availability check can still walk every offer
in the account when the planner chooses ordinal order. Use the existing
file or author index for single-filter pages and bind the cursor and limit
without recompiling. Keep both access paths available for a combined
filter so an absent author can skip unrelated aliases of the same file.
Retain account checks and current row decoding on every lookup. See the [offer query limits](performance-requirements.md).

Qualify the optional exact event and read the bounded
canonical manifest in one statement under the owner check. Then
release the connection before scalar decoding and integrity checks.
When reusing an authenticated group offer after completion handling, check
its current event scope in that same read if the log shares this database.
An independent or legacy log must consult its own reader. Release the log
before decoding the manifest.

Read the discovery cursor and its bounded offer page on one connection
when the participant incarnation and profile match. Keep a separate
position check for every move. A migration or independent profile retains
its own file book check.

Mailbox growth can affect custody of a confirmed control. It cannot publish
a pending local decision. Keep the original expiry for unpublished pending
offers across appends while the local producer and mailbox binding match.
For an established mailbox that advances, probe the exact previously
confirmed wrapper before reopening the local offer. A positive HAVE can
advance only that offer's remote observation. Keep the original five-minute
local check deadline. A missing wrapper requires a live signed selection
before upload.

An unchanged mailbox needs less frequent repair after repeated confirmation
of the same encrypted attachment decision. Only a full local selection
followed by a positive durable HAVE can extend the next check. Keep the
first five-minute check, cap the interval at 30 minutes and reset it on
changes. Plain files can depend on the filesystem. They and pending decisions
keep the short interval. See the [mailbox scheduling contract](network-design-reference.md#incremental-opaque-mailbox-synchronization).

A burst of appends can wake the same receiver every second. After a
positive recheck, coalesce repeated probes of that exact control for
30 seconds on watch deltas only. Track observations separately so a full
drain can still detect a loss. Keep the first probe, changed local work,
incoming messages and destructive mailbox changes immediate.

Avoid serial round trips for consecutive confirmed offers at the end
of a guarded TCP drain. Use the existing ordered HAVE frames, bounded
by the eight-offer page. Keep selection live per send and share one
final local observation after all replies match. An interrupted window
leaves every offer due. See the [network contract](network-design-reference.md).

Use dispersed eviction ranks when confirmed offers fill the quiet consent
cache. A fixed-order sweep just beyond FIFO capacity can otherwise discard
each next offer before reuse. Keep the same expiry and authorization fences.
Read indexed legacy membership facts in guarded pages of at most eight
lifetimes, releasing the profile connection between pages. Revalidate
the account and required publication on the last page, even for an empty
group. Share its entry source check only with unchanged committed evidence
on the same connection. See the
[membership read budget](performance-requirements.md#current-channel-membership-reads)
and the [network contract](network-design-reference.md).

## Keep local admission denial out of relay health

A local privacy change can invalidate an in-flight relay exchange while
another destination still needs that relay. Classify the obsolete channel
as a stale local view. Keep remote failures on the existing cooldown and
require fresh authorization before retrying. See the
[delivery owner](../crates/mesh-talk-core/src/node/delivery_runtime.rs).

## Finish slow federation batches at mailbox boundaries

Reserve time for acknowledgement before starting more work. Route the
remaining mail through the existing [paced continuation](network/post-office-federation.md#unchanged-federation-refreshes)
without certifying convergence or extending the round deadline.

## Isolate small-group recipients during live relay publication

For a small group, use [staggered publication](performance-requirements.md#preserve-interactive-send-and-receive-capacity)
so one stalled or disconnected mailbox cannot suppress all later recipients.
Prefer members with fresh presence while preserving offline custody attempts.
Retain the existing large-group, file and control paths. Each successful
office confirmation still applies only to its own wrapper. Give overlapping
sends for one member a bounded turn before dialing. Simultaneous publications
can exhaust both office choices while the previous upload lease is active.
Keep the wait on the original send so cancellation cannot start a later dial.

## Federation retries separate route and local pressure

One failed address must not increase the delay of a later local retry on a
healthy alternate. Keep address failures per route and local deferrals per
peer. A full or deferred exchange leaves reconciliation pending. Preserve
both local failure and continuation histories across alternating outcomes
until a successful batch drains the edge. See the
[relay budgets](network-design-reference.md) and the
[federation scheduler](../crates/mesh-talk-core/src/bin/mesh-talk-node/federation_runtime.rs).

## Single-choice menus follow the app theme

Use AppSelect for desktop single-choice fields. Keep the labeled select as the
form control and render its options in a themed menu while open. Arrow keys
move focus, activation commits once, and Escape returns to the field without
dismissing its parent. Editable search suggestions keep their own combobox
behavior. The standalone phone client styles customizable selects where
supported and otherwise uses the platform picker.

## Keep private Markdown notes separate from chat retention

Desktop Notes use the encrypted account document owner under History consent.
One signed record per note and writing device retains divergent offline edits.
Resolve only versions observed by the editor, including deletion markers.
Verify to view applies per note. Reuse the desktop identity check on every
open and keep unverified document reads free of protected text.
Explicit sharing submits a text snapshot to a selected account. See
[private notes](architecture/multi-device-sync-design.md#desktop-private-notes).

## Keep desktop build inputs in source archives

The default Git archive must include the desktop help catalog and topics,
build retention wrapper, Tauri icon hook and macOS bundle verifier. Keep
unrelated development guides and automation excluded. Exercise archive
membership in the [repository hygiene tests](../scripts/diagnostics/repository-hygiene.test.mjs)
when a build introduces another input outside the application directories.

## Share decrypted pages across participant recovery work

Use the participant MAIN pager for interleaved retained hints, ordered
history and consent lookups. Grow it on demand under the
[participant budget](performance-requirements.md), leaving relay, staging
and scratch budgets independent. Recheck physical reads and retained memory
when the working set changes. This keeps row freshness with SQLite.

## Use federation for cross-site post offices

A managed office serves its directory and federated exchanges through its
own authenticated listener. Route to a pinned peer or an approved network
member using signed discovery. Do not expose another office through a
local TCP proxy. A client preference selects among reachable offices and
grants no forwarding authority. Verify both directions and consented file
bytes with the [four-machine rig](../scripts/e2e/four-machine-tailnet.py).

## Keep cross-app selection separate from chat drafts

A nonactivating AppKit panel owns external selection and translation at the
source pointer. Never restore the main window or route external text through
the chat composer. Opening the panel or changing the service or target
requests one translation using the displayed service, including Google or AI.
Selection gestures, typing and settings refreshes never trigger uploads.
Handle Select All from keyboard and active-app menu events. A Command-assisted
selection change or late key release requires a verified full range. Retry an
empty explicit selection once. Passive drag reads never block newer gestures.
Composer and history selection buttons share the current desktop icon with
the native selection overlay. Keep it separate from optional in-app brand
artwork and use the classic icon when no desktop image is supplied.
All cross-app icon offers use the same placement rule. Keep a clear icon
stationary and prefer the closest unobstructed position off the selected
line on the same display. Check nearby window bounds off the main thread
on presentation and once more after 300 ms for late toolbars. Ignore stale
geometry and preserve the original selection anchor. Never depend on an
app identifier, window title or screen capture for placement.
An external Copy shortcut or menu item can offer the same icon after one
pasteboard revision change. Check only metadata before a click. Allow one
retry for ordinary copies and a second for remote terminal delivery, with
no idle polling. A newer write cancels the offer. Only a matching source
selection can enable replacement. Treat Control-C and Return as possible
copies only after a recent drag in a supported terminal. These gestures
never inject input and their results are copy-only.
In Rex, show the icon on drag even without an accessible selection. On
click, show the panel before waiting for the terminal and translate the
accessible selection or a bounded range between two verified visible cells.
When a Rex drag ends on empty cells, probe horizontally toward the other
endpoint on the same row only. Keep exact multi-line ranges and never scan
outside the drag or use a neighboring row.
Require review for unmatched clipboard text. Never read the full buffer
as a fallback. Record the clipboard revision at drag end to cover writes
that precede the key notification.
Only a direct Rex drag matching a visible single-line Codex prompt or
its suffix may offer an explicit edit. Bind the focused element, window,
row, selection and original text. Resolve a highlight to an end caret
before deleting. Recheck the expected row after each edit and after paste.
Retry observations only. Never send Return or replay a write. Prompt and
model markers are heuristics, so unmatched layouts stay copy-only.
History selections belong to the active conversation and offer copy only.
Prefer the last selected character for keyboard actions. A field-wide
rectangle can describe the container, so use its leading edge as fallback. Never probe by copying text.
The Rust translation preferences store the last selection service separately
from chat policy per device profile. Use the active Mesh Talk popover colors.
Option-click previews locally and leaves the preference unchanged. Only an explicit replacement action may write back to the editor. Use one bounded selection ticket and
revalidate the source before replacement. Never poll the clipboard or type
into the current foreground application. See [settings](features/settings.md#desktop-chat-translation).

## Guide device permissions at the point of use

Read system permissions on demand and on return to the visible permission
view. Visible device controls share one observation and discard it when the
last control closes. Keep one primary action per permission and reveal manual
recovery on failure. Notification review uses the existing notification owner.
Keep Settings rows action-oriented with Enable and Manage. Try the native
screen request once per visit before offering explicit settings recovery.
Keep gesture instructions inside the native Settings pane. Present one
Accessibility action and search destination for selection and remote input.
Check event posting independently and surface an input failure on that row.
Suppress input drag when Accessibility is already trusted.
Only a packaged Mac app offers a bundle drag for Screen Recording and
Accessibility, including remote input. Arm the same guide before native prompts and on explicit
settings navigation. Track only the foreground Settings window geometry,
with no additional permission request. Opening settings or completing a drag grants nothing.
Keep media capture, linked-device approval and input authorization separate.
Use the Permissions category for machine access. Guide settings switches
without a drag target for media, photos and notifications. Confirm each
grant with its platform owner before notifying visible views to refresh.
Dismiss cross-app selection before guiding Accessibility, including WeChat
and quick replacement. A stale entry can be reset only after the explicit
replace action scoped to the current bundle and service. Never reset on drop.
An upward drag from the labelled replacement control explicitly starts
replacement. Continue with the same held gesture only on success. Ordinary
row drags never reset access. Stay in the open Accessibility
pane after reset, without issuing another prompt to open it. Wait for
stable Settings bounds before presenting the guide, with a bounded fallback.
A reset does not grant access or resume the original action.
See [platform permissions](operations/platform-permissions.md).

## Keep mobile identity independent of gateway location

Keep the installed origin stable and authenticate changing routes separately.
Scope a directory revision to the computer that answered the challenge.
Re-fetch on owner changes even if two computers have the same content digest.
Keep the paired client and independent offices as the text path. See
[mobile architecture decisions](requirements/mobile-architecture-decisions.md) for the
earlier full browser node, alternatives and evidence needed to revisit them.

## Build one PWA protocol layout

Copy browser protocol modules directly from the shared package into the
installed scope. Require the generated Rust binding for both development
and production. Packaging tests may supply fixture bytes through the same
path. Use the real binding for [browser conformance](architecture/shared-client-office-architecture.md#building-and-testing-the-browser).

## Bound native live signaling to one transit office

Use authenticated federation presence to select an adjacent destination or
one intermediate office. Require distinct direct source and destination
neighbors at transit. Preserve the ingress deadline and turn the request
into a terminal frame before forwarding it. Reuse the existing route cache,
concurrency limits and receive leases without new timers or mailbox writes.
See [call deployment](network/post-office-federation.md#one-to-one-call-deployment).

## Coalesce participant recovery across short cross-network gaps

Use the [public presence windows](network-design-reference.md#person-presence-contract)
to decide when participant work needs a new online event. Keep fresh evidence
for authorization and delivery. A returning direct endpoint can repair recent
messages independently. Preserve prompt post-office service recovery.

## Keep delivery clocks separate

Show message times on demand. Keep the sender clock, local reception, signed
remote confirmation and local receipt verification distinct. The encrypted
delivery journal owns outgoing evidence across restarts and WebView resets.
Legacy rows have no inferred timestamps. See [delivery clocks](network-design-reference.md#delivery-clocks).

## Keep the public tour usable without loading every video

Use a single muted player for the visible selection. Keep controls outside
the image, including during loading and manual playback. Start after navigation
settles and advance on completion. Scroll to the tour only for a direct link.
Switching scenes or clips preserves the reader's position. Keep clip links
valid across locales. Chapter links use the recording's English scene slug.
Window magnification reuses the same decoder, timeline and subtitle track. Resume a suspended
autoplay session on return and keep explicit pauses in force. Keep manual selection available with
autoplay off, including by default for reduced motion or data saving. Keep timed
explanations in English to match the recorded interface. The interactive
delivery example runs locally with illustrative data and never contacts a
real account. See [landing page clips](screenshots/README.md#landing-page-clips).

## Retire outbound bridge work before cursor handoff

The bridge host owns one cancellation scope for inventory, mailbox
transfers, subscriptions and retries. Wait for active work to settle before
handing off cursor files. Unconfirmed progress stays at the last persisted
cursor so the replacement can retry the original envelope. Apply the same
ownership in the native connector, the sole deployed bridge writer. Keep
the JavaScript watcher in the [test fixture](../scripts/validation/pwa-bridge-fixture.mjs).
The operator CLI provisions keys only.
See the [bridge handoff contract](network/post-office-federation.md#automatic-account-bridge).

## Share office signing inputs across runtimes

Keep the v1 request and custody field order in the portable mailbox protocol.
The default browser and office share one JS implementation with independent
wire fixtures. Verify the Rust binding against those fixtures before changing
the build default. Host code retains key access, nonce consumption, revocation
and the storage transaction. See [the browser and office build checks](architecture/shared-client-office-architecture.md#building-and-testing-the-browser).

## Reuse live custody receipts before quota checks

Both office hosts apply the same Rust expiry check after authorization.
A retry at capacity can recover its original receipt. Physical cleanup
timing cannot extend that receipt. See [public custody boundaries](architecture/shared-client-office-architecture.md#public-custody-boundaries).

## Separate foreground phone subscriptions from submission ownership

Keep approved routes warm and coalesce mailbox hints at the existing
foreground read owner. Choose one route for each submission. Preserve a
pinned route after ambiguous acceptance, even if a faster socket appears.
Only authenticated reads and verified receipts advance durable state.
Keep the subscription when display names or avatars change. Rebuild only
the native address watch when verified membership changes. A foreground
network recovery during an active operation schedules one follow-up for
the same conversation. A rate-limited read can probe a paired desktop
without changing the ownership of a submitted message.
See [foreground phone notifications](network/post-office-federation.md#foreground-phone-notifications).

## Attribute recurring desktop work before tuning intervals

Separate commit and release timing from whole database operations. Yield
causal ordering only at resumable boundaries. Observe mailbox source and
repair revisions together. Keep the longer speculative delay when another
expired retry slot can be reclaimed without blocking current delivery.
Retain expired historical failures separately from the active admission
budget within the same [bounded schedule](network-design-reference.md).
A rotation larger than one cooldown cohort otherwise forgets every first
failure before the next visit and never reaches longer delays.

Use [bounded local work windows](ARCHITECTURE.md#operational-logging-and-diagnostic-exports)
and CPU stacks to distinguish repeated computation from disk activity.
Compare initiating tasks and file history invalidations offline from the
existing exclusive owner and probe counters. Keep partial observations
separate, since loss can coincide with the heaviest bursts.
Both directions of authorized range sync share the same page builder.
Coalesce shared branches within that transaction only. Preserve the SDK
digest and selection lifetime across every page boundary.

Ranked reads may share [view validation](performance-requirements.md#preserve-interactive-send-and-receive-capacity)
when the same leased database still reports the same committed source and
logical order job. Plain view checks cannot establish order validity.
Share that check across a bounded contiguous run in the legacy membership
prepass. The participant selects which kinds require individual work. Stop
before processing the first such event and preserve the later authorization pass.
In the subsequent pass, group single-parent message lookups under one guard
but resolve dependencies in rank order after release. Seeing a parent header
does not establish that policy admitted it. Keep full receipt decoding and
multi-parent continuation on their existing path.
Within one participant validation, read the repository binding, captured
history order and authority revisions under one connection guard. Keep
runtime policy checks outside that guard and repeat them on every validation.
Range preparation shares its entry check with the nested synchronous
preparation call. Keep the observation after work and both checks around
ordered page reads. A later query or resumed turn always validates again.
Parent traversal uses the same source check and reads current selection
membership on every page. One scheduling hint per repository can retain
the last scoped custody maxima for the exact group list on that source.
It grants no permission to send, accept or retain an event.

## Coalesce unchanged mailbox work at its owner

Keep selected reaction progress, summaries and decoded facts inside their
own [guarded write boundary](performance-requirements.md#preserve-interactive-send-and-receive-capacity).
A local display query cannot announce new mail. Authenticated event changes
and account transitions still invalidate work through the source owner.

Use [keyed work coalescing](https://pkg.go.dev/k8s.io/client-go/util/workqueue)
for duplicate wakes. Preserve changes received during an active turn for the
next pass. Like [Syncthing delta indexes](https://docs.syncthing.net/specs/bep-v1.html#delta-index-exchange),
pair a revision with its owner lifetime. Resume from an authenticated cursor
only after processing the corresponding page. Mesh Talk retains the existing
mailbox scheduler for retries and sparse recovery. Local cache hits cannot
establish the current state of a remote mailbox.

After full coverage, [mailbox notifications](network-design-reference.md#incremental-opaque-mailbox-synchronization)
can select changed peers under unchanged local evidence. Repeated hints cannot
extend the full repair deadline or confer any admission or delivery credit.

## Reserve chat capacity in both directions

Keep immediate chat, outbound mailbox retrieval and inbound acceptance
available when background transfers saturate the common TCP budget. Preserve
the total ceiling and release reservations with their actual socket owners.
See the [network budget](network-design-reference.md#8-resource-budgets-compatibility-and-performance)
and [performance checks](performance-requirements.md#preserve-interactive-send-and-receive-capacity).

Run [group message distribution](network-design-reference.md#d-group-creation-distribution-and-member-recovery)
and eligible mailbox publication concurrently. A stalled member can otherwise
delay every relay-dependent member for the entire direct timeout. Keep retry
admission separate from user-triggered work.

Use 32 ordinary slots per Node. The former four common slots could all be
held by slow background work while reserved capacity remained free. Size
the common pool for twelve stalled operations plus twelve fresh ones.
Bound inbound work, individual devices and file scheduling independently.
The admission comparison measures slot availability. Validate end-to-end
latency and resource use separately. Keep one accounting owner across traffic
classes. [libp2p](https://github.com/libp2p/go-libp2p/blob/master/p2p/host/resource-manager/README.md)
separates resource scopes from scheduling, and [Syncthing](https://docs.syncthing.net/advanced/device-numconnections.html)
isolates metadata when multiple connections are available. Mesh Talk uses
sequential authenticated exchanges, so a slow transfer cannot yield a stream
on its busy socket. Compare common-capacity variants with fixed reservations,
identical peers, relay delays and file sizes. Require both timely chat receipts
and background completion before raising the ceiling.

## Pace unchanged mailbox admission rejections

Retain the durable pending ID and back off only after the same authenticated
body is rejected again. Use the [existing bounded mailbox hints](network-design-reference.md)
without a timer, persistent failure marker or new receive worker. Recheck
changes to policy, cursor or local source on the next drain. A late drain may
retry immediately. Preserve the bounded delay if the same body is rejected
again with unchanged evidence, even after a long gap between drains.
When another relay owns the same body at an unchanged rejection retry,
leave the pending ID and expired hint due for the next drain. The duplicate
does not renew the pause, acknowledge delivery or fail the rest of the batch.
First attempts, changed evidence and capacity limits retain normal admission.

## Observe each channel custody status row once

A display row needs one local peer lookup and one read of each positive
signed witness. Use a bounded locator page within that row, derive member
and post-office counts together, then discard the page. Repeated IDs must
observe current storage and membership. For background repair, stop before
prefetching a key that the current sweep already checked. Retain the fair
cursor when the input generation changes.
Compare live routes only for possible destinations. An office cannot be a
member or sibling repair target. A change to its live endpoint alone must
not reopen a settled member sweep. Keep the signed roster and private route
checks and verify current witnesses again on every admitted repair turn.
A missing relay witness leaves a positive verified member count usable
while the post-office count remains unknown. See the
[group custody contract](network-design-reference.md#d-group-creation-distribution-and-member-recovery).

## Separate private delivery progress from group custody reads

A private retry used to cause signed message reads for every loaded outgoing
row of the open group. Keep the internal delivery wake and use the existing
[desktop revisions](architecture/event-driven-design.md) for host notification. Unknown
delivery changes retain the broader refresh. No extra timer or reader is needed.

## Bound chunk manifest validation to one group upload attempt

Repeated authorization around network waits can reuse one successful decode
for the exact file, body digest and transfer binding. Read and hash current
bytes on every check and verify current retention, author and permissions.
A changed binding requires full validation. Keep this evidence out of queued
jobs and discard it with the attempt.

## Amortize indexed federation inventory over bounded followups

Use the existing four-frame requester burst on a mismatched mailbox. A
single-frame push repeats the peer inventory for each full-size chunk.
Keep the responder, session reservations and deadlines unchanged. Reconcile
again after interruption because a sent prefix can exceed the committed one.
See [relay limits](network/post-office-federation.md#indexed-relay-runtime-and-resource-bounds).

## Preserve acknowledged history across selection gaps

An excluded early row can prevent a contiguous dispatch prefix from advancing.
Keep bounded acknowledged runs in the existing signed publication receipt.
Reapply current authorization and [mailbox qualification](network-design-reference.md)
before reuse. Prefer extra probes on overflow to skipping an unknown rank.
Only a fresh custody check can confirm an explicit target.
A domain-wide deletion invalidates the completion and requires a new
authorized selection. Retain only acknowledged positions that independently
qualify against the current relay and logical order. A deletion elsewhere
must not require a network round trip per unchanged historical event.
An append during an interruption can leave a finite publication view valid.
Preserve its acknowledged positions only while the same view validates or
resumes with matching relay and order evidence. Clear target priority on a
stamp change and certify the new tail separately.

## Keep completed send work independent of receive checkpoint capacity

When receive checkpoints occupy the optional store, a publication may lose
its saved progress as soon as a competing upload displaces its view. Keep
bounded, node-local completion hints for send-only work under the existing
[mailbox qualification rules](network-design-reference.md). A hint never
proves current custody. Receive checkpoints keep their storage priority.
After a primary refusal, retain completed send-only receipts in a separate
[bounded encrypted reserve](network-design-reference.md). This preserves
validated completion across restart without reclaiming receive progress.
Reuse still requires the existing source and remote checks.

## Join desktop retirement before releasing native exit

Native macOS termination can reach final cleanup without a vetoable Tauri
exit request. AppKit, the ordinary Tauri exit handler and explicit updater
restarts share the [desktop retirement fence](ARCHITECTURE.md#desktop-retirement).
A window hidden to tray keeps its runtime.

## Pace sustained speculative TCP failures

A current endpoint can remain unreachable through many discovery rounds.
Keep the first seven slow failures on the existing short schedule. Permit
longer delays only after a failed TCP connect, and retain failure memory
through the next eligible retry. Keep interactive sends, protected delivery,
alternate endpoints and historical probes on their existing paths. See the
[endpoint recovery rules](network-design-reference.md).

## Protect active traffic from speculative historical dials

An ordinary cached-address probe needs headroom in both TCP budgets. Local
capacity deferral preserves the remote failure history and does not evict
a warm session. Bound scheduled historical TCP establishment inside the round
so silent addresses can enter retry pacing without treating cancellation as a
failure. Keep [route qualification](network-design-reference.md) and
the existing retry scheduler authoritative.

## Bound background mailbox turns by progress and elapsed time

The receive owner captures one traversal order per pass. Shared cursors serve
future attempts. A live transfer can yield its turn without reporting a relay
failure or admitting a quiet watch. See the [network contract](network-design-reference.md)
for progress evidence and limits. Keep completed drains in their own protocol
class within the existing pool. The dedicated office uses its signed discovery
announcement in the existing session-bound presence extension. A certified
advertisement and a device-only handshake cannot qualify the same socket for
reuse. Keep fresh connections to older listeners available. Recheck the signed
office role at checkout and preserve all account and sibling pin checks.

A reused connection can close after checkout.
Allow one fresh connection per batch only for the unanswered first capability
probe of a background peer turn. The first reply ends eligibility across both
mailbox generations, even if no messages changed.

## Keep reclaimed media out of incremental mailbox replay

Use retained chunk progress for encrypted download scheduling, source
selection and continuation. A group or account copy that is available for
export can still lack recipient completion. Recover the signed chunks in
that case. Keep the existing local completion rules for media without a
recipient binding.

When a managed copy is present and the same peer repeatedly supplies no
missing chunks, pace background repair per file and source. Keep consent,
durable demand and verification with the receiver. For ordinary signed
reconciliation, back off only after a confirmed empty window and a completed
fallback with no progress. Preserve the initial publication retry and cap
the local pause at the delivery schedule's limit. Unrelated notifications
must neither redial a parked source nor extend its wait. See the
[receive schedule](architecture/scheduled-work.md).

Use distinct participant listener addresses for direct attachment retries
and download wakes. An introduction changes the sender's choice of post
office without providing a new listener. Group delivery still observes
those introductions. With no receive work, watch office changes for
pending withdrawals and keep demand, policy, and recovery signals live.
See [attachment scheduling](architecture/scheduled-work.md).

Apply the same distinction to account sync. Keep introducing offices
visible to group control fanout without admitting a local maintenance
turn or cancelling an in-flight sibling Wake solely for a directory
change. Profile publication and private account access share the roster's
direct route comparison. Only a change to the actual listener set can
reset a participant's retry deadline on the strength of routes alone.
See [account scheduling](architecture/scheduled-work.md).

For group copies, use the member's distinct listener addresses both
when deciding whether to reopen a settled custody sweep and when
matching a deferred direct repair. Control publication still observes
the introducing offices. Keep network changes and service lease recovery
independent. See [channel scheduling](architecture/scheduled-work.md).

A saved media copy and its verified original-author completion can end local
recovery without retaining another ciphertext copy. Recheck the current offer
and managed copy on replay and preserve explicit dependency repair. Keep the
receipt session-bound and the [custody rules](network-design-reference.md#incremental-opaque-mailbox-synchronization)
unchanged.

## Reuse exact mailbox classifications across attachment cleanup

Retiring transient chunks changes retained history and invalidates traversal.
It does not change Profile processing or consent decisions. Keep a single
in-memory interval of consecutive committed attachment cleanup revisions per
repository for those two signed hints. Preserve exact ownership and fact checks.
Check Profile first on receipt. A valid Profile needs no consent lookup.
On a rejected candidate, resolve the deferred sibling after releasing
the first read guard. A paired miss still uses one statement.
Ordinary deletion breaks continuity and reopening discards the interval.
See [mailbox synchronization](network-design-reference.md#incremental-opaque-mailbox-synchronization).

## Keep signed avatar revisions deliverable

The marketplace tests each current avatar on Chromium and WebKit at 256 px.
Keep source image limits separate from the 48 KiB complete data URL budget
for signed profiles. Try JPEG qualities 0.85, 0.78, 0.70 and 0.60 at 256 px.
For older packs and uploads, sample the original crop at 192 then 128 px
if needed. Check new edits before the optimistic write and again in the
native profile owner, even offline. Preserve the historical 128 KiB read limit.
On identity load, only the owner can repair an oversized photo, with at most
six JPEG encodes and no idle timer. A new edit or owner change cancels stale
work. Signed revisions can travel independently of prior chat history, while
a legacy projection still depends on its signed card. Keep oversized legacy
records locally and skip them when preparing a sync page.

For direct contact publication, reuse the retained pair sealed for that
device and request a durable receipt for each record within the existing
publisher deadline. Fall back to reconciliation for incompatible peers.
Keep linked-device reconciliation bidirectional and preserve relay retries.
When only the relay roster changes, replace the attempt owner and keep
eligible contact pair IDs within the [original preparation deadline](architecture/scheduled-work.md).
A previous attempt cannot settle its replacement. See the
[body read regression](performance-requirements.md#participant-mailbox-and-dm-recovery).

## Allow a linked PC to reconnect while its owner is away

Phase 1 needs host pre-authorization for one selected linked PC. Keep manual
approval available. The WebView prototype holds one locally selected screen
or window for a limited time. Granting view access never grants input.
Keep restart authorization separate in the OS credential store. Bind it to
the original account, host, controller keys and approved display layout.
Restore only the policy. Switching monitors closes the visit before fresh
native capture and admission. See the [access decision](requirements/remote-control-requirements.md#unattended-access-decision).

## Start remote control with linked PCs

Prove viewing and input between two same-account desktop clients before
adding a mobile PWA controller. Evaluate a public-office relay and optional
embedded Tailscale against the same cross-network scenarios. Keep the route
choice open and host authorization independent of messaging grants.
The experimental viewer can reuse one host-selected capture for one certified
PC during a host-selected window (eight hours by default). Even an open-ended
window ends on lock, capture loss or restart. Bound native input by both
the original window and the selected visit duration. Allow explicit text
exchange only inside negotiated control. A live post-office introduction can carry sealed
signaling. Neither the viewing grant nor the route permits input.
Authenticate each control request on the controller with the existing
desktop identity check. Windows and Linux use the local password prompt.
Issue a native input grant only for a single monitor after host approval.
Bind the approval to the original capture generation across the Mac system
prompt or the Windows local password challenge. Retire the Windows observer
on session, display or power interruption. Linux hosts remain view-only
until input and capture can be bound to the same portal session.
Saved control on macOS and Windows restores the host's approval after sign-in
and checks the approved display layout before a new visit.
Accept omitted WebKitGTK surface metadata only for single-track Linux
portal viewing. Keep window-only calls and monitor input strict.
Keep input on the live channel. Keep the last 20 completed visits in
local runtime memory only. Clear them on request or session teardown.
See the
[remote control requirements](requirements/remote-control-requirements.md).

## Bind host keep-awake to linked display grants

When a host opens a linked display grant on macOS, Windows or Linux, keep one
system-awake lease for that grant's lifetime and release it after a short grace
period on retirement. Keep lock, display-sleep and power-interruption
retirement rules unchanged so wake retention never extends input authorization.
This keeps
pre-authorized remote visits reachable during the existing grant window
without introducing a separate polling owner or persistent wake setting.

Allow one local daily-window schedule with selected weekdays to gate native
capture registrations on macOS and Windows. A saved edit to the schedule or
keep-awake preference retires the old native capture through its existing
lifecycle task. A new registration reads the saved preferences. Previously
saved device approval survives this transition.
Add a best-effort system wake lead for the next scheduled window. For this
MVP, arm the host wake timer on Linux only and preserve existing behavior on
unsupported hosts instead of introducing a failing requirement.

## Keep range completion distinct from direct attachment negotiation

Preserve both deployed `MRF1` encodings. Use the minimum attachment opening
size before dispatch and retain the range responder's bound scope check.
Only the expected acknowledgement permits successful reuse. Test through
the [production listener](network-design-reference.md) on real loopback TCP.

## Share channel transport backoff across recovery triggers

A targeted wake and a fallback sweep can select the same failed member in
one turn. Use the existing bounded retry schedule before peer admission so
other replicas can proceed. Keep the [network recovery contract](network-design-reference.md)
independent of foreground sends and delivery receipts.
A recovery peer can replace a closed reused stream only before its first
probe reply, consuming an existing turn and deadline. Keep this allowance
with the session owner and later retries with the scheduler.
Consecutive local deferrals and whole-attempt timeouts back off independently
of remote failures. Preserve the route's failure count and bypass the pause
on network or endpoint change. Use the [group recovery limits](network-design-reference.md)
for member repair. Newly admitted local account-group text and stickers can
claim live priority once for the exact committed effect. Keep this hint out
of durable state so replay cannot consume the interactive reservation.

## Pair a new computer from sign-in

The signed-in desktop issues an invitation. The receiving desktop must be
signed out before discovery. This removes the ambiguous choice of which
local identity to replace. A user who starts in chat can explicitly sign out
after drafts are saved. Resolve conflicting edits, pending attachments and
failed sends in chat first. Hidden workspaces retain unsaved edits even
while effects are suspended. Inspect their edit flags on sign-out and let
the user resolve them in the owning workspace. Only a confirmed logout from the same session opens
pairing. No code or selected peer crosses logout. A typed code and a locally
decoded QR use the same [direct enrollment proof](network-design-reference.md#g-linking-and-ongoing-account-synchronization).
Confirm the device for both paths. On a first transfer, message history
requires opt-in. Preserve that choice only when retrying the same signed
account. A different account needs a fresh choice. Submitting
can authorize the device at the source before the new computer saves it.
Offer cancellation before submission and avoid promising a rollback after
the source can commit. Retire the
ticket at durable publication. If sign-in needs another step, direct the user
to the saved account. Never replay enrollment or overwrite a local login.

Identify a returning account by the signed account ID. A sole source
with a matching login may be displayed immediately. Keep its device ID
visible and require explicit confirmation and a single-use code. A unique
local binding uses the authorized credential to unlock the existing device,
preserving its history and sync choices. Check the encrypted binding, local
account keystore and second-factor policy before activating that session.
Discovery and aliases grant no access. The [returning exchange](network-design-reference.md#g-linking-and-ongoing-account-synchronization)
neither creates another local profile nor certifies a transfer identity.
A first installation acknowledges publication on its existing channel
before the source records a linked device. The original QR disappears at
authorization, independently of local sign-in. Multiple sources require selection. An ambiguous or changed
binding fails closed. Only a conflicting name on a different account
follows collision recovery.
While local setup is slow, allow an explicit stop only before publication.
The local stop cannot undo a grant already issued on another device.
Closing the cancellation view on the source retires sensitive fields.
The login retains an opaque receipt identity so a delayed authorization
can still be reported without dismissing a later visit.

## Keep phone pairing scannable at minimum desktop size

Separate mobile and browser enrollment, computer account linking and sync
settings. Only the visible sync pane observes sync status.
Locking clears the renderer’s sensitive state. Issuance and stop progress
belong to the authenticated login, which survives lock, unlock and nickname
edits. Only a new login replaces this identity, even for the same user. Keep
that progress and any unconfirmed cancellation deadline above the lock
screen without retaining codes or user input. Retry only from the original
runtime. A new invitation requires a fresh sync opt-in.
Retiring a launcher with a visible invitation requests
cancellation only while the issuing runtime still owns it.
Keep gateway reads available during QR issuance and block conflicting writes.
On a failed cancellation, hide the code and offer a retry until the original
display deadline. Block issuance during a pending cancellation. If the host
cannot confirm cancellation, wait until two minutes after its issuance reply,
even when the code appeared late or the display deadline has passed.
Request cancellation when display ends before that bound. Show the latest
possible host expiry while the code is concealed. Keep existing computer
sync preferences on each visit. Enabling all categories is a durable change
that requires an explicit choice. Only clear LAN edits when the host confirms
the requested settings, including the ordered list of trusted sites. Reveal the
retry control if a background gateway recheck fails on returning to the pane,
including a response reporting a stopped gateway. Keep the public root
fingerprint after expiry during a failed replacement. Discard it on a
gateway change, successful replacement or dismissal. Report a late identity
rotation only to the login that requested it, without including command data.
Focus the QR title on entry so optional controls cannot change the starting
point or put the site shortcut under an immediate Enter keypress.
Only open the public installation URL from the site shortcut. Count from before
native issuance. For computer pairing the host verifies identity, requests
the selected snapshots and waits for a single acknowledgement from the
issuing WebView. Recheck the session before enabling additional categories
or issuing the code. No native lock is held over renderer preparation.
A fresh, verified desktop command retires any previous
invitation on that admitted runtime immediately before creating its code.
A lost reply cannot give a reused code another two minutes on screen.
Close the QR on [authorization of that invitation](network-design-reference.md#g-linking-and-ongoing-account-synchronization).
A cancellation wins only when the host removes the pending invitation. If it
is already gone, conceal the code on schedule and accept a queued result
only while that visit and invitation still own the dialog. A fresh attempt
discards the previous callback and authorization notice.
Roster changes can arrive independently and cannot prove code use or sign-in.
The receiving device reports its own result.
The open dialog owns one deadline timer. Update only
the countdown text while visible, recheck wall time after wake and
stop the timer on expiry or dismissal.

Keep the contact selector directly above the QR. In wide desktop windows
place instructions beside the code so the entire quiet zone fits before
scrolling. Narrow windows keep the stacked layout. See the
[dialog sizing rule](ai-coding-reliability.md#stable-dialog-frames).

## Keep office choices local to each browser installation

Signed recommendations cannot override a local pause or deletion. The
encrypted installation preferences own the choice by office signing key.
Disabling retains the saved endpoint. Deletion removes saved routes and
keeps a key-only suppression record until explicit verification. Neither
operation widens a pending envelope’s permitted offices, revokes account
access or moves notification registrations. Only deletion visits older
encrypted route preferences, in pages of 32. It leaves message and
outbox stores untouched. A retired hosted fixture
requires an exact origin and key match. See
[office management](help/topics/link-devices.md#manage-a-post-office-on-this-device).

Office invitations carry only a canonical HTTPS origin and an office
signing key. Scanning fills an editable form. Identity verification, account
admission and recipient delivery each need separate evidence. A remote
access check addresses one selected endpoint on the current network. It
does not opt into routing. A local display name never changes the verified
identity or leaves the encrypted office list.

## Separate account admission from encrypted mailbox addressing

A phone pairs once with its computer. Offices can admit an account signing key
across conversations. A signed device certificate and a fresh proof for the
target mailbox still protect each request. A shared network or TLS root alone
never grants access. Keep device exclusions independent from mailbox addresses
and keep bridges scoped to their transport role. Use a separate account bridge
credential for automatic discovery. A single account WSS session carries
directory notices and separately signed operations for a bounded set of
independent cursor pairs. Socket retirement cancels its queued requests.
After an ambiguous deposit, use a fresh proof and the original envelope ID.
Replicate operator-signed device exclusions to native offices that explicitly
pin the issuer.
Preserve restricted deployments
and the pending application path. See
[LAN office setup](network/post-office-federation.md#serve-a-local-office-over-https).

## Keep the installed phone layout stable during touch gestures

Use the [mobile playbook inventory](evals/README.md#mobile-pwa-acceptance-inventory) for display
mode changes. In the installed app, reserve touch gestures for scrolling,
selection and message actions. Keep the page at its initial scale during
pinches and double taps. Give form fields at least 16 CSS pixels to avoid
focus zoom. Leave browser tabs, the independent repair page, keyboard
shortcuts and system magnification under user control. Respect larger text
without a second app-specific size preference. Suppress selection on interface text, including live status updates. Keep
editing, diagnostic values and message text in the action sheet selectable.

On the Apple Home Screen, only a focused, visible editor can lend the
shell a keyboard height or offset. Return the whole window to CSS sizing
on blur, destination changes and resume, even if the last visual viewport
measurement still reports a keyboard. Keep genuine window resizing and
keyboard panning available on both sides of a tablet.

Read the installed version locally on reconnect. Keep settings and chat
navigation usable during delivery retries. Protect the editor through its
local commit and scope later UI changes to the current submission.

Repair missing or invalid public files against the active revision. If that
revision cannot be restored, verify the replacement and apply the normal
single-window guard. Return automatically only after the new worker controls
the repair page and its files pass verification. Never clear identity, draft
or outbox data to repair offline launch.

Apple Home Screen windows reserve one opaque, full-width edge outside the
animated panes. Add 24 CSS pixels below the reported top inset, including
when the system has already excluded the status bar and reports zero.
The [system effect can reach below the inset](https://bugs.webkit.org/show_bug.cgi?id=301994).
Keep the space tied to installation mode across phone, tablet and window
resizes. Browser tabs and other installed platforms retain their normal insets.

Keep Chats, Contacts and Settings local to the paired home screen. Reuse the
verified directory and keep search and scroll state in memory per tab.
Switching tabs must not start directory requests or chat timers. Restore the
verified local directory on return. Manual refresh owns the refresh control,
while existing rows, search and unread filters remain usable. A desktop denial
blocks cached restoration. Renewals keep their authorization generation across
unchanged grants. A short suspension cannot extend observation deadlines.
Hide the bottom navigation during pairing and conversation entry to leave
room for the keyboard. Keep route selection scoped to the open conversation.

## Read technical guides on the project site

The public build renders selected owning guides from the same checkout as the
manual. Keep the [publication list](../tools/help/reference.mjs) explicit.
Resolve links to published sections at build time and retain source-only
citations as text. The standalone manual and desktop help keep their portable
links. See the [documentation guidelines](development/documentation-guidelines.md).

## Publish a single English blog

All landing languages share the same [English blog](development/help-system.md#publishing-blog-articles).
Each Markdown file is a dated record. Publish follow-ups when thinking changes.
Discover categories and the archive directly from article metadata. Label
speculative work and keep current product instructions in the manual.
[Independent review](evals/README.md#english-blog-review) checks historical
claims against cited revisions and evaluates proposals on their own terms.

## Publish translated landing pages at stable URLs

Generate each language from the existing selector and dictionaries at build time.
This keeps shared links readable without script execution and avoids maintaining
parallel product introductions. Keep the English manual separate from its
translated navigation. See [public discovery](development/help-system.md#public-discovery-and-factual-accuracy).

## Keep personal status independent of About and presence

Use a separately signed, expiring [personal status](features/peer-trust.md#personal-status)
with the public profile audience. Preserve the long-lived biography and the
existing wire formats. A reader can enforce expiry while offline.

## Bind personal Moments to the author's verified device grants

Use one-way, publication-time grants with a live check on every disclosure.
Keep originals on the publishing device because verification is installation
local. Only a verified reader's current grant can retrieve a post. A grant
change cannot recall previously downloaded copies. Bind publication to the displayed
grant set and retain a local retry receipt with its original. Keep eviction
hints local so the MTMO v1 wire format stays unchanged. Keep the content out of
the public forum and its replication paths. See [Personal Moments](architecture/communication-channels.md#personal-moments).

## Keep conversations usable during history refresh

Preserve visible rows and the composer during refresh. Retry a changing group
checkpoint after 150, 500 and 1500 ms within the original read deadline.
Use the existing automatic reload queue for recovery signals. Show persistent
refresh issues in the reception strip and reserve the full error for empty
history. Only a successful, current snapshot can clear the history failure.

## Resolve the local AI evaluator once per run

Different installed Codex versions can expose different catalogs for the same
account. Use the newest stable CLI on PATH and its preferred visible model.
Keep explicit provider commands authoritative and require one in CI. See the
[evaluation workflow](evals/README.md#evaluation-workflow-and-limits).

## Keep evaluation evidence scoped to the observed assertion

Record each executed browser and backend check independently. Compare
matching run profiles and track missing observations separately from product
failures. Synthetic judge controls cannot establish user impact or device
acceptance. Keep run evidence outside the maintained
[product regression suite](evals/README.md#product-regressions).

Reuse the PR enrollment fixture for Chromium evidence. Run the broader product
matrix on a schedule or explicit request. Compare only compatible runs and
keep provider credentials on trusted main runs. The [project skill and
recurring goal](evals/README.md#automated-product-evaluation) share this runner.

## Keep asynchronous collections in a stable dialog frame

Choose the responsive frame at the trigger and reuse it for slow module loads
and rendered content. Data arrival, filtering and refresh must preserve the
centered window bounds. Keep simple confirmations content-sized. See the
[dialog regression rule](ai-coding-reliability.md#stable-dialog-frames).

## Position floating controls at their visible owner

Each composer entry point owns its trigger and shares the menu choices.
Popovers and hints hide when clipped away from their anchors. A reaction
picker closes when its message action leaves view, even if virtualization
retains the row. See the [desktop choice rules](ai-coding-reliability.md#desktop-choice-rows).

## Hide inactive devices only in Message Yourself

The [device list](help/topics/link-devices.md) uses the existing inventory refresh
and a local account's native observation history. Keep one timestamp per certified
sibling, including hidden siblings, so restart cannot reset the 72-hour window.
Only live device evidence advances it. Certificate membership, synchronization
and access remain independent of this display rule.

## Identify installations in Message Yourself

Keep the chosen name first and show the system, client and prerelease channel
below it. Open details for the full version, copyable device ID and actions.
Use the existing [private device directory](network-design-reference.md#g-linking-and-ongoing-account-synchronization)
for last reported details. Keep access and live presence independent. A desktop
reports its own installation. A phone reports through a certified gateway under
its current grant. Omit uncertain versions and derive the PWA channel from the
build. Preserve names and ordinary sync with older installations.

## Verify account nicknames before changing desktop state

The [existing repair deadline](architecture/scheduled-work.md) compares
the runtime and session names with the stored header. Agreement suppresses
a redundant body read. Only the verified account card can supply a new
name. Keep installation, commit notifications and retries on the complete
verification path.

## Keep device names independent of attachment settings

The current account installation owns its [device name](help/topics/link-devices.md#name-this-device).
The profile and device list share one editor. The name is private to linked
devices unless the user explicitly shares it with authorized contacts. Keep
the existing encrypted record layout, but merge field-specific updates under
the local policy lock. Only changes to download policy invalidate pending
attachment work. Renaming a device must leave the account nickname intact.

## Keep find and navigation inside the active desktop surface

Use the [desktop interaction rules](../frontend/DESIGN.md) for shared dialogs.
Find opens message search in chat and focuses the visible search field within
the active dialog. Canceling search preserves the draft selection. Category navigation moves focus
before activation. Roster filtering narrows presentation only, preserving
selection, visibility rules and group authority. Maintain the
[task inventory](evals/README.md#desktop-interaction-review) alongside views.

## Keep chat viewport work tied to the mounted list

The virtualizer uses the scroller callback identity to manage its listener.
Keep that callback stable across ordinary renders. Suspend presentation
observers while hidden or minimized and measure the current list on return.
Preserve visible, unfocused layout and require focus for read receipts.

## Keep the next chat expiry across clock checks

The chat store owns one scheduled expiry. A clock check before that
deadline reads time only. A state change can move the deadline, and a
policy change or activation revalidates content. A publication with the
same deadline cannot defer the existing clock check. Revalidate the
current owner and live rows before expiring anything.

## Warm chat views without starting feature work

Keep conversation input and call controls available immediately. Use the
[chat view loading policy](performance-requirements.md#chat-view-loading)
to prepare optional UI code on visible idle time or an existing interaction.
Mounting remains the boundary for account reads, media access and subscriptions.
Measure the static import graph and the warmup cost together.

## Separate feature maturity from access

Use [Early access](features/settings.md#early-access) for capabilities that may disappear
or still need real-world validation. Calling is generally available with a saved
opt-out. Show stage icons in the Drive, Moments and Nearby page titles.
Center each shortcut icon independently of its small upper-right stage badge.
Disclose the name and stage on hover or deliberate keyboard focus. Returning
focus after a dialog closes keeps the hint hidden until a new hover or focus.
Use the same icons in settings.
Keep details such as automatic copies under the parent feature. Sharing and
automatic copies require separate decisions. Never use a maturity label to grant access.
Store desktop feature switches per account and installation. Enforce them at
command admission and inbound service boundaries. Restoring defaults must
preserve a Drive sharing pause so recovery cannot silently republish files.

## Preserve verified chat state across one missed identity observation

Use [desktop identity recovery](architecture/scheduled-work.md#desktop-identity-recovery)
for transient read pressure. Keep runtime identity separate from receipt mode.
A wake can request verification but cannot authorize a session.

## Treat the sidebar Wi-Fi name as a display hint

Keep one missed name read separate from evidence that the device lost its
interfaces. Follow the [sidebar refresh policy](architecture/scheduled-work.md) and retire
old observations on network changes. Discovery and routing remain independent.

## Preserve receive progress under connection pressure

Keep the existing socket limits. Share outbound admission fairly between
[short encrypted pulls and mailbox drains](architecture/attachment-transfer.md) and other
work. Give direct recipient delivery its own FIFO head on the same permits.
A dial waiting for socket capacity suppresses speculative route fanout. Once
that budget expires, only already-started attempts may still win. Local
contention cannot penalize a relay. A pending group projection
blocks its own authority and prevents a partial watch from declaring quiet.
After a [watch disconnect](network-design-reference.md#event-driven-participant-mailbox-receive),
use the next ordinary full pass for one bounded rearm. Keep the original
predicate across the gap and preserve the fallback deadline.

## Acquire Mac chat media only on demand

The [Mac media picker](help/topics/send-files.md#choose-photos-and-videos-on-mac)
defaults to the filtered system file dialog. Only the separate **Photo Library…**
action requests access to recent Mac Photos captures. Keep camera capture,
phone pairing and screen control out of both selection paths. No photo sync is required for local files.
Keep device discovery out of startup and idle. Sort by
capture date for browsing and preserve click order for sending. Keep system
selection and local files available without broad library access. A retired
conversation must release its selection and staged copies.

## Separate drive access from attachment delivery

Per-file public grants reuse authenticated device discovery and on-demand drive reads.
They may last until revoked. No public listing is pushed to peers or stored at an office.
Opening Network resources pulls authorized pages from discovered devices in
bounded rounds. Search unseen pages locally to keep terms off the wire.
Count eligible sources independently of matching files. Omit a paused
publisher only on an explicit authenticated [sharing status](features/mesh-drive.md#network-resources).
An empty list, timeout or disconnect cannot establish that sharing is off. Use peer events to
retire unavailable sources and allow one bounded first-page retry after a
failed source reconnects with the same identity. Window activation resumes
parked work within the existing batch budget. Register grant expiry and
batched rendering with the [shared renderer scheduler](architecture/scheduled-work.md).
Group readable copies by digest and size. Reauthorize each candidate under
its own source identity and revision and pin the digest before publication.
Offline access requires an independently authorized host or a saved copy.
A personal grant allows an authorized reader to request a file from its
publisher. Sending an independent copy uses ordinary attachment admission.
Members can explicitly retain a separately encrypted group file. Each host
checks membership per read and can remove its own copy. This permits offline
handoff without assigning group membership authority to the post office.
An office publication has its own explicit reader list and no mailbox
lifetime. Standalone storage uses explicit device pins without mailbox
discovery. Placement is opt-in per object and runs on page access.
The sidebar rotates retries across the visible files while the native node
owns in-flight uploads and durable receipts. A receipt confirms an earlier write and does not establish current durability.
Repair verifies each segment independently so two partially damaged replicas
can supply complementary ranges. Publication still requires the ordered file digest.
See [Mesh Drive](features/mesh-drive.md).

## Keep release presentation independent of editorial assistance

[Release pages](updates.md#release-page-format) share one template across
Stable and Nightly. AI may draft the reviewed version section in the
changelog. The renderer owns channel identity, asset links and verification.
Check new sections for consistent ordering, preserve historical sections and
run model reviews offline from publication with simulated build identities.
[About](updates.md#in-app-release-notes) reads that same bounded copy from
the release body. Keep the markers outside the changelog and display upgrade
actions and limitations even when ordinary changes are collapsed.

## Trust explicit sharing declarations for optional cached files

A device may limit outgoing copies of other members' group attachments to
members who explicitly enabled sharing in that group. Reuse the latest
accepted ChannelReplica choice. Default participation without an event does
not count. Signing identifies the declaring device and does not prove actual
work. Keep this filter off by default and preserve normal access checks.
Defer verified contribution history, scheduling and abuse prevention to the
[roadmap](roadmap.md#contribution-incentives-and-resource-priority).

## Preserve the contact role when volunteering storage

A trusted LAN device may store opaque private messages without becoming a
directory, federation member or public post office. Require independent local
sender, recipient and volunteer choices. Bind recipient permission to the
exact endpoints and helper before uploading. Only authenticated recipient
evidence advances delivery. See [client mailboxes](network-design-reference.md#client-mailboxes).

## Separate offering help from accepting it

Keep group assistance permissions local to each account on each device.
Apply a tray pause over the current permissions for one runtime. Never restore
an earlier settings snapshot. Count successful helper sends locally without
persisting peer activity. Keep sender-side grant and storage observations
separate from recipient receipts.
The contribution switch preserves per-feature and group choices. It must
never toggle discovery, post-office use, receiving help or device sync.
Enforce the effective permissions at the node, including revocation for active
forwarding. See [network preferences](features/settings.md#network-preferences-and-effective-behavior).

## Stop desktop panes at their scroll boundaries

Apply `overscroll-behavior: none` to each independent scroll pane, including
the virtualized message log and dialog surfaces. The document rule only
protects the window. Keep native momentum and nested scrolling by leaving
wheel and touch events to the WebView. The conversation viewport guards
against reverse movement when the virtualizer mounts or remeasures rows
between wheel steps. Preserve the settled reading position when a row
leaves or reenters the virtual window, even before its size update arrives.
Round the scroll request and keep the same reader offset across
fractional remeasurements until the first visible row or reader intent changes.
See [inline media](architecture/module-boundaries.md#inline-media-presentation).

## Recover isolated hosted runner loss on PRs

Keep fork diagnostics read-only even when the provider confirms runner loss.
For a same-repository recovery, require complete same-head checks and recheck
all peer PR workflows before writing. Investigate mixed failures together.

Allow one provider-confirmed retry of an interrupted Windows workspace shard
or ASan archive producer. Require a current open PR and preserve the complete
evidence chain and original failure. Keep main recovery manual and investigate
test failures directly. For partial reruns, fetch smaller pages of job history
to keep long runs readable while retaining all attempts for verification.
See [CI maintenance](ci-maintenance.md).

## Protect shared-route audio keys beyond the lifetime of signaling

Use group-voice-3 for shared-route meetings. Wrap each publication key for the
listener's temporary meeting key before sending any track grant. An archived
relay envelope can be opened after compromise of the recipient device key.
Keep four-device WebRTC meetings available for mixed versions. See the
[media contract](network-design-reference.md#f-calls-live-signaling-and-separate-media).

## Balance instrumented test shards by platform

Replay full per-case timings before changing the partitioner. Use per-binary
round robin on Linux and keep the shorter measured Windows tail with hashing.
Offer longer Windows shards first without a new dependency. Keep ASan outliers
in two exact cohorts and include the receiving hash shards in the comparison.
Keep the core crate recursion limit at 256 for the nested delivery future’s
`Send` proof. Verify both normal and instrumented test compilation when changing it.
Serialize Cargo work on the ASan producer and split the core test binary
into 256 codegen units to limit LLVM memory pressure during instrumentation.
Size temporary swap on the disposable hosted archive producer by available
disk after cache restoration, leaving 32 GiB for staging. Keep all eight test partitions independent.
See [CI maintenance](ci-maintenance.md).

## Separate chat sticker installation from marketplace subscription

Keep the existing sticker filename and media manifest. A removable image
metadata record can pin a catalog and archive without requiring a second
message. Include valid official and third-party origins by default. Only the
recipient's install action may contact the publisher. Verify the pack and original artwork
before committing to the scoped library. See [installation from chat](features/customization-packs.md#install-a-sticker-pack-from-chat).

## Keep saved stickers independent of pack membership

Preserve the original sticker ID and presentation on resend. Use the verified
image checksum to deduplicate a user's saved items. Replacing or uninstalling
a pack must preserve the saved bytes. Message Favorites, private sticker
membership and delivery evidence have independent lifetimes. Keep search
tags out of chat metadata. Share encoded ZIP payloads only when the original
archive can be reconstructed byte for byte. See
[personal stickers](features/customization-packs.md#personal-stickers).

Source availability has its own trigger. An installed pack or a newly usable
personal image can satisfy a pending transfer, even after a silent linked edit.
Skip the pending-file walk when neither can supply artwork. Keep ordinary file
reception independent of this optional shortcut.

## Keep independent resource checks off the Linux archive path

Run the current Linux idle measurement alongside archive production. Require
its outcomes even when workspace test results are reused. Restrict Windows
codegen overrides to the separate evaluation build and reduce concurrency
only for verified main receipts. See [CI maintenance](ci-maintenance.md).

## Size macOS test partitions by measured work and shared capacity

Use per-case durations and the pinned Nextest partitioner to compare the
slowest partition, including dispatch delays and setup. Leave capacity for
overlapping native jobs when doing so also improves the balance of the
complete test inventory. Keep the required collector and verify every
receipt as described in [CI maintenance](ci-maintenance.md).

## Measure Linux build capacity before reclaiming SDKs

For workspace, ASan and native UI producers, skip SDK removal when the hosted
image already has ample free space. Keep reporting actual capacity before
cache restoration and retain cleanup on smaller images. Release and mutation
jobs keep their existing policy. See [CI maintenance](ci-maintenance.md).

## Isolate Linux subnet sweeps from routed discovery

Unresolved neighbours can fill the UDP send queue before a routed query can
leave the host. The bounded fallback sweep owns a temporary Linux sender.
Keep routed queries on the listener so nonce replies retain their return path.

## Show attachment outcomes per destination device

Use the outbox and consent records for direct device rows and the existing
signed member controls for groups. Show a shared decision only when the
destinations agree. Keep local observation time separate from remote action
time and post-office custody separate from receipt. See
[attachment transfer](architecture/attachment-transfer.md).

## Keep attachment admission live at the relay soft limit

Use the existing indexed maintenance transaction to detect a full attachment
budget and restore headroom. Waiting for a rejected event at the hard envelope
can strand clients that honor an earlier capacity refusal. A capacity query
never schedules eviction. See [relay storage](ARCHITECTURE.md).

## Diagnose relay paths at the authenticated endpoint

Keep the requested address for retry and protocol negotiation. Use the winning
socket for directory introductions and gateway provenance, including pooled
fallbacks. The client can inspect a nested hint without adding a relay to its
roster. Keep observations in the existing scheduler for the current session.
See [relay route diagnostics](network-design-reference.md#relay-route-diagnostics).

## Bind a gateway port to the directory connection

Only a direct directory endpoint supplies the host for an advertised proxy
port. A gateway can forward a directory connection without forwarding the
responder's other ports. Keep member introductions from such responses and
ignore the nested proxy hint. See [network design](network-design-reference.md).

## Preserve both delivery file card layouts

The native delivery store reads historical encrypted file cards and cards
carrying an explicit transfer mode from the same outbox and transaction
journal. The authenticated frame ends at the card. Require an exact, unique
layout match and preserve current writes. Future additions need a distinct
record tag. See [stored data compatibility](ai-coding-reliability.md#stored-data-compatibility-and-recovery).

## Ring the account and select one answering device

Fan out one call invitation to the account’s known live device routes. The
caller grants the first authenticated pickup request before the selected device
opens capture or negotiates media. Older clients may supply an SDP answer directly.
Selection cancels outstanding branches.
Decline and busy apply to the responding device. Preserve the legacy hangup
signal when adding the sibling pickup explanation. See [one-to-one calls](help/topics/calls.md#answer-on-any-device).

## Advertise member relay addresses per participant

A consenting group voice participant can relay one encrypted publication to
listeners on different interfaces. Sign the local address selected for each
directly reachable device and keep the port, publication and upload shared.
The [conference deployment guide](network/post-office-federation.md#distribute-conference-audio-at-a-site)
describes the corresponding office and member routes.

## Stable maintenance releases

Use a positive fourth public component for a fix on a released base. Keep native
package versions three-part and approve the exact maintenance SHA on main.
Keep the published tag and retire the matching temporary branch during release maintenance.
See [Stable hotfixes](updates.md#stable-hotfixes) for compatibility and review.

## Release preflight consumes main-push evidence

Nightly and ordinary Stable verify the selected main commit through workspace CI, Gitleaks
and CodeQL. Protected PR checks own health, E2E, sanitizer and mutation coverage.
Release verification separately owns the signed artifacts, their provenance and
the final source recheck. See [release policy](updates.md#publish-nightly-builds).

## Separate profile lock diagnostics from live ownership

New profile leases write a versioned PID record while retaining the OS lock.
Only that lock proves a versioned writer is alive; PID reuse after a crash or
reboot must not block recovery. Bare legacy PID records remain conservative for
writers without OS locks, and unknown records fail closed. Keep the stable lock
path and require clean close before downgrade. The [storage contract](ARCHITECTURE.md#storage-replay-and-query-budgets)
owns compatibility and recovery; profile lock regressions cover crash release,
reused PIDs and actual contenders.

## Accept bounded PR test results on identical main trees

Preserve main check identities and accept recent PR results per platform when the
tested merge candidate has the same tree and ordered parents. Publish validated
coverage data for the main SHA, including both frontend unit and browser
reports. Exercise the tools required by retained diagnostics even on a reuse
hit. Keep current Linux resource measurements, native
Host verification, relevant sanitizer executions and default-branch security and
deployment work. A missing receipt or changed verification policy selects fresh
work. Measure wall time and runner minutes independently. The
[PR merge flow](development/pr-merge-flow.md#post-merge-test-results) owns the per-lane rules.

## Require current route evidence for direct DM delivery

DM sends and receipts use fresh direct observations or recently authenticated endpoints. Historical addresses belong to reconnection probes. Repeated failures on an unchanged endpoint stretch ordinary speculative recovery from five to at most twenty minutes while the bounded hint survives. This limits repeated idle authentication at the cost of slower rediscovery when no fresh evidence arrives. Two scheduled historical TCP refusals or connect timeouts on the same device, IP, signed port and network/privacy generation retire the IP. Keep one return address per own or explicitly allowed device. Rediscovery or TCP success clears the in-memory strikes. Batch durable removals after probe shutdown, with no new timer or writes for a first strike. Restart forgets uncommitted strikes. Protected operations retain their existing admission policy. Only alternate routes need a stagger deadline. Poll the first route immediately, including a cached deferral. A cached contact address requires current presence for the exact device before a new TCP connection, including forced probes. Unknown status after restart, reconnect grace, a manual grant and prior authentication cannot substitute for presence. Two invisible contacts may need rediscovery or mailbox delivery. Post offices retain independent recovery. A post-office introduction permits mailbox delivery independently. See the [network design reference](network-design-reference.md).

## Keep chat reading layout local to the desktop profile

Message placement, spacing and reading size share one profile setting per preference across direct chats and channels. The native account settings file restores these choices independently on each device, including when linked appearance sync is enabled. Presentation preserves author identity, chronological order and the active reading position. See [chat layout](help/topics/appearance.md#adjust-chat-layout).

## Verify generated development patches against the base

Use the version generator to prove the exact next patch before narrowing a PR.
A manifest allowlist alone would also admit dependency and script changes.
Keep update checks on the PR and main. For the same exact patch on main,
allow each successful parent platform to supply its verified execution and
coverage while rebuilding version consumers and running security checks. See
[development patch scope](ci-maintenance.md#development-patch-pr-scope).

## Track first-pass reliability separately from time to green

Record main push outcomes by first-parent commit. Preserve the first failed
workflow and its time to rerun even when the final attempt succeeds. Use the
[timing report](testing-feedback-loop.md) to evaluate changes against actual
time to green. For merged PRs, compare costs across the full branch lifetime
from opening to merge, keeping incomplete samples visible. Count the macOS
collector's rejection of a failed Host once with its upstream cause and retain
both execution costs. The [CI maintenance guide](ci-maintenance.md) owns failure triage.

Allow one targeted PR retry when GitHub confirms a lost runner during Linux
archive production and the dependent tests never started. Also allow a confirmed
macOS Host allocation failure when all archive lanes passed and only their
collector rejected the missing Host. For a confirmed macOS archive allocation
failure, require a successful Host, an unexpanded skipped test matrix and
only the collector rejecting the missing archive. Keep main and completed
test failures outside this recovery path.

## Run portable workspace assertions on Ubuntu

Repeated platform allocations can block a merge long after Ubuntu has run
the same assertions. [Choose the runner for each check](ci-maintenance.md#choose-the-runner-for-each-check)
and justify each native step by the failure it can detect. Use the
[native workspace selection](ci-maintenance.md#native-workspace-selection)
for routine Rust CI, including main. Bind reviewed families to the complete Linux
inventory and require actual platform behavior on the target OS. Consolidate
Mac execution on the Host runner and retain the eight protected Windows
partitions. Share source-verified frontend assets, keeping native executables
local to their OS. Reserve complete cross-platform timing for explicit dispatch.

## Separate macOS dependency caches by compilation profile

A native Host cache hit still rebuilt the archive producer’s uninstrumented
dependencies. Give the producer its own main-push cache, excluding workspace
outputs after publication. Keep test binaries in the sealed one-day artifact.
In the consolidated lane, populate the macOS dependency cache only from
successful main pushes that ran both Host and inline remaining tests. This
keeps partial builds from occupying the immutable key.

## Keep first-pass Rust evidence independent across platforms

A retry on another platform may leave successful jobs in the final run under
new IDs. Preserve those results only after the final candidate gate and the
[original execution checks](development/pr-merge-flow.md) establish that the platform and
its shared inputs never reran. Missing proof selects fresh verification.

## Reuse Linux workspace archives on partial CI reruns

A Linux test shard can rerun against the successful producer from the same source
and workflow run. The aggregate must validate which attempt executed each required
shard and which archive it used. The [CI maintenance guide](ci-maintenance.md)
owns the artifact and receipt checks.

## Keep notification authorization in Settings

Sending a message does not require desktop notification authorization. Keep permission
observation and recovery in the [notification settings](features/settings.md#system-notification-permission).

## Share the macOS bundle identity across install paths

Local and distributed desktop builds sign the complete bundle using its configured identifier.
Verify the app inside both installer and updater payloads before publication. Keep the
existing direct-install storage location. See [macOS permissions](operations/platform-permissions.md#macos).

An ad hoc signature can change its designated requirement on each rebuild.
Offer [local macOS signing](updates.md#local-macos-signing) as an explicit
per-installation choice. Pin the certificate in the signed app, keep each
grant under macOS control and require the original release signature before
any local signing of an update. Keep manual permission repair separate.

## Scope scanner configuration acceptance on pull requests

Use the exact PR merge delta to select scanner acceptance for an isolated
configuration edit. Main keeps its full-history scan and release evidence.
The [CI maintenance guide](ci-maintenance.md) owns eligibility and fallback.

## Use the system picker for window sharing

Offer outgoing window capture on Mac when the native system window picker is available (macOS 14 or later). Older embedded WebKit versions can expose the JavaScript capture method and reject every request. Keep receiving, enlarging and scrolling remote video available independently. Preserve the [single-window capture contract](help/topics/calls.md#share-a-window).

## Centralize desktop license notices

Keep one secondary entry in About for the project license, shipped component
licenses and artwork sources. Bundle the notices locally for each target and
expand individual texts on demand. The [desktop notices contract](architecture/module-boundaries.md#desktop-license-notices)
owns generation, display and verification.

## Maintain the Windows flag font with the client

Keep the 261 supported flag sequences in a project-maintained color font.
Edit the local vector master and rebuild the WOFF2 offline. Preserve Unicode
in all chat surfaces and continue using native fonts on other platforms.
The [presentation contract](architecture/module-boundaries.md#windows-country-flag-presentation)
owns selection, provenance and acceptance.

## Retire declined invitations without deleting chat history

Use the current signed account closure and the indexed transcript to omit an
empty declined invitation from the desktop list. Keep the closure for replay.
Never persist a channel-wide hide decision for an invitation. A later grant,
an ordinary departure and retained history keep their own visibility.
See [membership](help/topics/channels.md#review-membership).

## Keep temporary chats separate from ordinary history

Create a mutable temporary account group even for two people. Keep older
signed fixed pairs immutable. Resolve direct controls from exactly two
accepted accounts at roster refresh, including after removal or departure.
Keep the channel title and group avatar in the sidebar and header across
membership changes. A contact alias belongs in the pair subtitle only.
Show rename success in the submitting dialog and omit completed renames
from recovered controls. Keep invitations history-free even when an older
group used a different default. Keep live
transfers and calls independent of chat history and expiry. Bind its lifetime to
the signed invitation and reuse owner dissolution for early closure. Enforce
expiry on reads and sends while the existing maintenance worker reclaims
managed history. Display and maintenance listings share a paged lookup of
live deadlines. Keep results local to each page since the clock alone can
change visibility. See [temporary chats](help/topics/channels.md#temporary-chats).

## Separate message timers from local retention

The composer remembers a send duration per conversation in this device's
account settings. Only the resulting message deadline travels with the send.
Local retention controls reads and presentation at second precision while
the existing periodic job reclaims storage. Preserve the previous cutoff when
extending retention to avoid restoring hidden data. See
[retention and backup](features/settings.md#retention-and-backup).

## Keep ordinary chat composition compact

Use the composer’s existing tools control for protected messages and expiry.
Show active choices beside the draft so they can be reviewed before sending.
Keep the microphone beside Send and group picture selection and capture under
Camera. Open in photo mode and request audio only when recording starts.
[Video capture](help/topics/send-files.md#record-a-video) requires review and
explicit attachment submission. Keep protected capture image-only.
Keep file and folder actions visible below a collapsed [transfer settings](architecture/attachment-transfer.md#payload-modes)
summary in private chats and groups. Check private direct availability on
expansion and explain unavailable routes on hover or focus. Keep the selected
protection and any plaintext warning visible before opening the native picker,
which can submit immediately. Reset to encrypted standard transfer on reopen.
Expose confirmed member copy counts in the group message’s status details.
The [channel guide](help/topics/channels.md#understand-message-copy-status)
describes member and post-office custody.

## Reuse desktop Chromium evidence after verified squash merges

Keep a main push acceptance gate. A recent, successful full PR UI run may supply
desktop Chromium results when the checked-out candidate has the exact merged tree
and expected parents. Start in audit mode and retain fresh main coverage and release
checks. The [PR merge flow](development/pr-merge-flow.md) owns rollout and recovery.

## Keep public architecture diagrams reproducible

Publish the Architecture gallery through the existing GitHub Pages build. Keep
the source-pinned Archify definitions with their standalone HTML so publishing
does not depend on the authoring tool. The [documentation guidelines](development/documentation-guidelines.md)
own diagram maintenance.

## Reserve inline image geometry before decoding

Ordinary image messages use orientation-correct dimensions from the authenticated
manifest when the audience supports them. Local image sends read source geometry before publishing the optimistic row.
Legacy images adopt their decoded proportions when metadata is unavailable;
owned cached geometry is reused on virtualized remounts. Seed cold virtual-list
row heights from available geometry and preserve the reader position during corrections. Waiting artwork can animate briefly inside its frame
while determinate progress continues to reflect verified chunks. [Inline media presentation](architecture/module-boundaries.md#inline-media-presentation)
owns the bounds, compatibility rules and display contract.

## Qualify desktop startup and idle performance by workload

Track the actionable list and the first visible retained message separately.
Native runs showed that a responsive list can precede usable history by tens
of seconds. The [desktop performance targets](performance-requirements.md#desktop-acceptance)
own the reference workload, timing and treatment of failed reads. Compare desktop
memory across builds with the same populated workload and use a tenfold history
fixture to test scaling. An empty account also removes the
sidebar contents and message view, so its footprint delta cannot set a universal
desktop limit. The headless node keeps its separate private-commit budget.
Measure recovery separately from quiet idle.

The native host suppresses [roster hints](architecture/scheduled-work.md#desktop-identity-recovery)
during hidden startup and after a successful hide. Visibility and focus carry
different information. Activation can reconstruct this presentation from the
current roster. Durable reception continues independently.

## Preserve native installer compatibility when reducing downloads

Keep Intel DMGs compatible with older macOS by optimizing the desktop binary
for size and limiting Rust exports before signing. Measure both the download
and the installed executable. Keep Apple Silicon speed optimization and use
LZMA for its manual DMG. Retain LZFSE for Intel and standard Deflate for
headless ZIP consumers. Prefer the signed standalone Windows installer when
the website knows the architecture. The [package size budgets](updates.md#manual-package-size-budgets)
own format selection and verification.

## Use native Finder drag and drop for the macOS installer

Keep the application and Applications link as native Finder items. Use a static
directional cue and one short English installation instruction in the
[DMG background](updates.md#manual-package-size-budgets).
Finder displays the same image in every language and owns the drag feedback.
Generate the view on the mounted volume without automating Finder or modifying
the signed application.

## Find or record a decision

- Before reopening a question, scan the topic headings or search this file for
  the feature or domain term. Follow links for current behavior and
  supporting evidence.
- Record a decision when it resolves a recurring question or changes what a
  later contributor should do. Use a descriptive heading and a short paragraph
  covering the decision and why it was made. Add a status when implementation
  or verification is pending. Include alternatives, evidence links and revisit
  conditions when they help the next reader make a decision.
- Update the existing entry when the conclusion or its status changes. If the
  old rationale still explains earlier work, mark it superseded and link to the
  current decision. Keep feature contracts and operating instructions in their
  owning guides.

## Keep phone presence and delivery tied to the correct identity

Foreground presence belongs to the unlocked phone. Keep a short lease at
approved office routes when the conversation is closed. An account match
may satisfy presence, but never changes the pinned destination device.
Do not persist online indicators or infer presence from cached contacts.
See [phone directory replicas](network/post-office-federation.md#phone-directory-replicas).

Use the public account nickname from authenticated desktop replies for phone
presence. Never publish the private device label as a nickname. Cache the name
under the paired account and computer. When an upgraded office session lacks
a name, allow one read-only request to the paired computer on a foreground
lease per launch. Mail never waits for that request. On replay and live
discovery, an old generic phone label cannot displace a known nickname.

Native private conversations share one author sequence across messages and
controls. Verify author, signature, conversation and sequence before consuming
a non-text control. Advance its cursor without advancing the text ratchet,
displaying a message or issuing a text delivery receipt.

A desktop-bound draft advances the phone ratchet only if it switches to
an authorized office and seals an envelope. Keep retries on the original
signed event after office submission starts.

When both endpoints initiate before receiving, follow the native device ID
tie-break. Only a signed peer text authenticated on the initial responder
chain can resolve a crossing. The lower ID keeps its sending chain. The higher
ID adopts the receiving chain and re-seals its pending office drafts at fresh
author sequences, retaining their logical IDs and times. Commit replacements,
receipt, mailbox cursor and session together. Resume deposits through the
selected office after releasing the conversation lock. Never restart an
established receiving chain.

For phone chat history, order the latest 32 messages by send time before
trimming the window or choosing a preview. Keep equal timestamps stable.
Post-office cursor order governs retrieval and cryptographic processing only.

For reads from the paired desktop, compare a version of the authorized
window, including delivery state. Recheck access and expiry on every read.
Only a sealed reply can confirm an unchanged view. Retain one volatile base
per grant on the desktop (row hashes only) and one on the phone (row IDs
bound to the encrypted session checkpoint). Send changed rows and references
only if both sides retain that base. Fall back to a full window on eviction
or a legacy gateway. Writes never depend on that cache.

For sibling imports, compare the account archive digest before selecting
a first page. Never skip a continuation. On desktop, cover the active chat's
unread baseline before presenting the imported revision, then drain other
chats within the same scan budget. Avoid presenting the same revision again
on each background page. See [scheduled work](architecture/scheduled-work.md).

After contact custody, use a separately authorized [computer mailbox](network/post-office-federation.md#paired-computer-history)
for native account fanout. Keep the contact account in the message but
encrypt and sign a separate event for the paired computer. Reuse its logical
ID and clock across native import and direct repair. Checkpoint the pending
envelope and advanced ratchet together before upload. Replay the same bytes
after a lost response. A verified recipient receipt can also wake one retry
of the matching pending computer envelope at the same office after the
receipt commits. Never treat this deposit as contact delivery.
With bridge discovery and history enabled, include certified siblings in
the existing federated receive watch even after the phone leaves. A device
certificate grants no general contact pull or upload rights. Recheck the
pair, current policy and signed inner event at import.
Keep a crossed phone sent-copy receive chain separate when the desktop
already owns the sending direction. On participant startup, retry one indexed
pending page per certified sibling with history enabled, since the office
cursor can advance before local decryption succeeds.

After verified recipient delivery, a paired phone can backfill its own retained
outgoing office texts through the sealed account command. The desktop derives
the sender and conversation, checks history policy and reuses account history
import. Never resubmit a history copy to the contact. Match logical IDs across
routes. A receipt, opening the chat, foreground return, network recovery or a
successful desktop read can resume unfinished work. Atomically move the encrypted
draft into a separate account and peer scoped queue when retiring the outbox
row. Retain up to 4096 pending copies independently of the 32-message view.
Reserve room before accepting an office send. A single writer per conversation
publishes up to 32 texts or 8192 UTF-8 bytes per request and removes acknowledged
IDs under the conversation lock. Startup and foreground recovery use indexed
seeks, including conversations no longer visible in the recent list. The
encrypted queue owns sent-history recovery. Persist pending recipient
receipts under the office key that owns the retry. An
authenticated phone publication wakes native siblings once per changed batch,
including a durable prefix before an error. Ordinary sibling pulls and duplicate
phone copies never echo a wake. Neither
a mailbox receipt nor a contact's plaintext is proof of our own sent history.

## Activate a new public route without exporting LAN history

For a limited rollout, bind the bridge cursor to a specific phone as well
as the mailbox, account and both office identities. Wait for the existing
LAN lease verifier to accept that phone through the remote office. Advance
over the retained LAN prefix without depositing it. Commit the activation
before starting local watches and remote-to-local delivery. Reuse normal
custody and retry handling thereafter. Existing deployments without a
phone gate retain their original cursor format and backlog policy.

## Resume saved phone deliveries in the foreground

Use the existing conversation timer for both reading and reconnecting.
Restore pending sends from the outbox even when the app missed the online
event. Retry transport failures and temporary gateway failures after 1.5,
3, 6 and 12 seconds. A hidden chat makes no new attempts. Preserve the
original delivery path and message ID. Authorization and proof errors stop
automatic submissions of the affected message. The same timer continues
authorized foreground reads while manual retry is available.

## Merge phone history by logical message ID

Within one verified conversation, a desktop history row and a phone
delivery with the same logical ID represent one message. Keep the phone
record and its delivery times before trimming or archiving the window,
including on reopening an older checkpoint. A desktop row cannot advance
an office cursor or satisfy a receipt. Equal text and timestamps never
identify a message.

## Keep notification names local and opt in per installation

Granting notification permission keeps names hidden, including after upgrades.
Only **Show sender** lets the installed worker display a local remark or
profile name while the app is locked. A token identifies a conversation for
presentation. It does not authenticate a new message. Keep message text,
contact records and chat keys out of the preview. The OS and anyone who
can see its alerts may see a chosen name. On Apple installations, a worker
without IndexedDB can use an expiring, subscription-bound encrypted view.
If a worker reads an empty value or cannot clone the presentation key,
check that the record still exists and read the subscription-bound bytes
committed with it. Reserve the cache for absent IndexedDB and matching
legacy salts. Withdraw the view with the privacy change.
Keep the reason for a missing local preview with the OS alert only.
Verify cold background lookup separately from foreground settings and
recipient delivery.
A visible client can use a
current subscription hint to advance its existing authenticated inbox
read independently of navigation. The worker never opens message storage. See
[mobile alerts](network/post-office-federation.md#mobile-alerts-and-verification).

## Keep one conversation across installed window sizes

Use the available window width for navigation. At 900 CSS pixels and above,
show the existing directory beside the editor. Narrower windows retain the
same editor, draft, scroll state and selected peer. No layout change selects
a conversation or marks messages read. On offline returns reuse local
contacts, notes and certificate guidance. Allow explicit refresh and resume
the existing directory reader on connectivity changes.

A notification tap targets one controlled app window or opens a new one.
Hand off only the opaque token and resolve it locally after unlock. Cold
launch, warm delivery and fragment navigation must reach the same eligible
device. Keep the original draft and reject self-tests and stale targets.

Some installed WebKit apps resume without a click event. From the idle
Chats list, allow a single fresh, locally verified notification target
to open after unlock, including when the user returned through the icon.
Never guess between targets or switch an editor on an inferred wake.
See [notification recovery](network/post-office-federation.md#mobile-alerts-and-verification).

## Keep phone message actions compatible with desktop text chat

Search only the visible conversation previews and the loaded message window.
Store quotes with the encrypted draft, keyed by account and device. Submit an excerpt
as ordinary message text through the existing encrypted queue. A quote is
removable context before sending, never a verified attribution or a separate
delivery event. Retry only the original queued message.

Anchor phone actions to the message. A short tap exposes the menu button.
Long press and keyboard activation open the same commands. Copy only the
explicit selection in selection mode. A caret cannot authorize a full copy.
Offer Select all and preserve the range if access is denied or the selection
changes during a pending write. Keep
receipt details and manual transfer controls out of the reading path.
Preview the existing inert directory during a back gesture. Measure reversal
from the furthest point reached across the entire gesture. Only a completed
return activates the directory. Keep navigation and selection local. Pointer
use preserves focus without drawing a keyboard ring. Restore visible keyboard
focus on the next key and retain forced-color indicators.

Reserve the chat header's own row below the system safe area. Keep the
message scroller outside it, including while dragging back or opening the
keyboard. The directory search field scrolls with its rows. Search restores
the original message and its viewport offset, with a pixel fallback after
eviction. A match near the tail does not acknowledge new arrivals.

Show a failed directory proof alongside the last verified contacts until a
trusted refresh succeeds. Keep this warning out of chat. Distinguish local
queueing, computer acceptance, office custody and recipient delivery in the
message status without exposing addresses or route controls there.

## Keep mobile reading state private to the installed client

Use the existing encrypted IndexedDB identity store for up to 32 unsent
text drafts and a derived index of 32 recent chats per linked account.
Key by account and recipient device. Preserve a newer draft in another
window through revision checks. Only a successful queue transaction
can consume the matching draft during submission. A reading anchor and
a local new-message count never acknowledge delivery or mark remote
messages read. A missing anchor falls back to the latest message.
The verified directory remains authoritative for contact selection.
Keep the online recovery entry independent from the offline shell. Verify
an evicted asset against the active version before serving its replacement.
Verify every cached digest before reporting offline readiness. Concurrent checks
share the same work. Idle clients do no work.
Version changes require explicit activation or the normal worker lifecycle.
Do not replace an active editor or force a different window to reload.

## Keep the first phone frame independent of network access

Build the iOS launch images and the inline SVG from the same Classic mark
and scene. Let iOS select by screen, scale, orientation and appearance.
Keep optional device artwork outside the install transaction. The page can
paint before the full styles and scripts arrive. Fetch both application sheets
without blocking the launch frame. Apply them together before showing controls.
A lock, recovery action or
the restored local view must remain available without an online directory.
Keep the static M visible in both the system artwork and the first web frame.
Fast launches can finish before a delayed logo paints. Only the wordmark
and motion wait for a slower launch. Switch directly to the complete local
view without blending chat text with the mark. Mask the installed surface
when the browser signals suspension. Earlier OS snapshots are outside the
page's control. Never impose a minimum duration or replay the mark on resume.

Install each worker into its own scope and revision cache. Reuse a response
from the previous shell only after checking its URL and new manifest digest.
Download missing or changed files and verify them before activation. A
failed candidate must leave the last working cache intact. Measure the
core offline bytes, optional image bytes and actual update requests separately.

## Require an explicit decision before replacing conflicting desktop drafts

A conflict advances the known linked version without authorizing a write.
Only **Save local versions** retries the conflicting keys against that version.
A new conflict pauses that key again. The mounted editor reads text and
protection from the same owner as the save queue. Keep attachment progress
separate from text admission so adding a file cannot resend accepted text.

## Show reaction totals and personal participation

A message shows the total for each emoji, including the current account's
reaction. Mark that account's own reactions and keep them removable in writable
chats. Neither the inline chips nor the paged summary presents a participant
list. This display choice does not promise anonymity at the protocol level.

## Commit phone work before choosing a network route

Use automatic routing in the phone UI. Adding a verified office makes it a
candidate for that chat. Show the active route separately. Access denial and
failed identity checks never authorize a switch. After an outage, restore the
computer only after an authorized chat read and a fresh check for office work.
Keep the saved backup available for the next outage.

The PWA stores text and quotes together under the installation key. Other windows
observe revision changes without sharing draft bodies. A send with a configured
backup starts as a durable desktop intent. Only before the first submission may it
be sealed for that backup with the same logical ID. Keep ambiguous desktop sends
and legacy single-office submissions pinned. Before custody, a multi-office retry
can replay only the same sealed event through an office approved both at creation
and now. After verified custody, copying to a different office requires an
explicit user action. Crossed first sends can require a new envelope on the
original route. Preserve the logical ID and verify one recipient message across
recovery. See the [phone recovery rules](ai-coding-reliability.md).

## Test the mobile PWA on Cloudflare before opening its integration PR

Run `make pwa-dev-deploy` from the implementation checkout with the project
Cloudflare account authenticated in Wrangler. The command publishes and
checks each served asset against the local build. It publishes `/mesh-talk/pwa/` with its sibling
`self-host/` guide and Stable download adapter on a stable
Cloudflare development origin. Keep that origin across revisions so physical
devices can exercise updates, cached shells and persisted device keys. Use
test accounts and configure each test gateway for the development origin.
Complete browser, device and messaging acceptance before opening the
integration PR. After review and merge, the existing main-branch Pages
workflow publishes the production PWA. The development site remains available
across releases as a prerelease environment. The explicit `--pwa-dev` build
labels the installation Mesh Talk Dev and adds a triangular DEV corner to
the upper left of the Classic tile. Preserve the original mark at its exact
size and position. Keep the upper right free for notification badges.
Use a content-addressed Apple touch icon. Keep the manifest ID, start URL,
scope, application code and worker logic identical across builds from the
same revision. Only icon artwork, installation labels, build channel metadata,
their references and the resulting worker digests may differ. Never infer the channel from a
hostname suffix or change the installation URL for artwork updates.
The installation URL determines the QR code. Neither site gets a separate
feature set, office or signing identity. The deploy command checks
the production signature, both exact origins and lookalike rejection. Device
enrollment is origin-specific. Publishing Pages must preserve the development
site, its access and existing enrollments.

The [desktop phone gateway](help/topics/link-devices.md#configure-a-desktop-gateway-for-the-preview)
prefills production only when no sites are configured. Adding preview or a
self-hosted origin requires an explicit save. Compare the saved host and full
ordered allowlist with the running session. QR site selection uses the active
list and keeps the same one-use invitation and expiry. LAN trust follows the
computer hostname and certificate, while enrollment belongs to each installation.

A desktop browser can accept a user-pasted QR crop or a selected image.
Use the same local decoder, exact site, identity check and explicit confirmation
as the camera. Do not upload the crop, inspect the clipboard automatically or
change the invitation lifetime. Closing the issuing dialog cancels its code.
Separate browser connectivity, signed gateway verification and enrollment.
A connection test only exchanges a fresh challenge. A refused invitation
after successful verification must not lead back to certificate installation.

Run the [browser enrollment and messaging scenario](../scripts/e2e/pwa-enrollment.mjs)
with `PWA_TEST_BROWSER_CHANNEL=webkit` for WebKit engine coverage. Set
`PWA_TEST_OFFICE=1 PWA_TEST_NATIVE_OFFICE=1` to include both post offices. The fixture stops the desktop node for this stage.
Use `PWA_TEST_GATEWAY_OUTAGE=http-only` to keep its native transport online
while disconnecting the browser gateway.
Verify the installed Safari app in its default configuration before release.
Keep Lockdown Mode enabled on devices testing the restricted-session behavior.

## Select phone routes per capability

Keep account grants, inbox wakeups and outbox recovery independent of the
visible conversation. An approved account route uses one directory slot
per installation. Mailbox-only grants retain their original scope. A wakeup
carries no read authority. Resolve it locally before authenticated retrieval.
Keep a negotiated [foreground inbox](network/post-office-federation.md#foreground-phone-notifications)
with the certified device and office across chat changes. Separate the watch
set, explicit mailbox permissions and next reconnect proof. Opening existing
local history from a verified roster must work while recipient lookup stalls.
The list and desktop conversations with verified contacts share the
certified source for account-authorized presence. A conversation routed
through an office retains its private introduction.
See [phone directory replicas](network/post-office-federation.md#phone-directory-replicas).

Target [interchangeable phone access nodes](roadmap.md#interchangeable-phone-access-nodes).
The paired computer, LAN offices and public offices should serve the same
foreground workflows within their grants. Keep account authority on linked
devices and push registration independent of chat routing. Count a verified
foreground phone lease toward account presence even with no open conversation.

Negotiate [foreground availability](network/post-office-federation.md#authorized-foreground-availability)
independently of message delivery. Require reciprocal account consent and
short-lived device evidence. A missing observation must never imply offline.

Require a public-only acceptance case with all desktops and LAN bridges
stopped. Two phones on one account must exchange authorized contact changes.
A third phone on another account must see and share permitted presence with
the first account without opening a chat. See the [proposed design](architecture/shared-client-office-architecture.md#proposed-contact-and-presence-parity).

## Browser enrollment certifies a device without exporting the account secret

The browser holds its own signing and exchange keys. A browser-scoped invitation
authorizes the existing linked-device registry to certify the proven key pair.
Only the public device certificate crosses the HTTPS enrollment endpoint.
Native account migration requires a separate invitation. See
[phone pairing](help/topics/link-devices.md#pair-a-phone-with-the-browser-gateway-preview).

## Recover a manual attachment export without repeating an overwrite

A manual save authorizes one publication to the selected destination. Persist
the operation before publication. After interruption the native host can finish
a receipt and transfer completion from verified publication evidence. A previous
file with identical contents cannot establish that the operation took place.
A later save of the same attachment takes precedence over older pending receipts.
Plaintext copies, signed ciphertext, and managed media use the same verified
filesystem publisher. Each save owns a unique temporary beside the destination.
See [device-local attachment exports](ARCHITECTURE.md#device-local-attachment-exports).

## Keep follow-ups bound to the original message

[Follow-ups](help/topics/history.md#flag-a-message-for-follow-up) store an
ordered list of exact references in the local desktop profile. Reading or
replying leaves the marker in place until explicit completion. A marker grants
no access, creates no independent copy and never extends retention.
Use an icon-only flag beside search. A confirmed empty list frees the full
row for search. A failed read keeps the flag available for retry.

## Keep recoverable desktop business state in its native profile

Desktop receipts, pending file exports, private reminder and visibility markers,
and user-installed libraries must survive clearing the WebView. Their native
owner validates the complete record before acknowledging a mutation. Account
synchronization has a separate scope and may be disabled. Browsers may cache
refetchable catalogs, bundled artwork and layout hints. During migration the
native record wins, including an empty list or tombstone. Import the matching
legacy scope once and retire its copy only after successful native commit.
Use the [storage ownership rule](ai-coding-reliability.md#choose-the-storage-owner)
when adding a field, cache or native store.
[Customization packs](features/customization-packs.md) and [privacy controls](features/privacy-controls.md)
describe the feature-specific recovery behavior.

For linked pack recovery, SQLite indexes pending IDs from the authoritative
catalog. Re-reading every catalog on a timer scales with the installed library.
A renderer-only list can miss committed edits from another window or a lost
reply. The native index survives either case and includes pending deletions.

## Distinguish group voice invitations from connected calls

Group voice uses a quiet invitation in the conversation list and a visible join
action in the group. Report waiting only after an announcement succeeds and
show an active call once a peer connection is connected. Check both independent
browser participants for advancing inbound audio samples when changing this
flow. For an indirect pair, keep the original devices as the WebRTC endpoints. A participating member can carry their sealed signaling and offer a scoped UDP candidate. The original offerer owns recovery of that pair. See [group voice meetings](help/topics/calls.md#group-voice-meetings).

The group header has one voice action. Start automatically by device count,
or join when invited. The start button’s context menu offers a one-call
override for larger groups or older clients without changing future calls.

Distributed meetings use a separate signaling version and per-speaker encrypted
audio. A site delegate can subscribe once and distribute that track to local
listeners. Member forwarding starts off. An account may opt in on this installation
for future meetings or grant access once. A meeting override ends on leave.
An offer alone never lights the forwarding indicator. Legacy WebRTC rooms
retain their four-device contract. See [conference audio](network/post-office-federation.md#distribute-conference-audio-at-a-site).

## Recover an accepted account DM when its mailbox becomes available

A recipient can stay online throughout a post-office outage. The sender retains
mailbox retry eligibility for the original recipient envelope until exact
custody, delivery, cancellation or expiry of the retry window. Use the existing
[delivery scheduler](architecture/scheduled-work.md) and its bounded network lanes. A receipt
from the intended recipient remains the completion criterion. When replaying
history, use bounded two-record publication for direct-frame-sized events above the
single-envelope limit on incremental mailboxes. Preserve the signed original
so recipients can admit dependent messages through the ordinary ancestry checks.

## One shared decision log

Use this file as the shared location for concise decisions from discussions,
implementation and verification. Link it from the agent instructions and
[documentation hub](README.md) so a later session can find it from either entry
point. A shared file keeps lookup and updates simple when the reader has little
prior context. Revisit the organization if topic headings and search no longer
make relevant decisions easy to find.

## Route SDK and relay diagnostics at the host boundary

Libraries publish diagnostic records through the process logger. Each executable
owns filtering, formatting and retention. Managed relays admit fixed operational
targets so routine failures can be diagnosed without collecting raw dependency
messages or network addresses. See the [logging contract](ARCHITECTURE.md#operational-logging-and-diagnostic-exports)
and [SDK integration example](architecture/sdk-business-boundary.md#receiving-sdk-diagnostics).

Desktop database summaries distinguish colliding source locations with
fixed labels at formatting time. Keep task attribution independent and
keep filesystem paths out of every ranking and detail page.

## Choose communication APIs by audience and completion evidence

Account, group and certified sibling scopes determine who can participate.
Durable messages, synchronized state, verified files and live sessions have
different admission, recovery and completion evidence within those scopes.
Extend the matching operation before introducing a transport dependency in a
feature. The [communication channel guide](architecture/communication-channels.md) maps
caller intent to the current production entry points.

## Retry unconfirmed outgoing messages when the recipient comes online

After the initial send, an online transition on a verified device of the recipient
account admits unconfirmed account DMs up to ten days old. A newly discovered
device receives a separately encrypted copy with the original logical ID and
send time. A device-addressed SDK send stays bound to its original device. Desktop focus, periodic maintenance and repeated heartbeats do not admit a retry.
Opening a live DM and recovering a direct route can each request a bounded
repair for that exact device. Only recipient storage evidence permits a
receipt-only probe. Relay custody cannot suppress the next direct payload attempt.
A transient local scan failure retains the same device and cursor for a delayed retry.
A full destination list skips that single message and advances the scan without
changing its original devices or receipt evidence.
Keep delivery evidence available for late authenticated receipts at any age.
See the [delivery scheduling contract](architecture/scheduled-work.md).

## Keep SQLCipher for local participant and post-office storage

Choose the same embedded engine for a new implementation of the current feature
set. Offline nodes need durable local transactions, indexed history and encrypted
metadata. An append log plus a key-value store would make each domain responsible
for maintaining secondary indexes across crashes. Field encryption over ordinary
SQLite would require separate protection for searchable metadata. A database
service adds deployment and recovery work to every installation. Legacy import
exists to preserve earlier profiles and is independent of the engine choice.
Keep the vendored OpenSSL provider on macOS. In an Apple silicon comparison
using 600,000 KDF iterations, CommonCrypto reopened the same database but took
about 56% more median process CPU over ten opens per provider.
Revisit connection sharing if foreground work queues behind sync, and assess a
dedicated post-office backend if sustained custody traffic exhausts one writer
after transaction and checkpoint costs have been measured. See the
[storage design](ARCHITECTURE.md#local-storage-design).

## Reserve sidebar space for conversations

Keep Chat, Forum, Moments, Drive and Favorites reachable from a dedicated
[navigation bar](features/settings.md#workspace-navigation) with accessible names.
Automatic layout adapts to pointer type, width and split view. Manual choices
belong to the local account on this device. Hiding the bar keeps a menu button
with the unread count. Changing the bar must not recreate either content pane.
Keep Chat pinned and retain unpinned tools in the menu. Only feature switches
disable features. Store list collapse and shortcut order per local account.
Focus mode and narrow-window adjustments are temporary. Compute split weights
after subtracting the bar and separator. Load auxiliary pages on demand. Preserve their
state within one unlocked runtime and suspend hidden effects. Wide windows
can show chat alongside one page. Follow rail order for Tab navigation and
restore shortcut focus on Escape. The embedded Forum uses the common Chat
destination. Its noninteractive title shares the macOS drag band when the
rail is visible. Other workspace insets use the page background. In the
identity footer, omit the ready message and use one short line for discovery or
connection issues. Keep creation controls above the scroll region. At
normal scale in a connected session without warnings, reserve at least the
window height minus 320 CSS pixels for conversations. Direct-message folding
is session-local and does not change contact policy, pinning or offline
expansion. Separately, [Message Yourself](features/settings.md#personal-chat-in-the-sidebar)
defaults to expanded and keeps a compact bookmark when collapsed. The native
account settings writer stores this explicit choice on the device. Only visible sections participate in conversation arrow navigation.
Keep the disclosure arrow beside the section name and group the personal
shortcut and restore control at the opposite edge. The footer shows the
observed online count with its presence dot. Explain the count on hover and
keyboard focus, retaining the short label on devices without hover.
See [sidebar layout checks](../frontend/e2e/sidebar-row-layout.spec.ts).

## Keep direct-message presence visible

Show the current status below the contact name in the direct-message header.
When offline, include the time since this client last observed the contact
if known. Keep the full label available on hover and in the profile button
description. Sidebar subtitles remain dedicated to drafts and previews.

## Show online contacts first in the sidebar

A roster renewal can change how to reach a device without changing the
people shown in chat. Keep the current device list for calls and discovery.
Subscribe the sidebar to distinct contact keys and the transcript to device
names, account bindings and the first eligible contact for each account.
Closed search and invitation forms read the current roster when opened.
[Rendering checks](performance-requirements.md#chat-view-loading) cover
renewals independently of the host's event cadence.

Keep the [contact subtitle](../frontend/DESIGN.md) for draft or message
previews. Avatar dots and their descriptions carry presence. If the transcript
is absent, a visible contact can read one latest item under the current
desktop owner, with two reads in flight across the sidebar. Discard the
excerpt on exit and leave unread state and the transcript cache untouched.
A row in the viewport can still belong to a hidden or minimized window.
Defer new preview reads until the window returns and the row still needs one.

Keep pinned conversations, Message Yourself, online and reconnecting contacts
visible. Show up to five other offline contacts by default. Always fold
never-chatted contacts and those last seen more than ten minutes ago.
Use the native empty-contact deadline as positive evidence of no history.
Missing last-seen evidence alone does not establish an elapsed deadline.
Order offline contacts by chat history first, then most recent observation,
with unknown times last and stable ties. Summarize only folded rows and their
unread total. Place the disclosure after the visible contacts so expanding
it leaves those contacts in place. Expansion is local to the signed-in session.

Keep the last grouping input while the window is hidden and for at most
500 ms after activation. Release it on the first accepted foreground
presence result or failure. Only grouping and the stranded prompt use it.
Presence evidence continues ageing, and contact visibility and session
changes apply immediately. Preserve unchanged keyed rows. On order changes,
move visible rows and close gaps over 180 ms unless motion is reduced.
Cancel motion on hide or minimize. Skip position measurements while hidden
and never replay missed transitions. Preserve focus recovery independently.
Never retain removed rows for exit effects.

## Scope the first collaborative whiteboard to a direct call

Two people can sketch while talking and explicitly send a PNG to their direct
conversation. Live drawing belongs to the connected peer session. Long-lived
editable documents and group membership changes would require separate
ownership and recovery rules. See [call whiteboards](help/topics/calls.md#sketch-together-on-a-whiteboard).

Peers that agree on stream 2 in their authenticated direct-call offer and answer
create the ordered, fully reliable SCTP channel locally on both devices. Calls
with an older peer retain in-band negotiation and strict reliability checks.
Monterey WebKit reports 65535 for both unset limits on received channels, a
representation also observed with a finite limit. Accepting those values as
unlimited would lose the delivery guarantee for committed drawings.

## Allow a desktop-local discovery port override

Keep UDP 47474 as the desktop default. Save overrides per installation and bind
them at the next runtime startup. Keep the desktop control locked until the user
chooses to edit it, and require fresh identity verification before saving a
changed port. If binding fails, use the default and report
the actual port in diagnostics. This supports shared LAN configuration without
changing TCP selection or the managed post-office ports. See
[managed discovery ports](network-design-reference.md#managed-discovery-ports).

## Share the Mesh Foundation libraries through pinned dependencies

Keep the reusable Rust libraries together in Mesh Foundation. Pin the
coordinated release so builds resolve reproducible dependencies. Keep Mesh
Talk's product authorization and lifecycle in its adapters. Replication
defines its own transport interface so consumers can compose it with Mesh
Connect or another suitable channel. See [SDK ownership](architecture/sdk-business-boundary.md)
for the current dependency and update procedure.

Use the [SDK ownership decision](architecture/sdk-business-boundary.md#choosing-an-owner-for-new-or-changed-mechanisms)
when a consumer needs to customize or reproduce a shared mechanism. Revisit local
candidates when another consumer or a released SDK capability supplies new evidence.

Cross-repository acceptance uses committed consumer and Foundation revisions with
verified temporary Cargo patches. The release gate uses coordinated registry pins.
See [consumer acceptance](architecture/sdk-business-boundary.md#cross-repository-consumer-acceptance).

Count committed range IDs at the application SQL page boundary. Keep
[view lifecycle observations](ARCHITECTURE.md#operational-logging-and-diagnostic-exports)
separate from row changes so a rebuilt tree does not look like new traffic.

Use the SDK range summary wire codec for every application range index. Keep
authorization, prepared-view lifetime, and durable admission with the
application repository; a canonical summary does not establish custody.
A receiver may lease the ready outgoing index of its own live selection
when that subset covers all selected IDs and there are no staged invitations.
Keep the receiver checkpoint token independent. Never infer export permission
from a receiver index or matching counts across different selections.

## Keep early account maintenance notifications out of SQLite

Use the existing repository revision pair for scheduling before a pending
deadline when the leased writer confirms the same source epoch. Even a
cached SQL result previously required a connection callback. Keep the live
in-memory inputs, scheduled observation and completion checks independent.
Raw address churn can wake qualification. Keep the admitted peer routes in
the inventory observation and preserve the original deadline of both
settled and deferred work after an unrelated address change. Observing a
candidate never acknowledges a deferred group. Use the visible ID list
for maintenance and sibling selection. Check current grants and revocations
independently of the names and member counts used for display.
Keep a failed sibling inventory cursor for the next eligible poll. A
retained position alone cannot force a three-second maintenance turn.
Pending channels and ready binding pages keep their own opportunities.
See [account channel invalidations](performance-requirements.md#account-channel-invalidations).

## Check network deadlines before resuming a suspended turn

Sibling history shares the mailbox drain's deadline checks while keeping
its fixed allowance. A local overrun before a body request supplies no
evidence about relay health. See the [receive rules](network-design-reference.md).

Record mailbox transport failures in the last active phase after excluding
local deferrals. Derive the desktop total from the same fixed counters so
window rotation and a dropped observation cannot separate the two. Keep
older totals readable in [relay reviews](ARCHITECTURE.md#operational-logging-and-diagnostic-exports).

Slow TCP establishment can return a host or network unreachable error
before the outer deadline. Count it in the existing [speculative route
pause](network-design-reference.md) only for current background routes.

The route timing owner checks the clock before each poll. A timer and a
socket can become ready together after a scheduling delay. Recheck any
earned extension before resuming a control exchange or mailbox drain.
Keep whole-dial cancellation distinct from endpoint failure, and preserve
already completed business commits. See the
[session reuse contract](network-design-reference.md#session-reuse-contract).

## Use introduction distance as a relay ranking hint

A targeted exchange uses the known correspondent's fresh directory distance
alongside authenticated timing and retry state. A first timeout supplies routing
evidence even before a successful sample. Origin distance estimates forwarding
work, while timing observes the local leg and control exchange. A newer
authentication can raise the estimated exchange cost until another control
exchange succeeds. Route ordering and mailbox deadlines share this rule.
Retain the
configured healthy preference and rotate fallback relays because either direction
can have durable copies on other paths. See the [relay ordering contract](network-design-reference.md#c-relay-preference-failover-and-partitions).

### Bound production group recovery turns

Production callers use `request_sync_turn_paged`, which negotiates indexed turns
and reports explicit completion, continuation or policy limits. The original
`request_round_paged` remains an explicit legacy drain API for compatibility.
Its production fallback, `request_legacy_turn_paged`, caps transfers at 200 events,
1 MiB encoded bodies and eight protocol steps. It bounds preparation and inventory
admission; oversized old-peer responses are rejected before apply. Interrupted
legacy exchanges retire their channel and do not establish convergence. No
seven-day retention or control/key-event filter is introduced.

A zero-apply continuation can be a productive comparison page. Record
preparation and unfinished directions separately after a valid response.
Keep the remote preparation delay specific to repeated preparation replies.
Using the combined count for backoff would also delay healthy pagination.
Use the deadline already carried by the narrow continuation to distinguish
the first short wait from further preparation. This bounds repeated work
without retaining a peer history or slowing a fresh group or route wake.
The remote index can advance per request, so keep a finite retry even when
the local side receives no new records.

The recovery owner retains failed member identities for early retries within a
group. A quiet member that just completed a clean exchange is eligible again on
a fresh group wake, route change or periodic full repair. The
[scheduled work guide](architecture/scheduled-work.md) owns the retry bounds.
The early member retry shares no deadline with local discovery. Duplicating
its deadline in the local queue restarted completed scans even when the
network scheduler correctly skipped every quiet group. Retain per-group
reception on each failed-member retry and a separate full repair deadline.
A roster notification carries changed devices into the existing targeted
queue. Restrict route repair to matching accepted members of joined groups.
Roster changes still affect sibling invitation and acceptance, including
when a live route disappears. They do not by themselves invalidate settled
local plaintext, metadata or join history. An unrelated discovery must
neither reset the broad backoff nor advance the full repair deadline.
Network restoration still reconciles every group.
Control replay coalesces queued metadata notifications by group before
reading current state. A change while reading requires another pass. Scope this work
independently of pending retries and preserve the original repair deadline.
Broaden on lost scope or concurrent routing changes.
For a roster-only change, control recipients use the same exact device keys
as direct distribution. Determine scope from observed changes even when a
maintenance or metadata notification wins the race. Metadata keeps its own
immediate scope. Post offices remain shared destinations. Control
membership includes invitation and departure routes, so the joined-group
history filter cannot decide which controls need replay.

Private route and proof updates follow the same device selection. A single
directory revision could reopen every group for an unrelated endpoint.
Keep a bounded suffix at each writer and fall back to shared repair on
lost scope. A delayed roster notification retains its group IDs so the
expiry of a cooldown does not reopen every group. See
[scheduled work](architecture/scheduled-work.md).

A comparison-only continuation reuses the preceding local repair pass.
Keep fresh wakes, periodic sweeps and failed-member retries eligible for
local work independently of peer presence. Share one live read for a
settled local projection and its file queue. Keep publication and receiver
checks on each turn, including after a period of inactivity. A cached empty
result could hide a late retry or account change. See the
[group recovery budget](performance-requirements.md#compatibility-group-recovery-budget).

### Negotiate indexed group turns instead of truncating Have

New group peers negotiate a domain-separated fingerprint capability probe before
using dedicated range-summary/body frames. An old peer's ordinary unmatched
response opts out. Range limits, invalid snapshots or allocation pressure never
silently downgrade to a full Have exchange. The existing compatibility requester
can compare a qualified cached fingerprint, but mismatched inventory admission is
limited to 2,000 IDs and eight frames; large unsupported peers remain explicitly
limited rather than appearing converged.

The production source index contains only qualified outgoing SQL selection IDs,
not raw repository rows or pending-only Have contributors. Exact body requests
use the same selected outgoing rows, existing bounded dependency preparation,
current access checks and bounded body loader. A connection pins its source view while a turn
can continue. Return it to the existing qualified owner before acknowledging
a completed pull or completion in both directions. New probes requalify
pooled snapshots and qualified ordinary appends extend the
prepared prefix. Cold derived preparation, receiver indexes and checkpoints are
retained under the existing peer/scope-qualified owner across bounded turns.

Range turns support both directions through explicit role reversal. Each direction
reserves at most two summary RPCs plus its open/body exchange, 100 events and
512 KiB encoded event bodies. The entire reconciliation turn is bounded by 200
events, 1 MiB and eight RPCs; explicit custody/receipt confirmation remains its
separate existing bounded lane. Individual replies also respect the transport
frame ceiling. Up to 32 canonical leaf IDs amortize summary round trips.

`More` carries the actual local commit report, recycles a balanced session and
requeues group work fairly without transport-failure backoff. `Limited` remains
incomplete, parks for source/policy changes or sparse repair and grants neither
quiet/equality evidence nor custody. Unavailable IDs are deferred behind other
frontier work; a completed ID response is validated as an exact unique set before
commit. Local applied counts never include reverse-direction remote commits.

The existing frontend history projection already defaults to 200 records in
`frontend/src/store/conversationHistory.ts`. No seven-day retention filter or
cryptographic/control-event truncation is introduced.

For legacy exchange failures and range-turn continuation, see the
[indexed range budget](performance-requirements.md#indexed-range-preparation-and-continuation).

### Separate recent navigation from causal completeness

Remote recent/older pages use a distinct negotiated profile and the already
qualified outgoing Message selection. Default 200 records are capped further by
body bytes; membership, keys and dependency repair keep their existing lanes.
A recent page never establishes whole-group equality or custody. Missing external
parents keep canonical DAG admission strict: Blocked can expose older navigation
across a reported gap, without acknowledging rejected records as durably present.
The UI preserves the gap until an explicit fresh recent retry succeeds.

Disk-spilling encrypted SQL range summaries remove the full-history RAM index
barrier. They remain derived scoped data under selection lifetime, not cached
permission authority across restart. All local reads succeed before a checkpoint
frontier is advanced; storage errors are neither empty sets nor equality.
An unfinished builder may reuse a [bounded singleton digest](performance-requirements.md#indexed-range-preparation-and-continuation)
after reading the live edges and leaf. This avoids repeating up to 240
levels of SDK lifting without storing extra rows or changing the wire format.

Group range repair negotiates a v2 ordered dependency lane. Random ID discovery
can encounter children before parents; ascending qualified source ranks repair
those gaps without weakening DAG admission. Bounded parent anchors seek near
the missing dependency, while an acknowledged page cursor preserves progress.
Finishing that lane restarts Merkle comparison rather than asserting equality.
The encrypted derived index uses a soft SQL quota separately from the hard RAM
quota, so a large authorized group is not permanently excluded by idle caching.

While an ordered forward repair is active, defer reverse preparation for that
turn. This preserves its captured dependency prefix and avoids reconstructing an
unfinished reverse plan against a newer logical generation. Resume the reverse
lane after repair; neither deferral nor an exhausted repair page proves equality.

## Reclaim never-chatted contacts only after an offline grace period

Retain online contacts. Each observed transition to offline starts a new local
24-hour grace period, which reconnect cancels. Expiry deletes the unused contact's
pending record rather than preserving a permanent filter/tombstone; stale offline
routes cannot recreate it. Ever-chatted accounts remain protected after history
clear. Explicit hide/delete controls keep precedence. The
[contact policy](features/privacy-controls.md#discovered-contacts-without-chat-history)
owns the storage migration, bounds and recovery contract. Reuse existing roster
observations and contact-deadline scheduling; no separate cleanup worker or exact
timing guarantee is needed. Regressions cover lifecycle transitions, actual
metadata reclamation, history protection and unchanged-input no-write behavior.

## Native notification presentation

Prepare contact/group names and typed message summaries on the existing bounded
reception worker, before main-thread presentation. Reuse local favorites, signed
account profiles and retained verified routing identities; never expose a raw
fingerprint as a display-name fallback. Keep transport payload identifiers intact.
This replaces separate text/file title conventions without adding a renderer or
network dependency. See [notification previews](features/settings.md#native-notification-previews)
for privacy, language, resource and verification boundaries.

## Image text extraction uses system Vision

Ordinary macOS previews use system Vision region coordinates with WebKit text
selection inside the image transform. This keeps panning, zoom and clipboard
policy with the existing preview. A temporary transcript opens on demand for
keyboard selection and leaves the image unobstructed by default. VisionKit overlay adoption remains deferred
until native analysis completes reliably and all copy routes honor privacy
settings. Device support alone did not establish completion in background probes.
See [inline media presentation](architecture/module-boundaries.md#inline-media-presentation).

## Group notification muting preserves unread history

Group muting is an account-local device preference, separate from message reception
and read state. Ordinary muted messages retain recoverable unread history while
row and application badges project only attention-worthy messages. Existing
name-based mentions retain their notification exception; whole-message code
blocks do not contain actionable mentions. Native presentation applies current
settings under the existing session authority, preserving localized notification
previews. See [notification help](help/topics/notifications.md#mute-a-group) and
[module ownership](architecture/module-boundaries.md#group-notification-attention). Focused
policy and persistence regressions cover the contract; physical macOS/Windows
notification and resource acceptance remain pending.

## Wake private account access on privacy changes

The [account access worker](architecture/scheduled-work.md) waits for
its earliest peer deadline and for roster, membership or policy changes.
Privacy generation writers publish a coalesced wake to that single worker.
The atomic revision still qualifies each attempt, including after an
in-flight change. No periodic scan is needed to detect policy changes.

## Optional account authentication policy uses private account access

TOTP is account-scoped and disabled by default. Its versioned policy travels in
private account login records; local replay and throttle state never travels.
Authenticated installation uses generation CAS and rejects equal-generation
policy conflicts. Legacy records without security policy remain compatible;
explicit unknown formats fail closed. Setup requires fresh native identity
verification, one session/lock-bound pending enrollment, and confirmation before
durable activation. Initial confirmation accepts the same adjacent 30-second steps as sign-in and consumes the actual matched step. The password or native identity prompt authorizes the pending enrollment at setup. Confirmation consumes that authorization with the authenticator code, within the original session, lock revision and expiry. An expired setup requires a new enrollment, and retrying a failed start requires fresh identity verification. Linked devices reuse the account enrollment. An open settings panel refreshes on the existing scoped account-profile notification, and the initial setup command rejects an already enabled policy before generating a QR code. Authenticator labels use the shared login name. Native mutation results expose pending publication separately
from local acceptance. This does not provide independent protection against
password-plus-file compromise or distributed replay/rollback protection.

A completed linked-account restart requires the requested runtime installation,
including for older pairing flows without an adoption record. See the
[linked-account scheduling contract](architecture/scheduled-work.md#choose-an-existing-owner).

### Local TOTP recovery consumption

Recovery verifiers remain immutable policy configuration. Consumption is bounded encrypted local history scoped to the enrollment seed; same-seed imports preserve it, while a new seed resets it. Local proof attempts and consumption do not advance shared policy generations. Offline devices cannot guarantee globally single-use recovery codes.

Native acceptance selectors in src-tauri/validation.json exercise stalled begin, confirm and disable preparation through the command mutation path, plus signed loopback pairing and desktop policy installation. Preparation must permit session invalidation before release; stale operations must return errors without publishing seeds, policy or recovery consumption. Loopback evidence does not establish physical-machine interoperability, native authenticator behavior, or measured startup/idle resource budgets.

## Keep app icon libraries compatible with existing Marketplace clients

The schema-1 catalog exposes app icon libraries through optional
`appIconPacks` entries. Existing clients validate all entries in `packs` before
filtering by app, so that array retains its existing pack kinds. The desktop
loads icon libraries on demand and saves the selected image through the
device-local app-icon owner. See [Desktop app icon libraries](features/customization-packs.md#desktop-app-icon-libraries).

## Apply desktop icon themes as one device-scoped selection

Extended designs set optional desktop, tray, window and app-logo artwork in
a single saved selection. Missing artwork restores the corresponding default.
Windows and Linux use the selection’s full-color window, desktop or brand artwork
for a customized tray when available, falling back to the tray artwork. macOS
keeps using the tray artwork for its template icon.
The live Windows window selection sets both small and large window icons.
The optional display name follows the selected brand across login, lock, sidebar, About, document title and logo accessibility labels. About keeps the installed build identity. The macOS application menu and the tray open the same in-app About page as the sidebar, including when opening the main window from the background.
Advertise extended archives through `appIconThemePacks` because older icon-pack
readers reject images they cannot find in the legacy manifest. Keep signed
bundle resources and OS-managed app identity outside the runtime selection.
Appearance settings put installed choices first. Opening the marketplace loads the selected category on demand. Theme, avatar, sticker and desktop icon browsers share the local user’s source subscriptions. Contextual avatar and sticker browsers return to their picker; desktop icon designs apply directly.

The default circuit M uses an open blue ribbon, a suspended mint point and
two hollow terminals. Generate the Classic launcher, transparent in-app mark
and maskable PWA artwork from [one vector source](../src-tauri/icons/README.md).
The six other built-in presets retain that geometry with their own palettes
and backgrounds. The menu bar uses a separate monochrome template.

The macOS default-icon selection keeps its preset separate from imported themes.
The renderer owns built-in preview pixels, so the host sends only the preset
identifier for those previews and retains native Dock artwork separately.
The macOS plug-in owns its system-hosted tile. It reads the saved preset and
redraws on notification. The tile automatically uses imported desktop artwork with the selected preset as its fallback. Launchpad can retain its built-in preset. The running application's Dock artwork retains its
custom theme owner. Verify host redraw and visible Launchpad pixels separately.
See [Desktop app icon libraries](features/customization-packs.md#desktop-app-icon-libraries).

## Include the offline icon kit in every macOS package

Treat built-in icon selection as part of the default macOS app, including local
source builds, Stable, Nightly and automatic updates. The existing icon generator
runs through Tauri's common pre-bundle hook; nested code is signed with the effective
identity before Tauri seals the host and creates native artifacts. Missing kits
fail acceptance instead of producing an app that silently hides the controls.
Native verification owns signatures, architecture and complete resources; portable
release acceptance binds the launcher and complete kit between DMG and updater.
Keep visual Dock/Launchpad evidence separate from package structure. See
[built-in defaults](features/customization-packs.md#built-in-defaults-on-macos).

## Share renderer refresh scheduling within each WebView

Register snapshot recovery through the existing refresh owners. Serial reads and
activation-based reconciliation share the nearest deadline and lifecycle listeners.
Read watchdogs, chat and contact expiry, and trailing contact refresh also use
the shared timer. Each business owner retains its clock, visibility, retry, and
stale-result policy. View-owned list reads apply the same visibility rule to
scoped events, paged continuations and recovery wakes. A local favorites
mutation owns its list refresh and identifies its notification to other readers.
Only delivered activations reset durable deadlines. Linked preferences check
the current category before reading account records and preserve local edits
across a pause. See [scheduled work](architecture/scheduled-work.md) and
[preference recovery](network-design-reference.md#push-driven-reconciliation-and-recovery).

## Drive and Bridge work wake from their lifecycle owners

Drive uses connection-scoped progress hints and native authorization changes for
active transfers. Snapshots keep their existing restart ownership through
retirement. Bridge directory renewals run only while registration is allowed.
Within a directory response, carry verified origin signatures across persistence
and recheck the participant and lease at publication. The [origin disclosure
contract](network-design-reference.md#optional-registration-origin-disclosure) owns these checks.
See [scheduled work](architecture/scheduled-work.md) and [Drive recovery](features/backup-recovery.md#google-drive-backup-and-restore).

## Reuse verified registration evidence during relay forwarding

Verify the immutable registration origin once per received proof. Keep it
inside the existing directory entry and check the current participant and
lease on each use. Forward only the original signed data. Each receiver
performs its own verification. See [registration-origin disclosure](network-design-reference.md#optional-registration-origin-disclosure).

## Scope federation comparison to proven mailbox changes

After two post offices confirm equal inventories, consecutive committed appends
can identify the complete set of affected federated mailboxes. Keep this proof
in the endpoint lifetime and fall back to a full comparison on uncertain history
or visibility. A local-only arrival can then avoid durable inventory staging.
See [federation refreshes](network/post-office-federation.md#unchanged-federation-refreshes).

## Require fresh-node idle evidence in full-scope Linux CI

Reuse the already-built node and existing smoke budgets to catch gross idle
regressions before merge. Enforce measurement and evidence outcomes in the final Linux collector so independent archive consumers still execute. Retain the measured values and fail on unavailable
evidence. Syscall frequency helps investigate repeated work and includes IPC.
The [benchmark contract](evals/README.md#linux-headless-idle-resource-benchmark)
defines the workload and the separate native measurements.

## Measure post-office idle storage over a full hour

Use separate process disk read and write budgets for a populated, converged
post office. Keep the tighter controlled CPU target and use the field CPU
threshold to trigger investigation. Record the effective workload alongside
the OS counters. Keep repeated custody probes on the shared relay pager, with
a demand-grown 16 MiB cache target inside the headless memory budget.
See [headless post-office nodes](performance-requirements.md#headless-post-office-nodes).

## Reuse confirmed mailbox dispatch across ordinary appends

Read a completed publication from the primary and optional reserve under
one profile guard. Only a primary miss permits fallback. Keep the payload,
changed usage counters and reserve cleanup atomic. Attribute shared writes
to their producers so a replacement can be distinguished from a lookup.
Before evicting a primary publication for a completed one, prefer a reserve
save that fits without eviction. This keeps alternating scopes reusable even
when receive progress leaves only one primary publication slot.

Record the last contiguous dispatched rank under the repository's ordered
generation and the authenticated mailbox checkpoint. The exclusive upload
owner also retains the contiguous acknowledged rank while a stream is
unfinished. Requalify it on reconnect so the next completed checkpoint
includes work from earlier streams. Explicit custody requests
still obtain a current answer. The calling layer can use the answer established
in that exchange. Indexed private-file dispatch uses its known manifest to select
the recipient's identity supplement. Peer-wide discovery stays with the shared
reconciliation owner. See [incremental mailbox synchronization](network-design-reference.md#incremental-opaque-mailbox-synchronization).

A retained receipt may wait for a changed author binding or changed outbox
evidence. Keep only bounded, expiring retry hints in the profile delivery
owner. The session and delivery owners share a bounded admission rule
with separate state. Overflow runs normally without displacing every
earlier wait on the next rotation. A hit leaves the durable queue untouched.
Reopen and authenticate before committing any outcome. An unresolved storage
failure cannot establish a wait. See [desktop resource limits](performance-requirements.md).

Private file retry pacing may reuse an unchanged scheduling observation
to defer a failed destination or continue a clean, admitted transfer on
unchanged routes. A reused observation cannot qualify a new failure cooldown.
Keep consent and route authority with the worker and the indexed store. See [scheduled work](architecture/scheduled-work.md).

When preparing a file consent control, read the signed decision and its action
sequence from the same selected row. A legacy policy generation cannot establish
action identity. Recheck each selected upload under current authority.
See [desktop resource limits](performance-requirements.md).

## Reuse authenticated relay connections across completed control exchanges

Negotiate sequential reuse separately for directory queries and federation.
Keep the authenticated identity, endpoint and policy bound to each retained
connection. Under TCP capacity pressure, reclaim the oldest eligible idle outbound
connection needed for a slot and preserve other reusable routes.
Preserve independent round deadlines and the original presence lease.
Retire an idle outbound federation connection before its remaining lifetime
would shorten the next round. Keep the server lifetime cap for older clients.
The `idle_checkout_preserves_the_whole_next_round` regression and the
[loopback reuse tests](../crates/mesh-talk-core/src/postoffice/federation/indexed/reusable.rs)
cover the last eligible checkout and retirement.

Wait for the current V6 acceptance before sending a conditional inventory
offer, including on retained connections. Overlapping these writes saved
one round trip in an empty loopback exchange but did not establish a
delivery improvement across sites. Compare recipient and receipt timings
separately before changing the ordering again.

Keep a negotiated mailbox selection usable across a bounded append to its
existing members. A delivery can progress even when the original comparison
can no longer certify equality. The [conditional inventory rules](network/post-office-federation.md#unchanged-federation-refreshes)
keep both completion stamps fixed and reject any expansion of the selection.

Preserve a full federation page across a small append race only when the
existing digest still describes its exact original contents. Reuse the
[append checks](network/post-office-federation.md#unchanged-federation-refreshes)
inside the selecting transaction. Keep the new work pending and require
fresh evidence for equality. Watch tokens, delta cursors and digest selection
share the repository's checked scope version within each observation.
Completed retirement can leave a version even when no mailbox remains.
While reclamation is pending, reuse the local retirement observed during
origin correction. Keep this mismatch out of network requests for this
exchange, continue other transfers and withhold an equality proof.

Preserve local admission for short attachments. Their compatibility
origin encodes a deadline and cannot correct local first-seen metadata.
When investigating a repeated inventory mismatch, [verify the running
budget](network/post-office-federation.md#verify-the-indexed-office-budget)
and the failing phase before changing client retry or retention policy.
Check the staged executable against the latest managed budget before an
update. Rebuilding with identical arguments can still shrink the storage
envelope when a compile-time setting is lost. Compare pressure and expiry
within a single process when investigating renewed replay.

Measure [relay activity](network/post-office-federation.md#opt-in-ingestion-observation)
at completed rounds and committed maintenance steps. A managed observation
uses two snapshots in the existing loop so operators can separate warmup
from an hour of service without enabling recurring SQL tracing.

A participant reconciliation drains a pairwise relay mailbox once and updates
both message and receipt projections from that exchange. See the
[relay session contract](network/post-office-federation.md).

## Compare history work and incoming requests in the same windows

A lack of IPC and outbound file probes can coincide with incoming file
availability requests and account history publication. Subdivide the
existing [offline owner comparison](ARCHITECTURE.md#operational-logging-and-diagnostic-exports)
by observed negative custody replies and background probes. Keep request
and callback counts separate. Reuse the recorded counters without another
desktop query, timer or identifier.

## Bounded local diagnostics

Attribute desktop database work to the initiating future at the runtime
boundary. Shared storage helpers serve multiple workflows. Keep a fixed
unattributed bucket, count frequent sites independently of write and time
rankings, and measure connection acquisition separately. See the
[host window contract](ARCHITECTURE.md#operational-logging-and-diagnostic-exports).

Desktop diagnostics use two fixed archive positions to preserve write order, retain only a drop count after failed writes, and read a bounded tail on demand.
Support summaries contain fixed fields and counts. The raw local preview remains
available for deeper investigation. Managed macOS relay output rotates in the
node that owns the file descriptor. Both paths reclaim space on writes without
an idle maintenance timer. See [operational logging](ARCHITECTURE.md#operational-logging-and-diagnostic-exports).

## Offline contact timestamps survive desktop restarts

Persist the local observation time for known contacts so offline labels include
time spent outside the app. Fresh discovery still owns every online indication.
See the [network design reference](network-design-reference.md).

## Mailbox protocol and post-office ownership

Keep the desktop and dual-role headless CLI on the shared core library. The
application protocol package owns mailbox RPC and watch frame bytes, including
the watch token. The indexed post office adapts its storage to the existing
mailbox service port. Participant sessions own request policy and response
validation. Preserve connection-scoped negotiation, resource admission and
legacy fallback when changing either side.

### Device calls across post-office sites

Keep one-to-one signaling transient and addressed to authenticated devices.
Use the bounded native route through at most one transit office. On both public
hosts, allow only a single sealed frame per foreground receive permit.
Bind both devices to the same account and mailbox and require a fresh shared
visit ID. For PWA WebRTC use a separate visit for each complete, encrypted
SDP description. Match reciprocal device permissions on the selected
foreground socket and verify the peer signature at the caller. Keep local
microphone checks separate from transmitting call audio. Recheck expiry after decryption because a browser may
suspend timeout clocks. A WSS handoff grants no call or remote-control authority.
A visible desktop viewer may retry one interrupted visit with a new
identity and fresh checks. Never transfer input authority or queued actions
across visits. See [remote recovery](requirements/remote-control-requirements.md#attended-viewing-prototype).

Pin up to two call ICE issuers locally per account. Let WebRTC check actual
candidate pairs instead of rating a relay by its credential response time. A synced message routing
preference cannot authorize contacting a STUN or TURN provider. Fetch
credentials only during setup and discard results after a policy change.
The PWA starts each call dialog in direct mode. Only an explicit relay
selection approves the displayed, pinned office as issuer for the call.
Require a signed challenge and a fresh setup visit on the foreground socket.
Keep the grant local to setup and outside invitations, history and custody.
Keep media in WebRTC with optional site-managed TURN credentials and no
per-call changes to host routing tables. Group meetings reuse the sealed
device-addressed envelope and independently require both devices to have
accepted membership in the named group at each endpoint. See [call deployment](network/post-office-federation.md#one-to-one-call-deployment).

## Mobile browser text through a same-account node

Only a signed-in desktop or interactive account node issues a phone
invitation. Configure one to eight distinct canonical HTTPS origins on the
shared browser router behind a trusted loopback proxy or opt-in native LAN TLS.
The first origin is the invitation default. Preserve this order for offline
transfer. The shared Rust policy bounds the list and rejects ambiguous entries.
Each host checks canonical serialization with its URL parser. Scope mobile
credentials and subscriptions to the actual request origin. Persist this
origin on every record and preserve it in each signed snapshot. Reject
untagged records even when only one origin is configured. The native
installation owns one identity
per local hostname across account sessions. LAN offices and built-in desktop
HTTPS use the machine’s mDNS name for invitations and certificates. An
IPv4 listener checks local and peer addresses per connection so renewing a
DHCP lease cannot strand the service or its upstream connector. Discovery
uses the same checks. On macOS, enabling the hosted preview also scopes the
shared phone listener to the single eligible physical LAN interface when
available. A USB debugging link can otherwise win the TCP handshake before
the address check rejects it. Bind the interface index before listening and
keep checking both endpoints. Pair the scoped socket with a loopback-only
socket on the same port when available. The host browser may resolve this
name to loopback first. Both sockets share one accept loop, TLS identity,
authorization, connection limit and shutdown. Do not open another wildcard
listener. An explicit launcher selection must resolve
unambiguously or the gateway stays unavailable. No background DNS polling
or certificate rotation is needed when only the address changes.
Keep the server key private, discard
the CA key after signing, and never silently replace a broken identity. Only the
installed account serves the shared browser router. Limit native HTTPS to 16
connections, four seconds for TLS and 30 seconds for one request per connection.
Keep the certificate-only code separate
from native account export. Put it in the URL fragment, remove it on load and
require confirmation before contacting the displayed gateway. The portable
mailbox API accepts separately authorized LAN and hosted offices. Selecting
one affects the current conversation only. A custody receipt and a recipient
receipt have distinct meanings.

On an authenticated desktop QR request, probe only the configured gateway
with one TLS handshake (three-second timeout, no HTTP request or retries).
Recheck the session before issuing the code. Include a transient leaf
fingerprint, validity dates and desktop verification result, or an unavailable
marker. For managed LAN TLS only, include the public root that signed the
active leaf (at most 768 DER bytes) and its SHA-256 digest. Validate the digest locally and show
it for visual comparison with the desktop, without transcription. Release the
download URL on replacement or dismissal. Setup and a signed connectivity
check can outlive the two-minute invitation. Enrollment still requires a
fresh, explicit confirmation. A camera link and a forwarded link are
indistinguishable to the page. A selected contact travels as a lookup hint,
never a trusted recipient key. A linked phone accepts contact scans only for
its existing gateway, keys and account, consumes a fresh invitation on tap
and verifies the recipient through the signed lookup. The untrusted fragment grants no trust,
does not pin a rotating certificate and never enters enrollment or storage.
The phone still requires browser TLS and the signed gateway challenge.

Restore the IndexedDB binding before showing onboarding. A phone that links
in another tab can resume on foreground return. A separate Home Screen app
scans in its own storage context and keeps its device keys there. An expired
invitation never invalidates a saved binding. A linked phone opens its last
chat or a signed contact picker. The authenticated contacts request has its
own signature domain and consumes a fresh challenge. Return at most one
current native announcement per other eligible account, newest first, up to
64 per page, without IP addresses, saved aliases or history in the public
identity. A tap rechecks the exact device and account via the existing
recipient lookup before opening a chat.

The paired desktop owns private contact nicknames. Return them separately,
sealed to the authorized phone and bound to the challenge and ordered
verified devices. The phone caches the projection in its encrypted directory.
A nickname edit compares the previous value at the desktop before committing
to the same account preferences used by the desktop UI. Preserve the signed
profile name for verification and search. Never publish nicknames to contacts.
Keep routine routing automatic. The PWA chat shows identity, conversation
and delivery progress. Put node state and troubleshooting in connection
settings, reachable from Settings and the chat details sheet.

Drive and the browser gateway recheck the peer account on the authenticated
channel after dialing. Each feature retains its own authorization. In
particular, a browser messaging grant cannot serve as a Nearby Posts session
or a Drive read grant. The browser and public offices use the Rust mailbox verifier. Keep
[Web Crypto event operations](../packages/web-protocol/event.js) in the
installed shell and exercise the forwarding CLI verifier separately against
the same vectors. Only endpoints derive payload keys and check the expected
mailbox signer. Require a signed profile on every paired desktop contact
list row. The phone can send its current history version on reads and reuse
rows only after the desktop confirms the version in a sealed response.

Keep the phone on the existing signed DM format. Display ordinary text and
the fallback text carried by a version-one MTB2 sticker. A protected, expiring,
unknown or malformed body gets a placeholder only after the browser verifies
the event, opens the ratchet and checks the account route. This lets later
replies arrive without exposing restricted content or fetching artwork.

### Keep federation transport separate from account delegation

Admit distinct discovery accounts at the same pinned service with separate
authority, sessions and checkpoints under the existing four-route limit.
Only one route publishes the shared directory. Preserve the original grants
when onboarding another account. The [target policy](architecture/shared-client-office-architecture.md#proposed-authorization-for-federated-delivery)
uses a user's explicit federation scope and operator-managed peer membership
for opaque transit. It requires a scoped inventory before activation.
Keep legacy bridges explicit until then.

### Separate public mailbox device and bridge authority

A [desktop route](network/post-office-federation.md#connect-a-signed-in-desktop-to-a-public-mailbox)
uses the signed-in device's certificate, explicit peer list and current
direction policy. Bind it to the installation and account before opening
a connection. Install the approved set together. Share a single bounded
outbox attempt across offices. Keep subscription wakes, read progress and
latency evidence separate for each office and correspondent. Reuse the native bridge's pinned HTTPS challenge, page and
custody checks. The desktop owns its outbox and receive position. Store progress in the
encrypted participant receive cache, bound to the account, both endpoint
devices, office identity and origin. A missing checkpoint permits replay
through event admission. A cursor never proves custody or delivery. A bridge
owns relay ingress. Never infer a bridge grant or cross-account read
permission from a device grant.

### One phone enrollment across same-account desktops

Store the opt-in LAN endpoint under the local owner, cryptographic account
and desktop device. Do not replicate listener settings between computers.
Explicit launcher overrides take precedence. Restart to change a listener.
Revoke an individual phone through the running grant owner so that pending
authorizations and account-signed withdrawals remain ordered. List active
phone grants from that same signed directory. A sibling can accept a phone
without a local pairing record and must also be able to revoke it.

On desktop, label grant and sync rows with account-private device information.
Load it once per visible roster and discard late results after an account or
view change. Only the gateway inventory supplies revocation targets. Confirm
the full device ID even when a name is available. Keep sync progress distinct
from presence and surface failures and pending transfers outside idle groups.

Enroll a phone once. Each full desktop holds the account signing key and
its own device keys. A browser keeps its own keys and receives only a
device certificate. The account signs a separate messaging grant binding
both phone keys. Replicate the grant, its withdrawal and each gateway's
HTTPS origin in the mandatory private device directory. Publish the gateway
only after listener preparation. Reserve independent directory space for
eight configured suggestions and eight live LAN listeners. A full configured
list must still allow local discovery. Keep connection and lease limits
independent of the number of candidates. The signed gateway record includes the optional
public LAN root and bounded office suggestions. Keep private keys, peer
lists and device grants out of the suggestions. Validate a private issuer
against its advertised host and require user verification for system trust. A desktop must
enable its listener and verify both the certified device and the current
grant. Offline replicas learn withdrawals on synchronization. Enabling a
gateway confers no public mailbox, Drive or remote-control permission.

The phone checks a nonce-bound directory signature and the selected
computer's challenge before disclosure. Keep foreground sessions separate
by desktop identity. A new operation may choose a healthier desktop.
Persist the selected desktop with the encrypted submission before sending.
An ambiguous submission must return to that same outbox. Independent
desktop outboxes can assign different native IDs to one phone request.

The selected desktop opens authenticated, sealed phone requests and uses its
ordinary account outbox. Bind each request ID to the phone key and reuse it
after response loss. The desktop delivery worker owns the first attempt even
if the phone disconnects. When local socket pressure outlasts the live
wait, the desktop restores one ordinary retry for the exact untransmitted
payload. Do not depend on a phone resubmission or a new presence event.
Advance the desktop history revision once per new
acceptance so the open conversation can refresh without a restart. Return only
recent eligible text and delivery evidence.
A recipient needs no browser RPC. Exercise an independently built current recipient with no phone grant.

Keep contact presence, forwarding node reachability and delivery evidence
separate. The route display uses existing foreground operations and a
user-initiated identity check for one node. Do not poll saved alternatives.
Network labels describe the address only. Keep up to 32 drafts and short
previews per tab in memory. Browser navigation state contains only view names.

Use the native signed roster for service discovery and .local for hostname
resolution. A paired phone can request a nonce-bound gateway directory with
a conditional content digest before selecting any contact. Keep signed contact
pages for earlier clients. The primary computer can withdraw sibling offers.
A standby can contribute additional routes while isolated. An account-approved
LAN phone can also ask a LAN office for directly observed HTTPS listeners.
Only return pinned Noise replies with matching LAN issuers. Never forward
another office's recommendations recursively. A WSS wake conveys no authority.
Keep live office suggestions scoped to their connection. The phone alone writes
its installation-bound encrypted copy of desktop office hints, separately
from contact pages. A hosted office can return that opaque copy but cannot
enumerate the private LAN or authorize a new route by replaying it.

The signed contacts response binds both the gateway list and office suggestions
to the request nonce. The responding desktop can append live LAN offices using a
policy-checked Noise query on a contacts request. Recheck authorization after
the network wait. Keep transient listeners out of synchronized device records.
Link confirmation enables automatic account probes. Show a dismissible
summary after enrollment when the signed directory contains additional
computers or office suggestions. Keep a suggestion distinct from a verified
route. Reuse desktop readiness after offline recovery to refresh the signed
directory without leaving the conversation or changing its draft.
Verify the pinned office and a read using the phone's own grant before adding a
route. Preserve separate permission for restricted mailboxes.
Allow a user to verify all listed identities before opening a chat. Use
the same signed challenges as individual checks. Keep the results in the
open directory view and exclude mailbox proofs and access requests.
An operator may authorize the entire account or delegate a single mailbox.
While on backup, reuse foreground checks to probe the computer at most every
30 seconds or on explicit refresh. Return only after an authorized chat read
and a second check for pending submissions and receipts. Before custody,
new browser mail may retry its original signed event within the intersection
of its saved and current approved offices. A single-office pin still needs
explicit authority to move. Keep retries separate from receipt ownership.

An office receives only opaque mail. Linking with automatic setup enables signed
checks of desktop recommendations. Existing installations can opt in by
verifying all suggestions. Restricted offices retain manual setup. Keep
ambiguous desktop submissions with their original delivery owner. Publish
short-lived signed device presence through the approved directory while the
phone is unlocked and visible. Directory visibility, custody and delivery are
independent. See [office setup](network/post-office-federation.md#browser-access-and-public-post-office).

Office capacity protects new mail by expiring old ciphertext first and
then reclaiming only the earliest local admissions needed for space.
Use the same [eviction rule](network/post-office-federation.md#ciphertext-eviction)
on public, LAN and desktop offices. A bounded ID history discourages immediate
reimports. Completed federation rounds can still report mismatches while
an eviction marker prevents readmission. Check custody per ID after cleanup.
Offline recipients can miss evicted mail. Device history is independent.

An expired office introduction removes the route. It must not erase an
authenticated browser mailbox binding. When an account DM is accepted, include
a route-less recipient with an exact, unambiguous current account binding and
an established DM session or a signed browser identity. Apply current privacy
policy and deduplicate by device before committing the existing outbox. Never
turn this evidence into a dial address, live presence or a delivery receipt.
This also covers prior office-only contacts whose last proof carries the
office port. Do not replay completed account messages to newly learned devices.

## Give the desktop forum its own page

Long reading and editing sessions need a stable list and independent navigation.
Keep the network reader scoped to the page. The encrypted participant database owns the explicitly saved draft and
revision markers for each account and device. Hosting another authorized
device’s synced revisions requires a separate local hosting choice. The existing
[author and offline-copy rules](architecture/communication-channels.md#nearby-posts) still apply.

## Keep nearby publishing in Mesh Talk

Nearby Posts uses Mesh Talk accounts and Foundation-backed secure sessions.
The author account owns the revision history; authorized synchronized devices
can publish it under their own explicit sharing scopes. LAN opt-ins retain
their original audience on upgrade. Readers retain private offline copies.
A reader can distribute an exact signed revision only with a separate
author signature and explicit device-local consent. A withdrawn saved
copy remains private. A carrier can relay the signed withdrawal.
A known carrier is a retrieval hint only. Keep author identity, read markers
and the live permission check independent of the device supplying the bytes.
See [Nearby posts](architecture/communication-channels.md#nearby-posts).

## Keep forum discussion available without the post author

The [native discussion session](architecture/communication-channels.md#native-discussion-sessions)
separates signed grants, discovery, local actions and explicit sibling pulls.
[Ordinary participants](architecture/communication-channels.md#direct-discussion-exchange)
exchange their own signed actions in both directions after one consented
offer matches. A source prefix accelerates recovery only while it verifies
against retained evidence. Keep progress disposable and independent per
direction. Only the author account controls the original post. Keep permission
to carry others' interactions separate from permission to serve a revision.
[Indirect exchange](requirements/forum-discussion-requirements.md#p3-indirect-exchange)
uses one grant and actor per ordered stream. Apply signature and privacy
checks to the original actor. Bind checkpoints to the supplying device
and account as well, and charge that account for newly retained bytes.

The [desktop discussion reader](requirements/forum-discussion-requirements.md#p4-desktop-discussions)
uses one local page and a commit notification. Keep provider requests
explicit. Derive parent excerpts under the current reader policy and remove
them on deletion. The earlier development format marks restricted counts
as partial when the bounded actor scan cannot establish the visible total.
Selective discussions expose no vote count.

When a carrier advertises more actors than the checkpoint cache holds,
avoid rotating the entire cache for unchanged short streams. Recompute
the offered prefix from at most four complete local records for that
actor and grant. Missing evidence or a different order resumes ordinary
inventory. Keep the [capacity rehearsal](requirements/forum-discussion-requirements.md#p5-release-limits)
under the same quotas as production.

Expire synchronization progress independently of votes. Retain verifiable
parent links and withdrawal evidence in the first design. A higher counter
after rollback can hide an unseen cancellation, and a fresh reader cannot
verify ancestry from IDs alone. Apply backpressure before dropping required
evidence. See the [retention decisions](requirements/forum-discussion-requirements.md#what-can-be-discarded).

Keep [selective relay](requirements/forum-discussion-requirements.md#selective-relay-prototype)
isolated during evaluation. An author prefix cannot describe an arbitrary
subset chosen by a carrier. Check the authorized set and fetch missing
objects by ID. Existing likes and whole-discussion settings grant no
per-object relay consent.

Evaluate a short ID list for small offers and partitioned summaries for
large ones. A flat inventory can exhaust a turn before the first request.
A fixed hash array repeated by every one-item source is expensive too.
Keep both workloads in the [selective relay experiment](../tools/forum-prototype/README.md#selective-relay-at-scale).
The production switch point remains open.

The [adaptive experiment](../tools/forum-prototype/README.md#restart-and-adaptive-partitions)
persists disposable comparison state with the content it describes.
Invalidate outgoing summaries on changes in public eligibility and incoming
coverage on loss of retained evidence. Recheck authority on every connection.
On overflow, subdivide the entire range before claiming complete coverage.

In the [multi-source experiment](../tools/forum-prototype/README.md#multiple-suppliers-and-small-catalogs),
reuse evidence of local possession by content and scope across suppliers.
Keep permission and direct availability specific to the current supplier.
Bound short lists and completed comparisons independently. Recheck short
lists against current rows and invalidate durable comparisons when evidence
is lost. A full cache should survive a sweep of already covered catalogs.

Evaluate [relay reach](../tools/forum-prototype/README.md#propagation-across-changing-contacts)
from confirmed local receipts along time-ordered contacts. Keep post and
comment choices independent. A carrier of a comment can serve a device
that obtained the grant elsewhere. It cannot bootstrap a fresh reader
without a path for the post. Never infer a global audience from a local
source observation or silently select the parent post.

Measure [replica survival](../tools/forum-prototype/README.md#replica-survival-and-loss)
with current public offers and a new reader. Missing a contact cannot
establish extinction. Private retention can support a later explicit
selection. Neither eviction nor a repeated download renews a cancelled
choice. Local scarcity can inform a suggestion within free storage, but
cannot authorize publication or displace a saved object.

For [native selective relay](architecture/forum-selective-relay.md),
separate a reader's reviewed revision from the provider and permission
updated during a refresh. Use a distinct signed policy for new discussions
because the current grant admits votes. Verify a complete post and grant
path independently of individual reply sources. Require the
[cutover checks](architecture/forum-selective-relay.md#cutover) before
changing existing behavior.

The [R1 post path](architecture/communication-channels.md#optional-redistribution)
keeps the author's ongoing redistribution setting and binds a reader's
choice to one exact signed version. A provider change preserves that
choice. An edit or new attestation requires review. Pause legacy reader
flags on upgrade because the original reviewed version cannot be recovered.

The [R2 selective grant](architecture/forum-selective-relay.md#native-selective-discussions)
uses a separate signed policy and isolated storage. V4 sibling pulls carry
only the account's own actions. Keep relay pins out of that journal.
Commit verified removals of known bodies before unrelated admissions so
storage pressure cannot bring back text or advance an incomplete page.

The [R3 public exchange](architecture/forum-selective-relay.md#direct-selective-exchange)
uses an independent V5 probe. Separate exact post-source checks at join
from subsequent per-object supply. Match advertised grants and request
objects by connection-local index. Prioritize signed closure and removals.
Keep private saves out of the queue and retain no per-supplier receipt
ledger. Share the participant queue and turn budget with legacy exchanges.

The [R4 desktop](architecture/forum-selective-relay.md#desktop-relay-controls)
uses one selective writer and keeps earlier development discussions read-only.
Registering the desktop disables legacy public exchange. Published builds
keep discussion sessions disabled pending qualification. Permit optimized
local acceptance only with a development identity and explicit compile-time
opt-in. Preview the optional
post locally and leave it unchecked. Commit the selected comment and exact
post together in the participant profile. Stop either separately, even
after clearing the reading cache. A bounded retry receipt acknowledges a
prior commit without reviving a revoked choice.

Build forum tag chips and excerpts from the same bounded signed preview.
Use a captured separator in [post presentation](../frontend/src/features/chat/nearby/postPresentation.ts)
because the macOS 12 system WebKit can reject lookbehind on the first
populated row. Include that state in [native checks](ai-coding-reliability.md#test-selection-and-browser-observations).

For [R5](performance-requirements.md#selective-relay-capacity-and-fairness),
adjust only the next V5 inventory page from a confirmed request. Retain
one bit for a dense request and one for any visible removal in the first
pass. Reset them with the corresponding scan. Reuse the bounded supplier
positions and evict before allocating another entry. Never infer durable
possession, eligibility or a public count from these hints.

Use [V6](architecture/forum-selective-relay.md#direct-selective-exchange)
only for manual pulls. Amortize connection setup over one live inventory
page. Retain the four-object frame, turn byte limit and deadline. Advance
only the committed prefix at a byte cutoff. Keep the queue and proof
passes at four objects to preserve fairness and removal ordering.

For [physical forum acceptance](architecture/communication-channels.md#optional-redistribution),
pair each LAN leg with signed announcements and renew presence through
the discovery transport. Keep normal expiry in force across long scans.
Require author process exit before the carrier reopens its profile and
the fresh reader joins. Count protocol bytes separately from discovery.
Check installed desktops with normal multicast discovery. Reserve directed
discovery for the fixture's dedicated UDP endpoints. An authenticated TCP
connection alone cannot establish the LAN presence required for sharing.

## Keep local GUI validation off the developer’s foreground desktop

Local automation shares the developer’s keyboard and pointer. Select background-safe
fixtures and agent-desktop accessibility actions for routine native checks. Run
focus-dependent acceptance scenarios on a dedicated desktop to preserve their
coverage. The [platform validation guide](development/platform-validation.md#run-routine-checks-without-activating-the-desktop) owns the execution rule.

## Viewer-controlled message concealment

Desktop users can mark individual messages for temporary, explicit viewing on
their current device. The local display marker applies across content types and
leaves sender protection and synchronized message history intact. The Rust desktop
host commits these markers in the local user's profile. The renderer holds an
in-memory projection and imports old WebView markers only when the host has no
record. Delivery also commits its scoped ledger and cursor in the host before
acknowledging a new prefix. See
[Hide a message on this device](features/privacy-controls.md#hide-a-message-on-this-device).

## Browse avatar libraries by their contents

Use the first avatar in each installed library as its cover, alongside the
localized or imported library name. The preview follows the visible card's
lifetime and reuses the selected gallery's image. Keep the catalog metadata-only.
On narrow screens, wrap library choices and scroll the gallery vertically.
Library management uses the dialog body and returns to the selected library.

## Bind unlimited recall to the original send

Keep the two-minute default. Private chats require a request and a matching
acceptance from the other account. The requesting account automatically confirms
a still-open proposal. Certified devices share these decisions even when message
history sync is disabled. Either participant can stop future use.
Only the current owner changes group policy. A stop preserves earlier grants
and a later start never upgrades unmarked messages. Preserve the author check,
expiry, membership checks and visible tombstones. The conversation shows a
persistent warning and eligible messages keep an individual indicator.
Ordinary chat remains usable during recall reconciliation. Show verification
progress and retry in recall details, or at invitation acceptance where the
decision depends on the rules. Keep confirmed warnings visible during refresh.
A local recall reports a request, without implying removal on every device.
Filter expired results at read time, including placeholders, independently
of scheduled cleanup.
See [Unlimited recall](help/topics/delivery.md#unlimited-recall).

## Recall ordinary file messages

An author can recall a validated attachment within the same two-minute window as
a text message, including while transfer is pending. Recall identifies the
message in its conversation. It does not erase copies already saved by recipients.

## Keep direct-call summaries in each participant’s account history

The device participating in a direct call checkpoints a private account document on connection and finalizes it at termination. Its monotonic clock measures elapsed time. The peer and local account scope the record, and the personal conversation deletion floor scopes its visibility after clearing history. Certified siblings exchange summaries under the History sync policy after advertising support. Signaling and media remain ephemeral. See [direct call history](help/topics/calls.md#direct-call-history).

## Large attachment transfer and retention

Ordinary file and folder transfers accept up to 118 GiB of encoded payload.
The bound follows the current 60 KiB MRF1 control frame. With 1 KiB
reserved for headers and snapshot expansion, 59 KiB of bitmap can describe
118 GiB at 256 KiB per chunk. A larger envelope needs paged availability
and bounded index construction. Post-office quotas stay independent.
Both endpoints check the declaration before accepting chunk work. Above the
200,000-ID legacy inventory, a compatible original sender can serve signed
chunks in sequence from the receiver's durable prefix. This avoids building
a whole-file inventory before the first byte. Bounded range reconciliation
remains available for replicas and older peers. The file card remains in the original conversation. A failed
send without a committed card is dismissed by its local client ID.

Keep participant attachment ciphertext in a separate append file per transfer.
Index it only after syncing the extent. This preserves signed chunk identity
and restartable delivery while keeping attachment-sized BLOBs out of SQLite
and its WAL. Keep existing inline records readable and reclaim large completed
downloads in bounded transactions. See [attachment storage](ARCHITECTURE.md#device-local-attachment-exports).

Group uploads without an event ID show progress above the composer. Only
history events and actionable failures belong in the attachment timeline.
Keep each send distinct by client ID while awaiting its operation result.
This also applies to photos and folders regardless of transfer mode.

On the sending device, prefer revealing the original over exporting another
copy. Original locations belong to the [local attachment projection](ARCHITECTURE.md#device-local-attachment-exports).
An original may have been edited since sending. Its location and the saved
destination of the sent snapshot are independent. Never match by filename.
Recover missing exports only on user request, using retained content or
existing authorized download sources. Never read a sender’s original path
as a fallback for a completed transfer.

Post-office custody for attachments above 64 MiB expires three days from the
signed file offer, capped by any earlier message expiry. Plaintext custody uses
its signed grant. Encrypted custody separates the payload from the file card
in a pairwise mailbox that exposes a short-retention marker and deadline.
Reuse the existing relay maintenance owner for bounded daily reclamation.
Resume and federation preserve the deadline. See
[offline custody](architecture/attachment-transfer.md#offline-custody-retention-and-recall).

History Data measures retained transcript records and file cards. Ordinary
attachment bytes and transfer state are excluded. Standard backups keep cards for files, folders and inline media.
Only independently retained Favorite attachments carry contents by default.
Explicit local migration also includes eligible attachment bytes and portable
account documents and preferences. The destination creates a new device.
Google Drive and standard exports retain their existing budgets and formats. See [Backup and recovery](features/backup-recovery.md).

## Direct transfer in a private conversation

Keep the [open attachment menu](architecture/attachment-transfer.md#live-direct-transfer)
stable while routes refresh. Previous observations may preserve layout but
cannot authorize a transfer.

Message Yourself stores an encrypted attachment before any device selection.
Each authorized linked device can later request that version from a certified
source. Use the existing attachment policy and recall checks for both ordinary
and direct retrieval. A direct pull must verify the retained manifest even for
an explicitly selected plaintext stream. The immediate-send shortcut remains
independent of card sync. Private live invitations can target one exact device
or let the first consenting eligible device claim the single stream.

Keep ordinary attachments and [single-device live sessions](architecture/attachment-transfer.md#live-direct-transfer)
separate. Both support encrypted and plaintext bodies. Ordinary personal
attachments always stay encrypted. A live send to another certified device
or a private peer requires explicit acceptance and a save receipt. It has
no recoverable message or custody obligation. Use authenticated Noise frames
by default, require explicit plaintext selection and never downgrade.
Whole-file SHA-256 is optional independently of frame authentication.
A routed LAN or VPN can supply the direct device connection. A post office
cannot relay it. The app does not assert how the VPN carries packets.

Use bounded `sendfile` on macOS and Linux for plaintext without SHA-256. Keep
Windows live sends buffered because `TransmitFile` consistently increased
elapsed time in paired Windows 11 to macOS LAN tests. Retain buffered
reception and hash the exact outgoing bytes in the reader when verification
is enabled. Legacy plaintext framing is unchanged.

## Chunk-addressed file transfer protocol (v2)

The [attachment transfer architecture](architecture/attachment-transfer.md) is the current
implementation reference for both modes. This decision records mode compatibility,
native I/O choices and storage ownership.

The direct attachment protocol addresses file ranges by chunk index. The
manifest records the whole-file checksum, chunk count, chunk size and
transfer mode. Legacy Raw carries per-chunk hashes in the manifest. PlainTcp
keeps its manifest compact. New MFM7 offers require author-signed digest pages
bound to the file version, layout and page index.
Legacy MFM6 PlainTcp uses the original author’s authenticated channel to carry
the digest with each chunk. Direct transfers keep payload bytes outside the
event log.

The manifest binds the transfer mode:

- `Encrypted` is the default. Indexed AES-GCM protects the event payload, and
  the existing encrypted delivery and opaque custody paths continue to apply.
- `Raw` is the legacy direct mode. Its payload has no separate AES-GCM layer
  and is still sent in Noise frames.
- `PlainTcp` is an explicit private or group attachment choice. Noise authenticates the peer and
  carries the offer, requested indices, per-chunk digests and final receipt.
  The file ranges between those frames are readable by anyone on the network
  path. Older peers cannot decode this mode. The sender never attempts
  plaintext for an encrypted or legacy Raw manifest.

Sender-side group attachment receipts reuse signed consent across both payload
modes. An explicit page read can refresh reachable devices directly on LAN.
Live progress stays transient and bound to the exact accepted receipt; the
expanded, foreground page owns its bounded refresh. A signed completion is
still required to confirm delivery. For PlainTcp, group recipients use a
preferred first digest page to spread initial payload acquisition without
durable group assignments. Encrypted recovery retains signed-parent order and
spreads replica probes while preserving a lane for an eligible author. See
[attachment receipt evidence](architecture/attachment-transfer.md#push-pull-and-destination-selection).

Ordinary PlainTcp files use an MFM8 endpoint card and an immutable mixed
snapshot. The post office receives the embedded MFM7 projection. Exact snapshot
bytes own native range proofs, retention cost and retry progress. Restored bytes
own export length and checksum. Previous file cards retain their original
interpretation. See [attachment transfer](architecture/attachment-transfer.md#payload-modes).

PlainTcp uses the existing authenticated TCP connection. A matching, approved
manifest determines each exact range length. Linux and macOS send ranges
from a profile-owned source snapshot using `sendfile`. Windows uses overlapped
`TransmitFile` with an independently opened snapshot handle per send turn.
It retires outstanding requests before releasing their native handles. Linux
receives the ranges through a nonblocking pipe and `splice`.
Windows and macOS receive directly into bounded, writable views of a
preallocated part file. Those views remove the application staging buffer and
separate file write, while the socket receive still copies into the mapped
pages. Native kernel and filesystem behavior can also copy internally.

PlainTcp bounds individual I/O waits and the final checksum exchange. A
size-derived absolute cutoff applies to the legacy framed mode. Custody
allocators may yield explicitly so another recipient gets a turn. Windows
keeps cancelled overlapped requests with their completion owner and publishes
staged attachment files with same-volume write-through moves. Abrupt power-loss
behavior remains a separate filesystem acceptance check.

For ordinary TCP, Linux `splice` keeps the payload in kernel space, and its
[pipe-to-file implementation](https://docs.kernel.org/filesystems/splice.html#c.iter_file_splice_write)
can move or copy pages. The macOS [XNU receive path](https://github.com/apple-oss-distributions/xnu/blob/main/bsd/kern/uipc_socket.c#L3456-L3458)
copies socket data into the supplied view. Windows overlapped receive can
[avoid an intermediate copy when buffers are posted before data arrives](https://learn.microsoft.com/en-us/windows/win32/winsock/overlapped-i-o-and-event-objects-2).
Bytes already buffered by the transport still require a copy.
[Winsock Registered I/O](https://learn.microsoft.com/en-us/windows/win32/api/mswsock/nc-mswsock-lpfn_rioreceive)
receives into registered memory and gives no TCP-to-file zero-copy guarantee.
Retain bounded file mappings for the Windows and macOS TCP receive path.

For ordinary encrypted attachments, amortize storage sync and round trips
within the existing signed-chunk format. Direct sends prefer the negotiated
original-author page on eligible transfers and retain the existing reconciliation
fallback. Push and pull share the [receive-window contract](performance-requirements.md#outgoing-file-preparation)
with the native attachment repository. Ordinary encrypted media can share
ordered pages after the required first-chunk format check. Retain per-event checks
for special visibility, protected images and sticker aliases. Choose the
[storage kind](architecture/attachment-transfer.md#chat-images-and-video) before signing a
new offer while keeping automatic receipt limits independent of storage.
Preserve the original digest on retries of existing group operations.

Show private and group sends in the conversation immediately after handoff.
Preserve the local row key through exact event reconciliation. A temporary
lack of file metadata must never create an upload tray or prevent a later
draft. See [attachment presentation](architecture/attachment-transfer.md#chat-images-and-video).

Keep the signed media intent distinct from automatic receipt, playback and
export. The [chat media policy](architecture/attachment-transfer.md#chat-images-and-video)
admits bounded video by default with an account-local opt-out. Preserve verified
photos and videos in encrypted local history within the media protocol budget,
including larger items subject to file consent. Archive the exact staged bytes
before publication. Keep exported copies independent of chat cleanup. A poster
failure leaves playback available.

Keep [partial media reads](architecture/attachment-transfer.md#preview-an-incomplete-attachment)
ephemeral. Only the original author supplies an independent image derivative.
Video decoders can seek using original-author signed chunks from permitted
replicas. No preview can establish custody, completion or a verified export.

Group relay dispatch settles the captured request on the first verified custody
success and cancels alternative exchanges. Deadline ownership stays with the
bounded payload exchanges. PlainTcp starts with the first usable source and
lets additional handshakes join existing work. Both payload paths adapt batch
counts within the current wire ceilings, with signed recovery advancing fast
cursors only from a qualified original-author prefix. Sources prioritize early
unclaimed chunks so the receiver can commit consecutive signed records in one
transaction. Sparse replicas still contribute whichever missing chunks they hold.

The receiver keeps one mapping per active lane, covering at most 4 MiB
plus one chunk at a window boundary. Linux also holds one pipe per lane.
Each receive verifies authenticated chunk digests from the file-backed pages,
flushes data, and advances the native profile's bitmap in batches of up to
256 chunks. PlainTcp adapts the batch size within its wire ceiling using the
time to receive, verify and sync a full batch. It hashes the completed part
before publishing and returning completion. The sender can publish up to four
pending snapshots. It syncs
the payload and its appended digest index before committing the outgoing
delivery intent. The journal owns retained snapshots, and a reopened profile
loads the source only when pending delivery needs it. Completion, recall and
local erasure retire the source when no active destination needs it. Profile
open reconciles orphaned preparations against the recovered journal.

The native profile owns the part, bitmap and receive digest index. Each
receive reserves space before requesting bytes. A bitmap checkpoint follows
the data and proof sync. Up to four different files can have native receive work.
Each multi-source download leases disjoint digest pages to up to four authenticated
lanes. A failed lane returns its unfinished page for reassignment. Each active
lane adapts its requested batch size. A shared bitmap owner records only synced
chunks. Final verification reads the completed mapped pages once before publication.

Sources include the signed author, eligible group replicas and authorized post offices.
Certified devices on the same account use the established attachment exchange with the
original signed index. The attachment menu offers plaintext as a one-send choice in
private and group conversations. Group operations bind the selected mode to their
signed manifest and preserve it across execution and retry.

An indexed post office records signed, per-recipient custody grants in its encrypted
profile. The grant binds the exact manifest, publisher, recipient device, relay,
and expiry. Plaintext bodies and signed indexes stay in native files. One relay can
share the retained body across multiple grants for the same publisher and manifest,
with a bounded count of grants and charged disk bytes. The relay physically reserves
the payload before requesting it. It can resume unfinished uploads after reopening
and serves retained ranges to the authenticated recipient. A custody acknowledgment
means the relay verified and synced the body. The recipient's signed completion uses
the existing file-consent control path after the receiver has published verified bytes.
The grant names an account signing key for withdrawal. A committed sender recall
queues the exact file scope in the encrypted recall store. Linked devices can sign
withdrawal, and the attachment worker retries known relays after route recovery or
profile reopen. A relay preserves the withdrawal through the grant lifetime to
prevent replay, denies further ranges, and reclaims the bytes when no grant remains.
See [communication channels](architecture/communication-channels.md).

## Retain Favorite attachments independently of downloads

The local account owns encrypted Favorite files and may relocate their payloads
without moving the profile key or changing the chat download directory. A message
receipt reports attachment retention separately. Use the transfer size limit for
streaming, the inline limit for preview and the archive limit for backup. Keep
the logical capacity budget optional and never evict live files automatically.
See [Favorite lifetime and storage](features/favorites.md#lifetime-and-files).

## Separate local unlock from office access

Keep desktop pairing authoritative. Scope WebAuthn verification to the configured
PWA origin and an authorized device. Persist the local PRF gate separately from
the office credential. The native public relay verifies WebAuthn with
`webauthn-rs` and stores its credential in the encrypted relay profile.
Keep challenges ephemeral and recheck device authority after verification.
Only a matching device, mailbox and operation may consume a challenge.
For subscriptions, bind the token, endpoint and both push keys. Consume
the match before verification so a failed response cannot be replayed.
Change the local data-key envelope on an exclusive maintenance launch
before admitting writers. Only direct-key legacy stores need an atomic
record migration. Keep device signing and exchange identities stable.
The live page owns the shared IndexedDB connection and key handles. Do not
cache mutable ratchets across writers. Read the last committed checkpoint
under the existing conversation lock. See [PWA app lock](network/post-office-federation.md#pwa-app-lock).
A slide or tap only starts verification. Changing protection always requires
an explicit button. Keep legacy per-chat alerts scoped to bridge deposits.
An account-authorized phone can separately opt into device alerts for its
exact conversation mailboxes, including direct and federated ingress. Pin
that provider across chat route changes. Commit native alert deadlines with new custody and use
the HTTP listener lifetime for sending. Preserve the subscription revision
across handoffs and guard completion against replacement. Send Web Push
only to the validated provider endpoint and reject redirects. Verify
dispatch at the Worker network boundary. Treat notification delivery as
advisory. See
[mobile alerts and verification](network/post-office-federation.md#mobile-alerts-and-verification).

## Upgrade compatible browser identities across skipped versions

An IndexedDB schema version alone cannot identify the stored exchange key
format. Restore a readable, non-exportable native X25519 pair in place for
early installations and their historical sessions. Keep the wrapped format
for new identities and the shared protocol. Stop on an incompatible format
without replacing keys or deleting records.
Report a busy window separately from a newer database. See
[browser installation storage](network/post-office-federation.md#pwa-app-lock).

## Separate automatic delivery confirmations from chat alerts

Preserve custody, authenticated delivery and live wakes for quiet envelopes.
Request quiet receipts on new account texts from both native and PWA
authors. Preserve the recall grant prefix and choose the request once,
before fanout. Older senders retain the receipt format they can open.
Carry the disposition under the mailbox signature
through every relay. The office learns this distinction. It cannot identify
a receipt from an opaque legacy envelope. Keep real replies eligible even
when they follow a confirmation immediately. See
[quiet delivery receipts](network/post-office-federation.md#quiet-delivery-receipts).

## Voice messages in chat

On macOS, offer device-local transcription from the recorder's existing microphone
stream. Keep interim words out of draft storage and translation. Commit only a
final result to the unchanged originating selection. The composer sends text
and the audio preview sends one take, optionally with explicit, editable text
inside the same encrypted attachment. Keep this choice on the take. Never copy
the conversation draft into the attachment. Keep the recording available
on recognition failure. The recognition language and hold shortcut belong to
the account on this device. Store automatic transcription separately from the
language. A legacy nonempty language enables automatic transcription until an
explicit choice is stored. Manual transcription and language overrides apply
only to the current recording. Late activation replays the bounded encoded take
after stopping, without another microphone request or a second live audio buffer.
Check local recognition on opening the recorder or General settings, changing
language, or returning from an explicit settings link. Probe at most ten menu
languages plus the system locale, without opening audio, prompting or polling.
A missing local capability does not prove that a model is missing. Offer the
Keyboard settings path and keep the original audio. Only retry a requested
transcription on the same take and language, subject to the draft edit guard.
See [voice input](help/topics/send-files.md#send-a-voice-message).

Use the [bounded encrypted media path](architecture/attachment-transfer.md#chat-images-and-video)
for recordings sent by explicit action after capture stops. Keep both takes until the user chooses one. Attachment intake holds up to four session-only drafts of two 2 MiB takes each. Switching chats stops the microphone, finishes encoding and restores takes only under their original conversation key. Session or identity changes clear them. Playback indicators are local hints for up to 512 recently played messages per renderer, never delivery or read receipts. A recipient can listen in place without accepting
or exporting a file. Only a playback gesture starts a reader. Keep the duration
in the existing signed basename so list rendering never needs to open audio.

## Keep foreground wakeups separate from message delivery

Reuse mailbox proofs, cursor reads and the existing bridge writer. LAN and
public offices accept the same negotiated phone renewal frames. Retain
HTTPS and long polls for older or unavailable sockets. A desktop can renew
an unchanged, verified online projection with a signed hint bound to the
current subscription. Selecting a chat does not restart an unchanged
account renewal deadline. Account bridges separate presence
renewals from mail and reconcile both directions on reconnect. Only verified
mail and signed custody receipts authorize cursor progress. Keep legacy HTTPS
reconciliation available. Select alternatives from the conversation's
consented routes, never the global picker or a suggestion alone. Pin desktop submissions before dispatch. For browser mail, preserve the
sealed event and its original approved set across retries, and honor revocations. An unchanged
inbox head can suppress another fetch while a locally committed delivery
receipt still needs submission to the same office. See
[foreground notifications](network/post-office-federation.md#foreground-phone-notifications).

## Separate the group roster from group settings

Members owns profile lookup, invitations, removal and ownership transfer.
More opens group settings directly. Keep shared information and history
before device preferences and activity. Put confirmed departure and dissolution
at the end, outside the roster. See [channels](help/topics/channels.md).

## Keep Chrome translation separate from messaging

The independent Chrome client uses Native Messaging and a same-user Unix
socket on macOS. Start a development desktop with `MESH_TALK_CHROME=1` to
enable the listener for that process. Without this flag there is no listener.
One explicit request translates text into Simplified Chinese using only
installed Apple language pairs. Require the same unlocked desktop session
at admission and delivery. The bridge has no agent, chat, online provider
or credential access. Browser translation remains a separate user choice.

The socket trusts the local OS user, including other processes running as
that user. Restrict Chrome registration to the companion ID. Do not extend
this trust boundary to online calls or automatic subtitle sessions.
The listener sleeps on accept, handles one 32 KiB frame at a time and
limits input to 4,000 characters. Allow one second for input and twenty
seconds overall. No polling, transcript storage or startup model downloads.
The companion repository MeshGrove/mesh-talk-chrome owns PROTOCOL.md.

## Keep one Copy action for the current selection

The message menu copies the original or a passage selected before the pointer
gesture. During message selection, the toolbar owns Copy and uses current
messages in conversation order. Keep translation commands on the separate
language button, including when the message already has a translation.
See [copying messages](help/topics/history.md#copy-messages) and
[chat translation](features/settings.md#desktop-chat-translation).

Keep message rows and the history surface available for focus recovery
without drawing full-width outlines. Show keyboard focus on the bubble or
action button. Focus the More button before opening its menu so the
[shared focus owner](architecture/module-boundaries.md#dialog-focus-ownership)
can restore the opener without overriding a newer control.

## Require explicit selection for online chat translation

Use Apple on supported Macs and leave translation off elsewhere by default.
Never silently fall back to another service. Switching services clears automatic
translation and draft previews. Check the effective device policy before
dispatching online text, including the peer, target and purpose. Keep online
requests in the desktop host and exclude them from messaging and sync.
Offer up to ten named AI Translation profiles per device profile. Keep the original
relay identifier and credential in the first slot. Show profile names in chat
so different models at one endpoint remain distinguishable. Limit each comparison
to the primary and two other sources, including Apple and Google in the count.
Each AI profile uses OpenAI-compatible Chat Completions and a
Bearer key. Keep the key in the OS credential store. Bind credentials, queued
requests and cache eligibility to the configuration revision. Replacing the
profile revokes its automatic and draft permissions across affected chats.
Comparison is opt-in for one message or one conversation. All selected
services follow the primary service's visibility and direction rules, including
when scrolling through earlier messages. Stored service selection times remain
compatible with older profiles and do not filter messages. Never scan history in the background. Only the primary
AI service may receive earlier messages with explicit permission. Device defaults
cover direct chats only. Require separate consent per regular group or per
manual request. Resetting a group clears its context grant. Assign speaker
numbers within each request and omit stable member identifiers. Use a bounded window of already loaded rows preceding the
visible target. For replies, use only the eligible parent within that window.
For other messages, slide the window by position across pauses. Elapsed time alone does not establish a topic change. Bind one-time consent and cached results to the exact context.
Changing the service or replacing its profile clears the grant. Keep drafts on the primary
service and keep one independent queue per service under the shared cache budget.
Keep translation defaults next to the interface language in Appearance & language.
Keep conversation overrides in More. A blank model delegates selection to the relay.
Only the synthetic setup request may discover an advertised default or automatic
alias when the service requires a model. Never choose a catalog entry by position.

Link the Swift bridge into the desktop executable. Hardened ad-hoc builds lack
a signing team and cannot load a separately signed custom translation library.
Keep system Translation frameworks weakly linked and create the SwiftUI host
on demand on macOS 15. Keep device preferences and authorization in
the Rust desktop host. Conversation overrides take precedence over device
defaults. Only an explicit action can copy a draft preview into the editor.
The unlocked account session owns bounded results above page navigation.
Unmounting any chat view must preserve them. Restore exact automatic results
during policy reads, but require current approval for new work. Never cache authorization,
drafts or expiring messages. Drop results on lock and account changes.
Keep draft language optional and inherit the message target by default.
Draft translation has three modes independent of reading. Off hides the action
but allows a one-time shortcut. Manual reveals the action without granting
automatic uploads. Auto-preview retains the existing preview grant. Older
profiles without a manual preference continue to follow their preview flag.
A composer shortcut or icon authorizes one translation of the selection or
draft using the primary service. Automatic preview remains a separate grant.
Tab accepts a ready preview. Neither action sends a message. Reuse a matching
preview, invalidate delayed replacements on edits, and retain at most one
undo step in the mounted editor. Store the shortcut in device account settings.
Keep chat translation in More for direct and group chats, even when enabled.
Show the target there and keep identity-change warnings visible in the header.
See [chat translation](features/settings.md#desktop-chat-translation).

## Share protocol code below the browser and office entry points

Keep service, bridge and browser imports directed toward shared modules.
Release the native and Worker adapters with the current protocol and store
schema on fresh profiles. Build the Worker and Node adapter with the shared
Rust request, envelope, certificate and admission rules. Retire prototype paths
as the shared implementation passes current-build acceptance. Preserve current account authority, receipts
and cursor progress across restart, expiry and interrupted delivery.
The opt-in native public profile owns account-keyed custody and per-envelope
expiry inside the leased relay database. The relay maintenance owner reuses
its existing deadline loop for public expiry. LAN mailbox ordinals and
public account cursors have distinct owners.
[Offline restore](network/post-office-federation.md#restore-a-public-account-into-a-stopped-native-relay)
binds the original signing identity and origin. Commit authority and custody
together under the relay lease. Reject unsupported state and overlapping
grant sources. Never infer the cursor high water from retained envelopes.
Store sealed phone directories in the public account's encrypted profile.
Keep the device and mailbox in the key. Commit a signed device denial and
directory deletion together. A delegated grant retains its issuing bridge
so revoking that bridge also withdraws the authority it supplied.
An account bridge may discover routes but cannot create or refresh them
by forwarding mail. Retain absolute route deadlines in the public profile
and snapshot. Keep short-lived signed presence packets out of both.
The dedicated relay owns separate import and export checkpoints in its leased
profile. Scope each checkpoint to the pinned office, account and mailbox.
Commit local custody and the import checkpoint together. Enable export
explicitly, snapshot retained envelope IDs before forwarding and advance
after verifying upstream custody or applying an exclusion. Join admitted
work before releasing the lease.
For phone-gated publication, the existing LAN presence authority verifies the
configured phone's signed lease under the same local denial owner used by
HTTP. Commit the approving phone, historical exclusions and export boundary
in one relay transaction. Resume that approval on restart. Lease renewals
update directory presence through the live session and preserve the original
lease expiry.
For account discovery, require the local account and bridge grants and the
public office's pinned revocation issuer. Use one inventory subscription.
Schedule durable custody work only for mailboxes admitted by the current
inventory. Apply signed device denials through the LAN denial owner before
reconciling those routes. Retain absent cursors for one retention window.
See the [implementation plan](architecture/shared-client-office-architecture.md).

## Separate desktop update preparation from installation

Eligible desktop installations can prepare signed releases while chat stays active.
Only a user restart action may hand off to the installer. Keep cached bytes disposable
and renew trust from the current release on reuse. Preserve the two-base catalog for
existing clients when publishing [extended Stable coverage](updates.md#incremental-download-preparation).

## Keep one modular core and explicit host authority

Keep `mesh-talk-core` and NodeRuntime as one modular core with subdomain owners.
Tauri and PWA remain adapters, while protocol authority stays with the core.
The SDK supplies reusable mechanisms, while Mesh-Talk retains business policy,
delivery, custody and recipient evidence. See [ADR 0003](adr/0003-modular-core-and-host-authority.md).

## Classify TURN as explicit site-managed call infrastructure

TURN media relay and mailbox-backed call signaling are opt-in site-managed call
paths with pinned issuers, fresh approval and expiring credentials. Native WebView
media and three-site topology remain unverified evidence gaps. See [ADR 0004](adr/0004-opt-in-site-managed-turn.md).

## Keep sequential sessions and eventual convergence as the current contract

Bounded exclusive sequential session reuse remains current. The product target is
authenticated eventual convergence over retained data and authorized paths, not
global linearizability or complete history on every device. See [ADR 0005](adr/0005-eventual-convergence-and-session-contract.md).

## Bound release evidence and federation revocation claims

Native WebView media and three-independent-site behavior require physical evidence
before production-complete claims. Federation revocation remains bounded by the
current snapshot and relay restart behavior, while short-lived TURN credentials
converge through expiry. See [ADR 0006](adr/0006-release-evidence-and-revocation-latency.md).

## Keep cross-site routes explicit and coturn site-managed

Supported cross-site deployment requires a configured routed path or approved
federation graph. Coturn is site-managed, receives short-lived device-bound
credentials from the office issuer, and remains separate from conversation
authority. See [ADR 0007](adr/0007-cross-site-routes-and-coturn-trust.md).

## Keep originals in merged chat records

Use the existing encrypted chunked archive for selections containing files.
The [forwarding owner](features/message-forwarding.md#merged-record-format)
defines media admission and size limits. A message frame cannot reliably carry
even several thumbnails. Zoom must use the original retained image bytes.

## Resume federation when local inventory becomes ready

Use the [committed readiness epoch](network-design-reference.md#push-driven-reconciliation-and-recovery)
to shorten at most one local preparation retry per completed exchange. Preserve
independent pressure history and the expiry of unused authenticated sockets. Ordinary mail changes and a remote peer's
preparation result cannot establish local readiness.

## Measure federation retries from first dispatch

Health episodes begin after a failure and omit preparation waits. Keep those
semantics and measure slow completed exchanges separately in the existing
scheduler, with a shared reporting limit and no identifiers. See the
[logging contract](ARCHITECTURE.md#operational-logging-and-diagnostic-exports).

## Recover a missed federation acknowledgement

Keep the preceding completed comparison for an exact append proposal from
the same peer. This bounds recovery work when the requester missed an
acknowledgement. Only the latest comparison can skip inventory directly.
See [conditional inventory](network/post-office-federation.md#unchanged-federation-refreshes).

## Keep manual-lock desktop sessions visible on focus

Continue checking native lock status on foreground return. Manual locking
hides the chat before invoking the host, so keep the existing view and input
focus while checking when the current user's loaded settings disable both
automatic triggers. Cover the shell and portals while checking any automatic
or unknown policy, since native locking can precede notification. A failed
status read still locks the session.

## Use upstream D-Bus releases for both Linux clients

The [Linux D-Bus dependencies](ci-maintenance.md#linux-d-bus-dependency-review)
can use the upstream security fix on both major versions. Keep the blocking
plugins on the fixed registry release until they migrate to the native
clients’ 6.x API. Cargo owns source checksums and cargo-deny checks advisories.

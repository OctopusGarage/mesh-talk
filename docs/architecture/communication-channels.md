# Choosing a communication channel

Use this guide when adding a feature that sends, synchronizes or retrieves data.
Start with the audience and the evidence the caller needs to return success.
Mesh Talk's public Node operations express these choices today. In Rust and on
the wire, `channel` also names a group conversation. Preserve that existing meaning.

## Temporary chats

New temporary chats use the mutable MTCT1 invitation with the MTTEMP01 ID
prefix and 24 random bytes, even when inviting just one account. Use the
existing account invitation capability and disable join history for every
temporary invitation. MTTEMP01FIXED002 and MTCT2 remain reserved for older
fixed pairs. Continue answering their version 2 capability probe and enforcing
their immutable membership during replay.
Both markers precede two big-endian u64 values
(inactivity interval and absolute ceiling in milliseconds, zero for absent)
and the membership snapshot. Older readers cannot decode this invitation.
Only authorized message and file manifest headers in the channel projection
advance the persisted deadline. An owner dissolution closes it permanently.
Offline convergence depends on delivery of those events and device clocks.

The renderer shares the chat deadline scheduler. Native expiry repair selects
up to eight due dirty conversations by index per turn and reuses the local
erasure path with conversation-scoped header pages. The small policy row
survives cleanup for replay. Total work still depends on the selected chats'
history sizes. No new idle task or periodic network traffic is required.

## Recall agreements

Each private agreement belongs to a pair of accounts. MTRP2 transports a
bounded account-signed decision inside an encrypted device event. The proposer
automatically confirms a matching acceptance. Cancellation invalidates the
proposal, even if a delayed acceptance arrives. A stop closes the interval at
its earliest signed end. Devices compare signed wall times, so clock skew near
a transition can affect eligibility. An offline peer learns of a stop on sync.

Certified siblings exchange the signed decisions in the mandatory account
directory, independently of message history. These records disclose the two
account IDs, proposal and decision times to those devices, without chat bodies.
Older clients cannot establish this agreement. Ignore experimental MTRP1
acceptances because they lack account signatures and confirmation. The local
publication queue survives interrupted fanout and retries on peer reconciliation.

A text ID combines the account grant prefix and a random suffix. File offers
reference a signed event for the same grant on the destination route. A new
device can create that reference without another consent prompt. The reference
alone cannot authorize recall. Group controls use the owner-authorized metadata
index and a signed parent on sends. When the index is catching up, preserve
normal causal parents and send without adding a rule from an incomplete index.
A later lookup still requires the effective signed owner rule among the original
parents. The enabled flag is public group policy
metadata. On-demand reads use exact grant lookups and the active conversation
uses existing desktop invalidations. No policy heartbeat or history rewrite
is needed. Local durable acceptance cannot prove remote application. See
[Unlimited recall](../help/topics/delivery.md#unlimited-recall).

## Choose by delivery requirements

A recorded voice message and a live call can carry the same voice. The
recording must arrive intact, even after a disconnect. Live audio has a
playback deadline. Recovering a call means hearing the current speaker again.

| What travels | Current path | Evidence that matters |
| --- | --- | --- |
| Durable chat message or attachment offer | Private or group event delivery | Local acceptance gives a message ID. Recipient delivery needs separate evidence. |
| Attachment bytes, including ordinary chat images, voice recordings and video files | [Resumable chunks](attachment-transfer.md#payload-modes) over authenticated TCP connections, encrypted by default, with optional post-office custody | The receiver verifies the complete object. An offer, custody receipt and local export each prove a different step. |
| Call invitation and negotiation | Short-lived device signals over direct Noise or a live forwarding route | A ringing acknowledgement proves the invitation reached a device. Expired invitations cannot ring on reconnect. |
| Live audio or video | WebRTC for direct calls and compatible group voice. [Shared-route group voice](../help/topics/calls.md#group-voice-meetings) distributes encrypted per-speaker tracks over UDP. | Check advancing received audio samples or decoded video frames independently of signaling and connection state. |

A [paired phone](../help/topics/link-devices.md#pair-a-phone-with-the-browser-gateway-preview)
can exchange account messages through a computer or post office. Phone presence
and mailbox reachability do not establish a direct file route or media support.
[Live file offers](attachment-transfer.md#live-direct-transfer) require a fresh
direct route and recipient consent. Keep their first-frame dispatch separate
from phone submission and retrieval on the authenticated connection.

Peer identity and discovery can serve several paths. Each path still checks
its own authorization, reachability and recovery rules. For example, a
[call whiteboard](../help/topics/calls.md#sketch-together-on-a-whiteboard) exchanges
edits over a WebRTC data channel. Sending the sketch as a PNG starts ordinary
attachment delivery. See the [roadmap](../roadmap.md#calls-and-file-transfers-on-shared-networks)
for work on bandwidth contention.

## Choose an existing entry point

| Feature intent | Entry point or owner | What the caller can rely on |
| --- | --- | --- |
| Read a public, personal or group share, an office publication or an encrypted replica | [Mesh Drive](../features/mesh-drive.md), `drive_browse_scope`, `drive_download` and `drive_replica` | Direct authenticated requests check the publisher's access policy. A verified download commits a new local file. A replica receipt only records acceptance by one office. Sending an independent copy uses attachment admission. |
| Send a durable message to another account | [DM admission](../../crates/mesh-talk-core/src/node/dm.rs), `enqueue_to_account` or the applicable authorized/protected variant | One logical message ID after durable acceptance. Delivery tracks eligible devices separately. Use this for ordinary person-to-person chat even when several devices are online. |
| React to or recall an account message | [Account reactions](../../crates/mesh-talk-core/src/node/reactions.rs) and [recalls](../../crates/mesh-talk-core/src/node/recall.rs) | The feature validates the target and commits its local effect. Network attempts follow successful authorization. See the compatibility behavior below. |
| Publish a message to a group | [Group admission](../../crates/mesh-talk-core/src/node/channels.rs), `enqueue_channel_message_reply_expiring_if` | Admission uses current group authority. The group delivery owner handles distribution and recovery. |
| React to or recall a group message | [Group message actions](../../crates/mesh-talk-core/src/node/message_actions.rs), reached through the reaction or recall API | Device-scoped actions seal for the current member set and recheck membership and epoch at commit. Account-group operations preserve their own admission and replay evidence. |
| Change a group announcement or membership | [Group metadata](../../crates/mesh-talk-core/src/node/group_metadata.rs), `set_channel_announcement_if`, or the corresponding [invitation and acceptance operations](../../crates/mesh-talk-core/src/node/channels.rs) | Each operation enforces the actor's authority and applies its signed state transition. Rendering an announcement as chat text alone cannot update group state. |
| Synchronize my devices | [Account sync](../../crates/mesh-talk-core/src/node/account_sync.rs) and [account documents](../../crates/mesh-talk-core/src/node/account_documents) | The category owner defines portable state, merge/deletion behavior and policy. For example, a supported account preference uses `set_account_preference`. An authorized sibling receives only enabled data. |
| Publish my avatar, introduction or display name to eligible known devices | [Account profile edits](../../crates/mesh-talk-core/src/node/account_profile_io.rs), `save_account_profile_if`, or [avatar publication](../../crates/mesh-talk-core/src/node/profile_io.rs), `set_avatar_if` | A signed profile revision establishes authorship. Publication selects eligible peer devices, excluding post offices as readers. A newly discovered eligible peer can receive the retained revision. |
| Send one live file in a private chat or Message Yourself | [Direct file](../../crates/mesh-talk-core/src/node/direct_file.rs), `start_direct_file` | [Explicit acceptance and a save receipt](attachment-transfer.md#live-direct-transfer) from the chosen authenticated device. |
| Offer an attachment or retrieve its bytes | [Files](../../crates/mesh-talk-core/src/node/files.rs), `enqueue_file_to_account` or `enqueue_file_channel_progress_expiring_if`, and [consent](../../crates/mesh-talk-core/src/node/file_consent.rs) | A durable offer has a message identity. See [attachment transfer](attachment-transfer.md#duplicate-work-and-completion) for availability, permission, custody, device completion and save evidence. |
| Signal an active call or share live media | [Call signaling](../../crates/mesh-talk-core/src/node/call.rs), `send_call_signal_if`, and the [media contract](../network-design-reference.md#f-calls-live-signaling-and-separate-media) | Signaling targets a live device over direct Noise or short-lived office forwarding. The device acknowledges ringing. Verify the negotiated media path independently. Expired offers are discarded. |

Desktop commands that await an immediate delivery attempt can use
`send_to_account_if` and `send_sticker_to_account_expiring_if`. Pass the host
authorization callback and any sticker deadline through to admission. These
operations also request a bounded flush. Their success reports durable local
acceptance. Callers that only need the logical ID can use the enqueue API.

For example, a shareable contact card whose entire meaning is its displayed content
belongs in a supported account or group message format. If following that card
requests membership, the resulting command goes through the invitation owner.
Similarly, sending a wallpaper as a photo and setting an account-wide wallpaper
have different completion conditions. A portable wallpaper setting needs an
authorized state record and a verified object reference if its bytes travel
separately. Check the supported sync categories before promising portability.
These examples guide feature design and do not register new payload formats.

## What belongs behind the entry point

The business caller supplies the intended account, group or authorized device
scope, the typed content or action, and applicable product choices such as expiry
or protection. The host retains the authorization guard across final local
admission where the API provides a guarded variant. For avatar, profile, group
metadata and control publications, the host must run the supplied commit once
and propagate its result. A skipped commit returns an authorization error.
An authorized edit with an unchanged value can still succeed. The communication owner
selects eligible destinations and the compatible envelope, enforces limits,
and delegates attempts and recovery to the existing operation owner.

A newly verified recipient device can rearm an eligible pending account DM within
the retry window. A transient local failure retains that device’s scan position
and retries after three seconds, with fresh identity and eligibility checks.
A message already at its destination limit keeps its original destinations.
The same online edge can still rearm later messages with room for the device.

A recipient, a source of data and a network hop can be three different parties.
A group member or sibling can supply data only under the operation's source
policy. A post office can hold an opaque copy. Its custody acknowledgement
proves custody at that office. Only destination-bound recipient evidence can
confirm delivery to that destination. Reading and verified file completion have
separate owners. Never select a peer by online presence alone or infer receipt
from a successful socket write. Discovery, linking and federation have their
own [network contracts](../network-design-reference.md#module-inventory-and-contracts).

## Compatibility and extension

- Ordinary private text uses DM ratchet admission. Private file offers prepare a
  recipient-sealed signed manifest for each selected device, check frame size
  and synchronize the log snapshot before file admission commits the logical
  offer and its destinations together. Personal file evidence uses its own
  detached proof. A retry must retain the accepted identities.
- Account reactions and recalls use per-device signed appends and best-effort
  synchronization. If every attempted append fails, reactions return the last
  error. An authorized recall can still commit its local tombstone. Both allow
  a local effect with zero targets. The legacy device-addressed reaction has
  its own wire payload. The DM owner selects the recipient, seals the payload
  and admits the signed event. Direct and office sync for these controls and
  foreground profile edits share a two-recipient foreground flush. Each admitted
  recipient gets independent, time-bounded direct and office attempts. A profile
  edit bounds the entire network wait to one control deadline (60 seconds).
  The existing publisher can deliver the retained revision to devices beyond
  that foreground batch. Office attempts revalidate the selected device, DM
  conversation and current policy through an exact identity lookup. Controls
  attempt every accepted device in bounded batches. See the [outbound sync owner](../../crates/mesh-talk-core/src/node/serving.rs).
- For new work, extend the typed entry point with matching authority, durability
  and recovery semantics. Keep routing, per-device crypto and office selection
  out of UI commands and content codecs. A feature needing different semantics
  should document the missing guarantee and its owner here. Introduce an SDK
  API only after applying the [ownership criteria](sdk-business-boundary.md#choosing-an-owner-for-new-or-changed-mechanisms).
- When moving an existing writer, preserve the deployed envelope, historical
  reader, authorization timing, receipt eligibility and restart behavior.
  Update the affected capability in [validation.json](../../crates/mesh-talk-core/validation.json).
  Select real sender/receiver tests plus the rejection or recovery case the
  change can affect. Use the [local SDK consumer procedure](sdk-business-boundary.md#cross-repository-consumer-acceptance)
  for paired development.

## Following a channel across layers

| Boundary | Production path and responsibility |
| --- | --- |
| Host lifecycle | [Desktop owner commands](../../src-tauri/src/owner_commands.rs) and [integration grants](../../crates/mesh-talk-integrations/src/host.rs) authorize admission. A host can schedule a flush after returning a logical ID. The [outgoing message owner](../../crates/mesh-talk-core/src/node/outgoing_message.rs) handles the accepted destination. |
| Sibling state | [Preference commands](../../src-tauri/src/chat_commands/sync.rs) call the local state owner. A committed change wakes the enabled category. The [account exchange](../../crates/mesh-talk-core/src/node/account_session.rs) verifies the full certified sibling identity on both ends. Duplicate logical messages from direct and linked copies converge in history. |
| Group governance | [Metadata commands](../../src-tauri/src/chat_commands/channel_metadata.rs) submit a field change and expected revision. The [metadata protocol](../../crates/mesh-talk-core/src/node/group_metadata.rs) owns authority, key release and signed revisions. A replica supplying ciphertext cannot grant membership. |
| Delivery receipts | The [receipt protocol](../../crates/mesh-talk-core/src/node/delivery_receipt.rs) seals evidence for the original sender and matches the signed account, device and original event. Receiving an own-device history copy cannot confirm delivery to another account. |
| Calls | [Desktop signaling](../../src-tauri/src/chat_commands/messaging.rs) delegates to the live-device API. The [call owner](../../frontend/src/store/calls.ts) owns the ICE/media session, its timeout and retirement. Recheck both paths when changing a call. |

For a cross-channel review, run the local Foundation consumer with
`--capability core-communication-channel-contracts`. Add the account-send,
account-action, group-action and DM-file selectors for changes to those writers
(see [the validation contracts](../../crates/mesh-talk-core/validation.json)).
Exercise offline topology changes with the ignored `post_office_offline` and
`channel_peer_recovery` CLI targets. For live media use the
[browser media test](../../frontend/e2e/call-media.spec.ts) alongside the
authenticated signaling loopback. The browser harness substitutes signaling
and supplies generated media devices.

## Nearby posts

An author account owns each post ID. A device can publish offline and choose
off, physical LAN, or all policy-eligible reachable networks for its own
serving scope. Previous opt-ins retain LAN scope. An enabled authorized
sibling with history synchronization can receive signed originals and media,
edit them, and serve its copy under its own scope when hosting is enabled. Concurrent edits retain
their parent-linked versions for explicit resolution. Withdrawal dominates
an independently edited live branch. Only author replicas can edit posts.

Use the existing discovery roster, direct authenticated TCP sessions and
per-frame disclosure checks. Routed discovery and fresh publicly authenticated
endpoints can qualify for extended scope. Directory or custody evidence alone
does not authorize a read. The actual socket, network generation, account
binding, privacy controls and sharing scope must still agree. V1 readers use
their original probe and bounded exchanges. V2 readers negotiate the newer
status, content and invalidation operations. Manual refresh remains available.

Opening the board projects the encrypted local database and requests summary
pages (32 per author) plus conditional status for known posts. A body request
addresses one version and digest. Markdown can include two managed JPEG
images of up to 192 KiB each, fetched in verified 16 KiB chunks. Readers
publish a new complete offline copy only after verifying its bytes.
The optional title is the first paragraph of the signed text (a top-level
heading in Markdown). List and saved views derive readable summaries from
the existing bounded signed preview, including older posts with incomplete
image references. Browsing the index does not request image bytes.
Rendering untrusted posts does not load external images or execute HTML.

The ordinary reader cache is bounded to 2,048 entries and 16 MiB per local
account with 30-day access expiry. Users can clear it. Saved posts have a
separate lifetime and retain the last complete revision, including after
author withdrawal. Missing content is reported as pending. Reachability
changes and one-shot author invalidations trigger conditional checks. No
per-post timer is required. Up to 256 saves
are retained per local account. The managed image store has a 96 MiB cap.

The desktop navigation rail keeps Chat, Forum, Moments, Drive and Favorites
available. At 960 CSS pixels or wider a user can place one page alongside
chat and resize the divider. Hidden pages keep local navigation state and
release their active effects. Changing runtime owner discards these pages. The list
stays mounted beside the reader on wide screens and is hidden during narrow
reading. Search matches all whitespace-separated terms across local author names and
signed previews after Unicode compatibility normalization and lowercasing.
It never downloads a body to find a match. Enter and
filtered page navigation scan at most eight local pages per action and retain
only the resulting page. The encrypted index applies author selection and
recent-update ordering across originals and received posts before the 128-row
page boundary. Update time comes from the signed revision and is not a
trusted global clock. Tags come from the preview. Show intermediate results
after the first success and every fourth success while more sources remain. Prioritize new devices over failed routes. After
one retry on a subsequent discovery event, wait for a route change, index
invalidation or full refresh. No timer drives retries.

The participant database owns one explicitly saved draft (640 KiB serialized,
including local images) and the last 2,048 opened post revisions per account
and device. These survive a restart and clearing browser or browsing caches.
A draft update compares the previous saved value. Private saved-note writes
compare the last reviewed note in the same database update. A mismatch
keeps the local edit available for review. Removing a saved post checks the
reviewed note, saved revision and content digest before deletion. A change requires a new
confirmation. Publishing remains subject
to the original revision, even after moving off the page. Reading records
stay private. When merging concurrent edits, compare the complete set of reviewed
heads before installing images and the signed revision in one transaction.
A references-only merge can reuse images from those heads. Adding a local
image requires supplying all selected image bytes in manifest order under
the same validation and size limits as publishing.

Opt-in smart offline reading attempts at most two uncached
visible entries or older cached revisions per visit. Prefer missing bodies,
then older copies. A reachable author device or a carrier for the exact
revision can qualify a post when its original device is absent. Read sequentially after summary refresh, under the
existing body, media and reader limits. Prefetch sends no read marker and
does not create a favorite. Closing the page retires its network requests.

Hosting is independent of general sharing. New profiles start with hosting
off. Previously sharing devices retain their established behavior on migration.
A hosting device must also enable sharing, stay unlocked and satisfy the same
route and contact checks. History sync controls new replica acquisition.
Disabling hosting invalidates open serving sessions and excludes revisions
signed by other devices from pages, status, bodies and images. An edit signed
on this device is its own publication. A private save alone never grants permission to serve.

### Optional redistribution

The signing device can authorize redistribution per post. It signs a
domain-separated permission over each revision signature while enabled.
Another device must verify both signatures and opt in separately. The
reader submits a single-use ticket for the reviewed signed revision. Core
commits its private save, verified media references and relay choice in
one participant transaction. A retry of the same ticket and desired state
can acknowledge that choice until superseded. A private save alone creates
no selection. The reader's sharing scope and contact policy still apply.
A carrier advertises the author's original identity, digest and revision.
Body, image and grant requests must match the selected, authorized and
completely saved version. A different signed version clears the reader's
selection even if its text digest is unchanged. Read it and select it
again to resume. Changing only the provider preserves the choice. A
verified withdrawal with its own permission can travel onward without text.
A reader can stop forwarding from the saved copy even after clearing
the browsing cache. Removing a save also stops forwarding. Previously distributed signed copies
cannot be recalled from offline devices.

On upgrade, retain favorites, author settings and verified permissions
within the inactive limit.
Pause legacy reader flags because their mutable permission rows cannot
identify the reviewed revision. The [selection table](../../crates/mesh-talk-core/src/node/forum_store/relay.sql)
keeps the new choices separate. An old client sees no active reader flag
for them. The existing V2 wire format is unchanged.

The [store](../../crates/mesh-talk-core/src/node/forum_store/carry.rs)
invalidates prepared exports inside the serialized profile write. At the
last synchronous encryption step, a short generation check rejects stale
offers, grants, bodies and chunks, including a stop followed by reselection.
The generation covers the profile. A change to another post can also
interrupt the exchange. A fresh connection can retry under current policy.
No generation guard spans a socket wait. Bytes already admitted can finish.

The optional V2 index request follows the normal snapshot on the same link.
Peers that close after the existing exchange still supply their own posts.
Each device can offer up to 32 entries, including withdrawals reclaimed
when space is needed, and retain up to 2,048 inactive permission records.
The local participant database owns permissions and the last observed
provider. Body retrieval considers up to three eligible devices, preferring
the recorded author source, then a known carrier, then other author devices.
The serving device must still pass live authorization and revision checks.
A reader can carry a saved version between networks without
the author online. Offline nodes learn changes only after another exchange.
There is no post-office custody or automatic scope expansion.

For installed desktops, verify signed multicast presence in both directions
on the physical LAN. Match the participant certificate and advertised TCP
port to the desktop under test. A post office may share the discovery port,
so a unicast announcement to that port can miss the desktop even when its
authenticated TCP listener is reachable. Before diagnosing a disabled forum,
repeat the probe with normal multicast discovery. Check V2 and V6 separately.
A read-only V6 Start, valid Offers page and Skip confirm directory access.
Use the three-host test below to verify delivery after the author exits.

For a two-host transport check, run the ignored test
`node::forum::tests::physical_forum_exchange` with `--nocapture --test-threads=1`
on each host. Set `MESH_FORUM_TEST_ROLE` to `author` or `reader` and set
`MESH_FORUM_TEST_LOCAL` and `MESH_FORUM_TEST_PEER` to the endpoints’ mutually
reachable IPv4 addresses. A jump host’s SSH client address may differ from
the reader’s address. Forward each line’s payload after `FORUM_TEST ` to
the other process’s stdin over a trusted control channel. Both processes
must pass. This seeds signed discovery observations and exercises live
transport, changes of scope and offline favorites. It does not test automatic
discovery. Record whether the participants reported `lan` or `routed`.

For [selective relay on a physical LAN](../../crates/mesh-talk-core/src/node/forum/tests/discussions/exchange/carrier/selective/physical.rs),
run the same ignored test on all three hosts. Select
`physical_selective_relay` for 9 comments with 4 selected or
`physical_selective_capacity` for 260 with 192 selected. Use the same
flags, role and address variables as above. Each profile is disposable.
Keep the control channel open through both legs and bound each wait.
For these two selective scenarios forward each complete pairing payload
(`<decimal UDP port> <hex signed announcement>`) and the phase markers.
The trusted channel pins the UDP endpoint and expected identity. The
signed announcement supplies the TCP port. Allow both independently
allocated ports, as operating systems can reserve different ranges.
Only a matching signed datagram received over the physical interface
establishes presence. The normal discovery sender targets that peer
every two seconds after its initial burst. The listener and sender retire
together on profile close. This checks ongoing unicast discovery and
leaves multicast discovery untested.

1. Start `author` and `carrier` as peers. Set `MESH_FORUM_TEST_NEXT` on
   the carrier to the reader's address. Exchange announcements, forward
   `published` to the carrier and `stored` to the author. The carrier has
   closed its listener and profile. Require a successful author process exit.
2. Send `restart` to the carrier. Start a fresh `reader` whose only peer
   is the carrier. Exchange their new announcements. The carrier reopens
   its profile and replies to a privately saved comment. Forward
   `reopened` to the reader, `stop` to the carrier, `stopped` to the reader
   and `finish` to the carrier. Require both processes to pass.

The reader checks the exact selected set and the new reply with its
parent unavailable. After Stop it clears cached comments and pulls again.
The stopped comment must remain saved on the carrier and absent from the
fresh pull. Each unchanged scan must commit zero writes. See
[measurement scope](../performance-requirements.md#selective-relay-capacity-and-fairness).

The [LAN controller](../../scripts/e2e/forum-physical.py) sequences these
checks and requires one passed test per role. Stage trusted core libtest
executables on each machine. Use a disposable Windows build on D: with
`temp`, `profile`, `appdata` and `localappdata` directories beside `target`.
Supply each role's SSH alias (or `local`), actual LAN IPv4 and executable.
For example, with the paths and addresses set in the shell, run

```sh
python3 scripts/e2e/forum-physical.py capacity \
  --author local "$AUTHOR_IP" "$LOCAL_TEST" \
  --carrier windows10 "$CARRIER_IP" "$WINDOWS_TEST" \
  --reader mac2015 "$READER_IP" "$INTEL_TEST"
```

Use `relay` for the small case and `direct` without a carrier for the
two-host LAN check. By default no firewall configuration changes. On an
authorized Windows test host with a Public LAN profile, add
`--allow-windows-inbound` to permit TCP only to the test supplier's
executable, bound address and current listener port from its paired reader.
This requires an elevated SSH account. The controller prints the unique
rule name and removes and checks it on exit from that leg. After a lost
control connection, verify removal by that name before removing the
disposable build. Keep installed desktop reachability as a separate check.

### Native discussion sessions

A trusted host opens a [discussion session](../../crates/mesh-talk-core/src/node/forum/discussions.rs)
for one unlocked node. Local calls belong on its profile worker. Publishing
with an explicit policy creates the original and signed discussion grant
atomically. Existing publishing callers keep discussions disabled. The
[discussion grant](../glossary.md#forum-discussions) does not permit serving
a revision. Joining requires a verified live post, an exact revision request
to an eligible provider and a matching author grant.

The separate `MTFD` V1 probe uses a bounded authenticated connection for one
request. Read an offer page, request a known grant or explicitly pull a page
of account-owned actions from a certified sibling. Open a fresh session after
changes to privacy, sharing, discussion choices, feature availability or lock
state, even when the previous settings have been restored. Participation,
advertising and carrying default to off. A participant can save actions
offline while transmission is paused.
Only a successful local transaction confirms a local write. An offer confirms
no transfer. A sibling page advances the source cursor in its import transaction.
A prefix mismatch restarts that source at the beginning without removing local
branches. Both devices must have the grant for this pull. It requires history
sync, current direct routes and the sender's participation and sharing settings.

For [selective grants](forum-selective-relay.md#native-selective-discussions),
`pull_selective_history` negotiates the exact `MTFD` V4 probe with a currently
linked sibling. Apply the same history and sharing gates. Validate the source,
signing devices, grant, account and target before accepting a page of up to
four actions. A full page signals possible further work. Advance the cursor
only with a committed page. A verified deletion of an existing body can
commit first even when the page later fails. The receiver chooses participation
independently. Never copy pins, third-party items or advertising consent.
There is no fallback to V1–V3, post office, discovery or background polling.

For [cross-account selective relay](forum-selective-relay.md#direct-selective-exchange),
negotiate `MTFD` V5 for joins and automatic work and prefer V6 for
manual pulls on a fresh direct connection. An explicit grant
request names the verified post revision. A manual pull matches a supplier
offer by index and works with local sharing off. Automatic exchange requires
local sharing and current participation or a relay selection. A signed
closure takes precedence over both directions. Only committed local evidence
confirms acquisition. The supplier's in-memory progress has no custody value.

`offers` returns up to 32 IDs in order. Continue after the last ID on a full
page. A device can advertise up to 256 discussions. `pull_history` returns
`true` for a full page of four records. Call it again to check for more.
A short page describes the current source only. Reuse a write's intent ID and exact input after a lost
response. Refresh the snapshot and use a new intent if the user decides to
supersede a changed set of vote heads.

The [desktop command](../../src-tauri/src/chat_commands/nearby/discussion.rs)
uses the current board lease for local reads, consent changes and writes.
Opening the [selective discussion panel](forum-selective-relay.md#desktop-relay-controls)
does not send a probe. Only a user request may fetch a missing grant from
the post source. A manual fetch spends one receive-only turn on the
chosen device. Explicit refresh wakes the existing exchange queue.
The desktop excludes V1–V3 public discussion exchange. The compatibility
API below remains available for earlier core clients.
Keep content-free local view notifications separate from peer discovery
and transfer acknowledgments.

### Direct discussion exchange

Use [DiscussionSession::exchange](../../crates/mesh-talk-core/src/node/forum/discussions/direct.rs)
with a device and a default scan. Negotiate the exact `MTFD` V3 probe on
a dedicated direct connection. If the probe is unsupported, try V2 on a
fresh connection before starting any exchange. Devices with only V1 keep
the existing grant, offer and linked-history path. Public post V1 and V2
frames stay unchanged.

1. Each endpoint offers a bounded page of authorized IDs. Its peer replies
   with an index into that page or declines. Process at most one match per
   offer page, skipping the first match when the roles reverse. A known
   closure can terminate a match before any interactions are exchanged.
   A carrier may clear all choices after closure to stop returning that
   proof. The local withdrawal remains terminal.
2. For each match, both endpoints independently export their own account's
   signed records if participation is enabled. The receiver sends its
   committed prefix and at most one missing dependency for this source.
   [The exporter](../../crates/mesh-talk-core/src/node/forum_store/discussion/inventory.rs)
   sends an ordered ID page and can include an early cancellation, deletion
   and requested dependency. A prefix mismatch restarts the ID scan.
   Requests must select a subsequence of that exact page. Recheck the
   selection and body visibility at the final send.
3. [The receiver](../../crates/mesh-talk-core/src/node/forum_store/discussion/peer.rs)
   verifies the account, grant, signatures and complete requested set.
   Deleted comments travel as signed header and deletion proof. Withhold
   the receipt on any transaction failure. Reply with the committed prefix
   only after the records, projections and cursor have committed together.
   A lost reply can leave one direction ahead. A new encounter reconciles
   both directions from their own durable progress.
4. Only V3 adds [carried streams](../requirements/forum-discussion-requirements.md#p3-indirect-exchange).
   After each own stream, a willing carrier offers up to 32 eligible actor
   accounts with their prefixes. Select one by index and apply the same
   verification and receipt rules, keeping the actor separate from the
   authenticated sender. Use the peer's signed post withdrawal to close a
   matched discussion and acknowledge that commit before continuing.
   If a carried tip has no matching checkpoint, compare at most one history
   page of locally admitted IDs in actor journal order. Only a matching
   recomputed prefix with complete bodies or verified deletions permits a
   skip. Longer, incomplete and divergent streams use normal inventory.
   A local comparison never installs a receipt for the supplying device.

Follow `next` through the offer pages, accumulating `pending` across the
scan. If any source has more records, start another scan from the beginning
after the other discussions have had a turn. The scan offsets are transient
scheduling hints. Only committed record prefixes survive a restart.
`received` counts requested evidence rows accepted locally. A peer receipt
cannot establish readership, permanent retention or a global reaction total.

See [discussion requirements](../requirements/forum-discussion-requirements.md#p2-exchange-between-ordinary-devices)
for scope and [native scheduling](../performance-requirements.md#direct-discussion-work)
for limits.

## Personal Moments

Moments are experimental, device-local, immutable posts. Publishing takes a
snapshot of the author's manually verified account and device grants. A changed
pin starts a new grant even if a previous device later returns. Existing verified
pins qualify for new posts. A grant never reveals earlier posts. Verification is
one-way. Verifying another person can therefore change who sees future posts.
No readers means a private local post. Verification does not override network
or contact restrictions. The Nearby sharing toggle controls public posts only.

On open or manual refresh, display the encrypted local page first. Use the
existing eligible direct routes, authenticated channel and two reader slots.
The dedicated MTMO v1 probe has no public fallback. Check the exact current
grant before disclosing the complete digest list and at every frame commit.
The reader requests up to four missing bodies per author per refresh, in
16 KiB chunks under a 15-second exchange timeout including admission and
same-device serialization. Try at most two eligible direct addresses within
that budget. The first dial gets four seconds when a fallback exists.
The view admits up to 16 devices through two workers for 15 seconds, rotates the starting device
across refreshes and allows admitted work to drain (18-second IPC watchdog
per attempt). Reload the first changed page promptly and coalesce subsequent
changes into one final read. Indicate incomplete history or unvisited peers.
Further refreshes fill older history.

Only request route enumeration when starting a contact pass. Page navigation,
privacy changes, write results and changed-page reads use local data. Keep
one native page read and one latest pending request per visit. An expired
watchdog cannot free the native slot. Hide stale private rows immediately.
When minimized or hidden, park new admissions on the shared activation
event. Let existing calls drain. Resume only pending work within the original
exchange window and discard parked requests on close. Focus alone starts
no reads. Use the shared renderer deadline scheduler for read watchdogs.

Candidate routes do not establish permission. Missing grants, unsupported
probes and unreachable routes can all produce the same authorization result.
Describe local availability without identifying a peer or inferring trust.
Keep local read errors separate from refresh failures. An unchecked empty
cache is not proof that no posts exist. My moments reads only local originals.

On automatic return, defer failed devices for 5 seconds, doubling to 60
seconds. Keep at most 128 cooldowns per runtime session, prune absent devices
on the next pass and clear successes immediately. Manual refresh bypasses
the delay. No timer wakes a hidden page or retries in the background.

Validate the digest, text and up to two managed JPEGs before replacing
cached state. Only a complete successful exchange reconciles deletions.
An offline or no-longer-authorized reader can retain previous copies.

The editor shows the device count and expandable identities from the same
grant snapshot. Keep the reviewed audience with the session draft. If a
refresh changes it, require confirmation before publishing. The publisher
checks the displayed grant set again when taking the publication snapshot.
A mismatch requires another user submission. An unchanged draft
keeps its request ID across retries. A matching receipt reports an earlier
publication with its original audience, even after grant changes. The original and its local receipt share
one transaction and deletion lifetime. A receipt with different content is
rejected. Drafts and pending writes stay in the desktop session. Reconcile
late results on return, and require retry or explicit dismissal of an
interrupted attachment before publishing.

Filter author and visibility before counting pages. Resolve only visible page
bodies and recheck privacy before returning them. The participant database
keeps up to 4,096 evicted ordering keys per local account and device. Skip a
known body only while it falls below the current full cache boundary. Free
space makes it eligible again. Hints have no authority over deletion or access.

The participant database separates originals and copies by local device and
account. Keep at most 64 originals (delete to make room), 128 received posts
(newest first) and eight visible posts per page. No background subscriptions,
public forum indexing, linked-device replication, reader forwarding, mailbox
custody, reactions or comments. Closing the view cancels its network requests.

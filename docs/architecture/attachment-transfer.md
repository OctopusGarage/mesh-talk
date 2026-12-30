# Attachment transfer architecture

This reference describes ordinary file attachments in private and group conversations,
from the offer through verified delivery and export. For user controls, see
[Send files](../help/topics/send-files.md). The
[network contracts](../network-design-reference.md#ordinary-file-custody) own routing,
authorization and custody invariants. The [decision log](../decisions.md#chunk-addressed-file-transfer-protocol-v2)
records compatibility choices. The [performance requirements](../performance-requirements.md#outgoing-file-preparation)
own regression budgets and measurement requirements.

## Live direct transfer

Private chats and Message Yourself can offer one file to one directly
discovered device. A same-account target must be another certified device.
Manual live offers are independent of background history and attachment sync.
The desktop selects a fresh route for its certified account and opens a
dedicated Noise session pinned to that device. Both endpoints enforce personal
privacy and account admission. A supporting receiver must approve a destination
before the first byte. An unsupported or unreachable peer ends this attempt.
An automatic private invitation races up to eight eligible devices. Explicit
selection stays pinned. A decline only withdraws that device. The first valid
acceptance closes the other invitations before body I/O. No ordinary attachment,
office grant or automatic retry is created. Already saved external copies cannot
be recalled.

The open picker keeps the last device list visible during a route refresh
for the same owner, account and runtime. Only a current result can enable a
direct send. A personal download also needs current source labels for that
file. Standard attachment controls remain available during these reads.

A personal card uses the existing encrypted history and attachment store.
The dedicated personal pull request names a file conversation and protection
mode. Only a certified sibling with attachment sharing enabled can serve an
eligible self-conversation row. Revalidate that row during streaming and at
completion. The receiver verifies its own manifest digest, then uses the
ordinary guarded account attachment commit. A stale card cannot restore a
recalled file. A verified export on the source and staging on the receiver
require temporary space. The direct path never falls back to a relay.

The device sync policy owner persists transfer preferences in a separate
encrypted record beside the account policy. Newly initialized policies start
with a 50 MiB automatic personal download limit. Existing policies retain
unlimited size. Neither enables attachment sharing. Explicit queued requests
override the size threshold for up to 128 files and use the existing encrypted
sync scheduler. Successful publication clears the request. Private device labels
use the certified account document. A direct label request can disclose the
custom name to an authorized contact only with separate opt-in.

The open picker checks the backend device list again on roster changes and
around file selection. Disable direct transfer when there is no eligible device.
A routed discovery result may cross LANs. A post-office directory entry alone
cannot authorize a connection. Each candidate in the bounded dial must still
have fresh direct discovery for that device and account after admission waits.
A network change during setup invalidates the attempt. The authenticated
connection and receiver approval establish actual availability.

The authenticated v1 offer binds the name, size and flags. Bit 0 requests
an additional SHA-256 of the streamed bytes. Bit 1 selects Noise encryption
for the body. Reject all other bits. Legacy plaintext offers (0 and 1) keep
the original `accept` reply and exact-length raw TCP body. Encrypted offers
(2 and 3) require `accept-noise` and exactly 32 KiB per authenticated frame
except for a shorter final frame. A zero-byte file has no body frames.
Old receivers reject the new flags. Never retry as plaintext.
The final authenticated frame carries a completion marker or the requested
digest. Encryption defaults on and SHA-256 off for each selection. Only the
plaintext body can be read by observers on the network path.
The sender checks the open source length and modification time again. These
checks cannot guarantee a snapshot when another process edits the source.

For plaintext without SHA-256, Linux and macOS send the open file with
`sendfile`. Each 512 KiB range rechecks admission after the policy wait.
A failed native write retires the connection because the peer may have
received a prefix. All other sends use a two-block reader queue. The receiver
always uses a two-block writer queue. Both queues use 512 KiB blocks. File workers hold runtime work permits
and cannot publish. The receiving device owns the temporary file
beside the chosen destination. Only a successful final frame, current session,
lock revision and policy can publish without overwriting. The sender needs the
authenticated save receipt. Losing that receipt can leave a saved file with an
unconfirmed sender. Publication does not promise power-loss durability.

Four active sessions per participant share a twelve-row in-memory projection,
with one live session per peer per direction. Progress wakes are coalesced at
200 ms per session. Decision waits expire after two minutes and body waits after
30 seconds of inactivity per block. Cancellation closes the queues and retirement
clears session state. No background scans, polling or history are required.

## Shared lifecycle

1. **Stage and offer.** The sender prepares a profile-owned source and sends a
   signed manifest bound to the conversation and exact file revision. The manifest
   binds the transfer mode, byte length, chunk layout and whole-file checksum.
   Ordinary files and encoded folder payloads have a 118 GiB limit.
2. **Authorize and check capacity.** The recipient's persisted decision is scoped
   to the offer and revision. A retry rechecks current entitlement. A capacity
   preview can influence route selection, while the storage owner makes the final
   admission decision. Plaintext receivers and post offices reserve space for native
   payloads. Signed transfers estimate remaining payload and record overhead, then
   check admission as records arrive. Both modes charge the post office's shared budget.
   Check the participant volume before committing manual acceptance. Reuse
   preallocated native files and account for missing signed records, the bitmap
   and a 4 MiB writer margin. The existing status batch samples free space once
   for visible incoming work. A shortfall pauses further admission and keeps
   durable checkpoints. Publication checks the destination independently,
   including simultaneous archive and extracted bytes for folders.
   A plaintext relay can reserve the signed index and a whole-chunk prefix
   limited to one eighth of the shared budget when full admission fails.
   Recipient grants share one charge and expire independently. Only a
   verified complete copy warrants full custody. Identical prefixes from
   multiple relays cannot replace a source for the remaining ranges.
3. **Transfer and recover.** The same durable receive queue admits bounded work and
   selects the reader for the manifest mode. It observes retained progress through a
   shared interface. Each reader persists the evidence it can validate after restart.
   Sender retries use the retained source and recipient state. Recipients retry work
   that their durably retained data still lacks. Reachability and authorization are
   checked again before further transfer.
4. **Complete and save.** The receiver records attachment completion and
   publishes a verified copy when saving. The completion and export evidence
   below describe what each stage confirms.

The shared implementation includes [receive admission and completion](../../crates/mesh-talk-core/src/node/serving.rs),
[foreground and background private route selection](../../crates/mesh-talk-core/src/node/delivery_runtime.rs),
[consent and completion proof selection](../../crates/mesh-talk-core/src/node/file_consent.rs),
and [retained progress, storage estimates and export publication](../../crates/mesh-talk-core/src/node/files.rs).
Foreground and scheduled delivery have separate handshake and retry orchestration.
Payload framing, durable checkpoint formats, multisource scheduling and custody
storage follow their respective transport paths.

The CLI reports `file queued for` when `/sendfile` accepts the local outbox
entry. Older builds used `file sent to` at the same point. Neither line proves
recipient consent, delivery or export. Check the receiver's saved path and
digest when validating a transfer.

## Chat images and video

Explicit files keep file consent and export behavior regardless of extension.
For ordinary encrypted media, supported raster images up to 16 MiB and
explicit, matching video offers up to 50 MiB can arrive inline. Videos use a
separate account-local preference, enabled by default. A contact set to ask
can require approval. An exact decline survives preference changes. The
participant database owns the video preference and advances the same policy
generation as attachment decisions. Clearing WebView state preserves it.
Protected images and stickers retain their existing admission rules.

Recorder messages use explicit unprotected encrypted media, 1 byte through
2 MiB, with a canonical `voice-note-<seconds>s.<extension>` name (1–60,
no leading zeros). Match m4a, webm and ogg to audio/mp4, audio/webm and
audio/ogg respectively. Apply automatic media receipt and the first-chunk
container check. Duration is a display hint, not proof of decoded length.
Older ordinary files keep their original consent class.

Optional sender text stays inside that encrypted file. Append an M4A uuid box
or WebM Void element (two-byte size) with identifier
`5470d113-ea03-4a14-a87c-7081df474401`, trimmed UTF-8 (up to 1024 UTF-16
code units, no NUL), 0–255 zero bytes and two big-endian uint16 lengths
(text bytes, entire element bytes). Pad the complete file to a multiple of
256 bytes within 2 MiB. Alignment only selects visible, available candidates
for a bounded read. Validate the envelope before displaying plain text.
Missing or malformed text leaves ordinary playback intact. Do not autoplay
or mark the message heard on inspection. Ogg remains audio only.

The first signed chunk of eligible inline media must pass a decrypted format
signature check before later ordered windows can batch. Check the filename,
MIME, encrypted mode and explicit kind before admitting video. Neither
playback nor receipt silently exports media to Downloads.

The inline limits control display and automatic receipt. Within the signed
media chunk-count limit, larger photos and videos keep their media kind and
follow file consent. Beyond the protocol limit a new send uses the file kind.
Existing offers retain their signed kind.

The native participant profile owns chat media under its encrypted `media/`
directory. Before publication the sender streams the staged chunks through
the same verification and encryption path as the recipient. A failed archive
aborts staging. The receiver publishes verified bytes before media completion.
Deleting the camera source, exported file or WebView cache leaves this copy
intact. Deleting the last local reference permits its removal. An ordinary
paperclip attachment keeps its filename and download policy. Compact summaries
use localized photo and video labels for chat media.

During sending, the outgoing row owns preparation and transfer feedback.
Ordinary pasted PNG and JPEG previews use bounded header checks. Selected
video Files can play locally while waiting for the published source. The
in-memory preview owner retains up to eight URLs and 12 MiB for 30 seconds,
with a 3 MiB limit per image. Protected content skips these local previews.
Native path-only selections use the media frame until verified content is
available. No preview grants access to a local path or proves delivery.

For a published local video or an accepted incoming video the desktop reader
can seek directly into encrypted history. Authenticate each intersecting
64 KiB chunk, check the declared size and revalidate the offer before returning
bytes. The incomplete incoming path retains its existing authorization checks.
Playback never needs to export a plaintext copy first.

A PNG or JPEG quote can reuse the conversation thumbnail. Once a video poster
is cached, scrolling the row back into view can display it without loading
the full video again.

### Preview an incomplete attachment

An accepted, visible encrypted offer can show a preview before completion.
Protected messages, stickers, raw transfers and snapshots are excluded.
Neither a preview nor a playable range advances the receipt or save cursor.

- A receiver can ask the original device for a PNG over a fresh authenticated
  connection. The optional `MT-THUMB-1` request binds the file, exact offer
  event and transfer fingerprint. The author checks export selection for its
  first signed chunk and validates the selection again after generating the
  derivative. It reads at most 32 MiB of JPEG or static PNG input, checks the
  original checksum, applies orientation and sends at most 48 KiB at 96 pixels
  per side. The receiver checks the echoed binding, bounds and re-encodes the
  image, then rechecks the offer. This trusts the authenticated author's
  depiction. It cannot prove what the completed original will look like.
  The desktop queues up to 24 visible thumbnail requests per WebView and runs
  three at once, leaving room for video. Excess demand falls back to normal
  receipt. A same-owner roster change, network restoration or the start of
  partial chunk progress can wake a failed request. Coalesce these hints with
  250 and 500 ms delays, allowing two retries per continuous visible demand.
  Withdrawal cancels queued work and timers. Outstanding IPC counts until it
  settles and cannot publish after withdrawal or owner change. Waiting and
  local preparation have distinct visible labels inside the reserved frame.
- A WebView video reader serves bounded byte ranges for MP4, M4V, MOV and
  WebM. The decoder can request tail metadata independently of earlier bytes.
  Locally retained signed chunks take priority. For gaps the reader rotates
  the existing recovery sources by range, including eligible group replicas,
  and tries another on failure. The peer serves through normal export policy.
  Each chunk must match the offer author, file, position, signature, integrity,
  authenticated decryption and expected length. Playback does not append
  events. A read overlapping an active signed download can wait up to 50 ms
  across the whole range for local publication. Each node tracks up to 256
  (file, author, chunk) keys. A watch channel is allocated only for an
  observed claim and closes when the claim retires, including cancellation.
  After waking, check the current offer and read verified local records again.
  Never share a grant, plaintext or a transfer permit. A timeout, failed write,
  untracked request or different transport may still require a separate fetch.
  Concurrent playback reads of the same offer, author, chunk and provider
  share only an in-flight signed ciphertext response. Each read authenticates
  the chunk, opens it and checks source eligibility independently. A dropped
  initializer yields to a waiter. A missing chunk excludes that replica until
  verified progress on another provider. A broken connection retires the
  provider for this range. Sequential reads keep the successful connection.
  With a live video reader, return a fully consumed signed exchange to
  the existing sync pool after the final offer check. A later range checks
  out a connection under the usual route, identity and privacy rules.
  Drop the connection on partial replies, timeout or invalid data.
  Allow two seconds per dial or signed reply. With a live reader and no
  standby source, sample retained chunk count on the first remote fetch
  and again at a slow step's deadline. Only a fresh increase and a current
  offer can keep the same pending operation alive. Charge all overruns
  against two seconds shared by the range, within the ten-second desktop
  deadline. A transport error still retires the source immediately.
  An authorized range read on an incomplete attachment also signals demand
  to background signed pulls for that file. At each window boundary, check
  the live reader's last read time. For six seconds after demand, start each
  turn or transition into playback with up to two chunks and adapt toward
  200 ms of verified receive work. Resume bulk sizing on expiry or reader
  release. This hint grants no access, holds no transfer permit and cannot
  cancel a request already sent.
  For a signed file with a live video reader, the normal export pass hashes
  each plaintext chunk. After verification and publication of the staged
  object, that reader can continue through the same handle when transient
  chunks are reclaimed. Check the current offer and transfer fingerprint,
  authenticate every touched chunk even for a short read, and recheck
  authorization before returning bytes. An edited chunk cannot supply
  playback data. Closing the last reader releases this in-memory index
  after outstanding work finishes. Saved history cannot reopen it by path.
  Exercise `playback_uses_committed_download_when_source_has_disconnected`
  and `cancellation_releases_only_its_own_readers` for these boundaries.
- When MediaSource is available, Linux video and macOS WebM use binary
  ranges. On macOS, probe MP4 files larger than 4 KiB once through the
  same reader. Walk top-level box headers in the first 4 KiB. Use
  MediaSource for both `moov`-first and `mdat`-first layouts, when
  padding obscures the index or when the probe fails. Keep the direct
  path for small files and malformed or open-ended boxes.
  The probe selects a decoder path and grants no access. The
  `read_video_range` command
  forwards the token and the invoking WebView label to the same range
  handler used by the URI scheme. Honor short responses, including the
  first signed chunk boundary. During active recovery the adapter can
  request the rest of the final signed chunk of a parser page through
  the same bounded IPC. Keep one tail smaller than 48 KiB per input.
  Only the next contiguous read for the same target can use it, and that
  read still requires a fresh authorized response. Discard the tail on
  any other read or reader release. The lazy MediaSource adapter
  repackages the primary encoded video and optional audio tracks into
  fragmented MP4 or WebM. It seeks to a keyframe, releases earlier packets
  and retains the normal save path for unsupported streams. A new reader
  starts with a fresh input and object URL.
- The opaque reader token is scoped to the window, node and app-lock revision.
  Each read checks the live offer and the result is withheld after closure or
  authority loss. Reader data is never written to a preview cache. A missing
  route, incompatible peer, unsupported codec or exhausted budget leaves the
  normal attachment path available. Revocation prevents new access. A frame
  already delivered to a decoder cannot be recalled.
  Resolve the offer in its transcript conversation, including account-level
  aliases of a device manifest. Check the same authenticated recall marks
  used by history before opening and before returning a range, including a
  range served from a verified export. Enforce recall on ordinary attachment
  reads and exports too. Leave previously saved recipient files untouched.
See [measurement requirements](../performance-requirements.md#outgoing-file-preparation).

## Payload modes

Ordinary files and folders in private and group conversations share one
per-picker mode. Each opening defaults to encryption. A retry keeps the signed
manifest's mode. Both paths use the bounded directory packer once before staging
and restore the archive name and directory MIME type. Extraction uses the original
archive length, excluding snapshot padding. A plaintext folder can expose entry
names as well as file contents. Camera, voice, protected images and personal
attachments have no plaintext selector.

| Aspect | Encrypted | Plaintext (`PlainTcp`) |
| --- | --- | --- |
| On the wire | Indexed AES-GCM payloads in signed events, carried over authenticated Noise TCP for direct transfers. | Noise establishes identity and frames requests, proofs and receipts. Exact-length file bytes travel outside Noise framing on that same attachment TCP connection. Each active source can have its own connection. |
| Chunks | Fixed 48 KiB nominal payload chunks. The signature binds each record to the author and sequence. | Staging fixes the size at 48 KiB for small files. Above that floor it rounds `ceil(file bytes / 8192)` up to a power of two and caps it at 256 KiB. Each MFM7 signed digest page covers up to 256 chunks. |
| Sender and receiver storage | The participants keep ciphertext extents in native transfer packs and signed record metadata in the profile database. Existing inline records remain readable. | The sender retains a profile-owned snapshot and signed index. The receiver retains a preallocated part file, a digest index and a durable bitmap. |
| Post-office storage | Recipient-encrypted mailbox records. The relay uses opaque mailbox identifiers. | The relay serves plaintext payload files under signed custody grants. The body is readable by the relay and on the payload route. Grants are stored in the relay's encrypted profile. |
| Resume proof | Committed signed records and their indexed extents. Sequential recovery can use a durable contiguous prefix. | Synced file ranges and original-author digest pages recorded in the durable bitmap. |

New ordinary file offers using PlainTcp carry an endpoint-private MFM8 card.
The source snapshot holds shuffled extents, random padding and selected
AES-GCM-protected prefixes. The first nonempty logical extent always has a
protected prefix. Other bytes can remain readable or identifiable. The
post office receives the embedded MFM7 signed-range description and retains
the transfer snapshot. The private card binds that description to the
restore layout, key, original name, length and SHA-256. Recipients verify the
original before publishing an export. Resumption and replica service use
snapshot offsets. Earlier MFM7 bodies and media keep their existing layout.
An older recipient needs MFM8 support to open a new mixed file card.

Legacy `Raw` leaves out the separate AES-GCM payload layer and still carries
payload inside Noise. Legacy MFM6 PlainTcp uses per-chunk digests delivered by the
authenticated original author. MFM7 binds digest pages to the author's signature,
manifest layout and page index, so a replica can serve the original proof.
Unsupported peers cannot accept a mode they cannot decode. Encrypted and legacy
Raw manifests never fall back to sending plaintext on the wire.

## Push, pull and destination selection

| Situation | Who initiates the work |
| --- | --- |
| File card | The sender publishes the offer and signed manifest. A group offer is synchronized to reachable members. |
| Private attachment bytes | Each eligible destination device has an independent job. The immediate send tries devices in order and the background scheduler can advance several jobs. A job tries a permitted direct route first, then eligible post-office alternatives. The sender can open the direct connection. The receiver requests missing plaintext ranges, or encrypted sync exchanges missing records. The receiver can also initiate recovery. |
| Ordinary group attachment bytes | Each accepting member pulls its own missing pieces from authorized sources. Several members can pull concurrently and request different parts. Eligible automatic inline images can also be actively distributed. |
| Optional offline custody | The sender schedules custody for the destination. It synchronizes encrypted mailbox records or offers a plaintext grant so the post office can request missing ranges. The recipient retrieves the contents when ready. |

Each destination assembles its own complete copy. An authorized group member
can serve ranges it already holds while other members download. For PlainTcp,
replica-enabled recipients prefer different starting digest pages based on their
position in the current group, excluding the author. Each recipient can claim
any missing page when its preferred page is unavailable. The page preference
does not require a coordinator or a live post office. Encrypted recovery
spreads replica probes across eligible devices and reserves an active author
lane when that author is eligible. Encrypted records still commit in signed
parent order. Neither mode uses unsolicited payload broadcasting or a global
partition lease.
Direct LAN delivery works without a post office. If no authorized source is
reachable, the transfer waits and can resume when one returns.

In chat, the device or group icon opens attachment receipts. On a file card
it sits beside the transfer details icon when both are available. Only one
panel opens at a time per card. Viewing transfer details must not query
recipient devices. A device receipt does not indicate that a person read
the message.

The direct sender opens **Recipient devices** for a local page of up to 16
external device bindings from the exact retained outbox card and file pair.
Exclude linked copies, incoming cards, erased offers and recalls. The approval
lookup uses each destination's manifest. A mixed result directs the user to
individual rows. Only final payload confirmation settles a visible destination.
A card receipt, relay acknowledgment or full chunk counter alone cannot do so.
The page uses existing visible receipt refresh and reads no attachment bytes.
No new durable projection is written. Last checked is the local observation time.

The originating group sender can open a bounded page of signed recipient-device
receipts for the exact retained offer. Opening a page reads retained controls
and asks reachable group member devices over authenticated connections, up to
16 devices with at most four concurrent queries. A compatible device may
report its durably retained chunk count in the same encrypted reply. The
sender shows the live sample only beside the matching retained acceptance.
The visible expanded page refreshes every three seconds while a device is
pending or reporting live progress. An empty page or one with accepted devices
whose progress is unavailable checks every ten seconds so a returning device
can start reporting. Closing the page or hiding the desktop stops
that refresh. Timeouts leave retained receipts intact. Older devices can answer the original signed
receipt request. An acceptance grants
consent. Completion requires the device's verified durable receive
acknowledgment. For ordinary encrypted files, saving verifies the full file
and records that evidence. Progress samples do not substitute for that signed
completion.

## Source selection and assembly

Group mailbox discovery skips groups whose signed membership projection is
pending. Current groups still contribute independently verified peers. A
partial scan cannot install a quiet watch. The ordinary drain deadline revisits
the missing scopes while the checkpoint owner repairs their projections.

Small encrypted pulls, including reconnects, and mailbox drains share a
[receive queue](../network-design-reference.md#8-resource-budgets-compatibility-and-performance)
at TCP admission. A fully occupied pool still requires a real connection to
release its permits.

The durable receive queue rotates pending pages and starts files that fit one
ordinary storage batch first within the selected page. Two file jobs can run
concurrently. When both slots are busy with bulk work, a newly queued,
authorized small file can displace the newer bulk turn. The displaced job
retains its durable ticket and resume state. Once its previous worker retires,
the same pass can admit it again behind the small file. A resumed turn gets
an uninterrupted grace period before another promotion may displace it, and
the older bulk turn continues throughout. When a slot is free, small work can
start immediately. A coalesced demand wake captures an upper ticket bound and
retains the unexamined part of each bounded page between promotions. The
desktop runtime drives file jobs independently.

| Source | Encrypted | PlainTcp |
| --- | --- | --- |
| Original author | Direct signed record recovery. | Direct native byte-range service. |
| Eligible group member | Signed records the authenticated member is entitled to share and still retains. | Retained, verified ranges and original-author digest pages, subject to current group sharing policy. |
| Authorized post office | Offline retrieval through the recipient's opaque mailbox. A committed record updates the same durable progress as a direct pull. | The post office can serve retained, verified ranges to the exact recipient under a current grant, including before it has the complete body. |
| Certified same-account device | Uses the separate linked-device attachment exchange under current account policy. | Uses that exchange with the original signed range index. |

**Encrypted.** An ordinary direct push first tries original-author pages with
up to eight individually framed chunks and a shared durable write. The sender
uses legacy reconciliation if the peer or attachment cannot use those pages.
Direct recovery rotates up to three eligible candidates and runs at most two
concurrently. Sources claim the earliest missing indices they advertise.
Shared claims prevent duplicate requests and keep adjacent records together
for a durable write when a source has a contiguous run.
One source can pipeline 32 frames. Multiple sources start at four each and
adapt within the 32-index availability ceiling. Each connection can advance four
windows per turn. Resume uses a qualified original-author prefix or bounded
inventory or range reconciliation when the retained history is irregular.
The receiver verifies identity, signature and lineage, syncs the ciphertext pack
and commits up to eight contiguous records in one index transaction. An active buffered batch flushes
on the 200 ms deadline or interruption. Out-of-order and special admission paths
retain their per-event checks. Mailbox retrieval is separately scheduled and
wakes direct recovery when newly retained records change what is missing.
Above the legacy 200,000-ID inventory boundary, a compatible original author can
continue from the durable prefix using the sequential path. Replicas and older
peers can use bounded range reconciliation. Export streams the retained chunks in
order through authenticated decryption and final file integrity verification.
See [signed transfer serving](../../crates/mesh-talk-core/src/node/serving.rs),
[sequential recovery](../../crates/mesh-talk-core/src/node/session/linear_file.rs)
and the [payload pack](../../crates/mesh-talk-core/src/eventlog/repository/attachment_payload.rs).

**PlainTcp.** A receive can admit up to two participant and two post-office
connections. The original author has first preference in the participant list.
The first validated source starts immediately. Other admitted handshakes can join
while ranges are still missing. Each connection retains its own setup deadlines.
The receiver leases disjoint digest pages and requests only missing ranges the
source advertises. Requests adapt to the
observed receive, verification and checkpoint time with an approximately one-second
target. Each adjustment can halve or double the batch size, within the 256-chunk
ceiling. The signed chunk layout stays fixed. Receivers validate its chunk size
against the protocol's file-size rule. Changing that rule for existing offers
would break compatibility, so runtime tuning adjusts request batches. Each lane
writes its ranges at their final offsets in the same part file, verifies each
digest and syncs the data and proof before advancing the shared bitmap. A failed
lane releases unfinished work for another eligible source. One owner checks the
whole-file SHA-256 and publishes the result before acknowledging completion. If final
verification finds checkpoint damage, intact signed ranges can retain their progress.
Parallel receivers dispatch proof writes, file sync and bitmap persistence
to blocking workers. While one lane waits on a checkpoint, another can read and
verify disjoint ranges. Bitmap publication stays serialized. A cancelled receiver
retains its local claim and runtime access until outstanding writes retire.
If export later detects corruption in a published cache, revalidate the cache,
persist download demand and discard the damaged copy. A destination write
failure preserves valid retained bytes. Compatible participant links also
report durable checkpoints and a bounded final verification phase. Older
peers use the original request and completion frames.
Publication and recall cleanup retain only the exact file's claim during
filesystem work. The receiver checks the claim again before acknowledging a
finished publish. Other files can still report progress and admit work.

When native reception stops before completion, the opt-in receive-work
report distinguishes route interruption, changed authorization, and local
storage failures. It aggregates counts without file, path or source identifiers.
A surviving source can still finish the file without recording a failed download.

Active PlainTcp transfers use bounded control writes and reads, native payload
operations and checkpoint waits. A source waiting for more work uses the
control idle budget. While the receiver waits for ranges owned by other
sources, advancing durable checkpoints can renew a bounded wait. Repeated
ranges and checkpoints leave the current deadline in place. The final phase
allows time for the whole-file scan, publication and delivery of the receipt.
For older peers, an ordered request reaching EOF or a complete set of ranges
sent on one connection is a verification hint. If
the source closes while the receiver finishes a resumed file, the next
exchange can confirm the published result. Initial best-effort delivery and
group relay work retain explicit scheduler turns and can resume from durable
ranges. Native range operations keep their per-operation ceilings to bound
policy admission and cancellation. A synchronous filesystem call may delay
the surrounding task until the operating system returns.
See the [signed range layout](../../crates/mesh-talk-core/src/file/verified_ranges.rs),
[parallel receiver](../../crates/mesh-talk-core/src/node/session/raw_file/parallel.rs)
and [receive store](../../crates/mesh-talk-core/src/node/raw_receive_store.rs).

## Duplicate work and completion

| Boundary | Evidence and deduplication |
| --- | --- |
| Sending to a device | Check its current manifest-bound completion before retrying. Encrypted direct sync can query durable possession of the final signed event. A plaintext receiver can report `AlreadyComplete` or request only its missing ranges. |
| Receiving a file card | History can populate the message ledger before the first file receipt. The desktop uses the first local receipt timestamp (`receivedAt`) to distinguish that case from replay. Queue eligible files once, preserve read state and keep suppressed or dismissed files out of the tray. |
| Receiving bytes | Plaintext leases each digest page once per active download and skips checkpointed ranges. Encrypted pulls claim each author and sequence within a round and skip locally retained events. |
| Retrieving from post offices | Opaque mailbox fetches claim each mailbox and outer record ID in flight. For a bounded set of recent direct commits, the participant can match the exact mailbox wrapper to a still-retained inner record and skip its body. Simultaneous first requests and unknown wrapper IDs can still overlap. Durable admission retains one inner record. |
| Reconnecting | An interruption can replay bytes received before the last durable checkpoint. Every retry rechecks the current manifest, authorization and retained progress. |

An offer confirms that a file card can be synchronized. A custody receipt
confirms that the post office holds data for the destination. Private delivery
settles per device through a matching completion control or the direct payload
protocol. PlainTcp returns `Done` after whole-file verification and local
publication. Encrypted direct delivery uses durable confirmation of the final
signed record. Group attachment outcomes are per recipient. Saving has its own
device-local verified publication. Both payload readers write to a unique
temporary destination file before length checking, syncing and publishing it.
See [device-local attachment exports](../ARCHITECTURE.md#device-local-attachment-exports)
for save intent and receipt ownership.

## Offline custody, retention and recall

An indexed post office serving PlainTcp records a signed grant that binds the
publisher, exact manifest, recipient device, relay and expiry. One relay can
retain one plaintext body for multiple grants from the same publisher and
manifest. The relay physically reserves storage, resumes unfinished acquisition
from its durable state and acknowledges complete custody after verification and
sync. A group dispatch settles on the first relay that confirms exact custody
for the current request. Candidate setup can overlap, while only one candidate
can publish the payload for that recipient job. Alternatives stop when custody
is confirmed.
One slow relay cannot delay settling a successful alternative. Encrypted
attachments use recipient-encrypted mailbox admission and retrieval under the
same aggregate storage budget. An encrypted group upload that ends its turn
after a durable acknowledgment of newly submitted mailbox records resumes
at the initial three-second interval. Attempts without such progress retain
the existing exponential backoff.

Both private and group attachments above 64 MiB have three days of eligible
post-office custody from the signed file offer. An earlier message expiry
takes precedence. PlainTcp carries the deadline in the signed grant. Encrypted
payloads use a marked, per-file short-retention mailbox. The file card and
controls use the ordinary mailbox. When federation is enabled, the sender
advances both body mailboxes on the selected relay. Group dispatch explicitly
checks durable possession in both scopes. Private dispatch advances the local
exchange before the federated exchange and explicitly checks durable possession
in the final scope. The receiver opens the short mailbox after
acceptance using the existing download worker. Retries and federated copies
keep the original deadline. The post office uses its existing maintenance
worker to reclaim expired bodies in bounded daily batches. A running relay
can hold naturally expired bytes until the next UTC day boundary or until
active I/O releases them. A signed PlainTcp withdrawal makes the affected
grants eligible on the next maintenance turn after active I/O retires. Capacity
pressure can evict custody sooner.

Encrypted short custody needs a compatible sender, recipient, and admitting
post office. Direct transfer stays available. Grants and unmarked ciphertext
from earlier versions remain subject to their original rules. The desktop file
card uses a closed or open lock for encrypted or plaintext transfers. In chat,
expand transfer details for the mode label, custody deadline derived from retained
offer metadata, and relay observations. An information icon opens those details
when the mode is unknown. Progress, errors and consent controls stay visible.
The card refreshes with the existing visible-file snapshot.
A displayed body confirmation describes an earlier relay acknowledgment for
a recipient. Group pending state describes a local dispatch awaiting confirmation.
See
[plaintext custody](../../crates/mesh-talk-core/src/postoffice/plain_custody.rs)
and [relay metadata privacy](../network/post-office-metadata-privacy.md).

Recall withdraws sender-owned availability and stops further eligible transfer
as the withdrawal reaches the responsible source. Once the receiver projects
an authenticated recall, exclude that message and its device aliases from
receive consent, even after explicit approval. Recheck before requests and
at chunk admission, including late signed windows and legacy pushes. Retire
the claimed download revision when no eligible offer remains. A fresh scan
cannot revive a withdrawn offer. Other messages sharing the same sticker
retain their own authority. Bytes already in transit may still reach the
socket. For PlainTcp custody, a durable
withdrawal is retried when known relays reconnect and prevents grant replay during
its lifetime. Files already saved by recipients are under their ownership. See
[the recall decision](../decisions.md#recall-ordinary-file-messages). Offline delivery
requires a reachable authorized source that still has the needed bytes when the
recipient returns.

## Native I/O and performance

| Platform | PlainTcp sender | PlainTcp receiver |
| --- | --- | --- |
| Linux | `sendfile` from the source snapshot. | `splice` from socket through a pipe into the part file. Payload stays in kernel space on this path. The kernel or filesystem can copy internally. |
| macOS | `sendfile` from the source snapshot. | TCP fills a bounded writable view of the part file. A socket-to-page copy remains. |
| Windows | Overlapped `TransmitFile` from an independently opened snapshot handle. | TCP fills a bounded writable view of the part file. A socket-to-page copy remains. |

PlainTcp avoids an application payload staging buffer on the wire path across
these platforms. It still uses socket buffers and file-backed pages. Verification
reads the data and consumes CPU, memory bandwidth and potentially disk I/O.
Receive needs at most one view per lane of up to 4 MiB plus a chunk across a
window boundary. Linux also keeps one pipe per lane. Encrypted delivery uses
bounded application buffers for chunk crypto, framing and verification.
Unix native file operations hand off the multithreaded runtime scheduler while
the transfer retains the staging claim. A kernel file syscall can still finish
after the caller's nominal deadline. Windows cancellation retires the channel
and leaves the outstanding request and its capacity with the completion worker.
Windows checkpoints and file publication use same-volume write-through moves.
Both paths avoid a full-file heap allocation. Bitmap, retained proof, index
and disk use still grow with the amount of data. See the
[platform I/O rationale](../decisions.md#chunk-addressed-file-transfer-protocol-v2).

Larger files amortize connection setup and expose sustained network, CPU and
storage costs. Staging, checkpoints and whole-file verification grow with the
bytes processed. Available sources and competing jobs can change the effective
throughput. See the [measurement contract and historical baselines](../performance-requirements.md#outgoing-file-preparation).

## Verification entry points

- The [group loopbacks](../../crates/mesh-talk-core/src/node/group_file_delivery_tests.rs)
  cover both payload modes from offer to verified export without any post office
  route, and settlement when a second relay stalls. Exercise direct LAN separately
  from relay and WAN cases when measuring first-byte and completion latency.
- The [native loopback suite](../../crates/mesh-talk-core/tests/raw_file_transfer.rs)
  covers dual-mode transfer and export, large PlainTcp integrity chunks, and
  PlainTcp offline custody across sender shutdown and relay restart. To run its
  three native cases on a target OS, use
  `cargo test -p mesh-talk-core --test raw_file_transfer -- --ignored`.
- The [attachment capability selectors](../../crates/mesh-talk-core/validation.json)
  identify focused proof, interruption, restore and save tests and the native
  evidence required for changes. Windows, macOS and Linux native I/O should be
  exercised on the target OS. Record tested paths and outstanding platform or
  topology evidence with the change.

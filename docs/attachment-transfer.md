# Attachment transfer architecture

This reference describes ordinary file attachments in private and group conversations,
from the offer through verified delivery and export. For user controls, see
[Send files](help/topics/send-files.md). The
[network contracts](network-design-reference.md#ordinary-file-custody) own routing,
authorization and custody invariants. The [decision log](decisions.md#chunk-addressed-file-transfer-protocol-v2)
records compatibility choices. The [performance requirements](performance-requirements.md#outgoing-file-preparation)
own regression budgets and measurement requirements.

## Shared lifecycle

1. **Stage and offer.** The sender prepares a profile-owned source and sends a
   signed manifest bound to the conversation and exact file revision. The manifest
   binds the transfer mode, byte length, chunk layout and whole-file checksum.
   Ordinary files and encoded folder payloads have a 64 GiB limit.
2. **Authorize and check capacity.** The recipient's persisted decision is scoped
   to the offer and revision. A retry rechecks current entitlement. A capacity
   preview can influence route selection, while the storage owner makes the final
   admission decision. Plaintext receivers and post offices reserve space for native
   payloads. Signed transfers estimate remaining payload and record overhead, then
   check admission as records arrive. Both modes charge the post office's shared budget.
3. **Transfer and recover.** The same durable receive queue admits bounded work and
   selects the reader for the manifest mode. It observes retained progress through a
   shared interface. Each reader persists the evidence it can validate after restart.
   Sender retries use the retained source and recipient state. Recipients retry work
   that their durably retained data still lacks. Reachability and authorization are
   checked again before further transfer.
4. **Complete and save.** A post-office custody acknowledgment establishes relay
   retention. Recipient completion requires the exact manifest-bound proof and can
   travel independently of payload delivery. A file card, custody, recipient
   completion and a saved copy are separate states. Both modes use the same export
   publication flow. Each reader supplies verified bytes to a unique temporary
   destination file, which is length-checked, synced and published. See
   [device-local attachment exports](ARCHITECTURE.md#device-local-attachment-exports)
   for save intent, recovery and receipt ownership.

The shared implementation includes [receive admission and completion](../crates/mesh-talk-core/src/node/serving.rs),
[foreground and background private route selection](../crates/mesh-talk-core/src/node/delivery_runtime.rs),
[consent and completion proof selection](../crates/mesh-talk-core/src/node/file_consent.rs),
and [retained progress, storage estimates and export publication](../crates/mesh-talk-core/src/node/files.rs).
Foreground and scheduled delivery have separate handshake and retry orchestration.
Payload framing, durable checkpoint formats, multisource scheduling and custody
storage follow their respective transport paths.

## Payload modes

Both modes are available for ordinary files in private and group conversations.
The plaintext menu action selects a single file. Folder packaging uses the
encrypted attachment path. Encryption is the default. Plaintext is an explicit choice for one send and is kept across its
retries. The signed manifest determines the mode throughout transfer.

| Aspect | Encrypted | Plaintext (`PlainTcp`) |
| --- | --- | --- |
| On the wire | Indexed AES-GCM payloads in signed events, carried over authenticated Noise TCP for direct transfers. | Noise establishes identity and frames requests, proofs and receipts. Exact-length file bytes travel outside Noise framing on that same attachment TCP connection. Each active source can have its own connection. |
| Chunks | Fixed 48 KiB nominal payload chunks. Signed author and sequence bind each record to the file. | The sender fixes the chunk size when staging. It uses a 48 KiB floor, with the size above that floor rounded up to the next power of two from the file length divided into about 8,192 chunks, and capped at 256 KiB. MFM7 signed digest pages cover up to 256 chunks each. |
| Sender and receiver storage | The participants keep ciphertext extents in native transfer packs and signed record metadata in the profile database. Existing inline records remain readable. | The sender retains a profile-owned snapshot and signed index. The receiver retains a preallocated part file, a digest index and a durable bitmap. |
| Post-office storage | Recipient-encrypted mailbox records. The relay uses opaque mailbox identifiers. | The relay serves plaintext payload files under signed custody grants. The body is readable by the relay and on the payload route. Grants are stored in the relay's encrypted profile. |
| Resume proof | Committed signed records and their indexed extents. Sequential recovery can use a durable contiguous prefix. | Synced file ranges and original-author digest pages recorded in the durable bitmap. |

Legacy `Raw` leaves out the separate AES-GCM payload layer and still carries
payload inside Noise. Legacy MFM6 PlainTcp uses per-chunk digests delivered by the
authenticated original author. MFM7 binds digest pages to the author's signature,
manifest layout and page index, so a replica can serve the original proof.
Unsupported peers cannot accept a mode they cannot decode. Encrypted and legacy
Raw manifests never fall back to sending plaintext on the wire.

## Concurrency, source selection and assembly

The bounded receive queue rotates pending pages and starts files that fit one
ordinary storage batch first within the selected page.

Multiple destinations can have concurrent delivery work in either mode, within
the sender's work and connection limits. Each destination has its own grant,
progress and completion. Destinations can request different missing pieces at
the same time, and each destination assembles its own complete file.

| Source | Encrypted | PlainTcp |
| --- | --- | --- |
| Original author | Direct signed record recovery. | Direct native byte-range service. |
| Eligible group member | Signed records the authenticated member is entitled to share and still retains. | Retained, verified ranges and original-author digest pages, subject to current group sharing policy. |
| Authorized post office | Offline retrieval through the recipient's opaque mailbox. A committed record updates the same durable progress as a direct pull. | The post office can serve retained, verified ranges to the exact recipient under a current grant, including before it has the complete body. |
| Certified same-account device | Uses the separate linked-device attachment exchange under current account policy. | Uses that exchange with the original signed range index. |

**Encrypted.** Direct recovery tries up to three participant candidates and can
run up to two participant sources at once for disjoint sequence requests. One
ordinary signed source can pipeline up to 32 frames. Multiple candidates start
with four requests per source, adjust from completed windows and share the
32-index availability limit. Up to four windows reuse an active connection
per turn. Signed sequence requests use a qualified original-author prefix.
Irregular retained histories use the existing inventory or range reconciliation. The receiver verifies
identity, signature and lineage, syncs the ciphertext pack and commits up to eight
contiguous records in one index transaction. An active buffered batch flushes
on the 200 ms deadline or interruption. Out-of-order and special admission paths
retain their per-event checks. Mailbox retrieval is separately scheduled and
wakes direct recovery when newly retained records change what is missing.
Above the legacy 200,000-ID inventory boundary, a compatible original author can
continue from the durable prefix using the sequential path. Replicas and older
peers can use bounded range reconciliation. Export streams the retained chunks in
order through authenticated decryption and final file integrity verification.
See [signed transfer serving](../crates/mesh-talk-core/src/node/serving.rs),
[sequential recovery](../crates/mesh-talk-core/src/node/session/linear_file.rs)
and the [payload pack](../crates/mesh-talk-core/src/eventlog/repository/attachment_payload.rs).

**PlainTcp.** A receive can admit up to two participant and two post-office
connections. The first validated source starts immediately. Other successful
handshakes can join while the initial range requests are in flight. The receiver
leases disjoint digest pages to eligible sources and
requests only missing ranges each source advertises. Requests adapt to the
observed receive, verification and checkpoint time with an approximately one-second
target. Each adjustment can halve or double the batch size, within the 256-chunk
ceiling. The signed chunk layout stays fixed. Each lane
writes its ranges at their final offsets in the same part file, verifies each
digest and syncs the data and proof before advancing the shared bitmap. A failed
lane releases unfinished work for another eligible source. One owner checks the
whole-file SHA-256 and publishes the result before acknowledging completion. If final
verification finds checkpoint damage, intact signed ranges can retain their progress.
See the [signed range layout](../crates/mesh-talk-core/src/file/verified_ranges.rs),
[parallel receiver](../crates/mesh-talk-core/src/node/session/raw_file/parallel.rs)
and [receive store](../crates/mesh-talk-core/src/node/raw_receive_store.rs).

Source selection depends on reachability, current entitlement and retained bytes.
There is no global swarm scheduler coordinating every recipient's fragment
placement or unrestricted gossip replication. A private recipient does not
gain access to unrelated peers' copies. A group member's retained bytes only
become a source through the current sharing policy.

## Offline custody, retention and recall

Post offices are optional. Reachable private and group peers can exchange an
ordinary attachment from offer to verified save on a LAN with no relay. If
there is no authorized reachable source for a missing range, the transfer
waits for one to return.

An indexed post office serving PlainTcp records a signed grant that binds the
publisher, exact manifest, recipient device, relay and expiry. One relay can
retain one plaintext body for multiple grants from the same publisher and
manifest. The relay physically reserves storage, resumes unfinished acquisition
from its durable state and acknowledges complete custody after verification and
sync. A group dispatch settles on the first relay that confirms exact custody
for the current request. Candidate setup can overlap, while only one candidate
can publish the payload for that recipient job. Alternatives stop when custody
is confirmed.
One slow relay cannot delay settling a successful alternative. The same relay
maintenance owner expires grants and reclaims bytes once
the final grant ends. Encrypted attachments use recipient-encrypted mailbox
admission and retrieval under the same aggregate storage budget. See
[plaintext custody](../crates/mesh-talk-core/src/postoffice/plain_custody.rs)
and [relay metadata privacy](post-office-metadata-privacy.md).

Recall withdraws sender-owned availability and stops further eligible transfer
as the withdrawal reaches the responsible source. For PlainTcp custody, a durable
withdrawal is retried when known relays reconnect and prevents grant replay during
its lifetime. Files already saved by recipients are under their ownership. See
[the recall decision](decisions.md#recall-ordinary-file-messages). Offline delivery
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
Both paths avoid a full-file heap allocation. Bitmap, retained proof, index
and disk use still grow with the amount of data. See the
[platform I/O rationale](decisions.md#chunk-addressed-file-transfer-protocol-v2).

Throughput depends on file size, storage sync and cache behavior, CPU, route
latency, source availability and contention. Compare sender staging, receiver
readiness and verified export separately. Record total wall time, effective
throughput, process CPU, application heap and peak RSS, with the source revision,
build profile, route, OS, file size and sample count. Compare identical outputs
with an independent digest. A loopback measurement is evidence for the tested
path. WAN, group, multi-source and post-office throughput require separate runs.
See the [maintained performance tests and baseline](performance-requirements.md#outgoing-file-preparation).

## Verification entry points

- The [group loopbacks](../crates/mesh-talk-core/src/node/group_file_delivery_tests.rs)
  cover both payload modes from offer to verified export without any post office
  route, and settlement when a second relay stalls. Exercise direct LAN separately
  from relay and WAN cases when measuring first-byte and completion latency.
- The [native loopback suite](../crates/mesh-talk-core/tests/raw_file_transfer.rs)
  covers dual-mode transfer and export, large PlainTcp integrity chunks, and
  PlainTcp offline custody across sender shutdown and relay restart. To run its
  three native cases on a target OS, use
  `cargo test -p mesh-talk-core --test raw_file_transfer -- --ignored`.
- The [attachment capability selectors](../crates/mesh-talk-core/validation.json)
  identify focused proof, interruption, restore and save tests and the native
  evidence required for changes. Windows, macOS and Linux native I/O should be
  exercised on the target OS. Record tested paths and outstanding platform or
  topology evidence with the change.

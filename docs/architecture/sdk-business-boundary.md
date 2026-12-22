# SDK and application protocol ownership

Mesh Foundation supplies generic authenticated byte sessions, opaque replication,
cryptographic state machines, encrypted records, mailbox quota mechanisms and
verified blob transfer. It does not own chat events, group permissions or App
lifecycle. The consumer pins the coordinated SDK packages to `=0.1.0-alpha.7` on crates.io;
registry builds record their checksums in Cargo.lock. A local path patch replaces those sources and checksums during development.

`mesh-talk-protocol` is application-owned and not published. It preserves the
original device/account fingerprints and certificate signature domains, signed
chat events and event kind indices, discovery roles and account proofs, legacy
synchronization, pairwise relay envelopes and original mailbox wire/spool bytes.
Adapters in mesh-talk-core import this crate; SDK primitives never depend on it.
The historical device/account types are thin owners of profile and lifecycle
metadata: Foundation owns secret material, key generation, cached public-key
construction, signing and strict verification. The host selects all three
historical prefixes in one constant. Foundation computes the fingerprints and
certificate input under those exact prefixes.
No existing identity, encrypted record or wire frame is silently reinterpreted
under the SDK's neutral profiles.

Protocol regression tests pin these formats with independent golden vectors.

## Development checkout interfaces

The full consumer requires a coordinated local Foundation patch. The package
version alone cannot distinguish the checkout from crates.io alpha.7. Check
the source paths with `cargo tree --locked --workspace -e normal -f '{p} {f}'`.
The protocol adapter requires `mesh_identity::profile`, `mesh_mailbox::admission`
and `mesh_mailbox::outbox`, which the published alpha.7 packages lack.

Generate the patch from the SDK checkout as described under
[Updating the SDK](#updating-the-sdk). Before registry acceptance remove
local overrides, select a coordinated release containing the additions,
regenerate the lockfile and verify the same consumer scenarios.

| Foundation mechanism | Mesh Talk owner and evidence |
| --- | --- |
| Identity profile | [Protocol identity](../../crates/mesh-talk-protocol/src/lib.rs) pins the account, device and certificate domains. Run `identity_profile_preserves_wire_domains` to check historical IDs, signed bytes and rejection of a foreign certificate. |
| Blob byte ranges and packed progress (`BlobLayout::chunk_range` and `bitmap`) | [Direct transfer](../../crates/mesh-talk-core/src/node/session/raw_file.rs) validates manifest limits and signed pages, persists progress after staged writes and publishes only verified bytes. Exercise interrupted single-source and parallel transfers. |
| Connect latency, admission and retry history | [Session pool](../../crates/mesh-talk-core/src/node/session_pool.rs) selects endpoint keys, priorities, gate limits and wait budgets. [Delivery pacing](../../crates/mesh-talk-core/src/node/delivery_retry.rs) sets capacity, jitter and delays. Workers own cancellation and durable commits. Test route changes, stale completions and local contention separately. |
| Connect transient FIFO | [Call relay](../../crates/mesh-talk-core/src/node/relay_call.rs) verifies leases and neighbors, preserves the original deadline and sets payload and participant limits. No signal enters durable custody. |
| Mailbox replay, quota and lease decisions | [Protocol adapter](../../crates/mesh-talk-protocol/src/mailbox/browser.rs) supplies per-account limits and notification policy. Native and Worker hosts authorize, read usage and commit in their own transactions. Test expiry equality and duplicate requests against both. |
| Mailbox outbox | [Submission adapter](../../crates/mesh-talk-protocol/src/mailbox/outbox.rs) validates persisted route fields and sets the recovery threshold. The SDK checks the current pin and retry precedence. Test stale receipts after transfer, explicit retry during recovery and a restart after an ambiguous submission. |
| E2EE header and skipped-key limits | [Browser binding](../../crates/mesh-talk-protocol/src/browser_ratchet.rs) handles public fields. Web Crypto owns non-extractable private keys. The PWA owns chain advancement and commits state with the outbox. Run [browser conformance](../../scripts/validation/pwa-wasm.mjs) against freshly generated assets as well as native interoperability. |

### Released Blob verification

Published alpha.7 already exposes `BlobLayout::chunk_len` and
`BlobVerifier::for_layout`. [Drive exports](../../crates/mesh-talk-core/src/node/drive/objects.rs)
decrypt each fixed-size frame and pass its plaintext to the verifier. For
an empty object the adapter supplies one empty chunk without reading a
stored frame. The adapter rejects trailing bytes and stages the destination
until verification succeeds. Exercise `verified_export_preserves_empty_objects_and_rejects_bad_tails`.

### Development checkout stream verification

The local SDK adds `BlobStreamVerifier` for streams without a chunk count.
[Downloads](../../crates/mesh-talk-core/src/node/drive/share.rs) and
[replicas](../../crates/mesh-talk-core/src/node/drive/replica.rs) verify plaintext.
The office verifies [pinned files](../../crates/mesh-talk-core/src/postoffice/drive.rs)
before sending and [retained ciphertext](../../crates/mesh-talk-core/src/postoffice/drive/vault.rs)
against a trailer after replaying any saved prefix. Empty streams require the
empty digest. Overflow, truncation and digest mismatch prevent publication.
Hosts retain frame limits, authorization, durable commit and receipt ordering.
Account attachments, Favorites, personal downloads and group file assets
share the same stream check. Only legacy Favorites without a stored checksum
use `checksum()` to announce a digest before streaming. Group asset ciphertext
keeps its domain, index and length binding. For paged attachments, authenticate
the page before calling `BlobLayout::verify_chunk` with the selected digest.
Recheck the final object even when all progress bits are set.

An office waits up to ten idle seconds for a trailer after a body frame.
A fully retained prefix leaves the client its original scan budget under the
absolute five-minute deadline. A disconnect or timeout preserves resumable
bytes without issuing a receipt. A mismatched trailer discards the partial.
Run `core-blob-integrity` and `core-drive` against both committed checkouts.

### Applying the boundary by feature

Use the [channel guide](communication-channels.md) for entry points and completion evidence.
A shared mechanism may serve several channels with different authorization rules.

| Feature | Shared mechanism | Decision that stays with the host |
| --- | --- | --- |
| Accounts, enrollment and linked devices | Identity keys and signatures, encrypted storage | Certificate domain, membership, revocation and device lifecycle |
| LAN discovery, routed reachability and peer sessions | Authenticated streams, admission and latency | Multicast profile, peer trust, topology, permissions and timeouts |
| DMs, groups, temporary chats and reactions | Ratchets, signing and byte replication | Audience, membership epochs, recall agreements, expiry and receipts |
| Account sync, history, nearby posts and Moments | Range summaries and validated records | Index membership, access, retention, redistribution and recovery |
| Attachments, media and Drive | Layout, bitmap, integrity and encrypted records | Signed metadata, destination ownership, media transforms and staging |
| Offline delivery, public mailboxes and federation | Bounded paging, quotas, leases, retry and pinning | Eligible offices, forwarding trust, custody proof, deduplication scope and acknowledgement |
| Calls and live presence | Expiring opaque signals and lease windows | Caller permissions, media negotiation, wakeups and presence disclosure |
| Desktop, PWA, bots, MCP and local API | Use the same underlying protocol adapters where applicable | Local grants, key handles, UI, storage transactions and lifecycle |

## Choosing an owner for new or changed mechanisms

Apply this decision when a change introduces a wire codec, key operation, transport,
replication algorithm or reusable storage operation, or when an application adapter
starts repeating one. Inspect the version and features resolved by Cargo.lock, its
public API and a production caller. A facility on the SDK development branch
becomes available to Mesh Talk only after a coordinated dependency update.

| Decision | Evidence to look for | Example |
| --- | --- | --- |
| Use the SDK directly | The released operation already owns the invariant and failure behavior. | Frame I/O, Noise state transitions and canonical range summaries. |
| Compose an SDK port | The difference is a source, transport, cursor, policy or commit callback. Exercise a real adapter under rejection or retry. | BlobSession on SecureChannel, the SQL RangeRead adapter and the historical mailbox DeltaCursor. |
| Propose a narrow SDK addition | The consumer must reproduce a generic sensitive operation or extract secrets to perform it. Identify the missing operation, its inputs, error cases and a plausible independent use. | Device-key agreement for deriving a scoped shared key. Mesh Talk retains its historical derivation domain and peer-binding rules. |
| Incubate with the application owner | The generic contract or recovery behavior is still changing. Keep the smallest testable operation near its caller. Revisit when a second use exposes the same invariant or an SDK update supplies it. | Bounded relay forwarding and repair scheduling may yield reusable operations. Destination trust, authorization and custody stay with their existing owners. |
| Keep product policy local | Correctness depends on Mesh Talk identities, group membership, user intent, legacy bytes or runtime ownership. | Chat event kinds, recipient selection, account transitions and delivery status. |

For a candidate, describe the released APIs tried, the smallest remaining gap,
and who owns authorization, resource limits, cancellation and durable commit
where applicable. Record the decision in the affected PR; put durable changes
in this guide or the owning capability contract. Reassess on changes to that
caller or on SDK upgrades. An independent consumer or a small neutral fixture
should demonstrate reuse without importing Mesh Talk types.

For a transfer, first pin independent compatibility vectors and failure cases
at the consumer boundary. For cryptographic derivations include peer-key rejection
and byte-for-byte output for supported profiles. Verify new writes and historical
reads separately. For stateful operations cover interrupted work and retry under
the host's commit authority. Land the neutral operation and conformance tests in
Foundation, consume the released version through the existing owner, and remove
the superseded implementation after its callers pass the same vectors. Update
the affected validation selectors when ownership or coverage changes.

Foundation owns scoped device-key agreement in
[DM bootstrap](../../crates/mesh-talk-core/src/node/dm_ratchet.rs) and
[relay mailbox envelopes](../../crates/mesh-talk-protocol/src/mailbox/mod.rs).
The adapters supply separate historical domain inputs and output lengths. DM
responder bootstrap uses the identity crate’s optional ratchet-responder feature
to initialize the SDK state machine with the device-owned X25519 key. The transport adapter starts both roles of the historical empty-prologue Noise XX
handshake through Foundation's device-handshake feature. The device key owner
supplies X25519 key material to Noise. Mesh Talk owns early peer pinning,
presence proofs and admission before releasing its authenticated identity.

The application also maintains the following historical sealing profile.

### v1 recipient-sealed writes

The [v1 envelope](../../crates/mesh-talk-core/src/dm.rs) mixes static and ephemeral
X25519 agreement for one recipient. Compromise of the recipient's static secret
permits decryption of retained envelopes. The event owner signs the ciphertext
and enforces account, device or group authority. Ordinary new DM content uses the
[DM ratchet](../../crates/mesh-talk-core/src/node/dm_ratchet.rs). The outer event
kind alone cannot identify the cipher profile.

| New writes using v1 | Production entry and compatibility obligation |
| --- | --- |
| DM and group reactions and recalls (`React`, `Delete`) | [Reactions](../../crates/mesh-talk-core/src/node/reactions.rs), [account recalls](../../crates/mesh-talk-core/src/node/recall.rs) and [group actions](../../crates/mesh-talk-core/src/node/message_actions.rs) seal for individual devices or build a `SealedPayload` recipient list. Preserve fanout and the signed target ID. |
| Delivery receipts (`Message`) | [ReceiptPayload](../../crates/mesh-talk-core/src/node/delivery_receipt.rs) seals the confirmation for the original sender. Recovery must preserve its binding to the original event and the accepted receipt. |
| File manifests and personal-file evidence (`FileManifest`) | [File publication](../../crates/mesh-talk-core/src/node/files.rs) creates a signed event per destination. The personal-file path self-seals a detached proof whose ID binds those exact bytes. This concerns manifest metadata, not bulk chunk encryption. |
| Per-device profile publication (`Profile`) | [Profile I/O](../../crates/mesh-talk-core/src/node/profile_io.rs) calls [append_profile_publication](../../crates/mesh-talk-core/src/node/node.rs). Retained publication lookup precedes fresh sealing. |
| Group sender-key distribution (`KeyRotation`) | [seal_keys_for](../../crates/mesh-talk-core/src/node/channel.rs) wraps sender distributions per member during [channel operations](../../crates/mesh-talk-core/src/node/channels.rs) and [outgoing messages](../../crates/mesh-talk-core/src/node/outgoing_message.rs). Group message bodies have their own cipher. |
| Group metadata, history and device inheritance | [Metadata publication and retry](../../crates/mesh-talk-core/src/node/group_metadata.rs), [join-history release](../../crates/mesh-talk-core/src/node/join_history/indexed/send.rs) and [account receive-key sharing](../../crates/mesh-talk-core/src/node/channel_account_maintenance.rs) wrap keys for eligible devices. Recheck historical membership, source authority and the recipient at release. |

When reviewing a change, follow both direct `dm::seal` calls and wrappers such
as `SealedPayload::seal` to a production caller. Read paths include [manifest
reception](../../crates/mesh-talk-core/src/node/serving.rs), [selected reaction
history](../../crates/mesh-talk-core/src/node/reactions/selected/sources.rs) and
[history key import](../../crates/mesh-talk-core/src/node/join_history/indexed/receive.rs).
A decoder or test fixture alone establishes no new-write requirement.

Keep this profile with the application pending a second independent use with
the same key agreement, authentication and failure contract. Before changing
writers, establish reader capability for each destination, retain historical
reads and test mixed-version rejection, offline retry and replay of the exact
signed event after restart. A second event kind using the same helper supplies
coverage within Mesh Talk, but does not demonstrate independent SDK demand.

## Explicit application policies

The neutral SDK account has no lifecycle timestamps. This application's existing
account profile retains creation metadata and historical identifiers.
Sender-chain rebasing is an explicit SDK candidate operation; Mesh Talk retains
its existing authenticated recovery rules and gap threshold in the channel owner.
Both in-memory test helpers and durable checkpoint paths propagate candidate errors.
Checkpoint encoding and delayed/consumed-message semantics remain unchanged.

The protocol crate uses the SDK mailbox with default features disabled: it needs
generic quota and finite-window pagination mechanisms. Original chat envelopes, codec/spool profiles,
recipient addressing and expiry scheduling remain application-owned. The SDK's
new typed mailbox ports and optional MFOM2/spool adapters do not alter MTOM1 bytes.

### Oversized signed events in historical mailboxes

File attachments already use Foundation's indexed chunk encryption and blob
verification. The alpha.7 mailbox ports page and fetch individual opaque
records. Neither API defines how several historical pairwise envelopes bind
one signed chat event. Keep that wire profile in `mesh-talk-protocol`; keep
scope authorization, cursor-qualified retrieval, admission of missing ancestors
and recipient receipts in the existing core owners. A blob checksum alone
cannot establish the original event's authorship or delivery.

Incubate the bounded pair here. Reassess a neutral mailbox operation when an
independent consumer needs one logical object represented by several immutable
records. Its conformance cases should cover missing or mismatched parts,
out-of-order arrival and bounded reconstruction across a retry. The host must
still own the wire profile, final validation and durable commit.

## Shared range core and application recovery

The SDK owns `RangeIndex`, `RangeRead`, canonical summary construction and the
summary frame codec. `ReaderBinding` and `SummaryFrame::validate_for` own the
shared snapshot/frame admission rules, including scope, authority, revision,
pinned view and frontier qualification. Storage errors remain errors and failed
reads do not advance the checkpoint or overlap counts. The application's range
module re-exports those mechanisms without maintaining a second ID tree or
summary hash implementation. Compressed-prefix reconstruction uses the SDK's
`Prefix::common` and checked `Summary::lift`; the SQL adapter maintains its own
transactional rows without another canonical lifting algorithm. Its checkpoint
still owns blocked ancestors, ordered repair anchors, overlap-based
strategy and finite recovery frontiers. The SQL index implements the SDK reader
port under the existing selection lifetime and encrypted scratch owner. Repeated
summary lookups and node writes reuse the connection’s bounded prepared-statement
cache. Each execution binds the current view, lane and prefix and reads or writes
the live selection within its original storage operation. Do not move account/group
authorization or causal repair policy into the SDK.

Local-user credential codecs also use SDK signing material. Local user UUIDs,
login/password policy, Base64 public keys and raw 32-byte secret storage remain
application-owned and unchanged. The unpublished `KeyManager` Rust helper now
accepts/returns the SDK signer rather than a dalek secret-key object; known
workspace consumers infer that type. This source-level helper change does not
change account/device identifiers, wire formats or credential records.

## Receiving SDK diagnostics

Mesh Foundation libraries emit Rust `log` records. The executable installs the
process logger once and chooses the target filter, formatter and destination.
For example, a desktop host using the existing Tauri plugin can select storage
warnings for its local file sink with this builder configuration:

```rust
tauri_plugin_log::Builder::new()
    .level(log::LevelFilter::Off)
    .level_for("mesh_storage::record_log", log::LevelFilter::Warn)
    .targets([tauri_plugin_log::Target::new(
        tauri_plugin_log::TargetKind::LogDir { file_name: None },
    )])
```

Apply configuration to the host's existing builder before installation. The
example selects one SDK module; Mesh Talk's desktop builder also admits app
diagnostics and uses its bounded file writer. A custom Rust host can implement
`log::Log` to route records by metadata and format each accepted record for
its destination. Target and level are process-wide selectors. For an operation
that must react to replacement durability, inspect the typed
`ReplacementDurability::DirectorySyncPending` result. For mailbox spool deposit
timing, `deposit_observed` accepts a callback scoped to that deposit; keep it
fast. Service operators receive the privacy-filtered events described in
[desktop and service diagnostics](../ARCHITECTURE.md#operational-logging-and-diagnostic-exports).

## Updating the SDK

Upgrade all Mesh Foundation dependencies together, regenerate Cargo.lock and run
session, range and SQL selection tests. Published alphas are immutable and exact
pins prevent unintended prerelease upgrades.

### Cross-repository consumer acceptance

During local iteration use the SDK's `scripts/sdk.py patch --source crates-io`
to generate a temporary Cargo configuration. For review, commit the application
adapter and its compatibility tests on the candidate branch. Commit the SDK
change on its own branch. Run from Mesh Talk with both checkouts at the intended
commits (Python 3.11 or newer):

```sh
python3 scripts/ci/foundation-consumer.py --sdk ../mesh-foundation
```

This command checks out both committed HEADs into temporary directories, prints their SHAs,
uses the SDK's patch generator, verifies Cargo selected each local package,
and runs the full protocol library plus the core transport and ratchet contract
selectors with the resolved lockfile.
Only committed inputs participate. Use `--package`, `--target` and `--filter`
to select the affected consumer boundary. A selector must execute a passing test.
For a change spanning multiple capabilities, pass their validation contract IDs.
The candidate runner reads each owner's Rust selectors from the committed consumer
and shares one build directory across them. Unknown owners, owners without Rust
selectors and filters that execute zero passing tests fail the run. For example:

```sh
python3 scripts/ci/foundation-consumer.py --sdk ../mesh-foundation \
  --capability core-transport --capability core-ratchet
```

Use the workflow's `capabilities` input for the same selection, one ID per line.
The temporary source, lockfile and default build directory are reclaimed on exit.

For shared evidence dispatch **Foundation consumer compatibility** on the consumer
candidate ref with the full SDK commit SHA. The hosted job fetches and executes
the SDK inside a disposable container with a read-only consumer checkout. Pass
only the public SDK SHA and selectors to the container. Keep runner credentials,
the Docker socket and shared build caches outside it. Use the same capabilities
or explicit package, target and filter as the local run. Record the selectors
alongside the SHA pair. A baseline consumer
exercises compatibility with existing calls. Adoption evidence requires the selected
consumer test to reach the new API through a committed adapter. Keep application
IDs, historical wire vectors and rejection/retry assertions in the consumer.

Full-scope Linux CI checks coordinated exact registry pins and lockfile checksums
without requiring an SDK checkout. After SDK publication, upgrade the registry pins
and lockfile and rerun the affected consumer tests with `cargo test --locked` in
a clean checkout without the development override. Record registry and candidate
results separately. Local source compatibility cannot verify package contents.

## Historical mailbox paging through the shared engine

The application cursor implements the SDK `DeltaCursor` port and retains its
`first_seen`, account/conversation and epoch qualification. The SDK owns ordinal
advancement, lookahead, upper-window retention and completion/reset transitions.
The application wrapper retains the historical 1500-record request ceiling.
The page is a concrete alias of the generic four-field SDK page; MTOM1 cursor
fields/order, record IDs and existing serialization remain unchanged and covered
by independent compatibility fixtures. First-seen changes still force a reset.

Snapshot updates use an OS-held destination lease and preserve a verified sibling
backup if both installation and rollback fail. Retry from a clean reviewed SDK
checkout verifies recovery state before restoring or cleaning it. Never remove
an unknown backup or treat an existing lease file as proof of a live owner.
The ignored `.mesh-NAME.snapshot-lock` sibling inode coordinates processes even
when their temporary-directory environments differ.

During recovery, an empty target directory is not an installed snapshot and cannot
authorize deletion of a verified backup. Export preserves both and reports the
ambiguous target. Verify the backup, remove only the empty placeholder with
`rmdir`, and retry. Empty directories remain supported for fresh installation
when no recovery backup exists.

## Persistent reader operation contracts

The SDK also offers `reader::prepare` for standard bounded reader discovery.
Prepared turns release continuation only after the host's synchronous atomic
commit succeeds. The production SQL index is exercised against this contract
with actual repository transactions, rejection, retry and selection retirement.
The SDK's opt-in `test_support::check_reader` also checks this real SQL adapter
against canonical summaries and membership probes; it is development-only and
does not replace application-specific authorization/transaction tests.
This is adapter conformance evidence, not a claim that production causal repair
uses the standard SDK checkpoint. That recovery owner continues to use shared
reader/frame qualification with its application-specific checkpoint.

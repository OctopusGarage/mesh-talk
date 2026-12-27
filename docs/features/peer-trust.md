# Account profiles and contact verification

An account profile contains one display name, an optional biography (About), an
avatar and an optional creation timestamp. Editing the ordinary nickname or About
saves the profile locally; signing and synchronization happen automatically.
The conversation header shows the contact's About text in the available space;
its full text is available in the contact's profile. Account ID copying and QR
sharing identify the account. They do not grant verification.

## Personal status

Set a status from the sidebar or your profile. Choose a preset or enter an
emoji and a name of up to 12 Unicode characters. The optional note allows 40.
Saving or renewing starts a new 24-hour window. Ending a status leaves About
intact. The direct chat header gives the status priority beside About. Select
it to see the full note and expiration time.

Status uses the public profile audience, including peers who cannot read
verified-only Moments. It conveys no availability or trust. The account signs
a separate MTST1 record so the existing profile and avatar formats stay
compatible. The encrypted profile database retains one latest record per
account (up to 1,024 accounts and 1 KiB per record). Higher revisions win,
then a clear wins a tie, then signature bytes break remaining ties.
Existing profile publication handles edits and reconnection. Offline peers
can miss early clears until synchronization. Readers hide expired values
using their local clock and mounted views share the deadline scheduler.
Expiry requires no network traffic or periodic scan. It does not erase
previously delivered data or the retained record used to reject replays.

## Creation metadata

New accounts record their creation timestamp when their account key is generated.
The encrypted account keystore installs the key and timestamp together, before
profile initialization. Concurrent creation cannot overwrite an already created
account. The new file framing makes old clients fail authentication rather than
misinterpret metadata as a different secret. Use an updated client for these
account files. A failed startup can retry without losing or replacing that timestamp.
Neither the desktop edit commands nor the ordinary profile edit intent accepts a
creation timestamp. An established timestamp cannot change through profile edits,
rename, avatar changes, login, recovery or device linking.

The timestamp uses the originating device's local clock. Automatic recording and
an immutable application field do not establish independently trusted wall time.
A modified client or an account-key holder can sign false presentation data.
Account IDs derive only from the public key, never from names or timestamps.

Legacy accounts without creation metadata remain unknown. Local user registration,
first login, backup creation and filesystem timestamps are different facts and
must never fill that gap. Old `MTC1` cards may contain manually declared dates;
those dates and their witness receipts never become account creation metadata.
Legacy peer names and biographies remain readable, with the creation date unknown.

Versioned pairing transfers creation metadata independently of message-history
sharing. New initiators require metadata-capable responders: a failed negotiation fails
without silently retrying an older format that would lose creation metadata.
Upgrade the other device before linking if it lacks that support. Legacy request
encodings remain readable by the responder; absent historical metadata stays unknown. Snapshot schema 4 requires a singleton
`AccountCreation` record even when the timestamp is unknown. A snapshot's own
profile must agree with that record. Recovery installs the original metadata
before opening the restored account; a backup's timestamp is never substituted.
Schemas 1–3 remain readable without inventing a creation timestamp.

## Private verification

| Information           | Meaning                                                                                                     |
| --------------------- | ----------------------------------------------------------------------------------------------------------- |
| Signed profile        | This account authenticated these presentation fields.                                                       |
| Account creation time | The originating client recorded this local-clock time when generating the account.                          |
| First observed        | This installation first recorded a certified account/device observation at this local time.                 |
| Device changes        | This installation observed different certified devices for the account; multi-device use can be legitimate. |
| Verified contact      | You explicitly compared the device safety number through an independent trusted channel.                    |

Desktop and Android share [the native verification rules](../../crates/mesh-talk-app/src/trust.rs).
Each installation keeps its own observations and one current manual grant
per contact account. A new device on the same account needs its own
comparison before replacing that grant. On the internal Android client,
open contact details and select **Verify contact device**. Review the
previous selection, compare a complete device ID and explicitly confirm
the match. You can remove verification even when the device is offline.

An account has one signed nickname, avatar and bio (personal signature) across its
linked devices. Own-account rows use the signed profile. Other contacts retain
their verified announced nickname; a stale legacy profile label must not replace it. Nickname edits preserve the bio, avatar and established creation metadata;
they do not create a new identity. Joining a kept account adopts its signed
profile rather than publishing the joining local profile's old nickname. Desktop
linking also adopts the source account's login name and password through the
[private account access boundary](../network-design-reference.md#g-linking-and-ongoing-account-synchronization).
Login names remain distinct from public nicknames; passwords never appear in public cards.

An explicit biography save also repairs a missing ordinary profile after an old
linked-account upgrade. It initializes only the missing nickname from the current
account runtime, retains the account avatar and immutable creation metadata, and
uses any signed nickname received before the authorized commit. Startup does not
use this edit fallback to publish a joining device's previous nickname. Invalid
input or retired session authority creates no profile.

Publishing finishes once the signed profile and its outgoing events are committed
locally. Peer and post-office fanout continues independently; an unavailable
contact must not hold the profile dialog busy or block unrelated chat commands.
Local send commits acquire host session authority before the delivery journal so
concurrent card/legacy-avatar publication cannot reverse that lock order.

Background fanout retains one scheduler and at most two actual in-flight
publications. Each turn selects recipients and post offices from one roster
snapshot and checks current relay permission after releasing the roster lock.
Profile/source, roster, network and policy observations trigger
semantic comparison before storage reads; ordinary heartbeat or UI observations
do not earn new retry credit. Pending failures retain their completion-based
retry deadlines. A fixed five-minute repair covers missed legacy observations;
unrelated notifications cannot postpone it. Names still update when no public
profile exists or network capacity is occupied. Relayed name-only changes notify
the same roster observers without changing presence or granting authority.
An expired retry cannot run while actual capacity is full; completion releases
that capacity before queued work is admitted. Runtime retirement drops the owned
network futures, and an older completion cannot settle a replaced publication.

An unchanged history publication may defer profile fanout for five minutes only
with fresh qualification from every required recipient and mailbox scope. Empty
results, denied uploads and unknown or unfinished work remain retryable. The
qualification must retain current source, policy and control-scope checks after
awaited stages. Direct reconciliation still runs; its completion takes precedence.
This quiet result does not mark delivery or current relay custody and does not
permanently complete fanout. Relevant source, scope and recipient-revival events
still trigger prompt work.

A valid profile signature never establishes a person's identity, honesty or
verification status. Profiles never grant verified-contact message pulls.
First-observed time, device history, aliases and verification flags remain private
local state. Legacy observation records without a date remain unknown.

The application has no public introduction, creation-witness, signed JSON import
or export, or separate profile-publication workflow. Frozen legacy signatures and
snapshot tags remain readable for compatibility; they do not restore those user
capabilities or convert private observations into public statements.

## Storage and delivery

### Recover a device that changed accounts

A device that joins another account keeps its device keys but presents a new
account certificate. A recipient with a saved binding may block that change;
passive discovery alone must not relabel a previously pinned device. Its own
account siblings receiving a sent copy does not establish recipient delivery.

Updated clients automatically repair an exact saved device binding when the
linked device supplies a valid, durable transition signed by its previous account,
current account and unchanged device keys. The proof is bound to the authenticated
connection and survives reconnects. This repairs device attribution and legacy
group counts; it does not merge whole accounts, change established group grants,
transfer old conversations or mark new safety numbers verified. Private account
information is not broadcast to contacts. See the
[transition contract](../network-design-reference.md#g-linking-and-ongoing-account-synchronization).

For early links without a retained transition proof, manual recovery remains:
On the receiving device, open the affected contact's member profile or
verification dialog. The account-change section shows the previously saved
account, currently presented account and complete device fingerprint. After
checking the change with the contact, **Accept this account change** authorizes
only that exact device and reviewed old/new account pair. Opening the dialog
changes nothing; a stale proposal must be refreshed and reviewed again.
Other pending changes for the same account remain unaccepted. Safety-number
verification and old conversation history remain separate. An existing queued
message can retry after acceptance; it does not need a new logical message ID.

## Implementation ownership

`identity/account.rs` and `identity/account_keystore.rs` own creation metadata.
`node/account_profile_data.rs` owns bounded `MTP3` profile signatures and encrypted
current-profile storage. `node/account_profile_io.rs` owns admitted local edits,
legacy migration and authenticated reception. `src-tauri/src/account_profile.rs`
exposes session-bound profile reads and biography edits; the ordinary nickname
uses the existing authentication owner and updates the same profile.

The new profile store retains at most 1,024 current accounts and 32 MiB of encoded
profiles, with bounded journal compaction. Names are capped at 256 UTF-8 bytes,
biographies at 2 KiB and avatars at 128 KiB. Wire decoding is bounded before
deserialization, rejects trailing bytes and rechecks signatures. Equal profile
revisions use the same clear-first avatar order as compatibility profiles, with
signature ordering resolving metadata-only ties; an established creation timestamp cannot
be changed by a later profile. These are resource and consistency rules, not
reputation measures.

The durable profile is the accepted edit intent. Its avatar projection is repaired
on retry or reopening if a secondary write fails. Local acceptance returns without
waiting for network fanout. Host authority is entered before the delivery journal;
profile and avatar publication share the publication lock. A biography edit derives
the current nickname inside that lock, preventing a queued edit from undoing a
concurrent rename.

Each new publication emits `MTP3` followed by its `MTPF1` compatibility avatar. The
avatar event requires the profile event as a parent. Old `MTC1` and `MTPF2` records
remain authenticated and readable; their retired metadata is not reissued. Profile
compaction retains required parents and current leaves. Child-first opaque mailbox
pages defer the child until ordinary parent validation succeeds, without blocking
messages and authenticated recipient receipts in the same mailbox.

Successful outbound profile reconciliation projects any imported signed sibling
profile before recording publication as complete. Durable event import alone does
not update the current nickname, biography or avatar; publication must use the
same authenticated projection owner as inbound exchanges.

The runtime tracks successful profile revisions per present peer. Failed direct
or relay attempts retry accepted events rather than appending duplicates. At most
two profile deliveries run concurrently, with untouched peers ahead of retries.
Reconnect and ordinary reopen redeliver the retained events for an unchanged
publication. A local sender fingerprint binds the account, both complete device
identities, exact signed payload and required Profile parent; it commits in the
same transaction as the canonical event. The encrypted repository retains at
most 1,024 fixed-width references, never plaintext profile copies. Each reuse
reads and validates the retained original; missing or evicted evidence takes the
normal publication path and storage failures remain errors. Legacy standalone
logs retain their existing append behavior.
Existing bounded control deadlines and runtime cancellation apply. A new revision,
including an avatar clear, is eligible without a reconnect; disappearing peers
lose their publication cache and receive the current profile when they return.
Unchanged failed publications, including preparation failures, back off from five
seconds to five minutes after completion. Profile revisions, full peer identity,
effective recipient and eligible-relay routes, genuine availability revival and applicable policy/network
changes allow prompt attempts; identical presence heartbeats do not reset the
wait. Completion belongs to the exact selected target instance, so an older
attempt cannot settle replacement work. The existing three-second metadata poll
still discovers changes; it does not authorize repeated expensive exchanges.

See [account and device identity](../ARCHITECTURE.md), [module ownership](../architecture/module-boundaries.md),
[backup recovery](backup-recovery.md) and [contact verification](../help/topics/verify-contact.md).

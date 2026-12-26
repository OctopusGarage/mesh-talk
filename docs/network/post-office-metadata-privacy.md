# Post-office metadata privacy

## Current relay boundary

New clients wrap each signed event in a recipient-encrypted **opaque outer
event** before syncing to a post office. All relay users write a legacy
relay-specific copy. A visible client that enables bridge discovery also
writes a version-3 federation copy. Both have a pairwise mailbox ID, a
pairwise pseudonymous signing key, an opaque
sequence number, no parents, zero logical and wall-clock timestamps, and a
constant `Message` kind. The original signed event, including its author,
conversation ID, kind, parents, timestamps, channel controls, file metadata,
and ciphertext, is inside AES-256-GCM ciphertext. Relay storage and sync see
only the outer event. Direct peer sync still exchanges the original signed
events over authenticated Noise.

The mailbox ID, AEAD key, nonce-derivation key, and pseudonymous signing seed
come from a domain-separated HKDF over the pair's X25519 static DH secret
and both complete public device identities in canonical order. The legacy
format also binds the relay's Ed25519 key; version 3 uses a different domain
and has the same mailbox ID on every trusted relay.
Both devices derive the same mailbox without registering a token. A third
device and the relay cannot derive it. Each inner event's signed 256-bit ID
derives a deterministic AES-GCM nonce under the mailbox nonce key. Since the
event ID commits to the whole signed event, a repeated upload produces the
same outer event and the relay deduplicates it. Distinct events sharing a
nonce would require a cryptographic collision. The recipient verifies both
outer and inner signatures, the AEAD tag, the derived nonce, and the inner
event's ordinary causal and privacy admission rules. Invalid or incomplete
inner history is not surfaced.

The encrypted inner object is length-prefixed and padded to one of six size
buckets (512 B through 60 KiB); oversized objects cannot use the relay.
Padding reduces size detail but cannot hide traffic timing, packet count,
or the bucket. File chunks use the same wrapper as messages and channel
controls. The production relay rejects old clear-header event shapes.
New clients also refuse ordinary inbound sync requests from a relay, so a
relay cannot ask for the local clear event log. A new client can upload its
opaque wrapper to an older relay because the outer event uses the existing
signed sync wire. Old clients cannot upload their clear events to a new
production relay. No automatic clear-metadata fallback exists.

Trusted relays exchange a bounded inventory and reconcile only version-3
opaque mailboxes over authenticated Noise connections. Relay exchange requires
explicit identity pins or mutually verified, expiring memberships issued by an
operator-approved network authority (see [relay membership](../../SECURITY.md#relay-membership-and-software-integrity)). The inventory
contains pseudonymous mailbox IDs, event-set digests, and original arrival
times. Unchanged mailboxes require no event sync. Federation extends
metadata visibility to every trusted relay in the group: they can correlate
the same pseudonymous mailbox and event IDs across sites, but cannot decrypt
the inner event. The legacy format remains relay-specific.

## What remains visible

Optional [registration-origin disclosure](../network-design-reference.md#optional-registration-origin-disclosure)
adds a participant-approved office name and identity to directory metadata.
It defaults off and uses the existing encrypted channels; participating relays
can read it. This does not change the recipient encryption of message content.
The participant controls disclosure on the registering device. Turning it off
stops new consent; existing signed origin proofs retain only their original
15-second lease, and already observed information cannot be erased remotely.
An office name can reveal a site. Disabling this optional disclosure does not
hide TCP addresses, existing discovery observations or immediate introducers.

| Relay observation                              | Why it remains visible                                                                       |
| ---------------------------------------------- | -------------------------------------------------------------------------------------------- |
| Authenticated connecting device and IP address | Noise identity authentication and TCP routing                                                |
| Pairwise opaque mailbox ID                     | Selecting the stored queue for sync; version 3 uses the same pseudonym across trusted relays |
| Pseudonymous outer author and opaque event ID  | Relay event-log integrity and deduplication                                                  |
| Size bucket, count, upload/pull time           | Storage, traffic, and retrieval behavior                                                     |

During an upload, the receiving relay sees the identity and IP address of its
immediate peer. For a federated transfer, that peer is another relay.
The stored envelope contains neither the peer’s IP address nor a readable
original author. Later attribution to a particular device from a stored copy
depends on additional evidence, such as observations retained from a connection.
A shared network address alone cannot identify the person who wrote a message.

The relay can correlate uploads and pulls to infer who communicates with
whom, even though the mailbox ID has no readable identity or conversation
field. This is **metadata minimization**, not anonymous communication.
Encrypting routing fields to the relay would not hide them from that relay;
removing connection linkage would require an anonymity system with different
transport and retrieval assumptions. A relay can still delay, withhold,
delete, or replay opaque events. The recipient's signed-event validation
prevents forgery or silent alteration, and normal retries handle duplicates.

Operating a relay does not grant the keys needed to decrypt the inner event.
An operator who is also an authorized recipient can read their own messages;
an attacker who obtains an endpoint's private key crosses a separate boundary.
The outer wrapping has no forward secrecy against later compromise of one
pair's long-term X25519 key. Such a compromise can reveal recorded headers
and controls for that pair. DM text has a separate Double Ratchet, but its
initial sending chain uses the recipient's permanent key; recorded group
sender distributions are also sealed to permanent member keys. These paths
have the retrospective-decryption limitations described in the
[security policy](../../SECURITY.md#known-limitations). They do not allow a relay
without endpoint secrets to read messages.
Relay copies of V1 events from earlier clients remain readable until evicted
and cannot be retroactively hidden. New clients do not query those V1
conversation IDs from a relay: doing so would disclose the IDs again,
possibly to a different relay. A sender must retry the event through the
opaque mailbox or deliver it directly. Pending V1-only custody may therefore
expire without delivery if its sender never reconnects.

## Routing and delivery

DM and delivery-control conversations are wrapped only for their addressed
device pair. A channel is wrapped only for current members; a removed member
does not get later events. File chunks are wrapped for the explicit file
destination after recipient consent. A recipient with no direct sender route can
return its signed, exact-offer consent and verified-save completion through the
same encrypted pairwise mailbox. These controls are wrapped before transmission;
the relay cannot read the decision, manifest binding, or completion proof. They
remain outside the ordinary chat event projection and are stored locally in an
encrypted protocol sidecar. The recipient pulls its mailboxes with
historically verified peers, decrypts, and runs ordinary local event admission.
This permits an offline sender, channel invitation, receipt, or file to arrive
through the relay while the original sender is stopped. The relay remains a
bounded buffer, not the source of truth: its event-count and 512 MiB ciphertext
budgets evict whole mailboxes, and authors retain their original durable
events for direct retry.
The post office expires ordinary whole mailboxes 30 days after their first
event arrives. The indexed relay checks expiry when serving a request and
uses the existing maintenance worker for scheduled reclamation. Its
encrypted profile stores arrival times and a durable expiry cutoff. The
legacy format stores arrivals in the password-encrypted `relay.retention`
sidecar. The event-count and byte budgets can evict a mailbox sooner.
Federation carries the earliest arrival time to new ordinary mailbox copies,
so a transfer does not restart the 30-day clock. An inventory entry for a mailbox not yet held locally stays
in bounded, connection-local memory. Its arrival time is persisted only with
the first validated event; disconnecting or supplying rejected events cannot
leave durable records for nonexistent mailboxes. This requires one durable
arrival write on first custody of each imported mailbox, rather than persisting
the whole unvalidated inventory in advance. Later events and duplicates do not
repeat that write. A newly learned earlier arrival can correct an existing
mailbox's clock through a bounded metadata rewrite; unchanged hints do not
rewrite it. Existing mailboxes
without an arrival record start their 30-day clock on the first upgrade startup
so the upgrade does not discard queued messages immediately. A sender that
still holds an event may upload it again after expiry, starting a new mailbox.
For encrypted attachments over 64 MiB, the sender places the body in a
separate pairwise mailbox with a public short-retention marker and an absolute
expiry in UTC seconds. The default is three days from the signed offer, capped
by any earlier message expiry. The locator groups a file's encrypted payloads
for one pair and retention scope. The file name, exact declared size, file
identifier, and contents remain inside encryption. Capacity previews round
the estimated footprint to 16 MiB buckets. Relays can also infer traffic
volume from observable event counts and padded lengths. The file card and
controls keep ordinary mailbox retention. The existing maintenance owner
reclaims expired scopes in daily batches. The federated variant projects the
absolute expiry into the existing 30-day wire horizon, preserving the same
deadline even at an older federation relay. New short-scope admission requires
a relay that advertises support.

Legacy relay-specific mailboxes do not replicate. Version-3 copies reconcile
opportunistically among reachable trusted relays. This can copy events to
several relays, but using several relays does **not guarantee replicated
custody**: there is no guaranteed replica count or custody quorum. An
unreachable relay cannot receive a new copy; eviction, expiry, or relay
withholding or deletion can remove the only available copy before another
relay receives it. If a route fails, an existing local copy remains queued
only within its retention and capacity limits. A sender that retains the
original event can retry through another reachable eligible relay.

Clients have no remote operation that guarantees deletion from all relay
queues. Local deletion or recall does not prove that every opaque copy was
removed, especially at an unreachable or malicious relay. Honest relays apply
their own expiry and eviction rules; a malicious operator can retain ciphertext
beyond them. Recipient validation and duplicate handling protect accepted
content, but neither establish replicated custody nor force remote erasure.

## Acceptance and operational limits

Loopback tests cover an offline DM and a channel invitation, assert that the
relay stores only opaque mailbox events, and verify that the recipient can
recover them. Crypto tests cover deterministic deduplication, size padding,
recipient isolation, and signed inner-event validation. A production relay
test rejects an old clear-header upload. The full backend suite includes
delivery receipts, consent-gated files, restart, and private-mode cases.

Current indexed relays negotiate mailbox delta sync. Receivers use bounded
cursor pages and fetch selected wrappers. Qualified receive checkpoints can
resume after restart. A mailbox watch can wake a quiet receiver when the
relay changes. Recipient delivery requires separate durable acceptance
evidence.

Peers that explicitly lack delta support use the legacy ID exchange and
seen-ID hints. A failed exchange after successful negotiation stays on the
indexed recovery path. Both paths preserve deduplication and retry events
whose durable acceptance is unresolved.

Relay retention remains independent of recipient receipts. Whole-mailbox
eviction and age limits can remove a copy before a recipient reconnects.
Recovery then depends on another retained, reachable, authorized source.
Do not claim sender/recipient anonymity or metadata forward secrecy from this
implementation.

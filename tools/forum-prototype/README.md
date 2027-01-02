# Standalone forum experiments

Run `node --test tools/forum-prototype/prototype.test.mjs` from the repository
root with Rust and system SQLite development files installed. For raw model
measurements run `cargo test --locked -- --nocapture` in this directory.
The standalone workspace has no production consumers.

## Selective relay

Run `cargo test --locked --test relay -- --nocapture` in this directory.
The [scenarios](tests/relay.rs) and [failure cases](tests/relay/failures.rs)
exercise the [candidate policy](../../docs/requirements/forum-discussion-requirements.md#selective-relay-prototype).

- [Signed objects](tests/relay/model.rs) use deterministic test identities,
  Ed25519 and SHA-256. Each fixture has one post author device and one
  stable discussion grant. An original post can carry a separate permission
  for its exact revision. A deletion carries the signed target header and
  author proof without the original body.
- [Storage](tests/relay/store.rs) binds a disposable SQLite WAL file to one
  account, device and topic. A single row holds each live object with local
  retention flags. Cache eviction preserves the verified grant, revision
  floor, authored rows, private saves, relay choices and terminal evidence.
  Default limits are 256 records, 128 saved objects and one additional
  withdrawal slot. A known comment's proof replaces its slot. These logical
  limits do not reserve filesystem or WAL bytes.
- [Exchange](tests/relay/exchange.rs) runs on explicit pulls only. Opening a
  profile starts no exchange. One pull hashes the sorted authorized offers,
  checks up to four IDs per page and requests only missing objects. The
  sender rechecks its catalog on each request. A changed generation or
  interrupted turn requires reconciliation against committed rows. Up to
  32 source and scope pairs share a disposable coverage cache. Observations
  expire after 60 simulated seconds. A matching summary refreshes the
  observation without a database write. No background tasks survive a pull.

The one-of-100 test uses length-prefixed TCP on loopback and checks both
the serialized transcript and 99 direct requests. The partitioned and
inline catalogs and selected dynamic contacts also have loopback tests.
The remaining tests pass encoded
frames in memory and interleave changes at explicit boundaries. The three-item
test covers 160 combinations of initial set, interruption and final set.
The 100 full-size comment fixture must finish within two 256 KiB turns with
32 KiB frames and exactly 100 bodies. With the fixture encoding, the two
turns carry 56 and 44 bodies in 245,598 and 193,740 bytes respectively.
The one-of-100 fixture carries one 12-byte comment in 455 bytes. Each of
100 unchanged pulls sends one 94-byte summary and changes zero rows on
both connections. Traffic counts encoded payload bytes in both directions
after the pull trigger, excluding length prefixes, discovery, authentication
and transport overhead. SQLite change counts measure row mutations.

The harness trusts the endpoint identities, uses process-local generations
and serializes each operation. It omits production encryption, device
certificates, media, physical networks, concurrent scheduling, real disk
exhaustion and compatibility negotiation. The catalog fits in memory under
the fixture limits. Repeated scans and signature checks still need production
profiling. No test estimates a network-wide replica count.

### Selective relay at scale

Run the [two opt-in workloads](tests/relay/scale.rs) sequentially from this
directory. Allow several minutes and a few hundred MiB of scratch storage
in addition to the build. The default suite runs small failure and
loopback cases only.

```sh
cargo test --release --locked --test relay relay_scale_ -- --ignored --nocapture --test-threads=1
```

The matrix raises the fixture quotas to the requested number of comments
plus four live or proof slots and one extra saved slot. Each case uses
one discussion. The carrier verifies and saves explicitly selected signed
comments in batches of 128. SQLite triggers update row and pin counts in
the same transaction. The new reader already has the post and grant.
Measure the database after a truncating checkpoint. Sample the WAL after
each seed batch and each received body or proof page. Reopen times may
include warm filesystem caches.

The [partitioned exchange](tests/relay/partitioned.rs) splits each live
and proof directory by the first byte of the object ID. Each endpoint
retains two arrays of 256 digests, 16 KiB of hash payload per index or
reader checkpoint. A changed group sends its hash array. Fetch IDs for
changed nonempty buckets and recheck authorization for each requested
object. More than 960 combined offers in one bucket fails the visit
before publication. Further subdivision remains open.

One visit simulates successive 256 KiB turns in one process. Each new turn
rebinds the ticket. A broken visit can repeat ID comparisons. The next visit
reuses committed rows. Cache eviction or reopening the reader invalidates its
in-memory comparison. A change through the individual selection or deletion
path refreshes the affected bucket. An untracked database mutation falls
back to rebuilding the source index on the next pull. The counters for
indexing and listing count returned offers, excluding internal SQLite work.

The fanout case gives two readers the same one-comment offers from 1,000
distinct disposable supplier profiles. One uses the original flat exchange
with its bounded source observations. The other uses a single reusable
partition checkpoint. Count the reader-facing exchanges after both readers
have obtained the grant. The warm loop exercises 100 explicit pulls. No
production timers, queues or quotas change. See the [measurement limits
and sizing reference](../../docs/performance-requirements.md#selective-relay-sizing).

### Restart and adaptive partitions

Run the [third-stage fixtures](tests/relay/adaptive_tests.rs) from this
directory with the same scratch space as the scale experiment.

```sh
cargo test --release --locked --test relay relay_adaptive_ -- --ignored --nocapture --test-threads=1
```

The large fixture uses the same 100,000 signed comments of 256 bytes and
the same SQLite files for both algorithms. It closes and reopens both
connections before checking unchanged content, a selection made before
shutdown and a terminal deletion. The second fixture selects 1,000 genuine
comments sharing one routing byte. It compares 960 and 961 offers, growth,
deletion, contraction and reopening. A smaller default regression uses
synthetic local keys to stress deeply nested ranges without requesting
synthetic bodies.

The [adaptive exchange](tests/relay/adaptive.rs) adds two disposable slots
in the profile. One holds the device's eligible comment and proof hashes.
One remembers the last completed comparison with a specific supplier,
reader, topic and grant. Each stores 512 hashes plus framing and a checksum.
The reader replaces its slot only after processing the entire inventory.
Switching to another supplier can require another comparison. The checksum
detects accidental damage. The fixture trusts the local database and its
single writer. Each visit checks current permissions and session generations
before using saved progress.

[SQLite triggers](tests/relay/adaptive.sql) track at most 256 changed
prefixes. A private cache fill or save leaves the public index unchanged.
Losing a local comment invalidates reader coverage. A withdrawal invalidates
both slots. Index publication and clearing the corresponding work commit
together. If receipt storage fails, already committed bodies can satisfy a
retry. Opening a profile starts no work. Explicit visits still read the
fixed-size summaries, even when no object lookup is necessary.

An overflow sentinel at 961 offers splits the ID range on the next four
bits. Recompute both proof and live listings from the disjoint child ranges.
When the combined count fits, a single leaf represents the range again.
Only top-level hashes survive a visit. Changes inside a split prefix can
repeat all of its ID comparisons. Within one traversal the sender reuses
up to 64 branch descriptors, with 16 child hashes each. The count of
indexed or listed offers includes repeated reads and overflow sentinels.
See the [comparison and limitations](../../docs/performance-requirements.md#adaptive-relay-inventories).

### Multiple suppliers and small catalogs

Run the [fourth-stage workloads](tests/relay/multisource_tests.rs) in this
directory. The ordinary relay test also covers the permission, corruption,
pressure, mode change, rotation and overflow cases at smaller sizes.

```sh
cargo test --release --locked --test relay relay_multi_ -- --ignored --nocapture --test-threads=1
```

The [exchange](tests/relay/multisource.rs) negotiates a fresh comment
inventory on each explicit visit. The sender counts eligible live rows
and offered proofs in the same transaction as visibility changes. A topic
withdrawal overrides that count. These thresholds are experimental.

| Eligible offers | First contact | Unchanged content |
| --- | --- | --- |
| 0–4 | Include offers in the first frame. | Recheck the inline list. |
| 5–248 | Send a digest and length. Request the list on a miss. | Recheck a matching in-memory list against retained rows. |
| 249 and up | Send separate roots for proofs and live rows. | A complete local match needs only the new header. |

Four offers fit the original request page. At 33 bytes per offer, 248
entries fit the bytes of one 256-hash vector with the same list framing.
The reader keeps up to 32 short lists per session. Changing reader
admission or grant drops them on the next visit. On a cache hit the
reader can still fetch missing bodies. Neither short path writes a
durable reader comparison.

With no usable partition details, up to 960 offers fit one reply. Rebuild
both roots from that reply before requesting any bodies. For a larger
live-only bootstrap, verify the live hash vector and pack consecutive
complete prefixes into bounded pages. Leave the prefix containing the
overflow row for the next request. If that prefix alone overflows, walk
its subtree. Mixed large inventories and incremental comparisons use the
third-stage proof-first traversal.

The [SQLite experiment](tests/relay/multisource.sql) stores up to 32
completed sets for one reader, topic, grant and format. Four can carry
full prefix vectors. Local evidence for the same set or prefix can be
reused across suppliers. A full cache admits a replacement only when a
visit delivered a body or proof. Losing a local row invalidates coverage.
A failed visit cannot certify an incomplete set. The fixtures assume
exclusive access and a trusted local database.

The current supplier must still pass the ticket and release checks.
Short lists can refresh direct observations of locally live comments.
A large catalog can answer an explicit availability query for one known
comment. The request reveals that ID to the supplier and costs extra
bytes. Matching a stored root alone never increments an availability
count. See [measurements and limits](../../docs/performance-requirements.md#multiple-relay-sources).

### Propagation across changing contacts

The [fifth-stage harness](tests/relay/spread.rs) measures first receipt
of one signed post and one signed comment. The existing post exchange
delivers the discussion grant. The fourth-stage exchange handles comments.
Every participant has a separate file-backed SQLite profile. Only the
initial carrier has both objects when the trace begins. Neither author
appears in the trace. Both objects need an explicit local selection to
travel beyond a reader. Receiving the post alone does not select a comment.

Run the [large experiments](tests/relay/spread_trials.rs) from this directory.

```sh
cargo test --release --locked --test relay relay_spread_ -- --ignored --nocapture --test-threads=1
```

- **Contact sweep.** Eight deterministic traces each have 80 new readers,
  one initial carrier and 60 rounds. A reader starts online with probability
  154/256. Each round after the first, a quarter of readers on average
  redraw availability. Shuffle the available devices and pair them without
  replacement. Leave an unmatched device idle. In departure cases, drop
  contacts involving the initial carrier after round 10 without reshuffling.
- **Consent.** Rank readers separately for each object before each trace.
  A percentage specifies how many would select that object on receipt.
  Larger percentages include the smaller sets of volunteers. The joint
  choice control keeps the post volunteers fixed and gives those same
  readers an explicit selection for the comment too.
- **Exchange.** A pair pulls in both directions before either party makes
  a new selection. Each direction checks the post, then checks comments
  when both devices have the matching grant and the reader is open. A
  transfer can commit the post and comment during one meeting. Every
  contact ends with a disconnect. No device can forward a new object
  until a later round. The schedule never consults a list of holders.
- **Interruptions.** Flag about one eighth of pairs for a cutoff after
  one, three or five delivered frames. Count an interruption only if an
  additional frame is attempted. A cut ends both directions. Replay one
  full trace through a fresh loopback TCP connection per pair and compare
  arrival rounds, hop counts, delivered bytes and interruptions with the
  same trace using encoded frames in memory.
- **Partitions.** A separate trace suppresses all random contacts between
  two groups of 40. One traveler receives both objects in round 1 and can
  meet a device in the other group once in round 30. Compare absence of
  that meeting, keeping both objects private, serving the post alone and
  serving both. Everyone else selects both objects on receipt.

Count receipt only after reading the committed body from the destination.
Compare each first arrival with independently computed paths in contact
order. Uninterrupted deliveries must match exactly. Interrupted deliveries
cannot arrive sooner. Verify final rows and count duplicate body transfers.
The [small regressions](tests/relay/spread_tests.rs) exercise a comment
arriving through a different path from its grant, recovery after a cut,
stopping relay and signed deletion across a partition. Only the deletion
test brings the writer back once to issue a proof.

Read the [measurements and limits](../../docs/performance-requirements.md#relay-propagation-under-churn)
before interpreting these synthetic timelines. A round has no assumed
wall-clock duration. The harness does not start a production node or
perform discovery, authentication or concurrent socket scheduling.

### Replica survival and loss

The [sixth-stage experiment](tests/relay/survival.rs) distinguishes past
receipt, current eligibility to serve a body, retention on any participant
and successful retrieval by a new reader. Run the two release workloads
from this directory.

```sh
cargo test --release --locked --test relay relay_survival_ -- --ignored --nocapture --test-threads=1
```

**Lifetime.** Replay eight deterministic contact traces with 24 participants.
The two authors stay offline. For each object, half the participants would
select it on first receipt. After 24 initial rounds, remove the first carrier.
Give its scheduled contacts to a new reader that never serves content.
Replace that reader with an empty profile every 12 rounds for 20 periods.
Use uninterrupted contacts so that effects of storage changes can be
measured separately from the previous frame cutoff experiment.

Each period starts with the selected events. Compare no changes, cache
clearing alone, stopping relay, uninstalling devices, both events together
and both events with new volunteers. All except the unchanged control
clear unpinned caches each period. The stop probability is 1/8 per offered
object per period. Stopping preserves a private pin. The uninstall
probability is 1/8 per device per period. An uninstall removes the
disposable profile and starts a fresh identity with no grant, choices
or history. Replacements only read unless the new-volunteer case applies.
In that case, each replacement independently chooses each item with
probability 1/2 upon receipt.

The observer checks the 24 participant profiles after each event and again
after contacts. A source may be temporarily offline. The post and comment
can have different sources. Loss of either last public source prevents
fresh readers from obtaining the complete discussion unless someone
makes a new selection from an existing copy. Nobody does this in the
sweep. An unobserved loss at period 20 has no inferred lifetime beyond
the experiment. The [focused cases](tests/relay/survival_tests.rs) exercise
an explicit return from private retention, restart, cache removal,
complete loss and deletion proofs. A previous participant retaining its
grant can still receive comments when a fresh reader cannot obtain the post.
The simulated first-receipt choices are test inputs. The fixture does
not add persistent consent history or automatic renewal to the product.

**Bounded storage.** The [selection workload](tests/relay/scarcity.rs)
compares four orders for a simulated user choosing four comments.
Each of 16 devices meets six of 12 original suppliers. Eight comments
start on all 12, 24 on four and 32 on one. Each device considers the
same subset across policies, sampled at 75% of its received comments.
Its post uses one of five pins. There is room to read all 64 equal-size
comments before selection. After explicit confirmation each device
clears its remaining cache. The original suppliers stop serving. Two
fresh readers check the distinct signed bodies recoverable from all
16 devices and from the first eight alone.

Compare receipt order, device-specific shuffling, fewest recently
observed suppliers first, and two slots by each of the latter methods.
The last two use only local, direct observations. Zero means unknown.
Suggestions cannot consume a pin or change a private save. The evaluator's
original supplier counts never enter the selection function. See the
[survival measurements](../../docs/performance-requirements.md#relay-survival-and-storage-pressure)
for the limits of each comparison.

## Writer recovery

[Writer lifecycle](../../docs/requirements/forum-discussion-requirements.md#p1-writer-lifecycle-and-rollback)
defines the proposed behavior. The recovery tests exercise one discussion,
one account and two fixed test keys in disposable SQLite WAL databases.
The signature identifies the exact signed bytes. Tests replay small histories
in insertion order and retry missing predecessors by full reconciliation.
The pending table retains local request IDs. Capacity counts records with one
slot reserved for cancellation. This does not simulate filesystem exhaustion.

The two-device fixture models the result of account recovery. Run
`make test-focused TEST_PACKAGE=mesh-talk TEST_FILTER=offline_restore_publishes_verified_auth_and_new_device_together`
separately for the actual desktop archive boundary. No production credentials,
encrypted profile, network transport or archive format are used in recovery.

The unsigned vector experiment checks detectable sequence conflicts, delayed
replay and the counterexample for a reused identity. The reopen test tries one
coordinate per SQLite open with a 64-coordinate experiment cap. The million
update comparison counts array payload bytes only. It excludes allocation,
signatures, database pages and WAL. Keep vector pruning experimental.

## Alternatives to keeping the graph

[Pruning](tests/pruning.rs) compares closed pairs of replicas over five-event
histories with an independent head calculation. The alternative tracks a
positive assertion, unresolved cancellations and exact resolutions. A separate
signed fixture checks the target and scope of a resolution. Validating it
cannot reveal a later cancellation withheld by a carrier.

The [admission window model](tests/window.rs) signs explicit resets and treats ordinary
actions as already authenticated. It checks merge order, conflicting resets,
overflow and stale replay. A higher epoch can override an unseen cancellation
from a previous epoch. The expiry examples show the cost of losing either
cancellation evidence or a permanent like. See the [retention decisions](../../docs/requirements/forum-discussion-requirements.md#what-can-be-discarded).

## Lossless history packing

Run the opt-in storage experiment from this directory with
`cargo test --release --locked --test packing million_signed -- --ignored --nocapture`.
Allow a few GiB of free scratch space for the temporary database, journal,
vacuum and build. The fixture creates one million alternating signed reactions
on one serial branch in batches of 1,000. Both tables have an integer primary
key and a unique signature index. The initial write signs locally. Conversion
compares and verifies every restored operation before dropping the raw table
in the same transaction. The old table is assumed to contain admitted data.
This offline experiment holds the writer for the entire conversion.

A sole parent equal to the preceding row's signature can be represented by
a flag. Preserve explicit parents for roots, nonadjacent edges and merges.
Positions are immutable and local. Obtain the original signed bytes before
export. Never remove a predecessor needed for decoding. This encoding saves
space on chains but still grows with history. A separate local projection
retains every admitted ID and only live bodies. It handles late branches
locally but cannot supply a fresh peer with complete ancestry.

Compare checkpointed files before packing and after VACUUM. The difference
includes index repacking. Journal sizes are samples at ingest commits and
phase boundaries, not peak disk usage. Reopen measures a connection and one
verified indexed read with a potentially warm OS cache. This excludes network,
production encryption, full startup and durable outbox costs.

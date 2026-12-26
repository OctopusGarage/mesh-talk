# Forum recovery prototype

Run `node --test tools/forum-prototype/prototype.test.mjs` from the repository
root with Rust and system SQLite development files installed. For raw model
measurements run `cargo test --locked -- --nocapture` in this directory.
The standalone workspace has no production consumers.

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
encrypted profile, network transport or archive format are used here.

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

# ADR 0003: Keep one modular core with host-owned authority

## Status

Accepted

## Context

The core contains several responsibility areas including identity, transport,
event history, delivery, account synchronization, files, calls, recovery and
post-office work. Desktop and browser clients need different adapters, while
protocol authority, persistence and background work must remain consistent.

## Decision

Keep one `mesh-talk-core` crate and one NodeRuntime, organized by explicit
subdomain owners and bounded interfaces. Tauri remains the desktop host and IPC
adapter. PWA remains a constrained browser client. Neither client derives
membership, custody, delivery authority or protocol truth locally.

The SDK supplies reusable transport, identity, replication, storage, mailbox,
blob and bounded-runtime mechanisms. Mesh-Talk retains account authorization,
conversation policy, delivery, custody, consent, publication and recipient
evidence. Protocol changes continue to use bounded sequential sessions. TCP
multiplexing is a separate future design and is not implied by this decision.

## Consequences

Subdomains can evolve behind owner contracts without creating multiple process or
crate lifecycles prematurely. Client adapters remain replaceable while the core
keeps commit authority. A future split requires evidence of an independent
release cycle, persistence authority, or security boundary.

# ADR 0005: Use bounded sequential sessions and eventual convergence

## Status

Accepted

## Context

Mesh-Talk synchronizes signed, content-addressed events over bounded paths. A
single account can have several devices, and relay or peer availability can
change during recovery. The current transport reuses sessions sequentially with
bounded capacity. It does not provide one multiplexed stream for every feature
or a globally linearizable replica.

## Decision

Bounded exclusive sequential session reuse remains the current transport
contract. TCP multiplexing is a separate design and must define fairness,
cancellation, capacity, wire compatibility and failure isolation before adoption.

The product consistency target is authenticated eventual convergence. Accepted
facts must converge when retained data and an authorized path become available.
Membership, permissions, delivery evidence and publication remain owner-local
checks. Mesh-Talk does not promise quorum writes, globally linearizable history,
or complete history on every device.

## Consequences

Recovery and UI copy must distinguish unknown or incomplete history from an empty
result. New features may require stronger consistency only through a separate
decision with explicit availability and failure semantics.

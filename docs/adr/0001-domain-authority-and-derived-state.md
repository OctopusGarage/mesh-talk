# ADR 0001: Separate protocol authority from derived state

## Status

Accepted

## Context

Mesh-Talk has protocol events, projections, frontend stores, route observations,
custody records, and delivery evidence. Treating these as interchangeable would
allow reachability, cache state, or a relay acknowledgment to be mistaken for
membership, recipient delivery, or read state.

The terms used here are defined in the [domain glossary](../../GLOSSARY.md).

## Decision

Protocol facts remain authoritative in the validated core event and persistence
owners. Projections, caches, frontend state, discovery, presence, route
observations, custody, and read observations remain derived or separately scoped
facts. Authorization comes from certificates, membership state, grants, and
feature policy.

## Consequences

Rebuilding a projection must not change protocol authority. Every boundary must
name the fact it observes and the owner that can authorize a change. New APIs
must preserve the distinctions between acceptance, delivery, recipient
confirmation, custody, file availability, and read state.

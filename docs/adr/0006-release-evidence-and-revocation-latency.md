# ADR 0006: Gate release claims on physical evidence and bounded revocation

## Status

Accepted

## Context

Relay tests and disposable multi-machine scenarios prove important protocol
paths, but they do not prove native WebView media, three-independent-site
topologies, or physical camera and microphone quality. Federation revocation
updates also have a restart-bound operational latency in the current design.

## Decision

Capabilities requiring native media or independent-site behavior cannot be
described as verified or production-complete until their owning platform and
topology gates observe the real path. Existing evidence remains valid only for
the scenarios it names.

Federation revocation is bounded by the current snapshot and relay restart
behavior. It is not an immediate incident-response mechanism. New grants and
connections check the newest available revocation state, while short-lived TURN
credentials converge through expiry. Hot revocation requires a separate design
and acceptance contract.

## Consequences

Release notes, acceptance matrices and network evidence must state the physical
scope and status vocabulary precisely. Operators must treat credential expiry,
relay restart and emergency isolation as separate controls.

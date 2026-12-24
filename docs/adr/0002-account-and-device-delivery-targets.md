# ADR 0002: Keep account intent and device delivery separate

## Status

Accepted

## Context

Users usually address another account, while delivery and cryptographic sessions
operate on persistent devices. Linked devices, recovery-created devices, and
legacy device identities make a single account-level delivery status ambiguous.

The identity terms used here are defined in the [domain glossary](../../GLOSSARY.md).

## Decision

Account is the business recipient intent. Device is the concrete delivery target.
The core expands account intent into eligible devices and retains per-device
transfer, retry, availability, and confirmation evidence. One device receiving a
copy does not confirm delivery to the account's other devices.

## Consequences

APIs and storage must qualify account-level and device-level identifiers. Linked
device history copies cannot substitute for recipient confirmation. Restoring an
archive preserves account identity while creating a new device identity.

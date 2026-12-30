# ADR 0004: Treat TURN as an explicit site-managed call path

## Status

Accepted

## Context

Mesh-Talk supports direct WebRTC calls and an optional TURN media path. The
network baseline previously described TURN and mailbox-backed call signaling as
unimplemented extensions even though the deployment contract and decision log
already define issuer approval, credential expiry and coturn media transport.

## Decision

TURN media relay and mailbox-backed call signaling are baseline capabilities only
when explicitly enabled by a site-managed office, pinned issuer and fresh call
approval. They do not make federation a universal transport, do not authorize a
call by themselves, and do not change the no-vendor-operated-server model.

Native WebView media, three-independent-site topology and physical media quality
remain verification requirements. They must not be reported as completed release
evidence until the owning platform and topology gates observe them.

## Consequences

Deployment documentation must identify the office and coturn operator, issuer
trust, credential lifetime, revocation behavior and evidence scope. Direct mode
remains the default. Hot federation revocation, unrestricted cross-site routing
and stronger replication guarantees remain separate design questions.

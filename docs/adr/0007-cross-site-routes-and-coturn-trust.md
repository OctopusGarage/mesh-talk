# ADR 0007: Make cross-site routes explicit and keep coturn site-managed

## Status

Accepted

## Context

Cross-site communication depends on configured routed candidates, trusted relay
graphs and reachable endpoints. Calls can use a site-managed coturn service after
an office issues an explicit, short-lived grant. These roles have different
authority and metadata exposure.

## Decision

Supported cross-site deployment requires an explicit routed path or approved
federation graph. Mesh-Talk does not promise arbitrary Internet reachability,
automatic relay enrollment, or route-independent failover. A spare relay without
an onward edge is not evidence of cross-site recovery.

coturn is site-managed or self-hosted. Mesh-Talk does not operate a default TURN
service or treat a third-party TURN provider as a conversation authority. The
office issuer signs short-lived, device-bound TURN credentials after call
approval. The coturn operator owns the host, certificates, logs, exposure and
capacity controls.

TURN trust is separate from Mesh-Talk protocol trust. The office grant permits a
specific media relay setup, while ICE/DTLS/media verification remains independent.
coturn may observe connection and routing metadata, but it cannot decrypt
end-to-end media. Replacing an operator, certificate or coturn deployment
requires new configuration and verification.

## Consequences

Deployment status must distinguish configured routes, reachable routes and
verified failover. Emergency isolation can stop the relay, revoke site access or
block the network path. Immediate federation revocation remains a separate
future design.

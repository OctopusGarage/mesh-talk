# Architecture decision records

This directory contains a small set of durable decisions that are difficult to
reverse and need context beyond the current implementation.

- [0001 — Separate protocol authority from derived state](0001-domain-authority-and-derived-state.md)
- [0002 — Keep account intent and device delivery separate](0002-account-and-device-delivery-targets.md)
- [0003 — Keep one modular core with host-owned authority](0003-modular-core-and-host-authority.md)
- [0004 — Treat TURN as an explicit site-managed call path](0004-opt_in_site_managed_turn.md)
- [0005 — Use bounded sequential sessions and eventual convergence](0005-eventual-convergence-and-session-contract.md)
- [0006 — Gate release claims on physical evidence and bounded revocation](0006-release-evidence-and-revocation-latency.md)
- [0007 — Make cross-site routes explicit and keep coturn site-managed](0007-cross_site_routes_and_coturn_trust.md)

The [project decision log](../decisions.md) remains the chronological record of
implementation and verification decisions. It is not replaced by this index.
Current behavioral contracts remain in the owning architecture, network,
performance, feature, and module guides.

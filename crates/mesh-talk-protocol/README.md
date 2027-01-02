# Mesh Talk protocol profile

Application-owned, unpublished compatibility formats for Mesh Talk. This crate
preserves existing event discriminants, signed bytes, account identifiers,
discovery announcements and relay mailbox/spool encodings. These formats are not
part of Mesh Foundation's generic replication or transport interfaces.

- `legacy_event`, `legacy_wire`, `legacy_round`: signed chat event vocabulary and
  existing bounded synchronization protocol. Use `Event::verify_signed_event`
  after bounding input to check canonical parents, content and signature.
  Enforce recipient scope and authorization separately.
- `group_voice` preserves the desktop `group-voice-3` WebCrypto profile for
  native clients. The authenticated meeting supplies scope, publisher and
  listener identity. Each publication owns a fresh key and a strictly
  increasing frame counter. The transport owns duplicate rejection.
  Compare the native fixtures with
  [desktop distribution](../../frontend/src/store/groupVoice/distribution.ts).
- `device` and `account`: existing Mesh Talk device/account identifiers,
  certificate signing domains and account creation metadata. The local
  Foundation SDK implements fingerprinting and certificate input construction
  using the fixed Mesh Talk `IDENTITY` profile. Never fall back to a different
  profile. The host controls trust, enrollment and revocation.
- `discovery`: existing signed announcements, account certificates and relay role.
- `mailbox`: existing recipient-pair envelopes and compatible delta/spool protocol.

The application core owns membership authorization, metadata rules, key release,
retention, recovery scheduling and UI effects. This crate reuses Foundation byte
sessions, generic replication contracts, storage encryption and quota accounting.
It must not introduce a dependency from Foundation back into Mesh Talk.

Run `cargo test -p mesh-talk-protocol`. Compatibility-profile tests pin the old
account identifier, certificate signing domain, event tag and framing magic.

See [ownership and migration](../../docs/architecture/sdk-business-boundary.md).

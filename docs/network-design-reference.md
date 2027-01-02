# Mesh Talk: Network Topology and Communication Architecture

This document defines the network architecture and development principles for Mesh Talk's discovery, direct communication, post-office custody, federation, group recovery, file delivery, calls and linked devices. It combines the product intent, current implementation contracts, concrete topology examples and the limits of available evidence.

It is the starting point for evaluating whether a change preserves the agreed communication model. [Architecture](ARCHITECTURE.md) owns the broader protocol and cryptographic reference; the [topology guide](network/network-topologies.md) provides a compact switch and diagram overview. Operator commands belong in the linked deployment guides.

This document owns network-specific invariants, topology acceptance boundaries,
and network resource budgets. It does not replace the domain glossary, the
cross-feature performance guide, or feature-specific transfer and deployment
guides. Those documents remain authoritative for their own limits and behavior.
Cross-site operation requires an explicit routed path or approved federation
graph. A coturn service is site-managed and receives only short-lived,
device-bound credentials from an approved office issuer.

**Status vocabulary:** **Implemented** means a code path exists under stated conditions. **Configured** means endpoints, permissions or trust must be supplied. **Verified** means a named test observed the specified outcome. **Conditional** names an environmental dependency. **Future** is an explicit extension, not a current promise. A normative statement below describes an invariant to preserve; it does not establish that every topology has passed a physical test.

## Reading paths

- **Evaluate the overall design:** sections 1, 3, 4 and 6.
- **Implement or refactor a feature:** sections 2, 5, 8 and 10.
- **Deploy relays or investigate reachability:** sections 4, 6 and 7, then the operator guides.
- **Assess completeness and evidence:** section 9 and its acceptance boundaries.

## Contents

1. [Purpose, overview and glossary](#1-purpose-and-boundary)
2. [Module responsibilities and contracts](#2-responsibility-map)
3. [Design philosophy and invariants](#3-design-philosophy-and-invariants)
4. [Settings, deployments and Tailscale participation](#4-settings-and-deployment-configuration)
5. [Feature-by-feature communication flows](#5-concrete-data-flows)
6. [Scenario catalog and illustrated walkthroughs](#6-scenario-catalog)
7. [Security, privacy and failure semantics](#7-security-privacy-and-failure-semantics)
8. [Resource budgets, compatibility and performance](#8-resource-budgets-compatibility-and-performance)
9. [Decisions, requirement assessment and evidence](#9-settled-decisions-and-acceptance-evidence)
10. [Development guardrails and review checklist](#10-development-guardrails-and-review-checklist)

## 1. Purpose and boundary

### Product intent and background

Mesh Talk is a local-first conversation system with local identity, authenticated peer connections and end-to-end encrypted content. A local network must remain useful without a post office or vendor-operated account service. A directly routed connection, including Tailscale or EasyTier, extends which application endpoints can communicate. A peer-operated post office adds temporary encrypted custody and, when configured as a bridge, introduces consenting participants and reconciles opaque mail with trusted equal relays.

The desired user experience is that reachable, permitted participants can discover one another and communicate without choosing a global hub. The implementation must still preserve the distinctions between network reachability, device identity, visibility, conversation authority and delivery confirmation.

A client connected to a remote post office can **join that post office's Mesh Talk network**: it can discover eligible registered participants and communicate through the relay. This is application-level participation. It does not install IP routes to every remote machine, forward Ethernet multicast, grant group membership or export all of the client's LAN neighbors.

### Network handoff

Discovery observes interface identities and addresses on Linux, macOS and Windows system
notifications and retains a 30-second inventory and multicast join repair. Other
platforms and failed subscriptions check every two seconds. Windows callbacks
coalesce into one pending wake for the existing discovery task. An inventory change wakes
the existing gated producers. Queue replay and authenticated receipts remain owned by the delivery
runtime. Network-namespace handoff acceptance and its limits are maintained in
[routed discovery](network/routed-network-discovery.md#network-changes-and-recovery).
Physical Wi-Fi/hotspot latency remains a separate hardware acceptance boundary.

Production LAN discovery separates known-peer presence from unknown-host recovery.
Startup scans at 1, 3 and 7 seconds, manual rescans, interface changes and visibility
restoration retain prompt discovery. Thereafter, directly discovered IPv4 peers
receive announcements on the discovery UDP port every five seconds; bounded ready
batches retain fair continuation without subnet-scan packet pacing. Gateway and
post-office introductions are not direct keepalive targets. Unknown-host subnet
scans rotate on a 300-second fallback. If every startup packet is lost, first-contact
repair can therefore take up to that fallback; a manual rescan remains immediate.
The standalone low-level `run_scan` API has no roster owner and retains its legacy
cadence. Every production desktop and headless discovery spawn supplies its roster.
Visibility is checked before inventory work and again at each admitted send.

### Managed discovery ports

Desktop discovery defaults to UDP 47474. The desktop's local UDP discovery port
setting is installation-local and applies on the next runtime startup. The control
starts locked. Editing stages a local draft, and submitting a changed port requires
[fresh identity verification](features/privacy-controls.md#verify-sensitive-operations).
The desktop verifies the current session at commit and persists a port-only edit
without writing account preferences or rebinding the live socket. LAN participants need matching ports for multicast discovery. If the override
cannot bind, desktop startup uses the default and diagnostics report the actual
port. The desktop retains the bound socket across startup, without an extra
timer or discovery worker. Every managed post office uses dedicated UDP
47478 and shared LAN UDP 47474, regardless of platform or host. Installers reject
other service discovery ports before modifying installation state. Routed VPN
inventories supply host addresses. Desktops probe their effective discovery port
and the managed relay port within the existing candidate budget. Managed post
offices use main TCP 47479. Desktops choose and attempt to reuse their TCP port. Signed discovery advertises the applicable TCP port;
port numbers and VPN membership never establish identity or authority. Raw CLI
custom-port overrides remain available for isolated tests and explicit endpoints. See [routed setup](network/routed-network-discovery.md).
For an OS-assigned discovery port (`0`), participant preparation retains the
actual IPv4 socket port and uses it for the optional IPv6 socket, runtime endpoint
reporting and discovery producers. Test callers bind atomically through this
owner rather than reserving, releasing and rebinding a reusable UDP port.

### Architectural overview

```mermaid
flowchart TB
  UI[Desktop UI: people, conversations, settings and delivery state]
  HOST[Tauri host: owner-scoped commands and persisted settings]
  CORE[Node: identity, policy and feature orchestration]
  DISC[Discovery: signed presence and route provenance]
  DATA[Data: signed events, encryption, sync and receipts]
  SESS[Transport: authenticated Noise TCP and bounded sessions]
  DIR[Opt-in bridge directories]
  PO[Post offices: opaque custody and trusted federation]
  IP[Existing IP paths: physical LAN or routed VPN]
  RTC[Separate WebRTC call media]
  UI --> HOST --> CORE
  CORE --> DISC
  CORE --> DATA --> SESS
  CORE --> DIR
  DIR --> PO
  SESS --> PO
  DISC --> IP
  SESS --> IP
  UI --> RTC --> IP
```

The drawing shows ownership and dependencies, not a requirement that every message visit every box. Two directly reachable clients can exchange authorized events without a post office. A relay directory can provide a mailbox route when no direct client route exists. Calls have their own live signaling and media requirements.

### Glossary

The [canonical domain glossary](glossary.md) defines identity, conversations,
network availability, acceptance and delivery. Use its terms here rather than
maintaining a second set of definitions. [DDD conventions](architecture/domain-design.md)
explain overloaded code identifiers and translation rules.

The sections below own network-specific mechanisms and invariants: route
provenance, source lifetimes, bridge/federation configuration, recipient
confirmation, custody budgets and recovery limits. A protocol-specific use of
“channel,” “group” or “session” must be qualified when it differs from the
conversation or desktop-session meaning.

### Three operations often called “broadcast”

| Operation                    | Actual mechanism                                                                              | Scope                                                                |
| ---------------------------- | --------------------------------------------------------------------------------------------- | -------------------------------------------------------------------- |
| LAN announcement             | A device sends its own signed presence over multicast, with local unicast assistance.         | Permitted local discovery interfaces; no chat plaintext.             |
| Cross-site presence exchange | Bridge registration and authenticated directory/federation exchange.                          | Eligible opted-in participants across surviving trusted relay paths. |
| Group message distribution   | Encrypted event fanout, member reconciliation and optional recipient-specific opaque custody. | Accepted, authorized recipients; never UDP group-chat broadcast.     |

## 2. Responsibility map

The UI-free core owns protocol decisions. The desktop host owns account/session boundaries and persistence integration. The frontend presents those decisions. A feature must reuse its owner's interface rather than recreate the same policy in another layer.

Paths below are relative to the repository root. `core/` is shorthand for `crates/mesh-talk-core/src/` in tables only; links use actual paths.

### Module inventory and contracts

Desktop address inventory is owned by
[`routed_discovery.rs`](../src-tauri/src/routed_discovery.rs), with
[`Tailscale`](../src-tauri/src/tailscale_discovery.rs) and
[`EasyTier`](../src-tauri/src/easytier_discovery.rs) adapters. Both use the same
signed discovery and privacy gates. Concurrent bounded snapshots merge fairly
into one 256-candidate budget; VPN-specific commands and schemas stay outside
core. See the [routed setup guide](network/routed-network-discovery.md) for refresh,
CLI/RPC configuration and supported-version boundaries.

| Owner                              | Implementation                                                                                                                                                                                                                                                                                          | Contract                                                                                                                                                                                                                     |
| ---------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Runtime lifecycle                  | [`node/runtime.rs`](../crates/mesh-talk-core/src/node/runtime.rs), [`runtime_work.rs`](../crates/mesh-talk-core/src/node/runtime_work.rs)                                                                                                                                                               | Initialize identity, persisted policy and network options before producers start; retire admitted work and tasks safely. Original `RuntimeConfig` remains compatible; additive `RuntimeNetworkOptions` carries new controls. |
| Identity and account devices       | [`identity/`](../crates/mesh-talk-core/src/identity), [`node/account_devices.rs`](../crates/mesh-talk-core/src/node/account_devices.rs)                                                                                                                                                                 | Verify full device identity and account certificates; retain explicit sibling authority independently of online presence.                                                                                                    |
| Discovery protocol                 | [`discovery/service.rs`](../crates/mesh-talk-core/src/discovery/service.rs), [`discovery/query.rs`](../crates/mesh-talk-core/src/discovery/query.rs)                                                                                                                                                    | Announce self, validate signed candidates, perform bounded queries and preserve discovery provenance. Discovery cannot carry conversation authority.                                                                         |
| Discovery disclosure               | [`discovery/visibility.rs`](../crates/mesh-talk-core/src/discovery/visibility.rs), [`scope.rs`](../crates/mesh-talk-core/src/discovery/scope.rs)                                                                                                                                                        | Centralize public/physical-interface disclosure checks across announcements, responses, scans and routed producers.                                                                                                          |
| Roster and direct-route capability | [`discovery/roster.rs`](../crates/mesh-talk-core/src/discovery/roster.rs)                                                                                                                                                                                                                               | Deduplicate verified devices, retain bounded routes, expire observations and distinguish direct routes from gateway/mailbox hints.                                                                                           |
| Privacy and admission              | [`node/privacy_runtime.rs`](../crates/mesh-talk-core/src/node/privacy_runtime.rs), [`privacy_sync.rs`](../crates/mesh-talk-core/src/node/privacy_sync.rs), [`peer_directory.rs`](../crates/mesh-talk-core/src/node/peer_directory.rs)                                                                   | Apply current account/group permissions, pin identity/account bindings, filter sync projection and revoke obsolete I/O generations.                                                                                          |
| Relay direction policy             | [`node/relay_policy.rs`](../crates/mesh-talk-core/src/node/relay_policy.rs)                                                                                                                                                                                                                             | Define master/send/receive admission once; apply it to ordinary events, file controls, chunks, receipts and retries.                                                                                                         |
| Relay candidate ordering           | [`node/postbox.rs`](../crates/mesh-talk-core/src/node/postbox.rs)                                                                                                                                                                                                                                       | Apply the soft preference, local ordering and recipient-specific provenance consistently across eligible feature paths.                                                                                                      |
| Secure transport                   | [`transport/channel.rs`](../crates/mesh-talk-core/src/transport/channel.rs), [`transport/net.rs`](../crates/mesh-talk-core/src/transport/net.rs)                                                                                                                                                        | Noise authentication/encryption, bounded frames and socket primitives. IP reachability does not establish Mesh Talk identity.                                                                                                |
| Node TCP/session management        | [`node/session_pool.rs`](../crates/mesh-talk-core/src/node/session_pool.rs)                                                                                                                                                                                                                             | Enforce shared capacity and retain only explicitly reusable, fully completed sequential-sync sessions.                                                                                                                       |
| Signed log reconciliation          | [`eventlog/`](../crates/mesh-talk-core/src/eventlog), [`node/session.rs`](../crates/mesh-talk-core/src/node/session.rs), [`serving.rs`](../crates/mesh-talk-core/src/node/serving.rs)                                                                                                                   | Exchange missing events, validate causal/signature constraints and expose only authorized content.                                                                                                                           |
| Durable delivery                   | [`node/delivery_store.rs`](../crates/mesh-talk-core/src/node/delivery_store.rs), [`delivery_runtime.rs`](../crates/mesh-talk-core/src/node/delivery_runtime.rs), [`delivery_receipt.rs`](../crates/mesh-talk-core/src/node/delivery_receipt.rs)                                                         | Persist accepted immutable work, schedule direct/relay attempts, validate exact receipts and make retries idempotent.                                                                                                        |
| Group authority and recovery       | [`node/channel.rs`](../crates/mesh-talk-core/src/node/channel.rs), [`channels.rs`](../crates/mesh-talk-core/src/node/channels.rs), [`channel_custody.rs`](../crates/mesh-talk-core/src/node/channel_custody.rs)                                                                                         | Project signed membership, govern sharing, bound fanout/recovery and keep replica custody separate from per-recipient delivery.                                                                                              |
| Opaque relay wrapping              | [`node/opaque_relay.rs`](../crates/mesh-talk-core/src/node/opaque_relay.rs), [`postoffice/opaque.rs`](../crates/mesh-talk-core/src/postoffice/opaque.rs)                                                                                                                                                | Seal original signed events for the device pair, validate received wrappers and keep readable inner metadata away from relays.                                                                                               |
| Client directory participation     | [`node/bridge_client.rs`](../crates/mesh-talk-core/src/node/bridge_client.rs)                                                                                                                                                                                                                           | Register/query only when policy permits, refresh all eligible candidates with bounds and roll back canceled or obsolete introductions.                                                                                       |
| Relay directory                    | [`node/bridge_directory.rs`](../crates/mesh-talk-core/src/node/bridge_directory.rs)                                                                                                                                                                                                                     | Validate opt-in signed presence, bound snapshots and expire entries without extending source lifetime through federation.                                                                                                    |
| Relay storage and federation       | [`postoffice/mod.rs`](../crates/mesh-talk-core/src/postoffice/mod.rs), [`federation.rs`](../crates/mesh-talk-core/src/postoffice/federation.rs)                                                                                                                                                         | Store only accepted opaque events, enforce age/capacity rules and reconcile eligible inventories under explicit trust.                                                                                                       |
| Relay operator/runtime             | [`bin/mesh-talk-node/federation_config.rs`](../crates/mesh-talk-core/src/bin/mesh-talk-node/federation_config.rs), [`federation_runtime.rs`](../crates/mesh-talk-core/src/bin/mesh-talk-node/federation_runtime.rs)                                                                                     | Validate shared public enrollment, serialize configuration edits and bound seed probing/reconciliation.                                                                                                                      |
| Files and completion               | [`node/files.rs`](../crates/mesh-talk-core/src/node/files.rs), [`file_consent.rs`](../crates/mesh-talk-core/src/node/file_consent.rs), [`file_consent_store.rs`](../crates/mesh-talk-core/src/node/file_consent_store.rs), [`file_completion.rs`](../crates/mesh-talk-core/src/node/file_completion.rs) | Bind consent to the exact offer/revision, keep decisions durable, verify encrypted chunks and publish valid completion independently of file-card arrival.                                                                   |
| Calls                              | [`node/call.rs`](../crates/mesh-talk-core/src/node/call.rs), [`frontend/src/store/calls.ts`](../frontend/src/store/calls.ts)                                                                                                                                                                            | Send ephemeral device-addressed signals over direct Noise or a call-capable relay; manage separate WebRTC media and capture cleanup.                                                          |
| Pairing and sibling sync           | [`node/linking.rs`](../crates/mesh-talk-core/src/node/linking.rs), [`account_sync.rs`](../crates/mesh-talk-core/src/node/account_sync.rs), [`account_sync_policy.rs`](../crates/mesh-talk-core/src/node/account_sync_policy.rs)                                                                         | Enroll via an authorized code, apply device-local sync categories and reconcile certified siblings over an authenticated reachable source.                                                                                   |
| Desktop settings/bootstrap         | [`src-tauri/src/settings.rs`](../src-tauri/src/settings.rs), [`runtime_bootstrap.rs`](../src-tauri/src/runtime_bootstrap.rs)                                                                                                                                                                            | Persist owner/device choices, preserve legacy defaults, apply startup options before discovery and coordinate live changes with the core.                                                                                    |
| Desktop roster IPC                 | [`chat_commands/models.rs`](../src-tauri/src/chat_commands/models.rs)                                                                                                                                                                                                                                   | Project `PeerRecord` through one conversion; expose direct-route capability separately from LAN provenance.                                                                                                                  |
| UI roster and relay choices        | [`rosterProjection.ts`](../frontend/src/lib/rosterProjection.ts), [`postOfficeOptions.ts`](../frontend/src/lib/postOfficeOptions.ts), [`SettingsDialog.tsx`](../frontend/src/features/chat/SettingsDialog.tsx)                                                                                          | Exclude infrastructure from people/group pickers, group devices by account and present core-derived eligible relay choices without inferring routes from IP text.                                                            |

### Route contract and UI projection

`PeerRecord::has_direct_route()` accepts `Lan`, `RoutedQuery`, `Authenticated` and unscoped `Discovery` routes. `Gateway` and `PostOffice` routes alone do not qualify. A device with both direct and indirect alternatives remains eligible through its direct route. An address string alone is insufficient evidence.

The desktop publishes two different fields:

- `discovered_on_lan`: provenance of a local discovery route.
- `directly_reachable`: existence of a known direct application route, including routed/Tailscale candidates. This is not a promise that a future connection will succeed.

The preferred-relay picker requires the post-office role and direct-route capability. An older backend without the new field falls back conservatively to its LAN flag. A saved preference is not erased when its route disappears; it is shown as unavailable/indirect and becomes selectable when a direct route returns. A relay shown through another post office must not become a new ordinary direct choice.

Role classification and route classification are separate. A post office belongs in routing diagnostics and settings, but not in person lists, group invitees or member-profile actions intended for human participants. Account grouping must not erase distinct device keys, per-device routes or receipt targets.

### User-facing identity, membership and network details

The [group reception contract](features/group-conversation-reception.md) separates author
time, causal conversation order and local arrival observation. Recovery status
must describe only local work and checked reachable peers; it cannot certify
global history completeness. Catch-up and own-device replication must not replay
live-message notifications. Group custody, recipient delivery, reading and file
byte availability remain distinct evidence. Legacy archive rows without signed
ancestry use an explicit compatible fallback rather than invented causal proof.

The [member profile](../frontend/src/features/chat/MemberProfileDialog.tsx) uses [shared profile projection](../frontend/src/features/chat/memberProfileDetails.ts) to show the account ID, known device IDs and observed network endpoints. A device that is no longer in the live roster can still appear as a historical/profile target with an unavailable endpoint. Displayed endpoints are observations, not proof of physical location, a unique machine or a directly usable remote listener.

Sidebar contacts, group invite candidates and counts must use the shared person/role projection. Raw connection diagnostics may include post offices because their role and endpoint matter for routing. Group membership is owned by signed channel state, not rebuilt from whoever is currently discoverable. A member can be offline without leaving the group; a discovered relay cannot become a member through a UI picker.

When one machine runs both the app and a relay, their names, keys, TCP listeners and selected interface addresses can differ. A directory-introduced user's route may point at the mailbox relay; it must not be interpreted as that user's physical machine IP. New UI must consume route provenance and account/device identity explicitly, retaining this distinction for profiles and connection explanations.

### Delivery clocks

A signed confirmation records the recipient device clock at acceptance preparation.
Only successful durable reception releases the receipt. Record local receipt
verification alongside the first completed delivery in the encrypted outbox.
Retain both clocks through compaction and retire them with the delivery.
Legacy completion records stay readable. Older builds cannot read the new
outbox variant. Replayed controls cannot advance the first confirmation.
The message time disclosure uses existing account-authorized status batches
of at most 256 identifiers and local reception metadata. Missing facts stay
absent. Opening details creates no network requests or timer. While a
delivered DM is open, a delivery invalidation or a legacy unscoped reset
refreshes that single message even if the summary has not changed. Coalesce
overlapping reads into one trailing read and recheck the current owner,
runtime and account conversation before rendering additional confirmations.

For newly received private messages the signed confirmation and local reception
share one acceptance timestamp, including journal recovery. Older senders of
receipts may have confirmed later. Treat cross-clock durations as estimates.
Hide durations for inverted clocks. Highlight local arrivals over five minutes
late or on a later local date. Office storage observations follow the existing
session and permission lifetime, independently of recipient confirmation.

Keep up to eight distinct verified destination confirmations in local processing
order. An exact repeated envelope contributes once. Device numbers indicate
order only. Neither reading nor attachment completion follows from a receipt.
Group details show member and office custody separately. For file exports the
local download receipt transaction records save time, scoped to owner, account,
device and file. Evict that time with the path and leave legacy paths undated.
Phone office messages keep optional timing fields in the existing sealed
32-message session window. Desktop-projected rows without local evidence
show only their known timestamps. No new receipt fields go on the wire.

### Person presence contract

**Online** is this client's presentation of eligible public availability, with
source-specific loss tolerance. Pure physical LAN and unscoped discovery expire
after 15 seconds. Verified routed observations, current-origin directory
introductions, and public authenticated contact without physical LAN discovery for the same
endpoint address retain Online until 120 seconds from their original public observation.
When their fresh evidence expires, show **Online · slow connection**. The
presentation tolerance does not manufacture fresh device evidence or prove
transport, delivery or read state. Group known-online counts use this same
presentation consistently. The running local account contributes a fifteen-second
current-device lease; it must not serialize a zero presentation expiry or inherit
an older routed quality hint. This self observation ages normally if IPC stops. **Offline** means the bounded observation has expired
here, not a global sign-out claim.

Intrinsic announcement verification may reuse only a complete, successfully
verified public proof under exact field equality, including both announcement
and account-certificate signatures. The process-local owner retains at most 128
proofs and 256 KiB of charged copies, never message bodies or negative results.
Uncacheable input, contention and poisoned state use the original verifier; no
crypto runs while holding the cache guard. Current presence expiry, account
binding, visibility, revocation, fresh discovery challenges and Noise identity
checks remain independent and mandatory. This memo has no wire or disk format.

Presence IPC separates fresh people from the group projection. Incremental callers
send an opaque group revision: unchanged inputs omit groups, an explicit empty
group map withdraws them, and the returned token acknowledges only the inputs
captured before projection. The revision covers durable source/destructive state,
profiles, privacy/proof and sync policy, account documents, device bindings and
signed roster identity, without reading document bodies. It is a scheduling hint,
not authority or integrity evidence. Foreground recovery and the sparse repair
request a full projection; callers without a revision retain the legacy full map.
The client validates the entire response before accepting the group token, orders
people and groups independently, and recomputes group online counts from current
person evidence. A failed, malformed, late or retired-owner reply cannot poison
or roll back the acknowledged projection.

Peer-list queries await the existing owned asynchronous certified snapshot without
retaining the desktop runtime slot. Persistence failure is an unavailable query,
not a successful empty roster. Publication rechecks the exact installed runtime;
retirement or replacement rejects the captured result. This does not change
discovery proof persistence, current account binding or presence expiry.

The desktop forwards coalesced roster changes as installation-scoped hints.
Roster-only renewals bypass the durable reception page and its ACK. A retired
runtime or locked app cannot publish them to the active renderer. Startup and
foreground repair read current state independently of these hints, and local
presence still expires from its last observed deadline if a hint is lost. While
the desktop document is hidden, these roster hints do not start presence or
roster queries. Foreground activation reconciles current state. Durable message
wakes continue to be processed while hidden.

An ordinary roster invalidation shares one lazy, event-owned peer/people
observation between the chat and presence consumers. The chat consumer uses the
identity admitted with that peer snapshot. If the observation fails, a separate
identity check distinguishes runtime loss or replacement from roster failure.
The observation is scoped to its event and runtime generation. Group revision
and projection run separately;
holding or failing them must not prevent peer publication. Equal applied group
revisions return an explicit unchanged result without another peer snapshot or
group projection. Changed inputs and forced repair use a coherent full response.
Presence ages shared evidence from its original request start, retaining the
currently applied groups without advancing their token on an unchanged result.
Native metadata work releases session/runtime-slot guards and retains the
participant's actual-work permit through cancellation and retirement. Both paths
recheck the exact installed runtime before returning; errors remain unavailable
observations, never authoritative empty results.

Initial discovery displays Online immediately. After a loss, fresh observations
must remain successful for five seconds and include a renewed origin before
clearing recovery confirmation. Authoritative withdrawal or revoked account
binding ends the presentation immediately. Private traffic, cached addresses,
failed probes, failed IPC and re-querying the same directory origin cannot renew
it. Recent local history can enrich Offline without inventing observation times.

The member profile shows fresh devices once each and their actual sources:
local network discovery, cross-network discovery, post-office discovery, or
public authenticated contact with unspecified network scope. Ordinary signed UDP
observations outside the established interface scope show signed discovery with
unspecified scope; they are not labeled local merely because of an address prefix.
Sources can overlap on one device. The profile's **Discovery source** summary
retains local **UDP multicast** and selects the closest identified visible post
office to each device's original presence registration. Directory v5 reports a
bounded origin distance: zero means the responding office directly registered
the device; each trusted federation v3 forwarding hop adds one, up to sixteen.
A hidden origin therefore falls back to the identified visible introducer with
the smallest known distance, with stable device-identity tie breaking. Multiple
devices can contribute different source offices. Unknown legacy distance, missing
identity or ambiguous endpoint mapping yields an unknown office origin rather
than a guessed source. The raw evidence remains available for device diagnostics.
The host resolves names only when an exact introducing endpoint uniquely matches
verified infrastructure; IP prefixes, ports and response ordering are not origin
proof. Distances are trusted relay routing hints, not signatures by the originating
office, geographic claims or conversation authority. They cannot renew presence.
Legacy federation/directory records retain their existing encodings and never
acquire fabricated origin distances. A newer registration supersedes older
metadata; equal-expiry forwarded observations may improve the retained distance.
Each source disappears at its own evidence deadline, including during failed IPC;
Online tolerance never extends a source label. Neither this summary nor an endpoint
establishes the route of a particular message. The UI does not expose message paths.
A direct application path means no intermediate Mesh Talk post office; it says
nothing about Tailscale's underlying transport. Online does not guarantee TCP,
message delivery, file transfer, or calls. UDP discovery can succeed while TCP
fails; communication failures belong to delivery/call/connection diagnostics.

A group header shows “24 members · 6 known online”, relative to this client.
Both numbers count accepted current **verified accounts**, deduplicating devices
and paths. Pending and removed members and post-office identities are excluded.
The current account counts once in both numbers while its accepted local node is
running. Zero known online is valid. Membership controls remain device-addressed;
when a device's account cannot be verified, the UI explicitly adds “unbound device
members” separately rather than counting them as people. Those rows remain
inspectable and use their device-scoped observations without inventing an account.

Public freshness remains distinct from presentation tolerance. Local and public
authenticated observations last 15 seconds. Signed routed observations learn a
freshness lease from verified nonce-bound RTT within 15–60 seconds, with healthy
samples shrinking a prior long lease by at most five seconds. The adaptive lease
is a tolerance budget, never evidence that a currently renewing connection is slow.
Show a quality hint when public observations have stopped renewing within the
normal fifteen-second freshness window while cross-network tolerance keeps the
person Online. Across member headers, profiles and status tooltips, use the same
concise **Online · slow connection** label; do not add a long explanatory paragraph.
Routed quality recovery requires thirty seconds of healthy renewed observations;
fresh physical LAN evidence clears inherited routed quality immediately, without
waiting through that cross-network hysteresis. Delivery and receipt retries progress
independently. Discovery latency is not a measured message-delivery SLA.

The separate cross-network presentation expiry is 120 seconds from the original
public observation, even when the learned freshness lease is shorter. LAN-only
observations receive no extended recovery grace. Directory origin authority is
never extended or advertised onward by this local presentation policy.
Directory presence lasts at most 15 seconds from its origin observation, retaining the original expiry through
federation and the versioned v4 client directory response. Legacy directory
responses still provide route hints but cannot establish fresh presence because
they omit origin expiry. Older relays' 45-second metadata remains compatible;
new clients cap each observation at 15 seconds without renewing repeated identical
origin expiry. The 20-second logout bound requires upgraded origin relays, since
an old relay can first introduce a listing after that bound. Private authenticated routes do not refresh visible
presence. Cached routes, membership, stored contacts, historical messages,
receipts, relay reachability, and mailbox custody never establish presence.

The frontend ages observations even when refreshes fail, shows a compact presence
availability disclosure in the sidebar connection footer, and retries its normal
shared poll. Its expandable explanation includes the latest refresh rejection,
timeout or unreadable response; diagnostics clear on successful refresh and
session retirement, and never accept a superseded response. It does not infer
loss of LAN connectivity from Internet availability or claim everyone signed out.
A stopped discovery producer is reported as unavailable; silent packet loss is
not proof of a local network outage. Normal discovery/runtime recovery restores
observations. The desktop saves up to 1024 contact observation timestamps per local login and
mesh account. It checkpoints on first observation, on withdrawal and during
continued observations at one-minute intervals. Lock or logout clears the live
projection. Restored history supplies only an offline age, never a presence lease;
explicit contact deletion removes the timestamp; absence of history is not evidence that
the person has never run the application.

In A↔B↔C group recovery, A observing B or receiving C's historical events through
B does **not** establish C's presence at A. A needs its own eligible fresh discovery,
directory, or permitted public authenticated observation. There is no global
presence service or new transitive group-presence gossip.

The desktop [presence projection](../src-tauri/src/chat_commands/presence.rs)
aggregates one verified roster snapshot by account, retaining device/source
observations with independent monotonic lifetimes. Membership and cached routes
are never freshness evidence. Retired or conflicting device/account bindings and
infrastructure cannot contribute. Legacy unbound devices remain explicit device
identities rather than invented account associations.

| Eligible public observation                                | Presence lifetime                          | Boundary                                                                                                                |
| ---------------------------------------------------------- | ------------------------------------------ | ----------------------------------------------------------------------------------------------------------------------- |
| Local signed discovery within the observed interface scope | 15 seconds                                 | No TCP success required; no physical co-location claim.                                                                 |
| Signed UDP discovery with undetermined scope               | 15 seconds                                 | Show signed discovery only; do not infer local or cross-network location.                                               |
| Routed signed discovery                                    | 15–60 seconds                              | A permitted Tailscale candidate alone is insufficient.                                                                  |
| Public authenticated contact                               | 15 seconds                                 | No inferred LAN scope or continuing connection. Private route knowledge remains excluded.                               |
| Directory/federation introduction                          | Original origin expiry, at most 15 seconds | v4 client response preserves expiry; forwarding and re-querying cannot renew it. Legacy responses provide routing only. |

Push invalidations refresh the desktop snapshot; actual-deadline timers age freshness and source-specific
presentation deadlines locally, even when IPC fails. LAN-only observations lose
Online at their 15-second deadline; cross-network observations at 120 seconds
without a new valid public observation. Explicit withdrawal remains immediate. Route retention is independent: authenticated
routes remain dial candidates for 300 seconds and routed candidates for 120 seconds.
Transport-only authentication cannot renew the public observation deadline.
Direct DM payload and receipt dials require current direct endpoint evidence or recent authentication for the exact device and endpoint. A directory observation refreshes the mailbox path. Historical addresses remain available to the bounded reconnection probe. A cached contact address requires current presence for the exact device before a new TCP connection, including forced probes. Unknown status after restart, reconnect grace, a manual grant and prior authentication cannot substitute for presence. Two invisible contacts may need rediscovery or mailbox delivery. Post offices retain independent recovery.

Participant scheduling uses the same per-device continuity window as desktop
presentation. A short gap preserves retry backoff for profile publication,
file work, account fan-out and channel work. A fresh direct endpoint after
loss can still wake bounded DM repair. A directory renewal alone does not
spend that credit. First delivery work that missed a short lease waits for
fresh evidence. A new device, changed binding or return after expiry can
start a new delivery turn. Post-office service recovery uses fresh deadlines.
Continuity never grants mailbox membership, dial authority or pull permission.

Historical-route authentication probes run once per device, with its addresses
sharing the existing bounded route race. Their five-second schedule starts at
the beginning of each round, without overlapping rounds or appending another
sleep after slow authentication. When no cached device is eligible, roster changes, new durable
addresses and network changes wake the parked probe worker. Empty discovery snapshots do not dispatch blocking persistence work.
A cached address must not allocate a separate probe lane for the same device. Only permitted fresh public authentication can
renew presence; the fifteen-second observation lease is unchanged.
Periodic probes reuse sufficiently fresh direct signed discovery for the same
full device, account, role and exact endpoint. The existing worker schedules the
earliest observation deadline minus its handshake budget alongside its five-second
check, so losing discovery can still trigger timely authentication between ticks.
Authenticated-only, directory and gateway hints do not qualify for this reuse.
Manual probes and network changes force authentication only for eligible devices. Skipping a probe
does not renew presence, establish a TCP connection or authorize application data.
Failed historical probes use the existing bounded, jittered retry schedule
(up to five minutes); unknown and offline contacts wait for discovery.
Other delivery schedules retain their existing fifteen-second ceiling. Local
admission pressure releases only the exact probe reservation, preserving learned
peer failures and the later of its provisional deadline or five seconds from
completion. It neither penalizes the peer nor clears failed-route evidence as
though authentication succeeded.
Account document pages deferred by local capacity likewise remain queued under
their exact retry deadline, even without a remote continuation. Control, Directory
and Optional pages retry once after 250 ms when a local reservation prevents any
exchange. This covers the entire Optional sweep because a deferred Draft page
also delays later channel custody observations. The existing scheduler retains
the cursor and digest. Group inventory gets one further local admission turn
after 500 ms. Subsequent admission failures use the ordinary five-second delay.
Repeated wakes cannot bypass that deadline. Releasing capacity resumes the saved
page without requiring another discovery or user action.

If the transport closes before the first reply on a Directory v4 inventory
page or an Optional v2 control or v3 custody page, the worker preserves the
same page and digest for one retry after 250 ms. The first close still counts
toward exchange backoff. A second close uses the existing domain cooldown.
Two v2 DM control closes also defer v3 channel custody for a peer that has
never completed authenticated GroupControl. If that exact device has already
completed GroupControl, keep the DM cooldown and upgrade hint but leave
custody on its own schedule. A previous GroupControl reply cannot clear
a subsequent custody failure or authorize a custody read. The History
policy and the authenticated v3 exchange still govern that read.
A successful exchange restores the retry allowance. The lane retains its
existing worker and deadline timer.
The full identity, effective route set and network/privacy generation qualify
each hint. Changed routes or a new network bypass old pacing; local capacity
pressure is not negative peer evidence. Deferred prefixes cannot hide later peers,
and timed-out rounds release their socket owners before further work can use
the shared capacity.
Routed probes and the local fallback scan run every five seconds; routed candidate
pacing is 20 ms (at most 256 candidates per sweep). Bridge registration starts
refresh waves every five seconds, independently of an earlier stalled relay.
At most eight exact identity/endpoint queries are active across all waves;
known healthy relays are visited first and duplicate active queries are skipped.
Activity slots are released on completion, cancellation, policy withdrawal and
runtime retirement. A network change cancels obsolete waves and starts fresh.
Directory exchanges use the existing authenticated adaptive 15–60 second budget;
failed relays wait at most the five-second refresh interval before eligibility.
A slow relay cannot hold the refresh metadata lock while doing network or disk I/O.
Existing origin authority and per-source response limits remain unchanged. Pinned
federation UDP discovery queries send the same identity-free nonce in at
most four datagrams within their existing four-second total query deadline. Their
one-second retry base and nonce-derived jitter avoid permanently synchronized
probes behind one source IP; inbound response allowances are unchanged. The
query future owns its socket and timers, so cancellation leaves no retry task.

Group pull selects only exact member keys with live presence. Expired directory
entries and saved endpoints cannot start a member retry. Local projection
continues offline. Count local pressure and deferred attempts separately from
remote failures. For ordinary speculative authentication, a current route
that fails slowly (at least two seconds before a timeout or selected socket
error) gets a pause keyed by device keys, endpoint, session generation
and network. The first seven slow failures use three to sixty seconds.
From the eighth, a failed TCP connect can back off to five minutes.
A failure after TCP establishment keeps the one-minute ceiling.
Scheduled probes skip reservation and launch when every candidate is
paused. A skipped attempt never renews the pause. Success clears it. Foreground work and
alternate endpoints remain eligible under their own admission rules.
Treat a host or network unreachable error as a slow route failure only
before TCP connects and after the same two-second threshold. Local admission
failures and errors on protected delivery paths cannot spend this retry budget.
After two slow failures on that route, limit only speculative TCP establishment
to four seconds. Leave the enclosing adaptive authentication deadline intact.
Every fourth failure allows a full attempt next time. Forget the streak
after two minutes or one minute past the scheduled pause, whichever is
later, without another qualifying failure. Keep historical probes on
their separate deadline. Count shorter TCP expirations as a subset of slow
connect failures and never use them to evict a historical address.

The directory's fifteen-second recovery-membership expiry is separate from
presentation history. Expiry revokes recovery admission but does not impersonate
explicit withdrawal by deleting the bounded public-origin history. Roster cleanup
preserves that history until its original 120-second deadline; it never renews it.
Explicit bridge disable clears both active and expired mailbox introductions.
Committed origin renewal emits a presence-only watch notification, not an
expensive mesh recovery wake; the desktop's sparse recovery fallback is not the
normal heartbeat delivery path. The frontend schedules exact presentation expiry independently
of polling and suppresses the stranded prompt while a recently observed
cross-network peer remains Online under the bounded tolerance. Shell, group
counts, member headers and diagnostics consume the same account projection.
Known names and signed avatars persist independently of these observation leases.

For an ordinary participant, prefer the live signed name from direct
discovery or authenticated public presence over a conflicting directory
copy while that exact source and endpoint still have fresh public evidence.
This requires the same device keys, account certificate and nonzero advertised
port. Validate both proofs and keep the chosen announcement intact. A
directory still updates its own route and lease. Transport success alone
cannot extend the preference. Once the observation expires or is removed,
the next valid directory name can replace it. Direct renames and changes
to the binding, role or port still take their ordinary admission path.

When only directories introduce the device, the supplying relay retains
its name against a different relay while its own committed public lease
is fresh. An equal copy does not move that preference. Renew each route
independently. A missing lease, expired lease or removed route gives no
preference. The supplying relay may rename immediately. A direct
observation still takes precedence. After verification, an otherwise
identical announcement with a different outer signature can renew routes
while the roster and peer directory retain their existing complete proofs.

A gateway hint contains a port on the responding office's host. Combine it
with the authenticated socket IP only when the exact winning endpoint has direct
route evidence. Another direct address for the same office is insufficient.
A proxied directory response still contributes ordinary member proofs.

The explicitly negotiated `MTBD4Q`/`MTBD4R` directory extension carries the
existing self-signed identity proof with the trusted directory's origin expiry.
It preserves bounded pagination, gateway provenance, policy generation checks,
and staged rollback. v1–v3 request/response layouts and resource budgets remain
unchanged. New clients try v4 first and retain legacy fallback for route hints;
legacy clients retain their existing behavior. Existing 45-second origin metadata
remains accepted for mixed-version routing compatibility. A new client caps its
public lease at 15 seconds and repeated identical origin expiry cannot renew it;
only a newer origin registration can. An old relay can still introduce an already
stale listing for the first time, so the 20-second logout bound requires upgraded
origin relays. Federation's existing fixed
expiry remains authoritative. No group presence propagation protocol is added.

Group summaries count accepted current verified accounts once, including self
when accepted and the local node runs. Pending/removed devices and infrastructure
are excluded. Unresolved device memberships are reported separately; the signed
membership model still addresses devices. Group presence never means “any member
online”; each person's own eligible observations determine their status and the
known-online count. A↔B↔C history recovery cannot establish C's presence at A.

Source details belong in the member profile. A device may have overlapping local,
routed, directory, and public authenticated observations; source categories are
not disjoint device totals. Source is distinct from physical location, an
established connection, delivery, file completion and call readiness. Discovery
with blocked TCP can still validly show Online. Only current authenticated
transport evidence could justify “Connected”; the presence projection makes no
such claim and opens no new connections.

The isolated frontend store uses pushed snapshots with bounded fallback reads,
permits at most two active UI refreshes, guards owner/runtime generations and
response ordering, and ages observations at their actual evidence deadlines even
during failure. Timed-out native operations retain their global admission slots
until they actually settle. IPC timeouts,
failed reads and discovery task termination produce a global availability notice,
not an empty successful snapshot or a fabricated network diagnosis. Successful
withdrawals take effect immediately. Up to 1,024 actually observed historical
account/device entries remain Offline within the session, without inventing times
for never-observed people. Lock/logout/replacement clears this history.

### Optional registration-origin disclosure

A directory client verifies both origin signatures when decoding a response. It
carries the immutable verified proof through that response's persistence barrier.
Before publishing the route, it rechecks the exact participant and both lease
bounds against the current clock. This evidence lives only in the response and
does not change the wire format or authorize another registration.

A relay verifies each incoming origin at page decode, before taking the
directory lock. Local registration verifies the consent and office signature
before admission. The directory retains that immutable evidence in its
existing origin slot. Import and forwarding check the full participant keys
and both time bounds again. An expired proof, a changed device key or a
clock rollback outside the original lease prevents disclosure. No verified
marker crosses a wire or survives process restart.

Registration origin is separate from the immediate directory introducer. A
participant can opt in to sharing the identity and display name of the post
office with which that device registered. The device-local setting defaults off,
including after upgrading an installation that has no saved choice. Ordinary
bridge discovery and messaging do not require this optional disclosure.

The registering device signs a consent bound to its full device identity, the
exact office identity and a fixed expiry. The office signs that registration
relationship and its bounded display name. Versioned directory and federation
envelopes preserve the proof unchanged across forwarding hops. Receivers verify
both signatures and the participant binding before projecting it; hop counts,
preferred routes, office names and address prefixes cannot establish origin.
The client consents to one eligible registration office: a locally discovered
office first, otherwise the first office in the established candidate order
(including an explicit preference). Refreshes through other offices do not
authorize them to claim origin. Different devices may register with different
offices. The profile distinguishes these offices from immediate introducers.

Origin proofs have a fixed maximum 15-second lease. Forwarding, re-querying and
Online presentation tolerance never extend that lease. Missing metadata means
unavailable; it does not prove that the participant explicitly withheld it.
Older protocol versions continue ordinary discovery without optional origin
metadata, using their existing wire layouts. No origin binding is added to
public UDP multicast announcements or durable route hints.

Changing the sharing choice uses the existing privacy send gate and generation
checks. Disabling waits for already admitted sends, invalidates prepared work,
stops signing new consent and wakes directory refresh. A fresh registration
without consent clears the source office's optional proof. Already forwarded
proofs can remain on disconnected peers until their original lease expires;
information another party has already read cannot be recalled. This setting
does not conceal socket addresses from connected peers or the registering office.

Origin metadata uses the existing authenticated encrypted channels. Participating
post offices can read it; it has no additional recipient encryption. Office
names may reveal a network or site, so sharing requires the participant's own
choice. The payload contains no participant IP, subnet, coordinates or full
relay path. It authenticates a registration relationship, never physical location.

### Protocol surfaces and durable ownership

| Surface                   | Transport and validation                                                                                                       | Persistence / compatibility boundary                                                                               |
| ------------------------- | ------------------------------------------------------------------------------------------------------------------------------ | ------------------------------------------------------------------------------------------------------------------ |
| Local presence            | Signed UDP announcements and unicast assistance.                                                                               | Short-lived roster observations; not chat history.                                                                 |
| Routed discovery          | Candidate UDP query with fresh nonce and signed response tied to the returned announcement/identity.                           | Candidate source is untrusted input until verification; a response does not prove TCP availability.                |
| Peer session              | Noise-authenticated TCP with bounded framing and full identity/account checks.                                                 | Connection state is ephemeral; invalid framing or authentication cannot admit content.                             |
| Event reconciliation      | Authorized have/missing-event exchanges over Noise; verify signatures, content addresses and applicable ancestry.              | Local signed log and feature stores own durable truth. Inner event identity survives retries.                      |
| Relay mailbox             | Recipient-pair opaque event wrapper over the signed sync wire.                                                                 | Legacy wrapping binds a relay; v3 is relay-independent. Relays cannot inspect the original event headers or body.  |
| Directory / federation    | Explicit directory v1/v2/v3 and federation inventory v1/v2 negotiation; signed presence validation and trusted Noise sessions. | Snapshot bounds differ by version. Origin expiry/arrival age cannot be renewed through forwarding.                 |
| Delivery / file decisions | Exact destination-bound signed/encrypted controls admitted by their feature owner.                                             | Persist confirmation/decision before exposing the state it establishes; stale revisions do not authorize new work. |
| Pairing / sibling replay  | Distinct first-frame pairing/account-sync protocols over authenticated sessions; code/certificate/category checks.             | Account secret/device enrollment and replay state are separate from public discovery.                              |
| Call signaling            | Distinct first-frame device-addressed ephemeral frame over a fresh live Noise channel.                                         | No durable log, account fanout or mailbox fallback; media negotiation belongs to the frontend.                     |

Wire layouts are versioned protocol contracts, including bincode enum order and domain-separation rules. A structural refactor must not change serialization, content addresses or encryption domains accidentally. Consult [Architecture](ARCHITECTURE.md) and the source owner before altering a frame or cryptographic field.

### State and concurrency contract

Accepted user work, cryptographic ratchets and delivery bookkeeping must commit through their existing durable transition mechanisms. An I/O success alone cannot advance user-visible delivery truth. Durable receipt handling and file decisions retain independent responsibilities.

Delivery receipt processing retires its exact retained control from receive work
after authenticated durable delivery acceptance. Message-kind controls use the
existing processed-control evidence alongside ordinary transcript evidence in both
discovery and pending selection; that marker cascades with retained event erasure
and is checked under the current participant owner. Failed retirement stays retryable.
For modern account messages, a fully opened control is also terminally irrelevant
when its exact logical delivery is durably completed, its canonical account
conversation and original wall clock match, and its original is absent from the
monotone remaining-target set. This retires scheduling only and never authenticates
that original, changes delivery status or consumes another target. It recovers
retirement failures after completion discarded the original reference. Unknown
deliveries, remaining targets, legacy raw scopes and file aliases retain their
existing authentication/recovery path.

Transport awaits must not retain ordinary store/roster mutex guards. Network tasks use owned snapshots, bounded work and cancellation-safe ownership. Privacy generation checks revoke retained sessions and in-flight publication after a policy transition; directory queries additionally validate their captured directory/preference generation before publishing results. Startup applies network preferences before disclosure or delivery producers run.

Receipt-control and ordinary DM-history scopes progress concurrently within the
existing retained-destination recovery owner, so either scope may complete while the other
is blocked. Only exact authenticated recipient receipts establish Delivered;
ordinary Have and opaque relay custody remain separate evidence. An empty early
receipt round cannot settle a fresh send: after positive original custody, retain
the bounded post-original control pull while that exact work remains. When the
independent control round has already completed, the original exchange can issue
that pull on its authenticated stream immediately after positive Have. An
unavailable continuation falls back to the existing bounded control pull.
Immediate best-effort flush retains payload-custody-before-control ordering,
including file offers: a failed payload cannot start a receipt-control exchange.
A single opaque envelope carries up to 61,436 encoded bytes. On an incremental
mailbox, updated participants publish a larger direct-frame-sized signed event
as two ordinary opaque records. Publish the tail first. The encrypted head
references its exact tail; the tail binds the original event ID. Both records
must pass durable custody checks. Reception holds at most the active child
and one repair candidate, fetches the named tail from the same authenticated
mailbox, verifies the reconstructed signature and ID, then applies normal
ancestry and admission rules. A partial pair supplies no recipient receipt.
Earlier participants require direct synchronization for these larger records.
File chunking and ordinary single-envelope messages retain their wire format.

Retained automatic recovery independently polls all receipt-eligible originals,
including genuine manifest cards with unavailable bytes and pending consent.
Own-account copies and receipt transfers do not add a parallel receipt query.

The actual signed-receipt publication worker explicitly selects ReceiptRecovery.
A completed direct or relay alternative with qualified custody may retire that
exact receipt publication queue and cancel its unfinished alternative. Original
message and own-copy recovery retain their existing alternative completion and
recipient-confirmation rules; receipt publication custody never establishes
Delivered. Both receipt alternatives failing leaves the same signed receipt
pending. Cancellation releases owned admission/socket futures; normal transport
retirement retains actual cleanup ownership. A stalled old recipient route must
not delay already qualified receipt relay custody. The receipt recovery tests
retain exact wrapped-ack storage, no-holder failure, original Awaiting on custody,
and eventual authenticated receipt recovery after both original peers stop.

Within the two destination workers the delivery store tracks a volatile
ordered subset of accepted event IDs, bounded by the existing ready map.
When neither worker owns a first attempt, select a new send ahead of repair.
Interrupt matching peer repair first, or one of two busy repair workers.
Restore the interrupted trigger while its exact event remains pending. An
active first attempt keeps the other worker on ordinary cursor rotation.
Discard index entries on claim, expiry, cancellation or retirement. Reopening
a profile does not promote old history to interactive demand.

When a changed endpoint interrupts an active destination, the delivery worker restores
its claimed send trigger if that exact event is still pending. A roster refresh
with unchanged endpoints leaves the active attempt in place.

If the live payload exhausts its same-device socket wait before sending
bytes and no relay confirms custody or times out, restore one ordinary
payload retry for that event. Use the existing peer schedule with a
one-second delay on unchanged inputs. A queued relay-only pass yields to
this combined attempt. A speculative receipt failure cannot request a
payload retry. The retry cannot rearm itself or regain first-send priority.
An immediate flush that won the same claim hands busy or unfinished work
to the worker's ready map on unchanged endpoints and policy. The worker
owns subsequent admission. A completed envelope cannot be reinserted.

Retained original-message retries back off on an unchanged route when no
eligible route exists, an admitted TCP/Noise dial times out, or the complete
exchange reaches its deadline. Local admission failures retain their short
retry policy. The first retry starts
around one second later. Repeated failures can reach the five-minute repair
interval. A change in demand, eligible endpoints or policy makes the peer
eligible immediately. Local failures keep the ordinary short retry ceiling,
and a partial transfer keeps its continuation.

One eligible retained destination can own two direct scope exchanges, plus its existing
relay alternative (at most two simultaneous offices from a four-candidate batch).
The one verified-peer reconciliation owner polls two distinct direct scopes
alongside its existing serial relay lane. Both relay calls drain the same
pairwise mailbox and retain their separate subsequent local projections; they
are not duplicated concurrently. Each relay pull visits its existing
at-most-four office candidates serially, not a new parallel fanout. Route racing still admits at most two candidates per dial, and all these
owners share the 32 total/30 outbound TCP slots and admission
waits. No new producer, durable queue, timer or independent deadline is added;
actual connections retain their permits until retirement. These are concurrency
bounds, not guarantees of progress while unrelated owners exhaust capacity.

A desktop may include a preferred public transfer in the two active
custody slots. A successful LAN transfer leaves at most three seconds
for the already running public transfer within the parent deadline.
[Same-office delivery](network/post-office-federation.md#address-mail-within-one-public-office)
binds a destination to a certified deposit. It adds neither a discovery route
nor evidence that a recipient is online.

### Runtime delivery observations

The delivery runtime can attach an optional local observation to the existing
account-conversation status query. `attempting` means the worker admitted one
exact immutable recipient destination; `retry_scheduled` means that worker
completed and the existing retry scheduler recorded its next eligible turn.
Neither state establishes transport success, relay custody, recipient presence,
delivery failure or a recipient receipt. The scheduler shares pacing across a
peer's failure lane, so the observation does not promise a message-specific retry
delay. Positive custody without recipient confirmation keeps the destination
Awaiting and qualifies only that exact event/device for sparse five-minute
reconciliation. Its bounded quiet hint must not suppress another already-queued
event for the peer. New demand and changed route/policy inputs retain prompt
admission; hint eviction permits extra checking without changing delivery truth.
The worker can additionally attach an optional recovery reason to a completed
attempt. `post_office_disabled` means no eligible direct peer was known and local
post-office sending was disabled; `no_known_route` means neither an eligible
direct peer nor a permitted post-office candidate was known. These are local
route/policy observations, not proof of a remote outage. `attempt_timed_out`
requires an actual exchange deadline to expire without progress. An ordinary
false progress result, connection rejection or malformed response cannot be
relabeled as a timeout. Successful progress suppresses recovery reasons and
still does not replace recipient confirmation.

Observations are runtime memory only, capped at 256 logical messages with oldest
observation eviction. Multiple recipient devices share that message budget.
Elapsed age uses a monotonic clock, independently of wall-clock corrections.
An absent observation means no current detail is available, including after
restart, eviction or invalidation. It does not establish that no attempt occurred.

An individual peer's endpoint changes cancel only control work whose captured
routes changed. Unrelated direct/relay attempts and their observations retain
progress. Task identities prevent a cancelled old attempt from retiring a
replacement with the same logical work key. A whole-network change or runtime
retirement still cancels the worker's complete bounded task set.

The immutable destination and admission token bind updates to their originating
attempt. A late completion cannot replace a newer attempt or publish across a
privacy-generation change. Cancellation, route reset and participant retirement
invalidate retained observations. Receipt completion and local erasure remove
their eligibility. Existing expiry maintenance cancels expired work; observation
queries then prune its details. Durable `Delivered` always suppresses runtime hints.
Own-account synchronization and receipt/control work do not produce recipient
delivery observations. Querying another conversation's ID returns no state or
detail. Hosts retain their exact-session admission checks and the 256-ID limit.
Reasons share that lifetime and are omitted when unknown. UI consumers ignore
unrecognized future reason codes and retain the ordinary awaiting explanation.

The registered desktop response adds an optional observation, allowing existing
consumers to continue using durable status alone. This surface does not change
the wire protocol, persisted journals, receipt validation, retry timing, socket
budgets or attachment-byte confirmation. Visible delivery disclosure is a
separate consumer of this evidence contract.

## 3. Design philosophy and invariants

1. **Local first.** Direct communication works without a post office whenever a permitted authenticated route exists. Relay sending/receiving is optional per device.
2. **Specific edges, explicit reachability.** A↔D does not imply B↔D or A↔E. Neither co-location nor an address with a Tailscale prefix proves a working application port.
3. **Authenticate identities independently of routes.** Full device/account bindings survive address changes. Tailscale identity, a friendly name and an IP address cannot replace Mesh Talk authentication.
4. **Separate visibility from authority.** Presence opt-in does not grant DM permissions, account secrets, group membership, file approval or historical access.
5. **Equal relay roles with explicit trust.** There is no global primary relay. Automatic candidate discovery is compatible with explicit device pins or mutually verified operator-approved network memberships; discovery itself does not authorize federation. Network mode binds expiring authority-signed memberships to Noise device identities and a local revocation snapshot before any bulk exchange; it never falls back to pin-only admission.
6. **Direct first, custody while needed.** For an ordinary DM, the sender attempts direct delivery when it has a route to the recipient device. Even on the same LAN, a sender with post-office sending enabled can upload an encrypted copy to an eligible office while the direct attempt is still in progress. Office acceptance allows direct delivery to continue. A valid receipt from the target device ends pending delivery work for that copy. Group recovery custody is independently useful after direct fanout.
7. **Endpoint-owned delivery truth.** Valid recipient confirmation is distinct from local acceptance, relay custody, successful sync and human reading. One group member or sibling cannot acknowledge another destination's work.
8. **Soft preference and recoverable failure.** A preference orders candidates; failure permits alternatives. A usable alternative needs a surviving onward graph, and later operations can return to the healthy preference.
9. **Opaque, temporary relay storage.** Relays cannot decrypt inner content without separately holding an authorized recipient's keys. They can observe metadata and can delay/drop copies. Thirty days is an upper age bound, not guaranteed archival retention.
10. **Conversation semantics outlive transport changes.** Group authority, file consent, sender-key rules and sibling certification remain in force through direct, relay, retry and recovery paths.
11. **Bound resource use explicitly.** Directory size, socket capacity, concurrency, idle lifetime and storage are enforced budgets. They do not establish a WAN latency or large-federation throughput SLA.
12. **One policy owner, reusable interfaces.** Shared relay direction, candidate ordering, route capability and person-role projection must be reused. Features must not silently invent different definitions.
13. **Evidence is topology- and feature-specific.** Text success does not prove file completion, call media or sibling replay. A loopback graph is not independent physical-site evidence.

### Layered model

The TCP/IP analogy is useful for separating responsibilities. Mesh Talk implements an application routing and synchronization system above existing IP connectivity.

| Layer                    | Owns                                                                            | Does not imply                                                      |
| ------------------------ | ------------------------------------------------------------------------------- | ------------------------------------------------------------------- |
| Product and conversation | User intent, membership, recipient identity, consent and delivery presentation. | Any available transport is authorized to expose the conversation.   |
| Durable event and crypto | Signed/encrypted events, immutable IDs, local state and admission.              | A relay can interpret inner content or create recipient completion. |
| Application route policy | Direct candidates, eligible relay preference, fallback and recovery scheduling. | Transitive IP connectivity between every visible participant.       |
| Transport/session        | Noise/TCP authentication, framing, bounded capacity and explicit reuse.         | All protocols can share one multiplexed connection.                 |
| Existing network         | Physical LAN, routing, Tailscale, firewall and ACL reachability.                | One broadcast domain or automatic Mesh Talk trust.                  |

This uniformity applies to identity and protocol handling across permitted routes. Apps and post offices retain distinct business roles. “Every deployment uses the same configuration” means a common deployment model and trust/retention policy, with unique identities and host-specific endpoints.

### Required distinctions in language and code

- **Discoverable** is not **authorized**, **directly reachable** or **delivered**.
- **Directory introduction** is not **the remote device's IP address**.
- **Received through a member** is not **opaque custody through a relay**: the member is a legitimate reader.
- **Recipient completion** is not **read status**, **file saved to an arbitrary destination**, or **all account devices synchronized**.
- The 32 managed TCP slots cover a Node, across users and relays. Other networking has separate budgets.
- **Application-network participation** is not **physical LAN membership**.

## 4. Settings and deployment configuration

### Client mailboxes

An ordinary participant can accept a versioned mailbox frame as the first
request on an authenticated session. Its discovery announcement stays unchanged.
Require a live LAN route and physical subnet admission (or loopback) and pin
the helper identity. A directory entry alone grants no access. Reject unknown
frames, unsuitable routes and ineligible identities without a cleartext fallback.

The recipient registers an Ed25519 grant binding sender, recipient, helper,
pairwise mailbox and expiration. A sender checks this grant before offering a
relay-specific opaque envelope. Approved volunteers can see device IDs, mailbox
identifiers, sizes and timing. Their profile database holds isolated grants and
ciphertext, outside replicated history. They have no permission to rebroadcast.
The sender retains ordinary delivery work. Successful office custody takes
priority over fallback to the selected volunteer. A recipient can only fetch
and acknowledge its own queue. Verify the inner signature, scope, author and
current policy before normal admission. An acknowledgement deletes the body
and retains a bounded duplicate marker. It cannot stand in for a signed receipt.

Limit this path to direct message and receipt events. Linked-device sync,
attachment manifests and chunks, group distribution, real-time forwarding,
cross-site routing and federation require separate authorization. See
[resource limits](performance-requirements.md#device-assistance-settings).

### Client and channel switches

The optional [declared sharing filter](features/settings.md#declared-group-sharing)
uses the authenticated requester's latest accepted ChannelReplica event in
the attachment's group. Only an explicit positive value qualifies. Apply the
filter to cached body export, including verified range fetches. Preserve
inventory, original-author delivery and linked-device access. A local network
pause does not publish a group preference. No discovery or wire format changes
are needed.

The [network assistance settings](features/settings.md#network-preferences-and-effective-behavior)
are local restrictions on top of group permissions. Apply them before startup
and when settings change. Revalidate group history projections when sharing
changes. Check cached bodies separately from the message announcing the file.
A member supplying another author's data is a distinct source from the author,
a certified sibling or an authorized post office. Removing call assistance
retires member grants and hosted forwarding while preserving own publication.
The desktop switch does not configure a headless post office.

Settings apply per client device. Shared account identity does not silently apply one device's visibility or relay choices to another.

| Control                                  | Default                   | Effective contract                                                                                                                                                                                                                                                                                        |
| ---------------------------------------- | ------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Use post offices**                     | On in desktop settings    | Master admission for ordinary relay data and public bridge participation. Off preserves direction preferences and pending local work; direct peers remain available.                                                                                                                                      |
| **Send through post offices**            | On                        | Permit opaque publication under the master. Off also withholds relay receipts, consent decisions and completion controls.                                                                                                                                                                                 |
| **Receive through post offices**         | On                        | Permit incoming mailbox content admission under the master. Off installs no received content or durable seen markers from ignored data. Existing bidirectional sync can still return encrypted frames.                                                                                                    |
| **Discover peers through a post office** | Off                       | Opt into public signed directory registration and introductions when master on, visible and physical-only mode off. It does not itself grant conversation authority.                                                                                                                                      |
| **Device discovery scope**               | Local and routed networks | Selecting **Local network only** restricts disclosure to recognized physical IPv4 subnets and correctly scoped IPv6 link-local interfaces, suppressing routed discovery and public directories. The persisted `physical_lan_only` boolean is unchanged. Existing authorized TCP contacts are not revoked. |
| **Preferred post office**                | Automatic                 | Order a directly reachable LAN or routed/Tailscale relay first, retaining alternatives. A saved unavailable choice remains a preference for later recovery.                                                                                                                                               |
| **Invisible mode**                       | Off                       | Suppress public discovery/directory presence and apply the separate explicit private-contact/account/group admission rules.                                                                                                                                                                               |
| **Channel: Share a copy**                | On for accepted members   | Permit serving authorized retained group history. Off does not prevent receiving one's own events, but can interrupt a member-sync chain.                                                                                                                                                                 |
| **Calls**                                | Off                       | Enable desktop call UI/signaling. A live device signaling route and separate WebRTC media route are required.                                                                                                                                                                           |
| **Sibling sync categories**              | Device-local policy       | Independently control supported history, attachment/profile/settings catch-up categories between certified devices. They do not turn an arbitrary relay into a sibling.                                                                                                                                   |

The desktop persists and applies the new network settings at startup through `RuntimeNetworkOptions`; older SDK startup entry points keep compatible defaults. The CLI exposes its documented flags and commands, not every desktop switch. Do not assume an identically named CLI option exists for each UI control.

### Direction matrix

Assume the master is on. Direct P2P remains independent in every row.

| Send | Receive | Behavior and user-visible consequence                                                                                               |
| ---- | ------- | ----------------------------------------------------------------------------------------------------------------------------------- |
| On   | On      | Publish and admit encrypted mailbox work, including valid return controls.                                                          |
| On   | Off     | Publish work, but do not admit incoming content or completion. A sent message may remain Awaiting.                                  |
| Off  | On      | Admit content, but withhold outgoing relay receipts and file decisions. A remote sender may not learn completion through the relay. |
| Off  | Off     | Neither publish nor admit mailbox content. Directory consent remains a separate choice.                                             |

Master-off overrides both directions and public directory participation without erasing saved values. “Receive off” is a content-admission preference, not a zero-download-byte guarantee. Changing visibility does not recall signed advertisements already copied elsewhere.

### Visibility matrix

| Master | Bridge discovery   | Physical-only | Invisible | Public discovery and directory behavior                                                                                              |
| ------ | ------------------ | ------------- | --------- | ------------------------------------------------------------------------------------------------------------------------------------ |
| Off    | Either saved value | Off           | Off       | Direct LAN/routed discovery continues; no ordinary relay upload/drain or directory participation.                                    |
| On     | Off                | Off           | Off       | Direct LAN/routed discovery; no new public relay introductions. Authorized known-peer mailbox recovery remains separately permitted. |
| On     | On                 | Off           | Off       | Direct discovery plus eligible registration/introduction through reachable bridge relays.                                            |
| Either | Either             | On            | Off       | Physical-interface disclosure only; no overlay probes or public directory participation.                                             |
| Either | Either             | Either        | On        | No public presence; private authorization governs permitted contact.                                                                 |

Physical-only adapter classification is conservative. Common overlay, point-to-point and unrecognized/renamed adapters are excluded; recognized physical names and actual subnet masks define IPv4 scope. IPv6 requires link-local scope matching the physical interface. Noise's public-presence bit is endpoint-specific: local physical contacts remain visible, while overlay contacts do not receive public-discovery consent. This is not an IP firewall, source-spoofing defense or guarantee about custom OS routes.

### Post-office modes

| Mode | Deployment                                                                          | Result                                                                                                                         |
| ---- | ----------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------ |
| P0   | No post office                                                                      | Direct discovery/data and authorized group-member recovery only.                                                               |
| P1   | `--post-office`                                                                     | Bounded opaque mailbox service; no bridge directory or cross-site federation.                                                  |
| P2   | `--post-office --bridge`                                                            | Opt-in participant directory and compatible relay-independent mailbox participation. Clients choose their own permissions.     |
| P3   | Multiple P2 services on one LAN, mutually enrolled                                  | Equal local alternatives and eligible federation reconciliation; no primary role. Co-location alone does not replicate mail.   |
| P4   | P2 services across sites with a shared `--federation-config` and surviving IP edges | Exchange eligible presence and opaque v3 mailbox events across trusted reachable paths.                                        |


All relays may use the same executable, role flags, public trust manifest and retention policy. Each must keep unique persistent keys, its own data directory, valid local endpoints and host-specific boot-service configuration. An app and relay on one host remain separate identities. Windows deployment data belongs on drive D in the maintained operator setup.

Alternatively, `--relay-network` plus `--relay-membership` enables automatic discovery within an operator-approved network, using mutual expiring device certificates and a public revocation policy. It authorizes relay reconciliation only and does not attest the running binary. See [network membership operations](network/post-office-federation.md#automatic-membership-in-an-approved-network).

The versioned public manifest provides enrollment, listing and whole-identity revocation, with serialized edits. Changes take effect after restarting each affected relay. Identity rotation requires verified replacement enrollment and removal of the old identity. Revocation cannot erase copies a previously trusted operator already obtained.

See [federation operations](network/post-office-federation.md), [deployment](operations/deployment-guide.md), [macOS service](operations/post-office-macos-service.md), [Windows service](operations/post-office-windows-service.md) and [release artifacts](post-office-release.md). The root-owned macOS boot service requires administrator authorization; configuring a user login item is a different startup guarantee.

### Tailscale link shapes and application participation

| Connected endpoints                                      | Enabled behavior                                                                                                     | What does not propagate automatically                                                        |
| -------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------- |
| App A ↔ app D                                            | Direct discovery/authentication and permitted direct features; accepted group history can progress across the edge.  | Their LAN rosters, arbitrary DMs for neighbors and all IP traffic.                           |
| App A ↔ remote relay Q                                   | A may select Q and participate in Q's opted-in Mesh Talk discovery/mailbox network. No relay is required on A's LAN. | Nonparticipating machines, Ethernet multicast, A's LAN neighbors or private group authority. |
| Relay P ↔ relay Q                                        | Mutual trust plus bridge configuration permits eligible presence/mailbox reconciliation.                             | Automatic federation trust or general subnet routing.                                        |
| App A ↔ app D ↔ app G                                    | Authorized group events may propagate through sharing members.                                                       | Direct A↔G discovery or a generic relay path for every conversation.                         |
| Two isolated tailnets with one dual-connected relay host | Only the actual reachable edges can participate; that host may connect the application federation graph.             | Transitive Tailscale routing between clients in different accounts.                          |

For **A on X joining Q's Mesh Talk network on Y**, Q runs bridge mode and A/B/C on Y opt into directory participation and permit the needed mailbox directions. A discovers Q via a permitted routed query; Q introduces registered B/C; A uploads B-encrypted mail if A↔B lacks a direct route; B drains Q locally and returns valid controls through Q. A sees the eligible participants, not every machine on Y. Known contacts can have independently authorized paths without public listing.

## 5. Concrete data flows

### A. Direct message acceptance, transfer and confirmation

```mermaid
sequenceDiagram
  participant A as Sender A
  participant Local as A durable state
  participant B as Recipient B
  participant P as Optional post office P
  A->>Local: Accept immutable outgoing work
  par Direct route exists
    A->>B: Authenticated direct sync
  and Relay sending permitted and destination still outstanding
    A->>P: Recipient-encrypted opaque custody
  end
  B->>B: Validate and durably install received content
  B-->>A: Destination-bound confirmation by available permitted path
  A->>Local: Persist confirmation and retire exact destination work
```

1. Discovery or an authorized known-contact route supplies a candidate. Transport verifies full identity/account binding.
2. Account-addressed work can include multiple per-device destinations and own-device copies. A single account conversation in the UI does not collapse their delivery obligations.
3. When permitted routes exist, direct transfer and post-office custody run concurrently; recipient presence is not a prerequisite for relay upload. Immediate best-effort delivery reuses the background worker's bounded exchange rules, with one maximum control deadline across its entire network fanout. Expiry drops unfinished channels and leaves the immutable destinations queued for recovery; synchronous local recovery and lookup are outside this network deadline. A completed TCP/sync exchange or relay copy is not sufficient to mark the recipient delivered.
4. The recipient validates cryptographic and conversation authority, installs its receive transition and produces eligible confirmation. The sender validates and durably applies it.
5. Retries retain immutable event identity. A stale work snapshot must recheck outstanding state before opening another relay connection. A confirmed destination does not retire another device's work. When a relay accepts another copy after account confirmation, stop retransmitting that upload and keep the exact device reference for a later receipt. Direct durable storage at the addressed device remains independent evidence.

The useful conceptual states are **accepted locally**, **held somewhere**, **recipient confirmed** and **read**. These are distinct evidence types; they are not a requirement that the UI expose four enum values or that every message pass through a relay-held state. Read status requires its own supported user/protocol action.

An awaiting private message can show a post-office icon when an authenticated
office confirms the exact outer envelope. The sender associates the stronger
registered-office icon with a current, non-conflicting registration for the same
recipient device and the same office. Registration describes an office association
and carries no physical location assertion. Confirmation from a transit office
does not establish a copy at a different office. The observations are bounded to
the sender runtime and follow the existing delivery invalidation path. The same
bounded publication attempt checks the actual envelope scope, including the
federated scope when the legacy copy cannot be confirmed. A recipient receipt replaces either mailbox icon.

### B. Cross-site discovery and opaque federation

```mermaid
sequenceDiagram
  participant A as A on LAN X
  participant P as Relay P
  participant Q as Relay Q
  participant B as B on LAN Y
  A->>P: Eligible signed presence registration
  B->>Q: Eligible signed presence registration
  P->>Q: Mutually trusted authenticated reconciliation
  Q-->>P: Fresh eligible B presence
  P-->>A: Introduce B with a relay path
  A->>P: Opaque pairwise mailbox event
  P->>Q: Reconcile missing opaque event
  B->>Q: Drain own authorized mailbox
  B->>B: Decrypt and admit inner event
  B-->>Q: Encrypted recipient control
  Q-->>P: Reconcile return ciphertext
  A->>P: Drain and validate recipient control
```

Directory freshness and mailbox retention are independent. Removing a public listing does not delete every retained encrypted copy or revoke an existing private contact. Federation preserves origin presence expiry and mailbox arrival age; forwarding must not reset retention clocks.

There are two wrapper scopes. Legacy opaque copies bind the device pair and a particular relay. V3 opaque copies use a relay-independent mailbox identity and can reconcile across trusted relays. Public directory/federation participation is gated; an old relay-specific copy does not become globally available merely because a different relay is selected.

#### Relay route diagnostics

Connection → Peers distinguishes the directory target from the last authenticated
reply. A fallback can win even on a reused session. Accepted member introductions
refer to the responding socket. A nested proxy announcement supplies no dialable
host. Only its bounded office label may appear in details for one directory lease.
It confers no relay eligibility, presence, delivery or federation membership.

The existing scheduler retains one outcome per current relay identity, including
consecutive query failures, remaining backoff and the previous successful reply.
An invalid reply, unsupported protocol and unavailability are distinct outcomes.
A directory failure does not prove that every route failed. A successful reply
does not establish mailbox custody. Changing directory policy or network
invalidates observations. The desktop reads these local details on demand via
the existing diagnostics snapshot, outside support exports and persistent logs.

At most eight roster routes per office contribute candidate type, last
authentication age and measured cost where available. The ranking input follows
the authenticated dial winner while a matching candidate and timing exist,
otherwise the roster address. Its cost includes timing uncertainty and penalties.
Recipient-specific forwarding distance and preferences still apply separately.
Discovery hops describe a live introduction only. They cannot reconstruct
an actual message path. No background scan, extra timer or new packet is needed.

### C. Relay preference, failover and partitions

For an explicit healthy preference P, the shared candidate policy keeps P first.
Automatic candidates use unclamped authenticated handshake/control latency
estimates from the bounded session timing owner. Timeout penalties can demote a
path before its first successful sample, and existing retry cooldowns still govern
eligibility. Samples expire after 120 seconds and clear
on network changes. Cold routes retain local-first defaults, with known fresh
origin distance contributing a small forwarding allowance (50 ms per hop;
unknown distance uses four hops). These are estimates of usable relay paths,
not measured end-to-end delivery latency or a global shortest-path guarantee.
Equal costs retain stable ordering. Targeted uploads and pulls use the destination
or sender's fresh introduction distance. A general mailbox drain still considers
every eligible relay because there may be ciphertext on more than one.
Bounded batches always include the current best candidate and rotate three
alternatives; existing upload concurrency races two attempts so a silent relay
cannot monopolize progress. Source presentation and communication selection
remain independent; no per-message path UI is added.

For a relay-only device with bridge discovery enabled, an unexpired zero-hop
introduction can move its reporting office into the second upload slot within
the chosen batch. Keep the ranked leader when both slots are available to
LAN offices. If the destination has a preferred public upload, use the other
initial slot for the zero-hop office and retain the ranked leader as fallback.
Keep all permission and cooldown checks. After the first positive custody
result, only the already admitted priority transfer may continue under the
original deadline. This is the preferred public upload when configured for
the destination and otherwise the recipient's introducing office. Use 750 ms for
cold routes and routes with outstanding timeout penalties. A successful
route estimate less than 120 seconds old can extend that window to at
most three seconds. A timeout penalty alone can never extend it.
Start no further attempts after custody. A confirmed recipient receipt can
still cancel the operation. This rule covers both messages and the signed
receipts traveling back to their senders.

A failed operation can try R. If R has a surviving trusted path to Q, recipient delivery can progress; otherwise local/relay custody waits. A recipient may need to drain alternative known relays after the preference returns because copies can remain on a fallback. Subsequent operations can favor P again; this is per-operation recovery, not a centralized primary-election protocol or guaranteed instantaneous health convergence.

An alternate relay that accepts ciphertext has demonstrated custody only. It has not demonstrated an onward route, recipient admission or confirmation. Retrying P/R must not create duplicate user-visible events.

When local storage cannot persist a received file-consent control, the current mailbox operation defers that wrapper after its first failed attempt and continues admitting unrelated messages. This deferral is operation-local: it does not mark the control durably received, and a later drain retries it after storage recovers. A failed control must not create repeated apparent sync progress within one operation.

### D. Group creation, distribution and member recovery

The runtime creates its signed self-binding proof once from its immutable device
and account keys, then clones those certified bytes for group queries. Account
adoption creates a new runtime and proof. This is not a membership or permission
cache: current binding, source, owner and group authority checks remain fresh.

Account-group capability maintenance probes certified account routes and existing
group relationships only. An unrelated discovery entry must not create a background
group connection or consume the connection budget reserved for ordinary delivery.
Private route rounds launch at most two probes concurrently and advance their
cursor for launched or deliberately deferred devices, including fresh discovery
skips; canceled unexamined routes retain their next turn.

Account maintenance, bounded local channel recovery, signed-control replay and
custody recovery are four futures owned by the same recovery task. A held maintenance peer exchange
cannot delay local
checkpoint/presentation progress or its mandatory Directory publication. The
maintenance owner retains one state and uses independent broadcast/watch receivers
and an owned next-work deadline; it never consumes local recovery or roster
Notify permits. Even an incomplete cycle suppresses unchanged ordinary wakes
until that deadline using scheduling observation rather than successful-cycle
acknowledgment. Fresh semantics and failed observations remain live; explicit
drivers and timer-disabled recovery preserve their separate progress contract.
Each bounded turn yields, and parent cancellation drops all four futures.
Custody retains its own next-work deadlines, one serial retry/recheck turn and
existing rotating cursors. A held history or fallback
exchange cannot prevent a healthy peer's exact durable-have report. Custody
uses the existing transport admission and peer deadlines; it adds no task,
queue or connection allowance.

When a missing sibling report encounters the local per-device socket limit
before sending its exact query, wait once for that device to release or return
a socket. The session pool bounds this wait to two seconds inside the existing
15-second peer deadline. Release all dial permits first. Repeat ordinary
authenticated admission only if the report is still missing and the same
certified sibling and endpoint are current. A second denial or a failed query
leaves recovery to the existing group backoff. Confirmed-holder rechecks and
replication keep their original admission rules.

During an ordinary recovery network turn, the
same parent polls its
existing local-work notification alongside the pinned network future. Each local
wake advances one bounded checkpoint/presentation turn and yields. The network
turn retains its original leases, cursors, ordering and deadlines. If local work
consumed a notification, replay one coalesced wake after the network turn completes
so queued network targets retain their next turn. No extra worker or queue owns
this local checkpoint progress. Selected public peer rounds retain their
three-peer, two-group bounds but own separately scheduled child tasks; each child
acquires the existing participant work permit before spawn. A synchronously busy
peer must not strand another selected peer on an available runtime worker.
First-applied progress cancels and joins the remaining rounds before the lane is
released. Parent cancellation aborts those children, while the participant work
drain retains their actual futures and captures through retirement. The custody
turn itself still adds no task or connection allowance.

Local channel recovery wakes on real input or its earliest retained deadline.
Plaintext, history and metadata each own a finite cursor and upper cut; draining
one lane must not restart an already-complete sibling lane. New input behind a
cut requests one later sweep. Settled repair waits five minutes; real storage
failures keep their retry deadline even when periodic repair is disabled.
Metadata readiness comes from source-checked index completion, never a read-only
cache miss. A successful retry after a failed read separately refreshes the UI
without creating another channel-recovery input.

Targeted and fallback member pulls share up to 256 transient transport failure
hints per node. A failed channel and device pair backs off for 3–60 seconds
on unchanged endpoints, network and privacy generations. Selection skips
cooling members before allocating the three peer slots. Successful exchange
clears the hint. Local capacity pressure and child cancellation leave no peer
failure evidence. The existing failed-group sweep owns retry opportunities. When only cooling
members remain, wake at the earliest retained route deadline. Skipping a
cooling route consumes neither a peer slot nor another failure backoff step.
A failed attempt still advances the sweep backoff.
Local dial pressure and whole-attempt timeouts use a separate delay in the
same table. Start at three seconds and double after consecutive deferrals
up to 60 seconds. An observed exchange outcome resets the local streak.
Retained group pulls and replay can defer before dialing when an ordinary
caller already waits or the shared pool has no reclaimable capacity.
A favorable check never replaces socket admission.
It does not renew an existing deadline, displace unexpired entries or change
a matching route's failure count. If all entries are protected, omit the hint.
Selection still rotates through other ready members. The session pool maps
host dial failures at the SDK boundary, including separate watch capacity.

The same recovery owner drains outbound signed control replay through finite
pages of at most 32 channel IDs. It rereads current eligibility and recipients
after metadata preparation. Each turn prepares and distributes at most one
pending group's controls; unvisited IDs retain their continuation. Acceptance,
departure, transfer and replica-policy
facts remain durable replay facts, never delivery acknowledgements. Completed
controls park for five-minute repair; semantic metadata, route, availability or
privacy changes retain prompt recovery. Identical heartbeats do not restart the
cut. Failed groups retry with three-to-sixty-second backoff without replaying
healthy groups or restarting settled history and metadata lanes. Departed groups
retain their outbound control route even though joined-group pulls exclude them.
Public explicit retry APIs remain available; the accept host starts no separate
ten-second global control scanner. The ordered index and failed-ID set retain
only IDs of existing channel states, with no payload or recipient snapshot cache.
Control and local-recovery futures share this parent task but remain independently
polled: waiting for a remote control exchange cannot gate local metadata or join
recovery. No worker or connection allowance is added. Independent subscriptions
include retained policy-maintenance changes. Participant scheduling deadlines are updated
even for unchanged observations, so a return after the continuity window at
the same endpoint retains recovery credit. During an active exchange, input observations
coalesce one follow-up without restarting transport.

When the shared control history allowance is exhausted, retain a single
full repair for changes confined to post-office routes. Use the earliest
observed budget release. A later address change cannot postpone it.
Keep member changes, metadata, network or policy changes, sibling
availability and incomplete change histories on their existing paths.
Every resumed sweep still checks live authority and current destinations.

The inbound listener runs as one separately scheduled, parent-owned child of the
accept-loop host. Synchronous maintenance in the parent's other branches cannot
prevent an available worker from polling inbound Noise authentication. Connection
limits, handshake deadlines and authorization remain unchanged. Parent cancellation
aborts the child; its participant work permit survives until the actual listener
future and captures are destroyed, and accepted connections retain their own
permits. Normal parent completion joins listener cancellation. Hosts retire and
drain participant work before closing or reopening stores. This scheduling seam
does not promise progress through a shared blocked journal or on a held single-worker
host; the actual maintenance-hold positive and single-worker negative regressions
retain that distinction.

New account-group creation gives invitation-target verification one twenty-second
deadline across the complete selected account set and its device routes. Every
required account must pass the existing authenticated binding and capability
checks before host authorization or durable group creation. Expiry rejects the
selection without creating a partial group or skipping an unavailable target.

Membership and key controls are signed authority. Invitations require normal acceptance; owners, transfers, removals and departures affect the projected authorized membership. A directory or relay cannot grant access. Historical recovery obeys invitation/key/visibility constraints and must not expose uninvited ancestry to a new participant.

Account-authorized groups grant membership and owner roles to accounts, not
individual devices. An accepted account's certified devices inherit its role
without owner interaction. The signed account authority commits grant lifetimes,
full device bindings and account-wide revocations. Account-root signatures cover
management controls and new-device inheritance proofs; device signatures and
certificates alone cannot substitute another encryption key. Pending account
invitations grant metadata visibility only, never sender keys or content.
Acceptance activates the account; removal revokes its entire grant lifetime,
including offline devices. Reinvitation requires a new grant and acceptance.
Concurrent revocations merge without restoring removed members and advance the
key epoch before further content is sent. Conflicting additions or owner transfers
require a fresh decision against current authority; they do not implicitly merge
stale owner snapshots.

Legacy device-only groups migrate through a new owner-authorized commitment.
Explicit kept-source consent or locally recorded group creation binds the owner
to the exact legacy root. Participant account bindings come from authenticated
Noise announcements pinned to the existing full device keys; a cached UDP hint
or an old account label cannot replace that proof. Legitimate adoption before
this new commitment can therefore merge devices into their current account.
Afterward its grant bindings remain immutable. Missing, conflicting or unsupported
evidence defers migration rather than inventing historical authority. After migration, an accepted same-account sibling can
provide signed group state and current receiving chains while the owner is
offline. Each device generates its own sending chain. Consumed keys and another
device's outgoing ratchet are never copied. Version 4 channel sync gates these
new controls; older envelopes receive an upgrade response before unknown kinds
are transferred. Group counts and composite avatars use the same accepted
account projection; pending invitations and duplicate devices do not add people.

Initial account migration preserves departures from the exact original legacy
membership and acceptance lifetimes. A cut produced after a known departure omits
that inactive accepted binding while retaining current invitation bindings. Old
signed initial cuts containing historical bindings remain readable: a validated
legacy departure from the original parent cut cannot silently restore that initial
account incarnation. Another original certified member of the same account keeps
it accepted until that original cohort has departed; later inheritance does not
extend the initial cohort. Fresh accepted invitations create a different grant
incarnation and are not revoked by an old departure.

Structural replay retains signed grant rows so unrelated valid owner controls do
not disappear. Permission, administration, content export and key recipients use
the effective membership view. Transfer to a closed initial member cannot create
an ownerless valid authority. Epoch accounting deduplicates physical lifetime
forks, records which departures the initial ancestor cut already counted, and
avoids counting an overlapping modern revocation twice. It remains monotonic when
new evidence or a fresh grant arrives.

Negative group-state proofs preserve the exact departed source lifetime and the
complete closure cut, including the initial authority and all required original
departures. A source omitted from the initial cut can retain its earlier cleanup
provenance only within that same initial incarnation; newer grant history blocks
that fallback. Later unrelated controls remain current without being appended to
a misleading post-departure proof. Existing proof bounds remain unchanged: when a
complete proof cannot fit, publish explicit unavailability instead of retaining
stale positive metadata or granting authority from incomplete evidence.

The desktop reuses one unresolved account Leave intent per group across dialog
remounts and navigation. Reopening the member list must not mint a second Leave.
A format rejection before journal admission is a definite input rejection, not
an unconfirmed operation requiring endless status reads. Genuine IPC or journal
uncertainty retains the original ID and does not imply cancellation or departure.
Status observation has bounded waits even when a native cancellation remains
outstanding; the original mutation still owns its result.

Before an owner-authorized format migration, account departure coordinates the
original physical member devices through the mandatory private document lane.
One durable parent operation freezes the verified account-bound membership
lifetimes. Each original member signs its own existing empty departure control;
a new sibling cannot sign that event, and the owner need not be online. The
parent completes only when every frozen leg has a verified terminal result.
Internal child operations are absent from the public operation list and ordinary
operation documents. A separately negotiated child-document capability keeps
older clients on the unchanged operation and public-event formats. Offline or
older original devices keep the parent pending until they return or upgrade.
Once any departure commits, cancellation cannot undo it; remaining work rolls
forward against the same frozen lifetimes and never targets a later invitation.
Mandatory document workers retain interrupted pages in the queue until their
retry deadline. Other ready peers may proceed, and the exact queued deadline
wakes the runner; a pending page must not create repeated maintenance turns
before it is due. Optional history and favorites retain independent scheduling.
One admitted local-maintenance turn runs on the blocking pool independently of
this document scheduler. Notifications received during that turn retain one
follow-up; completing a no-op turn alone does not schedule another. The actual
blocking closure owns its runtime retirement permit through cancellation, so
shutdown cannot reopen stores before that work retires. Source execution and
signed publication retain their existing durable order. Source turns and remote
executor selection use the journal's ordered nonterminal IDs. Recompute remote
priorities after waits when the mandatory control lane needs them. Publication
and file-copy recovery still include eligible terminal records. Ordinary and legacy
operation-document publishers share a feature-owned per-Node unit guard. Each
group pass acquires it before projection capture and retains it through the
signed store merge, so an older snapshot cannot overwrite a newer published
head at a higher revision. Callers enter without journal, document, membership
or delivery guards; the publication gate never spans network work. Its unit
poison can be recovered because it owns no payload; journal and store poison
retain their own failure policy. Invitation asset preparation remains outside
this gate; its durable local commit and publication use the blocking pool.
Exact-source fanout
refresh finishes inside its existing worker before public distribution. A failed
refresh defers the same durable fanout revision. Shared journal and store guards
still serialize work that requires the same authority; scheduling independence
does not bypass those guards or promise progress through a blocked journal.
Explicit attachment selection remains a bounded, read-only rotating scan. Its
completed batch rechecks current worker capacity, active identities and retry
deadlines before reservation. Skipped jobs remain in the durable journal for an
ordinary wake, completion or repair turn; a retained same-peer batch cannot pin
later peers. This adds neither network workers nor another durable work queue.

Reading a pending operation's unchanged status retains its retry nonce and does
not wake all-peer reconciliation. Only advancing the existing one-second query
retry gate emits that wake; admission and cancellation keep their own immediate
notifications. UI polling must not become an unbounded synchronization producer.

Normal and legacy operation publishers each select at most 128 retained groups
per turn. When more remain, each turn includes the 64 most recently changed groups
and rotates through the next 64 stable group keys with an independent cursor for
each publisher. Retained terminal history therefore cannot permanently displace
older pending requests or recovery heads. Cursors advance before document writes,
reset on reopen and never change durable journal state. Selection releases the
journal guard before publication; existing limits of 4,096 operation-document keys
and 32 MiB of live operation data still bound successful writes. Fair selection
does not evict retained authority or guarantee publication into a full store.

Same-account group inventory is independent of that authority upgrade. Certified
devices exchange bounded, versioned descriptive references through the existing
private account-document session, including legacy groups currently held by only
one of their devices. This metadata follows the mandatory account-directory
contract even when optional personal-data categories are off. Other document
domains retain their own policies; unsupported inventory exchange must neither
disable supported older domains nor leave an immediate retry loop.

References merge by exact group ID, never by name. A device publishes observations
from its actually authorized local group state, not from references received from
another device. Prior account documents are never reassigned after adoption;
current legacy device membership and modern account binding remain separate
eligibility rules. A local absence is not evidence of global deletion. Source
retractions and later observations retain their version ordering, and one source
cannot erase another source's valid reference.
Signed directory acknowledgements retain exact evaluated source heads. Compatible
observations do not acknowledge each other's acknowledgement-only revisions;
unchanged public control cuts therefore reach a publication fixed point. An
incompatible or unavailable observation still requires its exact signed head to
be acknowledged after evaluating its public cut. A stale acknowledgement cannot
suppress a later independent source observation. Reference-only devices never
publish borrowed observations or acknowledgements.

Authoritative local state wins over descriptive references. Borrowed member facts
are display data: they cannot enter the ChannelBook, establish network account
bindings, grant membership, install keys, enable sends or authorize management.
A reference-only group remains read-only until validated authority is available.
No additional plaintext history store or history-wire version is introduced.
Member display facts are capped at 256 per source snapshot, retaining its owner
and observer. In modern groups the inventory owner device is the lowest user ID
among accepted devices bound by the validated projection to the current owner
account. This descriptive representative changes with account ownership without
rewriting the historical legacy owner device, membership grants or authority.
Missing accepted owner-account representation defers publication rather than
inventing a binding. Legacy inventory retains its actual owner device.
The snapshot carries the full accepted-account count and an explicit
roster-completeness flag; consumers must identify a partial roster rather than
presenting it as every member. Source status flags describe that device's observed
group state and do not establish account-wide authority or departure.
Descriptive labels normalize control characters and bound UTF-8 text with a
visible ellipsis or ID fallback. Invalid display text must not suppress a group
entry, and this projection never renames its authoritative local group.

Account-operation message fanout carries the committed public event ID into the
existing bounded group distribution owner. That same round requests durable-have
proofs from recipients and eligible custody relays; synchronizing event bytes alone
cannot count as confirmation. Own-account siblings remain excluded from external
member-copy counts, and full control distribution still reaches every routed member.
The derived operation index is rebuilt on restart, allowing the latest retained
source message to obtain missing confirmation after an upgrade without resending a
new logical message. This evidence establishes custody, not delivery or reading.

Small groups retain direct fanout. Text/sticker distribution in larger groups seeds a bounded subset and relies on authorized member recovery; membership/key controls retain their broader bounded fanout. File manifests have their own fanout behavior and must not inherit a text-only optimization without an explicit retention/recovery design.

For an accepted group message, poll one eligible relay publication path
alongside the bounded direct batch. Give the publisher its first poll before
direct attempts can occupy both reserved send slots. This ordering grants no
dedicated socket. Keep both futures under the same owner and wait for both
outcomes without delaying publication of either proof. Apply the same overlap
to all-member distribution with an exact message to confirm. For local
account-group text and stickers the operation journal keeps at most 128
in-memory hints. A newly accepted local executor request qualifies only its
own committed primary event. Consume the hint once and stop admitting new
priority dials 15 seconds after acceptance. The hint cannot authorize a send.
Replay, duplicate requests and subsequent attempts use ordinary capacity.
Preserve control-only and attachment ordering.

Channel send acceptance returns the exact locally committed event ID before
network fanout completes. “Sending” describes local acceptance only. Authenticated
member custody and post-office custody update independently, so a stalled peer or
optional relay cannot leave an already accepted message pending in the composer.
A post-office copy requires a positive durable-have response for the exact opaque
wrapper, not successful sync alone. Its historical confirmation is stored apart
from member identities in the existing custody journal. Relay copies do not satisfy
member-replication targets or imply that recipients have received or read content.

Channel file offers reach directly routed members before optional relay custody.
For automatic inline images, direct chunk fanout follows that offer before any
relay replication is awaited. A stalled custody path must not strand a reachable
receiver with a file offer but no image bytes. Other attachments retain signed
receive-consent requirements for direct pushes and local installation; encrypted
post-office custody can precede approval as described below.

A source's local image preview does not complete channel delivery. Channel media
with other members retains its original signed chunks under the same 64 MiB,
newest-first budget as channel attachments. Sources retain these chunks even
when their sharing preference is off; that preference continues to deny inbound
recovery. Sharing receivers can retain channel media as bounded replicas too.
An incoming fingerprint probe must not reclaim the source bytes before the next
chunk-page request. Media in a channel with no other members can still reclaim
transient chunks after its durable local copy is verified.

### Ordinary file custody

See the [attachment transfer architecture](architecture/attachment-transfer.md) for the
end-to-end behavior shared by both modes and their payload-specific implementations.

The durable download queue owns receive consent, bounded work admission and
exact-revision completion for both attachment modes. One offer decision
commits its ticket and advances a matching scan generation atomically,
preserving the cursor and completion flag. A missed preference change
still requires discovery. One transaction checks the account owner,
reads current policy, advances at most one policy page and captures the next
demand ticket before rotating a contested page. Rotation and discovery
reserve contiguous ticket ranges. Workers check current consent after the
transaction and acknowledge only the selected revision. A fresh eligible small
download can yield one bulk attempt per running pass. Cancellation preserves
the bulk ticket and durable checkpoints. Actual file workers hold their
runtime admission until they retire. The native and signed readers own
framing, storage and resume evidence. Immediate and
background private sends use the same exact-device and eligible-relay route
selection. Optional capacity previews affect route choice when an alternate
exists. The selected relay applies its payload-specific write admission.

A durable manifest can be visible to a second connection before the receiver
has opened the offer. For an encrypted copy to the sender's own account or a
plain TCP transfer, the first pending answer without a signed decision permits
one earlier consent query. The [delivery scheduler](../crates/mesh-talk-core/src/node/delivery_runtime.rs)
uses its existing 500 ms tick. A repeated pending answer or an explicit
decision keeps the ordinary 30-second fallback. Each attempt checks the exact
destination and current permission. The copy cannot confirm delivery to a
different account.

Signed payload capacity estimates share the same per-record allowance, with
receiver-specific write margin applied separately. Incoming private completion
controls and subsequent completion queries use the same manifest-bound proof
selection. Attachment progress and save readiness share the retained-byte
observation while leaving each payload reader in charge of its durable evidence.

Select the signed download source during the queue's consent scan. Use the
lowest eligible manifest event ID across equivalent offers for routing.
After dialing, repeat the full decision and use the first exact sender
match in offer order for identity exchange. An eligible replica without
a matching offer skips that exchange. A pending offer or a read failure
blocks the attempt even after a match. Check again before chunk admission.

Direct attachment recovery assigns bounded, disjoint signed sequence attempts
or plaintext range pages to authorized device sources. An exact response must match the requested file,
signed author and sequence before normal event admission. A relay continues to
serve opaque mailbox bodies by their outer IDs. When one of those bodies adds
a retained attachment block, it wakes the direct recovery owner, which checks
the same durable log before issuing further requests. Competing relays defer an
already active mailbox-body request without consuming its cursor. A direct
request and an opaque mailbox request can overlap before the inner event is
identified. A bounded runtime hint can avoid fetching the exact wrapper after
the inner chunk is durably retained on a direct route. The mailbox still
requires exact outer identity and current local retention. Durable admission
preserves one retained inner record.

The group-file retry turn admits up to two recipient jobs and shares the
existing two relay connection slots across them. A stalled relay handshake
for one admitted recipient does not prevent the other recipient from starting.
The turn advances its cursor at admission and preserves both launch deadlines
if it is cancelled. A successful candidate settles the exact captured request
without waiting for other relays. Candidates share a bounded per-recipient turn
scaled to the manifest and capped at one minute, with separate encrypted
mailbox step deadlines. Route setup may overlap, with one payload publisher
per recipient job. The owner cancels other candidates once a relay confirms
custody and retains the existing authorization and retry checks.

The group-file retry owner distinguishes paid bounded preparation from an
unavailable dependency. A stale checkpoint preserves the launch backoff;
preparation advances through its existing four-view owner. Waiting is registered
before probing to retain concurrent completion hints. Canonical publication and
finished preparation wake matching channel/full-recipient jobs after releasing
source/cache guards; each subsequent attempt still checks current membership,
retained offer, consent and runtime authority. Ready observations alone do not
renew work. These scheduling fields remain runtime metadata, not custody proof.

An admitted file transfer continues its next exchange on worker completion.
Only a change to shared delivery work needs to wake the durable queue scanner.
Private transfer progress and private consent changes wake the file observers.
Group-file discovery has its own change subscription so these updates preserve
the completed historical scan. Signed group consent and shared file changes
continue to wake group delivery. Read receipts, drafts, decoration, device labels
and channel custody witnesses do not invalidate completed group-file discovery.
Group control and unclassified document changes still invalidate it.
A private manifest can skip group-offer body
validation when its parent has neither a local channel checkpoint nor retained
membership events. Raw membership can precede a checkpoint and still requires
the normal group history readiness check.

Historical group-file refill pages through transcript metadata by ordinal. It
selects locally authored file IDs without loading card bodies, and advances past
other senders even when a page has no candidates. These IDs only identify work.
Admission skips recipients already queued or durably settled. Before preparing group authority for a remaining
recipient, it checks that the signed chunk source is still retained. The
transfer owner rechecks live entitlement before exporting any payload.

A failed retained authorization preparation is dependency-blocked, not productive
continuation. Its existing view retains a nonrenewing five-minute repair deadline;
other unfinished scopes remain eligible. Matching checkpoint publication clears
the hold through the same view owner after releasing source guards. Queued jobs
and discovery retain that deadline instead of resetting a short retry. Expiry
permits a fresh attempt; successful preparation, current authorization and stale
source retirement keep their existing checks. No failure hold grants custody or
acknowledges delivery.

Private-file relay custody likewise parks its exact file/destination scheduling
hint for at most five minutes. Relevant recipient or chosen-relay availability,
identity/route/role changes and policy/network changes wake fresh admission;
ordinary heartbeats and unrelated peers do not. The observation is captured
before work and rechecked at completion, retaining changes received before a
waiter exists. A receiver becoming available at the same endpoint must progress
without waiting for repair. Silent relay data loss is discovered by the fixed
five-minute fallback, rather than a ten-second full reconciliation cycle.
A signed file decision wakes delivery on commit. The sender checks a parked
consent hold once per file-change generation and retries a query-only peer after
30 seconds. A PlainTcp offer can reach the peer before it opens the manifest.
If the signed query returns no control and the fallback first records Pending
for that active destination, allow one recheck after 500 ms on the existing
delivery loop. Subsequent Pending replies, signed decisions and legacy reconnects
keep the normal interval. Only Accepted permits payload transfer.
No hold retains a socket, payload or
permission grant, renews itself on observation, or confirms recipient delivery.

Private and group file sends can deposit recipient-encrypted chunk wrappers in
eligible post offices before a recipient comes online or approves the offer.
This is custody of ciphertext, not recipient delivery or permission to install
file contents. A retained card alone does not prove chunk custody. Existing
post-office capacity, retention, federation trust and relay direction policy
still apply. The source must remain available until the needed encrypted chunks
have actually reached a surviving eligible post office; there is no guarantee
for a source that disappears before custody succeeds.

Direct chunk pushes and the recipient's durable log admission still require the
exact local receive decision. An opaque drain defers unapproved or otherwise
denied wrappers only for that operation, allowing unrelated wrappers to advance;
after approval a later drain retries the same immutable chunks. Refusal stops
new deposits once observed, but does not promise deletion of ciphertext already
held elsewhere. The recipient continues to enforce its own current decision.

Group consent uses the existing signed, pairwise encrypted mailbox controls,
bound to an exact retained manifest and each recipient device independently.
Current signed membership, invitation visibility, account binding, expiry,
recall and local erasure remain authoritative. Sharing a group never grants
private-DM consent or history access. Incoming group files reserve the existing
verified-save completion evidence when the author's certified proof is known;
otherwise valid group-history cards remain visible and proof reservation retries
when that proof becomes available. Relay custody never substitutes for a saved,
integrity-checked recipient completion.

`node/group_file_delivery.rs` owns outgoing custody under the participant runtime.
Receive/download/media repair and outgoing custody use independently paced
producers with separate retained notifications and retry clocks. Outgoing queue
admission or authorization preparation must not restart a blocked receive scan
or chunk download. Both observe meaningful network, route, availability and group
changes; outgoing custody also observes committed file changes. Existing gates,
transport limits and participant stop/join ownership remain authoritative. The
public one-shot `pull_pending_files` API still performs both directions.
Outgoing custody shares two relay exchange slots across at most two recipient
jobs. While one job uses a relay, another job can try a different eligible relay.
Custody eligibility requires retained signed ciphertext chunks and the original
self-authored final chunk header. UI progress and export may instead use a managed
plaintext copy after ciphertext reclamation; that local availability must never
authorize a network dispatch. Missing ciphertext leaves the offer unsettled and
waits for a valid source and the existing source-change/receiver-demand queue or
bounded repair, without repeatedly verifying managed-export proofs. Restoring the
original signed chunks can make the same retained offer eligible again.
When a signed group completion returns, the sender compares the manifest chunk
count and claimed final ID with the retained file scope in clock/ID order.
This check uses the conversation count and an indexed tail lookup without reading
chunk bodies, including when custody replays the same control.
Its active index holds at most 10,000 jobs;
bounded rotating scans of durable source rows refill it, including pre-upgrade
sends and restarts. A pass launches at most two recipient jobs and races at most
two relay exchanges at once under the existing whole-file deadline. Rotation
advances at launch and failed paths do not pin later recipients. A completed
upload followed by actual durable final-chunk HAVE settles that custody dispatch.
The file-book owner persists the exact retained offer, full recipient signing and
key-agreement identity, and captured receiver request token before removing its
matching active job. Historical scans and relay eviction do not recreate the
same dispatch. This records past acceptance, without asserting present custody,
recipient delivery or verified local save. The scheduling row cascades with its
retained offer; reads and identical settlements perform no writes, and a failed
commit retains the existing retry. An older completion cannot remove a newer
receiver request queued during its upload.

A fresh signed Accepted control without completion requests another bounded
custody dispatch. Receiver publication qualifies reuse with the effective
per-file explicit-action sequence, using a versioned local marker; repeating an
explicit approval refreshes that file's control, while unrelated file actions and
unchanged polls/restarts preserve it. Current policy is still recomputed and its
global generation separately fences atomic publication. The direct missing-file
download owner remains independent and can resume an already Accepted download
without another approval. A post office provides bounded store-and-forward
storage: after eviction, historical files wait for receiver demand or an
available direct source instead of perpetual sender-owned replenishment. This
intentionally gives up unsolicited periodic re-deposits as an offline recovery
opportunity; it does not claim equivalent offline availability after eviction.

The active index contains outgoing group files, not historical private consent
controls. Due jobs and unfinished authorization preparation retain the producer's
short cadence.
Network failures and unavailable routes back off from three to sixty seconds;
launch reserves a deadline before any await, and completed attempts measure their
delay from completion. The outgoing producer retains the earliest future retry
wake. Cooling jobs perform no repeated offer authorization. Completed discovery
rests for five minutes only while FILES revisions and its semantic scheduling
input remain unchanged: group/identity/privacy projection, sharing pause state,
file-change observations and attachment-policy generation. Changes reopen
discovery immediately; pre/post comparisons prevent a completed page from
acknowledging a concurrent change. Ordinary appends preserve unfinished ordinal
scans; destructive rewrites restart them. Sparse repair still revisits eligibility
changes without a new file row. A stale-checkpoint discovery failure keeps a
separate three-second source-bound wait, never an EOF acknowledgment. Actual
checkpoint and completed authorization preparation share a readiness publisher
for discovery and matching jobs. It retains one notification after releasing
owner guards, including before a job or failed-discovery waiter is registered.
A readiness revision prevents a racing failed probe from reinstalling the wait. Finite registered preparation
retains prompt continuation and never acquires the blocked-discovery hold. Expired
waits are consumed before source reads so a storage error cannot retain a zero
retry deadline. Fresh
receiver requests enqueue bounded metadata work after their own ledger commit;
active-queue overflow retains a rescan which an older EOF cannot overwrite.
Failed preparation, failed scans
and full capacity retain unfinished work while independent queued jobs advance.
Successful unchanged pull reconciliation also uses a five-minute repair deadline;
changed route or policy inputs still admit work immediately. These quiet deadlines
are scheduling hints, never custody leases or recipient-delivery evidence. Actual
page progress, unfinished preparation and failed exchanges retain their existing
continuation, cancellation and retry contracts.
Payload pages recheck
current authority, refusal, relay role and managed runtime I/O admission.

One admitted group retry owns a shared immutable offer descriptor until its
future completes or is cancelled. It hydrates and validates the manifest once,
then borrows that descriptor across its live authorization callbacks; it does
not retain payloads in queued or cooling jobs. A received-row rewrite invalidates
the descriptor. Every callback still checks retained source metadata, current
expiry, erasure, recall, suppression, visibility, peer/account binding, signed
group membership, consent, file progress and outgoing entitlement. Source
removal or changed authority therefore stops the same attempt without waiting
for the next retry.

One synchronous consent decision also shares its exact retained manifest rather
than reading and verifying the same body again. Indexed repository reads already
authenticate the body; legacy encrypted-log reads retain explicit verification.
Reuse still checks current retained visibility and propagates read failures after
completion reservation. An identical already-durable file card reuses its
validated immutable certificate, while erasure/conflict checks and any pending
outbox durability retry remain active. Neither optimization caches permission.

Exact outgoing entitlement retains at most four heavy recipient/channel views.
Pending finite preparation advances through admission and periodic retry turns;
only ready views may be evicted. Refill skips already queued keys without
preventing the rotating retry owner from checking their current authority.
Orphan preparation finishes or retires through this same owner before idle
cadence resumes. Each of the bounded jobs can retain one selected-manifest
qualification shared by its retry clones. Only a fresh, nonmissing, identical
history/authority stamp permits reuse. Missing or changed versions prepare and
check exact membership again; only a positive selection with matching before
and after versions publishes a qualification. Current offer, membership, bytes,
consent and exact remote custody remain independently checked on every use.

Recipient consent discovery rotates through eight retained offers per mailbox
exchange. Its cursor is a replay hint, not proof of consent or delivery. The
existing file-consent owner retains at most 512 peer cursors in memory. Each
resident peer's first changed page is checkpointed immediately, so repeated
short restarts advance; subsequent changed checkpoints are coalesced to at most
once per 30 seconds. Eviction or restart can replay pages from the last durable
hint. Every turn still validates the current source, account incarnation and
durable cursor. A required checkpoint failure retains the previous progress;
an independent writer's newer durable cursor supersedes the runtime hint.
For the same profile and account incarnation, a revision-checked short first
page can share the cursor guard when empty or ending at the current position.
Any movement still requires independent validation before advancing.
Decisions and completion remain freshly selected before sending signed controls.
Repeated selected consent reads reuse intrinsic signature verification through a
store-owned positive memo capped at 1,024 entries. Its key hashes the complete
bounded serialized control, including its signature; a claimed event ID alone
never qualifies reuse. Each read still checks the current source barrier and
account owner, selects the actual SQL row, decodes it and compares the requested
manifest and recipient. The memo retains only verified Decision values, not event
bodies or authorization snapshots. Eviction requires verification again; failed
verification is not cached, and successful owner recapture clears the memo.
Outgoing reuse compares that verified value with the complete freshly computed
Decision and current durable policy generation under their existing guards.
Verify a new control once before opening the write transaction. The transaction
rechecks the current owner and policy generation and writes that same immutable
event. Derive the queue entry from the prepared decision. Before sending, select
the current offer again and require the exact event ID.

This worker deposits the original sender's retained chunks. Existing authorized
sharing-member recovery still works over reachable application routes; it does
not promise relay-only recovery from a third-party replica when the original
sender disappeared before depositing the file. No wire, encrypted record layout,
manifest identity or chunk cryptography changes are required. Both endpoint
clients need the updated behavior; existing opaque post offices are reused.

Each accepted member controls **Share a copy**. A receiver can obtain its own authorized events while declining to serve retained history. Recovery automatically selects accepted sharing members from signed group state; users need not inspect individual members or grant separate DM permissions. Lower-frequency reconciliation still checks known non-sharing members so a later sharing change can be learned. The serving peer always enforces current authority and sharing preference.

A local capacity deferral may advance an already scheduled failed-group
sweep to the earliest affected member deadline. Keep the existing per-route
pause, remote failure history and independent full-repair deadline. The
hint expires after one scheduling decision. A timeout or remote failure
alone cannot request this earlier turn.

Newly validated messages and projected group-info changes coalesce targeted recovery work. Duplicate processing and empty rounds remain quiet. Recovery bounds concurrent groups and peer exchanges, so a stalled peer does not delay a healthy source in the same batch. Identity/channel-specific rotation distributes peer selection. Failed group pulls use capped exponential backoff with jitter. Early retries visit the failed groups and keep a separate peer rotation. Healthy groups retain their five-minute repair deadline and discovery changes wake the full sweep immediately. Custody and failed plaintext retain their own retry schedules. Source-revision preparation resumes through the existing bounded work and coalesced wake; it does not count as a persistence failure. Actual I/O, database and encrypted-storage failures retain their catch-up provenance and capped exponential plaintext retry schedule.

Channel plaintext recovery requires retained signed membership controls or a prior
known-local group checkpoint before preparing canonical order. This is scheduling
evidence, never membership authority. Ordinary DM rows and stale dirty/runtime
entries do not classify a group. Negative demand cleanup holds the source guard,
so later membership admission cannot lose its continuation. Existing incomplete
group work and membership arriving after ordinary rows remain retryable.

The account-document store may retain intrinsically validated decoded group
inventory and group-control heads for a shared total of at most 128 records and
2 MiB of conservative logical charge. Head accounting includes nested decoded
allocations; the inventory estimate is not a separate allowance for heads.
An access decision obtains readable control heads and the completeness of
the same set in one pass under the document guard. Any unreadable row keeps
the decision unresolved, including rows later excluded by binding checks.
Every lookup still reads and integrity-checks the durable blob before comparing
complete signed metadata. Missing or corrupt data cannot reuse a cached result.
Replacement and tombstones invalidate the matching entry only after durable
commit; oversized records remain uncached. Live account binding and permission
checks run on every query. Receipt-derived local publication frontiers are attached
to an owned head on each read and never retained in this memo. This cache never
supplies current membership authority.

The desktop's channel-copy status query admits at most 256 message IDs. The core
derives both counts from one held-peer lookup and one read per positive
signed witness for each eligible row. Up to 32 observations on one row can
share a media locator lookup. Resolve the live key before reading each blob
and verify its size and hash. Missing, ambiguous or stale locators retain
exact lookup. An unreadable relay leaves the
post-office count unknown. A positive member count can still stand, while
a zero with unreadable evidence remains unknown. Repeated IDs take fresh
observations. The core may reuse intrinsic device
certificate verification within that request, retaining at most 256 complete
fixed-size certificate keys. The request drops this state on completion or error;
it does not persist permission decisions. Each observation still reads its current
document and checks current holder binding, tombstones, membership and replica
policy. Unknown counts remain distinct from confirmed zero, and own-account
copies and post-office copies remain separate from member-copy targets.

During private account document open, authenticate every metadata row.
Multiple custody observations can reference a single content-addressed
blob. Reuse a successful integrity read only for its exact hash and length
within that open. Retain at most 256 such pairs, discard them before the
store becomes available, and mark each failed key incomplete independently.
This never certifies a live holder, permission or delivery.

Each bounded 128-row custody repair turn shares the same intrinsic verifier
across its count and missing-principal decisions. The turn retains the same
256-key cap and fresh per-row authority checks; no verification memo survives
the turn or substitutes for reading the current witness.

The local held-peer index can supply 16 keys per read during member repair.
The custody mutex protects selection and each later revision comparison.
A changed revision or more than 256 held rows requires exact reads. No guard
spans a signed document lookup or a network wait. A failed page read cannot
advance its first key or certify a quiet sweep.

An unchanged unsuccessful custody exchange or missing-report attempt retains a
per-group runtime retry deadline with capped three-to-300-second backoff. Ready
groups and unfinished local pages bypass deferred groups; once all remaining
work is deferred, the owner sleeps until the earliest deadline. Meaningful input
generations invalidate old waits without resetting fair history positions.
Waiting never establishes a completed sweep, custody, delivery or permission.
Member repair observes live endpoint and lease changes for ordinary devices.
Changes only to the live paths of an existing post office leave these waits
intact. Signed metadata, private route changes and policy observations remain
independent. Control publication still observes post-office paths.

Signed name, owner, membership, invitation and sharing changes also publish bounded local group invalidations. The desktop forwards them only under the originating runtime authority. The frontend coalesces bursts, refreshes affected member details with at most four concurrent queries, and updates the open group's name, owner and members together with its avatar cache. Failed queries preserve the last successful details. A five-minute modern-host metadata fallback and foreground activation repair missed events; older hosts retain compatibility polling; event-buffer lag requests a full reconciliation. Presence leases and delivery status retain their separate timing contracts. Contact aliases are private account preferences; they synchronize between certified devices without changing public nicknames or membership authority.

```mermaid
flowchart LR
  subgraph X[LAN X]
    A[Sender A] --> B[Sharing member B]
  end
  subgraph Y[LAN Y]
    C[Sharing member C] --> D[Sharing member D]
  end
  subgraph Z[LAN Z]
    E[Sharing member E] --> F[Member F]
  end
  B -- Tailscale --> C
  D -- Tailscale --> E
```

If all six are accepted members with the needed keys, B can serve A's retained event to C, then C/D/E propagate it to F. A need not know F's endpoint. Every adjacent edge must exist, and each serving holder must retain and share the event. If the sole holder disappears before the next hop copies it, progress waits. These intermediaries are authorized readers, unlike opaque relays. Presence rosters do not automatically flood along this chain.

Replica custody counts and exact-have checks are historical copy evidence. They are not a lease guaranteeing a holder will remain online forever, a human read receipt, or proof that every group destination received the event.

Text and file-message records use that same exact-event evidence. Images,
stickers and attachments confirm their retained manifest record independently
of chunk transfer; the UI explains that record custody is not complete file-byte
availability. Accepted file fanout carries its exact manifest ID to member and
post-office confirmation. The existing 128-record cursor includes both kinds:
each covering kind range reads at most the remaining page budget before their
ordered merge, without loading bodies or adding an index, queue or timer.

Message-confirming fanout preserves the actual synchronization error for the
existing coalesced group-control retry owner. An authenticated connection that
closes, a stale source, capacity deferral or an incomplete round is not a successful
fanout. A `NoProgress` result or local `Store(StaleCursor)` can coexist with
possession of the selected message:
retire the failed connection and reception admission, then make one independent
exact-have check over a usable pinned connection inside the original peer deadline.
Never continue the partially consumed protocol connection after an error.
A positive exact answer updates member-copy evidence without declaring all
group controls synchronized. The same bounded per-group revision remains subject
to its existing one-to-300-second failure backoff; no per-message retry queue is
added. A negative or unavailable answer cannot produce a confirmed copy.

Linked devices share the sender account's copy observations through the existing
certified private account-document channel. Versioned records bind each claim to
its exact channel, event and holder, including negative rechecks. They carry an
account device's attestation of its authenticated check; they do not introduce
holder-signed delivery receipts. Later confirmations and revocations reconcile
independently of the immutable message-history digest. Local legacy observations
migrate automatically without replacing newer shared revisions.

When initial copy confirmation fails, the existing recovery slot may query a
currently certified account sibling for the exact retained event if that turn
did not attempt external replication. When both kinds of work remain pending
for the same message, successive scan cycles alternate their priority. Peer
rotation advances independently of that alternation, so an unavailable external
route cannot indefinitely suppress the sibling report or skip alternate peers.
This retains one exchange in the existing slot and the original time budgets.
The report reuses the authenticated read-only
durable-have exchange, including for siblings without a physical group grant;
it neither transfers the original nor grants membership. An honest negative
report is sufficient for synchronized known-zero status. History plaintext alone
is not proof that the sibling retains the original encrypted event.

A logical account owner or member with an associated own-account history row
may display zero from signed negative observations only when no positive claim
remains after journal reconciliation. Without the public membership information
needed to qualify positive external holders, that positive count remains unknown.
The report query uses the existing recovery clock and slot, and stops after an
authenticated report rather than repeatedly polling account-only history caches.

The displayed member-copy count deduplicates accepted external member accounts
and excludes the sender's entire account. Own-device synchronization and opaque
post-office custody remain separate facts. A device missing status data displays
an unavailable state; it must not invent a zero-copy claim or a positive check.
Unsupported optional custody exchange must leave older supported account-data
domains usable. History synchronization policy also governs this private domain.
Post-office observations remain a separate historical aggregate: one missing
recipient wrapper or a connection timeout cannot retract another wrapper's
confirmed copy at the same office. Unsupported custody exchange is exposed as
requiring an upgrade, even while the older supported domains continue.

### Device-local reception source

[Reception source](glossary.md#acceptance-and-delivery) names the authenticated
application peer at the first retained ingress, independently of live versus
catch-up timing. The message footer distinguishes the sender account, another
member, a post office and a linked device. A routed connection pinned to a member
remains a member/sender source even when a network proxy carries its bytes.
This observation does not describe the complete forwarding chain, establish
custody at the source today, or identify the source of downloaded attachment bytes.

The ordinary guarded receive owner records this small observation in the same
SQL transaction as a newly accepted message or file offer. Rejected events and
duplicates cannot create or replace it. Uninvited ancestry records an origin only
when the authorized batch commits. Sender classification uses exact device
identity or a verified common account; infrastructure and linked-device roles
remain separate. Optional historical imports carry no invented ingress evidence.

Pending observations reference retained encrypted events and cascade on event
reclamation. First plaintext reception moves the observation to an account-fenced
transcript child in its existing transaction; erasure cascades with that row.
An account DM's validated canonical-conversation projection retains the exact
signed event identity across this move. Existing messages without evidence show
an unknown source, and private history sync does not copy another device's source.
Reopen, duplicate alias and missing-source handling preserve the first observation.
Native history resolves the complete validated alias bundle and owns its source,
including unknown. Frontend receipt times describe only locally observed entries.
Neither this timing nor cached messages can override the projection or supply a
missing source, even when a later receipt uses the canonical logical-message ID.
Plaintext-only transcript reception without raw ingress evidence remains valid:
it leaves the source unknown without requiring a raw-event repository.

Reads are bounded metadata lookups on selected history/receipt rows. There is no
new background loop, timer, retained body or network request. Startup performs
only optional schema validation/creation; accepted traffic performs constant-size
metadata work, and completed traffic returns to the existing idle state.

### Cost-aware group attachment sharing

The desktop starts with unknown network cost before participant producers run.
Unknown or restricted cost pauses export of other devices' retained group file
chunks. Group text, controls and file offers remain available; the original
author can still send its own file chunks. Certified same-account synchronization
keeps its independent category policy. Receive consent is unchanged. The saved
signed **Share a copy** preference and local retention/expiry rules never change
because of this temporary restriction. The members dialog exposes only this
device's cost status, with an authenticated temporary exception for all its groups.
The exception expires when the observed cost class changes or the runtime ends;
refreshing an unchanged class does not revoke it. It cannot enable sharing that
the member has explicitly disabled or override conversation authority.

This policy applies to attachment copies of every size rather than an arbitrary
large-file threshold. It defines no daily byte allowance or upload-rate limit.
A later optional cumulative budget must define its traffic and local-user/device
scope, persist usage, reserve concurrent sends, and keep network exceptions
independent from budget exceptions. Storage budgets never stand in for uploaded
bytes; limited payload export must preserve actual possession inventories.

`node/network_cost.rs` owns effective file-serving policy; the desktop
`network_cost/` adapter supplies observations. macOS uses Network.framework path
updates for expensive/Low Data Mode flags. Windows subscribes to native network
status changes and re-queries connection cost, roaming, limits and background
restrictions. Linux subscribes to NetworkManager's Metered property and service
owner changes, including invalidations and guessed states. Each observer has one
serial current-state query owner; event bursts coalesce, an event during a query
retains one subsequent query, and a five-minute repair uses fresh provider data.
Linux queries remain bounded to one second. Failed observation or registration
produces unknown and retains bounded recovery; a stale unrestricted result cannot
stand in for a failed current observation. The runtime owns cancellation and drops
native registrations and signal streams at retirement. SDK,
CLI and integration hosts preserve unrestricted compatibility defaults unless
they supply an initial/current observation. The additive
`start_configured_guarded_with_network_cost_observed` constructor applies initial
cost before launch; existing constructor signatures and `RuntimeNetworkOptions`
fields remain compatible.

Cost is a conservative default-path observation, not universal hotspot detection
or a carrier billing guarantee. A hotspot can also carry local-only traffic.
This implementation has no physical-route exemption: automatic assistance can
pause even on a local hotspot, and the user can explicitly allow it temporarily.
VPNs, multiple interfaces and unrecognized hotspots still require native route
evidence before stronger guarantees. No SSID inference or network-name logging
is used. Existing peers may continue selecting a paused sharing member; normal
bounded recovery/source rotation still applies without changing wire formats.

Attachment recovery selects at most three sources in the existing sorted,
rotating peer order. Each selection traverses file offer and sent-scope metadata
once through bounded SQL pages, retaining only per-call routing-peer eligibility.
Current accepted membership and replica preferences qualify channel sources;
when no retained scope has local channel state, the existing exact file-author
lookup supplies the direct fallback. Scope/read failures remain errors. This
advisory selection grants neither admission nor file export; the exchange still
rechecks consent and the exact retained offer/provider through its owning paths.

Both sync directions recheck file export projections at each bounded page,
including existing sessions. Possession inventories and fingerprints remain
accurate while serving is paused, preventing peers from sending retained chunks
back to the metered holder. Already selected/buffered bytes may finish, and
native observation latency precedes enforcement; a switch does not promise zero
additional bytes. This policy neither deletes cached chunks nor treats a pause
as recipient completion. It limits optional group attachment assistance, not
original fanout, downloads, updates, backups or opaque post-office service traffic.
Focused loopback tests cover pause/resume, existing stores, ordinary receive
consent, inline media and retained bytes. Platform hotspot/VPN/sleep-wake and
active-transfer acceptance remain separate from simulated policy assertions.

### E. Files, folders, consent and completion

This sequence illustrates the default encrypted transfer. The
[attachment transfer architecture](architecture/attachment-transfer.md#push-pull-and-destination-selection)
specifies when each endpoint starts an offer, body transfer or recovery.

```mermaid
sequenceDiagram
  participant A as Sender A
  participant P as Eligible direct or opaque event path
  participant B as Recipient B
  A->>P: Signed encrypted offer and manifest
  P->>B: Deliver offer
  B->>B: Persist decision bound to exact offer and revision
  B->>P: Encrypted signed approval or decline
  P->>A: Admit valid current decision
  Note over A,B: A direct route can work without a post office
  B->>P: Request missing chunks when pulling
  A->>P: Provide permitted encrypted chunks
  P->>B: Recover chunks and verify integrity
  B->>P: Exact eligible completion control
  P->>A: Validate completion and update sender state
```

The middle participant represents a direct or opaque sync path. An optional
post office can stage authorized encrypted data before local download approval.
Offers, consent controls, manifests, chunks and completion each have validation
rules. Approval binds the exact sender, file, recipient and revision. A file
card, durable custody, device completion and export each carry separate evidence.

A retry can reuse the IDs from a completely examined receive queue while the
leased database source epoch remains current. The per-owner cache holds eight
pages of up to 128 IDs, keyed by conversation, purpose and both budgets.
Each attempt still checks the account and retries each event with current keys
and policy. Partial queues rotate durably and new commits resume discovery.

The local DM receive queue derives its eligible device-pair scopes from the
local and signed author Ed25519 keys before charging or loading a body. Messages
also qualify for that pair's delivery-receipt scope. Private DM delete and reaction controls
qualify only for the DM scope. An older pending ticket for a
different scope retires during a bounded queue turn, leaving the retained event
available to its owning group or file consumer. A matching event with missing
proof or keys remains available for retry.

Consent/completion controls can travel in encrypted mailboxes without a direct client listener. Decisions persist independently so a sender restart before approval can recover. Invalid controls, stale revisions, failed durable writes and interrupted transfers must preserve correct pending state. File chunks share recipient-aware relay alternatives and must recheck current permission before continued transfer. Folder packaging and safe export paths retain the file subsystem's own limits.

#### Opt-in direct plaintext attachments

Private and group attachment manifests can explicitly select `PlainTcp`. Noise
authenticates the connection and protects control frames. File bytes between those
frames are readable on the payload route and at a post office holding plaintext
custody. A source must authorize the exact manifest and recipient before serving
ranges. The receiver only acknowledges a completed file after verifying and
publishing it. See the [attachment transfer architecture](architecture/attachment-transfer.md)
for native I/O, digest pages, checkpointing, scheduling and custody implementation.

### F. Calls: live signaling and separate media

```mermaid
sequenceDiagram
  participant A as App A
  participant B as App B
  A->>B: Fresh authenticated Noise TCP signaling
  B-->>A: Live answer and candidate signaling
  A->>B: Separate WebRTC ICE and DTLS media path
  B-->>A: Return media on negotiated transport
  A->>B: Live hangup signaling when reachable
  A->>A: Stop local capture and close peer connection
  B->>B: Release capture and peer connection
```

Device-addressed call signals use direct Noise when available or an authenticated, short-lived sealed envelope via a call-capable office and at most one trusted federation hop. A destination device confirms ringing. Signals stay outside durable mailboxes. ICE negotiates WebRTC media independently using host candidates and optional site-managed STUN/TURN. See [deployment and limits](network/post-office-federation.md#one-to-one-call-deployment).

Distributed group voice negotiates per-speaker UDP tracks through the same
authenticated group signaling path. Source devices encrypt 20 ms mono frames
with a fresh AES-GCM key per generation and sign the ciphertext with ephemeral
P-256. The source sends keys only to admitted listeners. A shared relay receives
a separate transport capability. It verifies subscriber reachability, forwards
without decoding, and sends at most one upstream copy per active downstream
site and track. Each native generation has a lease; reducing the roster retires
the source's previous key before further transmission. An eight-device room
retains all seven remote voices. The native endpoints keep no packet history.
See [site configuration](network/post-office-federation.md#distribute-conference-audio-at-a-site).

#### Distributed audio codec negotiation

Negotiate Opus by default on new and upgraded profiles. The native account
settings writer owns `group_voice_opus` on this installation. Shared settings
cannot change it. Snapshot the preference at meeting entry. Disabling it skips
the codec probe and uses 8 kHz G.711 PCMU (160 bytes) in both directions.
Opus requires a 48 kHz capture context and WebCodecs support for both directions.
An unavailable, failed or stalled probe leaves PCMU available.

A listener advertises `opus: true` and optionally `adaptive: true` in its
authenticated `want`. Select the highest common mode in `receive`. A missing
Opus capability keeps the original PCMU bytes. Fixed `codec: "opus"` uses
24 kbps CBR (60 bytes). Only unanimous adaptive support permits
`codec: "opus-adaptive"`. Reject unknown selections. Append the selected
codec string to the stream scope for both key wrapping and media authentication
only for Opus. Each generation has one codec, key and upload. A changed
selection needs a new generation. Relays still handle opaque packets.

Adaptive Opus starts at 24 kbps. Each listener measures original arrivals in
the existing three-second window with more than 60 expected frames. Count
repaired frames as missing for feedback. At 4% loss request 16 kbps. Require
two consecutive windows at or below 1% loss to recover from 16 and three to
request 32. Other windows request 24 unless still recovering. Send a
`quality` signal on change or after nine seconds of qualified traffic, at
most one outstanding per subscription. Accept only newer sequence reports
from the current listener grant, stream and generation. Take the lowest
request, treating unknown or 16-second-old reports as 24. Decrease immediately
and space increases by at least three seconds. Rate changes keep the same
generation.

Each packet carries one 20 ms mono frame. The 16, 24 and 32 kbps payloads
are 40, 60 and 80 bytes respectively. For a complete 16 kbps triplet starting
at a multiple of three, append the XOR of the first two frames and a final
marker byte of 1 to the third frame before sealing (81 bytes total). Within
the reorder window, either missing protected frame can be reconstructed from
its authenticated partner and carrier. A missing carrier or two erasures
leave a gap. WebCodecs receives a continuous decoder clock with a bounded
mapping back to the original sequence numbers.

Only during explicit mute with one adaptive generation, keep 300 ms of
quiet audio (absolute samples at most 0.0003) and then send one frame per
400 ms. Resume immediately on unmute or activity. Assign sequence numbers
only to transmitted capture slots. The change in cadence can reveal mute
state. Ordinary pauses in speech leave the cadence unchanged. Opus playout tracks each speaker's arrival variation, targets
60–100 ms and varies playback speed by at most 1%. Long pauses reset the
estimate. The nine-node and 140 ms lookahead limits still apply.

Retire a working subscription only after its replacement decodes. Order
authenticated Opus packets within a two-frame window and skip gaps beyond
that window. Cap pending work at four frames per codec. Close codecs on
retirement and ignore their late callbacks. An encoder failure disables
Opus publication for the call. A decoder failure requests PCMU from that
speaker for the rest of its roster membership. Neither failure authorizes
interpreting an Opus packet as PCMU.

Run `npm run e2e -- e2e/group-voice-fanout.spec.ts` in `frontend/`.
Check default Opus packet sizes, all receive directions, a listener forcing
PCMU and a listener without WebCodecs. Compare the
[offline benchmark](evals/README.md#distributed-voice-benchmark) separately.
Validate physical WebViews and mixed installed releases separately.

#### Shared-route key grants

Shared-route meetings require `group-voice-3` at both endpoints. Version 2
carried the audio key inside the signaling envelope. Its static recipient key
cannot protect archived envelopes against later device-key compromise.
In version 3 each listener creates a non-extractable P-256 ECDH private key
on joining and advertises its public point in authenticated demand. For each
publication and listener the speaker generates a one-use P-256 ECDH pair.
WebCrypto derives an AES-256-KW key with HKDF-SHA-256 using the UTF-8 salt
`mesh-talk/group-voice-3/track-key` and UTF-8 JSON of the ordered track scope,
listener device ID, sender and receiver exchange points and signing point.
The scope is the existing JSON string of group, meeting and publisher-prefixed
stream ID. A grant carries the sender point, wrapped AES key and signing point.
Route repair may reuse this grant with a different ticket. No raw-key fallback
is allowed. Compatible WebRTC meetings retain `group-voice-1`.

One publication prepares at most seven wraps outside the frame loop. Dropping
a listener invalidates outstanding work before another publication can start.
Closing releases the listener key reference. This protects recorded media
against later disclosure of a long-term identity key alone. It cannot revoke
an already received key, protect an actively compromised endpoint, or provide
automatic recovery while an attacker controls the authenticated identity.

The call store owns non-trickle SDP preparation. Direct calls normally wait
for native ICE completion and a usable local candidate. With a configured TURN
service, an offer or answer can also use a gathered relay candidate after four
seconds, as group voice does. A host candidate alone cannot end gathering early.
The existing twenty-second call timer bounds preparation after media capture;
the first authenticated ringing receipt and the selected answer each start a
new bounded phase, so transit latency does not consume the entire answering or
media setup window. Repeated receipts cannot extend a phase. Hangup,
timeout and session teardown abort the exact peer connection's pending gathering
wait before closing it. Every settlement removes its native and cancellation
listeners, and a late completion cannot signal for or terminate a replacement
call. Candidate readiness is an observed protocol condition, not elapsed time.

A supporting direct-call peer negotiates an optional ordered WebRTC data
channel on the same authenticated connection. Both peers must opt in before
exchanging whiteboard objects. The board has no discovery, relay or idle
polling path. Each participant can retain 128 objects, each stroke has at most
256 points, and previews are emitted at most 20 times per second while drawing.
Congested previews yield to final objects and control frames. Clean board
completion drains preceding ordered edits; connection loss retains the local
committed view. These are protocol budgets; native drawing latency and peak
WebView memory still require device measurements. Only an explicitly sent PNG enters the ordinary attachment
delivery path. See [call whiteboards](help/topics/calls.md#sketch-together-on-a-whiteboard).

### G. Linking and ongoing account synchronization

Device adoption prepares a durable exact-device account-transition record before
replacing the account keystore. The old account root, adopted account root and
unchanged device sign domain-separated transition bytes, including the complete
Ed25519/X25519 tuple, both certificates, predecessor and nonce. Only loading the
matching adopted account commits publication. Loading the old account discards
an unpublished future tail; a write error alone cannot prove that atomic key
replacement did not occur. Security rekey deliberately emits no linking continuity.

Updated peers carry a bounded committed transition chain in a session-bound Noise
presence extension. Existing announcements, certificates and channel event layouts
remain unchanged. A receiver updates only a matching full-device prior binding,
checks persisted lineage and rejects forks, cycles, stale replay and changed keys.
Existing disclosure policy remains authoritative; an accepted transition does not
mark a safety number verified, rewrite old conversation history, alias whole
accounts, or change established account-group grants. Group count projections
then use the repaired binding. Proofs remain available across restarts and are
resent on authenticated reconnect, allowing an offline or upgraded recipient to
recover without repeating per-recipient manual acceptance. Private login data,
contact remarks and account preferences stay within certified same-account sync.

Clients without this extension must upgrade to consume automatic transition
repair. Early linking operations that did not retain the old-account signature
cannot manufacture it after key replacement; their existing explicit account
change recovery remains available. Names, account IDs alone, discovery hints and
new-account certificates are insufficient replacement evidence.

Typed private account documents reuse the existing certified sibling session and
account worker. Domains cover conversation drafts (text and protection together),
grow-only exact-message read receipts, customization packs and private avatar
overrides, and private DM reaction/recall controls. History consent gates drafts,
read receipts and DM controls; appearance consent gates
libraries/photos. Shared settings retain the existing per-key preference owner.
The native account adapter rejects stale owner/runtime/account admissions, releases
blob bytes only for the requested current version, and uses compare-and-set writes.

Bounded local group-directory preparation returns a local continuation. It must
not announce a document change or requeue every remote document lane. The serial
local-maintenance owner retains pending work across inventory pages and cursor
wraps, while later groups and other local work keep their ordinary turns. Each
inventory page remains limited to sixteen groups; each directory step retains
its 128-row, 512-edge and 8 MiB work limits. Source changes invalidate partial
selectors through their existing owner. Actual signed inventory publication
retains the normal document-change notification and network Wake.

Device hostnames are private account-directory metadata, separate from public
nicknames, discovery announcements, certificates and ordinary peer profiles.
At startup and after a rename, the desktop publishes the local device label
(up to 128 UTF-8 bytes), falling back to the operating system type. The
private directory retains the compatible bounded (255-byte,
nonblank, control-free UTF-8) source-device document over the existing encrypted
certified-sibling session. Hostnames persist encrypted for offline display and
remain independent of optional history and appearance synchronization. Only the
local device and certified roster entries appear in the device-list projection.
Generic document writes cannot forge hostname metadata; its device key must match
its writer. Native reads require the current desktop owner, runtime and expected
cryptographic account. Other accounts cannot request hostname documents even if
they know the account ID and establish a Noise connection. The version-5 document
domain has an independent legacy-peer cooldown; older peers keep ordinary sync
and existing device labels. Unavailable hostnames fall back to the existing labels.

The same encrypted session carries version-10 installation reports when a
completion advertises a populated directory. Older completions skip this
domain. Each desktop writes its own record. A gateway can also project a
phone's signed report from its existing directory request. Bind it to the
current phone grant revision, writer and hash. Recheck the grant at commit
and display, so withdrawal and re-enrollment suppress old reports. A current
grant can identify a PWA before a sibling has seen that phone directly.
These hints never establish presence, grant access or enter public profiles.
Keep only coarse platform, optional product version, client, build channel
and app version. Exclude user agents, origins and hardware identifiers.

Public contact profiles and group activity use optional version-6 document domains
on the same certified sibling sessions. Existing domain identifiers, request versions,
and signed inventory encodings remain unchanged. An older peer's pre-header close
backs off only these extensions; ordinary documents and mandatory topology continue.
Public profiles follow Profile consent on both devices and retain the contact's
original account signature. Each source keeps one bounded head per contact; the
public-profile owner resolves signed revision ties, including an explicit avatar
clear. Private avatar overrides remain under Appearance consent. Publication repairs
at most 16 contact heads per worker turn and optional repair cannot prevent login.

Group activity follows History consent on both devices. A source signs at most 20
control observations, binding them to its exact inventory snapshot. A reference
consumer uses only the activity from the same selected source and matching snapshot;
a missing or stale observation remains unavailable. Activity cannot import membership,
keys, routes or message bodies. Local validated group state retains precedence.
Both domains have separate bounded key quotas, reuse manifest/chunk/digest handling,
and reject generic desktop writes in favor of the existing typed owners.

Each domain compares a deterministic digest of signed metadata. Mismatches exchange
paged manifests, then only needed verified content; a patch carries a complete
record for its key, never an unvalidated full-state replacement. Version order is
revision, writer device and content hash, independent of wall-clock skew. Deletion
tombstones participate in the digest. Equal metadata with a missing blob remains
incomplete and cannot report up to date. Interrupted transfers preserve the old
accepted version. Startup removes only managed incomplete document chunks.

Each external wake or periodic refresh compares every enabled domain in a fresh
sweep once the previous sweep has finished. Completed-domain bits belong to that
sweep; digests and capability cooldowns remain peer-scoped. Wakes during a partial
page or sweep coalesce into one follow-up sweep without resetting its cursor or
starving other domains. Starting a fresh sweep does not create a continuation
when backoff prevents I/O. Mandatory metadata and optional documents share this
existing owner and scheduling rule.

Manifests carry at most 64 records per turn; chunks are at most 16 KiB and a turn
transfers at most 12 MiB. Drafts are capped at 64 KiB, packs at 12 MiB and private
avatars at 1 MiB; the store bounds ordinary records, read receipts and aggregate
assets separately. Unsupported legacy extensions cool down without disabling
ordinary history. Additional document status distinguishes upgrade required,
source consent off, transient failure and complete convergence.

DM controls retain their semantic ordering: reaction state is keyed by peer,
message, actor and emoji, with the original event timestamp and removal precedence.
A delayed add cannot supersede a later removal. Recall records are immutable and
apply only to the target's authenticated author and conversation; a control may
arrive before its target. Generic document writes cannot create either control.
Verified live controls retain the signed original event and certified author and
observer evidence; the account signature attests the sibling's verified decryption.
Historical recall caches lack the original recaller signature. Only explicit
kept-source preparation can attest such a retained mark, after validating the
retained current-account route and exact target author. Joining startup never
attributes unbound legacy controls to the adopted account. Failed publication is
retryable without discarding an already accepted local action.

Original document domains retain version-1 requests. DM control domains use
version 2; an older source requires an upgrade for those domains while ordinary
history continues. Known recalls exclude private message bodies and file cards
from account archive export, including cached pages. Archive continuations seek
by the last returned tag and ID. Each selected conversation has one source
binding captured before reading the page and rechecked before release. Control revisions invalidate
stale exports; late original content also observes accepted recall state. Local
hide/delete and conversation clearing do not become global recalls.

#### Personal conversation removal

Removing a contact is an account-personal action, independent of its current
presence. The confirmation offers keeping or deleting history; keeping history
does not silently erase it. An exited group's separate **Delete chat** action
removes that chat and its history. Leaving a group can request the same cleanup,
but its original signed account Leave must commit before any private erasure.
The accepted cleanup choice stays bound to that exact operation ID and membership
lifetime. Rejection, cancellation, an orphaned intent or a later invitation must
not authorize deletion of another lifetime.

The encrypted account-document store owns these private controls and monotone
history floors. Personal-state enumeration uses its authenticated in-memory control
index, including removed groups and reopened accounts, rather than loading every
group inventory. Each selected conversation still uses the existing current
state/authority reducer; indexed membership is not deletion or access authority. They reuse the mandatory certified-sibling control lane through
a separately negotiated version-7 document request. A nonce-bound capability
echo on the ordinary version-5 control exchange authorizes this extension;
transport failure alone is not evidence of unsupported capability. Version-5
digests and pages exclude its new keys. Deployed public group operations and
event encodings remain unchanged. Older peers retain their supported exchange
and require an upgrade for this capability. Offline or older
siblings are not reported as having completed deletion.

Persist the winning floor before retryable sidecar and managed-media cleanup.
Publish a full-device acknowledgement only after that local cleanup completes.
Public Leave commitment and private history cleanup are separate observations:
the desktop keeps the original ticket while cleanup remains incomplete, including
after restart. It must not clear its cache or announce cleanup success solely
because the public Leave committed. Standalone deletion returns success only
after local cleanup; subsequent sibling convergence remains independently tracked.

Conversation removal preserves canonical signed protocol events, membership
proofs, independently retained Favorites and exported files. It does not grant or
revoke another account's membership, erase its history or act as a communication
block. Presence-only discovery cannot restore a removed contact. Explicit reopen
or authenticated new live content can restore visibility while retaining the
history floor. Historical sibling imports require that exact source device to
have applied the current floor; stale archive, draft, file-card and cached repair
work must not resurrect deleted content. Device-local **Clear history** retains
its existing local scope.

Sibling file bytes use an optional checked attachment request on the same account
session. Only that request admits the appended typed unavailable/source-disabled
response; legacy attachment layouts and responses remain frozen. The source checks
the exact certified account/device, active disclosure guard and local sync consent
before observing availability. Available data keeps the existing authenticated
manifest, byte-count and checksum validation. Transport closures, corrupt bytes
and staging failures are never reclassified as missing content.

Unavailable bytes retain their file cards and pending count. A bounded cache of
256 peer/file observations defers identical unavailable probes for 60 seconds;
unsupported checked requests use a peer-wide capability cooldown and the existing
legacy byte exchange. New clients expose waiting for file copies separately from
errors and complete convergence. Missing files cannot block messages, preferences
or private documents, or prevent trying later available files. A later retry can
recover bytes when any eligible sibling has a usable copy; an absent copy cannot
be recreated from metadata. Both sides must support the checked exchange for its
explicit availability status.

Group recovery stays separate from private account records: accepted members can
relay bounded verified device-transition proofs over the existing group-authority
exchange. Full device tuples and old/new account signatures, plus current accepted
requester membership, are required. A relayed binding patch never grants endpoint
reachability or exposes account credentials, remarks, drafts or settings. Group
authority and membership compare signed event summaries and request missing events;
a newer claimed version without its verified authority chain is not authoritative.

A one-time 128-bit code authorizes a specific device identity to obtain the account secret/certificate and eligible backfill over Noise. Enrollment is durable before use. It permits only the exact certified Ed25519/X25519 identity to adopt the account; fresh signed announcements alone cannot rebind a historical identity.

The enrollment transition serializes current-code validation and durable authority changes, invalidates pre-transition managed session guards, clears idle reuse and refreshes only its current pairing exchange. Code consumption is atomic. After a lost response/adoption failure, a new valid code can authorize a restricted incoming pairing-only retry for the exact prior enrolled binding; that channel cannot enter ordinary sync, calls or attachment/history protocols before code validation. New account presence permanently retires the old-binding retry exception.

Pairing requires a direct authenticated application route: a shared LAN or a
reachable routed/VPN path can supply one. Post-office directory presence and
opaque message custody do not tunnel enrollment or sibling synchronization.
A mailbox address must never be dialed as if it belonged to the device. The
dialog excludes peers with no known direct route, explains how to establish one,
and offers discovery refresh. Roster hints are observations rather than an
authorization or reachability verdict; the core rechecks routes and identity.

The SDK/CLI initiator uses `MTPQ3` / `MTPS2` to authenticate the history
selection and preserve immutable account creation metadata. It never downgrades
to a metadata-losing response after connection, protocol or capability failure.
Responders still accept frozen V1/V2 request layouts and preserve their exact
response bytes; old clients do not gain new account metadata implicitly.

The existing full-access exchange uses `MTPQ4` / `MTPS4`: the response includes a validated
signed private account-access snapshot before the joining node adopts account
keys, together with optional signed account profile and immutable creation
metadata. It never falls back to V1/V2/V3, including when history is enabled. An older
source requires upgrading both desktop apps and issuing a fresh code; transport
failures still retain their actual cause. The historical SDK/CLI V1/V2 layouts
and their explicit history negotiation remain compatible.

`node/account_access.rs` admits only bounded, signed records for the current
account and exchanges them only with eligible certified siblings over Noise.
The opaque host payload is encrypted at rest, independently revisioned and
independent of optional history/profile/preference switches. Public discovery,
trust cards, contact aliases and ordinary messages never carry login passwords.
The desktop source initializes this record only through the explicit keep-account
action; a joining device cannot seed its former credentials during startup.
One runtime-owned essential worker shares transport capacity and the adaptive
control deadline (initially 15 seconds, bounded to 60 seconds), independently of
bulk history and optional profile/preferences. Transient failures retry after
2, 5, 15 then 30 seconds; unsupported or invalid protocol responses cool down for
60 seconds. Changes to participant listeners, identity, account binding,
role or privacy generation reset cooldown. Ordinary heartbeats, preference
renewals and changes to introducing offices preserve it. Every attempt uses
the current routes and authorization. Typed per-device status exposes phase,
revision, static failure reason, attempts and retry delay, never payloads or raw
errors. Runtime retirement cancels the worker and its admitted operation.
`identity/account_login.rs` maps the shared login to the retained local-user UUID
and storage namespace through an atomic encrypted envelope. The envelope retains
separate legacy identity-auth and raw node-storage passwords without rewriting
history. Name collisions fail before account-key adoption and are rechecked at
publication. Migration disables previous-login fallback; corrupt or mismatched
envelopes fail closed. `src-tauri/src/shared_account_login.rs` applies snapshots
under the exact desktop/runtime owner and permits a cross-account replacement
only for a matching persisted, device-bound explicit adoption intent.

Signed-out enrollment uses `node/enrollment.rs` with only a device identity to
send anonymous discovery queries and pin a signed source announcement before
a purpose-specific pairing exchange. It creates no temporary account or public presence.
A source need not have issued a code for discovery. Match the verified
account IDs in one namespace read against the local account login envelopes.
Only a matching source receives a local sign-in hint in the WebView. An
ambiguous match leaves the name empty. The hint never leaves the receiver,
unlocks a session or modifies a profile. A confirmed returning login uses
`MTPQ5` / `MTPS5`. Its separate proof binds the source and temporary
Noise identity. The only response is a bounded, signed access snapshot for
the pinned account. Consume the exact invitation without issuing a device
certificate, registering a device, sending account keys or streaming history.
The host verifies the unique local envelope, account keystore and any second
factor. No failure can retry as a full enrollment.

A new desktop installation uses a distinct `MTPQ6` proof including the
history choice. Reuse the signed V4 response and backfill framing. The
source authorizes the transfer and retires the code before releasing data.
It waits for `MTPA6` on that same authenticated channel before adding the
device to its durable inventory. Only successful local publication may send
that receipt. Abandonment, a conflicting login and failed staging drop the
channel. Registration rechecks channel admission and replies `MTPD6`.
The receipt is evidence of publication, never a means to retract keys already
delivered. If the connection breaks after publication, the receiver keeps
its verified profile and the source can lack the new entry. Check both
inventories and sync separately. Never replay the invitation. Stage a
secret-free, owner-scoped reminder with the new profile before publication.
Clear it on a confirmed receipt or explicit dismissal by the authenticated
owner. A cancelled or expired second factor, ordinary sign-in or a WebView
reload must not discard it. The reminder cannot authorize access. Older source
builds require an update for these two requests. Legacy V4 clients retain
the original registration timing. Names and public
nicknames cannot establish an account match. Check again before spending a
code and at publication under the namespace lock so a concurrent local
installation of the same account never creates a duplicate login. Unbound
legacy logins retain the existing no-overwrite rule.

A pending explicit code permits an authenticated accountless device only on a
pairing-restricted channel; code proof still binds both device keys and history
selection before any account data is released. Anonymous discovery queries carry
no local identity: an empty target list selects LAN multicast, while explicit
IPv4/IPv6 endpoints limit probing to those endpoints. Responses require the fresh
query nonce, source signature and account certificate. The V4 response carries
the source's signed account profile. At most three `MTPC4` fragments, each at most
60 KiB of response bytes, reassemble at most 144 KiB, covering a supported 128 KiB
avatar plus bounded profile/access metadata. Reordered, oversized and truncated
sequences fail before staging; frozen earlier protocols do not use fragments. The desktop requires
that profile and verifies shared sign-in in isolated staging before publication.
`src-tauri/src/device_enrollment.rs` commits the staged local user and account
through the existing recovery publication journal, guarded by the login namespace,
signed-out session generation and profile lifecycle. Cancellation before publication
removes staging; a committed account remains recoverable through ordinary sign-in.

Generic account preferences use an account-specific encrypted journal and key
domain. Old unscoped preference journals are preserved rather than guessed to
belong to an adopted account. Explicit source preparation republishes its saved
portable choices; a joining device cannot seed unrelated local defaults.

On a first history page with no known digest, send mutually enabled Appearance
and Contacts preferences after the device certificates and before selecting
the archive. Recheck the exact sibling, policy revision and recall state on
every frame. The receiver still checks the author and local policy at commit.
If the archive changes, retain accepted preferences and fail the page without
advancing history. A known digest still requires comparison before sending
preferences. Continuations never repeat them.

Issuing a desktop or browser code replaces the current invitation and its
local observer together. Only successful registration under the matching
pending code consumes it. After releasing the pending and privacy guards,
notify that observer once. Cancellation, replacement, expiry and rejected
proofs cannot signal authorization. A dropped sender retires an invalid
code immediately and offers a fresh attempt. Withdrawal returns whether it
removed a pending invitation under the same lock. When it did not, only the
invitation's observer can distinguish invalidation from authorization. Drop
the observer when an undisplayed issuance fails, before requesting cleanup.
The signal never carries a code or identity and requires no wire change.
A dismissed cancellation retains only an opaque receipt identity in the
login owner. A lost withdrawal reports uncertainty until the matching
receipt arrives or the deadline passes. A delayed success can notify that
login without closing a new visit. Successful withdrawal or a new issuance
retire the prior receipt. The source warns about possible durable sync
changes if prepared full-sync issuance fails.
Authorization closes the issuing dialog. Only
the receiving device can confirm transfer, local publication and sign-in.

A signed-in computer issues invitations and shows the login name separately
from the account nickname. The desktop receiver starts at sign-in, after
confirmed logout if launched from chat. The WebView passes an opaque source
selection, the code and a history choice to the native enrollment owner.
Changing the selection or probing again clears the code and consent. Editing
the code requires fresh confirmation. A local QR image supplies only the code.
The source can enable all five sync categories explicitly. Source contact and
appearance snapshots are durably prepared before category enablement/code
issuance. Joiners never seed their unrelated local defaults over source data.
The older native adoption path retains its device-bound intent for compatibility.
The desktop pairing UI never invokes it. Signed-out enrollment stages its
chosen history policy and application marker with the verified profile; a source
full-sync default cannot silently enable declined history after startup.

The authenticated account profile owns the account nickname, avatar and bio. Linked devices
project that same profile into local display state. The private account-access
record separately supplies their shared login name and password; profile data
never substitutes for credential authority. Nickname edits preserve other card
fields and follow the existing signed revision ordering; a joining device cannot publish its old
local nickname as the adopted account's initial profile.

Desktop shared-login reconciliation subscribes to the account-access revision
before its initial observation. A source change schedules fresh admission; changes
arriving during application retain one coalesced follow-up. Successful application
or unchanged credentials park until a source event or five-minute repair. Locked,
unadmitted and failed work retain a two-second recovery deadline. Every attempt
rechecks the live runtime, desktop session and app-lock authority; a notification
never grants credential access or permits a stale commit.

Contact presentation prefers the verified nickname recorded from device
announcements, including the durable nickname retained while offline. A legacy
public trust card can contain an older login/display label; importing or reading
it must not replace a known contact nickname. The card name is only a fallback
when no verified nickname is known. Own linked-device profile projection still
uses the shared signed account profile. It never derives a nickname from a login
name or a contact remark. Credential synchronization preserves the private local
storage username while presenting the canonical shared login name.

The signed-out picker uses only signed direct probe results for this
enrollment attempt. Starting a probe retires the previous selection before
address parsing. Only the latest probe may install results. Publication
checks the same opaque source ticket again under the enrollment lock.
Roster and mailbox presence cannot authorize a source.
The native host authenticates the selected device on a fresh connection
before exchanging account data. A conflicting login preserves the existing
local user. Successful publication retires the ticket before sign-in, even
when another authentication factor is required.

Each pairing dial, including permit/admission waiting and staggered candidates,
has a 25-second ceiling. The shared dialer also caps the entire route race at
20 seconds. Before sending a pairing proof, the joining device can wait
behind an active handshake for the same identity, endpoint and privacy
generation. It uses the existing RouteProgress wait within both deadlines,
holds no TCP permit while queued and keeps Ordinary priority. After admission
it must still authenticate the pinned peer on a fresh connection. Individual
route authentication retains the transport owner's adaptive deadline.
Sending the request and receiving the authenticated response share one
adaptive control budget (15–60 seconds). Timeout drops
the attempt and its socket/permits. It never retries a possibly consumed code.
The host preserves typed route, connection, response-timeout, clean-close,
history-capability and protocol failures for localized inline recovery guidance;
raw diagnostics remain available through an optional disclosure. Code and
account-secret bytes must not appear in errors. Successful response validation,
one-time code consumption and bounded best-effort backfill retain their existing
semantics.

Sibling history invalidations that arrive while an older page is active retain
one coalesced follow-up per active worker (at most four). The worker immediately
queues that follow-up and cannot report UpToDate while it is pending; policy
replacement, cancellation or a terminated worker retire its pending marker.
A failed optional favorites response does not retire the history worker:
unfinished archive pages and any coalesced refresh still schedule immediate
history work while retaining the favorites error. Without pending history work,
that error waits for the next normal wake or repair tick instead of creating a
busy retry loop. Saved Messages participates in the same bounded UI history
reconciliation even when the own account is absent from the contact roster.
An unreadable Favorites protection source aborts the page before either
peer can claim a complete comparison. Retain the current exclusion of known
protected sources. See [Favorites synchronization](features/favorites.md#synchronization).

Every account-target enqueue persists verified recipient and sibling fanout
bindings before constructing immutable delivery destinations. Acceptance cannot
depend on an earlier UI roster poll. A sibling archive is independent of external
recipient delivery and cannot produce a recipient confirmation. If a recipient
retains a device's previous account pin, discovery does not silently replace it.
Read-only diagnostics may expose a currently verified full-key account change;
explicit recipient acceptance rechecks the exact device and old/new account IDs
under current session/policy authority and changes only that reviewed binding.
It never marks a safety number verified or merges old-account conversations.

Ongoing `MTAHS2` reconciliation separates file cards from file bytes; frozen `MTAHS1` retains its attachment-coupled behavior. Source and receiver category intersections and process-local policy revisions guard selected exports and durable imports. These changes keep the existing bounded page/frame budgets.

Optional attachment encryption and verification run in admitted blocking work
without retaining the account-sync commit, delivery or policy guards. Preparation
checks runtime admission and the exact policy revision between chunks. Final
publication reacquires the commit guards and rechecks personal removal, recall,
the policy revision and the live manifest/card, so deletion, policy replacement
(including off/on) or runtime retirement during preparation cannot revive bytes.
The final rename and fsync remain inside this commit boundary; synchronous disk
work is not preemptible, and retirement still waits for its admitted worker.

Channel archive, file-card and attachment-byte exports require the source to
retain accepted membership under its current account. A certified sibling with
an independently verified current binding to that same accepted account may
receive a private account copy without a separate physical device membership.
The source reuses the canonical account grant or validated legacy account-bound
membership; a certificate or descriptive group inventory alone cannot grant read
access. Pending invitations, retired account bindings and previous-account
archives do not establish this entitlement. Existing source/receiver category
permissions, signed history-sharing policy, recall, expiry and exact attachment
scope still apply. Selected pages and subsequent chunks recheck current
entitlement and privacy state; receiving a private copy installs no public
membership, sender key or group administration permission.

Authenticated sibling Wake hints carry invalidation metadata only. Their bounded
existing worker remains active when optional history, attachment, appearance and
contact synchronization are disabled, so mandatory account control requests and
results can progress promptly. Every subsequent content exchange independently
enforces its category permissions. The publisher admits the initial snapshot
of eligible siblings on its first poll, sharing the same two senders with
later publications. The first periodic repair is due five minutes after
startup. Admission does not imply a connection or an acknowledgement.
The V2 Wake negotiation has one peer socket wait of up to two seconds
within its five-second deadline. A failed dial releases its permits first.
Only local peer saturation before a write qualifies. If an authenticated
peer closes a fresh session probe before acknowledgement, the permitted
one-shot Wake dial can use the same wait if it remains available. A stale
stream replacement grants no wait. On release or idle return, recheck
certification and repeat normal admission for the same revision. The
one-shot dial still requires a fresh authenticated socket. Waiting never
authorizes another frame. A remaining local TCP or authentication rejection
leaves the Wake revision unacknowledged for sparse reconciliation while the peer
remains eligible. A newer durable local publication may bypass
only that local-admission cooldown through the existing notification/debounce;
remote exchange or capability failures retain their sixty-second cooldown even
when another local publication occurs. Neither path adds a sender or TCP slot.

An authenticated Wake can arrive between document pages, including during
local admission backoff. When a directed pull reaches a queued comparison,
the receiver keeps the checkpoint and its retry deadline. One pending
refresh per peer and lane revisits earlier domains after that comparison
finishes. Repeated requests share the same queue entry. An unrelated
maintenance notification cannot grant this follow-up to a queued page.

The two existing mandatory account-document workers reserve one slot for
GroupControl and one for GroupInventory/DeviceHostname. Their independent
per-peer cursors preserve partial pages and retry deadlines; neither lane can
occupy the other's slot. This prevents directory pagination or a held directory
response from delaying an accepted account operation's request/result, while
directory work retains a bounded opportunity to progress. Both lanes use the
same authenticated session pool and 32-slot TCP budget. Aggregate status
retains either lane's error/upgrade and reports up to date only after both settle.

A negotiated operation exchange may omit role rows only when the request's
nonzero role-only digest exactly matches the source's current role-only digest.
The source filters those equivalent rows before applying page row/byte limits;
operation, legacy-operation and personal-control rows retain their existing
lexical key order, exclusive continuation and full-scope completion digest.
Legacy, absent and mismatched role digests keep the complete role scope. The
receiver settles only when its full local digest matches that completion digest;
a role change behind a continuation therefore requires a fresh scope rather than
claiming convergence or skipping unknown authority.

When a negotiated page includes normal operation rows before legacy-operation
rows, the exporter completes that normal prefix before loading the first legacy
payload. The existing exclusive continuation resumes the remaining key order;
legacy-only pages retain the 64-row ceiling. This is an earlier authenticated
page boundary, not partial-record adoption: nonce/capability checks and atomic
page commit still apply, and the completion digest still covers the full scope.
The wire format, byte ceiling, worker limits and exchange deadlines do not change.

Operation maintenance checks current signed metadata hashes against its existing
processed-input index before loading and decoding unchanged heads. Fully verified
frames authored by this exact local device can enter that same index without
executing a second effect. Changed, unbound or unfinished foreign inputs still
follow ordinary verification and retry; diagnostic projection readers remain
complete. Current metadata is rechecked under the payload guard, with no nested
processed-index/store locks, new cache, authority rule or network resource.
Local normal and legacy publishers use that same verified hash only to compare
an unchanged own projection without repeating its signature checks under the
document lock. They require the exact full device identity, group and revision;
changed bytes or an absent process-local witness take the full verification path.

Within the Control slot, locally pending account operations prioritize their
selected executors by full device identity. An unrelated sibling's metadata read
may be cancelled and requeued from its exact cursor checkpoint. The replacement
starts only after owned cancellation completes and releases admission; cancellation
neither retires protocol support nor reports a network failure. An active selected
executor is not restarted by repeated status polling. Terminal operations retire
that priority, allowing unrelated sibling metadata to resume. Accepted mutations
are never cancelled by this scheduling rule, and worker/TCP limits do not increase.

A Control reply can restore an operation capability without changing any
document. Compare the authenticated kinds with the same device's unexpired
60-second observation. When the reply adds support and a local request selects
that executor, the sync owner schedules one coalesced local maintenance turn.
The publisher rechecks current support before including a request body.
Renewals with unchanged live kinds, deferred pages and unselected devices
do not request this work. Only a changed publication needs a new sibling Wake.

An initial Control dial timeout owns no response bytes or continuation. If the
original operation still selects that full device identity, a strictly newer
authenticated Wake received after that failed attempt began may restart the
comparison once, including a new publication observed during its stalled dial.
The ordinary retry deadline still starts at failure completion. This applies only without an active or parked comparison pair. Reception
time orders this evidence but is excluded from Wake-token equality; duplicate
notifications and status polling cannot renew the opportunity. Remote dial
timeout is distinct from outer negotiation/local-admission waits, authentication
rejection, malformed responses and partial-page failures, whose ordinary retry
rules remain unchanged. The restart uses the existing Control slot and session
admission; it adds no worker, comparison, wire format or authority.

A read dispatched before a new operation selects that same executor cannot
retroactively become its protected foreground comparison. After owned cancellation
releases admission, the Control owner parks the exact original metadata checkpoint
and starts an independent comparison from the beginning. At most one checkpoint is
parked per certified remote device (at most 63); no response bytes are parked and
only the existing single Control worker reads pages. The two comparisons alternate
after validated page completion, preserving their own continuation keys, digests,
support observations and retry deadlines. Failed or deferred admission does not
pay for a page turn. Readiness respects both deadlines, and aggregate status cannot
claim convergence while either comparison remains unfinished.

A pair's initial scheduling credit covers one validated foreground page and,
when its original checkpoint is incomplete, one validated original resume page.
Failed or deferred reads retain that credit; follow-up publications never renew
it. After both pages are paid, a pair without a locally selected operation no
longer outranks a fresh authenticated hint from another sibling. Its later pages
use ordinary scheduling and owned cancellation while retaining both independent
checkpoints. Local operation priority and newly owed replacement/resume turns
keep their existing protection. Pair lifetime and cursor alternation therefore
do not confer permanent cross-peer priority or delay discovery of incoming
account operations. No worker, cursor, timer, wire or authority is added.

Only newly admitted immutable operation IDs or a new authenticated Wake token
coalesce a foreground follow-up; polling and operation status writes do not.
If one comparison has completed while the other still has a continuation, a
new follow-up reuses the completed slot for a fresh foreground prefix. The
unfinished checkpoint becomes the exact retained background, regardless of
which slot had completed. The fresh prefix pays its next validated page before
that background resumes. Both-partial comparisons retain their two independent
checkpoints; failed/deferred pages and unchanged demand cannot rotate a slot.
The owner retains the current bounded pending-ID snapshot rather than an
ever-growing history. Once the previous operation settles, a newly selected other
executor retains its priority over resumed background work. Policy or identity
changes retire both comparisons through the existing worker cleanup.

Comparison-start demand travels with the checkpoint through the queue, task
rollback and paired page swaps. Resuming an old partial page cannot overwrite
that witness with today's pending IDs or Wake token. A genuinely new demand for
an already queued peer therefore starts a fresh foreground comparison before
replaying its old suffix; an unchanged demand continues its existing comparison.
Successful refresh clears the witness, while refused refresh preserves it.
Snapshots use the existing pending-operation quota and never accumulate an
unbounded history; the existing active-task rollback copies remain bounded by
the same single Control worker.

The same Control owner retains at most 64 authenticated Wake sender tokens, keyed
by full Ed25519/X25519 identity and current account binding. Fresh tokens coalesce
in sender FIFO order. A waiting sender may preempt an unrelated ordinary metadata read, including a
natural first turn ordered by a publication hint. A hint alone is not an explicit
operation or a reservation. The owed replacement foreground page, its initial
original resume page and an active locally selected executor remain protected.
The replacement page is followed by the owed interrupted page before more sender
hints; a hint storm cannot repeatedly cancel either turn. Completed initial
credits do not protect every later page of an unfinished pair.
If an authenticated Wake from B interrupts A, consuming the hint at dispatch
does not spend B's replacement turn. The Control owner retains one entry per
replacement sender, keyed by full device identity. When local admission
defers B, only A's saved resume waits for B's first 250 ms retry. Both use
the existing cursor deadline. Explicit local selection still wins and other
ready peers can run. Repeated contention keeps B protected when eligible
without extending A's wait into the five-second backoff. An admitted attempt,
including remote failure, consumes that protection. Losing either identity
or changing policy clears the entry. No socket or worker waits on the entry.

For an unpaired interrupted read, local admission deferral preserves its
resume priority until the next eligible attempt. Local pressure before
exchange also preserves the negotiated Control version, the exact role or
operation cursor and both comparison digests. A v7 peer needs no new v5
capability probe when a local socket becomes available. The existing retry deadline
still applies. An admitted attempt spends that priority even on remote failure.
On the isolated Control lane, the first transport close before `SessionReady`
after negotiating v7 preserves the page for the next scheduled attempt. The
failure still retires operation support and counts toward worker backoff.
The retry uses a fresh nonce and requires a new authenticated completion.
A second consecutive close or a close after acknowledgement resets the
comparison for a v5 probe. Session negotiation performs no extra replay.
Partial-page and parked-comparison retry deadlines remain in force,
and policy/identity changes retire stale tokens. Hints confer no read or mutation
authority; every replacement exchange performs normal session admission.

The other two synchronization slots reserve one worker for optional private
documents and one for history/favorites. Authorized custody and preference
documents therefore do not wait for history/favorite responses. Each keeps its
own continuation and retry state, and all optional category/read-entitlement
checks remain in force. Document progress and archive progress are reported
separately; the total remains four synchronization workers sharing the same
32 TCP slots. Missing-attachment selection runs inside the existing history
worker and its tracked blocking work, so a stalled local scan cannot park the
parent scheduler or delay otherwise ready document workers. On completion, the
parent still checks the captured policy revision and certified sibling before
scheduling selected files; cancellation retains the blocking worker's admission
until it exits.

For a V2 Appearance read with History, Attachments and Contacts off, the
first dial may use the same bounded peer socket wait before writing. It
stays inside the five-second negotiation. A stale stream replacement and
a legacy history dial cannot wait for a slot. The existing preference
cursor still owns the single 500 ms retry after local admission failure.

Local history admission backpressure retains the peer, history/favorites cursors
and pending refresh through the existing five-second backoff. The queued retry
deadline wakes the existing history lane when its worker is available; ordinary
wakes and periodic refresh cannot consume that deferred demand or shorten its
backoff. Failed remote history exchanges retain that same completion-relative
retry deadline and clear immediate continuation; pending favorites are demand,
not successful history progress. Fast rejection and session-negotiation timeout
must not produce a self-retry or let ordinary notifications bypass the deadline.
Successful partial pages still continue promptly. Other ready peers can proceed
while a failed peer waits.

Message Yourself is the self-account route. With no siblings, acceptance commits local history and encrypted file retention without reserving remote delivery capacity. A later certified sibling can reconcile retained records with their original logical IDs. Signed personal file evidence binds the exact manifest to its personal host; it does not grant access to unrelated account or channel files. Local acceptance and a completed selected exchange are distinct facts, and neither promises indefinite availability.

Favorites is a separate account-owned encrypted snapshot collection. Its optional,
explicitly versioned sibling request preserves frozen history encodings and uses
bounded pages/chunks. Both endpoints' history permission gates snapshots, notes
and removal tombstones; attachment permission additionally gates retained bytes.
The ordinary self-chat and contact preference journals do not own this capability.
See [Favorites](features/favorites.md) for revision ordering, resource limits, independent
retention and exact-reference acceptance requirements.

After restart, the account-device registry reconstructs expected bindings and obsolete roster presence stays retired. Certified siblings use their own live authenticated account-sync path and device-local category controls for ongoing history/settings/media catch-up. Ordinary message fanout or directory visibility does not replace that protocol. Pairing/replay must retain original logical IDs and avoid duplicating local history.

## 6. Scenario catalog

Examples assume compatible software, verified application identities and allowed UDP/TCP unless the row names a restriction. **X: A/B/C**, **Y: D/E/F**, **Z: G/H/I** are ordinary clients. **P/Q/R/S** are post offices. The rows describe implemented paths or explicitly conditional topology models. Evidence is recorded separately in section 9; a diagram does not establish a physical acceptance result.

In the first diagram, the dotted edge exists **only** in scenarios T1–T3. Remove it for the fully isolated L7 case. The local lines represent potential direct paths, not guaranteed authorization or always-open connections.

```mermaid
flowchart LR
  subgraph X[LAN X]
    A[A] --- B[B] --- C[C]
  end
  subgraph Y[LAN Y]
    D[D] --- E[E] --- F[F]
  end
  subgraph Z[LAN Z]
    G[G] --- H[H] --- I[I]
  end
  A -. "optional direct Tailscale path" .-> D
```

A client-to-relay Tailscale edge is different: in R1, D can reach P, while E and F still cannot reach P merely because they share D's LAN.

```mermaid
flowchart LR
  subgraph X[LAN X]
    A[A] --- P[Post office P]
    B[B] --- P
  end
  subgraph Y[LAN Y]
    D[D] --- E[E] --- F[F]
  end
  D -. "Tailscale: directory and opaque mailbox" .-> P
```

### Local networks and direct routed clients

| ID  | Topology and settings                                          | Discovery / broadcast                                                                                                      | Data forwarding and outcome                                                                                                                                                                                              |
| --- | -------------------------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| L1  | X has A/B/C; no relay.                                         | Each public client announces itself within X.                                                                              | A→B is direct Noise/TCP; group events go to authorized members and recover from another sharing member. Offline B needs a later direct route. **Current.**                                                               |
| L2  | L1 plus P, mailbox-only; A/B use relays.                       | Clients still find each other locally; P advertises only itself as a relay.                                                | A tries direct B and may upload an opaque copy to P. B drains later. P cannot introduce a remote user. **Current.**                                                                                                      |
| L3  | L1 plus P, but A disables **Use post offices**.                | Local discovery is unchanged.                                                                                              | A cannot upload/drain through P. Direct A↔B and authorized group peer recovery continue. **Current.**                                                                                                                    |
| L4  | X has P/Q/R in bridge mode with mutual trust; clients opt in.  | Clients see local relays; eligible client presence may enter their authenticated directory sync.                           | Local direct delivery still applies. Multiple relays can hold/reconcile v3 opaque mail; preference/fallback is per reachable candidate. No relay appears in a channel member list. **Implemented under explicit trust.** |
| L5  | X has P/Q/R but no mutual federation trust.                    | Each relay advertises itself, but no authorized relay-to-relay directory exchange.                                         | A may choose another relay on failure, yet a copy on P is not automatically replicated to Q/R. B must drain a relay that holds the copy. **Current boundary.**                                                           |
| L6  | A/B share a physical network, but multicast is blocked.        | First-sight unicast and bounded local scan may help; firewall/client isolation can still block discovery.                  | If A learns B's endpoint and TCP is permitted, direct sync works. Same Wi-Fi name alone guarantees nothing. **Current boundary.**                                                                                        |
| L7  | X, Y and Z are isolated; no client or relay has a routed link. | Each public client announces only within its own permitted LAN scope.                                                      | Direct/group sync stays within each site. No setting can manufacture a route between sites. **Physical limit.**                                                                                                          |
| L8  | A client and P run as separate processes on one host.          | Each process signs and advertises its own identity; interface selection may yield different displayed IPs.                 | Their shared machine does not merge their roles. P stays out of the people/group-member list, and A still follows its own relay-use policy. **Current model; inspect addresses before diagnosing a bug.**                |
| T1  | X and Y are isolated; A↔D only over Tailscale; no relays.      | A sees B/C locally and may find D by routed unicast. D sees E/F locally and may find A. No other cross-site introductions. | A↔D can directly chat or share an authorized group. B/C do not see D/E/F; E/F do not see A/B/C. Z remains isolated. **Current, subject to routed candidate/port reachability.**                                          |
| T2  | T1 but A's routed UDP query or TCP port is blocked.            | A may fail to discover D, or may discover D but fail to sync; these are different failures.                                | No direct delivery until the required application path is restored or an independently reachable relay route is configured. **Current boundary.**                                                                        |
| T3  | A↔D Tailscale works; A disables bridge discovery.              | Direct A↔D discovery can still work; A is absent from cross-site public relay directories.                                 | Known, authorized A↔D traffic stays direct. Bridge opt-out is not a physical-LAN-only firewall. **Current.**                                                                                                             |

### One or more cross-site post offices

| ID  | Topology and settings                                                                     | Discovery / broadcast                                                                              | Data forwarding and outcome                                                                                                                                                                                                             |
| --- | ----------------------------------------------------------------------------------------- | -------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| R1  | P on X; D on Y has a direct Tailscale path to P; A/B on X and D opt in.                   | P can introduce the opted-in clients to one another. D does not export E/F merely by being on Y.   | A↔D uses P's opaque mailbox if no direct client route exists. P is a single cross-site dependency. **Current model.**                                                                                                                   |
| R2  | R1, but D does not opt into bridge discovery.                                             | D is not a public cross-site listing; A/B cannot infer D from P's LAN.                             | A previously known D may still be reachable on an independently authorized direct or known-peer path. Public listing and delivery permission are distinct. **Implemented boundary.**                                                    |
| R3  | P on X and Q on Y have mutual trust and a permitted Tailscale link; clients opt in.       | P/Q exchange only eligible signed presence over Noise, not LAN multicast.                          | A→D can use P→Q opaque mailbox federation; D drains Q and acknowledges. No direct A↔D IP path is created. **Current model.**                                                                                                            |
| R4  | P/Q are Tailscale-reachable but not mutually enrolled.                                    | They may discover each other's relay identity, but must not exchange client directory/mail data.   | They are independent mailboxes. Automatic trust-on-sight is **not recommended**. **Current boundary.**                                                                                                                                  |
| R5  | P/Q are mutually trusted but Tailscale policy blocks the link.                            | No live federation despite matching config.                                                        | Mail and presence do not cross sites until a permitted route appears. **Current boundary.**                                                                                                                                             |
| R6  | X has P/R; Y has Q; P↔Q only. A prefers P, then P fails.                                  | A still sees R locally; any previously introduced remote presence may expire.                      | R can accept a copy, but cannot reach Q through failed P. Cross-site delivery waits. Adding R↔Q creates an alternate path. **Physical limit.**                                                                                          |
| R7  | X has P/R; Y has Q; P↔Q and R↔Q. A prefers P, then P fails.                               | Directory sync may continue through R↔Q for opted-in clients.                                      | A chooses reachable R; R/Q move ciphertext, D drains and acknowledges. A should later resume P as preference. **Implemented; see the outage evidence in section 9.**                                                                    |
| R8  | X has P/R, Y has Q, Z has S; only P↔Q↔S.                                                  | Eligible presence can propagate only across surviving trusted paths.                               | A→G may traverse P, Q and S as opaque mailbox reconciliation. Q failure partitions X from Z unless another trusted route exists. **Implemented graph model; three physical sites remain conditional.**                                  |
| R9  | X has P/R, Y has Q, Z has S; fully connected relay links.                                 | Each trusted edge can reconcile eligible directory information; no network broadcast domain forms. | More paths improve availability but add pairwise inventory/handshake work; bound and measure at scale. **Design model, not a performance guarantee.**                                                                                   |
| R10 | A on X can directly reach Q on Y via Tailscale, although P is also on X.                  | Q is a genuine directly reachable candidate for A; X's other clients do not gain that path.        | A may choose Q under user preference, but local-first automatic ordering should normally favor P. A remote relay visible only through P should not appear as an ordinary direct choice. **Current; direct routed selection supported.** |
| R11 | P on X and Q on Y run the same binary/flags but have different identities; no trust seed. | Each advertises itself in its own reachable scope.                                                 | Same executable does not create federation. Configure mutual trusted identities and a physical route. **Current boundary.**                                                                                                             |

### Policy, privacy, group and other feature combinations

| ID  | Topology and settings                                                         | Discovery / broadcast                                                                                                                                                                                                                 | Data forwarding and outcome                                                                                                                                                                                                                                                                   |
| --- | ----------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| S1  | A is public locally, relay use on, bridge discovery off.                      | A announces directly but is absent from the public cross-site directory.                                                                                                                                                              | Known-peer legacy mail may still use a relay; v3 federated participation is gated by opt-in. **Current.**                                                                                                                                                                                     |
| S2  | A turns **Use post offices** off while P/Q remain federated.                  | Direct discovery is unchanged; UI disables the bridge switch. The core now clears prior relay introductions and gates directory participation even if bridge-on remains saved.                                                        | A stops ordinary mailbox upload/drain and public directory participation. **Focused regression test passes; remote registration expires on its existing TTL.**                                                                                                                                |
| S3  | A enables bridge discovery; B on the same LAN does not.                       | Trusted relays may introduce A across sites, not B.                                                                                                                                                                                   | Remote clients cannot infer B merely because it shares A's LAN or group. **Current privacy boundary.**                                                                                                                                                                                        |
| S4  | A is invisible or a private contact.                                          | No public bridge registration; private authorization rules apply separately.                                                                                                                                                          | A relay has no automatic exemption to reveal A. A known contact still needs the relevant authorized route. **Current boundary.**                                                                                                                                                              |
| S5  | A sends to offline D through P/Q.                                             | A directory entry may expire while ciphertext remains in a mailbox.                                                                                                                                                                   | D drains when online, if a copy and route survive. Thirty days is an upper bound, not guaranteed storage. Relay custody does not mark Delivered. **Current.**                                                                                                                                 |
| S6  | A/B/D share a group; D offline; B has **Share a copy** on.                    | Group membership is not advertised by UDP discovery.                                                                                                                                                                                  | D may recover authorized events from B or its own opaque mailbox. P/Q cannot become sync members. **Current model.**                                                                                                                                                                          |
| S7  | Same group, but B disables **Share a copy** and A is offline.                 | Discovery may still show B online.                                                                                                                                                                                                    | B does not serve its retained group history; D needs another authorized sharing member or relay copy. **Current.**                                                                                                                                                                            |
| S8  | A sends a file to D via federated P/Q.                                        | Encrypted offers, consented bytes and sender-observed completion have loopback and dated physical recovery evidence; see [S8](#s8--cross-site-file-offer-and-bytes) and [the evidence tracker](#implementation-and-evidence-tracker). | A card receipt is not file completion. The 2026-10-16 four-host/two-site run verified 130,000 bytes, matching SHA-256 and completion through surviving R→Q→S after preferred-relay outage and sender restart. Three independent sites and arbitrary large-folder workloads remain unverified. |
| S9  | A calls D across sites.                                                       | Signaling may use available application paths.                                                                                                                                                                                        | Media requires an independent WebRTC ICE route. Sites can provision TURN alongside P/Q. Confirm the selected ICE pair and remote playback. **Current boundary.**                                                                                                                                                  |
| S10 | A has two devices, one on X and one on Y.                                     | Each device has its own presence, settings and identity under one account.                                                                                                                                                            | Roster groups the devices by account; delivery and recipient receipts remain device-specific where required. Full sibling history/settings sync needs its own authenticated path. **Current boundary.**                                                                                       |
| S11 | Two trusted relays hold duplicate copies of one event.                        | Directory may contain multiple routes to one verified device.                                                                                                                                                                         | Recipient validates and deduplicates by event identity; the UI shows one person/device, not one entry per relay. **Required deduplication invariant; validate each new fallback path.**                                                                                                       |
| S12 | Accepted group members span X, Y and Z; B↔C and D↔E use Tailscale; no relays. | Only directly connected member pairs discover each other; LAN rosters do not cross.                                                                                                                                                   | A→B→C→D→E→F can propagate by authorized group-log reconciliation while each bridge holds and shares its copy. Six-member Noise/TCP loopback coverage verifies the chain; physical three-site Tailscale coverage remains pending. **Implemented / physically conditional.**                    |

### Illustrated walkthroughs for every catalog case

The diagrams below show an **example operation**, not a permanent socket or an IP route for every drawn pair. Solid arrows are application discovery/sync or direct data as labeled; dotted arrows are optional or failed operations. A missing arrow means that operation cannot be inferred from the topology. Each example assumes accepted conversation permissions where a chat/group event is shown. The quick tables above remain the index; these walkthroughs explain the sequence.

#### L1 — one LAN, no post office

On Windows, discovery joins the multicast group on loopback as well as the active IPv4 adapters so co-resident app and CLI processes can discover one another. Public announcements explicitly select each available IPv4 interface rather than relying on the default multicast route; an unavailable adapter does not prevent sends on healthy adapters. The visibility gate and physical-LAN-only scope still apply before sending, and each multicast packet has a TTL of one.

```mermaid
sequenceDiagram
  participant A as A / LAN X
  participant B as B / LAN X
  participant C as C / LAN X
  A-->>B: Signed LAN presence, B verifies A
  A-->>C: Signed LAN presence, C verifies A
  A->>B: Direct Noise/TCP group event G1
  Note over C: C was offline during A's send
  C->>B: Later: reconcile accepted group log
  B-->>C: Missing event G1
```

**Result:** C receives G1 from B if B retained it and **Share a copy** is on. For a direct A→B message, B's authenticated receipt—not the LAN announcement—marks delivery. Without a later reachable holder, C continues waiting.

#### L2 — one mailbox-only relay on the LAN

```mermaid
sequenceDiagram
  participant A as A
  participant P as Relay P
  participant B as B
  A->>B: Attempt direct event M2
  Note over B: Offline
  A->>P: Upload B-encrypted opaque M2
  B->>P: Later: drain mailbox
  P-->>B: Copy M2
  B-->>A: Authenticated receipt
```

**Discovery:** A/B still learn one another locally; P announces only its own relay identity. P has no bridge directory, so it does not introduce a client from another LAN. P's acceptance is bounded custody, not B's receipt.

#### L3 — relay exists but sender disables relay use

```mermaid
sequenceDiagram
  participant A as A / relay use OFF
  participant P as Relay P
  participant B as B
  A-->>B: Signed local discovery
  A->>B: Direct Noise/TCP message M3
  Note over A,P: A does not upload or drain mailbox data
```

**Result:** B receives M3 directly when online. If B is offline, A waits and retries after a direct route returns; P's mere presence cannot override A's relay-use choice.

#### L4 — three trusted, equal relays on one LAN

```mermaid
sequenceDiagram
  participant A as A
  participant P as Preferred P
  participant Q as Relay Q
  participant R as Relay R
  participant B as B
  A->>B: Try direct event M4
  A->>P: Optional B-encrypted custody copy
  P-->>Q: Trusted v3 mailbox reconciliation
  Q-->>R: Trusted v3 mailbox reconciliation
  B->>Q: Later: drain reachable copy
```

**Discovery:** each relay advertises its own identity; opted-in client presence may be exchanged through their authenticated directories. The relays are equal in role but have separate keys/endpoints. B still receives one validated event even if several relay copies arrive.

#### L5 — three relays without mutual trust

```mermaid
sequenceDiagram
  participant A as A
  participant P as Relay P
  participant Q as Relay Q
  participant B as B
  A->>P: Upload B-encrypted M5
  Note over P,Q: No federation: P does not copy M5 to Q
  B->>Q: Drain Q: M5 absent
  B->>P: Drain P: M5 present
```

**Result:** Q can still be an alternate relay for a _new_ upload if A reaches it, but Q cannot serve the old P-held copy without federation. B must contact the holder or wait for A to retry elsewhere.

#### L6 — local multicast is blocked

```mermaid
sequenceDiagram
  participant A as A
  participant B as B
  A--xB: Multicast announce blocked
  A->>B: Bounded local unicast probe / manual candidate
  B-->>A: Fresh signed response, if UDP allowed
  A->>B: Identity-pinned Noise/TCP event, if TCP allowed
```

**Result:** unicast can recover discovery, but blocked application UDP or TCP still prevents the corresponding step. Two machines sharing a Wi-Fi name is insufficient evidence of reachability.

#### L7 — three completely isolated LANs

```mermaid
flowchart LR
  subgraph X[LAN X]
    A[A] --> B[B]
  end
  subgraph Y[LAN Y]
    D[D] --> E[E]
  end
  subgraph Z[LAN Z]
    G[G] --> H[H]
  end
```

**Operation:** A, D and G announce signed presence only within their own permitted local scopes. A→B, D→E and G→H can use direct encrypted sync. There is no X↔Y↔Z edge, so neither an opt-in switch nor a group membership record can deliver an event across the sites.

#### L8 — app and post office on one computer

```mermaid
sequenceDiagram
  participant A as App A on host H
  participant P as Relay P on host H
  participant B as B on same LAN
  A-->>B: Advertise A's app identity/address
  P-->>B: Advertise P's relay identity/address
  A->>B: Direct message M8
  A->>P: Optional B-encrypted custody copy
```

**Result:** B sees A as a person and P as infrastructure. A and P may show different interface IPs or ports; their distinct identities and roles matter more than the shared host. P is excluded from B's group-member picker.

#### T1 — one direct Tailscale client pair across LANs

```mermaid
flowchart LR
  subgraph X[LAN X]
    B[B] --- A[A]
    C[C] --- A
  end
  subgraph Y[LAN Y]
    D[D] --- E[E]
    D --- F[F]
  end
  A <-- "signed routed query; direct Noise/TCP event" --> D
```

**Operation:** A finds B/C locally and D through D's known Tailscale candidate. A sends D a direct encrypted message and D returns a receipt. B does not learn D/E/F through A; E does not learn A/B/C through D. A and D can sync an accepted group, but neither forwards all LAN discovery.

#### T2 — Tailscale machine reachable but application port blocked

```mermaid
sequenceDiagram
  participant A as A / LAN X
  participant D as D / LAN Y
  A--xD: UDP discovery query blocked
  Note over A,D: Or: signed query succeeds but Noise/TCP dial is blocked
  A->>D: Retry only after a valid route or relay path exists
```

**Result:** Tailscale status alone cannot place D in A's verified roster or deliver a message. A known identity does not manufacture a working application port; a separately reachable post office could provide a different route if configured.

#### T3 — direct Tailscale link with bridge discovery off

```mermaid
sequenceDiagram
  participant A as A / bridge OFF
  participant D as D / direct Tailscale peer
  participant P as Post office P
  A->>D: Routed signed discovery query
  D-->>A: Signed response
  A->>D: Direct Noise/TCP event
  Note over A,P: No A public directory registration
```

**Result:** A and D can communicate directly even though A is not publicly introduced by P. Turning bridge discovery off limits relay directory visibility; it is not a firewall against a directly reachable permitted peer.

#### R1 — one relay reachable from two LANs

```mermaid
sequenceDiagram
  participant A as A / LAN X
  participant P as P / LAN X
  participant D as D / LAN Y
  A->>P: Opt-in signed directory registration
  D->>P: Tailscale: opt-in signed registration
  P-->>A: Introduce D's verified identity/relay path
  A->>P: Upload D-encrypted event M1
  D->>P: Drain M1 over its own Tailscale path
```

**Result:** D's LAN neighbors E/F do not register merely because D can reach P. P cannot create direct A↔D TCP reachability; it is the mailbox path here. If P disappears, this single-relay cross-site route stops until P or another independently reachable route returns.

#### R2 — the remote client declines public bridge discovery

```mermaid
sequenceDiagram
  participant A as A / LAN X
  participant P as Bridge P
  participant D as D / bridge OFF
  A->>P: Query public directory
  P-->>A: No public D entry
  Note over A,D: A known, authorized D could use a separate valid route
```

**Result:** P does not advertise D's identity to A. A cannot infer D from D's LAN membership. A pre-existing contact/route is a separate question: opt-out of public listing does not itself delete an already authorized direct address or known-peer mailbox path.

#### R3 — two mutually trusted relays across LANs

```mermaid
sequenceDiagram
  participant A as A / LAN X
  participant P as P / LAN X
  participant Q as Q / LAN Y
  participant D as D / LAN Y
  D->>Q: Opt-in signed registration
  Q-->>P: Trusted Noise federation: D presence
  P-->>A: Introduce D via relay route
  A->>P: Upload D-encrypted M3
  P-->>Q: Reconcile opaque v3 mailbox copy
  D->>Q: Drain M3, validate and store
  D-->>A: Recipient receipt by an available route
```

**Result:** No LAN multicast or plaintext crosses P↔Q. A knows D as an introduced Mesh Talk identity, not as a fabricated LAN neighbor. A's delivered status requires D's validated receipt.

#### R4 — relays can see one another but are not trusted

```mermaid
sequenceDiagram
  participant P as P / LAN X
  participant Q as Q / LAN Y
  participant A as A / LAN X
  participant D as D / LAN Y
  P-->>Q: Discover relay candidate identity
  Note over P,Q: No mutual federation enrollment
  A->>P: Upload D-addressed event if D is already known
  Note over P,Q: No authorized directory/mailbox exchange
```

**Result:** A Tailscale link and matching relay software are insufficient. P and Q remain independent stores, so P's copy does not appear at Q. **Rule:** automatic candidate discovery must not silently grant federation trust.

#### R5 — relays trust one another but the routed link is blocked

```mermaid
sequenceDiagram
  participant A as A
  participant P as P / LAN X
  participant Q as Q / LAN Y
  participant D as D
  A->>P: Upload D-encrypted M5
  P--xQ: Federation UDP/TCP blocked
  Note over P,D: M5 remains at P within retention/capacity limits
  P->>Q: Retry when permitted route returns
```

**Result:** Identity pins authorize exchange but do not provide IP reachability. Q cannot serve D's new mail or presence while the link is down; stale directory entries must expire rather than pretend D is freshly reachable.

#### R6 — preferred relay fails; fallback has no onward route

```mermaid
flowchart LR
  A[A] -. "preferred P failed" .-> P[P offline]
  A -->|upload M6| R[R reachable]
  Q[Remote Q] --> D[D]
```

**Result:** before the outage P had the only route to Q; after P stops, the diagram has **no R→Q edge**. A can hand encrypted M6 to R, but R cannot reach Q. D does not receive M6 now, and no recipient receipt exists. R holds it only within capacity/age limits; A must retain retry work. This is **local relay failover without cross-site continuity**.

#### R7 — preferred relay fails; fallback has its own remote route

```mermaid
sequenceDiagram
  participant A as A
  participant P as Preferred P / offline
  participant R as Alternate R
  participant Q as Remote Q
  participant D as D
  A--xP: Upload M7 fails
  A->>R: Upload same D-encrypted M7
  R-->>Q: Trusted federation over R-Q link
  D->>Q: Drain M7
  D-->>A: Validated receipt
```

**Result:** R is directly reachable from A **and** has a surviving R↔Q route. This is the topology that makes cross-site automatic fallback possible. The shared ordering preserves P for later operations when healthy, and retries preserve original event identity. The physical outage/partition evidence verifies a surviving route; any claim about a particular preference-return timeline needs its own assertion.

#### R8 — three-site relay chain

```mermaid
flowchart LR
  A[A / X] --> P[P / X]
  P <-- "trusted routed edge" --> Q[Q / Y]
  Q <-- "trusted routed edge" --> S[S / Z]
  S --> G[G / Z]
```

**Operation:** opted-in G registers with S; eligible presence must travel S→Q→P before A learns G through this chain. A's G-encrypted event travels P→Q→S as opaque mailbox reconciliation, and G drains S. If Q fails, X and Z lose their only relay chain. **Design model:** confirm multi-hop presence/mail convergence on real independent sites before promising it.

#### R9 — three-site fully connected relay graph

```mermaid
flowchart LR
  A[A / X] --> P[P / X]
  P <-- "trusted" --> Q[Q / Y]
  Q <-- "trusted" --> S[S / Z]
  P <-- "trusted alternate" --> S
  S --> G[G / Z]
```

**Operation:** when P↔Q fails, P can still exchange with S directly; when P↔S fails, P→Q→S may remain. Multiple paths can carry duplicate ciphertext, which G must deduplicate by event identity. More relay links improve route diversity but increase authentication and inventory work; a full mesh is **not** an unbounded scaling promise.

#### R10 — client can reach both a local and a remote relay directly

```mermaid
sequenceDiagram
  participant A as A / LAN X
  participant P as Local P
  participant Q as Q / LAN Y via Tailscale
  A-->>P: Signed local relay discovery
  A->>Q: Routed signed relay discovery
  Q-->>A: Verified Q identity and endpoint
  A->>P: Automatic local-first upload for M10
  Note over A,Q: Explicit healthy Q preference may reorder candidates
```

**Result:** Q can be a valid direct choice for A because A itself has a permitted Tailscale path to Q; B on A's LAN does not inherit it. A relay visible _only through P_ is excluded from new direct choices; an existing saved indirect preference remains visible as unavailable.

#### R11 — equal binary and flags, but missing trust configuration

```mermaid
sequenceDiagram
  participant P as P / LAN X
  participant Q as Q / LAN Y
  P-->>Q: Signed candidate discovery, if a route exists
  Note over P,Q: Unique identities, no mutual federation pins
  P--xQ: Directory/mailbox exchange refused
```

**Result:** two `--post-office --bridge` deployments are not automatically one federation. Give each host its own persistent identity and reachable endpoint, then enroll trusted identities on both sides. Identical keys would be a deployment error, not equality.

#### S1 — relay custody on, public bridge discovery off

```mermaid
sequenceDiagram
  participant A as A / LAN X
  participant P as Post office P
  participant D as Known D
  A-->>P: Discover P as infrastructure
  Note over A,P: No A public bridge registration
  A->>P: Known-peer D-encrypted legacy mailbox copy, if eligible
  D->>P: Drain a known mailbox, if reachable
```

**Result:** A can remain absent from cross-site public introductions while still using eligible known-peer mailbox paths. D cannot discover A merely by asking P's public directory. Direct LAN or Tailscale discovery remains independent.

#### S2 — relay use off with a saved bridge-on setting

```mermaid
sequenceDiagram
  participant A as A / relay use OFF
  participant P as Relay P
  participant B as B
  A->>B: Direct encrypted event M2
  Note over A,P: Ordinary mailbox upload/drain disabled
  Note over A,P: Saved bridge-on flag remains, but core rejects directory refresh
```

**Result:** the core now blocks relay directory participation while relay use is off and clears prior introductions immediately, even when the saved bridge switch remains on. Existing remote registrations can remain visible until their bounded expiry; disabling one client cannot erase proofs already copied by a relay. The focused regression test covers local authorization and clearing, not a remote revocation round-trip.

#### S3 — only one of two LAN neighbors opts into cross-site presence

```mermaid
sequenceDiagram
  participant A as A / bridge ON
  participant B as B / bridge OFF
  participant P as P / LAN X
  participant Q as Q / LAN Y
  participant D as D / LAN Y
  A->>P: Register A's signed presence
  P-->>Q: Trusted exchange of eligible A proof
  D->>Q: Query directory, receive A, not B
```

**Result:** B may still chat locally with A, but B's location beside A cannot enroll B in the remote directory. If D is also a member of a group with B, group membership does not make B publicly discoverable.

#### S4 — invisible device and authorized private contact

```mermaid
sequenceDiagram
  participant A as Invisible A
  participant P as Relay P
  participant B as Authorized B
  Note over A,P: No public A bridge registration
  B->>A: Private/direct contact only if explicit policy and route allow
  A-->>B: Signed encrypted response if admitted
```

**Result:** P has no automatic exemption to publish A's presence. B's knowledge of A's identity is not enough by itself; the relevant private authorization and reachable data path are still required.

#### S5 — remote recipient is offline

```mermaid
sequenceDiagram
  participant A as A
  participant P as Local P
  participant Q as Remote Q
  participant D as D / offline
  A->>P: Upload D-encrypted M5
  P-->>Q: Copy opaque M5 with original arrival time
  Note over A,D: Status remains awaiting D, directory presence can expire
  D->>Q: Later: drain if copy survived retention/capacity
  D-->>A: Exact validated receipt
```

**Result:** D may receive M5 after coming online; the post-office maximum is 30 days and capacity can evict earlier. If every copy expires, A needs its own retained retry work and a new route. P/Q custody does not mean D read or received the message.

#### S6 — offline group member recovers from a sharing member

```mermaid
sequenceDiagram
  participant A as A / group member
  participant B as B / Share a copy ON
  participant D as D / offline member
  A->>B: Signed encrypted group event G6
  Note over A,D: A goes offline, D returns
  D->>B: Reconcile accepted group log
  B-->>D: Missing G6 and required ancestry
```

**Result:** D can recover without A or a post office because B has an authorized retained copy and a direct route to D. A relay copy, if separately enabled, would be another possible source; it never becomes a group member.

#### S7 — the only reachable group holder stops sharing

```mermaid
sequenceDiagram
  participant A as A / offline
  participant B as B / Share a copy OFF
  participant D as D / missing G7
  D->>B: Ask for missing group history
  B--xD: B does not serve its retained copy
  Note over A,D: Need another sharing member or surviving mailbox copy
```

**Result:** B may be online and may have read G7, yet D cannot recover from B under this setting. When A comes back or another authorized holder becomes reachable, D can try that source.

#### S8 — cross-site file offer and bytes

```mermaid
sequenceDiagram
  participant A as A
  participant P as Local P
  participant Q as Remote Q
  participant D as D
  A->>P: Encrypted file offer/manifest event
  P-->>Q: Opaque federation copy
  D->>Q: Drain offer, inspect and consent
  D->>Q: Signed exact-offer decision inside encrypted mailbox
  Q-->>P: Opaque consent copy
  A->>P: Drain and durably validate recipient consent
  A->>P: Encrypted chunk events after consent
  P-->>Q: Eligible chunks, if route/storage permit
  D->>D: Verify dense chunk chain and final hash
  D->>Q: Signed completion after durable verified save
  Q-->>P: Opaque completion copy
  A->>P: Drain exact recipient completion, finish delivery
```

**Result:** an offer or card reaching D is not proof that the file bytes arrived. Consent, size limits, exact chunk confirmation and integrity determine completion. Signed consent and completion now use the existing encrypted mailbox path, so neither client needs a direct listener. A two-relay loopback test covers sender restart, full bytes, exact recipient completion, stale decisions and a failed consent-store write alongside ordinary chat. A physical current-Mac→mac-mini test saves a 4096-byte attachment through the installed relays with matching SHA-256. File-chunk retry uses the shared recipient-aware candidate ordering. A separate four-host acceptance run stops the preferred relay before a 130,000-byte transfer, restarts the sender before consent, saves the exact SHA-256 bytes and validates completion back at the sender through the surviving R→Q→S route.

#### S9 — cross-site call request

```mermaid
sequenceDiagram
  participant A as App A
  participant P as Post office P
  participant D as App D
  A->>P: Sealed device-addressed offer
  P->>D: Live delivery through an eligible office
  D-->>A: Authenticated answer and candidates via live route
  A->>D: Separate WebRTC ICE and DTLS media
  D-->>A: Return audio/video on negotiated media path
```

**Result:** A current relay call route can carry authenticated signaling. ICE still needs a working media path, which may use a separately provisioned TURN service.

#### S10 — two devices under one account

```mermaid
sequenceDiagram
  participant A1 as A1 / LAN X
  participant P as Local P
  participant Q as Remote Q
  participant A2 as A2 / LAN Y
  A1-->>P: Signed presence for device A1
  A2-->>Q: Signed presence for device A2
  P-->>Q: Eligible per-device introductions
  A1->>A2: Authenticated sibling sync, only with a valid path
```

**Result:** the roster may group A1/A2 under one account, but they retain distinct device identities, settings, routes and receipt targets. Ordinary relay visibility does not substitute for full sibling history/settings catch-up.

#### S11 — duplicate relay copies of one logical event

```mermaid
sequenceDiagram
  participant A as A
  participant P as Relay P
  participant Q as Relay Q
  participant D as D
  A->>P: Upload event ID E11
  A->>Q: Retry same event ID E11
  D->>P: Drain E11
  D->>Q: Drain E11 again
  Note over D: Validate and retain one logical event
```

**Result:** the UI should show one message and one verified device, not a row per mailbox or route. Every new fallback/restart path must preserve this deduplication invariant; different outer relay envelopes must not cause duplicate conversation content.

#### S12 — group-member chain across three LANs, no post office

```mermaid
flowchart LR
  subgraph X[LAN X]
    A[A sends G12] --> B[B holds G12]
  end
  subgraph Y[LAN Y]
    C[C holds G12] --> D[D holds G12]
  end
  subgraph Z[LAN Z]
    E[E holds G12] --> F[F receives G12]
  end
  B <-- "direct Tailscale group sync" --> C
  D <-- "direct Tailscale group sync" --> E
```

**Operation:** all six have accepted group membership and the needed keys. A→B is a local signed-event sync; C later pulls G12 from B over their Tailscale edge; D gets it locally from C; E gets it from D over the second Tailscale edge; F gets it locally from E. Each intermediate member must retain and **Share a copy**, and each adjacent pair must discover/authenticate a real route. These intermediaries are actual group members who can read group content, unlike opaque post offices. A need not know every machine on Y/Z, and no LAN multicast or general IP routing crosses sites. If the sole bridge holder goes offline before the next hop copies G12, propagation waits or fails without another holder. **Verified logical topology:** a six-member loopback test exercises five adjacent Noise/TCP hops, sharing off, original event identity, duplicate convergence, outsider/removal denial and a bridge partition/recovery. This is not a physical three-site Tailscale measurement.

## 7. Security, privacy and failure semantics

### Encryption boundary

Direct connections use authenticated Noise/TCP. Conversation events retain their own signing and content-encryption rules. Relay paths add an opaque outer event containing the original signed inner event and metadata. Relays see pseudonymous mailbox/event identities, size buckets, traffic times and authenticated connecting endpoints; they cannot derive the pairwise inner content key from a public directory entry.

Opaque wrapping uses domain-separated key derivation from the device pair, authenticated encryption and padded size buckets. V3 preserves mailbox identity across trusted relays; legacy opaque wrapping also binds the relay. Recipients validate wrapper integrity, inner signatures, event identity, causal constraints and feature permissions. Production relays reject old clear-header event shapes; there is no automatic downgrade that exposes inner metadata to obtain delivery.

This minimizes readable metadata; it does not provide anonymity or eliminate relationship inference. A trusted federation extends the set of operators that can correlate pseudonymous mailboxes. Opaque wrapping has no forward secrecy against later compromise of a pair's long-term X25519 key. Conversation encryption has additional bootstrap and group-distribution limits under endpoint-key compromise; see the [security policy](../SECURITY.md#known-limitations). Public presence is signed rather than confidential. See [metadata privacy](network/post-office-metadata-privacy.md) for the exact cryptographic and migration boundary.

### Independent clocks and ownership

| State         | Owner and lifetime                                                               | Must not be inferred                                                                 |
| ------------- | -------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------ |
| Presence      | Originating client; short-lived signed registration and route observation.       | A long-lived mailbox copy means the client is currently online.                      |
| Relay custody | Each relay; original first-arrival time plus age/capacity limits.                | Federation can renew a copy indefinitely by circulating it.                          |
| Local history | Client storage and local retention/backup policy.                                | Relay expiry deletes all endpoint history, or local history guarantees a relay copy. |
| Delivery work | Sender's durable destination state and retry policy.                             | Relay acceptance retires outstanding recipient confirmation.                         |
| Group copy    | Authorized holder's retained event and sharing policy.                           | A historical exact-have observation is a future availability guarantee.              |
| File decision | Exact recipient/offer/revision durable control state.                            | A stale approval authorizes a newer offer or every attachment from that sender.      |
| Session       | Connection identity, authenticated role/account, policy epoch and idle lifetime. | Previously admitted I/O remains allowed after permission or account changes.         |

### Failure and user-visible outcomes

| Failure                                                        | Correct system behavior                                                                                                                         |
| -------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------- |
| Multicast blocked                                              | Try permitted local assistance/routed candidates; report no discovery if no validated response arrives. Same SSID is insufficient.              |
| UDP discovery succeeds, TCP blocked                            | Preserve the distinction between a known participant and a successful data connection; attempt eligible alternatives or retain pending work.    |
| Preferred relay stops                                          | Retry eligible alternatives. Recipient delivery progresses only through a surviving onward route. Preserve the preference for later operations. |
| Sole federation bridge stops                                   | The graph partitions. Retain permitted bounded ciphertext/local work and reconcile after a route returns; do not claim Delivered from custody.  |
| Recipient is offline                                           | Retained authorized copies may permit later recovery, within independent storage and trust limits. No route/copy means no guaranteed delivery.  |
| Direction or privacy preference changes mid-operation          | Recheck current admission/generation, stop obsolete publication/admission and retain accepted work according to its durable policy.             |
| Directory query completes after cancellation/preference change | Reject or roll back stale results without deleting independently learned routes.                                                                |
| Duplicate paths/retries                                        | Validate and deduplicate stable inner identity; do not duplicate conversation messages or extend origin lifetimes.                              |
| File approval or completion write fails                        | Preserve pending/retry state; never report a durable decision or completed bytes that were not established.                                     |
| Pairing response/adoption interrupted                          | Require a valid new code and the restricted exact-identity recovery path; do not unlock general sync under an obsolete account proof.           |
| Node TCP capacity is full                                      | Bound waiting and reject/defer work on timeout; idle retained connections cannot permanently prevent new progress.                              |
| Every copy expires or is lost                                  | Delivery cannot be manufactured. Recovery depends on a retained endpoint source or a separate backup.                                           |

A deleted local record or recalled event does not recall already copied data from a malicious endpoint. A revoked relay can retain previously observed metadata. Discovery scope is not a network firewall. These boundaries belong in product explanations and security reviews.

## 8. Resource budgets, compatibility and performance

A bounded legacy probe may retire its transport before local inventory preparation
finishes. The next authenticated connection may resume that local selection only
under the same peer, direction, conversation, policy and source stamp. The shared
prepared-view owner charges both memory and SQL storage and releases compaction
leases while idle. Range synchronization and legacy preparation own separate
incomplete selections. A resumed probe still completes the ordered fingerprint
before advertising a count or matching a remote inventory.


### Enforced limits and scheduling

| Concern | Current implementation | Interpretation |
| ----------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Default IPv4 discovery | Multicast `224.0.0.167`, UDP 47474; configurable discovery port. | Custom deployments must make the actual UDP endpoint discoverable/probeable. TCP listen ports are separately advertised/configured. |
| Node-managed TCP capacity | 32 total, up to 30 outbound and 16 inbound. | Counts managed dialing, handshakes, active sessions, retained idle sessions and accept reservations. OS backlog sockets, UDP, WebRTC and separate relay processes are outside this budget. |
| Sticker source and file identity metadata | Installed artwork cache: 128 images / 32 MiB per runtime. Signed identity registry: 20,000 logical messages / 100,000 indexed manifest aliases; at most 64 aliases per binding. Metadata exchanges carry at most eight exact identities; repair scans at most 256 raw file rows per pass. | Cache misses use ordinary bytes; metadata never grants file access or merges messages by artwork/time. Existing consent and exact completion remain authoritative. |
| Capacity wait | 2 s normally, 6 s for phone submissions. | A bound on waiting for a managed slot, not a delivery deadline. |
| Idle sync reuse | Fifteen seconds; at most one idle session per exact identity/endpoint. | Concurrent busy sessions to the same relay remain possible. One-shot protocols dial fresh; no wire multiplexing is implemented. |
| Routed discovery requests | At most 256 pending IP/nonce pairs, expiring after five seconds; desktop inventories interleave both standard service ports within 256 endpoints. | Colocated services cannot overwrite one another's nonce; inventory presence still requires signed discovery and pinned transport authentication. |
| Durable delivery control scheduling | At most two destination retries, one receipt retry and one peer reconciliation; adaptive 15–60 second exchange windows; concurrent direct/relay alternatives. | Independent lanes retain retirement admission and existing TCP limits. Alternatives share a bounded wall-clock window rather than accumulating serial deadlines. |
| Delivery retry pacing | At most 256 runtime-local device/lane cooldowns; failed attempts back off from one to fifteen seconds with up to 250 ms jitter. | Timer wakes do not slide or reset cooldown. Changed exact routes, restored public reachability and local network changes permit prompt recovery. Successful transport work is not recipient confirmation. |
| Client mailbox receive scheduling | At most two active drains plus four separately bounded notification sockets. Modern quiet waits last at most five minutes; legacy receive remains completion plus three seconds. Due metadata is bounded to 256 exact relay keys. | Watch hints wake existing incremental drains. A stalled alternative cannot delay a healthy primary; policy/network changes cancel owned work and release sockets. See event-driven participant mailbox receive below. |
| Roster and routes | Up to 1,024 known peers and eight route observations per peer. | Identity deduplication and route expiry are independent of the managed connection budget. |
| Modern directory snapshot | Up to 1,024 entries. | Only eligible fresh registrations; not a guarantee of all Internet users or a 1,024-member group benchmark. |
| Legacy directory/federation snapshot | 128 entries. | Explicit version negotiation/fallback retains legacy limits on compatible fresh sessions. |
| Client directory scheduling | At most eight concurrent queries across five-second refresh waves; duplicate exact-relay queries suppressed. | Later eligible relays are visited, not permanently skipped after the first eight. Successful results publish without waiting for every stalled candidate. |
| Directory presence | At most 15 seconds. | Origin freshness is not renewed by forwarding. Refresh and network delays can still affect observed liveness. |
| Relay seed probes / reconciliation | Eight concurrent probes and eight relay sync operations, separately. Coalesced durable/directory/route wakes. Local deferrals back off per peer from 100 ms to 5 s until success, independently of route failures. Bounded-batch continuation and jittered idle fallback. | Not a fixed five-second end-to-end convergence promise or a global eight-socket cap for the relay process. |
| Relay storage | Soft limits of 100,000 events and 512 MiB (1 GiB for opt-in indexed builds), with 5,000-event / 16 MiB compaction slack. | After expiry, [capacity eviction](network/post-office-federation.md#ciphertext-eviction) uses local admission order. Offline devices may miss evicted copies. |
| Indexed relay Have memory | Four shared, nonwaiting 32 MiB logical reservations per endpoint. | Reservations span receive/conversion/use; overload is retryable. The 128 MiB accounting budget excludes other process memory and is not an RSS measurement. |
| [Live federation handoff](network/post-office-federation.md#directed-live-handoff) | 64 arrival hints, two outbound slots for distinct neighbours and mailboxes, at most two 1.2 s attempts per hint, two inbound handlers (3 s each), 256 learned mailbox routes for 120 s. Expiry, signed custody and history repair remain independent. |
| Indexed federation staging | 512 outstanding sessions, 262,144 entries and 64 MiB accounted storage; 256 current inbound/eight outbound directions. | Remote inventory and selected local snapshots share charges. Cancellation revokes authority immediately; bounded cleanup releases charges later. |
| Indexed relay maintenance | Separate slices of up to 512 raw producer rows and 512 retained IDs hashed per pass; minimum 10 ms pause and three times slice duration; retry backoff 100 ms–5 s. | Interleaves retention, preparation and cleanup. Pacing is not a total service CPU or hard transaction latency cap. |
| Indexed physical page reclamation | Mode 2; start at 256 free pages, drain to at most 64, up to 64 iterations per eligible slice; 100 ms successful cooldown plus measured duty. | Only already-free pages. One background PASSIVE completion attempt can copy uncapped WAL work; partial transfer/typed contention retries independently at 100 ms–5 s. Page counts and file lengths are distinct from filesystem block release. |
| Maximum relay event age | Thirty days from retained original arrival semantics. | Upper age bound, not minimum guaranteed retention. Forwarding/restart must preserve expiry behavior. |
| Group initial text/sticker seeding | Small-group threshold five members; larger groups normally seed two peers. | Authority controls and file manifests retain their separate fanout rules. |
| Group recovery | At most two active groups, each selecting three peers; coalesced wakes visit up to eight joined channels. Event/deadline-driven local work drains bounded continuations; failed rounds back off from three to sixty seconds, settled repair waits five minutes. Custody retains its independent bounded work and quiet schedule. | Bounded anti-entropy with per-peer deadlines and fair cursor/identity rotation, not immediate all-member broadcast. |
| Group control fanout | At most four concurrent contacts. | A stalled peer must not serialize every healthy member's control delivery. |
| Participant mailbox preparation | Four history owners and two receive-only owners; 30-second meaningful-progress protection; 2 MiB repair-ID state per owner (at most 12 MiB); 64 fixed-expiry completed-work fingerprints with keys of at most 256 bytes. | Receive-only work never prepares history. Busy or contended owners defer admission, while finished, revoked or stalled work remains reclaimable. |

The authoritative constants live in `transport/net.rs`, `node/session_pool.rs`, `node/route_timing.rs`, `node/delivery_runtime.rs`, `node/delivery_retry.rs`, `node/serving.rs`, `node/opaque_relay/incremental.rs`, `discovery/query.rs`, desktop `src-tauri/src/routed_discovery.rs`, `node/bridge_client.rs`, `node/bridge_directory.rs`, `node/channels.rs`, `postoffice/mod.rs`, `postoffice/maintenance.rs`, `postoffice/storage/federation.rs`, `storage/database.rs`, `node/session/have_budget.rs` and `bin/mesh-talk-node/federation_runtime.rs`. Change the implementation and this table together.

### Idle mailbox work and rejected pages

Unchanged discovery heartbeats may reuse intrinsic signature verification from
an exactly equal announcement already admitted to the bounded live roster. This
includes the complete certificate and signatures; changed announcements verify
normally. Current account binding and route/source rules still run, and each
accepted observation keeps its existing presence semantics. Forgetting or
evicting the live proof removes this reuse; historical identity alone is not a
verification cache or current presence evidence.

A network-validation transaction reads each mailbox arrival once and passes that
fresh observation through role qualification. The shared connection guard keeps
it current; repository owner/epoch validation still precedes lifecycle and cutoff
interpretation. Retained/arrival consistency, missing-mailbox semantics and source
failures remain checked on every operation. No observation survives the guard.

Post offices answer whole-mailbox fingerprint probes through the persistent
event log's indexed metadata and cached digest. A probe for unchanged
mail must not export or clone ciphertext history. Appends, retention rewrites and
reopening retain the persistent log's existing cache invalidation rules. Unknown
and empty mailbox probes do not populate the retained digest cache.
Post-office and unfiltered event-log responses select a causal prefix within the
existing frame and burst budgets before cloning ciphertext; unrelated tail
payloads remain borrowed. Custom policy projections retain their admission rules
through the default bounded-export adapter.

The paged network-store contract separates those collecting SDK operations from
bounded ID and event pages. Its unfiltered SQL path reads a covering commit index,
skips peer-known IDs, and fetches headers and bodies only for selected unknown
events. Examined rows and selected bytes have separate budgets. Empty scanning
pages with continuations mean progress, not an empty history. Existing participant
policy projections use an explicit legacy adapter until their own owners adopt
the paged contract.

The SDK's `node::request_round` accepts a caller-owned authenticated
`SecureChannel`, selected conversation and `SyncStore`. The caller retains
admission and disclosure policy responsibility. This existing collecting
compatibility path also lets external acceptance rigs observe a live relay over
its normal authenticated protocol; it does not open retired legacy paths or
acquire a second profile writer lease. Production participant and relay workers
continue to use their bounded network stores.

Durable admission assigns a commit ordinal only after every same-conversation
parent exists. Commit-order export therefore supplies the required topological
prefix even when signed clocks are inverted. Deterministic timeline ordering is
a separate contract. A sync view captures a finite exclusive commit cutoff plus
store, domain, conversation and destructive-generation binding; later appends
belong to a later exchange. Destructive or authorization changes invalidate the
view. No database transaction or mutex spans network I/O.
Ordinary active participant views acquire the existing count-only Profile
compaction lease before capturing their cutoff. Physical Profile reclamation
waits until the view is dropped or parked; a parked custody/prepared cache entry
holds no lease, and checkout reacquires before validating the current binding.
This preserves the finite cut through preparation yields and response export
without weakening privacy, erasure or authority invalidation. History uploads
retain their existing binding/refresh lifecycle, including dormant upload caches;
they do not inherit this ordinary exchange lease.

Retained range selections can still be partially prepared. Cache checkout
requalifies ownership and authority without certifying readiness. Partial
range work and ordered repair continue the captured prefix under a fresh
lease and live view validation. They need no comparison with the latest
append position. Completed independent answers still require exact stamps.
After a signed chunk or availability reply, validate the participant again.
A node-owned independent file selection can return to a vacant slot with
its original cutoff. The next independent checkout compares that cutoff
after activation and again after validating the live view. A mismatch
requires fresh preparation. Never keep a bitmap or a grant across requests.
A late ordinary return may yield to a parked complete source only for the
same scope, nonempty metadata stamp and repository binding, with no returning
snapshot or repair checkpoint. An in-progress receiver also requires a
complete parked receiver. A source subset alone cannot replace that work.
Compare in-memory state under the cache lock and release the loser outside it.
Compatibility
rounds and exact-custody responses enter through the backend's prepared-view
operation, which resumes cached preparation under the same validation,
yielding and cancellation rules used for fresh views. Bounded rounds retain
their preparation limit and unfinished continuation; they do not acquire an
unbounded fallback by reusing a cached selection. An active range token also
describes only its issued root: direct exact-custody handling reuses that view
only after readiness and the current source/authority stamp are qualified.
Otherwise the query uses the prepared responder, preserving the separate range
continuation instead of fabricating a negative answer or closing the stream.

Direct participant fingerprint probes consult the existing bounded projection
metadata cache before constructing a historical selection. Paged summaries are
qualified by the exact current history stamp, including source, identity,
direction and policy dependencies, and share the owner's 128-entry bound with
legacy summaries. Preparation may publish a summary only if its captured stamp
remains current; a finite older cutoff must not be labeled with a later stamp.
Cold or changing observations are cache misses. A summary contains only the
fingerprint, count and protocol requirements; differing summaries still use
fresh bounded reconciliation and ordinary export authorization.

After applying a response, a requester may reuse its prepared Have selection for
outgoing reconciliation only when the backend explicitly supports reuse and a
fresh complete source/authority stamp still equals the captured ready stamp.
Unknown or changed stamps discard that selection before fresh preparation.
Peer-Have-dependent export closure and every page/send check remain fresh; no
store guard or database transaction spans response application or network waits.
This avoids a second identical temporary selection, not durable receive writes.

Paged exchanges retain one ID chunk and bounded event frames rather than all
local IDs. Existing peer Have chunk and aggregate limits remain enforced.
An unavailable current fingerprint bypasses the optional probe; it cannot become
a fabricated digest or an empty-set match. Availability, fingerprints and view
completion never replace a fresh durable custody qualification. Local page or
decode failures abort the exchange while preserving any committed received prefix.
The dedicated post-office CLI uses the direct indexed path. Participant and
collecting SDK paths retain their separate adoption boundary; this does not
establish their startup or resident-memory bounds. The shared endpoint's Have
reservations bound concurrent aggregate reception as well as each individual
peer's existing aggregate limit.

The internal indexed relay policy applies persisted monotonic expiry before an
exact custody result or eligible body read. Its policy views also bind arrival
and cutoff identities; an old view cannot freeze eligibility across expiry,
origin correction or retirement. Capacity charges hidden rows until bounded
reclamation removes them. Temporary pressure requests persistent draining and
returns a local retryable error; a permanently oversized event has a distinct
local resource failure. Neither outcome is a rejected peer event or successful
custody. Arrival removal and graph finalization commit together. The
[storage owner](ARCHITECTURE.md#storage-replay-and-query-budgets) defines these
transactions and budgets. The dedicated runtime's paced maintenance owner
advances reclamation and demanded digests without inline history hashing. Scoped
queue saturation leaves optional fingerprint readiness pending for a later probe;
only explicit federation demand starts global inventory preparation. Typed local
failures do not select older wire versions. The runtime stops admission on a
faulted profile and joins owned work before releasing its lease during
cooperative shutdown.

Empty selected federation slices still validate session, snapshot completion and
resource bounds, but do not rewrite unchanged staging charges. Nonempty slices
retain entry accounting, including duplicate selection and terminal framing;
this does not change event acceptance or persistence guarantees.

### Event-driven participant mailbox receive

Modern receivers negotiate optional `MTOW1` on a dedicated authenticated Noise
connection. The legacy fingerprint envelope carries a domain-separated probe;
only an explicit legacy unmatched response means unsupported. Busy, malformed,
authorization, storage and transport failures remain distinct from compatibility.
The watch observes at most 64 unique mailbox scopes. Its token contains the store
identity, mailbox destructive epoch, eligibility floor and local revision;
unrelated mailbox appends do not invalidate it. A hint neither advances a durable
receive cursor nor acknowledges custody or delivery. Existing `MTOM1` exchanges
still validate and ingest every event.

The receiver observes before draining all captured peers, then waits with that
observation. Unprocessed arrivals during the drain retain a follow-up. The relay
subscribes before comparing its committed predicate, filters unrelated wakes,
and holds no database guard or watch borrow while waiting. A quiet wait expires
after five minutes for bounded reconciliation. EOF and cancellation retire the
socket; a partially read encrypted frame is never recycled. Local committed
business changes and explicit network, mailbox-policy and peer-verification
changes invalidate quiet admission; restricted selection, transport hints and
channel scheduling writes cannot feed their own receive loop. Routine roster
heartbeats do not restart valid watch operations. A newly eligible device,
including one returning after directory expiry, invalidates the previous mailbox
selection after its proof is persisted and policy rechecked. The existing receive
owner coalesces these notifications and rebuilds the scope set. Renewing a live
lease or changing only the gateway port adds no receive work.

An ordinary local commit starts a fixed one-second coalescing window. A
remote wake can already complete a full pass at the new source epoch before
the window ends. Keep such a watch, including any pending remote change, when
the connection owner still confirms that epoch without blocking. An active
drain retains one follow-up. A busy or faulted owner or a changed epoch keeps
the normal repair path. Explicit, membership and network restarts remain
independent.

After a successful full drain the receive owner retains the exact ordered
device list, history-only roles, federation mode, local source epoch and
token-to-peer mapping in the watch. A changed snapshot may select only
affected peers while that evidence matches. Either mailbox selects the whole
peer once. Keep original cursor positions and recheck live authority for each
exchange. Equal tokens, a replaced store, destructive epoch change, revision
regression or a different source require full coverage. A changed scope set
requires fresh observation. Never renew the five-minute full reconciliation
deadline on a delta. Discard the partial socket at the deadline and schedule
a new observation. Incomplete work cannot supply a baseline.

During peer selection, a group whose candidates all have independently
verified DM coverage cannot add a device. Confirm that its projection
needs no repair before skipping repeated checks. Reuse that result only
for the same open owner, group and unchanged work stamp within the
[receive budget](performance-requirements.md). Recompute DM coverage
from both device keys every turn. Mixed groups, stale projections and
uncertain evidence take the ordinary path. This hint grants no permission.

Admit the first changed peer set immediately. After a successful delta,
another revision-only notification for that same set can wait until one
second after rearming. Require the same local source under a nonblocking
writer fence. A changed peer set, eligibility floor or source, a reset
and unavailable evidence bypass this delay. The existing abortable watch
owns the wait, releases its socket first and keeps the observed tokens.
The next pass still checks both applicable mailboxes for each selected
peer, including current consent. Arrivals after the snapshot remain
visible to the next watch. Never delay past the full repair deadline.

During a changed-peer pass, the final fully consumed MTOM1 cursor may
already include a revision newer than the triggering WAIT. Advance only
the matching MTOW1 revision on the same store, mailbox, destructive epoch
and eligibility floor. Require a normal resumed delta with an exact final
cursor and saved receipt, no deferred or session-only work, and no pending
retry or repair. Discard all advances on interruption. Apply them only
after the entire pass succeeds under the original local source fence and
before the original repair deadline. Initial coverage, disconnect recovery
and legacy receive keep the original predicate. Never observe again to
bridge this gap. An append beyond the consumed page must still wake WAIT.

Each pass captures its starting offset once and visits at most eight scopes per
connection batch. The last batch stops at the captured count. Record the next
turn before awaiting each scope so cancellation leaves a fair restart point.
An incomplete pass never admits a quiet watch.

The receive idle allowance includes dial and follows the relay estimate
clamped to 5–30 seconds (five on cold LAN, fifteen on cold routed links).
Only a successfully processed, non-deferred incoming page entry in background
duplex receive renews it. Report a verified retained prefix and an individual
entry at processing time, before another request can suspend the turn.
Negotiation, retries and empty pages do not renew it. Both mailbox forms
share a cap of three allowances, at most sixty seconds. Expiry during progress
drops the stream without penalizing relay health. Foreground pulls and
sibling-only history cannot renew the idle allowance. Pass the original
drain deadline through sibling history so a local yield or preparation
overrun defers locally. Preserve the history timeout for stalled I/O.
After successful negotiation, share the remaining deadline across lease
admission, plan retirement and checkpoint loading. Check it before starting
the read and before advancing to the first delta. Apply the same local
expiry rule to a retry checkpoint save before selecting controls.
An empty control selection still spends local time. Carry its live deadline
through local receipt processing, never across a network wait. Defer before
the next exchange if it expires. Keep a committed mailbox successful even
when the final save exhausts the allowance. A subsequent mailbox then yields
locally without penalizing the relay.
Before a first or retry body GET, check the live idle deadline across
local preparation, including the source binding read. If that work consumes
the allowance, defer locally without counting a GET or advancing that ID.
A verified prefix can still renew the deadline before the next body.
Before resuming a suspended attempt at its previous deadline, reread the
current allowance. Only a renewal can admit another poll. A live local
yield that exhausts the allowance releases the stream without cooling the
relay. A prior overdue network operation retains its failure classification.

Notification sockets have a separate four-socket outgoing budget per participant,
including raced routes, alongside the 32 ordinary TCP slots. Relays
admit at most 64 watch connections inside their existing 256-connection cap.
Ordinary drains retain their two-operation bound. Additional relays or scope sets
that exceed the watch bound use existing fair legacy receive scheduling. Legacy
peers keep their existing three-second completion-based cadence. A failed watch
falls back to bounded ordinary receive while capability retry is deferred; only
explicit unsupported responses receive the longer compatibility retry delay.

A transport disconnect during WAIT on a negotiated watch keeps one chance to
rearm after the next scheduled **full** receive. Discard the socket and delta
mask. Keep the last validated tokens only for the same live source, ordered
peers, roles and federation mode within the original repair deadline. A known
watch slot and a complete receive are required. Reauthenticate on a fresh
socket and compare against the pre-receive tokens so arrivals during recovery
remain visible. Spend at most the ordinary three-second delay on rearm.
Failure leaves the next ordinary receive due from full receive completion.
Allow one such attempt per 30-second cooldown and require a valid WAIT reply
before another attempt on that observation. Busy, malformed, truncated,
denied and timed-out requests retain ordinary fallback.

### Incremental opaque mailbox synchronization

The authenticated capability probe checks current role readiness, retention,
arrival and repository lifecycle in one policy transaction. It advertises
support for one scope on that connection. An empty mailbox may receive its
first event while the reply is in flight. Open no finite history view for
this exchange and carry no eligibility result into a later request. Each
delta page and body fetch checks current availability and its own cursor.
Finite history views retain their original first-arrival and epoch checks.

When bridge discovery is enabled and the exact recipient has only relay routes,
publish the federated mailbox first for a targeted history confirmation. This
lets cross-site replication begin while the office-local copy is still being
processed. Keep both scope checks, the existing generation fences and the same
two sequential exchanges. Direct routes, unrelated history and ordinary drains
retain their existing order. A route hint can select order only. It cannot
authorize a transfer or prove custody or recipient delivery.

Within a modern federated history publication, an explicit target may be
sent ahead of older rows once the current recipient's prepared selection
authorizes it. Retain the result only on that stream. It cannot move the
ordinary page, sparse acknowledgements, resume row or dispatch prefix until
the canonical scan reaches its rank. Keep the final fresh custody check and
both mailbox scopes. The receiver still enforces dependencies, so a missing
parent may delay admission even when the wrapper arrives first.

After a budgeted priority send and ordinary progress, remember only which
inner ID took the early slot on that pending dispatch. Resume the ordinary
order for the same target only after validating the selection, relay binding,
order and both remote floors. Another target can go first. Live sends retain
their priority. The hint cannot answer a probe, advance progress or suppress
ordinary dispatch, repair or final confirmation.

A saturated background selection can [combine nearby releases](architecture/scheduled-work.md)
when the interrupted page is dense. A rank bound estimates scheduling
opportunity only. The next stream must validate its view, select rows and
reserve actual probes again.

For modern group control recovery, the worker admits at most 64 selected
history IDs and 64 pre-upload wrapper checks per rolling 30 seconds in total.
Start both limits at 32. Only an acknowledged history upload permits the
full allowance for the next 30 seconds. Retain both queues on every rate
change, even when occupancy exceeds the reduced allowance. A successful
existence probe alone leaves the lower rate in force. After 128 contiguous
acknowledged ranks, quiet recovery admits one full 16-row intermediate
page per rolling window. Use the same limit for a continuation after
eight full held pages across that worker, even with a short prefix.
Only the current order's verified ranks establish progress. The shared
count expires after 90 seconds without such a page and clears on an
acknowledged upload. First pages, sparse pages, priority targets and
terminal pages retain the ordinary allowance. Keep probe reservations
independent so a two-part record can complete. The lower rate never certifies a missing rank.
After 16 full held pages across a worker, space ordinary dense middle
pages with more than 32 remaining ranks at least 60 seconds apart.
A reservation consumes this allowance. A new group can still start, and
an actual upload clears the limit. See the
[scheduling rules](architecture/scheduled-work.md).
After 256 contiguous acknowledgements a quiet group may yield one
additional window on a refused middle page under the
[background history limits](performance-requirements.md). Keep the
shared release and all authority and receipt requirements unchanged.
Reserve an entire batch before the first request, including both parts
of a segmented record on first upload or repair. Each newly written part
still requires its own durable HAVE acknowledgement outside the check
budget. A refused batch leaves
the group pending and releases the connection. Reuse only acknowledged
ranks with a current local selection, matching remote binding and
nonregressing floors. Preserve holes in the selection. No budget state
survives worker retirement. Direct synchronization, explicit confirmation,
profile publication, inbox drains and file dispatch have separate owners.

The account operation queue has an independent window of the same size
shared by both workers. Apply it to background publication on both mailbox
generations, including when the latest committed message still needs a
custody check. Only the matching, unexpired live request bypasses this
history window. Use the original 15-second deadline across preparation and
all relay recipients. On expiry stop polling that publication, release the
unfinished connection and defer the revision to budgeted recovery. Let
direct delivery finish independently. A [bounded relay cursor](architecture/scheduled-work.md)
can skip previously finished recipients of that interrupted traversal.
It never establishes custody or relaxes checks for remaining recipients.
Local expiry proves neither custody nor peer
failure. Preserve the final exact confirmation and the original fanout
revision across local refusals. The account queue retains a starting
recipient index only while pending. It never infers custody from that index.

The runtime profile publisher uses the peer's device DM for relay fallback.
Its concurrent attempts share a third independent window of the same size
for modern history work. Preserve the order, receipt and quiet-proof rules
of both mailbox generations. Return a local refusal to the profile owner
with its release time. Direct profile delivery retains its own admission.

For a known contact, keep the IDs returned while preparing the current
signed card, its dependent avatar and any publishable status or clear.
On a modern mailbox with a larger selection and no active history cursor,
check those IDs against the recipient's ready export. Deliver just the
authorized records in dependency order. A contact publication may reuse
an inactive publisher's ready local export after rechecking the exact
recipient, source and selection. Keep progress, remote evidence and
admission separate for each mailbox. Each required mailbox must finish
its own publication or have a matching completion. Leave ordinary DM ranks
and whole-history receipts untouched. An older interrupted history cut
can still finish, but its unrelated results cannot settle a newer profile.
Keep sibling reconciliation, legacy negotiation and missing prerequisites
on their existing paths.

When the runtime history cache is full, first find an eligible inactive
owner. If admission would block, leave both hint queues untouched.
Otherwise claim the incoming scope's completion or continuation before
retiring the victim. This preserves the FIFO head on a full rotation.
An entry still needs the usual source, selection and remote checks.

Modern history publication on a host TCP connection may send up to eight
existing durable HAVE requests for consecutive selected single-part wrappers
before reading their replies. Check the live source before every send.
Match each answer to its ordered mailbox and outer ID and recheck transport
and sender permission after each wait. Stage only the answers. Check the
current source and permission again once all answers arrive, before recording
any miss or progress. Discard the stream and the entire uncommitted window
on failure. Only a fully checked window may advance the
consecutive positive prefix. Repair misses through the normal upload path and
recheck positives beyond a gap. Stop before an early target or an uncertain
wrapper shape. Keep controls, files, segmented bodies, legacy exchanges,
unbuffered streams and final exact custody checks sequential.

For an individual negative reply, check sender permission immediately.
When the reply requires a fresh body, the selected event reader checks
the current history view before reading. For one wrapper, include local
wrapping in the same synchronous step and check the view again at its
end. Release the log and selection locks before wrapping. Discard the
result if the export changed. Do not yield, send or advance the cursor
during this step. Keep sender permission live before sending and recheck
the view and permission after acknowledgement. Segmented uploads still
require separate admission for each part. A missing upload view requires
a fresh selection.

Modern participant-to-post-office exchanges negotiate the optional `MTOM1`
mailbox capability on the authenticated Noise connection before requesting
indexed deltas. The probe uses the existing fingerprint request envelope;
legacy responses retain the existing protocol on the same connection. Malformed
responses, transport errors and local storage failures are errors, not evidence
that the peer supports only an older version. Each negotiated request remains
bound to that connection's exact mailbox and existing aggregate resource limits.

The remote cursor binds the store UUID, mailbox, destructive epoch, arrival
incarnation and a finite commit window. Ordinary appends in other mailboxes do
not invalidate it. Idle comparison reads indexed metadata without loading
historical event bodies or updating polling timestamps. Pages contain at most
64 IDs; exact event requests obey the encrypted frame budget before fetching a
body. An incoming page can advance up to 16 consecutive IDs already backed by
retained local events in one bounded lookup turn. A missing or unreadable hint,
pending ID or active repair owner returns control to the existing per-event
path. The exact retained-event lookup also checks its conversation lifecycle.
If the lookup proves a miss, the receiver may claim that exact mailbox and
outer ID before releasing the receive cache and log. Only the immediately
following individual receive may skip the duplicate lookup. A failed probe,
busy claim or retry requires fresh evidence. Direct, semantic and session
checks remain independent. A miss never advances a cursor.
Optional retained mapping inserts and their bounded counters share the
transport-hint write scope. These writes preserve existing consent quiet
evidence. The guard denies changes to the cache owner identity and any
business tables. Unknown or ordinary durable writes still invalidate hints.

Outbound history publishes optional retained hints in batches of up to 16
acknowledgements. An interrupted page can lose its buffered hints and recover
through ordinary reads. Local history validation reads the published order
pointer and its job together and still checks it against current scope metadata
and the captured generation after network waits. Each participant validation
reads the view binding and authority revisions together. A history upload also
requires its current logical job and at least the captured prefix length under
that guard. Reject replacement of the captured generation during validation.
Check runtime policy after releasing the database. Ranked header reads share up to
256 entries per repository. Reuse requires the same order job, rank and database
source epoch. Each finite view applies its own commit cutoff.
The legacy membership prepass may classify consecutive raw header kinds
under one validated guard. Check each rank and cutoff, reject holes, and stop
at the first event requiring the membership reducer. Keep the cursor and any
pending control header in the existing preparation progress. The repository
never evaluates membership policy. During selection the legacy reducer may
also skip consecutive excluded headers up to the first required control,
charging the same [turn limits](performance-requirements.md).
Public selection can collect a bounded run of headers that cannot be sealed
receipts. Stop before a possible receipt or control and retain that header
for individual processing. After releasing storage, apply live policy and the
profile size limit in rank order. Only the existing selection owns progress.
For content runs in selection, the repository returns persisted
parent membership and the unresolved parent identity. The participant checks
earlier accepted rows in the same turn before deciding each child. Release
storage before evaluating live authority. No run crosses a preparation step,
a receipt classification or a membership change.
In a non-closing Modern run, use one source check for the bounded set of
historical event permissions. Match the exact event ID and retain live device
checks for each row. Discard all answers on return. Closing views retain
individual ancestry checks.
Index parent and permission results by input position within the current
run. An absent permission denies that slot. A missing or extra parent
relative to any header invalidates the page before policy evaluation.
Requested exports and receiver range preparation validate the view on entry
before checking readiness. A nested preparation step in that same synchronous
turn compares the validated observation with the resulting state and checks
live policy. Ordered repair still revalidates after fetching the selected page.
A standalone validation may reuse its own successful repository check on the
same leased connection. Each repository retains the last conversation's
scalar history binding, one published causal order and one set of network
authority revisions. A published file book retains one pair of offer and sent
scope revisions after checking its account and adoption generation. Clones
of that book share the pair. Migration handles always query the database.
These observations require both
the same committed MAIN file version and the same source epoch. Reads inside
transactions inspect the current SQL rows. Runtime authorization, file consent
and the exact relay custody probe still use their respective owners. The participant requests
missing bodies one at a time. Retirement, expiry, replacement and destructive
changes reset the cursor through the
existing post-office policy owner; a cursor cannot extend retention.

Paged fingerprint metadata keeps the newest admitted revision per principal,
conversation and sync mode within the shared cache bound. Reuse still requires
the exact fresh authority stamp. When returning a validated finite view's own
metadata, the captured stamp may only suppress a duplicate cache insertion.
It cannot supply the response or qualify a new entry. With no retired selection work, admission
skips the separate guarded cleanup transaction. Outgoing history warms authenticated wrapper hints for one page of up to
16 selected IDs. The page holds both hits and misses to avoid a second
storage lookup. Misses expire with the page. Selected controls and history
share up to 12,288 mailbox/inner/outer ID mappings (2,048 per admitted owner
in a single lazily allocated cache) from
authenticated mappings or accepted uploads. Both paths recheck current
permission and relay custody. At capacity, each new pair replaces one
slot. Disperse replacement groups across alternating halves of the cache
and keep up to 16 consecutive replacements together. Hits and changes to
an existing mapping leave the replacement position unchanged. The mappings
survive upload-view eviction and expire on node exit. Each mapping may
also retain the envelope shape and one tail ID from local
segmentation. A warm two-part upload probes the tail and head independently
under current authority. A miss returns to the selected body and repairs
missing parts. For file dispatch, publication and duplex exchange, match
both reconstructed IDs and continue in tail-first order without repeating
earlier probes in that exchange. Each newly written
part still needs its own durable confirmation. Eviction discards the shape
with its mapping. File dispatch retains the last accepted row when a competing upload
evicts its prepared view. It shares the existing 64-prefix limit with history
publication. Park a resumable plan under its local selection ID in the
existing bounded plan cache. Ordinary checkouts for the same recipient and
conversation cannot consume that plan. Cancellation before checkout returns
the unused prefix on eviction. File dispatch resumption requires the same
ready selection, source stamp and
authenticated relay binding, with both relay progress counters at or above
their saved floors. Replacement, rollback or a changed source restarts the scan. The target still requires an authenticated custody check. A missing or unreadable hint follows
the existing authenticated send path.

Outgoing history first compares an exact authorization-qualified source stamp.
Unchanged completed views read no historical bodies. For a selected historical event with a cached
wrapper ID, only one custody probe is needed per upload attempt. A negative
answer leads to the authorized body read and upload. The current source and
upload authority are still checked around network awaits, with the projection
locked before the upload entry. When export eligibility has no
peer-Have-dependent ancestor closure, changing the peer's Have only changes the
read filter and cursor binding: it neither stages those IDs in SQL nor rebuilds
completed export flags. Closure-dependent sibling/own exports retain exact-Have
preparation. Source, policy and selection validation remain current, and unchanged
row flags are not rewritten while the bounded worker still advances its cursor. Changed views prepare a
finite canonical metadata prefix through the existing participant selection
owner, retaining causal, privacy, sibling and file-consent checks. Ordinary
appends extend a valid completed prefix; invalid authority or ordering rebuilds
the selection. Incomplete cached views must also be revalidated before reuse.
When competing publishers displace an unfinished upload, the cache keeps at
most 64 publication cursors containing IDs, a rank and a source stamp. A
returning publisher can continue from its cursor only after reacquiring the
same prepared SQL selection under the same source stamp. Discarding the cursor
or rebuilding the selection starts a fresh scan. These cursors hold no storage
leases and provide no evidence of current custody.
The channel checkpoint owner can prepare this captured prefix without publishing
it as the current whole channel. Background and network preparation share
immutable event/canonical-job graph answers; each caller still checks its own
source guard. Ordinary appends therefore cannot make the two consumers restart
each other's graph work. Legacy future-cut changes retire those answers through
the existing bounded cleanup owner. Cold preparation yields between bounded
turns so other runtime work can progress.
An unfinished ancestry selection retains its stricter exact source revision.
After a safe append, the current decision owner atomically retires and clears
only its obsolete cached selection, charges a bounded pending turn, and reissues
the real ancestry query. Old parent bindings and mismatched query scopes remain
stale; discarding scratch never publishes a predicate answer.
The node retains at most four scoped history-view owners and two independent
receive-only owners, with at most 16 selected outgoing history IDs and 64 recent
result hints per exchange. Receive-only owners never acquire a history view;
large outgoing history cannot consume their admission capacity. Each lane
enforces its own bound and preserves busy ownership through cancellation.
On successful receive admission, reclaim the incoming key before displacing
the oldest idle owner. Keep at most eight displaced, settled cursors in
FIFO order per node, each with an exact relay, recipient and mailbox key
of up to 256 bytes. Exclude partial windows, pending IDs, repair work,
session exceptions and upload state. Discard on a privacy generation
mismatch, explicit invalidation, overflow or restart. The ordinary hot
receipt checks and fresh remote delta still apply. These positions carry
no lease, payload, authorization or delivery evidence.

Outgoing message, group-control and group-file custody use an explicit
history-publication intent on indexed relays.
It probes fresh remote incarnation/destructive metadata and publishes authorized
history plus identity supplements, without processing incoming IDs, resuming inbox
repairs or republishing unrelated receive-consent sweeps for every file. Its fresh
remote probe still returns one bounded metadata page. Indexed private-file dispatch
selects the account identity for its exact file and recipient manifest. A group-file
dispatch has no private manifest identity to look up. The upload rechecks the
selected identity against the current recipient projection. The
participant runtime's independent mailbox drains import approvals, refusals and
completion; custody callbacks still check their latest durable state before
sending. A purpose-specific local hint key uses the same bounded owner and
receipt encoding, leaving old duplex cursors and pending repair records untouched.
Remote reset still invalidates outgoing completion and requires actual renewed
custody. Legacy negotiation retains its existing duplex behavior; global receive
permissions and default duplex callers are unchanged.
Admission prefers inactive completed
or empty entries. An unfinished view retains its slot for 30 seconds after actual
preparation or acknowledged upload progress; new scopes defer while all slots
hold protected work. Acquiring or repeatedly validating a view does not renew
this deadline. Privacy-generation changes and expired progress permit bounded
reclamation; current authority is still revalidated before reuse and publication.
Evicted owners retire after releasing the cache guard, so SQL cleanup does not
run while global cache admission is locked. Contended entry locks defer that
entry without blocking unrelated admission. Bodies are fetched and wrapped
only for selected IDs without confirmed wrapper custody.
An evicted, fully prepared history selection may park in the existing shared
prepared-view cache under its exact full recipient, conversation, mode and
current history/authority stamp. History and ordinary protocol plans have distinct
purposes within the same entry/byte budget and active-selection admission.
Parked history plans release their reducers; changed sources prepare afresh.
Incomplete, stale, failed or connection-staged plans cannot qualify, and closed
runtimes cannot check out or publish retained plans. Relay cursors, upload ranks
and custody/completion evidence remain with their mailbox owners and are never
recovered from this local selection cache.
Terminal export preparation rechecks selection and network authority without
rewriting an unchanged export cursor. Direct framed export and incremental
mailbox upload share this repository rule; consuming another ID page does not
restart or republish completed preparation.
Supplemental identity and consent controls retain independent bounded selectors.
The incremental queue holds identity bundle IDs and references to at most eight
consent offers. Reopen the exact identity binding at dequeue. For consent,
resolve current authority, completion and policy only as far as the first
sendable offer. Start with consent and alternate while both queues have
work so a slow backlog of identity checks cannot consume every turn.
Create the signed selection at dequeue. The remaining
references have no selected decision yet and must observe intervening changes.
Storage errors leave the unselected suffix untouched. A revoked stream drops
outstanding work and cannot certify it. A missing HAVE after a network wait
requires a fresh check of the same event ID before upload. Omit a changed or
revoked selection and rediscover the replacement through the next operation.
Legacy rounds retain their fixed page and current binding checks.

Individually confirmed consent offers may skip repeated preparation and HAVE
queries. Fully checked Pending offers with no previously published control may
also skip background preparation through an explicit NoControlDue scheduling
hint; generic empty, missing/deferred evidence and errors never create one.
Both variants share up to 512 runtime offers. Intern identical full scope
observations within that queue. Charge the scope data, reference counters
and key capacity once per allocation, at most 128 KiB combined and 512
bytes per key. The last offer releases that charge. Distinct remote floors
retain distinct observations even when a newer floor would pass a lookup.
NoControlDue admission never evicts a live confirmed hint. Prefer reclaiming
a negative entry. Under byte pressure, refuse a new scope if replacing one
eligible entry cannot make space. Refusal preserves live entries and permits
normal preparation. Direct include-pending requests remain fresh.
At the offer limit a confirmed admission can replace a confirmation in
bit-reversed rank order (0, 256, 128, 384, ...). Hits never extend lifetime.
Use an independent rank sequence scaled to the number of eligible
NoControlDue entries when reclaiming one. Keep expiry order even when a
sweep has one more pending offer than there are replaceable entries.
An expired interval kept for comparison is reclaimed before live entries
under pressure. Eviction re-enables preparation only.
Match the full relay/recipient/mailbox/intent key, local producer fingerprint,
store UUID, conversation, physical epoch and first-seen identity. The upper
uses relay-domain ordinals. Admission and skipping HAVE for a confirmed
control require the same mailbox revision and a nondecreasing upper.
Only NoControlDue on an established mailbox remains a cache hit
when both values advance. An append cannot create a local decision or
first publication. A delta reset disables reuse for the entire offer page.

When both values advance on an established mailbox, a confirmed head offer
can nominate its previous inner ID and exact wrapper for a durable HAVE.
Check the unchanged local producer and binding again at dequeue. This
probe carries no decision body. A positive reply under the same source
and binding moves only that entry's remote floor. Match its IDs, prior
floor and original check time again after the wait. Leave the local
five-minute deadline and sibling floors unchanged. An append after that
deadline always requires full selection. On a negative reply,
reopen and authorize the exact current signed event before sending.
Drop superseded selections. Missing evidence, rollback, expiry or replacement
restore ordinary preparation. External files and elapsed time remain
subject to the original finite local recheck interval.

After a positive recheck, another append during a watch delta may defer
the same wrapper's HAVE for 30 seconds from that reply. Require the exact
live recheck proof, including the full producer clock, identity, established
mailbox and unexpired original deadline. Initial confirmation alone is
insufficient. Keep the last observed upper and revision separately to
reject regressions and revision changes without growth. Deferral advances
neither confirmed custody nor a timer. Never delay incoming entries.
A new probe disarms the interval before I/O. A reset or unavailable scope
clears it for that mailbox. A full pass always compares against the last
confirmed floor and bypasses deferral. The next eligible pass after 30
seconds may probe again. If the burst stops, the original five-minute
repair still bounds silent loss. No additional wake is scheduled.

At the end of a duplex drain on a guarded TCP connection, the client
may pipeline up to eight consecutive confirmed consent probes once
incoming work, retries and identity controls have drained. Select each
ID against the live producer after the preceding send. Consume every
reply in request order and verify its mailbox and wrapper. Retire an
incomplete or mismatched stream without advancing any offer in the window.
Share one final producer observation across the positive replies, matching
each original proof separately. Queue only the offer and exact decision ID
for each miss. Reopen one per turn and skip a superseded decision.
Other streams and competing queues retain single-request turns.

The fingerprint includes certificate and runtime
policy generations. An owner-qualified runtime work clock observes the current profile's MAIN file
version and non-reset dirty-page write count under its exclusive connection
mutex. Default writes, including legacy mutations through read closures, remain
conservative invalidations. The owner acknowledges only the write interval of
an explicitly guarded derived transaction; preceding
ordinary writes are observed first under the same guard. SQLite authorization
allows that transaction to read current authority and use TEMP scratch, but write
MAIN only through the purpose's closed table set. Selection work owns its nine
`participant_sync_*` selection/progress tables in the same-connection encrypted
`participant_work` temporary pager; only Selection may write that attached schema.
Legacy MAIN copies remain compatible and receive bounded cleanup under the same
512-row allowance as runtime retirement, before another query is admitted.
Pager setup completes before connection publication and restores TEMP-MEMORY
before opaque hint initialization. Connection close discards query progress;
reopen rebuilds it from current authority. MAIN FULL durability, canonical ordering,
policy and mailbox recovery checkpoints are unchanged. Optional transport-hint work owns
`opaque_checkpoints`, `opaque_publication_reserve`, `opaque_publication_prefixes`,
`opaque_wrapper_ids` and
`opaque_checkpoint_usage`, plus insert-only retained hints and their usage
columns. Three writers have separate direct MAIN permissions. The checkpoint
writer owns the three checkpoint buckets and their usage table. The retained
hint writer can append bindings and update only the owner's usage counts.
The wrapper writer can insert, replace a value or evict a mapping and update
usage counts. Before each mutation it forgets the affected key, including
each FIFO victim returned by the existing eviction query, in both batches.
All three preserve unaffected cached results only if the prior stamp still
matches under the writer guard and the commit succeeds. An earlier unknown
write invalidates the entire cache. No writer publishes a speculative value.
Only the session
progress purpose may write the TEMP
`opaque_runtime_session_hints` and `opaque_runtime_session_usage` tables
among derived writers. It cannot write MAIN or other scratch tables. Its
commit generation and the source epoch qualify duplicate-write suppression
independently of durable cursor progress.
Media locator transactions may insert or delete `media_files` rows,
update their file, legacy flag, partial flag or revision, and change only
entries and revision in `media_namespaces`. They cannot run indirect writes.
Changed commits still advance the database source epoch and notify media
observers. The scheduling clock for consent, covered groups and empty
file identity scans excludes those writes. Offer bindings, completion
records and local policy changes keep their normal invalidation.
Channel scheduling owns `channel_runtime_work` only; account, source and reopen-owner changes retain their ordinary fence. The purposes cannot write each other's tables. Other MAIN writes, including trigger side effects and previously cached
statements, are rejected and rolled back. Schema/kind backfill, events, controls, receipts and other business facts
retain the default fence. A transport checkpoint is not an authoritative delivery
receipt: saving another mailbox's cursor must not force settled consent offers
through history preparation again. The real mailbox regression advances such an
independent checkpoint while retaining policy and remote-reset controls.

The local profile publisher is a source writer. Its checked Profile append
advances the general work clock and wakes subscribers. Only the lookup of
an already checked attachment offer can ignore that change. The repository
supplies the typed operation and the connection observes direct and trigger
writes through commit. Schema creation or an unexpected action invalidates
the offer too. An intervening ordinary write remains visible. Still compare
owner, offer evidence, policy, remote progress and expiry. Keep the full
clock for learning a decision, revalidation and publication. A hit never
renews the five-minute repair deadline.

Restore normal SQL authority before releasing the
connection; commit/rollback failure preserves the database fault fence.
Unknown observations, owner changes or exhausted runtime generations cannot
supply unchanged evidence. This work clock is not durable progress or an
authorization grant. Raw MAIN version alone includes zero-row updates;
dirty-page evidence avoids their false invalidation. TEMP-only work does not
invalidate it. An indexed same-value business UPDATE can still dirty pages and
conservatively invalidates the hint. SQLite authorizer changes expire prepared
statements; empty maintenance therefore uses a read-only existence check without
installing a guard. Actual selection work keeps the bounded guarded path. Its
cold/active cost requires native validation.
Only actual HAVE/upload success under an unchanged captured producer scope
creates a confirmed hint. NoControlDue requires the explicit Pending/no-published
outcome and qualified fallible source/mailbox observations before and after preparation.
For a mixed page, defer the pending prefix until the selected upload or
durable HAVE succeeds. Recheck its scope together with the confirmation.
Failed or revoked turns discard the prefix.
The per-offer owner releases delivery, consent and publication guards before
scope recapture or cache admission; no I/O runs under the cache guard.
NoControlDue is neither consent nor custody evidence. Reads never renew a
deadline. Pending decisions, uploads and transfers whose completion can
depend on external files keep the five-minute fallback.

Only a fresh positive durable HAVE after full preparation of a non-pending
encrypted attachment decision on an established mailbox can start a longer
interval. Start at five minutes. Once due, double up to 30 minutes if the
previous such check had identical offer, inner and wrapper IDs, producer
(including the full work stamp), mailbox incarnation and revision, with no
upper regression. Recheck local inputs after the wait. Reset, missing scope,
changed evidence and a remote-only recheck discard the longer interval.
Without a signal, silent loss can therefore wait up to 25 additional minutes
for eligibility, plus the usual offer rotation. Explicit queries, changed
decisions and actual sends retain their live checks.

The due interval itself can inform the next comparison for up to one hour
from confirmation in the same bounded queue. It cannot suppress preparation
after its deadline. Reclaim it on admission at the limit, on replacement or
under pressure. Local mutations and remote replacement restore normal preparation.
Always check current send permission. Hints contain no event bodies and
never skip the rotating offer selector, so later unseen offers retain their turn.
Legacy exchanges and the three-second receive cadence remain unchanged.
A broad source invalidation wakes an already owned mailbox scope. An empty
receive turn retains its next eligible deadline even if that invalidation
arrives during the turn. Group mailbox candidates need an exact historical
device proof before canonical membership is checked, and each identity is
qualified once per selection turn.

On account or control replay without a view, check the four upload
slots for an unleased publication with the same recipient and exact
history stamp. A completed publication with a matching receipt can
transfer its ready local export. An interrupted publication with at
least one acknowledged row can share that export read-only while
retaining its cursor. A displaced prefix requires its exact selection
ID. Release the entry and cache locks before rechecking the stamp,
participant policy and logical order. A busy owner, unknown source
or unfinished export leaves normal preparation in charge.

Each mailbox negotiates its own delta, advances its own confirmed
ranks and performs its own custody checks. A shared export stays at
its original cutoff. If a sender needs a new cutoff while another
reader remains, open a separate selection. Only the last reader may
park the export in the existing bounded history cache. No new
persistent state or background work is required.

Only a displaced cursor can reclaim the interrupted SQL selection by
its runtime ID. Observe the full history stamp before and after activation.
Require both observations to agree, the captured repository binding to
match exactly, and the participant policy, authority and logical order to
remain valid. An unrelated ordinary device rename or nonzero port update
can then leave the in-memory page usable. A change of full stamp discards
priority evidence. File dispatch still requires the original full stamp for
its cursor. Check the remote binding and floors before reusing dispatch
evidence. Completion still requires its own current full stamp. Never
apply this exception to an ordinary parked plan or a different selection.

Completed upload qualifications are kept in the existing bounded signed
checkpoint store independently of those four heavyweight views. Rotating through
more relay/mailbox scopes therefore does not restart unchanged history traversal
merely because a view was evicted. A duplex qualification compares the captured local
history/authority stamp with the current stamp and a fresh authenticated remote
store UUID, mailbox, destructive epoch and arrival incarnation. Ordinary appends
do not invalidate an unrelated scope; remote replacement or retention changes
invalidate duplex custody qualification. Send-only history publication instead
records past accepted source dispatch. A relay reset does not rewind its local
selection rank or republish an unchanged completed history/authority stamp.
This is not present custody: a finite relay can evict old history. It intentionally
gives up automatic archival refill after eviction; the source retains history for
direct receiver recovery and explicitly requested delivery work. A selected exact
confirmation checks real current durable HAVE, and a missing target revalidates
the existing export and uploads that target alone. A successful explicit modern HAVE (including the HAVE after a repair upload)
supplies the caller's exact custody answer on that same authenticated round.
Legacy selection still requires a separate scope-matched custody request.
For send-only background publication the signed mailbox checkpoint can also
retain the logical-order job and last contiguous rank actually dispatched. A
fresh remote binding and nonregressing floor qualify reuse across an ordinary
local append. After a selection gap the sender still traverses the authorized
selection. It can skip individual selected ranks covered by acknowledged runs
in the same order job and within the current count. A signed MTHP2 envelope
carries these runs for completed background history publication and, under
a separate key, the private manifest phase described below.
When the local destructive epoch advances, reject the old completion, cursor,
repair and target evidence. A signed
completed checkpoint with no receive or session state may contribute its
acknowledged ranks to this attempt. Require a nonnegative earlier epoch,
a nonregressing source, valid mailbox scope and shape, and the same remote
binding and floors as for an append. Keep that signed hint in its existing
bounded slot until replacement or eviction. Cancellation before the first
remote page must leave it readable on retry. An empty current receipt must
not hide it. Prepare a fresh authorized selection and verify the logical
order job and count before skipping any rank.
Deleting or reordering this history replaces its order job. A change in an
unrelated conversation can preserve the job. No prior rank authorizes an
upload, certifies completion or answers a target request. Plain
and MTHP1 receipts retain their encodings. Unknown evidence, replaced order
jobs, relay replacement or floor rollback require ordinary work. Duplex
exchange, chunk and group file transfers never reuse these runs. Skipping prior dispatch returns no
selected IDs and cannot confirm an explicit target. When cancellation splits
a dense publication page, the exclusive upload owner may retain the last
acknowledged rank, its order job and the observed relay binding and floors.
A displaced owner transfers this evidence only with the same qualified
selection and local stamp. An interrupted publication still holding its
live view can keep acknowledged ranks across an append when both stamps
are known and that view validates or resumes. Drop the priority hint on
a stamp change. Finish the old cutoff under its original stamp. Verify
the order job, rank bounds, authenticated relay binding and nonregressing
floors before reusing ranks in either case.
Only completed publication can update the signed checkpoint. The local history/authority
stamp captured before target resolution must still match before and after HAVE
and repair; unknown or changed evidence defers confirmation. Legacy negotiation
retains its ordinary dispatch and separate custody check. Transport and storage failures
remain failures, while unknown or changed local source/authority stamps retain
normal preparation. Duplex incoming cursor reset and dependency repair are
unchanged.
A displaced send-only owner can leave one completed receipt in a 128-entry
FIFO per node, keyed by the exact publication scope (at most 256 bytes).
Each hint has at most 64 selected ID pairs and no body, pending work, receive
cursor, repair or selection. Checkout transfers the hint back to the sole
active owner and applies ordinary runtime, local epoch and source checks.
File dispatch still requires a matching authenticated relay and nonregressing
floors. A new node or eviction falls back to the optional signed checkpoint
and then normal selection. Neither path changes exact custody checks.

Queued private and group files use a distinct send-only file-dispatch purpose:
it must recover all signed chunks for its current retained receiver demand, not
reuse an archival dispatch watermark. Its local key remains in the bounded
publication-hint class and cannot evict receive checkpoints. The owning durable
file-demand settlement still controls whether this work can be scheduled.
In the private manifest phase, limit the authorized topological order to
the requested outgoing manifest, inclusive. Check selection before dispatch
when the first page ends before that target. Preserve earlier authorized
parents and recall rules. An absent target or incomplete required upload
cannot establish completion. The DM shares one bounded local publication
hint under a separate prefix key. Changing targets drops the interrupted
cursor. A matching completion must contain the exact target pair.
When retargeting, merge confirmed pairs into the same 64-entry FIFO only
under the same current local stamp, relay binding and nonregressing floors.
On a local epoch change discard every pair. A signed prefix receipt can
contribute only its sparse positions after the checks above. A disconnect
before observing the remote must leave that evidence available for retry.
A changed local history stamp still requires current DM selection and
parent checks. Filter previously acknowledged
non-target ranks using the completed file dispatch's sparse runs only with a
known local stamp, matching relay incarnation, nonregressing floors and the
same logical order job. Always process a selected target on that page.
The exclusive upload owner keeps bounded acknowledgements alongside the
unfinished cursor. After a reconnect, only the completed selection can
publish those ranks in the receipt. Partial ranks cannot filter another
page. Reset or rollback discards those runs. Neither archival progress nor a chunk
receipt can qualify a DM manifest.
Only a committed change to a recipient's dispatch demand emits file progress.
An unchanged confirmation can retire the exact queued job. Removing the last
job for a group manifest also clears its pending indicator, with one combined
notification if settlement changed. A superseding demand keeps its job.
An absent offer or failed settlement does not establish custody. The private
repair deadline and recipient completion checks remain independent.
Group-file consent uses the same verified checkpoint state to establish event
visibility and current membership. The active account, published order, pending
recalls, acceptance root and event ancestry are checked under the connection
guard before that state is used.
Peer reconciliation drains each selected relay mailbox once per turn. DM and
receipt projections both retry after that exchange. Direct sync still addresses
each conversation separately.
Authenticated cursor rejection and regression below the recorded revision/commit
floors invalidate a qualification even when the incarnation fields still match.
Partial pages use their authenticated window bounds for these comparisons.
Completion is published only for a finished captured upload after final probing,
never by attaching a newer source stamp to an older finite prefix. Send-only
operation checks the remote binding without advancing unprocessed incoming IDs.
Each qualification retains at most 64 exact selected inner/wrapper pairs. An
explicit target can reuse that membership only after comparing the current local
stamp and freshly authenticated remote binding and floors. A missing target
lazily prepares the existing bounded selection before extending the same valid
qualification. A view created solely for an already finished upload can serve
lookup and repair in the same confirmation. Keep only the admission lease
across the remote check. Validate the current source before and after HAVE
and the selected body read. Retire the temporary view at the end of that
request. A retained admission lease retires newly ready repair-only views
even when the caller is cancelled; the scope remains busy until that cleanup
finishes. Existing incomplete upload views and interrupted preparation keep
their original progress protection. This retirement never claims bulk completion.
New local generations replace its pairs; they never inherit
membership from an older selection. Every custody check still requires fresh
exact remote evidence. Reading an unchanged pair does not rewrite its checkpoint.
A completed ready selection may also establish that an exact target is absent.
The existing upload owner retains at most 64 such runtime facts, each with at most
256 scope bytes, an event ID and the complete local history/authority stamp.
Fresh completed qualification and current permission/read checks still precede a
hit; changed or unknown stamps use normal bounded preparation. No negative fact
is persisted or interpreted as custody, a denial grant or permanent deletion.
Missing payloads, unavailable views, incomplete work and errors are not absence.
Cache eviction permits a later retry; a newly appended target must invalidate its
old absence and synchronize normally.
Older signed checkpoints preserve incoming cursor and pending retry evidence;
unsupported completion qualifications are discarded and rebuilt normally.

A live participant view observes the directory revision of the last
selection change. Updating an existing ordinary device's signed name or
nonzero port preserves that revision only with both pinned device keys,
the same full account certificate and the same non-office role. New entries,
browser identities, explicit binding updates, role changes, transitions
and linked devices retain invalidation. The peer's exact roster digest,
current policy, routing revision and the persisted history stamp remain
independent checks. The selection revision exists only in memory.

For a target-free control replay, a warm completion remembers the directory
revision at its final exact check and the last revision checked for unrelated
changes. Both start at the same revision. After a route change, validate the
current V3 inputs twice as usual. Require the same remote binding and
nonregressing floors, a settled exclusive lease, drained control and receive
queues, no pending final probe and an unbroken journal since the last check.
Reject selection changes since the original revision, resets, gaps and
updates to the local device, peer or relay. Substituting the original revision
into the current observation must reproduce the original V3 fingerprint
byte for byte. Only advance the last checked revision on the matching warm
receipt. Keep the completed selection and its original proof intact. Process
controls and deltas normally. Do not replace the stored receipt or certify
a quiet publication. Profile publication, file dispatch, explicit targets and
duplex exchanges use their existing exact checks. Neither revision is
serialized or reconstructed from a cold checkpoint.

Optional checkpoints and inner-to-wrapper mappings live on the existing
encrypted profile connection. Checkpoints are locally signed and bind the full
relay, recipient and mailbox identities, the local incoming repair revision and
source floor. Semantic Profile compaction is classified transactionally and does
not advance the global repair or cross-conversation authority revision. It removes
only unreferenced Profile leaves, preserving required ancestors, manifests,
controls and separately owned identity proofs. The affected conversation's own
physical epoch and history binding still invalidate its retained-event views and
exact history stamps. Unrelated prepared views survive this classified work;
actual retirement, erasure and other destructive rewrites retain the global fence,
including a file's inherited parent authority. Missing or corrupt classification
fails closed rather than supplying reusable evidence. The private outgoing history
fingerprint uses the V3 authority hash domain. A legacy full-counter fingerprint
cannot regain completion qualification when a later classified counter has the
same numeric value. Checkpoint decoding, receive cursors and pending retries keep
their existing representation; old outgoing completion proofs requalify through
normal synchronization. The primary bucket holds at most 512 checkpoints in 8 MiB; each
blob is limited to 16 KiB. A first complete, non-reset probe with no IDs,
no mailbox creation time, no continuation and position zero saves only
the runtime cursor for a receive scope without a conversation. Its generation
counters are both zero for a new mailbox. A fully retired mailbox keeps a
positive destructive epoch and a revision at least as large. Keep both
counters intact for the next remote check in that lease. This requires
a successful lookup with no prior cursor, pending work, repair or upload
proof. Eviction or restart can repeat the empty probe. New arrivals, resets
and empty pages after progress still use normal checkpoint rules.

History-publication hints cannot evict receive
checkpoints: receiver admission first reclaims publication hints, while publication
admission declines if its own class cannot release enough count or bytes. Victims
are planned before deletion so refusal preserves rows and accounting. An impossible
publication admission returns from a read-only capacity preflight; actual mutation
still rechecks under its guarded transaction. A concurrent capacity release permits
a later optional retry without invalidating receive progress. Repeated
pressure checks may reuse one protected count and byte total per open profile
under the same committed MAIN stamp as wrapper reads. Keep the publication
barrier and the transactional admission check. A changed stamp, a transaction
or missing evidence requires a fresh aggregate. Exercise
`publication_refusal_scans_once_until_capacity_changes`. Receiver-only
pressure retains bounded FIFO fallback. For a completed send-only receipt,
the primary bucket also declines a save that would evict a publication
when the reserve can store the key without eviction. Check both row and
byte limits, accounting for any existing reserve copy. The transaction
rechecks capacity before eviction. A full or unavailable reserve leaves
the primary eviction rules intact. If this bucket declines a completed
send-only receipt, the same encrypted participant database may retain its
unchanged sealed envelope in a separate FIFO of 128 entries and 2 MiB total
key and value bytes. Each envelope remains at most 16 KiB. This reserve cannot
take a receive slot. Opening validates its additive table and scalar usage
without scanning history. Failure to open it leaves the primary path available.
A cold publication checks the primary key first, then the reserve and
finally the prefix table, all under the same read guard. An error at
any level stops lookup. The optional prefix table has its own schema
and usage checks. Failure to open it leaves both completed paths usable.
At a control or account history budget stop, an initial send-only publication
without a completion can retain a signed `MTIP1` hint in that table.
Use the existing publication key and store only the local epoch and source
floor, remote binding and floors, and acknowledged order ranks. Recheck
capacity in the write transaction. Evict only other prefixes, in FIFO
order, at 64 entries or 128 KiB of keys and values. Limit each value to
2 KiB. Move an authenticated old reserve hint only on subsequent progress
and only if the original bytes still match. A completion removes its
prefix in the same transaction. No migration scan runs at open.
Only a current selection on the same order job, with matching remote
incarnation and nonregressing floors, may skip those ranks. Until the
office has reported a creation time, a new mailbox has no reusable hint.
A restart
discards priority, explicit confirmations and all unacknowledged positions.
No partial hint certifies completion, grants access or advances receive state.
Older readers discard this optional envelope and perform normal selection.
On replacement, the same transaction retires the other copy and updates
both charges. A rollback preserves the previous proof. Downgraded clients can
ignore the reserve. A miss or invalid receipt still requires ordinary recovery.
Both sources use the same signature, runtime, revision, policy and remote
checks. A saved completion cannot substitute for current custody evidence.
A successfully validated cold receipt warms its existing
bounded upload or receive-only owner even when a new adapter changes no progress.
After owner eviction, read the current stored envelope. A node may reuse signature
verification for the exact signer, length-delimited mailbox key and envelope bytes
using 256 process-local SHA-256 fingerprint slots. A slot collision replaces the
old fingerprint after verification. Every read still validates the decoded receipt
against the current conversation, revisions and runtime.
Only after validation rejects retired session-only evidence is durable progress
attached to the current runtime. Completed finite repair attempts additionally
retain at most 64 lightweight scheduling fingerprints in the existing upload
cache: each holds a key of at most 256 bytes, a 32-byte hash, captured privacy
generation, the captured local receive-repair/source revisions and fixed five-minute
expiry. They retain no event, receipt body, parent mapping, view or compaction lease. An authenticated receipt from
the same runtime may preserve its exact inactive spent bitmap after heavy-owner
eviction only when this evidence still matches. Restart, changed policy or
repair state, missing evidence and expiry retain cold normalization: clear spent
work and drop inactive repair hints. Existing pending-witness, remote-window and
destructive-epoch checks still precede work. Explicit invalidation of all repair
owners clears these fingerprints; identical observations never renew their deadline.
A blocked pending child consults this evidence before another body GET, retaining
its durable pending ID. Reuse requires its exact pending witness/spent bit, current
remote mailbox identity and unchanged mailbox revision, nondecreasing remote
commit cut, current local dependency/source revisions and fresh receive permission.
Capture local revisions before the attempt and compare them again before recording
quiet work; a parent arriving during completion cannot become an unchanged baseline.
Local or remote parent arrival, policy changes, restart, missing evidence and the
original five-minute deadline restore normal retry. These hints never acknowledge
admission or delivery and do not retain child or parent payloads.
Hot repair progress keeps its existing lease and generation checks. Each owner
also fences cold warming with a reset epoch, including invalidation while its
receipt is still empty. Recording completed work rechecks the actual lease under
the same cache-to-entry invalidation order; contention declines the optional hint.
Warming neither persists a checkpoint nor acquires a lease or renews deadlines.
Wrapper mappings contain IDs only and have independent 250,000-entry/64-MiB
limits. Point lookups and unchanged writes do not update cache timestamps or
rewrite old entries. Every operation still checks the exact publication barrier.
Initial publication synchronizes the barrier file and, where supported, its
renamed directory entry before SQL marks the source published; an interrupted
publication must finish that ordering on retry. Later SQL changes use the encrypted
connection's FULL transaction durability without synchronizing the unchanged barrier
directory.
Missing or changed barriers still reject writes. Failed SQL mutations roll back
and remain retryable after reopen. Missing, corrupt, foreign or evicted hints cause
ordinary validated synchronization; they never grant admission or recipient delivery.

A separate versioned namespace in that same bounded wrapper-map bucket records
outer-to-inner semantic Profile classifications after successful authentication.
The signed key binds the current account, mailbox and outer ID; its value binds
the inner ID, local-device classification and incoming repair revision. Before
skipping an ordinary GET, the receiver rechecks current receive policy, account
ownership and repair revision. Foreign sources also require their exact durable
Profile-processing fact; local-device classifications still check the current
account owner. These mappings never enter retained pairs, HAVE or custody.
Dependency repair bypasses them. Unrelated history deletion invalidates them, while
authorized semantic compaction preserves their qualification. Missing, corrupt,
evicted or failed optional mappings fall back to the original authenticated GET;
a failed authoritative fact read cannot acknowledge an event. Unchanged hits
perform no writes, and warm open does not load historical mappings.

An ordinary paired miss shares one SQL read. On a Profile candidate, stop
before reading an uncached consent key if possible. Release the guard before
checking the Profile. If it does not qualify, read any deferred consent
key independently and validate that classification under current authority.
An unexamined key cannot populate the negative cache.

Exact consent classifications use a separate namespace in the same bounded signed
wrapper bucket. A successfully opened signed control qualifies only while its
exact current received-control event remains stored, or when its full recipient
identity equals this device and its sender consequently differs. The latter is
an own-echo exclusion, not a received decision. Every hit rechecks the current
account owner and incoming repair revision; ambiguous, missing or replaced
received records miss. Authoritative read failures cannot acknowledge progress.
Dependency repair bypasses these hints, and neither classification grants
retained HAVE or custody. Optional mapping failures retain authenticated GET.

For these two signed classifications only, a previous incoming repair revision
also qualifies within a continuous interval ending at the current revision.
The local repository observes both counters inside the attachment cleanup
transaction and extends this interval only after commit, for a single raw
increment with unchanged compaction count. This covers small file cleanup and
both lifecycle transitions of queued retirement. A gap starts a new interval.
Reopen forgets it. No persisted revision changes meaning. Receipt cursors,
pending work, dependency repair, selection views and custody retain their
original checks. A failed authoritative revision read still fails the lookup.

An exportable media copy can precede the recipient's completion record.
For accepted encrypted downloads requiring that record, select sources,
advance signed windows and decide relay fallback from the retained chunks.
If a concurrent save reclaims them, require the verified completion and
the managed file before treating the transfer as complete. UI availability
alone cannot retire the receive job or grant a receipt.

For a managed copy still missing signed chunks, pace repeated background
attempts against the same unproductive peer. Check consent and select eligible
sources on each turn. A wait applies only to the matching file, work revision,
retained count, file-specific demand and network generations, peer identity, account,
route set, availability and direct recovery observation. Explicit pulls and
short-lived post-office custody bypass this wait. For files over 64 MiB,
delay a direct peer only after a valid empty window and a completed
ordinary reconciliation without progress. Range repair remains independent.
A new source can proceed even when every previously selected peer is waiting. See the
[receive schedule](architecture/scheduled-work.md) for retry limits.

Replaying an incoming media chunk through incremental receive can re-create
ciphertext that verified completion already reclaimed. Before ordinary admission,
the file completion owner checks the current unexpired, unprotected encrypted
media offer, local managed copy, source, permission and exact historical
completion. The signed final event must match that completion. Earlier signed
chunks must open at their manifest index. Active fanout, pending reservations,
missing bytes or explicit dependency repair keep the ordinary path. A hit can
advance only this runtime's receipt. It creates no retained pair, separate
session hint, delivery evidence or custody. Rewinding therefore rechecks local
availability, and a restart must requalify this progress.

A page cursor is saved only after every ID is either admitted, supported by
retained local evidence, exact account-scoped terminal Profile-processing or
authorized superseded-source retirement evidence, the fully verified local-device
Profile presentation exclusion, an exact current consent classification, or recorded in the same checkpoint's bounded retry set
of at most 256 IDs. The log is flushed before checkpoint publication. Missing
causal parents and rejected admission remain retryable. After a pending retry
returns an admission rejection, the node may defer another identical body GET
for 30 seconds. Consecutive rejections under the same scope double that
pause up to five minutes. Up to 256 volatile hints bind the mailbox key,
wrapper, exact remote cursor, local repair and source revisions, privacy and
bridge generations. A changed scope bypasses the pause. A late wake runs immediately.
Another rejection at that wake keeps the bounded streak for an identical scope. Checking a live
pause never extends it or removes a pending ID. New arrivals, explicit
parent repair, storage failures and staging do not create these hints.
Pending capacity exhaustion fails before
advancing the page. Uninvited channel ancestry retains the existing 8-MiB
operation-local staging budget across frames. Staging remains retry evidence,
never a session-only success hint; cancellation can therefore replay it safely.
Receive revocation interrupts processing without consuming the current ID.
Session-only transport and control evidence expires with the runtime.
A signed local `MTRC1` receipt may retain the exact outer IDs of up to 64
exceptions in a committed prefix with no pending IDs or repair. The existing
profile checkpoint owner retains its 16 KiB envelope cap. A new runtime
discards all volatile classifications and checks the local revision fences.
Only a matching relay delta permits rechecking those IDs before the new page,
using normal body claims, permissions and admission. Keep the original hint
until the page commits. A repair save during rechecks drops the old cursor.
A relay reset discards the list. Legacy session-only receipts, overflow,
untracked repair or invalid evidence retain conservative replay. Older
readers reject the local tag and recover normally. Wire cursors are unchanged.

A group file manifest can have several independent recipient decisions.
For an incoming consent hint, use the authenticated mailbox peer to select
the current signed decision for that manifest and require the exact event ID.
A different device or a replacement decision cannot cover this wrapper.
An authenticated local echo still checks the current account and storage
generation. Neither classification grants custody or permits file transfer.

Volatile classification uses
explicitly named TEMP tables on the existing serialized profile connection,
whose `temp_store=MEMORY` configuration is checked before use. Fixed-width rows
retain the 250,000-entry limit and 128-row cleanup/page budget. TEMP state may
outlive a cache handle, but UUID filtering prevents another runtime from using it.
The deployed persistent session tables remain compatible and are no longer
renewed. TEMP initialization or write failure leaves an ordinary cache miss;
transaction rollback also restores cleanup and usage accounting. Durable retained
hints, signed wrapper mappings, receipt publication and custody keep their own
persistent authority and synchronization rules. Terminal Profile-processing
facts classify authenticated wrappers without republishing old presentation
state or granting retained custody. They remain effective when optional hints
are missing, corrupt or evicted; an unknown older-sequence Profile still crosses
normal admission. Other destructive local changes invalidate the receipt, while
existing deletion and history-admission policy
continues to prevent resurrection. These hints reduce redundant transfer and
decryption; they do not eliminate cold metadata projection or establish
installed desktop startup and memory bounds.

A late authenticated child can require a Profile parent whose raw event was
compacted after terminal handling. Only its exact missing dependencies bypass
the semantic shortcut, through the existing guarded admission path. Recovery
first checks signed wrapper mappings and current remote custody, then requests
the selected wrapper. A count-only maintenance lease keeps recovered parents
available until child admission; no mutex or database guard spans network waits.
When mappings are unavailable, a fallback captures one finite remote window.
Its optional signed marker binds an active scan to one pending wrapper, with a
fixed-size completion bitmap for the bounded pending set. One child's failed
scan cannot qualify another child's dependencies. A changed missing-parent
subset alone cannot trigger another completed scan. Interrupted attempts resume the captured window and its bounded
partially consumed page. Recovery retries child admission as soon as a required
parent is installed. A single pending repair binds the child's conversation
destructive epoch, preserving unrelated conversation compaction progress. A
shared pending qualification uses the full local destructive revision
conservatively, so it cannot certify lost dependencies in another conversation.
These repair fences do not discard ordinary incoming coverage after semantic
Profile compaction. Optional checkpoint failures do not authorize admission;
the existing bounded runtime owner retains continuation progress while alive.
Its active repair lease can span exchange watchdog retries, but completion,
revocation, eviction and thirty seconds without meaningful progress release it. Runtime
maintenance also releases leases whose privacy generation has changed.
Each of the four runtime entries charges repair-ID hints against a 2 MiB budget;
it retains no historical bodies. Exhaustion defers work without certifying a
completed scan or inventing a delivery result.
This exceptional repair can read the captured mailbox prefix;
it is not part of unchanged ordinary polling.

Historical authentication failure pacing is shared by all background producers in
`node/session_pool.rs`, using the existing bounded retry owner. At most 256
reservations and unexpired shared deadlines may be active in total. Retain up
to 1,024 entries including those active slots, enough for four five-minute
cohorts during the longest speculative pause. A returning expired entry needs
a free active slot just like an unseen endpoint. Count active slots only at
admission once the table reaches 256 entries. No timer or disk work is added.
Hints match the complete signing/key-agreement identity and canonical endpoint, with
privacy and network generations as recovery inputs. Only an actual failed
TCP/Noise attempt parks the unchanged historical endpoint for five minutes.
Ordinary speculative probes use 5, 10 and then 20 minutes from the last
completed failure while the hint remains resident. The extra delay is advisory
and may be reclaimed after the shared five-minute floor. When full, first
reclaim a slot whose speculative pause has also expired. Active reservations
and the shared floor stay protected. A periodic scan skips
a device before launch only when every candidate is historical and deferred.
Each speculative candidate also checks for a matching pause and confirms
the route is still historical before joining the endpoint authentication queue.
This early rejection never grants admission or starts a new delay. After a
wait, recheck freshness and pacing under the existing admission rules.
Forced probes, receive, delivery
and control paths keep their existing policies. With no new evidence, repeated
failures can therefore delay a speculative retry by up to 15 extra minutes.
Fresh evidence still interrupts that sparse recovery interval. Reservations, local capacity and cancellation do not learn
remote failures. Changed generations, untried endpoints, current eligible signed
discovery and explicit interactive call/link operations retain prompt admission;
all existing privacy, identity and socket checks still apply. A failed endpoint
never cools the device's other routes. Successful authentication clears that
endpoint's hint. These runtime hints grant no presence, authorization or custody.

Channel causal-query retirement updates only active rows, both at reopen and
when completion or the final runtime lease retires its facts. Already-retired
indexed statuses remain read-only; preserved legacy-cut leases are excluded from
reopen retirement as before. Bounded cleanup retains its existing authority.

Slow authentication diagnostics retain only saturating scalar counters. Normal
background operation logs the first slow attempt and at most one aggregate per
five-minute window on a subsequent slow attempt; no reporting timer or shutdown
flush is added. Aggregates retain attempt/failure/historical counts, maximum
elapsed time and the last reported endpoint. Interactive attempts retain their
individual report, per-attempt detail remains at DEBUG, and caller-owned delivery
errors and durable pending state are unchanged. Diagnostic aggregation never
controls retry admission or clears its learned failures.

For operator investigation, `MESH_TALK_TRACE_WORK=1` at Node construction enables
one indexed page of at most 64 order-job metadata rows every thirty seconds in
the existing admitted maintenance owner. Opaque job/scope tokens, phase and
scalar source/progress counters distinguish advancing work from replacement.
The observation is read-only, retains one store/domain-bound cursor and fetches
no event bodies. It logs no message identifiers. It adds no network or messaging grant.
Default operation performs no observation query or logging. Pages are live
observations rather than a transactionally consistent snapshot across intervals;
normal resource acceptance runs with this optional logging disabled. The same
interval observes one Profile-maintenance job: current and selected source
revisions, completion, candidate charges, pending requests and an opaque cursor
tag. Stale selections remain visible without repairing or authorizing them.
Tags can show sampled movement or replacement; snapshots do not prove every
intervening transition or that all unchanged jobs are stuck.

The same opt-in owner keeps cumulative, saturating mailbox reason counters and
at most 4,096 exact recent mailbox/outer-ID pairs in memory. IDs are never logged;
a first observation does not prove a newly created wrapper. Hooks use `try_lock`
and may drop observations under contention, so zero is not proof of absence.
History authority checks, custody probes, negative custody responses and
retained-prefix lookup turns are counted independently so an advancing repair can be distinguished from
repeated reconciliation. Stale-view counters distinguish repository and policy
rejection from changed roster proofs, file scopes, control revisions or
membership. These counters add no storage reads or timers. The repository
captures source revision, destructive revision and raw policy watermarks under
one read guard per network observation. The same guard observes the file
offer and sent scope revisions only for the identical profile database,
account and published owner. Capture the file book before locking the event
log. Never acquire the file lock inside the database callback. An unavailable
commit stamp requires live reads. History binding uses the same
validated retirement row for its lifecycle, epoch and revision.
Receive classification, hint/GET, receipt reuse/rejection and upload-view/stamp
reasons do not replace or repeat protocol authorization. Counter snapshots and
cursor reservations release the observer guard before storage access or logging.
A cursor result is installed only for its matching observation reservation.
Already captured mailbox/query counters are emitted independently of optional
repository-page access. A busy repository owner skips that page without implying
corruption or discarding those counters. At most 64 static distribution call sites
plus a saturating overflow counter identify actual first-polled work; constructing
an unpolled future is not execution. These diagnostics remain opt-in and add no
task, timer, persistence or protocol authority.

New commit-kind counts anchor at the latest ordinal on their first observation,
then inspect at most 64 indexed headers per interval without reading bodies or
replaying the initial history. A captured upper ordinal excludes concurrent later
appends; backlog and reset are reported separately. These counts and the live
order/Profile pages are observations, not a consistent cross-owner snapshot.
Scalar cache gauges read existing usage rows only. Their outer optional value
indicates cache-lock acquisition; readiness contains source presence, checkpoint
initialization and session-cleanup completion independently of the optional usage
result. Usage lists retained records/bytes, session records, checkpoint
records/bytes and wrapper-map records/bytes. Presence or initialization alone is
not proof of current transfer authority. Hot-entry length is sampled separately.
Diagnostics add no persistence, payload collection, grant or network exchange;
normal resource acceptance keeps the observer disabled.

### Session reuse contract

A fresh node dial, including Control-priority account synchronization, has one
twenty-second deadline across privacy admission, authentication admission, TCP
capacity, and every candidate route. Per-route adaptive deadlines cannot extend
that overall lifetime. Aggregate expiry is distinct from a remote Noise dial
timeout and cannot trigger the selected-operation Wake recovery described above.
The disclosure read gate still encloses the Noise handshake and verified-peer
commit, so a completed privacy change cannot be followed by an old attempt's
identity disclosure. Cancellation drops all racing sockets, their permits and
the authentication lease before releasing the gate.

On a delayed wake, check the deadline before resuming a dial, a shorter
TCP probe or a handshake. A ready socket cannot grant another turn after
expiry. Check again after synchronous route preparation before starting
TCP or Noise. The original whole-dial deadline takes precedence when it
coincides with a route deadline. An active poll can still block past its
deadline. A control exchange can use an increased allowance only from its
original start, including when work and the previous timer wake together.

Discovery owns each visibility guard together with its UDP operation. One second
bounds the complete announcement or routed probe, including guard acquisition;
socket backpressure cannot retain the guard indefinitely. A timeout cancels the
send, and the existing periodic producer owns retries. Disabling visibility still
waits for any already-admitted send and prevents subsequent publication.

A retained session is exclusive to one borrower and reusable only after a complete successful sequential sync exchange has consumed its responses. The key/admission checks include full public identity, endpoint, current policy generation and authenticated account/role consistency. Canceled operations, malformed replies, pending unexpected bytes, EOF and stale policy/bindings cause eviction. Idle expiry releases capacity even without another checkout. When an authenticated
route race wins a different endpoint from the caller's verified roster hint, the
next sync exchange may reuse the winning session only while both exact endpoints
remain direct routes for the same full verified identity. Explicit unadvertised
endpoints still require their own channel; account/role and policy checks remain.

Authentication and completed exchange durations are tracked separately per device
and endpoint, with at most 256 estimates. Smoothed duration and variation determine
authentication deadlines between three and twenty seconds. Cold routes start at
ten seconds; actual timeouts also back off routes that have never succeeded.
Within a scheduled historical probe, TCP establishment alone has an additional
eight-second limit so a silent address can enter endpoint pacing before the
ten-second round ends. A late start can still be cancelled by the round.
This shorter limit never raises the adaptive authentication estimate, applies
to no other caller and ends on connect. A slow network that needs longer to
establish TCP can still recover via fresh discovery or a forced probe. The
Node's incoming authentication ceiling is twenty seconds so a slower learned
outgoing attempt can finish. Successful authenticated exchanges determine a
separate fifteen-to-sixty-second control budget, including multiple round trips.
An attempt can use a newly learned larger budget while it runs, but never exceeds
the hard ceiling. Newer completed exchange measurements supersede old handshake
margins, allowing fast reused sessions to reduce their budget after recovery. A control timeout grows its own budget independently of a
successful handshake. Successful completed receipt sync rounds retain their
authenticated session. Only valid completed operations contribute successful
samples; cancellation, malformed replies and wrong identities do not.

A local network change discards timing hints and idle sessions. Retry cooldowns
belong to the delivery worker's lifetime and leave the durable outbox intact.
These performance hints never establish authorization, fresh presence, custody
or recipient delivery. Socket permit/race budgets remain unchanged. Controlled
latency/loss and monotonic-time tests verify adaptation; physical handoff evidence
must distinguish reachable-path performance from intervals with no usable path.

Event-log sync and negotiated sibling account requests use separate pool classes.
V2 history, attachment and wake requests can carry an appended optional session
envelope with a random request ID. A matching ready acknowledgement confirms
reuse before the ordinary response, without another client request round trip.
Every request rechecks certified sibling and current policy authority; handlers
retain their existing deadlines and only continue after a successful terminal
write. Outbound account document pages always require a matching SessionReady,
even during a history capability cooldown. A retryable close before acknowledgement
of a base document, group inventory, hostname or channel custody request permits
one fresh negotiation within the original deadline. A second close fails the page
without changing history capability.
Other extension probes on fresh streams and acknowledged pages are never replayed
by this negotiation owner.

For ordinary history, V1 and older V2 peers retain fresh one-shot exchanges.
Only an authenticated clean close before acknowledgement permits fallback.
Truncated frames, malformed acknowledgements and acknowledged failures do
not downgrade. Unsupported-state
entries are capped at 256, expire after sixty seconds, and bind the actual
authenticated endpoint, full identity and privacy generation. A successful
negotiation clears that endpoint's negative entry.

Authenticated admission skips group-history fallback when the exact binding is
already accepted or current direct policy grants the route. Genuine binding
transitions and group-based grants retain their original proof checks. A policy
change is rechecked by the final write owner; missing group evidence is obtained
without its guard. Unrelated held history must not delay certified-sibling
SessionReady under those direct grants. Negotiation timeouts retain their public
error and log only a static stage (checkout, authenticated dial, request write or
ready wait) and elapsed time, without peer or content metadata.

Identity-only Noise sessions from unconfigured legacy peers may reuse completed
generic sync rounds when a current signed announcement names the exact same Ed25519
and X25519 identity, carries no account certificate, and has no post-office role.
That compatibility does not infer an account binding: current or historical account
proofs, durable linked-device pins (including pins without cached announcements),
and account or role transitions still reject the older identity-only channel.
Endpoint, privacy generation, I/O admission and conversation scope checks remain
mandatory, including for bare Noise reuse when no announcement or pin exists.
These compatibility checks apply to generic sync only.

The dedicated office listener sends the same signed office announcement
it publishes for discovery, using the existing optional presence extension
after authenticating the caller. Its device keys, account certificate, role,
name and bound port must agree. Keep the original handshake deadline and
per-request authorization. The separate drive-only listener has no office
announcement. Older office binaries can still authenticate only their device.

A completed drain can lend its socket only to another drain. Require a current
signed office announcement for that exact identity at checkout. An identity-only
connection also requires an accountless office and no conflicting historical
proof or sibling pin. A missing role announcement forces a fresh handshake.
Mailbox and ordinary sync cannot check out each other's connections. They
share the existing single idle slot per endpoint, expiry and socket budgets.

Negotiated account-session
reuse retains its existing independent certified-sibling admission and account
scope checks; an identity-only generic session cannot substitute for that owner.
An SDK peer without an in-band announcement may retain its already negotiated,
completed Account session when its current signed presence names the exact full
identity and own account, its durable sibling certificate remains valid, and
configured account proofs accept that binding. Conflicting account or relay-role
proofs reject reuse. This does not promote a generic session into an Account
session or bypass the Account exchange's existing certification checks.

A reusable inbound account session becomes idle only after its authenticated
request has completed and the terminal response has been written. Completed idle
sessions cannot consume all listener or shared admission indefinitely: the existing
session owner may retire the oldest such session under capacity pressure, before
waiting for the listener's connection reservation. At most one retirement is
pending until the owning server future drops its actual socket and TCP permits.
No permit is manufactured or released early, and the eight shared/seven directional
budgets remain unchanged. Admission that is already waiting for a directional or
shared permit must also observe new inbound idle eligibility and recheck retirement
pressure. Register that transition before inspecting capacity, retain semaphore
queue ownership across eligibility wakes, and keep the original single two-second
admission deadline. An idle transition requests retirement; only actual socket
owner destruction releases capacity.

Non-consuming readiness ends the idle registration before framed reception starts;
ready bytes win a simultaneous retirement signal. Handshakes, frame reads and active
responses are never retired by this policy. Cancellation removes the registration,
and waiting for readiness plus the next frame retains the existing enclosing
thirty-second deadline. Ordinary event-log sync is not classified as completed idle
between its request/followup frames, because those boundaries do not establish that
its logical exchange has finished. Retiring an account idle session changes neither
peer authority nor receipt semantics; subsequent requests use existing authenticated
fresh-session recovery.

Ordinary sync reception tracks the conversations of accepted payloads separately
from protocol success. A later storage or transport failure must still dispatch
an already accepted prefix outside the adapter guard. Connection cancellation
transfers that work to the existing runtime-owned blocking boundary, retaining
the original connection semaphore slot until processing finishes. It cannot
create an unbounded cleanup lane. Empty queries, denied payloads and uncommitted
invitation staging do not create reception work; delivery confirmation still
requires the existing authenticated recipient receipt. Bidirectional file-manifest
requests follow the same rule: a requester can receive a chat message while
publishing a file. Both immediate sends and retained transfer steps drain accepted
conversation scopes before consent/custody progression, including failed rounds.
Cancellation retains the actual transport admission until that drain completes;
a pending download approval does not defer chat reception. Ordinary outgoing
delivery, profile reconciliation, verified pulls and channel synchronization use
that same reception owner before accepting any response. Recipient confirmation
can cancel an outgoing attempt after its response has imported a reverse-direction
message; accepted incoming work survives that cancellation. Drain accepted scopes
outside the adapter guard before returning a channel to the pool, including error
paths, while preserving existing quiet-recovery checks when no scope was accepted.
The operation captures its existing live or catch-up arrival classification in
that same owner; cancellation cannot turn channel recovery into live UI traffic.

Pool lookup preserves explicit listener isolation. Up to 256 bounded route
affinities remember an actually authenticated fallback for the same requested
endpoint, identity and policy generation; a fallback is reusable only while the
shared fresh-dial route policy still permits it. IPv4-mapped inputs canonicalize
before lookup. A different explicit listener cannot inherit another request's
fallback. Privacy/network invalidation clears affinities and capability state.
The range finish and direct attachment openers share the historical `MRF1`
prefix. Both initial and follow-up dispatch must require room for the fixed
attachment discriminant and conversation ID (at least 40 bytes) before
delegating to the attachment decoder. A 37-byte finish belongs to the
range responder. Only a bound view with matching scope and valid status
can return `MRA1`. EOF cannot replace that acknowledgement. Older responders
that close on this prefix require an update on the receiving side.
Preserve the unfinished operation until a subsequent exchange receives its
own acknowledgement. Channel recovery records each unexpected finish EOF as
a transport failure. The first one emits a warning. Later EOFs trigger at most
one warning per minute per node, including all such EOFs since the last report,
the reused subset, those with a prior failure for the same group, device and
route generation, and those with dispatched reception work in that turn.
Subsets can overlap. The last origin and turn describe only the triggering
failure. The counters have no timer and unreported counts expire on shutdown.
A whole-attempt timeout also covers local work. Pause that member for three
seconds without adding negative route evidence. A changed route or generation
can proceed immediately.

The Node's `SyncExchange` owns one fresh replacement allowance per direct
reconciliation, channel control fanout peer, channel recovery peer or background
mailbox drain batch. A drain can replace a reused stream only on closure while
waiting for the first capability reply of the current peer. A legacy or modern
reply ends eligibility for both mailbox generations. Drop the old socket,
recheck receive and peer authority before and after fresh mailbox admission,
and keep the original deadline and cursor. Sibling and foreground pulls keep
their existing failure paths.

The business caller owns replay safety. A recovery peer may replace a reused
stream only if its opening fingerprint probe fails with a closed transport
before receiving any reply or dispatching accepted data. Even a continuation
without applied records closes that window. The old reception scope and
connection retire before the next admission. Replacement consumes one of
the existing four turns inside the same fifteen-second deadline. A fresh
failure defers through existing scheduling. It never acknowledges delivery.
No additional worker, persistent state or periodic probe is required.
Stale reused DM and relay exchanges may retry a fresh connection once within
their existing caller deadline. Fresh failures and malformed/authentication
responses do not receive that retry. New file transfers borrow compatible pooled
sync channels, and successful final file custody proofs return their fully
consumed channel to the pool. Production inbound and
outbound sockets use `TCP_NODELAY` and best-effort TCP keepalive; application
deadlines remain authoritative for liveness.

The 32 ordinary TCP permits include 24 common permits, four reserved for
immediate chat sends and authenticated phone submissions, two for mailbox
receive and two for inbound acceptance. Up to 30 may be outbound and 16 inbound. A reservation is unused capacity, never a preconnected socket.
The listener parks on its inbound permit before accepting. Eligible outbound
callers try common capacity first and may wait for either source.
Ordinary traffic cannot borrow a reservation. Incoming identity and purpose
are unknown before authentication, so the inbound reservation protects
acceptance under outbound pressure only. Mailbox drains are outbound dials.
Short attachment pulls share no mailbox reservation. File recovery schedules
at most four socket-bearing transfers at once per scheduler.

Within this budget each device signing key shares four sockets across directions
and routes, or six for announced post offices. Charge outbound attempts before
connect and inbound sockets after authentication. On contention reclaim one
matching idle outbound channel before returning local pressure. In-flight
owners retain their charges through cancellation and policy changes until
the socket work ends. Dedicated outgoing watches bypass this budget.

When a live direct payload loses admission to the same device's active
sockets, release authentication and global permits before waiting. Allow
one wait of at most two seconds inside the original control deadline.
A closed socket or matching idle channel lets the sender recheck current
work, policy and admission once. No payload has crossed the failed dial.
Keep speculative receipt probes and background repairs out of this wait.

The immediate account attempt covers direct and post-office paths, including
an accepted attempt claimed by the recovery worker. Initial channel distribution
inherits the same priority. Independent retries, historical probes, older
receipts, attachment work and phone polls remain on common capacity. Ordinary,
short attachment, retained recipient and phone queues serialize their own heads.
Immediate sends and drains bypass ordinary waiters. The socket and outstanding
reception owners retain class, directional and total permits until actual
release. Never recycle a reserved outbound socket into the general idle pool.
Capacity waits include queueing and allow two seconds normally or six seconds
for phone submission within its twelve-second gateway deadline. Timeout
subtotals count attempts across direct and relay paths, never message loss.

The dialer polls the first route immediately. Only a race with a remaining
candidate and an open race slot can arm the 200 ms stagger deadline.
A single cooled route under uncontended admission must defer on its first poll.
The staggered dialer skips speculative launches while a sibling waits for
physical capacity. It can still race a slow connection or a route-specific
authentication gate. A shared TCP or watch capacity timeout closes the
candidate list for that dial. An already started sibling can still succeed
within the original deadline. Otherwise local pressure remains the result.
A new address may still bypass an endpoint-specific failure. All waiter
state belongs to the dial and retires with its futures.
Capacity reports identify the last waiting queue, total and common availability,
each reservation, both directions, oldest peer lease age and idle outbound entries (if available),
and non-watch outbound TCP connect and authentication activity. These gauges
are advisory, exclude separate watch dials and cannot reconstruct a historical
permit inventory. Recovery warnings distinguish stream origin, zero-based turn
and request phase (probe, forward, finish, reverse or legacy). These local
observations cannot identify a remote cause on their own.
Local capacity failures and host admission denials leave relay health
unchanged. If a privacy change invalidates a channel, discard its reply and
keep unconfirmed work pending. Each new attempt checks current authorization
under the existing retry schedule. An unrelated message can use the same
relay immediately.

Authentication admission is separate from reusable sessions. Concurrent fresh
handshakes for the same full peer identity, canonical candidate endpoint and
privacy generation share a bounded admission gate. Waiting callers acquire no
TCP permits; at most one unfinished handshake for that exact key consumes the
shared connection budget. The gate covers authentication only: every successful
channel still performs its own identity-pinned Noise handshake and retains its
own connection permits. A different candidate, identity or privacy generation
has independent admission.

Fresh authenticated account GroupControl requests use the Control admission
class; other callers retain Ordinary admission. A Control waiter may overtake
queued Ordinary handshakes, including directory and Wake work, but never an
active handshake. Each class remains FIFO, and after one Control admission the
oldest waiting Ordinary caller gets the next turn before another Control. A small
owned lease and cancellation-safe waiter ticket retain this ordering through
timeout, caller retirement and route races. Priority changes neither identity
validation nor connection capacity, and confers no account or group authority.

The gate registry retains at most 256 live keys, prunes only expired weak entries
and never evicts an active owner into a duplicate gate. Ordinary callers retain
two-second local-backpressure admission, so account negotiation can observe local
contention before its own deadline and preserve verified progress. Bounded
delivery exchanges and device pairing explicitly select RouteProgress
admission. They wait at most the exact route's adaptive authentication
deadline plus the two-second outbound TCP capacity wait. The enclosing
dial and control deadlines still apply.
Immediate direct channel fanout uses this budget inside its 15-second peer
turn. An ordinary dial can own the same endpoint for the entire TCP capacity
wait before the live sender can request its reserved slot. Background channel
repair retains ordinary backpressure. Both paths still check for reuse first.
Calls, background repair and ordinary account negotiation keep the
two-second local wait. The wait policy is independent of queue priority.
Generic TCP capacity admission retains its two-second wait. The actual
handshake retains its adaptive route deadline.
Dropping a waiter, race loser or caller releases its owned state.
Network/session clearing cannot discard an active gate; old work must retire or
cancel before another request for that same key begins. These hints authorize
neither peer identity nor recipient delivery. Repeated unreachable probes must
leave bounded capacity for other authenticated peers and relay exchanges.

Local authentication/TCP admission contention is backpressure, not a negative
peer-authentication or protocol-capability observation. Account synchronization
retains its verified page/digest and capability records, releases the worker and
retries through its existing delayed loop. Coalesced refresh wakes must neither
restart that deferred page nor create a no-I/O self-requeue loop. History,
favorites and attachment progress remain pending; identity, framing and content
validation failures retain their error paths. The socket and authentication
limits are unchanged.

Account group fanout retains the same committed journal revision after local
admission backpressure on direct or eligible relay paths. Direct control rounds
also retain that revision after a local `StaleCursor` or a retryable closed-session
transport error. A responder whose finite view becomes invalid can close Noise
before sending an application error; that failed round cannot acknowledge completed
fanout. The shared session classifier keeps policy and protocol rejections outside
this transport retry. The existing bounded
queue retries the unchanged revision after one second, then doubles the delay
up to five minutes without blocking other ready groups. Successful completion,
a newer committed sequence or a semantic dependency change clears its bounded
pending-only retry state. Roster heartbeats retain cooldowns; a new full peer
identity, changed endpoints or changed account/relay eligibility releases only
pending groups containing that exact full member identity. Network generation
changes release all pending rounds; the coalesced sibling-availability watch
carries no identity and conservatively releases them on unavailable-to-available
transitions. A wake during an active round retains one follow-up.
Every attempt still prepares and validates current authority. Queue
overflow returns the revision to its durable journal cursor. Successful rounds
remain deduplicated, and retry never invents custody or recipient confirmation.
Other transport failures keep their existing recovery policy. This
continuation preserves the original operation, effect and journal sequence; it
does not replace the event-owned signed-control replay lane or change peer and
foreground-operation deadlines.

Historical-route rounds launch at most two device probes concurrently. All
background producers share a further limit of two simultaneous TCP/Noise attempts
to cached routes lacking fresh exact-endpoint discovery or a pinned authentication
within fifteen seconds. The hint is scoped to full public identity, endpoint and
privacy generation, bounded to 256 entries and cleared with session state; it
grants neither presence nor admission. It does not change stored or wire formats.
Explicit call and pairing actions bypass only this speculative limit, retaining
all privacy, identity and shared TCP admission checks. Historical permits
belong to actual attempts and release on success, failure or cancellation; they
never follow an authenticated session. Local pressure defers work without remote
failure evidence. A round examines at most eight devices under its existing deadline.
Its rotating cursor advances when a child is launched, rather than when a batch
is selected, so cancellation of a stalled prefix cannot repeatedly skip the
queued suffix. Capacity-deferred devices retain the next turn while the bounded
scan still admits later fresh routes. Completed rounds retire canceled children
before publishing retry hints. The round owns its children through the existing runtime-work
and cancellation lifecycle. This is a bound on historical dialing, not a global
priority scheduler or an end-to-end delivery latency guarantee.

Ordinary speculative historical dials attempt both permits without queueing.
They release both if either budget has no remaining slot at admission. This
leaves room for other work without permanently reserving a socket. Mailbox
watch, receive, recipient, phone and priority control paths retain their
existing admission classes. Local pressure keeps the short cancellation
deferral. Fresh evidence or a changed network can restore eligibility.

Opt-in receive diagnostics count speculative pressure separately. Failed
mailbox admission attempts also increment a fixed reason counter for missing
dependencies, policy rejection, integrity failure, storage or other causes.
These best-effort counters include retries. They carry no event IDs or error
strings and never qualify a checkpoint, suppress retries or prove delivery.

Actual outbound capacity timeouts produce a per-pool warning at most once every
30 seconds, including the wait duration, sampled shared/outbound availability
and accumulated timeout count. Successful acquisition and inbound waits do not
affect this diagnostic. It includes no message or account identifiers. Capacity
pressure is distinct from physical route latency and does not attribute a delay
to a particular message or prove delivery.

Call, pairing and legacy directory exchanges dial fresh. An opt-in directory
client may retain its authenticated channel after a complete `MTBD7R` snapshot.
Each new round carries current origin consent. The relay reserves at most 16
such sessions per shared directory, allows 15 seconds between rounds, and sends
a one-shot V6 snapshot at capacity or on the 32nd round. The participant scopes
reuse to the authenticated identity, endpoint, privacy and directory generations.
Disabling directory discovery, changing the preferred office or changing the
signed local announcement retires old directory channels. Failed endpoints use
jittered exponential retries up to 60 seconds and retain the previously negotiated
version until its upgrade probe is due. Endpoint or network-generation changes
admit discovery again. The relay verifies registration and optional consent
before publishing the new lease and origin together. Each admitted snapshot row
is encoded once and packed within the negotiated frame limit.

A managed permit follows the connection lifetime. The accept loop reserves
capacity before accepting and retains inbound handshake bounds. Opposite-direction
progress must remain possible.

**There is no “exactly one connection per relay” guarantee.** Seeing 100 people does not require 100 simultaneous TCP connections; the shared budget remains 32. Different conversations can reconcile sequentially through retained relay connections, but parallel operations can use multiple slots for the same relay. Introducing true multiplexing would require explicit stream IDs, fairness, cancellation, backpressure and compatibility design rather than silently reusing the current sequential wire.

Mailbox receiving remains one participant-owned producer. Its bounded relay
exchanges have independent due times; it does not wait for every relay to finish
before scheduling another turn at a healthy source. The first successful source
becomes the local primary, leaving one slot reserved even during its three-second
idle interval. A rotating alternative retains the other slot so slow or recovered
sources can deliver copies held only there. Primary success does not cancel a
valid alternative. A failed or removed primary yields; due records are bounded
at 256 full-identity/endpoint/privacy-generation keys.

Roster timestamps, ordering and unrelated office churn do not restart valid
in-flight exchanges. Only retired exact keys are canceled individually; a network
or privacy-generation change cancels the producer's owned futures before a new
batch starts. Every relay and mailbox still rechecks current receive authority.
The public one-shot drain API retains its existing four-candidate/two-concurrent
behavior and shares the same one-office exchange implementation. Three seconds
is a scheduling interval after that office completes its own bounded exchange,
not a promise about end-to-end delivery. Relay custody remains distinct from
recipient confirmation.

### Performance interpretation

Availability and bounded resource use are distinct from throughput. Directory polling, pairwise federation inventory computation, encryption, disk persistence, per-recipient fanout and retries still cost work. A denser trusted relay graph can improve route availability while increasing repeated inventories and connections. A connection cap prevents unbounded concurrency; it can also increase waiting under load.

Measured loopback rehearsals on the reviewed checkout observed:

| Members | Sender contacts | Offline members | Send  | Online convergence | Offline recovery | Total including setup |
| ------- | --------------- | --------------- | ----- | ------------------ | ---------------- | --------------------- |
| 20      | 2               | 4               | 37 ms | 2,992 ms           | 103 ms           | 5,218 ms              |
| 50      | 2               | 10              | 78 ms | 2,673 ms           | 223 ms           | 8,277 ms              |

These are single-run observations with real authenticated loopback TCP, cryptography and local disk work. They are not controlled comparative benchmarks, three-site measurements, Internet latency promises or proof of a 1,024-member group's behavior. Retain named workload, topology, offline population and timing boundaries when reporting performance.

### Compatibility and migration

- Keep original public startup configuration entry points compatible; new optional network controls retain legacy defaults.
- Add roster capability without redefining the meaning of the existing LAN provenance flag. Older frontend/backend combinations fail conservatively for unknown route capability.
- Negotiate directory/federation versions explicitly. Legacy opaque mailbox copies remain relay-specific; modern v3 custody is the federation path.
- Never substitute clear-header relay upload for an unsupported opaque protocol.
- Preserve deterministic event identity, recipient binding, original arrival time and exact signed controls across retries, restarts and route changes.
- Preserve unique persistent relay keys and service data across deployment updates. Boot-service installation and reboot verification are separate acceptance tasks.

## 9. Settled decisions and acceptance evidence

### Implementation and evidence tracker

The table records existing observations from the optimization series, not fresh test execution each time this prose is edited. Tests below establish their named boundary only.

| Requirement                                  | Evidence                                                                                                                                                                                                               | Remaining boundary                                                                                                                                           |
| -------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Direct LAN/routed discovery                  | Runtime candidate/manual probe tests, roster route-provenance tests and direct real-machine encrypted message/file checks. Windows departed-peer UDP reset regression preserves listener operation.                    | Actual firewall, adapter, ACL and custom-port conditions still determine deployment reachability.                                                            |
| Direct routed relay selection                | Core route-origin matrix, IPC projection including authenticated gateway exclusion, frontend legacy/transition tests and browser persistence with a Tailscale relay candidate.                                         | A known route is rechecked during actual connection use.                                                                                                     |
| App joins remote relay's application network | Four-process `bridge_introduces_both_lans_and_delivers_both_directions` uses isolated discovery scopes, relay introductions and bidirectional opaque delivery through one reachable relay.                             | Logical scope isolation is not a fresh physical Tailscale measurement.                                                                                       |
| Direction and startup controls               | Actual TCP permission matrix/ABA tests, file-control checks, startup migration, host settings and browser recovery tests.                                                                                              | Receive-off can still receive encrypted wire bytes; send-off withholds return controls.                                                                      |
| Physical-only discovery                      | Shared IPv4/IPv6 scope and disclosure tests, plus real TCP with injected physical inventory preserving LAN roster presence and hiding overlay public consent.                                                          | Unknown adapter names fail closed; this is not a firewall or spoofing defense.                                                                               |
| Session capacity and reuse                   | Tests cover reuse, identity/account/role changes, policy revocation, cancellation, idle expiry and saturation.                                                                                                         | No one-busy-session-per-relay or process-wide socket cap.                                                                                            |
| Direct-first custody and recipient truth     | Durable delivery/receipt tests, stale-work guard and alternate-relay recipient confirmation checks.                                                                                                                    | One exact destination confirmation does not prove every sibling/group recipient completed.                                                                   |
| Consented file without a direct client route | Two-relay loopback validates controls, sender restart, full bytes, completion, invalid/stale controls and failed durable consent write handling. Physical recovery test transfers 130,000 bytes with matching SHA-256. | Arbitrary large-folder workloads and physical capture/storage failures need their own acceptance.                                                            |
| Equal federation and fallback                | Four-host text/group/file checks, three-relay logical propagation and the physical outage/partition case below.                                                                                                        | Four hosts at two physical sites do not establish three independent LANs.                                                                                    |
| Member-only group chain                      | Six-member authenticated TCP adjacent-chain tests cover background propagation after sender stop, sharing off, duplicates, outsider/removal denial and bridge partition/recovery.                                      | The physical three-site/two-Tailscale-edge arrangement remains conditional.                                                                                  |
| Pairing and sibling replay                   | Exact certificate/full-key tests, both-runtime restarts with third-party history, retained-session revocation, restricted retry and routed mac2015↔mac-mini history catch-up.                                          | Sibling certification and actual source reachability remain required; directory-only visibility cannot replace them.                                         |
| Live call media                              | Mac Chromium↔Windows Edge uses real SDK Noise signaling and an independently checked Tailscale ICE/DTLS pair; both decode 38 video frames and over 91,000 audio samples, then release capture/connections.             | Synthetic sources do not establish native WKWebView behavior or physical camera/microphone quality. No mailbox-signaling fallback was tested or implemented. |

### Worked example: current Mac, Windows, mac2015 and mac-mini

In the installed topology, the current Mac, Windows and mac2015 share one physical site. mac2015 has an actual Tailscale path to mac-mini at the second site. Windows/current-Mac reachability to mac2015 does not imply their own direct Tailscale path to the mini.

```mermaid
flowchart LR
  subgraph X[Physical site X]
    A[Current Mac app]
    W[Windows relay]
    P[mac2015 relay]
    A --- W
    A --- P
    W --- P
  end
  subgraph Y[Physical site Y]
    Q[mac-mini relay]
    B[Test client on mini host]
    Q --- B
  end
  P -- Actual Tailscale edge --> Q
```

A can prefer P and try W if P fails. W can deliver across sites only if a surviving route reaches Q; W→P→Q does not survive P's outage. The physical recovery rig therefore constructs and verifies a separate surviving graph before claiming failover.

**Dated physical recovery evidence (2026-10-16):** Four disposable equal relays share one public manifest: P/current Mac, R/Windows, Q/mac2015 and S/mac-mini. A bounded precheck establishes that R cannot directly open TCP to S. After preferred P stops, A/current Mac delivers encrypted mail through R→Q→S to B/mac-mini and obtains recipient confirmation. A 130,000-byte consented file survives sender restart before approval, saves matching SHA-256 bytes and returns completion. Stopping Q for at least three seconds leaves the next message absent from B's queried history and A Awaiting; restarting Q with its retained identity restores delivery and confirmation. Disposable profiles/rules are removed; installed services remain untouched.

**Other dated observations:** Disposable clients on the current Mac, Windows and mini completed all 12 directed encrypted DMs through configured legacy/federation paths, and a four-member group exchanged messages across the installed federation. Direct mac2015↔mini and current-Mac↔Windows Tailscale files matched SHA-256. Installed mac2015 and Windows relays separately delivered offline DM/group work to a restarted recipient. SDK pairing across mac2015↔mini preserved original history IDs, sharing off/on behavior and receiver restart persistence.

A client and relay on the mini are different application identities but share one physical machine. A separate ordinary client on the mini's LAN remains a distinct deployment acceptance case. Three independent physical sites, native macOS WebView calls and physical camera/microphone quality remain unverified; do not describe them as implementation completion evidence.

### Requirement assessment

| Original expectation                                      | Baseline decision                                                                                                                                         |
| --------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Same-LAN apps work without a relay.                       | Implemented, conditional on visibility and permitted application networking.                                                                              |
| P2P first; post office optional.                          | Implemented. Custody can still be attempted while exact recipient completion is outstanding; group custody has its own recovery purpose.                  |
| Multiple equal relays and automatic alternatives.         | Implemented under reachability/trust. Same role does not mean cloned keys or automatic enrollment.                                                        |
| Direct Tailscale app-to-relay participation.              | Implemented, including preferred-relay UI selection and eligible participant introductions.                                                               |
| Any reachable relay automatically federates everything.   | Not the baseline. Federation trust is explicit and presence is opt-in.                                                                                    |
| One TCP connection carries every conversation to a relay. | Not the baseline. Bounded exclusive sequential reuse is current; true multiplexing remains a separate design.                                                   |
| One connection bound for the whole machine.               | Not implemented or claimed. The ordinary Node-managed TCP budget is 32, plus four bounded outgoing mailbox watches and the other specified exclusions.    |
| Member chains can carry group messages across sites.      | Implemented for authorized connected sharing holders; physical three-site acceptance remains separate.                                                    |
| Every feature works through opaque federation alone.      | Not implemented or claimed. Calls and full sibling replay require their own live authenticated routes.                                                    |
| Native WebView media is release-verified.                 | Evidence gap. Native camera/microphone and actual ICE/DTLS/media quality require the owning platform gate.                                                   |
| Three independent physical sites are release-verified.    | Evidence gap. Current relay evidence covers the named disposable and installed scenarios only.                                                               |

## 10. Development guardrails and review checklist

### Change ownership and safe extension

1. Identify the policy/state owner before editing. New transports consume core candidate and admission interfaces; new UI surfaces consume role/provenance projection.
2. Keep device identity, account identity, endpoint and route source distinct. Never infer “same host,” “same LAN” or “human participant” from an IP/name.
3. Write down the feature's acceptance, custody, recipient completion and presentation transitions. Make durable mutation precede the claim it supports.
4. Apply send/receive/private policy to controls and retries as well as primary content. Recheck generation after asynchronous work and preserve accepted local intent.
5. Reuse sequential sessions only with explicit protocol completion. New first-frame protocols dial fresh unless compatibility and multiplexing are deliberately redesigned.
6. Bound snapshots, parsers, fanout, tasks, waiting, retained sessions and storage. State which budget owns each resource.
7. Avoid a central global hub assumption. Prove actual alternatives in the reachable trusted graph; a spare local relay without an onward edge is not cross-site failover.
8. Preserve group authority and sharing boundaries on every sync source. Do not expose an entire private log because one invited event is present.
9. Test restoration as well as steady state: offline/online, privacy changes, account adoption, cancellation, route loss, preference return and disk failures.
10. Update the owning guide and evidence row when a contract changes. Keep the Q&A and topology summary consistent; do not append contradictory “latest update” paragraphs.

### Minimum feature review matrix

| Change                 | Required focused checks                                                                                                                                         |
| ---------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Discovery/route policy | LAN and routed origin, IPv4/IPv6 where supported, indirect hints, interface changes, expiry and privacy toggles.                                                |
| Preferred relay UI     | LAN/routed eligibility, infrastructure-only role, legacy backend fallback, saved unavailable preference, route recovery and failed save/load.                   |
| Relay data path        | Both directions on/off, master off, live changes/ABA, receipt/file controls, direct-route coexistence and preserved local work.                                 |
| Federation             | Untrusted denial, version fallback, origin expiry, duplicates, multi-hop graph, partition/rejoin and alternate route with exact recipient result.               |
| Group propagation      | Accepted/removed/new member authority, sharing off, sender stop, adjacent member chain, duplicate paths and offline holder recovery.                            |
| Files/folders          | Exact consent revision, failed durable decision, sender/recipient restart, chunk integrity, completion binding, route failover and safe export.                 |
| Calls                  | Direct and relayed device authentication, unknown/unreachable target, actual ICE/DTLS/media, blocked transit, hangup/timeout and capture cleanup on each claimed platform.             |
| Pairing/siblings       | Wrong/expired/single-use code, concurrent enrollment, full-key/certificate binding, old-session revocation, lost-response retry and category-controlled replay. |
| Session manager        | Shared capacity, direction progress, identity/account/role changes, stale policy, canceled borrower, idle EOF/expiry and unexpected frames.                     |

Use affected unit/integration tests during ordinary development. Add a real loopback assertion for changed networking/crypto boundaries. Run a specific process/browser/physical case when it is needed to prove the changed path; reserve full suites for the established PR/CI gates or explicit requests. [Testing feedback loop](testing-feedback-loop.md) and [acceptance rigs](../scripts/README.md) define commands and environments. Temporary evidence and local planning files stay outside commits.

### Extensions requiring a separate design decision

True stream multiplexing, trust of unapproved discovered relays, hot federation revocation, anonymity, stronger replicated-storage guarantees and unrestricted cross-site IP routing are not implied by this baseline. Each would change authority, resource or wire semantics and needs explicit requirements, compatibility/security analysis and its own acceptance evidence. TURN media relay and mailbox-backed call signaling are different: they are implemented as explicit opt-in, site-managed call paths under the deployment contract, while native WebView media and three-independent-site acceptance remain unverified evidence gaps.

The guiding question for future changes is: **Does this preserve local-first communication, explicit authority, equal trusted relay roles, endpoint-owned delivery truth and bounded recoverable work across the actual reachable graph?** If not, revise the design deliberately before presenting the behavior as compatible.

## Push-driven reconciliation and recovery

Group recovery retains a fresh queued turn after an authenticated peer applies
metadata or content and stale sibling rounds have retired. Quiet comparisons do
not requeue themselves. Targeted turns rotate across pending group identities
in batches of at most eight and rotate selected peers independently of periodic
fallback turns; two active groups and three selected peers remain the bounds.

Background scheduling compares canonical endpoint/provenance sets, with a
distinct legacy fallback when no route describes the explicit address. Renewals
may reorder preferred dialing without creating work. Mailbox work identity also
binds public identity, account, role and privacy generation; physical transport
and session authentication remain keyed by the actual endpoint. Local prepared
selections may survive a completed no-progress outcome under their existing
bounded source/authority-qualified cache, without changing rejection or custody.
Transport errors and cancellation still release operation-owned preparation.

Durable state is authoritative. Notifications schedule reconciliation; they never
serve as delivery proof, replace signed membership, or transfer plaintext authority.
Per-domain coalescing watches retain only the newest generation. Desktop host
producers subscribe before installation, wait for the installation barrier, and
stop with their exact runtime authority. Invalidations carry host owner, account,
device and domain; locked sessions suppress emission and frontend consumers reject
retired scopes. Boot/unlock and periodic reconciliation repair missed notifications.

Linked readers ready during the same notification or recovery dispatch share
one device-policy read, deadline and admission slot for that runtime and account.
Retire the shared reference at the microtask boundary. Later notifications,
deferred initialization, retries and explicit settings reads fetch fresh policy.
Each reader independently checks its lifetime before using the result.

The bounded reception bridge preserves eight fixed invalidation domains
covering state, roster, delivery, files, documents, sync status, read receipts
and private delivery. Private delivery and file progress leave channel custody
unchanged. The broader delivery signal covers both private and channel work. A demand page acknowledges only the domain versions it
observed; newer changes remain dirty until a later acknowledged page. Initial
installation and renderer reset request a full state repair once. Empty pages
and file progress do not manufacture global state changes. A legacy state receipt
without domain metadata still requests full reconciliation. Roster-only changes
refresh people without reloading groups, drafts, preferences or read-receipt
inventories; a concurrent full refresh retains its independent work and cannot
roll newer roster facts back. Focus and sparse recovery remain available.

Core desktop observations retain independent cumulative state, document and sync
status revisions; coalescing cannot replace an earlier broad change with a later
narrow one. Draft and customization-pack commits invalidate documents; actual
sync-status changes invalidate status. Authority-bearing documents and unknown
changes retain broad state repair. A document import that also changes sync
status retains both domains. Existing core UI subscribers still receive every
legacy wake. The native bridge captures revisions before its installation wait
and forwards them only under the current runtime authority. Narrow status or
document events do not reload group summaries, members or personal conversation
state. Document-only consumers also ignore known status-only events; absent or
unknown scope keeps conservative reconciliation. These are observation hints,
not cached permissions or durable progress.

The [performance requirements](performance-requirements.md) own cross-cutting
idle measurement and demand-driven-work rules. Modern desktop projection recovery
uses coalesced foreground activation and a five-minute fallback; accepted edits
and scoped native invalidations remain prompt. Legacy presence and roster keep
their two-second compatibility reads; watched-file legacy reads use five seconds.
Actual expiry/quality deadlines and pending boot/group-control recovery are
independent of these fallback intervals. Available receipt pages continue in
bounded batches rather than waiting for another fallback tick.

Linked contacts and appearance check the device policy before fetching account
preferences. Hold outgoing edits while the check is unresolved or fails. A
joining device captures its local contacts once so pre-existing choices do not
become edits. While paused, keep that baseline and compare it with the latest
committed choices on resumption. Acknowledge equal values without rewriting
them. Favorites and hidden contacts advance their baselines independently
after each native commit. Explicit source preparation before pairing remains
separate. Native settings still recover local runtime state while appearance
sync is paused.

The desktop advertises push support through its owner identity snapshot. Supported
clients refresh roster, delivery, file availability and sibling preferences on
invalidations, with bounded fallback sweeps. Presence evidence still ages locally;
a timer used for expiry does not require a fresh IPC snapshot. Older hosts retain
the compatibility polling path. UI observations have ten-second watchdogs and an
explicit global budget of 64 unfinished read operations; a watchdog cannot cancel a
native mutation or release its actual backend resources. Runtime observation and
admission waits have five-second deadlines. Successful group summaries and member
subsets publish without waiting for a stalled member; publication bursts coalesce.
Periodic roster work is single-flight and preserves one pending event refresh.
Presence, delivery and file observations also retain a coalesced follow-up when
an invalidation arrives during a read, so stale snapshots cannot consume a wake.

Relay upload and download bound each candidate independently and retain bounded
cooldowns and rotating mailbox cursors. A silent preferred relay cannot consume
all attempts. Waiting file consent releases sockets and worker capacity; durable
offers remain retryable. File exchanges use independent workers and a network
operation deadline rather than a 400-ms scheduler quantum. Recipient recovery
uses plausible author/authorized-member sources, bounded concurrent requests,
coalesced consent/route/network wakes and adaptive anti-entropy. Opaque exchanges
retain event identifiers and a two-MiB wrapper cache, authorize bounded outgoing
pages afresh and process incoming wrappers without rebuilding every ciphertext
projection for each chunk. Existing protocol inventory metadata still scales with
retained event count; the cache is not a claim of constant-cost large-file sync.

Sibling history immediately continues bounded pages with fair peer scheduling.
Optional V2 wake hints carry only account identity, a process epoch and a monotonic
local revision. Exact certified siblings acknowledge the hint and schedule the
existing policy-checked pull. Two senders coalesce changes for 100 ms, use a
five-second exchange deadline and retain a sixty-second failed-capability cooldown.
Local durable changes coalesce into bounded hint senders; imports do not republish
hints, preventing feedback loops. Old peers
reject the appended optional tags safely. Five-minute reconciliation repairs lost
hints and legacy peers, and visits only currently eligible sources. Cached routes
and certificates alone do not make a sibling available. Fresh signed discovery,
admitted private authentication or an authenticated hint can resume the exact
source; unchanged heartbeats and generic local maintenance notifications do not
restart all sibling pulls. Private availability is bounded, expires and is fenced
by identity, privacy, network and synchronization policy. It does not publish an
invisible device in the public roster.

Each receiver owns its partial history/document comparisons and missing local
attachment work. Offline sources park this work rather than repeatedly failing;
fresh availability resumes it. Runtime comparison cursors are memory-backed,
while accepted imports remain durable. Source retention and the source's own
unacknowledged delivery work retain their separate owners. Hint acknowledgement
confirms only the hint, never content receipt. Offline status preserves the local
missing-attachment count; protocol, content and storage failures remain failures.
Missing-byte selection retains at most 256 candidate IDs per source. Attachment
terminals continue this local handoff without restarting source history; local
refills share one worker. Handoffs retain the total missing count separately.
Page selection still traverses
local file metadata and is not a constant-cost query over arbitrary retention.
Existing frame indices and stored encodings remain unchanged.
Appending records does not reset a forward cursor: a changed sweep schedules a
fresh pass for IDs inserted behind that cursor. Up-to-date status requires a
completed validated sweep and no pending attachment work. Four synchronization
workers and two attachment workers keep document/history lanes and file downloads
within their existing budgets; network deadlines and policy cancellation bound
asynchronous exchanges. Tracked blocking work keeps source scans and durable
imports out of the shared network accept task, and runtime retirement waits for
admitted persistence work.
One metadata index selects at most sixteen payloads per page; append-only sources
extend the index, while erasure, policy and membership changes invalidate it.
Known-account history uses a first-DM metadata index that scans only appended
suffixes and discards remembered routes after erasure or rewrite.
Pairing applies record and serialized-byte limits while selecting borrowed rows,
before copying plaintext. Avatar ties use one deterministic content order during
both live admission and replay, with clear tombstones winning equal revisions.
Preference consumers use the core's `(revision, device_id)` order. Contact imports
persist whole records in bounded batches, compare the expected local record at
the commit boundary to preserve concurrent local edits, and reload each affected
UI projection once. Linked imports respect account-personal conversation removal;
local committed mutations wake publication immediately.

Routine local group-access/inventory publication compares the existing source,
profile, proof, policy, document and device metadata before reading bodies.
Roster and registered-device owners each retain one lazy 32-byte content digest
under their existing lock. Roster identity includes all exported filtered historical
and live signed announcements; registered-device identity includes its account and
complete canonical devices. Successful content mutations invalidate these hints;
unchanged heartbeats and duplicate device records do not rebuild them. Device
persistence failure cannot publish a new digest. The domain-separated outer
projection hint still captures current source, privacy, policy, profile, proof,
document and group inputs. Digest reuse grants no permission, extends no presence
lease and suppresses no route or expiry observation.
Account-channel and custody schedulers observe this storage-backed hint through
the existing single local-repair slot. The actual blocking worker owns its slot
and retirement admission through cancellation; observation returns only after
releasing them, before any network exchange. The synchronous projection remains
available to existing storage workers and direct readers. Completed account-group
maintenance without inherited devices can reuse a matching input at the sparse
repair deadline. Inherited-device repair, distribution refresh, legacy checks and
incomplete work retain their deadlines. Current authority and exact-source fences
remain mandatory when publishing an effect.
The lifetime-owned maintenance cursor retains its pre-work input across bounded
pages; newer inputs retain a follow-up. Failed publication stays dirty with its
own five-second retry deadline; a settled pass keeps a five-minute integrity
repair deadline. Those timers wake local work without manufacturing peer refresh
traffic. Direct document reads and authorization retain their integrity checks.

The indexed digest worker advances a process-local preparation epoch after
committing global readiness and before the existing mailbox wake. The outbound
scheduler samples it before checking readiness and compares it on a local miss
and on coalesced changes. Before a complete round, a newer epoch can shorten
one local preparation wait, preserving at least 100 ms from that miss. Subsequent
misses keep exponential pacing up to five seconds. Preparation misses have a
separate counter and cannot erase stale, capacity or remote retry history.
Each retry revalidates durable readiness. Route and full-batch deadlines remain
in force. Fixed per-edge fields require no new polling or persistent storage.

Federation wakes on durable mailbox, directory and effective route changes,
coalesces bursts and caches unchanged inventories. Full or deferred batches
and local failures each accumulate a separate per-edge delay from 100 milliseconds
to five seconds. Alternating between these outcomes preserves both histories.
Only a successful short batch with no deferred work resets both delays. Mail and
presence notifications do not bypass a saturated edge's continuation deadline;
other healthy edges retain independent progress. Complete outgoing and inbound exchanges
have absolute deadlines and rotate mailbox attempts across failures. Bridge
negotiation distinguishes transport/malformed/policy failures from supported
compatibility fallback and retains bounded per-relay retry state. Discovery keeps
startup/interface/manual probes prompt, paces bounded unicast slices, rotates
unfinished sweeps and backs off with jitter within the public presence lease.
Periodic discovery, lease refresh and anti-entropy remain required recovery paths.

Regression evidence belongs to owning unit/loopback suites and validation contracts.
Native cross-platform lifecycle and large-workload throughput acceptance remain
separate from mocked browser behavior and local focused test results.

A range turn may admit a valid owner control that invalidates its own captured
principal view. After actual record admission, stop using that view, discard its
old derived checkpoint and return unfinished progress for fresh qualification.
Do not close a healthy framed stream or acknowledge the obsolete comparison as
complete. Staleness before admission, staleness with no admitted record, and
non-staleness storage failures retain their explicit error paths. No invalidated
view may serve further exports or publish a retained cursor.


### Group meeting member media paths

A path is scoped to one group, meeting, connection and unordered pair of admitted devices.
Both devices grant their own ICE credentials to the same participating carrier. The carrier
selects interfaces from direct peer routes and pins each source address and UDP port after an
authenticated ICE Binding request. An endpoint signs and seals negotiation routed by a member.
Only the endpoints terminate DTLS-SRTP. A carrier holds at most six pairs, each with two UDP sockets,
a 2 KiB datagram limit and a 256 packet/second budget per direction. A busy output drops the
datagram. Meeting exit, retiring a device, runtime or lock changes and a 30-second idle deadline
release the path. An inactive meeting has no packet worker. For adaptive peers the original
offerer samples one connected audio leg every four seconds. Three consecutive active windows
above 8% loss or 450 ms RTT can initiate one alternative per minute. During a trial both
connections use the same microphone and only one remote stream plays. A two-second comparison
requires advancing audio on both connections and either halved loss or a 30% RTT improvement
within the loss guard. The participants acknowledge a switch before retiring the original.
An unsuccessful trial restores the original leg. Old clients use ordinary ICE negotiation. Browser acceptance must check both
directions of an isolated pair and continued audio at the third device across recovery.

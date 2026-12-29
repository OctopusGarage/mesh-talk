# Shared client and post-office architecture

This is the implementation plan for [the roadmap](../roadmap.md#shared-clients-and-post-offices).
Use the current protocol and storage schema for fresh installations. Release
acceptance exercises the current desktop, PWA, native office and Worker together.
Recovery covers failures of the current system, including process restart,
interrupted delivery and lost devices. Historical peers, installation upgrades
and conversion of prototype stores are outside the implementation scope. Record
changes to the target in the [decision log](../decisions.md).

## Four roles and their processes

| Role | Composition and process lifetime | Authority |
| --- | --- | --- |
| Desktop App | Tauri host, native node and WebView. Compose client logic with selected office functions in process. No second daemon required. | A user device. Local grants may allow LAN custody, group assistance or a paired browser gateway independently. No implicit directory membership or transit. |
| PWA | Static TypeScript application with a client WASM binding, optional compute worker and a service worker for the shell and push. | Independently certified device. Holds its own keys and outbox. No always-on relay obligations. |
| LAN office | One managed native service with discovery, Noise, optional HTTPS/WSS, local storage and an outbound connector to approved offices. | Site custody, directory, federation and optional Drive or call assistance under explicit policy. Continues serving local peers during isolation. |
| Public office | Same office decisions in a native process or a Worker adapter. Optional front proxy, object storage and TURN provider. | Public rendezvous, scoped storage, live signaling, push subscriptions and credential verification. No authority to read private chats, enroll arbitrary devices or control a PC. |

LAN and public are deployment profiles. A hybrid host applies separate listener
policies, identities where required, quotas and disclosure rules. An App never
inherits public exposure by importing an office module. Direct LAN operation
continues with zero offices. A client may reach an authorized public office
without a LAN office. Keep bot hosts, MCP, management CLI and standalone Drive
as optional integrations or modes. Do not make them prerequisites.

## Starting point and dependency direction

Desktop and native offices share the Rust node in `mesh-talk-core`.
The Worker imports `office-core.mjs` and loads the shared Rust protocol
through `worker-wasm.mjs`. The Node adapter exercises the Worker handler
locally for conformance tests. The standalone watcher also runs only in tests.
The [offline snapshot tool](../network/post-office-federation.md#transfer-a-public-account-offline)
can read and write a stopped local test directory without starting a server.
For deployed LAN offices, use the [embedded outbound connector](../network/post-office-federation.md#connect-a-native-office-to-an-approved-public-mailbox)
and give each route one writer.

Dependencies below point from caller to owner. Treat these as modules first.
Create a crate only when a second consumer, target restriction or measurable
build benefit justifies the boundary.

| Caller | Dependencies | Excluded from the shared layer |
| --- | --- | --- |
| Application protocol | Existing mesh-talk-protocol and [Foundation primitives](sdk-business-boundary.md) for identity, mailbox, replication and crypto | UI, OS keys, HTTP servers, vendor APIs and database connections |
| Client decisions | Protocol, endpoint encryption, conversation and outbox transitions, sync progress | Browser globals, Tauri IPC and server secrets |
| Office decisions | Protocol, admission, quotas, deduplication, custody, leases, scoped forwarding, notification eligibility | Endpoint decryption keys, client UI and cloud bindings |
| Realtime and routing | Protocol, session state, authorized capabilities, reachability evidence and deadlines | Live sockets, platform clocks, global mutable preferences and business delivery verdicts |
| Native composition | Existing core runtime, discovery, TCP/Noise, SQLite, OS credentials, shutdown supervisor | Cloudflare dependencies in native builds |
| Browser composition | TypeScript UI and I/O, typed WASM exports of client decisions | Native runtime, office administration and the office signing key |
| Worker composition | Office WASM exports plus thin platform adapters for requests, sockets, storage and alarms | LAN multicast, local filesystem assumptions and the full native node |

Keep one owner for a rule even when platforms need different I/O. Pass bounded
inputs and explicit time into the shared logic. A storage adapter must atomically
recheck current grants, deduplicate, apply quota and commit custody before
success can escape. A retry after a lost reply returns the same custody outcome
without another notification. Never hold a transaction across remote I/O.
Use a durable pending job for external side effects. Keep one active writer
per mailbox cursor. Give stale completions no authority
after a session, account, permission or writer generation changes. The embedded connector owns its cursor, cancellation and joined shutdown.

## Deployment choices

Deploy each public office on either a native relay or a Cloudflare Worker.
Both hosts serve the same signed mailbox protocol. They share request
verification, certificate and envelope
checks, writer roles, custody admission, receipt reuse, notification eligibility,
mobile proof steps, route capacity, presence leases and live visit validation
through `mesh-talk-protocol`.
Both adapters use the same origin-list policy, directory revision and byte
limits, phone socket actions, and live permit replacement and disclosure
rules. Hosts own URL canonicalization, current grant lookup, atomic storage,
socket queues and cancellation. Consume a matching visit before sending.
A full queue cannot make the permit reusable.

The PWA uses the Rust mailbox outbox rules for route ownership, explicit
transfers, retry and recovery pauses. IndexedDB owns the durable row and
rechecks its route before committing. Native account DMs use their own
recipient delivery evidence. A signed mailbox receipt cannot stand in for
that evidence.

| Deployment | Entry point and network | Durable state and background work |
| --- | --- | --- |
| Native public office | Run `mesh-talk-node --post-office` with `--office-http-public`, the loopback HTTP port and grants file behind an HTTPS/WSS proxy. A self-host can run without Cloudflare credentials. | The relay owns its encrypted profile, account-scoped custody and expiry loop. Optional push uses the configured VAPID file. |
| Cloudflare public office | The Worker handles HTTPS/WSS and dispatches requests to the account Durable Object. It loads protocol checks from the compiled WASM module. | The object owns SQLite transactions, socket authorization and alarms. Cloudflare bindings supply deployment secrets. |

The prerelease and published sites serve the same PWA assets for a given
revision. Each installation owns its device keys. A public office checks the
actual HTTPS origin against its configured list on HTTP and WSS requests.
WebAuthn challenges and credentials stay bound to that origin. Do not infer
a site's identity from a field in the request body.

A phone uses the office origin and pinned signing key. Two fresh deployments
have independent identities and mailboxes. Repointing a URL does not transfer
mail or grant authority. Follow the [offline restore procedure](../network/post-office-federation.md#restore-a-public-account-into-a-stopped-native-relay)
when transferring supported state. Never mount two writers on one database.

Keep native binary and OCI packaging in [release tooling](../post-office-release.md).
For the Worker, measure per-account storage, hot-account load, invocation
cost and idle behavior. Evaluate a container host only after validating
persistence, exposed protocols, startup and long-lived connections.
Exercise the same protocol cases on both hosts from empty stores. Check
native restart and Worker wake separately, including revocation, cursor
continuity, duplicate deposits, expiry and interrupted delivery.

## Realtime connections

Use the current authenticated duplex WSS protocol for office connections.
A foreground browser connects to a consenting App gateway or office. A native
App can reach a public office directly. Each LAN office initiates outbound
WSS to selected public offices. Public peers may federate under mutual
authorization. No inbound home port or arbitrary network tunnel is required.

1. Pin the office identity. Verify origin where applicable, exchange a fresh
   challenge and bind the signature to version, endpoint, device and session.
   Authorize each scope and check each mailbox proof separately.
2. Exchange authenticated capabilities and leases. Intersect them with local
   policy, consented routes and current grants. Reject unknown mandatory
   features. Capability advertisement alone grants nothing.
3. Multiplex requests, responses, subscriptions, pushes and acknowledgments
   using bounded frames, request IDs and session generations. Support mail
   submission and reads in both directions, directory updates, device
   revocation, live call and remote-control negotiation and TURN requests.
   Never put bearer secrets in URLs or diagnostics.
4. Keep transport acknowledgments, signed custody, authenticated recipient
   evidence and read state distinct. Advance a durable cursor only after
   verification and local commit. Reconcile from it on reconnect. Retry an
   ambiguous write with the original ID and selected owner. HTTPS remains
   available for catch-up and large transfers when a live socket is unavailable.
5. Drop expired signaling. Never replay control input or queue visits as mail.
   Give revocation and stop traffic priority. Bound frame bytes, outstanding
   requests, queued bytes, subscriptions, retries and concurrent peers before
   enabling a route. Disconnect slow consumers with a resumable error.
6. Close superseded sessions and cancel timers on revocation or shutdown.
   Use jittered backoff and an explicit idle budget. Reuse the
   [scheduling owner](scheduled-work.md) and [relay event owner](event-driven-design.md).
   Measure cold start, quiescent memory, wakeups, peak queues, reconnect storms
   and return to idle against [performance requirements](../performance-requirements.md).

For a path A → LAN E → public P → LAN F → B, require scoped reverse reachability,
authenticated destination registration, loop detection, a finite hop budget
and an end-to-end deadline. Test stale leases and loss in each direction.
Native federation supports one intermediate office using the
[bounded signaling route](../network/post-office-federation.md#one-to-one-call-deployment).
The Worker mailbox socket does not carry these Noise frames. Two foreground
PWA devices on one account can exchange encrypted WebRTC descriptions over
[one-use WSS permits](../network/post-office-federation.md#foreground-phone-notifications)
after the receiving device explicitly allows a call and the other device
requests it. Each endpoint issues its own visit for one audio description.
Favor verified direct routes where appropriate. Rank allowed alternatives
per operation using health, network cost and recent success. Preserve private
LAN restrictions. Keep actual WebRTC ICE selection independent of signaling.
STUN discovers mappings and TURN relays encrypted media when necessary.
Use coturn or a compatible provider with short-lived credentials. WSS does
not carry desktop video by default. Host consent remains authoritative.

A [single phone enrollment](../decisions.md#one-phone-enrollment-across-same-account-desktops)
authorizes messaging through enabled, synchronized same-account desktops.
Their signed directory includes public LAN roots and office suggestions.
The phone groups roots by fingerprint, checks each host separately and only
activates offices that admit its own account and device.
Desktop account commands and direct mailbox events have different signers.
The phone signs a sealed command for the selected computer, which sends
through its native account outbox. A direct mailbox event carries the
phone's own device signature.

### Which endpoint owns the connection?

Use these boundaries when evaluating stages 4–7. A working route proves only
the operations exercised by its endpoints.

| Path | Current owner and boundary | Evidence for the broader target |
| --- | --- | --- |
| Desktop App to public mailbox | A [signed-in desktop](../network/post-office-federation.md#connect-a-signed-in-desktop-to-a-public-mailbox) uses device grants for HTTPS mail and WSS notifications across up to four approved offices. Each office consumes its own pages. The outbox ranks eligible offices by recent latency and write failures. After login it resumes from the last retained page checkpoint for that source. The [bridge connector](../../crates/mesh-talk-core/src/bin/mesh-talk-node/office_upstream.rs) runs under `--post-office`. | Run an ordinary signed-in desktop without an office service or bridge grant. Exercise direct public mailbox send, catch-up after reconnect, and cancellation on logout. Verify the device grant and cursor independently of the relay. |
| Real-time visits across sites | [Native federation](../network/post-office-federation.md#one-to-one-call-deployment) routes device signaling. A public mailbox socket supports [one-use phone visits](../network/post-office-federation.md#foreground-phone-notifications). | Exercise a public route with native connectivity blocked. Demonstrate attended negotiation, host consent, revocation and immediate stop for remote control. Keep input and media out of durable custody. |
| Media across separate NATs | The [desktop](../../crates/mesh-talk-core/src/node/call/turn.rs) can request short-lived credentials from a pinned office. The [foreground PWA](../../pwa/src/voice-session.ts) defaults to direct ICE. Per-call approval enables a signed TURN grant over the selected public office socket for mixed or relay-only ICE. | For browser relay support, require an explicitly approved issuer and credentials scoped to setup. Block direct candidates, verify the selected relay pair and bidirectional audio, then block TURN too and verify bounded failure and microphone release. |
| Device continuity | A passkey can authorize an office operation or unlock local records. New device certification still requires an authorized device. | Test an already certified phone with its desktop offline separately from enrolling a fresh phone. Independent enrollment requires the reviewed recovery design below. |

## Proposed authorization for federated delivery

**Implemented boundary.** [Trusted network forwarding](../network/post-office-federation.md#forward-new-mail-through-a-trusted-network)
supports a signed account default at the admitting public office, explicit
device exceptions, scoped inventory, member replacement and reverse custody.
The account partition is the authority for devices using that network.
Upgraded HTTPS and native connectors carry the [earliest custody deadline](../network/post-office-federation.md#retain-the-earliest-custody-deadline).
Legacy grants remain independent. There is no implicit replication of
consent to another trust authority.

**Target.** Approve a device once and choose a delivery
scope once per account. Any reachable, admitted office can take a sealed
message into custody within that scope. Operators enroll offices in a federation
once. Adding a member to an already approved network requires no phone QR,
account bridge grant or change of conversation. Joining another network,
changing the trust authority or widening visibility requires fresh consent.
A user who selected a fixed set of office identities retains that fixed set.

### Current limits and design choices

Native [federation](../network/post-office-federation.md) already exchanges
opaque v3 envelopes between trusted offices. Public HTTPS/WSS custody currently
stores mail in an account partition. Its legacy [connector](../network/post-office-federation.md#discover-account-mailboxes-from-a-native-office)
requires an independently permitted account inventory on each selected bridge.
Multiple inventories can share one pinned service today. An announcement or a
successful deposit can coexist with zero active importers. Neither authorizes
mail transfer. Keep this compatibility path available during migration.

| Approach | Setup and effect | Decision |
| --- | --- | --- |
| Per-account bridge at each site | Requires account by site configuration. It can strand accepted mail if any required importer is missing. | Retain for explicitly scoped legacy deployments. |
| Enroll every office as a delegate for every account | Removes prompts but exposes account inventories and multiplies revocation state. | Reject. |
| Replicate eligible opaque mail under a federation policy | Configure peers once, keep device operations at the account boundary and resume independently per neighbor. Peers can correlate envelope metadata. | Target for a user-approved federation. |

### Who can do what

| Decision | Authority and evidence | Limit |
| --- | --- | --- |
| Install and unlock | The installation protects its keys locally. HTTPS, LAN trust roots, allowed web origins and passkeys have separate checks. | None of these creates an account device or federation member. Development and release origins keep separate keys. |
| Enroll or withdraw a device | The account owner certifies each device and records signed grants and withdrawals in the replicated private directory. | A phone keeps its own keys. A grant to send cannot certify devices, issue network memberships or control a desktop. |
| Use an office | The operator admits the account under quota. A certified, current device proves its identity and operation scope to the selected office. | An office may deny local service. Account membership and an active network connection confer no general administration rights. |
| Choose delivery scope | An enrolled device signs the account default for an admitted network. Devices resolve the current choice at the authorizing office. | Independent device settings survive changes to the default. Preserve physical-LAN-only and restricted mailbox policies. |
| Forward an envelope | Each office authenticates its neighbor and checks current membership, network, allowed direction, scope, expiry and quota. | Only approved opaque mail and its delivery receipts participate. A neighbor receives no account credential, private directory, subscription, raw address book or account inventory. |
| Find people | The publisher's visibility policy controls public announcements. Private presence requires an audience grant. | Online never authorizes a read or retargets an encrypted conversation. A withheld observation leaves status unknown. |
| Sync private data | The signed account directory and feature grants authorize each writer, reader and withdrawal. | Remarks, avatars, sent history and settings keep their existing encryption, writer and conflict rules. Public contact names never replace private remarks. |
| Use optional services | File access, group membership, calls, TURN, OS notifications, remote control and agent access keep their own approval owners. | A delivery policy, TLS connection or push wake cannot substitute for those checks. |

For any operation intersect the applicable grants with current policy and
verified capabilities. A missing permission or unsupported operation excludes
that path. A signature mismatch or explicit denial stops the affected operation.
A stale configuration, timeout or missing route cannot widen its audience.

### Handoff and recovery

1. **Admission.** A client submits the existing opaque envelope and its selected
   scope to an authenticated office. Check device and account status before
   committing. Keep the account mapping private to the admitting office.
   Never forward credentials or impersonate the client. Allow local delivery
   without a public dependency.
2. **Custody.** Commit the envelope, original expiry and eligible forwarding
   work atomically before acknowledging storage. Use the existing event ID.
   An upgrade must explicitly preserve scope in the storage and wire contracts.
   The current shared v3 inventory cannot isolate arbitrary mixed networks.
   Keep restricted mail out of it. Reject unsupported isolation or use separate
   stores until eligibility is enforced on every inventory, read and export.
3. **Federation.** Use the existing bounded inventory and per-neighbor
   checkpoints. A LAN office can initiate an authenticated outbound connection
   through NAT. HTTPS/WSS and native transports must enforce identical transfer
   decisions. Keep one authorized session per neighbor and scope. Wake on a
   commit, membership change, reconnect or missed progress. Reconcile changed
   pages after a gap. Preserve original age across retries and hops. Cap work,
   memory, retry rate and retention at the existing relay budgets.
4. **Public adapter.** Project eligible deposits into a federation inventory of
   opaque mailbox and event IDs. Keep account indexes, policy generations,
   withdrawals and subscriptions in their owning partition. A split store needs
   a durable outbox at the custody commit, idempotent import and acknowledgment,
   and reconciliation after restart. A notification alone cannot commit a
   transfer. Return mail must be retrievable by its authorized endpoint through
   a matching mailbox scope without leaking which account owns that mailbox to
   another office. Test the reverse path with the sender's computer off.
5. **Delivery.** Deduplicate by immutable event ID on each hop and at the
   receiving client. Retry an ambiguous submission with its original owner.
   After custody the network may transfer that same envelope along any
   eligible path. Never generate a replacement message to obtain a receipt.
   A valid recipient proof can return by a different approved office.
   Keep device delivery distinct from reading and from history replication.

### Revocation and failure

- Device withdrawal stops new challenges, subscriptions and commits for the
  affected device. Recheck on commit after a concurrent withdrawal. Honor a
  newer denial before reconnect or replay. Old account credentials cannot
  authorize a replacement installation.
- Removing a relay closes its sessions, retires its pending work and prevents
  subsequent reads and exports. A partitioned peer may lag until the approved
  membership or policy expires. Require fresh authority before resuming. Never
  promise remote erasure of ciphertext that was already copied.
- Reducing scope stops further exports from the affected scope. Bind decisions
  to a policy revision and fence queued work at execution. New members receive
  only retained mail eligible under both the original scope and the current
  policy. Never backfill historical private or local-only mail implicitly.
- When all eligible paths are down, retain the original pending work until its
  deadline and resume on recovery. Denial, capacity exhaustion and expiration
  require distinct outcomes. Show no delivery confirmation without proof.

### Product behavior and rollout

During setup explain which trusted offices may store ciphertext and observe
mailbox identifiers, traffic timing and size buckets. Offer automatic delivery
within that network and a local-only choice. Keep a fixed-office choice in
advanced settings. Show one account-level choice, the current device list and
a way to revoke each device. Opening verified chat history should survive a
network interruption. Keep addresses, certificates, routing costs and retries
in Settings. Show saved locally, accepted and awaiting delivery, or delivered
in the conversation. When a confirmed forwarding gap persists, offer one
actionable explanation. A missing receipt alone cannot identify a failed hop.

Before enabling automatic federation, negotiate the capability, validate a
read-only comparison with current eligibility and migrate one approved scope
at a time. Keep one export owner during handoff and preserve cursors and
unacknowledged work through rollback. Legacy clients keep their existing
grants. Never silently convert a device, mailbox or account grant into network
consent. Retire manual account bridges only after the following gates pass.

- Two accounts, three LAN offices and one public office. Connect an enrolled
  phone on cellular with its computer off. Transfer both ways across LANs and
  return a verified receipt through another office without an account bridge.
- Add and remove a member during transfer. Block one path, all paths, WSS
  only and one direction. Restart after custody and before acknowledgment.
  Verify bounded catch-up, no duplicate display and no reset of original age.
- Exercise private and public presence, absent audiences, restricted mailboxes,
  stale grants, revoked devices, unauthorized networks, forged peers and
  exhausted quotas. Verify no unauthorized metadata in inventories, logs or
  notifications. Test old clients and a mixed fleet before switching writers.

Design references include [Matrix federation transactions](https://spec.matrix.org/latest/server-server-api/#transactions)
for retry identity, [XMPP delivery receipts](https://xmpp.org/extensions/xep-0184.html)
for recipient evidence, [RFC 8693](https://www.rfc-editor.org/rfc/rfc8693.html#section-1.1)
for the distinction between delegation and impersonation, and
[RFC 9171](https://www.rfc-editor.org/rfc/rfc9171.html#section-4.4.2) for
lifetime across relays. These comparisons introduce no protocol dependency.

## Proposed contact and presence parity

This is a design for [interchangeable access nodes](../roadmap.md#interchangeable-phone-access-nodes).
The [current phone replica](../network/post-office-federation.md#phone-directory-replicas)
belongs to one installation. Its encryption key lives in that installation.
The [foreground availability pilot](../network/post-office-federation.md#authorized-foreground-availability)
supports reciprocal phone interests on Worker and native hosts. Desktop
introductions still use the bridge. A working mailbox cannot establish
directory coverage.

After enrollment and initial replication, two authorized phones must be able
to see one another through a common public office with every desktop and LAN
bridge stopped. A phone on the Contacts tab must both appear online and see
eligible peers without selecting a chat. Apply the same contract through an
authorized desktop gateway, a LAN office and either public host. Convergence
requires a common route or authorized forwarding. An isolated office cannot
report a change it has never received.

Negotiate contact replication, presence publication and presence subscriptions
separately on authenticated connections. Prefer a healthy eligible route for
each operation. A chat pinned to another office keeps its original outbox.
For older nodes continue the current scoped operations. Retain the previous
verified view while capabilities are absent. A portable initial snapshot
requires fresh authorization and portable identity proofs. A phone-local
backup or a desktop response signed for a single challenge cannot establish
that authority for another installation.

### Durable account contacts

1. Keep enrollment, device withdrawal and grant changes under the existing
   [account authority](../decisions.md#one-phone-enrollment-across-same-account-desktops).
   Issue separate, versioned rights to read the account's contacts, write
   selected fields, publish availability and subscribe to permitted peers.
   An existing mail grant alone confers none of the new rights. Keep the
   account signing key off the phone. A phone signs its own changes under
   an account-issued delegation. Never accept those changes as ordinary
   account-signed documents.
2. Key a row by owner account and contact account. Keep certified device
   identities, verified public profile revisions and private nicknames
   separate. Reuse the existing account preference and removal owners on
   desktop. Respect the selected sync categories and
   [device-local visibility rules](../features/privacy-controls.md#network-privacy-and-contact-lists).
   Discovery, a missing row, local hiding and a new message have distinct
   effects. Never upload a filtered screen as a replacement contact list.
3. Bootstrap with an authorized snapshot and per-writer checkpoints. Bind
   each subsequent change to the account, grant generation, writer device,
   monotonic sequence, affected field and observed predecessor. Seal it
   for authorized devices using the existing endpoint primitives. Offices
   retain opaque pages and independent delivery cursors. Deduplicate by
   signed change identity across routes. A server cursor or phone clock
   cannot order changes from different writers. Apply unrelated fields
   independently. Preserve conflicting offline nickname edits for explicit
   resolution with the same deterministic presentation on every device.
   A stale edit cannot undo a removal. Keep deletion evidence across
   compaction and follow the existing rules for reopening a conversation.
4. Commit the local edit and its pending publication together. Distinguish
   local save, office custody and application by another device. Pull
   missing ranges on reconnect or a coalesced change hint. Verify a complete
   replacement before switching the local snapshot and checkpoint together.
   A stale office catches up from a verified device or authorized replica.
   A gap beyond retained history requires a new verified snapshot. Fetch
   only changed visible avatars by digest. A failed avatar fetch keeps the
   previous verified picture.
5. Recheck the current grant before every commit or disclosure. Stop a
   withdrawn writer, reject late work from its retired generation and
   exclude it from future encrypted updates. Require current authority
   before accepting new work after a grant gap. Revocation cannot erase
   previously disclosed data from an unreachable device.

### Directional nickname journals

A desktop issues two directional permissions per pair of enrolled phones
only when Contacts sync is enabled and the phone requests office support.
Each binds the account, both device and exchange keys, both grant revisions,
a dedicated slot and expiry (12–24 hours). Refresh requires a verified
desktop response for the current challenge. Old hosts need no migration.
The office checks both grants at access and retains only sealed data under
the existing 64-row directory quota. A revoked device cannot use a live
permission on a host that has received the revocation. A disconnected host
cannot observe a policy change until it reconnects or the permission expires.

The [contact-notes adapter](../../pwa/src/contact-notes.ts) uses one private
encrypted local record per enrollment for pending edits and verified writer
checkpoints. Each directional journal holds at most 64 changed contacts and
55,000 cleartext bytes before sealing. Reject overflow without acknowledging
an offline edit. Use a monotonic author revision and observed predecessors
instead of comparing clocks across devices. On directory refresh, use at
most two concurrent requests and apply to existing verified contacts only.
Keep conflicting alternatives for explicit selection. Return to the desktop
through its existing conditional save. No background timer or new mailbox
receipt is involved. A sibling journal cannot introduce a new contact,
change a delivery key or replace an authoritative roster. Portable roster
bootstrap and desktop publication through a standalone office remain separate.

### Expiring presence across accounts

Use the existing foreground connection owner for two independent operations.
For [public directory participation](../network/post-office-federation.md#authorized-foreground-availability),
the certified device signs its own rotating interests. The publishing
authority is either the reciprocal participant or a current public
announcement from the approved federation. LAN and public offices both
originate and merge [public announcements](../network/post-office-federation.md#public-discovery-through-a-lan-office).
The inventory connection authenticates federation between the two hosts.
Viewers need no mailbox bridge on the other side. Private projections retain
their original grant and expiry requirements.

- **Publish once per device and selected route.** An eligible desktop or
  unlocked foreground PWA publishes one signed availability lease, independent
  of the open conversation. Bind the proof to the certified device, audience,
  grant generation, session, sequence and original expiry. Reuse the 15-second
  validity limit and the existing non-overlapping renewal cadence. On hide,
  lock or retirement stop renewal and attempt withdrawal when possible.
  A suspended phone can miss the last send. Expiry must suffice.
- **Subscribe by authorized interest.** The subject authorizes the audience
  under its visibility policy. Exchange short-lived, audience-bound opaque
  references through verified introductions or authorized account sync.
  A local address-book entry alone cannot authorize tracking. Batch the
  selected chat, visible rows and nearby rows first. Update the interest
  set on scrolling or contact changes. Issue a bounded initial response,
  then coalesce changes and renewed proofs before expiry. Use a subscription
  generation and sequence to detect gaps. Rebuild live state after a gap,
  using bounded HTTPS reads when WSS is unavailable. Never replay expired
  observations from durable history.

The Worker dispatches mail to an account Durable Object. Add an internal
presence operation owned by the publishing account. The viewer's authorized
session forwards only scoped subscription requests to that owner. Check the
audience at the publisher before returning minimal proofs. Give the native
host the same boundary. Neither host exposes arbitrary account lookup or
reads another account's mailbox. Treat timing, fan-out and repeated
subscriptions as observable metadata. Omit private names, contact lists
and LAN addresses from presence and diagnostics. After [Worker hibernation](https://developers.cloudflare.com/durable-objects/best-practices/websockets/)
or native restart, reauthorize and rebuild missing subscriptions. A surviving
socket alone cannot renew a lease.

For different sites, forward the original proof only over approved paths
within its audience. Suppress repeats by issuer, device, session and sequence.
Never extend expiry on forwarding. Keep observations per device and source.
One valid device makes the account online. Expiring one source cannot hide
another device. Apply the shared [presentation windows](../network-design-reference.md#person-presence-contract)
from the original observation. A missing route or withheld coverage leaves
status unknown. Show offline only after adequate authorized coverage and
expiry. An explicit withdrawal takes precedence over presentation tolerance.
Presence never changes a pinned recipient, delivery status or read cursor.

### Implementation and acceptance order

1. **Protect the local view.** Exercise [phone refresh](../../pwa/src/app.ts)
   under timeout, 5xx, invalid proof, permission denial and revocation.
   Keep the last locally authorized rows on transient failure. Reject an
   invalid replacement. Quarantine a denied route and enforce actual account
   withdrawal immediately. Never use a fallback to widen permissions.
2. **Prove independent presence.** Put proof and admission rules in
   `mesh-talk-protocol` with WASM bindings. Exercise Desktop and PWA publishers
   independently against each host. Stop the bridge before either phone
   starts. Use phones A1 and A2 on account A and B1 on account B. With
   no chat open, B1 must still see A when A1 locks and A2 stays active.
   Then lock A2. Check expiry, invisible mode, withdrawal and host restart.
3. **Prove contact sync.** Edit B's private nickname on A1. A2 must see
   the change and B1 must never receive it. Test concurrent edits, verified
   avatar changes and removals with a second authorized device. Interrupt a
   page and reconnect through a stale office. Verify matching rows after
   restart, unchanged drafts and no reappearance of deleted contacts.
4. **Prove route independence.** Repeat with only the desktop, only a LAN
   office, only a public office, two connected offices and a partition.
   Run the same assertions against the Worker and native public office.
   Verify real iPhone foreground, lock, resume and Wi-Fi to cellular handoff.
   Keep transport details in connection settings.

Proposed starting limits for the pilot are 64 interests per page, two pages
in flight and one coalesced pending refresh per session. Bound bytes as well
as rows. Overflow invalidates the affected subscription for bounded repair.
Use the existing [event and deadline owners](event-driven-design.md#register-relay-work-with-its-owner).
Measure 10, 64 and 2,048 contacts at fixed visible count. Require zero
per-contact timers, zero directory scans on an unchanged heartbeat and zero
renewals after suspension. Record first status latency, renewal bytes,
publisher fan-out, per-account Worker requests, reconnect cost and return to
idle. A constant publisher request count does not bound server fan-out.

Design precedents include [encrypted linked-device state](https://engineering.fb.com/2021/07/14/security/whatsapp-multi-device/),
[versioned roster repair](https://www.rfc-editor.org/rfc/rfc6121.html#section-2.6)
and [selective presence distribution](https://spec.matrix.org/latest/server-server-api/#presence).
Keep Mesh Talk's authorization, disclosure and expiry contracts.

## TypeScript, WASM and device continuity

See [mobile architecture decisions](../requirements/mobile-architecture-decisions.md)
for the full WASM node and DataChannel trade-offs.

Use strict TypeScript for browser I/O, WebAuthn, WebRTC, IndexedDB and
lifecycle, with shared WASM bindings for portable decisions. Hash emitted
assets for the offline shell. Batch WASM calls and measure initial download,
cold initialization and memory on fresh installs. Verify offline reload
and repair using data written by the current build. IndexedDB owns the
installation identity and ratchet checkpoints. Concurrent first launches
must reuse the winning device record. Persist only wrapped X25519 private
keys and restore them as non-extractable runtime keys. Reject unreadable
records without replacing the identity or advancing a session.

Foreground WSS carries live work. A suspended PWA relies on explicitly enabled
[Web Push](https://webkit.org/blog/13878/web-push-for-web-apps-on-ios-and-ipados/)
and reconciles on return. Keep subscriptions per device and chosen provider,
protect endpoints and VAPID keys, coalesce duplicate jobs and revoke stale
subscriptions. Send minimal opaque activity hints. A push never proves delivery.
Both hosts retire subscriptions on HTTP 404 or 410 and finish an alert on
2xx. Other outcomes allow four retries after 5, 10, 20 and 40 seconds.
A test notification has the same budget. Each host commits a result only
for the pending revision that initiated the send.

Keep four independent decisions for iPhone and iPad.

- Local unlock protects existing records on one installation. Keep the PRF gate
  separate from notification management and handle unsupported authenticators.
- A [WebAuthn](https://www.w3.org/TR/webauthn/) assertion proves possession
  for a stable PWA origin and RP ID. Verify user presence and verification,
  challenge freshness, origin and account binding. Store credential IDs,
  public keys, policy and revocation state at approved offices. Face ID stays
  local. A [synced passkey](https://support.apple.com/en-us/109016) may be
  available on another Apple device.
- Each new installation creates fresh device keys. Keep existing device
  approval authoritative until an independently reviewed, opt-in encrypted
  recovery design supports enrollment without another online device. No
  office holds the plaintext account secret. Test lost credentials, revocation,
  replay and unavailable providers.
- Historical decryption requires authorized sync or separately protected backup.
  Signing in alone cannot reconstruct chat history. Never clone a live ratchet
  or grant remote desktop access from a passkey assertion.

### Building and testing the browser

The site builder compiles the [browser entries](../../pwa/src/) and
[service worker](../../pwa/worker/sw.ts) as separate strict TypeScript projects.
Keep asset integrity and repair checks for the current shell. The Web Crypto
signing key stays with the browser. Rust bindings receive the verification and
request inputs. The shell includes event signing helpers and the WASM
adapter. The conformance fixture serves the independent JavaScript verifier
only to the test page. Use the current-build conformance fixtures to check valid and
invalid envelopes, one-time proofs, custody, and offline repair.

Pages and development publishing require the current Rust binding. The site
builder copies modules from `packages/web-protocol` into the PWA scope and
hashes their installed bytes. Reserve `site/pwa` for static assets. From a
source checkout, install the locked tools with
`npm run setup:wasm --prefix packages/web-protocol` and generate the binding
with `npm run build:wasm --prefix packages/web-protocol`.
For browser conformance, run `node tools/help/build-site.mjs --out tmp/wasm-site`
followed by `node scripts/validation/pwa-wasm.mjs tmp/wasm-site`. The browser
enrollment scenario uses this same PWA build. The current Worker
bundle is built with
`npm run build --prefix services/public-post-office` and exercised with
`PWA_TEST_OFFICE_BUNDLE=1 npm test --prefix services/public-post-office`.
For the source custody suite, run `npm run build:protocol --prefix services/public-post-office`
before `npm test --prefix services/public-post-office`. Both runs use the
shared Rust binding.
For the virtual authenticator and cross-host restore cases, set
`PWA_TEST_SITE` to the absolute current site output directory,
`MESH_TALK_NODE` to the current native binary, and enable
`PWA_TEST_AUTHENTICATOR=1 PWA_TEST_NATIVE_SNAPSHOT=1` on the bundle test.
The mobile fixture defaults to the repository's `tmp/site` if no site is set.
Packing thresholds and installed-device resource checks still apply.

## Implementation checkpoints

| Stage | Deliverable | Acceptance |
| --- | --- | --- |
| 0–1 | Shared protocol and dependency boundaries | Check browser and office bundles and exercise current peers. |
| 2 | Strict TypeScript and the client WASM binding | Verify current wire vectors, a fresh installation, offline reload, repair and package budget. |
| 3 | Shared office decisions | Run the same current authorization, deduplication, quota, restart and failure cases on native and Worker hosts. |
| 4 | Authenticated duplex WSS | Exercise bidirectional operations, rejected proofs, lost replies, slow readers, reconnection and shutdown. Exercise HTTPS with the socket unavailable. |
| 5 | Native public profile and Worker adapter | Provision each current host from empty storage. Verify account isolation, expiry, durable custody and restart using the common release contract. |
| 6 | Embedded outbound connector and live routes | Exercise two isolated LANs, public transit, direct bypass, TURN-only, blocked TURN, partition and revoked peers. |
| 7 | Push, passkeys and device recovery | Test fresh installations on iPhone and iPad, independent devices, revocation, lost credentials and operation without an online desktop. |
| 8 | Remove superseded prototype paths | Remove unused protocol handlers, build switches and forwarding entry points as the target paths pass. Confirm current release artifacts and support documentation. |

### Public custody boundaries

The native LAN and public profiles and the Worker use one signed page read.
The shared Rust page budget caps the reply at eight envelopes and 64 KiB of
wire bytes. The PWA checks the full page budget before processing any
item. Advance from the last successfully committed item. The page's
`more` field reports additional available mail and grants no cursor progress.

Public custody is account-scoped. Verify that an unrelated account cannot
read the same mailbox or consume its quota. A successful deposit returns a
signed receipt after commit. An over-budget deposit returns no receipt.
Repeating an admitted event returns the original receipt until it expires.
After authorization, both hosts use the shared Rust receipt check before
counting retained mail. At the exact expiry time, even a row awaiting cleanup
requires fresh admission and a new cursor. A live replay keeps its original
deadline and schedules no new alert. The PWA and native outbound connector
check expiry after verifying the signed receipt, before advancing delivery state.
The PWA reuses the same lifetime decision for saved receipts when listing
pending work, submitting a retry and rendering custody. A live receipt
suppresses ordinary retries. Expiry makes the original row eligible again
under its existing route and retry policy. It does not establish delivery.
The current schema keeps the cursor high water after expiry and restart.

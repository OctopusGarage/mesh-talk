# Shared client and post-office architecture

This is the migration plan for [the roadmap](roadmap.md#shared-clients-and-post-offices).
It describes a target. For running installations use the [network baseline](network-topologies.md),
[office guide](post-office-federation.md) and [remote control requirements](remote-control-requirements.md).
Revisit the order and crate boundaries when measurements or compatibility tests
change the tradeoffs. Record decisions in the [decision log](decisions.md).
Keep this plan focused on open work and link completed behavior to its owner.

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

Desktop and native offices share the Rust node in mesh-talk-core. Its
mesh-talk-node binary supports both site and VPS deployments. The JS Worker
and Node server share office-core.mjs. The two families overlap on signed
mailbox custody. The JS service lacks native live call signaling and TURN
issuance. The standalone watch CLI owns account bridging. A single-mailbox watch
can reuse its public connection for signed reads and deposits. Dynamic
inventory can query the control mailbox over WSS and reconcile signed
revocations. Its per-mailbox transfers still use HTTPS. Older offices
support hints and HTTPS reconciliation.
The v1 public wake socket carries hints only. The
[duplex browser path](post-office-federation.md#foreground-phone-notifications)
covers signed mailbox reads and deposits on native offices, Worker and Node. Retain the LAN fallback,
legacy HTTPS and native federation while introducing new peers.

The first extraction moves envelope checks, wire helpers, endpoint mailbox
operations, HTTPS errors and signed office requests into
[web-protocol](../packages/web-protocol/). The service imports only the parts
it uses. Browser listeners and UI remain in the PWA. The site build projects
the modules under the existing PWA scope before hashing the offline shell.
This is a migration seam for the existing JS bytes. Do not grow a second
implementation of new protocol policy here.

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
per mailbox cursor when replacing the CLI. Give stale completions no authority
after a session, account, permission or writer generation changes. The
existing bridge host now accepts a stop signal and joins its active work
before returning. Transfer the cursor only after that stop completes. Apply
the same handoff contract when embedding the bridge in the native runtime.

## Deployment choices

The primary self-hosted target is a Rust binary or OCI image on NAS, Linux,
Alibaba Cloud ECS or another VPS. Keep platform-specific installation and
service management in [release tooling](post-office-release.md). Ship the same
protocol conformance suite for every host. A self-host must operate without
Cloudflare credentials or a vendor control plane.

For [Workers Rust](https://developers.cloudflare.com/workers/languages/rust/),
prototype the portable office subset with Durable Objects for serialized
state and [hibernatable sockets](https://developers.cloudflare.com/durable-objects/best-practices/websockets/).
Reconstruct authorized sessions on wake and recheck revocation. Measure object
size, hot accounts, invocation cost and idle behavior. Consider
[Containers](https://developers.cloudflare.com/containers/) for the native
image only after validating persistence, exposed protocols, startup and
long-lived connections. Keep Node and Worker deployment paths available
until the replacement imports existing grants, keys, receipts and cursors
and survives a rollback. Never mount two writers on the same database.

## Realtime connections

Proposed v2 endpoints and frame names are provisional. Negotiate a distinct
WSS subprotocol alongside receive-only v1. Never send duplex frames to v1.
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
   available for catch-up, large transfers and older peers.
5. Drop expired signaling. Never replay control input or queue visits as mail.
   Give revocation and stop traffic priority. Bound frame bytes, outstanding
   requests, queued bytes, subscriptions, retries and concurrent peers before
   enabling a route. Disconnect slow consumers with a resumable error.
6. Close superseded sessions and cancel timers on revocation or shutdown.
   Use jittered backoff and an explicit idle budget. Reuse the
   [scheduling owner](scheduled-work.md) and [relay event owner](event-driven-design.md).
   Measure cold start, quiescent memory, wakeups, peak queues, reconnect storms
   and return to idle against [performance requirements](performance-requirements.md).

For a path A → LAN E → public P → LAN F → B, require scoped reverse reachability,
authenticated destination registration, loop detection, a finite hop budget
and an end-to-end deadline. Test stale leases and loss in each direction.
The current one-adjacent-office live route does not cover this topology.
Favor verified direct routes where appropriate. Rank allowed alternatives
per operation using health, network cost and recent success. Preserve private
LAN restrictions. Keep actual WebRTC ICE selection independent of signaling.
STUN discovers mappings and TURN relays encrypted media when necessary.
Use coturn or a compatible provider with short-lived credentials. WSS does
not carry desktop video by default. Host consent remains authoritative.

## TypeScript, WASM and device continuity

Introduce strict TypeScript incrementally, with a separate build target that
still publishes the existing install URL and service worker scope. Preserve
manifest ID, database names, record versions, recovery page and offline cache
integrity. Keep framework changes independent. Compare the old browser binding
in commit 26d7c68a5 before reusing code. Start with envelope verification and
fixed byte vectors. Batch calls across WASM and measure initial download,
cold initialization and memory before moving more cryptography or ratchets.
Keep browser I/O, WebAuthn, WebRTC, IndexedDB and lifecycle in TypeScript.
Verify a failed upgrade can reopen prior records without re-pairing.

Foreground WSS carries live work. A suspended PWA relies on explicitly enabled
[Web Push](https://webkit.org/blog/13878/web-push-for-web-apps-on-ios-and-ipados/)
and reconciles on return. Keep subscriptions per device and chosen provider,
protect endpoints and VAPID keys, coalesce duplicate jobs and revoke stale
subscriptions. Send minimal opaque activity hints. A push never proves delivery.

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
  replay, unavailable providers and migration between offices.
- Historical decryption requires authorized sync or separately protected backup.
  Signing in alone cannot reconstruct chat history. Never clone a live ratchet
  or grant remote desktop access from a passkey assertion.

### Building the browser pilot

The site builder compiles the [browser entries](../pwa/src/) and the
[service worker](../pwa/worker/sw.ts) under separate strict TypeScript
projects. The worker has WebWorker globals only. The typed entries cover startup, installation, camera, QR decoding,
repair, the offline worker, device keys, enrollment, LAN certificate setup,
connection status, route choice, mailbox listeners, mobile alerts, the
double ratchet, signed direct messages, receipts, paired-device commands,
contact verification, directory synchronization, foreground presence leases,
offline updates, local app lock and chat interactions.
The native interoperability fixture loads the same TypeScript sources in Node.
The site compiler rewrites relative TypeScript imports to installed JS URLs.
Keep their installed URLs and the v4 device store layout stable.
Hash the emitted bytes before substituting the revision and shell manifest.
Keep the repair page and its script outside the cache so they can recover
a corrupted install. Use Node 22+ with the locked tools/help dependencies.
Keep classic entry points free of module imports.
The [application entry](../pwa/src/app.ts) composes the typed modules.
The generated module still loads at `./app.js`. The browser and office
continue to consume the same JavaScript protocol adapters byte for byte.
Only the TypeScript sources own application behavior. Keep the compatibility
re-exports separate from the generated site.
[Message storage](../pwa/src/message-storage.ts) owns encrypted records,
draft revision checks and standalone preference writes. The [typed outbox](../pwa/src/outbox.ts) retains
the single IndexedDB commit for queued ciphertext and ratchet advancement.
Declarations next to the typed consumers expose
only the JS operations they use. Remove each temporary declaration as its
implementation moves. New typed scripts must have unique flat output names.
Build the site into `tmp/site` before running
`PWA_TEST_AUTHENTICATOR=1 npm test --prefix services/public-post-office`.
The virtual authenticator checks local lock rotation and the separate
office passkey registration and assertion flows.

The optional verifier exports the application protocol crate as a cdylib.
It checks the envelope shape, hash and signature and verifies device certificates
with the same account implementation as the native HTTP office. A certificate
alone grants no access. The host still enforces the account allowlist, device
revocations, mailbox grants and proof of possession.
Request signatures and receipts use the same v1 field order across the
native HTTP adapter and the optional browser WASM build. The optional
Node and Worker verifier uses Rust to reconstruct each request. The shared
JavaScript implementation signs office receipts on both hosts and provides
the default client and office fallback at build time. The browser signing
key remains in Web Crypto. The bindings take only the public signing inputs.
Include the exact action, nonce and payload, including the page prefix.
Use decimal cursor and expiry values without a trailing newline.
The host still consumes each challenge once.
Install the wasm32-unknown-unknown target for the compiler running Cargo and
the wasm-bindgen CLI matching Cargo.lock. With the frontend Playwright Chromium installation and
locked office dependencies installed, run from the repository root. Set
`CARGO` and `WASM_BINDGEN` to explicit executable paths if needed.

```sh
npm run build:wasm --prefix packages/web-protocol
node tools/help/build-site.mjs --pwa-wasm --out tmp/wasm-site
node scripts/validation/pwa-wasm.mjs tmp/wasm-site
PWA_TEST_OFFICE_WASM=1 npm test --prefix services/public-post-office
MESH_TALK_OFFICE_VERIFIER=wasm npm run build --prefix services/public-post-office
PWA_TEST_OFFICE_WASM=bundle npm test --prefix services/public-post-office
cargo build --locked -p mesh-talk-core --features fast-test-kdf --bin mesh-talk-node
PWA_TEST_CLIENT_WASM=1 PWA_TEST_OFFICE_WASM=bundle PWA_TEST_OFFICE=1 PWA_TEST_NATIVE_OFFICE=1 MESH_TALK_NODE="$PWD/target/debug/mesh-talk-node" node scripts/e2e-pwa-enrollment.mjs
```

The [local Worker comparison](../scripts/validation/pwa-office-wasm.mjs)
loads the same generated binding as a precompiled Miniflare module. It runs
both certificate checks during device admission, compares request signing
inputs before verification and runs both outer-envelope
checks after the request signature check, before any custody transaction.
The fixture also compares the pure Rust and JavaScript quota decision using
the same retained count, retained ciphertext bytes and proposed ciphertext
bytes. The host checks duplicates and performs admission and the write in
the same transaction. A disagreement fails the request before the write
or any notification is scheduled.

The bundle test loads the actual Worker output, compares its hashed WASM
asset byte for byte with the release binding and runs the custody suite.
It also starts successive Node processes against one disposable SQLite
directory with JS, WASM and then JS. Require identical signed receipts,
one stored copy per event, a new Rust-verified deposit readable after rollback
and rejection of invalid signatures across the switch.
Then move the stopped store to a new directory, rotate admin credentials,
compare every page field and the original receipt, reject consumed and
pre-upgrade unscoped challenges, and verify that revocation survives program
rollback. See the [stopped-host procedure](post-office-federation.md#move-a-stopped-self-hosted-office).
The [Node and Worker handoff](post-office-federation.md#move-a-public-account-between-node-and-a-worker)
has its own round-trip fixture. The Worker WASM module adds approximately
57 kB gzip before glue. Measure real request cost
and hot account memory before changing the default.
See [host selection](post-office-federation.md#office-envelope-verifier).

The [browser comparison](../scripts/validation/pwa-wasm.mjs) loads only files
covered by the generated shell hashes. It checks valid and mismatched device
certificates, fixed key lengths, all six padding sizes, wrong
destinations, truncation, trailing bytes and modified headers or signatures.
The pilot adds about 135 kB of WASM (56 kB gzip) and 11 kB of glue before
compression on a release build. Installation caches these assets. Initialization
waits for the first verification or request signing input. Measure cold start,
memory, recovery and real installed upgrades on mobile before enabling it by
default. Rebuild into a clean directory without the flag to use JavaScript.

## Migration checkpoints

Each row is independently releasable only after its evidence holds. Keep old
readers and a reversible switch until the next stage passes. Reorder work
when the dependencies allow it. Record changed invariants with the
[implementation owner](module-boundaries.md) and its validation selectors.

| Stage | Deliverable | Exit evidence and fallback |
| --- | --- | --- |
| 0–1 | Inventory shared bytes and remove production office imports of PWA source | Bundle graph test, custody and bridge tests, shell digest and independent peer fixtures. Preserve old browser module URLs. |
| 2 | Strict TypeScript entry and portable client WASM pilot | Native and browser golden vectors, prior install upgrade, offline reload and package budget. Retain the previous shell. |
| 3 | Extract office rules one transaction at a time | Differential tests on native, Node and Worker for invalid grants, duplicates, restart and quota. Shadow pure decisions only. |
| 4 | Negotiate duplex WSS | Mixed v1/v2, rejected authentication, lost reply, slow reader, reconnect and stopped sessions. Fall back only to an authorized route. |
| 5 | Native public profile and Worker adapter with common release artifacts | Restore a snapshot on a disposable host, rotate credentials, compare counts and receipts, switch one writer and rehearse rollback. |
| 6 | Embedded outbound bridge and live routes | Two isolated LANs, public transit, direct bypass, TURN-only, blocked TURN, partition and revoked peer. Retire the watcher only after cursor handoff. |
| 7 | Push, passkey and optional recovery parity | Installed iPhone and iPad, two independent devices, revoked key, lost phone, changed provider and no online desktop. Keep paired enrollment available. |
| 8 | Remove superseded implementations | Confirm oldest supported peer, migration window, deployment rollback, resource limits and support documentation before deleting paths. |

### Custody and migration boundaries

Node and Worker use per-account limits of 256 retained envelopes and 4 MiB of
ciphertext, with a seven-day expiry per envelope. The indexed native relay
charges retained events and estimated storage across its repository. Its
ordinary relay defaults are 100,000 events, 512 MiB and a 30-day mailbox
lifetime. Keep these deployment policies explicit when comparing admission.
Run the same contract cases at each host's boundary: reject an over-budget new
deposit without issuing a receipt, retry retained custody using the original
event ID, and verify authorized reads before and after expiry. Include an
unrelated account so the native public profile can prove account isolation
before accepting public traffic.

The [public custody suite](../services/public-post-office/custody.test.mjs)
fills the Node and Worker limits with signed deposits. It checks exact
duplicate receipts, rejected growth and separate account budgets on both
hosts. On Node it reopens the stopped store with one envelope past expiry
and checks that an authorized read skips it before a formerly rejected
deposit can claim the released capacity. Native capacity semantics are
checked in the [indexed policy tests](../crates/mesh-talk-core/src/postoffice/storage/role_tests/policy_tests.rs)
and the [office adapter tests](../crates/mesh-talk-core/src/bin/mesh-talk-node/office_http.rs).

The [public account migration procedure](post-office-federation.md#move-a-public-account-between-node-and-a-worker)
preserves active grants, revocations, retained envelope IDs, cursor high water,
original expiry and the pinned office identity. The public custody suite
rehearses Node → Worker → Node on disposable storage with exact receipt checks,
admin rotation, atomic import failure and rollback from the latest writer.
The native indexed store and a live cross-provider cutover remain separate
stage 5 acceptance evidence.

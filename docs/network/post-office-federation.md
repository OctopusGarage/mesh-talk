# Equal post-office federation

A federation connects equal post offices over reachable LAN or Tailscale paths.
Managed post offices all use UDP 47478 for their dedicated discovery endpoint,
plus UDP 47474 for shared LAN discovery and TCP 47479 for encrypted data.
Keep federation seeds aligned with the service listener. Preserve device
fingerprints, credentials and custody when changing the listener.
Each relay keeps its own private identity and encrypted storage. All relays may
use the same **public trust manifest**; there is no primary hub. Discovery finds
candidates; explicit identity pins or operator-approved network memberships authorize
federation data exchange.
Clients select a directly reachable relay and opt into bridge discovery separately.

## Responsibilities and boundaries

| Component      | Responsibility                                                                                                               |
| -------------- | ---------------------------------------------------------------------------------------------------------------------------- |
| Client         | Encrypt/decrypt content, authorize peers and group membership, order directly reachable relays, validate recipient receipts. |
| Post office    | Temporarily retain opaque mailbox events and exchange copies and eligible signed presence with trusted relays.               |
| Trust manifest | Name approved relay identities and discovery endpoints; it contains no passwords or private keys.                            |
| LAN/Tailscale  | Supply actual permitted IP routes. Federation does not create a route that the network cannot carry.                         |

Message bodies, file consent, and completion controls remain encrypted for their
recipients. Relays can observe transport and mailbox metadata. Retention is at
most 30 days and may be shorter under storage limits. Custody is not delivery.

## Automatic membership in an approved network

Network mode removes pairwise federation configuration. An operator approves one
network authority; each relay holds its own expiring, nondelegating membership.
LAN discovery automatically finds relay candidates. Both sides verify membership
against their locally approved policy and authenticated Noise device identity
before sending mailbox inventories or opted-in presence. Discovery, co-location,
VPN access and a reported client version never grant membership.

Create the network on an enrollment workstation, keeping the private authority
key off every relay:

```bash
mesh-talk-node network init --authority-key authority.key --policy network.policy
```

Obtain each relay's full device fingerprint from its existing startup output and
verify it through a trusted channel. A newly deployed relay can first run without
network mode to establish its persistent identity. Issue its public approval:

```bash
mesh-talk-node network enroll --authority-key authority.key --policy network.policy \
  --device aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa --membership alice-relay.membership --valid-days 30
mesh-talk-node network inspect --policy network.policy --membership alice-relay.membership
```

Distribute the same public `network.policy` and the corresponding device's
membership file to each relay. Never copy an identity keystore between relays.
Start with its existing identity, password and listener arguments plus:

```bash
mesh-talk-node --post-office --name relay --keystore /data/identity.keystore \
  --password-file /data/password --relay-network /data/network.policy \
  --relay-membership /data/relay.membership
```

Network mode enables the relay directory automatically; clients must still opt
into directory discovery themselves. No client federation configuration is
required. Settings show relay availability, which is neither proof of a live
connection nor a software-integrity verdict.

For another reachable site, optionally repeat `--relay-seed
<full-fingerprint>@<ip>:<discovery-udp-port>`. Seeds use the existing signed,
nonce-bound discovery probe; they locate a route and do not replace membership.
Network mode cannot be combined with `--federation-config` or `--federation-peer`.
A membership failure closes the exchange without retrying legacy federation.
Normal mailbox clients continue to use the same opaque-only relay protocol and
need no relay membership certificate.

Memberships last 1–90 days (30 by default). Relays check validity on each new
membership exchange; keep clocks synchronized. To renew, issue a certificate to
a new file, deploy it as the relay's membership file, and restart. `init` and
`enroll` never overwrite existing files. Public policy and membership use bounded
versioned binary encoding: manage them with the CLI rather than a text editor.
Policies are at most 64 KiB with 1,024 revoked fingerprints; memberships are at
most 4 KiB. The mutual membership exchange has a 10-second timeout per endpoint
and reuses existing bounded discovery, connection and reconciliation budgets.

Revoke a whole device without the offline authority key:

```bash
mesh-talk-node network revoke --policy network.policy --device aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa
```

Distribute the updated public policy and restart **every** affected relay.
Running processes retain their startup policy; editing a file does not terminate
an active session. A revoked fingerprint cannot be renewed under that policy;
replace a compromised device identity and approve its replacement instead.
Revocation cannot erase ciphertext or metadata already copied by an operator.
Policy deployment is a privileged local administrative operation, not an
untrusted peer update. Protect it against replacement and rollback. CLI mutations
use the same persistent companion-file locking and atomic publication as legacy
trust manifests. Authority keys are private regular files (0600 or stricter on
Unix); protect their parent directory and workstation, and apply private ACLs on
Windows. Authority compromise requires a new network authority, replacement
memberships and policy deployment to all participants.

Membership establishes operator approval of an identity. It does **not** establish
an official running binary, malware-free host or trustworthy operator behavior.
Release signatures verify downloaded artifacts; self-reported versions/hashes
can be copied by modified clients. Hardware-backed remote software attestation
is not implemented. See [security boundaries](../../SECURITY.md#relay-membership-and-software-integrity).

Focused evidence: `cargo test -p mesh-talk-core --test relay_network --test
relay_network_cli --test federation_config_cli`, the `postoffice::network::` and
`postbox::` library selectors, and `federation_runtime::` binary tests cover
certificate rejection, mutual admission, automatic LAN candidate selection,
legacy compatibility and opaque mailbox transfer on loopback. Installer fixtures
cover public-file persistence without the enrollment key. These are not evidence
of a real service restart or cross-site physical discovery on Windows/macOS.

## One shared public configuration

Building this CLI requires Rust 1.89 or newer, including standard-library file
locking support for concurrent manifest updates.

Create a manifest using the current `mesh-talk-node` binary, without opening a
keystore or providing a password:

```bash
mesh-talk-node federation --file relays.conf init
mesh-talk-node federation --file relays.conf enroll d2c86ed557d201fa877f0ef72dc00a67@192.168.3.16:47478
mesh-talk-node federation --file relays.conf enroll edbbf0daac94d930e687ba86c20d3f06@192.168.3.72:47478
mesh-talk-node federation --file relays.conf enroll edbbf0daac94d930e687ba86c20d3f06@100.82.240.19:47478
mesh-talk-node federation --file relays.conf enroll e2bc2167aab97af10cb893de4ae2fb0c@100.109.255.49:47478
mesh-talk-node federation --file relays.conf list
```

These addresses describe the repository's example deployment; use the verified
identities and reachable endpoints of your own machines. Confirm fingerprints
through a trusted channel before enrollment. Multiple endpoints may name the
same relay, so each site can use a reachable LAN or Tailscale route.

The format is UTF-8, bounded to 64 KiB and 256 entries before deduplication:

```text
mesh-talk-federation-v1
# Full device fingerprint followed by numeric IP and discovery UDP port.
edbbf0daac94d930e687ba86c20d3f06@192.168.3.72:47478
edbbf0daac94d930e687ba86c20d3f06@100.82.240.19:47478
```

Deploy the same public file to every participating relay. Each ignores its own
identity when probing. Keep private keystores, passwords, names and listener
ports local to each host. File configuration is authoritative: it cannot be
combined with `--federation-peer` flags. Existing repeated flags remain supported
when no manifest is supplied.

For a manually started relay, add `--post-office --bridge --federation-config
/absolute/path/relays.conf` to its existing identity/listener arguments. The
manifest is validated before password loading or network startup. A header-only
manifest means **no trusted federation peers**.

## Boot services

The [macOS installer](../operations/post-office-macos-service.md) accepts
`--federation-config PATH`; the [Windows installer](../operations/post-office-windows-service.md)
accepts `-FederationConfig PATH`. Both validate the file with the supplied current
binary before installation changes, copy it into persistent service data as
`federation.conf`, and pass its absolute path to the boot service. This permits
removing the original staging directory after installation.

- macOS installed manifest: `~/.local/share/mesh-talk-post-office/federation.conf`.
- Windows installed manifest: `D:\ProgramData\MeshTalk\PostOffice\data\federation.conf`.

Continue using the installers' existing activation/restart process. Installing a
public trust file does not replace the service's private identity or password.
Legacy gateway arguments can coexist during migration; they are not required
for an equal federation with reachable relay paths.

## Enrollment, revocation and rotation

`enroll` adds an explicitly approved identity/endpoint. `revoke` removes **every
endpoint** for that identity:

```bash
mesh-talk-node federation --file /absolute/path/federation.conf revoke edbbf0daac94d930e687ba86c20d3f06
```

Distribute the updated file to every affected relay and restart those services.
Edit the installed persistent file, or rerun preparation with the updated source
file. **Running services retain their startup trust snapshot**; editing a file
alone does not revoke an active session. There is no hot-reload claim. `init`
refuses to overwrite an existing file. Successful mutations use a persistent
companion lock across load, atomic replacement and directory synchronization, so
concurrent enrollment/revocation cannot lose updates or restore revoked pins.
A contending mutation fails promptly with retry guidance. Mutations print the
restart requirement; read-only listing and startup read an atomic snapshot.

For key rotation, verify and enroll the replacement identity and its endpoints,
then remove the old identity on each affected relay and restart. Revocation
cannot reclaim ciphertext or metadata a formerly trusted relay already copied.

## Capacity and compatibility

Modern clients explicitly request directory v3 and admit up to 1,024 entries.
Federation inventory v2 carries the matching bounded presence snapshot. Client
v1/v2 directory requests and federation v1 keep their original 128-entry limits;
modern peers retry the older protocol on a fresh authenticated connection.
Mixed-version deployments therefore retain the smaller legacy visibility limit.

A client refresh visits all eligible directory relays with at most eight queries
in flight, and overlapping refreshes on that client are suppressed. Healthy
results are persisted/published as they complete rather than waiting for stalled
relays. Receipt timestamps, policy generations and rollback prevent canceled,
expired or obsolete results from being published. The ninth relay is no longer
permanently skipped. Directory concurrency is a separate scheduling bound. A client Node also shares
32 managed TCP slots across incoming/outgoing handshakes, active sessions and
retained idle sessions (at most 30 outbound and 16 inbound). Sequential sync and negotiated
directory queries can reuse an authenticated session for the same identity, route
and privacy generation. Each directory query renews consent under current policy.
Older peers continue to use one-shot directory requests. This is not one busy socket per relay. OS backlog, WebRTC
media and other processes are outside the Node budget.
New directory registrations use a 15-second origin lease; forwarding does not
renew its expiry. Deployed 45-second origin metadata remains accepted for
mixed-version routing compatibility, while new clients cap each public presence
observation at 15 seconds and do not renew repeated identical origin expiry.
These bounds are resource limits, not a measured throughput SLA. See the
[presence contract](../network-design-reference.md#person-presence-contract) for
the distinction between retained route hints and current presence.

The relay runtime separately limits seed discovery to eight concurrent probes
and reconciliation to eight concurrent relay sessions. Known trusted LAN routes
are scheduled before routed seed discovery, and successful seed responses are
consumed as they arrive. Routes are deduplicated by endpoint and both public
keys. These relay-runtime budgets are independent of the client Node TCP budget;
large graphs of slow or unreachable peers can still lengthen a reconciliation
round.

## Indexed relay runtime and resource bounds

Use the [headless post-office performance requirements](../performance-requirements.md#headless-post-office-nodes)
for startup, steady idle, active traffic and return-to-idle verification. Register
new reception, custody and federation work with its [event or scheduling owner](../architecture/event-driven-design.md#register-relay-work-with-its-owner).

The dedicated CLI serves plain mailboxes, named bridges/gateways, pinned
federation and approved-network federation through one encrypted indexed store
and shared endpoint. Normal reopen does not load retained ciphertext bodies or
all historical IDs. Legacy import is a separate authenticated migration; the
participant runtime and collecting SDK APIs keep their separate storage behavior.

One endpoint shares four nonwaiting Have reservations, each with 32 MiB logical
accounting, including vector-to-set overlap and retained use. Saturation returns
local retryable overload rather than waiting with partial reservations. The
128 MiB aggregate is a Have accounting budget, not a measured process RSS cap.
Federation staging admits at most 512 outstanding sessions, 262,144 entries and
64 MiB accounted storage across both remote inventory and selected local digests;
current direction limits remain 256 inbound and eight outbound. Stale sessions
remain charged until bounded cleanup. Each federation exchange retains its
absolute 30-second deadline across pages and version attempts. Existing frame,
Have aggregate, round and file-burst limits remain unchanged.

An indexed office remembers the last committed local federated mailbox append
outside short attachment scopes. A duplicate, failed write or federation import
cannot replace this volatile hint. Only an already selected mismatch can move
to the front of the existing 16-mailbox batch. Each peer can advance that
generation once. If the expedited transfer fails, the ordinary cursor stays
put and must get a turn before another promotion. The existing 1,024-peer
cursor cache owns this state. Restart or eviction drops the hints. Ordering
adds no queries, timers, transfers or authority and cannot expedite work
outside the selected batch or interrupt a transfer already in progress.

For a mismatched mailbox, the indexed requester can send up to four existing
Followup frames after one Have exchange. This shares inventory work for large
outbound events. The response direction still uses one frame. The responder
admits each frame independently and the next round checks convergence. After
disconnect, start from fresh inventory and send only missing events. No queued
frame or completed write proves remote custody.

Within an inventory session, a repeated page still consumes its raw progress
budget. Only newly staged keys increase the shared reservation. An identical
remote digest can lower the recorded first arrival, while an equal or later
arrival leaves the row untouched. Conflicting digests reject the entire page.
Local selection also counts repeated entries without charging them twice.

Missing fingerprints request scoped bounded preparation. Queue saturation leaves
an optional cache miss for a later probe; it does not initiate global inventory
preparation. Explicit federation preparation advances in bounded background
passes: up to 512 raw producer rows and, separately, 512 retained IDs hashed.
These limits do not combine the other bounded maintenance classes into one
512-row budget. Empty filtered inventory continuations are not end-of-inventory. Local
readiness, capacity and storage failures retain typed causes in the runtime and
do not trigger older-version negotiation. Only the existing genuine unsupported
protocol outcome permits compatibility fallback; failed network membership never
downgrades to pin-only trust. An earlier valid origin can invalidate a previously
sent view, requiring a subsequent bounded exchange.

The single paced supervisor owns session and staging cleanup, retention, hashes,
discovery and gateway cancellation. It stops admission on faulted storage and
uses the existing service manager's throttled restart policy. Archive-only
cleanup failures retain their cause and an independently paced retry intent;
they cannot block publication staging or normal role, digest and session work.
Identical persistent error diagnostics are not repeatedly rewritten. Maintenance
fault tests await actual retry and staging/session/digest completion within their
existing watchdog. Real measured duty can defer a slice even when the test's
Tokio clock is paused; a fixed virtual interval cannot promise a retry count.
Check every observed retry against capped error backoff and expose an actual
duty-eligible window before challenging the independent archive deadline with
a healthy wake. Preserve diagnostic deduplication, bounded slices, exact file
ownership and joined shutdown assertions. The real role-GC/physical-progress
fixture separates SQL wall cost from its virtual functional watchdog. It follows
each actual completed slice to its armed duty Sleep and proves a second poll
cannot bypass that pacing or perform another physical inspection. The shared logical-work
duty remains three times the measured cost; physical reclamation has a separate
reuse threshold and low-duty eligibility gate. Full logical and digest retirement,
real repeated vacuum/page reduction, unchanged live mail/body-read/charge state
and joined shutdown remain required; page shrink alone cannot certify completion. Initial
publication can leave retryable archive cleanup pending, while provenance and
authoritative database failures remain explicit. A separate physical class
keeps small freelists for reuse, reclaims substantial unused capacity in paced
background slices and completes eligible
main-file truncation through PASSIVE checkpoints. It does not delete live mail
or change retention. Reader-pinned or incomplete checkpoints retain independently
paced work; ordinary traffic and cleanup continue. Actual checkpoint work can
exceed the page-step budget, and retained WAL space may remain allocated. The
[storage contract](../ARCHITECTURE.md#storage-replay-and-query-budgets) defines
transaction, expiry and shutdown semantics. Functional fast-KDF tests and Unix
joined-stop tests do not establish production unlock performance, native Windows
hard-stop recovery or physical-network discovery acceptance.

### Verify the indexed office budget

Check the staged `mesh-talk-node --help` for `indexed_mib=512` or
`indexed_mib=1024` before replacing a managed office. Compare it with the
intended [capacity](../performance-requirements.md#headless-post-office-nodes)
and with the last deployment. An unset build variable selects 512 even
on a previously expanded office. Confirm the same value in the managed
`operation=relay_budget` line after the new listening record. The service
reader reports `indexedMiB` per run. A missing value leaves the budget
unknown. File size includes indexes, free pages and other data.

Before stopping a managed office, check the exact staged executable on its
target platform. This includes direct replacements outside the installers.
Match the live process, listener and service start. Supply the previous and
active log text in order for that host and the successful staged `--help`
output as two strings on standard input. For example, given private captures
in `$service` and `$help` on the deployment machine, run from the repository
root with pipeline error checking enabled.

```bash
node -e 'const read = p => require("node:fs").readFileSync(p, "utf8")
  console.log(JSON.stringify({service: read(process.argv[1]), help: read(process.argv[2])}))' \
  "$service" "$help" | node scripts/diagnostics/relay-review.mjs upgrade
```

The command exits unsuccessfully on a mismatch or ambiguous evidence.
Compare its `start` with the running service. If a record rotated away or
the office predates budget reporting, check the installed executable and
deployment configuration directly. Preserve the existing budget on routine
updates. For an intentional capacity change, supply the intended value
(`upgrade 512` or `upgrade 1024`). The selected budget must still match the
staged build. Verify its digest at replacement, then confirm a fresh
listening record and the new process's budget before continuing to another
office. Remove temporary captures after verification.

The next inventory can still find a mismatch when another office holds
an [evicted envelope](#ciphertext-eviction). A completed mailbox exchange
counts a comparison. While the local eviction marker is live, that ID
cannot regain custody here, even after capacity recovers. Other IDs
can transfer after any pending mailbox cleanup. Expect zero mismatches
only when the retained sets agree. Compare pressure selections, actual
appends and client epoch changes.
Check the count limit and plaintext reservations as well as ciphertext
headroom. Preserve delivery and expiry checks during recovery.

### Opt-in ingestion observation

`MESH_TALK_TRACE_WORK=1` enables five fixed per-office cumulative counters:
committed appends, duplicates, peer-classified rejections, expected local
unavailability and authoritative failures. Both ordinary and federation ingestion
classify the final transaction result after rollback and authority validation.
Peer classification follows the protocol error taxonomy and can include local
admission revocation; it does not assign blame. Appended totals do not measure
current retained growth. Relaxed atomic snapshots are approximate under
concurrency, have no storage reads or writes, and grant no protocol authority.

The CLI samples trace counters every 30 seconds, skipping missed ticks.
For a bounded managed sample without SQL tracing, place an empty regular file
named `relay-activity.once` in the private service log directory before startup.
The managed office checks once after opening the store. A missing, nonempty,
symlinked or unremovable request does not activate sampling. A successful claim
removes the file. Full tracing takes precedence if also enabled.

The existing relay loop emits `operation=relay_activity` after five minutes
and one hour after the first sample, then removes the timer. Subtract the
first report from the second within the same process. The five ingestion
fields are `appended`, `duplicate`, `rejected`, `unavailable` and `failed`.
Completed outbound federation rounds distinguish fresh V6, reused V6 and
legacy sessions (`fresh`, `reused`, `legacy`). Checkout or a failed round
does not count. Committed TTL and pressure selections (`expired`, `pressure`)
count scopes entering cleanup. Completed retirements (`retired`) can include
work resumed after restart. These counts do not measure physical disk I/O.

The `service` reader reports `activity.first`, `activity.last` and
`activity.delta` separately for each process. Require the observed
`delta.seconds` to cover the intended interval. An unknown start, a single
snapshot, regressing counters or malformed samples leave the delta unknown.
Use the first sample to examine startup separately.

Enabled counters remain process-local until exit. The existing synchronous
sink receives only scalar totals outside storage guards. The bounded mode
performs no observation queries and starts no worker. Default operation creates
no counters or observation timer. Separate diagnostic windows and their log
writes from normal production resource acceptance.

### Unchanged federation refreshes

Inventory negotiation V5 adds a constant-size conditional exchange while keeping
V1–V4 layouts and their full reconciliation path unchanged. Every connection
still authenticates its exact peer and configured federation trust or approved
membership. A supported-version response precedes storage access; only the
initial legacy rejection permits older-version negotiation. Supported failures,
malformed frames, unavailable preparation and denied membership do not downgrade.
A bounded 256-peer capability/proof cache avoids repeated unsupported probes.

A proof binds both exact public keys and both immutable offered inventory stamps.
The local stamp covers the store identity, retained commit/source revisions,
visibility and expiry policy, completed digest preparation and an endpoint-lifetime
nonce. Due expiry or pending preparation cannot certify an unchanged stamp.
The initial proof requires a completed full comparison with zero mismatches,
independently checked and explicitly acknowledged by both participants. A partial/full
mailbox batch, origin correction, cancellation or uncertain completion cannot.
Cache eviction or restart requires another complete comparison; these hints are
never custody or authorization evidence.

When both current stamps still match that proof, V5 refreshes origin-preserving
presence without enumerating mailbox inventories, allocating persisted federation
sessions or staging/deleting inventory rows. Both sides revalidate their stamp
before acknowledging success. Peers advertising append-tail support in their
opaque stamp can extend a common proof. Each reads at most 16 consecutive
commits against its previous checkpoint. The source revision must advance by
exactly the append count, with identical visibility and expiry boundaries.
Local-only arrivals then need just the presence exchange. For federated arrivals
the peers compare the union of changed mailbox IDs through the existing staged
inventory and transfer limits. They can publish a replacement proof after
mutually confirming equality at the offered stamps. A missing common proof,
noncontiguous tail, retirement, changed origin, larger backlog or unsupported
peer uses the full comparison. Restart and cancellation retain the normal
recovery and custody checks.

A responder may finish sending an equality acknowledgement that the requester
never observes. For each authenticated peer, retain the preceding distinct
completed comparison and its own checkpoint alongside the latest one. Only a
tail proposal naming both exact older stamps in the peer's order can select
it. The requester and the unchanged fast path still use the latest comparison.
Read just one bounded tail from the selected checkpoint. Repeated publication
of the same pair keeps the preceding comparison. Unsupported-version handling,
eviction and restart discard both. A different pair or an invalid tail still
requires full comparison.

An append can race the selection while a peer waits for the reply. Before
staging a nonempty agreed subset, a changed stamp permits one bounded
recheck from the offered checkpoint. The same contiguous append, visibility
and expiry conditions apply. There must be at least one changed federated
mailbox and every such mailbox must already be in the agreed set. The current
view still checks the commit and cached digests transactionally. Neither side
may replace the offered stamps for the final equality check. A later round
must confirm convergence.

For a full inventory, a mailbox can receive an append after the view opens
and before its page is selected. Keep the original commit boundary. In the
selecting transaction, verify a contiguous append sequence of at most 16
commits, including new and nonfederated mailboxes. Require the same change
in source revision, unchanged visibility and unchanged expiry cutoff. Each
append advances its mailbox revision once. Count repeated IDs separately
and use only a prepared digest with the exact earlier revision and the
current destructive epoch. Exclude mailboxes created after the boundary.
An overwritten or missing digest, a larger gap or a failed check requires a
fresh comparison. Neither endpoint may certify equality from an earlier
digest. A scheduled V6 requester keeps a paced follow-up after the ACK.

For short attachments the legacy first-seen field encodes the fixed expiry
minus the ordinary retention period. Validate it on receipt and when reading
the staged page. Preserve the real local admission time during both ingest
and origin correction. Equal inventories must preserve their visibility
epoch. Earlier genuine origins on ordinary mailboxes still invalidate the
sent view.

Maintenance finishes one retirement at a time. The local inventory omits
that mailbox while a peer can still advertise it. Keep the ID observed
during origin correction for this exchange only. Count it as a mismatch,
omit the local request that would fail during reclamation and continue
with other mailboxes. Preserve a full batch's continuation and withhold
equality. A lone retiring mailbox waits for the next ordinary refresh.
Every new exchange checks current eligibility again. A retirement that
starts after selection still invalidates the view or the network operation.

Negotiated V6 federation permits sequential inventory rounds on a bounded set
of authenticated connections. Active and retained outbound federation work share
eight slots. A socket expires after 60 idle seconds, five minutes of total life,
or 64 rounds. The outbound scheduler retires idle sockets when 30 seconds
of total lifetime remain, so a new round can use its full 30-second budget.
A round already running keeps its original deadline. Each round still checks
trust and establishes its
own inventory outcome. A local inventory preparation miss before any wire
work may return a matching unused socket to the same bounded idle cache without
extending its expiry or counting a reuse. Cancelling a partial round discards its socket. A route
change, idle expiry or retirement forces a new handshake.

A scheduled V6 requester attempts at least one selected mailbox. Before
starting each additional mailbox, it reserves the slowest completed mailbox
duration in this round for the next transfer and the same amount for the
final acknowledgement. When the remaining time cannot cover both, leave the
next mailbox unvisited and finish with no equality claim. Only a valid final
response permits success. Report the actual count and pace the remaining
work like a full batch, even when the peer declines socket retention. The
next round compares current inventories again. Transport failure still
discards the connection. The first mailbox and final response can still time out.

The runtime schedules one exchange per exact relay identity, retaining at most
eight address candidates within its existing bounded identity inventory. Successful
addresses remain preferred; alternate candidates retain their own backoff.
Route aliases cannot create overlapping exchanges for one identity or erase a
pending mail wake/full-batch continuation. A silent route retains the existing
exchange deadline before fallback; this is not a new latency guarantee.

The relay profile uses one demand-grown main SQLite page cache with a 16 MiB
target. This retains hot covering-index leaves for scoped custody probes across
mailboxes. Closing the profile releases its cache. Every probe checks current
retention and eligibility in the owning transaction.

Resource regressions measure actual SQLite row/page mutations and unchanged
expiry/media selection work, separately from native release CPU, RSS, disk and
network measurements. Functional delivery alone does not certify idle efficiency.

### Directed live handoff

Each participant keeps its own observations per verified device. Direct
multicast, routed discovery and office introductions have different
lifetimes. Prefer an authenticated LAN endpoint when reachable. Keep the
observing office, origin distance where known, recent dial cost and retry
state separate. A nearby office is useful only for the destination it can
reach. Presence neither authenticates a new next hop nor authorizes mail.
Never publish LAN addresses or a global account-to-mailbox map.

Each participant has its own view of a route.

| Observer | Evidence available locally | Limit |
| --- | --- | --- |
| Sending device | The [roster](../../crates/mesh-talk-core/src/discovery/roster.rs) retains independent endpoint sources and deadlines. [Relay selection](../../crates/mesh-talk-core/src/node/postbox.rs) can use an introducing office, its reported distance, recent cost, retry state and user preference. | These observations say nothing about another device's current path. |
| Forwarding office | The [federation scheduler](../../crates/mesh-talk-core/src/bin/mesh-talk-node/federation_runtime.rs) can use an active local export or probe a bounded path through authenticated neighbours for one opaque mailbox. | A bidirectional mailbox can carry replies in either direction. An accepted transfer cannot identify the destination device, prove it is online or establish the shortest path. |
| Public office | A currently authenticated subscription identifies an eligible receiving session for a mailbox. | A successful socket write establishes neither a durable receipt nor a route back through a particular LAN office. |

The [live handoff](#directed-live-handoff) validates a path to an active
exporter or to a relay with evidence of local participation. A destination device may have several routes and an authorized
exporter may serve either direction of a conversation. Per-device path
selection needs separate expiring, withdrawable destination evidence.
Test a cold route, a failed preferred outlet, a cyclic topology and devices
on different networks. Verify each live handoff independently of inventory
repair and the final recipient copy.

A certified sibling is a candidate to carry the account's own traffic.
The phone already evaluates the paired gateway and other authorized
signed-in desktops independently. Use the available gateway after its
device proof, subject to withdrawal, local access and the device's sync
settings. An asleep or unreachable sibling must not block office delivery.
A desktop offering custody to other accounts has a second, optional role.
The existing [client mailbox](../network-design-reference.md#client-mailboxes)
accepts LAN deposits for a named sender, helper and recipient under a
time-limited grant. Its relay-specific ciphertext and grant cannot be
republished to the federation. Full service currently uses a dedicated
office with a separate identity, storage and service grants. Embedding
that service in the desktop would require explicit opt-in, separate
limits, advertised availability, withdrawal on stop and a way to drain
existing custody. Signing in alone never advertises that service.

A regular MTF3 locator is opaque and bidirectional. A new local append
publishes a volatile locator and event ID after commit. A connected
account or transit writer advertises its armed scopes locally only after
inventory and export activation. Disconnection clears this hint. On
restart, restore existing ungated export checkpoints in the signed
inventory transaction, scoped to this upstream and principal. A phone
activation cannot stand in for an ungated checkpoint. New scopes still
capture the original exclusion boundary before advertising an outlet. A
local exporter takes precedence for participant deposits. An authenticated
upstream import starts a separate search for a participating LAN after
its custody, echo exclusions and import cursor commit together. This
includes encrypted replies and delivery proofs without inspecting their
contents. A local exporter cannot terminate the return path.

A participating relay has a current authenticated mailbox watch for that
locator or a local deposit within 120 seconds. Retain only 256 recent
locators in memory. Replace watched scopes on the next valid request and
release them on disconnect. These observations authorize no new read,
export or federation peer. Trusted peers learn that an office is a candidate
for the opaque locator. They receive no device identity or address.
After committing an export, each hop can prefer the authenticated
neighbour that handed it the envelope when returning mail on the same
locator. An intermediate office waits for the downstream acceptance
of that exact ID. A terminal office can also learn on the one-time
promotion of a recently repaired row. Replaying an ordinary duplicate
cannot refresh the preference. Never learn from a claimed path prefix,
an inbound connection's source port or an uncommitted probe.

The preference expires after 120 seconds. Resolve it against eligible
outgoing routes, exclude visited or busy peers and respect address and
directional backoff. A miss can retire the observed preference without
discarding a newer handoff. Recheck trust and terminal participation on
each probe. Independent offices can serve the same locator, so this is
a local ranking hint, never a recipient binding.

For either direction the scheduler has two attempts to reach a recently
observed or successful neighbour. Prefer a free
neighbour and the last successful handoff for the exact locator. Recent
discovery permits a handshake before inventory succeeds. It grants no
access to a locator. Two outbound slots serve distinct neighbours and
mailboxes. Recheck local availability before a retry.

When no usable route exists, retain the offer for at most 120 seconds
from admission. The federation loop wakes on discovery, link completion
or the first applicable route deadline. Waiting uses neither a connection
nor an attempt. A different eligible neighbour can serve immediately on
a transport failure. Reconsider the failed neighbour in that direction
after one second, subject to the existing address backoff. Share this
recovery opportunity across all mailboxes. A further transport failure
within 120 seconds without a successful exchange in that direction
defers that neighbour for 30 seconds. A definite answer, including a
miss, clears its transport penalty. An explicit negative reply still
excludes that neighbour for the rest of this offer. No offer gains a
third attempt.

When offers are queued, alternate the oldest and newest eligible IDs.
Keep retries in original admission order. A failed recent offer cannot
claim the next oldest turn by retrying. Recheck the destination, busy
mailbox, neighbour and deadlines in either order. This only changes
expedited transfer order. With all 64 positions occupied, evict the
oldest parked hint first. If a transfer is running and no hint is parked,
a fresh hint can replace the newest waiting first attempt. Preserve
in-flight work. If neither option is available, stop consuming arrivals
until the next dispatch opportunity.
Discarding an offer never removes custody or changes a repair cursor.
An inventory cursor retry does not block this operation. A cold cache
cannot determine a global shortest path.

On a fresh authenticated Noise channel require the existing mutual
membership proof or peer pin. Negotiate `MTFL1Q` for an exporter or
`MTFL1D` for a participant. Wait for `MTFL1S` before sending the 32-byte
scope. Keep the destination class through every probe, learned route
and transport cooldown. A legacy peer can decline a return probe before
scope disclosure. Authorized inventory repair remains available.
A peer with the requested evidence answers `MTFL1R`.
A miss returns `MTFL1N`. With no local outlet, a capable office can
instead send `MTFL2Q` to request a path prefix. A legacy caller closes
on an unexpected answer. A legacy responder can still terminate a path.

The caller returns one byte of remaining probe credit (1 to 7) followed
by the ordered 32-byte office signing keys up to itself. Authenticate the
last key on this connection, exclude self and repeated keys and limit the
complete path to six offices. Each intermediary tries at most two recent
authenticated neighbours. Reserve a second attempt when possible and
charge delegated credits even if a peer stalls. A successful probe returns
`MTFL2R` and the complete path. Check the exact prefix including the
queried neighbour. Only the adjacent peer is authenticated by this link.
The suffix is a routing hint and cannot authorize a new peer. Federation
members on the path see office identifiers and the opaque mailbox. They
do not receive a device directory or LAN endpoints.

Only after the probe succeeds, send the earliest eight-byte big-endian
origin in seconds and one signed opaque envelope. Verify the scope and
use ordinary storage admission at each hop. Preserve the earliest known
origin when forwarding. Recheck the requested terminal evidence before accepting the envelope. Return `MTFL1A`
and the exact ID only after downstream acceptance. A missed reply can
leave an authorized duplicate. Bulk history commits wake eligible local
exporters through the coalesced change watch, leaving the exact-ID ring
available to live senders. If repair wins the race to store an ID,
the terminal exporter may spend one recent repair hint after verifying
the directed offer and current custody. The hint grants no access and
cannot trigger a second search. Keep at most 64 IDs for use within
120 seconds. Eviction leaves ordinary cursor recovery in charge.
Mailbox-specific WebSocket reads and exact
uploads get the first expedited turn. Alternate these with ordinary
cursor work. One failed exact upload can retry after the mailbox backoff.
Permission denial still requires a fresh inventory. Authorized inventory
repair still covers old peers, congestion, misses and short-lived attachments.

The public office may push contiguous ciphertext on an authenticated
subscription immediately after commit. Its optional `ingress` field
classifies the local write as `local`, `bridge`, `direct` or `transit`.
This only describes the final write. The PWA verifies the envelope and
checkpoint as usual and can run an urgent inbox read alongside a slow
unrelated history read. One conversation has one background reader.
A missing frame or a gap still uses cursor recovery.

Only the existing upstream writer can publish to the public service.
It rechecks its own permission, activation floor, exclusions, expiry and
remote signature. An ahead-of-cursor success records a skip marker for
that upstream and event only. Ordinary history visits every older row and
consumes the marker, which is also reclaimed with the underlying event.
A missed hint or failed push retains the ordinary scan. A custody reply
never completes the recipient's delivery or read state.

## Failure behavior and verification

Clients retain direct delivery and order relay alternatives. A failed relay can
be bypassed only if an alternate onward path actually reaches the destination.
A Windows relay cannot route around a failed Mac when it has no independent
path to the remote site. Reconciliation retries after routes return; signed IDs
provide deduplication and recipient receipts establish delivery.

Focused tests cover modern/legacy directory limits, more than eight eligible
relays, 130-member federation presence, legacy fallback, explicit trust rejection,
three-relay forwarding, and encrypted file consent/completion. The network
[reference](../network-design-reference.md#implementation-and-evidence-tracker)
records physical evidence and remaining acceptance gaps separately.

## Browser access and public post office

The phone encrypts its signed text event into the existing federated v3
mailbox. Both endpoints derive the same mailbox identifier. A post office
checks the signed outer envelope, deduplicates by outer event ID, and returns
a signed custody receipt. Recipient delivery requires a separate proof from
the destination device. Public forwarding is explicit in the mobile UI.

When a valid new deposit exceeds the current custody budget, the office
returns HTTP 507 without a receipt. The same status is carried inside a duplex
mailbox reply. A full account route table also returns 507 when a phone
needs a new route. Reclaim expired routes before checking capacity. A retry
of a still-retained event keeps its original receipt
even when the office has no room for another envelope. The indexed native
store and public account stores enforce their own
[custody limits](../architecture/shared-client-office-architecture.md#public-custody-boundaries).

### Serve a local office over HTTPS

A dedicated post office can serve the phone on a private IPv4 interface.
This opt-in listener shares the desktop certificate implementation and the
existing office storage, grants and shutdown supervisor. A configured loopback
HTTP proxy takes precedence. Without either configuration the relay opens no
browser port.

For a keystore named `identity.keystore`, create an adjacent directory named
`identity.lan-office`. Restrict it to the service account (mode 0700 on Unix,
a private service ACL on Windows). Keep its parent owner-controlled. Place an
account rule in `grants.json` (an array containing
`{"role":"account","account":"<64 lowercase hex account signing public key>"}`).
This covers certified devices across conversations and the computer history
mailbox. An empty array enables no access. Use a `config.json` like this:

```json
{
  "port": 8878,
  "host": "office.local",
  "origin": "https://mesh-talk-pwa-uat-ebf2db82.kingson4wu.workers.dev,https://octopusgarage.github.io",
  "request_account": "0123456789abcdef0123456789abcdef"
}
```

Set `host` to the machine’s lowercase mDNS name, such as `mac-mini.local`.
Confirm the phone can resolve it on the intended Wi-Fi network. Specify the
exact HTTPS origins of the installations that the office serves. For the
Mesh Talk fleet keep both hosted origins above on every LAN office and on
the shared public office. Retain existing authorized custom origins. Use
comma separators without spaces, paths or wildcards. A self-hosted service
should explicitly select its own trusted origins. An origin never grants
account access. Each installed device still needs a valid enrollment.

During a rolling update check each listener directly. Send a fresh challenge
to `POST /v1/identity` with each hosted Origin. Require the same signed
office identity and the matching single CORS origin for both. A lookalike
origin must return 403 without an allow-origin header. Confirm the same TLS
identity and the native service listeners before updating another node.
Automatic fallback can otherwise hide an outdated listener.

Omit `ip`. The listener follows IPv4
address changes without a DNS lookup at startup, a service restart or new
certificates. The OS advertises the hostname. A host rename needs a matching
certificate and a new trust check.

Restrict the firewall to the intended LAN. The port listens on IPv4 interfaces
and checks both socket addresses before TLS and before sharing the office URL
and public root over authenticated discovery. Public interfaces are ineligible.
Restart after changing the configuration. A malformed profile or occupied port
leaves the native relay running without the LAN endpoint or its upstreams.
Each listener limits work to 16 connections with four seconds for
TLS and 30 seconds per HTTP connection. It starts no polling task.

Transfer only the public `<host>/Mesh-Talk-Phone-CA.cer` and the verified
office signing key to the pairing computer. Obtain the key from the identity
endpoint over HTTPS verified with that CA. Never distribute `server.pk8`.
For each LAN suggestion below, add an optional `root` with the lowercase SHA-256
of the DER file, a dot and the unpadded base64url DER. The computer checks the
self-signature, name and digest before including the CA in its authenticated
response. The user must verify the fingerprint and grant OS trust separately.
Remove obsolete roots from the phone after retirement or certificate rotation.

For a new managed LAN, run
`mesh-talk-node lan-certificates NEW_DIRECTORY pc.local office.local`
with two to eight distinct names and a new directory in private storage.
Install only the corresponding host subdirectory at each listener's TLS
identity path before first startup. The public root is shared. Each server
has its own key and the issuer key is discarded. Existing installations
keep their roots. Rotation requires distributing and trusting a new root.
The issuer must fit the 768-byte invitation limit.

`request_account` is an optional 32-character account ID for applications.
**Migration:** by default, when this ID matches an existing certified device
grant on this LAN listener, restarting admits that account across mailboxes,
including other certified devices. Set `"require_approval":true` before
upgrading to preserve restricted access. Explicit account rules still apply.
An ID by itself never admits a device. To deny a device everywhere on this
office, add `{"role":"revoke-device","account":"…","device":"…"}` with full
public keys and restart. Remove both the explicit rule and any implicit
trust source to withdraw account access.

For a restricted installation, selecting
a suggested LAN office first attempts a signed read. On denial the phone can
submit the device certificate and exact mailbox with a separate signed
`apply` action. The operator must verify the intended device and mailbox before
adding the entry in `pending.json` to `grants.json` and restarting. Remove the
pending file after approval or rejection. A single pending slot cannot overwrite
another request or change grants. A pending request grants no access. Tap
**Connect** again after approval. Omit `request_account` to stop applications.
The computer need not stay online once the phone has saved the route.

### Offer a second address through a proxy

For a dedicated native LAN office, place a private `proxy.json` alongside
the existing LAN `config.json`, then restart the same process. Example:

```json
{"port":18879,"accounts":["<approved lowercase 64-hex account public key>"]}
```

Use a separate unprivileged port and one to 32 explicitly selected accounts.
The policy can narrow existing account grants only. A missing, malformed
or occupied proxy endpoint leaves the LAN service and upstreams available.
Terminate public HTTPS and WSS at a trusted reverse proxy. Forward only to
the dedicated IPv4 loopback socket. Never publish the LAN TLS listener,
native relay port, multicast or management services. Keep credentials,
proofs, request bodies and upgrade headers out of logs.

The example in `services/public-post-office/proxy-worker.mjs` binds
`MINI` to one HTTP VPC service on the connector host. Use a named tunnel,
a fixed loopback destination and an HTTPS origin trusted by the phone.
The proxy forwards the browser origin and WebSocket subprotocol. It
exposes identity, signed mailbox operations and device events. It denies
application, administrative and bridge operations. The relay checks account
membership, certificates and revocation, including before socket admission.
LAN gateway inventory stays private. A deployment must verify a real signed
upgrade, read a LAN deposit through the proxy, reverse the direction,
check deduplication and refuse an account outside the proxy policy.

Both addresses present one mailbox with the same ordered LAN index and
retention policy. Use the existing authenticated uplinks for forwarding.
Do not configure a proxy alias as another public federation peer. The
[account-partitioned preview](#native-public-custody-preview) remains a
separate operating mode. To withdraw access, disable the edge route, remove
the proxy policy and restart. Confirm the local listener and upstreams
still work and the public address no longer serves requests.

### Provision an office

A signed-in desktop suggests the HTTPS origins and signing keys from its
[configured routes](#connect-a-signed-in-desktop-to-a-public-mailbox).
When an enrolled phone loads contacts, the responding computer can also
discover HTTPS listeners on LAN offices. It queries a fresh local roster
entry over Noise pinned to the announced keys. The office answers
`MTLANHTTPS1` on its bound LAN interface with its HTTPS origin, a newline
and the public root in DER. The desktop derives the signing key from the
authenticated peer and checks the root against the advertised .local host.
Routed introductions and stale routes are ineligible. Up to eight live LAN entries have their own space alongside
configured and synchronized recommendations. They
stay local to this gateway and never update the account device directory.
A listener announcement confers no trust or mailbox grant.

To include other offices or a LAN root, set `MESH_TALK_PWA_OFFICES`
before startup. Supply a JSON array of up to eight entries (12 KiB total)
such as `[{"url":"https://office.example","key":"<64 hex digits>"}]`.
Use the HTTPS origin and the office signing public key. Invalid optional
suggestions are ignored. Explicit entries take priority over desktop routes.
The account directory carries each enabled gateway's public LAN certificate
and suggestions. The signed contact list includes up to eight configured offices,
local entries first, followed by synchronized desktops in device order.
Append up to eight live LAN listeners and deduplicate by key or origin
across both sources.
Only the public identity and installation information travel to the phone.
The sealed chat reply reuses the most recent directory suggestions. New links and existing users who enable automatic routing check
the signed suggestions on chat open, recommendation changes and foreground
recovery. Two concurrent probes can run. The phone checks office identity
before sending a device certificate and requires an account-authorized read
before adding a route. The probe does not advance the chat cursor.

1. Register the account public key once for account access. Only for
   restricted mailbox grants, start with a paired phone and a verified
   recipient. In the phone's
   **Post-office access → Add an office manually** panel choose **Show mailbox grant details**. The grant
   contains public keys, an account certificate, and the selected mailbox.
   Provide it privately to the operator. Keeping the selected recipient on the
   phone allows access while the desktop gateway is offline.
2. For a native post office, save the approved grants as a JSON array. Start
   the usual relay with `--post-office --office-http-port 8878
   --office-http-grants /path/to/grants.json`. Proxy trusted HTTPS to that
   loopback port. Restart after changing the file. Read its signing key on the
   office host by POSTing JSON `{"client":"<64 lowercase hex digits>"}` to
   `/v1/identity` on the loopback listener. Compare the returned `publicKey`
   with the key entered on the phone. Enable `--bridge` on the native office and
   bridge discovery on participating native clients for signed directory
   introductions. Ensure the phone has mailbox access on the native office
   even when a public bridge carries its signed presence.
3. For an independently deployed public office, use
   `services/public-post-office/` in a repository checkout. Use Node 24.22 or
   another version supported by the pinned Cloudflare CLI. Install dependencies
   with `npm ci`, then build and test the shared Rust verifier as described in
   [Office envelope verifier](#office-envelope-verifier). The Worker uses a
   SQLite-backed Durable Object per admitted account. The static PWA and the
   Worker have separate deployment lifecycles.
   The prerelease site connects directly to the production office. Keep
   its original address first in `PWA_ORIGIN`
   `https://mesh-talk-pwa-uat-ebf2db82.kingson4wu.workers.dev`. The hosted
   shortcut verifies the pinned production identity and an authorized read
   before adding a route. It grants no mailbox rights and never replaces a
   queued delivery's pin. Self-hosted frontends choose their own offices.
   The optional `MESH_TALK_OFFICE_DEVELOPMENT=1` Worker is a test fixture
   with independent keys, accounts and storage. Neither shell depends on it.
   To admit both hosted sites, set the Worker binding to
   `https://mesh-talk-pwa-uat-ebf2db82.kingson4wu.workers.dev,https://octopusgarage.github.io`.
   Trust every script publisher on each origin, including other paths.
   Enroll each installation independently. When several origins are configured,
   mobile operations require an Origin header. The request origin selects
   the passkey RP ID and scopes the proof and push registration. A bridge
   cannot use an Origin header on the wake socket.
   Never replace the development origin or use a wildcard. The command
   `make pwa-dev-deploy` checks the production identity and origin policy.
4. Run `node office-cli.mjs keygen /private/directory/office-key.json` on
   the operator host. Copy its printed Ed25519 public key to the phone through
   a trusted channel. Configure the Worker secrets or bindings below before
   publishing the build with the Cloudflare CLI. Keep operator credentials and
   identity files outside the repository.

| Worker setting | Value |
| --- | --- |
| `NODE_SIGNING_PKCS8` | Hex `pkcs8` from the private office key file |
| `ADMIN_TOKEN_HASH` | Lowercase SHA-256 of the complete UTF-8 header value `Bearer <random-secret>`. Generate at least 32 random bytes for the secret. |
| `ACCOUNT_KEYS` | Comma-separated lowercase account signing public keys from approved grants |
| `PWA_ORIGIN` | One to eight distinct canonical HTTPS origins separated by commas, without spaces, paths or wildcards (2048 characters total) |

For public account admission, POST
`{"role":"account","account":"<64 lowercase hex account signing public key>"}`
to `/v1/grant` with operator bearer authorization once per allowlisted account.
POST that same body to `/v1/revoke` to remove the account rule. Independent
restricted grants remain valid. Authorize the LAN office separately for
[account discovery](#discover-account-mailboxes-from-a-native-office) or
[one mailbox](#connect-a-native-office-to-an-approved-public-mailbox).

For restricted access, authorize the phone by POSTing the grant JSON to
`/v1/grant` with the operator's bearer authorization header. This checks the
account certificate and limits access to the approved mailbox. Operators can
grant a transport identity `{"role":"bridge","account":"…","device":"…","mailbox":"…"}`
for that same mailbox. POST `{"account":"…","device":"…"}` to `/v1/revoke`
to revoke a device's grants and pending challenges. POST `{"account":"…"}`
to `/v1/disable` to suspend that account and discard all its permissions.
The service retains already accepted encrypted mail until its expiry deadline.

A bridge grant takes precedence over phone access for the same identity.
A mailbox bridge loses phone privileges in that mailbox. An account bridge
loses them across the account. The Worker closes affected phone connections
and removes their live permits, push registrations and pending passkey
challenges. Other devices retain their own grants.

Without an account rule or delegation each phone needs its own grant. An operator can include
`"acceptPaired":true` in a bridge grant to admit any device certified by
that account for that exact mailbox. This includes previously certified
devices. Require individual grants if that scope is too broad. Each request
still requires proof of possession. Revoking desktop access is independent.
Use the public revoke endpoint for a lost phone. On independent native offices add
`{"role":"revoked","account":"…","device":"…","mailbox":"…"}` for each
affected mailbox and restart. Removing the last consenting bridge for a
mailbox ends delegated access. Explicit grants remain independent.

### Paired computer history

For a linked phone, **Show computer sync grant** exports a second device grant
in the same format. This mailbox connects the phone and its paired computer
across conversations. Account rules cover this mailbox. On restricted offices,
approve it separately from contact grants. An account bridge automatically
discovers this mailbox on deposit. For a restricted deployment, grant the
LAN office bridge access for this mailbox at both ends. Configure the
[embedded connector](#connect-a-native-office-to-an-approved-public-mailbox)
with the exact mailbox and `"publish": true`. Omit `start_on_phone` so
computer history can sync without a phone presence lease.
Revoke the device and bridge grants separately when retiring this route.

Enable post-office reception, bridge discovery and history sync on the paired
computer. Its existing mailbox watch includes the federated scope of a
certified sibling even when the phone has no current directory entry.
The membership watch and history setting invalidate this selection.
The additional receive scope never publishes local history or opens a
legacy mailbox. Existing per-relay drain batches and watch limits apply.

The phone deposits only after contact custody. Native account DM fanout
preserves the recipient account, text, logical ID and clock, encrypting to
the paired device on its own ratchet. A single submission writer checkpoints
one unconfirmed encrypted envelope per phone/computer pair before upload.
The next submission to that office reuses it if the reply was lost.
After a verified contact receipt commits, the foreground phone can retry
that same encrypted upload once if it is still pending at the selected
office. This never re-deposits the contact message. A batch of up to eight
receipts triggers at most one upload and adds no background timer.
A missing grant or unavailable bridge leaves direct history repair in place.
No additional idle phone polling is required. The native office and computer
use normal incremental mailbox retrieval, history policy and deduplication.

When the computer has already initiated a sending chain to the phone,
the phone can independently initiate its first sent copy. If the normal
simultaneous-init rule refuses that direction, a certified sibling's account
text copy may open one receive chain in the existing encrypted ratchet store.
The computer journals it with the incoming message and preserves its outbound
session. An established receive chain cannot be bootstrapped again. This adds
no periodic work, mailbox request or wire format change.

An office receipt never proves desktop import or recipient delivery.

### Verify a development office with disposable devices

Use a dedicated allowlisted test account. The private operator JSON outside
the checkout contains `office` (the pinned public key), `account.pub` (the test
account public key) and `operator` (the bearer secret without its prefix).
Choose a trusted HTTPS origin under your control. Run
`node services/public-post-office/live-check.mjs HTTPS_ORIGIN OPERATOR_FILE`.
It submits synthetic encrypted mail, checks retry and incremental reads,
and revokes both temporary grants. Envelopes expire normally. Revocations
occupy deny-list slots, so keep this opt-in and outside routine CI.

Set `PWA_MEASURE_OFFICE=1` for 20 sequential deposits using that same
temporary grant. Report nearest-rank P95 in milliseconds from the start
of each send to the custody response, the WebSocket wake and the verified
decryption of the fetched envelope. These are overlapping measurements.
They exclude the LAN bridge, recipient processing and display time.

To also exercise the real bridge, supply `PWA_LIVE_OFFICE_URL` and
`PWA_LIVE_OFFICE_OPERATOR` (file path) to the existing
`PWA_TEST_OFFICE=1 PWA_TEST_NATIVE_OFFICE=1 node scripts/e2e/pwa-enrollment.mjs`
fixture. Its isolated native office grants one extra random mailbox. Only
synthetic envelopes for this mailbox cross the public boundary. Browser chat
and enrollment credentials remain inside the local test topology.

### Automatic account bridge

For deployment, use the [native account connector](#discover-account-mailboxes-from-a-native-office).
It runs inside the LAN office and owns the account session and checkpoints.
Give each route one writer.

#### Local bridge conformance tests

The test harness runs a standalone watcher with trusted HTTPS access to
both test offices. Create a separate transport key with
`node office-cli.mjs keygen bridge-key.json`. Add the account rule for certified phones and the following
transport rule at each end (native grants file and authenticated public
`/v1/grant`). Never copy the operator token or account private key to the bridge.

```json
{"role":"account-bridge","account":"<account public key>","device":"<transport public key>"}
```

The [conformance fixture](../../scripts/validation/pwa-bridge-fixture.mjs) reads
this private configuration. The operator CLI supports only key generation.
All keys are lowercase hex. Only include additional LAN targets that accept
signed exclusions from this public office.

```json
{
  "discover": true,
  "account": "<account public key>",
  "keyFile": "bridge-key.json",
  "cursorFile": "account-cursor",
  "local": { "url": "https://office.local:8878", "key": "<LAN office public key>" },
  "remote": { "url": "https://office.example", "key": "<public office public key>" },
  "revocationTargets": [{ "url": "https://second.local:8878" }]
}
```

Only authenticated phone presence or a deposit registers an opaque mailbox.
The watcher recovers the inventory after reconnect and uses a single WSS
subscription for changes. No contact name or message key is needed. Up to
256 routes are tracked for seven days after activity, with two rotating LAN
long polls and one writer sharing 54 remote admissions per minute. Additional
busy chats share capacity. A directional watcher reads only the signaled
source. New routes, reconnects and legacy hints reconcile both directions.
One independent presence worker coalesces renewals by route and yields at
40 remote admissions in the sliding minute. It cannot advance mail cursors.
Each direction remembers up to 32 signed custody cursor and event ID pairs
per route in memory to skip exact echoes after envelope verification.
Eviction or restart falls back to idempotent deposit. First use skips retained LAN envelopes before
importing public mail. Keep the private per-mailbox cursor files across
restarts. Recent files also restore active watches after a migration.
To test cursor handoff, stop the watcher with SIGINT or SIGTERM and wait
for it to exit before transferring validated cursors. It retires its sockets,
retries and pending requests, then joins active work before returning.
It holds `<cursorFile>.writer.sqlite` until the active work settles. Leave the
control file beside the cursor on a local filesystem. A receipt that
returns after retirement cannot advance the cursor. The replacement uses the
saved cursor and repeats the same envelope ID where custody was ambiguous.
In the fixture, `exclude` lists mailbox IDs owned by separate jobs.

For device revocation, configure each receiving native office with
`{"role":"revocation-source","account":"…","key":"<public office signing key>"}`.
Restart after configuring the pin. The public operator posts
`{"account":"…","device":"…"}` to `/v1/revoke`. The watcher forwards signed
device exclusions to its LAN office and additional targets. A disconnected
target retries after 30 seconds. On a LAN host, preserve the local `grants.denials`
directory beside `grants.json`. On a native public host, preserve the encrypted
relay profile. It commits the signed denial and deletion of that device's
sealed contact lists in one transaction. Exclusions are permanent for that key.
Re-enroll a replacement with a fresh device key. This is one-way propagation.
An offline office can continue to accept an old credential until the notice
arrives. Desktop gateway access and independent offices require separate
revocation. Removing an account rule does not revoke individual credentials.

### Address mail within one public office

On the Worker or Node host, `DIRECT_ACCOUNTS` is an optional comma-separated
list of two to eight distinct lowercase account signing keys. Keep it separate
from transit principals. Each entry admits an account partition. Grant account
access separately to both sides. Removing a direct entry also removes admission
if the account has no independent entry in `ACCOUNT_KEYS`. Keep the direct
list in the operator's deployment configuration across upgrades.

A certified sender checks the challenge for `direct: 1` and signs
`direct-v1:<account fingerprint><device signing key>:<envelope digest>`
using 32, 64 and 64 lowercase hex characters respectively. This exposes
destination routing metadata to the office. Use the original proof on older
hosts. Preserve legacy clients, explicit mailbox grants and relay permissions.
An authorized deposit keeps the sender's original custody record. The office
can place the same ciphertext in the destination partition under its own
current permission, revocation, quota and expiry checks. Copies cannot
delegate account access or recursively forward. Repeated deposits reuse the
event ID and the earlier deadline. Wake local readers and start the committed transit
notification immediately, even if the destination partition is slow or
returns a retryable error. A source receipt alone cannot establish
that the second copy exists. Only a recipient confirmation proves delivery.

### Connect two public offices

To relay without a LAN connector, set `OFFICE_FEDERATION` on each Node
host or `MESH_TALK_OFFICE_FEDERATION` for the Worker build. Keep the binding
in the deployment configuration across upgrades. Use the local office's
public signing key as `self` and pin the other office's verified HTTPS
origin and public key. Reverse the roles on the second host.

```json
{"self":"<local public key>","peers":[{"url":"https://other.example","key":"<remote public key>"}]}
```

Use distinct lowercase 64-digit hex keys and up to four distinct origins.
Never share a signing secret, device key or administrator token. Provision
the accounts for direct delivery and a valid transit network at each office.
Each phone enables **Automatic forwarding** at its own office. The sender's
office needs both direct entries and an active sender grant. The receiving
office checks the recipient's grant, device revocation and forwarding policy.
A peer sees the destination account and device, opaque mailbox, encrypted
envelope, sizes and times. It receives no sender certificate or inbox access.

Only the first eligible addressed deposit queues work, including addressed
receipts. Arm the source alarm before committing custody, due immediately.
Share one signed identity challenge per cold destination within a page.
After signed custody confirms compact support, the same source account can
reuse that capability for the same office keys and URL for 60 seconds from
the challenge start. Success never extends this deadline. Any failed ticket
invalidates the result for its destination, even if another ticket succeeds.
Retries always require a new challenge. If a previously compatible peer
rejects a cached compact request with HTTP 400, renegotiate on retry.
Always check permission and verify each receipt independently.
When the identity request and reply both specify `federate: 2`, send
`application/octet-stream` with a UTF-8 JSON header of at most 1,024 bytes,
one LF and up to 65,024 original envelope bytes. The header omits `event`.
Otherwise use the existing JSON packet with a hex `event`. Both forms use
the same signed `POST /v1/federate`. Bind the target office, account, device, mailbox,
envelope digest, original deadline and a short request lifetime. Never follow
redirects. Recheck the original policy revision before dispatch. Import once
by event ID, without publishing the copy to LAN or public peers. No historic
backfill occurs when permission changes. In-flight mail may already have
arrived when forwarding is disabled.

The account can attach `peerRouteMs` to an existing foreground presence
response. A positive lifetime reports recent signed peer custody for this
device, policy revision and mailbox. A negative lifetime reports a failed
attempt. Zero clears the hint. Limit the absolute value to 15 seconds.
Omit it on older hosts. Prefer verified contact reachability, then recent
peer custody, then a live LAN forwarding path. A failed transfer to a
public peer cannot invalidate a working LAN path. Discard contact-specific
evidence when switching mailboxes or reconnecting. Preserve the original
custody owner for retries with uncertain outcomes.

A signed peer receipt ends retry for that copy. Sender custody alone does
not confirm peer storage or delivery to a person. Verify each direction with
a fresh pairwise mailbox, one client per office and no return route. Check
decryption, one retained copy after retry, no export on the receiving side
and no pending source ticket after acknowledgement.

### Connect a signed-in desktop to a public mailbox

For persistent per-installation settings use a regular `desktop-offices.json`
file beside the desktop's `accounts` directory. Restrict writes to the owner.
The environment setting below takes precedence. The file is optional and
invalid files leave the desktop usable. Restart to apply a change.
An optional `peer_accounts` array names up to twelve verified account
fingerprints. At startup the profile's signed device bindings can fill
remaining peer slots after explicit pins. An optional `prefer_direct: true`
allows an approved public transfer alongside a LAN candidate in the existing
custody race. Use the same account grants and device pins for either desktop
or phone correspondents.

Before starting the desktop, set `MESH_TALK_DESKTOP_OFFICES` to a JSON array
of routes, at most 64 KiB in total. Set `enabled` to false to keep a
route configured without sending, watching, reading or advertising it. Omission
preserves the original behavior. Each route is an object.
Use `account` for the account root and
`device` for the installation signing key. Both are lowercase hex Ed25519
public keys. Supply
a bare HTTPS origin in `url`, the approved office's public identity in
`office` and one to twelve known correspondent identities in `peers`.
Each identity has `ed25519_pub` and `x25519_pub` arrays of 32 bytes.
Set the boolean `send` and `receive` directions explicitly. Use only public
information. The desktop checks the office signing key before presenting
its account certificate. A different account or installation ignores the
route. LAN-only and invisible modes suppress these public paths.
Each active route needs a distinct HTTPS origin and office signing key.
Allocate one socket per group of up to three receive correspondents per office,
up to four sockets across the installation. When more groups compete for
a slot, each takes a 60–74 second turn in a FIFO queue. Reconnecting,
denied and disabled groups do not hold a slot during backoff. At most
four HTTPS page reads run together. Send-only offices use no sockets.

One desktop writer tries approved offices sequentially for a signed event.
Rank by recent successful HTTPS exchange time with a variation margin.
Move a failed write behind untried offices even when the office still allows
reads. Observations expire after two minutes. Configuration order breaks ties.
Divide the remaining one-minute budget among up to three attempts at a time, rechecking
permission for each attempt. Stop at the first verified custody receipt.
If a response was lost, more than one office may retain the same opaque event.
This never creates a second native message or transfers a phone command
to a different desktop outbox.

Grant the device access to each pairwise mailbox at the office. The
desktop uses the existing delivery queue and checks signed custody before
reporting a hold. A mailbox scoped to one account cannot transfer custody
to another account by itself. A separately authorized path must carry
the envelope to that account. A phone gateway suggestion grants no desktop
access.

Each office has an independent desktop HTTPS reader. A socket change wakes
only the matching mailbox on its originating office. A reader checks one
bounded page per pending correspondent
at startup, on network recovery and when reception is enabled. A conversation
repair requests only that correspondent. Further pages use the same owner.
On the first authorized read per correspondent the desktop loads an eight-byte
position from the encrypted profile's bounded receive checkpoint store.
The key binds account, device, correspondent, office keys and origin. Only a
fully verified page with all eligible events admitted advances the position.
A failed page or checkpoint write waits for the next wake. Missing, evicted
or malformed checkpoints restart from zero. The event log deduplicates replay.
For live changes the desktop uses `/v1/device-events` with no browser
Origin. Every subscribed mailbox needs an independent events proof and
a valid device certificate. Browsers keep the origin-restricted
`/v1/events` path. A desktop keeps up to four sockets with three mailbox
scopes each. After the heartbeat handshake it reads from the last locally
accepted position to cover changes during connection setup. Notifications
coalesce by mailbox. A denied challenge drops only that mailbox from the
subscription. Notifications use the remaining proofs in wire order. HTTPS
remains usable without a socket. The native office connector below owns
its own checkpoints and bridge permissions.

### Check public office usage

Run `node scripts/diagnostics/public-office-usage.mjs` with
`CLOUDFLARE_ACCOUNT_ID` and an analytics-readable `CLOUDFLARE_API_TOKEN`
in the private process environment. This makes one read-only GraphQL request.
The report covers all Workers and Durable Objects on the provider account.
Keep credentials out of arguments and reports. No office grant is needed.

Compare completed UTC minutes with the [Workers Free limits](https://developers.cloudflare.com/workers/platform/limits/)
and [Durable Objects Free allowances](https://developers.cloudflare.com/durable-objects/platform/pricing/).
Project only the remainder of the UTC day at the latest hour's rate, using
at least ten completed minutes. The estimate counts each hibernation event
as one twentieth of a request. Lifecycle events, other socket modes and
[sampling](https://developers.cloudflare.com/durable-objects/observability/metrics-and-analytics/)
can change the billable total. Use provider billing for actual charges.
Exit 2 flags actual or projected use of at least 80 percent, recent 429 or
503 responses, runtime limits or internal failures. Exit 1 means the
measurement was unavailable. Do not substitute zero for missing analytics.

To distinguish new mail, reads, challenges and presence traffic, compare
these totals with the [bounded operation samples](../ARCHITECTURE.md#operational-logging-and-diagnostic-exports).
The Worker counts completed handler calls, including internal calls.
Socket counts and response classes overlap the action counts. Native retries
are measured at the initiating relay. A second deposit alone cannot identify
a retry or distinguish a receipt from another encrypted event.

### Connect a native office to an approved public mailbox

A dedicated LAN office can own public mailbox import in its native process.
Supply `--office-upstream /private/path/upstream.json` with its current
`--post-office` settings. The JSON file contains the upstream HTTPS `url`,
the pinned office signing `key`, the `account` root public key and the
exact federated `mailbox` ID. Keys and mailbox IDs are lowercase hex strings.
Set `ca_der` to the path of a trusted private DER certificate when the
origin uses a private CA. This scopes TLS trust for both HTTPS and WSS.
The LAN office's signing public key requires a bridge grant for the selected
account and mailbox on each upstream office.

For managed LAN HTTPS installations, list the same settings files in
`identity.lan-office/config.json` using
`"upstreams": ["upstream-public.json"]`. Keep each file beside that config.
Use names starting with `upstream-` and ending with `.json` without paths.
The service loads these routes after attaching the LAN listener. Restart
it after updating grants or routes. CLI and profile routes share one limit.

For an office that requires an existing local HTTP proxy, set
`loopback_proxy_port` to its nonzero port in that upstream file. HTTPS and
WSS use CONNECT through 127.0.0.1 with the original office TLS identity
and signing pin. There is no direct fallback on proxy failure. Other
routes keep their own transport settings.

Repeat `--office-upstream` with separate files for up to six routes.
Distinct offices require distinct pins and HTTPS origins. Different accounts
using discovery may share the same canonical origin and pinned key with
identical CA and proxy settings. Give each its own grants, settings and
inventory. Enable `federate_presence` on at most one of these routes.
A live directory stream cannot transport a different account's mail.
See the [proposed federation policy](../architecture/shared-client-office-architecture.md#proposed-authorization-for-federated-delivery)
for the longer-term alternative to account bridges. Fixed routes may
publish the same local mailbox to several offices for one account. An import
from any office is excluded from every enabled export of that mailbox in
the custody transaction. Later activations exclude existing mail. Each
office retries and resumes independently of argument order. Account discovery can use independent pinned offices for the same account.
Do not mix fixed, transit and account discovery for the same principal.
Invalid configuration prevents startup.

The native connector opens an authenticated outbound WSS session and reads
signed pages on startup, reconnect and mail notifications. It imports only
valid opaque envelopes into the leased LAN relay store. A native profile
checkpoint records the last locally committed upstream cursor for the exact
pinned office, account and mailbox. Interrupting a read or failing custody
leaves the cursor available for retry. Revocation closes the session, and a
denied connector parks until the relay restarts with operator-approved access.
Local LAN service continues during the connector's bounded retry backoff.
A configured scope keeps one socket and one page in flight. Idle traffic
consists of an application heartbeat, with reconciliation driven by mail
notifications and reconnects. A blocked WSS upgrade triggers an HTTPS
catch-up under the same bounded reconnect schedule. The leased profile
retains up to 512 scoped import checkpoints.

Set `"publish": true` to authorize publication for that fixed mailbox.
On first enablement the relay records its local cursor and the retained
envelope IDs in one transaction. These historical IDs stay local even if
they receive a later ordinal. Imports and their echo exclusions commit
with the inbound cursor. For new local mail, one bounded page at a time
is driven by local commits. Mail requests use one authenticated WSS
exchange at a time. Signed HTTPS handles oversized requests, blocked
upgrades, and retry after socket loss. The outbound cursor advances after a receipt
signed by the pinned office or after skipping an excluded envelope.
A lost receipt results in resubmission of the same sealed envelope.
The leased profile caps outbound checkpoints at 512 scopes and retained
historical exclusion IDs at the relay event count limit.

Add `"start_on_phone": "<device public key>"` with publication enabled
to activate both directions through one approved phone. Start the LAN
office with `--bridge` and grant the embedded office identity bridge access and
the phone local presence access for the same account and mailbox. The
native LAN presence verifier checks the phone's signed, unexpired lease
before the relay commits activation and its historical export boundary.
Reconnect and restart resume that activation. Later foreground leases
renew directory presence through a scoped WSS hint. The connector checks
for the latest lease during signed HTTPS recovery. A locally revoked
phone or bridge loses connector authority while the LAN office stays available.

Run the [native upstream acceptance](../../scripts/validation/pwa-office-upstream.mjs)
with a current test binary and Worker bundle to verify WSS notification,
historical exclusions, restart after a lost custody receipt, HTTPS fallback
and revocation against an empty native profile. Set
`PWA_TEST_UPSTREAM_PHONE=1` to verify the signed phone gate against the
same two hosts.

### Forward new mail through a trusted network

An operator can enable transit at a public Worker or the single-process HTTPS
office. Set `TRANSIT_NETWORK` to an independent network ID followed by one to
four member office verification keys, separated by commas. The ID is
`4d544e31` followed by 28 random bytes in lowercase hex. Keep it stable for the
life of that trust authority. Provision a new ID when the authority changes.
All IDs must be distinct from each other and the admitted account keys.
A malformed binding disables transit. A self-hosted process rejects an invalid
binding at startup. Membership grants neither directory publishing nor account
access. Replace the member list to withdraw a key. Reload affected connectors
after changing membership. Offices already holding ciphertext can retain it
until their own expiry.

The office combines `ACCOUNT_KEYS` and valid `DIRECT_ACCOUNTS` entries,
counting a shared key once. Keep the union at eight or fewer. If the direct
extension would exceed eight, the legacy partitions retain forwarding and
direct-only accounts retain direct delivery but cannot configure forwarding.
The office never advertises a forwarding policy for a partition the member
cannot query. Admission alone grants no device or member access. A valid
account grant, device proof and current forwarding consent are still required.

On each member, add one upstream with `network` instead of `account`, the
same pinned `url`, `key`, CA and optional loopback proxy as the service, and
both `discover` and `publish` set to true. Omit `mailbox`, `start_on_phone`
and `federate_presence`. This consumes one of the six connector slots. Keep
the existing account connectors while older clients depend on them. A
network connector rejects account inventories and device denials. It has no
local account grant, private directory, presence or revocation authority.

On a certified PWA device, open **Connection settings → Automatic forwarding**.
The default starts off. A certified device with current account access can
sign an account default at this office for the named network. Existing and
future certified devices inherit it unless they have an explicit choice.
Earlier device settings remain explicit, including off. A device can keep
its current choice independently without switching it first. Choose **Follow
account** to resume inheritance. The action shows the resulting state before
you confirm. A scoped grant or bridge cannot set the
default. Independent office authorities keep independent choices. The
phone selects the authority by pinned office and origin. Switching offices
invalidates the previous visit before drawing controls for the new one.

The account partition resolves the effective scope at admission. Opening
the panel and confirming a change each read it with a fresh device proof.
No local preference cache or background poll participates. The signed
directory packet uses `transit: 1` for reads and legacy device edits.
Version 2 binds the network, desired boolean, scope (`account`, `device` or
`follow`) and both account and device revisions. A stale change returns 409.
An account change invalidates inherited routes and outstanding device proofs.
Resuming inheritance with the same audience preserves only the current
eligible generation. Revoking the default's signer suspends that default.
Withdrawing account access closes all routes. A connected subscriber
confirms a current inventory connection only.

The public office retains a single copy of the envelope. A fresh certified
deposit commits its eligibility and a coalesced notification ticket in the
same SQLite transaction. A signed foreground lease can activate a return
route. Retries reuse the existing ID and expiry without creating eligibility.
The network object authenticates a member's challenge for the exact
operation. It projects opaque mailbox IDs across at most eight admitted
partitions. Both endpoints of a conversation can authorize the same ID.
Advertise it once. For reads, each partition returns just its current eligible
prefix, at most eight envelopes or 64 KiB. The network writer orders the
prefixes round-robin and returns at most one such page. It keeps only
(mailbox, source, local cursor, original deadline) at an increasing SQLite
position. An indexed position never grants access. Recheck live eligibility
for every read. A concurrent change to the same mailbox retries once before
a temporary failure. Reclaim positions through the existing expiry alarm.

Network cursors begin above 2^42. A legacy account cursor below that boundary
replays retained eligible events once on upgrade. Native ingress deduplicates
by event ID. No account identifier leaves the network writer. A fresh reverse
write needs one current owner. With multiple owners only an exact echo of
one eligible envelope may return its existing receipt, without extending
its lifetime or writing another copy. Reject unaddressed new writes in that
case. Each partition gets an equal integer share of 256 routes. Exhaustion
rejects a new scoped deposit with 507. Reads join the current policy
generation, unexpired lease and original custody row.
Reverse submissions use the same envelope verifier, quotas, device hints and
custody receipt as other deposits. Only a verified recipient proof advances
delivery. A withdrawal fences new reads even if a client misses the wake.

Use the established WebSocket, local commit watch and HTTPS recovery loop.
An immediate hint targets one route. A lost hint has one durable retry ticket
per account, armed before commit and reconciled after 30 seconds. If
another deposit commits while a ticket is outstanding, send one
`changed/<mailbox>` to directional transit readers. The writer refreshes
membership, reconciles the inventory and prioritizes that mailbox if still
authorized. Older readers and older network partitions retain `changed`.
A single unambiguous deposit still sends `mail/<mailbox>` to directional
readers. A reconnect
reconciles the retained projection. No second custody queue or idle client
poll is needed. Test with `PWA_TEST_UPSTREAM_DISCOVER=1 PWA_TEST_TRANSIT=1
node scripts/validation/pwa-office-upstream.mjs` and the public custody suite.
Keep the original v1 snapshot format. Network consent and projections are
local to the authority and require a new opt-in after a v1 migration. This
does not replace the legacy account bridges.

#### Retain the earliest custody deadline

Upgrade the public service before its connectors. Existing callers can
keep the original read and deposit formats. An upgraded connector signs
`page-v2:<cursor>` with `lifetime: 1` on reads. Each returned row includes the
office's existing custody signature over principal, mailbox, event ID,
cursor and absolute Unix milliseconds of expiry. Check the pinned signature,
expiry and envelope before advancing the matching ingress checkpoint. A
missing proof or unsupported server stops this exchange. Do not retry as
an unqualified read. An upgraded bridge signs
`until-v1:<expires>:<wire SHA-256>` on deposits and supplies `expires` in
milliseconds. Verify that the returned receipt does not extend it.

The receiver applies the earlier of its own limit and the signed deadline.
A live duplicate keeps its cursor and can only shorten retention. The public
limit remains seven days per event. Native v3 retains one origin per mailbox.
Round down to seconds and subtract the existing native horizon to encode
that deadline. An earlier origin shortens the whole mailbox, including later
arrivals in that generation. A round trip drops at most the original
subsecond fraction when no shorter local limit applies. Expired requests
cannot start a fresh lease. This does not rewrite pre-upgrade copies or
recall data already exported to a disconnected office.

### Discover account mailboxes from a native office

Set `"discover": true` instead of `mailbox` in the upstream settings.
Grant the LAN office identity `account-bridge` access on both offices. The
LAN office also needs an `account` grant and a `revocation-source` pin for
the selected public office. Set `publish` and optionally `start_on_phone`
to apply the same activation policy independently to each discovered
mailbox.

To trust a second office for the same account, add
`"additional":["<second office signing key>"]` to the existing
`revocation-source` rule. Keep the original `key`. Use a single rule with
unique pins. Every discovery route requires an explicit pin. Each inventory
can convey only its own signed exclusions. A valid exclusion from either
source denies the device on this LAN office across restarts. Independent
public offices still require separate revocation. The account bridge can
exchange authorized mailbox contents independently of device-level transit
consent. Grant it only to a trusted LAN identity. Use a separate directory
principal for presence and a network principal for transit.

Each native connector owns one authenticated account WSS session. It refreshes
the pinned inventory at startup, on directory changes and on reconnect. The
same session carries separately signed read and deposit requests for the
discovered mailboxes. Both public hosts check the account bridge grant and the active mailbox
route before reading or depositing mail. The native public host accepts a signed bridge subscription at
`/v1/wake` without a browser Origin header. Account sessions receive
mailbox-specific route, mail and presence notices. An exact bridge
subscribes to its own mailbox. A replacement retires the prior sender.
Each queue holds at most 16 notices. Exhausting the queue retires the
sender and the connector reconciles on reconnect. Signed HTTPS requests
remain available while the socket is unavailable. One request occupies the
session at a time. On a lost reply, the connector retires the socket and
retries the original envelope ID over HTTPS with a fresh proof.
LAN commits wake the existing scoped mailbox watch. Between each presence,
import or export turn the writer handles new work and rechecks authority.
Pushed reads and directed arrivals share expedited turns. A separate scan
cursor guarantees progress for reconciliation. Phone lease hints schedule presence renewal for that
mailbox when the LAN bridge directory is enabled. A failed WSS upgrade uses
HTTPS inventory and catch-up under a 30-second reconciliation deadline.
While disconnected, failed inventory waits five, ten, twenty and then at
most thirty seconds between attempts. A link transition or discovery hint
wakes the writer immediately. A successful inventory resets the backoff.
This does not change the per-mailbox retry deadline. The connector paces account challenges
at least 1.1 seconds apart and parks between work, notices and deadlines.

The public inventory bounds active membership at 256 mailboxes. An absent
route pauses transfers and retains its cursors through a relay retention
window. The leased profile bounds active and absent membership at 512.
Signed device denials use the same persistent owner as the LAN HTTP
endpoint. Run the [native upstream acceptance](../../scripts/validation/pwa-office-upstream.mjs)
with `PWA_TEST_UPSTREAM_DISCOVER=1` to exercise three LAN profiles
and a local Worker instance. Repeat with `PWA_TEST_NATIVE_PUBLIC=1` to
serve the same traffic from a third native profile over the private TLS
fixture. Add `PWA_TEST_UPSTREAM_PHONE=1` to gate initial publication on
signed phone activity. Both variants check cross-bridge delivery, recovery
over HTTPS, lost receipts and durable revocation. A deposit from an
exact-mailbox bridge wakes account subscribers only while that mailbox
has an active route. It does not renew the route.

### Exchange custody with a native office

For deployment, configure the [native mailbox connector](#connect-a-native-office-to-an-approved-public-mailbox).
The following JSON belongs to the standalone development adapter. Its
process initiates both HTTPS connections to the native and public offices.
Set `"presence": true` in its configuration for directory exchange. Only the test harness runs this watcher.
The phone signs a 15-second expiry. Restart, expiry or revocation drops the
volatile introduction. The bridge still transfers mail if presence fails.
Create a separate key with `office-cli.mjs keygen`,
and grant its public key the bridge role for the same account and mailbox at
both ends. A bridge cannot derive the inner message keys. Use this local JSON
configuration, with paths relative to the configuration file:

```json
{
  "keyFile": "bridge-key.json",
  "cursorFile": "bridge-progress.json",
  "account": "<account signing public key>",
  "mailbox": "<federated mailbox ID>",
  "local": { "url": "https://lan-office.example", "key": "<native office signing public key>" },
  "remote": { "url": "https://public-office.example", "key": "<public office signing public key>" }
}
```

For a new route that must exclude existing LAN mail, set `"presence": true`
and `"startOnPhone": "<approved phone Ed25519 public key in hex>"`. Use a
fresh cursor file, grant that phone and the bridge only the intended mailbox,
and leave delegated admission disabled. The bridge waits for the LAN office
to verify a live signed lease from that phone through the public office.
The bridge checkpoints that decision before returning directory results,
so a lost response does not require a second lease after restart.
It then advances past pre-existing local envelopes without exporting them,
in batches of up to 32. The private cursor retains their IDs for this route
(up to the native retention bound plus compaction slack, 105,000 IDs).
Readmission at a later ordinal cannot make them eligible for export.
A durable checkpoint enables both directions for
subsequent mail, including after restarts. This is a one-time activation.
Hiding the phone app stops renewals and leaves the bridge active. Stop the bridge and revoke its grants to end forwarding.
Without this option the operator requests the entire retained backlog.

### Authorized foreground availability

An account office can advertise `availability: 1` on a phone challenge.
Use the signed directory transport with an explicit availability packet.
A legacy mailbox grant is insufficient. An account office advertising
`participant: 1` supports version 2. When directory participation is enabled
on an approved account office, a certified device signs its own interests
using verified roster account IDs. Its certificate and device signature
bind a rotating reference and the public participation rights (`dps`).
The phone can rotate the references with the desktop disconnected.
This does not authorize contact writes, disclose a nickname or change the
account's private grants. For two participating phones the publisher must
also include the viewer. Denied requests and network timeouts never trigger
a downgrade.

On a legacy host without this capability the paired desktop seals a separate
account-signed permit to the phone for each eligible contact. Only verified
history or explicit permission qualifies. Exclusions, personal restrictions
and invisible mode take precedence at issuance. The grant binds the device,
phone grant revision, rotating audience reference, expiry and rights
(`p` to publish and `s` to subscribe). References rotate in twelve-hour
buckets. Permissions end after 12 to 24 hours. A fresh desktop projection
is needed to extend that interval. The office can correlate references with
admitted accounts. Never include names, remarks, avatars or LAN endpoints.

The phone signs one session and sequence per turn with a deadline at most
15 seconds away. Both hosts check the current account and device admission.
Only return a proof with a reciprocal publishing permit for the authenticated
viewer. Return at most one live device per account with the original expiry.
Neither this exchange nor its fallback may change the selected chat or a
delivery route. Stop renewals on suspension. A missing result leaves
coverage unknown. Drop the in-memory registrations on restart and reclaim
expired entries on the next read or publication. A device revocation
invalidates that publisher independently of its siblings.

The current pilot sends up to 64 interests with the active chat and visible
rows first. A public office with a pinned directory can advertise
`participantStream: 1` to a certified account viewer. The PWA uses the
existing authenticated mailbox socket. Its signed presence packet carries
a version 2 participant lease and the full signed audience on first use or
replacement. Only the same device, session, generation, deadline and ordered
watch tags may reuse live grants. Strip the extension before exposing the
original lease to a LAN bridge. Other clients retain the separate exchange.

The carrier installs the subscription and takes its first snapshot in one
turn. Keep at most 64 volatile viewers, each with up to 64 interests and no
mailbox or credential. A new signed device announcement wakes matching
viewers through their account writer with at most four concurrent calls per
change. Recheck the socket, device, role and deadline before dispatch.
Renewals carry a version and send only changed entries or updated original
deadlines. A deadline needs the corresponding signed announcement on the
phone. The phone verifies every received announcement, including a reused
one, before presentation. A missed version, new socket, lost volatile state
or changed audience requires a fresh snapshot. If the office cannot resume
the verified audience, repair it with the independent signed exchange.
Suspension stops renewal. Never promote a missing match to an offline fact.

A version 2 viewer that verifies public announcements can sign
`preferAnnouncements: true` in its availability packet. The JS office
consults the existing directory populated by signed registration and
federation changes. Skip a reciprocal lookup only for an exact account in
the returned, verified public page whose original deadline extends beyond
the next seven-second turn. No negative result is cached. Recheck viewer
authority after the directory call and before returning. Missing, truncated
or expiring observations and unavailable carriers still use the independent
account lookup. Other viewers retain the parallel proof path. For reciprocal
phone proofs the Worker can contact at
most 64 admitted account owners per turn, four at a time. The native host
bounds retained registrations to 64 per account and 4,096 per process.
Existing bridge introductions remain available for native desktops. Verify
both paths with the [three-device fixture](../../scripts/validation/pwa-availability.mjs)
and the [office integration](../../scripts/validation/pwa-native-office-fixture.mjs).

#### Public discovery through a LAN office

A LAN office can match a signed watch against its existing live public
federation directory. Keep the legacy signed announcement and primary
target response intact. The phone verifies each returned signature,
certificate, membership and original lifetime before showing a match.

For independent public discovery, set the Worker's `DIRECTORY_BRIDGES`
to the inventory account public key followed by one to four pinned LAN
office public keys, comma-separated in lowercase hex. Each participating
office needs the existing inventory bridge and revocation source for that
account. Leave the binding unset to disable cross-account forwarding.

Enable `"federate_presence": true` in each participating native upstream
file alongside `"discover": true` and `"publish": true`. This requires an
ungated connector and the federation directory. Roll out the Worker first,
then each native binary and its setting together. Older native binaries
reject unknown settings. Remove the field before starting one. This opt-in
shares the public device name, keys, certificate, advertised port and signed
announcement of each publicly discoverable participant with the selected
operator and its participating offices. It never exports a LAN scan,
origin route, local address, conversation, nickname or private roster.

The authenticated inventory socket negotiates directory version 3. A
connection or change in the existing federation directory triggers a
bounded exchange of public announcements. Only the signed control request
from a pinned online office can publish or pull pages. The public office
checks device and certificate signatures and merges by device while
preserving source attribution and the original expiry. Other pinned offices
receive a change hint and merge the public page through the same native
directory. An imported record cannot renew itself by circulating. Removal
of a source invalidates its copies at the public office. Already delivered
observations expire at the original deadline.

The public office also originates announcements. An account-authorized
device can send its ordinary signed registration and signed public watch.
The account owner verifies the lease, watch and writer, and forwards only
the certified announcement and original deadline to the shared directory.
An ordinary private lease, reciprocal availability proof or mailbox grant
alone cannot publish a public announcement. Public registration and
subscription are independent. Revoking a device retires its registration.
An unavailable carrier cannot invalidate a committed mailbox operation.

A certified, admitted phone uses its existing signed version 2 interests
to read matching devices directly from the public office. No individual
phone grant or authorized mailbox on any LAN office is required. Both the
public office and phone check expiry. A missing match leaves the contact
unknown. The optional `coverage` reports `federated` for a confirmed
exchange or a matching live record and `syncing` during initial connection.
A deployment without active version 3 publishers or matching records can
still answer via the version 2 request path. That path forwards signed
interests to older pinned connectors, requires an admitted viewer there,
and distinguishes pending, answered, disconnected, disabled and unavailable
lookups. Neither protocol confers mail rights.

Exercise independent carrier and viewer accounts with
`PWA_TEST_UPSTREAM_DISCOVER=1 node scripts/validation/pwa-office-upstream.mjs`.
Check the upload and second office download before any viewer lookup, a
first-turn match, a public-only device visible at both LAN offices,
denied local access, tamper and revocation. Repeat with
`PWA_TEST_LEGACY_DIRECTORY=1` to exercise the old query path.

### Phone directory replicas

An unlocked phone may renew a signed 15-second lease while viewing contacts,
settings or the inbox. Count network time toward the seven-second renewal interval and keep at least one second between turns. A foreground read reuses a recent introduction. Stop on hide. Keep the device proof separate from the
optional account lookup hint and verify the returned device certificate.
A relay may return a sibling of the contact for presence only.

Offices advertising `directory: 1` accept a signed `directory` action using
the existing challenge and SHA-256 packet digest. Require a phone grant.
An authenticated phone supplies a revision and optionally an opaque body.
Return data only for a newer revision. A complete replacement covers removals.
With a confirmed account grant, locate the replica using the mailbox derived
from the phone and its certified pairing computer, regardless of the selected
chat. Neither an open conversation nor a reachable computer is required.
When both the local copy and that slot are empty, a previously used chat can
supply a legacy replica. A mailbox-only grant stays within its original scope.
Store one value per account, device and mailbox, up to 64 scopes and 120 KiB
each. A LAN office uses a volatile cache. Both public hosts retain sealed
copies until replacement, device revocation or account shutdown.
The paired phone owns the encryption key. Bind ciphertext to the account,
certificate and revision. Restoring a copy requires the original phone store.
Independently enrolled phones share the desktop's verified roster. They do
not share installation keys. A desktop roster notification or an online
recovery in an open chat uses the same verified snapshot as Contacts.
Coalesce notifications during the existing refresh window and keep at most
one pending follow-up per active chat. Preserve the recipient keys and draft.
Only a changed snapshot triggers replica publication from an open chat.
A directory notification alone must not trigger a message pull.
Recheck connectivity before each replica request, including after a challenge
and while a backup route is being saved. An offline transition stops new
requests without discarding the saved route or the verified local directory.

The paired computer supplies verified contact identities and its local
projection of signed account avatars. Select one certified device per account,
preferring live devices. A retained signed identity and a positive history
record can represent an offline contact even after its network route expires.
The desktop applies its local hidden and deleted contact policy before
pagination. A failed policy read rejects the lookup. A local recent chat
alone does not place a person in Contacts. Each desktop contact list row requires
a gateway signature over the challenge nonce, device, online state and
avatar fields, including when no image is available. Reject a missing proof
or a modified projection. Skip known revisions, cap the avatar
response at 256 KiB and omit images outside the encrypted replica budget.
No office learns the contact list. No background contact polling is required.

A mailbox read signs `page-v1:<after>` with a fresh challenge. Every office
returns `items` and `more`. A page carries up to eight envelopes and
64 KiB of binary wire data before hex encoding. The server checks at most nine
rows, including the lookahead used for `more`. A phone pass still processes at
most eight envelopes. Verify and checkpoint each item in order. If a later
item fails, resume from the last committed cursor. Display the first saved
reply before awaiting the receipt upload. The durable pending receipt
remains eligible for retry even if that upload fails.

### Foreground phone notifications

The connection panel tracks live sockets separately from request results.
A replaced or idle socket does not establish a network failure. A heartbeat
after a failed request shows both facts. It cannot clear a grant denial.
**Manage → Check connection** verifies the pinned identity and reads one
authorized page without changing preferences, advancing a cursor or
enabling forwarding. A successful request clears the prior failure.

The unlocked foreground application uses independent limits of four desktop
and four office WSS connections. LAN and public offices share the office
pool. Keep all approved routes eligible. The signed suggestion list still
carries up to eight configured and eight discovered offices per response.
When more than four offices are eligible, a foreground pong can exchange
one watch for the next waiting office at most once per 30 seconds. Keep
the active route and pending repairs. Prefer a verified, unexpired recipient
announcement for the current mailbox, then an available forwarding network.
An explicit negative forwarding hint ranks below unknown support. Use
smoothed latency, variation, time per accepted message and failure cost
within that tier. Account queue recovery ignores the visible chat's peer.
The standalone service can report an optional `forwarding` boolean during
presence renewal using device consent and a local inventory socket. It
confers no permission and supplies no proof of recipient delivery. Older
services can omit this field. A newly
connected watch triggers the normal authenticated catch-up read. A saved
address needs consent and a successful account read through **Manage →
Verify access and connect** to join account-wide routing. Per-conversation
grants stay scoped. A queued message keeps its own set of at most sixteen
approved keys. Changing preferences cannot extend that grant. A failed slot
rotates through remaining approved offices or certified computers in its own
pool at the existing reconnect deadline. An HTTPS-only node yields its
socket slot immediately. During foreground chat checks, read at most one
waiting HTTPS-only office every 30 seconds after live hints drain.
Changing the active office can
promote a waiting endpoint. Prefer the current desktop
unless another ready connection improves its latency and failure score by
more than 75 ms. See [phone enrollment](../decisions.md#one-phone-enrollment-across-same-account-desktops).
Changing the sending route does not tear down healthy listeners.
Hide, account replacement and offline transitions retire them. The desktop
signs its challenge. The enrolled phone signs `mesh-talk-browser-events-v1`
with the gateway key and single-use nonce. Desktop UI revisions and roster
changes invalidate history and directory views. Authorization is rechecked
before publication. LAN offices compare scoped indexed mailbox watch tokens
after coalescing commits for 150 ms. Unrelated writes never wake the phone.

A desktop subscription can opt in with `/v1/events?fresh=1`. On unchanged
roster observations the gateway may send `fresh/<expiry>/<signature>`.
Sign the UTF-8 lines `mesh-talk-phone-fresh-v1`, lowercase subscription
nonce hex and Unix expiry in seconds, joined by LF without a trailing LF.
Only the selected authenticated desktop can renew its previously verified
online subset. Cap each observation at ten seconds. A directory change,
subscription replacement or suspension invalidates the projection, including
any verification still in flight. A pulse carries no contact data and grants
no access. Older peers continue to exchange `directory` invalidations.

The device owns a foreground session for each approved office identity and
HTTPS origin. Selecting a contact with local history from a verified roster
can open the editor and transcript without resolving that contact again.
New live selections still check the desktop. Each submission and retrieval
uses the selected recipient's certified keys and existing authorization checks.

When the whole renewal batch has account presence grants, use the certified
source mailbox on the list and in a desktop chat with a verified roster
contact. The account subscription remains the viewer in both cases. Use
signed participant observations to update contacts. A source device's
lease cannot make the last contact appear online. Keep the private target
for a chat using an office, a peer outside the roster, mixed grants or a
missing certified source. The existing socket still has to cover the exact
request mailbox. Keep one renewal deadline across list and chat transitions
that keep the same binding, target and eligible offices. A short return to a
verified desktop list reuses that subscription's directory. A warm chat
paints stored history immediately and allows 500 ms before a speculative
read. New hints, explicit refreshes and unfinished sends retain their own
admission and retry rules.

Keep the signed handshake scopes separate from the desired recent chats.
Reuse a public account inbox across chats and a native inbox for mailboxes
in its transmitted watch set. Rebuild for a changed native watch generation,
an uncovered mailbox or a call needing an explicit scope. A delayed hint for
a previous primary still identifies that mailbox after it leaves the recent
set. Resolve the hint through the account index. A failed slot retains its
deadline and signs the latest desired scopes on retry. Older offices retain
their bounded explicit subscriptions.

An HTTP challenge refused with 429 may return `Retry-After: 5`. The phone
defers directory and presence challenges for the same device, account and
office for the advertised 1–60 seconds, defaulting to five for socket replies
and missing or invalid delays. Limit the in-memory deadlines to sixteen.
Receipt and message requests remain eligible. LAN preflight results can be
cached for 600 seconds. The origin and proof checks on each request still apply.

An office advertises `events: 1` for a signed `/v1/events` upgrade. Check the
configured PWA origin and a fresh proof for each mailbox. Keep the proof
in the second WebSocket subprotocol and exclude it from logs. With `multi: 1`,
the primary proof can include `also`, an array of up to two independently
signed proofs for distinct mailboxes of the same device and account.
This compatibility mode covers recently opened chats with matching office
consent. A greeting triggers catch-up. Its hints are `changed`, `changed/1`
and `changed/2`, referring to subscription order.

A certified phone with account access can negotiate an inbox on the same
socket. The public JavaScript hosts advertise `inbox: 1`. The signed events
packet `{"subscribe":true,"inbox":1}` requests hints across the account.
After the greeting, resume from at most 256 retained mailbox heads, newest
first. Compare each hinted cursor with the local checkpoint before fetching.
The checkpoint also owns any outstanding delivery receipt for this office.
Even at an unchanged head, submit that receipt and verify its signed custody
before clearing it. Skip the page read. Show the first committed incoming
message in the list or open chat before waiting for the upload.
A committed deposit wakes other eligible devices. Exclude the primary scope
which already has its own notifications. Recheck the writer role on publish.

A certified account phone can also negotiate `inboxPush: 1` by signing
`{"subscribe":true,"inbox":1,"push":1}`. On a new committed deposit the
public owner rechecks the device's current role and excludes the sender.
It sends a `push` object with mailbox, predecessor (`after`), cursor, ID,
expiry and hex ciphertext for envelopes up to 16 KiB. Larger envelopes
use the ordinary hint. Account-global cursor numbers can have gaps
within a mailbox. Compare the actual preceding retained mailbox cursor
to the local durable cursor. Use the pushed item only on an exact live
session, office, account, device, scope and cursor match. Keep at most
eight encrypted items in memory per session. Ordinary envelope and
reply verification and the atomic inbox commit are unchanged. Resume
with authenticated paging on mismatch, loss or reconnect. The legacy
subscription remains hint-only.

Native offices advertise `inbox: 2` for account grants. The signed packet
contains `inbox-v1/` and the unpadded base64url concatenation of up to 63
distinct 28-byte MTF3 suffixes from the verified directory. Together with
the primary scope this fits one 4096-byte upgrade proof and the indexed
legacy 64-mailbox watch budget. With `inboxFrame: true`, larger sets use
`inbox-v2/` and a SHA-256 digest in the signed upgrade. Send the concatenated
suffixes (at most 2048) as the first binary frame within five seconds. Verify
the digest and scope before subscribing. Read the index in batches of 64.
The desktop returns up to 64 contacts per page. Both sides bind the account
cursor to the request. The desktop signs the nonce, current and next cursors
and ordered device IDs. A phone rejects incomplete paginated refreshes and
retains its last verified cache if the list exceeds 2048 entries.
The relay can correlate these opaque IDs with one
device. It receives no names, contact keys or avatar data. This extends the
wake set only. A socket RPC outside its original scope still fails. Both
modes send `inbox/<mailbox>` with an optional decimal cursor suffix.
The browser maps hints locally, coalesces work per source and mailbox, and
uses the existing authenticated read and commit path. Unknown IDs cannot
create contacts. A missing or stale directory can delay a match.

The account queue resumes on startup, visibility and network recovery and
when returning to the inbox. Discover destinations from the sealed intents
in the bounded outbox even if the last-recipient preference is missing.
The open chat retains its retry owner. Preserve manual pauses, live custody
and route pins. Verify these paths with the enrollment fixture and the
public custody suite against the native binary. Neither socket state
nor a hint proves delivery. Maintain an independent cursor per office and
checkpoint a pending receipt with its originating office before upload.

Office endpoints use `mt-mail-v2`. The bridge subscribes to `/v1/wake`
without a browser Origin and reuses the connection only for its exact
remote mailbox. An account bridge looks up inventory with the exact signed
`{"discover":true}` packet on the control mailbox.
Each lookup consumes a new nonce. HTTPS and WSS return the same signed
revocation notices. Inventory hints grant no read or deposit access.
Account-mode reads and deposits use the authenticated inventory socket
with separate mailbox proofs. HTTPS handles recovery, local watches and
presence exchange without a negotiated connection.
The desktop gateway still uses receive-only `mt-wake-v1` for its UI
invalidation notifications. The reverse proxy forwards the subprotocol for
the endpoint it fronts. First contact uses HTTPS for identity and a fresh nonce. Each
nonce is valid for the issuing account, device and mailbox for at most 30 seconds.
Both public hosts allow 16 outstanding proofs per exact scope and 128 per
account. Each account admits 256 distinct devices per UTC minute and charges
up to 60 authorized challenge attempts per device in that window, including
attempts rejected for outstanding proof capacity. A successful use releases
the proof slot without refunding an attempt. A different scope cannot spend
the proof. The native process also bounds aggregate state across accounts
at 256 live proofs and 4,096 rate entries. Expired entries are reclaimed on
demand without a background sweep. Native counters are process-local while
Worker counters live in the account object's SQLite store. The JS office
may charge up to four attempts at once for an authenticated socket, or
eight on an inventory socket after successful consumption of an inventory
proof in the same device window. All transports share the same remaining
device allowance in the active writer. Unused reservations are discarded on
eviction or invalidation, with at most seven attempts lost per affected
device each time. If a durable charge exists but the live slot is missing,
the first resumed inventory request charges just one attempt. A reservation grants no
operation or reusable nonce. The next minute starts with a fresh allowance.
The Worker and self-hosted JS service keep outstanding nonces only in
the active writer.
Recheck the current grant and consume a matching nonce synchronously in the
custody turn. Revocation or a change to the effective forwarding audience
invalidates the affected proofs. An interrupted exchange can require a fresh
challenge after eviction. A missing proof never permits a commit. On a cold
writer a recently active device with no new proof can receive a retryable
503 for that interruption, including on socket setup.

A signed identity response establishes the office key. Confirm mailbox
availability with an authorized operation. When the Worker detects provider
storage exhaustion it returns HTTP 503 with `Mesh-Talk-Unavailable: storage-quota`
and a `Retry-After` delay in seconds, capped at five minutes or the next UTC
day boundary, whichever comes first. Only approved origins can read the hint.
The browser and native mailbox clients defer network attempts for that pinned
endpoint. Reuse the existing retry and reconnect owners. A successful CORS
preflight may be reused for ten minutes. Each POST still checks the origin.

Choose alternatives only from the user's approved routes. A new phone
submission records the approved office keys for that peer when it is queued.
Until a custody receipt arrives, a temporary transport failure or HTTP 507
can move the same signed event to an office still approved in that set.
The foreground sender tries at most two alternatives per turn. If an office
has no live watch and a later candidate is authorized for this exact envelope,
share five seconds across its foreground HTTPS introduction and deposit.
Recheck the durable grants under the submission lock. Keep the ordinary
deadline for the final eligible route and for sibling history. Access denial,
an identity change or an invalid receipt stops the turn. Preserve per-office
progress and pending receipts. Two Workers under
one provider account can share the same quota failure. Independent offices
need their own identities, grants and storage. See
[offline transfer](#transfer-a-public-account-offline) for an identity move.

A mailbox socket can carry a JSON request with a positive integer
`id`, an `action` of `read` or `deposit` and the same signed `body` as HTTPS.
Correlate the reply by ID and pass its status and value through the same page
and signed custody checks. Hints and heartbeats can interleave with replies.
With `phoneSocket: 1` in the challenge, a LAN or public office accepts signed
`directory` and `presence` operations on an idle phone socket for that exact
account, device and subscribed mailbox. A bridge has no such access. Use
HTTPS when the socket is unavailable, busy or outside scope. On a negotiated
connection a signed presence renewal and its companion availability query
for the same mailbox may wait one frame for each other. Release that slot
on reply or cancellation. Recheck the current session and caller guard
before dispatch. Preserve the caller deadline and never resend an in-flight
request on a lost reply.

When the subscription challenge advertises `socketProof: 1`, the session
can carry a `challenge` frame with the same account, device, mailbox and
optional certificate, plus a fresh 32-byte hex `client`. Verify the returned
`signature` using the existing office identity check on that client value
before signing with the returned nonce. The frame spends the same rate
budget and the protected operation still requires its own proof. Pin the
capability to the connection that negotiated it. Initial contact, a legacy
connection or an unmatched phone scope uses the HTTPS identity check before
sending any scope to that endpoint.

The phone must already have that mailbox on its session. An authenticated
inventory connection can also request challenges in its authorized account
partition. A negotiated `directory-v3` inventory session can transfer signed
broadcast pages through `presence-bridge` on its control mailbox. Recheck
the pinned publisher, account and current grant for every exchange. A stale
signature, rejected scope or lost frame ends the attempt.

An inventory challenge advertising `bridgePresence: 1` also allows signed
`presence-bridge` reads and lease results on active account mailboxes.
The bridge learns this capability separately on each connection. A missing
advertisement permits HTTPS before submitting the protected request. The
office checks the current bridge role, exact mailbox, live route and fresh
proof. A network transit socket has no access to these leases.

When the challenge advertises `live: 1`, the shared client adapter can use
`liveRequest` on a phone socket. Both devices must already share an authorized
account, mailbox and fresh 32-byte visit ID. First register a receiver for the
exact peer, then send a single sealed frame of at most 48 KiB. Both operations
sign the full packet with a fresh office challenge. The receiver independently
verifies the sender signature, visit, destination and deadline. The call owner
must supply the visit ID, seal and decrypt the frame and check user consent.
The adapter alone does not initiate calls or enable remote input.

Until the office acknowledges a live request, cancellation closes that socket
and rejects its pending operation. After acknowledgment, cancellation removes
only the local receive permit. Keep the shared mailbox socket available.
A replacement socket retires its predecessor and pending request without
scheduling a reconnect for the displaced owner. Recheck the
socket, visit and cancellation signal after signature verification, including
on failure. A late result cannot deliver to a retired receiver or close a
new session.

For PWA audio, each device generates its own 32-byte receive visit. The
recipient selects **Allow a call for up to 20 seconds** and signs a `listen: "offer"`
permit. When the exact peer registers `listen: "answer"` on the same account
and mailbox, return the recipient's signed offer permit in the reply. Reject
unmatched requests. Generic receive permits remain private. Verify the
returned peer signature, route, role and expiry before sending an offer.
A matching permit conveys no microphone or input authority.

Require a local ICE candidate. Direct mode waits for completed gathering.
A usable TURN candidate can be sent immediately. Mixed mode can send an
available direct path after two seconds if TURN gathering stalls. Seal a fresh
32-byte random nonce input
and the UTF-8 JSON array `["mt-call-v1", visit, kind, sdp, replyVisit]` with
the pair mailbox keys. The encrypted offer carries the caller's answer
visit. An answer uses `null` for the reply visit. Keep the length prefix
and plaintext within the 32 KiB padding bucket. Never submit this envelope
for custody. Apply one description after checking its marker, visit, kind,
single audio section, cancellation and wall-clock deadline.

The foreground session owns one peer connection and a 20-second setup
deadline. Request call audio only after both signed descriptions and the
WebRTC connection succeed. A separate local microphone test stops
its tracks immediately. Close on hangup, route or peer change, page hide,
socket loss or failed media. Stop late permission results without attaching
them. There is no background ringing.

Direct mode contacts no TURN provider. Relay approval permits one extra
`live` request with `turn: true` and a separate random visit on the same
authorized phone socket. The office signs the newline-separated domain
`mesh-talk-live-turn-v1`, challenge nonce, visit and exact ICE JSON string.
The client checks the pinned key, device fingerprint, expiry and TURN URLs
before configuring WebRTC. Only the requesting device receives this reply.
Keep coturn credentials in memory and never include them in an invitation.
The office handles signaling. A separate coturn service carries relay media.

Use the [site TURN configuration](#one-to-one-call-deployment) on a native
public office. For a Worker, set the secret binding `TURN_ISSUER_CONFIG` to
the same private JSON string. Include the phone device IDs in `allowed_devices`.
Both mailbox approval and TURN enrollment are required. Revocation prevents
new grants. Existing coturn credentials expire in 30 to 60 minutes. Closing
the dialog releases the connection and resets the next call to direct mode.

Each socket retains at most one permit for up to 20 seconds.
The browser requests 19 seconds to allow one second of clock skew without
extending the receiver’s limit. Office hibernation,
disconnection or revocation requires fresh authorization. No office polling,
durable signal queue, HTTPS submission or automatic retry is involved.
A forwarding response only confirms handoff to the target socket.

Allow one request in flight per socket and at most 128 KiB per request.
Bind the account, device and subscribed mailboxes to the connection and
recheck grants and nonce consumption on every operation. Reject other
operations, binary frames and cross-scope traffic. The native office serializes
operations in the socket task. The Worker and its local Node test adapter
reject overlapping requests and retain the subscription scope in socket
tags. The native office keeps the shared four-slot admission budget.
An idle matching session is optional. Use HTTPS for a busy or absent socket,
a different scope or a caller with a separate cancellation signal. On timeout
(15 seconds), loss or reset, reject the pending request and discard late
replies. Never repeat a possibly committed deposit at the transport layer.
The outbox owns retries. Preserve the original event ID, encrypted bytes and
recipient. The same ID can have custodians on more than one route after a
lost response. Recipient storage deduplicates that event. Legacy single-office
rows remain pinned unless the user selects the exact pending IDs and confirms
a currently approved backup of the original route. Desktop attempts, manual
pauses and recovery rows cannot use that exception. After custody, an explicit
transfer requires proof from the current owner.
Once the transfer pins a new office, an earlier office's receipt remains
historical evidence. It cannot suppress retries to the new office if the
transfer response is lost.
The local Node test adapter counts queued transport bytes before sending
each reply, hint or heartbeat. It drops a connection if the next frame would
take its queue beyond 512 KiB. Reconnect resumes from the committed cursor or
original pending envelope. The native gateway has a five-second send deadline.

Require the selected WSS subprotocol and initial heartbeat within ten
seconds of starting the proof. Ping after 30 seconds and accept one pong
within ten seconds. Check elapsed time before dispatching frames so a
delayed timeout cannot let a late reply renew the connection.
Reconnect with jittered exponential backoff capped near one minute.
Keep one cancellable LAN long poll when `watch: 1` is available and upgrades
fail. A healthy subscription retains a one-minute reconciliation check.
Desktop HTTPS reads can include a known history version. Reuse rows only
after verifying the sealed response against that version. Public offices limit phone sockets
to four per device and 32 per account. Native offices share four phone slots
with long polling. Background alerts require separate opt-in.

The conformance fixture exercises one watcher per configured mailbox
with a dedicated bridge key. Both offices must support
notifications. The public office accepts a single-use signed bridge proof
over WSS and sends only a change hint for new mail or signed phone presence.
A connection or reconnection also triggers catch-up. When the office
advertises `heartbeat-v1`, 25 seconds of silence triggers a transport ping.
A missing response after 10 seconds retires the connection and uses the
existing bounded reconnect backoff. The automatic pong does not wake the
mailbox, read messages or trigger catch-up. Revocation closes the
subscription. The LAN office subscribes before checking the indexed cursor,
holds one request per bridge grant for up to 20 seconds (four bridge slots
and four separate authenticated phone slots per listener), and coalesces
store changes over 200 ms. Quiet renewals stay local. One writer combines
pending changes, spaces rounds by at least 150 ms, admits at most 54 remote
operations per rolling minute per process and retries connection
failures with one to sixty seconds of backoff. Never share a cursor file
between writers.

The fixture also tests one-time transfers. Each round transfers up to
32 envelopes in each direction, verifies the target custody receipt, and saves
progress after each confirmed transfer. Lost responses retry the deterministic
outer ID. The public office allows 256 envelopes or 4 MiB per account, with
seven-day expiry. Its storage alarm reclaims expired rows. All office types
apply the [ciphertext eviction rule](#ciphertext-eviction).

## One-to-one call deployment

Enable directory participation, calls, and post-office sending and receiving on
both clients. In the disposable `network-acceptance` host, use `relay on`,
`bridge on` and `relay-calls on` on both sides. Check `call-routes` for the
target device after registration. Its two flags indicate a direct route and a
current office signaling route respectively. Verify ringing and media separately. An upgraded office holds device-addressed signaling briefly in memory.
The recipient must hold a live receive lease at the final office. Connect
the two site offices directly or through one trusted native transit office.
Every forwarding edge needs a recently successful outbound federation exchange.
For bidirectional calls configure each edge in both directions. At transit,
both device announcements must still be current and attributed directly to
distinct neighbors. The incoming neighbor must match the sender's route.
A terminal frame cannot be forwarded again. An inbound-only edge is insufficient.
A Worker mailbox connection alone does not establish a native signaling route. A pending
hint rides the existing five-second directory refresh. Each healthy receiving
leg can therefore add up to one refresh period before network and scheduling
delay. The office accepts up to 64 queued frames of 48 KiB with a limit of
eight per source or destination and a 20-second lifetime measured from ingress.
Transit preserves the absolute deadline and never queues the frame. Keep
clocks synchronized. Endpoints allow two seconds of clock skew and wait four
seconds after startup or opting in before acquiring a new call receive lease. Restart drops pending calls. Group meetings can also use these live routes
for announcements, joins, roster updates and device-to-device negotiation.
Both clients must support relayed group voice. They check the signed device
binding and accepted membership of both parties in the exact group before
sending or delivering a group signal. The office handles the same opaque
envelope with the same per-device bounds. Media uses independent WebRTC
connections and site TURN configuration.

A multi-homed office may advertise several addresses. When its preferred address
changes, a client may still send through the endpoint that authenticated the
recipient's current introduction. The client checks that endpoint's office
identity, lease and directory generation again before writing the signal.

Both desktop clients need a web engine that exposes `RTCPeerConnection`. On Linux,
verify that capability in the installed app as well as microphone capture. The
client checks for the WebRTC API before opening capture on dial or answer.

Media can use host routes, including a permitted site VPN. To provide a fallback,
deploy coturn separately on the office host or another reachable site machine.
Configure coturn for time-limited REST credentials (`use-auth-secret`,
`static-auth-secret`, a site realm), an allocation port range, a user quota,
total quotas and a bandwidth limit suited to the uplink. Restrict permitted
peer addresses to the intended topology. Allow the client-facing listener from
the local LAN and bidirectional UDP between the advertised relay addresses and
allocation port ranges. For two sites, advertise each relay's transit/VPN
address to the opposite relay. Keep media bandwidth available for federation.

Size quotas for allocations per device, including overlapping calls and
allocations left until expiry after the WebView closes. A single call can
allocate on multiple interfaces. If redial fails, check authenticated TURN
Allocate responses for error 486 before changing signaling timeouts. Keep
allocation quotas finite and the relay port pool large enough for that budget.
When tuning the maximum allocation lifetime, verify repeated short calls and
bidirectional media across a lease refresh on the installed clients.

The dedicated post-office process accepts an optional
`--turn-issuer-config /path/to/turn-issuer.json` argument. Provision a private file owned by the
service account with this JSON shape. Supply the actual coturn secret (at
least 32 bytes) and the exact 32-character lowercase device IDs at deployment.

```json
{
  "urls": ["turn:office-e.example:3478?transport=udp"],
  "stun_urls": ["stun:office-e.example:3478"],
  "shared_secret": "<site-managed coturn shared secret>",
  "allowed_devices": ["0123456789abcdef0123456789abcdef"]
}
```

If the same service accepts both client transports with the same credentials,
you can replace the example's `urls` field with the following pair. Advertise
only transports the site permits and the listener actually serves.

```json
{
  "urls": [
    "turn:office-e.example:3478?transport=tcp",
    "turn:office-e.example:3478?transport=udp"
  ]
}
```

WebRTC can gather candidates for both URLs during one attempt. The two
computers may select different client transports. URL order does not
guarantee a preferred transport. Keep normal proxy settings during
acceptance and check the selected pair on each computer.

Measure peak concurrent allocations at the listener with both URLs enabled.
Test each computer as the caller and then reconnect. An offer can consume
the shared quota before the answering computer gathers a single candidate.
Check for a 486 on the answering side even if the caller sees only a
timeout. Include both sides when sizing a shared pool and keep per-user
and total limits finite. See the [remote control checks](../requirements/remote-control-requirements.md#input-admission-and-verification).

The optional `stun_urls` list accepts up to four STUN endpoints. Only
advertise listeners that accept STUN binding requests. The office sends
these separately from the authenticated TURN entry to enrolled devices.
Older office binaries reject unknown fields. Upgrade the issuer before
adding this key. The office itself does not run the STUN or TURN listener.

On each desktop, open delivery settings and select **Call and remote
control relay**. Verify the full fingerprint with the operator. This local
account preference is independent of message delivery and survives a
WebView reset. It requires a directly discoverable office, calls enabled,
post-office sending enabled and physical-LAN-only mode off. No credentials
are saved. Optionally select **Second trusted relay**. Each setup asks both
pins concurrently with a three-second budget. Each may supply one TURN
and one STUN entry. The browser checks the resulting candidate pairs, so
a fast credential response alone cannot select a blocked relay. Missing or
invalid replies are skipped independently. If neither responds, host routes
remain available. Clearing the first pin clears both. This affects media,
not mailbox or signaling routing. See [Linux setup](../post-office-release.md#linux-office-with-coturn). Changing the
selection takes effect on subsequent connections. **System default** clears
the selection. With no administrator configuration this means host routes only.

Either administrator source below overrides the selection. Never configure
both. For a managed deployment, set `MESH_TALK_CALL_TURN_OFFICE` on each desktop process to its local office's
verified device ID. A site without multicast can append a unicast discovery socket, for example `<device-id>@192.0.2.10:47478`. An explicit call then sends one ordinary signed-reply discovery query under the existing disclosure policy. The hint never replaces the device pin. An outgoing call commits account reply permission locally before publishing its authenticated offer. The offer owns network delivery. On a cold start, the desktop restores the current account’s authorized origin-sharing policy before exposing the runtime to calls. The unlocked client then waits up to 15 seconds for discovery of the pinned office’s direct route, then requests credentials over a pinned Noise connection. Discovery and the credential exchange share an 18-second total budget. The office issues a credential to an enrolled
device with 30–60 minutes of validity. At most two grant usernames overlap per device. A configuration change takes
effect on office restart. Revoking a device stops new grants after restart;
already issued credentials expire under coturn policy. The HMAC signing
secret belongs only on the office and coturn hosts. An unavailable issuer
leaves host candidates available. Physical-LAN-only mode omits site ICE
servers.

Alternatively, set only `MESH_TALK_CALL_ICE_CONFIG` on the desktop to a
private local JSON file provisioned by the site. The file contains an array
of up to four WebRTC ICE servers, each with one to four URLs. A STUN-only
example is `[{"urls":["stun:office-e.example:3478"]}]`. TURN entries also
require a username and credential. Rotate credentials by atomically replacing
the file. The desktop reads at most 8193 bytes per call and rejects files over
8192 bytes. Neither configuration enables calling or grants contact permission.

A useful acceptance topology has two clients each restricted to one local
office, with only the offices sharing a transit network. Verify relay/relay
ICE selection and advancing inbound audio samples and decoded video at both
ends. Denying cross-relay media must prevent playback even when signaling
succeeds. Check client and office CPU, bandwidth, mailbox latency under load,
and return to idle before setting production capacity limits.

Run the isolated two-site media acceptance from `frontend/` with
`MESH_TALK_TURN_MEDIA=1 npx playwright test e2e/call-media-turn.spec.ts --workers=1`
on a Docker host. Its default mode isolates browser media handling with
synthetic capture, fixture credentials and substituted signaling. For a
combined signaling and media run, build the core test executable at repo root:

```sh
cargo test --locked -p mesh-talk-core --features fast-test-kdf --lib --no-run
```

Set `MESH_TALK_TURN_SDK_HOST` to the absolute executable path printed by Cargo
and rerun the same Playwright command. This mode requests actual office-issued
credentials and exchanges call signals through two participant nodes and their
two offices. The fixture drives directory refreshes explicitly. Its timings do
not establish production registration latency or native microphone performance.

For group calls through running offices, set `MESH_TALK_GROUP_SDK_HOST` to the
same test executable. Set `MESH_TEST_LIVE_OFFICES` to two comma-separated
`device-id@IPv4:discovery-port` entries. Repeat the same entry to exercise a
single office. The fixture verifies each office's signed discovery response
and requires a relay-only signaling route in both endpoint rosters. Run
`npx playwright test e2e/call-media.spec.ts -g '2 group members'` in
`frontend/`. Set `MESH_TALK_GROUP_PAIR_CDP` to attach the second participant
to a remote Chromium instance with access to the test frontend. The browsers
exercise invite, join, playback and end. Candidate types and received audio
measure the media path independently of the signaling offices.

For a two-browser direct media check, set `MESH_TALK_GROUP_DIRECT_IPS` to the
two reachable interface addresses in participant order and omit the TURN
settings. The test constrains the exchanged candidates, checks both selected
addresses against WebRTC transport statistics, and requires decoded audio in
both directions. For a tailnet check, use two mutually reachable tailnet IPs.

### Distribute conference audio at a site

A headless office can serve live encrypted group audio on its existing authenticated
office listener. Start it with `--voice-fanout-config /path/to/conference.json`.
For example, replace the documentation address and device ID with this site's
UDP address and the enrolled client's Noise device ID.

```json
{
  "bind_ip": "192.0.2.10",
  "allowed_devices": ["0123456789abcdef0123456789abcdef"],
  "upstream_ips": ["198.51.100.20"]
}
```

The UDP bind address must be reachable by the receiving site or clients.
A cascading track uses one additional connected UDP socket for its upstream.
The operating system selects its outbound interface independently of the downstream
bind address. The same track worker serves both sockets and releases them when
its lease ends.
For 1:1 NAT, set the optional `advertise_ip` to the public address and preserve the allocated port. Permit the allocated UDP ports between the relevant peers. The upstream IP
list authorizes site-to-site subscriptions. Enrollment authorizes allocation
through the office's Noise control session. The office never receives the
speaker's media decryption key. Closing the owning connection retires its track.
Endpoints can verify a previously undiscovered device using its signed proof in the
current group membership. Both endpoints must be accepted members and local privacy
policy still applies. This proof identifies the participant independently of its network address.
A group publisher reserves a separate subscription for each admitted listener at
the root and at each allocated downstream office. Media egress starts when the
subscriber authenticates its UDP binding. A branch delegate uses its root
subscription for the upstream connection. A listener reporting loss can switch
to another offered office with a reserved subscription while the publisher and
other listeners keep their streams. Each listener's grant carries a generation
so a delayed retry can recover its current assignment. The publisher waits up to
20 seconds for a remote allocation reply, including directory refresh on both
legs. Listener stalls have a separate six-second threshold.
The publisher prefers eligible offices before participating members. A member
can opt in locally for one meeting or save an account preference on this device.
Automatic participation uses the system network cost independently of any file
sharing override. Withdrawing a local offer closes the affected member tracks
and retains office grants and the device's own publication. A successful UDP
send to another listener on someone else's track signals recent forwarding.
It does not establish playback or end-to-end delivery.

A consenting member on multiple interfaces signs a recipient-specific address
for each directly routed device. The addresses share one UDP allocation and
port. Only a successful authenticated binding starts delivery to that listener.
Clients probe directly reachable offices for enrollment when joining a distributed
meeting. `MESH_TALK_CALL_FANOUT_OFFICE` can prioritize a known site office.

### Mobile alerts and verification

The native public office and the Worker both verify signed mobile requests.
Keep the existing account and mailbox admission policy. A phone sends a signed
`mobile` operation to the selected office with the same nonce, account,
device and mailbox binding as reads. Its signed payload digest covers the JSON
packet. Ask for `status` before enrollment.

The native public preview supports registration, status and verified removal
for an authorized phone on the configured HTTPS origin. Without a push
configuration it returns a null `pushKey` and reports alerts off.
The encrypted relay profile retains one
credential per account and device, up to 256 per account. Changing the
origin blocks use of an existing credential. Device denial deletes it in
the same transaction as the sealed directory. Only signed requests trigger
verification. At most 256 ceremonies remain in memory across accounts.
A new challenge replaces the previous challenge for that device and account.
Only a response for the same mailbox and operation (including the bound
subscription and token) consumes it, even if verification then fails.
Challenges expire after two minutes and are
discarded at restart.

For private alerts configure three additional office secrets. Use a dedicated
P-256 VAPID pair per notification provider and preserve it across updates.
Set `VAPID_PUBLIC_KEY` to the uncompressed point and `VAPID_PRIVATE_KEY` to the
32-byte private scalar, both unpadded base64url. Set `VAPID_SUBJECT` to an
operator contact HTTPS URL or mailto URI. Never reuse the office signing key.
Protect database files and backups as secrets, including subscription URLs.

For a native public relay, use `--office-http-public` with
`--office-push-file /private/vapid.json`. Put the three VAPID fields above in
one JSON object on one line, up to 4096 bytes, owner-only (0600 on Unix).
Keep the private key outside the profile and snapshots. Startup checks that
the key pair matches and that stored subscriptions use the configured PWA
origin and provider key. Omitting the file suspends sending. Muting remains
available. Retain the same key and origin when resuming.

Both hosts retain only the endpoint and the two push keys from a browser
subscription. Reject endpoints with a fragment, even an empty one.
The encrypted profile holds up to 256 subscriptions per account. A new
alert-eligible deposit from an exact mailbox bridge queues a hint in the custody transaction.
Only the random token enters the encrypted payload. New hints share the
first 1.5-second deadline. The HTTP listener owns the sender and cancels it
at shutdown. It reads at most four due rows at startup or wake and sleeps
until a queue change or the next deadline. A transient failure retries after
5, 10, 20 and 40 seconds. The sender checks current access and subscription
revision before sending and fences each result by revision. Network requests
have an eight-second deadline and cannot follow redirects. Revocation deletes
the subscription together with the device credential and sealed contacts.

On iOS, open the installed Home Screen app. Select **Settings → Notifications**
and enable alerts explicitly on each installation. Use **Send test notification**
to queue a private check. The queue result cannot confirm delivery to the OS.
Use **Chat details → Mute notifications** to silence one account on this
device. This does not mark messages as read, stop delivery or change other
devices. When the OS blocks permission, restore it in system settings first.

An account-authorized phone uses the paired source mailbox for signed
`mobile` operations with `inbox: 1`. The Worker advertises support on the
requested status only. A single subscription update binds the previous
revision, random replacement token, push subscription and exact list of
at most 96 mailbox/token pairs to the verified request and any office
passkey. A control row supports tests even when every chat is muted. The
Worker checks account access, origin, device, bridge roles, revision and
capacity before replacing the set atomically. It retains pending work for
unchanged chats. A user must confirm replacing legacy per-chat settings.
Native providers without this extension keep their per-chat behavior.

**Show sender** is a local display preference for the device subscription.
It defaults to off, independently of OS permission. Only a random token
travels in Web Push. Never accept a title, sender or message from that
payload. The token is a routing hint that the provider can replay. Verify
actual mail through the normal inbox before treating it as received.

The unlocked PWA owns the encrypted preference. In the same IndexedDB
transaction it replaces or removes a disposable presentation record. This
contains a test token, language and, only by choice, a map from active
tokens to bounded labels from the authorized directory. Prefer local remarks.
Exclude muted and removed contacts. Suppress names during reconciliation.
The worker can use that record's separate non-extractable key while locked.
The record and key share an origin, so this is no protection from code
running on that origin. Expose neither chat keys nor message plaintext.
An unknown token, unavailable storage or a slow lookup yields a generic
alert. The device test uses a distinct label and has no chat target.
The worker shares the publication lock with the page when supported. It
can reopen once after a transient storage failure within one 1.2-second
budget. A late result can never produce a follow-up notification. Only
the local OS notification may retain a fixed lookup outcome alongside
the opaque token and time. Distinguish an absent presentation record,
an absent backup, a missing subscription, an expired view, a timeout and
an unavailable lookup. An ordinary generic view needs no outcome code.
Keep outcomes out of wake hints, logs and network requests.

[WebKit 283793](https://bugs.webkit.org/show_bug.cgi?id=283793) describes
background workers with no IndexedDB API. For an opted-in Apple Home Screen
installation with matching subscription credentials and at least one label,
the page prepares one additional encrypted projection. It commits the bytes
beside the ordinary presentation in IndexedDB, then mirrors the same bytes
to Cache Storage for workers without IndexedDB.
Use a fresh salt and scope-specific HKDF context with the subscription auth
secret for this local AES-GCM record. The provider already knows the auth
secret. Never transmit the salt, ciphertext or names, reuse a message key or
put the subscription in the cache. An origin compromise can expose names.
When the API is absent the worker can read the mirror directly. An empty
result or a DataCloneError while reading the key-bearing presentation
requires a getKey check in the same transaction. If the key exists, use
only the committed encrypted bytes. A legacy 32-byte salt permits reading
the mirror only when the salt matches. A deleted row, decryption failure, timeout or lock
contention cannot revive labels. Reject a changed subscription or a view
older than seven days. If an encrypted backup exists
and the first subscription lookup returns null, read the same registration
once more within the original budget. Never subscribe from a push handler.
Retire the mirror before committing a new choice, directory denial or
subscription transition. Withdraw both database records atomically.
Failure to build or mirror the projection leaves the saved choice intact.
Show the limitation and retry on the next visit to Notifications.
Verify the actual title on a locked device.
Neither a successful foreground lookup nor inbox delivery proves that a
background worker can read the same local data.
Without Web Locks in the worker, read one atomic snapshot. No new display
follows a late read.

On push the worker can also wake visible, controlled, top-level app
windows. The app resolves the token against the confirmed subscription,
current contact and approved provider. On return it considers at most
two recent distinct targets. A hint expedites the normal signed mailbox
read, even if a standby socket is reconnecting. It cannot switch the
editor, authorize a new route, acknowledge mail or bypass the app lock.
While the page is suspended, notification time can precede local inbox
commit by the entire suspension. Measure foreground recovery separately.

Only the chosen provider receives these targets. Changing the foreground
route never moves them. After local unlock, an encrypted device preference
maps tokens to the verified directory. It holds one active map and at most
one pending replacement for reconciliation after a lost response. Removed
contacts and unknown tokens do not create a chat. A click focuses one
controlled app window and passes it the opaque token. A new document
consumes the fragment when no window is available. The app resolves
the target after unlock and preserves the previous editor's draft.
An explicit tap takes priority over inferred activity.

A [WebKit issue](https://bugs.webkit.org/show_bug.cgi?id=268797#c41)
can bring a Home Screen app forward without a click event. On those
installations, sample displayed notifications at launch and on return.
The installed worker also remembers the two latest distinct random tags
and local display times in one disposable, scope-specific cache entry.
Use a Web Lock for updates and consumption. No chat content, identities
or subscriptions belong in the cache. An absent entry is safe. Ignore
events older than three minutes or predating the last departure, and
reclaim hints on their next read or replacement.

Only infer a target on the idle Chats list. Require exactly one fresh
target, resolve it against the authorized directory after unlock and
consume the observation once. This can open the same chat when launched
from the icon. Avoid navigating from another chat, a draft, a search or
an open sheet. No notification can authorize contact access or prove
recipient delivery. Roster changes reuse the existing directory event.
An office passkey requires user confirmation.
The Worker queues only on fresh recipient custody, including scoped bridges,
account bridges, authorized federation and direct copies addressed to this
device. Pure LAN traffic with no copy at this provider cannot produce a
remote notification. Reconnect to retrieve messages from durable cursors.

#### Quiet delivery receipts

New desktop and PWA account texts request quiet return mail inside the
encrypted, signed MTDE1 logical ID. Normally this uses the eight ASCII
bytes `MTQuiet1` followed by 24 random bytes. When a desktop has an active
recall agreement, preserve its 16-byte grant, followed by `MTG1` at offset
16 and 12 random bytes. Neither marker grants recall rights. Readers
recognize the two reserved patterns without needing the local agreement.
Preserve the full ID on retries and across devices.
The ID is separate from the content-addressed event ID. An upgraded peer
marks only the corresponding automatic message receipt by setting byte 25
of the 40-byte delivery frame to 1. The receipt payload, conversation,
proof checks and legacy sealed-box rejection remain unchanged.

For ordinary federated MTF3 envelopes only, the wrapper maps this exact
inner control frame to `MTQ1` followed by four zero bytes in the otherwise
zero outer Lamport slot. The mailbox signature covers the slot. All other
nonzero values are invalid. Segments and short attachments keep zero.
This exposes a quiet disposition to relays and may let them infer receipt
traffic. The conversation, logical ID, plaintext and proof stay encrypted.
An endpoint checks the disposition against the opened control and verifies
the original delivery binding before updating status.

Classify once during signature verification. Retain, replicate and wake
live readers normally. A quiet deposit leaves both device and legacy
notification queues unchanged, including an earlier alert's deadline,
attempts and revision. The same rule applies to direct copies, scoped
bridges, account bridges and authorized federation. Never accept an HTTP
hint as proof. Equal-size text and a real reply immediately after a receipt
remain eligible for the usual alerts.

Upgrade custody readers and forwarding offices before deploying producers.
Old offices reject the new header. Old senders keep receiving ordinary
receipts. An old peer can still return an unmarked receipt to a new PWA.
Old and already queued envelopes retain their original notification
behavior. Do not infer purpose from size, timing, author or cursor.
An unmarked receipt that reaches the account through a bridge first can
wake its own sender's installation. A local deposit first can mask the
same issue through envelope reuse. Exercise both orders, including a
second genuine text immediately after a receipt.

For legacy alerts, open connection details in a chat, Post-office access,
then Public office alerts and passkeys. A notification tap resolves a random token locally after
unlock. To change providers, stop the previous subscription before enabling
each chat with the new office. Mute each old mailbox first if reachable.
Browser subscription loss requires enabling alerts again. If the selected
chat or office changes during subscription lookup, retry from the intended
chat. An unavailable PushManager cannot confirm a provider switch.

The queue coalesces eligible deposits by device and mailbox. A duplicate
custody response creates no work. An authenticated read with a cursor
already at the mailbox tail cancels that device's pending alert. Returning
the last nonempty page does not acknowledge it. A local checkpoint or a
foreground WebSocket frame alone does not advance the provider's view of
that cursor. A read behind a newer message preserves the pending alert.
A read after dispatch cannot withdraw a provider request. A test request leaves an
existing deadline and retry count intact. A newly queued test survives
reads and snapshot transfer until its first send attempt. A retry after
that attempt follows the ordinary cancellation rule.
The existing alarm drains four rows per
turn with eight-second request deadlines, bounded retries and removal on
404 or 410. Revocation drops queued subscriptions. Already submitted alerts
can still arrive. Allow outbound HTTPS to the supported Apple, Mozilla and
FCM hosts. Submit only to the validated endpoint. The Worker uses manual
redirect handling and treats a redirect as a failed attempt. A failed push
never changes delivery state.

Verify the packaged Worker with `PWA_TEST_OFFICE_BUNDLE=1` in the custody
suite. The alarm test intercepts the provider after request construction.
For device acceptance, check a visible self-test, then a fresh message
while the installed app is backgrounded and the phone locked. Verify the
notification opens the intended conversation after unlock, then check one
stored message and the corresponding device receipt. Record launch and
storage times separately. A queue acknowledgement cannot establish provider
acceptance or display time.

Adding a passkey protects subsequent notification enrollment, tests and
passkey removal. Verification requires the configured PWA origin, its exact
host as RP ID, a single-use challenge and user verification. Muting remains
available with the device signature. A passkey grants no mailbox access on
its own. Revoke a lost phone through office administration.

The shared Rust mobile policy selects an immediate change, challenge or
verification after authorization. Reject an unexpected proof for a change
that requires no challenge. Each pending challenge lasts 120 seconds.
At the 256-entry limit an existing account-device pair may replace its own
challenge, invalidating the previous one. A new pair receives HTTP 429.
The native process bounds its in-memory map across accounts. Each Worker
account object bounds its own table. Neither host exports pending challenges.

#### Native public custody preview

On a disposable native relay, add `--office-http-public` to the loopback
`--office-http-port` and `--office-http-grants` configuration. Use the existing
native grant file and office identity. Terminate HTTPS and WSS at a reverse
proxy. Preserve Origin, Authorization, WebSocket upgrade and subprotocol
headers on `/v1/wake` and `/v1/events`. Enforce request limits and disable
sensitive header logging.

The profile stores opaque mail by
account and mailbox in the relay's encrypted database. Identical mailbox and
event IDs in another account have independent custody and cursor order.
Each account admits at most 256 retained envelopes and 4 MiB of ciphertext.
New envelopes receive up to seven days of retention. A duplicate preserves
its cursor and cannot extend the [custody deadline](#retain-the-earliest-custody-deadline). The existing relay maintenance owner wakes on new
custody or the nearest expiry and deletes up to 64 expired rows per turn.
Read authorization, duplicate custody and wake scope use the account key.
[Offline native restore](#restore-a-public-account-into-a-stopped-native-relay)
supports custody, scoped access, sealed phone contact lists, account
bridges and their route deadlines. For credentials and pending alerts,
verify the original origin, authenticator and VAPID configuration during
[restore](#restore-a-public-account-into-a-stopped-native-relay).

### Ciphertext eviction

Each office enforces its own configured limits. Clear expired mail first.
When a valid new encrypted envelope still needs space, remove the shortest
prefix in local admission order that makes it fit. A duplicate, read or
earlier timestamp at another office cannot change that order. Never evict
for unauthorized or impossible growth. Keep recipient history, device
credentials, access grants and separate file leases outside this policy.
A custody receipt records past acceptance. An offline device may miss mail
evicted before its next read.

Both public adapters use the account cursor across mailboxes and commit
replacement in one transaction. The indexed LAN and desktop relay uses its
local commit ordinal across opaque mail, with bounded maintenance turns.
The compatibility file store preserves append order across compaction
for independent opaque mail. It uses the available file order for imported
legacy data. Historical dependency graphs still require whole-scope retirement.
A direct indexed deposit can run one turn and retry once. If more work is required,
HTTP 507 indicates temporary pressure. Other quotas, including route slots,
remain independent. Each public account remembers up to 1,024 evicted IDs.
The indexed relay remembers up to 4,096. Forget them by the old deadline
or earlier on turnover. These local markers contain no message body and
are outside the version-one offline transfer format.

An authenticated deposit replay while a marker is live returns HTTP 410.
The bridge can advance past this terminal refusal without claiming custody.
A verified upstream copy matching a local marker advances the import cursor
without publication. Challenges, denied access and temporary failures never
provide that evidence.

### Presence leases

Both public hosts apply the same Rust presence lease and visit rules.
A signed presence lease uses Unix seconds and may lead the office clock by
at most 15 seconds. A shorter lease cannot replace a newer one. Updating
an existing lease needs no additional slot. Live visit deadlines use Unix
milliseconds and expire independently of presence.

A public phone socket can register one receive permit for up to
20 seconds. Bind it to both devices, the account, mailbox and visit.
The public office consumes the permit before attempting to forward one
sealed frame of up to 48 KiB. A busy or retired socket cannot turn that
frame into stored mail. The socket owner clears the permit on disconnect.
Test with `PWA_TEST_NATIVE_PUBLIC=1 node scripts/validation/pwa-live-call.mjs tmp/site`
after building the site and native relay. The fixture uses a private TLS
proxy, two simulated devices and generated audio. With local coturn installed,
set `PWA_TEST_TURN=1` and run against each host. Use `PWA_TEST_OFFICE_BUNDLE=1`
for the built Worker. Verify selected relay pairs on both sides, blocked
TURN cleanup, mixed-mode direct fallback and zero custody deposits. This
loopback exercise does not establish connectivity through two physical NATs.
Require relay policy and a selected local relay at both ends. A remote
peer-reflexive candidate is acceptable only when its address, port and
protocol exactly match the other endpoint's selected relay allocation.

For isolated PWA media, use the internal Docker networks and locally available
images described in [remote control testing](../requirements/remote-control-requirements.md).
The gateway image needs sh, sleep, iproute2 and iptables with conntrack, DNAT and SNAT.
The browser image must include Node and Chromium. Run from the repository
root with Node 24 after building the PWA, public Worker and native office.

```sh
export MESH_TALK_TEST_NAT_IMAGE="$GATEWAY_IMAGE"
PWA_TEST_OFFICE_BUNDLE=1 node scripts/validation/pwa-live-call.mjs tmp/site
PWA_TEST_NATIVE_PUBLIC=1 node scripts/validation/pwa-live-call.mjs tmp/site
```

Each browser gets one LAN and a separate source NAT gateway to one shared
coturn listener on transit. Only UDP to that listener and established replies
can traverse the gateways. HTTPS and WSS use the test host over a separate
loopback pipe. Require direct ICE checks with no selected pair by the 20-second deadline,
zero translated flows, distinct
gateway addresses, positive translation and return counts on both sides,
two selected relay pairs and advancing audio. Pause TURN, require bounded
failure without microphone capture, then restore TURN and require mixed
mode to select relay again. This exercises media isolation. Public WAN
latency, physical phones and independent ISP behavior need separate tests.

Up to four account bridges can discover the account's active routes and
signed device denials. Only a certified phone using account access may
activate a route by depositing valid mail or presenting a signed lease.
Each account retains at most 256 routes for seven days. Renew an active
route at most once per hour. New admissions reclaim expired rows in that
account. Reads, watches and bridge deposits cannot extend a deadline.
The native profile reads routes on demand without a startup scan or timer.
It holds up to 256 short-lived presence packets across accounts in memory.
These expire within 15 seconds and are discarded on restart. Inventory
and mail authorization survive restart independently of those packets.

Public hosts keep up to 64 sealed contact lists per account, each at most
120 KiB of UTF-8 data. A device can update its own mailbox entry at capacity.
Only a strictly higher revision replaces it. Reads at the current revision
omit the ciphertext. Native public storage loads one entry on demand and
does no directory polling. A LAN host keeps only a process-local cache.
A bridge cannot fetch the list. If a phone depends on a bridge grant, the
grant must still be active at the time of the exchange.

A phone with confirmed account access can split a large encrypted contact
list across up to 15 pages of 91,000 plaintext bytes each. The original
directory row holds either a small list or an encrypted manifest. Reserve
two alternating directory slots per page and serialize writes per installation
and office. Unchanged pages retain their revision. Publish the manifest last.
Reject a partial restore if any page fails authentication, revision or digest
checks. A page slot is used only for directory requests. It creates no
delivery route, mailbox grant, watcher or timer. Up to 31 directory rows
per installation count against the existing shared quota. A single-mailbox
grant keeps the original one-row format. Preserve identity rows before
optional avatar bytes. The local installation key never leaves the phone,
so these replicas support recovery on that installation only.

Run the [custody fixture](../../services/public-post-office/custody.test.mjs)
with `MESH_TALK_NODE` pointing to the current binary. Repeat with
`PWA_TEST_NATIVE_PUBLIC=1` to start the public profile on a fresh store.
Both runs restart the writer, read the retained event at its original
cursor, retry the deposit and compare the signed receipt and mailbox page.
The revoked device must still be denied.

#### Rehearse a local test directory move

The [custody fixture](../../services/public-post-office/custody.test.mjs)
uses two local Node adapter directories for this check. Deployed public
offices use the [offline account transfer](#transfer-a-public-account-offline)
below.

1. Drain incoming traffic and stop the only writer. Preserve its version,
   origin, account list, configuration and protected key material. Record
   retained counts, page cursors and a sample of signed receipts privately.
2. Copy the entire private data directory including any SQLite sidecars to
   an empty, access-restricted location. Never merge two live databases.
   Keep the old process stopped. Rotate the admin token separately from the
   pinned office identity.
3. Start a single candidate with the same origin and signing key on a
   restricted listener. Compare the mailbox pages and duplicate event receipts.
   Check rejection of the old admin token, a consumed challenge and a revoked
   device before reopening traffic.
4. If rollback is needed after writes, stop the new process first and use the
   previous compatible program against the latest data and rotated credentials.
   Restoring the initial copy would lose acknowledged mail and undo revocations.
   If the previous program cannot read current data, keep traffic paused until
   the migration is reconciled.

#### Transfer a public account offline

For a native relay, follow the [restore and export steps](#restore-a-public-account-into-a-stopped-native-relay).
Use the private Worker binding below for Cloudflare. The Node adapter is
only for local tests. Its offline snapshot CLI works on a stopped SQLite
directory and does not start a listener.

1. Record retained counts, page cursors and sample signed receipts in a private
   location. Pause the public ingress, including WebSockets, and let in-flight
   writes and alert deliveries finish. Stop the native relay or local test
   adapter. Take a Worker offline before enabling its maintenance deployment.
   Keep the source offline through verification and cutover. On the Worker, set
   `OFFICE_MIGRATION_ACCOUNT` to the exact allowlisted account during the move.
   This pauses public traffic for the Worker deployment and alarms for the
   selected account.
2. On a Worker use a private operator Worker with a Durable Object namespace
   binding targeting `AccountMail`. Call `getByName(ACCOUNT)` on the binding,
   then `exportSnapshot(ACCOUNT, OFFICE_KEY)` or
   `importSnapshot(ACCOUNT, OFFICE_KEY, snapshot)` on that stub. The snapshot
   is a JSON object. Treat the file and RPC result as private data and keep
   them out of logs, shell arguments and support exports.

   For local tests, install dependencies in `services/public-post-office`
   with `npm ci` and build the [shared Rust verifier](#office-envelope-verifier).
   From that directory, run
   `node office-snapshot-cli.mjs export BINDINGS DIRECTORY ACCOUNT OFFICE_KEY SNAPSHOT`
   against the stopped source. Use `import` with the same arguments on an
   empty stopped destination. Use private local storage and leave the shared
   writer lock file `.office-writer.sqlite` in place.
3. Install the original signing key separately on the destination and verify
   against the original pinned office public key. Keep the exact PWA origin
   and push key pair, and rotate the admin token independently. The snapshot
   carries retained ciphertext, cursor high water even after deletion,
   access control, passkey credentials and push subscriptions with their
   pending alert revisions. Clients must obtain fresh challenges and leases.
   Version 1 uses one signed payload per account, capped at 20 MiB of encoded
   data and 4096 rows per table. An account above these limits needs a separate
   supported migration path. Import verifies the signature and scope before
   one SQLite transaction, and rejects a destination with prior account state.
   For a native preflight, use
   `mesh-talk-node office-snapshot SNAPSHOT --account ACCOUNT --office-key OFFICE_KEY --origin ORIGIN`.
   Supply `--push-key` if the source had push enabled. The command verifies the
   signature, mailbox envelopes, cursor bounds and public quota and prints only
   counts. It leaves the account store unopened.
4. Promote only the destination. Keep ingress restricted while verifying page
   cursors, duplicate signed receipts, a revoked device and the rotated admin
   token. On the Worker remove `OFFICE_MIGRATION_ACCOUNT` and call
   `rearmMigratedAccount(ACCOUNT)` via the private binding before reopening
   ingress. The local test adapter rearms its alarm at startup. The private
   operation is one-shot per request and adds no recurring scans or timers.
5. To roll back after any new write, pause and drain the current writer.
   Export its current state and restore into a **fresh** destination with the
   previous compatible host. Keeping the initial export alone would omit new
   mail and revocations. Retire protected temporary snapshots when the move
   has been verified.

The [public custody fixture](../../services/public-post-office/custody.test.mjs)
moves a snapshot from the stopped Node test adapter to a local Workers
runtime and back to fresh test storage. It exercises the real Worker class
via a private binding. Set `PWA_TEST_NATIVE_SNAPSHOT=1` and `MESH_TALK_NODE` to exercise a
local snapshot export and the restored native HTTP listener. Live deployment
has a separate acceptance gate.

#### Restore a public account into a stopped native relay

Keep the source offline. Use a private snapshot, a separate password file
and the original pinned office identity. Run the native preflight above.
The verifier reports counts even for accounts that need additional host
capabilities. Restore imports ES256 credentials from Worker or local test
snapshots together with their account and device. Every credential and push
subscription must name its authorized HTTPS origin, even on a single-site
office. Both hosts reject missing or unknown origins before import. The order
of the configured sites never assigns ownership. Restore requires the verified
registration flag, credential ID, P-256 public key, counter and backup flags.
A duplicate credential ID, duplicate device, revoked device or disabled
account with credentials invalidates the import. The original authenticator
must answer a fresh challenge on the same HTTPS origin after cutover.

When the source has push enabled, supply `--push-key VAPID_PUBLIC_KEY`
to both verification and restore. Subscriptions retain their delivery deadlines,
retry counts and revisions. Use the same private VAPID configuration at
startup. Each host limits passkeys and subscriptions independently to 256
rows per account, including on restore. Validate the subscription endpoint,
P-256 key, delivery state and current phone grant before importing any row.
A revoked device, disabled account or bridge cannot own a restored alert,
even if the account grants general access. Invalid subscriptions fail both native verification and restore before
profile creation. Correct the source and retry on the same empty path.
Never strip rows to make a snapshot pass. A disabled account can retain encrypted mail and
its cursor. Its imported policy blocks access after restart and rejects
conflicting local grants. Restore rejects a disabled account with residual
access rules, revocations, directory entries or routes.

For the first import into a new profile, put the WebCrypto Ed25519
`NODE_SIGNING_PKCS8` value alone in a private file as lowercase hex.
Protect both secret files with owner-only access (0600 on Unix).
Keep them outside the destination. The parent of `DEVICE_KEYSTORE` must
be a new directory in a trusted location.

```sh
mesh-talk-node office-snapshot SNAPSHOT --account ACCOUNT --office-key OFFICE_KEY \
  --origin ORIGIN --restore-keystore DEVICE_KEYSTORE --password-file PASSWORD_FILE \
  --provision-signing-key-file SIGNING_KEY_FILE
```

Provisioning generates a separate native transport key and saves the
encrypted identity before opening the relay database. For a stopped profile
that already has the matching identity, omit `--provision-signing-key-file`.
If provisioning succeeded but the transaction failed, reuse the identity
on retry. A successful import reports `restored: true`. Each account must
have no prior public cursor or imported authority. The transaction commits
mail, original deadlines, cursor high water, sealed contact lists, grants
and revocations together.
The combined encoded access policies are limited to 128 KiB per profile.

Start with `--office-http-public` and the exact `--pwa-origin`. For multiple
origins use the same comma-separated list in the same order for the Worker,
the offline `--origin` argument and the native service. Use an empty
JSON array for the grants file unless other accounts or additional denials
are needed. A second positive grant source for an imported account fails
startup. Test reads, duplicate signed receipts and revoked devices before
enabling ingress. Keep the protected source until acceptance.

#### Export the current native account for rollback

Stop ingress and the native writer. Use the grants file that was active at
shutdown, the original HTTPS origin and the pinned office key. Choose a new
file in a private directory outside the relay profile.

```sh
mesh-talk-node office-snapshot RETURN_SNAPSHOT --account ACCOUNT --office-key OFFICE_KEY \
  --origin ORIGIN --export-keystore DEVICE_KEYSTORE --password-file PASSWORD_FILE \
  --grants CURRENT_GRANTS
```

Export requires the exclusive profile lease. It reads the selected account
once, preserves mail deadlines and the cursor high water, and applies current
device denials to grants, delegated access, passkeys and sealed contacts.
The signed snapshot includes current routes and the disabled flag. Configure
the destination's administrative credentials and revocation sources separately.
A mailbox-only denial cannot be represented by the portable device denial
table. Export refuses this case and ambiguous device and bridge roles.
Keep the source stopped if export fails and retain its profile and grant file.

The command checks the signed result before publishing it without overwriting
an existing file. Import into fresh storage using the handoff procedure above.
Verify a post-cutover deposit, a denied device and a new credential assertion
before reopening ingress. Supply `--push-key VAPID_PUBLIC_KEY` on export
when using push. An account with subscriptions requires its exact provider
key. Keep the destination offline until its private VAPID settings are ready.

### Office envelope verifier

After verifying the current grant, both hosts call the Rust `public_writer`
rule. Account bridges take precedence over scoped bridges and phones. Only
a phone can publish a route. The host supplies a live route count only when
`phone_route` requests one. A full table rejects a new route with HTTP 507.
Within the same transaction, `public_deposit` selects receipt reuse, usage
lookup, rejection or insertion. Only a new alert-eligible scoped bridge deposit can schedule
a legacy alert. The Worker also checks an explicitly enrolled inbox on a
fresh alert-eligible account-bridge insert. The host checks subscription eligibility and commits notification
work with the mail. A rejected deposit must not publish a pending route.

Both public hosts and the local Node test adapter use the same Rust rules
for request and receipt signing input, device certificates, envelopes and
custody admission. Shared Rust rules also set the seven-day retention period
and decide when authenticated phone activity renews an account route. Keep
the existing deadline through the first hour. Renew an active route after
that without allocating a slot. At expiry, check capacity again inside the
host's transaction before adding the route. Bridges cannot renew routes.

Install the Rust `wasm32-unknown-unknown` target and the
`wasm-bindgen-cli` version resolved for `wasm-bindgen` in `Cargo.lock`.
Use `npm run setup:wasm --prefix packages/web-protocol` from the repository
root to install both. The setup reads the exact version from Cargo.

From `services/public-post-office`, `npm run build` and `npm run dev`
generate the binding before invoking Cloudflare. Run `npm run build:protocol`
before invoking `cf deploy` or `cf deploy --dry-run` directly, running
the source custody suite, or using the local snapshot CLI. Regenerate the
binding from the same checkout after protocol changes. Keep the generated glue and
WASM together under `packages/web-protocol/generated/` and read-only to the
service.

The [bundle acceptance](../architecture/shared-client-office-architecture.md#building-and-testing-the-browser)
checks the hashed module listed in the Worker manifest and loads it in the
local Workers runtime.

### PWA app lock

The PWA app lock is independent. Slide right or tap to start verification.
A short drag, cancellation or failed assertion keeps the gate closed. Only
successful local key recovery opens the chats. Enable the lock in Settings and keep the local
passkey available. A platform authenticator with PRF is required. Close other
app windows before changing the lock. New installations encrypt local records
with a random data key. The PRF-derived key or a local non-exportable key
protects its envelope. Changing the lock atomically replaces that envelope
and the lock marker. Existing direct keys require one conversion on the
first change. Only that conversion has the 8,192 keys per store and 32 MiB
ciphertext limits. A failure leaves the old records and lock intact.

The lock gates application access to the device identity. The original
non-exportable signing key and Safari-compatible wrapped exchange identity
remain in IndexedDB. This does not provide hardware isolation or protect
against malicious code executing in the same origin. Losing the passkey
can make local history unrecoverable. New pairing cannot decrypt it.

IndexedDB v5 upgrades v4 and compatible v1 through v3 installations in place.
An older device can have a wrapped exchange identity or a readable native
X25519 key pair with a non-exportable private key and deriveBits usage.
Keep native key handling local to the device and its session checkpoints.
New records still use the wrapped exchange format. Only a
completely empty pre-v4 installation can start without an identity. Check
the store layout in the version-change transaction, add any missing history
store, account and conversation indexes and the encrypted recent archive,
and leave existing records untouched. An incompatible layout or unreadable
identity aborts the upgrade. Show only the schema version and a fixed failure
category for support. Close older windows before upgrading.
An old v4-only bundle cannot open a v5 database. Recover with a compatible
bundle and keep site data intact. Application code never deletes a device
identity after a transport denial. The desktop remains the authority for
revocation. Browser storage persistence is a best-effort request at pairing,
and clearing site data removes keys as well as ciphertext.

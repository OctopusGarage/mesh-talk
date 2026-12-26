# mesh-talk-core

The UI-free protocol core of [Mesh-Talk](https://github.com/OctopusGarage/mesh-talk) — a
**local-first, end-to-end-encrypted messenger**. This crate uses Mesh Foundation for shared mechanisms and
`mesh-talk-protocol` for application-specific formats. It has **no UI and no Tauri dependency**, so it can be embedded in a CLI,
a daemon, a desktop shell (as the Mesh-Talk app does), or any other Rust program.

No vendor-operated service is required. Peers discover each other on the local network (signed UDP **multicast**
announces — group `224.0.0.167`, desktop port `47474`, post-office discovery port `47478` — plus a `/24` unicast scan fallback),
and use optional routed signed queries for candidate endpoints. They
talk directly over an authenticated, encrypted Noise channel, and converge a signed,
content-addressed event log. Optional equal post offices hold recipient-encrypted opaque events temporarily,
subject to capacity and a 30-day maximum age. Opt-in bridge directories and explicit
mutual federation trust extend introductions and custody across reachable sites. DMs can fan out to certified account devices; group delivery follows accepted
membership and the separate certified-sibling enrollment rules.

## What's inside

| Module                          | Responsibility                                                                                                                                                                               |
| ------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [`identity`](src/identity/)     | Ed25519/X25519 device identities, cross-device accounts, and device certificates.                                                                                                            |
| [`eventlog`](src/eventlog/)     | Content-addressed, hash-linked, encrypted event log + peer reconciliation (sync).                                                                                                            |
| [`ratchet`](src/ratchet/)       | Double Ratchet — per-message forward secrecy for DMs.                                                                                                                                        |
| [`channel`](src/channel/)       | Sender-key group ratchet — forward secrecy for group channels.                                                                                                                               |
| [`dm`](src/dm.rs)               | Sealed direct-message envelopes.                                                                                                                                                             |
| [`transport`](src/transport/)   | A Noise (`snow`) secure channel with identity binding over TCP (dual-stack); `transport::net` holds the low-level socket + multicast-join helpers shared by the CLI and the desktop runtime. |
| [`discovery`](src/discovery/)   | Signed LAN/routed discovery, interface scope, bounded roster and route provenance.                                                                                                           |
| [`postoffice`](src/postoffice/) | Bounded opaque custody, eligible presence and mutually trusted equal-relay federation.                                                                                                       |
| [`file`](src/file/)             | Chunked, per-chunk-AEAD file transfer with resume + a versioned manifest (48 KiB chunks, ordinary files and directory archives up to 118 GiB).                                                                                |
| [`storage`](src/storage/)       | Profile leases, the SQLCipher database for indexed stores, at-rest encryption and the encrypted record-log adapter.                   |
| [`recovery`](src/recovery/)     | Versioned, authenticated `.mtbackup` archive and logical snapshot primitives for manual backup and restore.                                                                                  |
| [`node`](src/node/)             | The runtime that wires the above into a working peer (DMs, channels, files, history, sync).                                                                                                  |

Framing depends on the format. For example, the [file manifest decoder](src/file/manifest.rs) accepts the original positional bincode manifest and later tagged formats.

## Use it

This crate is not published to crates.io; depend on it by git (or path, within the workspace):

```toml
[dependencies]
mesh-talk-core = { git = "https://github.com/OctopusGarage/mesh-talk" }
tokio = { version = "1", features = ["full"] }
```

### Start a participant

The [headless CLI](src/bin/mesh-talk-node.rs) is a runnable Tokio host. Its
participant startup order matters when embedding the core:

1. Acquire a `ProfileStorageLease` for the profile directory. Validate the device
   keystore path with the lease before loading or creating the device and account keys.
2. Bind the listener, build the signed announcement with its actual port, and pass
   the lease and a `BoundedNodeOpenRequest` to `Node::open_bounded_with_profile_lease`.
3. Configure the node, then call `PreparedParticipant::prepare` and `launch` to
   start participant networking.
4. Resume both CLI reception cursors before starting either consumer. The
   [output reader](src/bin/mesh-talk-node/reception.rs) and
   [file saver](src/bin/mesh-talk-node/file_saves.rs) process bounded pages and
   track their progress independently.

Keep the `Arc<Node>` returned by node constructors. Network send and reconciliation
methods that can receive peer data require an `&Arc<Node>` receiver: accepted
payloads retain an owned reception task even if the awaiting caller is cancelled.
When migrating a helper that calls these methods, accept `&Arc<Node>` rather than
`&Node`. `NodeRuntime` continues to own that shared handle behind its `&self`
facade. Return types and message serialization retain their existing contracts.

Custom `eventlog::SyncStore` implementations return `Result<_, LogError>` from
storage reads, including capability, fingerprint, consent, custody and event export
queries. Reconciliation constructors and handlers also return `Result`; propagate
local storage failures rather than replacing them with empty history or a negative
lookup. Network sessions expose these failures as `SessionError::Store` with their
source chain. Use `LogError::AdmissionRejected` for explicit incoming-event policy
denials; ordinary I/O errors abort the exchange. A failed batch may have committed
a prefix, so retries must retain content-addressed duplicate handling. Event IDs
and wire serialization are unchanged. See the [protocol guide](../../docs/ARCHITECTURE.md)
for reconciliation and durability contracts.

Individual durable lookups, `PersistentEventLog::get` and `authored_event`, return
`Result<Option<Event>, LogError>`. A successful event owns its complete signed
bytes and can outlive the log or its mutex guard; `Ok(None)` means absence, while
`Err` means the lookup failed. Propagate failure before selecting a fallback proof,
authorizing a transfer or reclaiming media. The explicit in-memory `EventLog`
retains its borrowed lookup API. This ownership boundary alone does not replace
the existing resident history indexes or startup replay with demand loading.

Affected `Node` history and search methods, protected-content queries, attachment
consent and save-readiness queries, and channel custody counts also return
`Result` values. `attachment_consent_status` exposes `LogError`; the other listed
node queries use `NodeError`. Matching `NodeRuntime` history/search methods propagate
these failures. Use `?` before consuming their existing successful values;
absence or a zero count must not stand in for a failed read. Typed node/runtime
errors retain their sources. Host IPC keeps its successful JSON payloads and
reports read failures through its existing error channel. Boolean Favorites
eligibility remains a conservative boundary: it logs a failed canonical read
and denies capture/export eligibility without claiming the content is absent.
An outgoing request already durably accepted into the delivery journal remains
accepted if subsequent projection/recovery reads fail. Its supervisor logs the
failure and retains queued work for retry; acceptance does not assert a send or
recipient delivery. Query failures still use the error channel above.

Exhaustive `LogError` matches must also handle indexed-read failures:
`StaleCursor`, `InvalidPageBudget`, `PageBudgetTooSmall`,
`RepositoryCounterExhausted` and `IncompatibleEventSchema`. These are local read
or repository-state errors, not invalid incoming events. Raw Lamport pagination
does not provide causal ordering; use the ordering contract of the selected API.

## CLI: `mesh-talk-node`

A headless node ships with the crate as a reference consumer:

```bash
# A normal node: discovers peers on the LAN and accepts interactive commands.
cargo run --bin mesh-talk-node -- \
    --keystore ./alice/device.keystore --password pw --name Alice

# A post office: a durable store-and-forward relay (no REPL, relays ciphertext).
cargo run --bin mesh-talk-node -- \
    --keystore ./relay/device.keystore --password pw --name relay --post-office
```

At the participant prompt, enter `/peers` to list discovered devices. Use a
unique device ID prefix with `/msg <peer-prefix> <text>` or
`/history <peer-prefix> [n]`. History defaults to the latest 20 entries and
prints them oldest first. Both commands resolve the prefix against the current
roster. Use `/account-msg <account-id> <text>` to address an account instead.

Use `/sendfile <peer-prefix> <path>` to offer a file. When approval is needed,
the receiver prints the exact `/receive` and `/decline` commands for that offer.
Enter `/help` to display the participant command list, including group and
recovery commands, or `/quit` to stop.

> Production startup derives keys for independent encrypted stores; timing depends
> on the machine. Wait for `post-office … listening` rather than a fixed sleep.
> Test-only `fast-test-kdf` builds must not be deployed as permanent services.

## Tests

```bash
# Fast unit + in-process integration tests (KDFs run with cheap test params).
cargo test -p mesh-talk-core

# Heavy, real-process end-to-end rigs (spawn actual `mesh-talk-node` processes that
# discover each other over UDP and talk over TCP). They are `#[ignore]`d by default;
# run them serially via the workspace Makefile:
make e2e
```

During development, select the affected `--lib <filter>` or `--test <target>`
only. `make e2e` is the explicit comprehensive backend rig defined by the root
[Makefile](../../Makefile); do not copy its target list into another runner. See
[the testing workflow](../../docs/testing-feedback-loop.md) for escalation triggers.

## Security model (summary)

- **End-to-end encryption.** Message content is encrypted to the recipient(s); relays and the
  network never see plaintext and hold no conversation keys.
- **Forward secrecy.** DMs use a Double Ratchet; group channels use a sender-key ratchet with
  epoch rotation on membership change.
- **Authenticated transport.** Sessions run over Noise with the peer's device identity bound
  into the handshake (canonical, `verify_strict` Ed25519 signatures).
- **Integrity.** The event log is content-addressed and hash-linked; the at-rest log is
  AEAD-authenticated. Recovery requires an authorized retained source or backup; it
  must not silently treat corruption as valid history.
- **Metadata limits.** Relays see connecting identities, pseudonymous mailbox IDs,
  size buckets and timing; original signed-event headers are inside encrypted
  wrappers. See [relay privacy](../../docs/network/post-office-metadata-privacy.md).
- **Feature boundaries.** Calls use live direct signaling and separate media;
  sibling replay has its own authenticated route. Neither follows automatically
  from mailbox discovery. See the [network baseline](../../docs/network-design-reference.md).

This is research-grade software; it has not had an independent security audit.

## License

MIT. Part of the [Mesh-Talk](https://github.com/OctopusGarage/mesh-talk) workspace; see
[`docs/ARCHITECTURE.md`](../../docs/ARCHITECTURE.md) for the full design.

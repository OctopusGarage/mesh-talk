# Embedded Tailscale

This opt-in tool runs one account-backed Tailscale node in a Go child process.
A standalone Rust library and terminal host own its lifetime through private
standard I/O pipes. Only the desktop adapter depends on Tauri. The network
core and helper use neither a system Tailscale CLI nor the host LocalAPI.

## Desktop enrollment and recovery

Install the frontend dependencies and use the Go and Rust versions below.
From the repository root run one of these local development commands.

```sh
node tools/mesh-talk-net-tailscale/desktop.mjs check
node tools/mesh-talk-net-tailscale/desktop.mjs dev
node tools/mesh-talk-net-tailscale/desktop.mjs build
```

The first command builds and stops the native helper without enrollment.
The second starts a development app. The third builds a debug executable
without an installer. Tauri copies the host-target helper next to the
executable. The native adapter checks the build-time SHA-256 before launch.
Ordinary source builds omit the helper and require no Go toolchain.
[Desktop releases](#desktop-releases) include it. The Go executable requires
macOS 13 or newer. Earlier macOS versions keep the desktop available without
starting a network owner or trying to restore the embedded profile.
Do not copy a helper into an existing installation. Use the
[local installer](#local-installers) for a packaged build.

1. In device discovery settings expand **Built-in Tailscale**. Choose **Sign
   in with Tailscale** and approve the separate device in your browser. Only
   the native host opens the HTTPS login challenge. Return to the panel or
   refresh after approval. The expanded panel shows the signed-in account,
   node and addresses. The account label stays out of saved preferences,
   command-line status and diagnostics. No authorization link goes through the WebView.
2. Check the node and device IDs on both machines. Select a visible tailnet
   node and a known Mesh Talk device with a signed account proof. Bind them
   on each side. A new contact needs an independent introduction first.
3. **Disconnect** keeps the login and pins and disables automatic startup.
   **Reconnect** enables it again. **Unbind** removes one grant even if
   the peer disappeared. **Sign out** clears local grants and disables
   recovery before requesting logout. If logout fails, retry it to revoke
   the enrollment. No operation changes the system Tailscale session.

The native desktop host owns one versioned profile under the local owner,
account and device. It stores the opt-in flags, an enrollment digest and
at most 256 one-to-one pins (128 KiB file limit). The digest covers control
server, local stable node ID, user ID and tailnet DNS suffix. A pin includes
the remote stable node ID, Mesh Talk device ID and a digest of both device
keys and the account. WebView data clearing has no effect. The separate
private tsnet state directory contains credentials. Never sync or export it.

After runtime installation only an enabled profile starts a child. Restore
checks a current directory snapshot and the original signed native proof.
A missing proof, peer or network match leaves the saved item inactive.
Remove incompatible pins explicitly before binding to another network.
The actor serializes operations with two queued commands. Startup and
sign-in allow up to 20 retries with delays from 250 ms to four seconds.
The expanded panel refreshes on focus and at most four times while waiting
for login. Use **Refresh** after delayed approval or network recovery.
There is no periodic desktop probe once settled. While waiting for login,
the owner waits for process exit. Once attached, the existing bridge reports
EOF and the routing worker closes its command queue. Both signals wake the
same desktop owner. It drops stale grants and rereads the enabled profile
under the current runtime before each restart. It never opens a browser
automatically. Delays are 250 ms, 500 ms, one, two and four seconds. After
five failed restarts use **Reconnect**. A minute of uninterrupted attachment
resets that budget. A refresh cannot restart a stopped child. Runtime
retirement cancels recovery and gives the helper five seconds to close.

A crash of the desktop host itself closes the helper's private input pipe.
The next desktop launch uses ordinary profile recovery. The app does not
install a background service or relaunch a closed desktop process.

## Run the isolated test

From the repository root, with Go 1.27.4 or newer, stable Rust and Node:

```sh
node --test tools/mesh-talk-net-tailscale/check.test.mjs
```

The test uses Tailscale's local test control server, DERP and STUN. It starts
two independent networks with overlapping addresses and node IDs. It exercises
interactive authorization against local fixtures, restart after an abrupt
host exit, profile lock release, TCP and UDP probes,
logout and shutdown. A second fixture runs two real Mesh Talk nodes over
separate helper processes with no LAN roster, then logs out with an open
stream. The managed fixture exercises binding, rejection, device and account
messages, a multi-segment account reply, a real direct connection, direct
route loss, fallback, revocation, restart, stale enrollment and wrong-fingerprint
rejection. The [packet budget](#embedded-tcp-packet-budget) fixture checks
both address families under size-dependent loss.
No live Tailscale account is needed. Dependencies may need downloading.
To verify relay-only classification, run the following from the helper
directory. The environment variable applies only to this test process.
Repeat without it to observe the default path. The initial and reverse
paths may differ as the peers discover a direct route.

```sh
TS_DEBUG_ALWAYS_USE_DERP=true go test -mod=readonly -tags ts_omit_logtail -run '^TestEmbeddedNodes$' -count=1 -v .
```

The test removes private build output and reuses the Rust workspace cache
for the core unit-test executable.

### Desktop recovery and coexistence check

On a desktop development machine with the native toolchain also run

```sh
MESH_TSNET_DESKTOP_CHECK=1 node --test tools/mesh-talk-net-tailscale/check.test.mjs
```

The additional test starts the native desktop command owner and a second
Mesh Talk peer on an isolated control server. The first helper exits abruptly
without running cleanup. The test waits for a replacement without UI input,
delivers a DM over the original pin, checks enrollment continuity and
disconnects. Only the Go test binary contains the crash trigger.

For a live coexistence check, keep the host client connected. Compare its
backend state, account, tailnet, device ID, addresses, DNS configuration,
default route and routes to existing peers across startup, sign-in, recovery
and shutdown. Record equality only. Do not export raw status, login links
or device identifiers. Check approval in the official browser flow separately.
An isolated controller cannot establish real-account ACLs or DERP reachability.

## Manual enrollment

Running the host explicitly starts an additional device. Use a trusted helper,
a new private absolute profile directory outside the checkout, and a distinct
hostname. On Windows use the corresponding .exe names. Run from this directory:

```sh
target=$(rustc -vV | sed -n 's/^host: //p')
node desktop.mjs stage --target "$target"
cargo run --locked --manifest-path host/Cargo.toml -- \
  "$PWD/../../tmp/tsnet/$target/mesh-talk-net-tailscale-$target" "$HOME/.mesh-talk-tsnet-lab" mesh-talk-lab
```

The optional final argument selects a trusted HTTPS control server. Plain HTTP
is limited to IPv4 loopback for the local fixture. Each control URL gets an
independent private subdirectory. Keep the same spelling to reuse the login.
The helper holds an exclusive writer lock and lets tsnet persist its device
state there. Protect that directory as a credential. Never reuse the system
daemon's directory or share a profile across OS users. This prototype uses
file-backed state, without a desktop keychain integration.

Enter one command per line after `ready`:

| Command | Effect |
| --- | --- |
| `login` | Show the current private authorization link. Retry if still pending. Open it locally and approve the intended account. Never log or share the link. |
| `status` | Inspect state, this node's ID and addresses, and up to 256 visible peers. Peer visibility conveys no Mesh Talk authorization. |
| `listen tcp PEER_ID` | Arm one incoming diagnostic listener for the selected node. |
| `answer` | Accept one connection within 15 seconds and verify its Tailscale identity and test frame. |
| `probe tcp PEER_ID` | Send a fixed test frame to the other host and require its reply. Both commands also support `udp` in place of `tcp`. |
| `stop` or EOF | Close the child and keep the saved login. |
| `logout` | Sign out this running node and exit after successful logout. |

For a two-machine check, sign into the same test tailnet, select the opposite
node ID on each host and permit the diagnostic port 47479 in the tailnet policy.
Run `listen` and `answer` on the receiver, then `probe` on the sender. Inspect
the host VPN and DNS configuration separately before and after the test.

## Managed nodes and route selection

Enable the `embedded-tailscale` feature on `mesh-talk-core` in a headless
consumer. This only includes the Rust adapter. Supply the trusted helper
separately. Enroll as described above, using `EmbeddedTailscale::start`,
`login_url` on user request, and `status` to check for `Running`.
Keep the normal Mesh Talk reception and delivery owners running.

The following sequence assumes an enrolled helper, a configured Mesh Talk
node and a signed contact announcement verified through an independent
trusted channel. Repeat authorization on the other device.

```rust
let mut manager = node.attach_tailscale(helper).await?;
let directory = manager.refresh().await?;
// The host presents directory.peers and obtains a stable node ID.
manager.bind(&selected_id, &trusted_announcement).await?;
let device = trusted_announcement.public();
node.send_dm(&device.user_id(), b"hello").await?;
let (route, progress) = node.sync_auto(&device, conversation).await?;
// Keep the manager for the profile lifetime.
manager.unbind(&selected_id);
manager.stop().await?;
```

`refresh` reads up to 256 peers from this embedded instance. A host name,
address or online indicator alone grants no access. The online flag is
advisory. A node can be reachable even if presence is stale. The active
list is available through `bindings()`. One node ID maps to one pinned
device. Conflicting assignments require explicit removal. Refresh removes
bindings absent from the returned list, including a truncated list.
The manager checks the local node ID and peer inventory again before dialing.
The receiver checks the connecting node with its own LocalAPI and enforces
the selected Mesh Talk identity during Noise authentication.

Live grants belong only to this manager. They expire on unbind, stop, logout
or drop. Normal signed account proofs survive under the existing profile
owner. Stopping keeps the Tailscale enrollment. Use `logout()` instead of
`stop()` to sign out. Revocation closes the embedded route. Previously
accepted messages retain the ordinary delivery policy, including eligible
direct and post-office paths.

For bound devices, normal message delivery and receipt recovery try the
existing direct path first. If absent, unreachable or still connecting
after three seconds, the same operation may dial the embedded network.
An identity mismatch, policy rejection or explicit local capacity failure
does not trigger fallback. Each new attempt prefers direct again. No
second message is enqueued. Existing post-office scheduling is independent.
`sync_auto` exposes the selected route and a bounded turn for a known
conversation, including groups. Callers still own subsequent group turns.

One notification stream occupies one of the eight bridge slots. The
remaining seven are shared by incoming and outgoing sessions. Waiting
for inbound connections does not block commands. An eight-entry queue
serializes host operations. Cancelling a send discards its reply without
misaligning later commands. The manager adds no periodic peer probes.
Binding changes wake the existing delivery worker and change the affected
peer's retry snapshot without advertising LAN presence.

### Path evidence and pending replies

**Test path** samples an active binding on demand. The helper resolves the
approved node ID once in its own network. Lookup and discovery share one
three-second deadline. If the first ping is still pending after one second,
the helper sends one more to the same target. Either reply can win. The
helper cancels outstanding requests and waits for them to exit. A lookup
timeout means no ping was sent. A missing pong leaves the path undetermined.
Neither result changes delivery, route selection or the binding.

Only a returned endpoint, peer relay or DERP region identifies the sample's
path. A configured home region gives no such evidence. The panel receives
the outcome, whether a second ping was issued and the winning ping's own
round-trip time when available. Refresh clears the sample. Endpoints, relay
names, account details and raw errors stay out of this diagnostic.

Small probes can succeed while full TCP segments stall. For a controlled
comparison, run the same transfer with and without loss of oversized
packets. Compare direct and DERP byte counters only on otherwise idle,
isolated nodes. Their totals include traffic from all peers.

An interactive account DM or a sealed receipt can travel as one signed
record on the authenticated embedded stream. The outgoing authorization
view must export that exact event for this device. The sender uses the
existing follow-up frame and asks for durable Have without first exchanging
conversation inventories. A missing parent can prevent acceptance. If Have
is negative, use ordinary range repair on the same stream within the same
deadline. A failed exchange leaves the original work with the delivery
owner. Sibling copies, files and retained DM repair use reconciliation.

On the first embedded-only interactive send, start the payload before
pulling its receipt. A positive Have qualifies storage of that record alone.
Use the same stream to pull signed receipts. While a receipt is outstanding,
the details can show the device's storage report. Only a validated recipient
receipt confirms delivery.

Keep this scheduling policy when a previous direct address is
cached but its discovery evidence has expired. A fresh post-office
introduction cannot refresh that address. A signed receipt for an incoming
message can still travel on its own stream.

If the only current route is embedded, a dial deadline, interrupted TCP
connection or exchange timeout can return the original pending event to
the delivery worker. It must still lack progress and custody. Two attempts
use normal peer backoff. Two more wait at least 20 and 45 seconds respectively
after the preceding failure unless an interface change wakes them earlier.
The extra waits cover silent outages where the host sees no interface change.
Every attempt requires the same binding revision and fresh permission.
Each uses a new stream. Identity and policy failures do not qualify.

Message details show when a retry was scheduled or paused. Only a real
deadline can be reported as a timeout. After exhaustion, the message remains
pending. A newly approved binding reconsiders up to 16 recent destinations
for that device. Refreshing an unchanged binding or testing a path cannot
restart the budget. Other delivery paths retain their own eligibility.

The two-process test starts a receiver's helper before its Mesh Talk listener.
The sender must schedule the interrupted dial and obtain the original
receipt after the listener returns, with its binding untouched.

Run the longer outage checks separately with
`cargo test -p mesh-talk-core --lib embedded_blackout_recovers_ -- --ignored`.
It interrupts the stream supplier for 20 seconds, 60 seconds and two separate
intervals, then requires authenticated loopback delivery and a signed receipt
for the original ID. Real cross-network traffic still needs separate testing.

### Embedded TCP packet budget

An outer link with a 1280-byte MTU can lose full-sized inner packets
after encapsulation if a later hop discards fragments. The helper reserves
80 bytes for WireGuard, UDP and outer IPv6. The remaining 1200 bytes align
to a 16-byte padding boundary. Keep the virtual interface at its ordinary
MTU so that the userspace IPv6 stack can still connect.

For TCP port 47480 the helper limits the peer's maximum segment size (MSS)
as seen by the local sender. The ceilings are 1160 bytes for inner IPv4
and 1140 for inner IPv6, before TCP options. Each upgraded helper protects
its own outbound data on both accepted and dialed streams. Upgrade both
ends for bidirectional coverage. Tailscale can switch between direct UDP
and DERP during a stream, so both use the same conservative budget.

The pinned tsnet version exposes no pre-connect MSS setting on both socket
paths. Install the private inbound hook once after Tailscale policy and
before netstack. Preserve the preceding filter verdict. Only an ordinary
SYN or SYN-ACK with an excessive MSS needs a private copy of at most 100
bytes. Never change the borrowed packet, raise a lower limit or retain
headers. There is no per-peer cache, extra probe, background task or host
network change. Recheck this hook and the encapsulation budget when
updating tsnet.

`TestEmbeddedNodes/mesh_packet_budget` admits small exchanges and discards
segments whose padded wire size exceeds 1280 bytes. Both sides must pass
large segments, transfer the exact payload and incur zero oversize drops.
`TestMeshSegmentLimit` checks option parsing, preservation of the checksum
and prior policy decisions. These tests do not cover every path MTU or
prove the cause of a timeout on another network.

## Mesh Talk core

The host library exposes explicit, one-shot connections. The normal CLI does not start them automatically. A caller must independently
select a tailnet node ID and a trusted Mesh Talk device public identity.
Both Mesh Talk peers must have called `configure_privacy` with their signed
account announcements. Identity-only nodes cannot supply the author proof.

1. Call `listen_mesh(sender_node_id)` on the receiver. Once armed, await
   `accept_mesh()` and pass the stream to `Node::serve_overlay` with the
   expected sender's Mesh Talk public identity.
2. Call `dial_mesh(receiver_node_id)` on the sender. Pass the stream and
   expected receiver identity to `Node::send_overlay_dm` or
   `Node::sync_overlay` for a known conversation.
3. Keep both helpers alive until the stream finishes. A new exchange needs
   a fresh stream. Logout closes active streams before the node leaves the
   tailnet. The remote host still needs a deadline in case the network fails.

Only the embedded stack listens on TCP 47480 for Mesh Talk. The helper
verifies inbound tailnet identities with its own LocalAPI. Each accepted or
dialed stream gets one ephemeral IPv4 loopback listener. The host must
present a random single-use 32-byte credential from the private pipe within
five seconds. There are at most eight handoffs or active bridges per helper.
A rejected or cancelled handoff closes the stream. The helper forwards
opaque bytes and closes both directions when either leg ends.

The core pins the remote device in Noise, applies privacy and account binding
checks, and uses the ordinary guarded event projection and reception owner.
Signed account proofs may be retained. The bridge supplies no discoverable
IP address or LAN session. This sync-only entry point accepts bounded paged
conversation exchanges. It never dispatches pairing, calls or LAN services.
`sync_overlay` reports `Complete`, `More` or `Limited` for a bounded turn.
The last two outcomes permit a later turn on a fresh stream. Neither proves
that the whole conversation has converged. Keep the normal node reception
runtime active to process group membership and decrypt incoming group events.
Membership changes can invalidate a cursor mid-turn. Discard that stream
and retry reconciliation with a fresh view within the caller's retry budget.
Never infer completion or resubmit a message from a failed turn.

The send result distinguishes durable local acceptance (`id`) from a remote
durable-have acknowledgement (`remote_stored`). A missing acknowledgement
leaves the existing event in normal recovery. Do not submit the same text
as a new event.
Ordinary delivery recovery may use other eligible routes. Selecting this
stream does not establish a persistent overlay-only delivery policy.

## Desktop releases

The [release workflow](../../.github/workflows/release.yml) stages one binary
per Rust target using Go 1.27.5 and the checked-in module checksums. The
module's feature selector resolves the tsnet minimum plus the capabilities
listed in [platform.mjs](platform.mjs). Keep userspace networking, direct
UDP, NAT traversal, port mapping, DERP, Tailnet Lock and policy support.
Exclude host routing, SSH, Serve, Taildrop, self-update and log uploads.
The Intel Mac build limits inlining outside WireGuard and the crypto packages
to fit the legacy-compatible installer. Measure direct and relayed throughput
on Intel when changing this profile.
Changing the dependency or feature list requires the isolated network test
against the exact stripped build. Its control server uses a separate test build.

Run `desktop.mjs stage --target TRIPLE` before preparing the Tauri configuration.
The staged helper and dependency notices live in `tmp/tsnet/TRIPLE/`. On macOS
the helper is signed before its digest is computed. The desktop build receives
that digest as `MESH_TALK_TSNET_SHA256`. With the same variable set,
`desktop.mjs verify --target TRIPLE` checks the staged desktop, helper and
notices, including the offline protocol on matching hosts. Cross-compilation
only proves the file checks. Use an installed native build for the protocol
check on each architecture.

Follow the [release size and verification rules](../../docs/updates.md#release-binary-size)
for manual installers, signed updates and deltas. A plain source build and
the headless relay have no release staging step. Shipping the helper never
enrolls a device or starts a second VPN on the host.

## Local installers

Use a clean development checkout with the desktop build prerequisites,
frontend dependencies, Go and Rust installed. Run the following from the
repository root on the target platform. On macOS also install Python 3.11+
and librsvg for the [DMG tools](../../docs/updates.md#manual-package-size-budgets).

```sh
node --test tools/mesh-talk-net-tailscale/platform.test.mjs
node tools/mesh-talk-net-tailscale/desktop.mjs check --target aarch64-apple-darwin
node tools/mesh-talk-net-tailscale/desktop.mjs package
```

| Rust target suffix | Default local installer | Other formats |
| --- | --- | --- |
| `apple-darwin` | ad-hoc signed app and compressed DMG | `--debug` builds only the app |
| `pc-windows-msvc` | NSIS | `--bundle msi` on Windows |
| `unknown-linux-gnu` | DEB | `--bundle rpm` or `--bundle appimage` with the corresponding system tools |

Both `aarch64` and `x86_64` prefixes are accepted. The optional
`x86_64-pc-windows-gnu` target is for cross-build checks. Use an NSIS
installation with `Include/Win/RestartManager.nsh` (available in 3.11).
`check` inspects only the helper header for a foreign target. Native checks also exercise the
offline pipe protocol. A foreign `package --target TRIPLE` additionally
needs the full Rust target, linker and platform SDK. Use a separate Cargo
target directory for local installers. See the bundle paths printed by the
builder. Add `--debug` for faster smoke tests. Compare sizes only within the
same target, profile and installer format.

The temporary Tauri configuration supplies the helper and
`Tailscale-NOTICES.txt` from the target's Go dependencies. On macOS the
builder signs the helper before pinning its SHA-256 and checks its bytes
after sealing the app. Re-signing a helper can change its digest. Local
packaging does not publish, notarize or sign updates.
These builds share the desktop application identity. Use a disposable host
or an isolated installation path to avoid replacing an existing installation.

For a component comparison, build the same sources and Go toolchain with
the previous `ts_omit_logtail` tag alone and with the release profile. Use
`CGO_ENABLED=0`, `-buildvcs=false`, `-trimpath` and `-ldflags="-s -w"` in
both builds. The Go 1.27.5 reference sizes below include macOS ad-hoc signing
and exclude notices and installer compression.

| Target | Previous bytes | Release bytes | Reduction |
| --- | ---: | ---: | ---: |
| macOS ARM64 | 20,710,048 | 16,865,664 | 18.6% |
| macOS x64 | 22,519,568 | 17,540,080 | 22.1% |
| Windows ARM64 | 20,801,536 | 16,851,456 | 19.0% |
| Windows x64 | 22,764,032 | 18,438,144 | 19.0% |
| Linux ARM64 | 20,840,608 | 16,777,376 | 19.5% |
| Linux x64 | 22,499,488 | 18,034,848 | 19.8% |

Include the target's notices in the installed footprint. For download
comparisons use matching release builds with the
[publication settings](../../docs/updates.md#manual-package-size-budgets).
Debug builds and standalone gzip estimates cannot establish installer sizes.

Mount the DMG and copy the app, install the DEB or RPM, run the AppImage,
or install the Windows package in a test environment. Run only the new
candidate with the following argument, with no other flags.

```sh
"/path/to/mesh-talk.app/Contents/MacOS/mesh-talk" --verify-embedded-tailscale
/usr/bin/mesh-talk --verify-embedded-tailscale
```

On Windows use PowerShell to wait for the GUI executable and read its status.

```powershell
(Start-Process -FilePath 'C:\path\to\mesh-talk.exe' -ArgumentList '--verify-embedded-tailscale' -Wait -PassThru).ExitCode
```

Exit zero requires a regular sibling executable with the embedded digest,
a compatible handshake and a clean stop. The probe runs before desktop
startup, without a profile, browser, login or system VPN changes. In a
disposable installation, remove the helper and require a nonzero exit.
Reinstall, verify again and check that uninstall removes the helper.
Record native installation, emulation and static inspection separately.

## Isolation and limits

The standalone host starts only on explicit launch. Desktop recovery is opt-in.
The Rust caller serializes requests with a 20-second deadline, retires a child
on cancellation or protocol failure, and waits for normal shutdown. Control
requests are bounded to 8 KiB and replies to 256 KiB. The helper uses the
instance's own LocalAPI and a pinned tsnet subsystem to dial its userspace
stack directly. Generic dialing can fall back to the OS. Recheck this unstable
subsystem on every dependency update. Host and embedded nodes still share the
physical network. Diagnostic uploads are disabled for the experiment.

Diagnostic probes carry no application content. The separate Mesh Talk port
is for pinned sessions. Automatic contact pairing and large-file transfers remain separate work. Before shipping,
verify real dual-account coexistence, controller policies, blocked UDP and relay
behavior, idle resource use and signed installer sizes. Future pooled
sessions must be scoped to their network instance.

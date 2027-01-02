# macOS post-office boot service

A post office that must survive a reboot runs as a **LaunchDaemon**, with
`RunAtLoad` and `KeepAlive`. The older LaunchAgent runs only in the logged-in
user's GUI session: it does not run before login or after logout and does not
satisfy unattended boot. The daemon plist is owned by
root, but `UserName` runs the node as the ordinary service user. The encrypted
keystore, password file, and indexed `profile.db` remain in
`~/.local/share/mesh-talk-post-office`; logs are in
`~/.local/state/mesh-talk-post-office`. Never replace an existing password
file or keystore during an update.

The service must use `--password-file`; never put the keystore password in
`--password` process arguments or in a plist. The installer sets the data
directory to mode `700` and its password file to owner-only mode `600`.

## Build, install, and update

Preserve the [indexed office budget](../network/post-office-federation.md#verify-the-indexed-office-budget)
on updates. For an existing 1 GiB office, export
`MESH_TALK_INDEXED_RELAY_MIB=1024` before building. Run the linked
`upgrade` check before replacing the executable, including direct swaps.

From the desired source revision on a Mac, build the Intel release binary with
the same stable toolchain for Cargo and rustc:

```bash
rustup target add --toolchain stable x86_64-apple-darwin
RUSTC="$(rustup which --toolchain stable rustc)" \
  "$(rustup which --toolchain stable cargo)" build --locked --release \
  --target x86_64-apple-darwin -p mesh-talk-core --bin mesh-talk-node
file target/x86_64-apple-darwin/release/mesh-talk-node
```

For Apple Silicon, use `aarch64-apple-darwin` for both the target and artifact
path. The repository's `services/native-post-office/install-post-office-macos.sh` has two phases:

1. As the service user, run `prepare` with a staged binary, relay name and
   ports. It verifies the binary, preserves existing identity and queued mail,
   creates a password only for a new relay, and writes a private staged plist.
2. Interactively run `activate` on that Mac. It asks for administrator
   authorization, installs a root-owned plist in `/Library/LaunchDaemons`,
   stops the old per-login agent if present, and starts the boot service.

Managed post offices use dedicated UDP **47478** on every host and also
participate on shared LAN UDP **47474**. The installer supplies both defaults
and fixes the main TCP listener at **47479**. Preparation and activation reject
other main TCP or discovery ports before changing service state. Desktop
apps use UDP 47474; routed inventories probe both role ports. Different hosts
are distinguished by IP, so their post offices do not need different ports.
The raw CLI permits custom ports for isolated test networks; those endpoints
require explicit discovery and are outside the managed deployment contract.
The signed discovery response advertises TCP 47479. Federated offices use
that same listener for authenticated exchanges.

Example for the Intel relay on LAN X (paths and addresses are deployment-specific):

```bash
ssh mac2015 'install -d -m 700 "$HOME/.local/state/mesh-talk-post-office"'
scp target/x86_64-apple-darwin/release/mesh-talk-node services/native-post-office/install-post-office-macos.sh relays.conf mac2015:~/.local/state/mesh-talk-post-office/
ssh mac2015 'bash ~/.local/state/mesh-talk-post-office/install-post-office-macos.sh prepare \
  --binary ~/.local/state/mesh-talk-post-office/mesh-talk-node \
  --name mac2015-post-office --port 47479 --discovery-port 47478 \
  --lan-announce-port 47474 --bridge \
  --federation-config ~/.local/state/mesh-talk-post-office/relays.conf'
ssh -tt mac2015 'bash ~/.local/state/mesh-talk-post-office/install-post-office-macos.sh activate'
```

For an update, repeat the build, transfer, `prepare`, and `activate` commands
with the same service user, ports, name, and trust manifest. `prepare` installs
and validates `~/.local/bin/mesh-talk-node.next`, then replaces the binary with
`mv`; `activate` restarts the daemon. It preserves the existing password,
keystore, and queued relay data. If existing state has no password file, recover
the original password instead of creating a new relay identity.

`prepare` also preserves the installed executable's code-signing identifier
when updating an ad hoc or unsigned local build. A first local installation uses
`com.octopusgarage.mesh-talk.node`. Publisher-issued signatures are preserved,
and signature verification must succeed before the installed executable is
replaced. The code-signing identifier is separate from the cryptographic relay
device ID: both need continuity, but preserving the keystore alone does not
preserve macOS's local-network permission tracking. See Apple's
[local network privacy guidance](https://developer.apple.com/documentation/technotes/tn3179-understanding-local-network-privacy).

Use `prepare` for updates rather than copying a freshly linked executable over
the installed binary. After restarting, check actual LAN discovery as well as
the TCP listener and routed signed query. A running service or a successful
Tailscale connection does not prove that LAN multicast is working. If an older
manual update changed the signing identifier, preserve the identifier from the
known working binary backup when preparing the repair; do not disable
system-wide local-network privacy.

Example for the reciprocal relay on another LAN:

```bash
scp target/aarch64-apple-darwin/release/mesh-talk-node mac2015:~/.local/state/mesh-talk-post-office/mesh-talk-node-arm
ssh mac2015 'scp ~/.local/state/mesh-talk-post-office/mesh-talk-node-arm mac-mini:/Users/stella/.local/state/mesh-talk-post-office/'
ssh mac2015 'scp ~/.local/state/mesh-talk-post-office/install-post-office-macos.sh ~/.local/state/mesh-talk-post-office/relays.conf mac-mini:~/.local/state/mesh-talk-post-office/'
ssh -tt mac2015 'ssh -tt mac-mini bash /Users/stella/.local/state/mesh-talk-post-office/install-post-office-macos.sh prepare \
  --binary /Users/stella/.local/state/mesh-talk-post-office/mesh-talk-node-arm \
  --name mac-mini-post-office --port 47479 --discovery-port 47478 \
  --lan-announce-port 47474 --bridge \
  --federation-config /Users/stella/.local/state/mesh-talk-post-office/relays.conf'
ssh -tt mac2015 'ssh -tt mac-mini bash /Users/stella/.local/state/mesh-talk-post-office/install-post-office-macos.sh activate'
```

Both commands use the same public manifest; each host keeps its own private
identity and listener configuration. Preparation validates the manifest and
copies it to `~/.local/share/mesh-talk-post-office/federation.conf`; the daemon
uses that persistent absolute path. Enrollment/revocation changes require
redistributing the updated file and restarting every affected relay. A file edit
alone does not revoke running sessions. Existing `--federation-peer` flags remain
supported when no manifest is supplied.

If the only physical route between two sites fails, the local relay retains
encrypted outgoing mail within its retention and capacity limits until a route returns.

## Approved network membership

To use automatic member discovery instead of a shared pin list, issue this
relay's membership on the offline enrollment workstation using the
[network administration workflow](../network/post-office-federation.md#automatic-membership-in-an-approved-network).
Keep its existing device identity and password. Prepare with `--relay-network
/path/network.policy --relay-membership /path/relay.membership`, optionally
repeating `--relay-seed <fingerprint>@<ip>:47478` for routed sites. These replace
`--federation-config`/`--federation-peer`; no explicit
`--bridge` is needed. Preparation verifies public approval before changing
installation state and persists both public files beside the relay keystore.
The daemon uses their absolute paths after staging files are removed. Use the
existing interactive `activate` step to restart the service after policy changes
or certificate renewal. Never install `authority.key` on a relay. Preparation
validates the certificate's public approval; startup additionally verifies it
matches the loaded persistent device identity before opening network listeners.

## Migrate the legacy LaunchAgent

The old job is `gui/<service-user-uid>/com.octopusgarage.mesh-talk.post-office`;
its plist is
`~/Library/LaunchAgents/com.octopusgarage.mesh-talk.post-office.plist`.
Inspect it as the service user in that user's logged-in GUI session:

```bash
launchctl print "gui/$(id -u)/com.octopusgarage.mesh-talk.post-office" 2>/dev/null || true
if [ -f "$HOME/Library/LaunchAgents/com.octopusgarage.mesh-talk.post-office.plist" ]; then
  plutil -lint "$HOME/Library/LaunchAgents/com.octopusgarage.mesh-talk.post-office.plist"
fi
```

Activation rejects a staged job with a missing or overridden managed log
directory before requesting administrator privileges. It waits up to 30 seconds
for a listening record from the new launch. A timeout leaves the job installed.
Check the loaded system job for `MESH_TALK_SERVICE_LOG_DIR` and compare its
arguments with the staged plist before reactivation. Preserve existing federation
peers and service options when preparing an update.

After preparing and activating the matching node and installer, inspect
`~/.local/state/mesh-talk-post-office/service.log` and `service.previous.log`
for the latest node output. Together the two volumes hold at most 512 KiB.
An older installation's stdout and stderr files remain in place for review.
Service launch and exit status are also available through `launchctl print`.
If the files stop growing despite expected output, look for the fixed write-failure
notice with `log show --last 1h --predicate 'eventMessage CONTAINS "Mesh Talk post-office service log unavailable"'`.
After storage recovers, the next output records how many entries were dropped.

`prepare` writes `~/.local/state/mesh-talk-post-office/LaunchDaemon.plist`;
`activate` installs it at
`/Library/LaunchDaemons/com.octopusgarage.mesh-talk.post-office.plist` and
unloads the old GUI job. After verifying the system job below, remove the old
agent plist so the next GUI login cannot load a competing relay:

```bash
launchctl bootout "gui/$(id -u)/com.octopusgarage.mesh-talk.post-office" 2>/dev/null || true
rm -f "$HOME/Library/LaunchAgents/com.octopusgarage.mesh-talk.post-office.plist"
```

## Check and operate

Check boot-service state, credentials, and listeners as the service user:

```bash
sudo launchctl print system/com.octopusgarage.mesh-talk.post-office
lsof -nP -iTCP:47479 -sTCP:LISTEN
lsof -nP -iUDP:47478
shasum -a 256 ~/.local/bin/mesh-talk-node
chmod 600 "$HOME/.local/share/mesh-talk-post-office/password"
stat -f '%Su %Sp %N' "$HOME/.local/share/mesh-talk-post-office" "$HOME/.local/share/mesh-talk-post-office/password"
```

The owner must be the service user; permissions must be `drwx------` on the
data directory and `-rw-------` on the password file. The daemon plist contains
the password file's absolute path, never the secret. To restart the installed
service after an update or configuration change:

```bash
sudo launchctl kickstart -k system/com.octopusgarage.mesh-talk.post-office
sudo launchctl print system/com.octopusgarage.mesh-talk.post-office
```

The LaunchDaemon restarts the process after a crash and after boot, before a
user logs in. Tailscale availability is separate: a relay may start before its
VPN is ready, and its federation loop retries until the routed path returns. To
verify an actual reboot, restart one machine at a time and recheck the system
launchd job, signed discovery, configured listeners, and an encrypted message.

Relays see authenticated device/IP connections, pseudonymous mailbox and event
IDs, timing, counts, and size buckets; trusted federation peers can correlate
the same mailbox across sites. Legacy relay-specific queues do not replicate.
Version-3 federation reconciles reachable trusted relays opportunistically;
using several relays does not guarantee replicated custody or delivery after a
route loss. See [relay metadata privacy](../network/post-office-metadata-privacy.md) for
trust, retention, and deletion limits.

## Cross-machine delivery test

From a Mac on the same LAN, build the CLI with `cargo build -p mesh-talk-core
--bin mesh-talk-node`.

Managed startup logs report readiness and capacity. To find the relay ID,
use `/peers` on an interactive node on the same trusted LAN after discovery.
In `peer <id> <name> <address>`, take the first field after `peer` for the
installed endpoint. Compare it with the previously recorded ID on updates.
A display name alone does not authenticate the relay.

Run the Python tests on a Unix host with the full 32-character relay
device ID. The fixture uses a separate UDP port for disposable identities,
including the second relay. `--discovery-port` selects the installed relay's
multicast port (default 47474). Participants only listen there for signed
announcements from the specified relay. They never reply on that port.
This checks relay discovery and delivery in the participant-to-relay direction.
It does not check whether the installed relay discovers participants by multicast.

```bash
python3 scripts/e2e/post-office-lan.py --ssh-host mac2015 --relay-id <relay-device-id>
python3 scripts/e2e/post-office-lan.py --ssh-host mac2015 --relay-id <relay-device-id> --file-roundtrip
python3 scripts/e2e/post-office-lan.py --ssh-host mac2015 --relay-id <relay-device-id> --multi-relay
```

The test creates disposable Alice and Bob identities, checks discovery of the
installed relay, sends a DM and a private channel event while Bob is offline,
stops Alice, and restarts Bob to verify
both deliveries. It leaves the installed relay identity and queued data intact.
The file roundtrip variant proves that the offer reaches Bob through the
installed relay after Alice stops. This older harness queries Bob's local
attachment consent when Alice returns and transfers the bytes while both peers
are online; that overlap is a harness limitation, not a current protocol
requirement. The Python file roundtrip does not prove that file bytes crossed
the relay.

The Python fixture waits for a write to `profile.db` or its WAL. This only
helps time the sender shutdown. Other traffic can update both files, and
the legacy relay log may remain unchanged. Check exact recipient content
for delivery and use separate receipt evidence for per-relay custody.

The Python `--restart-relay-before-drain` check requires the service user and
a system LaunchDaemon with KeepAlive enabled. It checks that the system job
PID owns TCP 47479 and runs the installed executable before sending SIGTERM.
It then waits for a different PID to satisfy both checks. The ignored
mac2015 Rust test defaults to the legacy LaunchAgent. To test the daemon,
select `MESH_TALK_E2E_MAC2015_SERVICE=system` for the current LaunchDaemon.
Only `system` and `legacy-agent` are accepted selector values.

```bash
python3 scripts/e2e/post-office-lan.py --ssh-host mac2015 --relay-id <relay-device-id> --restart-relay-before-drain
MESH_TALK_E2E_MAC2015_RELAY_ID=<relay-device-id> cargo test -p mesh-talk-core --lib mac2015_post_office_delivers_file_bytes_after_both_peers_go_offline -- --ignored --nocapture
```

The ignored Rust LAN test covers that final handoff. It discovers the signed
announcement from the installed mac2015 relay, keeps Bob offline while Alice
uploads the file offer, then drains the offer and obtains Bob's authenticated
consent. It stops Bob before any chunks arrive, uploads the encrypted chunks to
mac2015, stops Alice, restarts the relay, and checks that Bob recovers the exact
file bytes. This is a deliberate test harness sequence: Bob must briefly be
online to approve the offer and answer Alice's direct consent query.

For the installed **system LaunchDaemon**, run the same Rust test explicitly
in system mode. Its SSH restart uses `sudo -n`; the SSH service user must already
have administrator authorization permitting that command noninteractively.
An interactive `sudo -v` in another SSH session does not necessarily authorize
this session. Confirm the site's approved sudo policy first; this test neither
prompts for nor transmits an administrator password. It restarts the installed
relay, so run it in an agreed service-maintenance window:

```bash
MESH_TALK_E2E_MAC2015_SERVICE=system \
MESH_TALK_E2E_MAC2015_RELAY_ID=<relay-device-id> \
  cargo test -p mesh-talk-core --lib \
  node::delivery_runtime_tests::mac2015_post_office_delivers_file_bytes_after_both_peers_go_offline \
  -- --ignored --exact --nocapture
```

The test authenticates consent for the exact offer over Noise, closes Bob's
listener, and requires the relay to confirm durable custody of every encrypted
chunk within 30 seconds before dropping Alice. Custody must still leave sender
completion false. It restarts the system job, then requires Bob to recover the
exact bytes within 30 seconds with Alice absent, saves the file, compares its
SHA-256, and checks the recipient's durable completion record bound to Alice
and the exact final chunk. Completion is observed at the recipient while Alice
remains stopped; this is **not** a sender-observed delivery confirmation or a
test of federated return controls. The command is an executable acceptance
procedure, not evidence that it has been run against a particular installation.

The current protocol carries signed, exact-offer consent and verified-save
completion through version-3 encrypted federated opaque mailboxes. Sender and
recipient need no direct route or simultaneous online overlap for those
controls. Each must eventually reach an eligible relay. An eligible relay can
take custody of encrypted chunks while consent is pending. Recipient approval
authorizes retrieval for the exact offer, and a verified save produces a
separate signed completion. Delivery depends on reachable federation and
retained data. With the debug binaries and SSH fixtures prepared as described
in `scripts/e2e/four-machine-tailnet.py`, installed-federation mode verifies the
saved file's SHA-256 in the federated setup:

```bash
MESH_TALK_E2E_INSTALLED_RELAYS=1 python3 scripts/e2e/four-machine-tailnet.py
```

For a recovery check covering recipient approval and sender delivery status, build the `network-acceptance` and `mesh-talk-node` debug binaries
for the hosts listed in the recovery script's header, then run:

```bash
python3 scripts/e2e/federation-recovery.py
```

This rig uses disposable relays. It stops the preferred relay, verifies the
Windows relay cannot dial the far relay directly, and exercises the surviving
R→Q→S topology. It queues a 130,000-byte attachment, restarts the sender before
recipient approval, waits for file readiness, saves the file and checks its
SHA-256. It also requires the sender's `file-sent <card-id>` query to return
`file-sent true`. This query reports the sender's delivery state. The fixture
does not isolate the file's transport path or independently observe a signed
verified-save control crossing federation. The intermediary restart exercises
a separate queued DM after the file checks.

The installed-federation rig verifies the saved bytes and does not restart
the system service or check sender delivery status. The recovery rig uses
disposable processes. Use the system-service Rust procedure above for
installed relay restart and recipient completion evidence.

The multi-relay variant starts a disposable second post office on the test Mac,
checks that both peers discover it and mac2015, observes a profile write on the
elected relay and verifies offline recovery at the recipient. It does not
identify the custodian with a signed receipt. This
legacy mailbox-only variant removes its disposable relay and does not configure
federation, so its result does not establish replicated custody. Current equal
bridge relays use the shared trust manifest described in
[the federation guide](../network/post-office-federation.md).

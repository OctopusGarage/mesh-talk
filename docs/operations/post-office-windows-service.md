# Windows post-office service

The machine reached through SSH alias `windows10` currently runs Windows 11
Home. Its `MeshTalk-PostOffice` Scheduled Task runs the headless
relay as `SYSTEM` at boot. The default installer path is
`D:\ProgramData\MeshTalk\PostOffice\mesh-talk-node.exe`; its keystore, password
file, indexed `profile.db`, and `node.lock` are in the `data` subdirectory. TCP 47479
serves peers; its dedicated signed-query UDP port is 47478 (the managed post-office port on every platform) and it announces
to clients on the shared LAN port 47474. Federated offices share the same
TCP listener. The installer allows inbound TCP 47479 and UDP 47478 from
`LocalSubnet` on all network profiles.
Shared-port LAN announcements on UDP 47474 depend on the host's existing
firewall policy.

The task passes `--password-file`, never a password argument. The installer
creates a random password on the Windows host only on first installation and
restricts the relay directory to `SYSTEM` and local `Administrators`. Preserve
the password file and keystore together: replacing either changes or locks out
the relay identity. The installer refuses to generate a new password when it
finds existing relay state without the original password file. Back up the
whole data directory if durable custody matters.

## Build, install, and update

Preserve the [indexed office budget](../network/post-office-federation.md#verify-the-indexed-office-budget)
on updates. For an existing 1 GiB office, export
`MESH_TALK_INDEXED_RELAY_MIB=1024` before building. Capture staged
`--help` on Windows and run the linked `upgrade` check before stopping
the task, including for direct executable replacements.

On an Apple Silicon Mac with the project-compatible stable Rust toolchain and MinGW installed:

```bash
rustup target add --toolchain stable x86_64-pc-windows-gnu
RUSTC="$(rustup which --toolchain stable rustc)" \
  CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
  cargo \
  build --release --target x86_64-pc-windows-gnu \
  -p mesh-talk-core --bin mesh-talk-node
scp target/x86_64-pc-windows-gnu/release/mesh-talk-node.exe \
  windows10:'D:/mesh-talk-node.next.exe'
scp services/native-post-office/install-post-office-windows.ps1 \
  windows10:'D:/install-post-office-windows.ps1'
scp relays.conf windows10:'D:/mesh-talk-relays.conf'
```

Then run this in an elevated PowerShell session on Windows (working directory
D:). For updates, stop the previous relay and verify it exited using the
procedure below before running the installer. Reuse the installation root
from that stop procedure. A stale directory on another drive can still
contain a valid identity and log. For a fresh installation only, set
`$installRoot = 'D:\ProgramData\MeshTalk\PostOffice'`.

```powershell
& 'D:\install-post-office-windows.ps1' `
  -Root $installRoot `
  -StagedBinary 'D:\mesh-talk-node.next.exe' `
  -Name 'windows10-post-office' `
  -DiscoveryPort 47478 -LanAnnouncePort 47474 `
  -FederationConfig 'D:\mesh-talk-relays.conf'
```

Create `relays.conf` with the [shared federation workflow](../network/post-office-federation.md)
and distribute the same public pins to every relay. The installer validates it
before changes and persists it at
`$installRoot\data\federation.conf`. Keep both LAN and
Tailscale endpoints for a relay where appropriate; each pins the same identity.
`-FederationConfig` conflicts with inline `-FederationPeer` entries. Enrollment
and revocation require restarting all affected services after distribution;
editing a file does not hot-revoke a running connection.

For automatic member discovery, replace `-FederationConfig` with
`-RelayNetwork 'D:\staging\network.policy' -RelayMembership
'D:\staging\relay.membership'`, optionally repeating routed seeds through the
`-RelaySeed` array. Issue the device-specific membership on the offline
workstation using [network administration](../network/post-office-federation.md#automatic-membership-in-an-approved-network).
No explicit `-Bridge` is needed. The installer validates public approval before
mutation and persists `network.policy` and `relay.membership` in the restricted
service data directory. Startup additionally checks the membership matches the
loaded persistent identity before binding listeners. Preserve the existing
keystore/password, never install the authority private key, and rerun the
installer to restart after public policy deployment or membership renewal.
Network mode conflicts with explicit federation pins.

The installer fixes the main TCP listener at 47479 and enforces
`-DiscoveryPort 47478 -LanAnnouncePort 47474` and rejects
other discovery ports before changing service state. Different hosts use the
same role ports, distinguished by IP.

`-LanAnnouncePort 47474` also listens on the shared LAN discovery port. The
dedicated port remains available for routed signed queries when shared-port
multicast reaches only one local process.

Run those commands for a first install and for each update. The installer
advertises the name `post-office` by default; pass `-Name <your-relay-name>`
to choose a distinct LAN display name. On first install,
the script creates the random password and the first task start creates the
keystore; on update, it stops an
existing task, replaces only the binary, checks ACLs, registers the boot task,
starts it, and waits for the TCP listener. It preserves the data directory and identity. `-Bridge` alone enables a
local directory. The manifest names mutually trusted equals. Participating clients enable bridge
discovery and choose an eligible directly reachable preferred post office in Settings. If it is offline, another
verified local post office can accept messages. The CLI holds an exclusive OS lock for the data directory and refuses another
cooperating updated CLI owner. The `node.lock` file remains after exit; its PID
is diagnostic information, not the lock itself. See
[data directory ownership](deployment-guide.md#data-directory-ownership)
for the required quiescent upgrade and mixed-version limits.

## Check and operate

```bash
ssh windows10 'powershell -NoProfile -Command "(Get-ScheduledTask -TaskName MeshTalk-PostOffice).State; (Get-ScheduledTaskInfo -TaskName MeshTalk-PostOffice).LastTaskResult; Get-NetTCPConnection -State Listen -LocalPort 47479 | Select-Object LocalAddress,LocalPort,OwningProcess"'
ssh windows10 'powershell -NoProfile -Command "$task = Get-ScheduledTask -TaskName MeshTalk-PostOffice; $task.Principal.UserId; $data = Join-Path (Split-Path -Parent $task.Actions[0].Execute) data; icacls (Join-Path $data password); icacls (Join-Path $data identity.keystore)"'
```

The task state should be `Running`, and TCP 47479 should have a listener.
The task principal must be `SYSTEM`; the password and keystore ACLs must grant
only `SYSTEM` and `Administrators`. Check the listener's owning PID and executable path with
`Get-Process -Id <PID> | Select-Object Id,Path`. Windows can prevent reading
`node.lock` through another handle while the exclusive lock is held; use the
listener and process inventory to identify the live owner.
`267009` (`0x41301`) is Task Scheduler's running result. The startup output
reports the relay device ID; signed discovery can also verify that ID from a
different LAN node. If a task fails, inspect Task Scheduler history and the
data directory's access permissions before changing the keystore or password.

### Measure a connected hour

For the [headless budgets](../performance-requirements.md#headless-post-office-nodes),
record the OS build from `Get-CimInstance Win32_OperatingSystem` and the SHA-256
of the scheduled task executable. Match its path to the listener above. Keep
the same PID and creation time throughout the window. Start a fresh window
after a replacement and keep the interrupted samples as separate evidence.

Sample cumulative process CPU seconds against elapsed wall time. Report
`PrivateMemorySize64` separately from `WorkingSet64` and count handles with
`HandleCount`. A single memory snapshot cannot establish the hourly peak.

For disk attribution, a compatible elevated collector can read
`SystemFullProcessInformation` and take deltas of the listener's
[`DiskCounters`](https://ntdoc.m417z.com/system_process_information_extension)
[`BytesRead` and `BytesWritten`](https://ntdoc.m417z.com/process_disk_counters).
Validate the native record layout for the OS build and architecture. Before
sampling, check a known-size write-through operation in a disposable process
outside the relay profile. Its own counter should advance by at least the
payload size. Filesystem metadata can add bytes. Reject a mismatched creation
time, decreasing counters or an unsupported layout. Keep only aggregate values
for the measured process. If disk attribution is unavailable, leave the disk
verdict open. The `Win32_Process` transfer counts also include non-file I/O.

Correlate writes with custody work, expiry and federation recovery. A peer
restart can cause fresh writes even when the local listener never changes.
Preserve that interval as recovery evidence and measure again after convergence.

### Stop or restart the installed relay

Run this from elevated PowerShell. Stop the task first and give its process up
to 30 seconds to exit. A timeout stops the procedure before a restart or binary
replacement.

```powershell
$task = 'MeshTalk-PostOffice'
$job = Get-ScheduledTask -TaskName $task -ErrorAction Stop
if (@($job).Count -ne 1 -or @($job.Actions).Count -ne 1) { throw 'Ambiguous relay task' }
$binary = $job.Actions[0].Execute
$installRoot = Split-Path -Parent $binary
$owner = Get-NetTCPConnection -State Listen -LocalPort 47479 -ErrorAction Stop |
    Select-Object -ExpandProperty OwningProcess -Unique
if (@($owner).Count -ne 1 -or (Get-Process -Id $owner).Path -ne $binary) { throw 'Unexpected relay listener' }
Stop-ScheduledTask -InputObject $job -ErrorAction Stop
$deadline = (Get-Date).AddSeconds(30)
while (Get-CimInstance Win32_Process -Filter "Name = 'mesh-talk-node.exe'" -ErrorAction Stop |
    Where-Object { $_.ExecutablePath -eq $binary }) {
    if ((Get-Date) -ge $deadline) { throw "Previous relay process did not exit" }
    Start-Sleep -Milliseconds 500
}
```

For a standalone restart, run `Start-ScheduledTask -TaskName $task` after the stop
check. For an update, run the installer from the preceding section. Wait for the
task to be `Running` and verify that the TCP 47479 listener belongs to the
installed executable. Confirm the same signed relay device ID from another LAN
node.

After an abrupt stop, the OS releases the terminated process's lock while
`node.lock` remains. Keep the file and reuse the existing data directory,
password and keystore to preserve queued events and relay identity.

## Cross-machine tests

Build the local CLI with `cargo build -p mesh-talk-core --bin mesh-talk-node`,
then run the tests from a second machine on the same LAN. Supply the installed
relay's signed device ID for `<relay-id>`.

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
python3 scripts/e2e/post-office-lan.py --ssh-host windows10 --remote-os windows --relay-id <relay-id> --restart-relay-before-drain
python3 scripts/e2e/post-office-lan.py --ssh-host windows10 --remote-os windows --relay-id <relay-id> --file-roundtrip --restart-relay-before-drain
python3 scripts/e2e/post-office-lan.py --ssh-host windows10 --remote-os windows --relay-id <relay-id> --multi-relay
MESH_TALK_E2E_WINDOWS10_RELAY_ID=<relay-id> cargo test -p mesh-talk-core --lib windows10_post_office_delivers_file_bytes_after_both_peers_go_offline -- --ignored --nocapture
```

Each command targets the installed Windows relay by its signed device ID.
Run commands that restart the installed relay during an agreed service-maintenance
window. The Rust acceptance case stops and starts the `MeshTalk-PostOffice`
scheduled task after verifying encrypted chunk custody and taking both peers
offline. It then brings back only the recipient and verifies the saved file's
SHA-256 and durable completion record. Record the installed relay version and
the actual result when using this as acceptance evidence.

The disposable recipient verifies the sender's full device fingerprint before
going offline, as required for automatic relay recovery.
The first command separately asserts receipt of the offline DM and the private
channel event after the sender stops and the relay restarts. The second checks
an offline file offer, then an exact byte roundtrip after the sender returns.
The third command observes writes on the elected relay with a disposable
second relay present. The LAN script checks the running task's executable
against the TCP listener and waits for a newer modification time on
`data\profile.db` or its WAL before stopping the sender. The legacy
`relay.log` can remain unchanged. A write can come from unrelated traffic
or checkpointing. Only exact recipient content establishes delivery.
Attributing custody to a specific relay requires separate receipt evidence.

The ignored Rust test requires custody evidence for every encrypted chunk
while both peers are offline, then compares recovered bytes and the saved file
hash with the sender stopped. Its task stop/start command uses a fixed delay.
To establish that a replacement service served the bytes, record the old
listener process exiting and the new listener's executable and signed relay
identity using the stop and restart procedure above. The file fixtures obtain
consent during brief direct sender-recipient overlap as part of their setup.

Current bridge clients return signed, exact-offer consent and verified-save
completion through version-3 encrypted federated opaque mailboxes. Those
controls need no direct sender-recipient route or simultaneous online overlap.
An eligible relay can take custody of encrypted chunks before consent.
Recipient approval authorizes retrieval for the exact offer, and a verified
save produces a separate signed completion. Delivery depends on accessible
trusted federation and retained data. The installed-federation mode in
`scripts/e2e/four-machine-tailnet.py` verifies the saved bytes and SHA-256
with the mac2015 and mac-mini relays. Windows indexed federation needs its
own installed-path evidence.

Routing metadata remains exposed to the relay, including authenticated device
connections, mailbox activity, timing, and size buckets. See
[relay metadata privacy](../network/post-office-metadata-privacy.md) for the exact fields.
Legacy relay-specific mailboxes do not replicate. Version-3 federation can
copy opaque events among reachable trusted relays, but this opportunistic
reconciliation does not guarantee replicated custody. Federation extends
mailbox correlation to those trusted peers; unreachable paths, retention,
eviction, or relay withholding/deletion can still prevent delivery. The privacy
guide also explains why clients cannot guarantee remote removal from every
relay queue.


## Service diagnostics

The installer checks for a fresh managed listening record as well as the TCP
listener within the startup deadline. If the record is missing, inspect the
running task's `--service-log-dir` argument and directory permissions. The task
may still be running. Preserve its federation and optional service arguments
when updating a previous installation.

Under the installation root, inspect `logs/service.log` and
`logs/service.previous.log`. The installer restricts the directory to SYSTEM
and Administrators. Each volume holds up to 256 KiB. If records stop appearing
during expected activity, check the task's last result and the Application log:

```powershell
Get-ScheduledTaskInfo -TaskName MeshTalk-PostOffice
Get-WinEvent -FilterHashtable @{LogName='Application'; ProviderName='MeshTalk-PostOffice'; Id=101} -MaxEvents 5
```

The node attempts one fixed OS notice per process when its log sink fails.
After storage recovers, the next file output reports a dropped-record count.

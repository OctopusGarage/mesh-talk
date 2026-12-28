#!/usr/bin/env python3
"""Exercise an already installed LAN post office with two disposable CLI peers."""

import argparse
import base64
import inspect
import queue
import re
import shlex
import socket
import subprocess
import tempfile
import threading
import time
from pathlib import Path


def fixture_port(shared_port):
    # A relay on 47478 also publishes on the desktop port by default.
    for _ in range(16):
        with socket.socket(socket.AF_INET, socket.SOCK_DGRAM) as sock:
            sock.bind(("", 0))
            port = sock.getsockname()[1]
            if port not in (47474, 47478, shared_port):
                return port
    raise RuntimeError("could not allocate an isolated discovery port")


class Peer:
    def __init__(self, args, keystore: Path, name: str, post_office=False):
        self.post_office = post_office
        self.process = subprocess.Popen(
            [str(args.binary), "--keystore", str(keystore), "--password", "pw", "--name", name,
             "--port", "0", "--discovery-port", str(args.peer_port)]
            + (["--post-office"] if post_office else
               ["--observe-lan-relay", f"{args.relay_id}@{args.discovery_port}"]),
            stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.STDOUT,
            text=True, bufsize=1,
        )
        self.lines = queue.Queue()
        self.history = []
        threading.Thread(target=self._read, daemon=True).start()

    def _read(self):
        for line in self.process.stdout:
            line = line.rstrip("\n")
            self.history.append(line)
            self.lines.put(line)

    def send(self, command):
        self.process.stdin.write(command + "\n")
        self.process.stdin.flush()

    def wait(self, pattern, timeout=60):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            try:
                line = self.lines.get(timeout=min(1, deadline - time.monotonic()))
            except queue.Empty:
                if self.process.poll() is not None:
                    break
                continue
            match = re.search(pattern, line)
            if match:
                return match
        raise AssertionError(f"expected {pattern!r}; recent output: {self.history[-15:]}")

    def discover(self, user_id, timeout=50):
        deadline = time.monotonic() + timeout
        while time.monotonic() < deadline:
            self.send("/peers")
            try:
                self.wait(r"^peer " + re.escape(user_id) + r" ", timeout=2)
                return
            except AssertionError:
                pass
        raise AssertionError(f"{user_id} was not discovered; recent output: {self.history[-15:]}")

    def verify(self, user_id):
        # The fixture obtains the full fingerprint from the peer's own startup
        # line. Automatic relay recovery requires an explicit verification.
        self.send(f"/verify-peer {user_id}")
        self.wait(r"^peer verified for automatic DM recovery$", timeout=15)

    def stop(self):
        if self.process.poll() is None:
            if self.post_office:
                self.process.terminate()
            else:
                self.send("/quit")
            try:
                self.process.wait(timeout=10)
            except subprocess.TimeoutExpired:
                self.process.terminate()
                self.process.wait(timeout=10)


# Use the installed service owner for both the profile and the restart witness.
# A previous installation may still have a complete but inactive data directory.
WINDOWS_RELAY = r"""
$ErrorActionPreference = 'Stop'
$ProgressPreference = 'SilentlyContinue'
$task = Get-ScheduledTask -TaskName MeshTalk-PostOffice
if (@($task).Count -ne 1 -or @($task.Actions).Count -ne 1) { throw 'Ambiguous relay task' }
$binary = $task.Actions[0].Execute
if ((Split-Path -Leaf $binary) -ne 'mesh-talk-node.exe') { throw 'Unexpected relay action' }
$root = Split-Path -Parent $binary
function Get-RelayOwner {
    $owners = @(Get-NetTCPConnection -State Listen -LocalPort 47479 -ErrorAction SilentlyContinue |
        Select-Object -ExpandProperty OwningProcess -Unique)
    if (!$owners.Count) { return }
    if ($owners.Count -ne 1 -or (Get-Process -Id $owners[0]).Path -ne $binary) {
        throw 'Listener does not belong to the installed relay'
    }
    $owners[0]
}
$previous = Get-RelayOwner
if (!$previous) { throw 'Installed relay is not listening' }
"""


def windows_relay(host, operation, timeout):
    encoded = base64.b64encode((WINDOWS_RELAY + operation).encode("utf-16le")).decode("ascii")
    return subprocess.run(
        ["ssh", host, "powershell -NoProfile -NonInteractive -EncodedCommand " + encoded],
        check=True, capture_output=True, timeout=timeout,
    ).stdout.decode('ascii').strip()


# A write only gates the fixture. Other traffic and checkpoints can update
# the same files. The recipient must still recover the exact test payload.
def profile_write_stamp(directory):
    stamp = (directory / "profile.db").stat().st_mtime_ns
    try:
        return max(stamp, (directory / "profile.db-wal").stat().st_mtime_ns)
    except FileNotFoundError:
        return stamp


def relay_write_stamp(host, remote_os="macos"):
    if remote_os == "windows":
        return int(windows_relay(host, r"""
$db = Join-Path $root 'data\profile.db'
$stamp = (Get-Item -LiteralPath $db).LastWriteTimeUtc.Ticks
$wal = Get-Item -LiteralPath "$db-wal" -ErrorAction SilentlyContinue
if ($wal) { $stamp = [Math]::Max($stamp, $wal.LastWriteTimeUtc.Ticks) }
$stamp
""", 20))
    probe = ("from pathlib import Path\n" + inspect.getsource(profile_write_stamp)
             + "print(profile_write_stamp(Path.home() / '.local/share/mesh-talk-post-office'))")
    result = subprocess.run(
        ["ssh", host, "python3 -c " + shlex.quote(probe)],
        check=True, capture_output=True, text=True, timeout=20,
    )
    return int(result.stdout.strip())


def restart_relay(host, remote_os="macos"):
    if remote_os == "windows":
        windows_relay(host, """
Stop-ScheduledTask -InputObject $task
$deadline = (Get-Date).AddSeconds(30)
while (Get-Process -Id $previous -ErrorAction SilentlyContinue) {
    if ((Get-Date) -ge $deadline) { throw 'Relay did not stop' }
    Start-Sleep -Milliseconds 500
}
Start-ScheduledTask -InputObject $task
$deadline = (Get-Date).AddSeconds(45)
do {
    $current = Get-RelayOwner
    if ($current -and $current -ne $previous) { exit 0 }
    Start-Sleep -Seconds 1
} while ((Get-Date) -lt $deadline)
throw 'Relay did not resume listening with a new PID'
""", 95)
        return

    # The managed boot daemon runs as the service user. Only signal its own
    # listener, then require launchd's replacement to own the same port.
    subprocess.run(["ssh", host, "bash -s"], input=r"""
set -eu
label=com.octopusgarage.mesh-talk.post-office
test "$(/usr/libexec/PlistBuddy -c 'Print :KeepAlive' "/Library/LaunchDaemons/$label.plist")" = true
relay_owner() {
    local job pid
    job=$(launchctl print "system/$label") || return 1
    pid=$(awk '$1 == "pid" && $2 == "=" {print $3; exit}' <<< "$job")
    [[ "$pid" =~ ^[1-9][0-9]*$ ]] || return 1
    [[ "$(ps -p "$pid" -o comm=)" == "$HOME/.local/bin/mesh-talk-node" ]] || return 1
    [[ "$(lsof -nP -tiTCP:47479 -sTCP:LISTEN)" == "$pid" ]] || return 1
    echo "$pid"
}
previous=$(relay_owner)
kill -TERM "$previous"
for ((i=0; i<45; i++)); do
    if current=$(relay_owner) && [[ "$current" != "$previous" ]]; then exit 0; fi
    sleep 1
done
exit 1
""", check=True, capture_output=True, text=True, timeout=65)


def await_relay_write(read_stamp, previous, timeout=60):
    deadline = time.monotonic() + timeout
    while time.monotonic() < deadline:
        if read_stamp() > previous:
            return
        time.sleep(1)
    raise AssertionError("no new write observed on the selected relay profile")


def queue_offline_pair(alice, bob_id, marker, dm, channel_text, read_stamp):
    # Both commands spawn work. A channel creation write must not release
    # the DM wait or count as the subsequent channel message write.
    before = read_stamp()
    alice.send(f"/msg {bob_id[:8]} {dm}")
    # A background write alone cannot show that the asynchronous command
    # even reached the local outbox. Match the unique sender history row.
    deadline = time.monotonic() + 60
    while True:
        alice.send(f"/history {bob_id[:8]} 1")
        try:
            alice.wait(r"^\[\d+\] .*: " + re.escape(dm) + r"$", timeout=1)
            break
        except AssertionError:
            if time.monotonic() >= deadline or alice.process.poll() is not None:
                raise
    await_relay_write(read_stamp, before)
    alice.send(f"/channel-new lan-private-{marker} {bob_id[:8]}")
    group = alice.wait(r"^channel ([0-9a-f]{64}) created$", 60).group(1)
    before = read_stamp()
    alice.send(f"/channel-msg {group[:8]} {channel_text}")
    await_relay_write(read_stamp, before)
    # Profile writes are only pacing signals. Require both exact payloads
    # on the restarted recipient after the sender has stopped. Allow the
    # pending channel fanout to drain even on a busy relay.
    time.sleep(4)
    return group


def run_file_roundtrip(args):
    peers = []
    with tempfile.TemporaryDirectory(prefix="mesh-talk-lan-file-e2e-") as root:
        try:
            root = Path(root)
            source = root / "source/payload.bin"
            source.parent.mkdir()
            payload = bytes(range(256)) * 8
            source.write_bytes(payload)
            alice_key = root / "alice/identity.keystore"
            bob_key = root / "bob/identity.keystore"
            alice = Peer(args, alice_key, "LAN-File-Alice")
            bob = Peer(args, bob_key, "LAN-File-Bob")
            peers.extend([alice, bob])
            alice_id = alice.wait(r"^node ([0-9a-f]+) ", 120).group(1)
            bob_id = bob.wait(r"^node ([0-9a-f]+) ", 120).group(1)
            alice.discover(bob_id)
            alice.discover(args.relay_id)
            bob.discover(alice_id)
            bob.discover(args.relay_id)
            bob.verify(alice_id)

            # The offer is held while Bob is offline. Alice stops before Bob
            # returns, so the offer cannot arrive by direct peer sync.
            before = relay_write_stamp(args.ssh_host, args.remote_os)
            bob.stop()
            alice.send(f"/sendfile {bob_id[:8]} {source}")
            alice.wait(r"^file (?:queued for|sent to) " + re.escape(bob_id) + r"$", 90)
            await_relay_write(lambda: relay_write_stamp(args.ssh_host, args.remote_os), before)
            alice.stop()
            if args.restart_relay_before_drain:
                restart_relay(args.ssh_host, args.remote_os)

            bob = Peer(args, bob_key, "LAN-File-Bob")
            peers.append(bob)
            assert bob.wait(r"^node ([0-9a-f]+) ", 120).group(1) == bob_id
            bob.discover(args.relay_id)
            offer_pattern = r"^file offer from " + re.escape(alice_id) + r": .* id ([0-9a-f]{64})"
            offer = next((match for line in bob.history if (match := re.search(offer_pattern, line))), None)
            if offer is None:
                offer = bob.wait(offer_pattern, 90)
            file_id = offer.group(1)
            bob.send(f"/receive {file_id}")
            bob.wait(r"^file approved$", 30)

            # Consent is a local recipient decision queried by the sender. Bob
            # must be online when Alice returns; the relay cannot answer it.
            alice = Peer(args, alice_key, "LAN-File-Alice")
            peers.append(alice)
            assert alice.wait(r"^node ([0-9a-f]+) ", 120).group(1) == alice_id
            alice.discover(bob_id)
            alice.discover(args.relay_id)
            saved = bob.wait(r"^file from " + re.escape(alice_id) + r": payload\.bin \(2048 bytes\) saved (.+)$", 120)
            assert Path(saved.group(1)).read_bytes() == payload, "saved attachment differs from source"
            print(f"PASS: discovered relay {args.relay_id} and recovered the offline file offer; 2048-byte attachment matched after peers reconnected")
            print("PASS: sender stopped before recipient received the offer")
            if args.restart_relay_before_drain:
                print("PASS: file offer survived installed relay restart before recipient drain")
        finally:
            for peer in reversed(peers):
                peer.stop()


def run_multi_relay(args):
    peers = []
    with tempfile.TemporaryDirectory(prefix="mesh-talk-lan-two-relays-") as root:
        try:
            root = Path(root)
            local_path = root / "local-relay"
            local = Peer(args, local_path / "identity.keystore", "LAN-Second-Relay", post_office=True)
            peers.append(local)
            local_id = local.wait(r"^post-office ([0-9a-f]+) listening ", 120).group(1)
            assert local_id != args.relay_id
            alice_key = root / "alice/identity.keystore"
            bob_key = root / "bob/identity.keystore"
            alice = Peer(args, alice_key, "LAN-Two-Relay-Alice")
            bob = Peer(args, bob_key, "LAN-Two-Relay-Bob")
            peers.extend([alice, bob])
            alice_id = alice.wait(r"^node ([0-9a-f]+) ", 120).group(1)
            bob_id = bob.wait(r"^node ([0-9a-f]+) ", 120).group(1)
            for peer, other in [(alice, bob_id), (bob, alice_id)]:
                peer.discover(other)
                peer.discover(local_id)
                peer.discover(args.relay_id)
            bob.verify(alice_id)
            elected = min(local_id, args.relay_id)

            def read_stamp():
                if elected == local_id:
                    return profile_write_stamp(local_path)
                return relay_write_stamp(args.ssh_host, args.remote_os)

            before = read_stamp()
            bob.stop()
            marker = f"two-relay-{time.time_ns()}"
            alice.send(f"/msg {bob_id[:8]} {marker}")
            await_relay_write(read_stamp, before)
            alice.stop()
            bob = Peer(args, bob_key, "LAN-Two-Relay-Bob")
            peers.append(bob)
            assert bob.wait(r"^node ([0-9a-f]+) ", 120).group(1) == bob_id
            bob.discover(local_id)
            bob.discover(args.relay_id)
            message = re.compile(r"^from " + re.escape(alice_id) + r" .*: "
                                 + re.escape(marker) + r"$")
            if not any(message.search(line) for line in bob.history):
                bob.wait(message.pattern, 90)
            print(f"PASS: both LAN relays discovered; observed a write on elected relay {elected}")
            print("PASS: sender stopped before recipient recovered the exact offline DM")
        finally:
            for peer in reversed(peers):
                peer.stop()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--ssh-host", default="mac2015")
    parser.add_argument("--remote-os", choices=["macos", "windows"], default="macos")
    parser.add_argument("--relay-id", required=True, help="device ID from relay startup log")
    parser.add_argument("--binary", type=Path, default=Path("target/debug/mesh-talk-node"))
    parser.add_argument("--discovery-port", type=int, default=47474)
    parser.add_argument("--restart-relay-before-drain", action="store_true")
    parser.add_argument("--file-roundtrip", action="store_true", help="isolate and verify offline attachment offer, consent, and content")
    parser.add_argument("--multi-relay", action="store_true", help="add a disposable second LAN relay and verify elected custody")
    args = parser.parse_args()
    if not 1 <= args.discovery_port <= 65535 or not re.fullmatch("[0-9a-fA-F]{32}", args.relay_id):
        parser.error("expected a UDP port and a full 32-character relay device ID")
    args.relay_id = args.relay_id.lower()
    args.peer_port = fixture_port(args.discovery_port)
    if args.multi_relay:
        run_multi_relay(args)
        return
    if args.file_roundtrip:
        run_file_roundtrip(args)
        return
    peers = []
    with tempfile.TemporaryDirectory(prefix="mesh-talk-lan-e2e-") as root:
        try:
            alice = Peer(args, Path(root) / "alice/identity.keystore", "LAN-Alice")
            bob = Peer(args, Path(root) / "bob/identity.keystore", "LAN-Bob")
            peers.extend([alice, bob])
            alice_id = alice.wait(r"^node ([0-9a-f]+) ", 120).group(1)
            bob_id = bob.wait(r"^node ([0-9a-f]+) ", 120).group(1)
            alice.discover(bob_id)
            alice.discover(args.relay_id)
            bob.discover(alice_id)
            bob.discover(args.relay_id)
            bob.verify(alice_id)
            bob.stop()
            marker = str(time.time_ns())
            dm = "lan-held-dm-" + marker
            channel_text = "lan-held-channel-" + marker
            group = queue_offline_pair(
                alice, bob_id, marker, dm, channel_text,
                lambda: relay_write_stamp(args.ssh_host, args.remote_os),
            )
            alice.stop()
            if args.restart_relay_before_drain:
                restart_relay(args.ssh_host, args.remote_os)
            bob = Peer(args, Path(root) / "bob/identity.keystore", "LAN-Bob")
            peers.append(bob)
            assert bob.wait(r"^node ([0-9a-f]+) ", 120).group(1) == bob_id
            bob.discover(args.relay_id)
            seen = set()
            for line in bob.history:
                if line.startswith(f"from {alice_id}") and dm in line:
                    seen.add("dm")
                if line.startswith(f"channel {group} from {alice_id}:") and channel_text in line:
                    seen.add("channel")
            deadline = time.monotonic() + 90
            while len(seen) < 2 and time.monotonic() < deadline:
                try:
                    line = bob.lines.get(timeout=1)
                except queue.Empty:
                    continue
                if line.startswith(f"from {alice_id}") and dm in line:
                    seen.add("dm")
                if line.startswith(f"channel {group} from {alice_id}:") and channel_text in line:
                    seen.add("channel")
            assert seen == {"dm", "channel"}, (
                f"missing delivery: {seen}; sender: {alice.history[-30:]}; "
                f"recipient: {bob.history[-30:]}"
            )
            print(f"PASS: discovered relay {args.relay_id} and recovered offline DM and private channel event")
            print("PASS: sender stopped before recipient restarted")
            if args.restart_relay_before_drain:
                print("PASS: installed relay restarted before recipient drain")
        finally:
            for peer in reversed(peers):
                peer.stop()


if __name__ == "__main__":
    main()

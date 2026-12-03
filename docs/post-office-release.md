# Post-office release package

Mesh-Talk release tags produce a separate `mesh-talk-post-office_<tag>_<os>_<arch>.zip`
for each desktop release platform. These archives contain the headless
`mesh-talk-node` binary, this guide, SHA-256 checksums, and on Windows the
Scheduled Task installer script. They are signed and source-attested by the
same release workflow as the desktop app. The app installer does not install
the relay.

Unzip the archive for your platform and check `release/SHA256SUMS` before
installing. Use the binary with `--post-office`, a persistent `--keystore`, and
a private `--password-file`. Keep the keystore and password together when
updating; replacing either can make queued events inaccessible. The
[Windows](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/post-office-windows-service.md) and
[macOS](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/post-office-macos-service.md) runbooks give service commands.

On Windows, open an elevated PowerShell after extracting the archive, verify
the binary's hash against `release/SHA256SUMS`, then run the bundled installer:

```powershell
cd .\release
foreach ($line in Get-Content .\SHA256SUMS) {
  if ($line -notmatch '^([0-9a-fA-F]{64}) [ *](?:\./)?([^/\\]+)$') { throw 'Invalid checksum manifest' }
  if ((Get-FileHash (Join-Path . $Matches[2]) -Algorithm SHA256).Hash -ne $Matches[1]) { throw "Checksum mismatch: $($Matches[2])" }
}
$binary = (Resolve-Path .\mesh-talk-node.exe).Path
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\install-post-office-windows.ps1 -StagedBinary $binary -Name post-office
```

The installer registers a boot-time Scheduled Task, preserves existing relay
data during updates, and checks the TCP listener. On macOS, copy the verified
binary to a persistent path, prepare the boot-service configuration, and activate
the root-owned LaunchDaemon interactively as described in the macOS runbook.
A LaunchAgent starts only after login and does not provide unattended boot. The release ZIP is a native binary package, not a desktop app.

## Linux container image

The verified release also publishes a Linux `amd64`/`arm64` image to
`ghcr.io/octopusgarage/mesh-talk-post-office:<tag>` when the draft release is
published. The image contains the same Linux relay binaries as the signed
archives. Its entrypoint enables `--post-office`. It contains no keystore,
relay queue, or password. The tag is
published only after the verified release gate; use the exact version tag in production.

On a **Linux Docker Engine host**, initialize an unused data directory once.
The command stops if the directory already exists. When updating or restoring a
relay, keep its original directory, password and keystore together. If the password
is missing, recover the original from backup before starting the container.

```bash
sudo sh -eu -c '
  umask 077
  mkdir /srv/mesh-talk-post-office
  cd /srv/mesh-talk-post-office
  openssl rand -base64 32 > password
  chown 10001:10001 password .
'
```

Set `RELAY_TAG` to the verified Stable tag for this installation. Start the
container with its persistent directory mounted and the relay on the host network:

```bash
docker run -d --name mesh-talk-post-office --restart unless-stopped \
  --network host \
  --mount type=bind,src=/srv/mesh-talk-post-office,dst=/var/lib/mesh-talk \
  "ghcr.io/octopusgarage/mesh-talk-post-office:${RELAY_TAG:?Set RELAY_TAG to the verified Stable tag}" \
  --keystore /var/lib/mesh-talk/identity.keystore \
  --password-file /var/lib/mesh-talk/password \
  --name post-office --port 47479 --discovery-port 47478 --lan-announce-port 47474
```

The container runs as UID/GID 10001. Keep the directory private (mode `0700`)
and its password file accessible only to that user (mode `0600`).
Check startup with `docker logs mesh-talk-post-office` and confirm clients
discover its signed post-office announcement. Allow LAN TCP 47479 and signed
UDP multicast discovery on 47474 and dedicated UDP queries on 47478 through the host firewall. The container
must use `--network host` so the relay can join the LAN multicast group and
advertise an address peers can reach. Docker Desktop's host network has
different network semantics, so use the native relay package on macOS and
Windows. This standalone configuration has no federation peers. To exchange eligible
mailboxes between relays, follow the [federation deployment guide](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/post-office-federation.md).

The owner may need to set the GHCR package visibility to public before
anonymous `docker pull` works. Private package pulls require registry
authentication.

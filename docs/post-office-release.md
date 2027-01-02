# Post-office release package

Mesh-Talk release tags produce a separate `mesh-talk-post-office_<tag>_<os>_<arch>.zip`
for each desktop release platform. These archives contain the headless
`mesh-talk-node` binary, this guide, SHA-256 checksums, and the platform service
installer on macOS or Windows. They are signed and source-attested by the
same release workflow as the desktop app. The app installer does not install
the relay.

Unzip the archive for your platform and check `release/SHA256SUMS` before
installing. Use the binary with `--post-office`, a persistent `--keystore`, and
a private `--password-file`. Keep the keystore and password together when
updating; replacing either can make queued events inaccessible. The
[Windows](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/operations/post-office-windows-service.md) and
[macOS](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/operations/post-office-macos-service.md) runbooks give service commands.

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

## Set up phones and remote access

The [setup guide](https://octopusgarage.github.io/mesh-talk/self-host/)
prepares a new native LAN profile and office QR code locally. Use the same PWA
origin you paired with. Check the keystore location, keep the profile private
and merge existing grants instead of overwriting them. A headless relay cannot
pair a new phone. Pair with a signed-in computer first.

For macOS, after verifying the archive, run these commands inside its
`release` directory as the service user. Activation prompts for administrator
access. Inspect the [service guide](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/operations/post-office-macos-service.md)
before updating an existing installation with federation settings.

```sh
shasum -a 256 -c SHA256SUMS
bash install-post-office-macos.sh prepare --binary "$PWD/mesh-talk-node" --name home-office
bash install-post-office-macos.sh activate
```

For remote access, use an approved public office or follow the
[restricted proxy guide](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/network/post-office-federation.md#offer-a-second-address-through-a-proxy)
for `proxy.json`. The proxy needs a publicly reachable HTTPS and WSS edge.
Keep the native listener, admin interface and LAN certificate keys private.
The two addresses share storage. Stop the host and both addresses go offline.
For an independent public Worker, follow the separate
[deployment and grant instructions](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/network/post-office-federation.md#provision-an-office).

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
mailboxes between relays, follow the [federation deployment guide](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/network/post-office-federation.md).

The owner may need to set the GHCR package visibility to public before
anonymous `docker pull` works. Private package pulls require registry
authentication.

## Linux office with coturn

This optional profile supports calls. Messaging alone does not require coturn.
Run the commands from the extracted Linux archive's `release/` directory.
For a source checkout, the helper lives in `services/native-post-office/`.

Use a fresh Linux host with Docker Compose v2 supporting `up --wait`, Python 3,
and a public IPv4 address assigned to a host interface. This profile starts
two containers on the host network. Use verified, immutable image references
of the form `registry/repository@sha256:…`. The office image must support
`--turn-issuer-config` and `stun_urls`. Use a coturn image with
`turnserver` on PATH and CLI and DTLS off by default (configuration tested
with coturn 4.19.2). Enroll the full device IDs of both computers.

```sh
sha256sum -c SHA256SUMS
sudo python3 ./install-post-office-turn.py \
  --ip "$PUBLIC_IPV4" --device "$VIEWER_ID" --device "$HOST_ID" \
  --office-image "$OFFICE_IMAGE" --turn-image "$COTURN_IMAGE"
```

The installer creates a new private `/srv/mesh-talk-turn` directory, starts
Compose and checks the office TCP listener and a STUN binding reply locally.
It refuses to overwrite existing data. Use `--prepare-only --directory PATH`
to inspect the files in a separate new directory without starting services
or assigning container ownership. Treat even preview files as private.
The office uses UID 10001 and coturn uses UID 10002. Only the office gets
the persistent identity directory. Both read the same generated REST secret
from separate read-only files. Do not publish either file.

Allow the office ports described above for intended clients and UDP and TCP
3478 for ICE. Keep the host firewall in place. This single-host profile
permits allocation peers only on the same relay address (UDP 49160–49259).
Both PCs must share a reachable relay. It allows eight allocations per
username and 64 total. Review limits before increasing the device count.
For distinct relays with cross-site transit, follow the
[site configuration](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/network/post-office-federation.md#one-to-one-call-deployment).
The installer does not configure DNS, a public directory or firewall rules.

In the installation directory as root, use
`docker compose -f compose.json logs --tail 50` for startup diagnostics and
`docker compose -f compose.json up -d --wait` to restart after a failed
installation. Use `docker compose -f compose.json down` to stop both
containers while retaining identity and custody. Back up the whole directory
privately. After changing the issuer allowlist, restart the office and allow
existing grants to expire. Verify both desktop fingerprints and test a visit
with direct routes blocked. Local probes alone cannot establish WAN reachability.

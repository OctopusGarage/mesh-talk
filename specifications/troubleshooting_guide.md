# Mesh-Talk Troubleshooting Guide

Start with the symptom you see, then check the relevant network path, listening
port, and application state. LAN discovery, routed discovery, and post-office
bridges have different reachability requirements.

## Table of Contents

1. [Network Discovery Issues](#network-discovery-issues)
2. [Port and Connection Issues](#port-and-connection-issues)
3. [Message Delivery Issues](#message-delivery-issues)
4. [Platform-Specific Issues](#platform-specific-issues)
5. [Build and Installation Issues](#build-and-installation-issues)
6. [Performance Issues](#performance-issues)
7. [Advanced Troubleshooting](#advanced-troubleshooting)
8. [Getting Help](#getting-help)

## Network Discovery Issues

### Peers Not Being Discovered

**Symptoms:**

- You can't see other users on the network
- Other users can't see you
- No peers appear in the contact list

**Possible Causes and Solutions:**

1. **Firewall Blocking UDP Traffic**
   - Mesh-Talk discovers peers via signed UDP **multicast** (group `224.0.0.167`,
     port `47474` by default) plus a unicast /24 scan fallback
   - Ensure your firewall allows UDP traffic on port 47474 (and the OS-assigned TCP port)
   - On macOS, check local network access and allow the installed app through
     the system firewall
   - On Ubuntu/Debian:
     ```bash
     sudo ufw allow 47474/udp
     ```
   - On Windows:
     - Open Windows Defender Firewall
     - Allow an app through the firewall
     - Add Mesh-Talk or allow port 47474 UDP

2. **Network Segmentation**
   - Automatic multicast discovery is scoped to the local network segment;
     routers and access points may block it
   - For a peer on another reachable network, use
     [routed discovery](../docs/network/routed-network-discovery.md). For opted-in
     cross-LAN introductions through post offices, see
     [network topologies](../docs/network/network-topologies.md)
   - Both paths still need reachable discovery UDP and peer or relay TCP ports

3. **Multicast Disabled**
   - Some networks (guest / AP-isolated Wi-Fi) block multicast and inter-host UDP
   - Contact your network administrator to enable multicast, or use a different network

4. **Multiple Network Interfaces**
   - Mesh-Talk joins the multicast group on every non-loopback IPv4 interface and
     periodically re-joins as interfaces change — there is no interface flag to set
   - If discovery is flaky, ensure the intended interface is up and on the same subnet
     as the peers

### Partial Discovery

**Symptoms:**

- Some peers are discovered, but not all
- Inconsistent peer visibility

**Solutions:**

1. **Timing Issues**
   - Mesh-Talk re-announces over multicast every 2 seconds (with a startup burst)
   - Normally wait ~10-15 seconds for startup discovery. If the startup probes were
     lost, open **More → Connection → Peers** and choose **Announce now**, or allow
     up to five minutes for background subnet recovery.
   - Restart the application if peers still don't appear

2. **Network Load**
   - High network traffic may delay discovery packets
   - Try during periods of lower network usage

## Port and Connection Issues

### TCP Port Conflicts

**Symptoms:**

- Error message: "Failed to bind to port"
- Error message: "Address already in use"
- Application fails to start

**Solutions:**

1. **Use a Different Port** (headless node)

   ```bash
   ./target/release/mesh-talk-node --keystore ~/.mesh-talk/participant/device.keystore --password 'your-password' \
     --name "YourName" --port 7001
   ```

2. **Find the Process Using the Port**
   - On macOS/Linux:
     ```bash
     lsof -i :7000
     ```
   - On Windows:
     ```cmd
     netstat -ano | findstr :7000
     ```
   - Stop a process you own through its normal shutdown path before reusing the port

3. **Use an OS-assigned Port**
   - Pass `--port 0` to request an OS-assigned port. Omitting the flag uses
     an OS-assigned port for a participant and TCP 47479 for a post office.
   - The startup line and in-app Diagnostics show the actual listening port

### Connection Refused Errors

**Symptoms:**

- Error message: "Connection refused"
- Unable to send messages to specific peers
- Peers appear offline

**Solutions:**

1. **Verify Peer Status**
   - Ensure the peer application is running
   - Confirm that a LAN peer is reachable locally, or that the configured routed
     path to the peer or post office is up

2. **Firewall Settings**
   - If network details fail to load, use **Overview → Retry** in Diagnostics.
     **Troubleshoot** shows port-specific firewall commands once the ports are known.
   - Allow the actual TCP listening port shown at startup or in Diagnostics;
     the CLI can use a fixed `--port` when a firewall rule needs one
   - Allow discovery UDP on the configured discovery port (47474 for a participant; 47478 for routed post-office discovery)

3. **Network Connectivity**
   - Test basic connectivity:
     ```bash
     ping <peer_ip_address>
     telnet <peer_ip_address> <peer_port>
     ```

## Message Delivery Issues

### Messages Not Sending

For an accepted direct message, select the clock beside its timestamp to
inspect **Awaiting receipt**. If the last attempt has a recorded reason, use
**Review delivery settings** or **Open diagnostics** to investigate it.
Automatic retries keep the original message. A check mark confirms receipt by
the recipient account. See [message states and recovery](../docs/help/topics/delivery.md).

### Messages Not Receiving

Open **More → Connection** on the receiving desktop. Check the listening
endpoint, the peer observation and its age. For a direct message, check that
the sender has a reachable route and permission to send. For offline delivery,
check the sender's post-office sending setting, the receiver's receiving
setting and the availability of an eligible relay.

On a headless participant, read the TCP and discovery ports printed at startup.
Use `/peers` to inspect the roster or `/probe <ip:discovery-port>` to query a
known endpoint. A successful discovery response identifies a peer. Delivery
requires a separate exchange. For group history, see
[recovery after reconnecting](../docs/help/topics/delivery.md#recover-group-messages-after-reconnecting).

## Platform-Specific Issues

### macOS Issues

**Symptoms:**

- Application blocked by Gatekeeper
- Permission denied errors
- Network discovery not working

**Solutions:**

1. **Verify the download.** Follow the exact release’s signature and attestation
   instructions for the installer ZIP. If verification fails, stop and obtain a
   fresh copy from the project release. See [download verification and installation](../docs/updates.md#download-verification-and-installation).
2. **Check local network access.** Review Mesh-Talk’s local network permission
   and inbound firewall rule for the installed app. Use the listener port shown
   in Diagnostics when checking TCP reachability.

### Windows Issues

**Symptoms:**

- SmartScreen warnings
- Missing WebView2 Runtime
- Network discovery problems

**Solutions:**

1. **WebView2 Installation**
   - Download and install WebView2 from Microsoft's website
   - The project installer downloads the WebView2 bootstrapper. If setup cannot reach it, install the WebView2 Runtime separately and retry.

2. **Verify an installer flagged by SmartScreen**
   - Check the download source and follow the [release verification instructions](../docs/updates.md) before running the installer.

3. **Firewall Configuration**
   - Allow Mesh-Talk through Windows Firewall
   - Add UDP port 47474 (multicast 224.0.0.167) and the OS-assigned TCP port to exceptions

### Linux Issues

**Symptoms:**

- Missing dependencies
- AppImage not running
- Desktop integration problems

**Solutions:**

1. **Check the missing dependency.** For source builds, use the [Tauri 2 build
   prerequisites](deployment_guide.md#platform-specific-dependencies). For a packaged
   installation, use the DEB or RPM matching the distribution and architecture so
   the package manager can resolve runtime dependencies.

2. **Check AppImage permissions.** Mark the downloaded file executable and launch
   it from a terminal to see the error. If the host lacks the required FUSE runtime,
   use the distribution package from the same release.

3. **Desktop Integration**
   - Install the application using the .deb package for better integration
   - Or manually create a desktop entry

#### Blank or white window on Linux

WebKitGTK graphics-driver incompatibilities can leave a visible window blank even
when the frontend is running. This is a possible cause of #133 (VMware/Xorg), not a
confirmed diagnosis. Hosted Actions use Xvfb/software rendering, not VMware's GPU.

Fully quit Mesh-Talk first, including its tray instance; closing the window normally
only hides it. Then try the opt-in compatibility mode on a build containing this flag:

```bash
env -u WEBKIT_DISABLE_DMABUF_RENDERER mesh-talk --linux-renderer-compat
# AppImage: use your actual downloaded filename.
env -u WEBKIT_DISABLE_DMABUF_RENDERER ./mesh-talk.AppImage --linux-renderer-compat
```

The Linux-only flag sets `WEBKIT_DISABLE_DMABUF_RENDERER=1` **before** WebKit starts,
only when that variable is absent. Explicit values (including `0` or an empty value)
take precedence. It does not change `GDK_BACKEND`, disable all accelerated compositing,
or persist settings. No flag means unchanged default rendering; restarting normally
without the environment override restores the default. A second launch cannot change
the renderer of an existing instance. Autostart does not automatically inherit the flag.

For older releases without the flag, the equivalent test is:

```bash
WEBKIT_DISABLE_DMABUF_RENDERER=1 mesh-talk
```

This workaround can reduce rendering performance and is not guaranteed to resolve every
blank window. Do not disable accelerated compositing globally. See the
[official Tauri graphics troubleshooting guidance](https://v2.tauri.app/develop/debug/linux-graphics/).
New builds log allowlisted classifications of the session/backend and the two WebKit
overrides under `~/.mesh-talk/logs/`; these are configuration hints, not GPU detection or
proof of the selected display backend. Unknown values are recorded as `custom`, not raw text.
When reporting persistent problems, include the app/WebKitGTK versions, Xorg versus Wayland,
VMware version and 3D setting, and whether this mode changes the result. Account/chat data is
not needed.

## Build and Installation Issues

### Rust Compilation Errors

Read the first compiler or linker error and identify the missing tool or
library. Check the [source build prerequisites](deployment_guide.md#prerequisites)
for your platform, then retry the command that failed. For disk pressure, use
`make clean-builds-dry-run` to preview the [build retention policy](../docs/development/build-retention.md).

### Node.js/NPM Issues

From the repository root, run `node --version` and check it against the
[source build prerequisites](deployment_guide.md#nodejs-and-npm). To restore the
locked frontend dependencies, run `npm ci --prefix frontend`, then retry
`make frontend-build`. If installation fails, retain the first npm error
and the package or registry it names.

## Performance Issues

### High CPU Usage

Open **More → Connection → Overview** and choose **Start sampling**. Allow two
readings for a CPU estimate. Record which process is busy, what the app is
doing, and whether CPU usage falls after that operation finishes.

### High Memory Usage

In the same sampling session, note resident memory before the operation,
after it completes and after returning to idle. Repeat the action to see
whether memory keeps growing. Record the process and readings before
restarting the app. Shared pages can appear in multiple process totals.
See the [resource monitor guide](../docs/performance-requirements.md#desktop-resource-monitor)
for counter definitions and sampling limits.

## Advanced Troubleshooting

### Observe headless storage work

For a storage-write investigation, start the source-built CLI from the repository
root with its work observer enabled. Use the keystore path for the profile under
investigation and stop its existing owner before restarting it.

```bash
MESH_TALK_TRACE_WORK=1 ./target/release/mesh-talk-node \
  --keystore ~/.mesh-talk/participant/device.keystore --password "<pw>" --name "YourName"
```

Check the startup `work_observer` line for logger installation and level.
The observer selects SQL write-work and relay physical-cleanup diagnostics.
For discovery and delivery, use the participant commands above.

### Network Diagnostics

1. **Check UDP Multicast Announces**

   ```bash
   # Listen for discovery packets on the multicast port
   sudo tcpdump -i any udp port 47474
   ```

2. **Check TCP Connections**

   ```bash
   # List active TCP connections
   netstat -an | grep ESTABLISHED
   ```

### Configuration Files

By default the desktop app uses `~/.mesh-talk/` on macOS and Linux and
`%USERPROFILE%\.mesh-talk\` on Windows. The `accounts/` directory holds the
individual profiles. Application logs live in `logs/` under the desktop data
directory. Use **More → Connection → Logs** to inspect relevant entries.

## Getting Help

Search the [project issue tracker](https://github.com/OctopusGarage/mesh-talk/issues)
for the symptom. For a new bug report, include the Mesh-Talk version, OS version,
steps to reproduce and exact error. **More → Connection → Logs → Save support
summary** creates a shareable report with aggregate counts. Review any raw log
excerpts for identifiers and network addresses before posting. For a suspected vulnerability, follow the
[private reporting procedure](../SECURITY.md#reporting-a-vulnerability).

For release-specific differences, check the
[release notes](https://github.com/OctopusGarage/mesh-talk/releases) alongside this guide.

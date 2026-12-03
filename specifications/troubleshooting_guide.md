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
   - On macOS, check that the application is allowed through the system firewall;
     its multicast entitlement is bundled with the app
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
     [routed discovery](../docs/routed-network-discovery.md). For opted-in
     cross-LAN introductions through post offices, see
     [network topologies](../docs/network-topologies.md)
   - Both paths still need reachable discovery UDP and peer or relay TCP ports

3. **Multicast Disabled**
   - Some networks (guest / AP-isolated Wi-Fi) block multicast and inter-host UDP
   - Contact your network administrator to enable multicast, or use a different network
   - On macOS the app ships the `com.apple.developer.networking.multicast` entitlement
     so the OS permits multicast — no extra user action is needed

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
     lost, use **Rescan** or allow up to five minutes for background subnet recovery.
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

**Symptoms:**

- Messages appear to send but don't reach recipients
- Error messages about failed delivery
- Messages stay in "sending" status

**Solutions:**

1. **Check Peer Connections**
   - Verify that peers are online and connected
   - Restart the application to reestablish connections

2. **Network Issues**
   - Check for network connectivity problems
   - Ensure no firewall is blocking TCP traffic

3. **Application Restart**
   - Restart Mesh-Talk on both sender and receiver
   - Clear any cached connection data

### Messages Not Receiving

**Symptoms:**

- No incoming messages despite peers being online
- Delayed message delivery
- Messages arrive out of order

**Solutions:**

1. **Verify Listening Port**
   - Ensure the application is listening on the correct port
   - Check the startup messages for port information

2. **Network Configuration**
   - Verify that TCP connections can be established
   - Check router and firewall settings

3. **Check what the participant observed.** Read the TCP and discovery ports
   printed at startup. Enter `/peers` to inspect the current roster or
   `/probe <ip:discovery-port>` to send a discovery query to a known endpoint.
   A sent query alone does not establish peer discovery or message delivery.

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

**Symptoms:**

- Compilation fails with error messages
- Missing dependencies
- Version conflicts

**Solutions:**

1. **Update Rust Toolchain**

   ```bash
   rustup update
   ```

2. **Install Missing Dependencies**
   - Check the error message for missing system libraries
   - Install required packages for your platform

3. **Clean Build**
   ```bash
   cargo clean
   cargo build --release
   ```

### Node.js/NPM Issues

**Symptoms:**

- Frontend build failures
- Missing npm packages
- Version compatibility issues

**Solutions:**

1. **Update Node.js**
   - Ensure you're using Node.js 22 or higher

   ```bash
   node --version
   ```

2. **Reinstall Dependencies**

   ```bash
   cd frontend
   rm -rf node_modules
   npm ci
   ```

3. **Clear npm Cache**
   ```bash
   npm cache clean --force
   ```

## Performance Issues

### High CPU Usage

**Symptoms:**

- Application consumes excessive CPU resources
- System slowdown
- Fan running loudly

**Solutions:**

1. **Reduce Network Activity**
   - Limit the number of simultaneous connections
   - Reduce message frequency

2. **Check Sync Activity**
   - Messages sync as a bounded, append-only event log between the participating
     devices — they are not broadcast to every peer
   - A very large or frequently-changing conversation can drive repeated sync rounds;
     restart the application if CPU stays pinned

3. **System Monitoring**
   - Use system monitoring tools to identify the cause
   - Consider restarting the application

### High Memory Usage

**Symptoms:**

- Application memory usage keeps growing
- System running low on memory
- Application becomes unresponsive

**Solutions:**

1. **Message Cache**
   - Mesh-Talk caches messages for performance
   - Restart the application to clear the cache

2. **Large Message Volume**
   - Very large messages or high message volume can increase memory usage
   - Consider breaking large messages into smaller chunks

3. **Memory Leaks**
   - If memory usage continues to grow, report the issue
   - Provide detailed reproduction steps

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

3. **Monitor Network Traffic**
   ```bash
   # Monitor all network traffic from the application
   sudo wireshark
   ```

### Configuration Files

Mesh-Talk anchors its data and configuration under the home directory:

- **macOS / Linux**: `~/.mesh-talk/`
- **Windows**: `%USERPROFILE%\.mesh-talk\`

Per-account encrypted stores live under `~/.mesh-talk/accounts/<user_id>/`. Check these
directories for:

- Encrypted data stores (event logs, device/account keystores, ratchet + sender-key state)
- Per-account history and config (`config_store`)
- Log files

## Getting Help

If you're unable to resolve your issue using this guide:

1. **Check GitHub Issues**
   - Search existing issues: https://github.com/yourusername/mesh-talk/issues
   - If your issue isn't reported, create a new one

2. **Provide Detailed Information**
   When reporting an issue, include:
   - Mesh-Talk version
   - Operating system and version
   - Exact error messages
   - Steps to reproduce the issue
   - Debug logs if applicable

3. **Community Support**
   - Ask in the project's GitHub Discussions if that feature is enabled, or open an issue
     for a reproducible non-security bug

For release-specific differences, check the
[release notes](https://github.com/OctopusGarage/mesh-talk/releases) alongside this guide.

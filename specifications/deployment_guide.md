# Mesh-Talk Deployment Guide

This guide provides instructions for deploying Mesh-Talk on different platforms including macOS, Windows, and Linux. Mesh-Talk ships as a desktop app built with Tauri (the `mesh-talk` binary); a headless node binary (`mesh-talk-node`) is also available for testing and for running a post-office relay.

## Table of Contents

1. [Prerequisites](#prerequisites)
2. [Headless Node Deployment](#headless-node-deployment)
3. [GUI Version Deployment](#gui-version-deployment)
4. [Platform-Specific Instructions](#platform-specific-instructions)
   - [macOS](#macos-deployment)
   - [Windows](#windows-deployment)
   - [Linux](#linux-deployment)
5. [Troubleshooting](#troubleshooting)

## Prerequisites

To install a published build, follow the [release installation guide](../docs/updates.md#download-verification-and-installation). The tools below are required when building from source.

### Rust Toolchain

Install [rustup](https://www.rust-lang.org/tools/install) and update the
[project toolchain](../rust-toolchain.toml) before building. The stable channel
includes Cargo, rustfmt and Clippy in this checkout. The Linux preflight
[image](../scripts/pr-platform/Dockerfile) uses Rust 1.100.1. Refresh the image
tag when updating the preflight baseline.

```sh
rustup update stable
rustup show active-toolchain
rustc -V
cargo -V
cargo fmt --version
cargo clippy --version
```

If the reported compiler differs from `rustup run stable rustc -V`, check
the executable search path. A standalone compiler such as Homebrew Rust
does not follow the rustup toolchain file. Update that installation or put
the rustup proxies first. For PWA builds also install the target with
`rustup target add wasm32-unknown-unknown --toolchain stable`. The fuzz
and sanitizer runners select their own nightly toolchains.

### Node.js and npm

- Node.js 22.12 or newer
- npm (comes with Node.js)
- Installation: https://nodejs.org/

### Source build helpers

- Python 3.11 or newer (`python3`), used by the managed build/cache owner.
- GNU Make for the commands below. On Windows, use Git Bash with Make and
  `python3` available on `PATH`, alongside the MSVC toolchain.
- The Tauri CLI is installed locally by `make dev`; a global `cargo-tauri`
  installation is not required.

### Platform-Specific Dependencies

#### macOS

- Xcode Command Line Tools: `xcode-select --install`
- Additional dependencies will be automatically handled by Tauri

#### Windows

- Visual Studio Build Tools or Visual Studio Community
- WebView2 Runtime (usually pre-installed on Windows 10+)

#### Linux

- Development packages for GTK and WebKit
- For Debian/Ubuntu builds: `sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev patchelf`

## Headless Node Deployment

`mesh-talk-node` is the headless node binary — a CLI over the same core, useful for
testing on a server and for running an always-on **post office** relay.
Tagged releases provide separate signed post-office ZIPs for macOS, Windows,
and Linux. Linux also has an `amd64`/`arm64` GHCR image. See the
[post-office release guide](../docs/post-office-release.md) for packages,
verification, and a persistent Docker Engine setup.

### Building the node

1. Navigate to the project root directory:

   ```bash
   cd mesh-talk
   ```

2. Build the node binary (the bin lives in the `mesh-talk-core` crate):

   ```bash
   cargo build --release -p mesh-talk-core --bin mesh-talk-node
   ```

3. The compiled binary will be located at the workspace root:
   - macOS/Linux: `target/release/mesh-talk-node`
   - Windows: `target/release/mesh-talk-node.exe`

### Running the node

From the repository root, use a separate profile directory for each role. For
the relay example, first provision the private password file described below.

```bash
# a normal headless node
./target/release/mesh-talk-node --keystore ~/.mesh-talk/participant/device.keystore --password "<pw>" --name "YourName"
# run as a store-and-forward relay
./target/release/mesh-talk-node --keystore ~/.mesh-talk/relay/device.keystore --password-file ~/.mesh-talk/relay.password --name "relay" --post-office
```

Parameters:

- `--keystore`: path to the encrypted identity keystore (created if absent) — **required**
- `--password` or `--password-file`: password that encrypts the keystore and
  relay log — **one is required**. A service should use a private regular file
  (mode `0600` on Unix) so its password is absent from process arguments and the
  service configuration. Store that file in a directory accessible only to its
  owner. Back it up alongside the keystore; losing it makes the stored relay
  identity and ciphertext unreadable.
- `--name`: this node's display name on the LAN — **required**
- `--port`: TCP port for peer connections (participant: OS-assigned; post office: 47479)
- `--discovery-port`: UDP discovery port (participant: 47474; post office: 47478). With its default discovery port, a post office also announces on the shared LAN port 47474.
- `--post-office`: run in relay mode (stores-and-forwards recipient-encrypted
  opaque event wrappers for offline peers)

Desktop users can turn off use of discovered relays in **Settings → Network & delivery →
Use post-office relays**. The per-device preference is on by default and takes
effect on the running node. Turning it off stops that device's relay uploads and
downloads, so offline delivery may wait until a peer is reachable directly.
Several relays may advertise on one LAN. Clients support a preferred directly
reachable LAN/Tailscale relay with eligible alternatives; an alternative must have
a surviving onward route for cross-site delivery. Independent mailbox-only relays
do not replicate automatically. Equal bridge relays can reconcile eligible opaque
mailboxes after explicit enrollment through a shared public trust manifest. See
[the federation deployment workflow](../docs/network/post-office-federation.md).

**Settings → Network & delivery** also exposes independent relay sending/receiving,
public bridge discovery and physical-LAN-only discovery. Master-off overrides relay
data/directory participation without erasing saved preferences. See
[the settings contract](../docs/network-design-reference.md#4-settings-and-deployment-configuration).

The production relay rejects old
clear-header uploads. It cannot read the inner event or channel names, but
its authenticated connections and timing can reveal communication patterns.
Pending events stored only in the older clear-header format require the
original sender to retry through an opaque mailbox or deliver directly.
See [relay metadata privacy](../docs/network/post-office-metadata-privacy.md).

Allow LAN multicast to `224.0.0.167` on UDP 47474. For routed discovery, allow
UDP to the configured discovery port. Allow inbound TCP on the node’s listener
port from the networks it serves.

### Data directory ownership

Give each node its own profile directory on a local filesystem. The participant
and post-office CLI both lock `node.lock` in the keystore's parent directory
before opening keys or stores. Startup transfers the lease to the participant
node or indexed relay store. The desktop participant runtime and dedicated bot
host use the same lock in their respective account profile directories. A second
cooperating owner is refused even during startup.

The dedicated relay owns its maintenance, reconciliation, inbound sessions,
discovery and gateway proxy tasks. Unix SIGINT/SIGTERM stop admission, cancel
and join these tasks, and finish any admitted synchronous database slice before
releasing storage. A faulted database exits through this owner rather than being
advertised indefinitely; existing macOS/Windows service restart throttling remains
in effect. Windows forced Scheduled Task termination is a crash boundary and
needs native restart/WAL recovery verification, rather than Unix graceful-stop
claims. Aborted or reset accepts discard only that connection and yield before
continuing on the same listener. This includes Mio's bare macOS invalid-address
conversion error after a peer resets a queued connection. Interrupted or
would-block failures without progress use a persistent 20 ms to 1 s capped
backoff with fixed retry state.
Other errors retain their original cause and fail with accept-operation context.
Unrelated session completions do not reset an outstanding accept retry, and
shutdown can cancel it immediately. See [indexed relay resource bounds](../docs/network/post-office-federation.md#indexed-relay-runtime-and-resource-bounds).

A busy directory can still have a live owner. Locate it with the service manager
or OS process list and stop it before restarting against the same profile. Keep
`node.lock` in place. Its PID is diagnostic and Windows can prevent another
handle from reading it. A normal stop unlocks the file; process termination
also releases ownership. Restarting with the original directory preserves the
identity and queued events.

Stop all older writers before changing versions. Current startup rejects a live
legacy PID, but an older writer or standalone store that bypasses the lease can
still conflict. Resolve permission or unsupported-locking errors before opening
the directory. See the [profile storage contract](../docs/ARCHITECTURE.md#storage-replay-and-query-budgets).

### Installing the node system-wide

#### macOS/Linux

```bash
sudo cp target/release/mesh-talk-node /usr/local/bin/
```

For an unattended macOS relay, follow the [macOS boot-service runbook](../docs/network/post-office-macos-service.md).
It covers selecting and verifying the binary for Intel or Apple Silicon,
preparing the relay as the service user and activating the system LaunchDaemon.
The daemon starts before login and runs the node as the service user.

#### Windows

Copy the `mesh-talk-node.exe` file to a directory in your PATH, or add the target directory to your PATH environment variable.
For an always-on relay, install it as a `SYSTEM` Scheduled Task with a private
password file and LAN-scoped firewall rules. See the
[Windows relay service runbook](../docs/network/post-office-windows-service.md) for the
tested build, update, health, and cross-machine E2E commands.

## GUI Version Deployment

The GUI version of Mesh-Talk provides a desktop application with a graphical interface.

### Building the GUI Version

1. Navigate to the project root directory:

   ```bash
   cd mesh-talk
   ```

2. Prepare locked Rust and frontend dependencies from the repository root:

   ```bash
   make dev
   ```

3. Build the GUI version for your platform. For macOS without Developer ID
   credentials, use the [local package command](#local-macos-source-package) instead:
   ```bash
   make tauri-build
   ```

Desktop builds start without optional avatar, theme, or sticker packs and animated
Noto sticker files. Packs can be installed later from the marketplace or local ZIPs.
No edition flag is required. See
[`docs/features/CUSTOMIZATION_PACKS.md`](../docs/features/CUSTOMIZATION_PACKS.md).

For development with hot reload, use `make tauri-dev` after setup and keep its
terminal open. It starts the frontend server and desktop process; install the
package produced by the applicable build command when you want an application
in your OS's normal application location. Setup fetches Rust dependencies without
compiling the desktop before its frontend resources exist.

### Build Options

You can customize the build with the following options:

- Build for a specific platform:

  ```bash
  node frontend/node_modules/@tauri-apps/cli/tauri.js build --target x86_64-apple-darwin    # macOS
  node frontend/node_modules/@tauri-apps/cli/tauri.js build --target x86_64-pc-windows-msvc # Windows
  node frontend/node_modules/@tauri-apps/cli/tauri.js build --target x86_64-unknown-linux-gnu # Linux
  ```

- Create a debug build:
  ```bash
  node frontend/node_modules/@tauri-apps/cli/tauri.js build --debug
  ```

### Installation Packages

With the default Cargo target directory, a native release build writes packages
under `target/release/bundle/`. An explicit target adds its triple after
`target/`, and a debug build uses `debug/` in place of `release/`.

| Platform | Local package formats | Installers in the release ZIP |
| --- | --- | --- |
| macOS | Application bundle and DMG | DMG |
| Windows | NSIS EXE and MSI | NSIS EXE and MSI |
| Linux | DEB, RPM and AppImage | DEB, RPM and AppImage |

Follow the [release installation guide](../docs/updates.md#download-verification-and-installation)
to select and verify a published download.

## Platform-Specific Instructions

### macOS deployment

#### Installing and verifying the macOS app

1. Open the verified DMG or use the application bundle from a local build
2. Drag the Mesh-Talk application to your Applications folder
3. Launch from Applications or Spotlight search

Keep one installed application in `/Applications` and retain the same destination
during updates, for example `/Applications/Mesh-Talk.app`.
Keep build outputs and backup archives separate from that installation. After
replacing the app, verify its bundle identity, icon and the actual launcher entry;
opening an executable directly does not validate Launchpad or Dock shortcuts.
An obsolete launcher record can show a question mark even when the current app
exists. Qualify the stale record against its resolved file and bundle identity
before removing it, preserve other application records and layout, and verify
the remaining entry actually opens the installed app. Do not reset the whole
launcher database to repair one stale entry.

Local ad-hoc signing is separate from Developer ID distribution. Restricted
entitlements require the corresponding signing authorization; structural
signature verification alone does not establish that macOS will launch a
package. Verify the final installed bundle and its packaged copy on the target
machine. Keep the previous application recoverable until that launch succeeds.

#### Local macOS source package

Run `make tauri-build` from the repository root after `make dev`. Local and release
builds sign the complete app using the same configuration. The default ad-hoc
signature binds the configured bundle identifier and resources. The normal Tauri
bundle hook also includes all four default app icons and the signed Dock plug-in;
no separate preview packager is needed. Install Python 3.9 or newer and the image
renderer (`brew install librsvg`) alongside Xcode command-line tools. The generator
reads the product version through the existing Node version owner. Both ARM64 and
Intel packages include matching native code; Universal source bundles include both.
Missing tools or incomplete kits stop packaging. See
[macOS built-in icons](../docs/features/CUSTOMIZATION_PACKS.md#built-in-defaults-on-macos). Release archive
authentication and notarization have separate requirements.

#### Code Signing (for distribution)

Use the [release workflow and verification procedure](../docs/updates.md#download-verification-and-installation)
for distribution. The release ZIP has its own signature and build attestation.
A local ad-hoc package is for testing on the target Mac.

### Windows deployment

#### Prerequisites

- Windows 10 or higher
- WebView2 Runtime (usually pre-installed)

#### Installation

1. Choose the EXE installer for a standard installation or the MSI for a managed installation
2. Run the installer and follow the installation wizard
3. Launch from the Start menu

### Linux deployment

#### Prerequisites

- A distribution with the Tauri 2 WebKit/GTK runtime dependencies

#### Installation Options

##### Using .deb Package (Debian/Ubuntu)

```bash
sudo dpkg -i mesh-talk_x.x.x_amd64.deb
sudo apt-get install -f  # Fix any dependency issues
```

##### Using AppImage

1. Download the `.AppImage` file
2. Make it executable:
   ```bash
   chmod +x mesh-talk_x.x.x_amd64.AppImage
   ```
3. Run directly or move to `/usr/local/bin/` for system-wide access

#### System Integration

The `.deb` package adds a desktop launcher; inspect the package contents if you
need its exact installed paths on your distribution.

## Troubleshooting

### Common Build Issues

#### Missing Dependencies

If you encounter missing dependencies during build:

```bash
# macOS
xcode-select --install

# Ubuntu/Debian
sudo apt update
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev patchelf

# For other distributions, use the Tauri 2 prerequisites for your target.
```

#### Rust Compilation Errors

Update your Rust toolchain:

```bash
rustup update
```

#### Node.js Version Issues

Ensure you're using a compatible Node.js version:

```bash
node --version  # CI uses Node.js 22
```

### Runtime Issues

#### Application Won't Start

1. Check that all prerequisites are installed
2. Verify the application has necessary permissions
3. Check system logs for error messages

#### Network Discovery Not Working

1. Ensure UDP port 47474 (multicast group 224.0.0.167) is not blocked by firewall
2. For automatic LAN discovery, check that nodes share a local network segment;
   for routed or bridged discovery, check the configured network path and client
   opt-in in the [topology guide](../docs/network/network-topologies.md)
3. Verify that the network allows multicast/UDP between hosts. Some guest or
   client-isolated Wi-Fi networks block peer traffic. On macOS, check the app's
   local network access and firewall settings.

### Local Storage Issues

Mesh-Talk keeps protocol and account data as encrypted files under `~/.mesh-talk`.
Optional installed packs are kept separately in the webview's IndexedDB, and some
UI preferences use local storage. If an encrypted account store appears corrupt:

1. Close the application and preserve a copy of the affected data directory before
   attempting recovery. Keep the original encrypted stores and keys intact.
2. Record the error and check available disk space, file permissions and whether
   another process is using the profile. Do not remove an account directory as a
   general repair step.
3. If you have a verified `.mtbackup` archive and its matching recovery key, follow
   [backup and recovery](../docs/features/backup-recovery.md) to restore under an unused local
   username. Restore creates a new device; it does not repair or merge into the
   damaged profile or revoke its identity.

Peer synchronization can supply only retained, authorized content over an available
path. It cannot replace missing local keys or guarantee complete history or file
bytes. Keep the preserved profile for diagnosis if no verified recovery path is
available.

### Platform-Specific Troubleshooting

Use the [platform troubleshooting guide](troubleshooting_guide.md#platform-specific-issues)
for Gatekeeper or SmartScreen warnings, missing WebView2 and Linux runtime
errors. Verify the downloaded release before replacing an installed app.

## Support

For additional help, please:

1. Check the project documentation
2. Search existing issues on the project's GitHub repository
3. Create a new issue with detailed information about your problem

For current release packages and verification steps, use the
[Releases page](https://github.com/OctopusGarage/mesh-talk/releases) and the
[release guide](../docs/updates.md).

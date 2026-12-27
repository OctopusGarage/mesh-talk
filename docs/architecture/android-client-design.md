# Native Android client design

**Internal ARM64 prototype.** The first field test is simple. Two people install Mesh-Talk on Android,
create separate accounts and join the same Wi-Fi network. With the router's
internet connection unplugged and every computer and post office off, they can
find each other, exchange encrypted text and reopen the conversation after a
restart. The same phone can chat with an existing desktop over the LAN.

The [Android request](https://github.com/OctopusGarage/mesh-talk/issues/481)
asks for an easy way to install the app. The [follow-up](https://github.com/OctopusGarage/mesh-talk/issues/481#issuecomment-8096991639)
highlights the desktop look, responsiveness and short learning curve. Use
those qualities to evaluate the first conversation on a phone.

The [internal APK](#build-the-rust-library-into-the-apk) runs independently
of the [paired browser preview](../help/topics/link-devices.md#pair-a-phone-with-the-browser-gateway-preview).
It supports a single password-protected profile, opt-in foreground discovery
and direct text conversations. The [readiness checks](../requirements/android-client-readiness.md)
separate this implementation from physical-device qualification and release.

## Product boundary

The phone owns a device identity, an encrypted profile and a running participant
while active. Each peer discovers and authenticates the other directly. An
approved post office can later hold encrypted messages while a peer is away.
No desktop gateway, web origin, cloud account or push provider is required for
the first conversation.

| Capability | First independent client | Expansion condition |
| --- | --- | --- |
| Identity | Create a local user, account and device. Unlock, lock and reopen the same profile. | Offer a second device on an existing account only after validating its authority and revocation. |
| Nearby and chat | Visibility controls, nearby people, conversations, account DMs, replies, drafts, paged history and delivery status. | Add a post-office **client** after proving direct operation and recovery without an office. |
| Mobile integration | System Back, keyboard, accessible touch controls, permission recovery and foreground catch-up. | Qualify notifications and background work independently. |
| Groups and media | Preserve compatible history and show an honest placeholder for unsupported content. | Add groups, images and files with membership, consent and interrupted transfer tests. Qualify calls separately. |
| Desktop and service roles | Omit tray, desktop updater, gateway hosting, office service, automation and local agent endpoints. | Drive, Forum, Moments, administration and remote control remain outside this design. |

The [PWA](shared-client-office-architecture.md) keeps its independent device
certificate, browser storage and authorized HTTPS/WSS routes. It can reach an
eligible office when its paired desktop is offline. Android adds native socket
access and independent enrollment. Keep the PWA installable and test existing
browser interoperability when a shared rule changes.

The requester mentioned Android development and testing. Clarify whether
they chat with teammates, move builds or logs between their own devices,
or need the same account on both. Ask whether the devices share a LAN.
Use those answers to prioritize extensions after the first LAN chat.

### First conversation on a phone

Open the conversation list after unlock. Keep saved conversations usable while
the network starts. Opening **Nearby** explains local visibility and requests
access when needed. A person can return to history after declining. Show
permission denial, no usable interface and an empty discovery result as
different states, each with a relevant action.

Group visible devices by verified account. Show a distinguishing identity
detail for equal names. Open one conversation at a time and keep its draft
when Back returns to the list. If a peer disappears while the user types,
preserve the draft and show the actual send state. A notification may open
a chat only after unlock and validation of its original account and target.

## Desktop and mobile experience

### Shared design system

Use the [desktop visual system](../../frontend/DESIGN.md) as the reference.
Keep the warm light and charcoal-green dark surfaces, true-black OLED canvas,
verdigris accent and distinct incoming and outgoing bubbles. Preserve the
type hierarchy with scalable system text and monospace identifiers.

The Gradle `generateMeshTheme` task reads the [existing CSS tokens](../../frontend/src/index.css)
and generates Kotlin colors for light, dark and OLED, including OLED's
inherited dark roles. A missing required role fails the build. Retain the
desktop CSS names and check resolved colors for each base theme. Keep platform layout,
touch targets and font scaling in the host. Custom theme packs and syncing
preferences are separate choices.

| Desktop cue to keep | Phone interaction |
| --- | --- |
| Avatar, name, unread emphasis and draft preview | Open the profile from the avatar and the chat from the row. On a narrow screen, Back restores the list position. |
| Conversation header, reply context and bottom composer | Keep the composer above the keyboard and system insets. Offer reply and message actions through a touch menu and accessible actions. |
| Presence by the avatar and receipt icons beside the timestamp | Let a tap reveal what each signal means. Pair icons with accessible labels. Only recipient confirmation earns the delivery check. |

### Responsiveness

Show saved conversations as soon as the unlocked profile is ready. Keep
discovery, history reads and catch-up off the input path. While older pages
load or a peer disconnects, keep typing, scrolling and Back responsive.
Show a pending bubble on submission and update it in place as the
[send progresses](#send-a-message-and-recover-a-lost-result).
Measure [interaction and delivery separately](../requirements/android-client-readiness.md#phone-experience)
to distinguish input lag from a slow connection.

## Why this combination

| Reference | Design lesson | Application to Mesh-Talk |
| --- | --- | --- |
| [Alma mobile](https://alma.now/docs/zh/guide/mobile) and its [Android connection interface](https://github.com/yetone/alma/blob/ac4ba9ce3f6ff79a92f5eee43b6a134f855294dc/android-native/app/src/main/java/me/yetone/alma/networking/Backend.kt) | A native UI can hide route selection behind typed operations. Its paired host executes the remote work. | Keep platform screens independent of transport. Use [shared contract fixtures](https://github.com/yetone/alma/blob/ac4ba9ce3f6ff79a92f5eee43b6a134f855294dc/android-native/app/src/test/java/me/yetone/alma/chat/DeltaContractTest.kt) for projections implemented in different languages. Run chat on the phone. |
| [LocalSend Rust binding](https://github.com/localsend/localsend/blob/v1.19.1/packages/localsend_isolates/rust/Cargo.toml) and [Android build](https://github.com/localsend/localsend/blob/v1.19.1/packages/localsend_isolates/rust_builder/android/build.gradle) | Its Flutter client embeds a Rust library. [Discovery](https://github.com/localsend/localsend/blob/v1.19.1/packages/localsend_isolates/rust/src/api/discovery.rs) tries cheap paths before broader probes. | Embed the existing Rust participant. Retain Mesh-Talk's signed announcements, secure sessions and delivery evidence. |

Prefer Kotlin and Jetpack Compose for the smaller screen set, permission
prompts, file pickers and Android lifecycle. This costs a second presentation
implementation and a binding to maintain. Tauri mobile remains a candidate if
reusing web interactions materially reduces that cost. Compare the same chat,
startup, accessibility and network transitions on the same device. Either UI
can host Rust. Flutter would introduce another UI stack and a different binding.
Packaging the existing browser client alone would leave LAN discovery unsolved.

## One application layer, two native hosts

Use the embedded option in the [shared runtime design](shared-runtime-design.md#distribution-and-installation-ownership).
The first build links Core into the Android process. Both hosts already use
Core's profile lease, participant runtime, account drafts, send admission,
delivery receipts and encrypted history. The diagram shows the intended
extraction point for additional business logic shared by both hosts.

```text
Desktop process                         Android process
React                                   Jetpack Compose
  | typed IPC                             | screen state and actions
src-tauri                               android-native/app
  |                                      | platform services + mesh-sdk
  |                                      | generated Kotlin bindings
  |                                     mesh-talk-mobile-ffi (.so)
  |                                      |
  +-------------- Rust calls ------------+
                      |
                mesh-talk-app
                      |
                mesh-talk-core
                      |
          mesh-talk-protocol + Mesh Foundation
```

The two builds share source. Each installation has its own runtime, keys and
files. There is no loopback HTTP API, CLI child process or desktop service in
the APK. A later Swift binding could consume the same operations.

| Owner | Responsibilities and limits |
| --- | --- |
| [Android app](../../android-native/app/build.gradle.kts) | Build the library and bindings. Compose screens, navigation, user consent, Wi-Fi callbacks and multicast lock. A ViewModel retains the session across Activity recreation. |
| [Mobile binding](../../crates/mesh-talk-mobile-ffi/src/lib.rs) | Expose a typed session and disposable projections. Own the embedded runtime and release tasks and storage on lock. Keep protocol objects private to Rust. A separate Gradle SDK module can wait for another consumer. |
| `mesh-talk-app` (proposed) | Coordinate the local user, session generation, app lock, capability policy, conversation projections and authorized operations. Accept platform services explicitly. |
| [Desktop host](../../src-tauri/src/runtime_bootstrap.rs) | Retain Tauri IPC compatibility, window and OS integration, desktop credentials and service installation. Adapt the shared operations to the current desktop API. |
| [Core](../../crates/mesh-talk-core/src/lib.rs) | Own the node, discovery, transport, identity, encrypted data, sync, acceptance, retries and receipt validation. |
| [Protocol and Foundation](sdk-business-boundary.md#choosing-an-owner-for-new-or-changed-mechanisms) | Preserve application wire formats and use the existing SDK mechanisms. Keep Android and UI dependencies out of both layers. |

### Extract one operation at a time

First link a minimal binding to Core. Use the first operation needed by both
hosts to justify moving a module into the shared application. Start with
[desktop text admission](../../src-tauri/src/owner_commands.rs), its
[session checks](../../src-tauri/src/runtime_admission.rs) and the
[existing DM operation](../../crates/mesh-talk-core/src/node/dm.rs).
Keep the desktop command name, payload, returned ID and error behavior stable.
Run the same rejection, acceptance and recovery cases through both adapters.
Move history, drafts and session orchestration as each gains a second caller.
Leave window state, biometric prompts and platform-specific login storage with
their hosts. Avoid a second delivery queue or replica of the transcript.

Apply capability checks at three boundaries.

1. **Build.** Isolate CLI, browser gateway and office server dependencies behind
   additive features or host packages. Audit the [current Cargo graph](../../crates/mesh-talk-core/Cargo.toml),
   including Clap, Axum, WebAuthn and Web Push. Keep the office client separate
   from serving an office. Build the mobile library independently to detect
   [features unified by another workspace member](https://doc.rust-lang.org/cargo/reference/features.html#feature-unification).
2. **Runtime.** Apply the mobile capability policy before starting any worker
   or accepting a peer. Extend [startup options](../../crates/mesh-talk-core/src/node/runtime_startup.rs)
   and audit [participant tasks](../../crates/mesh-talk-core/src/node/participant_runtime.rs).
   Existing optional switches cover only some services. Check incoming requests,
   advertisements, scheduled work and local commands against the same policy.
3. **UI.** Expose only actions supported by the build, unlocked profile,
   permissions and current grants. A stale screen cannot authorize an action.
   Keep decoders and access checks needed for existing conversations even
   when their editors are absent.

## Identity, storage and device loss

**Independent account.** Create the [local user, account and device](../../GLOSSARY.md#identity-and-access)
on an explicit first-run action. Use the existing account and device keystores
and device certificate. Reopening a locked or damaged profile must never create
a replacement identity. Account recovery on a new installation requires an
authorized [recovery source](../features/backup-recovery.md).

**Joining an account is a separate capability.** The [native linking exchange](../../crates/mesh-talk-core/src/node/linking.rs)
transfers the account secret. A [lost linked computer](../help/topics/link-devices.md#if-you-lose-a-linked-computer)
cannot be individually revoked under that model. Browser enrollment issues a
certificate and a scoped access grant. The native [Node](../../crates/mesh-talk-core/src/node/node.rs)
currently expects an account capable of issuing certificates. A browser grant
alone cannot satisfy that contract.

The proposed linked phone generates its own device keys. An authorized device
approves a short-lived, single-use enrollment bound to that device and account.
Keep account signing and further enrollment with the authorized account owner.
Before enabling this mode, specify which operations need account signatures,
how a phone proves its scope to direct peers and offices, and how they learn
of expiry or revocation. Require a compatible peer for each restricted operation.
Fail closed on incompatible peers or stale authority. Never fall back to
exporting the account secret. Document the maximum offline authorization window
and what copies remain on a lost phone before promising revocation.

| Data | Writer and lifetime |
| --- | --- |
| Device and account keys, encrypted profile | Rust holds the exclusive profile lease in app-private storage. Android Keystore can protect a local unlock secret. Keep the existing encrypted formats and exclude device credentials and live session state from automatic backup or transfer. |
| History, outgoing requests, receipts, drafts and cursors | The corresponding Rust store owns each durable write. Scope drafts to the local user and verified conversation. An accepted send consumes only the matching draft revision. Recover after process death with all UI caches empty. |
| Current screen, scroll and in-flight requests | Compose may discard these. Restore a chat only under the matching session and conversation. Clear protected content on lock or account change. |

Apply the [storage ownership rules](../ai-coding-reliability.md#choose-the-storage-owner).
On [Keystore](https://developer.android.com/privacy-and-security/keystore)
invalidation, preserve the encrypted files, block protected work and explain
the available recovery choices. Never save the login password in preferences
or import a live PWA session.

## Interface between Kotlin and Rust

[MobileSession](../../crates/mesh-talk-mobile-ffi/src/lib.rs) exposes synchronous
UniFFI calls. [PhoneModel](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/PhoneModel.kt)
serializes them off the UI thread and checks session, screen and network
generation before applying results. A callback carries only a wake. A single
conflated channel schedules projected reads. Rust alone advances the private
profile's native UI reception cursor after materializing the inbox. This
acknowledgement has no read-receipt meaning.

The initial view returns up to 128 people, loads the last 40 messages and
expands in steps of 40 to 160. Text and drafts are limited to 8 KiB of UTF-8.
The host caches contact IDs by Core history revision and holds at most two
immediate send flushes. Core owns deferred delivery. Full pagination and the
remaining operations below are requirements for subsequent qualification.

| Operation | Result and failure semantics |
| --- | --- |
| Open or unlock a profile | Return the active account, device, session generation and available capabilities. Permission denial for LAN access still permits offline history. |
| Set network policy or request discovery | Supply the authorized networks and visibility policy. Report the actual listener state. Coalesce overlapping refresh requests. |
| List conversations, nearby peers or history | Return a bounded page and continuation. Distinguish remembered names, fresh presence and verified identities. |
| Submit text or query an earlier submission | Bind a caller request ID to the destination, body, reply and options. Return the accepted logical message ID or an explicit rejection or unknown outcome. |
| Observe changes, read a page and acknowledge it | A wake carries a revision. Read the requested domain under the current session. Acknowledging consumption leaves read state unchanged. |
| Lock, switch user or close | Revoke admission, detach observers and retire owned work. Return completion only when the relevant resources can safely be reused. |

Run storage, key derivation and network waits off the UI thread. Keep one Rust
executor for the active runtime. Give each subscription an explicit close path.
Map typed errors to actions such as unlock, grant access, retry the same request
or recover the profile. Keep private keys, database paths, live sockets and
unbounded byte arrays out of the interface.

### Send a message and recover a lost result

1. Persist the pending user action with a stable request ID before submitting it.
   Address the peer's account. Let Core select eligible devices using the
   [account message contract](communication-channels.md).
2. Extend the existing [retry-safe admission](../../crates/mesh-talk-core/src/node/outgoing_message.rs)
   for the supported options. Recheck the exact session, lock and authorization
   around each synchronous commit. Hold no host lock across a network wait.
   Record the request binding with the durable message acceptance.
3. Replace the pending bubble with the returned logical ID. If Android dies
   after commit and before the result, query or resubmit the same request.
   Reject a changed payload under that ID. If the retained binding has expired
   and history cannot resolve the outcome, require user review before sending again.
4. Core owns fan-out, retry and verification. Show [acceptance, custody,
   recipient confirmation and read state](../../GLOSSARY.md#acceptance-and-delivery)
   separately. Closing a screen cancels its wait. Accepted work survives.

### Receive while the screen changes

Use [bounded startup](../../crates/mesh-talk-core/src/node/runtime_startup.rs)
and the [reception cursor](../../crates/mesh-talk-core/src/node/host_reception.rs).
The exclusive Android profile uses the existing native UI slot
(`ReceptionConsumer::Desktop`). It shares no database or cursor with a
desktop installation. Retain one pending wake per domain and
one in-flight page per consumer. Bound both rows and bytes. Apply each page
by logical ID, persist progress and acknowledge only that page. Reconcile
from the last durable cursor on launch, resume or a missed wake. An alert
cannot advance the UI cursor. See the [reception sequence](event-driven-design.md#follow-the-reception-path).

## LAN discovery and delivery

Keep the [existing discovery protocol](../ARCHITECTURE.md#4-networking--delivery-discovery-node-postoffice)
and [port rules](../network-design-reference.md#managed-discovery-ports).
The usual LAN discovery address is **224.0.0.167 UDP 47474**. An installation
using a different discovery port needs a matching configuration.

1. After unlock and permission, choose eligible interfaces, bind the TCP listener
   and obtain its actual port. Load visibility and contact policy before starting
   [discovery](../../crates/mesh-talk-core/src/discovery/service.rs).
2. Send the signed announcement by UDP multicast and listen for announcements
   and unicast responses. Verify signatures and expire stale observations.
   Keep duplicate display names distinguishable. An IP address grants no access.
3. Dial the advertised TCP endpoint. Bind the Noise session to the expected
   device and check account and conversation authority. Exchange encrypted
   events and recipient evidence over the existing transport. No chat body
   enters a discovery datagram.
4. If multicast is filtered, try authorized known endpoints and the existing
   bounded LAN unicast fallback. Respect hidden mode and physical LAN scope.
   If the access point isolates clients, show that the direct path is unavailable.
   Keep accepted work pending until an eligible path becomes available.
   A denial or identity failure must never trigger a route around that decision.

### Beyond one LAN

The first Android test needs only a working LAN. Mesh-Talk supplies no
default internet relay. Keep route setup out of first use and qualify the
following [desktop paths](../help/topics/routed-networks.md) independently
before offering them on Android.

| Situation | Message path |
| --- | --- |
| Peers can reach each other over an existing route or VPN | Local multicast may stop at the subnet boundary. Try an authorized remote address with [routed discovery](../network/routed-network-discovery.md), verify the peer and chat directly over encrypted TCP. No post office is required. |
| Peers cannot connect directly or are online at different times | Both sides can opt into a reachable [post office](../help/topics/post-offices.md) run by a user or their team. It can hold encrypted messages for later pickup. Trusted, connected offices can also bridge sites. Custody and recipient confirmation remain separate. |
| Neither path is available | Keep accepted messages pending. Explain how to reconnect. Mesh-Talk cannot connect isolated networks on its own. |

Use an explicit endpoint for the first routed test. Desktop VPN inventory
commands are outside the APK. Keep discovery through an office independent
of permission to send or receive through it.

### Android network adapter

- Declare internet access. On Android 17 and later when targeting API 37 or
  above, request [local network access](https://developer.android.com/privacy-and-security/local-network-permission)
  before using LAN sockets. On denial or revocation stop local traffic, explain
  the limitation and offer a retry after the user changes the permission.
- Use [network callbacks](https://developer.android.com/develop/connectivity/network-ops/reading-network-state)
  for eligible Wi-Fi networks, including a LAN without validated internet when
  cellular is the default. Feed link changes into the existing
  [handoff owner](../network-design-reference.md#network-handoff). On network
  loss invalidate old routes and late results. Rejoin multicast on the new
  interface. Constrain individual sockets where necessary and respect VPN policy.
- Declare `CHANGE_WIFI_MULTICAST_STATE` when using a
  [multicast lock](https://developer.android.com/reference/android/net/wifi/WifiManager.MulticastLock).
  Scope the lock to active discovery and release it on cancellation, loss of
  access or suspension. A lock cannot make an isolated access point forward packets.
- The current fallback checks interfaces every two seconds on platforms without
  a native watcher. Replace that work with coalesced Android callbacks and
  bounded repair. Keep announcement cadence separate from interface checks.
  Validate any reduction against the [presence lease](../../crates/mesh-talk-core/src/discovery/roster.rs)
  on existing desktops, including networks that only pass unicast.

## Session lifetime and resource limits

The [mobile profile owner](../../crates/mesh-talk-mobile-ffi/src/profile.rs)
stages a fresh profile in Android's no-backup directory, then publishes the
completed directory. An unlock loads both existing keys under the exclusive
profile lease. Only an explicit discovery request on Wi-Fi attaches a
`PreparedParticipant`. Disconnect retires its producers and closes the
writer before reopening offline. Lock also drops the in-memory credential.
The desktop and phone share Core's encrypted `NameDirectory` implementation.
Record verified device names while nearby. Use the last known account name
offline without granting a route or indicating current presence.
Android Keystore unlock, live background mode and account linking are deferred.

| Transition | Work and completion |
| --- | --- |
| Locked to unlocked | Acquire the profile lease and verify the local user and device. Read indexed summaries and the selected chat's first page. Allow offline use if network setup fails. |
| Foreground with permission | Install one authorized participant for the current session. Subscribe before reading the initial network inventory. Reconcile durable work once. |
| Rotation or navigation | Replace the screen observer. Keep the participant, stable message IDs and profile. Ignore late results from the previous view. |
| Background or screen off | In the first release, stop active discovery, release the multicast lock, unregister network callbacks and retire foreground transport work. Persist progress at commit time because Android can terminate the process without a final callback. |
| Resume or relaunch | Recheck lock, identity, permission and interface state. Resume queued work and page through missed changes. Discard cached online indicators. |
| Lock, logout or account switch | Invalidate the session generation before awaiting workers. Stop new admissions, cancel and join owned tasks, drain admitted blocking writes and release the profile lease last. A timeout cannot authorize a second writer. |

Use the existing [scheduling owners](scheduled-work.md) for deadlines and
retries. With no network permission or while suspended, the design budget is
zero LAN sends, discovery timers and multicast locks. On a quiet foreground
screen, add no history polling or recurring full sync. Stop page reads once
caught up. Bound retries, candidates and session concurrency by the
[network budgets](../network-design-reference.md#8-resource-budgets-compatibility-and-performance).
Measure startup, active use and return to idle against the
[performance checklist](../performance-requirements.md#apply-to-every-feature).

Android [Doze](https://developer.android.com/training/monitoring-device-state/doze-standby)
can suspend network access. A later notification design may use a consented
office to send an opaque wake hint. Recheck authority before fetching mail or
opening a conversation. Preserve foreground operation if notifications are
denied. A user-enabled live mode needs a qualifying
[foreground service type](https://developer.android.com/develop/background-work/services/fgs/service-types),
a visible stop action and measured battery cost. Continuous locked-screen
delivery remains unverified.

## Build the Rust library into the APK

For a local development build install a JDK (17 or 21), the Android SDK
with platform 36, build tools 35.0.0, platform tools and NDK 28.2.13676358,
and the workspace Rust toolchain. Set `JAVA_HOME` and `ANDROID_HOME`.
The build host needs Cargo, Perl and Make for vendored native dependencies.
Run these commands from the repository root.

```sh
rustup target add aarch64-linux-android
cargo install cargo-ndk --version 4.1.2 --locked
cargo test --locked -p mesh-talk-mobile-ffi --lib
./android-native/gradlew -p android-native :app:testDebugUnitTest :app:assembleDebug
adb install -r android-native/app/build/outputs/apk/debug/app-debug.apk
```

The local artifact uses the debug signer, the internal application ID
`org.octopusgarage.meshtalk.internal`, Android 8.0 or later (API 26), target
36 and `arm64-v8a` only. On a fresh installation create a name and password,
open **Nearby** and choose **Enable discovery** on both devices. Select the
other account and send a message. Moving the app to the background locks it.
Unlock and enable discovery again to resume. Retain the same debug key for
reinstalls. Removing the app also removes its local profile.

The [Gradle tasks](../../android-native/app/build.gradle.kts) build the
participant with the regular KDF, generate Kotlin from that exact library
using locked UniFFI, then package the library and JNA.

**SQLCipher on Android.** The bundled Android SQLite build normally forces
`SQLITE_TEMP_STORE=3`. This prevents the [encrypted query pager](../../crates/mesh-talk-core/src/storage/database/query_scratch.rs)
from spilling within its memory budget and makes profile opening fail.
Gradle selects `SQLITE_TEMP_STORE=2` for this target so Core can temporarily
select file storage for that pager. [MeshTalkApplication](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/MeshTalkApplication.kt)
sets `SQLITE_TMPDIR` to the private cache directory before the first
connection. Keep the profile and its keys under no-backup storage. Verify
the packaged library with the [device test](../requirements/android-client-readiness.md#repeatable-development-checks)
after changing dependencies or build flags.

The development path does not publish artifacts. The target distribution
pipeline is as follows.

1. **Pin inputs.** Check in the Android project and Gradle wrapper. Pin Java,
   the Android Gradle plugin, Kotlin, SDK, NDK, Rust targets, cargo-ndk and a
   matching UniFFI generator and runtime. Derive the product version from the
   [workspace version owner](../updates.md#version-ownership-and-lifecycle).
   Choose a stable application ID and a monotonic Android version code before
   the first signed upgrade. Keep internal installs separate from production.
2. **Build the binding.** Compile only the mobile library target with locked
   dependencies as a Rust `cdylib`. Link Core into it. Start with
   `aarch64-linux-android` for `arm64-v8a` and use `x86_64-linux-android`
   for emulator coverage. Use [cargo-ndk](https://github.com/bbqsrc/cargo-ndk)
   to produce per-variant, per-ABI libraries under Gradle's generated
   `jniLibs` directory. Verify SQLCipher, vendored OpenSSL and all transitive
   native libraries on every selected ABI with production key derivation.
3. **Generate Kotlin.** Bind the same Rust interface through
   [UniFFI's Gradle integration](https://mozilla.github.io/uniffi-rs/latest/kotlin/gradle.html).
   Declare generated sources and native libraries as task outputs. Compile
   Kotlin against the generated types and package the selected binding
   runtime. Keep generated files out of source control.
4. **Assemble and inspect.** Gradle merges the libraries into the APK. Expect
   `lib/arm64-v8a/libmesh_talk_mobile.so` in the initial phone artifact.
   Check the [ABI layout](https://developer.android.com/ndk/guides/abis),
   dependency closure, [16 KB page alignment](https://developer.android.com/guide/practices/page-sizes)
   and a real load, unlock, encrypted write and reopen in the optimized build.
5. **Distribute in stages.** Start with an internal APK from a manual CI job.
   Keep [release signing](https://developer.android.com/studio/publish/app-signing)
   outside the repository. Fail a release build if the signing identity is
   unavailable. Verify the signer and a data-preserving upgrade before
   publishing an APK and checksum through the reviewed release workflow.
   Decide Play distribution, app bundles and other ABIs separately.

The [packaging gate](../requirements/android-client-readiness.md#packaging-gate)
owns release evidence. Open choices include minimum supported Android version,
the supported device matrix, release key custody and recovery, and acceptable
startup, package size and battery budgets. Record measured baselines with the
first candidate before setting limits.

# Native Android client design

**Product goal.** Android is a native Mesh-Talk device with the same account
and messaging behavior as Windows, macOS and Linux. A person can start on a
phone or join an existing account, use both devices at once, then turn off
the computer and keep chatting on the LAN. When the devices can reach each
other again, they reconcile the retained data selected for synchronization.

**Current build.** The [internal ARM64 APK](#build-the-rust-library-into-the-apk)
supports multiple local users with one active session. Create an account or
join one on another native device, then sign in offline. The phone can also
issue a code, manage five sync categories, review each linked device,
[edit a profile and choose a language or theme](#edit-a-profile-and-choose-appearance)
and send text to Message Yourself. Use [Account security](#manage-two-step-verification)
to enable or disable an authenticator. An existing local user can also
[link this phone to another account](#change-the-account-of-one-local-user).
After [device loss](#device-loss), replace the account on a trusted
phone. The lost device retains the old account and any local copies.
The client also supports [group chat](#use-one-group-membership-across-devices)
and [sending and saving attachments](#send-and-save-attachments).
[Native account acceptance](../requirements/android-client-readiness.md#native-account-acceptance)
is required for the first user-facing Android release.

The [Android request](https://github.com/OctopusGarage/mesh-talk/issues/481)
asks for an easy way to install the app. The [follow-up](https://github.com/OctopusGarage/mesh-talk/issues/481#issuecomment-8096991639)
highlights the desktop look, responsiveness and short learning curve. Use
those qualities to evaluate the first conversation on a phone.

## Product boundary

Start each feature with the desktop user outcome, terminology, permissions
and failure behavior. Adapt the controls to the device. For each omission,
record the platform constraint or explain why the role belongs on a desktop
or server. Features scheduled for later remain in scope. See the
[roadmap](../roadmap.md#native-android-client) for the delivery order.

| Area | Android behavior |
| --- | --- |
| Account and devices | Create an account, sign in, switch local users, join an existing account and authorize another device. Reuse the account's login, security policy, profile and sync controls. Show devices and sync progress in Message Yourself. |
| Conversations | Keep private chats, groups, Message Yourself, recent activity order, unread counts, draft previews, history pagination, search, Favorites, replies, reactions, forwarding, recall and delivery status. Apply the same membership and privacy rules. |
| Attachments and calls | Send and receive images, files and voice messages. Support audio and video calls. Use Android pickers, sharing, permissions and audio routing. Sending an APK or log to yourself is a normal file transfer. |
| Connectivity | Discover peers and chat directly without internet or a desktop. Support authorized routed connections and the post-office client, including explicit custody choices. |
| Personalization and continuity | Preserve language, themes, contact remarks, visibility, notifications, backup and recovery. Use local controls for device unlock, notification privacy and download locations. |
| Personal files | Open My drive on demand, import files and folder trees, save ordinary attachments and export verified copies. |
| Other desktop features | Evaluate the mobile workflows for Notes, Forum, Moments and remote control individually. Retain compatible records while a viewer or editor is pending. |
| Desktop integration | Use Android installation, updates and system notifications in place of the desktop installer, updater and tray. |
| Service hosting | Leave the CLI, MCP, local automation endpoints, browser gateway and post-office server to hosts configured for those roles. A suspended phone cannot provide a continuously available service. |

The [paired PWA](shared-client-office-architecture.md) remains a separate
browser client with its own certificate, revocable grant and HTTPS/WSS routes.
The APK runs its own participant. It needs no gateway, browser session or
vendor login service. Preserve browser interoperability when shared rules change.

### First conversation on a phone

Offer **Create account** and **Use an account from another device** on a
fresh install. A returning user can sign in to a local account. The
[native linking flow](#join-an-existing-account) also works with the phone
as the device keeping its account.

Open the conversation list after unlock. Keep saved conversations usable while
the network starts. Opening **Nearby** explains local visibility and requests
access when needed. A person can return to history after declining. Show
permission denial, no usable interface and an empty discovery result as
different states, each with a relevant action.

Group visible devices by verified account. Show a distinguishing identity
detail for equal names. List the user's own devices under **Message Yourself**.
On a phone, open one conversation at a time and keep its draft when Back
returns to the list. If a peer disappears while the user types,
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
touch targets and font scaling in the host. Apply portable preferences under
the appearance sync choice. Keep a missing theme selection and show a usable
base theme until the asset arrives.

The [Android locale list](../../android-native/app/src/main/res/xml/locale_config.xml)
matches the [desktop languages](../../frontend/src/lib/i18n.ts). Android
resources translate the built-in screens, accessibility labels and typed
errors. Resolve strings at display time so a configuration change also
updates an open screen. Keep names, message bodies and identifiers intact.
Use the OS language or per-app selection for sign-in and as the default
after unlock. Scope an explicit account language to the unlocked screens.
Leave the OS configuration and every other local user's choice unchanged.

| Desktop cue to keep | Phone interaction |
| --- | --- |
| Avatar, name, unread emphasis and draft preview | Open the profile from the avatar and the chat from the row. On a narrow screen, Back restores the list position. |
| Sidebar and conversation pane | Use one pane on narrow screens and a list with the selected chat when space permits. Preserve selection, scroll anchor and unsent edits across size changes. |
| Conversation header, reply context and bottom composer | Keep the composer above the keyboard and system insets. Offer the context menu on long press with accessible actions. |
| Presence by the avatar and receipt icons beside the timestamp | Let a tap reveal what each signal means. Pair icons with accessible labels. Only recipient confirmation earns the delivery check. |
| Drag and drop, desktop alerts and identity prompts | Use the system picker and share sheet, native notifications and device authentication. Retain the same confirmation and cancellation choices. |

### Responsiveness

Show saved conversations as soon as the unlocked profile is ready. Keep
discovery, history reads and catch-up off the input path. While older pages
load or a peer disconnects, keep typing, scrolling and Back responsive.
Show a pending bubble on submission, let the user type the next message
and update the original bubble in place as the
[send progresses](#send-a-message-and-recover-a-lost-result).
Measure [interaction and delivery separately](../requirements/android-client-readiness.md#phone-experience)
to distinguish input lag from a slow connection.

## Why this combination

| Reference | Design lesson | Application to Mesh-Talk |
| --- | --- | --- |
| [Alma mobile](https://alma.now/docs/zh/guide/mobile) and its [Android connection interface](https://github.com/yetone/alma/blob/ac4ba9ce3f6ff79a92f5eee43b6a134f855294dc/android-native/app/src/main/java/me/yetone/alma/networking/Backend.kt) | A native UI can hide route selection behind typed operations. Its paired host executes the remote work. | Keep platform screens independent of transport. Use [shared contract fixtures](https://github.com/yetone/alma/blob/ac4ba9ce3f6ff79a92f5eee43b6a134f855294dc/android-native/app/src/test/java/me/yetone/alma/chat/DeltaContractTest.kt) for projections implemented in different languages. Run chat on the phone. |
| [LocalSend Rust binding](https://github.com/localsend/localsend/blob/v1.19.1/packages/localsend_isolates/rust/Cargo.toml) and [Android build](https://github.com/localsend/localsend/blob/v1.19.1/packages/localsend_isolates/rust_builder/android/build.gradle) | Its Flutter client embeds a Rust library. [Discovery](https://github.com/localsend/localsend/blob/v1.19.1/packages/localsend_isolates/rust/src/api/discovery.rs) tries cheap paths before broader probes. | Embed the existing Rust participant. Retain Mesh-Talk's signed announcements, secure sessions and delivery evidence. |

Prefer Kotlin and Jetpack Compose for adaptive layouts, permission
prompts, file pickers and Android lifecycle. This costs a second presentation
implementation and a binding to maintain. Tauri mobile remains a candidate if
reusing web interactions materially reduces that cost. Compare the same chat,
startup, accessibility and network transitions on the same device. Either UI
can host Rust. Flutter would introduce another UI stack and a different binding.
Packaging the existing browser client alone would leave LAN discovery unsolved.

## One application layer, two native hosts

Use the embedded option in the [shared runtime design](shared-runtime-design.md#distribution-and-installation-ownership).
Both hosts link the shared native account workflows and Core in process.
They use Core's profile lease, participant runtime, account drafts, send
admission, delivery receipts and encrypted history.

```text
Desktop process                         Android process
React                                   Jetpack Compose
  | typed IPC                             | screen state and actions
src-tauri                               android-native/app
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

The two builds share source. Each installation has its own runtime, device
keys and files. Linked installations share [account authority](#device-loss).
There is no loopback HTTP API, CLI child process or desktop service in
the APK. A later Swift binding could consume the same operations.

| Owner | Responsibilities and limits |
| --- | --- |
| [Android app](../../android-native/app/build.gradle.kts) | Build the library and bindings. Compose screens, navigation, user consent, Wi-Fi callbacks and multicast lock. A ViewModel retains the session across Activity recreation. |
| [Mobile binding](../../crates/mesh-talk-mobile-ffi/src/lib.rs) | Adapt typed operations, callbacks, errors and disposal to UniFFI. Keep protocol objects private to Rust. Hand off profile and participant lifetime to the shared application as those operations move. |
| [Shared native workflows](../../crates/mesh-talk-app/src/lib.rs) | Decode the private account login, prepare source publication and verify the staged device, sign-in envelope and security policy for both hosts. Hosts retain session admission, paths and final publication. |
| [Desktop host](../../src-tauri/src/runtime_bootstrap.rs) | Retain Tauri IPC compatibility, window and OS integration, desktop credentials and service installation. Adapt the shared operations to the current desktop API. |
| [Core](../../crates/mesh-talk-core/src/lib.rs) | Own the node, discovery, transport, identity, encrypted data, sync, acceptance, retries and receipt validation. |
| [Protocol and Foundation](sdk-business-boundary.md#choosing-an-owner-for-new-or-changed-mechanisms) | Preserve application wire formats and use the existing SDK mechanisms. Keep Android and UI dependencies out of both layers. |

### Extract one operation at a time

Continue extracting shared account operations in process, following the
[shared runtime design](shared-runtime-design.md#implementation-sequence-and-release-gates).
Keep desktop IPC names, payloads, IDs and error behavior stable. For each move,
run the same success, refusal, interruption and reopen cases through the desktop
and mobile adapters.

1. Keep the desktop [enrollment transaction](../../src-tauri/src/device_enrollment.rs)
   and [sign-in admission](../../src-tauri/src/shared_account_login.rs) around the
   shared operations. Both hosts commit [account adoption](../../crates/mesh-talk-core/src/node/account_transition_adoption.rs)
   in Core. Keep session retirement, biometric
   prompts, OS credential storage and window state in the respective hosts.
2. Share device inventory, sync choices, progress, Message Yourself and
   conversation summaries. Use [Core account sync](../../crates/mesh-talk-core/src/node/account_sync.rs)
   and [account documents](../../crates/mesh-talk-core/src/node/account_documents/mod.rs)
   for replication. Both UIs consume bounded projections.
3. Bring [desktop text admission](../../src-tauri/src/owner_commands.rs) and
   [mobile sends](../../crates/mesh-talk-mobile-ffi/src/chat.rs) through the
   same application checks over [Core DMs](../../crates/mesh-talk-core/src/node/dm.rs).
   Move history paging, draft conflicts and receipt projection with their
   callers. Keep one delivery queue and one transcript per profile.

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

Use the desktop distinction between [local user, account and device](../glossary.md#identity-and-access).
**Create account** creates all three on explicit request. **Sign in** opens
a local user's existing profile using the account login and applicable second
factor. To use an existing account on a fresh installation, obtain approval
from a reachable native device or use an authorized
[recovery source](../features/backup-recovery.md). Matching credentials alone
cannot establish a shared identity.

### Join an existing account

Follow the [native desktop flow](../help/topics/link-devices.md#open-device-linking)
in either direction. The device showing the code keeps its account. A phone
can issue a code to a computer or another phone.

On Android, open **Linked devices** from the account menu. Enable Nearby,
make the device visible and confirm the current password. On the joining
phone, choose **Use an account from another device**. If there is already
a local user, open **Add account** from the sign-in screen first. Compare
the full account and device IDs before entering the code. Select whether
to sync history. After linking, sign in with the same login name and
password used on the original device. If prompted, supply an authenticator
or recovery code. Each device keeps its own sessions and replay history.
Open **Linked devices** from the account menu or the information button in
**Message Yourself**. Review [device activity and sync progress](#manage-linked-devices)
independently. Turning off history sync leaves local copies and account access intact.

The [Android enrollment adapter](../../crates/mesh-talk-mobile-ffi/src/enrollment.rs)
keeps one device identity and at most 64 signed candidates for a foreground
attempt. Each user-initiated scan takes up to three seconds. Release the
multicast lock after scanning. Cancel pending network work on Back or lock.
Cancellation and publication compete for one terminal transition. A completed
rename always returns to sign-in, even if the app left the foreground during
publication. A pending code ends on cancellation, lock, disconnect, successful use
or expiry. Cancellation cannot withdraw authority already granted to a peer.

1. The source device verifies the user, prepares the signed account login
   and selected sync settings, and shows a single-use code valid for two
   minutes. Explain the [device-loss consequence](#device-loss) before approval.
2. On a fresh install, [DeviceEnrollment](../../crates/mesh-talk-core/src/node/enrollment.rs)
   generates local device keys and discovers eligible sources directly
   without advertising a temporary account. Show the source device and
   account ID. Accept code entry first. A future QR code can carry the same
   invitation and must preserve the identity check and confirmation.
3. Use the [native exchange](../../crates/mesh-talk-core/src/node/linking.rs)
   over the authenticated direct connection. Verify the selected source,
   certificate, account, profile and signed private access record. Reject
   incompatible versions, expired or reused codes and mismatches. A post
   office cannot approve the join or substitute for this direct path.
4. Stage the profile under an exclusive local owner. Verify the shared
   login, second-factor policy and account by reopening the staged data.
   Publish only under the original enrollment and session generation. On
   interruption, distinguish an unpublished attempt from a committed profile
   that still needs sign-in. Never create a replacement identity on retry.
5. Start the local participant and show account access and content sync
   progress separately. A device can sign in and use its retained history
   offline. Once linked, it can talk directly to other reachable peers
   while the source is off.

### Switch local users on Android

Choose **Switch account** from the account menu. The phone locks the current
session and stops Nearby. Enter the other account's login name, password and
any required second factor. The sign-in screen keeps saved names private.
**Add account** offers both creation and device linking. Back returns to the
previous sign-in method. Where a password-only profile remains, choose
**Unlock original profile with password** to reopen it.

### Change the account of one local user

Use **Linked devices → Link this phone to another account** to replace the
login of the active local user. This is the mobile equivalent of desktop’s
**Switch this device to another account**. To retain independent logins, use
**Add account** on the sign-in screen instead.

1. Enable Nearby and stay visible. Generate a code on the device whose account
   you want to keep. Select that device, compare both account IDs and check
   the authorizing device ID. Enter the current phone password and the code,
   then confirm the replacement. Back cancels an uncommitted exchange.
2. The [mobile adapter](../../crates/mesh-talk-mobile-ffi/src/rebinding.rs)
   rechecks the session, direct route, password and selected identity. The
   signed login must fit the local namespace and security policy. A duplicate
   account, reserved name, older policy or conflicting equal-generation
   policy leaves the original binding intact. A source code may already have
   been redeemed by the time its signed login is checked.
3. Keep the local user directory, device identity, storage password and all
   five local sync selections. Close the old participant before reopening.
   Require the target login and any second factor, even when both accounts
   use the same login name. Keep drafts and pending sends with their owner.

The [recovery record](../../crates/mesh-talk-mobile-ffi/src/adoption.rs) is
one encrypted intent per profile containing the device, both account IDs,
the target access revision and local choices. Publish it before changing
the account keystore. While an intent exists, reserve the installation’s
login namespace for recovery and let unaffected local users sign in.
If interrupted, first try the login that last worked on this phone. The
loaded keystore decides whether to keep the previous login or finish the
verified replacement. The previous password cannot unlock the new account.
Remove the intent only after the new login and choices are durable or the
old keystore is confirmed unchanged. Reject any unrelated device or account.

### Manage linked devices

Use **Linked devices** to rename this phone or change the five local sync
choices while offline. The [Core preference owner](../../crates/mesh-talk-core/src/node/account_sync_policy.rs)
stores those choices separately from the user's nickname and credentials.
A blank name uses the OS type. Only certified siblings receive the private
device name by default. The sharing switch allows authorized contacts to
request it directly. Discovery continues to advertise the public profile.

An explicit full-sync request checks the current password before enabling
categories through the [shared sign-in workflow](../../crates/mesh-talk-app/src/lib.rs).
The signed login record reflects the resulting policy. The joining device
can still decline history. Canceling an invitation stops further enrollment
and keeps saved settings. Cancel the active code before editing them.
The switches govern Core replication. A complete Android editor or viewer
for every replicated record remains a separate acceptance requirement.

The [device screen](../../crates/mesh-talk-mobile-ffi/src/devices.rs)
lists certified siblings and separates fresh presence, access progress,
content, private documents and pending files. Show typed failure categories
and the scheduled retry delay. Keep raw transport and storage errors in Rust.
Sync-only changes use a conflated wake for the visible device screen. They
never reread message history. A combined wake still refreshes the inbox.

The [local observation store](../../crates/mesh-talk-mobile-ffi/src/device_activity.rs)
keeps one encrypted snapshot per account in the selected profile. The
certified roster bounds it to 64 devices. Read fresh routes on existing
foreground updates or device queries. Record a baseline for unseen devices
without inventing a last-seen time. Hide offline rows after 72 hours and
restore them on fresh presence. Hidden devices retain their authority.
Write on roster changes, first sighting, clock correction, five minutes
of further activity and session close if dirty. A crash can lose recent
display times. An unreadable observation file leaves an in-memory view
until the next unlock. Neither case changes authorization or sign-in.

### Manage two-step verification

The phone uses the [native account policy](../decisions.md#optional-account-authentication-policy-uses-private-account-access).
Open **Account security** to see the current state and the number of recovery
codes still available on this device. A password-only profile can set a
login name offline. Verify the password, reserve the local name and publish
the verified envelope without issuing a device invitation. Keep the current
account, device keys, storage secret and data.

1. Before starting, prepare an authenticator on another device or in split
   screen. Optionally select a private plain text destination with Android's
   document picker. Returning from the picker can require another sign-in.
   The [controller](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/SecurityController.kt)
   retains only the transient destination and the account and device IDs
   across this lock. Discard a result for a different identity.
2. Verify the current password. Enter the manual setup key in the
   authenticator. Store the ten recovery codes privately. Only an explicit
   save writes the codes to the selected document. The file contains no
   password or setup key. Treat it as sensitive even after a failed write.
   Confirm that the codes are safe and enter a current six-digit code.
   Native confirmation consumes the matched time step.
3. A single [Rust editor](../../crates/mesh-talk-mobile-ffi/src/login/security.rs)
   holds the pending enrollment for up to ten minutes. Back, lock, replacement,
   participant retirement and a new login revision invalidate it. A foreground
   expiry clears the form. Never place setup material in saved UI state,
   logs or a device status response. Disabling requires the password, a fresh
   authenticator or unused recovery code, and explicit confirmation.

The encrypted identity manager owns the local policy, throttle and consumed
proofs. The active session serializes mutations. Cancellation can win while
a password check or staged write runs. Once commit has been admitted, drain
it before releasing the profile. When a signed account login exists, update
only its policy and do not reissue a full-sync request. Check the original
revision under the Core access lock so a concurrent credential change wins.
Keep credentials private and retain both devices' history choices.

A newer local policy can survive an interrupted publication. Apply it to
sign-in and report pending sync in settings. Retry after fresh password
verification. Reject missing required factors, older local generations and
conflicting policies at the same generation. An independent device includes
its policy on first linking. A device that is offline keeps its last policy.
Recovery use and throttling stay local. No new idle worker or polling loop
is needed. Refresh an open editor on the existing access notification.

### Edit a profile and choose appearance

**My profile** edits the signed account nickname, bio and public photo
offline. The login name and device label have separate owners. The
[editor](../../crates/mesh-talk-mobile-ffi/src/edit_profile.rs) submits
the account ID and the exact signed revision it opened. Core checks the
revision under the profile lock before committing all fields together.
Reload after a concurrent edit. Retain an unrecognized legacy photo when
only text changes. Names use at most 50 Unicode scalar values and bios use
at most 2,048 UTF-8 bytes. The existing participant publisher distributes
committed public profiles and retries missed peers when reachable. A local
save does not imply delivery. Turning off private profile sync does not
make the public nickname or photo private.

Save text before opening the system photo picker. Backgrounding still locks
the phone. Keep the transient result in memory and recheck the account,
device and revision after unlock. Discard results for another session's
identity, a superseded revision or a terminated process. The
[photo adapter](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/AvatarImage.kt)
accepts a content URI of at most 8 MiB, checks dimensions, samples before
decoding, applies orientation and crops a square JPEG of at most 256 pixels
per side. Discard source metadata and limit the published data URL to 48 KiB.
Never persist the picker grant or fetch an external image URL.

The [appearance adapter](../../crates/mesh-talk-mobile-ffi/src/appearance.rs)
keeps one encrypted snapshot per account in the local profile. Each of two
fields records a selection, any pending edit and the last observed Core
revision and device. Reconcile on unlock, explicit changes and existing
foreground refreshes. Read two keys when enabled and skip unchanged writes.
While sync is off, explicit choices remain local until the user enables it.
Do not republish a matching value after an interrupted acknowledgement.
Follow system consumes the current shared revision locally. It never sends
a reset to another device. A newer supported choice can apply again.
Unrecognized desktop theme packs stay intact in Core. Keep the last usable
mobile choice while a pack is unavailable. Failure to read appearance
settings must leave chat and sign-in available.

### What follows the account

Apply the [existing synchronization choices](../help/topics/link-devices.md#choose-what-synchronizes)
in Core. Keep account access independent of the five content categories.
Apply the source's explicit full-sync choice once. Respect later opt-outs on
each device. A joining device must not publish empty defaults over existing data.

| Scope | Required behavior |
| --- | --- |
| Account access | Share the canonical login and account security policy through private records. Keep device keys, local storage secrets, saved-login consent and active sessions local. |
| History | Reconcile available DMs, Message Yourself, authorized group history, recalls, reactions, private read state and drafts. Use logical message IDs across devices. Represent an account once in a group and enforce its current membership. |
| Attachments | Keep file cards separate from verified bytes. Allow independent download, retry and cancellation. A missing source leaves the card visible. |
| Profile, appearance and contacts | Apply the signed nickname, avatar and bio, portable language and theme choices, remarks, pins and visibility under their respective switches. Device names identify individual installations. |
| Local settings | Keep OS permissions, download paths, biometric unlock, manual verification records and notification permissions on the device. |

Use [bounded reconciliation](multi-device-sync-design.md#offline-behavior-and-retention)
when an authorized source becomes reachable. Show unavailable or incomplete
history honestly. A sent copy on a sibling device must not trigger an incoming
alert or count as recipient confirmation. **Message Yourself** remains usable
with zero reachable siblings. A local note can sync when another device returns.

### Device loss

Native Android joins with the same authority as a linked computer. The
current exchange transfers the account signing secret. A linked phone can
therefore authorize more devices. **A lost native device cannot be revoked
individually while preserving the account identity.** Hiding its row, signing
out or changing sync choices leaves that authority intact.

Explain [re-keying](../help/topics/link-devices.md#if-you-lose-a-linked-computer)
on a trusted device, the new identity visible to contacts, relinking trusted
devices and the copies retained on a lost device. Reserve identity-preserving
revocation for a [shared native authority revision](multi-device-sync-design.md#future-account-authority-v2).
Only the browser flow uses the [separately revocable phone grant](../decisions.md#one-phone-enrollment-across-same-account-desktops).

Open **Lost a device?** before joining, authorizing or changing a linked
account. The phone explains the consequences and points to **Your devices**
and **Re-key** on a trusted computer in the selected language. Opening the
explanation changes no credentials. On a trusted phone open **Account
security** and choose **Replace account after device loss**. A password-only
profile must first add a login name.

Disconnect Nearby, check the account ID, supply the current password and
any required second factor, and confirm a different password twice. The
security editor can cancel until the replacement intent is admitted. The
[same Core operation as desktop](../../crates/mesh-talk-core/src/node/account_transition_adoption.rs)
generates the new account. Never sign a continuity proof from a compromised
identity. Sign out, then sign in with the original login name and new
password. Verify the new ID with contacts and link trusted devices again.
The device ID, local sync choices, display name, authenticator policy and
spent recovery codes stay on this phone. Replace the authenticator after
sign-in if it was on the lost device. Old biometric bindings cannot open the
replacement account.

The [mobile adapter](../../crates/mesh-talk-mobile-ffi/src/adoption/rekey.rs)
owns one encrypted, device-bound replacement intent under the profile
lease. It holds the target ID, previous ID, login name, replacement password,
display name and sync choices while the keystore and login envelope change.
On interruption try the previous login once. If the previous key remains,
discard the intent. If the new key won, finish the login install and verify
its storage credential before removing the intent. Then use the new password.
Reject mismatched devices, unrelated account keys and conflicting adoption
intents. No background retry, second participant or network traffic is needed.

### Preserve existing Android profiles

An upgrade of the internal app must recognize its existing single profile.
Unlock and verify the original account and device before introducing the
[account login envelope](../../crates/mesh-talk-core/src/identity/account_login.rs).
If the profile lacks a login name, let the owner choose one. Preserve the nickname, keys,
history, drafts and pending sends. Recovery after interruption must reopen
either the intact original or the verified migration. Never auto-link an
existing account during an update. A different application ID needs an
explicit transfer or recovery flow.

The [Android sign-in adapter](../../crates/mesh-talk-mobile-ffi/src/login.rs)
keeps the existing node stores under `profile/`. New accounts get independent
random storage credentials. Legacy profiles keep their original storage
password and add `profile/login/` on first explicit source authorization.
The presence of this directory requires a valid login envelope. An unreadable
envelope blocks sign-in. A staged enrollment publishes both stores together
and cannot replace an existing profile.

The [phone store](../../crates/mesh-talk-mobile-ffi/src/profiles.rs) keeps
the original directory in place. Additional profiles use
`profiles/<local-user-uuid>/` with the same layout. The app holds an
exclusive installation lease before opening a profile, publishing a staged
directory or changing a login. Disconnect keeps the lease across the offline
reopen. Lock retires the participant and its writer before releasing it.

At startup, the phone checks which sign-in methods are available. On explicit
sign-in, Rust matches the login name against public envelope metadata and
authenticates only the selected profile. The signed-out UI receives no user
list. Do not keep a second profile index or select a last-used account. Reject a duplicate
account, a login name already in use or a name reserved by an existing
storage owner. A new login name never moves the profile. If another profile
is unreadable, allow a healthy user to sign in. Block additions and renames
until the app can check every reserved name.

Core owns signed account access. An access change, unlock or participant
retirement reconciles a newer revision on the serialized I/O dispatcher.
The eight-byte `login/applied` marker follows successful local installation.
Initial enrollment records the accepted revision with the selected history
policy, so the next unlock preserves a history opt-out. Roster and membership
events update the device list without polling. Only the writer device can
retry a pending send from a shared draft. A stale composer must reload before
replacing a newer draft.

### Storage ownership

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

### Unlock with biometrics on one phone

Offer this option in **Account security** for a named login on Android 11
or later with an enrolled strong biometric. Require a fresh password and
explain that anyone whose strong biometric is enrolled on the phone could
use this shortcut. Leave password login available. Never start a biometric
prompt automatically or show a list of saved names.

The [Android host](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/DeviceUnlock.kt)
uses a distinct [Keystore key](https://developer.android.com/privacy-and-security/keystore)
per login name. Require a [strong biometric prompt](https://developer.android.com/identity/sign-in/biometric-auth)
for each encryption or decryption. Invalidate the key on enrollment changes.
Bind the login slot as authenticated data. Keep the password, account ID,
device ID and applied signed login revision together in a single AES-GCM
envelope under `noBackupFilesDir/device-unlock/`. Only ciphertext, a format
version and the fresh IV go to disk. Keep second factors out of the envelope.
The hashed slot is a filename, not a secret. Do not replicate keys or consent.

An explicit tap after entering the login name authorizes one operation.
[Rust](../../crates/mesh-talk-mobile-ffi/src/login/security.rs) still requires
the normal password login, resolves current signed changes and checks the
binding before consuming any second factor. When verification is required,
enter the code and authenticate again. Never retain a decrypted password
between attempts. A mismatched binding cannot authorize the new user.

Look for configured slots once while loading sign-in options off the UI
thread. No timer or background unlock runs. Cap a selected file at 8 KiB.
Cancel the prompt when its screen closes or the app locks. Publish with an
atomic rename only while the same editor is active. Remove the key before
deleting a disabled slot. After key invalidation, use password sign-in,
remove the old slot and enable again. Deleting a slot leaves the encrypted
profile, other accounts and linked devices intact.

### Back up and restore a phone

Use the [native encrypted archive](../features/backup-recovery.md#android-local-files)
for manual recovery. Use device enrollment to add a working phone to a
live account. A restore cannot revoke a lost device.

- **Export.** Choose a new document from the signed-out screen. Generate
  a separate recovery key for this archive and require the last block
  after the user has stored it. Require a fresh offline login, including
  any configured second factor. The password-only path accepts only a
  legacy profile. The private session never starts LAN services. Run
  Core's portable snapshot and authenticated preview under its installation
  lease, verify the account and archive mode, then retire that session.
  Pass ciphertext to the provider only after this barrier. Reopen the
  document and compare every byte and the end of file before showing success.
- **Import.** Read one single-volume file from a transient document grant.
  Authenticate the full archive in app-private scratch before showing
  account ID, date, counts or missing media. Freeze that input and retain
  the key only in the native handle while the user chooses local credentials.
  Require explicit confirmation. Recheck name and account availability
  while holding the installation lease. A local password-only user must
  first add a login name so the account collision check is conclusive.
  Install into a fresh, unpublished profile with a new device identity and
  storage password. Use the existing local login installer. Preserve an
  available display name and supply the chosen alias for an older unnamed
  snapshot. Reopen and verify account and device, sync the staged tree
  with the shared native helper, then publish it with one directory rename.
  Require a normal sign-in after restore.
- **Retirement.** One foreground operation owns the anonymous ciphertext
  file. Cap it at 256 MiB with 256 KiB transfer chunks. Keep blocking provider
  work off the serialized profile queue. No installation lease crosses a
  picker, user confirmation or provider read/write. Cancellation closes the
  admission flag without waiting for a provider or KDF. The final install
  claim and cancellation compete on the same flag. A completed claim may
  publish even if the app closes immediately afterwards. Recheck available
  users on the next entry. Remove Core's temporary plaintext and staged
  profile after use. After process death, reclaim only the reserved work
  directory under the next available installation lease. No URI, key or
  credential is saved in Android state. A failed provider may leave an
  incomplete external document.

Keep migration media opt-in. Reuse the archive owner's compatibility and
exclusion rules for both directions. The current phone UI uses one key per
export, with no retained backup key, Drive upload, scheduled work, split
volumes or backup coverage receipt. Test storage exhaustion, provider
latency and reclaim after process death before raising the file limit.

## Interface between Kotlin and Rust

[MobileSession](../../crates/mesh-talk-mobile-ffi/src/lib.rs) exposes synchronous
UniFFI calls. [PhoneModel](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/PhoneModel.kt)
serializes them off the UI thread and checks session, screen and network
generation before applying results. A callback carries only a wake. A single
conflated channel schedules projected reads. Rust alone advances the private
profile's native UI reception cursor after materializing the inbox. This
acknowledgement has no read-receipt meaning.

Text and drafts are limited to 8 KiB of UTF-8. The host holds at most two
immediate send flushes. Core owns deferred delivery. The [conversation
pages](#browse-conversations-and-follow-replies) are disposable views.

| Operation | Result and failure semantics |
| --- | --- |
| Begin, discover, confirm or cancel enrollment | Use a short-lived attempt bound to the signed-out session or explicit account switch. Return candidate IDs and a verified result. Keep account secrets in Rust. |
| Open or unlock a profile | Return the active account, device, session generation and available capabilities. Permission denial for LAN access still permits offline history. |
| Issue or cancel a code, list devices or change sync choices | Verify sensitive actions. Scope results to the account and policy revision. Report presence, access synchronization and content progress separately. |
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

### Control personal messages and calls

Open **Messages and calls** from the main menu to choose **Approved
contacts only** and review allowed or blocked accounts. The same entry
in contact details opens that account directly. Show the full account
ID and explain the effect before each change. A nickname, pin or draft
cannot authorize anyone. Core applies the
[personal communication rules](../features/privacy-controls.md#personal-communication-controls)
to incoming private messages, calls and file invitations. Blocking takes
precedence over manual and initiated approvals. Unblocking resumes any
remaining approval. Keep joined group traffic, linked-device sync,
history and invisible mode independent.

Use the active profile's encrypted Core privacy policy. When disconnected,
open the saved policy and verified route stores without binding a socket.
A new profile needs to connect to Nearby once to initialize these stores.
If unavailable, withhold the controls. Never substitute default permissions.
Existing profiles may limit senders, block, unblock and revoke offline.
A new manual reply permission requires a connected participant and an
authenticated contact proof. It can disclose private return presence
even when public discovery is invisible.

[The mobile adapter](../../crates/mesh-talk-mobile-ffi/src/chat/permissions.rs)
uses the current session lease and Core's guarded policy writers. Compare
the account, device, general restriction and selected contact again inside
the policy gate, before the state write lock. Never call back into session
access from that gate. Core commits the grant before best-effort return
presence publication, which shares one handshake deadline across routes.
A lock can retire the screen while admitted I/O finishes. Reopen after
an uncertain result. No automatic retry or second permission store.

Read on entry and after a change. Merge up to 1,024 grants and 1,024
blocks by account ID. Filter in memory and render at most 12 records per
page. Drop the review when the screen closes. This adds no startup policy
read, subscription or idle wake. Test lock latency with unreachable
routes and large lists on hardware.

### Name and pin a contact

Open a private conversation's account details to see the original name
and full account ID. Read the selected account's signed profile once per
opening for the published name, bio and image. Use the current legacy
photo projection only when there is no signed profile. Honor an explicit
clear. Ignore a late result after navigation, decode the portrait off the
UI thread, and release it on dismissal. Browsing the directory never
requests a page of portraits. A nickname changes the title in Chats, Nearby and
search. Pinning changes the Chats order only. Neither choice can add a
recipient, authorize delivery, advertise a nickname or grant presence.

Use the [native contact record](../../crates/mesh-talk-app/src/contact.rs)
and the [desktop linked preference](../../frontend/src/lib/linkedDevices/contacts.ts)
`favorite:<account_id>` in the Contacts category. Store changes in the
existing encrypted account preference journal even when disconnected.
Both devices must enable contact sync for exchange. Turning it on later
can share earlier edits. History sync is independent. A saved message,
a hidden-contact rule and a pin are three different records.

Apply the same 256-code-point and 1,024-byte limits as desktop import.
Trim a blank nickname to no override. Preserve the channel visibility
field, reject malformed records and write a clear when all fields are
empty. Under the same preference lock, check the captured revision and
writer before the durable append. Clear records also have a version.
Release the lock before notifying the UI or checking sync policy. On a
conflict, keep the newer edit and prompt the user to reopen the contact.

The directory requests a snapshot on the first read and after the
Contacts generation changes. Core bounds the journal index at 2,048 keys
across categories. The phone keeps only account labels for this session.
An unchanged read skips cloning and decoding the records. Drop the
projection on lock and reopen from the journal. No polling is needed.

### Hide or delete a contact

Use [personal conversation removal](../features/privacy-controls.md) from
the open contact's details. **Hide on this phone** removes the account
from Chats, Nearby, search and new message alerts here. It keeps received
messages, calls, shared groups, drafts and history. Keep up to 4,096
account IDs in an encrypted snapshot scoped to the local profile, account
and device. Load it once on first directory use. Reopen and check the staged
snapshot before publishing a change. Fail the directory read on an unreadable
existing policy. Never replace it with an empty list.

**Delete contact** uses Core's authenticated personal controls across
linked devices. History cleanup is off by default. Show its irreversible
effect separately. Each device applies the cleanup to its own history
when processing the control. A disconnected sibling may still have its
copy. The other account keeps its records. A device returning to Nearby
cannot reopen the conversation. A new private message or explicit reopen
can. Neither operation grants contact permissions or changes membership.

Bind confirmation to the unlocked device, peer and current end of history,
including an empty page. Refuse pending sends and outstanding transfers.
Project completed removals from Core's personal index after a document
change, without reloading transcripts or launching another listener.
If the open account is excluded, exit through normal draft preservation.
Losing presence alone leaves the chat open.

**Hidden and deleted contacts** lists the two choices separately, 12
identities per page. Removing one filter preserves the other. Check current
ownership and removal state again before restoring. Reopening cannot
recover erased history. Test a large personal index and idle cost after
repeated restores on hardware.

### Find contacts without searching messages

Switch the chat search to **Search contacts** to match the displayed
name, original name or account ID, including a case-insensitive substring.
A search turn checks up to four pages of 48 accounts and shows at most 48
matches. Continue from the first unexamined account. Read only eligible
keys from chat, call, draft, pending and Nearby indexes. Each source can
contribute at most a page plus a continuation key to the merge. Resolve
names after deduplication. Skip the active account and excluded contacts.
Opening a result uses normal chat admission and current presence checks.

This path never requests message matches, materializes draft previews,
acknowledges receptions or expands the forwarding audience. Retire the
search when its query, mode, selected screen or local session changes.
No idle work or durable search index is added.

### Browse conversations and follow replies

[Chats and Nearby](../../crates/mesh-talk-mobile-ffi/src/chat/directory.rs)
each return at most 48 rows plus the currently open contact. Keep Message
Yourself first in Chats. Deduplicate devices by account. Use the first
account ID as an inclusive cursor, so name changes cannot move a page
boundary. Only a live human announcement supplies nearby status. Resolve a
send from the full history index or live roster independently of the page.
Core still selects authorized destination devices. A draft alone gives no
permission to send. Put pinned contacts next, then the other chats.
Within each section sort by the latest retained message, file-card or call
clock, then by account ID. Never infer read state from this
clock. A moved anchor follows its account. A deleted anchor returns to
the first page. Keep Nearby independent of activity order.

Cache activity by history revision and draft IDs by complete document
digest within one unlocked session. Refresh the submitting conversation
on local acceptance, before any reply or remote confirmation. Read up to
128 conversations per database turn. Seek sent, received and file-card
metadata separately and
skip expired rows without hydrating bodies. Rebuild from indexed metadata, including
every 64-row draft page. The index and merge cost scale with the number of
eligible accounts. Only the page and selected contact need display names.
Keep up to 96 characters of plain draft text for at most one Chats page.
Bind each preview to the current document version, drop it on a page
change and never advance an open composer's version by browsing. Protected,
oversized or unreadable drafts get a label only. Keep previews out of
Nearby. Measure large rosters and expiry backlogs before release.

The [timeline](../../crates/mesh-talk-mobile-ffi/src/chat/timeline.rs) starts
with 40 recent entries. Read one extra row to prove that earlier entries
exist. For either direction or a quoted reply, address the exact logical
message in the selected account conversation. Core can return up to 25
neighbors on either side. Use the outermost result on a full side as a
continuation, leaving at most 49 rows in the phone window. The overlap
retains stable Compose keys. A recall can anchor a page as an empty
tombstone. Scrub re-edit text, protected content and unsupported bodies.
Never substitute another message when a reference expires or is hidden.

Keep one visible page and one outstanding turn. Apply a result only to the
original session, screen and page. An incoming wake refreshes the selected
anchor without reloading the draft. Return to the live tail explicitly or
when the active anchor is gone. A missing quote leaves the current position
intact. A visible window with expiring rows schedules a single wake for
the earliest deadline. Hide due rows using elapsed time before requesting
another projection. A window without deadlines schedules no work.

Submit a [conversation search](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/ConversationSearch.kt)
explicitly. Search the latest 2,000 canonical rows in the selected private
chat, Message Yourself or group with Core's case-insensitive matcher. Apply the
phone's visibility rules before matching or counting. Retain at most 200
logical IDs, signal further matches with a plus sign and never cache bodies.
Each jump resolves the current window again. A new query, closing search
or leaving the conversation releases the results. No query enters a draft,
saved activity state or account sync.

The [all-chats search](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/SearchChats.kt)
uses the same matcher. Start with Message Yourself and enumerate history
accounts by stable ID, independently of activity order. Continue with readable,
non-temporary groups in channel ID order. Use the selected conversation's
existing matcher and repeat its visibility check before a jump. Never search
draft text or use group membership to expand contact lookup. Release the
serialized dispatcher between conversations and cancel when the screen closes.
Stop after four source pages (48 accounts or 32 groups each) or 48 matching
chats per request. Resume at the first unscanned account or strictly after the
last group examined, including when a result cap splits a page. A selection
opens the matching chat at its newest exact result, retaining navigation
across that chat's matches. A missing target gets an explicit notice.

For [local deletion](../help/topics/history.md), ask for confirmation and
revalidate the exact visible text against its account conversation. Use
Core's local suppression and delivery cancellation. Do not emit a recall,
delete a saved snapshot, clear a draft or publish a read receipt. Remove
the row from the current projection and reload from Core even on an
uncertain cleanup result. If the row was the page anchor, keep a neighbor
in view. Recheck chat activity and unread retention on the next refresh.
The existing deletion owner scans the conversation in bounded metadata
pages. The total time depends on the size of that conversation.

### Clear one chat on this phone

Open account details (including Message Yourself) or the group menu
from the latest page of a permanent chat. Offer **Clear chat on this
phone** when the page contains messages and there is no pending send
or group operation. Show the conversation name, ID and scope. Keep
the confirmation in memory only. Bind it to this unlock, target,
history revision and last message ID. A local send need not advance the
incoming history revision. Check both on the session dispatcher before
calling Core. If either changed, review the latest chat and confirm again.

Clear all locally retained messages and attachments in the conversation
when Core processes the request, including arrivals before the cut.
Other devices retain their history. Drafts, favorites, independent call
records, exported files and membership survive. Use the same suppression
and delivery cancellation as desktop. Do not send a recall. Temporary
groups keep their existing lifetime rules.

Drop the old page before writing. Invalidate the directory and unread
review even if cleanup fails after suppression. Use the existing session
wake to reload the current page. There is one tail lookup and a single
user-initiated cleanup on the serial dispatcher. Core scans metadata in
pages and can visit other conversations during cleanup. Total time and
suppression storage depend on retained history. Measure large histories
and lock latency on hardware. There is no startup work or idle scan for
this action.

### Keep history for a limited time

**History and storage** applies to all chats in this phone profile.
Use the [desktop retention choices](../help/topics/history.md#change-retention)
and default to **Forever**. Custom values are whole seconds, minutes,
hours or days within an unsigned 32-bit number of seconds. Show a new
confirmation when enabling or shortening a limit. Include the duration,
the effect on older messages and attachments, and the option to cancel
and make an encrypted backup from the sign-in screen first.

Rust owns one encrypted policy record under the profile lease. Its account
and device must match the selected binding. Reopen and compare the staged
write before replacing the file. A failed write leaves the installed rule
intact. Reject a stale original value. An unreadable existing policy stops
unlock before any history is exposed. Keep the policy out of device sync
and Android saved state. On unlock, check for the file and install
`Node::set_local_history_policy` after resolving the account. There is no
transcript scan on this path. When extending or disabling the limit, keep
the previous inclusive cutoff so delayed cleanup cannot restore older rows.

Measure age from the original message timestamp, including late arrivals.
Apply the earlier of local retention and message expiry to the existing
visible-row deadline and protected viewer. Keep the two values separate
for copying, forwarding and timer labels. The local policy adds no
sender deadline and makes no deletion request on another device.

After a change, apply visibility before invoking Core cleanup. If physical
removal fails, expose the saved rule and allow a retry. Reuse the same
directory and unread invalidation as [clearing one chat](#clear-one-chat-on-this-phone).
[HistoryMaintenance](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/HistoryMaintenance.kt)
owns at most one foreground wait for this session. With a limit, defer
the first scheduled pass for one minute after unlock. Run at most one
pass per hour thereafter, except for explicit edits or retries. Pause
cancels the wait. A foreground return asks the same session for its
remaining delay. There is no periodic wake with **Forever** and no
pending cleanup. An admitted write finishes on the serial dispatcher.
Physical deletion can lag while locked or asleep. Measure large-profile
cleanup time, lock latency and battery cost on hardware.

Only opening the settings page requests a storage estimate. Count
regular files directly inside the profile directory. Omit the estimate
on error or above 4,096 entries. Exclude subdirectories and symlinks.
Deleting messages need not shrink database files immediately.

### Translate a message or draft

Open **Translate** from the actions on a visible text message or next
to the draft controls. The phone starts with on-device translation.
On Android 12 or later, list installed text pairs only when the dialog
opens. Choose the source and target. If no pair is ready, explain this
without downloading a model. The OS translator belongs to this request.
Release it on cancellation and completion.

Google is an explicit choice for a single request. Show the original
and a disclosure, then require **Translate with Google**. Choosing a
provider or language by itself sends no text. Google receives the full
selected text even if the preview scrolls. Only the text and language
options leave the phone. Do not include chat or account identifiers,
reply context or earlier messages. Use the [shared language and response
contract](../../crates/mesh-talk-app/src/translation.rs) and the fixed
desktop HTTPS POST. Identify the app as `MeshTalk` without disclosing the
device model or Android build. Keep platform TLS in the Android host. Disable redirects
and caching. Allow one operation at a time, a 5-second connect timeout,
a 15-second request deadline and at most 256 KiB in a response. A failed
request leaves the original intact. Never fall back to another provider.

[Check the current source](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/ChatTranslations.kt)
before a request and again before using the result. Re-read the selected
message via the existing session dispatcher. Confirm account generation,
chat, window anchor, ID and text, or the exact unsent draft and its timer.
Reject a temporary chat, an unavailable, recalled, protected or timed
message, an attachment, a forwarded record and a pending send. Limit
inputs to 4,000 Unicode characters and 16,000 UTF-8 bytes. Recheck before
writing the request body when network setup takes time.

Use **Copy text** for an explicit sensitive clipboard handoff. **Replace
draft** edits only the same draft, preserving its reply. The composer
continues to own saving and sending. Discard the dialog and its result
on dismissal, navigation or loss of foreground access. No persisted
translation, automatic upload, idle worker, history scan or provider
credential is needed for this path.

### React to a message and recall a sent text

Use the [same account controls](communication-channels.md) as desktop.
Recheck the account, exact logical ID and visible text before admitting
an action. Only the authoring account can recall a message, including a
copy imported by a sibling. Let Core enforce the original send window,
expiry and any applicable unlimited recall grant. A tombstone can remain
a history anchor. Never present its previous body in a quote or search.

Commit locally within the unlocked session. One of the two existing
foreground flush slots must be available before an online action commits.
Hand the resulting dispatch to the current participant and release the
session without waiting for network I/O. Lock and network retirement
cancel that work. An offline action can commit with no listener. As on
desktop, the local effect is no proof that another device applied it.

Read [reaction summaries](../../crates/mesh-talk-core/src/node/reactions/selected.rs)
for the current window's eligible IDs. Display the eight desktop quick
reactions and distinguish the current account's choices. Take up to 24
projection steps per request, releasing the serial dispatcher between
steps. A pending page cannot contribute counts. Restart a stale cursor
once, then offer explicit continuation or retry. Release results on
window, revision, account or session changes. No timer owns this query.

### Copy messages and format code

Tap or long-press ordinary text in a private conversation, Message Yourself
or a permanent group. **Copy text** starts with that message checked.
Select other messages in the current window and confirm the system
clipboard handoff. Pause visible reads behind the picker. Leaving the
conversation or dismissing the picker cancels outstanding work.

The [selection adapter](../../crates/mesh-talk-mobile-ffi/src/chat/selection.rs)
also serves Favorites and forwarding. On confirmation resolve logical IDs
in the current window, in history order. Reject duplicate or missing IDs,
inactive membership, temporary groups and any unavailable row. Copy
additionally excludes timed text. Never substitute a preview, saved
snapshot, quote, call, attachment or forwarded record. Cap the entire
UTF-8 selection at 128 KiB including one newline between messages.
Resolve it once on the existing session dispatcher. Recheck the foreground
session, conversation, anchor and visible selection before writing.
There is no clipboard reader, expiry worker, second draft or retained
selection after leaving the picker.

Mark plain text [sensitive](https://developer.android.com/develop/ui/views/touch-and-input/copy-paste#sensitive-content)
before handing it to Android. The flag limits previews. Other apps can
still receive clipboard content. Always show the confirmation and let
Android own the clip after the write. Use system copy feedback on API 33
and later and an in-app acknowledgement on earlier releases.

The composer code button wraps the current draft or removes whole-message
fences. Keep the reply target and the existing 8 KiB text limit including
fences. Follow the [desktop grammar](../../frontend/src/lib/codeBlock.ts)
for optional language tags and longer fences around embedded backticks.
Render the body as literal monospaced text. Copy it without the fence or
language tag. Leave prose containing partial or multiple blocks unchanged.

### Follow up on a message

Long-press an eligible message in a private chat, **Message Yourself** or
a persistent group. **Flag for follow-up** keeps its exact conversation and
message IDs on this phone. Reading or replying leaves the flag in place.
Open **Follow-ups** from the conversation list menu to return to the
original in context. Mark a flag done in either place. Offer undo for five
seconds while the source remains readable. Close an empty list after undo
expires. Leave a failed read available for retry.

The [phone session](../../crates/mesh-talk-mobile-ffi/src/chat/follow_ups.rs)
owns one encrypted list per local account and device. Load on first demand
and publish changes atomically, newest first, up to 1,024 distinct markers.
Do not sync flags, save previews or extend retention. Reject a corrupt,
duplicate or foreign list without overwriting it. Resolve only the visible
page of 20 references using Core's selected history reader. Recheck access
on add, undo and jump. Render a removed or unreadable source without its
title or preview and allow completion. Exclude provisional messages,
temporary chats, hidden rows and protected content. Refresh on visible
changes and at the earliest expiry on the page. Cancel the deadline and
discard previews on exit. No work runs for a closed list.

### Save and browse Favorites

Save one message or a group of texts from one conversation window. The
selection contains only logical IDs and never survives leaving that chat.
Recheck the entire selection against the current page before capture. A
missing, expired or unavailable row cancels the save without silently
reducing the selection. Core orders the snapshot by conversation order. The
[Favorites adapter](../../crates/mesh-talk-mobile-ffi/src/chat/favorites.rs)
passes no UI-provided body to Core. Use the account's existing snapshot,
protected-content exclusion, expiry, synchronization and deletion rules.
Opening Favorites reads at most 16 items within Core's 1 MiB page limit.
Continue by the number actually returned. Display a safe attachment name
without reading any content. Keep sticker transport markers hidden. A linked change invalidates
the current page. Use one deadline for the first expiring message on that
page and release the page on exit.

Edit a title, description or individual note without dropping other fields.
Bind notes to the source message ID. An empty edit removes just that note.
Both edit and removal must supply the original revision and writer device.
If another device won, reload and preserve its change. Removing a saved
snapshot leaves the source transcript intact. Attachment access requires
separate controls.

### Open a saved attachment

Choose **Add to Favorites** on a ready attachment in a regular private
conversation, Message Yourself or an active group. This action is distinct
from sharing with another account. It needs no new delivery or forwarding
permission. Reject protected, timed, recalled, temporary, oversized, pending
and declined attachments. Check actual consent and readiness at capture.
Use Core's existing guarded snapshot and encrypted favorite media store.
Account replication carries the saved record. A record on a linked device
does not by itself guarantee that a local copy is present.

The [phone adapter](../../crates/mesh-talk-mobile-ffi/src/chat/favorites.rs)
resolves a selected file against the same query, page, record ID, writer
device, revision and logical message. A displaced or changed item must be
reopened. Never accept a storage path or an arbitrary media ID. Loading a
list reads no image or file bytes. Check one selected attachment on open,
on a saved-record change or explicitly. Keep the current page and search
in memory only until leaving Favorites or locking.

From the saved copy, offer the existing photo preview, voice and video
players, and **Save a copy**. Check identity again after the system picker
and recheck the exact snapshot before and after preparing the verified
stream. Share the single profile-scoped transfer lease, 128 MiB file limit,
8 MiB photo limit and chunk budget. A changed or removed record must fail
before opening the destination. Clearing chat history alone never invalidates
a retained favorite. For a missing copy, offer explicit local retention
through Core only after the original is received. Never auto-accept a
transfer, silently fetch from another device or substitute original history
for the saved snapshot.

### Forward selected text

Select one or more visible messages, choose one destination from Chats,
Groups or Nearby and compare its name and full identifier. Include Message
Yourself. A private remark may help identify a person but never chooses a
route. A draft alone cannot establish a recipient. Only an active member
can forward into or out of a group. Pause visible reads behind every step.

The [Android adapter](../../crates/mesh-talk-mobile-ffi/src/chat/forwarding.rs)
shares the [text selection check](#copy-messages-and-format-code). Require every selected logical ID
exactly once in a window of up to 49 rows, re-read it in transcript order
and reject missing, protected, expired, recalled and unsupported messages.
Only pass identifiers to [Core](../../crates/mesh-talk-core/src/node/forwarding.rs).
Keep individual sending as the default. Offer a single merged record
for multiple non-expiring messages. Explain that the record includes the
conversation title, authors and times. The resulting copy survives recall
of an original. Freeze the mode together with the selection and operation
ID. A merged request has one outcome per destination. Keep attachments
and multiple destinations out of this picker.

Show only the record count in the timeline. When a user opens a card or
changes pages, resolve the exact retained ID again in the same private or
readable group history. Read up to ten lines at once, each at most 8 KiB.
Show an unavailable line for unsupported content. Keep embedded names
for display only. Close the viewer when the card disappears, access changes
or the phone locks. Pause read marking behind the viewer. A record cannot
be selected as a plain message for a second forward.

One explicit confirmation starts one local batch. The account-bound ID
and selection stay fixed through retries in the dialog. Core owns the
encrypted progress and conflict checks across restarts. Reopening the
picker starts a new action. No foreground timer replays incomplete batches.
Check the destination history before creating another operation after a
lost result. Report accepted, pending and failed items separately. Local
acceptance cannot confirm recipient delivery. Preserve both composers.
Measure the longest offline admission and lock latency at the window limit
on a physical phone before release.

### Receive a share from another app

Choose Mesh Talk in the [Android Sharesheet](https://developer.android.com/training/sharing/receive)
to send plain text, a photo or up to 16 files. An incoming share enters the one
phone task. It cannot sign in, choose a contact or supply an operation ID.
Keep one pending selection in memory. The signed-out screen shows only an
invitation to sign in and a cancel action. Discard the item on lock,
process death or cancellation. Rotation uses the current view model.
An activity restored from history cannot replay the intent.

After sign-in use the [forwarding recipient picker](#forward-selected-text)
for Message Yourself, chats, nearby contacts and active permanent groups.
Show the sending account and full destination ID before confirmation.
Ignore any caller-supplied destination. Admit the confirmed text through
the ordinary account queue or group operation with a fresh device-bound
request ID. The share never stages, clears or replies to the conversation
draft, even if the text matches it. A busy or completed confirmation
cannot submit twice. On an uncertain outcome check the destination
before sharing again. Group execution can remain pending after admission.

Accept one nonblank `text/plain` body within the 8 KiB composer limit or
one explicitly granted `content` stream with `ACTION_SEND`. For
`ACTION_SEND_MULTIPLE`, accept up to 16 distinct streams in sender order.
Require matching clip URIs in that order when a clip accompanies the list.
Reject file paths, conflicting metadata and malformed extras. Ignore captions.
Review multiple streams as files, even if the source declares them all images.
A single shared photo retains its protection options. Check every
[explicit read grant](https://developer.android.com/privacy-and-security/risks/content-resolver)
before requesting any metadata and recheck each grant before reading its
metadata or bytes. Use the same per-item review, pause and results as a local
selection. A revoked grant cannot silently skip a file or repeat a send.
Use the [attachment pipeline](#send-and-save-attachments) for naming,
size limits, cancellation, encryption and final authority. Request no
persistable permission. Idle and signed-out sessions perform no provider
reads or network work on behalf of the share.

### Browse file transfers

Open **File transfers** from the conversation list menu. Use the same
visible accounts, Message Yourself and readable permanent groups as global
search. Return to the current batch of conversations after closing a card.
Follow **Earlier files** for one conversation or page through the roster.
Do not mark a message read, open a stream or change consent while browsing.

[Transfer summaries](../../crates/mesh-talk-mobile-ffi/src/chat/attachments/overview.rs)
project the current history and Core progress on demand. They store no
second log, exported path or provider grant. Keep local availability separate
from recipient confirmation. Count the other account's confirmed parts only.
Surface mixed device responses. Do not infer group delivery from the local
copy. A selected card rechecks the original conversation, visibility and exact
message. Its existing actions own consent, verified preview and export.

Open an accepted, incomplete file or video to pause reception on this
device. The sender sees a pending decision. Inline images, voice clips,
outgoing transfers and completed downloads have no pause action. Closing a
card or losing Wi-Fi leaves the decision unchanged. A paused download keeps
verified parts across lock and restart. Resume rechecks the original message,
current access and space before requesting missing parts. A decline replaces
the pause. The [shared receive policy](attachment-transfer.md#shared-lifecycle)
owns these transitions even when automatic receipt is enabled later.
After an offline reopen, restore saved author proofs on the first peer or
group attachment operation without opening a listener or marking anyone
online. Message Yourself must work even before the first network connection.

Read at most two roster pages and four conversations per step. For each,
inspect the latest 40 messages with one lookahead or the older side of a
bounded history window. Return at most eight files, newest first. Exclude
recalled, timed and protected records. Advance by the last inspected message
even through a text-only interval. A missing anchor fails closed. Limit
back navigation to 32 positions, discard it at lock and never persist it.
Refresh on entry, navigation or request. Discard the visible snapshot at
the earliest local retention deadline, including query time. Only an open
card observes file activity. The list schedules no recurring work.

### Read a QR code in a photo

Open a regular inline photo and its preview before requesting recognition.
Reopen the verified bytes for that exact message. Exclude expired, timed,
protected and sticker content. Decode one QR code locally with ZXing Core.
Treat the result as untrusted plain text, including payment links, invitations
and Wi-Fi credentials. No automatic navigation, connection, copy, notification,
analytics or persistence follows recognition. Discard results when the card
closes, access changes or the user locks.

The [decoder](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/ImageQr.kt)
works only on request. Keep the existing 8 MiB encoded bound and 16,384
pixel input side limit. Sample to at most 1,536 pixels per side on the
compute dispatcher. Try regular and inverted contrast with one luminance
buffer. Keep one operation per card. Recheck availability after decoding
and discard a stale completion before publication.

### Edit an outgoing photo

On the review screen for a single selected or captured image, choose
**Edit photo**. Keep editing optional and explicit. A single frame up to
1,536 pixels per side is decoded on demand with the existing 8 MiB encoded
cap, original orientation and 16,384 pixel source-side bound. Keep the
original URI grant scoped to the same account and device. Stickers, batches,
incoming messages, recordings and ordinary file sends bypass this editor.

Use the [same renderer](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/PhotoEdit.kt)
for the canvas and the final pixels. Apply crop, quarter turns, opaque covers,
pen strokes, arrows, boxes, ellipses and short text in the order drawn. Undo
removes the last action. Keep at most 32 steps, 256 points per stroke and 120
UTF-16 units per label. Refuse a further step instead of evicting older
actions. Crop to at least 16 pixels on each side. Retain one source bitmap
and a bounded list of actions. Encode on a worker only on **Apply edits**.
The JPEG uses a white background and drops source metadata and animation.

Return to review with the exact encoded copy. Only a separate send action
can submit it. Never reopen the provider to reconstruct this edited version.
Recheck external share permission, preserve the original target and protection
mode, and reject failures without sending the unedited original. No editor
image or undo log enters storage. Cancel leaves the document untouched.
Closing the attachment or locking discards editor state.

### Recognize text in a photo

From the same verified preview choose **Recognize text offline**, then the
language of the image. Offer the interface language first. Traditional Chinese
also covers the Cantonese interface. Include English in each non-English
recognition pass. Keep the same limits, orientation handling and visibility
checks as QR recognition. Show only selectable plain text. Discard empty
results and results above 16,384 UTF-16 units. Closing or locking invalidates
the operation and drops the visible result.

[ImageText](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/ImageText.kt)
owns a single on-demand Tesseract engine across screens. Run native work
off the UI and account dispatchers. A synchronous recognition call may finish
after cancellation. Its worker recycles the engine and pixels before admitting
more work. Only the selected public models enter a private scratch directory
(at most 6.6 MB). Clear it before and after use. Never save input pixels or
extracted text to that directory. Idle and startup do no recognition work.

Package the seven fast models from one fixed upstream revision. Verify the
[SHA-256 manifest](../../android-native/ocr-models.sha256) at build time and
again in the signed APK. The phone requires no runtime model downloads,
recognition service or new permissions. Update model hashes, attribution,
device recognition fixtures and package measurements together.

### Play a received video

Open the attachment in a conversation or File transfers and choose **Play
video**. Accept both ordinary file cards, including a phone recording, and
inline video. Check the file extension, media type, byte length and container
header. Reuse the existing verified private export for a complete local
attachment up to 128 MiB. Never send a URI to a decoder, launch an external
player, fetch remote ranges for this view or allocate the whole movie in
the managed heap.

The [Android player](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/VideoPlayback.kt)
owns one foreground decoder and surface. A position read borrows up to
256 KiB from the single transfer, keeps the export cursor unchanged and
rechecks cancellation after I/O. Update progress twice a second only during
play. Pause releases audio focus. Stop on focus loss, close, lock, loss of
availability or surface destruction. Release the decoder off the main
thread before disposing of its texture and returning the transfer lease.
An unsupported codec leaves the ordinary save action available.

### Manage personal files on the phone

Open **My drive** in the conversation list menu. The unlocked account on
this device owns the [Mesh Drive catalog and encrypted objects](../features/mesh-drive.md#personal-files).
Opening the page does not authorize network readers. Keep files independent
of chat cleanup and WebView storage. A chat recovery archive excludes them.
Closing Drive or locking releases its in-memory page, search, selection and
review. Do not load, refresh or scan the catalog at startup or while idle.

Read one page of at most 100 entries from Core. Use explicit page changes,
name searches and refreshes. Navigate by catalog folder ID. Pass the exact
ID and revision on rename, move, export, trash, restore and permanent deletion.
Require separate confirmation for deletion including old versions. Let Core
reject cycles, name conflicts, stale selections and nonempty folders. Keep
a successful write distinct from a failed subsequent listing.

Use the system document picker. Bind each outstanding choice to its original
account, device, catalog location and action. A matching sign-in can continue
a picker return after lock. A different device or account retires the grant.
Review the file or folder tree before importing it. Recheck the provider
metadata and read through the [attachment stream](#send-and-save-attachments).
The Rust adapter distinguishes chat and Drive targets, shares one staging
slot, rejects cross-session handles and uses Core's atomic import. Count
the root in the 256-entry catalog limit. Keep the existing Android depth
limit of 16, 128 MiB total and at most 256 KiB per write. Apply the same
preparation overhead reservation as for a folder attachment. No filesystem
path is accepted from a document provider. Drop the staged copy on close
and remove abandoned staging on the next profile open.

Use **Save to My drive** on an available chat attachment to capture a
separate copy in the root. Re-read its current source and enforce the
same Core restrictions as desktop. Never convert protected, recalled,
timed or incomplete content to a personal file. To save a file outside
the app, choose a new empty document and confirm the destination. Verify
the complete object with Core before writing. A nonempty destination is
refused and leaves the page ready for another choice. Android document
providers can retain an empty or partial destination after cancellation.

### Share files across devices

Open **Network shares** in My drive. Opening the catalog, choosing a
reader and connecting to Wi-Fi leave publishing off. **Serve shared files**
enables the current connection only. Explain that it also reactivates
unexpired grants. Pausing keeps the grants and immediately retires the
serving lease. Disconnecting or locking starts the next session with
publishing off. Keep the [desktop sharing rules](../features/mesh-drive.md#sharing)
and the same Core checks on the authenticated connection.

Use **Sharing details** on a file for one contact, your other devices,
a current permanent group or an explicit public scope. Recheck the
account or group before granting. Show the scope and duration before
confirmation. Default to seven days. A public grant replaces the previous
public scope. Linked devices read only files specifically shared with
their account. **My shares** lists files with active grants. Read up to
50 permissions at a time. Revoke a specific grant by file revision,
recipient and exact expiry, or revoke all. A downloaded copy survives.
Do not present storage receipts as active permissions.

List up to 50 discovered devices per page. Only selecting one requests
its file names. Authenticate the selected account and device. Distinguish
paused publishing from an empty page. Read 20 files at a time. Check
the same listing before saving to the local drive, require a digest and
at most 128 MiB, and bind the request to the selected ID and revision.
Reject different lengths or digests before staging the response body.
Use Core's verified stream, a private staging directory and a single
transfer reservation. Never overwrite a same-name file. No remote browse,
download or periodic refresh runs while idle.

During initial device sync, all sibling sockets can be in use. If local
capacity refuses a read before any request bytes are sent, wait on the
session pool for up to four releases within the original deadline. Another
transfer can claim a released slot first. Recheck the route and certificate
before each fresh admission. A sibling can also run out of inbound slots
after authentication. Only the idempotent listing may try again after a
connection closes before its first reply. Release the socket first, wait
100 then 300 ms at most within the original ten seconds, and check the
same source again. Never retry a denied request, a malformed response,
a file read or a link after sending.

The participant owns one cancellable read. Wait on a blocking worker
outside the session gate and the serialized profile dispatcher. Closing
the screen cancels the worker. Recheck the handle, source, transfer and
cancellation at import. Lock and disconnect retire outstanding requests.
Only reads that committed to the personal catalog survive a new login.

### Send and save attachments

Open the attachment action in a private chat, Message Yourself or an
active, permanent group. Keep the text draft intact. Show the destination
name and ID and require an explicit send after selection. Treat the picker
name and size as hints. Strip directories, control characters and directional
overrides. Reject unsafe names again in Rust. Photos retain original
metadata, which can include location.

**Photo protection** applies to the selected image only. Start with the
current text mode when the composer opens the picker. In a protected
mode offer photo selection only. Review and change the mode on the
confirmation screen, including for a photo shared from another app.
Sending a photo leaves the text draft and its mode intact. Do not offer
protection on voice recordings, generic files or exported content.

Bind the mode to the [upload](../../crates/mesh-talk-mobile-ffi/src/chat/attachments.rs)
before reading the first chunk. Enforce the protected 16 MiB limit on
bytes received, including when the provider reports no size. Core
validates the raster signature, filename and encrypted manifest for
account and group delivery. A rejected protected upload never falls back
to ordinary media. Open it only in the [temporary viewer](#view-a-protected-message).

Android owns the temporary system document grant. Never forward a URI or
provider path to Rust. Opening the picker can lock the app. Keep the pending
choice in memory for the same account, device, destination and direction.
Recheck the source message before saving. Discard the grant on a different
login or process exit. A picker result never unlocks the app or sends a file.

**Choose files** accepts one to 16 distinct content grants from the
[system picker](https://developer.android.com/reference/androidx/activity/result/contract/ActivityResultContracts.OpenMultipleDocuments).
Reject an invalid selection as a whole. Keep the media picker separate so each
protected photo and sticker still has an individual review. For multiple
documents, show every sanitized name and known size alongside the destination.
Use selection order, even for duplicate display names. Disable confirmation
if any known size is invalid. At each turn recheck the session, identity and
metadata, then finish and release one transfer before opening the next source.
Read bytes only after confirmation. Report each local result independently.
Pause between files on request. Stop at a rejection or ambiguous result and
require a new action to send the remaining files. Never automatically retry
an attempted slot. Cancellation, lock or retirement discards queued grants
without retracting accepted operations. The queue has no persistent writer,
timer or background worker. A user can check accepted files in the chat.

**Choose folder** asks Android for one
[document tree](https://developer.android.com/training/data-storage/shared/documents-files#grant-access-directory).
Keep the grant ephemeral. List descendants and show relative names before the
user decides. Never interpret document IDs as paths. Reject aliases, cycles,
duplicate or unsafe names, partial listings and unfinished downloads.
An explicitly chosen empty root is a valid folder, as on desktop.
Limit the tree to 512 entries, 16 levels, 200 UTF-8 bytes per component and
512 per relative path. Reserve 4 KiB of the 128 MiB budget per entry plus
1 KiB for the trailer. Unknown lengths stay subject to the streaming cap.
Recheck the tree immediately before copying. Preserve empty files and folders.
A failed entry or a missing finish prevents submission of the entire tree.

Stage the selected bytes inside the private transfer lease. Only validated
name components cross the binding. Use Core's existing directory packer and
encrypted account or group submission. On Android the packer creates its
temporary archive beside that private tree, so normal retirement or the next
authenticated cleanup removes both. Allow space for the tree, its archive
and the regular encrypted staging work. The receiver can export a verified
TAR file on Android or extract it through the existing desktop save action.

The [mobile adapter](../../crates/mesh-talk-mobile-ffi/src/chat/attachments.rs)
admits one private staging directory under the current profile lease.
Move at most 256 KiB per call and report progress per MiB. Reject empty
uploads, sizes above 128 MiB and mismatches with a known length. A failed
write invalidates the whole upload. Consume the stream once and recheck
destination authority at submission. Use the existing account queue or a
single group operation. After an ambiguous result, check the conversation
before sending again. Local acceptance does not imply recipient delivery.

Show a card independently of the bytes. Resolve consent, availability
and progress through Core. A user can decline a pending offer and accept
it later. Keep protected and recalled payloads out of the picker. A file
notification wakes the selected card through one conflated signal. Do
no periodic work. Preview images on demand only, up to 8 MiB encoded,
with a sampled decode and orientation correction. Release the visible
preview on close. Label any unencrypted content explicitly.

Forward a single available file from its card. Require a retained source,
active group authority where applicable, current receive consent, a complete
copy and a non-expiring file of at most 48 MiB. Exclude audio and nested
chat records. Reuse the [forwarding journal](#forward-selected-text) and
its destination confirmation. Never export to the document provider just
to forward, or treat a missing file as an empty text message.

For export, stage a verified copy using the same Core check as Drive.
Preserve the source if the provider refuses access, runs out of space
or closes only after a cancellation. The provider may leave a partial
document. Report success only after the stream closes and the byte
count matches. Invalidate handles on lock, release the staging directory
when its owner retires and clear abandoned staging on the next authenticated
open. Never sweep other directories or require broad storage access.

### Take a photo or record a video

Choose **Take photo** or **Record video** from an ordinary outgoing
attachment. Request camera access for that choice alone. A denial or
missing camera leaves the file picker available. Recheck the exact
open target, active account and device after the permission result.
A protected image request cannot switch to the camera. A camera app
can retain its own copy, so explain this before launch.

Pass a unique output URI to the system camera through a non-exported
[provider](../../android-native/app/src/main/res/xml/camera_paths.xml).
Its only root is a dedicated folder in the private cache. Opening the
camera follows the same lock rule as opening a document picker. Retain
the pending target and the URI only in memory. On a different account or
device, release the request immediately, even if the camera has yet to
return. Signing back into the first account cannot revive it. Never use a replacement
URI supplied in a result. Revoke access on return and check the saved
size and header on the file dispatcher. A capture request is limited to
128 MiB for transfer. The video intent also supplies that size hint.
Check the actual byte count again while streaming. JPEG is a photo,
MP4 is an ordinary file. Always show the destination and require
confirmation before sending.

The [capture owner](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/CameraCapture.kt)
removes its temporary output after dismissal, cancellation, failure,
a mismatched sign-in or locking a resumed review. After process death,
discard abandoned camera files on the next process start. Only the first
capture waits for this cleanup. A result without its original in-memory
target has no authority to send. This includes process termination when
Android revokes a one-time camera grant. The user can take another photo
after sign-in. No ongoing service or periodic scan is needed. Check
external camera behavior, disk usage and cleanup on devices.

### Send and display stickers

Use the existing [sticker media contract](../features/customization-packs.md)
for private conversations, Message Yourself and active groups. Choose a
photo, select **Send as sticker**, optionally add a label and confirm the
destination. A provider filename cannot enable this option. Keep the
choice separate from photo protection, voice messages and ordinary files.
Never fall back to an unprotected send after a rejected upload.

Read the original image once, up to 3 MiB, including when the provider
reports no size. Check the format from the image. Give the artwork a
stable content ID, a picture emoji as fallback and up to 80 UTF-8 bytes
of plain text. A blank label produces v1. A nonempty label produces v2.
Use the same bytes for the ID and upload. Core validates the marker and
every frame. This does not install a pack, subscribe to a catalog or
write a separate sticker library.

Recognize a received sticker only from the complete media manifest.
Use its label in replies, accessibility text and save suggestions, with
a localized generic label when needed. Keep the marker for transport.
When a sticker enters the visible chat, permit one preview read and
sampled decode at a time per phone. Require the retained message, current
consent, exact verified media bytes and a second eligibility check before
returning a preview. Prefer the durable media copy. If only the completed
chunks are available, use Core's verified file reader, including its
checksum and frame checks. Fit the still frame inside 128 dp. Keep the fallback
visible if the image is missing. Opening the attachment offers transfer
status and a new preview attempt once ready. Do not poll or decode again
for each received chunk. Release the thumbnail when the row leaves the
composition. Save and forward the original file, including animation.

Use the same [recent search](../ARCHITECTURE.md#recent-search-references)
for visible sticker labels and fallback emoji. A v1 sticker has only the
fallback. A v2 sticker can also match a label from an uninstalled pack.
Exclude the encoded filename, pack ID, suggested save name, protected
messages and recalls. A match reads no image bytes, changes no download
decision and returns only the logical ID to the phone. Keep text actions
such as copying independent of sticker search.

Keep chat scrolling still. **Preview image** opens a verified sticker in
the attachment view and plays one cycle of a GIF, APNG or animated WebP.
This also applies to a saved Favorite. Allow **Stop playback** and **Replay
sticker**. Read and verify the original again for replay. Static images
have no playback controls. Never replace a shared or exported file with
a rendered frame.

Use the [Core decoder](../../crates/mesh-talk-core/src/file/sticker.rs)
and admission limits for both validation and composited frames. Emit no
partial animation if a late frame fails. Keep at most 256 RGBA frames
of 96 pixels per side (9 MiB total frame payload before bridge copies).
One worker decodes a requested sequence outside the session dispatcher.
Recheck readiness before display. Convert one frame at a time off the main
thread and bound delays to 40–1,000 ms. Drop the sequence at the end
of playback, on stop, dismissal, loss of access or lock. No timer runs
in the chat list or after playback. Measure process memory including
temporary decoder and bridge copies, scrolling and lock latency on hardware.

### Keep personal stickers

Choose **Save to my stickers** on a ready sticker in a regular chat.
Keep the original artwork, sticker identity, fallback and visible label.
Remove only a canonical desktop release hint from the personal copy.
Check the exact framing for PNG, JPEG, GIF or WebP, validate the remaining
image and leave malformed hints untouched. Leave the chat bytes unchanged.
A received origin never authorizes network access.

Open **Attachment → My stickers** in a private chat, Message Yourself
or an active group. Select a sticker and confirm the destination before
sending. Use the existing staged encrypted media transfer and recheck the
exact document at submission. A tag is private to the library. It never
changes the visible label. Do not spend a text draft or combine a saved
sticker with protected photo mode. Confirm removal separately. Existing
messages, Favorites and installed packs keep their own lifetimes.

The [phone library](../../crates/mesh-talk-mobile-ffi/src/chat/attachments/sticker_library.rs)
uses the [desktop personal record](../features/customization-packs.md#personal-stickers)
and the local encrypted account document store as its sole writer.
Key each image by SHA-256. Reject invalid media, names, ranks, tags or a
mismatched document before preview or send. Compare the full document
version for edits and removal. Deletion publishes a tombstone. A stale
selection cannot restore it. Explicitly saving the artwork again can.
Preserve the desktop rank on edits. The phone shows recently edited entries
first. Local changes remain on the device with appearance synchronization
disabled. When enabled, Core can replicate them independently of history
and attachment synchronization. Account document quotas still apply.
Report a failed write without acknowledging a local save.

On opening or a visible account change, page through metadata in batches
of 64 up to the account limit of 4,096 keys. Skip archives and tombstones.
Project 20 entries, decode only visible thumbnails one at a time with a
192-pixel edge and never preload images at startup. A damaged entry remains
removable. Discard the page and cancel queued reads on exit or lock.
There is no timer, background publisher or independent image store.

### Install sticker packs from files

Choose **Attachment → Sticker packs → Choose a ZIP file**. Use a
temporary system grant bound to the original account, phone and chat.
Read one immutable snapshot. Show the name, ID, version, count, sync
setting and any replacement before installing. A cancelled picker, locked
session or changed target cannot approve an install. An incoming sticker
never starts a download. Catalog browsing and publisher subscriptions
are separate from this offline flow.

Use the [desktop archive](../features/customization-packs.md) unchanged
as the encrypted customization document for that ID. Replicate it only
under **Appearance**. Reject a conflicting document of a different kind.
Compare the exact previous revision, writer and digest, including any
tombstone, before replacing or removing content. Removing a pack stops
new sends from that selection. It preserves the copies already sent or
saved to a personal library.

The [Android archive reader](../../crates/mesh-talk-mobile-ffi/src/chat/attachments/sticker_packs/archive.rs)
accepts format 1 sticker manifests in ordinary single-disk ZIPs using
stored or deflated entries. Bound the archive to 12 MiB, its directory to
256 entries and the uncompressed total to 24 MiB. Bound each JSON file to
64 KiB and each image to 3 MiB. Require 1–100 members. Reject duplicate,
traversing, mismatched, unsupported or unreferenced entries. Never
extract paths or evaluate creator data. Validate every image and every
animation frame before installation. Show the number
of checked members and check cancellation between images.

List up to eight candidate documents per page, opening one at a time
only on demand. Opening a pack retains one compressed snapshot until
exit. Check visible artwork serially outside the profile dispatcher and
keep only a verification bit per member and visible thumbnails. Bind the
send to the same unlocked session and pack revision, recheck at transfer
submission and use the desktop sticker marker and original bytes.
Bound labels at whole grapheme boundaries. No new polling, startup
decoding, public storage permission or additional image database is
required. Measure peak memory and install latency separately on a phone,
especially for full animated packs.

### Record and play voice messages

Start from the attachment action. Request microphone access only for a
tap on Record. A delayed grant belongs to the exact open page, account
and device. Keep one unsent take and its optional text in memory. Offer
preview, stop, discard and explicit send. Never use, update or clear the
chat draft. Closing the page, locking or switching accounts discards the
take. Do not restart recording after an interruption.

Use [MediaRecorder](https://developer.android.com/media/platform/mediarecorder)
for mono AAC in MP4 at 64 kbit/s. Stop at 60 seconds and enforce 2 MiB
including text. Open a private descriptor and unlink the empty file before
handing it to the codec. A worker owns one active codec and closes the
descriptor on completion, failure or cancellation. The idle screen has
no audio worker, capture, timer or focus request.

Send the existing encrypted media attachment with the canonical
`voice-note-<seconds>s.m4a` name. Encode explicit text using the
[desktop caption format](../../frontend/src/lib/voiceCaption.ts).
Recheck the retained message and receive consent through verified export
on each Play. Match the name, encrypted media flag, MIME, byte count and
signature for M4A, WebM or Ogg before playback. Ignore invalid embedded
text. A local decoder may reject an unsupported codec. Never autoplay,
forward a voice message or fetch an external URL. Take transient
[audio focus](https://developer.android.com/media/optimize/audio-focus)
only for playback and stop on focus loss.

#### Transcribe the current recording

On the attachment page, stop recording, choose the spoken language or
automatic detection and tap **Transcribe on this device**. Review the
proposed text. Copy it or explicitly add it to the recording as a note.
If a note already exists, **Replace note** is a separate action. Edit or
remove that note before sending. **Send** uses only the note field. A
recognition error, language change or cancellation preserves the original
take and any manual edits.

Only the finished unsent recording can enter this path. Decode its mono
AAC on a worker using [MediaCodec](https://developer.android.com/reference/android/media/MediaCodec).
Reject non-mono, malformed or silent input. Convert the actual decoder
sample rate to 16 kHz and allow one second of padding beyond the 60-second
take. Keep at most 976,000 samples in each of the managed and native
buffers. Never write PCM to disk. Never reopen the microphone, hand audio
to another app, recognize incoming files or use a cloud fallback.

[One process-wide slot](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/OfflineTranscriber.kt)
admits work without queueing. Check for at least 256 MiB of available
memory above the system low-memory threshold. Use at most two CPU threads,
a 5-second codec progress limit and a 90-second request deadline. On
cancellation invalidate the proposal first. Ask the native decoder to stop
and retain the slot until the worker releases the model. The deadline
cannot forcibly interrupt a blocked platform codec. Check the job and take
identity before showing text. Bound the result by the existing 1,024 UTF-16
unit note limit. A failed or cancelled request never removes a take or
replaces a note. Discard all recognition state on page exit. The model
is never loaded at launch or kept active between requests.

Package [whisper.cpp](https://github.com/ggml-org/whisper.cpp/tree/v1.9.6)
as a CPU-only library and one multilingual
[tiny Q5_1 model](https://huggingface.co/ggerganov/whisper.cpp/blob/5359861c739e955e79d9a303bcbc70fb988958b1/ggml-tiny-q5_1.bin).
Verify the pinned source archive and model before use. Check the uncompressed
asset again in the signed APK against the [model digest](../../android-native/speech-model.sha256).
Preserve the [license notices](../../android-native/app/src/main/assets/speech-notices.txt).
A build host needs the two artifacts on first build. The installed app
needs no model download, speech permission, Play Services or new network
access. Keep the model separate from account data and backups.

### Make and answer direct calls

Open a personal conversation while the foreground participant is online.
[The binding](../../crates/mesh-talk-mobile-ffi/src/chat/calls.rs) resolves
the account to at most 64 other verified devices. Each send checks the
current device binding again. Core delivers authenticated, device-addressed
signaling. Receive at most 16 envelopes and 256 KiB per inbox turn. Ignore
unknown senders, local accounts, post offices, unrelated protocols and
malformed or oversized envelopes. Display the directory identity. An offer's
display name, transport address and session description confer no authority.

[DirectCalls](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/DirectCalls.kt)
owns one attempt. Ring available siblings, retry unacknowledged offers
once after six seconds and select the first eligible pickup. Send a grant
to that device and an answered-elsewhere hangup to the others. A repeated
request can recover a lost grant. A legacy answer can select its sender
directly. A busy sibling cannot terminate another device's call. Remember
up to 128 terminal device and call pairs for a minute within the session.
Cap pending signals at 128 and use six send lanes. The session actor reserves
one of eight native permits. Waiting for the ten-second delivery deadline
occurs outside the actor. Disconnect retires its tasks.

Ask for the microphone on dial or answer and the camera only for video.
On a negotiated pickup, the answering phone waits for its grant before
opening media. [CallMedia](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/CallMedia.kt)
loads the [WebRTC binding](https://github.com/webrtc-sdk/android/releases/tag/v144.7559.15)
on demand. Request 640 × 480 video at 24 fps. Gather host candidates
by default and exclude cellular, VPN and loopback adapters even with
[site-managed TURN](#set-up-calls-through-a-post-office). An empty first gathering round waits for a network callback
within the setup deadline. Exchange one description per side.
Do not store or log session descriptions, candidates, audio or video.

The live screen supports microphone mute, camera pause and
[audio output selection](#choose-a-call-audio-output).
One serial worker owns native peer creation and release. A lost connection
gets eight seconds to recover. End capture and release tracks, audio focus,
routing and graphics on hangup, denial, failure, lock or a session change.
Retire stale permission and media callbacks. No call timer, worker job or
capture runs at idle. [Background messaging](#stay-online-in-the-background)
may surface an incoming offer without starting media.
[Group voice](#join-a-group-voice-call) shares the device and network owners
with direct calls.

### Join a group voice call

Use the phone button in a connected group. Choose automatic selection
or set a four- or eight-device limit for this call. Automatic uses the
eight-device format when at least four other devices are reachable and
shared routes are enabled. Otherwise it starts a four-device call.
An invitation adds a quiet **Join voice call** action to that group and a
label in the group directory. There is no automatic pickup. An accepted
member can enter from one device per account. Invitations expire after
two minutes. Keep only the newest invitation per group and at most sixteen
groups in the current foreground session. No microphone, durable message,
history entry, wake service or periodic scan is needed to receive one.

[Mobile signaling](../../crates/mesh-talk-mobile-ffi/src/chat/voice.rs)
keeps the invitation format fixed through the end of a call. In the
four-device `group-voice-1` format each of up to three pairs exchanges
one audio section over WebRTC. Reject unknown versions, parallel route
probes and mixed direct-call packets. Compatibility mode works with
local discovery alone. An explicit eight-device choice or a matching
invitation explains missing permissions before requesting the microphone.
Never change the format of an incoming meeting.

Use the Core sender proof, current local group access and
`Node::group_voice_member` for the exact group. Limit announcements to
64 eligible remote devices. Recheck after waiting for a send and on the
existing inbox changes. Signaling uses one 16-frame, 256 KiB inbox page
and one bounded queue shared with personal calls. Resolve readiness from
the signed account binding, never a name supplied by the host. Lock,
disconnect and account changes retire queued work and close all peers.

[The host](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/MeetingRoster.kt)
serializes admissions. Confirm a new roster revision with existing members
within ten seconds before releasing it to the joining device. A cancellation,
membership change or failed delivery rolls back with a newer revision.
The newcomer alone offers to the existing devices. Keep each connection
bound to its admission revision. The host may remove a participant from
this call, leave the remaining peers connected or end the call for everyone.
Removal does not modify group membership. An empty host room closes after
two minutes. A joining device waits up to twenty seconds for its roster.

Request audio access only after resolving targets or checking the chosen
invitation. Keep one microphone, audio focus owner, output selection and
audio engine. An invitation can show waiting after a successful send.
Only a connected peer shows connected. In a four-device call, use a
single WebRTC factory. Share an in-flight TURN request
across simultaneous connections. A pair gets eight seconds to recover
a brief disconnection, then one negotiated repair with fresh ICE settings.
A twenty-second connection deadline and a cooldown after replacement
bound retries. Preserve healthy pairs. Release all tracks, callbacks and
deadlines on retirement. Opening another app ends a foreground meeting.

#### Eight-device meetings

Enable cross-network discovery and the [call invitation grant](#set-up-calls-through-a-post-office)
on each participating phone. Core requires these routes for distributed
audio. Members with direct connectivity can run the call without a
post office. Each speaker can optionally select one discovered office
to distribute their encrypted audio. Other speakers can choose their
own office. This selection is independent of TURN, ends on disconnect
and clears when the invitation grant is revoked. A failed office can
fall back to direct distribution. The phone offers no forwarding capacity
for other members. Member assistance and downstream site aggregation
remain desktop functions.

The [native endpoint](../../crates/mesh-talk-mobile-ffi/src/chat/voice/conference.rs)
uses the [shared track format](../network-design-reference.md) and
Core's authenticated UDP endpoints. Send one `group-voice-3` publication
to the chosen distributor or the local fanout. Each of up to seven
listeners gets an individual ticket and a wrapped track key. Verify each
incoming track against its publisher, group, meeting, generation and
listener. Reject legacy raw keys. The existing inbox demultiplexes
controls, with up to 32 pending and 16 concurrent outbound operations
sharing the call permits. Roster changes revoke old keys, queued controls
and playback immediately, before asynchronous membership checks. Only
the latest revision can restart audio. Changing office policy, locking
or disconnecting ends the lease.

[Audio capture and playback](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/ConferenceAudio.kt)
share one 20 ms clock while another seat is present. Use 8 kHz mono
PCM16 and the desktop G.711 µ-law profile. Muting substitutes silence.
Prime each playout buffer with three frames and cap it at seven (140 ms).
Mix with saturation. Show a connected speaker only after authenticated
audio arrives. Request missing tracks every six seconds, renew active
publications after twenty minutes and end after thirty seconds without
any received audio while peers remain. Stop capture, playback, route
callbacks and control work when the call closes. No idle audio timer.

### Set up calls through a post office

Start with a direct connection. Under **Nearby**, enable routed discovery
and open **Post offices**. Both choices below start off, apply to this
connection only and use independently operated services.

- To exchange **call invitations** without a direct route, enable sending,
  receiving, directory discovery and the call invitation switch. Both
  endpoints need an eligible live directory route. Core negotiates this
  after its clock-skew window and carries transient, sealed device signals.
  Turning off a prerequisite revokes the grant. No mailbox pickup or TURN
  credential can authorize an invitation.
- To use [site-managed TURN](../network/post-office-federation.md#one-to-one-call-deployment),
  enable sending, verify the displayed device ID with the operator and
  choose **Use for call setup** for up to two offices. A selected issuer
  can direct WebRTC to its configured STUN and TURN services, which can
  observe network addresses. Clear the selections to use host candidates
  alone. This choice does not grant directory or message receive access.

The [session](../../crates/mesh-talk-mobile-ffi/src/call_ice.rs) admits one
lookup after a local dial or accepted pickup and media permission. Start
no work on discovery, incoming ring or idle. A worker waits outside the
profile dispatcher for two concurrent, authenticated Core requests, each
limited to three seconds. Expire an unused reservation or abandoned wait
after five seconds. Hangup cancels the attempt. Replacing a grant, disabling
routed mode, locking or disconnecting retires the lookup. The same session
must consume its result once, under uninterrupted permission.

[Shared validation](../../crates/mesh-talk-app/src/call_ice.rs) bounds
each response to 8 KiB and keeps up to two server entries per issuer,
each with one to four URLs. Ignore unavailable or invalid responses
independently. No hardcoded public service, peer-supplied configuration,
credential cache, account sync or diagnostic export. WebRTC selects the
media path. With TURN configured, wait up to four seconds for a relay
candidate even if an early Wi-Fi round completes with only host candidates.
After four seconds allow a relay candidate while other transports gather,
or use a complete description without a relay. With no TURN configured,
a complete host description can be sent immediately. No trickle messages or delayed second
description. Limit media preparation including lookup to 25 seconds.

### Choose a call audio output

Use **Audio output** during a live call. On Android 12 and later, list
only the [communication devices](https://developer.android.com/reference/android/media/AudioManager#getAvailableCommunicationDevices())
reported by the OS, including a wired or Bluetooth headset when available.
**Automatic** returns routing to Android. Show the current output separately
from the requested preference. Android 8–11 retain the default and
speakerphone actions without extra Bluetooth permissions.

The [media worker](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/CallMedia.kt)
owns one routing observer for the active media engine. Subscribe before
taking a snapshot. Coalesce device changes on the same worker. Validate
the selected port, type and label at tap time. A successful request can
still be pending. Wait for the device to become current, using at most
one [30-second setup deadline](https://developer.android.com/develop/connectivity/bluetooth/ble-audio/audio-manager).
Refresh before expiring it, discard older deadlines and clear an
unsatisfied override without terminating the call. Ignore retired media
callbacks. Unregister both listeners, cancel the deadline and release
the call override before restoring audio mode and focus. Keep output names
local to the call. No persisted preference, startup scan or idle poll.

### Share an app or screen during a video call

Android 14 or newer offers **Share app or screen** in a live video call.
Choose **Choose what to share** and confirm the scope in the
[Android system picker](https://developer.android.com/media/grow/media-projection).
Prefer a single app. Android can also offer the entire screen, which
includes other apps and notifications. The phone presents that choice
explicitly. The desktop window-only picker remains unchanged. Mesh Talk
keeps its own secure flag. Protected content can appear blank.

The [call owner](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/ScreenSharing.kt)
consumes one activity result per explicitly confirmed attempt. The system
grant is memory-only. Send an opaque attempt identifier to a private,
non-sticky foreground service. Start the service from a visible call with
the media projection and microphone types. The service cannot open a
profile, select a recipient or start another microphone. Its private
notification stops only that attempt. Release a pending grant if startup
does not complete within 15 seconds. Cancellation before activation
does not change the camera or microphone.

Replace the negotiated video track on the existing call worker. Pause the
camera and preserve the microphone setting. Never capture system audio.
Limit the larger dimension to 1280 pixels, adapt output to 15 fps and
coalesce resize events. No frame history, recordings or persisted grants.
Stop admitting frames before teardown. Release the virtual display, track,
texture, source and service on stop, revocation, failure, lock or hangup.
When returning to a visible call, restore an enabled camera. Never turn on
the camera for a caller who had paused it or while the call is minimized.

Keep the call visible while using another app. Before opening the system
picker, start a [picture-in-picture indicator](https://developer.android.com/reference/android/app/ActivityOptions#makeLaunchIntoPip(android.app.PictureInPictureParams))
with generic status and no preview. The single-app picker can bring the
target forward before sending the result. Asking for consent alone cannot
keep the session open in the background. A new grant can pass to the
service only while a call window is visible. If the indicator cannot
start within three seconds, sharing requires the main window to remain
visible. Closing the last visible window retires the share and locks the
same session. A late stop cannot lock a replacement account. Choose
**Stop sharing**, use the notification or the system stop control.

### Read a shared window

In a live video call, **Expand video** replaces the embedded renderer
and hides the local preview. Fit the incoming video to the screen, drag
and pinch around the point of interest, or use **Actual size (1:1)**.
A double tap switches between fit and actual size. Tap to hide or reveal
controls. Choose **Restore view** or Back to return without hanging up.
This also works when the other endpoint replaces its camera with a
[shared window](../help/topics/calls.md#share-a-window).

Keep one incoming sink, with no extra decoder, captured images or
renegotiation. Use the decoded dimensions after rotation. A changed
source size or viewport resets the fit. Keep the longer edge within
4096 pixels or the original fit, whichever is larger. Offer 1:1 only
through 4096 pixels on the longer edge. Conflate size events. Retire
the renderer on restore, session replacement, lock or hangup. No
presentation state enters a profile.

### Sketch during a call

On a live direct voice or video call, choose **Invite to whiteboard**.
The other person must join before either side can draw. Use a finger
to draw a line or arrow, or type a label and tap to place it. Close
the canvas to return to the call. Reopen it to continue. **Undo** removes
only your last mark. **Marks by author** locates each mark without
including its selection outline in the export. **End whiteboard** stops collaboration and leaves
both parties a local copy. The board needs no camera or screen capture.

[Both clients](../../frontend/src/store/callWhiteboard.ts) negotiate
`mesh-talk.whiteboard.v1` as a reliable ordered data channel with stream
ID 2. Only advertise the optional stream when local setup succeeds.
An unrecognized stream, missing peer support or channel failure must
leave audio and video working. Exchange a hello before admitting an
invitation. The caller wins simultaneous invitations. Scope each frame
to the current call instance and board. Each author has a monotonic
order and at most 128 marks on the 1600 × 900 canvas. Resolve ties by
author. Accept up to 256 points per stroke and 256 UTF-16 code units
per label. Thin interior points as a long stroke continues, retaining
both endpoints. Keep no arbitrary peer fields.

The [channel owner](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/CallBoardChannel.kt)
copies up to sixteen pending 16 KiB text frames, keeps a 128 KiB send
limit with one frame reserved for controls and coalesces UI snapshots.
Use the same single media worker as the peer. An overflow or undeliverable
control ends only the sketch. Show rejected edits locally without advancing
the clock or drawing a mark that the other side cannot see. Limit outgoing previews to one per 50 ms
and incoming previews to one per 25 ms. Controls and committed edits are
ordered. Accept earlier in-flight edits during the five-second end
handshake. Release the observer, timer and channel before peer teardown.
No idle tasks, persisted board or profile synchronization.

Preview a fixed PNG of the committed marks. **Send PNG to this chat**
uses the displayed account and the existing attachment submission,
without replacing its text draft. On Android 10 or later **Save PNG in
Downloads** explicitly publishes a separate file through
[MediaStore](https://developer.android.com/training/data-storage/shared/media).
An unsuccessful write removes its pending item. A saved file or sent
message has its own lifetime. Keep at most one previous sketch in memory
after hangup. Clear it on discard, a new dial or acceptance, network
retirement, lock or profile change. Ringing alone must not replace it.

### Show private call history

Reuse [the direct call history contract](../help/topics/calls.md#direct-call-history).
Start observing on local acceptance or receipt of an eligible answer.
Leave unanswered rings and pickup on another device out of the log.
On connection, checkpoint an interrupted observation with no duration.
Capture the wall clock for placement and use elapsed time for duration.
A hangup waits for that write on the existing serial I/O dispatcher.
Finalize only the same node's document, key, history floor and version.
Never turn a stale update into an insertion. An application exit can leave
the checkpoint intact. An accepted setup failure has no duration.

Core owns the encrypted document for the participating account. Only
certified siblings with History enabled and the call history capability
receive it. No summary becomes a chat event. Deletion floors apply to both
the directory and the transcript. The directory compares the call digest
and personal archive digest in one snapshot. On change, read the latest
eligible metadata per account from the bounded call index (at most 4,096
keys). An unchanged snapshot needs no index traversal or body read.

The latest personal page reads up to 40 summaries alongside 40 messages.
[Both native hosts](../../crates/mesh-talk-app/src/call_history.rs) prefer
a completed connection to an interruption and an interruption to a failed
sibling pickup for the same call ID. Show the direction, medium, local time,
outcome and known duration. Older message windows and search retain exact
message anchors. A call has no message ID, unread state, receipt, reaction,
reply or forwarding action. A successful send on the latest page follows
the new row once, after the next committed load. Leave a history jump or
page turn in place. If the user removes a search result, scroll to its
surviving neighbor without highlighting a new result. Initialize the
Favorites and forwarding picker beside the chosen message on first layout.

### Use one group membership across devices

Open Groups to see ordinary groups, live temporary chats and invitations. The
[group directory](../../crates/mesh-talk-mobile-ffi/src/chat/groups.rs)
reads the same local and linked-device summaries as desktop. Skip completed
local cleanup, declined invitations without retained history, ended temporary chats
and groups belonging to an earlier account. A descriptive reference cannot
grant membership. Resolve the current role separately from the device able
to carry out a request. A member can wait for an authorized sibling without
losing their role. Unknown authority and pending invitations expose no
transcript. A former member can view retained history without a composer.
Like desktop, display the complete member list from a certified sibling
when this device has no local group roster. Count each accepted account
once, excluding pending invitations, post offices and unbound devices.
Require the current account and any known owner. Report a missing or
partial list as unavailable. Display labels never authorize messages,
management actions or voice sessions.

Choose nearby accounts by their stable account IDs, one per account. Require
a name and verify the entire selection before creating a group. Temporary
chats may use the suggested title. Keep personal contact names out of
the invitation. Core verifies account bindings, compatibility and the
membership limit within its existing deadline. One creation per participant
may wait off the session queue. Start verification only after the current
screen accepts the returned handle and starts its one waiter. Dropping a
handle in transit cannot publish a group. Cancellation and retirement race the same
single-use admission flag. The participant joins the network task before
closing storage. After a lost completion, check the group list before trying
again. Closing the dialog cannot undo a committed creation.

Use [account operations](../../crates/mesh-talk-core/src/node/account_group/operations.rs)
for joining, declining, naming, inviting, removing an account, transferring
ownership, leaving, dissolving, posting, reacting and recalling. Confirm
destructive actions with the group and, where applicable, the affected
account. The group owner must transfer ownership before leaving. The
mobile host never chooses a substitute signer. A journal entry proves
admission, and a committed group effect still needs separate recipient
delivery evidence.

Keep message assistance off on the phone. Core uses an
[authorized inventory](../network-design-reference.md#d-group-creation-distribution-and-member-recovery)
for direct publications when the recipient must already hold a third
party's parent event. Accepting a group invitation gives no permission to
serve other members' cached messages, files or calls.

If membership changes during a read, show the affected entry as updating
without its name or history. Suspend actions until the next authoritative
read. Preserve an in-progress edit through this transient state. Drop the
editor on confirmed loss of membership. Group search examines the same
bounded recent window as private search and retains at most 200 exact IDs
from this group. Recheck role, group ID, expiry and recall on each jump.
Opening search, a result or a modal never records a read by itself.

An offline append followed immediately by lock can leave the membership
checkpoint behind the signed log. The directory keeps that row redacted.
When the user opens it, advance only that group's existing Core checkpoint
with up to eight steps per refresh. Each step uses the standard limit of
64 rows, 512 edges and 8 MiB. Return the session dispatcher between steps,
stop on a session or selection change and read the current role again before
displaying anything. Offer **Try again** for longer backlogs. Directory
listing, startup and idle time perform no extra replay. An online participant
keeps its normal recovery worker.

Use Core's channel draft key and compare the writer's observed version.
Check that each proposed send ID belongs to this device before touching the
draft. Save the operation ID with the submitted text. A retained receipt
for the same group and text operation resolves an interrupted cleanup.
Clear only that submitted version. Editing on a sibling never authorizes
replaying the original operation. Recheck live membership and the selected
text when replying, reacting, recalling or capturing a Favorite.

Read at most 32 group rows per page. The underlying inventory walk still
scales with retained groups. Reuse the 40-message tail and exact-ID history
windows, monotonic expiry, selected reaction summaries and shared composer
from private chat. Keep at most 32 pending operation summaries for the
selected group. Reload through the existing conflated session wake,
including a full reread after a lagged metadata signal. Use passive journal
reads during refresh so observing pending work never becomes a retry timer.
Take the selected channel's retained event revision before projecting a
window. A reaction can change without a new bubble or a general UI wake.
Leave the group to release the visible window and selection. Measure large
directories, encrypted-store reads, slow authorization and the return to idle
on physical devices before enabling public distribution.

### Publish group photos and announcements

In a regular group, use **Group settings → Group photo and announcement**.
The photo and current announcement also open this view from the chat.
Follow the [shared publication rules](../help/topics/channels.md#group-announcements).
Read only for the active conversation under the existing coalesced refresh.
Keep these publications out of the directory and the message log projection.
An unavailable field has an explicit retry. Do not present a pending value
as an empty one, or retain the previous group's content after access changes.
Temporary chats have no editor for these durable publications.

The current owner can preview and confirm a field independently. Bind each
write to the same profile, device, group and exact field revision, including
a cleared field. Core rechecks membership, ownership, revision and content
at the signed append. A linked phone can publish only when Core grants that
device management authority. A successful return acknowledges local acceptance.
Reserve an existing control slot before online admission and give the initial
send to that participant. Offline admission starts no task. Closing a
participant may cancel delivery without undoing the accepted change.

The photo picker keeps a transient grant and a revision across a lock.
On return, check the owner and device before reentering that group and
the cover revision before decoding. Use the existing 8 MiB input and
sampled image pipeline with a 256 px square and 32 KiB encoded limit.
Never publish an account portrait or a private group photo implicitly.
Announcements are plain text up to 4,096 UTF-8 bytes. The bridge returns
only the current text. Up to 20 recent publication records retain revision,
time and removal state. A previous change cannot reveal superseded content.
Release the selected metadata and any editor on exit. Verify refresh cost,
picker round trips, delayed keys and reconnection on hardware.

### Start and end temporary chats

In **New group**, choose **Temporary chat** before creating the invitation.
Suggest a title using only the local date and time. Offer the desktop
three-day inactivity default with an optional ceiling, a fixed interval
from creation, or a device-local date and time. Resolve local input to an
absolute deadline and show the resulting time before confirmation. Check
the limits again in the [native adapter](../../crates/mesh-talk-mobile-ffi/src/chat/groups/temporary.rs).
Only Core creates the [signed lifetime](communication-channels.md#temporary-chats).

Show the current deadline and any inactivity rule before accepting.
Only eligible activity advances the deadline. Keep ownership fixed and
disable member changes for old fixed pairs. **End chat now** uses the
existing signed dissolution. An offline peer can learn of it on sync.
Keep the unsent editor in memory until the user leaves. Exclude these
conversations from account drafts, the phone's unread ledger, Favorites
and the forwarding picker. A separately retained copy can survive expiry.

Take a monotonic clock sample before asking Core for the remaining time.
Schedule one wake for the earliest deadline on the current directory page
or in the open chat. Replace it on a refreshed deadline and cancel it on
exit. Drop the expired view before requesting a fresh page. Core checks
visibility on reads and admission independently of the UI wake and owns
storage cleanup. No new periodic work starts at unlock or while idle.

### Protect a text before sending

Choose **Text protection** in the composer. **Normal**, **Tap to view**
and **Verify to view** match [desktop behavior](../features/privacy-controls.md#protected-messages)
for newly composed text and replies. Restore the selected mode with the
text. In a protected mode, allow only [photo attachments](#send-and-save-attachments). Keep forwarded
content, shares and the timer choice independent of this setting.

Use the same versioned account draft as desktop. Preserve the text and
`protection` value across devices. Keep previews concealed and strip
pending IDs and deadlines when opening another device's draft. Only a
local unconfirmed attempt can resume with its exact request ID, parent,
mode and deadline. Editing these fields starts a new request. Temporary
groups keep only an in-memory composer.

Protected private text stays in the editor until Core accepts the action.
Prepare the protected draft under the profile lease and use the existing
[Core admission path](../../crates/mesh-talk-core/src/node/outgoing_message.rs)
with the canonical protected body. Keep the editor as the only retry
owner. Never queue a plain pending bubble. For groups include the mode
in the existing account group operation. Ordinary text keeps its
[separate recovery record](#send-a-message-and-recover-a-lost-result).
A refusal keeps the original composer available. A successful admission
clears only the submitted draft revision and resets the mode to Normal.

### View a protected message

Follow the [protected message rules](../features/privacy-controls.md#protected-messages)
on the sender's and recipient's devices. A private or group history row
shows the author, time and viewing mode. Exclude the body, file name,
thumbnail and reply preview. Keep ordinary attachment reads, clipboard,
forwarding and Favorites behind the existing protected-content exclusion.

An explicit tap opens [one viewer](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/ProtectedMessages.kt).
**Verify to view** asks for the current local password every time.
**Tap to view** needs no password. The [native read](../../crates/mesh-talk-mobile-ffi/src/chat/protection.rs)
determines the policy from the exact redacted row, verifies the local
login or legacy device credential when required and rechecks authority
after verification. Core resolves the exact account or readable channel
and logical message ID, including current expiry, recall and image
manifest checks. A reveal never changes the lock, enrollment, second
factor or delivery state. No caller can choose a weaker policy.

Keep only the request identity in the foreground controller. Read once
per attempt on the session dispatcher. Decode off the UI thread and
clear the temporary byte buffer. Text is bounded by the 8 KiB mobile
message limit. Protected inline images use Core's 16 MiB input limit
and the ordinary sampled preview decoder. Do not write a preview file.
The secure dialog owns the displayed content and one wake at the earlier
of message expiry and 30 seconds from display. Hide on dismissal, pause,
screen replacement, row removal, lock and session retirement. A second
view of the same ID cannot inherit an earlier result or timer. No reveal
work runs at startup or while the viewer is closed.

### Set a timer for text messages

Choose **Auto-delete text** in a private chat or a permanent group with an
active membership and a supported route. Use the [desktop durations](../../frontend/src/features/chat/Composer.tsx)
of one minute, five minutes, one hour or one day. Off is the initial value.
Each choice applies only to text composed on this device. Drafts, content
from the share sheet, forwarded messages, attachments, Message Yourself
and temporary chats keep their own policies. A timer does not prevent
copies, independent saves or screen capture.

The [profile owner](../../crates/mesh-talk-mobile-ffi/src/chat/expiry.rs)
holds at most 4,096 non-default choices keyed by account or channel ID.
Bind the encrypted snapshot to the signed-in account and device. Load it
on first use and release it with the session. Reading a missing file
never creates one. An explicit change verifies a staged replacement under
the profile lease before publishing it. Turning a timer off removes the
entry. A failed read or write blocks new typed sends until a successful
read confirms the setting. Reopen on conversation change. There is no
startup scan, preference sync or idle worker.

Freeze the absolute deadline on the first send tap, including offline.
Core validates it and applies the normal message expiry rules. A retry
uses the same request ID, reply, body and deadline across settings changes.
For group text the existing operation ledger owns admission. A draft
without an admitted operation remains editable. Never silently renew an
expired retry. The [composer](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/TextTimer.kt)
uses a one-shot wake only for a visible outstanding deadline. Admitted
messages use the existing history window wake. Removing the screen drops
the UI job. A clock rollback or expired request suppresses the timed
review body. The encrypted unresolved action is retired on acceptance
or explicit discard.

### Send a message and recover a lost result

The [Android composer](../../crates/mesh-talk-mobile-ffi/src/chat.rs)
accepts Message Yourself. Its pending request ID is usable only on the
device that wrote the [versioned draft](../../src-tauri/src/drafts.rs).
An importing sibling discards that ID. Edits use the version the editor
actually read and surface a [conflict](multi-device-sync-design.md#private-state-replication)
when another device has changed it. An older completion may clear only
the submitted revision.

For ordinary private text, before releasing the editor,
[stage the submission](../../crates/mesh-talk-mobile-ffi/src/chat/submissions.rs)
under the active profile lease. Persist the exact request ID, body, reply
target, absolute expiry when set, preparation time and submitted document
version. Read a legacy `MTSUB1` snapshot with its original schema and
verify its owner before rewriting it as `MTSUB2` without deadlines.
Reopen and compare the staged encrypted replacement before publishing.
A failed migration leaves the original file available. Bind the file and
contents to the device and account. Keep at most one unresolved text
action per chat and 64 per profile, each limited to 8 KiB of text.
Full storage refuses a new action
without evicting an older one. No worker, sync stream or timer owns this
file. The user may type another draft while Core admits the staged action.
The same words in a later draft still belong to a new revision.

Restart checks Core's receipt before offering retry. A retry uses the
same payload and ID, even if a sibling replaced the draft. An expired
retry window or a clock earlier than preparation requires manual review.
Retire the action after durable admission or explicit discard. Remove
only the matching submitted draft version. A failed cleanup cannot turn
acceptance into a negative result. Reopen the file after an ambiguous
replacement error and never replay a request just because the app started.

For a new offline send to a known contact, lazily restore the encrypted
privacy policy, signed device proofs and cached routes. Verify the saved
local binding against the current device and account. Start no listener,
probe or discovery work. If Core cannot select an eligible recipient, keep
the text for retry. A matching request receipt survives route loss. When
the user enables networking, sign the newly bound endpoint and replace the
local presence proof before launching one participant. Cached endpoints
never imply current presence or recipient confirmation.

1. Persist the action with a stable request ID under its originating device,
   local user, account and conversation. Let Core select eligible devices using
   the [account message contract](communication-channels.md). Use the account's
   own conversation for Message Yourself. For a known eligible recipient,
   allow local acceptance while disconnected and resume transport only when
   permitted. Keep the draft on explicit refusal.
2. Extend the existing [retry-safe admission](../../crates/mesh-talk-core/src/node/outgoing_message.rs)
   for the supported options. Recheck the exact session, lock and authorization
   around each synchronous commit. Hold no host lock across a network wait.
   Record the request binding with the durable message acceptance.
3. Replace the pending bubble with the returned logical ID. If Android dies
   after commit and before the result, query or resubmit the same request.
   Reject a changed payload under that ID. After the [retry window](../../crates/mesh-talk-core/src/node/delivery_store/retained_requests.rs)
   expires, reconcile against durable evidence first. If the outcome is
   unknown, require user review before sending again.
4. Core owns fan-out, retry and verification. Show [acceptance, custody,
   recipient confirmation and read state](../glossary.md#acceptance-and-delivery)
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

The [phone unread ledger](../../crates/mesh-talk-mobile-ffi/src/chat/unread.rs)
stores the exact conversation and logical ID of incoming messages,
presentation clocks and the applied reception cut. It uses the encrypted
record store under the active device and account. It contains no bodies.
Ignore Message Yourself, outgoing messages, legacy envelopes without a
logical ID and previously seen arrivals. Private accounts use their
32-digit hex keys and groups use 64-digit hex keys in the same ledger.
Ignore group batch markers, own-device and history-sync imports and
temporary chats. Validate group authority before displaying counts or
publishing a private read. An inactive or freshly upgraded
phone resumes its existing cursor. Do not infer unread status for messages
already acknowledged by a version that had no unread ledger.

Commit a page before acknowledging it. After interruption, acknowledge a
matching saved cut without reinserting a message read in the meantime.
Retain up to 8,192 unread IDs. If the next page cannot fit, warn the user
and leave it pending in Core until space becomes available. Check at most
128 retained IDs per turn after history, recall, receipt or policy changes.
Reuse the same coalesced wake for continuation. Deletion, recall, expiry
and verified linked reads can remove evidence without opening a body.

Mark only incoming, readable rows of the resumed conversation while the
list is stationary. Require at least half of the row or half of the
viewport for a row taller than the viewport. A search, preview, alert,
page load or selection alone grants no read. Recheck membership in this
account's pending set before writing. Use private, monotone account
read receipts only with history sync enabled. With sync off, remove
only the local unread entry. No public receipt goes to the sender.
Measure encrypted rewrite cost and catch-up on a full ledger before release.

### Mute a group on this phone

In an active group, type `@` at a word boundary to suggest members by
display name. Use the existing member read with its limit of 256 bound
accounts. Fetch once for a trigger and filter locally as the prefix
changes. Skip the current account, unnamed entries, duplicates, addresses,
URLs and whole-message code. Never insert a raw account ID. A saved draft
alone cannot trigger a lookup. Keep the caret and candidates only in the
current editor and defer suggestions during IME composition.

Choosing a name replaces the trigger and typed prefix with `@name ` at
the caret, preserving subsequent text and the reply. Apply the existing
8 KiB UTF-8 draft limit. This action edits the draft without sending.
Names can coincide or change across devices. Each recipient still applies
its own mention rule when the message arrives.

An active member of a permanent group can change its alert policy from
the group menu. Store up to 4,096 muted group IDs with this account's
encrypted, device-local unread snapshot. The choice has no effect on
the other devices, delivery, the first unread position or read receipts.
Leave notification permission and the connection opt-in independent.

For each new group arrival, keep a single mention flag with the unread
ID. Use the [shared native matcher](../../crates/mesh-talk-app/src/mentions.rs)
with the local display name at reception. A whole-message code block
never counts. On upgrade, verify the old account, device, epoch and
bounds. Reopen the staged encrypted replacement before publishing it
atomically. Preserve the prior cut and all raw counts. Old IDs lack
mention evidence and never cause a retroactive alert.

Only explicit mentions in muted groups count toward the attention badge
or a live notification. Keep the raw unread count visible on the muted
row and inside the chat. Recheck mute state on the existing inbox wake,
retire suppressed hints, and discard a mention flag with its unread ID.
No separate content cache, scan of message bodies or timer is needed.

### Private message notifications

With Nearby connected, open **More → Message notifications** to opt in
for this connection. On Android 13 and later, request
[notification permission](https://developer.android.com/develop/ui/views/notifications/notification-permission)
only after confirmation. Denial or a disabled channel leaves conversation,
reception and unread counts available. Recheck access on resume and before
posting. Discard a late grant after cancellation or a change of session.

Snapshot the existing reception head on consent. If a page spans that
boundary, finish the older prefix first without announcing it. For later
pages, record only newly inserted eligible incoming IDs after committing
the unread ledger. Acknowledge the page before exposing hints to Android.
Keep up to 64 such IDs in memory per participant. Drop older hints at
capacity without changing unread state. Recheck group membership for a
new group alert. Skip protected content, history imports, temporary chats,
local sends and the open chat. Do not reconstruct hints from saved unread
rows, a recovered cut or a read on another device.

Post one replaceable, local-only
[notification](https://developer.android.com/develop/ui/views/notifications/build-notification)
with generic text, secret lock-screen visibility and a one-minute OS
timeout. Each replacement gets one random, single-use tap token with the
same lifetime. Resolve it in memory only after unlocking the same session.
Open a single contributing chat only if its hint is still unread, the contact
is visible or group membership is active, and the current screen can safely
change. Ambiguous, stale and expired tokens cannot select a chat. Preserve
an active operation or unsaved group draft. Tapping alone never marks read.
Clear the summary on the last contributing read, opt-out, disconnect, network
change, profile retirement or cold launch. Rotation alone retains consent.

### Stay online in the background

Normal notifications end with the foreground connection. While connected,
turn on message notifications and separately choose **Stay online in the
background**. Explain the battery cost, retained unlocked participant and
network scope before the user opts in. The resumed activity starts one
private [remote messaging service](https://developer.android.com/develop/background-work/services/fgs/service-types#remote-messaging).
Only a matching request promoted with a visible ongoing notification can keep
the session active. **Stop and lock** retires the participant. Turning off
background messaging while using the app restores the normal lock policy.
No service starts on boot or from an alert. A process restart requires sign-in.

Home and screen off cover ordinary conversations. Keep the same Rust session,
encrypted store lease, participant and Wi-Fi observer. A covered screen consumes
the usual conflated reception signal, acknowledges bounded pages through the
same unread ledger and projects eligible alerts and call signals. Skip contact
and draft previews, open timelines, appearance reads and visible-read actions.
No second cursor, periodic scan, separate inbox queue or wake lock is added.
An incoming offer can post a local, private, 30-second call notice. Retire it
on selection elsewhere, cancellation, hangup, timeout, network loss, unlock
or lock. Keep microphone, camera and media startup behind foreground acceptance.
Sensitive editors, pickers and active media still lock on leave.
An explicitly [shared screen](#share-an-app-or-screen-during-a-video-call)
may keep a visible call window, with no exception to a background stop.

Reconcile account access and check the current password before any required
authenticator or recovery code. Discard results after another departure,
service loss, lock or profile change. Neither notification grants nor taps
unlock a session. Never store credentials for background use. A Wi-Fi loss
releases multicast and disconnects. With continuing explicit consent, a new
eligible Wi-Fi link can reconnect locally with a fresh alert cut. Drop old
destinations, routed discovery and office access on each link change. Stopping
Nearby, losing required grants, removing the task or retiring the session ends
the lease. Test device-specific delivery and energy use separately.

## LAN discovery and delivery

Keep the [existing discovery protocol](../ARCHITECTURE.md#4-networking--delivery-discovery-node-postoffice)
and [port rules](../network-design-reference.md#managed-discovery-ports).
The usual LAN discovery address is **224.0.0.167 UDP 47474**. An installation
using a different discovery port needs a matching configuration.

1. For ordinary chat, choose eligible interfaces after unlock and permission.
   Bind the TCP listener and obtain its actual port. Load visibility and contact policy before starting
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

On **Nearby**, select **Discover across networks** on both devices and
allow discovery for this connection. A visible phone can now respond
outside its physical LAN. Enter one numeric IP, optionally with a UDP
discovery port. IPv6 with a port uses brackets. The default port is 47474.
The [Android adapter](../../crates/mesh-talk-mobile-ffi/src/routed.rs) sends
one standard identity-free query through the running participant. Only a
verified announcement can create a roster entry. Check the peer identity
before sending. A successful query alone confirms no reachability.

The phone starts in physical LAN mode. A disconnect, lock, Wi-Fi interface
or address change resets the discovery scope. An old queued request cannot
follow a new network. Keep addresses in the open dialog only. The phone
performs no DNS or VPN inventory lookup, range scan or periodic address
retry. Turning off routed discovery limits new public discovery. Existing
authorized contact routes follow Core policy.

Keep discovery through an office independent
of permission to send or receive through it. Native enrollment and sibling
sync require a reachable, authenticated device path even if a post office
can deliver messages between accounts.

### Use a post office

In **Nearby → Post offices**, opt in for the current connection and
select send, receive and directory discovery independently. Every grant
starts off. Directory discovery shares public presence with eligible
offices and remains subject to visibility. Discovery alone never changes
mailbox permissions. Loading this panel reads up to 24 recent signed
office identities once. Reopen it for a new snapshot. An empty list leaves
direct LAN chat available. [Call setup](#set-up-calls-through-a-post-office)
has separate permissions for live invitations and credentials.

Use the existing delivery queue, opaque mailbox and participant-owned
receive workers. Add no relay listener, timer, vendor endpoint or
background service to the phone. Stop admissions under Core policy when
the user turns off a direction. Reset the grants on disconnect or a
Wi-Fi change. For private outgoing messages, query custody in one batch
over the displayed window. Only recipient evidence can show **Delivered**.
A successful relay write can show **At post office** during the live session.

Before automatic private history recovery, [compare the contact device](../features/peer-trust.md#private-verification)
through another trusted channel. List at most 32 current certified devices
for the selected account. Recheck both the certificate and the expected
previous verification at commit. Install the new grant only after a
successful local write. A device replacement, newly linked sibling or
directory introduction cannot move the pin. Withdrawal can run offline.

The phone stores one encrypted snapshot per local profile and account,
capped at 4 MiB, outside portable sync. Use the shared verification schema
and the existing per-contact observation limit. Reload it before the
participant starts. Missing state grants nothing. Preserve unreadable
records and disable automatic private pulls while retaining access to
local history. Repeated inbox reads perform no verification writes.

### Start Nearby after sign-in

Discovery starts manually on a new installation or upgrade. With Nearby
active, open the main menu and choose **Start Nearby after sign-in** to
enable it for this account on this phone. The choice applies to any
eligible Wi-Fi while unlocked. It never grants routed discovery, post-office
access, message notifications or a visibility change. Turn it off from the
same menu, including while offline. **Disconnect** stops discovery until
the next sign-in or manual start.

The [Android preference](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/DiscoveryConsent.kt)
belongs to the installation. After successful authentication the serial
phone dispatcher checks one device slot in [no-backup storage](https://developer.android.com/identity/data/autobackup).
Its 32-byte marker identifies the exact account and device. It contains
no login, credentials, route or network name. A missing, damaged or
mismatched marker cannot enable discovery. Publish a confirmed change
with one same-directory replacement and check the result before updating
the switch. The marker and its single staging path stay outside account
sync, portable archives and WebView storage. Reset an unreadable choice
from the menu without blocking offline sign-in.

Only a successful sign-in creates a one-shot start request. The foreground
activity supplies the current permission state. Consume the request once,
including on denial. Never request a permission from this automatic path.
A pause defers an unconsumed request. A manual start, disconnect, lock or
user switch retires it. Reuse the existing Wi-Fi callback and participant,
with no observer or timer for the preference.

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

The prototype's [mobile profile owner](../../crates/mesh-talk-mobile-ffi/src/profile.rs)
stages a fresh profile in Android's no-backup directory, then publishes the
completed directory. An unlock loads both existing keys under the exclusive
profile lease. Only an explicit discovery request on Wi-Fi attaches a
[native participant](../../crates/mesh-talk-core/src/node/participant_runtime.rs).
Desktop and Android use `launch_with_account_access` for one private sign-in
worker per participant. The existing accept loop owns history reconciliation.
Both stop on disconnect. The participant drains its producers and closes the
writer before reopening offline. Lock also drops the in-memory credential.
The desktop and phone share Core's encrypted `NameDirectory` implementation.
Record verified device names while nearby. Use the last known account name
offline without granting a route or indicating current presence.
The default is immediate lock. Only [background messaging](#stay-online-in-the-background)
can retain a covered online session. The optional
[quick return](#return-to-a-chat-before-lock) suspends LAN activity too.
[Resuming discovery](#start-nearby-after-sign-in) requires device consent
and current OS permission.

The foreground Activity distinguishes the first
[leave hint](https://developer.android.com/reference/android/app/Activity#onUserLeaveHint())
while entering its own runtime permission window from Home. End that
exception on pause, result or failure to launch. It never covers document
pickers, another leave hint or a background stop. A permission grant
does not unlock an account or authorize work for a replacement screen.

| Transition | Work and completion |
| --- | --- |
| Locked to unlocked | Acquire the profile lease and verify the local user and device. Read indexed summaries and the selected chat's first page. Allow offline use if network setup fails. |
| Foreground with permission | Install one authorized participant for the current session. Subscribe before reading the initial network inventory. Reconcile durable work once. |
| Rotation or navigation | Replace the screen observer. Keep the participant, stable message IDs and profile. Ignore late results from the previous view. |
| Background or screen off | Protect the screen and apply the device's lock policy. On suspension stop discovery, release the multicast lock, unregister network callbacks and retire foreground transport work. Persist progress at commit time because Android can terminate the process without a final callback. |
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
can suspend network access even with background messaging. Preserve ordinary
foreground use if notification access is denied. Check delivery delay, power
cost and return to idle on physical phones before claiming screen-off reachability.

### Return to a chat before lock

With **Quick return for 30 seconds** enabled, anyone using the unlocked
phone can reopen the current chats during this interval. Explain this
before enabling it. Save one account- and device-bound choice in private
no-backup storage. A separate namespace protects the independent Nearby
choice. Read both once during sign-in on the existing I/O dispatcher.
Missing or unreadable consent always means immediate lock.

Only a user leave hint from an ordinary unlocked screen can start the
interval. Hide the conversation, release the multicast lock and disconnect
the participant. Keep the in-memory session and its profile lease. Skip
idle refreshes. Credential entry, device changes, file pickers, profile
edits, calls, incoming shares and temporary conversations require a fresh
sign-in. Locking manually, finishing the Activity or losing the process
always ends the interval. A stop alone cannot initiate or extend it.

The [return window](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/QuickReturn.kt)
owns one deadline and one [screen-off receiver](https://developer.android.com/reference/android/content/Intent#ACTION_SCREEN_OFF).
Release both on return or lock. Check the interactive state and keyguard at
entry, stop and resume. On a screen-off signal, lock. Android can delay a
callback, so recheck the original [elapsed time](https://developer.android.com/reference/android/os/SystemClock#elapsedRealtime())
including sleep before drawing the chat. Never render a retired session
while the Activity is catching up. A valid return refreshes the current
page. Restart Nearby only if previously active with automatic discovery
enabled and LAN permission still available. Keep other network grants off.

## Build the Rust library into the APK

For a local development build install a JDK (17 or 21), the Android SDK
with platform 36, build tools 35.0.0, platform tools, CMake 3.31.6 and NDK 28.2.13676358,
and the workspace Rust toolchain. Set `JAVA_HOME` and `ANDROID_HOME`.
The build host needs Cargo, Perl and Make for vendored native dependencies.
Run these commands from the repository root.

```sh
rustup target add aarch64-linux-android
cargo install cargo-ndk --version 4.1.2 --locked
cargo test --locked -p mesh-talk-app -p mesh-talk-mobile-ffi --lib
./android-native/gradlew -p android-native :app:testDebugUnitTest :app:assembleDebug
adb install -r android-native/app/build/outputs/apk/debug/app-debug.apk
```

The local artifact uses the debug signer, the internal application ID
`org.octopusgarage.meshtalk.internal`, Android 8.0 or later (API 26), target
36 and `arm64-v8a` only. On a fresh installation, [link an existing account](#join-an-existing-account)
or create one with a login name, nickname and password. To test two distinct
accounts, open **Nearby** and choose **Enable discovery** on both devices.
Select the other account and send a message. With default settings,
moving the app to the background locks it.
Unlock and enable discovery again, or [opt in to automatic startup](#start-nearby-after-sign-in).
Retain the same debug key for
reinstalls. Removing the app also removes its local profile.

The [Gradle tasks](../../android-native/app/build.gradle.kts) build the
participant with the regular KDF, generate Kotlin from that exact library
using locked UniFFI, then package the library and JNA.

For the optimized variant, retain the static ELF symbol table on the
intermediate mobile library only. UniFFI reads that table even when the
dynamic symbols remain available. Start each generation in an empty
variant directory and require the expected Kotlin source. Let the Android
Gradle plugin [strip the packaged library](https://developer.android.com/build/include-native-symbols).
The APK verifier checks the result. Other Cargo release targets keep the
workspace profile.

**SQLCipher on Android.** The bundled Android SQLite build normally forces
`SQLITE_TEMP_STORE=3`. This prevents the [encrypted query pager](../../crates/mesh-talk-core/src/storage/database/query_scratch.rs)
from spilling within its memory budget and makes profile opening fail.
Gradle selects `SQLITE_TEMP_STORE=2` for this target so Core can temporarily
select file storage for that pager. [MeshTalkApplication](../../android-native/app/src/main/java/org/octopusgarage/meshtalk/MeshTalkApplication.kt)
sets `SQLITE_TMPDIR` to the private cache directory before the first
connection. Keep the profile and its keys under no-backup storage. Verify
the packaged library with the [device test](../requirements/android-client-readiness.md#repeatable-development-checks)
after changing dependencies or build flags.

### Verify an internal build

The optimized `release` variant also uses the internal ID, development
version and version code 1. Keep it on a separate test device or use the
same internal signing identity for successive optimized builds. It cannot
replace a debug install signed with another key. Do not uninstall a
populated device to work around a rejected upgrade.

Provide `MESH_TALK_ANDROID_KEYSTORE` as the absolute path to a keystore
outside the checkout. Inject `MESH_TALK_ANDROID_STORE_PASSWORD`,
`MESH_TALK_ANDROID_KEY_ALIAS` and `MESH_TALK_ANDROID_KEY_PASSWORD` into
the signing process environment. Keep these out of command arguments,
Gradle properties and build reports. Missing inputs stop the release
build before native compilation. Cargo receives only its existing
environment allowlist. Debug builds need none of these settings.

Run the [APK verifier](../../android-native/verify_apk.py) with Python
3.11 or later on macOS or Linux. For the first install, supply the
expected certificate SHA-256 in hex from the trusted signing identity.
For upgrades, use a previously verified APK of the same variant.
Never derive the expected signer from the candidate itself.

```sh
./android-native/gradlew -p android-native --no-daemon :app:assembleRelease
python3 android-native/verify_apk.py android-native/app/build/outputs/apk/release/app-release.apk \
  --variant release --signer-sha256 "$TRUSTED_ANDROID_CERT_SHA256"
python3 android-native/verify_apk.py android-native/app/build/outputs/apk/debug/app-debug.apk \
  --variant debug --upgrade-from "$PREVIOUS_DEBUG_APK"
```

The verifier runs the SDK [signature](https://developer.android.com/tools/apksigner)
and [ZIP alignment](https://developer.android.com/tools/zipalign) checks.
It checks the packaged manifest and inspects every native library with
the pinned NDK. Use its checksum to identify the exact file in the
[installation tests](../requirements/android-client-readiness.md#packaging-gate).
Equal version codes are intentional for internal upgrades.

### Distribution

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

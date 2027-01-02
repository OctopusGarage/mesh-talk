# Android client readiness

Evaluate the [native Android client](../architecture/android-client-design.md)
against the same account and conversation outcomes as desktop. The internal
APK supports native account linking and independent LAN chat. A user-facing release also
requires [native account acceptance](#native-account-acceptance), the
[port checklist](#port-checklist) and [packaging](#packaging-gate).
The [browser acceptance matrix](mobile-architecture-decisions.md#acceptance-matrix)
applies only to the paired PWA. All Android release gates remain open.

## Repeatable development checks

- Run `cargo test --locked -p mesh-talk-app -p mesh-talk-mobile-ffi --lib`
  for native enrollment, code reuse, cancellation, credential rotation,
  second-factor recovery, profile migration, user switching, interrupted
  account adoption, alias collisions, device continuity, five sync choices,
  device activity, offline sign-in, signed profile edits, appearance
  reconciliation, private notes and draft conflicts. Include
  `tests::linking::personal::` for two live participants with separate stores.
  Include `tests::security::` for the editor lifetime and recovery.
  `device_unlock_rechecks_the_local_login_and_never_replaces_a_second_factor`
  must reject a stale binding without spending a valid recovery code. Run the
  desktop `device_enrollment::tests::`, `account_security::tests::` and
  `shared_account_login::tests::` filters against the shared workflow.
  The loopback test supplies signed peer announcements directly and relaxes
  the physical-interface filter only for its two local participants. It
  exercises encrypted TCP delivery independently of multicast and Wi-Fi.
- Run `tests::submissions::` for lost completion, reply preservation,
  changed payload rejection, repeated text and an independent new draft.
  Run `tests::paging::` with 137 drafts and 201 messages and
  `tests::linking::personal::offline_send` across restart and reconnect.
  Check that the original request and recipient confirmation agree. Run
  `node::search::tests::search_context_rejects_recall_and_expiry` to check
  that a recall remains navigable without restoring its text and an expired
  row cannot be searched. Check the same visibility filter before counting.
- Run `conversation_retries_replies_and_reopen`,
  `saved_unread_cut_recovers_before_ack_and_honors_a_linked_read` and
  `selected_deleted_body_advances_without_replaying_payload` for exact
  incoming IDs, opt-out, encrypted progress, interrupted ACK and deletion.
- Run `reactions_and_recalls_follow_the_exact_live_conversation_without_changing_the_draft`
  with signed loopback peers. Check add, remove, unauthorized recall,
  sender recall, tombstone persistence and the surviving draft. Exercise
  `account_controls_commit_before_the_participant_flush_and_recheck_authority`
  for local commit and revoked authority without a running transport.
  Run `offline_self_reaction_and_recall_leave_independent_copies_alone`
  to verify a local saved copy and a later draft survive. On a phone,
  add and remove a reaction, check the count on a second device, cancel
  recall, then confirm. The other device must retain a redacted navigation
  target with the original body excluded from quotes and search. Repeat
  with Wi-Fi disabled, then reconnect and compare both views.
- Run `clear_local_history`, `TimelineTest` and
  `protectedDraftReopensAndSendsOnceWithoutAnOrdinaryPreview`. Reopen
  a cleared profile and verify search, attachments, drafts and favorites.
  Enter Message Yourself from the inbox on an isolated Android profile
  with a protected photo and an unsent draft. Open account details from
  the toolbar and check both Linked devices and Clear history. Cancel
  once, then confirm. Only the draft should remain after reopening.
  Keep a group open on a second device, cancel clearing once, then change
  the tail during confirmation. Require another confirmation. Verify
  that only the first device loses its history and both receive new text.
  Test lock during cleanup and reopening after an interrupted write.
- Run `phone_retention`, `HistorySettingsTest`, `TimelineTest` and
  `privateAppearanceAndProfileSurviveLockWithNoNetwork`. Check the
  disabled default, stale edits, failed storage, unlock and a longer
  window after expiry. Exercise a late arrival, a clock rollback and
  background return with a cleanup due. Check the second device keeps
  its own history. Confirm that a local policy adds no timer badge.
- Run `personal_permissions_recheck_identity_and_survive_offline_without_spending_history`,
  Core's `personal_admission_` selectors and `PersonalPermissionsTest`.
  Check unconditional block precedence for two devices of the same
  sender, direct and relayed traffic, stale edits, offline revocation,
  failed first initialization, unlock and the existing history. Verify
  an incoming call and file offer on both sides of the policy change.
- Run `contact_visibility_` and `TimelineTest`. Hide a contact on one
  phone, receive another message, check both lists, search and alerts,
  then unhide. Verify a draft after lock, a corrupt local policy,
  a stale history confirmation and the second page of hidden contacts.
  Delete with and without cleanup across linked devices. Check discovery,
  an incoming message, explicit reopening and the other account's history.
  Repeat with a disconnected sibling and a pending send.
- Run `tests::contacts::`, `contact::tests::`, `favorites::batch_tests::` and
  `contact_edits_follow_explicit_sibling_consent_without_history`.
  Run `a_contact_card_uses_signed_profile_fields`. Verify the published
  photo, bio and name separately from a private nickname and check a
  stale result after a lock. Pin a later-page contact, change its
  nickname offline and restart. Run `SearchChatsTest`. Look up a nearby
  account before the first chat, a later-page draft by account ID, a
  nickname and a public name. Verify the draft body cannot match. Change
  search mode, hide the account and repeat. Check that selecting a
  message result still jumps to its exact target.
  Verify the original identity remains visible, the saved pin stays below
  Message Yourself and no draft-only recipient gains a route. Enable
  Contacts on both devices while History stays off. Check an edit and a
  clear in each direction and a stale editor after a sibling update.
- Run `tests::favorites::` for exact and grouped capture, retry, offline search
  after restart, per-message notes, stale editor rejection and removal.
  Exercise the same operations in
  `offlinePagesResolveTheOriginalMessageWithoutReplacingTheDraft`.
- Run `tests::forwarding::` and `ForwardingTest`. Select out of order,
  forward offline, retry the same operation across restart and compare
  the two new IDs and the original draft. Try a foreign account, a
  draft-only recipient and a recalled message. In the Android binding
  fixture, verify an accepted retry without a duplicate. On a phone,
  change tabs after paging, inspect the full destination identity, cancel,
  repeat and confirm. Change membership during confirmation. Check
  partial results and independent receipt on the selected account.
  For a merged record, require one accepted ID, transcript order across
  pages, retry without duplication and a conflict on a mode change.
  Confirm the record survives an original recall, cannot be opened under
  a different conversation and closes when its own card disappears.
- Run `tests::linking::groups::` with separate stores and signed loopback
  announcements. Verify invitation consent, duplicate and foreign operation
  IDs, replies, unread counts, group-only search, recall, offline replay, a later draft and owner actions from
  a linked device. Verify cancellation and unavailable invitation targets
  leave no group. Run `search_context_channel_uses_canonical_exact_identity`
  for redaction, exact navigation and cross-group isolation. Include
  `GroupViewTest` for permission loss and pending operation states.
  Keep history assistance off at both ends. Require a received invitation,
  acceptance observed by the owner, a readable reply and a remote recall.
  Check that a search alone preserves the count, that a visible read
  clears only the group receipt and that a recalled match disappears.
  Verify `paused_group_assistance_reports_authorized_have_without_offering_payloads`
  for authorized inventory, excluded bodies and outsider isolation.
- Run `group_metadata_uses_owner`, Core's `node::group_metadata::tests::`,
  `current_group_metadata_crosses_real_tcp_after_owner_goes_offline`,
  `GroupMetadataTest`, `GroupViewTest` and
  `privateAppearanceAndProfileSurviveLockWithNoNetwork`. Publish and
  remove the photo and announcement independently. Test a member, a
  stale owner, a changed field during preview, a picker returning after
  account switch and a delayed key. Check that previous entries never
  show superseded content and a cleared revision survives reopening.
- Run `muting_preserves_group_unread_and_only_alerts_for_explicit_mentions`,
  `chat::unread::snapshot::tests::`, the shared `mentions::tests::` and
  desktop `events::notification_policy_tests::`. Distinguish ordinary
  messages, whole-message code and explicit mentions. Verify the raw
  count after muting, after restart and after marking just the mention
  visible. Interrupt upgrade and test a different account, device,
  credential and epoch. On a phone confirm the muted badge, generic
  notification, no replay after unmuting and no change on a sibling.
- Run `tests::linking::temporary::`, `temporary_chat_rules_and_terminal_cleanup`,
  `GroupViewTest` and `TemporaryRuleTest`. Compare both devices' deadlines
  before accepting, then send text and end the chat. Reopen offline to
  check the terminal marker. On a phone, exercise all three lifetime modes,
  switch time zones, cancel the picker and leave a stale confirmation open
  through expiry. Confirm the temporary draft never becomes an account
  document. Verify no extra timer survives a closed directory.
- Run `lostDeviceStepsUseTheDesktopCommandInEachLanguage` when either host
  renames its recovery controls. Open **Lost a device?** before accepting
  an invitation, before creating a linking code and during account change.
  Closing the explanation must leave the account, selection and sync choices
  unchanged. Exercise the actual re-key on a trusted desktop and a trusted
  phone with disposable accounts. Run `AccountRekeyTest`,
  `interrupted_rekey_follows_the_keystore_and_never_admits_the_old_device_slot`,
  `local_rekey_requires_the_right_editor_and_current_factor_then_retires_the_old_account`,
  `participant_rekey_reopens_same_device_with_exact_next_account` and
  `security_rekey_does_not_publish_linking_account_continuity`.
- Run `./android-native/gradlew -p android-native :app:testDebugUnitTest` for
  login form transitions, account and authorizing device confirmation, UTF-8
  limits, retries, edits, paging, disappearing anchors, changing reply targets
  and translations. Match the desktop locale list and all format arguments.
  Switch the app language on a phone. Check wrapping at large font sizes,
  spoken labels and messages containing user-provided names. Use
  `:app:connectedDebugAndroidTest` on an isolated ARM64 Android test device for
  library loading, canceled enrollment, account creation, switching, encrypted draft
  recovery, offline device renaming, sync settings, image conversion,
  profile and appearance persistence and invalid credentials. The authenticator
  fixture derives a code from the displayed manual key and checks enrollment,
  lock, sign-in, recovery-code use, disable and another offline sign-in.
  `DeviceCredentialTest` covers foreign slots, damaged or oversized envelopes
  and interrupted publication. `NativeProfileTest` exercises bound sign-in
  through the packaged native library. Neither proves a real sensor works.
  The binding test uses its own temporary directory under app-private storage.
- Follow the [APK build and install steps](../architecture/android-client-design.md#build-the-rust-library-into-the-apk)
  for UI and network checks. Preserve the signed candidate and record build
  type, ABI, OS, device models and router isolation policy with field evidence.
- For a phone-to-phone check, upgrade a populated internal APK in place.
  Use a fresh second installation on the same Wi-Fi. Cancel one scan, retry
  and compare the account and device IDs before entering a fresh code. Verify
  both device lists, shut down the source and restart the second app offline.
  Sign in again and compare all three IDs. A shared emulator network can
  exercise this flow. Physical Wi-Fi and desktop interoperability still need
  the checks below.
- On one phone, create two local users with the same nickname. Save a
  different draft for the same peer under each user. Switch twice and
  restart. Verify each user's ID, draft and private notes. Repeat by adding
  a linked account to a password-only installation. Test a duplicate login,
  a canceled scan and an expired code. The original user must still unlock.
- In **Linked devices**, change the five categories offline and rename the
  phone. Reopen and compare both local users. Verify a failed password with
  full sync selected changes no settings. Issue a code, check that editing
  is disabled, then cancel. Join with history off and verify that subsequent
  sign-ins respect this choice. Check access, content and file progress
  separately. Disconnect and confirm that last-seen information never
  grants presence. Check that idle status updates leave a closed device
  screen and the message list untouched.

## Pick the smallest useful port

Start with an internal ARM64 APK. Use two physical phones with fresh profiles
and distinct accounts, an existing desktop with a third account and a router
with client isolation disabled. Disconnect the router from the internet,
disable cellular fallback and stop all post offices. Keep each peer's original
account and device identity for comparison across restarts.

| Gate | Exercise | Required observation |
| --- | --- | --- |
| Embedded runtime | Load the optimized native library, create a profile, save a draft and kill the process. Reopen offline, then try an invalid credential. | The same device restores the draft. A failed unlock exposes no protected data and creates no replacement account. |
| Phone to phone | Turn off the desktop. Start the phones in both orders. Discover by signed multicast, send unique text and reply from the normal conversation. | Verify both bodies, ordering, one visible copy per endpoint and recipient confirmation. Record that the direct path worked without a gateway, relay or manual address. |
| Desktop interoperability | Repeat with an independently built supported desktop. Switch the phone's Wi-Fi address, rejoin and send again. | The ordinary desktop conversation shows the same phone account. Both sides can initiate and reply without new enrollment or changes to desktop wire formats. |
| Recovery | Interrupt the sender after local acceptance and before the UI sees the result. Relaunch, retry, then deliberately send the same text as a new action. | The retry resolves to the original logical ID. The deliberate second send has a distinct ID. A stale session cannot commit into a different profile. |

## Native account acceptance

Run `PermissionTransitionTest` and verify on Android that a denied
microphone, local network or notification permission returns to the
requesting screen. Try an immediate denial, a system dialog, Home and
a fast return, and Home while the prompt is open. A permission prompt
alone cannot exempt a background stop from lock. Verify a stale grant
cannot restart work after lock.

Use a desktop and a fresh Android phone for Alice, plus an independent
device for Bob. Use a LAN with no internet, browser gateway or post office.
Record the account and device IDs before and after each transition using
test identities. Run both native hosts against the same account rules.

### One account on two active devices

1. Create Alice's account on the desktop. Exchange a message with Bob and
   save a note in Message Yourself. From the phone sign-in screen, choose
   [the existing account](../architecture/android-client-design.md#join-an-existing-account)
   and enter the desktop's code with history enabled. Verify the same account
   ID, distinct device IDs and no temporary account visible to Bob.
2. Sign in on both with Alice's shared credentials. Confirm her profile,
   prior conversation and note. Each device lists the other under Devices.
   Send to Bob from both devices and have Bob reply. Bob sees one Alice,
   one conversation and one copy per message. Take Bob offline for a further
   send. Alice's other device receives the sent copy without an incoming
   alert. Delivery stays pending until Bob reconnects and confirms receipt.
3. Shut down the desktop. Restart the phone, unlock offline and reopen the
   conversation. Connect to Bob directly, exchange replies and write a second
   note. Restart the desktop and reconnect. Both devices converge on the same
   retained messages and logical IDs without duplicate bubbles or re-enrollment.
4. Repeat with the phone creating the account and issuing the code to a
   fresh desktop, then to a second phone. Repeat the direct conversation
   with the original phone off. Each linked device must work independently.

### Account boundaries and recovery

| Exercise | Required observation |
| --- | --- |
| Try the right password on an unlinked install. Try a wrong, expired or reused code, a changed source identity and an incompatible source. | No access or silent downgrade. No existing local user changes. A new valid attempt can succeed. |
| Cancel, lock or kill the joining app during enrollment. Interrupt immediately before and after profile publication. | An abandoned attempt cannot publish into a later session. Reopen either a complete verified profile or the original state. Never create a second account on retry. |
| Link with history off and a second factor enabled. Change the shared credentials on the source and let access sync complete. | Enforce the current credentials and policy on both hosts. Old credentials fail after adoption. History stays off. Saved-login consent and storage keys remain local. |
| Change each [sync category](../architecture/android-client-design.md#what-follows-the-account) independently. Reconnect after a change during a page read. | Respect both devices' selections. Keep explicit opt-outs after restart. Resume missed eligible pages without overwriting profile, remarks or theme with blank defaults. |
| Add a login name to an old password-only profile without networking. Cancel during preparation and try a duplicate name. | Only a confirmed, verified envelope replaces password-only unlock. Keep the same account, device and messages. Never create a linking code. |
| On a phone with strong biometrics, opt in for one user, then cancel, rotate, lock, restart offline and try a second user. Test with two-step verification on. | Each use needs a new system prompt. Lock or cancellation grants no access. Always require a fresh second factor. Never offer the stored name or transfer consent between users or devices. |
| Add a fingerprint, change the signed login, interrupt a write and remove biometric sign-in. Repeat on an older or unsupported device. | Fail closed on an invalid key or stale binding. Password login and the encrypted profile remain available. Disable and enroll again without changing other users. Check that no credential appears in logs, preferences or backups. |
| Use a separate authenticator and a real document provider. Cancel the picker, switch users, deny the write and lock during setup. Try an expired code and a second attempt. | Never write an unrequested file. Only the selected file may contain the recovery codes. The manual key and codes disappear on exit. A canceled editor cannot activate a policy. |
| Enable on the first device. Leave history off on the second. Sign in with a recovery code there, then disable and reconnect. Interrupt a local change before publication. | Reconcile policy independently of history. A used code stays spent on that device. Retrying publication requires reauthentication and preserves newer signed credentials. No secret in status or logs. |
| Edit nickname, multiline bio and photo offline. Change the signed record on the other device with an editor still open. Test both orderings and reopen after a save. | Save all fields together. Show a reload action on conflict. Preserve the winning revision, login and private device label. Check public propagation to a separate contact. |
| Pick a rotated photo, a file over 8 MiB and a damaged image. Cancel, lock, change accounts and kill the app during selection. | Only accept the same device, account and revision. Check orientation, 256-pixel output, the 48 KiB publication limit and absence of source metadata. Preserve the previous photo on failure. |
| Change language and theme offline with appearance disabled. Enable it, restart, select Follow system and try a desktop-only pack. Switch users and check locked screens. | No blank publication or overwritten desktop theme. A newer supported edit arrives once. OS language, other users and sign-in stay independent. An unreadable preference snapshot leaves chat available. |
| Switch local users with an open chat and a pending invite. Separately, [change the account of one local user](../architecture/android-client-design.md#change-the-account-of-one-local-user). Try a duplicate name, a duplicate account and an incompatible security policy. | Clear stale UI, callbacks and notifications. Confirm both account IDs and the source device. A conflict preserves both users and their data. Success retains the same local user, device ID and five choices. |
| Interrupt a device account change on each side of the keystore write. Repeat with a password-only profile and a target requiring a second factor. | Recover the binding selected by the durable keystore. Require the new credentials and factor after replacement. No old-account draft or send can enter the new session. |
| Edit one draft concurrently. Send on the phone and edit on the desktop before acceptance. | Preserve both edits or report a conflict. Never clear a later revision or let the sibling submit an imported draft automatically. |
| Interrupt a send, restart both devices and retry inside and outside the request retention window. Read the reply on the other device. | Resolve the original request or require review if an expired request remains unresolved. Synchronize private read state separately from recipient confirmation. |
| Upgrade a populated single-profile APK with the same signer and package ID. Interrupt migration, then reopen and retry. | Preserve the account and device IDs, nickname, history, drafts and pending work. A missing login name requires an explicit choice. No automatic linking or data reset. |
| Review the [lost-device flow](../architecture/android-client-design.md#device-loss) with disposable accounts. Hide a device, then exercise re-keying on a trusted device. | Explain shared authority before pairing. Hiding a row leaves the device linked. Re-keying changes account identity, requires relinking and leaves previous copies on the lost device. |
| Disconnect Nearby, cancel a replacement and then complete one with two-step verification. Interrupt on both sides of the keystore write and reopen offline. | Keep the original login before replacement. Once committed, require the new password and a fresh factor. Preserve device ID and sync choices. Reject the old biometric slot. Verify no old login can open the new account and no automatic linking proof is sent. |

## Port checklist

Apply these checks to independent and linked profiles. Include Rust loopback
tests for protocol and recovery behavior, Kotlin binding tests for session
ownership and headless Android tests for UI transitions. Use physical devices
for the radio, power and process-lifetime results.

| Perturbation | Pass condition |
| --- | --- |
| Block multicast only, then isolate Wi-Fi clients completely. | Authorized unicast recovery works when permitted. With no route, a known recipient's accepted message stays pending and arrives once after reconnection. A cached name never proves presence. |
| Enable cellular alongside Wi-Fi without internet. Change DHCP lease, switch to a hotspot, then enable a VPN. | Observe the selected network and interface changes. Respect LAN scope, visibility and VPN policy. Old routes lose authority. No extra discovery worker survives. |
| Deny local network access, grant it, then revoke it during chat. | History and drafts remain available after unlock. LAN traffic stops on revocation. A later grant resumes discovery once with the same profile. |
| Lock the phone, rotate repeatedly, force process death and return offline. | No stale screen or alert consumes another user's work. Release multicast locks and callbacks. Restore committed drafts and catch up once after unlock and reconnect. |
| Invalidate the unlock key, interrupt a write or exhaust storage. | Preserve recoverable files. Report an actionable failure without claiming acceptance, recreating identities or silently resetting the session. |
| Submit to an eligible known contact while disconnected. Type a second message before the first send resolves. | Local acceptance survives restart. The second edit survives the first result. Reconnect and confirm one delivery. A refusal retains the draft. |
| Interrupt a staged send before admission. Replace the shared draft, reopen, retry twice and repeat with discard. Advance beyond the request window and repeat with a backward clock change. | Keep the replacement draft, even for identical text. Only the original phone may retry the exact request. A missing receipt after the safe window requires manual review. |
| Populate more than 128 accounts and more than 160 messages in a conversation. Load older pages during synchronization. | Reach every eligible row without gaps or duplicates. Preserve ordering, unread counts and scroll position. Moving a contact off the visible page never blocks an otherwise eligible send. |
| Jump from a reply to a previous page while typing. Recall the boundary message, expire another target and repeat after relaunch. | Show the exact message, a redacted tombstone or an unavailable notice. Keep the current draft, allow navigation in both directions and return to the live tail. |
| Receive while scrolled up. Search, switch apps, rotate and return. Read only the middle of a burst on a linked phone, then disable history sync. Repeat at 8,192 pending rows. | Only stable visible messages are read. An imported read affects the matching account and ID. Disabled sync keeps new reads local. A full ledger keeps the next reception page pending and resumes after reads free room. |
| Search offline across a page boundary, including Message Yourself. Use 201 matches, protected text, a recalled result and an identical message in another chat. | Show the search range and truncation, navigate only visible matches in this chat, recheck the exact target after recall and keep the composer unchanged. Closing search, locking and switching users discard the query. |
| Run `SearchWindowTest` and search all chats across account and group pages. Open a result, hide or expire it and repeat before the next paint. | Search history only, group by conversation and jump to the correct logical ID. Exclude invitations, unresolved access and temporary groups. Preserve drafts and unread counts during search. A stale result never substitutes a neighboring row. A due message disappears even if the reload stalls. |
| Flag text and files in self chat, private chats and groups. Lock and reopen offline, follow a flag, mark done and undo. Clear history or lose access, then try jumping and completing. | Open only the exact readable message. Never sync the marker. Redact missing sources and allow completion without restoring content. Check paging, duplicate flags, retry and the final five-second undo with `tests::follow_ups` and `FollowUpDeviceTest`. |
| Save a ready attachment, clear chat history, lock, reopen and export it from Favorites. Remove or change the saved version during the document picker. | Preserve the original bytes independently of chat retention. Cancel stale exports before touching the destination. Run `favorite_files_outlive_local_history_and_recheck_the_exact_selection` and `FavoriteAttachmentDeviceTest`. |
| Save an eligible message, search Favorites offline and edit the same snapshot on a sibling before removing it here. | Recheck the exact eligible source and reject a stale change. Preserve per-message notes, hide expired bodies, and leave original messages untouched by removal. |
| Select messages out of order. Let one expire before saving. Reselect and save twice, then add, edit and clear a note on one message. | Reject an incomplete selection. Save one snapshot in transcript order. Keep other notes and the chat draft unchanged. |
| Delete one of two identical messages on this phone. Retry with another account, reopen, then rejoin the original sibling. | Only the selected logical message disappears here. Search and unread counts catch up. Favorites, other drafts and the sibling's copy remain. No recall or read receipt is sent for the deletion. |

### Protected messages

Run `protected_composer_retains_mode_and_receipt_on_a_failed_send`,
`protected_group_text_cannot_be_downgraded_on_replay`, `ComposerTest` and
`NativeProfileTest.protectedDraftReopensAndSendsOnceWithoutAnOrdinaryPreview`.
Open a protected draft from a sibling. Change the reply and select a
timer. Confirm that the chosen protection survives typing and restart.
Reject the submission, then retry the same ID with a different policy.
Preserve the draft on refusal, keep the preview concealed and reset the
mode only on acceptance. Repeat with Message Yourself and a group.

Run `protected_rows_require_fresh_proof_for_the_exact_message_and_never_fill_a_preview`,
`ProtectedMessagesTest` and the isolated editor fixture below. Check a
[protected message](../architecture/android-client-design.md#view-a-protected-message)
from desktop on the sender's phone and another account. Use text, a
protected inline image, a timed message, a wrong password and a second
view. Check that history, search, quotes, ordinary file access, copy and
Favorites never receive the body. Recall or expire the row during the
prompt. Check manual hiding, 30-second concealment, Home, rotation,
locking and switching accounts. A late result cannot reopen the dialog.
Use a real phone to qualify the system keyboard and task switcher.

### Timed text

Run `text_expiry`, `chat::submissions::tests`, `tests::submissions` and
`ComposerTest`. The isolated editor fixture below also checks that a
failed timer read disables sending, retry loads the choice, and selecting
five minutes leaves the input intact until Send.

| Exercise | Required evidence |
| --- | --- |
| Set each [text lifetime](../architecture/android-client-design.md#set-a-timer-for-text-messages) in a private chat and a permanent group. Switch users and reopen offline. | Restore only this account and device's choices. No timer control appears for Message Yourself or a temporary chat. Reject a damaged settings file without sending. |
| Submit offline. Change the choice, restart and retry the original action. Change the deadline under the same ID. | Preserve the original expiry and the next draft. Reject a different deadline. Show one message on the receiving device. An expired action offers no retry or body. No copied text, tick loop or idle preference reads. |
| Open an older encrypted pending send after an interrupted upgrade. Try the wrong device and password. | Old requests retain the body, ID, reply, preparation time and draft revision with no deadline. Failed validation leaves the original bytes intact. |

### Group conversations

Run `GroupViewTest` and
`group_metadata_uses_owner_revisions_and_keeps_removal_after_unlock`.
Clear the cover offline, lock immediately and reopen with discovery off.
The directory must hide an unresolved name. Opening the group must recover
the current role and both independent removal records. Check that leaving
the chat stops preparation and that an old editor cannot republish its text.

Run `GroupMentionsTest` and, on a dedicated API 33+ emulator, pass
`-e editorFixture isolated -e class org.octopusgarage.meshtalk.ChatEditorDeviceTest`
to the instrumentation runner. Verify a saved draft starts with no roster
read, several characters after one trigger use one lookup and picking a
name preserves the reply without sending. Test cursor movement and a
composing IME on a phone. Check the recipient's attention separately
using [the group notification rules](../architecture/android-client-design.md#mute-a-group-on-this-phone).

| Exercise | Required evidence |
| --- | --- |
| Invite two devices signed into the same account, then accept on one. | Show one member account. A linked phone sees the same role and can submit through its authorized sibling. An unaccepted invitation reveals no messages. |
| Start creation with an unavailable account. Cancel during verification, then lock and change users. | No partial group appears before admission. A late result cannot open a screen in the next session. Check committed creations in the original account before retrying. |
| Reply while disconnected, reopen, edit another draft, then reconnect. | Observe one logical operation, distinguish waiting from a committed result, and preserve the newer text. |
| React on one device and recall on another. Page across the recalled message and open a saved copy. | Resolve the same logical ID with no original text in the timeline or quote. Keep the independent Favorite. |
| Transfer ownership, remove a member or dissolve during catch-up. | Recheck account and group identity at confirmation. Old controls and stale drafts cannot authorize a new send. Retained history follows Core policy. |

### Lock on leave and quick return

Run `QuickReturnTest`, `DiscoveryConsentTest`, `PermissionTransitionTest`
and `PhoneModelSwitchTest` for the [return policy](../architecture/android-client-design.md#return-to-a-chat-before-lock).
Then exercise the Android lifecycle with a disposable profile.

1. Upgrade an existing installation. Home must require sign-in even on a
   fast return. Enable quick return. Leave a private conversation and
   return before 30 seconds. Preserve its device, draft and selected peer.
2. Start Nearby. Press Home and verify the network goes offline,
   including multicast lock release. Return with and without automatic
   discovery. Repeat after a manual disconnect or permission loss.
3. Repeat with a screen-off event, manual lock, security editor, file
   picker, incoming share, process death, and a delay of at least 30
   seconds. Require sign-in without displaying stale history. Test
   delayed callbacks and keyguard behavior on hardware.
4. Disable quick return, repeat the fast return and check a second local
   user. Check that another device and a restored profile do not inherit
   this option. No timer or screen receiver should remain after return.

### Clipboard and code

Exercise [text selection](../architecture/android-client-design.md#copy-messages-and-format-code)
with `tests::paging::copy_rechecks`, `tests::linking::groups::`,
`tests::linking::temporary::`, `ChatCodeTest`, `TimelineTest` and
`NativeProfileTest.offlinePagesResolveTheOriginalMessageWithoutReplacingTheDraft`.

1. Use synthetic data. Long-press a message. Dismiss the picker and check
   that the previous clipboard is untouched. Confirm a reverse-order
   selection. Check chat order, exact whitespace and the sensitive flag.
   Check feedback below API 33 and on a current Android release.
2. Recall, erase or expire a selected row on another device where
   applicable. Repeat with lock, conversation change and membership loss
   before confirmation. No stale or partial selection may reach the
   clipboard. Verify that copying changes no unread count or shared draft.
3. Exchange whole-message code with desktop in both directions. Include
   indentation, embedded fences, non-ASCII input near the 8 KiB boundary
   and mixed prose. Check the exact body on copy, the reply on send and
   that disabling code formatting restores the draft.

### Discovery on sign-in

Run `DiscoveryConsentTest` and `PhoneModelSwitchTest` for the
[local preference](../architecture/android-client-design.md#start-nearby-after-sign-in).
Verify a missing marker does no write. Exercise wrong account, different
device, changed nickname, truncation, bad content, a failed replacement,
reset, permission refusal and sign-in while paused.

On a populated installation upgrade without opting in. Verify offline
sign-in, the existing draft and no automatic connection. Enable discovery,
opt in from the menu, disconnect and rotate. After signing in again,
require one active participant on eligible Wi-Fi. Check hidden mode
and confirm other connection grants stayed off. Disable the preference,
lock and sign in again. Repeat after process death. Check for zero
discovery workers while locked and compare sign-in time on hardware
with and without the preference.

### Sharing from Android

Run `tests::linking::sharing::`, `tests::linking::temporary::`,
`ShareReviewTest` and `IncomingShareDeviceTest` for
[system sharing](../architecture/android-client-design.md#receive-a-share-from-another-app).
Check the offline request, independent draft and exact retry after restart.
Keep a distinct pending send. Check foreign operation IDs, a real direct
recipient, a pending invitation, a joined group and a temporary chat.

1. Start a share with the app closed. Check that neither content nor
   destination appears before login. Cancel on the sign-in screen.
   Repeat while editing a draft. Verify the sending account and destination
   before confirming. Return to the draft and verify a single new message.
2. Send a second share during confirmation. Cancel, rotate, lock, switch
   users and reopen from history. No stale confirmation may submit.
3. Use a separate application with a document provider. Share one binary
   file with a caption. Check its name, size, original bytes and omitted
   caption. Remove the grant after metadata lookup, repeat with inconsistent
   clip data and try a local path. No failed request may read a private
   file, submit a replacement payload or overwrite another picker result.
4. Share multiple files through the system chooser. Check their order,
   recipient and individual results. Reject a duplicate URI, reordered
   clip, partial grant and 17 streams. Revoke a later grant while paused:
   the earlier receipt survives, the failed file is identified and a later
   slot requires explicit continuation.

### Personal files

Run the mobile Rust `tests::drive::` filter and the Android
`DriveDeviceTest`, `FolderDeviceTest`, `FileBatchDeviceTest` and
`FavoriteAttachmentDeviceTest`. Require a reviewed import that spans two
chunks, rejects a changed length, survives reopening and exports identical
bytes. Reject a second stream, a different session, a mismatched chat or
Drive destination and a stale revision. Reject a nonempty output, keep
its contents and complete a second export without reopening the page.
Drop a delayed picker result on another device. Discard incomplete trees
without creating their root. Keep a saved chat copy after history cleanup.

On hardware, test a local and a cloud document provider. Interrupt
reading, refuse partial or changing metadata and simulate low disk space.
Check 255 descendants, entry 256, depth 17 and the 128 MiB limit. Confirm
paging across 100 entries, search, moving into folders, restoring after
a conflict and confirmed permanent deletion. Measure provider latency,
return to idle and peak staging space independently of APK size.

### Sharing files

Run `tests::linking::drive::` for private, group and linked-account
grants. Run `node::drive::` and `postoffice::drive::` for original-lease
cancellation, direct authentication, revocation and pinned file length.
Run `DriveSharingDeviceTest` with `-e driveFixture isolated` on a test
Wi-Fi network with multicast loopback. Discover two temporary profiles,
grant one account, observe paused publishing, start serving, save a
multi-chunk file, revoke access and compare the local bytes after reopen.
Keep a rejected or canceled download out of the catalog. Repeat with a
desktop and a physical phone, including disconnect, weak Wi-Fi, lock,
the 128 MiB limit and idle power after serving stops.

### Attachment transfer

Run `transfer_pages_keep_exact_boundaries_and_exclude_protected_material`,
`SearchWindowTest` and `TransferBrowserDeviceTest` for the
[transfer list](../architecture/android-client-design.md#browse-file-transfers).
Open it with Wi-Fi off. Check a protected photo, 11 normal files and a text-only
gap. Verify the exclusive cursor, missing anchor, account to group transition
and the next page after invitations. Check the recipient waiting, declining
and approving a private file. Compare local availability with actual remote
progress and different responses from linked devices. Check a group file
without inferring delivery. Open, save, close and refresh a card. Verify
drafts and unread counts stay unchanged. Shorten local retention, then leave
the list open through its deadline. Lock or change profiles during a read.
An old selection must fail even when the original profile signs in again.

Run `ReceiveActionsTest`, `paused_receipt_survives_reopen_and_resumes_the_same_private_file`
and `playback_uses_committed_download_when_source_has_disconnected`. On two
devices pause a partially received file. After outstanding work settles,
check the saved part count and the sender's pending status. Lock, reopen
offline and enable automatic receipt. The same file must still show Resume.
Reconnect, resume, compare exported bytes and verify a single history entry.
Repeat with decline, insufficient space and a completed transfer. Confirm
that inline images, voice and outgoing files offer no receive controls.

Run `PhotoDraftTest` and `PhotoEditDeviceTest`. Select and capture a photo,
edit, undo, rotate and crop. Cancel and confirm no history entry. Apply a
cover and review the exact JPEG to send. Replace the original before
confirmation. Compare the received bytes, orientation, crop dimensions and
covered pixels. Check a protected send, lost grant, close and lock. Inspect
large photos and long labels at phone font scales.

Run `OcrLanguageTest` and `ImageTextDeviceTest` with data and Wi-Fi off.
Exercise each language on first use, a malformed image, mixed-language
text and a blank image. Confirm that the model directory is reclaimed,
changing cards or locking cannot show late results, and a timed or protected
photo offers no recognition action. Check model digests in the signed APK,
the ARM64 payload and the package size before and after model changes.

Run `ImageQrTest` and `ImageQrDeviceTest`. Open an ordinary image offline
and explicitly read a QR code. Verify UTF-8 text, reverse contrast, a blank
image and a QR code with a URL. No browser, pairing flow or clipboard write
should occur. Close, lock and change accounts during recognition. Verify
timed images, protected photos and stickers offer no recognition action.

Run `verified_ranges_do_not_move_exports_or_outlive_the_phone`,
`VideoPreviewTest` and `VideoPlaybackDeviceTest`. Open a camera MP4 and a
received WebM offline. Check play, pause, seek, resume, end, stop and replay
in portrait and landscape. Change audio focus, background the player,
lock during startup, navigate back during a seek and reopen a different
file. On a clip with keyframes 20 seconds apart, seek to 30 seconds while
paused. Resuming must advance from there without jumping to an earlier
keyframe. Audio, video, progress and the private stream must retire on exit. A renamed
file, invalid header or unsupported codec leaves save available. Verify
the [player limits](../architecture/android-client-design.md#play-a-received-video)
and confirm no external player launches and no public copy appears.

Run the mobile binding tests under `tests::attachments::`,
`tests::linking::personal::file_offer_can_be_declined` and
`tests::linking::groups::group_image_can_be_previewed`, plus the Android
`AttachmentTest` and `NativeProfileTest.attachmentBytesSurviveAnOfflineUploadAndVerifiedExport`.
Run `CameraCaptureTest` and `CameraCaptureDeviceTest`. Check that a
provider URI cannot address profile files or unrelated cache entries.
Exercise a device switch before the result arrives, then return to the
original device. The stale callback must leave the picker available.
Compare the bytes from an approved photo with its offline history entry.
On hardware, deny camera access, cancel capture and test an unavailable
camera. Take a JPEG and record a short MP4. Verify the lock on leaving
the app, explicit destination confirmation on return and no send before
confirmation. Switch profiles or end the process while the camera is
open. Compare **Only this time** with **While using the app**. If a grant
revocation terminates the process, check that the next launch removes
the orphaned file before a second capture. A stale result must never
open a review under another account.
Check an empty output, wrong format and oversized video, then verify
temporary files disappear and that file selection still works.

For stickers, run `StickerTest`, `sticker_cards_use_compatible_labels_and_only_verified_media`
and `sticker_media_crosses_a_live_private_route_without_an_installed_pack`.
Type and delete a label rapidly, then toggle sticker mode off and on.
Verify the first edit keeps every character and the new field starts empty.
Send a labelled photo from the phone, then v1 and v2 media from desktop
without installing the pack. Read the first ready transfer immediately,
before a durable copy is guaranteed. Check the fallback before download, the
thumbnail, quote, accessible label and safe save name. Run
`group_sticker_search_uses_the_visible_label_and_exact_received_id`.
Search by label and fallback before opening the image in a private chat,
Message Yourself and a group. Check duplicate matches, an uninstalled
pack, hidden contacts and local history clearing. Confirm a jump selects
the right message and search alone cannot accept a transfer. Compare the saved
bytes to the original. Try a provider-supplied reserved name, an invalid
label, a renamed file and 3 MiB plus one byte with unknown size. A protected
selection cannot become a sticker. Lock during a read, reopen a different
account and check for stale artwork. Measure peak memory while scrolling
and confirm that decoding ends after the last visible row leaves.

For playback, run `preview_checks_the_whole_animation_and_bounds_each_composited_frame`,
`sticker_playback_returns_only_composited_frames_for_a_complete_image` and
`StickerPlaybackDeviceTest`. Check color, timing and frame order on GIF,
APNG and animated WebP. Include a still, a broken final frame and an
over-budget sequence. Open a preview from chat and Favorites, stop midway
and replay. Verify that an old completion cannot cancel a new playback,
that locking drops frames and that export retains the original animation.

For personal stickers, run `tests::sticker_library`,
`linked_stickers_follow_appearance_independently_of_chat_history`,
`StickerLibraryDeviceTest`, `stickerOrigin.test.ts` and
`personalStickers.test.ts`. Save a received sticker twice, clear chat
history, lock and reopen the library. Tag the item, verify the destination,
resend and remove it. Check that stale previews, edits and sends fail.
Compare the four desktop origin vectors with the retained message and the
personal artwork. Disable both history and attachment sync to isolate a
linked appearance change, including deletion. Verify that disabled
appearance sync keeps local changes private until enabled.

Run `tests::sticker_packs`, `StickerPackDeviceTest` and the linked
sticker case above. Open [Cat Stickers](../../site/market/packs/cats.zip)
and [Google Noto](../../site/market/packs/google-noto.zip) from the system
picker offline. Confirm the name, version, count and whether the selected
ID would be replaced. Try a corrupt ZIP, change the provider file after
review, cancel validation and switch accounts while the picker is open.
Confirm the exact installed bytes on a linked device with attachment
and history sync disabled. Send a member, remove its pack on the other
device and verify that the stale selection cannot send again. Reopen the
message and any independent personal copy. Measure latency, cancellation,
peak memory and return to idle on representative devices.

For protected photos, run
`protected_image_staging_freezes_policy_and_never_falls_back_to_ordinary_media`,
`protected_group_image_uses_the_same_reveal_gate_as_private_media` and
`NativeProfileTest.protectedDraftReopensAndSendsOnceWithoutAnOrdinaryPreview`.
Select a protected mode, pick a photo, lock and return. Verify that
the same identity and mode reach confirmation. Try an unknown size,
16 MiB plus one byte and a renamed non-image. Confirm rejection without
an ordinary attachment. Open a valid image through the protected viewer
and confirm the text draft is unchanged.

For [voice messages](../architecture/android-client-design.md#record-and-play-voice-messages),
run `encrypted_voice_media_keeps_the_exact_card_and_the_unsubmitted_text`,
`VoiceNoteTest`, `VoiceAudioTest`, `PhoneModelSwitchTest` and the desktop
`voiceCaption.test.ts`. Check stale microphone grants, malformed audio,
cancelled playback, caption bounds and the unchanged text draft.
Check [the transfer limits](../architecture/android-client-design.md#send-and-save-attachments)
against actual phone document providers. Run `FileBatchTest` and
`FileBatchDeviceTest`. Include two different sources with the same display name,
a duplicated or revoked grant and an oversized selection. Change a file after
review, pause during a copy and continue from the next slot. Confirm each local
admission appears once, compare exported bytes and ensure cancellation leaves
later sources unopened. Check the picker return after a profile switch.

Run `FolderPlanTest`, `FolderDeviceTest`,
`folder_upload_preserves_the_desktop_archive_and_rejects_incomplete_trees`
and `an_android_folder_extracts_through_the_desktop_save_path_for_another_group_member`.
Choose a tree with nested files, an empty directory and a zero-byte entry.
Repeat with a completely empty root. Reject a loading listing or a partial
document even when its provider reports a length of zero.
Check the relative paths at review and after desktop extraction. Change or
remove a source between those steps. Exercise a missing grant, cancellation
during staging and insufficient space. Reject cyclic, oversized or incomplete
listings before copying. Verify there is no partial folder message or unsafe
filesystem write. Measure transient storage and cleanup after process death.

1. Send a photo and a document to a desktop, an active group and Message
   Yourself. Verify the destination after picker lock. Cancel and retry,
   then switch users during selection. No stale grant may send or save.
2. Decline a file, check that export fails and then accept it. Interrupt
   the source and restore connectivity. Compare bytes after saving and
   verify that previewing a rotated photo leaves the original intact. Forward
   it to Message Yourself and retry the same operation. Verify one exact copy.
3. Exercise unknown and incorrect sizes, an empty file, the 128 MiB limit
   and one byte more. Revoke access, exhaust space, cancel mid-copy and
   kill the process during staging. Check for a partial destination,
   retry from the original and confirm cleanup on authenticated reopen.
4. Measure provider latency, peak staging bytes, memory and frame times
   while copying. Verify that opening a large chat does not decode its
   images and that work stops after closing the selected card.

### Portable backup and recovery

Run `tests::recovery::` in the mobile binding, `ArchiveTransferTest` on the
JVM and `ArchiveDeviceTest` on Android. Run the desktop
`recovery::tests::offline_restore_publishes_verified_auth_and_new_device_together`.
Check the [single-file limits](../architecture/android-client-design.md#back-up-and-restore-a-phone).

1. Back up a named account with two-step verification. Reject an incorrect
   password or missing proof. Use a separate recovery key for each file.
   Test provider short reads, trailing bytes and a read denied after write.
2. Recover a desktop file on the phone and a phone file on desktop. Include
   an older unnamed account, a group, a Favorite, deleted text, a card
   without bytes and migration media. Verify the preview, account ID,
   new device ID, offline login and exact retained message identities.
3. Reject wrong keys, a truncated archive, an oversized file, duplicate
   names and a second copy of the same account. Preserve an unrelated
   local user and the original archive. Check cancellation before final
   publication and process death before and after the rename.
4. Exercise low space, a slow provider and a large file. Measure peak disk,
   memory, return to idle and provider verification. Confirm temporary
   plaintext is removed on reopen without entering an active operation's
   staging directory. Check no device credential or recovery key is restored.

### Phone experience

Run these checks with phone and desktop peers against the
[desktop and mobile design](../architecture/android-client-design.md#desktop-and-mobile-experience).

- **First use.** Give a new tester a fresh install on the test LAN. Observe
  whether they can find a peer, send a message, explain its status and reply
  without coaching, network configuration or a desktop pairing step. Repeat
  with someone who wants to use an existing account. They should find the
  correct flow without creating a new identity. Record where they need help.
- **Visual consistency.** Capture the same sample list, conversation, reply
  and pending, confirmed and failed sends on desktop and Android in light,
  dark and OLED themes. Compare hierarchy, surfaces, bubble direction and
  status meanings across hosts. Use a separate screenshot baseline per host
  to catch regressions in layout and clipping.
- **Touch and accessibility.** At widths of 320–400 dp, open two conversations
  with identical display names. Increase font size, open the keyboard,
  rotate and press Back. Verify one pane, touch targets within safe areas,
  screen reader labels and alternatives to hover. Check the draft, scroll
  anchor and unread state in each chat. Expand to a tablet layout, use the
  context menu and return to a narrow screen without losing the selected chat.
- **Responsiveness.** On the same physical phone and populated profile,
  repeat cold launch, warm resume, opening a chat, typing, scrolling and
  sending. Repeat while loading history and with an unreachable peer. Record
  sample count, display refresh rate, missed frames and p95 input-to-display
  latency for typing and the pending bubble. Check for lost input, jumps
  and duplicate bubbles. Establish a [baseline](../performance-requirements.md#qualifying-a-measurement)
  with the first optimized build before setting numerical limits.

Measure time to a usable list, peak memory and bytes read at cold start.
Compare idle CPU, wakeups, network traffic and battery on the same device
over equal intervals before, during and after chat. Record discovery latency,
local acceptance time and recipient confirmation separately. Repeat after a
network change and with a slow UI consumer. Verify the
[resource limits](../architecture/android-client-design.md#session-lifetime-and-resource-limits)
after work drains. Record remaining gaps alongside the measurements.

### Qualify extensions independently

Run each check when the corresponding [desktop capability](../architecture/android-client-design.md#product-boundary)
is exposed. Exercise denial, interruption and recovery without disabling
the direct LAN path. Keep unsupported content intact and label it accurately.

- **Routed chat.** Run `tests::routed::` and `routed::tests::` in the mobile
  binding. Cover the default refusal, hidden mode, scope reset, a signed
  response on a separate UDP port and an actual encrypted reply path.
  Put peers on separate subnets with an allowed route or
  VPN, no shared multicast and all offices off. Supply a reachable address,
  verify the peer and exchange replies directly. Remove the route, send to
  the known peer and confirm the message stays pending. Restore the route
  and verify one delivery. Repeat with an identity mismatch and require rejection.
  Change Wi-Fi and lock the phone while a query is queued. Require a new opt-in
  before a fresh public lookup and confirm the original address is gone.
- **Office client.** Run `tests::offices::` and
  `tests::linking::a_new_sibling_never_inherits` in the mobile adapter
  and `trust::tests::` in the shared app and desktop. Test receipt with
  a missing pin, an exact verified device and a second linked device.
  Check a stale comparison, removal offline, damage and restart. Verify
  that disconnecting Nearby or changing networks ends the session grants.
  Block direct peer traffic. Allow both peers to reach
  one authorized office with directory introductions disabled. Stop the
  known recipient, confirm encrypted custody, restart the office, then
  reconnect the recipient. Verify one copy and a separate recipient
  confirmation. Disable office use and verify that a new send stays
  pending while the direct path is blocked. Never host an office on the phone.
- **Conversation actions.** Verify search, Favorites, reply, forwarding,
  reaction and recall against the same retained conversation on both hosts.
  Apply the same access and expiration rules to both devices, including previews.
- **[Notifications](../architecture/android-client-design.md#private-message-notifications).**
  Run `alerts_start_at_consent_and_do_not_replay_unread_or_local_messages`,
  `unread_revalidation_keeps_channel_events_distinct_from_account_message_ids`,
  `MessageAlertsTest` and `MessageNotificationTest`. With unread work
  queued, opt in and receive a new private and group message. Require a
  single generic alert with no account, peer or content, even on the lock
  screen or a companion device. Opening the app alone must leave unread
  evidence intact. Check linked reads, repeated refresh, current chat,
  blocked channel, permission denial and a stale grant after switching
  users. Rotate, disconnect, lock, kill the process and relaunch. Confirm
  the old summary clears and no old alert is replayed. Check a fresh
  connection starts with alerts off.
- **[Background messaging](../architecture/android-client-design.md#stay-online-in-the-background).**
  Run `LiveMessagingTest`, `MessageNotificationTest` and
  `live_session_return_rechecks_credentials_and_never_reopens_a_retired_session`.
  Check default lock first. Enable alerts and independently start the service.
  Verify a single stoppable ongoing notice, then leave via Home and screen off.
  Send to the open chat and another group, check unread counts and answer a
  call on another device. Require no media before foreground acceptance.
  Exercise single, multiple, read, replaced and expired alerts. Fail a password,
  retry with a factor, interrupt verification and switch accounts. Disconnect
  Wi-Fi and reconnect, checking the multicast lease, a fresh reception cut
  and disabled routed and office access. Revoke access, stop from the notice,
  remove the task and kill the process. Require no restart or stale navigation.
  Record screen-off delays, battery cost and return to idle by device and OS.
- **Groups.** Join on one device and continue on the other. Verify one member
  per account, the same role and enforcement of membership loss during catch-up.
- **Files.** Share a test APK or log to Message Yourself in each direction.
  Stop the source after the card arrives. Verify the waiting state, resume
  and check the bytes after reconnect. Exercise cancellation and low space.
- **Voice messages.** On hardware, deny and grant the microphone, preview
  and discard a take, and record through the 60-second cutoff. Send with
  and without text in each direction. Check the original chat draft,
  offline queue, group membership, unsupported codecs, audio focus loss,
  lock and cancellation. Confirm the microphone indicator clears and no
  named plaintext recording or audio worker remains after close.

### Offline transcription

Run `SpeechSamplesTest`, `VoiceAudioTest` and `TranscriptionDeviceTest`.
Check weighted resampling across AAC frames, invalid audio, cancellation,
replacement and stale completion. For the explicit inference check, use
only a disposable internal app on an isolated phone. Place a synthetic
5.0–5.6 second mono 44.1 kHz AAC recording of “Hello world. This is a
test message. Please send me the meeting notes tomorrow morning.” in the
app cache as `synthetic-speech-test.m4a`. Disable networking and deny
microphone permission. Run
`TranscriptionDeviceTest.transcribesAnIsolatedRecordingWithoutMicrophonePermission`
with `-e speechFixture synthetic`. Require words near both ends, verify
caption round-trip, then remove the sample. Repeat the spoken sentence eleven times
in a single take of about 59 seconds. Use the same filename and
`-e speechFixture long` for
`TranscriptionDeviceTest.aCancelledLongTakeReleasesTheSameOfflineEngineForRetry`.
Run the isolated `ChatEditorDeviceTest` review case with a typed note.
Verify that applying a proposal changes the note once, only on confirmation.

On hardware, review a real recording with the spoken language set and
with automatic detection. Confirm that typing and cancellation preserve
the note and the separate message draft. Check playback, edit, discard,
retry, send with and without text, lock, account switch and the longest
take. Measure inference time and peak memory on each device class. Confirm
no additional microphone indicator, model worker or idle audio traffic.
Report low-memory refusals and retained memory after returning to idle
separately from the [APK size check](../updates.md#manual-package-size-budgets).

For sizing, the ARM64 internal debug APK grew from 103,666,830 to
138,302,158 bytes. The model accounts for 32,152,673 bytes and the
native payload grew by 2,445,080 bytes. Installed base APK allocation
grew from 101,172 to 134,984 KiB. On an isolated API 36 ARM64 emulator
the 59-second cancellation and retry fixture took 6.19 seconds in total.
The instrumented process reported an RSS high-water mark of 354,056 KiB.
This includes the test runtime. Release download size, device peak memory,
battery use and accuracy on real speech require separate measurements.

### Direct voice and video calls

Run `live_calls_bind_each_signal_to_the_verified_device_without_chat_history`,
`desktop_signal_shapes_distinguish_pickup_and_other_protocols`,
`CallSelectionTest` and the desktop `src/store/calls.test.ts`. Check that
an early empty ICE round cannot publish a useless description. Force a
busy sibling, a duplicate pickup, late answer, early hangup and fast redial.
Disconnect during dispatch. No signaling payload may enter chat history.

On an isolated ARM64 emulator with virtual cameras and test-only microphone
access, install the debug and instrumentation APKs. Grant both media
permissions to the test application for the duration of this check. Run
`am instrument -w -e mediaFixture isolated -e class org.octopusgarage.meshtalk.CallMediaDeviceTest org.octopusgarage.meshtalk.internal.test/androidx.test.runner.AndroidJUnitRunner`
in the device shell. Revoke the grants afterwards. The ordinary suite skips
capture. Require a decoded frame on the second peer, an audio track,
restored audio mode and a subsequent incoming audio connection. This
single-process check cannot establish cross-host interoperability.

Run `CallAudioRouteTest`. On API 31 or later the isolated media fixture
must observe the actual speaker, reject a missing device, return to the
system choice and close with an override still active. Verify on phones
that attaching, choosing and detaching a wired, USB, Bluetooth or hearing
device updates the list. Check the audible route and the microphone in
each direction. Try denial, rapid selections and a pending change at
hangup. No old device name, callback or deadline may reach a subsequent
call. On API 26–30 verify that the old speakerphone state is restored.

Require the process-local diagnostics assertion on every SDK change.
Treat any ICE credentials in logcat as a blocker. The internal build
pins 144.7559.15. Recheck maintained security fixes and the
[upstream logging correction](https://webrtc.googlesource.com/src/+/8c02832bd5dd8732ac25bc99eab9f6fd3f01a741)
before distribution. A Java log setting alone cannot demonstrate that
the compiled native library honors it.

On a physical LAN, call a desktop and a phone in each direction. Ring two
devices of one account and answer on either one. Only the winner may open
capture. Deny access, remove the camera, interrupt focus, change outputs,
mute, stop and restart video, switch networks, lock and leave the app.
Verify audible two-way audio, remote video, cleared privacy indicators,
bounded recovery and return to idle. Check that no candidate, SDP, media
or account secret appears in application logs or exports.

### Manual chat translation

Run the shared and mobile `translation::tests::` and desktop `translation::`
cases. Run `TranslationSourceTest`, `TranslationTransferTest`,
`NativeProfileTest.translationConfirmsTheVisibleRowAndFailsAfterClearOrAccountChange`
and `ChatEditorDeviceTest` with the isolated editor fixture. Check independent
service confirmation and draft replacement, expired, hidden and missing
sources, a switch while posting, a changed draft, missing language packs,
redirects, malformed and oversized replies. Use synthetic text only.
Confirm that the selected service receives no identifiers or extra lines.

For an explicit network check, run only
`NativeProfileTest.googleTranslatesOnlyTheSyntheticSampleWhenRequested`
with `-e googleSample synthetic`. It sends only “Hello world” to Google.
Keep the flag absent during ordinary device runs.

On a phone with installed text pairs, translate in airplane mode. Verify
the chosen language, stale result dismissal, no network fallback and
return to idle. Check a regular group, a direct chat, a narrow display and
large text. Separately check a single authorized online request including
cancellation, failure and retry. A test provider can verify the interface
without validating a live third-party service or model availability.

### Group voice meetings

Run `desktop_voice_envelopes_have_one_audio_track_and_a_bounded_unique_roster`,
`group_voice_rechecks_membership_and_keeps_the_meeting_out_of_direct_calls`,
`MeetingTest` and the desktop `src/store/groupVoice` tests. Require a
fresh accepted member, one device per account, a unique roster within
the selected four- or eight-device limit, matching acknowledgements, rollback on lost confirmation and
no stale answer after repair. Remove a member while a send is reserved
and require rejection at release. Check direct calling separately.

For distributed audio, run the `mesh-talk-protocol` filter `group_voice::`
and mobile `distributed_voice_uses` tests. Check the desktop WebCrypto
fixture, mixed PCM levels, bounded playout, independent office permissions
and rejection of delayed roster updates after removal. For the full
capacity check use
`cargo test -p mesh-talk-mobile-ffi --lib eight_device_conference_delivers -- --ignored --test-threads=1`.
Require eight separate profiles, seven authenticated remote publishers
per profile and mixed frames with the expected sample values. Repeat
after changing route consent and cancellation handling.
Run the same command with `conference_recovers_directly` to exercise
an enrolled distribution office. Stop it during audio, observe a loss
only in the selected direction and require direct recovery. Revoking
the office must retire the old publisher even after fallback.

On the isolated Wi-Fi emulator from the direct call check, enable multicast
loopback and grant microphone access to the internal application. Run
`am instrument -w -e meetingFixture isolated -e class org.octopusgarage.meshtalk.MeetingDeviceTest org.octopusgarage.meshtalk.internal.test/androidx.test.runner.AndroidJUnitRunner`.
Revoke access after the check. Require two temporary native accounts to
discover each other, create and accept the group, decline permission without
announcing, then host and join through real signaling. Verify mute,
removal, refusal of a competing direct call, audio release and lock reset.
The media fixture above also opens three WebRTC connections, replaces
one and restores the audio mode before a subsequent personal call. Both
before and after replacement, wait for new packets and decoded samples
at each receiving peer, then require three concurrent connections.
Repeat with relay-only candidates.

With only local discovery, check the eight-device explanation before
permission or signaling. Then grant shared routing on both temporary
profiles. Verify authenticated audio in both directions, mute, end for
everyone and restoration of the previous audio mode.

Across a phone and independent desktops, use both meeting formats. Verify bidirectional audio samples, a simultaneous join, a removed
member, leave versus end, a broken pair, Wi-Fi replacement and a foreground
lock. Repeat with an authorized office and an unreachable office. Inspect
CPU, battery and granted resources during use and at idle. Loopback and
emulated tracks cannot establish physical audio quality or power use.

### Office call setup

Run the mobile `tests::offices::`, shared `call_ice::tests::`, desktop
`call_ice_config_scopes_` and Core
`directory_only_devices_exchange_ephemeral_calls_through_pinned_office`
cases. Check directory-only signaling with no authorized media issuer
and a locally pinned issuer with no directory grant. Verify a missing
office, invalid reply, one usable alternate, cancellation, disable and
re-enable during setup, foreign session, duplicate consumption and
disconnect. A ring alone cannot trigger a credential request.

Repeat the isolated media check with `-e relayFixture emulator` only on
an isolated Android emulator. Use a dedicated ephemeral UDP TURN listener
on host loopback. Place three lines in the test app's private cache file
`mt-ice-test` with `turn:10.0.2.2:PORT?transport=udp`, a short-lived
username and its password. Do not use production credentials, command
arguments or logs for these values. Remove the file on failure. Require
a relay candidate in the outgoing offer after a fresh Wi-Fi connection,
no service credentials in the
offer or process log, and a subsequent incoming call without the issuer.
For a stronger local test, permit forwarding only between the test
listener's own authenticated loopback allocations and add
`-e requireRelayedVideo true`. The receiving peer must advertise only
relay candidates and decode a video frame. Never expose this fixture
outside the isolated host. Restore permissions and stop the listener.
On separate phone and desktop networks, deny direct media and verify a
selected relay pair and bidirectional audio and video. Then deny the
issuer and verify direct operation on a shared LAN.

### Outgoing presentations

Run `CapturePermitTest`. Use a dedicated empty Android 14+ test device
with a portrait screen wider than a 16:9 aspect ratio when rotated,
an emulated 4:3 camera, no real microphone and no personal accounts.
In the isolated media fixture, add `-e projectionFixture isolated`.
Select **Share app or screen** and cancel the system dialog once.
Repeat and share the emulator clock. Verify its window is foremost,
with a separate picture-in-picture indicator over it. Return to the
call and stop sharing. Repeat with the entire emulator display. Wait
for the other endpoint to receive the new video dimensions on both paths. Require the
original camera dimensions to return before the whiteboard and second
voice call checks. The fixture neither grants projection access nor
saves frames.

On a phone, separately try selecting one app, the entire screen, a
protected window, rotation, muted audio, a paused camera, a dismissed
permission prompt, system and notification stops, a stale stop after
starting another share, leaving a visible call, closing the floating
window, lock and remote hangup. Check the generic notification and
picture-in-picture surface. Verify the previous grant cannot start
another capture and the camera never resumes while hidden. Check
the receiver for stalled video or system audio and confirm the app
releases the projection service after every stop.

### Incoming presentations

Run `PresentationViewTest` and the isolated media fixture. Add
`-e screenFixture isolated` to `CallMediaDeviceTest` to exercise
actual size, fit and restore with a decoded remote video frame. Share a
desktop window during a direct video call. Try portrait, landscape,
pinch, drag, double tap, 1:1, fit, hidden controls and local preview.
Check that each edge is reachable and a source resize re-centers the
frame. Back must restore the embedded call. Hang up remotely and lock
while expanded. Confirm that the old renderer releases the surface
without leaving a second audio stream or restarting the camera.

### Call whiteboard

Run `CallBoardTest`, `CallBoardDeviceTest`, the isolated
`CallMediaDeviceTest` and the desktop `src/store/callWhiteboard.test.ts`
and `src/store/calls.test.ts`. Check that the second WebRTC endpoint
negotiates stream 2, uses the desktop JSON envelope, receives a stroke
and its undo, contributes a label and observes the end acknowledgement.
Require a subsequent voice call without a board. On an isolated API 29+
emulator add `-e mediaFixture isolated` to the board device test to
save a PNG, verify its bytes and remove the exact output. Check the
original chat export against the preview and verify an untouched draft.

On a phone and desktop, invite in both directions. Try simultaneous
invites, rejection, slow previews, malformed labels, undo and congestion.
Check that closing the canvas preserves the live sketch. Hang up during
a stroke, preview the previous sketch, then decline an incoming call.
Verify the sketch still belongs to its original chat. Lock, change profiles
or start another call and confirm old callbacks cannot restore it. Check
TalkBack labels, narrow screens, rotation and memory after repeated exports.

### Private call history

Run the Core `call_history_` tests, the desktop
`account_history_projects_call_outcomes_in_time_order_and_respects_bounds`,
the mobile `call_history_keeps_a_private_checkpoint_and_rejects_stale_completion`
and `linked_call_history_waits_for_consent_and_restores_a_call_only_chat`
tests, `TimelineTest`, `FavoriteEditTest` and `CallHistoryDeviceTest`.
Require a call-only conversation with no unread
messages, no document body reads for list ordering, one winning summary
per call and an interrupted checkpoint after restart. Check history off
while a different category is exchanging, then enable it and observe the
same summary on the phone. Reject cross-profile completion, repeated
completion and finalization after clearing and reopening the conversation.

On an upgraded installation, fill the visible conversation and send twice.
After each send, refresh the accessibility snapshot. Check for a new
non-editable row and independently check the composer. Preserve a later
draft through search, recall, Favorites and forwarding. Open an older
message during refresh and verify it stays in view. Delete the selected
search result and verify the adjacent message stays visible without
inheriting its search highlight. With a full page, open the selection
dialog at the newest message and check the previous eligible option.

## Packaging gate

Use the [native build design](../architecture/android-client-design.md#build-the-rust-library-into-the-apk).
Check each supported ABI, native library loading, 16 KB page compatibility,
application ID, version code, signing certificate and checksum. Confirm that
the release path refuses missing credentials. Test a clean install, a signed
upgrade with queued messages, rejection of a mismatched signer, uninstall,
reinstall and automatic backup or device transfer. Require explicit recovery
before restoring protected data to a new installation.

Run `node --test scripts/diagnostics/android-native.test.mjs` with Python
3.11 or later. This runs the package fixtures and resource checks without
an SDK. Check indexed format arguments in every account language and
the exact desktop labels in the device-loss instructions.

The [Android native workflow](../../.github/workflows/android-native.yml)
builds the ARM64 debug APK and instrumentation APK, runs the JVM tests
and verifies the installed toolchain inputs and expected debug certificate.
Its manual run also checks optimized bindings and packaging with a new
disposable signer. Use it for shared Rust or palette changes outside the
[automatic scope](../ci-maintenance.md#android-package-checks).
Require separate device evidence for installation, media and networking.

Exercise generation from clean debug and optimized native libraries.
Confirm the intermediate release library still has `.symtab`, the Kotlin
file contains `MobileSession` and the packaged participant has neither
`.symtab` nor `.debug_info`. For the negative case supply a stripped ELF
to the generator in an isolated build. Require the binding step itself to
reject empty output, including after a prior successful generation.
Follow [internal verification](../architecture/android-client-design.md#verify-an-internal-build)
on both variants. With the signing variables absent, require
`:app:assembleRelease` to fail at `requireInternalSigning` before
`buildReleaseParticipant`. Repeat with an incomplete configuration and a
store inside the checkout. Confirm the debug build still works. Use a
separate, disposable signing identity and an isolated device for the
negative upgrade test.

1. On a populated profile keep a text draft, a sent message and an
   annotated Favorite. Verify an upgrade with the trusted signer. Read
   those records again after a fresh sign-in.
2. Sign the same candidate with a different test key. Require the
   verifier to reject it against the previous package. On the isolated
   device require `adb install -r` to fail with
   `INSTALL_FAILED_UPDATE_INCOMPATIBLE`. Compare the installed APK
   SHA-256 before and after. Sign in again and check all three records.
3. On the disposable fixture only, uninstall and install again. Require
   the create or link screen and no recovered profile. Separately test
   system backup and transfer between devices. Run the optimized library
   loading, sign-in, offline write and reopen checks with the matching
   test signer.

Establish an Android baseline for [package size](../updates.md#manual-package-size-budgets).
Report download bytes and installed footprint separately for the same ABI and
format. Compare clean APKs. If an incremental build grows much faster than its
entries, check for unused space between ZIP entries and repackage from clean
outputs before attributing the increase to a library. Keep signing credentials
outside the repository.

For the internal ARM64 debug baseline, adding the shared Unicode mention
matcher changed the repackaged APK from 62,440,777 to 64,114,545 bytes.
Native libraries accounted for 1,658,752 of the 1,673,768 added bytes.
On the same API 36 emulator, readable installed code grew from 60,984 to
62,608 KiB. These figures exclude private ART output and profile data.
Measure the signed release separately before setting a distribution budget.

The direct-call build adds 12,683,718 bytes to that debug APK
(76,798,263 bytes total), including 12,094,648 bytes for the ARM64 WebRTC
library. Total native libraries occupy 64,308,344 bytes. Readable installed
code on the same emulator occupies 74,996 KiB. Check both ZIP placement
and ELF load segment alignment for every packaged native library.
With private call history and the updated chat list the APK measures
76,965,599 bytes, including 64,457,080 bytes of native libraries. Readable
installed code occupies 75,160 KiB. These development sizes do not estimate
the distribution download or private ART output.

For the internal build with system sharing, the ARM64 debug APK is
77,005,091 bytes with 64,465,144 bytes of native libraries and 75,192 KiB
of readable installed code. The first optimized internal APK is
52,573,896 bytes with 43,215,200 bytes of native libraries and 51,328 KiB
of readable installed code on the same API 36 emulator. This is a
separate baseline with a test certificate. Keep distribution measurements
separate until the release identity and format are chosen.

With offline photo recognition, the ARM64 internal debug APK is 98,704,270
bytes. Against the same build with QR alone (80,612,877 bytes), the
18,091,393-byte increase includes 10,499,430 compressed model bytes and
7,514,368 additional native library bytes. The remaining 77,595 bytes
include bytecode, resources, notices, signing and alignment. Readable
installed code on the API 36 emulator grows from 78,692 to 96,332 KiB.
Exclude runtime scratch data, ART output and user data. Repeat against the
same signed release variant and ABI for a distribution budget.

Attach results to the candidate review or CI artifacts. Record revision, build
variant, device model, OS, peer versions, topology, permissions and outcomes.
Exclude message bodies, account keys, credentials and enrollment links.

# Use your identity on another device

Open **More → Link a device** on the signed-in computer. Choose the device
you want to add.

- **Mobile & web** grants messaging access to a phone, tablet or browser.
  Each has its own device keys. Your desktop login and password stay on the
  computer. [Follow the QR steps](#connect-a-phone).
- **Computers** adds a signed-out computer to this account.
  Both computers share that account’s login name and password. It also
  supplies the nickname, avatar and bio. Update Mesh Talk on both computers
  before linking. [Follow the computer steps](#open-device-linking).

## Name this device

Open your profile from your avatar and select **This device’s name**. You can
also edit it from **Devices** in **Message Yourself**. Leave it blank to use
the operating system type. Each device has its own name. Renaming it leaves
your nickname and login unchanged. Only linked devices see your custom name
by default. Enable sharing to let authorized contacts request it over a direct
connection.

Open **Devices** in **Message Yourself** and select a device to see its
reported system and app versions or copy its full device ID. A short ID
distinguishes devices with the same name. The development label identifies
a development build, including Mesh Talk Dev on a phone. Older installations
and some browsers supply fewer details. The last report can remain visible
while a device is offline or its connection status is unknown.

## Open device linking

1. On the new computer, choose **Pair with another computer** on the sign-in screen. If you are signed in, open **More → Link a device → Computers → Sign out to use the other computer’s account here** and choose **Sign out and pair**. Make sure you can sign back in. Your existing local chats stay separate.
2. On the signed-in computer, open **More → Link a device → Computers**. Check the login name and nickname. On the receiving computer, select the other computer if needed. Use **Find devices** to search again.
3. Check the device ID on both computers. On the signed-in computer, choose **Show pairing code**. Leave the window open. Enter the 32 characters on the receiving computer within two minutes. Spaces are fine.
4. Confirm the device ID. If the account is already here, choose **Sign in and sync**. The other computer supplies the sign-in details over the encrypted connection. You keep your local chats, device identity and sync settings. You do not need to type the password again when the shared login matches. If two-factor authentication is enabled, enter your authenticator or recovery code here. You have two minutes. You do not need another pairing code to correct a mistyped verification code.
5. For a new account on this computer, select **Sync message history** if you want earlier messages. It starts off. Choosing another account clears this option. Choose **Link and sign in**. Both computers use the same login name, password and account profile even with history off.

If several local logins match, the shared login has changed or the local account cannot be verified, use the sign-in screen. Pairing will not overwrite local data.

If sign-out pauses for unfinished work, close the dialog and return to
the named workspace. Save, publish or discard your edits there and try again.
A saved Forum draft can stay on this computer.

The QR contains the same private, single-use code. To use an image on the new
computer, paste it in the code field or select **Choose QR image**. Use a
private clipboard or an unsynced PNG or JPEG up to 4 MiB with each side
between 100 and 4,096 pixels. Delete the image
afterward. Never send a code to a third party. Reading an image only fills in
the field. Changing the source or searching again clears the code and confirmation.

You can cancel on the new computer before submitting. After 30 seconds,
**Stop setup here** lets you stop an unfinished local setup. If saving or
sign-in has started, wait for the result. If the app stays unresponsive,
restart it and try signing in before requesting another code. Stopping
locally cannot undo authorization on the original computer. Until the
receiving computer saves its profile and confirms it, the original computer
does not add a device to its list. Returning to an existing profile keeps the
same device. If you cancel verification or run out of attempts after saving, sign in with the saved account. If the other computer did not confirm the new device, a notice appears after sign-in. Check **Devices** and
**Sync & security** on both computers before trying again.

If cancellation on the original computer is uncertain, check **Devices**
before sharing a new code. A late authorization can still appear after
you dismiss the cancellation window. To withdraw a code,
choose **Cancel pairing code** on the computer showing it. If cancellation
cannot be confirmed, retry when offered or wait for expiry. Keep both apps
open during transfer. The original computer closes the code window when
it authorizes the new device. Check the new computer for the sign-in result.
Repeated incorrect entries can invalidate a code early. Show a new code
and check the selected device ID before trying again. Canceling a code
leaves devices that already paired connected to the account.

- **Account saved** means the account is available locally. Sign in to that account and complete any extra verification. Check **Devices** and **Sync & security** on both computers to confirm registration and sync. You do not need a new code.
- **Login name already in use** means an existing local login prevented the transfer. Sign in normally if that account is already on this computer. Otherwise choose a computer without that login name. Pairing never overwrites or merges local accounts.

The original computer keeps its sync choices by default. Selecting
**Enable all sync categories** before issuing a code turns on all five
categories there, including previous opt-outs. That change survives expiry.
If code creation fails, review **Sync & security** for any changes.
The new computer’s history choice still applies. You can adjust sync
categories later in **Sync & security**.

### If you lose a linked computer

Linked computers share one account identity. You cannot revoke just one
computer. On a trusted computer, open **Link a device → Sync & security** and review **Re-key**.
Confirming creates a new identity on that computer. Your contacts will see a
new account. Link each trusted device again. Other computers retain the old
identity and their existing copies. A phone has its own access grant that you
can revoke separately.

## Connection tips

Linking needs a direct connection between the devices. This can use a shared LAN
or a reachable VPN/routed network; the devices do not have to use the same Wi-Fi.
Messages may work through a post office even when device linking cannot.

- Keep the original computer signed in and unlocked. Choose **Find devices** on the new computer before requesting a code. The search uses direct connections and excludes post offices.
- Open **Connection tips** to enter the original computer’s discovery address on a VPN. Use its IP address and discovery port, usually 47474. Clear the address to search the LAN again.
- Allow Mesh-Talk through the firewall. Guest Wi-Fi can prevent direct connections.
- If an upgrade is required, update both computers before issuing another code.
- If the request times out, check the connection and use a fresh code. Open **Technical details** for more information. Confirm the device again before retrying. Your history choice stays in place.

## Choose what synchronizes

The linked account has one nickname, avatar and bio (personal signature).
When profile synchronization is enabled, linked devices apply the signed account
profile and other members see that account identity regardless of which device
sends a message. The joining device’s previous local nickname does not replace
the kept account’s profile. Subsequent account profile edits synchronize through
the same signed revision owner.

History, attachment contents, account profile, appearance and contact preferences
have separate category controls. The complete-sync option enables all five;
manual category edits retain explicit opt-outs. History includes available direct,
Message Yourself and authorized channel history. File cards and file bytes remain
separate: a card can arrive before the download finishes. Synchronization proceeds
while an authorized source is reachable, rather than completing every transfer
inside the pairing dialog.

**Waiting for files** means that message/account synchronization can proceed while
file contents are unavailable from the linked device. Pending file cards remain
visible, and retries resume automatically with a bounded interval. A card contains
metadata, not a recoverable copy of its bytes; a usable copy must remain on an
eligible source. Actual transfer or checksum failures are still reported as errors.
Explicit file-availability status requires current clients on both devices.

Supported account data follows these boundaries:

- **Login name and password** — One canonical account login; private credential application is independent of message-history progress.
- **Nickname, avatar and bio** — One signed account profile, subject to profile synchronization selection.
- **Contact remarks and portable contact choices** — Private account preferences; remarks never replace the contact's public nickname.
- **Saved Messages and other conversations** — Available retained events, subject to history selection and current conversation authority.
- **Private DM reactions and recalls** — Verified account controls under history selection; removed reactions and recalled messages retain their control records.
- **Message Favorites** — The account's bounded Favorites collection, including removal records; file availability is checked separately.
- **Group membership and roles** — Accepted account grants inherit to certified devices; legacy device-only groups require compatible migration.
- **Draft text and protection choices, exact-message read state** — Private versioned account documents under history selection; draft deletions retain tombstones.
- **Portable settings and interface language** — Per-key private preferences under appearance selection; incoming changes preserve unrelated local settings.
- **Custom contact/group photos and installed customization libraries** — Validated private account assets under appearance selection; deleting an asset retains its deletion record.

OS permissions, device identities, local encrypted-storage secrets and manual
verification records stay on their devices. The existing local user and its
retained history and files remain in place when sign-in switches to the shared
credentials. Passwords never appear in public profiles, contact remarks or
ordinary chat messages. Channel membership is still required for channel
history. Expired messages stay unavailable. A device that retains a local
deletion record skips the matching message when a linked device offers it
again. For older backups and account-wide chat removal, see [History](history.md).
Appearance settings share
theme and wallpaper selections together with validated custom library assets.
Private DM reactions and recalls synchronize through account records; channel
reactions follow the authorized group event stream. Both devices need a current
client for private DM controls. Kept-source preparation validates retained older
controls before publishing them; the joining device does not import its former
account’s controls. Locally deleting a conversation does not recall its messages
for everyone.

Open **Message Yourself → Devices** to see this device and recently active linked devices. After 72 hours without an online observation on this computer, a device is hidden on the next refresh. It stays linked and reappears when seen online. For devices with no previous observation, the 72 hours start when this computer first lists them. The device list stays collapsed until you open it. Online status reflects current presence observations; it is separate from whether synchronization is enabled or complete. If no other devices are linked, you can choose **Link a device** from the list. Message Yourself remains available for local notes and files.

Use **Message Yourself** for notes and files addressed to your own account. You can save them before linking another device. Linked devices synchronize eligible retained content according to your selections when a trusted source is reachable.

In account-authorized groups, each member appears once. A certified linked
device can accept an invitation addressed to its account. Removing a member
or transferring ownership targets the member's account. See [Channels](channels.md#review-membership)
for access from another device and the upgrade path for older groups.

Saved Messages is an account conversation shared by linked devices. Its history
must be refreshed even when the current account is absent from the ordinary
contact list. A sent copy appearing on your other device proves sibling sync,
not delivery to an external contact: only a recipient confirmation completes
external delivery. Pending delivery remains **Awaiting delivery**.

A post-office bridge is not a substitute for the direct reachable path needed by device synchronization. Linking is not an encrypted backup, and it cannot recreate data that no device retains.

If an external message remains **Awaiting delivery** after linking, a device may
still be pinned to its former account at the recipient. The recipient can open
your member profile or verification dialog and review the old/new account IDs
and device fingerprint. After confirming the change with you, they can choose
**Accept this account change**. This is a recipient-side identity decision;
opening your profile or seeing a synchronized sent copy does not accept it.
See [peer identity and trust](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/features/peer-trust.md#recover-a-device-that-changed-accounts).

See [Backup and restore](backup.md) before replacing or losing access to a device.

## Further reference

[Linked-device architecture](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/ARCHITECTURE.md)

## Pair a phone with the browser gateway preview

Sign in on your computer first. The phone joins that account with its own device keys.
The mobile preview supports two-way text with a reachable native recipient running the browser forwarding protocol.
For a built-in sticker, the phone shows the sender’s fallback emoji. Protected and expiring messages stay hidden in the preview.
Use the account and node that should authorize the new device.
Run the pairing gateway on the desktop app or an interactive node. A dedicated post office can accept mailbox traffic, but neither `--post-office` nor `--drive-only` can pair a phone.
Pairing grants messaging access only. Nearby posts and Drive files remain outside the browser preview.
The browser needs IndexedDB, Web Locks, and native Web Crypto support for
Ed25519 and X25519. Safari 17.6 on macOS Monterey lacks X25519. On that
system, use a browser with both algorithms. Browser device identities are
specific to the browser and site where you linked them.

### Using several computers

Link the phone once. Other computers on your account can serve it after
they receive the device certificate and messaging grant through account
sync. Enable the phone gateway on each computer. Keep the first gateway
reachable while the phone loads contacts and learns the other addresses.
The phone remembers verified local gateways and prefers a healthy, faster
connection. Each HTTPS certificate must be trusted by the phone. Automatic
discovery covers local and LAN addresses, including `.local` names.
After linking, tap **Linked · Review connections** to see the number of
computers and suggested offices. Expand **Show addresses** to check the
hosts. **Later** dismisses the prompt without disabling automatic routing.
You can return through **Settings → Connection settings**. Tap **Verify all node identities**
to check each listed computer and office before choosing a chat. Review
the result beside each address. **Verified** confirms a signed response.
Opening a chat checks mailbox permissions separately. **Check connection**
can indicate an offline host, a network problem or a failed identity check.
Only install a certificate after checking its fingerprint.

To find nearby LAN offices, refresh contacts while your computer is on the
same network as the offices. The computer must allow post offices, and the
offices must have their LAN HTTPS listeners enabled.
Open **Settings → Connection settings → LAN certificates** to
review certificates shared by your computers and suggested LAN offices.
Hosts sharing one root appear together. Compare each fingerprint with the
computer or administrator before installing. Skip working connections.
After enabling trust in system settings, tap **Verify connections**.
The phone checks the listed identities. Only the operating system can
grant certificate trust.

When you open a chat, the phone checks up to eight offices configured on
your synchronized computers and up to eight more discovered on the LAN.
A full list of saved suggestions still leaves room for nearby offices.
An office with account access can accept the phone automatically.
A desktop-only permission does not transfer to the phone. Use **Post-office
access** in the chat for a restricted office. No new phone pairing is needed.

While the app is open and unlocked, it can listen to four computers and
four offices at once. LAN and public offices share those connections.
You can keep more offices enabled. The phone checks waiting offices in turn
and favors fast, reliable routes. A new message can take longer to appear
if it arrives at an office waiting for its turn.

For example, at home the phone can use a nearby computer. On mobile data,
it can fall back to an approved public office. Back on Wi-Fi, the phone
checks that it can read the chat through the computer before switching back.
If a computer may already have accepted a message, the phone retries
through that same computer. It can use another computer for new requests.

### Chat away from home

Pair on Wi-Fi first. At home a reachable computer can serve the phone
without a post office. An authorized LAN office can keep working when the
paired computer is off. Outside that network, choose an approved public
office or [host your own](https://octopusgarage.github.io/mesh-talk/self-host/).

Two paired phones can exchange text through one public office with both
computers offline. Each person needs the other’s verified contact and
the operator must enable direct delivery and approve both accounts.
For separate offices, see **Choose a forwarding network** below.

Open **Settings → Connection settings → Add post office**. Scan the
operator’s office code or choose a PNG or JPEG. Compare the address and
signing key independently before saving. This code cannot pair your device
or authorize an account. Choose **Manage → Verify access and connect** to
enable the route. Use **Name on this device** to label a saved office.

Turn off Wi-Fi, choose the intended public or custom address and tap
**Check access**. This checks identity and an authorized read over the
current network. It cannot tell whether you are on cellular data or
prove delivery. Send a test message and ask for a reply. Check the
**Delivered** receipt, then reconnect to Wi-Fi.

### Manage a post office on this device

Open **Settings → Connection settings → Add post office**. Enter the HTTPS
address and the signing key supplied by the operator, then choose
**Verify and save post office**. You can also open **Connection settings**
from the **…** menu in a chat. Under **Forwarding nodes**, choose **Manage**
next to the office address. The paired computer has its own device controls.
The hosted release and preview both offer the same shared public office.
A saved address, a connected listener and delivery to a recipient are separate
states.

If your administrator provides a LAN address and a public proxy for the
same office, choose **Manage → Add alternate address** on the existing
office. Enter the other HTTPS address and choose **Verify and add address**.
The phone checks the signature against the existing key. The two addresses
share one connection slot. The phone checks the other path when a connection fails and tries
the LAN again while connected remotely. Turning off or deleting that
office affects both addresses. A second address does not create a second
copy of your messages.

- **Saved only** means the address is stored on this device. Choose
  **Verify access and connect** to check your account and include the office
  in automatic routing. The office can then see when you are online.
  If access is denied, ask its administrator to approve your account.
- **Turn off on this device** pauses this route across chats. The address and
  key stay saved. Choose **Turn on on this device** to resume.
- **Delete from this device** removes the saved route across chats after you
  confirm. The app remembers the office identity so a computer recommendation
  cannot silently add it back. To reconnect, verify the address and signing key
  again under **Add post office**.
- Chats and pending messages stay on this device. A pending message with no
  other approved route waits. The office retains its existing copies under its
  own storage policy. Account access and other devices are unchanged.

If this office delivers your notifications and you want them to stop, turn
them off in **Settings → Notifications** before removing the office.
Changing a route does not cancel a server subscription or authorize another
provider. A retired test provider must be replaced by enabling notifications
again on an available public office.

### Choose a forwarding network

Open **Settings → Connection settings → Automatic forwarding**. When several
public offices are enabled, select the office by hostname. Check the device
setting and network connection separately. **Turn on on this device** allows
that office's trusted network to relay new encrypted messages and receipts.
The account option applies to devices that follow the account. Repeat the
choice for each office you trust. Earlier deposits keep their original scope.

If your contact uses a different public office, the two operators must
connect their offices and approve the accounts. Each of you can enable
forwarding on your own office. The receiving office sees the destination
account and device, mailbox ID, times and sizes. Message contents stay
encrypted. Check the recipient confirmation to know the message arrived.

The phone favors recent evidence that the selected contact is reachable,
then a route that recently handed mail for this conversation to another
public office, then a connected forwarding network. It uses measured speed
and reliability to choose between similar routes. A connected network alone cannot confirm
delivery to a particular person.

### Connect a phone

**Need the desktop app?** On your phone, choose **Need the desktop app?**
Share the official download link with yourself or copy it and open it on
your computer. If your computer can scan QR codes, it can also read the
download code on your phone. In a desktop browser, choose **Download Mesh
Talk for desktop**. Once linked, find the same link under **Settings →
Get the desktop app**. The public download code cannot grant account access.

Choose the installer for your computer. If the site cannot confirm support
for phone pairing, try again later. Open the desktop app and sign in.
Create an identity only if you are new. If you already have a signed-in
computer, you can pair from it directly.

Choose **Connect a phone** on the welcome screen or **More → Link a device
→ Mobile & web**. If LAN phone access is off, review the settings, enable
access and save. Fully quit Mesh Talk, reopen it, sign in and choose
**Connect a phone** again. Keep both devices on the same trusted network.

1. Open Mesh Talk where you plan to chat. For a Home Screen app, add it first and open its icon. Browser tabs and Home Screen apps can have independent device keys.
2. On your computer, choose **Link a device → Mobile & web → Show QR code** and verify your identity. If several sites are enabled, select the one open on your phone above the QR. Keep the code private. Choosing a contact here is optional.
3. On your phone or tablet, tap **Scan computer code**, allow camera access and point it at your computer. Confirm the address, then tap **Link this device**. The code works once within two minutes. A lost confirmation or expired code needs a fresh invitation.
4. **Chats** opens after pairing. Tap a name to chat. An ordinary launch opens Chats. A recent notification can open its conversation after unlock as described below. Expiring the code does not expire the binding. If you paired in Safari and open a separate Home Screen app, scan once inside that app. Clearing site storage removes its keys.

**Using the browser on the same computer**

Open the web app in the browser profile you want to keep. In the signed-in
desktop app choose **More → Link a device → Mobile & web → Show QR code** and select the same
site as the browser. You can click the site name beside the QR code to open
the public starting page in your default browser. The link leaves out the code.
**Leave the QR window open.** It closes when the computer authorizes the
browser. Finish setup in that browser.
**Cancel pairing code** and closing the window both request cancellation,
including any screenshots of the code. If cancellation fails, retry or wait
until the code expires. If creating or cancelling a code stalls, close the
dialog and check again later. If it still has not finished, save your work
and make sure you have your password. Sign out of Mesh Talk on this computer
and sign back in before requesting a new code.
Capture just the QR code, including its white border.
If you share your clipboard, use a capture tool that saves directly to a
private local folder with sync turned off and choose **Choose a QR screenshot**.
Delete the image when you finish. With a private clipboard, use
**Control + Shift + Command + 4** on macOS or **Windows + Shift + S** on
Windows. Return to the web app and paste the image with **Command + V** or
**Ctrl + V**. You can also drop the image onto the page or use **Choose a QR screenshot** for a PNG or JPEG. The browser reads the image locally. Confirm the computer address
and choose **Link this device** within two minutes. Keep the screenshot
private, including clipboard history and synced screenshot folders.

**Connection help** in **Mobile & web** lists browser and LAN checks.
If the connection fails, open the computer address from the help panel
in the same browser. Stop at any certificate warning. A 404 without a
warning means HTTPS answered. Check local network access in the site
settings and check the selected site on your desktop. If the address
times out, keep Mesh Talk signed in and check the local network.
**Test connection** checks the computer identity without using the code.
After that check succeeds, confirm the link or use a new code if it expired.

If pairing was declined after verification, keep your certificates.
Generate a fresh code, leave its window open and paste the new screenshot.
If a paired browser cannot load contacts, keep the pairing and select
**Retry loading contacts**. The app also retries when the computer reconnects.

If the browser needs the LAN certificate, open **First time? Set up the LAN
certificate**. Compare the full root fingerprint with the one shown by the
desktop app before downloading. Trusting a root can affect other sites.

- On macOS, [Keychain Access](https://support.apple.com/guide/keychain-access/change-the-trust-settings-of-a-certificate-kyca11871/mac)
  shows imported certificates and their separate trust settings.
  Chrome and Edge skip Mac trust rules restricted to one hostname.
  If Safari accepts the hostname but Chrome or Edge reports a certificate
  warning, you can use Safari with a fresh code.
- **Chrome on the Mac running the desktop app** can trust that computer's
  individual server certificate. Check the hostname in the signed-in desktop app.
  In Keychain Access select **login → File → Import Items**. Press
  **Shift + Command + G** and enter `~/.mesh-talk/phone-tls/<hostname>/server.der`,
  substituting the exact name including `.local`. Only use your own local file.
  Check that the server certificate matches the hostname and is current.
  Open it and select **Trust → Secure Sockets Layer (SSL) → Always Trust**.
  Close and authenticate. Keep other policies unchanged. Repeat the check
  after renewal. Never share the server key or directory.
- On another Mac, only add a verified root to the login keychain if you
  trust that issuer for HTTPS. Enabling **Always Trust** for SSL on the
  root can apply to other sites. Skip the import if it is already there.
- On Windows, open the certificate and choose **Install Certificate → Current
  User**. Place it in **Trusted Root Certification Authorities** for the
  [current user](https://learn.microsoft.com/en-us/windows-hardware/drivers/install/local-machine-and-current-user-certificate-stores).

Return to the web app and allow local network access if prompted.
If you see **Test connection**, select it, check the computer name, then
choose **Link this device**. In the LAN certificate guide, use **Connect
after setup**. An expired code needs a new invitation. Keep the trusted
certificate for the same gateway.

On a wide tablet, choose a chat in the list on the left. The conversation
opens alongside it. Narrowing the window keeps your current chat and draft.
Tap a notification to open its chat after unlocking. When both devices
and the post offices are up to date, delivery confirmations for new messages
you send here update the chat silently. An older device can still trigger
**New chat activity** for a confirmation. A test notification has no chat attached.
On iPhone and iPad, the system may reopen the app without identifying
the tapped alert. If only one chat has a fresh alert, returning to the
Chats list within three minutes can open that chat, even from the Home
Screen icon. With several new alerts, choose a chat from the list.

In **Settings → Notifications**, turn on **Show sender** to see your private
nickname for a contact, or their profile name when you have no nickname.
It starts off on every device. People who can see your lock screen may see
the name even when Mesh Talk is locked. Message text stays hidden.
Switch it off to hide names on future alerts without disabling notifications.
If a name is unavailable, you still get a private alert.

**Contacts** shows verified people from the computer, including offline
contacts with history and a usable signed identity. Hidden or deleted contacts
are excluded from the desktop directory. **Chats** keeps the last local chat
available separately. A saved list can be out of date while the desktop is
unreachable. Refresh contacts after reconnecting.

A private nickname belongs to your account. On an updated paired computer
and phone, the contact list, search and chat title use the same nickname.
Tap **…** in the chat to see the original profile name. Enter a **Private
nickname** and tap **Save**, or clear the field and save to use the original
name again. The computer must be reachable to confirm the change. If the
nickname changed on another device, reopen the details to review it first.
The other person never receives your nickname for them.

### First connection to a built-in LAN gateway

If the browser already trusts your computer, continue linking. Otherwise,
check that you are on the same Wi-Fi, local network access is allowed, and
the address matches your computer. A network failure alone cannot diagnose
a certificate problem. If the connection fails only while an iPhone is
connected by USB, try Wi-Fi without the cable. A USB link-local address can
take precedence over Wi-Fi and the LAN listener rejects link-local endpoints.

1. On the phone, expand **First time? Set up the LAN certificate**. Only use a code displayed by your own signed-in computer. Compare the full **root** SHA-256 fingerprint on both screens. No typing is needed. Stop on any mismatch.
2. Tap **Download root certificate**. The phone creates `Mesh-Talk-Phone-CA.cer` locally from the QR. A trusted root can affect other sites on the device. Do not install an unexpected certificate.
3. On iPhone or iPad, open the downloaded file if necessary, then [install the profile](https://support.apple.com/en-us/102400) and [enable trust](https://support.apple.com/en-us/102390) for this root. On Android, search Settings for **Install a certificate**, select **CA certificate** and choose the download. Menu names and browser support vary. You can change the platform shown in the guide.
4. Return to the same page and tap **Connect after setup**. This verifies the computer and links the phone if the code is still valid. After two minutes, the computer retains the root fingerprint and hides the code. Choose **Show QR code** again and scan a fresh code. You do not need to reinstall an unchanged certificate.

After installation, you may delete the downloaded certificate file. This leaves the installed profile intact. Remove the test root from the device when testing ends. If the browser
cannot save or open the file, use a trusted transfer from the computer
and verify the root fingerprint again.

### Reading, sharing and offline launch

The installed app keeps the page steady when you pinch or double-tap.
For magnification, use your device’s accessibility controls or open the app in a browser tab and pinch to zoom.
Long-press a message or tap it and choose the three dots. Choose **Copy all** for the whole message or **Select text** to copy a passage. If the selection disappears, select the passage again or choose **Select all**.

**Share Mesh Talk**

Tap the share icon before pairing, or open **Settings → Share Mesh Talk**
after pairing. Share or copy the home link. On the public and preview sites
you can also choose **Share image** or **Download image**. If your browser
cannot share files, send the downloaded PNG yourself. On iPhone, try holding
the preview for save options. A download can go to Files.

Use the camera to scan the picture on another screen. On the same phone,
save the image and try holding the code in your photo library, or enter
the address printed on the picture in a browser. Preview pictures open
the preview site. Self-hosted sites offer their own home link.

This picture opens the web app. To [connect a phone](#connect-a-phone),
scan the separate private code on your own computer. Keep that code private.

Choose **Settings → Language** to follow the system or use English or
Simplified Chinese. The language changes in place. The System default option uses the first supported browser language. Chinese variants use Simplified Chinese and unsupported lists use English.

Unsent text and its quoted excerpt are saved together in encrypted local storage for up to 32 conversations. Leave the app
open if it reports an unsaved draft. Check other windows and available
storage first. Other open windows on the same installation can refresh the saved draft. An unsaved edit stays in its own window. Scrolling up
keeps your place when possible. Tap **Latest** or the new-message count
to jump to the bottom. The count covers arrivals in the open chat.

Mesh Talk checks for updates when you return, reconnect and periodically while
open. Choose **Update now** on the banner or **Later** to keep chatting.
Open **Settings → Updates and offline access** to check manually.
Finish editing and close other windows before tapping **Update now**.
If offline setup fails, reconnect and choose **Repair offline launch online**.
This checks the app files and preserves the device link. If startup stops at **Opening chats**, reconnect and tap **Repair online**.
The repair page replaces missing or damaged files. If the installed version
is unavailable, it checks for a complete update and reopens Mesh Talk.
If prompted, finish edits in other Mesh Talk tabs or windows for the same
site, close those windows and choose **Try again** on the repair page.
Keep using the original browser profile or installed app. Clearing site
data can remove your device link, drafts and messages. Offline launch alone
does not guarantee message delivery.

### If the phone cannot connect

After you confirm the computer address, the phone first checks HTTPS and
verifies the computer's signature on a random challenge. A failed check sends
no enrollment request. **Retry connection** repeats the check for a scanned
invitation. Scan a new code if two minutes have passed. If confirmation was
lost after submission, use a fresh invitation.

If the browser cannot reach the node, open the address in **Check the
connection**. The link contains only the node origin. A certificate warning
and an unreachable address need different fixes. Expand the certificate
instructions only if the browser reports a warning. Select the correct OS
if the browser guessed incorrectly. A visible status such as 404 without
a warning points to the web service or allowed PWA origin. If the node
signature differs, stop and verify the computer or office key separately.

After scanning, expand **Gateway certificate** to compare the server’s SHA-256
fingerprint with the one under the desktop QR. The dates and verification
result describe what the computer saw when preparing the code. Your browser
checks the live connection independently. A renewed certificate or a different
proxy may present a different fingerprint. If unsure, check with the gateway
owner before linking. Never use this server fingerprint to approve a root CA.

If the computer cannot read a certificate, you can still try connecting from
the phone. For an expired or future certificate, check the device clock and
ask the gateway owner to correct the certificate. Older invitations omit this
section.

### Configure a desktop gateway for the preview

Open **More → Link a device → Mobile & web → LAN phone access**. Check that your phone
can resolve the suggested `.local` name. The production site is prefilled
on first setup. **Preview PWA** adds the development site. **Add another site**
accepts a trusted HTTPS origin or its `/mesh-talk/pwa/` installation URL.
Only add sites whose publishers you trust across the entire origin. You can
enable up to eight sites. The site selected above the QR code comes from
the invitation. Check that it matches the site open on the device you're
linking. If it differs, select the matching site before scanning or pasting.

Choose **Save**, quit Mesh Talk completely, reopen it and sign in. The message
by **Show QR code** indicates when a restart is pending. If the gateway is
still unavailable, check the computer name and whether port 8877 is in use.
The listener belongs to this local profile, account and computer.
Reopen **Link a device → Mobile & web → Show QR code** to show the code. Switching the site
above the QR preserves its original two-minute expiry. Each new installation
needs its own fresh code. Both sites can use the same trusted LAN certificate
when the computer name and root fingerprint are unchanged. Each installation
keeps its own device keys, drafts and pending messages.
**Turn off** takes effect on restart. It keeps the certificate and grants.

### Identify a device before revoking access

**Web devices with access** lists authorizations for this account. A browser
and a Home Screen app on the same phone can each have a different device ID.
The name and system are the last details reported by that device. An older
installation may have only a device ID.

1. In the app or browser you want to check, open **Settings → My computer** and find **This device ID**.
2. On the computer, open **Mobile & web → LAN phone access**. Choose **Review access** beside the matching entry. Compare the full device ID. Choose **Cancel** if you only wanted to check it.
3. To stop that installation from using the desktop gateway, choose **Revoke access** and verify your identity. Other computers apply the change when they sync. Saved chats and independent post office permissions remain.

**Sync with this computer** shows progress for the other devices this computer
knows on your account. Its count can differ from the web access list.
Expand **No sync connection** to inspect idle devices. They can still be
online. Web apps can receive messages through a gateway or post office.
Pending transfers and failures stay visible outside the collapsed lists.

### Configure a gateway with a launcher

Launcher settings take precedence, including incomplete overrides.
Use a stable HTTPS app origin with the PWA at `/mesh-talk/pwa/`. Choose a separate HTTPS gateway origin. Use either the built-in LAN listener below or an HTTPS reverse proxy forwarding to the loopback port. Set the following environment variables for the desktop app before launching it.

- `MESH_TALK_PWA_URL` is the gateway origin, for example `https://desktop.local`.
- `MESH_TALK_PWA_ORIGIN` accepts one to eight exact HTTPS origins separated by commas, without spaces, paths or wildcards. Only list sites you trust. Enroll each installation separately.
- `MESH_TALK_PWA_PORT` is the loopback port, default `8877`.

For built-in LAN HTTPS on macOS, Windows or Linux, set `MESH_TALK_PWA_URL`
to the machine’s resolvable mDNS name with an explicit port of 1024 or higher,
such as `https://desktop.local:8877`. The OS publishes the name. No fixed
address or restart is needed when DHCP changes the machine’s private IPv4
address. Allow the port only on trusted LANs. For a reverse proxy, use its
HTTPS origin with a regular DNS name or the default HTTPS port.

On macOS you can leave the iPhone connected by USB for Web Inspector.
When the hosted development PWA is enabled, the shared phone gateway uses
the only eligible private LAN interface if there is one. This also applies
to other allowed sites on the same listener. If several LANs are available
the default listener stays unscoped. To select one, set
`MESH_TALK_PWA_LAN_IP` to its current private IPv4 address in the development
launcher. An invalid, missing-on-host or ambiguous address prevents startup.
The address selects an interface at sign-in. DHCP renewals on that interface
keep working. Restart the launcher to change interfaces or after updating an
explicit address. Keep the original `.local` name and certificate.

The app provisions one identity per local hostname under
`phone-tls/<hostname>/` in the native data directory. On Windows, keep this directory in your private user profile with restricted permissions. For manual transfer, copy only
`Mesh-Talk-Phone-CA.cer` from your own computer over a trusted channel.
Never transfer the directory or server key. Verify the root fingerprint
independently before enabling trust. The server fingerprint in the QR
identifies a different certificate. Remove the profile when you stop using that gateway.
The signing key is discarded at issuance. Before the one-year expiry,
stop the app, retire the old trust profile and move the hostname directory
aside to provision a fresh identity on the next start. A partial identity
requires the same explicit recovery.

The listener starts after sign-in and stops with the desktop session. A missing configuration, an occupied port or an unavailable grant store prevents QR issuance. Use a dedicated trusted PWA origin. Anyone able to deploy scripts there can act as the enrolled device.

For a command-line gateway, start the interactive node with its usual keystore, password and name options plus `--pwa-port 8877 --pwa-url https://desktop.local --pwa-origin https://app.example.org`. Enter `/pwa-invite`, choose **Use an invitation instead** and paste the complete invitation privately.

For a home LAN gateway, choose a stable hostname that the phone can resolve
on Wi-Fi. A multicast DNS name such as `desktop.local` requires both devices
to be on a network that forwards local multicast. Configure the reverse proxy
with a certificate trusted by the phone and valid for that exact hostname.
For an unmanaged phone, prefer a real domain with local DNS pointing to the
LAN address and a publicly trusted certificate. [DNS validation](https://letsencrypt.org/docs/challenge-types/#dns-01-challenge)
can verify domain control while keeping the gateway on the LAN.

On a managed LAN, an administrator can provision a private CA and issue
separate server certificates for the desktop and the post office. Each
certificate must cover the hostname the phone uses. Never put a CA private
key in an invitation or install a root received from an unverified source.
A QR invitation only links a device. It cannot install trust. For a manually
installed root on iPhone or iPad, follow [Apple’s certificate trust instructions](https://support.apple.com/en-us/102390).
On Android, check the [device certificate settings](https://support.google.com/pixelphone/answer/2844832)
and verify access in the browser you will use.

Open the gateway's HTTPS origin on the phone to check DNS and certificate
trust; an HTTP response from the gateway confirms the connection. Return to
the PWA, allow local network access if the browser prompts, and use a fresh
invitation. Keeping the hostname and port stable preserves the saved gateway
URL when the desktop's LAN address changes.

Browser pairing returns the account's signature on the phone's device key.
The account signing key and desktop login credentials stay on the native node.

### Send and receive text

Open a recent conversation in **Chats**. To start another, tap the pencil
at the top right and search **Contacts** by profile name or nickname. Your computer supplies
the contacts. If it is unreachable, the phone can reopen saved conversations.
No device ID is needed. Inside a conversation, tap Back to show the tabs again.

Open **Settings** to check forwarding nodes, view the paired computer or
share the app link. Inside a conversation, tap **…** to view the profile,
edit a nickname or **Check replies**.

Search **Chats** by name or visible preview. Unsent text appears as a
draft in the conversation preview. Reopen the conversation to keep writing. Tap a greeting in an empty
chat to edit it before sending. In a conversation, tap the
magnifying glass to search up to 32 recent messages. Use the arrows to move
between matches. Close search and tap **Latest** to return to the bottom.

Press and hold a message, or tap it and then tap **…**. Choose **Copy all**
to copy the whole message. For just part of it, choose **Select text**,
adjust the selection and tap **Copy selection**. If the phone blocks clipboard
access, use **Copy** in the system menu. Open **Message details** to check
the available timestamps.

Swipe left on a message or choose **Quote reply**. The excerpt travels as
plain text inside the encrypted message, so older clients can display it.
Tap × to remove it before sending. Wait for the draft to save before closing. Sending a reply clears only the matching saved revision.

For troubleshooting, tap **… → Connection settings** to see **Forwarding nodes**.
**Current** shows the sending route. **Connected** means a node can signal
changes. The time in milliseconds measures a heartbeat round trip.
The network label estimates
scope from the address. A custom domain may have unknown scope.
A reachable node can still deny mailbox access. Contact presence appears
separately under the name.

Back closes the panel first, then returns to **Chats**.
Find device IDs and the option to link again under **Devices and pairing**.

Type a message and tap **Send**. **Accepted by computer** means your computer
accepted the message for forwarding. **Held by post office** means a post
office stored it for pickup. In both cases, wait for **Delivered** to
confirm receipt by the recipient.
The other person replies in the usual conversation. Keep the chat open to
check for replies. The chat shows the latest 32 messages. Tap **Earlier messages**
when available to browse up to 256 older messages saved on this installation,
32 at a time. Enter a term and tap **Search** to check all retained earlier
messages in this chat offline. Clear the field to browse again. This local window does not backfill messages already discarded.
Keep site data when freeing space. Clearing it removes the phone keys and
local messages. A notification opens its conversation. Reloading an open chat keeps it visible.

This device keeps up to 256 pending messages. After reconnecting, open
Mesh Talk and unlock it. It can retry pending messages across chats while
the app is in the foreground, including after a restart. You can leave a new
draft in the composer. If a message needs your attention, open its chat
and tap **Retry** on the original message. Sending the text again creates
a new message.

A denial or invalid response pauses automatic sending even after restart.
For 403, check device and contact permissions. After verifying access,
tap **Retry** on the original message.

To revoke a lost phone's messaging grant, enter
`/pwa-revoke <full-phone-device-id>` on a gateway node with the current grant.
Other desktops apply the withdrawal when they synchronize. A disconnected
computer may still accept the phone until then. Ask the public office operator to revoke the device too.
Linked offices receive the signed exclusion when reachable. Revoke access
separately on independent offices.
A fresh one-time invitation is required to authorize the device again.

When you link this phone, it checks offices recommended by your computer
as you open chats. Once an office accepts your account, you can start new
chats without requesting permission again. The office receives your online
status while connected. You may still need to trust a LAN certificate.
If you linked before automatic setup, tap **Verify all listed offices and
route automatically** once to enable these checks.

If an office shows **Connected · Last request failed**, the live connection
is working but the last request failed. Open **Connection settings → Manage →
Check connection** to verify the office identity and your account access.
**No live connection** can also mean the office is on standby. A successful
check does not confirm delivery to your contact.

For offline custody, open **… → Connection settings → Post-office access**.
While using an office, opening this section checks your paired computer for
new suggestions without changing the route. If an office is missing, open
Mesh Talk on that computer, join its Wi-Fi and tap **Refresh offices from my PC**.
An unavailable computer leaves the last verified list in place.
Tap **Set up automatic routing** if offered. Review the addresses suggested by
your paired computer. Verify all listed offices at once or tap **Connect**
beside one address. This checks access for this chat and can submit a LAN
mailbox request. An unavailable office does not remove working backups.
If certificate setup is required, tap that office and follow the device
instructions. After approval, repeat verification to include the office.
If you see
403, ask the operator to check account or restricted mailbox access, then tap the suggestion again.
If there is no suggestion, use **Add post office** above the node list.
For a restricted mailbox, choose **Show mailbox grant details** in
**Post-office access** in the relevant chat.
Share mailbox grant details only with a trusted operator. Hide the details
when done. Closing the sheet also clears the displayed grant.

After a network change, Mesh Talk can retry the same encrypted message at
another office if you had approved it for this chat when you sent the
message and it is still enabled and authorized. The message keeps its
original ID so the recipient can discard duplicates, even if the first
office stored a copy and its reply was lost.

A message saved with only one approved office may need that office to
reconnect. Selecting another office for a manual transfer does not change
which offices can retry all your pending messages.

For a manual copy, select a saved office, expand **Manual transfer** and
check the host. After the original office confirms it has the message,
**Deposit pending messages** can send the same signed copy to another office.

While the chat is open, a compatible office can share your online status
and the public account name last synced from your computer with its directory.
The private device name stays separate. If the phone has no saved account
name after an update, it checks once with the paired computer while the
office chat is open. Messages can still travel through the office while the
computer is offline. After changing your account name, open
a chat through **My PC** to refresh it. Putting the app in the background stops renewal. An office can hold a
copy while the message shows **Held by post office**. If both people sent
before either received the first message, keep the chat open while it recovers.
After an interruption, reopen the same app and chat. Keep the existing pairing
and avoid sending the same text again.

An office can hold a separate encrypted copy of new outgoing texts for your
paired computer. With an account bridge, this works across chats automatically.
Only for restricted offices, tap **… → Computer sync access → Copy grant**.
Share it privately with your office operator to connect the sync mailbox. Once both copies are stored, the computer can catch up even
while the phone is offline. Keep history sync enabled on that computer.

Without this route, after **Delivered**, the phone can copy your outgoing office texts into
your paired computer’s history. Keep history sync enabled on the computer.
If it was offline, reopen the app when its phone gateway is available.
You can stay on the office route. Open chat details to retry the copy and
check the most recent office delivery against the computer’s last 32 messages.
An older message outside this window can remain unconfirmed. **Delivered**
only confirms the contact received it. New delivered texts waiting to sync stay
encrypted on the phone even after they leave the 32-message view. If the
queue fills, reconnect to your computer before sending more through a post
office. Clearing site data removes unsynced copies. Earlier versions can
only recover texts still in their recent view. Sync never resends a text
to the contact. Other linked computers can then use normal
account history sync.

See [browser access and public post office](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/network/post-office-federation.md#browser-access-and-public-post-office)
for operator setup.

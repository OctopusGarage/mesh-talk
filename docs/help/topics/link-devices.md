# Use your identity on another device

Link devices through Your devices so they share one account, login name and
password. The kept account also supplies the nickname, avatar
and bio. Update Mesh-Talk on both computers before linking.

## Open device linking

Choose which account to keep before entering a code. The device displaying the
code keeps its account. The device entering that code switches to that account.

1. On the computer whose account you want to keep, open **More → Link a device → Keep this device’s account**, then choose **Show code for the other device**. Keep this dialog open.
2. On a new computer, choose **Link an existing account** from the sign-in screen. You do not need to create a temporary account. If already signed in, open **More → Link a device → Switch this device to another account**.
3. Select the computer showing the code. Review the source device and the current-to-target account IDs, then enter its code within two minutes.
4. Confirm that **this joining device** will switch to the selected device’s account, then choose **Use …’s account on this device**. The source computer keeps its account, login name and password. The joining computer now uses that same login name and password; its previous login no longer works. The kept computer shows its login name and nickname separately before issuing its code.

If the source login name already belongs to another local user on the joining
computer, linking fails without replacing that user. Resolve the name conflict
before trying again; Mesh-Talk does not merge local users or invent a new login.
Login credentials are shared regardless of the optional synchronization choices.

**Sync messages, profile and preferences** is selected for this linking flow. Before issuing a code,
the source durably prepares its saved contact and appearance preferences; the
joining computer does not publish blank local defaults over the source’s data.
Both sides enable the five supported sync categories when using this option.
That explicit source choice is signed with the account login record, so an older
linked installation can apply it once after updating. Later manual category
changes remain respected. Turn the option off to retain explicit category choices.
Device-specific permissions, paths and settings remain local; this option does
not promise synchronization of every installation setting or draft.

Treat a linking code as sensitive. Do not share it with someone who should not join your account.

## Connection tips

Linking needs a direct connection between the devices. This can use a shared LAN
or a reachable VPN/routed network; the devices do not have to use the same Wi-Fi.
Messages may work through a post office even when device linking cannot.

- Keep both devices awake and running Mesh-Talk, with the source signed in. Leave the current code displayed on the original device. A code expires after two minutes and can be used once; spaces in a copied code are accepted by the device dialog.
- The device picker excludes devices visible only through a post office. Connect both devices over a shared LAN or reachable VPN, then choose **Refresh devices**. A device becomes selectable when a direct route is discovered; linking still checks that the route works. If that route disappears, the device is removed from the picker and **Link** is disabled.
- Allow Mesh-Talk through the firewall. Guest Wi-Fi or client isolation can prevent device-to-device connections even on the same Wi-Fi network.
- If linking asks for an upgrade, update Mesh-Talk on both computers, then generate a fresh code. Sharing the same login name and password requires the current desktop linking protocol; changing history choices cannot bypass it.
- If linking times out, check the connection, then generate a fresh code. The failure appears beside **Link** with an optional **Technical details** disclosure. Keep your history choice; a network failure does not require enabling history synchronization.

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
history. Deleted or expired data cannot be recreated. Appearance settings share
theme and wallpaper selections together with validated custom library assets.
Private DM reactions and recalls synchronize through account records; channel
reactions follow the authorized group event stream. Both devices need a current
client for private DM controls. Kept-source preparation validates retained older
controls before publishing them; the joining device does not import its former
account’s controls. Locally deleting a conversation does not recall its messages
for everyone.

Open **Message Yourself → Devices** to see this device and the other devices linked to your account, including currently offline devices. The device list stays collapsed until you open it. Online status reflects current presence observations; it is separate from whether synchronization is enabled or complete. If no other devices are linked, you can choose **Link a device** from the list. Message Yourself remains available for local notes and files.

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
See [peer identity and trust](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/peer-trust.md#recover-a-device-that-changed-accounts).

See [Backup and restore](backup.md) before replacing or losing access to a device.

## Further reference

[Linked-device architecture](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/ARCHITECTURE.md)

## Pair a phone with the browser gateway preview

The command-line node can certify a phone's locally generated device keys.
The mobile preview supports two-way text with a reachable native recipient running the browser forwarding protocol.
For a built-in sticker, the phone shows the sender’s fallback emoji. Protected and expiring messages stay hidden in the preview.
Use the account and node that should authorize the new device.
Run the pairing gateway on an interactive node. A dedicated post office can accept mailbox traffic, but neither `--post-office` nor `--drive-only` can pair a phone.
Pairing grants messaging access only. Nearby posts and Drive files remain outside the browser preview.
The browser needs IndexedDB, Web Locks, and native Web Crypto support for
Ed25519 and X25519. Safari 17.6 on macOS Monterey lacks X25519. On that
system, use a browser with both algorithms. Browser device identities are
specific to the browser and site where you linked them.

1. Publish the PWA build at a stable, trusted HTTPS origin. Use a reverse proxy with a certificate trusted by the phone to forward the gateway's HTTPS endpoint to a loopback port on the node host.
2. Start the interactive node with its usual keystore, password and name options. Add `--pwa-port 8877 --pwa-url https://mesh.example.org` if the reverse proxy targets port 8877. Set `--pwa-origin` to the exact PWA origin when hosting outside `https://octopusgarage.github.io`.
3. On iPhone or iPad, choose **Share → Add to Home Screen** in Safari, then open Mesh Talk from its icon. The Home Screen app can have its own device ID and pairing. If you intend to use a browser tab instead, complete the pairing in that browser.
4. Enter `/pwa-invite` at the node prompt. Transfer the complete invitation privately to the phone, paste it into **Desktop invitation**, and choose **Link this phone** within two minutes. An accepted invitation is consumed. If the response is lost, request a fresh invitation and retry on the same phone.
5. Reopen Mesh Talk from the same icon or browser where you linked it to see the saved gateway. Clearing browser storage removes the local device keys and requires a new enrollment.

For a home LAN gateway, choose a stable hostname that the phone can resolve
on Wi-Fi. A multicast DNS name such as `desktop.local` requires both devices
to be on a network that forwards local multicast. Configure the reverse proxy
with a certificate trusted by the phone and valid for that exact hostname.
Open the gateway's HTTPS origin on the phone to check DNS and certificate
trust; an HTTP response from the gateway confirms the connection. Return to
the PWA, allow local network access if the browser prompts, and use a fresh
invitation. Keeping the hostname and port stable preserves the saved gateway
URL when the desktop's LAN address changes.

Browser pairing returns the account's signature on the phone's device key.
The account signing key and desktop login credentials stay on the native node.

Once linked, enter the other person's full 32-character device ID in
**Recipient device ID** and choose **Find recipient**. The gateway checks its
existing peer records and visibility policy. The phone verifies the gateway
and the recipient's signed exchange key and account binding before displaying
the name and account ID. The result identifies a device and makes no delivery
or current availability claim.

After verifying the recipient, enter a text message and choose **Queue message**.
The phone encrypts and signs the message and saves it with its updated session
in one local transaction. The preview retains up to 256 pending messages across
reloads. Choose **Send pending messages** to forward them through the linked
node. The phone removes an event from the queue after verifying the recipient
device's signature. If either native node goes offline, retry when both are
reachable. The same signed event is used on retry.

On the recipient desktop, reply in the account conversation. In the CLI, use
`/account-msg <phone-account-id> <text>`. On the phone select the same device
and choose **Check replies**. Each check retrieves up to eight messages and
keeps the latest 32 sent and received messages locally. This path requires a prior phone message
to introduce the phone's certified device identity to the recipient. Returning to the
open app repeats the last reply check for the selected conversation and route.

To revoke this gateway's access for a lost phone, enter
`/pwa-revoke <full-phone-device-id>` on the pairing node. This removes its
local HTTP grant. Revoke its grants separately at any configured post office.
A fresh one-time invitation is required to authorize the device again.

For offline custody, configure an approved office in **Post-office access**.
Choose **Deposit pending messages** to send through the selected office and
**Check post-office replies** to retrieve mail. The conversation distinguishes
queued messages, signed office custody, and recipient-confirmed delivery.
See [browser access and public post office](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/post-office-federation.md#browser-access-and-public-post-office)
for operator setup.

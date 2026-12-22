# Choose privacy and visibility controls

Device privacy, invisible mode and hidden contacts solve different problems.

## Protect the local screen

1. Open **More → Settings → Privacy & security**.
2. Select a device privacy preset, read its effects and choose **Apply preset**.
3. Review idle locking, locking when hidden, sensitive-copy confirmation and clipboard clearing.

The page also shows saved-login preferences and actual local-agent status, with
a link to manage its selected conversations. A preset selection takes effect
only after **Apply preset** succeeds. Weakening protections requires
[identity verification](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/features/privacy-controls.md#verify-sensitive-operations).

Use **More → Lock now** to hide chat content while background delivery continues. Unlock with the account password or supported configured device authentication.

## Use an authenticator app

Optional account two-factor authentication (TOTP) uses a six-digit authenticator code or a recovery code when prompted. To enable it:

1. Start setup and verify your identity. In Ente Auth, Google Authenticator or another authenticator, add an account and scan the QR code. For manual entry, expand the setup key.
2. Save the single-use recovery codes somewhere private. Choose **Download codes (.txt)** to select a file, or store them in your password manager. Confirm that you have saved them.
3. Enter the current six-digit Mesh-Talk code from your authenticator and confirm enrollment. If a code expires, enter the next one.

Trusted linked devices receive the account policy when they synchronize; an offline device can still have the earlier policy. See the [account authentication policy](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/decisions.md#optional-account-authentication-policy-uses-private-account-access).

## Send a message with concealed content

1. Write a text message or text reply, or prepare an image.
2. Open the protection control beside the composer and choose **Click to view** or **Verify to view**.
3. Send the text, or select, paste, drop or capture an image. The composer returns to **Normal** after acceptance.

The message stays visible as a placeholder. Choose its view button to reveal it
for 30 seconds, or **Hide** to conceal it sooner. Verify to view uses the existing
app-lock authentication: system authentication on macOS, and the Mesh-Talk login
password on other platforms. Each new reveal requires verification again.

Leaving the conversation or app also conceals the body. Notifications, reply
quotes and search do not expose it. Protected images have no ordinary thumbnail
or save action. Videos, generic files, folders and stickers do not support this
mode. All viewing devices need an updated app. This is repeatable temporary
viewing; it does not delete the message or prevent screenshots.

## Hide a received or sent message here

Right-click the message and choose **Hide on this device**. Click its placeholder
for a temporary view. Use **Remove local hiding** in the same menu to keep it
visible again. This also works for files, videos and stickers.

## Control network visibility

**Invisible mode** is under **Settings → Discovery & connections**, together with **Reply permissions**. Invisible mode suppresses public announcements; authorized contacts and existing groups have separate admission rules. It does not provide IP anonymity.

## Restrict private messages, calls and files to approved contacts

In **Settings → Discovery & connections**, enable **Approved contacts only** to restrict unsolicited personal messages, calls and file invitations. You can manually allow an account; starting a direct conversation also grants reply permission. A local account block overrides those permissions, including for devices verified as belonging to the blocked account. Rejected attempts do not create contact requests. Your existing history stays available. These settings apply on this device; joined groups and certified linked devices have separate access rules.

## Hide or delete a contact

**Privacy & security → Hidden contacts** changes your local lists and direct-message search. It does not block messages or remove shared groups.

**Delete contact** removes a contact across your linked devices as they synchronize. You choose separately whether to delete the chat history. The contact can be online or offline. To stop future direct contact, use **Block**. See [Delete a chat or its history](history.md).

## Further reference

[Privacy controls and limits](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/features/privacy-controls.md)

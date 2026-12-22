# Back up and restore your account

Create an encrypted archive and keep its recovery key separately.

## Create an encrypted backup

1. Open **More → Settings → History & backup → Create encrypted backup**.
2. Choose **Google Drive** or **Local file** as the destination.
3. On first use, save the recovery key separately, such as in a password manager, and confirm that you saved it. This is a one-time setup.
4. Choose **Back up now**. For a local backup, choose a new `.mtbackup` file. Complete the identity verification prompt and wait for the success message.

Later backups reuse the same key, protected in this local user's encrypted storage.
You can view it again in the backup dialog. Keep a separate copy for recovery after
losing your device. Older backups still need the original key used to create them.

## Move to another computer

Choose **Local file → Move to another computer** to include available,
unprotected chat attachments, account drafts, read state, contact preferences
and appearance data. Export and verification can pause messaging for longer.
If you choose 2 GiB parts, copy every part into one folder, keep the filenames
unchanged and open the `.mtbackup` file. Keep the recovery key separately.
Check the missing counts and open important files on the new computer before
removing anything from the old one. See [migration limits and space requirements](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/features/backup-recovery.md#move-to-another-computer).

## Use Google Drive

In a configured build, choose **Google Drive** as the backup destination and connect
through your browser once. After the one-time recovery-key setup, choose **Back up now**.
The app remembers the connection for later manual backups; reconnect if access is revoked.
To restore, choose **Google Drive** as the backup source on the signed-out recovery
screen, connect the same Google account, select a backup, enter its recovery key
and choose **Continue** to download and verify it.
Google sign-in does not replace the recovery key. Backups are manual and are stored
in Mesh-Talk's private Drive folder. Local-file backups remain available.

## Restore on a new installation

1. On the signed-out screen, choose **Restore from encrypted backup**.
2. Choose the archive and enter its matching recovery key.
3. Review the verified identity, date, content counts and any missing media.
4. Choose an unused local username and a new local password, confirm restore, then sign in.

The recovered installation keeps the key you entered encrypted locally for future
manual backups. Keep your separate copy for another recovery.

Restoring retains the account fingerprint but creates a new device fingerprint. It does not merge into an existing local profile or revoke a lost device. Future channel access can require the owner to invite the new device.

## Know what is excluded

Current backups include the local deletion records known when the backup was
created. Restore applies those records before importing history, so a linked
device offering an older copy cannot bring back a matching deleted message.
A backup taken before you deleted a message can still contain it. Older backup
formats (schemas 1–5) also lack these local deletion records. See
[Delete a chat or its history](history.md).

In standard backups, chat photos, videos, files and folders restore as cards, including items sent to yourself. Save any contents you need separately or retain a supported attachment in Favorites. Received peer avatars are included as part of peer profiles.

Backups include Favorites, their titles and notes, and retained Favorite attachments, even if the original chat history was cleared. Expired content stays unavailable. File cards without retained bytes remain visible; the preview reports missing Favorite files separately. Backups made before Favorites backup support contain no Favorites.

Backups exclude machine settings, device-only UI customizations, pending deliveries, old device keys and files outside Mesh-Talk's managed stores. There is no vendor password-reset or recovery service. To restore from an archive, you need both the archive and its matching recovery key.

## Further reference

[Complete backup and recovery guide](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/features/backup-recovery.md)

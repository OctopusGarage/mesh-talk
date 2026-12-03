# Check for and install updates

Check for updates on demand. Eligible installations can update and restart; a manual download is also available.

## Check and download

1. Open **More → About**.
2. Choose an **Update channel**: **Stable** is the default; **Nightly** lets you try recent changes that may contain bugs. The choice is saved on this device.
3. Choose **Check for updates**. Selecting a channel alone does not check or download anything.
4. Review the release notes. If **Update and restart** is available, choose it to download and verify the signed update. If a call or transfer delays installation, finish it and choose **Restart to update** when ready.
5. For a manual update, choose **Download update**, wait for size and SHA-256 verification, then choose **Show in Downloads**. If native installation fails, use **Download manually** to open the release page.

Switching back to Stable changes future checks; it does not automatically downgrade a Nightly installation. **Download Stable manually** opens the official Stable download if you want to return manually. Keep a backup before doing so. Stable and Nightly use the same local data directory.

## Install manually

Unzip the download, quit the running app, and install the package for your platform: DMG on macOS, EXE or MSI on Windows, or the supported Linux package. Updates preserve the local data directory.

Keep an [encrypted backup](backup.md) and recovery key before a major upgrade. If GitHub is unreachable or has no matching package, use the retry guidance or release-page link shown in About.

## Further reference

[Install and update guide](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/updates.md)

# Check for and install updates

Eligible desktop installations check and download in the background by default.
Open the sidebar update indicator to see progress or restart when ready. You can
close the panel and keep chatting. In **More → About**, choose **Background updates**
to switch to automatic checks only or manual updates.

## Check and download

1. Open **More → About**.
2. Choose an **Update channel**: **Stable** is the default; **Nightly** lets you try recent changes that may contain bugs. The choice is saved on this device.
3. Choose **Check for updates**. Selecting a channel alone does not check or download anything.
4. Review the changes. Choose **Show more changes** for additional items. Upgrade notices and known issues stay visible.
5. Open **View release page** or **Download manually** for the complete notes, then choose the update action offered for your installation.

- **Download update** prepares the signed update. Choose **Restart to update** to install it. If a call or transfer delays installation, finish it and choose **Restart to update** when ready. **Download manually** opens the release page if you prefer a manual installation or need to retry after an installer error.
- On manual-only installations, **Download update** downloads the release ZIP and verifies its size and SHA-256 digest. Choose **Show in Downloads**, then follow the manual steps below.

Switching back to Stable changes future checks; it does not automatically downgrade a Nightly installation. **Download Stable manually** opens the official Stable download if you want to return manually. Keep a backup before doing so. Stable and Nightly use the same local data directory.

## Install manually

Unzip the download, quit the running app, and install the package for your platform: DMG on macOS, EXE or MSI on Windows, or the supported Linux package. Updates preserve the local data directory.

Keep an [encrypted backup](backup.md) and recovery key before a major upgrade. If GitHub is unreachable or has no matching package, use the retry guidance or release-page link shown in About.

## Further reference

[Install and update guide](https://github.com/OctopusGarage/mesh-talk/blob/main/docs/updates.md)

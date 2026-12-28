### Download Mesh-Talk `__TAG__`

Choose one ZIP for your computer. On a Mac with an M-series chip, choose **Apple Silicon**.
On Windows or Linux with an Intel or AMD processor, choose **x64**.

| System | Desktop ZIP |
| --- | --- |
| **macOS** | [Apple Silicon](https://github.com/__REPOSITORY__/releases/download/__TAG__/mesh-talk___TAG___macos_arm64.zip) · [Intel](https://github.com/__REPOSITORY__/releases/download/__TAG__/mesh-talk___TAG___macos_x86_64.zip) |
| **Windows** | [x64](https://github.com/__REPOSITORY__/releases/download/__TAG__/mesh-talk___TAG___windows_x86_64.zip) · [ARM64](https://github.com/__REPOSITORY__/releases/download/__TAG__/mesh-talk___TAG___windows_arm64.zip) |
| **Linux** | [x64](https://github.com/__REPOSITORY__/releases/download/__TAG__/mesh-talk___TAG___linux_x86_64.zip) · [ARM64](https://github.com/__REPOSITORY__/releases/download/__TAG__/mesh-talk___TAG___linux_aarch64.zip) |

**Updating?** Quit Mesh-Talk first. Replacing the app keeps your local account,
history and installed packs in `~/.mesh-talk`.

<!-- mesh-talk:changes:start -->

__RELEASE_HIGHLIGHTS__

<!-- mesh-talk:changes:end -->

### Install and get started

**Verify the ZIP before opening it.** If verification fails, discard it and download
a fresh copy from this release. macOS and Windows may show a publisher warning.

<details>
<summary>Verifying your download</summary>

Download the matching `.zip.bundle` alongside the ZIP. Replace `<os>_<arch>` in
the commands with the suffix from your ZIP filename, such as `macos_arm64`.
Run the signature and provenance checks in the download directory.

**1. Cosign signature** (Sigstore keyless — proves the zip is the one CI produced):

```sh
cosign verify-blob \
  --bundle mesh-talk___TAG___<os>_<arch>.zip.bundle \
  --certificate-identity 'https://github.com/__REPOSITORY__/.github/workflows/release.yml@__SOURCE_REF__' \
  --certificate-oidc-issuer https://token.actions.githubusercontent.com \
  mesh-talk___TAG___<os>_<arch>.zip
```

**2. SLSA build provenance** (binds the archive to this workflow, source ref `__SOURCE_REF__` and exact commit `__SOURCE_SHA__`):

```sh
gh attestation verify mesh-talk___TAG___<os>_<arch>.zip --repo '__REPOSITORY__' \
  --source-ref '__SOURCE_REF__' --source-digest '__SOURCE_SHA__' \
  --signer-workflow '__REPOSITORY__/.github/workflows/release.yml' \
  --deny-self-hosted-runners
```

**3. Checksum** — unzip the archive and open the extracted `release/` directory.
Run the check there, alongside `SHA256SUMS`:

- macOS / Linux: `shasum -a 256 -c SHA256SUMS`
- Windows (PowerShell): `Get-FileHash .\<file> -Algorithm SHA256` and compare to `SHA256SUMS`

Automatic updates use separate assets. When enabled, `UPDATER_SHA256SUMS`
inside the authenticated ZIP binds those assets to this release. You can skip
update and patch files for a manual install.

**4. SBOM** — `mesh-talk.cdx.json` is the full CycloneDX dependency inventory for auditing.

</details>

Unzip the verified download and choose the installer for your system.

- **macOS** — Open the DMG, drag `mesh-talk.app` to **Applications** and launch it there.
- **Windows** — Run the EXE installer. Use the MSI for managed deployments.
- **Linux** — Install the DEB or RPM, or run `chmod +x *.AppImage` and open the AppImage.

<details>
<summary>First launch on macOS or Windows</summary>

These builds lack a commercial publisher signature. Complete **Verifying your download**
above before proceeding. Follow your organization's device policy.

- **macOS:** After verifying the download, move `mesh-talk.app` to Applications
  and try opening it. For an unidentified-developer warning, use **System
  Settings → Privacy & Security → Open Anyway** if offered. If macOS reports
  the verified app as “damaged”, quit the app and run this in Terminal, then
  reopen it. The full path selects Apple's tool even if Homebrew or Conda
  supplies another version.

  ```sh
  /usr/bin/xattr -dr com.apple.quarantine /Applications/mesh-talk.app
  ```

- **Windows:** If SmartScreen warns that the verified installer has an
  unrecognized publisher, choose **More info → Run anyway** if your device
  policy allows it.

[Troubleshoot installation](https://github.com/__REPOSITORY__/blob/__TAG__/docs/operations/troubleshooting-guide.md#platform-specific-issues)

</details>

<details>
<summary>Install or update with AI</summary>

Copy this request into an assistant that can run commands on your computer.

```text
Install Mesh-Talk __TAG__ on this computer using this release:
https://github.com/__REPOSITORY__/releases/tag/__TAG__

Check my OS, processor and installed version. Stop if this version is installed.
Ask before downgrading. Choose the matching desktop ZIP. Follow the release's
signature, provenance and checksum instructions. Stop if any check fails or
cannot run. Ask before changing security settings. Quit the app before updating,
preserve my account and data, and confirm the installed version.
```

</details>

On your first launch, choose **Create identity** and keep your password safe.
Connect to a colleague on the same reachable LAN and
[verify their identity](https://github.com/__REPOSITORY__/blob/__TAG__/docs/help/topics/verify-contact.md)
before sharing private information.

<details>
<summary>Host a post office for offline delivery</summary>

Choose a headless relay ZIP for an always-on machine. Desktop users can skip this step.

| System | Relay ZIP |
| --- | --- |
| **macOS** | [Apple Silicon](https://github.com/__REPOSITORY__/releases/download/__TAG__/mesh-talk-post-office___TAG___macos_arm64.zip) · [Intel](https://github.com/__REPOSITORY__/releases/download/__TAG__/mesh-talk-post-office___TAG___macos_x86_64.zip) |
| **Windows** | [x64](https://github.com/__REPOSITORY__/releases/download/__TAG__/mesh-talk-post-office___TAG___windows_x86_64.zip) · [ARM64](https://github.com/__REPOSITORY__/releases/download/__TAG__/mesh-talk-post-office___TAG___windows_arm64.zip) |
| **Linux** | [x64](https://github.com/__REPOSITORY__/releases/download/__TAG__/mesh-talk-post-office___TAG___linux_x86_64.zip) · [ARM64](https://github.com/__REPOSITORY__/releases/download/__TAG__/mesh-talk-post-office___TAG___linux_aarch64.zip) |

Each relay ZIP contains `mesh-talk-node`, a setup guide and `SHA256SUMS` (plus a
Windows service installer script on Windows). Its `.zip.bundle` signature and
build provenance are verified by the release workflow along with the app packages.

<!-- STABLE_ONLY_START -->
For Linux Docker Engine, the same verified Linux binaries are also published as
`__CONTAINER_IMAGE__:__TAG__` for `linux/amd64` and
`linux/arm64`. Run it with host networking, a persistent data directory, and
an owner-only password file. See the [post-office package and container guide](https://github.com/__REPOSITORY__/blob/__TAG__/docs/post-office-release.md).
<!-- STABLE_ONLY_END -->

Follow the [deployment guide](https://github.com/__REPOSITORY__/blob/__TAG__/docs/operations/deployment-guide.md#running-the-node)
to configure a dedicated profile, password file and listening ports. The relay
stores encrypted event wrappers and can observe routing metadata and timing.
[Review relay privacy](https://github.com/__REPOSITORY__/blob/__TAG__/docs/network/post-office-metadata-privacy.md).

</details>

---

[User guide](https://github.com/__REPOSITORY__/blob/__TAG__/docs/help/README.md) ·
[Changelog](https://github.com/__REPOSITORY__/blob/__TAG__/CHANGELOG.md) ·
[Architecture](https://github.com/__REPOSITORY__/blob/__TAG__/docs/ARCHITECTURE.md) ·
[Security](https://github.com/__REPOSITORY__/blob/main/SECURITY.md)

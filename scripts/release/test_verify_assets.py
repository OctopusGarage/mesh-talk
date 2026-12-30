"""Exercise real archives; cryptographic signatures are checked separately by CI."""

import hashlib
import json
import io
import tarfile
import plistlib
import subprocess
import tempfile
import sys
import unittest
import struct
import zlib
import zipfile
from pathlib import Path

from verify_assets import mac_updater_metadata, archive_member, elf_fingerprint, native_metadata, normalize_bundle_markers, verify_directory, verify_post_office_binary


class ReleaseAssetsTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix="mesh-talk-assets-")
        self.addCleanup(self.temp.cleanup)
        self.root = Path(self.temp.name)
        self.entries = {}
        self.standalone = {}
        for platform, extensions in {
            "macos_arm64": ["dmg"], "macos_x86_64": ["dmg"],
            "windows_x86_64": ["exe", "msi"],
            "windows_arm64": ["exe", "msi"],
            "linux_x86_64": ["deb", "rpm", "AppImage"],
            "linux_aarch64": ["deb", "rpm", "AppImage"],
        }.items():
            entries = {f"release/installer 0.1.5.{ext}": b"installer bytes" for ext in extensions}
            self.entries[platform] = entries
            self.standalone[platform] = {}
            self.write_archive(platform)
            (self.root / (self.name(platform) + ".bundle")).write_text('{"mediaType":"application/vnd.dev.sigstore.bundle.v0.3+json"}')
            self.write_post_office_archive(platform)
            (self.root / (self.post_office_name(platform) + ".bundle")).write_text('{"mediaType":"application/vnd.dev.sigstore.bundle.v0.3+json"}')
        (self.root / "mesh-talk.cdx.json").write_text(json.dumps({"bomFormat": "CycloneDX", "components": [{"name": "mesh-talk"}]}))

    @staticmethod
    def name(platform):
        return f"mesh-talk_v0.1.5_{platform}.zip"

    def write_archive(self, platform, checksums=None, updater_checksums=None):
        entries = self.entries[platform]
        if checksums is None:
            checksums = "".join(f"{hashlib.sha256(data).hexdigest()}  ./{name.removeprefix('release/')}\n" for name, data in entries.items() if name.count("/") == 1)
        with zipfile.ZipFile(self.root / self.name(platform), "w", compression=zipfile.ZIP_DEFLATED) as archive:
            for name, data in entries.items():
                archive.writestr(name, data)
            archive.writestr("release/SHA256SUMS", checksums)
            if self.standalone[platform]:
                if updater_checksums is None:
                    updater_checksums = "".join(f"{hashlib.sha256(data).hexdigest()}  ./{name.removeprefix('release/')}\n" for name, data in self.standalone[platform].items())
                archive.writestr("release/UPDATER_SHA256SUMS", updater_checksums)

    @staticmethod
    def post_office_name(platform):
        return f"mesh-talk-post-office_v0.1.5_{platform}.zip"

    def write_post_office_archive(self, platform, entries=None, checksums=None):
        binary = "mesh-talk-node.exe" if platform.startswith("windows_") else "mesh-talk-node"
        entries = entries or {
            f"release/{binary}": b"relay binary",
            "release/README.md": b"installation guide",
            **({"release/install-post-office-windows.ps1": b"installer"} if platform.startswith("windows_") else {}),
        }
        if checksums is None:
            checksums = "".join(f"{hashlib.sha256(data).hexdigest()}  ./{name.removeprefix('release/')}\n" for name, data in entries.items())
        with zipfile.ZipFile(self.root / self.post_office_name(platform), "w") as archive:
            for name, data in entries.items():
                archive.writestr(name, data)
            archive.writestr("release/SHA256SUMS", checksums)

    def verify(self):
        # Structural tests intentionally use non-executable installer fixtures.
        # The CLI's production path always validates native installer metadata.
        return verify_directory(self.root, "v0.1.5", "0.1.5", check_installers=False)

    def test_nightly_identity_keeps_native_base_version_and_full_asset_matrix(self):
        tag = "v0.1.5-nightly.123.2"
        for asset in list(self.root.iterdir()):
            if "v0.1.5" in asset.name:
                asset.rename(asset.with_name(asset.name.replace("v0.1.5", tag)))
        self.assertEqual(len(verify_directory(self.root, tag, "0.1.5", check_installers=False)), 12)
        for invalid in ("v0.1.5-nightly.0.1", "v0.1.5-nightly.123.01", "v0.1.5-beta.1"):
            with self.assertRaisesRegex(ValueError, "invalid artifact tag"):
                verify_directory(self.root, invalid, "0.1.5", check_installers=False)

    def test_complete_release(self):
        self.assertEqual(len(self.verify()), 12)

    def test_standalone_linux_installers_are_complete_and_match_signed_zip(self):
        with self.assertRaisesRegex(ValueError, "incomplete or unexpected asset set"):
            verify_directory(self.root, "v0.1.5", "0.1.5", check_installers=False,
                             require_linux_downloads=True)
        for platform in ("linux_aarch64", "linux_x86_64"):
            for name, payload in self.entries[platform].items():
                ext = name.rsplit(".", 1)[1]
                (self.root / f"mesh-talk-installer_v0.1.5_{platform}.{ext}").write_bytes(payload)
        self.assertEqual(len(self.verify()), 12)
        path = self.root / "mesh-talk-installer_v0.1.5_linux_x86_64.deb"
        path.write_bytes(b"foreign installer")
        with self.assertRaisesRegex(ValueError, "standalone installer differs"):
            self.verify()
        path.unlink()
        with self.assertRaisesRegex(ValueError, "incomplete or unexpected asset set"):
            self.verify()

    def test_standalone_linux_downloads_reuse_the_appimage_updater(self):
        self.add_updater_assets()
        for platform in ("linux_aarch64", "linux_x86_64"):
            for ext in ("deb", "rpm"):
                (self.root / f"mesh-talk-installer_v0.1.5_{platform}.{ext}").write_bytes(
                    self.entries[platform][f"release/installer 0.1.5.{ext}"])
        self.assertEqual(len(self.verify()), 12)
        (self.root / "mesh-talk-installer_v0.1.5_linux_x86_64.AppImage").write_bytes(b"installer bytes")
        with self.assertRaisesRegex(ValueError, "incomplete or unexpected asset set"):
            self.verify()

    def add_updater_assets(self):
        for platform in self.entries:
            extension = "app.tar.gz" if platform.startswith("macos_") else "nsis.exe" if platform.startswith("windows_") else "AppImage"
            name = f"mesh-talk-update_v0.1.5_{platform}.{extension}"
            data = b"signed updater payload" if platform.startswith("macos_") else b"installer bytes"
            for file, data in ((name, data), (name + ".sig", b"version-bound signature")):
                (self.root / file).write_bytes(data)
                self.standalone[platform]["release/" + file] = data
            self.write_archive(platform)

    def test_standalone_updater_assets_must_match_the_signed_checksum_manifest(self):
        self.add_updater_assets()
        self.assertEqual(len(self.verify()), 12)
        path = next(self.root.glob("mesh-talk-update_*.sig"))
        path.write_bytes(b"substituted signature")
        with self.assertRaisesRegex(ValueError, "updater checksum mismatch"):
            self.verify()

    def test_updater_payloads_must_not_be_duplicated_in_manual_installers(self):
        self.add_updater_assets()
        platform = "macos_arm64"
        name, data = next(iter(self.standalone[platform].items()))
        self.entries[platform][name] = data
        self.write_archive(platform)
        with self.assertRaisesRegex(ValueError, "unexpected installer set"):
            self.verify()

    def test_standalone_roles_cannot_be_omitted_from_the_signed_manifest(self):
        self.add_updater_assets()
        platform = "macos_arm64"
        self.standalone[platform].clear()
        self.write_archive(platform)
        with self.assertRaisesRegex(ValueError, "checksum manifest"):
            self.verify()

    def test_updater_manifest_requires_exact_bounded_role_entries(self):
        self.add_updater_assets()
        platform = "macos_arm64"
        lines = [f"{hashlib.sha256(data).hexdigest()}  ./{name.removeprefix('release/')}\n" for name, data in self.standalone[platform].items()]
        for manifest in ("", lines[0], "".join(lines + [lines[0]]), "".join(lines) + "0" * 64 + "  ./unknown\n", "x" * (64 * 1024 + 1)):
            with self.subTest(manifest_length=len(manifest)):
                self.write_archive(platform, updater_checksums=manifest)
                with self.assertRaisesRegex(ValueError, "checksum"):
                    self.verify()

    def test_windows_and_linux_updaters_still_match_the_native_installer(self):
        for platform in ("windows_x86_64", "windows_arm64", "linux_x86_64", "linux_aarch64"):
            with self.subTest(platform=platform):
                self.add_updater_assets()
                name = next(name for name in self.standalone[platform] if not name.endswith(".sig"))
                data = b"different but consistently checksummed native installer"
                self.standalone[platform][name] = data
                (self.root / name.removeprefix("release/")).write_bytes(data)
                self.write_archive(platform)
                with self.assertRaisesRegex(ValueError, "updater must match native installer"):
                    self.verify()

    def test_macos_manual_package_budget_rejects_oversized_compressible_installers(self):
        self.entries["macos_arm64"] = {"release/installer.dmg": b"\0" * (24 * 1024**2 + 1)}
        self.write_archive("macos_arm64")
        with self.assertRaisesRegex(ValueError, "macOS .*size budget"):
            self.verify()

    def test_macos_outer_zip_and_checksum_manifest_have_independent_budgets(self):
        path = self.root / self.name("macos_x86_64")
        with path.open("ab") as archive:
            archive.write(b"\0" * (24 * 1024**2))
        with self.assertRaisesRegex(ValueError, "macOS ZIP exceeds size budget"):
            self.verify()
        self.write_archive("macos_x86_64")
        self.write_archive("macos_arm64", "x" * (64 * 1024 + 1))
        with self.assertRaisesRegex(ValueError, "checksum manifest exceeds size limit"):
            self.verify()

    def test_macos_standalone_updater_remains_bound_to_the_dmg_executable(self):
        from unittest.mock import patch
        self.add_updater_assets()
        def native(path, extension, version, platform):
            return {"macho": "expected", "iconKit": "expected"} if extension == "dmg" else {"elf": "expected", "tsnet": "expected"}
        def updater(source, version, platform):
            self.assertEqual(source.read(), b"signed updater payload")
            return {"macho": "expected", "iconKit": "expected"}
        with patch("verify_assets.native_metadata", side_effect=native), patch("verify_assets.verify_post_office_archive"), patch("verify_assets.mac_updater_metadata", side_effect=updater):
            self.assertEqual(len(verify_directory(self.root, "v0.1.5", "0.1.5")), 12)
        with patch("verify_assets.native_metadata", side_effect=native), patch("verify_assets.verify_post_office_archive"), patch("verify_assets.mac_updater_metadata", return_value={"macho": "different"}):
            with self.assertRaisesRegex(ValueError, "updater/versioned DMG executable mismatch"):
                verify_directory(self.root, "v0.1.5", "0.1.5")
        with patch("verify_assets.native_metadata", side_effect=native), patch("verify_assets.verify_post_office_archive"), patch("verify_assets.mac_updater_metadata", return_value={"macho": "expected", "iconKit": "different"}):
            with self.assertRaisesRegex(ValueError, "icon kit"):
                verify_directory(self.root, "v0.1.5", "0.1.5")

    def test_all_standalone_role_bytes_are_authenticated_by_the_signed_manifest(self):
        self.add_delta_assets()
        for name, original in self.standalone["macos_arm64"].items():
            with self.subTest(role=name):
                path = self.root / name.removeprefix("release/")
                path.write_bytes(bytes([original[0] ^ 1]) + original[1:])
                try:
                    with self.assertRaises(ValueError):
                        self.verify()
                finally:
                    path.write_bytes(original)
        self.assertEqual(len(self.verify()), 12)

    def test_updater_assets_require_the_complete_platform_matrix(self):
        self.add_updater_assets()
        next(self.root.glob("mesh-talk-update_*.AppImage")).unlink()
        with self.assertRaisesRegex(ValueError, "asset set"):
            self.verify()

    def test_macos_updater_checks_version_architecture_and_executable_mode(self):
        plugin = "mesh-talk.app/Contents/PlugIns/MeshTalkTile.docktileplugin/Contents/"
        identifier = "com.mesh-talk.desktop"
        def png(side):
            def chunk(kind, data):
                return len(data).to_bytes(4, "big") + kind + data + zlib.crc32(kind + data).to_bytes(4, "big")
            raw = (b"\0" + b"\x11\x22\x33\xff" * side) * side
            return (b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", struct.pack(">IIBBBBB", side, side, 8, 6, 0, 0, 0))
                    + chunk(b"IDAT", zlib.compress(raw)) + chunk(b"IEND", b""))
        launcher = b"".join(kind + (len(image) + 8).to_bytes(4, "big") + image
                            for kind, image in ((b"ic09", png(512)), (b"ic10", png(1024))))
        launcher = b"icns" + (len(launcher) + 8).to_bytes(4, "big") + launcher
        helper = "mesh-talk.app/Contents/MacOS/mesh-talk-net-tailscale"
        notices = "mesh-talk.app/Contents/Resources/Tailscale-NOTICES.txt"
        signed_helper = b"\xcf\xfa\xed\xfe" + (0x0100000C).to_bytes(4, "little") + b"tsnet"
        pin = hashlib.sha256(signed_helper).hexdigest().encode()
        def bundle(version="0.1.5", cpu=0x0100000C, mode=0o755, missing=None, linked_parent=False,
                   child=signed_helper, child_mode=0o755):
            result = io.BytesIO()
            with tarfile.open(fileobj=result, mode="w:gz") as archive:
                if linked_parent:
                    parent = plugin + "Resources"
                    if linked_parent == "dot":
                        parent = parent.replace("/Contents/Resources", "/Contents/./Resources")
                    elif linked_parent == "double":
                        parent = parent.replace("/Contents/Resources", "/Contents//Resources")
                    link = tarfile.TarInfo(parent)
                    link.type = tarfile.SYMTYPE
                    link.linkname = "/tmp/foreign-artwork"
                    archive.addfile(link)
                records = [
                    ("mesh-talk.app/Contents/Info.plist", plistlib.dumps({"CFBundleShortVersionString": version, "CFBundleVersion": version, "CFBundleExecutable": "mesh-talk", "CFBundleIconFile": "icon.icns", "CFBundleIdentifier": identifier, "NSDockTilePlugIn": "MeshTalkTile.docktileplugin"}), 0o644),
                    ("mesh-talk.app/Contents/Resources/icon.icns", launcher, 0o644),
                    ("mesh-talk.app/Contents/MacOS/mesh-talk", b"\xcf\xfa\xed\xfe" + cpu.to_bytes(4, "little") + pin, mode),
                    (helper, child, child_mode),
                    (notices, b"tailscale.com v1.2.3\nBSD license", 0o644),
                    (plugin + "Info.plist", plistlib.dumps({"CFBundleIdentifier": identifier + ".tile", "MeshTalkHostIdentifier": identifier, "CFBundleVersion": version, "CFBundlePackageType": "BNDL", "NSPrincipalClass": "MeshTalkTile", "CFBundleExecutable": "MeshTalkTile"}), 0o644),
                    (plugin + "MacOS/MeshTalkTile", b"\xcf\xfa\xed\xfe" + cpu.to_bytes(4, "little"), 0o755),
                    (plugin + "_CodeSignature/CodeResources", b"signature fixture", 0o644),
                ]
                for preset in ("classic", "glacier", "aurora", "graphite", "sorbet", "pearl", "pine"):
                    records.append((plugin + f"Resources/{preset}.png", png(512), 0o644))
                for name, data, permissions in records:
                    if name == missing:
                        continue
                    member = tarfile.TarInfo(name)
                    member.size = len(data)
                    member.mode = permissions
                    archive.addfile(member, io.BytesIO(data))
            result.seek(0)
            return result
        self.assertIn("macho", mac_updater_metadata(bundle(), "0.1.5", "macos_arm64"))
        self.assertIn("iconKit", mac_updater_metadata(bundle(), "0.1.5", "macos_arm64"))
        for source in (bundle(missing=helper), bundle(missing=notices), bundle(child_mode=0o644),
                       bundle(child=signed_helper + b"changed")):
            with self.assertRaises(ValueError):
                mac_updater_metadata(source, "0.1.5", "macos_arm64")
        self.assertEqual(mac_updater_metadata(bundle(), "0.1.5", "macos_arm64")["tsnet"][0], pin.decode())
        for alias in (True, "dot", "double"):
            with self.subTest(linked_parent=alias), self.assertRaises(ValueError):
                mac_updater_metadata(bundle(linked_parent=alias), "0.1.5", "macos_arm64")
        for missing in (plugin + "MacOS/MeshTalkTile", plugin + "Resources/glacier.png", plugin + "Resources/pine.png", plugin + "_CodeSignature/CodeResources"):
            with self.subTest(missing=missing), self.assertRaises(ValueError):
                mac_updater_metadata(bundle(missing=missing), "0.1.5", "macos_arm64")
        for source in (bundle(version="0.1.4"), bundle(cpu=0x01000007), bundle(mode=0o644)):
            with self.assertRaises(ValueError):
                mac_updater_metadata(source, "0.1.5", "macos_arm64")

    def test_macos_archive_needs_only_the_dmg(self):
        for platform in ("macos_arm64", "macos_x86_64"):
            with zipfile.ZipFile(self.root / self.name(platform)) as archive:
                self.assertEqual(
                    {name for name in archive.namelist() if not name.endswith("SHA256SUMS")},
                    {"release/installer 0.1.5.dmg"},
                )
        self.assertEqual(len(self.verify()), 12)

    def test_installers_must_agree_on_embedded_tailscale(self):
        from unittest.mock import patch
        for different in ("rpm", "AppImage", "msi"):
            def native(path, extension, version, platform):
                return {"elf": "same", "tsnet": "other" if extension == different else "expected"}
            with self.subTest(different=different), patch("verify_assets.native_metadata", side_effect=native), \
                    patch("verify_assets.verify_post_office_archive"), self.assertRaisesRegex(ValueError, "Tailscale"):
                verify_directory(self.root, "v0.1.5", "0.1.5")

    def test_missing_post_office_archive(self):
        (self.root / self.post_office_name("linux_x86_64")).unlink()
        with self.assertRaisesRegex(ValueError, "asset set"):
            self.verify()

    def test_post_office_archive_requires_exact_files_and_checksums(self):
        self.write_post_office_archive("windows_x86_64", entries={
            "release/mesh-talk-node.exe": b"relay binary",
            "release/README.md": b"installation guide",
        })
        with self.assertRaisesRegex(ValueError, "post-office.*contents"):
            self.verify()
        self.write_post_office_archive("windows_x86_64", checksums=f"{'0' * 64}  ./mesh-talk-node.exe\n")
        with self.assertRaisesRegex(ValueError, "post-office.*checksum"):
            self.verify()

    def test_post_office_binary_architecture(self):
        mac = b"\xcf\xfa\xed\xfe" + (0x01000007).to_bytes(4, "little")
        verify_post_office_binary(mac, "macos_x86_64")
        with self.assertRaisesRegex(ValueError, "architecture"):
            verify_post_office_binary(mac, "macos_arm64")
        linux = bytearray(64)
        linux[:6] = b"\x7fELF\x02\x01"
        linux[18:20] = b"\xb7\0"
        verify_post_office_binary(linux, "linux_aarch64")
        with self.assertRaisesRegex(ValueError, "architecture"):
            verify_post_office_binary(linux, "linux_x86_64")
        windows = bytearray(128)
        windows[:2] = b"MZ"
        windows[0x3C:0x40] = (80).to_bytes(4, "little")
        windows[80:86] = b"PE\0\0\x64\xaa"
        verify_post_office_binary(windows, "windows_arm64")
        with self.assertRaisesRegex(ValueError, "architecture"):
            verify_post_office_binary(windows, "windows_x86_64")

    @unittest.skipIf(sys.platform == "win32", "container preparation runs on the Linux release runner")
    def test_container_input_requires_verified_linux_zip_hashes(self):
        input_dir = self.root / "container-input"
        input_dir.mkdir()
        lines = []
        for platform in ("linux_x86_64", "linux_aarch64"):
            name = self.post_office_name(platform)
            archive = input_dir / name
            with zipfile.ZipFile(archive, "w") as output:
                output.writestr("release/mesh-talk-node", platform.encode())
            lines.append(f"{hashlib.sha256(archive.read_bytes()).hexdigest()}  workflow-assets/{name}\n")
        evidence = self.root / "verification.txt"
        evidence.write_text("".join(lines))
        script = Path(__file__).with_name("prepare-post-office-container.sh")
        command = ["bash", str(script), str(input_dir), str(evidence), "v0.1.5"]
        subprocess.run(command, cwd=self.root, check=True, capture_output=True)
        for platform, arch in (("linux_x86_64", "amd64"), ("linux_aarch64", "arm64")):
            binary = (self.root / "services" / "native-post-office" / "container"
                      / "binaries" / arch / "mesh-talk-node")
            self.assertEqual(binary.read_bytes(), platform.encode())
        with (input_dir / self.post_office_name("linux_aarch64")).open("ab") as output:
            output.write(b"tampered")
        self.assertNotEqual(subprocess.run(command, cwd=self.root, capture_output=True).returncode, 0)

    def test_rejects_extra_legacy_edition(self):
        (self.root / "mesh-talk_v0.1.5_windows_arm64_lite.zip").write_bytes(b"legacy")
        with self.assertRaisesRegex(ValueError, "asset set"):
            self.verify()

    def test_missing_platform(self):
        (self.root / self.name("windows_x86_64")).unlink()
        with self.assertRaisesRegex(ValueError, "asset set"):
            self.verify()

    def test_missing_arm_platform(self):
        (self.root / self.name("linux_aarch64")).unlink()
        with self.assertRaisesRegex(ValueError, "asset set"):
            self.verify()

    def test_missing_bundle(self):
        (self.root / (self.name("linux_x86_64") + ".bundle")).unlink()
        with self.assertRaisesRegex(ValueError, "asset set"):
            self.verify()

    def test_extra_asset(self):
        (self.root / "old.zip").write_bytes(b"stale")
        with self.assertRaisesRegex(ValueError, "asset set"):
            self.verify()

    def test_blank_checksums(self):
        self.write_archive("windows_x86_64", "\n\n")
        with self.assertRaisesRegex(ValueError, "checksum"):
            self.verify()

    def test_partial_checksums(self):
        self.write_archive("windows_x86_64", f"{hashlib.sha256(b'installer bytes').hexdigest()}  ./installer 0.1.5.exe\n")
        with self.assertRaisesRegex(ValueError, "checksum"):
            self.verify()

    def test_wrong_hash(self):
        self.write_archive("macos_arm64", f"{'0' * 64}  ./installer 0.1.5.dmg\n")
        with self.assertRaisesRegex(ValueError, "checksum"):
            self.verify()

    def test_duplicate_checksum(self):
        line = f"{hashlib.sha256(b'installer bytes').hexdigest()}  ./installer 0.1.5.dmg\n"
        self.write_archive("macos_arm64", line * 2)
        with self.assertRaisesRegex(ValueError, "checksum"):
            self.verify()

    def test_binary_mode_checksums(self):
        self.write_archive("macos_arm64", f"{hashlib.sha256(b'installer bytes').hexdigest()} *./installer 0.1.5.dmg\r\n")
        self.verify()

    def test_missing_installer_format(self):
        self.entries["linux_x86_64"].pop("release/installer 0.1.5.rpm")
        self.write_archive("linux_x86_64")
        with self.assertRaisesRegex(ValueError, "installer"):
            self.verify()

    def test_path_traversal(self):
        self.entries["macos_arm64"]["release/../outside"] = b"bad"
        self.write_archive("macos_arm64")
        with self.assertRaisesRegex(ValueError, "archive path"):
            self.verify()

    def test_duplicate_archive_member(self):
        with self.assertWarnsRegex(UserWarning, "Duplicate name"), zipfile.ZipFile(self.root / self.name("windows_x86_64"), "a") as archive:
            archive.writestr("release/SHA256SUMS", "bad")
        with self.assertRaisesRegex(ValueError, "duplicate"):
            self.verify()

    def test_installer_symlink(self):
        path = self.root / self.name("windows_x86_64")
        with zipfile.ZipFile(path, "a") as archive:
            member = zipfile.ZipInfo("release/link.exe")
            member.create_system = 3
            member.external_attr = 0o120777 << 16
            archive.writestr(member, "installer 0.1.5.exe")
        with self.assertRaisesRegex(ValueError, "symlink"):
            self.verify()

    def test_duplicate_macos_app_is_rejected(self):
        self.entries["macos_arm64"]["release/mesh-talk.app/Contents/MacOS/mesh-talk"] = b"app"
        self.write_archive("macos_arm64")
        with self.assertRaisesRegex(ValueError, "unexpected installer archive content"):
            self.verify()

    def test_empty_sbom(self):
        (self.root / "mesh-talk.cdx.json").write_text('{"bomFormat":"CycloneDX","components":[]}')
        with self.assertRaisesRegex(ValueError, "SBOM"):
            self.verify()

    def test_cli_cannot_disable_metadata_validation(self):
        import subprocess
        result = subprocess.run([sys.executable, "-B", str(Path(__file__).with_name("verify_assets.py")), str(self.root), "--tag", "v0.1.5", "--version", "0.1.5"], capture_output=True)
        self.assertNotEqual(result.returncode, 0)

    def test_nsis_bootstrapper_can_be_x86_for_an_x64_application(self):
        from unittest.mock import patch
        for machine in (b"\x4c\x01", b"\x64\x86"):
            header = bytearray(72)
            header[:2] = b"MZ"
            header[0x3C:0x40] = (64).to_bytes(4, "little")
            header[64:70] = b"PE\0\0" + machine
            path = self.root / "bootstrapper.exe"
            path.write_bytes(header)
            metadata = json.dumps([{"ProductVersion": "0.1.5.0", "FileVersion": "0.1.5.0"}])
            with patch("verify_assets.subprocess.check_output", return_value=metadata), \
                    patch("verify_assets.windows_identity", return_value=("helper", "notices")) as identity:
                native_metadata(path, "exe", "0.1.5", "windows_x86_64")
                identity.assert_called_once_with(path, "windows_x86_64", False)

    def test_non_dmg_file_is_rejected(self):
        path = self.root / "fake.dmg"
        path.write_bytes(b"not a disk image")
        with self.assertRaisesRegex(ValueError, "DMG"):
            native_metadata(path, "dmg", "0.1.5")

    def test_wrong_native_package_metadata_is_rejected(self):
        from unittest.mock import patch
        path = self.root / "fixture"
        path.write_bytes(b"installer")
        for extension, output in [("deb", "0.1.4"), ("rpm", "0.1.4\nx86_64"), ("msi", "ProductVersion\t0.1.4")]:
            with self.subTest(extension=extension), patch("verify_assets.subprocess.check_output", return_value=output):
                with self.assertRaisesRegex(ValueError, "version"):
                    native_metadata(path, extension, "0.1.5")

    def test_wrong_native_package_architecture_is_rejected(self):
        from unittest.mock import patch
        path = self.root / "fixture"
        path.write_bytes(b"installer")
        for extension, outputs in [("deb", ["0.1.5", "arm64"]), ("rpm", ["0.1.5\naarch64"]), ("msi", ["ProductVersion\t0.1.5", "Template: Intel;1033"])]:
            with self.subTest(extension=extension), patch("verify_assets.subprocess.check_output", side_effect=outputs):
                with self.assertRaisesRegex(ValueError, "architecture"):
                    native_metadata(path, extension, "0.1.5")

    def test_arm_native_package_architecture_is_checked(self):
        from unittest.mock import patch
        path = self.root / "fixture"
        path.write_bytes(b"installer")
        for extension, platform, outputs in [
            ("deb", "linux_aarch64", ["0.1.5", "amd64"]),
            ("rpm", "linux_aarch64", ["0.1.5\nx86_64"]),
            ("msi", "windows_arm64", ["ProductVersion\t0.1.5", "Template: x64;1033"]),
        ]:
            with self.subTest(extension=extension), patch("verify_assets.subprocess.check_output", side_effect=outputs):
                with self.assertRaisesRegex(ValueError, "architecture"):
                    native_metadata(path, extension, "0.1.5", platform)
        for extension, platform, outputs, inspector, result in [
            ("rpm", "linux_aarch64", ["0.1.5\naarch64"], "linux_package", {"tsnet": ("helper", "notices")}),
            ("msi", "windows_arm64", ["ProductVersion\t0.1.5", "Template: Arm64;1033"], "windows_identity", ("helper", "notices")),
        ]:
            with self.subTest(extension=extension), patch("verify_assets.subprocess.check_output", side_effect=outputs), \
                    patch("verify_assets." + inspector, return_value=result):
                self.assertEqual(native_metadata(path, extension, "0.1.5", platform)["tsnet"], ("helper", "notices"))

    def test_dmg_embedded_version_and_architecture_are_checked(self):
        from unittest.mock import patch
        path = self.root / "image.dmg"
        trailer = bytearray(512)
        trailer[:4] = b"koly"
        path.write_bytes(trailer)
        with patch("verify_assets.archive_member", return_value=plistlib.dumps({"CFBundleShortVersionString": "0.1.4", "CFBundleExecutable": "mesh-talk"})):
            with self.assertRaisesRegex(ValueError, "version"):
                native_metadata(path, "dmg", "0.1.5", "macos_arm64")
        with patch("verify_assets.archive_member", side_effect=[plistlib.dumps({"CFBundleShortVersionString": "0.1.5", "CFBundleExecutable": "mesh-talk"}), b"\xcf\xfa\xed\xfe" + (0x01000007).to_bytes(4, "little")]):
            with self.assertRaisesRegex(ValueError, "architecture"):
                native_metadata(path, "dmg", "0.1.5", "macos_arm64")

    def test_dmg_member_ignores_7zip_trailing_bytes(self):
        from unittest.mock import patch
        listing = "Path = mesh-talk/mesh-talk.app/Contents/Info.plist\nFolder = -\nSize = 5\n"
        with patch("verify_assets.sevenzip_tool", return_value="7zz"), patch(
            "verify_assets.subprocess.check_output", side_effect=[listing, b"helloextra"]
        ):
            self.assertEqual(archive_member(self.root / "test.dmg", "mesh-talk.app/Contents/Info.plist"), b"hello")

    def test_application_paths_require_complete_components(self):
        from unittest.mock import patch
        listing = "Path = disk/other-mesh-talk.app/Contents/Info.plist\nFolder = -\nSize = 5\n"
        with patch("verify_assets.sevenzip_tool", return_value="7zz"), patch(
            "verify_assets.subprocess.check_output", side_effect=[listing, b"hello"]
        ), self.assertRaisesRegex(ValueError, "missing or ambiguous"):
            archive_member(self.root / "test.dmg", "mesh-talk.app/Contents/Info.plist")

    def test_nsis_rejects_unknown_instructions_before_reading_sidecars(self):
        from unittest.mock import patch
        listing = "Type = Nsis\nSubType = NSIS-3 Unicode BadCmd=13\n\nPath = mesh-talk.exe\nSize = 4\n"
        with patch("verify_assets.sevenzip_tool", return_value="7zz"), patch(
            "verify_assets.subprocess.check_output", side_effect=[listing]
        ), self.assertRaisesRegex(ValueError, "NSIS decoder"):
            archive_member(self.root / "test.exe", "mesh-talk.exe", exact=True)

    def test_wix_helper_must_install_beside_desktop(self):
        from unittest.mock import patch
        from verify_assets import windows_identity
        tables = ["columns\ntypes\nkeys\ncomponent\tid\tINSTALLDIR\nother\tid\tOTHER",
                  "columns\ntypes\nkeys\nmain\tcomponent\tmesh-talk.exe\n"
                  "side\tcomponent\tSHORT.EXE|mesh-talk-net-tailscale.exe\n"
                  "notice\tcomponent\tTailscale-NOTICES.txt"]
        with patch("verify_assets.subprocess.check_output", side_effect=tables), patch(
            "verify_assets.subprocess.run"
        ), patch("verify_assets.archive_member", return_value=b"data") as member, patch(
            "verify_assets.embedded_identity", return_value="ok"
        ):
            self.assertEqual(windows_identity(self.root / "test.msi", "windows_arm64", True), "ok")
            self.assertEqual([call.args[1] for call in member.call_args_list], ["main", "side", "notice"])
        for row in ("side\tother", "side"):
            with patch("verify_assets.subprocess.check_output", side_effect=[
                tables[0], tables[1].replace("side\tcomponent", row)
            ]), self.assertRaisesRegex(ValueError, "MSI"):
                windows_identity(self.root / "test.msi", "windows_arm64", True)

    def test_linux_packages_require_matching_regular_executables_and_notices(self):
        from unittest.mock import patch
        from verify_assets import LINUX_HELPER, LINUX_NOTICES
        path = self.root / "package"
        path.write_bytes(b"native package")
        helper = self.elf_fixture()
        pin = hashlib.sha256(helper).hexdigest()
        def payload(*args, stdout, **kwargs):
            with tarfile.open(fileobj=stdout, mode="w") as archive:
                for name, data in [("usr/bin/mesh-talk", self.elf_fixture() + pin.encode()),
                                   (LINUX_HELPER, helper + change), (LINUX_NOTICES, b"tailscale.com v1.2.3")]:
                    member = tarfile.TarInfo("./" + name)
                    member.size = len(data)
                    member.mode = mode if name == LINUX_HELPER else 0o755
                    if linked and name == LINUX_NOTICES:
                        member.type = tarfile.SYMTYPE
                    archive.addfile(member, io.BytesIO(data))
        for ext, meta in [("deb", ["0.1.5", "amd64"]), ("rpm", ["0.1.5\nx86_64"])]:
            for mode, change, linked in [(0o755, b"", False), (0o644, b"", False),
                                         (0o755, b"changed", False), (0o755, b"", True)]:
                with self.subTest(ext=ext, mode=mode, change=change, linked=linked), patch(
                    "verify_assets.subprocess.check_output", side_effect=meta
                ), patch("verify_assets.subprocess.run", side_effect=payload):
                    if change or mode == 0o644 or linked:
                        with self.assertRaisesRegex(ValueError, "executable|pin|file"):
                            native_metadata(path, ext, "0.1.5", "linux_x86_64")
                    else:
                        self.assertEqual(native_metadata(path, ext, "0.1.5", "linux_x86_64")["tsnet"][0], pin)

    def test_invalid_appimage_is_rejected(self):
        path = self.root / "fake.AppImage"
        path.write_bytes(b"not an AppImage")
        with self.assertRaisesRegex(ValueError, "architecture"):
            native_metadata(path, "AppImage", "0.1.5")

    def test_appimage_uses_native_squashfs_without_executing_runtime(self):
        import struct
        from unittest.mock import patch
        runtime = bytearray(128)
        runtime[:6] = b"\x7fELF\x02\x01"
        runtime[8:11] = b"AI\x02"
        runtime[18:20] = b"\x3e\0"
        struct.pack_into("<Q", runtime, 40, 64)
        struct.pack_into("<HH", runtime, 58, 64, 1)
        # Runtime may end after its section table; mirror the official runtime.
        struct.pack_into("<QQ", runtime, 64 + 24, 128, 16)
        path = self.root / "fixture.AppImage"
        path.write_bytes(runtime + b"runtime padding!" + b"hsqs" + bytes(92))
        helper = self.elf_fixture()
        pin = hashlib.sha256(helper).hexdigest()
        executable = self.elf_fixture() + pin.encode()
        with patch("verify_assets.subprocess.check_output", side_effect=[executable, helper, b"tailscale.com v1.2.3"]) as command:
            result = native_metadata(path, "AppImage", "0.1.5", "linux_x86_64")
            self.assertEqual(result["elf"], elf_fingerprint(executable))
            self.assertEqual(result["tsnet"][0], pin)
            self.assertEqual(command.call_count, 3)
            for name in ("usr/bin/mesh-talk", "usr/bin/mesh-talk-net-tailscale", "usr/lib/mesh-talk/Tailscale-NOTICES.txt"):
                command.assert_any_call(["unsquashfs", "-cat", "-no-wildcards", "-o", "144", str(path), name], timeout=60)
        for bad in [runtime[:64], runtime + b"not squashfs" + bytes(96)]:
            path.write_bytes(bad)
            with patch("verify_assets.subprocess.check_output") as command:
                with self.assertRaisesRegex(ValueError, "AppImage"):
                    native_metadata(path, "AppImage", "0.1.5")
                command.assert_not_called()

    def test_bundle_normalization_only_ignores_tauri_package_markers(self):
        prefix = b"version=0.1.5;"
        self.assertEqual(normalize_bundle_markers(prefix + b"__TAURI_BUNDLE_TYPE_VAR_DEB"), normalize_bundle_markers(prefix + b"__TAURI_BUNDLE_TYPE_VAR_APP"))
        self.assertNotEqual(normalize_bundle_markers(b"version=0.1.4;__TAURI_BUNDLE_TYPE_VAR_APP"), normalize_bundle_markers(prefix + b"__TAURI_BUNDLE_TYPE_VAR_DEB"))

    @staticmethod
    def elf_fixture(text=b"code", constants=b"version=0.1.5;__TAURI_BUNDLE_TYPE_VAR_DEB"):
        import struct
        names = b"\0.text\0.rodata\0.shstrtab\0"
        binary = bytearray(320)
        binary[:6] = b"\x7fELF\x02\x01"
        binary[18:20] = b"\x3e\0"
        struct.pack_into("<Q", binary, 40, 64)
        struct.pack_into("<HHH", binary, 58, 64, 4, 3)
        for index, name, data in [(1, 1, text), (2, 7, constants), (3, 15, names)]:
            offset = len(binary)
            binary.extend(data)
            struct.pack_into("<I", binary, 64 + index * 64, name)
            struct.pack_into("<QQ", binary, 64 + index * 64 + 24, offset, len(data))
        return bytes(binary)

    def test_elf_fingerprint_binds_code_and_constants(self):
        original = elf_fingerprint(self.elf_fixture())
        self.assertEqual(original, elf_fingerprint(self.elf_fixture(constants=b"version=0.1.5;__TAURI_BUNDLE_TYPE_VAR_APP")))
        self.assertNotEqual(original, elf_fingerprint(self.elf_fixture(text=b"changed code")))
        self.assertNotEqual(original, elf_fingerprint(self.elf_fixture(constants=b"version=0.1.4;__TAURI_BUNDLE_TYPE_VAR_APP")))
        with self.assertRaisesRegex(ValueError, "bounds"):
            elf_fingerprint(self.elf_fixture()[:100])

    def test_producer_rejects_ordinary_symbols(self):
        original = self.elf_fixture()
        elf_fingerprint(original, require_stripped=True)
        with self.assertRaisesRegex(ValueError, "ordinary ELF symbols"):
            elf_fingerprint(original.replace(b".rodata\0", b".symtab\0"), require_stripped=True)

    def test_elf_fingerprint_checks_linux_arm_architecture(self):
        arm = bytearray(self.elf_fixture())
        arm[18:20] = b"\xb7\0"
        elf_fingerprint(bytes(arm), "linux_aarch64")
        with self.assertRaisesRegex(ValueError, "architecture"):
            elf_fingerprint(bytes(arm), "linux_x86_64")
        with self.assertRaisesRegex(ValueError, "architecture"):
            elf_fingerprint(self.elf_fixture(), "linux_aarch64")

    def test_linux_packages_must_match_companion_applications(self):
        from unittest.mock import patch
        original = elf_fingerprint(self.elf_fixture())
        def metadata(path, extension, version, platform):
            if extension == "dmg":
                return {}
            return {"elf": original, "tsnet": "expected"}
        with patch("verify_assets.native_metadata", side_effect=metadata), patch("verify_assets.verify_post_office_archive"):
            verify_directory(self.root, "v0.1.5", "0.1.5")
        for binary in [self.elf_fixture(text=b"changed"), self.elf_fixture(constants=b"different version")]:
            def wrong_appimage(path, extension, version, platform):
                return {"elf": elf_fingerprint(binary)} if extension == "AppImage" else metadata(path, extension, version, platform)
            with patch("verify_assets.native_metadata", side_effect=wrong_appimage), patch("verify_assets.verify_post_office_archive"):
                with self.assertRaisesRegex(ValueError, "AppImage/versioned Debian"):
                    verify_directory(self.root, "v0.1.5", "0.1.5")


    def add_delta_assets(self):
        self.add_updater_assets()
        platform = "macos_arm64"
        full = "mesh-talk-update_v0.1.5_macos_arm64.app.tar.gz"
        payload = b"full" * (1024 * 1024)
        self.standalone[platform]["release/" + full] = payload
        (self.root / full).write_bytes(payload)
        raw = full.replace("mesh-talk-update_", "mesh-talk-update-raw_")
        patch = "mesh-talk-patch_v0.1.5_macos_arm64_from-v0.1.4.zst"
        def artifact(name, data):
            return {"name": name, "size": len(data), "sha256": hashlib.sha256(data).hexdigest()}
        catalog = {"schema": 1, "role": "mesh-talk-delta", "algorithm": "zstd-prefix-v1", "tag": "v0.1.5", "release_kind": "stable", "os": "macos", "arch": "aarch64", "fallback": artifact(full, payload), "target": artifact(raw, b"raw native"), "bases": [{"tag": "v0.1.4", "size": 123, "sha256": "a" * 64, "patch": artifact(patch, b"patch")}]}
        for name, data in ((raw, b"raw native"), (raw + ".sig", b"signature"), (full + ".delta.json", json.dumps(catalog).encode()), (full + ".delta.json.sig", b"signature"), (patch, b"patch")):
            (self.root / name).write_bytes(data)
            self.standalone[platform]["release/" + name] = data
        self.write_archive(platform)
        return catalog

    def test_complete_optional_delta_set_is_bound_to_the_signed_manifest_without_payload_duplication(self):
        self.add_delta_assets()
        self.assertEqual(len(self.verify()), 12)
        next(self.root.glob("mesh-talk-patch_*")).write_bytes(b"other")
        with self.assertRaisesRegex(ValueError, "(updater|delta).*match"):
            self.verify()

    def test_extended_catalog_requires_the_same_two_legacy_bases(self):
        catalog = self.add_delta_assets()
        path = next(self.root.glob("*.delta.json"))
        extended = path.with_name(path.name.replace(".delta.json", ".delta-extended.json"))
        for tag in ("v0.1.3", "v0.1.2"):
            base = json.loads(json.dumps(catalog["bases"][0]))
            base["tag"] = tag
            base["patch"]["name"] = base["patch"]["name"].replace("v0.1.4", tag)
            (self.root / base["patch"]["name"]).write_bytes(b"patch")
            catalog["bases"].append(base)
        extended.write_text(json.dumps(catalog))
        (self.root / (extended.name + ".sig")).write_bytes(b"signature")
        from verify_assets import delta_asset_set
        with self.assertRaisesRegex(ValueError, "inconsistent delta catalogs"):
            delta_asset_set(self.root, "v0.1.5", "macos_arm64")
        path.write_text(json.dumps({**catalog, "bases": catalog["bases"][:2]}))
        self.assertIn(extended.name, delta_asset_set(self.root, "v0.1.5", "macos_arm64"))

    def test_optional_delta_set_rejects_partial_extra_and_identity_contradictions(self):
        self.add_delta_assets()
        raw_sig = next(self.root.glob("mesh-talk-update-raw_*.sig"))
        raw_sig.unlink()
        with self.assertRaisesRegex(ValueError, "(asset set|delta)"):
            self.verify()

    def test_optional_delta_catalog_rejects_wrong_target_hash_and_unworthwhile_patch(self):
        catalog = self.add_delta_assets()
        path = next(self.root.glob("*.delta.json"))
        for mutate in (lambda c: c.update(os="windows"), lambda c: c["target"].update(sha256="b" * 64), lambda c: c["fallback"].update(size=100)):
            candidate = json.loads(json.dumps(catalog))
            mutate(candidate)
            data = json.dumps(candidate).encode()
            path.write_bytes(data)
            self.standalone["macos_arm64"]["release/" + path.name] = data
            self.write_archive("macos_arm64")
            with self.assertRaisesRegex(ValueError, "delta"):
                self.verify()


    def test_nsis_decoder_errors_fail_before_payload_extraction(self):
        from delta_assets import nsis_files
        from unittest.mock import patch
        application = b"MZ__TAURI_BUNDLE_TYPE_VAR_NSS"
        listing = ("Type = Nsis\nSubType = NSIS-3 Unicode BadCmd=13\n\n"
                   f"Path = mesh-talk.exe\nSize = {len(application)}\n")
        def command(args, **kwargs):
            return listing if args[1] == "l" else application
        with patch("delta_assets.sevenzip_tool", return_value="7zz"), patch("delta_assets.subprocess.check_output", side_effect=command) as inspect:
            with self.assertRaisesRegex(ValueError, "NSIS decoder"):
                nsis_files(self.root / "installer.exe")
            self.assertEqual(inspect.call_count, 1, "an incomplete decoder table must not accept even numeric members")

    def test_delta_native_equivalence_binds_tar_bytes_and_all_windows_resources(self):
        import gzip
        from delta_assets import equivalent
        from unittest.mock import patch
        canonical, raw = self.root / "canonical", self.root / "raw"
        canonical.write_bytes(gzip.compress(b"exact tar bytes", compresslevel=9))
        raw.write_bytes(gzip.compress(b"exact tar bytes", compresslevel=0))
        equivalent(canonical, raw, "macos")
        raw.write_bytes(gzip.compress(b"changed tar bytes", compresslevel=0))
        with self.assertRaisesRegex(ValueError, "exact canonical tar"):
            equivalent(canonical, raw, "macos")
        members = {"mesh-talk.exe": b"MZ__TAURI_BUNDLE_TYPE_VAR_NSS", "resources/config.json": b"resource", "$PLUGINSDIR/StartMenu.dll": b"plugin"}
        listing = "Type = Nsis\n\n" + "\n\n".join(f"Path = {name}\nSize = {len(data) + (5 if name.startswith('$PLUGINSDIR/') else 0)}" for name, data in members.items()) + "\n\nPath = uninstall.exe\nSize = \
"
        changed = None
        def command(args, **kwargs):
            if args[1] == "l":
                return listing
            data = members[args[-1]]
            return b"mutated!" if args[3] == str(raw) and args[-1] == changed else data
        with patch("delta_assets.sevenzip_tool", return_value="7zz"), patch("delta_assets.subprocess.check_output", side_effect=command):
            equivalent(canonical, raw, "windows")
            changed = "resources/config.json"
            with self.assertRaisesRegex(ValueError, "application files differ"):
                equivalent(canonical, raw, "windows")
            changed = "$PLUGINSDIR/StartMenu.dll"
            with self.assertRaisesRegex(ValueError, "application files differ"):
                equivalent(canonical, raw, "windows")
            members["mesh-talk.exe"] = b"MZ__TAURI_BUNDLE_TYPE_VAR_MSI"
            changed = None
            with self.assertRaisesRegex(ValueError, "bundle marker"):
                equivalent(canonical, raw, "windows")


if __name__ == "__main__":
    unittest.main()

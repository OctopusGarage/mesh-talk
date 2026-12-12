"""Package acceptance controls; native tools run without registering or launching apps."""
import json
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import package
import signing


ROOT = Path(__file__).resolve().parents[3]


class PackagingContract(unittest.TestCase):
    def test_standard_tauri_bundle_requires_the_offline_kit(self):
        config = json.loads((ROOT / "src-tauri/tauri.conf.json").read_text())
        self.assertIn("macos-icon-hook.mjs", str(config["build"].get("beforeBundleCommand")))
        self.assertIn("PlugIns/MeshTalkTile.docktileplugin", config["bundle"]["macOS"].get("files", {}))
        info = plistlib.loads((ROOT / "src-tauri/Info.plist").read_bytes())
        self.assertEqual(info.get("NSDockTilePlugIn"), "MeshTalkTile.docktileplugin")

    def test_target_architectures_are_explicit_and_reject_other_platforms(self):
        self.assertEqual(package.architectures("aarch64-apple-darwin"), ["arm64"])
        self.assertEqual(package.architectures("x86_64-apple-darwin"), ["x86_64"])
        self.assertEqual(package.architectures("universal-apple-darwin"), ["arm64", "x86_64"])
        with self.assertRaises(ValueError):
            package.architectures("aarch64-unknown-linux-gnu")

    def test_effective_configuration_keeps_cargo_version_and_tauri_overrides(self):
        with patch.dict(os.environ, {"TAURI_CONFIG": json.dumps({"identifier": "com.example.override",
                         "bundle": {"macOS": {"minimumSystemVersion": "12.0"}}})}):
            config = package.effective_config()
        self.assertEqual(config["identifier"], "com.example.override")
        self.assertEqual(config["bundle"]["macOS"]["minimumSystemVersion"], "12.0")
        self.assertEqual(config["bundle"]["macOS"]["signingIdentity"], "-")
        self.assertRegex(config["version"], r"^\d+\.\d+\.\d+$")

    def test_signer_honors_identity_override_and_retires_failed_import(self):
        env = {"APPLE_SIGNING_IDENTITY": "Developer ID Application: Fixture"}
        with patch.dict(os.environ, env, clear=True):
            with signing.signer({"signingIdentity": "-"}) as command:
                self.assertEqual(command[-1], env["APPLE_SIGNING_IDENTITY"])
        calls = []
        def fail_import(*args):
            calls.append(args[1])
            if args[1] == "import":
                raise RuntimeError("credential operation failed")
            return ""
        with patch.dict(os.environ, {"APPLE_CERTIFICATE": "YWJj", "APPLE_CERTIFICATE_PASSWORD": "private"}, clear=True):
            with patch.object(signing, "private_command", side_effect=fail_import):
                with self.assertRaisesRegex(RuntimeError, "credential operation failed"):
                    with signing.signer({}):
                        self.fail("failed import must not authorize signing")
        self.assertEqual(calls, ["create-keychain", "unlock-keychain", "import", "delete-keychain"])

    def test_credential_errors_never_expose_command_arguments(self):
        secret = "private-password"
        with patch.object(signing.subprocess, "run", side_effect=subprocess.TimeoutExpired(["security", secret], 30)):
            with self.assertRaises(RuntimeError) as error:
                signing.private_command("security", secret)
        self.assertNotIn(secret, str(error.exception))

    def test_cancellation_retires_the_imported_signing_keychain(self):
        calls = []
        fingerprint = "A" * 40
        def credential(*args):
            calls.append(args[1])
            return f'1) {fingerprint} "Developer ID Application: Fixture"' if args[1] == "find-identity" else ""
        with patch.dict(os.environ, {"APPLE_CERTIFICATE": "YWJj", "APPLE_CERTIFICATE_PASSWORD": "private"}, clear=True):
            with patch.object(signing, "private_command", side_effect=credential):
                with self.assertRaises(SystemExit):
                    with signing.signer({"signingIdentity": "Developer ID Application: Fixture"}) as command:
                        self.assertIn(fingerprint, command)
                        package.cancel_build(None, None)
        self.assertEqual(calls[-1], "delete-keychain")


@unittest.skipUnless(sys.platform == "darwin", "Apple native tools required")
class NativePackage(unittest.TestCase):
    def test_real_signed_kit_missing_artwork_and_failure_recovery(self):
        with tempfile.TemporaryDirectory() as temporary:
            work = Path(temporary)
            app = work / "mesh-talk.app"
            contents = app / "Contents"
            (contents / "MacOS").mkdir(parents=True)
            (contents / "Resources").mkdir()
            identifier = "com.mesh-talk.desktop"
            metadata = dict(CFBundleIdentifier=identifier, CFBundleExecutable="mesh-talk",
                            CFBundleVersion="0.4.8", CFBundlePackageType="APPL", CFBundleIconFile="icon.icns")
            plist = contents / "Info.plist"
            plist.write_bytes(plistlib.dumps(metadata))
            subprocess.run(["clang", "-x", "c", "-", "-o", contents / "MacOS/mesh-talk"],
                           input=b"int main(void){return 0;}", check=True)
            subprocess.run(["codesign", "--force", "--sign", "-", app], check=True, capture_output=True)
            with self.assertRaisesRegex(ValueError, "plug-in|kit"):
                package.verify(app, identifier)
            target = "aarch64-apple-darwin" if os.uname().machine == "arm64" else "x86_64-apple-darwin"
            config = dict(identifier=identifier, version="0.4.8", bundle={"macOS": {"signingIdentity": "-"}})
            kit = work / "kit"
            package.prepare(kit, target, config)
            plugin = "MeshTalkTile.docktileplugin"
            shutil.copytree(kit / "PlugIns" / plugin, contents / "PlugIns" / plugin)
            shutil.copyfile(kit / "Resources/icon.icns", contents / "Resources/icon.icns")
            metadata["NSDockTilePlugIn"] = plugin
            plist.write_bytes(plistlib.dumps(metadata))
            subprocess.run(["codesign", "--force", "--sign", "-", app], check=True, capture_output=True)
            package.verify(app, identifier)
            from macos_icons import icon_metadata
            read = lambda name: (app / name).read_bytes()
            for name, invalid in (("Contents/Resources/icon.icns", b"icns\0\0\0\x08"),
                                  (f"Contents/PlugIns/{plugin}/Contents/Resources/glacier.png",
                                   (contents / "PlugIns" / plugin / "Contents/Resources/glacier.png").read_bytes()[:24])):
                with self.subTest(invalid=name), self.assertRaises(ValueError):
                    icon_metadata(metadata, lambda member: invalid if member == name else read(member))
            launcher = contents / "Resources/icon.icns"
            artwork = launcher.read_bytes()
            launcher.unlink()
            with self.assertRaisesRegex(ValueError, "icon.icns"):
                package.verify(app, identifier)
            launcher.write_bytes(artwork)
            plugin_plist = contents / "PlugIns" / plugin / "Contents/Info.plist"
            stored = plugin_plist.read_bytes()
            wrong = plistlib.loads(stored)
            wrong["MeshTalkHostIdentifier"] = "com.example.other"
            plugin_plist.write_bytes(plistlib.dumps(wrong))
            with self.assertRaisesRegex(ValueError, "metadata"):
                package.verify(app, identifier)
            plugin_plist.write_bytes(stored)
            png = contents / "PlugIns" / plugin / "Contents/Resources/glacier.png"
            original = png.read_bytes()
            png.unlink()
            with self.assertRaisesRegex(ValueError, "glacier"):
                package.verify(app, identifier)
            png.write_bytes(b"not a PNG")
            with self.assertRaisesRegex(ValueError, "glacier"):
                package.verify(app, identifier)
            png.write_bytes(original)
            png.unlink()
            png.symlink_to(kit / "PlugIns" / plugin / "Contents/Resources/glacier.png")
            with self.assertRaisesRegex(ValueError, "Linked"):
                package.verify(app, identifier)
            png.unlink()
            png.write_bytes(original)
            # Failed preparation must not publish a partial kit or destroy the prior one.
            plugin_bytes = (kit / "PlugIns" / plugin / "Contents/MacOS/MeshTalkTile").read_bytes()
            with patch.object(package, "run", side_effect=RuntimeError("compiler unavailable")):
                with self.assertRaisesRegex(RuntimeError, "compiler unavailable"):
                    package.prepare(kit, target, config)
            self.assertEqual((kit / "PlugIns" / plugin / "Contents/MacOS/MeshTalkTile").read_bytes(), plugin_bytes)
            self.assertFalse(list(work.glob(".icon-kit-*")))
            generate = package.generate
            def malformed(*args, **kwargs):
                generate(*args, **kwargs)
                (args[0] / "PlugIns" / plugin / "Contents/Resources/glacier.png").write_bytes(b"truncated")
            with patch.object(package, "generate", side_effect=malformed):
                with self.assertRaisesRegex(ValueError, "glacier"):
                    package.prepare(kit, target, config)
            package.prepare(kit, target, config)
            self.assertEqual(plistlib.loads((kit / "PlugIns" / plugin / "Contents/Info.plist").read_bytes())["CFBundleVersion"], "0.4.8")
            config["bundle"]["macOS"]["bundleVersion"] = "42"
            package.prepare(kit, target, config)
            self.assertEqual(plistlib.loads((kit / "PlugIns" / plugin / "Contents/Info.plist").read_bytes())["CFBundleVersion"], "42")

    def test_universal_plugin_contains_both_supported_architectures(self):
        with tempfile.TemporaryDirectory() as temporary:
            kit = Path(temporary) / "kit"
            package.prepare(kit, "universal-apple-darwin", {
                "identifier": "com.mesh-talk.desktop", "version": "0.4.8"})
            binary = kit / "PlugIns" / package.PLUGIN / "Contents/MacOS/MeshTalkTile"
            self.assertEqual(set(subprocess.check_output(["lipo", "-archs", binary], text=True).split()),
                             {"arm64", "x86_64"})


if __name__ == "__main__":
    unittest.main()

"""Fixtures for the internal Android package checks. No SDK or signing key required."""

import hashlib
import io
import unittest
import zipfile

from verify_apk import check_speech, check_models, check_elf, check_package, check_signer, native_entries


def badging(code=1):
    return f"""package: name='org.octopusgarage.meshtalk.internal' versionCode='{code}' versionName='1.2.3-dev'
minSdkVersion:'26'
targetSdkVersion:'36'
application-debuggable
native-code: 'arm64-v8a'
"""


CERT = "Signer #1 certificate SHA-256 digest: " + "ab" * 32 + "\n"
NATIVE = [
    "lib/arm64-v8a/libmesh_speech.so",
    "lib/arm64-v8a/libmesh_talk_mobile.so",
    "lib/arm64-v8a/libjnidispatch.so",
    "lib/arm64-v8a/libjingle_peerconnection_so.so",
    "lib/arm64-v8a/libjpeg.so",
    "lib/arm64-v8a/libleptonica.so",
    "lib/arm64-v8a/libpngx.so",
    "lib/arm64-v8a/libtesseract.so",
]
ELF = """  Class:                  ELF64
  Type:                   DYN (Shared object file)
  Machine:                AArch64
  LOAD 0x000000 0x0000 0x0000 0x5000 0x5000 R E 0x4000
  LOAD 0x005200 0x9200 0x9200 0x0010 0x0010 RW  0x10000
"""


class InternalPackageTest(unittest.TestCase):
    def test_match_existing_internal_install_and_derive_current_version(self):
        self.assertEqual(check_package(badging(), True, "1.2.3-dev"), 1)
        self.assertEqual(check_package(badging().replace("minSdk", "sdk"), True), 1)
        check_package(badging().replace("application-debuggable", ""), False, "1.2.3-dev")
        for doc in [badging(0), badging().replace(".internal", ""),
                    badging().replace("1.2.3-dev", "1.2.3"),
                    badging().replace("26", "29"), badging().replace("36", "32"),
                    badging().replace("'arm64-v8a'", "'arm64-v8a' 'x86_64'")]:
            with self.subTest(doc=doc), self.assertRaises(ValueError):
                check_package(doc, True, "1.2.3-dev")

    def test_reject_debug_package_as_release_and_version_regression(self):
        with self.assertRaises(ValueError):
            check_package(badging(), False)
        with self.assertRaises(ValueError):
            check_package(badging(), True, minimum_code=2)

    def test_require_one_verified_signer_and_check_the_trust_anchor(self):
        self.assertEqual(check_signer(CERT, "AB" * 32), "ab" * 32)
        for cert in ["", CERT + CERT.replace("#1", "#2"), CERT.replace("ab", "12")]:
            with self.subTest(cert=cert), self.assertRaises(ValueError):
                check_signer(cert, "ab" * 32)

    def test_require_complete_payload_and_no_other_abi(self):
        self.assertEqual(native_entries(["classes.dex", *NATIVE]), NATIVE)
        for entries in (NATIVE[1:], NATIVE[:1] + NATIVE[2:], NATIVE[:-1], NATIVE * 2, [*NATIVE, "lib/x86/libx.so"],
                        [*NATIVE, "assets/other.so"]):
            with self.subTest(entries=entries), self.assertRaises(ValueError):
                native_entries(entries)

    def test_requires_uncompressed_pinned_local_speech_model(self):
        expected = hashlib.sha256(b"tiny").hexdigest()
        name = "assets/speech/tiny.bin"
        with zipfile.ZipFile(io.BytesIO(), "w") as archive:
            with self.assertRaises(ValueError):
                check_speech(archive, expected)
            archive.writestr(name, b"tiny")
            check_speech(archive, expected)
            with self.assertRaises(ValueError):
                check_speech(archive, "aa" * 32)
            archive.writestr("assets/speech/other.bin", b"extra")
            with self.assertRaises(ValueError):
                check_speech(archive, expected)
        with zipfile.ZipFile(io.BytesIO(), "w", compression=zipfile.ZIP_DEFLATED) as archive:
            archive.writestr(name, b"tiny")
            with self.assertRaises(ValueError):
                check_speech(archive, expected)

    def test_require_pinned_offline_ocr_payload(self):
        filename = "eng.traineddata"
        expected = {filename: hashlib.sha256(b"model").hexdigest()}
        with zipfile.ZipFile(io.BytesIO(), "w") as archive:
            with self.assertRaises(ValueError):
                check_models(archive, expected)
            archive.writestr("assets/tessdata/" + filename, b"model")
            check_models(archive, expected)
            with self.assertRaises(ValueError):
                check_models(archive, {filename: "00" * 32})
            archive.writestr("assets/other/" + filename, b"model")
            with self.assertRaises(ValueError):
                check_models(archive, expected)

    def test_inspect_every_load_segment_and_the_actual_architecture(self):
        check_elf(ELF)
        for header in [ELF.replace("AArch64", "X86-64"), ELF.replace("LOAD", "NOTE"),
                       ELF.replace("0x10000", "0x1000"), ELF.replace("0x9200", "0xa200")]:
            with self.subTest(header=header), self.assertRaises(ValueError):
                check_elf(header)

    def test_packaged_release_drops_the_intermediate_binding_symbols(self):
        check_elf(ELF + "  [ 2] .dynsym DYNSYM\n", stripped=True)
        for section in [".symtab", ".debug_info"]:
            with self.subTest(section=section), self.assertRaises(ValueError):
                check_elf(ELF + f"  [25] {section} PROGBITS\n", stripped=True)

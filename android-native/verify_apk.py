"""Verify a local internal APK against an independently trusted signer or previous APK."""

import argparse
import hashlib
import os
from pathlib import Path
import re
import subprocess
import tomllib
import zipfile


def check_package(badging, debug, version=None, minimum_code=1):
    package = re.match(
        r"package: name='org\.octopusgarage\.meshtalk\.internal' "
        r"versionCode='(\d+)' versionName='([^']+)'", badging,
    )
    if not package or int(package[1]) < minimum_code:
        raise ValueError("Unexpected application ID or version code")
    if version is not None and version != package[2]:
        raise ValueError("APK version does not match the workspace")
    lines = badging.splitlines()
    if ("application-debuggable" in lines) != debug:
        raise ValueError("Wrong build variant")
    if version is not None and not (
        ("minSdkVersion:'26'" in lines or "sdkVersion:'26'" in lines)
        and "targetSdkVersion:'36'" in lines and "native-code: 'arm64-v8a'" in lines
    ):
        raise ValueError("Unexpected Android SDK or ABI")
    return int(package[1])


def check_signer(report, expected=None):
    digests = re.findall(r"^Signer #\d+ certificate SHA-256 digest: ([\da-fA-F]{64})$", report, re.M)
    if len(digests) != 1 or (expected is not None and digests[0].lower() != expected.lower()):
        raise ValueError("Expected one matching signing certificate")
    return digests[0].lower()


def native_entries(entries):
    prefix = "lib/arm64-v8a/"
    required = {prefix + name for name in [
        "libjpeg.so", "libleptonica.so", "libpngx.so", "libtesseract.so",
        "libmesh_speech.so", "libmesh_talk_mobile.so", "libjnidispatch.so", "libjingle_peerconnection_so.so",
    ]}
    libs = [name for name in entries if name.endswith(".so")]
    if len(libs) != len(set(libs)) or not required.issubset(libs) or any(
        not re.fullmatch(r"lib/arm64-v8a/[^/]+\.so", name) for name in libs
    ):
        raise ValueError("Missing, duplicated or misplaced native library")
    return libs


def check_models(archive, hashes):
    names = [name for name in archive.namelist() if name.endswith(".traineddata")]
    if len(names) != len(set(names)) or set(names) != {"assets/tessdata/" + name for name in hashes}:
        raise ValueError("Missing, duplicated or misplaced OCR models")
    for name, expected in hashes.items():
        with archive.open("assets/tessdata/" + name) as model:
            if hashlib.file_digest(model, "sha256").hexdigest() != expected:
                raise ValueError(f"Unexpected OCR model {name}")


def check_speech(archive, expected):
    name = "assets/speech/tiny.bin"
    if [f for f in archive.namelist() if f.startswith("assets/speech/")] != [name]:
        raise ValueError("Expected exactly one speech model")
    if archive.getinfo(name).compress_type != zipfile.ZIP_STORED:
        raise ValueError("Speech model must be memory mappable")
    with archive.open(name) as model:
        if hashlib.file_digest(model, "sha256").hexdigest() != expected:
            raise ValueError("Unexpected speech model")


def check_elf(header, *, stripped=False):
    if stripped and re.search(r"\]\s+\.(?:symtab|debug_info)\s", header):
        raise ValueError("Release participant still contains build symbols")
    if not all(re.search(rf"^\s*{key}:\s+{value}\b", header, re.M) for key, value in [
        ("Class", "ELF64"), ("Machine", "AArch64"), ("Type", "DYN"),
    ]):
        raise ValueError("Expected an ARM64 shared library")
    loads = [line.split() for line in header.splitlines() if line.lstrip().startswith("LOAD ")]
    if not loads:
        raise ValueError("No ELF load segments")
    for fields in loads:
        if len(fields) < 8 or int(fields[-1], 0) < 16384 or (
            int(fields[1], 0) - int(fields[2], 0)
        ) % 16384:
            raise ValueError("ELF load segment is not 16 KiB compatible")


def run(tool, *args, data=None):
    return subprocess.run(
        [tool, *args], input=data, check=True, stdout=subprocess.PIPE,
        env={key: value for key, value in os.environ.items() if not key.startswith("MESH_TALK_ANDROID_")},
    ).stdout.decode()


def verify(args):
    sdk = Path(os.environ["ANDROID_HOME"])
    tools = sdk / "build-tools/35.0.0"
    prebuilt = sdk / "ndk/28.2.13676358/toolchains/llvm/prebuilt"
    (readelf,) = prebuilt.glob("*/bin/llvm-readelf")
    debug = args.variant == "debug"
    apk = args.apk.resolve(strict=True)

    def signer(path, expected=None):
        return check_signer(run(tools / "apksigner", "verify", "--print-certs", path), expected)

    def badging(path):
        return run(tools / "aapt2", "dump", "badging", path)

    expected, minimum = args.signer_sha256, 1
    if args.upgrade_from:
        previous = args.upgrade_from.resolve(strict=True)
        if previous.samefile(apk):
            raise ValueError("Use a separate trusted earlier APK")
        expected = signer(previous)
        minimum = check_package(badging(previous), debug)
    digest = signer(apk, expected)
    with (Path(__file__).resolve().parents[1] / "Cargo.toml").open("rb") as manifest:
        version = tomllib.load(manifest)["workspace"]["package"]["version"] + "-dev"
    code = check_package(badging(apk), debug, version, minimum)
    run(tools / "zipalign", "-c", "-P", "16", "4", apk)
    with zipfile.ZipFile(apk) as archive:
        libs = native_entries(archive.namelist())
        lock = Path(__file__).with_name("ocr-models.sha256")
        hashes = {name: digest for digest, name in (line.split() for line in lock.read_text().splitlines())}
        check_models(archive, hashes)
        speech_hash = Path(__file__).with_name("speech-model.sha256").read_text().split()[0]
        check_speech(archive, speech_hash)
        for lib in libs:
            try:
                header = run(readelf, "-h", "-l", "-S", "-W", "-", data=archive.read(lib))
                check_elf(header, stripped=not debug and lib.endswith(("/libmesh_talk_mobile.so", "/libmesh_speech.so")))
            except ValueError as error:
                raise ValueError(f"{lib} {error}") from error
        native_bytes = sum(archive.getinfo(lib).file_size for lib in libs)
    with apk.open("rb") as package:
        checksum = hashlib.file_digest(package, "sha256").hexdigest()
    print(f"Internal {args.variant} {version} ({code}), arm64-v8a, {len(libs)} native libraries")
    print(f"APK {apk.stat().st_size} bytes, native payload {native_bytes} bytes")
    print(f"Signer SHA-256 {digest}\nAPK SHA-256 {checksum}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("apk", type=Path)
    parser.add_argument("--variant", required=True, choices=("debug", "release"))
    trust = parser.add_mutually_exclusive_group(required=True)
    trust.add_argument("--signer-sha256", help="Expected signing certificate digest in hex")
    trust.add_argument("--upgrade-from", type=Path, help="Trusted previous APK for this variant")
    try:
        verify(parser.parse_args())
    except (KeyError, OSError, ValueError, zipfile.BadZipFile, subprocess.CalledProcessError) as error:
        parser.error(str(error))

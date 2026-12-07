"""Verify saved artwork and event-driven repaint in the real macOS Dock plug-in host."""
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile
import uuid

from package import build, run

REGISTRAR = "/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister"


def main():
    here = Path(__file__).resolve().parent
    identifier = "com.mesh-talk.icon-test.a" + uuid.uuid4().hex
    applications = Path.home() / "Applications"
    applications.mkdir(exist_ok=True)
    with tempfile.TemporaryDirectory() as temporary, tempfile.TemporaryDirectory(
        prefix="MeshIconFixture-", dir=applications
    ) as output:
        work = Path(temporary)
        fixture = work / "fixture.app"
        contents = fixture / "Contents"
        (contents / "MacOS").mkdir(parents=True)
        (contents / "Resources").mkdir()
        (contents / "Info.plist").write_bytes(plistlib.dumps({
            "CFBundleName": "Mesh Tile Fixture", "CFBundleIdentifier": identifier,
            "CFBundleExecutable": "probe", "CFBundleVersion": "1",
            "CFBundlePackageType": "APPL", "CFBundleIconFile": "icon.icns",
        }))
        shutil.copyfile(here.parents[1] / "icons/icon.icns", contents / "Resources/icon.icns")
        subprocess.run(["clang", "-x", "c", "-", "-o", contents / "MacOS/probe"],
                       input=b"int main(void){return 0;}", check=True)
        run("codesign", "-s", "-", fixture)
        runner = work / "verify"
        run("swiftc", here / "verify.swift", "-o", runner)
        app = Path(output) / "mesh-talk.app"
        build(fixture, app, test=True)
        try:
            run(runner, app, identifier, here.parents[1] / "icons/32x32.png")
            run("codesign", "--verify", "--deep", "--strict", app)
        finally:
            subprocess.run([REGISTRAR, "-u", app])


if __name__ == "__main__":
    main()

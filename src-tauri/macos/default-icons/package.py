"""Build an offline default icon development kit from a bundled Mesh Talk app."""
import argparse
import base64
import json
from pathlib import Path
import plistlib
import shutil
import subprocess
import tempfile


def run(*args):
    subprocess.run(args, check=True)


def build(app, destination, *, test=False):
    if destination.exists():
        raise SystemExit("Choose a new output folder")
    with tempfile.TemporaryDirectory(dir=destination.parent) as temporary:
        work = Path(temporary)
        kit = work / "kit"
        kit.mkdir()
        # All four visible tiles occupy 416/512 of the system icon canvas.
        # Glacier already has an 8-unit inset on each edge of its source SVG.
        art = Path(__file__).resolve()
        classic_png = (art.parents[2] / "icons/icon.png").read_bytes()
        classic_svg = work / "classic.svg"
        classic_svg.write_text(
            '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" '
            'width="1024" height="1024"><image width="1024" height="1024" '
            'xlink:href="data:image/png;base64,' + base64.b64encode(classic_png).decode("ascii") + '"/></svg>'
        )
        bundle = kit / "mesh-talk.app"
        run("/usr/bin/ditto", app, bundle)
        contents = bundle / "Contents"
        plist = contents / "Info.plist"
        info = plistlib.loads(plist.read_bytes())
        if (contents / "Resources/default-icons").exists():
            raise ValueError("Build the preview from a plain app bundle")
        plugin = contents / "PlugIns/MeshTalkTile.docktileplugin"
        binary = plugin / "Contents/MacOS/MeshTalkTile"
        binary.parent.mkdir(parents=True)
        images = plugin / "Contents/Resources"
        images.mkdir()
        identifier = info["CFBundleIdentifier"]
        plugin_info = dict(CFBundlePackageType="BNDL", CFBundleExecutable=binary.name,
                           CFBundleIdentifier=identifier + ".tile", NSPrincipalClass="MeshTalkTile",
                           MeshTalkHostIdentifier=identifier, CFBundleVersion=info["CFBundleVersion"])
        (plugin / "Contents/Info.plist").write_bytes(plistlib.dumps(plugin_info))
        info["NSDockTilePlugIn"] = plugin.name
        plist.write_bytes(plistlib.dumps(info))
        archs = subprocess.check_output(["lipo", "-archs", contents / "MacOS" / info["CFBundleExecutable"]], text=True).split()
        flags = [part for arch in archs for part in ("-arch", arch)]
        if test:
            flags.append("-DMESH_TILE_TEST")
        run("clang", *flags, "-mmacosx-version-min=" + info.get("LSMinimumSystemVersion", "10.13"),
            "-fobjc-arc", "-framework", "AppKit", "-bundle", art.with_name("MeshTalkTile.m"), "-o", binary)
        for preset in ("classic", "glacier", "aurora", "graphite"):
            artwork = classic_svg if preset == "classic" else art.with_name(f"{preset}.svg")
            visible_units = 512 if preset == "classic" else 496
            def render(pixels, output):
                extent = pixels * 416 / visible_units
                inset = str((pixels - extent) / 2)
                run("rsvg-convert", "--page-width", str(pixels), "--page-height", str(pixels),
                    "--width", str(extent), "--height", str(extent), "--left", inset,
                    "--top", inset, artwork, "-o", output)
            render(512, images / f"{preset}.png")
            if preset == "classic":
                iconset = work / "classic.iconset"
                iconset.mkdir()
                for size in (16, 32, 128, 256, 512):
                    for scale in (1, 2):
                        render(size * scale, iconset / f"icon_{size}x{size}{'@2x' if scale == 2 else ''}.png")
                run("/usr/bin/iconutil", "-c", "icns", iconset, "-o",
                    (contents / "Resources" / info["CFBundleIconFile"]).with_suffix(".icns"))
        # Extract the input's entitlements before applying a development signature.
        entitlements = subprocess.check_output(["/usr/bin/codesign", "-d", "--entitlements", ":-", str(app)])
        signing = ["/usr/bin/codesign", "--force", "--sign", "-"]
        if entitlements:
            ent = work / "entitlements.plist"
            ent.write_bytes(entitlements)
            signing += ["--entitlements", ent]
        run("/usr/bin/codesign", "--force", "--sign", "-", plugin)
        run(*signing, bundle)
        run("/usr/bin/codesign", "--verify", "--deep", "--strict", bundle)
        bundle.rename(destination)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("app", type=Path)
    parser.add_argument("output_folder", type=Path)
    args = parser.parse_args()
    build(args.app.resolve(), args.output_folder.resolve())

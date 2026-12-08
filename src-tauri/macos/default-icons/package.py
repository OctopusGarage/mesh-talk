"""Prepare the default macOS Dock kit before Tauri signs and archives applications."""
import argparse
import base64
import json
import os
from pathlib import Path
import plistlib
import shutil
import signal
import subprocess
import sys
import tempfile

from signing import signer


ROOT = Path(__file__).resolve().parents[3]
sys.path.insert(0, str(ROOT / "scripts/release"))
from macos_icons import PLUGIN, icon_metadata


def run(*args):
    subprocess.run(args, check=True, timeout=60)


def architectures(target):
    supported = {"aarch64-apple-darwin": ["arm64"], "x86_64-apple-darwin": ["x86_64"],
                 "universal-apple-darwin": ["arm64", "x86_64"]}
    if target not in supported:
        raise ValueError("Unsupported macOS icon target")
    return supported[target]


def generate(contents, work, archs, identifier, version, minimum="10.13", *, test=False):
    (contents / "Resources").mkdir(parents=True, exist_ok=True)
    art = Path(__file__).resolve()

    def raster_source(png):
        wrapper = work / (png.stem + ".svg")
        wrapper.write_text(
            '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" '
            'width="1024" height="1024"><image width="1024" height="1024" '
            'xlink:href="data:image/png;base64,' + base64.b64encode(png.read_bytes()).decode("ascii") + '"/></svg>'
        )
        return wrapper

    plugin = contents / "PlugIns/MeshTalkTile.docktileplugin"
    binary = plugin / "Contents/MacOS/MeshTalkTile"
    binary.parent.mkdir(parents=True)
    images = plugin / "Contents/Resources"
    images.mkdir()
    plugin_info = dict(CFBundlePackageType="BNDL", CFBundleExecutable=binary.name,
                       CFBundleIdentifier=identifier + ".tile", NSPrincipalClass="MeshTalkTile",
                       MeshTalkHostIdentifier=identifier, CFBundleVersion=version)
    (plugin / "Contents/Info.plist").write_bytes(plistlib.dumps(plugin_info))
    flags = [part for arch in archs for part in ("-arch", arch)]
    if test:
        flags.append("-DMESH_TILE_TEST")
    run("clang", *flags, "-mmacosx-version-min=" + minimum,
        "-fobjc-arc", "-framework", "AppKit", "-bundle", art.with_name("MeshTalkTile.m"), "-o", binary)
    for preset in ("classic", "glacier", "aurora", "graphite", "sorbet", "pearl"):
        if preset == "classic":
            artwork = raster_source(art.parents[2] / "icons/icon.png")
        elif preset in ("glacier", "aurora"):
            artwork = art.with_name(f"{preset}.svg")
        else:
            artwork = raster_source(art.with_name(f"{preset}.png"))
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
                contents / "Resources/icon.icns")


def prepare(destination, target, config):
    """Publish a complete kit only after native generation and nested signing succeed."""
    archs = architectures(target)
    destination.parent.mkdir(parents=True, exist_ok=True)
    if destination.is_symlink():
        raise ValueError("Icon output must not be a symbolic link")
    macos = config.get("bundle", {}).get("macOS", {})
    with tempfile.TemporaryDirectory(prefix=".icon-kit-", dir=destination.parent) as temporary:
        work = Path(temporary)
        contents = work / "Contents"
        generate(contents, work, archs, config["identifier"], macos.get("bundleVersion") or config["version"],
                 macos.get("minimumSystemVersion") or "10.13")
        plugin = contents / "PlugIns" / PLUGIN
        with signer(macos) as signing:
            run(*signing, plugin)
        run("/usr/bin/codesign", "--verify", "--strict", "--all-architectures", plugin)
        info = {"CFBundleIdentifier": config["identifier"],
                "CFBundleVersion": macos.get("bundleVersion") or config["version"],
                "CFBundleIconFile": "icon.icns", "NSDockTilePlugIn": PLUGIN}
        icon_metadata(info, lambda name: read_icon(contents, Path(name).relative_to("Contents")))
        if destination.exists():
            shutil.rmtree(destination)
        contents.rename(destination)


def effective_config():
    config = json.loads((ROOT / "src-tauri/tauri.conf.json").read_text())
    def merge(current, extra):
        for key, value in extra.items():
            if isinstance(value, dict) and isinstance(current.get(key), dict):
                merge(current[key], value)
            else:
                current[key] = value
    merge(config, json.loads(os.environ.get("TAURI_CONFIG", "{}")))
    # Cargo remains authoritative when Tauri inherits its product version.
    if "version" not in config:
        config["version"] = subprocess.check_output([
            "node", "--input-type=module", "-e",
            'import { readVersion } from "./scripts/release/version.mjs"; process.stdout.write(readVersion());',
        ], cwd=ROOT, text=True, timeout=15)
    return config


def regular(root, relative):
    path = root
    for part in Path(relative).parts:
        path /= part
        if path.is_symlink():
            raise ValueError(f"Linked icon kit path: {relative}")
    if not path.is_file():
        raise ValueError(f"Missing icon kit file: {relative}")
    return path


def signing_team(path):
    output = subprocess.run(["/usr/bin/codesign", "-d", "--verbose=2", path],
                            check=True, capture_output=True, text=True, timeout=15).stderr
    teams = [line.split("=", 1)[1] for line in output.splitlines() if line.startswith("TeamIdentifier=")]
    if len(teams) != 1:
        raise ValueError("Missing macOS signing team metadata")
    return teams[0]


def read_icon(root, relative):
    file = regular(root, relative)
    if not 0 < file.stat().st_size <= 8 * 1024**2:
        raise ValueError(f"Invalid icon kit file size: {relative}")
    return file.read_bytes()


def verify(app, identifier):
    """Accept the complete sealed kit, not merely the host executable's signature."""
    if app.is_symlink():
        raise ValueError("Linked macOS application")
    contents = app / "Contents"
    info = plistlib.loads(regular(contents, "Info.plist").read_bytes())
    if info.get("CFBundleIdentifier") != identifier or info.get("NSDockTilePlugIn") != PLUGIN:
        raise ValueError("Missing or mismatched macOS icon plug-in declaration")
    plugin = contents / "PlugIns" / PLUGIN
    icon_metadata(info, lambda relative: read_icon(app, relative))
    binary = regular(contents, "MacOS/" + info["CFBundleExecutable"])
    nested = regular(contents, f"PlugIns/{PLUGIN}/Contents/MacOS/MeshTalkTile")
    archs = lambda file: set(subprocess.check_output(["lipo", "-archs", file], text=True, timeout=15).split())
    if archs(binary) != archs(nested):
        raise ValueError("macOS icon plug-in architecture differs from the application")
    run("/usr/bin/codesign", "--verify", "--strict", "--all-architectures", plugin)
    run("/usr/bin/codesign", "--verify", "--deep", "--strict", "--all-architectures", app)
    if signing_team(app) != signing_team(plugin):
        raise ValueError("macOS application and icon plug-in signing teams differ")


def build(app, destination, *, test=False):
    """Keep the disposable Dock-host fixture on the same generator as shipped apps."""
    if destination.exists():
        raise SystemExit("Choose a new output folder")
    with tempfile.TemporaryDirectory(dir=destination.parent) as temporary:
        work = Path(temporary)
        bundle = work / "mesh-talk.app"
        run("/usr/bin/ditto", app, bundle)
        contents = bundle / "Contents"
        plist = contents / "Info.plist"
        info = plistlib.loads(plist.read_bytes())
        if (contents / "PlugIns" / PLUGIN).exists():
            raise ValueError("Build the fixture from a plain app bundle")
        archs = subprocess.check_output(["lipo", "-archs", contents / "MacOS" / info["CFBundleExecutable"]], text=True).split()
        generate(contents, work, archs, info["CFBundleIdentifier"], info["CFBundleVersion"],
                 info.get("LSMinimumSystemVersion", "10.13"), test=test)
        info["NSDockTilePlugIn"] = PLUGIN
        plist.write_bytes(plistlib.dumps(info))
        entitlements = subprocess.check_output(["/usr/bin/codesign", "-d", "--entitlements", ":-", str(app)])
        signing = ["/usr/bin/codesign", "--force", "--sign", "-"]
        run(*signing, contents / "PlugIns" / PLUGIN)
        if entitlements:
            ent = work / "entitlements.plist"
            ent.write_bytes(entitlements)
            signing += ["--entitlements", ent]
        run(*signing, bundle)
        verify(bundle, info["CFBundleIdentifier"])
        bundle.rename(destination)


def cancel_build(_signal, _frame):
    # Hook deadlines and Ctrl-C must unwind temporary kits and credential scopes.
    raise SystemExit("macOS icon preparation cancelled")


def main():
    signal.signal(signal.SIGTERM, cancel_build)
    signal.signal(signal.SIGINT, cancel_build)
    if len(sys.argv) > 1 and sys.argv[1] == "prepare":
        config = effective_config()
        target = os.environ.get("TAURI_ENV_TARGET_TRIPLE")
        if not target:
            arch = {"arm64": "aarch64", "x86_64": "x86_64"}[os.uname().machine]
            target = arch + "-apple-darwin"
        prepare(ROOT / "tmp/macos-default-icons", target, config)
    elif len(sys.argv) == 4 and sys.argv[1] == "verify":
        verify(Path(sys.argv[2]), sys.argv[3])
    else:
        parser = argparse.ArgumentParser(description=__doc__)
        parser.add_argument("app", type=Path)
        parser.add_argument("output_folder", type=Path)
        args = parser.parse_args()
        build(args.app.resolve(), args.output_folder.resolve())


if __name__ == "__main__":
    main()

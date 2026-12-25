"""Shared offline-kit metadata and byte identity for native and portable acceptance."""
import hashlib
import json
import plistlib
import struct
import zlib


PLUGIN = "MeshTalkTile.docktileplugin"
PRESETS = ("classic", "glacier", "aurora", "graphite", "sorbet", "pearl", "pine")
PREFIX = f"Contents/PlugIns/{PLUGIN}/Contents/"
ICON_FILES = ("Contents/Resources/icon.icns", *(PREFIX + name for name in (
    "Info.plist", "MacOS/MeshTalkTile", "_CodeSignature/CodeResources",
    *(f"Resources/{preset}.png" for preset in PRESETS),
)))


def validate_png(data, side):
    """Bounded decoding of the noninterlaced RGB/RGBA output from our renderer."""
    def require(condition):
        if not condition:
            raise ValueError("Invalid or truncated icon PNG")
    require(33 <= len(data) <= 8 * 1024**2 and data[:8] == b"\x89PNG\r\n\x1a\n")
    offset, channels, ended, data_ended = 8, None, False, False
    pixels = []
    while offset < len(data):
        require(offset + 12 <= len(data))
        size = int.from_bytes(data[offset:offset + 4], "big")
        require(offset + size + 12 <= len(data))
        kind = data[offset + 4:offset + 8]
        payload = data[offset + 8:offset + size + 8]
        require(zlib.crc32(kind + payload) == int.from_bytes(data[offset + size + 8:offset + size + 12], "big"))
        if offset == 8:
            require(kind == b"IHDR")
        if kind == b"IHDR":
            require(offset == 8 and size == 13)
            width, height, depth, color, compression, filtering, interlace = struct.unpack(">IIBBBBB", payload)
            require(width == height == side and depth == 8 and color in (2, 6)
                    and (compression, filtering, interlace) == (0, 0, 0))
            channels = 4 if color == 6 else 3
        elif kind == b"IDAT":
            require(not data_ended)
            pixels.append(payload)
        elif kind == b"IEND":
            require(size == 0 and pixels and offset + 12 == len(data))
            ended = True
        else:
            require(kind[0] & 32 or kind == b"PLTE")
            data_ended = bool(pixels)
        offset += size + 12
    require(ended and channels is not None)
    stride = side * channels + 1
    decoder = zlib.decompressobj()
    try:
        raw = decoder.decompress(b"".join(pixels), side * stride + 1)
    except zlib.error:
        raise ValueError("Invalid compressed icon PNG") from None
    require(len(raw) == side * stride and decoder.eof and not decoder.unused_data and not decoder.unconsumed_tail)
    require(all(raw[row * stride] <= 4 for row in range(side)))


def validate_icns(icon):
    if len(icon) < 8 or len(icon) > 8 * 1024**2 or icon[:4] != b"icns" or int.from_bytes(icon[4:8], "big") != len(icon):
        raise ValueError("Invalid macOS launcher artwork: icon.icns")
    offset, found = 8, set()
    sizes = {b"ic07": 128, b"ic08": 256, b"ic09": 512, b"ic10": 1024,
             b"ic11": 32, b"ic12": 64, b"ic13": 256, b"ic14": 512}
    while offset < len(icon):
        if offset + 8 > len(icon):
            raise ValueError("Truncated icon.icns chunk")
        kind, size = icon[offset:offset + 4], int.from_bytes(icon[offset + 4:offset + 8], "big")
        if size < 8 or offset + size > len(icon) or kind in found:
            raise ValueError("Invalid icon.icns chunk")
        if kind in sizes:
            validate_png(icon[offset + 8:offset + size], sizes[kind])
        found.add(kind)
        offset += size
    if not {b"ic09", b"ic10"} <= found:
        raise ValueError("Missing launcher image representations in icon.icns")


def icon_metadata(info, read, expected_cpu=None):
    if info.get("NSDockTilePlugIn") != PLUGIN:
        raise ValueError("Missing or mismatched macOS icon plug-in declaration")
    if info.get("CFBundleIconFile") not in ("icon", "icon.icns"):
        raise ValueError("Missing or mismatched macOS launcher icon declaration")
    data = {name: read(name) for name in ICON_FILES}
    icon = data["Contents/Resources/icon.icns"]
    validate_icns(icon)
    metadata = plistlib.loads(data[PREFIX + "Info.plist"])
    identifier = info.get("CFBundleIdentifier")
    if not identifier or not info.get("CFBundleVersion"):
        raise ValueError("Missing macOS icon host identity or version")
    expected = {"CFBundleIdentifier": identifier + ".tile", "MeshTalkHostIdentifier": identifier,
                "NSPrincipalClass": "MeshTalkTile", "CFBundleExecutable": "MeshTalkTile",
                "CFBundlePackageType": "BNDL", "CFBundleVersion": info["CFBundleVersion"]}
    if any(metadata.get(key) != value for key, value in expected.items()):
        raise ValueError("Mismatched macOS icon plug-in metadata")
    if expected_cpu is not None:
        if data[PREFIX + "MacOS/MeshTalkTile"][:8] != b"\xcf\xfa\xed\xfe" + expected_cpu.to_bytes(4, "little"):
            raise ValueError("macOS icon plug-in architecture differs from the application")
    for preset in PRESETS:
        png = data[PREFIX + f"Resources/{preset}.png"]
        try:
            validate_png(png, 512)
        except ValueError:
            raise ValueError(f"Invalid macOS icon artwork: {preset}") from None
    fingerprints = {name: hashlib.sha256(value).hexdigest() for name, value in data.items()}
    return hashlib.sha256(json.dumps(fingerprints, sort_keys=True).encode()).hexdigest()

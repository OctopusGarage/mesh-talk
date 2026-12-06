"""Compile the project's flat flag drawings to a deterministic COLR v0 webfont."""

from pathlib import Path
from xml.etree import ElementTree

from fontTools.colorLib.builder import buildCOLR, buildCPAL
from fontTools.feaLib.builder import addOpenTypeFeaturesFromString
from fontTools.fontBuilder import FontBuilder
from fontTools.pens.cu2quPen import Cu2QuPen
from fontTools.pens.transformPen import TransformPen
from fontTools.svgLib.path import parse_path
from fontTools.pens.ttGlyphPen import TTGlyphPen

SOURCE = Path(__file__).with_name("flags.svg")
OUTPUT = SOURCE.parents[2] / "frontend/src/assets/fonts/MeshTalkCountryFlags.woff2"
SVG = "{http://www.w3.org/2000/svg}"
# Each Unicode flag occupies one em in chat, including a standalone indicator.
EM = 1000
GRID_SCALE = EM / 60
FLAG_TOP = 719

# Standalone regional indicators remain legible when a pair has no flag.
LETTERS = """
01110/10001/11111/10001/10001 11110/10001/11110/10001/11110
01111/10000/10000/10000/01111 11110/10001/10001/10001/11110
11111/10000/11110/10000/11111 11111/10000/11110/10000/10000
01111/10000/10111/10001/01111 10001/10001/11111/10001/10001
11111/00100/00100/00100/11111 00111/00010/00010/10010/01100
10001/10010/11100/10010/10001 10000/10000/10000/10000/11111
10001/11011/10101/10001/10001 10001/11001/10101/10011/10001
01110/10001/10001/10001/01110 11110/10001/11110/10000/10000
01110/10001/10101/10010/01101 11110/10001/11110/10010/10001
01111/10000/01110/00001/11110 11111/00100/00100/00100/00100
10001/10001/10001/10001/01110 10001/10001/10001/01010/00100
10001/10001/10101/11011/10001 10001/01010/00100/01010/10001
10001/01010/00100/00100/00100 11111/00010/00100/01000/11111
""".split()


def contour(pen, points):
    pen.moveTo(points[0])
    for point in points[1:]:
        pen.lineTo(point)
    pen.closePath()


def rectangle(pen, x, y, width, height):
    contour(pen, [(x, y), (x, y + height), (x + width, y + height), (x + width, y)])


def sequence(code):
    if code.startswith("GB-"):
        tag = code.replace("-", "").lower()
        return [0x1F3F4, *(0xE0000 + ord(letter) for letter in tag), 0xE007F]
    return [0x1F1E6 + ord(letter) - ord("A") for letter in code]


def build():
    glyphs = {}
    metrics = {}
    cmap = {}
    layers = {}
    palette = []
    features = []
    drawings = ElementTree.parse(SOURCE).getroot()

    def store(name, pen, advance):
        glyph = pen.glyph()
        glyphs[name] = glyph
        bearing = (
            min((x for x, _ in glyph.coordinates), default=0)
            if glyph.numberOfContours
            else 0
        )
        metrics[name] = (advance, bearing)

    pen = TTGlyphPen(None)
    rectangle(pen, 80, 0, 520, 700)
    store(".notdef", pen, 720)
    for codepoint in sorted(
        {point for drawing in drawings for point in sequence(drawing.attrib["id"])}
    ):
        name = f"u{codepoint:X}"
        cmap[codepoint] = name
        pen = TTGlyphPen(None)
        advance = 0
        if 0x1F1E6 <= codepoint <= 0x1F1FF:
            advance = EM
            for row, pixels in enumerate(LETTERS[codepoint - 0x1F1E6].split("/")):
                for column, pixel in enumerate(pixels):
                    if pixel == "1":
                        rectangle(
                            pen, 195 + 122 * column, 45 + (4 - row) * 132, 122, 132
                        )
        elif codepoint == 0x1F3F4:
            advance = EM
            rectangle(pen, 110, 0, 55, 760)
            rectangle(pen, 165, 340, 640, 420)
        store(name, pen, advance)

    # Merge adjacent paint operations of the same color into one outline.
    for drawing in drawings:
        code = drawing.attrib["id"]
        name = "flag" + code.replace("-", "")
        parts = []
        for shape in drawing:
            color = shape.attrib["fill"]
            if color not in palette:
                palette.append(color)
            if not parts or parts[-1][0] != color:
                parts.append((color, TTGlyphPen(None)))
            if shape.tag == SVG + "path":
                curves = Cu2QuPen(parts[-1][1], max_err=0.5)
                parse_path(
                    shape.attrib["d"],
                    TransformPen(curves, (GRID_SCALE, 0, 0, -GRID_SCALE, 0, FLAG_TOP)),
                )
                continue
            if shape.tag != SVG + "polygon":
                raise ValueError(f"Unsupported shape in {code}: {shape.tag}")
            points = [
                (round(float(x) * GRID_SCALE), FLAG_TOP - round(float(y) * GRID_SCALE))
                for x, y in (pair.split(",") for pair in shape.attrib["points"].split())
            ]
            contour(parts[-1][1], points)
        if not parts or name in glyphs:
            raise ValueError(f"Empty or duplicate flag {code}")
        # Provide a silhouette for engines that do not paint color layers.
        layers[name] = []
        for i, (color, pen) in enumerate(parts):
            layer = f"{name}.{i}"
            store(layer, pen, EM)
            layers[name].append((layer, palette.index(color)))
        first_layer = layers[name][0][0]
        glyphs[name] = glyphs[first_layer]
        metrics[name] = metrics[first_layer]
        inputs = " ".join(cmap[point] for point in sequence(code))
        features.append(f"sub {inputs} by {name};")

    builder = FontBuilder(EM, isTTF=True)
    builder.setupGlyphOrder(list(glyphs))
    builder.setupCharacterMap(cmap)
    builder.setupGlyf(glyphs)
    builder.setupHorizontalMetrics(metrics)
    builder.setupHorizontalHeader(ascent=880, descent=-120)
    builder.setupNameTable(
        {
            "familyName": "Mesh Talk Country Flags",
            "styleName": "Regular",
            "psName": "MeshTalkCountryFlags-Regular",
            "fullName": "Mesh Talk Country Flags",
            "uniqueFontIdentifier": "Mesh Talk Country Flags 1.0",
            "version": "Version 1.0",
        }
    )
    builder.setupOS2(
        sTypoAscender=880, sTypoDescender=-120, usWinAscent=880, usWinDescent=120
    )
    builder.setupPost()
    font = builder.font
    font["COLR"] = buildCOLR(layers, version=0)
    colors = [
        tuple(int(c[i : i + 2], 16) / 255 for i in (1, 3, 5)) + (1.0,) for c in palette
    ]
    font["CPAL"] = buildCPAL([colors])
    addOpenTypeFeaturesFromString(
        font, "feature rlig {\n" + "\n".join(features) + "\n} rlig;"
    )
    font["head"].created = font["head"].modified = 3800000000
    font.recalcTimestamp = False
    font.flavor = "woff2"
    font.save(OUTPUT)


if __name__ == "__main__":
    build()

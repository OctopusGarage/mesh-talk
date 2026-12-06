# Mesh Talk Country Flags

The Windows client bundles `MeshTalkCountryFlags.woff2`. Its editable
[SVG master](../../../../scripts/flags/flags.svg) contains 258 regional-indicator
pairs and the England, Scotland and Wales tag sequences. Each group is named
by region and uses local 60 × 40 coordinates. The group translations arrange
the drawings on a sheet for editing. Heraldic details are simplified for chat
text sizes.

Mesh Talk's drawings, lettering for standalone regional indicators, and font
builder are maintained in this repository under the [project license](../../../../LICENSE).
Flag designs and national symbols retain their respective status. The visual
reference was the [Flagpedia collection](https://flagpedia.net/download), which
its publisher describes as public domain. To preserve the actual inscriptions,
the Saudi white device and Iraqi green lettering use normalized paths from
[Saudi Arabia](https://flagcdn.com/sa.svg) and [Iraq](https://flagcdn.com/iq.svg).
Their reference SVG SHA-256 digests are
`7176d38f2e39fa7c96608f5ae85bb51ba964f1b9a972b33b0d04796fe4487f71` and
`b0de86ef9c1cfb0067e0989bffa6f15579e0c78b331fc29a9e3469aea3cbec20`,
respectively.

To rebuild offline, run `python3 scripts/flags/build.py` from the repository root
with fontTools 4.62.1 and Brotli 1.0.9 installed. The builder emits TrueType
outlines, COLR v0/CPAL color layers and required ligatures with fixed timestamps.
Only the WOFF2 is imported by the client.

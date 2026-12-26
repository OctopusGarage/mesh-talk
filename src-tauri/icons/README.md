# Desktop icons

[icons-src](../icons-src) is the SVG master for the Classic circuit M.
From the checkout root, render the 1024 × 1024 source and regenerate the
tracked Tauri artwork, settings preview and PWA variants. The transparent
mark omits the tile. The maskable version fills the square and keeps the
terminals inside the central 80% safe circle.

```sh
rsvg-convert src-tauri/icons-src -o src-tauri/icons/icon-source.png
node frontend/node_modules/@tauri-apps/cli/tauri.js icon src-tauri/icons/icon-source.png --output src-tauri/icons
cp src-tauri/icons/128x128.png frontend/src/assets/default-icons/classic.png
sed '/<rect /d' src-tauri/icons-src > frontend/src/assets/default-icons/mark.svg
cp src-tauri/icons/icon.png site/pwa/icon-512.png
rsvg-convert -w 192 -h 192 src-tauri/icons-src -o site/pwa/icon-192.png
sed -e 's/ rx="132"//' -e 's/scale(0.91)/scale(0.78)/' src-tauri/icons-src > site/pwa/maskable.svg
rsvg-convert src-tauri/icons/tray-template.svg -o src-tauri/icons/tray-template.png
```

The command generates the desktop and mobile icon sizes. Desktop packaging
selects its files in [tauri.conf.json](../tauri.conf.json). The
[macOS configuration](../tauri.macos.conf.json) also selects the separate
[tray template](tray-template.png), whose artwork is in
[tray-template.svg](tray-template.svg).

The [project README](../../README.md) displays the generated [Classic tile](icon.png).
The website navigation and both site and PWA favicons share the
[192 px PWA tile](../../site/pwa/icon-192.png). Keep these references on the
generated assets when refreshing the master.

## Built-in macOS presets

The [preset SVGs](../macos/default-icons/) use the same ribbon paths,
terminal rings and message point as Classic. Keep their 496-unit tile inside
the 512-unit canvas for the Dock packager, except for Pine, which uses the
full canvas like Classic. The packager renders Pine directly from SVG. Obsidian retains the file name
`graphite`. Refresh both the native artwork and the settings previews together:

```sh
rsvg-convert -w 128 -h 128 src-tauri/macos/default-icons/pine.svg -o frontend/src/assets/default-icons/pine.png
for preset in glacier aurora graphite sorbet pearl; do
  source_icon="src-tauri/macos/default-icons/$preset"
  rsvg-convert -w 512 -h 512 "$source_icon.svg" -o "$source_icon.png"
  rsvg-convert -w 128 -h 128 "$source_icon.svg" -o "frontend/src/assets/default-icons/$preset.png"
done
```

If recompressing desktop PNG, ICO or ICNS files, use lossless compression
and compare every decoded size and RGBA pixel with the
generated original. Preserve each container's icon entries and legacy masks.

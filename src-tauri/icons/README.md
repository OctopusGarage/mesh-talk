# Desktop icons

[icon-source.png](icon-source.png) is the 1024 × 1024 application artwork.
After updating it, run the repository's Tauri CLI from the checkout root:

```sh
node frontend/node_modules/@tauri-apps/cli/tauri.js icon src-tauri/icons/icon-source.png --output src-tauri/icons
```

The command generates the desktop and mobile icon sizes. Desktop packaging
selects its files in [tauri.conf.json](../tauri.conf.json). The
[macOS configuration](../tauri.macos.conf.json) also selects the separate
[tray template](tray-template.png), whose artwork is in
[tray-template.svg](tray-template.svg).

The checked-in desktop PNG, ICO and ICNS use lossless PNG recompression.
After regenerating them, compare every decoded size and RGBA pixel with the
generated original. Preserve each container's icon entries and legacy masks.

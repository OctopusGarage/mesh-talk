import { createHash } from "node:crypto";
import { readFile, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { join } from "node:path";
import { crc32, deflateSync, inflateSync } from "node:zlib";

// Match portrait screen points, not the smaller standalone viewport. The
// turned screen uses the same device dimensions but swaps the PNG axes.
const phones = [
  [320, 568, 2],
  [375, 667, 2],
  [414, 736, 3],
  [375, 812, 3],
  [414, 896, 2],
  [414, 896, 3],
  [390, 844, 3],
  [428, 926, 3],
  [393, 852, 3],
  [430, 932, 3],
  [402, 874, 3],
  [420, 912, 3],
  [440, 956, 3],
];

// The same composition drives the installed image and the inline first frame.
const colors = {
  sky: ["#f1fafa", "#04161e"],
  air: ["#fbfdfd", "#071e2b"],
  sea: ["#dcf1ff", "#062943"],
  cyan: ["#64e6d5", "#006b6d"],
  iris: ["#73baff", "#114cad"],
  left: ["#009f99", "#11d1bd"],
  middle: ["#ffffff", "#96fff7"],
  right: ["#258cff", "#56afff"],
  ink: ["#102839", "#f3fbff"],
};

async function scene(master) {
  const gradients = master.slice(
    master.indexOf("<linearGradient"),
    master.indexOf("</defs>"),
  );
  const circuit = master.slice(master.indexOf("<path"), master.indexOf("</g>"));
  const lines = [];
  for (let i = 0; i < 15; i++) {
    const d =
      `M-5 ${646 + i * 13}C120 ${620 + i * 7} 194 ${829 - i * 5} 405 ${689 + i * 9}` +
      `M-5 ${794 - i * 7}C140 ${817 - i * 8} 277 ${606 + i * 13} 405 ${645 + i * 4}`;
    lines.push(`<path opacity="${(0.78 - i * 0.041).toFixed(2)}" d="${d}"/>`);
  }
  return (await readFile(new URL("./pwa-startup.svg", import.meta.url), "utf8"))
    .replace("</defs>", gradients + "</defs>")
    .replace("<!-- classic -->", circuit)
    .replace("<!-- strands -->", lines.join(""));
}

const assetId = (bytes) =>
  createHash("sha256").update(bytes).digest("hex").slice(0, 12);

// Keep the published tile at its original size. A top-left corner clears
// both the circuit and the upper-right area used by notification badges.
function developmentCorner(maskable) {
  const corner = maskable
    ? "M0 51V0H51Z"
    : "M0 42V21.53A21.53 21.53 0 0 1 21.53 0H42Z";
  // Inset the lettering on the full-bleed tile for circular launcher masks.
  const center = maskable ? 21.5 : 16.3;
  return `<path fill="#ffbf24" d="${corner}"/>
    <path fill="#151921" fill-rule="evenodd"
      transform="translate(${center} ${center}) rotate(-45) scale(.114 .12) translate(-153 -67)" d="
      M39 29H70C124 29 124 105 70 105H39Z M60 47V87H69C94 87 94 47 69 47Z
      M121 29H177V46H142V58H174V75H142V88H178V105H121Z
      M185 29H208L227 82L245 29H267L238 105H215Z"/>`;
}

function stampVector(svg, maskable) {
  // The Classic master and its full-bleed variant share this viewBox.
  if (!svg.includes('viewBox="714 51 613 613"'))
    throw Error("Review the development corner against the new icon viewBox");
  return svg.replace("</svg>",
    `  <g transform="translate(714 51) scale(6.13)">${developmentCorner(maskable)}</g>\n</svg>`);
}

// Resvg emits one IDAT between IHDR and IEND. Recompress the filtered
// scanlines without touching pixels, color values or the launcher mask.
function compactIcon(png) {
  const start = 8 + 12 + 13; // signature and IHDR
  const end = start + 12 + png.readUInt32BE(start);
  if (
    png.toString("ascii", start + 4, start + 8) !== "IDAT" ||
    png.toString("ascii", end + 4, end + 8) !== "IEND" ||
    end + 12 !== png.length
  ) throw Error("Unexpected launcher PNG structure");
  const pixels = inflateSync(png.subarray(start + 8, end - 4));
  const data = deflateSync(pixels, { level: 9 });
  const chunk = Buffer.alloc(12 + data.length);
  chunk.writeUInt32BE(data.length);
  chunk.write("IDAT", 4);
  data.copy(chunk, 8);
  chunk.writeUInt32BE(crc32(chunk.subarray(4, -4)), chunk.length - 4);
  return Buffer.concat([png.subarray(0, start), chunk, png.subarray(end)]);
}

async function developmentIcons(pwa, master, Resvg, html) {
  // Render the touch icon from the vector at native resolution. Overlay the
  // existing PNGs one-to-one to preserve the pixels of both published sizes.
  const touch = compactIcon(new Resvg(stampVector(master, false), {
    fitTo: { mode: "width", value: 180 },
  }).render().asPng());
  for (const size of [192, 512]) {
    const path = join(pwa, `icon-${size}.png`);
    const base = await readFile(path, "base64");
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="${size}" height="${size}">
      <image width="${size}" height="${size}" xlink:href="data:image/png;base64,${base}"/>
      <g transform="scale(${size / 100})">${developmentCorner(false)}</g>
    </svg>`;
    await writeFile(path, compactIcon(new Resvg(svg).render().asPng()));
  }
  const maskPath = join(pwa, "maskable.svg");
  await writeFile(maskPath, stampVector(await readFile(maskPath, "utf8"), true));
  const manifestPath = join(pwa, "manifest.webmanifest");
  const manifest = JSON.parse(await readFile(manifestPath, "utf8"));
  const name = "Mesh Talk Dev";
  manifest.short_name = manifest.name = name;
  await writeFile(manifestPath, JSON.stringify(manifest));
  // Safari prioritizes apple-touch-icon. Give it a fresh, immutable URL.
  const file = `touch-dev-${assetId(touch)}.png`;
  await writeFile(join(pwa, file), touch);
  const link = '<link rel="apple-touch-icon" href="./icon-192.png" />';
  if (!html.includes(link)) throw Error("Missing PWA touch icon");
  return {
    html: html.replace(link, `<link rel="apple-touch-icon" sizes="180x180" href="./${file}" />
    <meta name="apple-mobile-web-app-title" content="${name}" />`),
    icons: [file],
  };
}

// iOS selects one optional launch image. Never precache other device sizes.
export async function startupPage(root, pwa, html, developmentPwa) {
  const require = createRequire(import.meta.url);
  const { Resvg } = require(
    require.resolve("@resvg/resvg-js", {
      paths: [import.meta.dirname, join(root, "frontend")],
    }),
  );
  const master = await readFile(join(root, "src-tauri/icons-src"), "utf8");
  const svg = await scene(master);
  const initial = svg.replace(/<path class="wordmark"[^>]+\/>/, "");
  if (initial === svg) throw Error("Missing delayed launch wordmark");
  const links = [];
  for (const [w, h, scale] of phones) {
    for (const orientation of ["portrait", "landscape"]) {
      const portrait = orientation === "portrait";
      const width = (portrait ? w : h) * scale;
      const height = (portrait ? h : w) * scale;
      for (const theme of ["light", "dark"]) {
        const art = initial
          .replace(
            'width="100%" height="100%"',
            `width="${width}" height="${height}" viewBox="0 0 ${width / scale} ${height / scale}"`,
          )
          .replace(
            /var\(--(\w+)\)/g,
            (_, key) => colors[key][Number(theme === "dark")],
          );
        const bytes = new Resvg(art, { font: { loadSystemFonts: false } })
          .render()
          .asPng();
        const id = assetId(bytes);
        const file = `launch-${width}x${height}-${id}.png`;
        await writeFile(join(pwa, file), bytes);
        const media = `(device-width: ${w}px) and (device-height: ${h}px) and (-webkit-device-pixel-ratio: ${scale}) and (orientation: ${orientation}) and (prefers-color-scheme: ${theme})`;
        links.push(
          `<link rel="apple-touch-startup-image" media="${media}" href="./${file}">`,
        );
      }
    }
  }
  const palette = (index) =>
    Object.entries(colors)
      .map(([key, pair]) => `--${key}:${pair[index]};`)
      .join("");
  const style = `<style>#launch{${palette(0)}}@media(prefers-color-scheme:dark){#launch{${palette(1)}}}</style>`;
  const page = html
    .replace("<!-- startup-images -->", style + links.join("\n"))
    .replace("<!-- startup-mark -->", svg);
  return developmentPwa
    ? developmentIcons(pwa, master, Resvg, page)
    : { html: page, icons: [] };
}

import { createHash } from "node:crypto";
import { readFile, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { join } from "node:path";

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

async function scene(root) {
  const master = await readFile(join(root, "src-tauri/icons-src"), "utf8");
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

// iOS selects one optional launch image. Never precache other device sizes.
export async function startupPage(root, pwa, html) {
  const require = createRequire(import.meta.url);
  const { Resvg } = require(
    require.resolve("@resvg/resvg-js", {
      paths: [import.meta.dirname, join(root, "frontend")],
    }),
  );
  const svg = await scene(root);
  const links = [];
  for (const [w, h, scale] of phones) {
    for (const orientation of ["portrait", "landscape"]) {
      const portrait = orientation === "portrait";
      const width = (portrait ? w : h) * scale;
      const height = (portrait ? h : w) * scale;
      for (const theme of ["light", "dark"]) {
        const art = svg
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
        const id = createHash("sha256")
          .update(bytes)
          .digest("hex")
          .slice(0, 12);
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
  return html
    .replace("<!-- startup-images -->", style + links.join("\n"))
    .replace("<!-- startup-mark -->", svg);
}

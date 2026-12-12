import { readFile, writeFile } from "node:fs/promises";
import { pathToFileURL } from "node:url";

const prepared =
  "<!-- Mesh-Talk removed unused Archify drilldown navigation. -->";

export function prepareDiagram(html) {
  if (html.includes(prepared)) return html;
  const start = html.indexOf("      function isSafeRelativeHtmlHref(");
  const end = html.indexOf("      function relationshipsFor(", start);
  if (start < 0 || end < 0)
    throw Error("Unrecognized Archify drilldown runtime");
  if (
    /<(?:a|g|svg)\b[^>]*\s(?:data-archify-drilldown|data-node-drilldowns|data-parent-href)(?:=|\s|>)/.test(
      html,
    )
  ) {
    throw Error("Public diagrams use the gallery for navigation");
  }
  const withoutDrilldowns = html.slice(0, start) + html.slice(end);
  const result = withoutDrilldowns
    .replace(
      /^\s*var (?:parentBackBar|parentBackBtn|drilldownsSection|drilldownsList) = document\.getElementById\([^\n]+\n/gm,
      "\n",
    )
    .replace(/^ +renderDrilldowns\(node\);\n/m, "")
    .replace(
      /^ +\/\/ Ctrl\/Cmd\+[^\n]*\n[\s\S]*?(?=^ +var id = node\.getAttribute\('data-node-id'\);)/m,
      "",
    )
    .replace(
      /^ +\/\/ 双击同样[^\n]*\n[\s\S]*?(?=^ +svg\.addEventListener\('keydown')/m,
      "",
    )
    .replace(
      /^ +if \(parentBackBtn\) parentBackBtn\.addEventListener[^\n]*\n +rewriteDrilldownAnchors\(\);\n +syncParentBackControls\(\);\n/m,
      "",
    )
    .replace("<head>", "<head>\n" + prepared);
  if (
    /\b(?:openPrimaryDrilldown|renderDrilldowns|hrefWithFrom|navigateToParent|rewriteDrilldownAnchors|syncParentBackControls)\s*\(/.test(
      result,
    )
  ) {
    throw Error("Unexpected remaining Archify drilldown runtime");
  }
  return result;
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(process.argv[1]).href
) {
  for (const path of process.argv.slice(2)) {
    const html = await readFile(path, "utf8");
    await writeFile(path, prepareDiagram(html));
  }
}

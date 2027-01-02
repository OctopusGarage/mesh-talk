import { mkdir, readFile, writeFile } from "node:fs/promises";
import { createRequire } from "node:module";
import { join, posix } from "node:path";
import { escapeHtml as e } from "./render.mjs";

// Pages and the frontend's browser fixture install dependencies independently.
const require = createRequire(import.meta.url);
const MarkdownIt = require(
  require.resolve("markdown-it", {
    paths: [import.meta.dirname, join(import.meta.dirname, "../../frontend")],
  }),
);
const md = new MarkdownIt({ html: false }).disable("image");

// Publication is explicit. Following every relative link recursively would
// turn internal engineering notes and source files into public landing pages.
const groups = {
  "Privacy and trust": [
    "docs/network/post-office-metadata-privacy.md",
    "docs/features/privacy-controls.md",
    "docs/features/peer-trust.md",
    "SECURITY.md",
  ],
  "Using Mesh-Talk": [
    "docs/features/settings.md",
    "docs/features/backup-recovery.md",
    "CHANGELOG.md",
    "docs/updates.md",
    "docs/features/customization-packs.md",
    "docs/features/message-forwarding.md",
    "docs/features/favorites.md",
    "docs/features/mesh-drive.md",
    "docs/features/group-conversation-reception.md",
    "docs/features/lan-review.md",
  ],
  "Deployment and integration": [
    "docs/operations/deployment-guide.md",
    "docs/operations/platform-permissions.md",
    "docs/operations/troubleshooting-guide.md",
    "docs/post-office-release.md",
    "docs/operations/post-office-macos-service.md",
    "docs/operations/post-office-windows-service.md",
    "docs/network/routed-network-discovery.md",
    "docs/network/post-office-federation.md",
    "docs/features/bot-integrations.md",
    "tools/help/README.md",
  ],
  Architecture: [
    "docs/network/network-topologies.md",
    "docs/network-design-reference.md",
    "docs/architecture/attachment-transfer.md",
    "docs/ARCHITECTURE.md",
    "docs/decisions.md",
  ],
};
const files = Object.values(groups).flat();
const paths = new Map(
  files.map((file) => [
    file,
    "reference/" +
      (file === "tools/help/README.md"
        ? "public-help"
        : posix.basename(file, ".md").toLowerCase().replaceAll("_", "-")) +
      ".html",
  ]),
);
paths.set("README.md", "index.html");
paths.set("docs/README.md", "reference/index.html");

const blob =
  /^https:\/\/github\.com\/OctopusGarage\/mesh-talk\/blob\/(?:main|[a-f0-9]{40})\//;
export function manualLinks(body, base) {
  return body.replace(/\]\((https:\/\/[^)\s]+)\)/g, (match, url) => {
    if (!blob.test(url)) return match;
    const { hash } = new URL(url);
    const path = paths.get(url.replace(blob, "").split("#")[0]);
    if (!path) throw Error("Missing public guide for " + url);
    return "](" + new URL(path + hash, base).href + ")";
  });
}

function destination(href, file, topics) {
  if (href.startsWith("#")) return href;
  if (href.startsWith("https://octopusgarage.github.io/mesh-talk/")) {
    return (
      "../" + href.slice("https://octopusgarage.github.io/mesh-talk/".length)
    );
  }
  const [path, fragment] = href.split("#");
  const suffix = fragment ? "#" + fragment : "";
  if (/^https:\/\//.test(path) && !blob.test(path)) {
    return /^https:\/\/(?:raw\.githubusercontent\.com|github\.com\/[^/]+\/[^/]+\/(?:blob|tree|raw)\/)/i.test(
      path,
    )
      ? null
      : href;
  }
  const source = blob.test(path)
    ? path.replace(blob, "")
    : posix.join(posix.dirname(file), path);
  if (source === "docs/help/README.md") return "../help/index.html";
  const topic = source.match(/^docs\/help\/topics\/([\w-]+)\.md$/)?.[1];
  if (topics.has(topic)) return "../help/" + topic + ".html" + suffix;
  return paths.has(source) ? "../" + paths.get(source) + suffix : null;
}

function render(source, file, topics) {
  const tokens = md.parse(source, {});
  const ids = new Set(),
    contents = [];
  let title;
  for (const [i, token] of tokens.entries()) {
    if (token.type === "heading_open") {
      const label = tokens[i + 1].children.map((t) => t.content).join("");
      const stem = label
        .toLowerCase()
        .replace(/[^\p{L}\p{N} _-]/gu, "")
        .replaceAll(" ", "-");
      let id = stem;
      for (let n = 1; ids.has(id); n++) id = stem + "-" + n;
      ids.add(id);
      token.attrSet("id", id);
      if (token.tag === "h1") title ??= label;
      if (token.tag === "h2")
        contents.push('<a href="#' + id + '">' + e(label) + "</a>");
    }
    let textOnly = false;
    for (const child of token.children ?? []) {
      if (child.type === "link_open") {
        const target = destination(child.attrGet("href"), file, topics);
        textOnly = !target;
        if (target) child.attrSet("href", target);
      }
      if (textOnly && ["link_open", "link_close"].includes(child.type)) {
        child.tag = "span";
        child.attrs = null;
      }
    }
  }
  if (!title) throw Error("Missing reference title in " + file);
  return {
    title,
    contents: contents.join(""),
    body: md.renderer.render(tokens, md.options, {}),
  };
}

export async function publishReferences(root, out, base, data) {
  await mkdir(join(out, "reference"), { recursive: true });
  const topics = new Set(data.topics.map((t) => t.id));
  const pages = new Map();
  for (const file of files) {
    let source = await readFile(join(root, file), "utf8");
    if (file === "CHANGELOG.md") {
      // Older generated entries include raw commit and comparison links.
      source = source
        .replace(/ \(\[[0-9a-f]+\]\(https:\/\/github\.com\/OctopusGarage\/mesh-talk\/commit\/[0-9a-f]+\)\)/g, "")
        .replace(/^(## )\[([\d.]+)\]\(https:\/\/github\.com\/OctopusGarage\/mesh-talk\/compare\/[^)]+\)/gm, "$1$2")
        .replace(/^# Changelog$/m, `# Changelog

[Stable downloads](https://octopusgarage.github.io/mesh-talk/#download) · [Installation and verification](https://github.com/OctopusGarage/mesh-talk/releases/latest) · [Update guide](docs/updates.md)`);
    }
    pages.set(file, render(source, file, topics));
  }
  const sections = Object.entries(groups).map(
    ([name, list]) =>
      "<h2>" +
      name +
      "</h2><ul>" +
      list
        .map(
          (file) =>
            '<li><a href="../' +
            paths.get(file) +
            '">' +
            e(pages.get(file).title) +
            "</a></li>",
        )
        .join("") +
      "</ul>",
  );
  pages.set("docs/README.md", {
    title: "Technical reference",
    contents:
      '<a href="../help/index.html">User guide</a><a href="../architecture/index.html">Architecture diagrams</a>',
    body: "<h1>Technical reference</h1>" + sections.join(""),
  });
  const urls = [];
  for (const [file, { title, contents, body }] of pages) {
    const path = paths.get(file),
      url = new URL(path, base);
    urls.push(url);
    await writeFile(
      join(out, path),
      `<!doctype html>
<html lang="en" class="manual"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>${e(title)} · Mesh-Talk</title><link rel="canonical" href="${e(url.href)}">
<link rel="stylesheet" href="../theme.css"><link rel="stylesheet" href="../help/style.css"></head>
<body class="reference"><a class="skip" href="#main">Skip to content</a>
<header><div class="breadcrumb"><a class="wordmark" href="../index.html">Mesh-Talk</a> / <a href="index.html">Reference</a></div><a href="../help/index.html">User guide</a></header>
<div class="layout"><aside><details><summary>${file === "docs/README.md" ? "Explore" : "On this page"}</summary><nav>${contents}</nav></details></aside>
<main id="main"><article>${body}<footer><a href="index.html">All reference guides</a></footer></article></main></div></body></html>\n`,
    );
  }
  return urls;
}

import { createRequire } from "node:module";
import { fileURLToPath, pathToFileURL } from "node:url";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { escapeHtml } from "./render.mjs";

// Pages installs only tools/help. Browser shards install only frontend.
// Both manifests pin the same parser so either fixture renders identical HTML.
const parser = createRequire(import.meta.url).resolve("parse5", {
  paths: [
    import.meta.dirname,
    fileURLToPath(new URL("../../frontend/", import.meta.url)),
  ],
});
const { parse, serialize } = await import(pathToFileURL(parser).href);

function localize(node, messages, code) {
  if (["script", "style", "code", "pre"].includes(node.tagName)) return;
  if (node.nodeName === "#text") {
    const key = node.value.trim().replace(/\s+/g, " ");
    if (Object.hasOwn(messages, key))
      node.value = node.value.replace(
        /\S[\s\S]*?(?=\s*$)/,
        () => messages[key],
      );
    return;
  }
  for (const attr of node.attrs ?? []) {
    if (["alt", "aria-label", "placeholder", "title"].includes(attr.name))
      attr.value = messages[attr.value] ?? attr.value;
    if (
      (!node.attrs.some((a) => a.name === "hreflang") ||
        attr.value === "blog/") &&
      ["src", "href"].includes(attr.name) &&
      !/^(?:[a-z]+:|[#/])/i.test(attr.value)
    )
      attr.value = "../" + attr.value;
    if (attr.name === "srcset")
      attr.value = attr.value.replaceAll("screenshots/", "../screenshots/");
  }
  if (node.tagName === "select") {
    for (const child of node.childNodes)
      if (child.attrs?.some((a) => a.name === "value" && a.value === code))
        child.attrs.push({ name: "selected", value: "" });
    return;
  }
  for (const child of node.childNodes ?? []) localize(child, messages, code);
}

export async function publishLanding(html, base, destination, schema) {
  const languages = [
    ...html.matchAll(
      /<option value="([a-zA-Z-]+)" lang="\1">([^<]+)<\/option>/g,
    ),
  ].map(([, code, label]) => ({
    code,
    label,
    path: code === "en" ? "" : code.toLowerCase() + "/",
  }));
  if (
    languages[0]?.code !== "en" ||
    new Set(languages.map((l) => l.path)).size !== languages.length
  )
    throw Error("Invalid site language selector");
  const alternates = [...languages, { code: "x-default", path: "" }]
    .map(
      ({ code, path }) =>
        `<link rel="alternate" hreflang="${code}" href="${escapeHtml(new URL(path, base).href)}">`,
    )
    .join("\n");
  const urls = [];
  const titleKey = html.match(/<title>([^<]+)<\/title>/)[1];
  const descriptionKey = html.match(
    /name="description"\s+content="([^"]+)"/,
  )[1];
  const previewKey = html.match(
    /property="og:image:alt"\s+content="([^"]+)"/,
  )[1];
  for (const { code, path } of languages) {
    const url = new URL(path, base);
    urls.push(url);
    const messages = JSON.parse(
      await readFile(join(destination, "locales", code + ".json"), "utf8"),
    );
    const title = messages[titleKey],
      description = messages[descriptionKey];
    if (!title || !description || !messages[previewKey])
      throw Error("Missing landing metadata for " + code);
    const links = languages
      .map(
        (l) =>
          `<a lang="${l.code}" hreflang="${l.code}" href="${path ? "../" : "./"}${l.code === "en" ? "?lang=en" : l.path}"${l.code === code ? ' aria-current="page"' : ""}>${l.label}</a>`,
      )
      .join(" ");
    const data = {
      ...schema,
      alternateName: "Mesh Talk",
      url: url.href,
      description: path ? description : schema.description,
    };
    let page = html
      .replace(
        "<!-- PUBLIC_SITE_METADATA -->",
        () =>
          alternates +
          `\n<script type="application/ld+json">${JSON.stringify(data).replaceAll("<", "\\u003c")}</script>`,
      )
      .replace("<!-- LANGUAGE_LINKS -->", () => links)
      .replace(
        '<html lang="en">',
        () => `<html lang="${code}" data-landing="${code}">`,
      )
      .replace(
        /<title>[^<]+<\/title>/,
        () => `<title>${escapeHtml(title)}</title>`,
      )
      .replace(
        /((?:name="description"|property="og:(?:title|description|url)")\s+content=")[^"]+"/g,
        (_, prefix) =>
          prefix +
          escapeHtml(
            prefix.includes("og:title")
              ? title
              : prefix.includes("og:url")
                ? url.href
                : description,
          ) +
          '"',
      )
      .replace(
        /rel="canonical" href="[^"]+"/,
        () => `rel="canonical" href="${escapeHtml(url.href)}"`,
      );
    if (path) {
      const tree = parse(page);
      const document = tree.childNodes.find((n) => n.tagName === "html");
      const head = document.childNodes.find((n) => n.tagName === "head");
      for (const node of head.childNodes) {
        const resource = node.attrs?.find((a) =>
          ["href", "src"].includes(a.name),
        );
        if (resource && !/^[a-z]+:/i.test(resource.value))
          resource.value = "../" + resource.value;
        if (node.attrs?.some((a) => a.value === "og:image:alt"))
          node.attrs.find((a) => a.name === "content").value =
            messages[previewKey];
      }
      localize(
        document.childNodes.find((n) => n.tagName === "body"),
        messages,
        code,
      );
      page = serialize(tree);
    }
    await mkdir(join(destination, path), { recursive: true });
    await writeFile(join(destination, path, "index.html"), page);
  }
  return urls;
}

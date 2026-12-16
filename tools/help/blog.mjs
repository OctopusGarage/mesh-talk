import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join } from "node:path";
import { escapeHtml as escape, renderMarkdown } from "./render.mjs";

// Newest first. The first entry is the lead story. Keep issue dates explicit.
const entries = [
  [
    "recovery",
    "Engineering",
    "2026-12-16",
    "architecture/group-recovery.html",
    "Trace group recovery",
  ],
  [
    "office",
    "Guides",
    "2026-12-16",
    "help/offline-office.html",
    "Set up an offline office",
  ],
  [
    "relay",
    "Product",
    "2026-12-16",
    "help/post-offices.html",
    "Configure a post office",
  ],
  [
    "core",
    "Engineering",
    "2026-12-16",
    "architecture/index.html",
    "Explore the architecture",
  ],
  [
    "routes",
    "Guides",
    "2026-12-16",
    "help/routed-networks.html",
    "Check your network settings",
  ],
];

const categories = [...new Set(entries.map(([, category]) => category))];
const stamp = (p) =>
  `<span class="stamp">${p.category} <time datetime="${p.date}">${new Date(p.date).toLocaleDateString("en-US", { month: "short", day: "numeric", year: "numeric", timeZone: "UTC" })}</time><span>${p.minutes} min read</span></span>`;

// Original diagram for the three-peer recovery story.
const figure = `<svg class="handoff" viewBox="0 0 480 300" role="img" aria-label="Alice goes offline after Bob gets her message. Bob passes the saved copy to Carol.">
<defs><pattern id="dots" width="16" height="16" patternUnits="userSpaceOnUse"><circle cx="8" cy="8" r="1" fill="#396057"/></pattern></defs>
<rect width="480" height="300" fill="#102922"/><rect width="480" height="300" fill="url(#dots)"/>
<g fill="none" stroke-width="2"><path d="M74 190Q140 70 240 85" stroke="#9badac" stroke-dasharray="6 7"/>
<path d="M240 85Q340 70 406 190m-19-5 19 5 4-19" stroke="#acf4d5"/>
<circle cx="240" cy="85" r="50" stroke="#426c60"/><circle cx="240" cy="85" r="37" stroke="#75b8a2"/></g>
<g fill="#acf4d5"><circle cx="240" cy="85" r="23"/><circle cx="406" cy="207" r="12"/><circle cx="74" cy="207" r="11" fill="#102922" stroke="#aebfbd" stroke-width="2"/>
<path d="M325 92h34v24h-34z"/><path d="m325 93 17 13 17-13" stroke="#102922" stroke-width="2" fill="none"/></g>
<g fill="#dcf4eb" text-anchor="middle" font-size="18"><text x="74" y="246">Alice</text><text x="240" y="164">Bob</text><text x="406" y="246">Carol</text></g>
<text x="74" y="266" fill="#aec6be" text-anchor="middle" font-size="13">offline</text></svg>`;

// Blog-only blocks. Keep the manual's restricted Markdown and URL rules intact.
function renderStory(sections) {
  const headings = [];
  const blocks = sections.map((block) => {
    if (block.startsWith("## ")) {
      const title = block.slice(3);
      const id = title
        .toLowerCase()
        .replace(/[^a-z0-9]+/g, "-")
        .replace(/-$/, "");
      if (!id || headings.some((h) => h.id === id))
        throw Error("Invalid blog section: " + title);
      headings.push({ title, id });
      return `<h2 id="${id}"><a href="#${id}">${escape(title)}</a></h2>`;
    }
    if (block.startsWith("```rust\n") && block.endsWith("\n```"))
      return `<pre><code>${escape(block.slice(8, -4))}</code></pre>`;
    if (block.startsWith("|")) {
      const [names, divider, ...rows] = block.split("\n").map((line) =>
        line
          .split("|")
          .slice(1, -1)
          .map((s) => s.trim()),
      );
      if (
        !names.length ||
        divider?.length !== names.length ||
        !divider.every((s) => s === "---") ||
        !rows.length ||
        rows.some((r) => r.length !== names.length)
      )
        throw Error("Invalid blog table");
      const th = names
        .map((name) => `<th scope="col">${escape(name)}</th>`)
        .join("");
      const body = rows
        .map(
          ([name, ...values]) =>
            `<tr><th scope="row">${escape(name)}</th>${values.map((v) => `<td>${escape(v)}</td>`).join("")}</tr>`,
        )
        .join("");
      return `<div class="evidence" tabindex="0" role="region" aria-label="${escape(headings.at(-1).title)}"><table><thead><tr>${th}</tr></thead><tbody>${body}</tbody></table></div>`;
    }
    return renderMarkdown(block);
  });
  const links = headings
    .map(({ title, id }) => `<a href="#${id}">${escape(title)}</a>`)
    .join("");
  return `<details class="contents"><summary>In this article</summary>${links}</details>${blocks.join("\n")}`;
}

export async function publishBlog(destination, base) {
  const root = join(destination, "blog");
  const home = new URL("blog/", base);
  const posts = await Promise.all(
    entries.map(async ([slug, category, date, guide, label]) => {
      const source = await readFile(
        new URL(`posts/${slug}.en.md`, import.meta.url),
        "utf8",
      );
      const [heading, intro, ...sections] = source.trim().split(/\r?\n\r?\n/);
      if (!heading.startsWith("# ") || !intro || !sections.length)
        throw Error("Incomplete blog post: " + slug);
      return {
        slug,
        category,
        date,
        guide,
        label,
        source,
        title: heading.slice(2),
        summary: intro.replaceAll("`", ""),
        minutes: Math.ceil(source.split(/\s+/).length / 220),
        body: renderStory(sections),
        url: new URL(slug + "/", home),
      };
    }),
  );
  const urls = [];
  async function page(path, title, description, content, post) {
    const dir = join(root, path),
      url = new URL(path, home);
    const prefix = path ? "../" : "./",
      site = prefix + "../";
    const data = {
      "@context": "https://schema.org",
      "@type": post ? "BlogPosting" : "Blog",
      url: url.href,
      inLanguage: "en",
      name: title,
      description,
      ...(post
        ? {
            headline: title,
            datePublished: post.date,
            author: { "@type": "Organization", name: "OctopusGarage" },
          }
        : {
            blogPost: posts
              .filter((p) => !path || p.category === title)
              .map((p) => p.url.href),
          }),
    };
    if (urls.some((u) => u.href === url.href))
      throw Error("Duplicate blog route: " + path);
    urls.push(url);
    await mkdir(dir, { recursive: true });
    if (post)
      await writeFile(
        join(dir, "index.md"),
        post.source +
          `\n[Original article](${url}) · [${post.label}](${new URL(post.guide, base)})\n`,
      );
    await writeFile(
      join(dir, "index.html"),
      `<!doctype html>
<html lang="en" class="manual"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width, initial-scale=1">
<title>${escape(title)} · Mesh-Talk</title><meta name="description" content="${escape(description)}">
<link rel="canonical" href="${escape(url)}"><link rel="alternate" type="application/rss+xml" href="${prefix}feed.xml">
${post ? '<link rel="alternate" type="text/markdown" href="index.md">' : ""}
<meta property="og:title" content="${escape(title)}"><meta property="og:type" content="${post ? "article" : "website"}">
<meta property="og:url" content="${escape(url)}"><meta property="og:description" content="${escape(description)}">
<meta property="og:image" content="${escape(new URL("screenshots/app-conversations.webp", base))}">
<script type="application/ld+json">${JSON.stringify(data).replaceAll("<", "\\u003c")}</script>
<link rel="stylesheet" href="${site}theme.css"><link rel="stylesheet" href="${site}blog.css"></head>
<body><a class="skip" href="#content">Skip to content</a><header><a class="brand" href="${site}">Mesh-Talk</a><a href="${prefix}">Blog</a><a href="${site}help/index.html">User guide</a><a href="${prefix}feed.xml">RSS</a></header>
<main id="content">${content}</main><footer><a href="${prefix}">All articles</a><a href="${site}#download">Download Mesh-Talk ↗</a></footer></body></html>`,
    );
  }
  for (const category of ["All", ...categories]) {
    const all = category === "All",
      prefix = all ? "./" : "../";
    const nav = ["All", ...categories]
      .map(
        (c) =>
          `<a href="${prefix}${c === "All" ? "" : c.toLowerCase() + "/"}"${c === category ? ' aria-current="page"' : ""}>${c}</a>`,
      )
      .join("");
    const list = posts
      .filter((p) => all || p.category === category)
      .map((p, i) => {
        const lead = all && i === 0;
        return `<a class="story ${lead ? "lead" : ""}" href="${prefix}${p.slug}/"><div>${stamp(p)}<h2>${escape(p.title)}</h2><p>${escape(p.summary)}</p></div>${lead && p.slug === "recovery" ? figure : '<span class="arrow" aria-hidden="true">↗</span>'}</a>`;
      })
      .join("");
    await page(
      all ? "" : category.toLowerCase() + "/",
      all ? "Blog" : category,
      all
        ? "Stories and practical guides from the team building Mesh-Talk."
        : category + " articles from Mesh-Talk.",
      `<h1>${all ? "Blog" : category}</h1><nav aria-label="Categories">${nav}</nav>${list}`,
    );
  }
  for (const p of posts) {
    const next =
      posts.find((other) => other !== p && other.category === p.category) ??
      posts[0];
    await page(
      p.slug + "/",
      p.title,
      p.summary,
      `<article>${stamp(p)}<h1>${escape(p.title)}</h1><p class="intro">${escape(p.summary)}</p>${p.slug === "recovery" ? `<figure>${figure}<figcaption>Bob supplies a copy. Alice remains the author.</figcaption></figure>` : ""}${p.body}<p class="reference"><a href="../../${p.guide}">${escape(p.label)} →</a></p><aside>Read next <a href="../${next.slug}/">${escape(next.title)}</a></aside></article>`,
      p,
    );
  }
  await writeFile(
    join(root, "feed.xml"),
    `<?xml version="1.0" encoding="UTF-8"?>
<rss version="2.0"><channel><title>Mesh-Talk Blog</title><link>${escape(home)}</link><description>Product, engineering and guides</description><language>en</language>
${posts.map((p) => `<item><title>${escape(p.title)}</title><description>${escape(p.summary)}</description><link>${escape(p.url)}</link><guid>${escape(p.url)}</guid><category>${p.category}</category><pubDate>${new Date(p.date).toUTCString()}</pubDate></item>`).join("\n")}
</channel></rss>`,
  );
  return {
    urls,
    index: posts.map((p) => `- [${p.title}](${p.url}index.md)`).join("\n"),
  };
}

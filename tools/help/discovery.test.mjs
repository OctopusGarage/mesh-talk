import test from "node:test";
import assert from "node:assert/strict";
import { readFile, writeFile, mkdtemp, rm, access } from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { fixture, topic } from "./fixture.mjs";
import { buildHelp } from "./build.mjs";

const base = "https://example.test/products/chat/help/";
test("help discovery preserves canonical version scope and escapes metadata", async (t) => {
  const root = await fixture(t),
    out = join(root, "out");
  await writeFile(
    join(root, "docs/help/catalog.json"),
    JSON.stringify({
      schemaVersion: 1,
      language: "en",
      topics: [{ ...topic, summary: 'Find "peers" & <devices>' }],
    }),
  );
  await buildHelp({ root, out, url: base });
  for (const prefix of ["", "v/0.4.0/"]) {
    const html = await readFile(join(out, prefix, "connect.html"), "utf8");
    assert.ok(
      html.includes(
        `<link rel="canonical" href="${base}${prefix}connect.html">`,
      ),
    );
    assert.ok(
      html.includes(
        'name="description" content="Find &quot;peers&quot; &amp; &lt;devices&gt;"',
      ),
    );
    const index = await readFile(join(out, prefix, "index.html"), "utf8");
    assert.ok(index.includes('type="text/markdown" href="index.md"'));
    const markdown = await readFile(join(out, prefix, "index.md"), "utf8");
    assert.ok(markdown.includes(`${base}${prefix}connect.md`));
    assert.ok(markdown.includes("0.4.0"));
    const article = await readFile(join(out, prefix, "connect.md"), "utf8");
    assert.match(
      article,
      /^# Connect devices\n\nDocumentation source version: 0\.4\.0\./,
    );
    assert.ok(
      article.includes(
        `[Canonical HTML article](${base}${prefix}connect.html)`,
      ),
    );
    assert.match(
      article,
      /\[Latest Stable release\]\(https:\/\/github\.com\/OctopusGarage\/mesh-talk\/releases\/latest\)/,
    );
    assert.ok(article.includes("[Again](connect.md)"));
    const full = await readFile(join(out, prefix, "llms-full.txt"), "utf8");
    assert.ok(full.includes(`${base}${prefix}connect.html`));
    assert.ok(full.includes("not proof of a published Stable release"));
    assert.ok(full.includes("# Connect devices"));
    assert.ok(full.includes(`[Again](${base}${prefix}connect.md)`));
  }
});

test("help sitemap lists current canonical HTML once, excluding representations and snapshots", async (t) => {
  const root = await fixture(t),
    out = join(root, "out");
  await buildHelp({ root, out, url: base });
  const sitemap = await readFile(join(out, "sitemap.xml"), "utf8");
  assert.deepEqual(
    [...sitemap.matchAll(/<loc>(.*?)<\/loc>/g)].map((m) => m[1]),
    [base + "index.html", base + "connect.html"],
  );
  assert.doesNotMatch(sitemap, /lastmod|\/v\/|\.md<|\.json</);
});

test("invalid publication URLs fail before writing output", async (t) => {
  const root = await fixture(t),
    out = join(root, "out");
  for (const url of [
    "http://example.test/help/",
    "https://example.test/help",
    "https://example.test/help/?lang=en",
    "https://example.test/help/#intro",
    "https://user:pass@example.test/help/",
  ]) {
    await assert.rejects(buildHelp({ root, out, url }), /Help URL/);
    await assert.rejects(access(out));
  }
});

test("public site builds share the manual and honor a custom project subpath", async (t) => {
  const { buildPublicSite } = await import("./build-site.mjs");
  const out = await mkdtemp(join(tmpdir(), "mesh-discovery-"));
  t.after(() => rm(out, { recursive: true, force: true }));
  const url = "https://example.test/products/chat-$$/";
  const data = await buildPublicSite({ out, url });
  const recovery = await readFile(join(out, "404.html"), "utf8");
  const links = [...recovery.matchAll(/(?:href|src)="([^"]+)"/g)].map(
    ([, target]) => new URL(target, new URL("missing/deep/page", url)).href,
  );
  for (const path of [
    "theme.css",
    "landing.css",
    "i18n.js",
    "",
    "help/index.html",
    "#download",
  ]) {
    assert.ok(
      links.includes(new URL(path, url).href),
      `Missing recovery target: ${path}`,
    );
  }
  const html = await readFile(join(out, "index.html"), "utf8");
  assert.match(html, /rel="alternate" type="text\/markdown" href="index.md"/);
  assert.match(html, /rel="describedby" type="text\/plain" href="llms.txt"/);
  assert.ok(html.includes(`<link rel="canonical" href="${url}"`));
  assert.doesNotMatch(html, /https:\/\/octopusgarage\.github\.io\/mesh-talk\//);
  const description = html.match(
    /<meta\s+name="description"\s+content="([^"]+)"/,
  )?.[1];
  assert.ok(description, "The landing page needs a search description");
  assert.equal(
    html.match(/<meta\s+property="og:description"\s+content="([^"]+)"/)?.[1],
    description,
  );
  assert.match(description, /LAN messenger/i);
  assert.match(description, /end-to-end encrypted/i);
  assert.match(description, /across subnets over existing routes/i);
  const schema = JSON.parse(
    html.match(/<script type="application\/ld\+json">([\s\S]*?)<\/script>/)[1],
  );
  assert.equal(schema["@type"], "SoftwareApplication");
  assert.equal(schema.url, url);
  assert.equal(schema.softwareVersion, undefined);
  assert.equal(schema.aggregateRating, undefined);
  const manualOverview = data.topics.find((t) => t.id === "about-mesh-talk");
  assert.equal(schema.description, manualOverview.summary);
  const overview = await readFile(join(out, "index.md"), "utf8");
  assert.ok(overview.includes(manualOverview.body.split("\n")[0]));
  assert.ok(overview.includes(`${url}help/routed-networks.md`));
  assert.ok(overview.includes(`Documentation source version: ${data.version}`));
  const llms = await readFile(join(out, "llms.txt"), "utf8");
  assert.ok(llms.includes(`> ${manualOverview.summary}\n`));
  assert.ok(llms.includes(`${url}index.md`));
  for (const topic of data.topics)
    assert.ok(llms.includes(`${url}help/${topic.id}.md`));
  const full = await readFile(join(out, "llms-full.txt"), "utf8");
  assert.ok(full.includes("# About Mesh-Talk"));
  const sitemap = await readFile(join(out, "sitemap.xml"), "utf8");
  const locations = [...sitemap.matchAll(/<loc>(.*?)<\/loc>/g)].map(
    (m) => m[1],
  );
  const locationSet = new Set(locations);
  assert.equal(locationSet.size, locations.length);
  assert.ok(locationSet.has(url));
  const feed = await readFile(join(out, "blog/feed.xml"), "utf8");
  const posts = [...feed.matchAll(/<guid>([^<]+)<\/guid>/g)].map((m) => m[1]);
  assert.equal(new Set(posts).size, 5);
  for (const path of [
    "blog/",
    "blog/engineering/",
    "blog/product/",
    "blog/guides/",
    ...posts.map((u) => u.slice(url.length)),
  ]) {
    const page = await readFile(join(out, path, "index.html"), "utf8");
    assert.ok(locationSet.has(url + path));
    assert.ok(page.includes(`rel="canonical" href="${url + path}"`));
    assert.match(page, /<html lang="en"/);
    const metadata = JSON.parse(
      page.match(/<script type="application\/ld\+json">(.+?)<\/script>/)[1],
    );
    if (posts.includes(url + path)) {
      assert.equal(metadata["@type"], "BlogPosting");
      assert.ok(llms.includes(url + path + "index.md"));
      const text = await readFile(join(out, path, "index.md"), "utf8");
      assert.ok(text.startsWith("# " + metadata.headline));
      assert.ok(text.includes(url + path));
      const headings = [...page.matchAll(/<h2 id="([^"]+)"/g)].map((m) => m[1]);
      assert.ok(headings.length);
      for (const id of headings) assert.ok(page.includes(`href="#${id}"`));
      if (text.includes("| --- |")) assert.match(page, /<th scope="row">/);
      if (text.includes("```rust")) assert.match(page, /<pre><code>/);
      assert.doesNotMatch(page, /```rust|\| --- \|/);
    }
  }
  const locales = [
    "en",
    "es",
    "pt-BR",
    "ja",
    "ko",
    "zh-Hans",
    "zh-Hant",
    "yue",
  ];
  const route = (code) => (code === "en" ? "" : code.toLowerCase() + "/");
  for (const code of locales) {
    const path = route(code);
    const content = await readFile(join(out, path, "index.html"), "utf8");
    const messages = JSON.parse(
      await readFile(join(out, "locales", code + ".json"), "utf8"),
    );
    assert.ok(locationSet.has(url + path));
    assert.ok(
      content.includes(`hreflang="en" href="${path ? "../" : ""}blog/"`),
    );
    assert.ok(content.includes(`<html lang="${code}"`));
    assert.ok(content.includes(`<link rel="canonical" href="${url + path}"`));
    assert.ok(content.includes(`<h1>${messages["Serverless LAN chat"]}`));
    for (const other of [...locales, "x-default"]) {
      const target = other === "x-default" ? url : url + route(other);
      assert.ok(content.includes(`hreflang="${other}" href="${target}"`));
    }
    if (path) {
      assert.ok(content.includes('src="../i18n.js"'));
      assert.ok(content.includes('href="../help/index.html"'));
      assert.ok(content.includes('src="../screenshots/'));
      assert.ok(content.includes('href="../index.md"'));
      const app = JSON.parse(
        content.match(
          /<script type="application\/ld\+json">([\s\S]*?)<\/script>/,
        )[1],
      );
      assert.equal(app.url, url + path);
      assert.ok(
        content.includes(
          `property="og:description" content="${app.description}"`,
        ),
      );
    }
  }
  assert.ok(locationSet.has(`${url}help/offline-office.html`));
  assert.ok(llms.includes(`${url}help/offline-office.md`));
  assert.ok(locationSet.has(`${url}architecture/index.html`));
  assert.match(html, /href="architecture\/index\.html"/);
  const gallery = await readFile(join(out, "architecture/index.html"), "utf8");
  assert.ok(
    gallery.includes(
      `<link rel="canonical" href="${url}architecture/index.html"`,
    ),
  );
  const diagrams = [
    ...gallery.matchAll(/href="([a-z]+(?:-[a-z]+)+)\.html"/g),
  ].map(([, slug]) => slug);
  const uniqueDiagrams = new Set(diagrams);
  assert.equal(uniqueDiagrams.size, 23);
  for (const slug of uniqueDiagrams) {
    const diagram = await readFile(
      join(out, "architecture", `${slug}.html`),
      "utf8",
    );
    assert.match(diagram, /href="diagram-theme.css"/);
    assert.match(diagram, /href="index.html">Architecture<\/a>/);
    assert.match(diagram, /id="archify-source-evidence-data"/);
    assert.match(
      diagram,
      /Mesh-Talk removed unused Archify drilldown navigation/,
    );
    assert.doesNotMatch(
      diagram,
      /function (?:navigateToParent|hrefWithFrom|renderDrilldowns)\(/,
    );
    assert.match(diagram, /id="archify-software-notices"/);
    assert.doesNotMatch(
      diagram,
      /<footer class="page-feedback|<a class="diagram-guide-credit|<button id="code-analysis-info"/,
    );
  }
  assert.match(gallery, /href="third-party-notices.txt"/);
  const notices = await readFile(
    join(out, "architecture", "third-party-notices.txt"),
    "utf8",
  );
  assert.match(notices, /Apache License/);
  assert.match(notices, /JetBrains Mono/);
  for (const topic of data.topics)
    assert.ok(locationSet.has(`${url}help/${topic.id}.html`));
  for (const location of locations) {
    const relative = location.slice(url.length) || "index.html";
    await access(join(out, relative));
  }
  await assert.rejects(access(join(out, "market")));
});

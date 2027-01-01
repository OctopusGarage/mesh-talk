import { createHash } from "node:crypto";
import { Resvg } from "@resvg/resvg-js";
import test from "node:test";
import { parse } from "parse5";
import assert from "node:assert/strict";
import {
  mkdir,
  readdir,
  readFile,
  writeFile,
  mkdtemp,
  rm,
  access,
} from "node:fs/promises";
import { join } from "node:path";
import { tmpdir } from "node:os";
import { fixture, topic } from "./fixture.mjs";
import { readPosts, categoryPath } from "./blog-posts.mjs";
import { renderFigure } from "./blog-figures.mjs";
import { publishBlog } from "./blog.mjs";
import { reviewCase } from "./blog-eval.mjs";
import { buildHelp } from "./build.mjs";

import { writeProtocolFixture } from "./site-fixture.mjs";

async function protocolFixture(t) {
  const dir = await mkdtemp(join(tmpdir(), "mesh-site-binding-"));
  t.after(() => rm(dir, { recursive: true, force: true }));
  await writeProtocolFixture(dir);
  return dir;
}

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

async function checkPublishedLinks(out, url) {
  const base = new URL(url);
  const files = new Set(
    (await readdir(out, { recursive: true })).map((name) =>
      name.replaceAll("\\", "/"),
    ),
  );
  const ids = new Map(),
    links = [];
  for (const file of files) {
    if (!file.endsWith(".html")) continue;
    const pageIds = new Set();
    ids.set(file, pageIds);
    const nodes = [parse(await readFile(join(out, file), "utf8"))];
    while (nodes.length) {
      const node = nodes.pop();
      nodes.push(...(node.childNodes ?? []));
      for (const { name, value } of node.attrs ?? []) {
        if (name === "id") pageIds.add(value);
        if (name !== "href" && name !== "src") continue;
        const target = new URL(value, new URL(file, url));
        assert.doesNotMatch(
          target.href,
          /^https?:\/\/(?:raw\.githubusercontent\.com\/|github\.com\/[^/]+\/[^/]+\/(?:blob|tree|raw)\/)/i,
          file,
        );
        if (target.origin !== base.origin) continue;
        assert.ok(
          target.href.startsWith(url),
          file + " escapes project path: " + target,
        );
        links.push([file, target]);
      }
    }
  }
  for (const [file, target] of links) {
    const path = decodeURIComponent(
      target.pathname.slice(base.pathname.length),
    );
    const key = path === "" || path.endsWith("/") ? path + "index.html" : path;
    assert.ok(files.has(key), file + " links to missing " + key);
    if (target.hash && ids.has(key)) {
      assert.ok(
        ids.get(key).has(decodeURIComponent(target.hash.slice(1))),
        file + " links to missing " + key + target.hash,
      );
    }
  }
}

test("link checks ignore script text but validate real script sources", async (t) => {
  const out = await mkdtemp(join(tmpdir(), "mesh-link-check-"));
  t.after(() => rm(out, { recursive: true, force: true }));
  const file = join(out, "index.html");
  await writeFile(file, `<script>const example = 'href="absent"';</script >`);
  await checkPublishedLinks(out, base);
  await writeFile(file, "<script src='missing.js'></script>");
  await assert.rejects(checkPublishedLinks(out, base), /links to missing missing.js/);
});

test("public site builds share the manual and honor a custom project subpath", async (t) => {
  const { buildPublicSite } = await import("./build-site.mjs");
  const out = await mkdtemp(join(tmpdir(), "mesh-discovery-"));
  t.after(() => rm(out, { recursive: true, force: true }));
  const url = "https://example.test/products/chat-$$/";
  const data = await buildPublicSite({ out, url, bindings: await protocolFixture(t) });
  await checkPublishedLinks(out, url);
  for (const [prefix, relative] of [
    ["", "../"],
    ["v/" + data.version + "/", "../../../"],
  ]) {
    const calls = await readFile(
      join(out, "help", prefix, "calls.html"),
      "utf8",
    );
    assert.ok(
      calls.includes(
        'href="' +
          relative +
          'reference/post-office-federation.html#one-to-one-call-deployment"',
      ),
    );
  }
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
  const pwa = await readFile(join(out, "pwa", "index.html"), "utf8");
  for (const [page, tile] of [
    [html, "pwa/icon-192.png"],
    [pwa, "./icon-192.png"],
  ]) {
    assert.ok(page.includes(`rel="icon" type="image/png" sizes="192x192" href="${tile}"`));
    assert.ok(page.includes(`src="${tile}"`));
  }
  assert.deepEqual(
    await readFile(join(out, "pwa", "icon-512.png")),
    await readFile(new URL("../../src-tauri/icons/icon.png", import.meta.url)),
  );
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
  // Published references keep their URLs when the source guides move.
  for (const slug of [
    "deployment-guide",
    "platform-permissions",
    "troubleshooting-guide",
    "customization-packs",
    "post-office-macos-service",
    "post-office-windows-service",
  ]) {
    assert.ok(locationSet.has(url + "reference/" + slug + ".html"), slug);
  }
  assert.ok(
    locationSet.has(url + "reference/post-office-metadata-privacy.html"),
  );
  assert.match(html, /href="reference\/post-office-metadata-privacy.html"/);
  const feed = await readFile(join(out, "blog/feed.xml"), "utf8");
  const posts = [...feed.matchAll(/<guid>([^<]+)<\/guid>/g)].map((m) => m[1]);
  const articles = await readPosts();
  assert.deepEqual(
    posts,
    articles.map((p) => url + "blog/" + p.slug + "/"),
  );
  for (const path of [
    "blog/",
    "blog/archive/",
    ...new Set(articles.map((p) => "blog/" + categoryPath(p.category) + "/")),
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
      assert.equal(page.includes('class="contents"'), headings.length > 0);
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

function assertCornerOnly(base, stamped, size, leg) {
  // Compare rendered RGBA, including transparent edges, at the launcher size.
  function pixels(bytes) {
    const art = bytes[0] === 137
      ? `<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="${size}" height="${size}">
          <image width="${size}" height="${size}" xlink:href="data:image/png;base64,${bytes.toString("base64")}"/>
        </svg>`
      : bytes;
    return new Resvg(art, { fitTo: { mode: "width", value: size } }).render().pixels;
  }
  const before = pixels(base);
  const after = pixels(stamped);
  let amber = 0;
  for (let y = 0; y < size; ++y) {
    for (let x = 0; x < size; ++x) {
      const i = 4 * (y * size + x);
      if (before.readUInt32LE(i) === after.readUInt32LE(i)) continue;
      assert.ok(x + y < size * leg, "Change outside the top-left triangle");
      assert.ok(before[i + 1] < 60 && before[i + 2] < 60, "Badge covers the Classic mark");
      if (after[i] > 240 && after[i + 1] > 160 && after[i + 2] < 70) amber++;
    }
  }
  assert.ok(amber > size * size * 0.04, "Missing high-contrast amber development corner");
}

test("PWA channels differ only in installation artwork, labels, build metadata and their digests", async (t) => {
  const { buildPublicSite } = await import("./build-site.mjs");
  const out = await mkdtemp(join(tmpdir(), "mesh-pwa-channel-"));
  t.after(() => rm(out, { recursive: true, force: true }));
  const asset = (file) => readFile(join(out, "pwa", file), "utf8");
  const bindings = await protocolFixture(t);
  await assert.rejects(buildPublicSite({ out, bindings: join(bindings, "missing") }), /Missing PWA protocol binding/);
  await buildPublicSite({ out, bindings });
  const worker = await asset("sw.js");
  const precache = JSON.parse(worker.match(/^const files = (.+);$/m)[1]);
  for (const file of [
    "shell.js", "scanner.js", "install.js", "share-card.js", "install.svg", "install-dev.svg", "desktop.svg", "scan-worker.js", "jsqr.js", "jsqr-license.txt",
    "office.js", "office-access.js", "live-call.js", "voice-session.js", "connection.js", "routes.js", "alerts.js", "notifications.js", "root-setup.js", "device.js", "enroll.js",
    "ratchet.js", "message.js", "receipt.js", "privacy.js", "offline.js", "recipient.js", "chat-tools.js",
    "notification-preview.js",
    "message-actions.js", "chat-navigation.js",
    "history-reader.js", "storage-worker.js", "storage-jobs.js", "storage-codec.js",
    "message-storage.js", "directory.js", "outbox.js", "app.js",
  ]) {
    assert.match(precache[file], /^[0-9a-f]{64}$/);
    assert.ok((await asset(file)).length);
  }
  for (const file of ["mesh_talk_protocol.js", "mesh_talk_protocol_bg.wasm"]) {
    const bytes = await readFile(join(bindings, file));
    assert.deepEqual(await readFile(join(out, "pwa", file)), bytes);
    assert.equal(precache[file], createHash("sha256").update(bytes).digest("hex"));
  }
  assert.ok(!Object.hasOwn(precache, "web-envelope.js"));
  for (const file of ["envelope.js", "event.js", "wire.js", "mailbox.js", "http.js", "office-request.js"]) {
    const owner = file === "envelope.js" ? "wasm-envelope.js" : file;
    const source = await readFile(new URL("../../packages/web-protocol/" + owner, import.meta.url), "utf8");
    assert.equal(await asset(file), source);
    assert.equal(precache[file], createHash("sha256").update(source).digest("hex"));
  }
  for (const classic of ["shell.js", "scan-worker.js", "recover.js", "sw.js"]) {
    assert.doesNotMatch(await asset(classic), /^\s*(export|import)\b/m);
  }
  assert.match(await asset("scanner.js"), /export function scanCode/);
  assert.match(await asset("install.js"), /export function installControls/);
  for (const recovery of ["recover.html", "recover.js"]) {
    assert.ok((await asset(recovery)).length);
    assert.ok(!Object.hasOwn(precache, recovery));
  }
  const manifest = JSON.parse(await asset("manifest.webmanifest"));
  assert.equal(manifest.name, "Mesh Talk");
  assert.equal(manifest.short_name, manifest.name);
  const html = await asset("index.html");
  assert.match(html, /<title>Mesh Talk<\/title>/);
  const publicIcon = '<link rel="apple-touch-icon" href="./icon-192.png" />';
  assert.ok(html.includes(publicIcon));
  assert.doesNotMatch(html, /touch-dev-|Mesh Talk Dev/);
  const splash = [...html.matchAll(/rel="apple-touch-startup-image" media="([^"]+)" href="\.\/(launch-(\d+)x(\d+)-([a-f0-9]+)\.png)"/g)];
  assert.ok(splash.length && new Set(splash.map(([, media]) => media)).size === splash.length);
  for (const [, media, file, width, height, digest] of splash) {
    assert.ok(!Object.hasOwn(precache, file), "Do not install other phones' startup images");
    const png = await readFile(join(out, "pwa", file));
    assert.equal(png.readUInt32BE(16), Number(width));
    assert.equal(png.readUInt32BE(20), Number(height));
    assert.equal(createHash("sha256").update(png).digest("hex").slice(0, 12), digest);
    assert.ok(media.includes(Number(width) < Number(height) ? "orientation: portrait" : "orientation: landscape"));
  }
  assert.equal(splash.filter(([, , , w, h]) => w === "1179" && h === "2556").length, 2);
  const preview = "https://mesh-talk-pwa-uat-ebf2db82.kingson4wu.workers.dev/mesh-talk/";
  const staged = join(out, "preview");
  await buildPublicSite({ out: staged, url: preview, bindings, developmentPwa: true });
  const dev = (file) => readFile(join(staged, "pwa", file));
  const devHtml = (await dev("index.html")).toString();
  const touch = devHtml.match(/<link rel="apple-touch-icon" sizes="180x180" href="\.\/(touch-dev-([a-f0-9]{12})\.png)" \/>\s*<meta name="apple-mobile-web-app-title" content="Mesh Talk Dev" \/>/);
  assert.ok(touch);
  assert.match(html, /name="mesh-talk-build" content="stable\/\d+\.\d+\.\d+/);
  assert.match(devHtml, /name="mesh-talk-build" content="dev\/\d+\.\d+\.\d+/);
  assert.equal(devHtml.replace(touch[0], publicIcon).replace('content="dev/', 'content="stable/'), html);
  assert.deepEqual(JSON.parse(await dev("manifest.webmanifest")), {
    ...manifest, name: "Mesh Talk Dev", short_name: "Mesh Talk Dev",
  });
  const original = (file) => readFile(join(out, "pwa", file));
  assertCornerOnly(await original("maskable.svg"), await dev("maskable.svg"), 512, 0.51);
  const digest = (bytes) => createHash("sha256").update(bytes).digest("hex");
  for (const [file, size] of [[touch[1], 180], ["icon-192.png", 192], ["icon-512.png", 512]]) {
    const png = await dev(file);
    assert.equal(png.readUInt32BE(16), size);
    assert.equal(png.readUInt32BE(20), size);
    const base = size === 180
      ? await readFile(new URL("../../src-tauri/icons-src", import.meta.url))
      : await original(file);
    assertCornerOnly(base, png, size, 0.42);
    if (size === 180) assert.equal(digest(png).slice(0, 12), touch[2]);
  }
  const devWorker = (await dev("sw.js")).toString();
  const devCache = JSON.parse(devWorker.match(/^const files = (.+);$/m)[1]);
  assert.deepEqual(Object.keys(devCache).sort(), [...Object.keys(precache), touch[1]].sort());
  const logic = (script) => script.replace(/^const (cacheName|files) = .+;$/gm, "");
  assert.equal(logic(devWorker), logic(worker));
  assert.notEqual(devWorker.match(/^const cacheName = .+;$/m)[0], worker.match(/^const cacheName = .+;$/m)[0]);
  const artwork = ["index.html", "manifest.webmanifest", "icon-192.png", "icon-512.png", "maskable.svg"];
  for (const file of [touch[1], ...artwork]) {
    const key = file === "index.html" ? "./" : file;
    assert.equal(devCache[key], digest(await dev(file)), file);
    assert.notEqual(devCache[key], precache[key]);
  }
  const entries = await readdir(join(out, "pwa"));
  assert.deepEqual((await readdir(join(staged, "pwa"))).sort(), [...entries, touch[1]].sort());
  for (const file of entries) {
    if (artwork.includes(file) || file === "sw.js") continue;
    assert.equal(devCache[file], precache[file], file);
    assert.deepEqual(
      await dev(file),
      await readFile(join(out, "pwa", file)),
      file,
    );
  }
  const { hostedOffice, installationReport } = await import(join(out, "pwa", "install.js"));
  const report = (ua, build) => JSON.parse(installationReport(ua, build));
  assert.deepEqual(report("iPhone; CPU iPhone OS 18_3 like Mac OS X", "dev/1.2.3"), {
    platform: "iphone", client: "pwa", systemVersion: null, channel: "dev", version: "1.2.3",
  });
  assert.equal(report("Mozilla/5.0 (iPad; CPU OS 17_1)", "stable/1.2.3").platform, "ipad");
  assert.equal(report("Linux; Android 13", "stable/1.2.3").platform, "android");
  assert.deepEqual(report("Macintosh; Intel Mac OS X 10_15_7", "dev.example"), {
    platform: "unknown", client: "pwa", systemVersion: null, channel: "unknown", version: null,
  });
  const office = hostedOffice(preview + "pwa/");
  assert.equal(office.url, "https://mesh-talk-public-post-office.kingson4wu.workers.dev");
  assert.match(office.key, /^[a-f0-9]{64}$/);
  assert.deepEqual(hostedOffice("https://octopusgarage.github.io/mesh-talk/pwa/"), office);
  assert.equal(hostedOffice("https://self.example/mesh-talk/pwa/"), undefined);
});

test("one Markdown file adds an independent proposal without changing earlier exports", async (t) => {
  const root = await mkdtemp(join(tmpdir(), "mesh-post-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const source = join(root, "posts");
  await mkdir(source);
  const doc = (date, category, fields = "") => `---
date: ${date}
category: ${category}
${fields}---

# A question

An introduction.

One paragraph without headings.
`;
  const first = join(source, "prior.md");
  await writeFile(
    first,
    doc(
      "2024-01-10",
      "Field Notes",
      "revision: " + "a".repeat(40) + "\nevidence: retired/path.rs\n",
    ),
  );
  const publish = () =>
    publishBlog(root, new URL("https://example.test/p/"), source);
  const read = (name) => readFile(join(root, "blog", name), "utf8");
  await publish();
  const before = await read("prior/index.md");
  for (const output of [before, await read("prior/index.html")]) {
    assert.doesNotMatch(output, /at publication|retired\/path|a{40}/i);
  }
  assert.doesNotMatch(
    await read("prior/index.html"),
    /Read next|In this article/,
  );
  const second = join(source, "idea.md");
  await writeFile(
    second,
    doc("2026-02-10", "Design", "kind: Proposal\n") +
      "\n```js\n<x>\n\na()\n```\n" +
      "\n```paths\nA & B\nLive | Alice > Bob\nLater | Alice > <office> > Bob\n```\n",
  );
  const { urls, index } = await publish();
  assert.ok(urls.some((url) => url.pathname === "/p/blog/design/"));
  assert.match(index, /idea\/index.md.*Proposal/);
  assert.equal(await read("prior/index.md"), before);
  assert.match(
    await read("archive/index.html"),
    /year-2026.*idea\/.*year-2024.*prior\//s,
  );
  assert.match(await read("feed.xml"), /idea\/.*prior\//s);
  assert.match(
    await read("idea/index.html"),
    /Design · Proposal.*&lt;x&gt;\n\na\(\)/s,
  );
  const illustrated = await read("idea/index.html");
  assert.match(illustrated, /<figcaption>A &amp; B<\/figcaption>/);
  assert.match(illustrated, /<li>&lt;office&gt;<\/li>/);
  assert.match(await read("idea/index.md"), /Alice > <office> > Bob/);
  const [proposal] = await readPosts(source);
  const review = await reviewCase(proposal, root);
  assert.deepEqual(review.context_files, []);
  assert.match(review.scenario, /Proposal/);
  for (const [input, error] of [
    [
      doc("2025-01-01", "Design") + "\n```paths\nBad\nLive | A > > B\n```",
      /Invalid blog diagram path/,
    ],
    [doc("2025-02-29", "Design"), /publication date/],
    [doc("2025-02-28", "Prior"), /Conflicting/],
    [doc("2025-02-28", "Archive"), /Conflicting/],
    [
      doc("2025-02-28", "Ideas", "kind: Proposal\nkind: Guide\n"),
      /invalid field/,
    ],
    [doc("2025-02-28", "Ideas", "evidence: missing.rs\n"), /invalid snapshot/],
    [
      doc("2025-02-28", "Ideas") +
        "https://github.com/OctopusGarage/mesh-talk/blob/main/x",
      /pin historical/,
    ],
  ]) {
    await writeFile(second, input);
    await assert.rejects(publish, error);
  }
});

test("blog diagrams preserve direction, proportions and escaped text without scripts", () => {
  const figure = (type, data) =>
    renderFigure(["```" + type, "<title>", data, "```"].join("\n"));
  const sequence = figure("sequence", "A | B | C\n3 > 1 | <img>\n--- | Later");
  assert.match(sequence, /signal back.*grid-column:1 \/ 3/);
  assert.match(sequence, /&lt;img&gt;/);
  assert.doesNotMatch(sequence, /<img>|<title>/);
  assert.match(sequence, /3 &gt; 1 \| &lt;img&gt;/);
  assert.match(
    figure("window", "10:00 | 11:00 | 12:00 | 13:00\nA | 45 | 135"),
    /margin-left:25%;width:50%/,
  );
  assert.match(figure("bars", "A | 1.5\nB | 6"), /width:25%/);
  assert.match(figure("pieces", "A | 10"), /class="full".*class="empty"/);
  assert.equal(figure("rust", "fn main() {}"), null);
  for (const [type, data] of [
    ["sequence", "A | B | C\n1 > 1 | Loop"],
    ["sequence", "A | B | C\n1 > 4 | Unknown"],
    ["window", "10:00 | 10:15 | 11:00 | 13:00\nA | 0 | 20"],
    ["window", "10:00 | 11:00 | 12:00 | 13:00\nA | 0 | 181"],
    ["pieces", "A | 01\nB | 1"],
    ["pieces", "A | 02"],
    ["bars", "A | 3;display:none"],
    ["bars", "A | 0"],
  ])
    assert.throws(() => figure(type, data), /Invalid blog figure/);
});

import { execFile } from "node:child_process";
import { promisify } from "node:util";
import { cp, readdir, readFile, writeFile } from "node:fs/promises";
import { createHash } from "node:crypto";
import { publishBlog } from "./blog.mjs";
import { publishLanding } from "./landing.mjs";
import { basename, resolve, join, sep } from "node:path";
import { createRequire } from "node:module";
import { pathToFileURL } from "node:url";
import { escapeHtml } from "./render.mjs";
import { manualLinks, publishReferences } from "./reference.mjs";
import { buildHelp } from "./build.mjs";
import { isDiagramPage, publishDiagrams } from "./publish-diagrams.mjs";
import { repositoryRoot } from "./load.mjs";
import {
  publicationBase,
  sitemap,
  absoluteTopicLinks,
  documentationScope,
} from "./discovery.mjs";

export async function buildPublicSite({
  root = repositoryRoot,
  pwaDev = false,
  pwaWasm = true,
  out,
  url = "https://octopusgarage.github.io/mesh-talk/",
} = {}) {
  if (!out) throw Error("Output directory required");
  const base = publicationBase(url, "Site");
  const destination = resolve(out),
    source = resolve(root, "site");
  if (
    destination === resolve(root) ||
    destination === source ||
    destination.startsWith(source + sep)
  )
    throw Error("Output must not overwrite site sources");
  const bindings = join(root, "packages/web-protocol/generated");
  const bindingAssets = new Map();
  if (pwaWasm) {
    for (const name of ["mesh_talk_protocol.js", "mesh_talk_protocol_bg.wasm"]) {
      try {
        bindingAssets.set(name, await readFile(join(bindings, name)));
      } catch (error) {
        if (error.code !== "ENOENT") throw error;
        throw Error(
          "Missing PWA protocol binding. Run npm run build:wasm --prefix packages/web-protocol.",
          { cause: error },
        );
      }
    }
  }
  const data = await buildHelp({
    root,
    out: join(destination, "help"),
    projectBase: base,
    transformBody: (body) => manualLinks(body, base),
    url: new URL("help/", base).href,
  });
  const overview = data.topics.find((topic) => topic.id === "about-mesh-talk");
  if (!overview) throw Error("Missing about-mesh-talk manual topic");
  const diagramSource = join(source, "architecture");
  await cp(source, destination, {
    recursive: true,
    filter: (path) =>
      path !== join(source, "market") &&
      !(
        path.startsWith(diagramSource + sep) &&
        (isDiagramPage(basename(path)) ||
          path.endsWith(".json") ||
          path.endsWith(".gitattributes"))
      ),
  });
  const pwa = join(destination, "pwa");
  // Keep classic scripts (shell and decoder worker) and ESM at their
  // installed URLs. Derive the precache from this build, never stale output.
  const compiler = createRequire(import.meta.url).resolve("typescript/bin/tsc", {
    paths: [import.meta.dirname, join(root, "frontend")],
  });
  // Service workers run without DOM globals. Compile each environment
  // separately and include only the files emitted by these invocations.
  const emitted = [];
  for (const config of ["tsconfig.json", "tsconfig.worker.json"]) {
    const { stdout } = await promisify(execFile)(process.execPath, [
      compiler, "--project", join(root, "pwa", config), "--outDir", pwa,
      "--listEmittedFiles", "--pretty", "false",
    ]).catch((error) => {
      throw Error(error.stdout || error.message, { cause: error });
    });
    const outputs = stdout.split(/\r?\n/).filter(line => line.startsWith("TSFILE: "))
      .map(line => line.slice(8));
    if (!outputs.length) throw Error("No TypeScript outputs from " + config);
    emitted.push(...outputs);
  }
  const files = await readdir(join(source, "pwa"));
  // Replace source re-exports before hashing. The deployed shell can be
  // hosted at any subpath and must never fetch files outside its scope.
  for (const name of ["envelope", "wire", "mailbox", "http", "office-request"]) {
    const file = name + ".js";
    const target = join(pwa, file);
    const typed = !files.includes(file);
    const shim = await readFile(typed ? join(root, "pwa/src", file) : target, "utf8");
    if (typed) files.push(file);
    if (shim.trim() !== `export * from "../../packages/web-protocol/${file}";`)
      throw Error("Unexpected PWA protocol entry " + file);
    await cp(join(root, "packages/web-protocol", file), target);
  }
  // Project only shared UI labels from the desktop catalogs. Keep the source
  // HTML readable and usable in isolation, without shipping desktop dictionaries.
  const catalogs = await Promise.all(["en", "zh-Hans"].map(async (lang) =>
    JSON.parse(await readFile(join(root, "frontend/src/locales", lang + ".json"), "utf8")),
  ));
  const entry = join(pwa, "index.html");
  const localized = (await readFile(entry, "utf8")).replace(
    /data-common="([a-zA-Z]+)\.([a-zA-Z]+)"\s+data-zh="[^"]+"\s*>[^<]+</g,
    (_, group, key) => {
      const words = catalogs.map((dict) => dict[group]?.[key]);
      if (words.some((word) => typeof word !== "string" || !word.trim() || word.includes("{")))
        throw Error("Missing PWA label " + group + "." + key);
      return 'data-zh="' + escapeHtml(words[1]) + '">' + escapeHtml(words[0]) + "<";
    },
  );
  if (localized.includes('data-common=')) throw Error("Unresolved shared PWA label");
  await writeFile(entry, localized);
  // Label only development builds, before computing the offline shell revision.
  if (pwaDev) {
    const index = join(pwa, "index.html");
    const html = await readFile(index, "utf8");
    if (!html.includes("<!--pwa-channel-->")) throw Error("Missing PWA channel marker");
    await writeFile(index, html
      .replace("<!--pwa-channel-->", '<span id="dev-badge" data-zh="开发版">DEV</span>')
      .replace("<title>Mesh Talk</title>", "<title>Mesh Talk Dev</title>"));
    const manifest = join(pwa, "manifest.webmanifest");
    const data = JSON.parse(await readFile(manifest, "utf8"));
    data.name = data.short_name = "Mesh Talk Dev";
    await writeFile(manifest, JSON.stringify(data, null, 2) + "\n");
  }
  // Self-host the decoder and its license. No runtime CDN or frame uploads.
  // Pages installs tools/help. The native E2E cohort installs frontend.
  // Both lockfiles pin the same decoder already used by desktop QR reading.
  const decoder = pathToFileURL(createRequire(import.meta.url).resolve("jsqr", {
    paths: [import.meta.dirname, join(root, "frontend")],
  }));
  await cp(decoder, join(pwa, "jsqr.js"));
  await cp(new URL("../LICENSE", decoder), join(pwa, "jsqr-license.txt"));
  const hash = createHash("sha256");
  const integrity = {};
  files.push("jsqr.js", "jsqr-license.txt");
  for (const path of emitted) {
    const name = basename(path);
    if (resolve(path) !== join(pwa, name) || !name.endsWith(".js") || files.includes(name))
      throw Error("Unexpected PWA output " + path);
    files.push(name);
  }
  if (pwaWasm) {
    for (const [file, bytes] of bindingAssets) {
      await writeFile(join(pwa, file), bytes);
      files.push(file);
    }
    await cp(join(pwa, "envelope.js"), join(pwa, "web-envelope.js"));
    files.push("web-envelope.js");
    await cp(join(root, "packages/web-protocol/wasm-envelope.js"), join(pwa, "envelope.js"));
  }
  for (const name of files.sort()) {
    const bytes = await readFile(join(pwa, name));
    hash.update(name).update(bytes);
    // Keep recovery independent of a broken worker cache and app imports.
    if (!["sw.js", "recover.html", "recover.js"].includes(name)) {
      integrity[name === "index.html" ? "./" : name] =
        createHash("sha256").update(bytes).digest("hex");
    }
  }
  const workerPath = join(pwa, "sw.js");
  const worker = await readFile(workerPath, "utf8");
  await writeFile(
    workerPath,
    worker
      .replace("__SHELL_REVISION__", hash.digest("hex"))
      .replace('"__SHELL_FILES__"', JSON.stringify(integrity)),
  );

  await publishDiagrams(diagramSource, join(destination, "architecture"));
  const galleryPath = join(destination, "architecture/index.html");
  const gallery = await readFile(galleryPath, "utf8");
  await writeFile(
    galleryPath,
    gallery.replace(
      'href="https://octopusgarage.github.io/mesh-talk/architecture/index.html"',
      () => `href="${escapeHtml(new URL("architecture/index.html", base).href)}"`,
    ),
  );
  // A static host serves this page at the missing URL, at any nesting depth.
  const recoveryPath = join(destination, "404.html");
  const recovery = await readFile(recoveryPath, "utf8");
  const sitePath = base.pathname.startsWith("//")
    ? "/." + base.pathname
    : base.pathname;
  await writeFile(
    recoveryPath,
    recovery.replace(
      /((?:href|src)=")\/mesh-talk\//g,
      (_, attribute) => attribute + escapeHtml(sitePath),
    ),
  );
  let html = await readFile(join(destination, "index.html"), "utf8");
  // Rebase this project's absolute metadata while preserving external destinations.
  html = html.replaceAll("https://octopusgarage.github.io/mesh-talk/", () =>
    escapeHtml(base.href),
  );
  const schema = {
    "@context": "https://schema.org",
    "@type": "SoftwareApplication",
    "@id": new URL("#application", base).href,
    name: "Mesh-Talk",
    url: base.href,
    description: overview.summary,
    applicationCategory: "CommunicationApplication",
    operatingSystem: "macOS, Windows, Linux",
    license: "https://opensource.org/license/mit/",
    sameAs: "https://github.com/OctopusGarage/mesh-talk",
    softwareHelp: new URL("help/index.html", base).href,
  };
  const marker = "<!-- PUBLIC_SITE_METADATA -->";
  if (!html.includes(marker))
    throw Error("Missing public site metadata marker");
  const references = await publishReferences(root, destination, base, data);
  const blog = await publishBlog(destination, base);
  const landing = await publishLanding(html, base, destination, schema);
  const helpBase = new URL("help/", base);
  await writeFile(
    join(destination, "index.md"),
    absoluteTopicLinks(overview.body, helpBase).trim() +
      `\n\n${documentationScope(data.version)}\n\nCanonical overview: ${new URL("help/about-mesh-talk.html", base)}\n`,
  );
  const helpIndex = await readFile(join(destination, "help/llms.txt"), "utf8");
  await writeFile(
    join(destination, "llms.txt"),
    `# Mesh-Talk\n\n> ${overview.summary}\n\n${documentationScope(data.version)}\n\n## Project\n\n- [Overview](${new URL("index.md", base)})\n- [Website](${base})\n- [Source repository](https://github.com/OctopusGarage/mesh-talk)\n- [Published releases](https://github.com/OctopusGarage/mesh-talk/releases)\n- [Read-only documentation MCP setup](${new URL("reference/public-help.html", base)})\n\n## Blog\n\n${blog.index}\n\n## Common tasks\n\n- [Chat without internet](${helpBase}offline-office.md)\n- [Connect across existing networks](${helpBase}routed-networks.md)\n- [Recover group messages](${helpBase}channels.md)\n- [Store encrypted messages for later](${helpBase}post-offices.md)\n- [Resume a file transfer](${helpBase}send-files.md)\n- [Architecture diagrams](${base}architecture/index.html)\n\n## Public manual\n\n${helpIndex.slice(helpIndex.indexOf("- [Markdown index]"))}`,
  );
  await cp(
    join(destination, "help/llms-full.txt"),
    join(destination, "llms-full.txt"),
  );
  await writeFile(
    join(destination, "sitemap.xml"),
    sitemap([
      ...references,
      ...landing,
      ...blog.urls,
      new URL("help/index.html", base),
      new URL("architecture/index.html", base),
      ...data.topics.map((topic) => new URL(`help/${topic.id}.html`, base)),
    ]),
  );
  return data;
}

if (
  process.argv[1] &&
  import.meta.url === pathToFileURL(resolve(process.argv[1])).href
) {
  const args = process.argv.slice(2);
  const outIndex = args.indexOf("--out"),
    urlIndex = args.indexOf("--url");
  if (
    outIndex < 0 ||
    !args[outIndex + 1] ||
    args[outIndex + 1].startsWith("--") ||
    (urlIndex >= 0 &&
      (!args[urlIndex + 1] || args[urlIndex + 1].startsWith("--")))
  )
    throw Error(
      "Usage: node tools/help/build-site.mjs --out <directory> [--url <https-directory-url>] [--pwa-dev]",
    );
  await buildPublicSite({
    out: args[outIndex + 1],
    pwaDev: args.includes("--pwa-dev"),
    url: urlIndex >= 0 ? args[urlIndex + 1] : undefined,
  });
}

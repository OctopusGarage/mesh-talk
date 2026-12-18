// Build inputs only. The WebView reads the completed catalog on demand.
import { execFileSync } from "node:child_process";
import { existsSync, readdirSync, readFileSync } from "node:fs";
import { basename, dirname, join, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const frontend = fileURLToPath(new URL("../", import.meta.url));
const root = resolve(frontend, "..");
const asset = "licenses/desktop.json";
const read = (file) => readFileSync(file, "utf8").trim();
const json = (file) => JSON.parse(read(file));
const licenseFile =
  /^(?:licen[cs]es?|copying|copyright|notice|unlicense)(?:$|[-._ ])/i;

function legalTexts(dir) {
  return readdirSync(dir, { withFileTypes: true }).flatMap((entry) => {
    if (entry.isDirectory() && /^licen[cs]es?$/i.test(entry.name)) {
      const folder = join(dir, entry.name);
      return readdirSync(folder, { withFileTypes: true })
        .filter((file) => file.isFile())
        .map((file) => read(join(folder, file.name)));
    }
    return entry.isFile() &&
      licenseFile.test(entry.name) &&
      !entry.name.endsWith(".spdx")
      ? [read(join(dir, entry.name))]
      : [];
  });
}

function modulePackage(id) {
  const path = id.replaceAll("\\", "/").split("?")[0];
  const offset = path.lastIndexOf("/node_modules/");
  if (offset < 0) return;
  const parts = path.slice(offset + 14).split("/");
  const name = parts[0].startsWith("@")
    ? parts.slice(0, 2).join("/")
    : parts[0];
  const dir = path.slice(0, offset + 14) + name;
  if (existsSync(join(dir, "package.json"))) return dir;
}

function cargo(args) {
  return execFileSync("cargo", args, {
    cwd: root,
    encoding: "utf8",
    maxBuffer: 64 * 1024 * 1024,
  });
}

function nativePackages(target) {
  if (!target) return [];
  const targets =
    target === "universal-apple-darwin"
      ? ["x86_64-apple-darwin", "aarch64-apple-darwin"]
      : [target];
  const entries = new Map();
  for (const platform of targets) {
    const selected = new Set();
    // The default deduplicated tree still contains every reachable package.
    const tree = cargo([
      "tree",
      "--locked",
      "--target",
      platform,
      "-p",
      "mesh-talk",
      "-e",
      "normal,no-proc-macro",
      "--prefix",
      "none",
    ]);
    for (const line of tree.split("\n"))
      selected.add(
        line
          .replace(/ \(\*\)$/, "")
          .split(" (")[0]
          .trim(),
      );
    const metadata = JSON.parse(
      cargo([
        "metadata",
        "--locked",
        "--format-version",
        "1",
        "--filter-platform",
        platform,
      ]),
    );
    for (const pkg of metadata.packages) {
      if (
        !pkg.source ||
        !selected.has(pkg.name + " v" + pkg.version) ||
        entries.has(pkg.id)
      )
        continue;
      const dir = dirname(pkg.manifest_path);
      const texts = legalTexts(dir);
      // Some FFI and crypto crates ship other projects inside their sources.
      const bundledNotices = {
        "aws-lc-sys": ["aws-lc/LICENSE", "aws-lc/third_party/fiat/LICENSE"],
        "zstd-sys": ["zstd/LICENSE", "zstd/COPYING"],
        ring: ["third_party/fiat/LICENSE"],
      };
      for (const path of bundledNotices[pkg.name] || []) {
        texts.push(read(join(dir, path)));
      }
      if (pkg.license_file) texts.push(read(resolve(dir, pkg.license_file)));
      if (!texts.length) {
        const upstream = upstreamLicenses[pkg.repository || pkg.name];
        if (upstream) {
          texts.push(
            ...upstream.map((file) =>
              read(join(frontend, "scripts/notices", file)),
            ),
          );
        } else throw Error("Missing upstream license text for " + pkg.id);
      }
      entries.set(pkg.id, {
        name: pkg.name,
        version: pkg.version,
        license: pkg.license,
        source: pkg.repository || pkg.homepage,
        texts,
      });
    }
  }
  return [...entries.values()];
}

const upstreamLicenses = {
  "https://github.com/kanidm/crypto-glue/": ["MPL-2.0.txt"],
  "https://github.com/kanidm/webauthn-rs": ["MPL-2.0.txt"],
  "https://github.com/leotaku/web-push-native": [
    "web-push-native-MIT.txt",
    "Apache-2.0.txt",
  ],
  "https://github.com/RustCrypto/KDFs/": ["MIT-terms.txt", "Apache-2.0.txt"],
  "https://github.com/oconnor663/blake2_simd": ["blake2_simd-MIT.txt"],
  "libappindicator-sys": ["libappindicator-MIT.txt"],
  "https://github.com/wravery/webview2-rs": ["webview2-MIT.txt"],
  "https://github.com/madsmtm/objc2": ["objc2-MIT.txt", "MIT-terms.txt"],
  "https://github.com/dropbox/rust-alloc-no-stdlib": ["rust-alloc-BSD.txt"],
  "https://github.com/h4llow3En/mac-notification-sys": [
    "mac-notification-MIT.txt",
  ],
};

function catalog(dirs, target) {
  const entries = nativePackages(target);
  for (const dir of dirs) {
    const pkg = json(join(dir, "package.json"));
    const texts = legalTexts(dir);
    if (
      !texts.length &&
      pkg.repository === "https://github.com/tauri-apps/plugins-workspace"
    ) {
      texts.push(read(join(frontend, "scripts/notices/tauri-plugins-MIT.txt")));
      const attribution = read(join(dir, "LICENSE.spdx")).match(
        /^PackageCopyrightText: (.+)$/m,
      )?.[1];
      if (attribution) texts.push(attribution);
    }
    if (!texts.length && pkg.name === "react-remove-scroll-bar") {
      texts.push(read(join(frontend, "scripts/notices/scroll-bar-MIT.txt")));
    }
    if (!texts.length)
      throw Error("Missing bundled license text for " + pkg.name);
    if (pkg.name === "qrcode.react") {
      texts.push(read(join(frontend, "scripts/notices/qrcodegen-MIT.txt")));
    }
    const repo = pkg.repository?.url || pkg.repository;
    entries.push({
      name: pkg.name,
      version: pkg.version,
      license: pkg.license,
      source:
        pkg.homepage ||
        (typeof repo === "string"
          ? repo.replace(/^git\+/, "").replace(/\.git$/, "")
          : ""),
      texts,
    });
  }
  entries.push({
    name: "Flagpedia",
    version: "",
    license: "Public domain",
    source: "https://flagpedia.net/download",
    texts: [read(join(frontend, "src/assets/fonts/artwork-sources.txt"))],
  });
  const texts = [];
  const packages = entries
    .sort(
      (a, b) =>
        a.name.localeCompare(b.name, "en") ||
        a.version.localeCompare(b.version, "en"),
    )
    .map(({ texts: originals, ...pkg }) => ({
      ...pkg,
      texts: [...new Set(originals)].map((text) => {
        let index = texts.indexOf(text);
        if (index < 0) index = texts.push(text) - 1;
        return index;
      }),
    }));
  return JSON.stringify({
    project: read(join(root, "LICENSE")),
    packages,
    texts,
  });
}

// Workers have their own bundle graph. Collect their actual module paths too.
export function desktopNotices() {
  const dirs = new Set();
  const collect = (bundle) => {
    for (const chunk of Object.values(bundle)) {
      if (chunk.type !== "chunk") continue;
      for (const id of chunk.moduleIds) {
        const dir = modulePackage(id);
        if (dir) dirs.add(dir);
      }
    }
  };
  return {
    worker: () => ({
      name: "mesh-worker-notices",
      generateBundle(_, bundle) {
        collect(bundle);
      },
    }),
    plugin: {
      name: "mesh-desktop-notices",
      buildStart() {
        dirs.clear();
      },
      configureServer(server) {
        // Development pre-bundling hides module ownership. Ask the production
        // bundler for the same asset in memory, only when this page is opened.
        let pending;
        async function buildPreview() {
          const { build } = await import("vite");
          const result = await build({
            root: frontend,
            logLevel: "error",
            build: { write: false },
          });
          const notice = [result]
            .flat()
            .flatMap((output) => output.output)
            .find((file) => file.type === "asset" && file.fileName === asset);
          if (!notice) throw Error("Desktop notice asset was not generated");
          return notice.source;
        }
        server.middlewares.use("/" + asset, async (_req, res, next) => {
          try {
            pending ??= buildPreview();
            const source = await pending;
            res.setHeader("Content-Type", "application/json");
            res.end(source);
          } catch (error) {
            pending = undefined;
            next(error);
          }
        });
      },
      generateBundle(_, bundle) {
        collect(bundle);
        // CSS font imports can be absent from the JavaScript module graph.
        for (const file of Object.keys(bundle)) {
          const family = basename(file).match(
            /^(space-grotesk|geist-mono|inter)-.*\.woff2$/,
          )?.[1];
          if (family)
            dirs.add(
              join(frontend, "node_modules/@fontsource-variable", family),
            );
        }
        this.emitFile({
          type: "asset",
          fileName: asset,
          source: catalog(dirs, process.env.TAURI_ENV_TARGET_TRIPLE),
        });
      },
    },
  };
}

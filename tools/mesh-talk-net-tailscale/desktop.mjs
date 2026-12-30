// Local builds and isolated release staging share one signed helper and pin.
import { execFileSync } from "node:child_process";
import {
  appendFileSync,
  copyFileSync,
  lstatSync,
  mkdirSync,
  mkdtempSync,
  readdirSync,
  readFileSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { join, resolve, relative, sep } from "node:path";
import { fileURLToPath } from "node:url";
import { parseArgs } from "node:util";
import { gzipSync } from "node:zlib";
import { readVersion } from "../../scripts/release/version.mjs";
import {
  buildHelper,
  bundleAssets,
  name,
  noticeFile,
  platform,
  verifyArchitecture,
  verifyMacMinimum,
  probe,
  digest,
  notices,
} from "./platform.mjs";

const { values, positionals } = parseArgs({
  allowPositionals: true,
  options: {
    target: { type: "string" },
    debug: { type: "boolean" },
    bundle: { type: "string" },
  },
});
const [mode] = positionals;
const staging = mode === "stage";
const packaging = mode === "package" || staging;
if (
  !["dev", "build", "check", "package", "stage", "verify"].includes(mode) ||
  positionals.length !== 1 ||
  ((values.debug || values.bundle !== undefined) && mode !== "package")
) {
  throw new Error(
    "Expected dev, build, check, stage, verify or package [--debug] [--bundle FORMAT] [--target TRIPLE]",
  );
}
const cwd = fileURLToPath(new URL(".", import.meta.url));
const root = resolve(cwd, "../..");
const host = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(
  /^host: (\S+)/m,
)?.[1];
if (!host) throw new Error("Unknown Rust host");
const target = values.target ?? host;
const { os, bundle, ext } = platform(target, values.bundle);
const mac = os === "darwin";
if (
  (mode === "dev" && target !== host) ||
  (mode !== "check" && mac && process.platform !== "darwin")
)
  throw new Error("This mode requires a native host");
const parent = join(root, "tmp");
const cargo = resolve(root, process.env.CARGO_TARGET_DIR || "target");
const stageDir = join(parent, "tsnet", target);
const env = { ...process.env };

function verifyRelease() {
  const pin = env.MESH_TALK_TSNET_SHA256;
  if (!/^[a-f0-9]{64}$/.test(pin ?? ""))
    throw new Error("Missing release helper pin");
  const dir = join(cargo, target, "release");
  const contents = join(dir, "bundle/macos/mesh-talk.app/Contents");
  const bin = mac ? join(contents, "MacOS") : dir;
  const helper = join(bin, name + ext);
  const app = join(bin, "mesh-talk" + ext);
  const notice = join(mac ? join(contents, "Resources") : dir, noticeFile);
  for (const file of [app, helper, notice]) {
    if (!lstatSync(file).isFile())
      throw new Error("Invalid staged desktop file");
  }
  const bytes = readFileSync(helper);
  verifyArchitecture(bytes, target);
  if (digest(bytes) !== pin || !readFileSync(app).includes(pin))
    throw new Error("Desktop and embedded Tailscale pins differ");
  if (!readFileSync(notice).equals(readFileSync(join(stageDir, noticeFile))))
    throw new Error("Bundled Tailscale notices differ");
  if (mac) execFileSync("/usr/bin/codesign", ["--verify", "--strict", helper]);
  if (target === host) {
    execFileSync(app, ["--verify-embedded-tailscale"], {
      timeout: 45000,
      windowsHide: true,
    });
  }
  console.log({ target, sha256: pin, verifiedNative: target === host });
}

if (mode === "verify") {
  verifyRelease();
} else {
  mkdirSync(parent, { recursive: true });
  const build = mkdtempSync(join(parent, "tsnet-desktop-"));
  try {
    buildDesktop(build);
  } finally {
    rmSync(build, { recursive: true, force: true });
  }
}

function buildDesktop(build) {
  const run = (file, args, dir = root, extra = {}) =>
    execFileSync(file, args, {
      cwd: dir,
      env: { ...env, ...extra },
      stdio: "inherit",
    });
  const base = join(build, name);
  const helper = base + "-" + target + ext;
  const profile = buildHelper(cwd, target, helper);
  // Sign before pinning. Keep the signed helper out of Tauri's second
  // signing pass for externalBin on macOS.
  if (mac && packaging) {
    verifyMacMinimum(
      execFileSync("/usr/bin/otool", ["-l", helper], { encoding: "utf8" }),
    );
    if (
      env.APPLE_CERTIFICATE ||
      (env.APPLE_SIGNING_IDENTITY && env.APPLE_SIGNING_IDENTITY !== "-")
    )
      throw new Error("Expected the repository ad-hoc signing identity");
    run("/usr/bin/codesign", [
      "--force",
      "--sign",
      "-",
      "--identifier",
      "com.mesh-talk.desktop.tsnet",
      helper,
    ]);
  }
  const bytes = readFileSync(helper);
  verifyArchitecture(bytes, target);
  if (target === host) probe(helper);
  env.MESH_TALK_TSNET_SHA256 = digest(bytes);
  console.log({
    target,
    bytes: bytes.length,
    gzip: gzipSync(bytes).length,
    executed: target === host,
  });
  if (mode === "check") return;
  const license = join(build, noticeFile);
  if (packaging) writeFileSync(license, notices(cwd, profile));
  if (staging) {
    // Keep these exact bytes for the native installer and raw delta pass.
    mkdirSync(stageDir, { recursive: true });
    copyFileSync(helper, join(stageDir, name + "-" + target + ext));
    copyFileSync(license, join(stageDir, noticeFile));
    if (env.GITHUB_OUTPUT)
      appendFileSync(
        env.GITHUB_OUTPUT,
        "sha256=" + env.MESH_TALK_TSNET_SHA256 + "\n",
      );
    console.log("Embedded Tailscale SHA-256", env.MESH_TALK_TSNET_SHA256);
    return;
  }

  const pathInConfig = (path) =>
    relative(join(root, "src-tauri"), path).split(sep).join("/");
  const config = {
    bundle: packaging
      ? bundleAssets(target, pathInConfig(build))
      : { externalBin: [pathInConfig(base)] },
  };
  if (packaging) {
    // Do not replace the developer's existing frontend preview.
    const ui = join(build, "ui");
    config.build = {
      beforeBuildCommand:
        "cd frontend && npm run build -- --outDir ../tmp/" +
        build.split(sep).at(-1) +
        "/ui",
      frontendDist: pathInConfig(ui),
    };
  }
  const cli = join(root, "frontend/node_modules/@tauri-apps/cli/tauri.js");
  const args = mode === "build" ? ["--debug", "--no-bundle"] : [];
  if (packaging)
    args.push("--bundles", bundle, ...(values.debug ? ["--debug"] : []));
  if (values.target || (mac && packaging)) args.push("--target", target);
  run(process.execPath, [
    cli,
    mode === "dev" ? "dev" : "build",
    ...args,
    "--config",
    JSON.stringify(config),
    ...(packaging ? ["--", "--locked"] : []),
  ]);
  if (packaging && mac) {
    const dir = join(
      cargo,
      target,
      values.debug ? "debug" : "release",
      "bundle",
    );
    const app = join(dir, "macos", "mesh-talk.app");
    const installed = join(app, "Contents/MacOS", name);
    const pack = join(root, "scripts/release/package-app.sh");
    run("bash", [pack, "verify-macos-app", app]);
    if (digest(readFileSync(installed)) !== env.MESH_TALK_TSNET_SHA256)
      throw new Error("Bundling changed the signed helper");
    if (target === host)
      run(join(app, "Contents/MacOS/mesh-talk"), [
        "--verify-embedded-tailscale",
      ]);
    if (!values.debug) {
      // Collect only this build's image, even when old installers exist.
      const stage = join(build, "target", target, "release/bundle");
      mkdirSync(stage, { recursive: true });
      symlinkSync(join(dir, "macos"), join(stage, "macos"), "dir");
      const version = readVersion(root) + "-dev";
      const vars = {
        TARGET: target,
        VERSION: version,
        ARTIFACT_TAG: version,
      };
      run("bash", [pack, "create-dmg"], build, vars);
      run("bash", [pack, "collect"], build, vars);
      const release = join(build, "release");
      const dmg = readdirSync(release).find((file) => file.endsWith(".dmg"));
      if (!dmg) throw new Error("Missing compressed disk image");
      mkdirSync(join(dir, "dmg"), { recursive: true });
      const output = join(dir, "dmg", dmg);
      copyFileSync(join(release, dmg), output);
      console.log(output);
    }
  }
}

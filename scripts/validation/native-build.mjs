#!/usr/bin/env node
/** Bind native evaluation executables and bundled frontend bytes to clean source. */
import { execFileSync } from "node:child_process";
import { createHash } from "node:crypto";
import { chmod, cp, lstat, mkdir, readFile, readdir, realpath, rename, rm, writeFile } from "node:fs/promises";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { runCommand, requireCommandStdout } from "../pr-platform/guest.mjs";

const hash = value => createHash("sha256").update(value).digest("hex");
export const nativeBuildManifest = root => path.resolve(root, "target/validation/native-build.json");
export function nativeSourceIdentity(root = process.cwd()) {
  const git = args => execFileSync("git", ["-C", root, ...args], { encoding: "utf8", windowsHide: true }).trim();
  return { sourceSha: git(["rev-parse", "HEAD"]), cleanSource: git(["status", "--porcelain"]) === "" };
}
function artifactPaths(root) {
  const suffix = process.platform === "win32" ? ".exe" : "";
  return {
    app: path.resolve(root, `target/release/examples/native-contact-eval${suffix}`),
    node: path.resolve(root, `target/release/mesh-talk-node${suffix}`),
    productionApp: path.resolve(root, `target/release/mesh-talk${suffix}`),
    frontend: path.resolve(root, "frontend/dist"),
  };
}

/** Directory names and bytes both participate; symbolic tree entries are rejected. */
export async function nativeArtifactDigest(filename) {
  const info = await lstat(filename);
  if (info.isFile()) return hash(await readFile(filename));
  if (!info.isDirectory()) throw Error(`Unsupported native artifact: ${filename}`);
  const entries = [];
  for (const name of (await readdir(filename)).sort()) entries.push([name, await nativeArtifactDigest(path.join(filename, name))]);
  return hash(JSON.stringify(entries));
}
async function artifactsAt(paths) {
  return Object.fromEntries(await Promise.all(Object.entries(paths).map(async ([key, filename]) => {
    const canonical = await realpath(filename);
    return [key, { path: canonical, sha256: await nativeArtifactDigest(canonical) }];
  })));
}
function requireSource(root, expected) {
  const current = nativeSourceIdentity(root);
  if (!current.cleanSource) throw Error(expected ? "Source changed during native build: working tree is dirty" : "Native build requires clean committed source");
  if (!/^[a-f0-9]{40,64}$/u.test(current.sourceSha) || (expected && current.sourceSha !== expected)) throw Error("Source changed during native build");
  return current.sourceSha;
}

async function requireCargoExecutables(output, required, paths, root, ciDriver) {
  const records = [];
  const coreFeatures = [];
  let reused = 0, compiled = 0;
  for (const line of output.split("\n")) {
    try {
      const record = JSON.parse(line);
      if (record.reason !== "compiler-artifact") continue;
      if (record.executable) records.push(record);
      if (record.fresh === true) reused++;
      if (record.fresh === false) compiled++;
      if (record.target?.name === "mesh_talk_core" && record.target.kind?.includes("lib"))
        coreFeatures.push(record.features);
    } catch { /* Cargo may interleave plain diagnostics with its JSON messages. */ }
  }
  const suffix = process.platform === "win32" ? ".exe" : "";
  for (const [key, kind] of Object.entries(required)) {
    const name = path.basename(paths[key], suffix);
    const matches = records.filter(record => record.target?.name === name && record.target.kind?.includes(kind));
    if (!matches.length) throw Error(`Cargo did not report the required ${kind} executable artifact: ${name}`);
    const expected = await realpath(paths[key]);
    for (const record of matches) {
      if (await realpath(path.resolve(root, record.executable)) !== expected) {
        throw Error(`Cargo executable ${name} was emitted outside the expected target/release layout; remove CARGO_BUILD_TARGET or Cargo build.target configuration for native evaluation`);
      }
    }
  }
  if (ciDriver && (!coreFeatures.length || coreFeatures.some(features =>
    !Array.isArray(features) || features.includes("fast-test-kdf") !== Boolean(required.app))))
    throw Error("Unexpected or missing core features in native CI build");
  return { reused, compiled };
}

export async function buildNative({ root = process.cwd(), env = process.env, run = runCommand, log = console.log, ciDriver = false, ciFrontend = false } = {}) {
  root = path.resolve(root);
  const manifestFile = nativeBuildManifest(root);
  // Failed attempts supersede earlier proof, even when source stayed at the same SHA.
  await rm(manifestFile, { force: true });
  const sourceSha = requireSource(root);
  if (env.EVAL_SOURCE_SHA && env.EVAL_SOURCE_SHA !== sourceSha) throw Error("Requested native build source SHA differs from HEAD");
  const paths = artifactPaths(root);
  if (ciFrontend && (env.GITHUB_ACTIONS !== "true" || env.GITHUB_SHA !== sourceSha ||
      !/^[a-f0-9]{64}$/u.test(env.NATIVE_FRONTEND_SHA256) ||
      !(await lstat(paths.frontend)).isDirectory() || !(await lstat(path.join(paths.frontend, "index.html"))).isFile() ||
      await nativeArtifactDigest(paths.frontend) !== env.NATIVE_FRONTEND_SHA256))
    throw Error("Missing or mismatched native frontend proof");
  const commands = [
    ...(ciFrontend ? [] : [{ program: "npm", args: ["run", "build"], cwd: path.join(root, "frontend") }]),
    { program: "cargo", args: ["build", "--release", "--locked", "--message-format=json", "--target-dir", "target", "-p", "mesh-talk", "--bin", "mesh-talk", "-p", "mesh-talk-core", "--bin", "mesh-talk-node"], cwd: root, executables: { productionApp: "bin", node: "bin" } },
    // Only the example may use dev features. Keep the production invocation
    // separate. The driver rebuilds both local crates with test features.
    {
      program: "cargo", cwd: root, executables: { app: "example" },
      args: [
        "build", "--release", "--locked", "--message-format=json",
        "--target-dir", "target", "-p", "mesh-talk", "--example", "native-contact-eval",
        ...(ciDriver ? [
          "--config", "profile.release.package.mesh-talk-core.opt-level=1",
          "--config", "profile.release.package.mesh-talk.opt-level=1",
          // Split the large test-only core on Windows. The app and CLI above
          // keep the workspace release profile and never see example features.
          ...(env.RUNNER_OS === "Windows" ? ["--config", "profile.release.package.mesh-talk-core.codegen-units=4"] : []),
        ] : []),
      ],
    },
  ];
  for (const command of commands) {
    log(`[native-build] ${command.program} ${command.args.join(" ")}`);
    // Windows builds the production binaries cold before compiling the driver.
    const coldWindowsRelease = ciDriver && env.RUNNER_OS === "Windows" && command.executables?.productionApp;
    const timeoutMs = coldWindowsRelease ? 2_400_000 : 1_800_000;
    const start = performance.now();
    const result = await run(command.program, command.args, { cwd: command.cwd, env, timeoutMs });
    const elapsed = Math.round(performance.now() - start);
    if (result.output) log(result.output);
    if (result.code !== 0 || result.timedOut || result.error || result.cancelled || result.cleanupUnverified) throw Error(`Native build failed: ${result.error || result.output || (result.timedOut ? "command timed out" : `exit ${result.code}`)}`);
    if (command.executables) {
      const { reused, compiled } = await requireCargoExecutables(requireCommandStdout(result), command.executables, paths, root, ciDriver);
      const phase = command.executables.productionApp ? "production" : "driver";
      log(`[native-build] ${phase} elapsedMs=${elapsed} reused=${reused} compiled=${compiled}`);
    }
    requireSource(root, sourceSha);
  }
  const artifacts = await artifactsAt(paths);
  if (ciFrontend && artifacts.frontend.sha256 !== env.NATIVE_FRONTEND_SHA256)
    throw Error("Native frontend changed during compilation");
  requireSource(root, sourceSha);
  const manifest = { schema: 1, sourceSha, platform: process.platform, architecture: process.arch, builtAt: new Date().toISOString(), artifacts };
  await mkdir(path.dirname(manifestFile), { recursive: true });
  const temporary = `${manifestFile}.${process.pid}.tmp`;
  await writeFile(temporary, `${JSON.stringify(manifest, null, 2)}\n`);
  await rename(temporary, manifestFile);
  log(`[native-build] verified build manifest: ${manifestFile}`);
  return manifest;
}

/** Development runs may proceed on false; publication must require buildVerified. */
export async function verifyNativeBuild({ root = process.cwd(), sourceSha, appBinary, nodeBinary, expectedManifestDigest, manifestFile = nativeBuildManifest(root) } = {}) {
  root = path.resolve(root);
  try {
    const current = nativeSourceIdentity(root);
    if (!current.cleanSource || (sourceSha && sourceSha !== current.sourceSha)) throw Error("Native proof source must match clean current HEAD");
    const bytes = await readFile(manifestFile);
    if (expectedManifestDigest && hash(bytes) !== expectedManifestDigest) throw Error("Native build manifest changed during evaluation");
    const manifest = JSON.parse(bytes);
    if (manifest.schema !== 1 || manifest.sourceSha !== current.sourceSha) throw Error("Native build proof source SHA differs from current source");
    if (manifest.platform !== process.platform || manifest.architecture !== process.arch) throw Error("Native build proof platform or architecture differs from this host");
    const paths = artifactPaths(root);
    paths.app = appBinary ?? paths.app;
    paths.node = nodeBinary ?? paths.node;
    const artifacts = await artifactsAt(paths);
    for (const [kind, actual] of Object.entries(artifacts)) {
      const expected = manifest.artifacts?.[kind];
      if (expected?.path !== actual.path) throw Error(`Native ${kind} executable/artifact path differs from build proof`);
      if (expected.sha256 !== actual.sha256) throw Error(`Native ${kind} artifact digest differs from build proof`);
    }
    const final = nativeSourceIdentity(root);
    if (!final.cleanSource || final.sourceSha !== current.sourceSha) throw Error("Native proof source changed during verification");
    return { buildVerified: true, manifestFile: path.resolve(manifestFile), manifestDigest: hash(bytes), sourceSha: manifest.sourceSha, platform: manifest.platform, architecture: manifest.architecture, artifacts };
  } catch (error) {
    return { buildVerified: false, manifestFile: path.resolve(manifestFile), error: error.message };
  }
}

// GitHub artifact downloads lose executable permissions. Restore only the
// known outputs and grant execution after checking the producer's proof.
export async function restoreNativeBuild({ root = process.cwd(), stage, sourceSha, expectedManifestDigest }) {
  if (!/^[a-f0-9]{40}$/u.test(sourceSha) || !/^[a-f0-9]{64}$/u.test(expectedManifestDigest)) throw Error("Missing native producer identity");
  requireSource(root, sourceSha);
  const manifest = nativeBuildManifest(stage);
  if (!(await lstat(manifest)).isFile() || await nativeArtifactDigest(manifest) !== expectedManifestDigest) throw Error("Invalid native producer manifest");
  const paths = artifactPaths(root);
  const staged = artifactPaths(stage);
  const proof = JSON.parse(await readFile(manifest, "utf8"));
  for (const [kind, file] of Object.entries(staged)) {
    const info = await lstat(file);
    if (!(kind === "frontend" ? info.isDirectory() : info.isFile()) ||
        await nativeArtifactDigest(file) !== proof.artifacts?.[kind]?.sha256) throw Error(`Invalid staged native ${kind}`);
  }
  for (const [kind, dest] of Object.entries({ ...paths, manifest: nativeBuildManifest(root) })) {
    await mkdir(path.dirname(dest), { recursive: true });
    await cp(kind === "manifest" ? manifest : staged[kind], dest, { recursive: true, force: false, errorOnExist: true });
  }
  const result = await verifyNativeBuild({ root, sourceSha, expectedManifestDigest });
  if (!result.buildVerified) throw Error(result.error);
  for (const file of [paths.app, paths.node, paths.productionApp]) await chmod(file, 0o755);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  if (process.argv.length === 2) await buildNative();
  else if (process.argv.length === 3 && process.argv[2] === "--ci-driver") await buildNative({ ciDriver: true });
  else if (process.argv[2] === "--ci-frontend" && (process.argv.length === 3 ||
      (process.argv.length === 4 && process.argv[3] === "--ci-driver"))) {
    await buildNative({ ciFrontend: true, ciDriver: process.argv[3] === "--ci-driver" });
  } else if (process.argv.length === 4 && process.argv[2] === "--restore") {
    await restoreNativeBuild({ stage: process.argv[3], sourceSha: process.env.EVAL_SOURCE_SHA, expectedManifestDigest: process.env.NATIVE_MANIFEST_SHA256 });
  } else throw Error("Usage: node scripts/validation/native-build.mjs [[--ci-frontend] [--ci-driver] | --restore DIR]");
}

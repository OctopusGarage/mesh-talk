import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { mkdtempSync, mkdirSync, writeFileSync, readFileSync, rmSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";
import { updaterConfig, collectUpdater, updaterName } from "../release/updater.mjs";

test("release configs include the correct embedded helper with or without updater signing", () => {
  const env = { MESH_TALK_UPDATER_PUBLIC_KEY: "public", TAURI_SIGNING_PRIVATE_KEY: "private" };
  for (const arch of ["x86_64", "aarch64"]) {
    for (const os of ["apple-darwin", "pc-windows-msvc", "unknown-linux-gnu"]) {
      const target = arch + "-" + os;
      const dir = "../tmp/tsnet/" + target + "/";
      const config = updaterConfig(env, target);
      const { createUpdaterArtifacts, ...assets } = config.bundle;
      assert.equal(createUpdaterArtifacts, true);
      assert.equal(config.plugins.updater.pubkey, "public");
      assert.deepEqual(updaterConfig({}, target).bundle, { ...assets, createUpdaterArtifacts: false });
      assert.deepEqual(assets.resources, { [dir + "Tailscale-NOTICES.txt"]: "Tailscale-NOTICES.txt" });
      if (os === "apple-darwin") {
        assert.equal(assets.macOS.files["MacOS/mesh-talk-net-tailscale"], dir + "mesh-talk-net-tailscale-" + target);
        assert.equal(assets.externalBin, undefined);
      } else {
        assert.deepEqual(assets.externalBin, [dir + "mesh-talk-net-tailscale"]);
      }
    }
  }
  assert.throws(() => updaterConfig({}, "invalid"), /Unsupported/);
});

test("updater signing is opt-in, paired and restricted to trusted release sources", () => {
  assert.equal(updaterConfig({}).bundle.createUpdaterArtifacts, false);
  const env = { MESH_TALK_UPDATER_PUBLIC_KEY: "public", TAURI_SIGNING_PRIVATE_KEY: "private", GITHUB_REF: "refs/heads/main" };
  assert.equal(updaterConfig(env).bundle.createUpdaterArtifacts, true);
  assert.throws(() => updaterConfig({ ...env, GITHUB_REF: "refs/heads/feature" }), /trusted/);
  assert.throws(() => updaterConfig({ MESH_TALK_UPDATER_PUBLIC_KEY: "public" }), /both/);
  assert.throws(() => updaterConfig({ TAURI_SIGNING_PRIVATE_KEY: "private" }), /both/);
});

test("collects one native updater and signs its full Nightly identity without exposing keys in arguments", () => {
  const root = mkdtempSync(join(tmpdir(), "mesh-update-"));
  try {
    const bundle = join(root, "bundle");
    mkdirSync(join(bundle, "macos"), { recursive: true });
    writeFileSync(join(bundle, "macos", "mesh-talk.app.tar.gz"), "app bundle");
    const calls = [];
    const name = collectUpdater({ bundle, output: join(root, "release"), tag: "v0.4.4-nightly.42.1", target: "aarch64-apple-darwin", sign: (file, version) => { calls.push({ file, version }); writeFileSync(file + ".sig", "signature"); } });
    assert.equal(name, "mesh-talk-update_v0.4.4-nightly.42.1_macos_arm64.app.tar.gz");
    assert.equal(readFileSync(join(root, "release", name), "utf8"), "app bundle");
    assert.equal(calls[0].version, "0.4.4-nightly.42.1");
    assert.throws(() => updaterName("v0.4.4-beta.1", "aarch64-apple-darwin"), /identity/);
    assert.throws(() => updaterName("v0.4.4", "unsupported"), /target/);
  } finally { rmSync(root, { recursive: true, force: true }); }
});


test("the installed CLI produces a real signature bound to the logical Nightly and hotfix identities", () => {
  const root = mkdtempSync(join(tmpdir(), "mesh-update-sign-"));
  const cli = new URL("../../frontend/node_modules/@tauri-apps/cli/tauri.js", import.meta.url);
  try {
    const key = join(root, "throwaway.key");
    execFileSync(process.execPath, [fileURLToPath(cli), "signer", "generate", "--ci", "-p", "", "-w", key], { stdio: ["ignore", "pipe", "pipe"] });
    const bundle = join(root, "bundle");
    mkdirSync(join(bundle, "appimage"), { recursive: true });
    writeFileSync(join(bundle, "appimage", "mesh-talk.AppImage"), "fixture");
    const output = join(root, "release");
    for (const tag of ["v0.4.4-nightly.42.2", "v0.4.4.1"]) {
      const name = collectUpdater({ bundle, output, tag, target: "x86_64-unknown-linux-gnu", sign: (file, version) => {
        execFileSync(process.execPath, [fileURLToPath(cli), "signer", "sign", "--app-version", version, file], { env: { ...process.env, TAURI_SIGNING_PRIVATE_KEY: readFileSync(key, "utf8"), TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "" }, stdio: ["ignore", "pipe", "pipe"] });
      } });
      const signature = Buffer.from(readFileSync(join(output, name + ".sig"), "utf8"), "base64").toString("utf8");
      assert.ok(signature.split("\n").some(line => line.startsWith("trusted comment:") && line.endsWith("\tversion:" + tag.slice(1))));
    }
  } finally { rmSync(root, { recursive: true, force: true }); }
});


test("updater failures retain the cause and child diagnostics while redacting signing secrets", async () => {
  const { updaterFailure } = await import("../release/updater.mjs");
  const env = { TAURI_SIGNING_PRIVATE_KEY: "fixture-private-secret", TAURI_SIGNING_PRIVATE_KEY_PASSWORD: "fixture-password" };
  const error = Object.assign(new Error("EXDEV: cross-device link, rename"), {
    stderr: Buffer.from("native equivalence rejected fixture-private-secret fixture-password"),
  });
  const output = updaterFailure(error, env);
  assert.match(output, /EXDEV: cross-device link/);
  assert.match(output, /native equivalence rejected/);
  assert.ok(!output.includes(env.TAURI_SIGNING_PRIVATE_KEY));
  assert.ok(!output.includes(env.TAURI_SIGNING_PRIVATE_KEY_PASSWORD));
});

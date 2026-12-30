// Keep the experimental toolchain and builds outside desktop dependency trees.
import { execFileSync } from "node:child_process";
import assert from "node:assert/strict";
import { mkdirSync, mkdtempSync, rmSync } from "node:fs";
import { join, resolve } from "node:path";
import { test } from "node:test";
import { fileURLToPath } from "node:url";
import { buildHelper } from "./platform.mjs";

test("two isolated tailnets through the headless Rust host", () => {
  const cwd = fileURLToPath(new URL(".", import.meta.url));
  const parent = resolve(cwd, "../../tmp");
  mkdirSync(parent, { recursive: true });
  const build = mkdtempSync(join(parent, "tsnet-check-"));
  const ext = process.platform === "win32" ? ".exe" : "";
  const env = {
    ...process.env,
    CARGO_TARGET_DIR: build,
    MESH_TSNET_HOST: join(build, "debug", "mesh-talk-tailscale" + ext),
    MESH_TSNET_HELPER: join(build, "mesh-talk-net-tailscale" + ext),
  };
  const run = (file, ...args) =>
    execFileSync(file, args, { cwd, env, stdio: "inherit", timeout: 600_000 });
  try {
    run("go", "version");
    const manifest = ["--locked", "--manifest-path", "host/Cargo.toml"];
    run("cargo", "test", ...manifest);
    run("cargo", "build", ...manifest);
    // The simulated controller imports SSH fixtures excluded by the
    // production profile. Its peers run the actual trimmed executable.
    const flags = ["-mod=readonly", "-tags=ts_omit_logtail"];
    const host = execFileSync("rustc", ["-vV"], { encoding: "utf8" }).match(
      /^host: (\S+)/m,
    )[1];
    buildHelper(cwd, host, env.MESH_TSNET_HELPER);
    const metadata = execFileSync(
      "go",
      ["version", "-m", env.MESH_TSNET_HELPER],
      { encoding: "utf8" },
    );
    const tags = new Set(metadata.match(/-tags=(\S+)/)?.[1].split(","));
    for (const tag of [
      "osrouter",
      "serve",
      "ssh",
      "logtail",
      "clientupdate",
      "taildrop",
    ]) {
      assert.ok(
        tags.has("ts_omit_" + tag),
        "unexpected helper capability: " + tag,
      );
    }
    for (const tag of [
      "netstack",
      "nattraversal",
      "udptransport",
      "portmapper",
      "tailnetlock",
      "ipnbus",
    ]) {
      assert.ok(
        !tags.has("ts_omit_" + tag),
        "missing helper capability: " + tag,
      );
    }
    assert.match(metadata, /CGO_ENABLED=0/);
    // Keep the Intel compiler exception tied to the module actually linked.
    assert.match(metadata, /\bdep\s+github\.com\/tailscale\/wireguard-go\s/);
    // Use the normal workspace cache for the core. Only the standalone
    // host and Go binaries belong to this disposable build directory.
    // Cargo may wait on another build. Apply the fixture deadline to the
    // network test below, independently of cold compilation and lock waits.
    const testBinary = (name) => {
      const artifacts = execFileSync(
        "cargo",
        [
          "test",
          "--locked",
          "--config",
          "profile.test.package.mesh-talk-core.opt-level=0",
          "--no-run",
          "--lib",
          "-p",
          name,
          "--message-format=json-render-diagnostics",
        ],
        {
          cwd: resolve(cwd, "../.."),
          encoding: "utf8",
          maxBuffer: 32 * 1024 * 1024,
          stdio: ["ignore", "pipe", "inherit"],
        },
      );
      const test = artifacts
        .trim()
        .split("\n")
        .map((line) => JSON.parse(line))
        .find(
          (entry) => entry.executable && entry.target?.kind.includes("lib"),
        );
      if (!test) throw new Error("missing unit tests for " + name);
      return test.executable;
    };
    env.MESH_TSNET_CORE_TEST = testBinary("mesh-talk-core");
    run("go", "test", ...flags, "-count=1", "-timeout=120s", ".");
    if (process.env.MESH_TSNET_DESKTOP_CHECK === "1") {
      env.MESH_TSNET_DESKTOP_TEST = testBinary("mesh-talk");
      run(
        "go",
        "test",
        ...flags,
        "-count=1",
        "-timeout=90s",
        "-run",
        "^TestDesktopRecovery$",
        ".",
      );
    }
  } finally {
    rmSync(build, { recursive: true, force: true });
  }
});

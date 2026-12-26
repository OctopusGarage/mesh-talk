// Generate one binding for the browser, Worker and self-hosted office.
import { execFileSync } from "node:child_process";
import { join, resolve } from "node:path";

const cwd = resolve(import.meta.dirname, "../..");
const target = "wasm32-unknown-unknown";
const options = { cwd, encoding: "utf8" };
const cargo = process.env.CARGO || "cargo";
if (process.argv[2] === "--install-tools") {
  const packageId = execFileSync(
    cargo,
    ["pkgid", "--locked", "-p", "wasm-bindgen"],
    options,
  ).trim();
  const version = packageId.match(/#wasm-bindgen@(\d+\.\d+\.\d+)$/u)?.[1];
  if (!version) throw Error("Cannot resolve the locked wasm-bindgen version");
  execFileSync("rustup", ["target", "add", target], { ...options, stdio: "inherit" });
  execFileSync(
    cargo,
    ["install", "--locked", "wasm-bindgen-cli", "--version", "=" + version],
    { ...options, stdio: "inherit" },
  );
  process.exit(0);
}
const { target_directory } = JSON.parse(
  execFileSync(
    cargo,
    ["metadata", "--locked", "--format-version", "1", "--no-deps"],
    options,
  ),
);
execFileSync(
  cargo,
  [
    "rustc",
    "--locked",
    "-p",
    "mesh-talk-protocol",
    "--lib",
    "--target",
    target,
    "--release",
    "--crate-type",
    "cdylib",
  ],
  { ...options, stdio: "inherit" },
);
execFileSync(
  process.env.WASM_BINDGEN || "wasm-bindgen",
  [
    "--target",
    "web",
    "--out-dir",
    join(import.meta.dirname, "generated"),
    join(target_directory, target, "release", "mesh_talk_protocol.wasm"),
  ],
  { ...options, stdio: "inherit" },
);

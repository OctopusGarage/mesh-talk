// Generate one binding for the browser, Worker and self-hosted office.
import { execFileSync } from "node:child_process";
import { join, resolve } from "node:path";

const cwd = resolve(import.meta.dirname, "../..");
const target = "wasm32-unknown-unknown";
const options = { cwd, encoding: "utf8" };
const cargo = process.env.CARGO || "cargo";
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

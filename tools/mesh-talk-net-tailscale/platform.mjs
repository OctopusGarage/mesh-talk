// Explicit targets: never infer the embedded binary architecture from Node.
import { createHash } from "node:crypto";
import { execFileSync } from "node:child_process";
import { readFileSync, readdirSync } from "node:fs";
import { join } from "node:path";

export const name = "mesh-talk-net-tailscale";
export const noticeFile = "Tailscale-NOTICES.txt";
export const platforms = {
  "apple-darwin": ["darwin", "app"],
  "pc-windows-msvc": ["windows", "nsis"],
  "pc-windows-gnu": ["windows", "nsis"],
  "unknown-linux-gnu": ["linux", "deb"],
};

export function platform(target, requestedBundle) {
  const [arch, ...parts] = target.split("-");
  const suffix = parts.join("-");
  if (
    !Object.hasOwn(platforms, suffix) ||
    !["aarch64", "x86_64"].includes(arch) ||
    (suffix === "pc-windows-gnu" && arch !== "x86_64")
  )
    throw new Error("Unsupported Tailscale target: " + target);
  const [os, defaultBundle] = platforms[suffix];
  const bundle = requestedBundle ?? defaultBundle;
  if (
    bundle !== defaultBundle &&
    !(os === "linux" && ["rpm", "appimage"].includes(bundle)) &&
    !(suffix === "pc-windows-msvc" && bundle === "msi")
  )
    throw new Error("Unsupported installer for " + target);
  return {
    os,
    arch: arch === "aarch64" ? "arm64" : "amd64",
    bundle,
    ext: os === "windows" ? ".exe" : "",
  };
}

export function verifyArchitecture(bytes, target) {
  const { os, arch } = platform(target);
  const arm = arch === "arm64";
  let match = false;
  if (bytes.length >= 64) {
    if (os === "darwin")
      match =
        bytes.readUInt32LE(0) === 0xfeedfacf &&
        bytes.readUInt32LE(4) === (arm ? 0x100000c : 0x1000007);
    if (os === "linux")
      match =
        bytes.readUInt32BE(0) === 0x7f454c46 &&
        bytes[4] === 2 &&
        bytes[5] === 1 &&
        bytes.readUInt16LE(18) === (arm ? 183 : 62);
    if (os === "windows" && bytes.readUInt16LE(0) === 0x5a4d) {
      const pe = bytes.readUInt32LE(60);
      match =
        pe >= 64 &&
        pe + 26 <= bytes.length &&
        bytes.readUInt32LE(pe) === 0x4550 &&
        bytes.readUInt16LE(pe + 4) === (arm ? 0xaa64 : 0x8664) &&
        bytes.readUInt16LE(pe + 24) === 0x20b;
    }
  }
  if (!match) throw new Error("Unexpected executable format for " + target);
}

export function digest(bytes) {
  return createHash("sha256").update(bytes).digest("hex");
}

// Keep the desktop's availability check in sync with the Go linker.
export function verifyMacMinimum(loadCommands) {
  if (!/^\s*minos 13\.0(?:\.0)?\s*$/m.test(loadCommands))
    throw new Error("Unexpected macOS minimum for the Tailscale helper");
}

// Tauri resolves these paths relative to src-tauri. Raw NSIS delta builds
// must reference exactly the same staged files as the canonical installer.
export function bundleAssets(target, dir = "../tmp/tsnet/" + target) {
  const { os } = platform(target);
  const base = dir + "/" + name;
  return {
    ...(os === "darwin"
      ? { macOS: { files: { ["MacOS/" + name]: base + "-" + target } } }
      : { externalBin: [base] }),
    resources: { [dir + "/" + noticeFile]: noticeFile },
  };
}

// Intel's legacy-compatible DMG needs less duplicated machine code. Go uses
// the last matching package pattern. Preserve normal compiler optimization
// for WireGuard and the cryptographic primitives on the packet path.
export function compilerFlags(target) {
  return target === "x86_64-apple-darwin"
    ? [
        "-gcflags=all=-l",
        "-gcflags=crypto/...=",
        "-gcflags=golang.org/x/crypto/...=",
        "-gcflags=github.com/tailscale/wireguard-go/...=",
      ]
    : [];
}

// Ask the pinned Tailscale module for the transitive requirements. Its bare
// tsnet minimum omits NAT traversal, UDP and Tailnet Lock. Mesh Talk dials
// numeric addresses and never configures the host's DNS or routes.
export function buildHelper(cwd, target, output) {
  const { os, arch } = platform(target);
  const host = { ...process.env, CGO_ENABLED: "0", GOWORK: "off", GOFLAGS: "" };
  delete host.GOOS;
  delete host.GOARCH;
  const keep = [
    "ace",
    "bakedroots",
    "c2n",
    "connreject",
    "dnsresolvecache",
    "gro",
    "health",
    "ipnbus",
    "nattraversal",
    "portmapper",
    "posture",
    "syspolicy",
    "tailnetlock",
    "udptransport",
    "useproxy",
  ];
  const tags = execFileSync(
    "go",
    [
      "run",
      "-mod=readonly",
      "tailscale.com/cmd/featuretags",
      "--min",
      "--tsnet",
      "--add=" + keep.join(","),
    ],
    { cwd, env: host, encoding: "utf8" },
  ).trim();
  const omitted = new Set(tags.split(","));
  if (
    !omitted.has("ts_omit_logtail") ||
    ["netstack", ...keep].some((key) => omitted.has("ts_omit_" + key))
  )
    throw new Error("Incompatible Tailscale feature selection");
  const env = { ...host, GOOS: os, GOARCH: arch };
  execFileSync(
    "go",
    [
      "build",
      "-mod=readonly",
      "-buildvcs=false",
      "-tags=" + tags,
      "-trimpath",
      "-ldflags=-s -w",
      ...compilerFlags(target),
      "-o",
      output,
      ".",
    ],
    { cwd, env, stdio: "inherit" },
  );
  return { env, tags };
}

export function probe(executable) {
  const lines = execFileSync(executable, [], {
    input: '{"op":"check"}\n{"op":"status"}\n{"op":"stop"}\n',
    encoding: "utf8",
    timeout: 15000,
    windowsHide: true,
  })
    .trim()
    .split(/\r?\n/)
    .map((line) => JSON.parse(line));
  if (
    lines.length !== 3 ||
    lines[0].probe !== "mesh-talk-tsnet/1" ||
    lines[1].error !== "not_started" ||
    Object.keys(lines[2]).length
  ) {
    throw new Error("Invalid offline helper handshake");
  }
}

export function notices(cwd, { env, tags }) {
  const go = (...args) =>
    execFileSync("go", args, { cwd, env, encoding: "utf8" }).trim();
  const lines = go(
    "list",
    "-mod=readonly",
    "-tags=" + tags,
    "-deps",
    "-f",
    "{{with .Module}}{{if not .Main}}{{.Path}} {{.Version}}\t{{.Dir}}{{end}}{{end}}",
    ".",
  );
  const sections = [
    "Go standard library\n" +
      readFileSync(join(go("env", "GOROOT"), "LICENSE"), "utf8"),
  ];
  for (const line of [...new Set(lines.split(/\r?\n/))].sort()) {
    if (!line) continue;
    const [module, dir] = line.split("\t");
    const files = readdirSync(dir, { withFileTypes: true })
      .filter(
        (file) =>
          file.isFile() &&
          /^(licen[cs]e|copying|copyright|notice)(?:$|[-._ ])/i.test(file.name),
      )
      .map((file) => file.name)
      .sort();
    if (!files.length) throw new Error("Missing helper notice for " + module);
    sections.push(
      [
        module,
        ...files.map((file) => readFileSync(join(dir, file), "utf8")),
      ].join("\n"),
    );
  }
  return sections.join("\n\n");
}

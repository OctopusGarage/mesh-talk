import assert from "node:assert/strict";
import { test } from "node:test";
import {
  compilerFlags,
  platform,
  verifyArchitecture,
  verifyMacMinimum,
} from "./platform.mjs";

test("the Go helper cannot silently raise the macOS feature minimum", () => {
  verifyMacMinimum(
    "      cmd LC_BUILD_VERSION\n    minos 13.0\n      sdk 26.2",
  );
  for (const version of ["13.1", "14.0", "unknown"]) {
    assert.throws(() => verifyMacMinimum("    minos " + version), /macOS/);
  }
});

for (const [cpu, arch] of [
  ["aarch64", "arm64"],
  ["x86_64", "amd64"],
]) {
  const arm = arch === "arm64";
  const elf = Buffer.from("7f454c460201".padEnd(128, "0"), "hex");
  elf.writeUInt16LE(arm ? 183 : 62, 18);
  const macho = Buffer.from("cffaedfe".padEnd(128, "0"), "hex");
  macho.writeUInt32LE(arm ? 0x100000c : 0x1000007, 4);
  const pe = Buffer.alloc(128);
  pe.write("MZ");
  pe.writeUInt32LE(80, 60);
  pe.write("PE", 80);
  pe.writeUInt16LE(arm ? 0xaa64 : 0x8664, 84);
  pe.writeUInt16LE(0x20b, 104);
  for (const [suffix, os, bundle, bytes] of [
    ["apple-darwin", "darwin", "app", macho],
    ["unknown-linux-gnu", "linux", "deb", elf],
    ["pc-windows-msvc", "windows", "nsis", pe],
  ]) {
    const target = cpu + "-" + suffix;
    test(target + " selects a matching installer and helper", () => {
      assert.deepEqual(platform(target), {
        arch,
        os,
        bundle,
        ext: os === "windows" ? ".exe" : "",
      });
      verifyArchitecture(bytes, target);
      const flags = compilerFlags(target);
      if (target === "x86_64-apple-darwin") {
        assert.equal(flags[0], "-gcflags=all=-l");
        for (const pkg of [
          "crypto",
          "golang.org/x/crypto",
          "github.com/tailscale/wireguard-go",
        ])
          assert.ok(flags.includes("-gcflags=" + pkg + "/...="));
      } else {
        assert.deepEqual(flags, []);
      }
      const other = (arm ? "x86_64-" : "aarch64-") + suffix;
      assert.throws(() => verifyArchitecture(bytes, other), /format/);
      assert.throws(
        () => verifyArchitecture(bytes.subarray(0, 50), target),
        /format/,
      );
      assert.throws(
        () => verifyArchitecture(bytes === elf ? pe : elf, target),
        /format/,
      );
    });
  }
}

test("reject unsupported triples and invalid PE offsets", () => {
  for (const target of [
    "armv7-unknown-linux-gnu",
    "aarch64-pc-windows-gnu",
    "x86_64-apple-ios",
  ]) {
    assert.throws(() => platform(target), /Unsupported/);
  }
  const bytes = Buffer.alloc(128);
  bytes.write("MZ");
  bytes.writeUInt32LE(0xffffffff, 60);
  assert.throws(
    () => verifyArchitecture(bytes, "x86_64-pc-windows-gnu"),
    /format/,
  );
});

test("allow only installers supported by the selected platform", () => {
  for (const format of ["rpm", "appimage"]) {
    assert.equal(platform("aarch64-unknown-linux-gnu", format).bundle, format);
  }
  assert.equal(platform("x86_64-pc-windows-msvc", "msi").bundle, "msi");
  assert.throws(() => platform("x86_64-pc-windows-gnu", "msi"), /installer/);
  assert.throws(() => platform("aarch64-apple-darwin", "deb"), /installer/);
});

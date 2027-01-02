import { execFileSync, spawnSync } from "node:child_process";
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { copyFileSync, existsSync, mkdirSync, mkdtempSync, readFileSync, readlinkSync, realpathSync, renameSync, rmSync, statSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { fileURLToPath } from "node:url";

test("release asset verifier accepts valid fixtures and rejects incomplete or corrupt releases", () => {
  execFileSync(process.platform === "win32" ? "python" : "python3", ["-B", "scripts/release/test_verify_assets.py"], {
    cwd: new URL("../../", import.meta.url),
    stdio: "pipe",
  });
});

test("post-office packaging replaces obsolete contents and returns only the archive path", { skip: process.platform === "win32" }, () => {
  const directory = realpathSync(mkdtempSync(join(tmpdir(), "mesh-release-output-")));
  try {
    mkdirSync(join(directory, "target/x86_64-unknown-linux-gnu/release"), { recursive: true });
    mkdirSync(join(directory, "docs"));
    writeFileSync(join(directory, "target/x86_64-unknown-linux-gnu/release/mesh-talk-node"), "relay fixture");
    const helper = "services/native-post-office/install-post-office-turn.py";
    mkdirSync(join(directory, "services/native-post-office"), { recursive: true });
    copyFileSync(new URL("../../" + helper, import.meta.url), join(directory, helper));
    copyFileSync(new URL("../../docs/post-office-release.md", import.meta.url), join(directory, "docs/post-office-release.md"));
    const archive = join(directory, "release_zips/mesh-talk-post-office_v0.4.0_linux_x86_64.zip");
    mkdirSync(join(directory, "release_zips"));
    writeFileSync(join(directory, "obsolete.txt"), "from an earlier run");
    execFileSync("zip", ["-q", archive, "obsolete.txt"], { cwd: directory });
    const output = execFileSync("bash", [fileURLToPath(new URL("../release/package-post-office.sh", import.meta.url)), "x86_64-unknown-linux-gnu", "v0.4.0"], { cwd: directory, encoding: "utf8", stdio: ["ignore", "pipe", "pipe"] });
    assert.equal(output, `${archive}\n`);
    assert.ok(existsSync(output.trim()), "the captured signing input must name an existing archive");
    execFileSync("unzip", ["-t", archive], { stdio: "pipe" });
    const members = execFileSync("unzip", ["-Z1", archive], { encoding: "utf8" }).trim().split(/\r?\n/);
    assert.deepEqual(members.sort(), ["release/README.md", "release/SHA256SUMS", "release/install-post-office-turn.py", "release/mesh-talk-node"]);
    const digest = createHash("sha256").update(readFileSync(join(directory, helper))).digest("hex");
    const manifest = execFileSync("unzip", ["-p", archive, "release/SHA256SUMS"], { encoding: "utf8" });
    assert.ok(manifest.includes(digest + "  install-post-office-turn.py"));
    const guide = execFileSync("unzip", ["-p", archive, "release/README.md"], { encoding: "utf8" });
    assert.match(guide, /sudo python3 \.\/install-post-office-turn\.py/);
    assert.ok(guide.includes("/blob/v0.4.0/docs/network/post-office-federation.md#one-to-one-call-deployment"));
  } finally {
    rmSync(directory, { recursive: true, force: true });
  }
});

test("macOS relay archive includes the checksummed service installer", { skip: process.platform === "win32" }, (t) => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "mesh-release-macos-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const target = "aarch64-apple-darwin";
  const installer = "install-post-office-macos.sh";
  mkdirSync(join(root, "target", target, "release"), { recursive: true });
  writeFileSync(join(root, "target", target, "release/mesh-talk-node"), "relay fixture");
  for (const file of ["docs/post-office-release.md", "services/native-post-office/" + installer]) {
    mkdirSync(join(root, file, ".."), { recursive: true });
    copyFileSync(new URL("../../" + file, import.meta.url), join(root, file));
  }
  const zip = execFileSync("bash", [fileURLToPath(new URL("../release/package-post-office.sh", import.meta.url)), target, "v0.4.0"],
    { cwd: root, encoding: "utf8", stdio: "pipe" }).trim();
  const member = name => execFileSync("unzip", ["-p", zip, "release/" + name]);
  const script = member(installer);
  assert.deepEqual(script, readFileSync(join(root, "services/native-post-office", installer)));
  const digest = createHash("sha256").update(script).digest("hex");
  assert.ok(member("SHA256SUMS").toString().split("\n").includes(digest + "  " + installer));
});

test("DMG conversion stops on the first Apple Silicon ULMO failure without publishing", { skip: process.platform === "win32" }, (t) => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "mesh-dmg-failure-")));
  t.after(() => rmSync(root, { recursive: true, force: true }));
  const target = "aarch64-apple-darwin";
  const source = join(root, "target", target, "release/bundle/dmg");
  mkdirSync(source, { recursive: true });
  writeFileSync(join(source, "mesh-talk_0.4.4_aarch64.dmg"), "fixture");
  writeFileSync(join(root, "hdiutil"), '#!/bin/sh\necho "$1 $4" >> attempts\nexit 23\n', { mode: 0o755 });
  const result = spawnSync("bash", [fileURLToPath(new URL("../release/package-app.sh", import.meta.url)), "collect"], {
    cwd: root,
    env: { ...process.env, PATH: root + ":" + process.env.PATH, TARGET: target, ARTIFACT_TAG: "v0.4.4" },
  });
  assert.equal(result.status, 23);
  assert.equal(readFileSync(join(root, "attempts"), "utf8"), "convert ULMO\n");
  assert.ok(!existsSync(join(root, "release/mesh-talk_v0.4.4_aarch64.dmg")));
});

test("application artifact helper collects exact names and rejects invalid packaging before signing", { skip: process.platform === "win32" }, () => {
  const helper = fileURLToPath(new URL("../release/package-app.sh", import.meta.url));
  const root = realpathSync(mkdtempSync(join(tmpdir(), "mesh-app-artifacts-")));
  const env = { ...process.env, ARTIFACT_TAG: "v0.4.4-nightly.123.1", TARGET: "x86_64-pc-windows-msvc" };
  const run = (mode, overrides = {}) => execFileSync("bash", [helper, mode], { cwd: root, env: { ...env, ...overrides }, stdio: "pipe" });
  try {
    for (const [format, extension] of [["nsis", "exe"], ["msi", "msi"], ["dmg", "dmg"], ["appimage", "AppImage"], ["deb", "deb"], ["rpm", "rpm"]]) {
      const directory = join(root, `target/${env.TARGET}/release/bundle/${format}`);
      mkdirSync(directory, { recursive: true });
      writeFileSync(join(directory, `Mesh Talk_0.4.4_x64.${extension}`), `native ${format}`);
    }
    const other = join(root, "target/aarch64-pc-windows-msvc/release/bundle/nsis");
    mkdirSync(other, { recursive: true });
    writeFileSync(join(other, "Mesh Talk_0.4.4_x64.exe"), "different architecture");
    writeFileSync(join(other, "Other_0.4.4_arm64.exe"), "unrelated installer");
    run("collect");
    assert.equal(readFileSync(join(root, `release/Mesh Talk_${env.ARTIFACT_TAG}_x64.exe`), "utf8"), "native nsis");
    assert.ok(!existsSync(join(root, `release/Other_${env.ARTIFACT_TAG}_arm64.exe`)));
    assert.ok(!existsSync(join(root, `release/Mesh Talk_${env.ARTIFACT_TAG}_x64.dmg`)));
    const duplicate = join(root, `target/${env.TARGET}/release/bundle/msi/Mesh Talk_0.4.3_x64.msi`);
    writeFileSync(duplicate, "obsolete MSI");
    assert.throws(() => run("collect"), /Expected one nonempty regular MSI/);
    rmSync(duplicate);
    assert.throws(() => run("collect", { TARGET: "" }));
    assert.throws(() => run("collect", { TARGET: "aarch64-unknown-linux-gnu" }));
    assert.throws(() => run("collect", { ARTIFACT_TAG: "" }), "missing tag must fail");
    assert.throws(() => run("package", { TARGET: "unsupported-target" }), "unknown targets must fail before signing");
    assert.throws(() => run("package", { TARGET: "" }), "missing target must fail");
    assert.throws(() => run("unknown"), "unknown operations must fail");
    run("checksums");
    mkdirSync(join(root, "scripts/release"), { recursive: true });
    writeFileSync(join(root, "scripts/release/sign-blob.mjs"), "process.exit(23);");
    assert.throws(() => run("package"), { status: 23 }, "signer failure must propagate");
    assert.ok(!existsSync(join(root, `release_zips/mesh-talk_${env.ARTIFACT_TAG}_windows_x86_64.zip.bundle`)));
    for (const extension of ["exe", "msi"]) rmSync(join(root, `release/Mesh Talk_${env.ARTIFACT_TAG}_x64.${extension}`));
    writeFileSync(join(root, "release/unrelated.dmg"), "another platform");
    assert.throws(() => run("package"), { status: 1 }, "another platform's installers cannot satisfy the target");
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("the macOS collector compresses and verifies real DMGs before checksumming", { skip: process.platform !== "darwin" }, () => {
  const helper = fileURLToPath(new URL("../release/package-app.sh", import.meta.url));
  const root = realpathSync(mkdtempSync(join(tmpdir(), "mesh-arm64-dmg-")));
  const env = { ...process.env, ARTIFACT_TAG: "v0.4.6", TARGET: "aarch64-apple-darwin" };
  const dir = join(root, "target", env.TARGET, "release/bundle/dmg");
  const source = join(dir, "mesh-talk_0.4.6_aarch64.dmg");
  const output = join(root, "release/mesh-talk_v0.4.6_aarch64.dmg");
  const run = (mode, target = env.TARGET) => execFileSync("bash", [helper, mode], { cwd: root, env: { ...env, TARGET: target }, stdio: "pipe" });
  try {
    mkdirSync(dir, { recursive: true });
    const app = join(root, "payload/mesh-talk.app");
    mkdirSync(join(app, "Contents/MacOS"), { recursive: true });
    copyFileSync("/usr/bin/true", join(app, "Contents/MacOS/mesh-talk"));
    writeFileSync(join(app, "Contents/Info.plist"), '<plist version="1.0"><dict><key>CFBundleIdentifier</key><string>com.mesh-talk.desktop</string><key>CFBundleExecutable</key><string>mesh-talk</string><key>CFBundleVersion</key><string>0.4.6</string><key>CFBundleIconFile</key><string>icon.icns</string><key>CFBundlePackageType</key><string>APPL</string></dict></plist>');
    const updater = join(root, "updater.tar.gz");
    const archiveApp = () => execFileSync("tar", ["-czf", updater, "-C", join(root, "payload"), "mesh-talk.app"]);
    execFileSync("codesign", ["--force", "--sign", "-", "--identifier", "wrong.identity", app]);
    archiveApp();
    assert.throws(() => execFileSync("bash", [helper, "verify-macos-updater", updater], { stdio: "pipe" }));
    execFileSync("codesign", ["--force", "--sign", "-", app]);
    archiveApp();
    assert.throws(() => execFileSync("bash", [helper, "verify-macos-updater", updater], { stdio: "pipe" }),
      "a correctly signed app without the offline kit must be rejected");
    const complete = join(root, "complete.app");
    execFileSync("python3", ["-B", fileURLToPath(new URL("../../src-tauri/macos/default-icons/package.py", import.meta.url)), app, complete], { stdio: "pipe" });
    rmSync(app, { recursive: true });
    renameSync(complete, app);
    archiveApp();
    execFileSync("bash", [helper, "verify-macos-updater", updater]);
    renameSync(join(root, "payload"), join(dir, "../macos"));
    execFileSync("bash", [helper, "create-dmg"], {
      cwd: root, env: { ...env, VERSION: "0.4.6" }, stdio: "pipe",
    });
    run("collect");
    assert.ok(statSync(output).size < statSync(source).size);
    assert.match(execFileSync("hdiutil", ["imageinfo", output], { encoding: "utf8" }), /Format:\s+ULMO/);
    const mount = join(root, "mounted");
    mkdirSync(mount);
    execFileSync("hdiutil", ["attach", output, "-readonly", "-nobrowse", "-noautoopen", "-mountpoint", mount]);
    try {
      assert.equal(readlinkSync(join(mount, "Applications")), "/Applications");
      const store = readFileSync(join(mount, ".DS_Store"));
      assert.ok(store.includes("{{180, 150}, {660, 400}}"));
      assert.ok(store.includes("/.background.tiff"));
      for (const x of [166, 494]) {
        const point = Buffer.alloc(8);
        point.writeUInt32BE(x);
        point.writeUInt32BE(210, 4);
        assert.ok(store.includes(point), `missing icon at ${x},210`);
      }
      const info = spawnSync("tiffutil", ["-info", join(mount, ".background.tiff")], { encoding: "utf8" });
      assert.equal(info.status, 0);
      assert.match(info.stdout + info.stderr, /Image Width: 660 Image Length: 400/);
      assert.match(info.stdout + info.stderr, /Image Width: 1320 Image Length: 800/);
    } finally {
      execFileSync("hdiutil", ["detach", mount]);
    }
    run("checksums");
    execFileSync("shasum", ["-a", "256", "-c", "SHA256SUMS"], { cwd: join(root, "release"), stdio: "pipe" });
    const original = readFileSync(source);
    writeFileSync(source, "invalid disk image");
    assert.throws(() => run("collect"));
    execFileSync("shasum", ["-a", "256", "-c", "SHA256SUMS"], { cwd: join(root, "release"), stdio: "pipe" });
    const intelDir = join(root, "target/x86_64-apple-darwin/release/bundle/dmg");
    mkdirSync(intelDir, { recursive: true });
    const intelSource = join(intelDir, "mesh-talk_0.4.6_x64.dmg");
    writeFileSync(intelSource, original);
    run("collect", "x86_64-apple-darwin");
    const intelOutput = join(root, "release/mesh-talk_v0.4.6_x64.dmg");
    assert.ok(statSync(intelOutput).size < original.length);
    assert.match(execFileSync("hdiutil", ["imageinfo", intelOutput], { encoding: "utf8" }), /Format:\s+ULFO/);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

test("DEB recompression preserves package control and filesystem bytes", {
  skip: process.platform === "win32" || spawnSync("dpkg-deb", ["--version"]).status !== 0,
}, () => {
  const root = realpathSync(mkdtempSync(join(tmpdir(), "mesh-deb-compression-")));
  const release = fileURLToPath(new URL("../release/", import.meta.url));
  try {
    mkdirSync(join(root, "input/DEBIAN"), { recursive: true });
    writeFileSync(join(root, "input/DEBIAN/control"), "Package: mesh-talk-fixture\nVersion: 1\nArchitecture: all\nMaintainer: Fixture <fixture@example.com>\nDescription: Compression fixture\n");
    mkdirSync(join(root, "input/usr/share/mesh-talk"), { recursive: true });
    writeFileSync(join(root, "input/usr/share/mesh-talk/probe"), "release fixture\n".repeat(10_000));
    const deb = join(root, "original.deb");
    execFileSync("dpkg-deb", ["--root-owner-group", "-Zgzip", "-b", join(root, "input"), deb], { stdio: "pipe" });
    const contents = () => ["--ctrl-tarfile", "--fsys-tarfile"].map(mode =>
      createHash("sha256").update(execFileSync("dpkg-deb", [mode, deb])).digest("hex"));
    const before = contents();
    execFileSync("python3", ["-B", "-c", "from optimize_linux import optimize_deb; from pathlib import Path; import sys; optimize_deb(Path(sys.argv[1]), Path(sys.argv[2]))", deb, root], { cwd: release, stdio: "pipe" });
    assert.match(execFileSync("ar", ["t", deb], { encoding: "utf8" }), /data\.tar\.xz/);
    assert.deepEqual(contents(), before);
  } finally {
    rmSync(root, { recursive: true, force: true });
  }
});

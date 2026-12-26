#!/usr/bin/env node
// One compiled archive, eight serial ASan partitions and exact union evidence.
import assert from "node:assert/strict";
import { createHash } from "node:crypto";
import { createReadStream, existsSync, mkdirSync, mkdtempSync, readFileSync, readdirSync, rmSync, writeFileSync, appendFileSync, openSync, readSync, closeSync, statfsSync } from "node:fs";
import os from "node:os";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { command as runLogged, inventory, verifyPartition, verifyExecution, versions } from "./windows-coverage.mjs";

// Observe only fixed kernel counters, never process arguments or environment dumps.
// This adds evidence; it cannot qualify an archive or change the compiler result.
function kernelCounters(file, select) {
  let descriptor;
  try {
    descriptor = openSync(file, "r");
    const bytes = Buffer.alloc(16384);
    const count = readSync(descriptor, bytes, 0, bytes.length, 0);
    return { values: bytes.subarray(0, count).toString("utf8").split("\n").filter(select), truncated: count === bytes.length };
  } catch (error) { return { error: error.code ?? "unavailable" }; }
  finally { if (descriptor !== undefined) closeSync(descriptor); }
}
export function buildResourceSample() {
  const disk = statfsSync(process.cwd());
  return {
    memory: { totalBytes: os.totalmem(), freeBytes: os.freemem() },
    loadAverage: os.loadavg(), cpuCount: os.availableParallelism(),
    diskAvailableBytes: disk.bavail * disk.bsize,
    ...(process.platform === "linux" ? {
      meminfo: kernelCounters("/proc/meminfo", line => /^(MemTotal|MemAvailable|SwapTotal|SwapFree|Dirty|Writeback):/u.test(line)),
      vmstat: kernelCounters("/proc/vmstat", line => /^(oom_kill|pswpin|pswpout) /u.test(line)),
      pressure: kernelCounters("/proc/pressure/memory", line => /^(some|full) /u.test(line)),
      rootCgroupEvents: kernelCounters("/sys/fs/cgroup/memory.events", line => /^(low|high|max|oom|oom_kill|oom_group_kill) /u.test(line)),
      rootCgroupCurrent: kernelCounters("/sys/fs/cgroup/memory.current", line => /^\d+$/u.test(line)),
      rootCgroupMax: kernelCounters("/sys/fs/cgroup/memory.max", line => /^(max|\d+)$/u.test(line)),
    } : {}),
  };
}
export async function observeBuild(directory, work, { sample = buildResourceSample, intervalMs = 30000, maxSamples = 720, emit = row => console.log(`ASan build resource: ${JSON.stringify(row)}`) } = {}) {
  assert.ok(Number.isInteger(intervalMs) && intervalMs > 0, "Invalid ASan sample interval");
  assert.ok(Number.isInteger(maxSamples) && maxSamples > 0 && maxSamples <= 720, "Invalid ASan sample limit");
  const started = performance.now();
  let count = 0, timer, outcome = "failure", file, fileError;
  try { mkdirSync(directory, { recursive: true }); file = openSync(path.join(directory, "resources.jsonl"), "wx"); } catch (error) { fileError = error.code ?? "unavailable"; }
  const record = data => {
    const row = { ...(fileError ? { fileError } : {}), at: new Date().toISOString(), elapsedMs: Math.round(performance.now() - started), ...data };
    // Fixed observations are small; retain an explicit omission if that changes.
    const bounded = Buffer.byteLength(JSON.stringify(row)) <= 8192 ? row : { at: row.at, event: "diagnostic-error", error: "sample-too-large" };
    try { if (file !== undefined) appendFileSync(file, JSON.stringify(bounded) + "\n"); } catch (error) { bounded.fileError = fileError = error.code ?? "unavailable"; }
    try { emit(bounded); } catch { /* A closed diagnostic sink cannot certify or fail compilation. */ }
  };
  const tick = () => {
    count++;
    try { record({ event: "sample", ...sample() }); }
    catch (error) { record({ event: "sample", error: error.code ?? "unavailable" }); }
    if (count >= maxSamples) { clearInterval(timer); record({ event: "limit", samples: count }); }
  };
  try {
    timer = setInterval(tick, intervalMs);
    timer.unref();
    tick();
    const result = await work();
    outcome = "success";
    return result;
  } finally {
    clearInterval(timer);
    record({ event: "finished", outcome, samples: count });
    if (file !== undefined) try { closeSync(file); } catch { /* Best-effort diagnostics only. */ }
  }
}

const partitions = [1, 2, 3, 4, 5, 6, 7, 8];
// Fixed measured outliers, not a timing database. Names must remain exact and
// default runnable in the full archive inventory before sealing or execution.
export const reservedCohorts = Object.freeze([
  Object.freeze([
    "node::account_documents::tests::group_inventory_long_canonical_names_fit_payload_budget_and_preserve_required_members",
    "node::account_documents::sync::group_control_tests::selected_row_growth_truncates_at_the_last_emitted_key",
    "node::opaque_relay::incremental_tests::incremental_mailbox_six_scope_rotation_stays_metadata_and_network_quiet",
    "node::account_documents::tests::inventory_causality::group_inventory_directory_normal_control_history_growth_stays_available",
    "node::account_documents::tests::group_control_broken_obsolete_cache_does_not_downgrade_a_large_current_view",
  ]),
  Object.freeze([
    "eventlog::repository::selection::sql_range_tests::sql_range_exceeds_previous_memory_admission_without_index_reservations",
    "node::account_sync::availability::tests::continuous_same_endpoint_heartbeats_do_not_restart_history_after_original_lease",
    "node::group_chain_tests::group_chain_crosses_three_lans_without_sender_routes_or_relays",
    "node::account_profile_data::indexed::tests::indexed_signed_profile_wire_quota_keeps_existing_value_replaceable",
    "node::account_documents::tests::inventory_causality::group_inventory_directory_known_unavailable_source_can_be_acknowledged_by_another_source",
    "node::account_documents::tests::group_control_unavailable_obsolete_cache_cannot_orphan_a_large_negative_head",
    "node::account_documents::tests::group_control_normal_authorization_history_growth_keeps_bounded_current_heads",
  ]),
]);
const exactTests = names => names.map(name => `test(=${name})`).join(" or ");
export function verifyReservedInventory(full) {
  for (const name of reservedCohorts.flat()) {
    const matches = full.filter(row => row.eventName.slice(row.eventName.indexOf("$") + 1) === name);
    assert.equal(matches.length, 1, `ASan reserved test missing or ambiguous: ${name}`);
    assert.ok(matches[0].selected && !matches[0].ignored, `ASan reserved test is not default runnable: ${name}`);
  }
}
const target = "x86_64-unknown-linux-gnu";
const config = ".config/nextest-asan.toml";
// Seal the exact Cargo arguments alongside the sanitizer and compiler identity.
// Split the core test binary into smaller LLVM units under the single-job budget. Keep instrumented std and dependencies.
export const asanArchiveArgs = Object.freeze([
  "--locked", "-p", "mesh-talk-core", "--lib",
  "--config", "profile.test.package.mesh-talk-core.opt-level=0",
  "--config", "profile.test.package.mesh-talk-core.codegen-units=256",
  "-Z", "build-std", "--target", target,
]);
const hash = value => createHash("sha256").update(value).digest("hex");
const read = file => JSON.parse(readFileSync(file, "utf8"));
const write = (file, value) => writeFileSync(file, `${JSON.stringify(value, null, 2)}\n`);
const digest = value => hash(JSON.stringify(value));

export function nightlyFromManifest(text) {
  const header = text.split(/^\[/mu)[0];
  const dates = [...header.matchAll(/^date\s*=\s*"(\d{4}-\d{2}-\d{2})"\s*$/gmu)];
  assert.equal(dates.length, 1, "Installed nightly manifest date is missing or ambiguous");
  const date = dates[0][1];
  const instant = new Date(`${date}T00:00:00Z`);
  assert.ok(Number.isFinite(instant.getTime()), "Invalid nightly manifest date");
  assert.equal(instant.toISOString().slice(0, 10), date, "Invalid nightly manifest date");
  return `nightly-${date}`;
}

export function partitionArgs(mode, buildArgs, shard) {
  assert.ok(["list", "run"].includes(mode), "Invalid ASan command mode");
  assert.ok(shard === undefined || partitions.includes(shard), "Invalid ASan partition");
  return ["nextest", mode, ...buildArgs, "--config-file", path.resolve(config), "--user-config-file", "none", "--profile", "default", ...(shard === undefined ? [] : shard <= 6 ? ["--partition", `hash:${shard}/6`, "-E", `not (${exactTests(reservedCohorts.flat())})`] : ["-E", `(${exactTests(reservedCohorts[shard - 7])})`]), ...(mode === "list" ? ["--message-format", "json"] : ["--test-threads", "1", "--retries", "0", "--no-fail-fast", "--no-tests", "fail", "--message-format", "libtest-json-plus", "--message-format-version", "0.1"])];
}

export function verifyAsanUnion(bundles, expected) {
  assert.equal(bundles.length, partitions.length, "Expected exactly eight ASan partitions");
  assert.deepEqual(bundles.map(bundle => bundle.receipt.shard).sort(), partitions, "Duplicate or missing ASan partition");
  const full = bundles[0].full;
  verifyReservedInventory(full);
  for (const bundle of bundles) {
    const { receipt, selected, execution } = bundle;
    assert.equal(receipt.schema, 1, "Unsupported ASan receipt");
    assert.deepEqual(receipt.identity, expected, "ASan source/run/toolchain/config identity mismatch");
    assert.deepEqual(bundle.full, full, "ASan full inventory differs across runners");
    assert.equal(digest(bundle.full), receipt.fullSha256, "ASan full inventory digest mismatch");
    assert.equal(digest(selected), receipt.selectedSha256, "ASan selected inventory digest mismatch");
    assert.equal(hash(execution), receipt.executionSha256, "ASan execution digest mismatch");
  }
  verifyPartition(full, bundles.map(bundle => bundle.selected), partitions.length);
  let executedTests = 0;
  for (const { receipt, selected, execution } of bundles) {
    verifyExecution(execution, selected);
    const count = selected.filter(row => row.selected).length;
    assert.equal(receipt.executedTests, count, "ASan execution count mismatch");
    executedTests += count;
  }
  return { totalTests: full.length, executedTests, ignoredTests: full.filter(row => row.ignored).length, shards: partitions.length };
}

// Exported for the real stable-toolchain protocol fixture. Hosted CLI callers use
// the sealed producer archive and verified runtime identity below, never test flags.
export async function runPartition(shard, directory, { buildArgs, identity, expectedInventory, cargoPrefix = [], env = process.env, afterExecution = async () => {} } = {}) {
  assert.ok(partitions.includes(shard), "Invalid ASan partition");
  mkdirSync(directory, { recursive: true });
  assert.ok(!existsSync(path.join(directory, "receipt.json")), "Prior ASan receipt cannot be reused");
  const run = (mode, index, phase) => runLogged([...cargoPrefix, ...partitionArgs(mode, buildArgs, index)], { env: { ...env, RUST_TEST_THREADS: "1", NEXTEST_EXPERIMENTAL_LIBTEST_JSON: "1" }, receipt: path.join(directory, phase), progress: path.join(directory, "progress.jsonl"), phase, liveStdout: mode === "run" });
  const full = inventory(JSON.parse(await run("list", undefined, "inventory-all")));
  if (expectedInventory) assert.deepEqual(full, expectedInventory, "ASan archive inventory differs from producer");
  verifyReservedInventory(full);
  const selected = inventory(JSON.parse(await run("list", shard, "inventory-selected")));
  assert.ok(full.every(row => row.selected === !row.ignored), "ASan full inventory has hidden filters");
  assert.deepEqual(selected.map(({ selected: _selected, ...row }) => row), full.map(({ selected: _selected, ...row }) => row), "ASan partition inventory drift");
  assert.ok(selected.some(row => row.selected), "Empty runnable ASan partition");
  write(path.join(directory, "full.json"), full);
  write(path.join(directory, "selected.json"), selected);
  const execution = await run("run", shard, "execution");
  verifyExecution(execution, selected);
  await afterExecution();
  const receipt = { schema: 1, shard, identity, fullSha256: digest(full), selectedSha256: digest(selected), executionSha256: hash(execution), executedTests: selected.filter(row => row.selected).length };
  write(path.join(directory, "receipt.json"), receipt);
  return { receipt, full, selected, execution };
}

async function fileHash(file) {
  const digest = createHash("sha256");
  for await (const bytes of createReadStream(file)) digest.update(bytes);
  return digest.digest("hex");
}
function buildIdentity(identity) {
  const { archive: _archive, ...base } = identity;
  return base;
}
async function extractArchive(archive, directory, { cargoPrefix = [], env = process.env } = {}) {
  const extracted = path.join(directory, "extracted");
  assert.ok(!existsSync(extracted), "ASan extraction directory already exists");
  mkdirSync(extracted, { recursive: true });
  const binaries = JSON.parse(await runLogged([...cargoPrefix, ...partitionArgs("list", ["--archive-file", archive, "--extract-to", extracted, "--workspace-remap", process.cwd()]), "--list-type", "binaries-only"], { env }));
  const binaryFile = path.join(directory, "binaries.json");
  write(binaryFile, binaries);
  return ["--binaries-metadata", binaryFile, "--cargo-metadata", path.join(extracted, "target/nextest/cargo-metadata.json"), "--target-dir-remap", path.join(extracted, "target"), "--workspace-remap", process.cwd()];
}

// The existing ASan owner seals compilation once; consumers retain their own
// instrumentation controls and complete serial execution receipts.
export async function produceArchive(directory, { identity, cargoPrefix = [], env = process.env, afterBuild = async () => {}, diagnostics } = {}) {
  const archive = path.join(directory, "core.tar.zst");
  assert.ok(!existsSync(archive) && !existsSync(path.join(directory, "archive.json")), "Prior ASan archive cannot be reused");
  mkdirSync(directory, { recursive: true });
  await runLogged([...cargoPrefix, "nextest", "archive", ...identity.archiveBuildArgs, "--config-file", path.resolve(config), "--user-config-file", "none", "--profile", "default", "--archive-file", archive], { env, liveStdout: true, ...(diagnostics ? { receipt: path.join(diagnostics, "compile"), progress: path.join(diagnostics, "progress.jsonl"), phase: "compile" } : {}) });
  const probe = path.join(directory, "probe");
  try {
    const reuse = await extractArchive(archive, probe, { cargoPrefix, env });
    const full = inventory(JSON.parse(await runLogged([...cargoPrefix, ...partitionArgs("list", reuse)], { env })));
    assert.ok(full.some(row => row.selected), "Empty ASan producer inventory");
    assert.ok(full.every(row => row.selected === !row.ignored), "ASan archive has hidden filters");
    verifyReservedInventory(full);
    await afterBuild();
    const manifest = { schema: 1, identity: buildIdentity(identity), archiveSha256: await fileHash(archive), fullSha256: digest(full), full };
    write(path.join(directory, "archive.json"), manifest);
    return { sha256: manifest.archiveSha256, manifestSha256: await fileHash(path.join(directory, "archive.json")) };
  } finally {
    rmSync(probe, { recursive: true, force: true });
  }
}

export async function verifyArchive(directory, identity) {
  assert.match(identity.archive?.sha256 ?? "", /^[a-f0-9]{64}$/u, "Missing trusted ASan archive digest");
  assert.match(identity.archive?.manifestSha256 ?? "", /^[a-f0-9]{64}$/u, "Missing trusted ASan manifest digest");
  const manifestBytes = readFileSync(path.join(directory, "archive.json"));
  assert.equal(hash(manifestBytes), identity.archive.manifestSha256, "ASan archive manifest digest mismatch");
  const manifest = JSON.parse(manifestBytes);
  assert.equal(manifest.schema, 1, "Unsupported ASan archive manifest");
  assert.deepEqual(manifest.identity, buildIdentity(identity.archive.runAttempt ? { ...identity, runAttempt: identity.archive.runAttempt } : identity), "ASan archive source/compiler/config identity mismatch");
  assert.equal(manifest.archiveSha256, identity.archive.sha256, "ASan producer archive digest mismatch");
  assert.equal(await fileHash(path.join(directory, "core.tar.zst")), identity.archive.sha256, "ASan archive digest mismatch");
  assert.equal(digest(manifest.full), manifest.fullSha256, "ASan producer inventory digest mismatch");
  assert.ok(manifest.full.some(row => row.selected) && manifest.full.every(row => row.selected === !row.ignored), "Invalid ASan producer inventory");
  verifyReservedInventory(manifest.full);
  return manifest;
}

export async function reuseArchive(directory, outputDirectory, identity, options = {}) {
  const manifest = await verifyArchive(directory, identity);
  // Keep disposable compiled binaries beside the evidence uploaded by callers.
  const runtimeDirectory = `${path.resolve(outputDirectory)}-archive-runtime`;
  const buildArgs = await extractArchive(path.join(directory, "core.tar.zst"), runtimeDirectory, options);
  return { buildArgs, expectedInventory: manifest.full };
}

async function output(binary, args) { return (await runLogged(args, { binary })).trim(); }

async function cohort() {
  const toolchain = process.env.MESH_ASAN_TOOLCHAIN;
  assert.match(toolchain ?? "", /^nightly-\d{4}-\d{2}-\d{2}$/u, "ASan requires a declared dated nightly toolchain");
  assert.ok(process.env.GITHUB_OUTPUT, "Cohort output requires GITHUB_OUTPUT");
  const rustc = await output("rustup", ["which", "--toolchain", toolchain, "rustc"]);
  const manifest = path.resolve(path.dirname(rustc), "../lib/rustlib/multirust-channel-manifest.toml");
  assert.equal(nightlyFromManifest(readFileSync(manifest, "utf8")), toolchain, "Installed nightly manifest differs from declared toolchain");
  const rustcSha256 = hash(await output("rustup", ["run", toolchain, "rustc", "-vV"]));
  const cargoSha256 = hash(await output("rustup", ["run", toolchain, "cargo", "-vV"]));
  appendFileSync(process.env.GITHUB_OUTPUT, `toolchain=${toolchain}\nrustc=${rustcSha256}\ncargo=${cargoSha256}\n`);
  console.log(`ASan cohort: ${toolchain} (${rustcSha256})`);
}

export function archiveBinding(env, runAttempt) {
  if (!env.MESH_ASAN_ARCHIVE_SHA256 && !env.MESH_ASAN_MANIFEST_SHA256) return null;
  const archive = { sha256: env.MESH_ASAN_ARCHIVE_SHA256, manifestSha256: env.MESH_ASAN_MANIFEST_SHA256, runAttempt: env.MESH_ASAN_PRODUCER_ATTEMPT };
  for (const value of [archive.sha256, archive.manifestSha256]) assert.match(value ?? "", /^[a-f0-9]{64}$/u, "Missing trusted ASan build output digest");
  assert.match(archive.runAttempt ?? "", /^[1-9]\d*$/u, "Missing trusted ASan producer attempt");
  assert.match(runAttempt ?? "", /^[1-9]\d*$/u, "Invalid ASan consumer attempt");
  assert.ok(BigInt(archive.runAttempt) <= BigInt(runAttempt), "Future ASan producer attempt");
  return archive;
}

async function expectedIdentity() {
  assert.equal(process.platform, "linux", "Hosted ASan requires Linux");
  assert.equal(process.arch, "x64", "Hosted ASan requires x86-64");
  const { GITHUB_SHA: sourceSha, GITHUB_RUN_ID: runId, GITHUB_RUN_ATTEMPT: runAttempt, MESH_ASAN_TOOLCHAIN: toolchain, MESH_ASAN_RUSTC: rustcSha256, MESH_ASAN_CARGO: cargoSha256 } = process.env;
  assert.match(sourceSha ?? "", /^[a-f0-9]{40}$/u, "ASan requires exact workflow source SHA");
  assert.match(runId ?? "", /^[1-9]\d*$/u, "ASan requires workflow run ID");
  assert.match(runAttempt ?? "", /^[1-9]\d*$/u, "ASan requires workflow run attempt");
  assert.match(toolchain ?? "", /^nightly-\d{4}-\d{2}-\d{2}$/u, "ASan requires one dated nightly cohort");
  for (const value of [rustcSha256, cargoSha256]) assert.match(value ?? "", /^[a-f0-9]{64}$/u, "ASan requires cohort compiler fingerprints");
  assert.equal(await output("git", ["rev-parse", "HEAD"]), sourceSha, "ASan checkout differs from workflow source");
  assert.equal(await output("git", ["status", "--porcelain", "--untracked-files=no"]), "", "ASan tracked source is dirty");
  const sourceTree = await output("git", ["rev-parse", "HEAD^{tree}"]);
  for (const [key, value] of Object.entries({ RUSTFLAGS: "-Zsanitizer=address", RUSTDOCFLAGS: "-Zsanitizer=address", ASAN_OPTIONS: "detect_leaks=1", RUST_TEST_THREADS: "1" })) assert.equal(process.env[key], value, `ASan ${key} changed`);
  for (const key of ["CARGO_ENCODED_RUSTFLAGS", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER"]) assert.ok(!process.env[key], `ASan ${key} may override instrumentation`);
  const inputs = ["Cargo.toml", "Cargo.lock", ".cargo/config.toml", config, "scripts/ci/asan.mjs", "scripts/ci/windows-coverage.mjs", ".github/workflows/sanitizers.yml"].map(file => [file, hash(readFileSync(file))]);
  const profileEnvironment = Object.fromEntries(Object.entries(process.env).filter(([key]) => key.startsWith("CARGO_PROFILE_")).sort(([a], [b]) => a.localeCompare(b)));
  const archive = archiveBinding(process.env, runAttempt);
  return { sourceSha, sourceTree, runId, runAttempt, platform: process.platform, architecture: process.arch, toolchain, rustcSha256, cargoSha256, nextest: versions.nextest, inputsSha256: digest(inputs), target, rustflags: process.env.RUSTFLAGS, rustdocflags: process.env.RUSTDOCFLAGS, asanOptions: process.env.ASAN_OPTIONS, testThreads: process.env.RUST_TEST_THREADS, profileEnvironment, archiveBuildArgs: asanArchiveArgs, archive };
}

async function verifyTools(identity) {
  assert.equal(hash(await output("rustup", ["run", identity.toolchain, "rustc", "-vV"])), identity.rustcSha256, "ASan compiler differs from cohort");
  assert.equal(hash(await output("rustup", ["run", identity.toolchain, "cargo", "-vV"])), identity.cargoSha256, "ASan Cargo differs from cohort");
  assert.match(await output("cargo", [`+${identity.toolchain}`, "nextest", "--version"]), new RegExp(`^cargo-nextest ${versions.nextest.replaceAll(".", "\\.")}(?:\\s|$)`, "u"), "ASan Nextest differs from owned version");
}

// Real Linux instrumentation control, separate from the generic stable CLI test.
// The freed pointer is read through a non-inlined volatile operation so the test
// requires an actual AddressSanitizer diagnosis, not an ordinary Rust panic.
async function smoke(directory, identity) {
  await verifyTools(identity);
  mkdirSync(directory, { recursive: true });
  const temporary = mkdtempSync(path.join(os.tmpdir(), "mesh-asan-smoke-"));
  try {
    mkdirSync(path.join(temporary, "src"));
    writeFileSync(path.join(temporary, "Cargo.toml"), '[package]\nname="mesh-asan-smoke"\nversion="0.0.0"\nedition="2024"\n[workspace]\n');
    writeFileSync(path.join(temporary, "Cargo.lock"), 'version = 4\n[[package]]\nname = "mesh-asan-smoke"\nversion = "0.0.0"\n');
    writeFileSync(path.join(temporary, "src/lib.rs"), `#[test] fn clean() { let value = Box::new(37u64); assert_eq!(*value, 37); }
#[inline(never)] unsafe fn freed_read(pointer: *const u64) -> u64 { unsafe { std::ptr::read_volatile(pointer) } }
#[test] fn intentional_asan_error() { unsafe { let layout = std::alloc::Layout::new::<u64>(); let pointer = std::alloc::alloc(layout).cast::<u64>(); assert!(!pointer.is_null()); pointer.write(37); std::alloc::dealloc(pointer.cast(), layout); std::hint::black_box(freed_read(pointer)); } }
`);
    const args = ["--manifest-path", path.join(temporary, "Cargo.toml"), "--locked", "--lib", "-Z", "build-std", "--target", target, "--target-dir", path.resolve("target")];
    const run = name => runLogged([`+${identity.toolchain}`, ...partitionArgs("run", args), "-E", `test(=${name})`], { env: { ...process.env, NEXTEST_EXPERIMENTAL_LIBTEST_JSON: "1" }, receipt: path.join(directory, `smoke-${name}`), liveStdout: true });
    await run("clean");
    let failed = false;
    try { await run("intentional_asan_error"); } catch (error) { assert.match(error.message, /failed: 100\//u, "ASan smoke must fail through a real failed test"); failed = true; }
    assert.ok(failed, "Intentional use-after-free did not fail under AddressSanitizer");
    const files = Object.fromEntries(smokeFiles.map(name => [name, hash(readFileSync(path.join(directory, name)))]));
    write(path.join(directory, "smoke.json"), { schema: 1, identity, files });
    verifySmoke(directory, identity);
  } finally { rmSync(temporary, { recursive: true, force: true }); }
}

const smokeFiles = ["smoke-clean.jsonl", "smoke-clean.log", "smoke-intentional_asan_error.jsonl", "smoke-intentional_asan_error.log"];
const sanitizerMarker = /ERROR: AddressSanitizer: heap-use-after-free/u;

export function verifySmoke(directory, identity) {
  const proof = read(path.join(directory, "smoke.json"));
  assert.equal(proof.schema, 1, "Unsupported ASan smoke proof");
  assert.deepEqual(proof.identity, identity, "Stale ASan smoke identity");
  assert.deepEqual(Object.keys(proof.files ?? {}).sort(), [...smokeFiles].sort(), "ASan smoke raw channels are missing");
  const raw = Object.fromEntries(smokeFiles.map(name => {
    const bytes = readFileSync(path.join(directory, name));
    assert.equal(hash(bytes), proof.files[name], "ASan smoke channel digest mismatch");
    return [name, bytes.toString("utf8")];
  }));
  for (const [name, outcome] of [["clean", "ok"], ["intentional_asan_error", "failed"]]) {
    const stdout = raw[`smoke-${name}.jsonl`];
    const events = stdout.split(/\r?\n/u).filter(Boolean).map(JSON.parse);
    assert.deepEqual(events.map(event => [event.type, event.event]), [["suite", "started"], ["test", "started"], ["test", outcome], ["suite", outcome]], "ASan smoke must execute exactly one clean/error test without retry or truncation");
    const [started, testStart, completed, finished] = events;
    assert.equal(started.nextest?.crate, "mesh-asan-smoke", "ASan smoke package mismatch");
    assert.equal(started.nextest?.kind, "lib", "ASan smoke must use the library harness");
    assert.ok(started.nextest?.test_binary, "ASan smoke binary is missing");
    assert.deepEqual(finished.nextest, started.nextest, "ASan smoke suite identity changed");
    const eventName = `${started.nextest.crate}::${started.nextest.test_binary}$${name}`;
    assert.equal(testStart.name, eventName, "ASan smoke start identity mismatch");
    assert.equal(completed.name, eventName, "ASan smoke outcome identity mismatch");
    assert.equal(finished.passed, outcome === "ok" ? 1 : 0, "ASan smoke passing count mismatch");
    assert.equal(finished.failed, outcome === "failed" ? 1 : 0, "ASan smoke failure count mismatch");
    assert.equal(finished.ignored, 0, "ASan smoke cannot ignore its test");
    if (outcome === "ok") {
      verifyExecution(stdout, [{ selected: true, eventName }]);
      assert.doesNotMatch(stdout + raw["smoke-clean.log"], /ERROR: AddressSanitizer/u, "Clean ASan smoke contained a sanitizer error");
    } else {
      // Nextest's failed-test stdout field includes both captured test channels.
      // Require the actual failing case's diagnosis, not an unrelated stderr line.
      assert.match(completed.stdout ?? "", sanitizerMarker, "ASan smoke lacks the actual failed-case sanitizer marker");
    }
  }
}

export function artifactName(identity, shard) {
  assert.match(identity.sourceSha, /^[a-f0-9]{40}$/u, "Invalid ASan artifact source");
  for (const value of [identity.runId, identity.runAttempt]) assert.match(value, /^[1-9]\d*$/u, "Invalid ASan artifact run/attempt");
  assert.ok(partitions.includes(shard), "Invalid ASan artifact shard");
  return `asan-${identity.sourceSha}-${identity.runId}-${identity.runAttempt}-shard-${shard}`;
}

export function collectAsan(root, identity) {
  const latest = new Map();
  for (const name of readdirSync(root)) {
    const match = /^asan-([a-f0-9]{40})-([1-9]\d*)-([1-9]\d*)-shard-([1-8])$/u.exec(name);
    assert.ok(match && match[1] === identity.sourceSha && match[2] === identity.runId && BigInt(match[3]) <= BigInt(identity.runAttempt), "Invalid ASan artifacts");
    const shard = Number(match[4]);
    const previous = latest.get(shard);
    if (!previous || BigInt(match[3]) > BigInt(previous.attempt)) latest.set(shard, { name, attempt: match[3] });
  }
  assert.deepEqual([...latest.keys()].sort(), partitions, "Missing ASan artifacts");
  const bundles = partitions.map(shard => {
    const { name, attempt } = latest.get(shard);
    const directory = path.join(root, name);
    const receiptIdentity = { ...identity, runAttempt: attempt };
    try { verifySmoke(directory, receiptIdentity); } catch (error) { throw new Error("Invalid ASan artifacts smoke", { cause: error }); }
    const receipt = read(path.join(directory, "receipt.json"));
    assert.equal(receipt.shard, shard, "ASan receipt differs from its artifact folder shard");
    assert.deepEqual(receipt.identity, receiptIdentity, "ASan artifacts source/run/toolchain/config identity mismatch");
    return { receipt: { ...receipt, identity }, full: read(path.join(directory, "full.json")), selected: read(path.join(directory, "selected.json")), execution: readFileSync(path.join(directory, "execution.jsonl"), "utf8") };
  });
  return verifyAsanUnion(bundles, identity);
}

async function main([mode, first, second, ...extra]) {
  assert.equal(extra.length, 0, "Unexpected ASan arguments");
  if (mode === "cohort" && !first) return cohort();
  const identity = await expectedIdentity();
  if (mode === "build" && first && !second) {
    assert.equal(identity.archive, null, "Producer cannot inherit another ASan archive");
    assert.ok(process.env.GITHUB_OUTPUT, "ASan producer requires GITHUB_OUTPUT");
    assert.equal(process.env.CARGO_BUILD_JOBS, "1", "ASan archive producer requires serial compilation");
    await verifyTools(identity);
    const diagnostics = `${path.resolve(first)}-diagnostics`;
    const archive = await observeBuild(diagnostics, () => produceArchive(path.resolve(first), { diagnostics, identity, cargoPrefix: [`+${identity.toolchain}`], afterBuild: async () => { await verifyTools(identity); assert.deepEqual(await expectedIdentity(), identity, "ASan source changed during compilation"); } }));
    appendFileSync(process.env.GITHUB_OUTPUT, `archive_sha256=${archive.sha256}\nmanifest_sha256=${archive.manifestSha256}\n`);
    return archive;
  }
  if (mode === "smoke" && first && !second) return smoke(path.resolve(first), identity);
  if (mode === "shard" && first && second) {
    await verifyTools(identity);
    verifySmoke(second, identity);
    const directory = path.resolve("tmp/asan-build");
    const env = { ...process.env, CARGO_NET_OFFLINE: "true" };
    const cargoPrefix = [`+${identity.toolchain}`];
    const reuse = await reuseArchive(directory, path.resolve(second), identity, { cargoPrefix, env });
    const result = await runPartition(Number(first), second, { ...reuse, identity, cargoPrefix, env, afterExecution: async () => { assert.deepEqual(await expectedIdentity(), identity, "ASan identity changed during execution"); await verifyArchive(directory, identity); } });
    assert.deepEqual(await expectedIdentity(), identity, "ASan identity changed during execution");
    return result;
  }
  if (mode === "verify" && first && !second) {
    assert.equal(process.env.MESH_ASAN_BUILD_RESULT, "success", "ASan archive producer must succeed");
    assert.ok(identity.archive, "ASan collector requires trusted archive digests");
    assert.equal(process.env.MESH_ASAN_SHARDS_RESULT, "success", "Every actual ASan shard must succeed");
    const root = path.resolve(first);
    const summary = collectAsan(root, identity);
    console.log(`ASan full union verified: ${summary.executedTests} passed, ${summary.ignoredTests} default ignored, ${summary.shards} exact-source partitions.`);
    return summary;
  }
  throw Error("Usage: asan.mjs cohort | build OUTPUT | smoke OUTPUT | shard INDEX OUTPUT | verify ARTIFACT_ROOT");
}
if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) main(process.argv.slice(2)).catch(error => { console.error(error.stack); process.exitCode = 1; });

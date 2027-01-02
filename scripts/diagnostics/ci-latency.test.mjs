import assert from "node:assert/strict";
import { readFileSync, readdirSync } from "node:fs";
import { readFile } from "node:fs/promises";
import test from "node:test";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { archiveProfile, versions } from "../ci/windows-coverage.mjs";
import { nextestProfileSection, replaceNextestProfileText } from "./test-fixtures/nextest.mjs";

// Also runs in cheap PR validation. Keep this owner limited to configuration
// assertions and test-inventory discovery; no suites, compilation or installs.

const read = name => readFileSync(new URL(`../../.github/workflows/${name}`, import.meta.url), "utf8");
const step = (source, name) => source.split(/^      - /m).find(value => value.startsWith(`name: ${name}\n`));
const macShards = archiveProfile("macos-remaining").partitions;

const workflowJob = (source, id) => source.split(`  ${id}:\n`)[1]?.split(/^  [a-z][\w-]*:\n/m)[0];

test("archive consumers override the checkout stable channel with the producer compiler", () => {
  for (const [file, name, output] of [
    ["linux-workspace-consumer.yml", "Execute the exact archive cohort", "inputs.rust_version"],
    ["ci.yml", "Execute validated macOS partition", "needs.macos-remaining-build.outputs.rustVersion"],
    ["windows-workspace.yml", "Run validated serial shard and export partial coverage", "inputs.rust"],
  ]) {
    const execution = step(read(file), name);
    assert.ok(execution.split("\n").includes("          RUSTUP_TOOLCHAIN: ${{ " + output + " }}"), file);
  }
});

test("nextest security minimum and every CI installer follow the version owner", () => {
  // GHSA-vc25-qg58-w57c: portable recording parsing is patched in 0.9.150.
  const minimum = [0, 9, 150];
  const current = versions.nextest.split(".").map(Number);
  assert.equal(current.length, minimum.length);
  assert(current.every(Number.isSafeInteger));
  const changed = current.findIndex((part, index) => part !== minimum[index]);
  assert(
    changed < 0 || current[changed] > minimum[changed],
    "nextest must include the recording parser security fix",
  );
  const config = readFileSync(
    new URL("../../.config/nextest.toml", import.meta.url),
    "utf8",
  );
  assert.equal(
    config.match(/^nextest-version = "([^"]+)"$/mu)?.[1],
    versions.nextest,
  );
  for (const file of ["ci.yml", "windows-build.yml", "windows-workspace.yml", "sanitizers.yml", "mutants.yml"]) {
    const source = read(file);
    const pins = [...source.matchAll(/cargo-nextest@([0-9.]+)/gu)].map(
      (match) => match[1],
    );
    assert(pins.length > 0, `${file} must install the owned nextest version`);
    assert(
      pins.every((pin) => pin === versions.nextest),
      `${file} nextest installer drift`,
    );
    const installers = source.split(/^      - /mu).filter((block) =>
      /uses: taiki-e\/install-action@/u.test(block) && /tool: .*cargo-nextest@/u.test(block));
    assert.equal(installers.length, pins.length, `${file} must retain managed prebuilt installers`);
    for (const installer of installers) {
      assert.match(installer, /uses: taiki-e\/install-action@v2\.90\.3\b/u,
        `${file} installer must support the owned tool version`);
      assert.match(installer, /^          fallback: none$/mu,
        `${file} must not compile host tools under test instrumentation`);
    }
  }
});

test("documentation scope retains every required matrix identity and guards expensive steps", () => {
  const required = {
    "ci.yml": ["checks", "checks-linux", "checks-macos"],
    "windows-build.yml": ["build"],
    "windows-workspace.yml": ["tests"],
    "check-health.yml": ["platform", "source"],
    "e2e-backend.yml": ["backend-platform"],
    "hidden-contacts-native.yml": ["native"],
    "sanitizers.yml": ["asan"],
    "e2e-ui.yml": ["coverage", "portable-evidence", "portable", "ui-gate"],
  };
  for (const [file, ids] of Object.entries(required)) {
    const workflow = read(file);
    assert.doesNotMatch(workflow, /paths-ignore:/u, `${file}: required workflows remain discoverable`);
    for (const id of ids) {
      const block = workflowJob(workflow, id);
      assert.ok(block, `${file}/${id}`);
      assert.match(block, /if: \$\{\{ !cancelled\(\)/u, `${file}/${id}: reject failed selection rather than disappear`);
      const steps = block.split(/^      - /m).slice(1);
      assert.match(steps[0], /uses: actions\/checkout@/u);
      assert.match(steps[0], /fetch-depth: 2/u);
      assert.match(steps[1], /id: scope/u);
      assert.match(steps[1], /uses: \.\/\.github\/actions\/ci-scope/u);
      assert.match(steps[1], /upstream_result:/u);
      assert.doesNotMatch(steps[1], /continue-on-error/u);
      for (const work of steps.slice(2)) {
        if (file === "windows-workspace.yml" && id === "tests" && work.startsWith("name: Accept verified Windows execution")) {
          for (const setup of steps.slice(0, 2)) assert.ok(setup.includes("if: ${{ inputs.verified_source == '' }}"));
          assert.ok(work.includes("if: ${{ inputs.verified_source != '' }}"));
          assert.ok(work.includes("VERIFIED: ${{ inputs.verified }}"));
          assert.doesNotMatch(work, /continue-on-error/u);
          continue;
        }
        const commonSource = file === "check-health.yml" && id === "source" && [
          "Install Rust", "Rust formatting", "Install source scanners",
          "Install pinned prebuilt workflow scanner", "Source and supply-chain policy",
        ].some(name => work.startsWith(`name: ${name}\n`));
        if (commonSource) {
          assert.match(work, /steps\.scope\.outputs\.profile == 'docs'/u, "source/security checks remain applicable to documentation");
          assert.doesNotMatch(work, /cargo (?:build|test|clippy)|npm run test|playwright/u);
          continue;
        }
        assert.match(work, /if: .*steps\.scope\.outputs\.full == '(?:true|false)'/u,
          `${file}/${id}: work after scope verification must explicitly select full or docs`);
      }
      if (/matrix\.os/u.test(block)) {
        assert.match(block, /runs-on: \$\{\{ .* == 'true' && (?:matrix\.runner|\(matrix\.runner \|\| matrix\.os\)|matrix\.os) \|\| 'ubuntu-latest' \}\}/u,
          `${file}/${id}: docs retain names without admitting native runners`);
      }
    }
  }
});

test("version-only gates verify release projections and update consumers before accepting scoped checks", () => {
  const linux = workflowJob(read("ci.yml"), "checks-linux");
  const version = step(linux, "Verify generated development version and release contracts");
  const report = step(linux, "Publish development version coverage");
  assert.doesNotMatch(step(linux, "Report scoped non-product changes through Codecov"), /version-only/u);
  assert.ok(version.includes("--experimental-test-coverage"));
  assert.ok(version.includes("--test-reporter=lcov --test-reporter-destination=version.lcov"));
  assert.ok(version.includes("SF:scripts/release/version.mjs"));
  assert.ok(report.includes("files: version.lcov"));
  assert.ok(report.includes("disable_search: true"));
  assert.doesNotMatch(report, /empty-upload|force:|dry_run:/u);
  const source = workflowJob(read("check-health.yml"), "source");
  const updates = step(source, "Test update display and restart for a development version change");
  const install = step(source, "Install documentation validator dependencies");
  const signer = step(source, "Verify updater signatures with the installed Tauri CLI");
  assert.match(install, /npm ci --prefix frontend/u);
  assert.ok(install.includes("if: steps.scope.outputs.full == 'false'\n"));
  assert.ok(source.indexOf(install) < source.indexOf(signer));
  assert.ok(signer.includes("node --test scripts/diagnostics/release-updater.test.mjs"));
  assert.doesNotMatch(linux, /release-updater/u);
  for (const block of [version, report, signer, updates, step(source, "Source and supply-chain policy")]) {
    assert.ok(block.includes("steps.scope.outputs.profile == 'version-only'"));
    assert.doesNotMatch(block, /continue-on-error/u);
  }
  assert.ok(linux.indexOf(version) < linux.indexOf(report));
  for (const name of ["version.mjs check", "cargo metadata --locked", "version-contract", "version-automation"]) {
    assert.ok(version.includes(name));
  }
  for (const name of ["UpdatePanel.test.ts", "updates.test.ts", "updateRestart.test.ts"]) assert.ok(updates.includes(name));
});

test("docs eligibility is recomputed locally and never fabricates provider or test evidence", () => {
  const selector = read("ci-scope.yml");
  assert.match(selector, /full: auto/u);
  const action = readFileSync(new URL("../../.github/actions/ci-scope/action.yml", import.meta.url), "utf8");
  assert.match(action, /scripts\/ci\/docs-scope\.mjs --expected-full "\$EXPECTED_FULL" --upstream-result "\$UPSTREAM_RESULT"/u);
  assert.match(action, /working-directory: \$\{\{ github.workspace \}\}/u);
  assert.doesNotMatch(action, /continue-on-error|checks: write|statuses: write|npm ci|rust-cache/u);
  const empty = step(read("ci.yml"), "Report scoped non-product changes through Codecov");
  assert.match(empty, /steps\.scope\.outputs\.full == 'false'/u);
  assert.match(empty, /run_command: empty-upload/u);
  assert.match(empty, /version: v11\.3\.2/u);
  assert.match(empty, /fail_ci_if_error: true/u);
  assert.doesNotMatch(empty, /force:|skip_validation:|handle_no_reports_found:|dry_run:|override_commit:/u);
  const source = workflowJob(read("check-health.yml"), "source");
  for (const command of ["node scripts/validation/standards.mjs", "node scripts/check-repository-hygiene.mjs", "typos"]) {
    assert.ok(source.includes(command), `documentation validation retains ${command}`);
  }
  assert.match(read("codeql.yml"), /language: \[rust, javascript-typescript, actions\]/u);
  assert.doesNotMatch(read("codeql.yml"), /docs-scope|ci-scope|paths-ignore/u);
});

test("Linux archives preserve the sole native cache writer and strict required aggregate", () => {
  const ci=read("ci.yml"), producer=workflowJob(ci,"checks"), aggregate=workflowJob(ci,"checks-linux"), staticQuality=workflowJob(ci,"linux-static-quality");
  assert.match(producer,/name: Linux native archive producer/u);
  assert.match(staticQuality, /save-if: false/u);
  assert.match(producer,/shared-key: workspace-checks-checks/u);
  assert.match(producer,/save-if: \$\{\{ github.ref == 'refs\/heads\/main' \}\}/u);
  for(const command of ["linux-workspace-cli.test.mjs","backend-coverage.test.mjs"]) assert.ok(producer.includes(command),command);
  assert.ok(producer.indexOf("linux-workspace-cli.test.mjs")<producer.indexOf("linux-workspace.sh produce"));
  for(const command of ["cargo clippy --workspace --all-targets -- -D warnings","cargo test --workspace --doc --locked"]) assert.ok(staticQuality.includes(command),command);
  assert.match(aggregate,/name: checks \(ubuntu-latest\)/u);
  assert.match(aggregate,/needs: \[scope, verified-workspace, dependencies, checks, linux-default-tests, linux-ignored-tests, linux-static-quality\]/u);
  assert.match(aggregate,/timeout-minutes: 15/u);assert.match(producer,/timeout-minutes: 90/u);
  const guard=step(aggregate,"Require every actual Linux lane before collection");
  assert.ok(guard); assert.ok(aggregate.indexOf("Require every actual Linux lane")<aggregate.indexOf("uses: actions/download-artifact@"));
  assert.match(step(aggregate,"Upload coverage to Codecov"),/files:.*linux-default-results-1\/coverage.lcov.*linux-default-results-2\/coverage.lcov.*backend-eval-results\/coverage.lcov/u);
  const upload=step(aggregate,"Upload coverage to Codecov");
  assert.ok(upload.includes("name: workspace-ubuntu-latest-"));assert.match(upload,/fail_ci_if_error: true/u);
  assert.match(upload,/if: \$\{\{ steps\.scope\.outputs\.full == 'true' && needs\.verified-workspace\.outputs\.linux_source == '' && \(!\(github\.event_name == 'pull_request' && github\.base_ref == 'dev' && github\.event\.pull_request\.user\.login == 'dependabot\[bot\]'\)\) \}\}/u);

  const consumer=read("linux-workspace-consumer.yml");
  assert.ok(producer.includes(`cargo-llvm-cov@${versions.llvmCov},cargo-nextest@${versions.nextest}`));
  const pwa = step(consumer, "Prepare Chromium and the packaged PWA Worker");
  assert.match(pwa, /if: \$\{\{ steps\.scope\.outputs\.full == 'true' && inputs\.kind == 'ignored' \}\}/u);
  assert.match(pwa, /npm run setup:wasm --prefix packages\/web-protocol/u);
  assert.match(pwa, /npm run build --prefix services\/public-post-office/u);
  assert.match(consumer, /ignored\) .*PWA_TEST_OFFICE_BUNDLE=1 bash scripts\/ci\/linux-workspace\.sh ignored/u);
  assert.doesNotMatch(consumer, /rust-cache|cargo (?:build|test|clippy)/u);
  assert.doesNotMatch(consumer.replace(pwa, ""), /npm ci|npm run build|cargo install|frontend\//u);
  assert.match(consumer,/timeout-minutes: 90/u);
  for(const text of ["needs.checks.outputs.rustVersion","linux-workspace-consumer.yml"]) assert.ok(ci.includes(text));
  for(const text of ["llvm-tools-preview","libwebkit2gtk-4.1-0","gdb","linux-crash-diagnostics.mjs setup","linux-crash-diagnostics.mjs selftest","linux-crash-diagnostics.mjs collect","runner-storage.mjs --measure"]) assert.ok(consumer.includes(text),text);
  assert.match(consumer,/backend-core-ubuntu-24.04-\$\{\{ github.run_attempt \}\}/u);
  assert.doesNotMatch(ci,/workspace-coverage.sh linux --defer-report|--test large_directory_enqueue/u);
});

test("Codecov action and downloaded CLI versions are pinned independently", () => {
  let uploads = 0;
  for (const file of ["ci.yml", "check-health.yml", "windows-workspace.yml", "e2e-ui.yml"]) {
    for (const block of read(file).split(/^      - /m).filter(value => /uses: codecov\/codecov-action@/u.test(value))) {
      assert.match(block, /uses: codecov\/codecov-action@303a32d7a59b442fa8d48b6a1cc6825c09c847a5/u);
      assert.match(block, /^          version: v11\.3\.2$/mu, file);
      assert.match(block, /^          fail_ci_if_error: true$/mu, file);
      uploads++;
    }
  }
  assert.equal(uploads, 10);
});

test("browser and native dependency installation use the same Linux-only preparation", async () => {
  const ui = await readFile(
    new URL("../../.github/workflows/e2e-ui.yml", import.meta.url),
    "utf8",
  );
  const native = await readFile(
    new URL(
      "../../.github/workflows/hidden-contacts-native.yml",
      import.meta.url,
    ),
    "utf8",
  );
  const shards = await readFile(
    new URL("../../.github/workflows/ui-shards.yml", import.meta.url),
    "utf8",
  );
  let installers = 0;
  for (const [name, workflow] of [
    ["UI caller", ui],
    ["reusable shards", shards],
  ]) {
    for (const section of workflow.split(/^  [a-z][\w-]*:\n/m).slice(1)) {
      const install = section.search(/playwright install --with-deps|ui-runner\.mjs --install-browser=/u);
      if (install === -1) continue;
      const fixedRunner = section.match(/^    runs-on: (.+)$/mu)?.[1].replace(/^['"]|['"]$/gu, "");
      if (/^(?:macos|windows)-/u.test(fixedRunner ?? "")) {
        assert.doesNotMatch(section, /name: Prepare Ubuntu archive source/u,
          `${name}: a fixed non-Linux browser runner must not prepare APT`);
        continue;
      }
      installers++;
      const preparations = section.split(
        /^      - name: Prepare Ubuntu archive source\n/m,
      );
      assert.equal(
        preparations.length,
        2,
        `${name}: every browser installer needs exactly one guarded preparation`,
      );
      const step = preparations[1].split(/^      - /m)[0];
      assert.match(step, /if: runner\.os == 'Linux'/);
      assert.match(
        step,
        /sudo --preserve-env=GITHUB_ACTIONS,RUNNER_ENVIRONMENT,RUNNER_OS/,
      );
      assert.match(step, /\.\.\/scripts\/ci\/ubuntu-apt-source\.mjs/);
      const prepare = section.indexOf("name: Prepare Ubuntu archive source");
      const setupNode = section.indexOf("uses: actions/setup-node@");
      assert.ok(
        setupNode >= 0 && prepare > setupNode,
        `${name}: establish Node before preparing APT`,
      );
      assert.ok(prepare < install, `${name}: prepare APT before the installer`);
    }
  }
  assert.ok(installers > 0, "browser dependency installers must be discovered");
  const nativePrepare = native.indexOf("name: Prepare Ubuntu archive source");
  const nativeDependencies = native.indexOf("name: Linux native webview dependencies");
  assert.ok(nativePrepare >= 0 && nativeDependencies >= 0 && nativePrepare < nativeDependencies);
  assert.match(
    native,
    /sudo --preserve-env=GITHUB_ACTIONS,RUNNER_ENVIRONMENT,RUNNER_OS.*scripts\/ci\/ubuntu-apt-source\.mjs/,
  );
  assert.match(native, /sudo apt-get update --error-on=any\n/);
  for (const name of ["ci.yml", "mutants.yml"]) {
    const workflow = await readFile(
      new URL(`../../.github/workflows/${name}`, import.meta.url),
      "utf8",
    );
    const prepare = workflow.indexOf("name: Prepare Ubuntu archive source");
    const setupNode = workflow.indexOf("uses: actions/setup-node@");
    const dependencies = workflow.indexOf("name: Install Tauri system dependencies");
    assert.ok(
      setupNode >= 0 && prepare > setupNode,
      `${name} must establish the pinned Node before preparing APT`,
    );
    assert.ok(
      dependencies >= 0 && prepare < dependencies,
      `${name} must prepare APT before Linux dependency installation`,
    );
    assert.match(
      workflow,
      /sudo --preserve-env=GITHUB_ACTIONS,RUNNER_ENVIRONMENT,RUNNER_OS.*scripts\/ci\/ubuntu-apt-source\.mjs/,
    );
    const updates = [...workflow.matchAll(/sudo apt-get update([^\n]*)/g)];
    assert.ok(updates.length > 0, name);
    for (const update of updates) assert.equal(
      update[1],
      name === "ci.yml" ? " -o Acquire::Retries=3 --error-on=any" : " --error-on=any",
      name,
    );
  }
  const consumer = await readFile(new URL("../../.github/workflows/linux-workspace-consumer.yml", import.meta.url), "utf8");
  assert.match(consumer, /sudo apt-get update -o Acquire::Retries=3 --error-on=any\n/);
});

test("only auxiliary diagnostic transport is optional; acceptance artifacts stay mandatory", () => {
  const optional = {
    "check-health.yml": ["health-diagnostics-"],
    "ci.yml": ["runner-storage-", "native-crash-linux-", "test-timing-", "macos-remaining-producer-log-"],
    "linux-workspace-consumer.yml": ["native-crash-linux-", "runner-storage-"],
    "sanitizers.yml": ["runner-storage-", "asan-build-diagnostics-"],
    "mutants.yml": ["runner-storage-"],
    "hidden-contacts-native.yml": ["runner-storage-"],
    "release.yml": ["runner-storage-"],
    "e2e-ui.yml": ["merged-ui-", "webkit-diagnostics-", "frontend-coverage-"],
    "ui-shards.yml": ["ui-failure-attachments-"],
    "fuzz.yml": ["fuzz-crashes"],
  };
  const seen = [];
  for (const file of readdirSync(new URL("../../.github/workflows/", import.meta.url)).filter(file => /\.ya?ml$/u.test(file))) {
    for (const block of read(file).split(/^      - /m).filter(block => /uses: actions\/upload-artifact@/u.test(block))) {
      const artifact = block.match(/^          name: (.+)$/mu)?.[1];
      assert.ok(artifact, `${file}: upload must declare its artifact role`);
      const prefix = optional[file]?.find(prefix => artifact.startsWith(prefix));
      if (artifact.startsWith("linux-idle-resources-")) {
        assert.match(block, /id: idle_artifact/);
        assert.match(block, /continue-on-error: true/);
        assert.match(block, /if-no-files-found: error/);
      }
      else if (file === "ci.yml" && artifact.startsWith("verified-linux-inventory-")) {
        assert.match(block, /id: inventory/u);
        assert.match(block, /if-no-files-found: error/u);
        assert.match(read(file), /linux_source: .*steps.inventory.outcome == 'success' && steps.rust_evidence.outputs.linux/u);
      }
      else if (file === "e2e-ui.yml" && artifact.startsWith("verified-browser-lcov-")) {
        assert.match(block, /id: stage/);
        assert.match(block, /continue-on-error: true/);
        assert.match(read(file), /steps.stage.outcome == 'success' && steps.stage.outputs.artifact-id && steps.desktop.outputs.linux_source/);
      }
      else if (prefix) assert.match(block, /^        continue-on-error: true$/mu, `${file}: ${artifact}`);
      else assert.doesNotMatch(block, /^        continue-on-error:/mu, `${file}: ${artifact} is mandatory`);
      if (prefix) seen.push(`${file}:${prefix}`);
    }
  }
  // A declared diagnostic role may appear in both a baseline and its workers.
  assert.deepEqual([...new Set(seen)].sort(), Object.entries(optional).flatMap(([file, prefixes]) => prefixes.map(prefix => `${file}:${prefix}`)).sort());
  const idle = step(read("ci.yml"), "Measure Linux headless idle resources");
  assert.match(idle, /python3 -B scripts\/evals\/resource_benchmark.py target\/debug\/mesh-talk-node/);
  assert.match(idle, /continue-on-error: true/);
  const producer = workflowJob(read("ci.yml"), "linux-static-quality");
  const collector = workflowJob(read("ci.yml"), "checks-linux");
  const resourceGate = step(collector, "Require Linux idle measurement and evidence");
  assert.ok(collector.indexOf("Collect exact Linux default and ignored execution") < collector.indexOf("Require Linux idle measurement and evidence"));
  for (const [metric, output, id] of [
    ["CALIBRATION", "idleCalibration", "idle_calibration"],
    ["MEASUREMENT", "idleMeasurement", "idle_resources"],
    ["ARTIFACT", "idleArtifact", "idle_artifact"],
  ]) {
    assert.ok(producer.includes(`${output}: \${{ steps.${id}.outcome }}`));
    assert.ok(resourceGate.includes(`${metric}: \${{ needs.linux-static-quality.outputs.${output} }}`));
    const values = { CALIBRATION: "success", MEASUREMENT: "success", ARTIFACT: "success" };
    for (const value of ["success", "failure", "cancelled", "skipped", ""]) {
      assert.equal(runGate("ci.yml", "Require Linux idle measurement and evidence", { ...values, [metric]: value }).status === 0, value === "success");
    }
  }
  const diagnostics = step(read("check-health.yml"), "Diagnostic and release gate regressions (all platforms)");
  assert.doesNotMatch(diagnostics, /continue-on-error/u);
  assert.match(diagnostics, /--result tmp\/health-diagnostics\.json/u);
  assert.doesNotMatch(step(read("ci.yml"), "Collect Linux native crash evidence and retire its storage"), /continue-on-error/u);
});

test("populated relay hour runs outside PR feedback and requires measured evidence", () => {
  const job = workflowJob(read("e2e-backend.yml"), "relay-idle-hour");
  assert.match(job, /if: github.event_name == 'schedule' \|\| github.event_name == 'workflow_dispatch'\n/u);
  assert.match(job, /--test post_office_offline offline_dm_delivered_via_post_office -- --exact --ignored/u);
  assert.match(job, /MESH_RELAY_IDLE_HOUR_REPORT: .*relay-idle-hour.json/u);
  assert.match(job, /if-no-files-found: error/u);
  assert.doesNotMatch(job, /continue-on-error/u);
});

test("real compiler contracts do not compete for the native job's Cargo cache", () => {
  for (const [workflow, name, expected] of [
    ["ci.yml", "Verify coverage accumulation with the actual tool", ["backend-coverage", "native-host-coverage", "rust-profile"]],
    ["windows-build.yml", "Validate archive and coverage contracts", ["windows-native-deps", "windows-coverage-cli"]],
  ]) {
    const caller = step(read(workflow), name);
    assert.ok(caller, `${workflow}: compiler contract step is missing`);
    assert.match(caller, /run: node --test --test-concurrency=1 /, `${workflow}: real compiler contracts share Cargo's package-cache lock`);
    for (const fixture of expected) assert.ok(caller.includes(`scripts/ci/${fixture}.test.mjs`), `${workflow}: missing ${fixture}`);
    assert.doesNotMatch(caller, /continue-on-error|\|\| true|&\s*$/m);
  }
});

test("platform-exclusive probes stay in their native producer rather than universal local selection", () => {
  const contracts = JSON.parse(readFileSync(new URL("../validation/validation.json", import.meta.url), "utf8")).contracts;
  const ci = contracts.find(contract => contract.id === "ci-verification");
  assert.ok(ci, "the CI decision owner must exist");
  assert.ok(!ci.node.includes("scripts/ci/windows-native-deps.test.mjs"));
  assert.match(step(read("windows-build.yml"), "Validate archive and coverage contracts"), /scripts\/ci\/windows-native-deps\.test\.mjs/u);
});

test("heavy hosted Linux builds reclaim only unused image SDKs before cache expansion", () => {
  const sources = [
    ["ci.yml", read("ci.yml")],
    ["hidden-contacts-native.yml", read("hidden-contacts-native.yml")],
    ...["baseline", "mutants"].map(id => [`mutants.yml/${id}`, workflowJob(read("mutants.yml"), id)]),
    ["sanitizers.yml", read("sanitizers.yml").split("  cohort:\n")[1].split("  shards:\n")[0]],
    ["release.yml", read("release.yml").split("  build-release:\n")[1].split("  verify-release:\n")[0]],
  ];
  for (const [file, source] of sources) {
    const preparation = step(source, "Prepare hosted Linux build storage");
    assert.ok(preparation, `${file}: missing disk preparation`);
    const fixedRunner = source.match(/^    runs-on: (.+)$/mu)?.[1];
    if (!/^ubuntu-/u.test(fixedRunner ?? "")) assert.match(preparation, /runner.os == 'Linux'/);
    assert.match(preparation, /sudo --preserve-env=GITHUB_ACTIONS,RUNNER_ENVIRONMENT,RUNNER_OS/);
    const conditional = ["ci.yml", "hidden-contacts-native.yml", "sanitizers.yml"].includes(file);
    assert.ok(preparation.includes(`scripts/ci/runner-storage.mjs ${conditional ? "--prepare-if-needed" : "--prepare"} |`), file);
    const index = source.indexOf("name: Prepare hosted Linux build storage");
    const cache = source.search(/uses: (?:Swatinem\/rust-cache|actions\/cache)@/);
    assert.ok(index >= 0 && cache > index, `${file}: restore must follow measured image reclamation`);
    assert.doesNotMatch(preparation, /cargo clean|rm -rf|hostedtoolcache|target\//);
    assert.match(preparation, /id: runner_storage/);
    assert.match(preparation, /tee "\$RUNNER_TEMP\/runner-storage\.json"/);
    const measurements = step(source, "Preserve runner storage measurements");
    assert.ok(measurements, `${file}: measurements must survive a later full-disk failure`);
    assert.match(measurements, /steps.runner_storage.outcome == 'success'/);
    assert.match(measurements, /name: runner-storage-/);
    assert.ok(source.indexOf("name: Preserve runner storage measurements") < cache);

  }
  for (const id of ["baseline", "mutants"]) {
    assert.match(workflowJob(read("mutants.yml"), id), /^    if: .*needs\.plan\.outputs\.selected != '0'/mu,
      `mutants.yml/${id}: the whole heavy job must reject an empty plan before setup`);
  }
  assert.doesNotMatch(read("ui-shards.yml"), /runner-storage\.mjs/, "browser-only shards do not need native build reclamation");
});

test("verification Rust caches restore on PRs and publish reusable main caches", () => {
  for (const file of ["ci.yml", "windows-build.yml", "e2e-backend.yml", "hidden-contacts-native.yml", "sanitizers.yml", "mutants.yml"]) {
    const cache = read(file).split(/^      - /m).find(value => value.includes("uses: Swatinem/rust-cache@v2"));
    assert.ok(cache, file);
    assert.match(cache, /save-if: \$\{\{ github.ref == 'refs\/heads\/main' \}\}/, file);
    assert.doesNotMatch(cache, /^        if:.*github.ref/m, "PRs still restore compatible caches");
  }
});

test("portable diagnostics declare the Rust toolchain needed by their real Cargo fixture", () => {
  const platform = read("check-health.yml").split("  platform:\n")[1].split("  source:\n")[0];
  const toolchain = platform.indexOf("uses: dtolnay/rust-toolchain@stable");
  assert.ok(toolchain >= 0 && toolchain < platform.indexOf("node --test --test-reporter=spec"));
});

test("portable validation runs beside native compilation and unit coverage stays in UI lane", () => {
  const ci = read("ci.yml");
  const ui = read("e2e-ui.yml");
  const health = read("check-health.yml");
  for (const command of ["node --test --test-reporter=spec", "python3 -m unittest discover", "node --test tools/help/*.test.mjs"]) {
    assert.ok(health.includes(command), `Health must retain ${command}`);
    assert.ok(!ci.includes(command), `native compilation must not wait for ${command}`);
  }
  assert.ok(ui.includes("name: Frontend unit tests and coverage"));
  assert.ok(ui.includes("run: npm run test:coverage"));
  assert.ok(!health.includes("run: npm run test:coverage"));
  assert.match(ci.split("  checks:\n")[1], /timeout-minutes: 90/);
  assert.match(ui, /name: Upload frontend coverage/);
  assert.match(ui, /files: frontend\/coverage\/lcov.info/);
});

test("one complete Linux frontend unit cohort owns coverage without duplicate OS execution", () => {
  const ui = read("e2e-ui.yml");
  const lane = workflowJob(ui, "unit-coverage");
  const coverage = step(lane, "Frontend unit tests and coverage");
  assert.ok(coverage, "the complete unit coverage cohort must exist");
  assert.equal(ui.split(/^      - /m).filter(value => value.startsWith("name: Frontend unit tests")).length, 1);
  assert.match(lane, /runs-on: ubuntu-24\.04/);
  assert.match(coverage, /^        if: \$\{\{ steps\.scope\.outputs\.full == 'true' \}\}$/m);
  assert.match(coverage, /^        run: npm run test:coverage$/m);
  assert.doesNotMatch(coverage, /continue-on-error|timeout|--exclude|--testNamePattern/);
  const { scripts } = JSON.parse(readFileSync(new URL("../../frontend/package.json", import.meta.url), "utf8"));
  assert.equal(scripts.test, "vitest run");
  assert.equal(scripts["test:coverage"], `${scripts.test} --coverage`);
  assert.match(step(lane, "Seal browser unit line map from this run"), /^        if: \$\{\{ steps\.scope\.outputs\.full == 'true' \}\}$/m);
});

test("CI caches the workspace output and retains native lint and build coverage", () => {
  const ci = read("ci.yml");
  assert.match(ci, /workspaces: ['"]?\. -> target/);
  assert.match(workflowJob(ci, "linux-static-quality"), /if: \$\{\{ !cancelled\(\) && needs\.scope\.result == 'success' && needs\.scope\.outputs\.full == 'true' \}\}/u);
  assert.match(step(ci, "Clippy"), /if: \$\{\{ steps\.scope\.outputs\.full == 'true' && needs\.verified-workspace\.outputs\.linux_source == '' \}\}/u);
});

test("health owns fast checks without repeating Rust or browser suites", () => {
  const health = read("check-health.yml");
  assert.doesNotMatch(health, /bash scripts\/check-health\.sh|cargo (?:build|clippy|test)|npx playwright|src-tauri\/target|npm run test:coverage/);
  for (const command of ["npm run format:check", "npm run lint", "npm run typecheck", "npm run audit:ci", "cargo fmt --all -- --check", "cargo deny check", "cargo machete", "shellcheck", "actionlint", "typos"]) assert.ok(health.includes(command), command);
  assert.match(health, /matrix:\n        include:\n          - os: ubuntu-latest\n            lane: portable-a/);
  const ci = read("ci.yml");
  assert.match(step(health, "Build retention safeguards (all platforms)"), /python3 -m unittest discover -s scripts -p test_build_retention.py -v/);
  for (const command of ["npm run lint", "cargo fmt", "cargo deny", "cargo machete", "shellcheck", "actionlint", "crate-ci/typos"]) assert.ok(!ci.includes(command), `duplicate ${command}`);
});

test("full browser coverage keeps Linux shards bounded", () => {
  const ui = read("e2e-ui.yml");
  const shardWorkflow = read("ui-shards.yml");
  assert.match(step(shardWorkflow, "Install dependencies"), /timeout-minutes: 5\s+run: npm ci --no-audit --no-fund --prefer-offline/u);
  assert.match(read("check-health.yml"), /run: npm run audit:ci/u);
  const baseline = shardWorkflow.split("  e2e:\n")[1].split(/^  [a-z][\w-]*:\n/m)[0];
  assert.match(ui, /operating_systems: '\["ubuntu-24.04"\]'/);
  assert.doesNotMatch(ui, /desktop-windows:/);
  assert.match(baseline, /os: \$\{\{ fromJSON\(inputs.operating_systems\) \}\}/);
  assert.match(baseline, /shard: \$\{\{ fromJSON\(inputs.shards\) \}\}/);
  assert.match(baseline, /fail-fast: false/);
  assert.match(step(shardWorkflow, "Run UI E2E"), /--workers=1 --retries=0 --shard=\$\{\{ matrix.shard \}\}\/\$\{\{ inputs.shard_total \}\}/);
  assert.match(shardWorkflow, /default: '\[1,2,3,4,5,6,7,8\]'/);
  assert.match(shardWorkflow, /default: 8\n        description: Full-suite partition count/u);
  assert.match(shardWorkflow, /max-parallel: \$\{\{ inputs.max_parallel \}\}/);
  assert.match(baseline, /name: playwright-ui-\$\{\{ matrix.os \}\}-\$\{\{ matrix.shard \}\}-\$\{\{ github.run_attempt \}\}/);
  assert.match(baseline, /if-no-files-found: error/);
  assert.doesNotMatch(baseline, /test:coverage|codecov/);
});

test("the stable UI gate requires coverage merged from all Linux shards", () => {
  const ui = read("e2e-ui.yml");
  const coverage = ui.split("  coverage:\n")[1]?.split("  packs:\n")[0];
  assert.ok(coverage);
  assert.match(coverage, /needs: \[linux, unit-coverage, scope\]/);
  assert.match(coverage, /actions\/download-artifact@/);
  assert.match(coverage, /collect-ui-coverage.mjs/);
  assert.match(coverage, /SOURCE_SHARDS: \$\{\{ vars\.UI_LINUX_SHARD_TOTAL != '' && vars\.UI_LINUX_SHARD_TOTAL \|\| '5' \}\}/);
  assert.match(coverage, /merge-e2e-coverage.mjs/);
  assert.match(ui, /needs: \[linux, coverage, packs, portable-evidence, portable, chromium-extended, firefox-extended, health, scope\]/);
  assert.match(ui, /COVERAGE: \$\{\{ needs.coverage.result \}\}/);
  assert.match(ui, /test "\$COVERAGE" = success/);
});

function runGate(file, name, env) {
  const gate = step(read(file), name);
  assert.ok(gate, `Missing gate: ${name}`);
  return runStep(gate, env);
}

function runStep(gate, env) {
  const script = gate.split("        run: |\n")[1].split(/\n(?=\S| {1,9}\S)/u)[0].replace(/^          /gm, "");
  return spawnSync("bash", ["-e", "-c", script], { encoding: "utf8", env: { ...process.env, ...env } });
}

test("Windows receipts require approved main evidence and leave room for other workflows", () => {
  const workflow = read("windows-workspace.yml");
  const build = workflowJob(read("windows-build.yml"), "build");
  const tests = workflowJob(workflow, "tests");
  const name = "Accept verified Windows execution and main coverage publication";
  assert.ok(tests.includes("max-parallel: ${{ inputs.verified_source != '' && 4 || inputs.max_parallel }}"));
  assert.ok(build.includes("verified: ${{ steps.accept.outputs.verified }}"));
  assert.ok(step(build, name).includes("steps.scope.outputs.full == 'true' && inputs.verified_source != ''"));
  const env = { VERIFIED: "true", GITHUB_EVENT_NAME: "push", GITHUB_REF: "refs/heads/main", GITHUB_STEP_SUMMARY: "/dev/null", GITHUB_OUTPUT: "/dev/null" };
  for (const job of [build, tests]) {
    const gate = step(job, name);
    assert.equal(runStep(gate, env).status, 0);
    for (const invalid of [{ GITHUB_EVENT_NAME: "pull_request" }, { GITHUB_REF: "refs/heads/dev" }]) {
      assert.notEqual(runStep(gate, { ...env, ...invalid }).status, 0);
    }
  }
  for (const VERIFIED of ["", "false"]) assert.notEqual(runStep(step(tests, name), { ...env, VERIFIED }).status, 0);
});

test("direct checks replace redundant runner-backed summary gates", () => {
  assert.match(workflowJob(read("ci.yml"), "verify"), /github\.base_ref == 'dev'/u);
  assert.doesNotMatch(read("check-health.yml"), /^  check:/m);
  assert.doesNotMatch(read("e2e-backend.yml"), /^  backend-e2e:/m);
  assert.doesNotMatch(read("hidden-contacts-native.yml"), /^  multicast-capability:/m);
  assert.ok(step(read("hidden-contacts-native.yml"), "Diagnose multicast on the actual native test runner"));
});

test("the final UI gate rejects failed, cancelled or missing required jobs", () => {
  const env = { LINUX: "success", COVERAGE: "success", PACKS: "success", CHROMIUM: "success", PORTABLE: "success", EXTENDED_CHROMIUM: "skipped", FIREFOX: "success", EXTENDED: "false" };
  assert.equal(runGate("e2e-ui.yml", "Require complete selected UI matrices", env).status, 0);
  for (const job of ["LINUX", "COVERAGE", "PACKS", "CHROMIUM", "PORTABLE", "FIREFOX"]) {
    for (const result of ["failure", "cancelled", "skipped", "", "unknown"]) assert.notEqual(runGate("e2e-ui.yml", "Require complete selected UI matrices", { ...env, [job]: result }).status, 0, `${job}=${result}`);
  }
  assert.notEqual(runGate("e2e-ui.yml", "Require complete selected UI matrices", { ...env, EXTENDED: "true" }).status, 0);
  assert.equal(runGate("e2e-ui.yml", "Require complete selected UI matrices", { ...env, EXTENDED: "true", EXTENDED_CHROMIUM: "success", FIREFOX: "success" }).status, 0);
});

test("the protected Full Linux UI regression name remains a fail-closed check", () => {
  const coverage = read("e2e-ui.yml").split("  coverage:\n")[1]?.split("  reports:\n")[0];
  assert.match(coverage, /name: Full Linux UI regression/);
  assert.ok(coverage.includes("if: ${{ !cancelled() && !(github.event_name == 'pull_request' && github.base_ref == 'main' && github.event.pull_request.draft) }}"));
  for (const result of ["success", "failure", "cancelled", "skipped"]) {
    assert.equal(runGate("e2e-ui.yml", "Require all browser shards", { BASELINE: result, UNIT_COVERAGE: "success" }).status === 0, result === "success");
  }
});


test("UI coverage consumers share unit coverage from the dedicated UI lane", () => {
  const ui = read("e2e-ui.yml"), health = read("check-health.yml");
  assert.equal((ui.match(/run: npm run test:coverage/g) || []).length, 1);
  assert.match(ui, /uses: \.\/\.github\/workflows\/check-health\.yml/);
  assert.doesNotMatch(health, /unit-coverage-artifact\.mjs seal/);
  assert.match(workflowJob(ui, "unit-coverage"), /unit-coverage-artifact\.mjs seal/);
  assert.match(workflowJob(ui, "unit-coverage"), /name: ui-unit-coverage-\$\{\{ github.sha \}\}-\$\{\{ github.run_id \}\}-\$\{\{ github.run_attempt \}\}/);
  for (const job of ["coverage"]) {
    const consumer = ui.split(`  ${job}:\n`)[1].split(/^  [a-z][\w-]*:\n/m)[0];
    assert.match(consumer, /needs:.*unit-coverage/);
    assert.match(consumer, /unit-coverage-artifact.mjs restore/);
    assert.match(consumer, /actions\/download-artifact@/);
    assert.doesNotMatch(consumer, /run-id:|github-token:/);
  }
});

test("full Chromium execution owns portable evidence while unique engines remain", () => {
  const ui = read("e2e-ui.yml");
  const portable = ui.split("  portable:\n")[1].split("  chromium-extended:\n")[0];
  assert.doesNotMatch(portable, /browser: chromium/);
  assert.match(portable, /name: WebKit portable evidence/);
  assert.match(portable, /needs: \[portable-shards, scope\]/);
  assert.match(ui, /name: Chromium portable evidence/);
  assert.match(read("ui-shards.yml"), /chromium-evidence.mjs extract/);
  assert.match(ui, /chromium-evidence.mjs collect/);
  assert.match(step(read("ui-shards.yml"), "Run UI E2E"), /--reporter=list,blob,json/);
  const reports = ui.split("  reports:\n")[1].split("  packs:\n")[0];
  assert.doesNotMatch(reports, /matrix:/);
  assert.ok(reports.includes("if: ${{ !cancelled() && !(github.event_name == 'pull_request' && github.base_ref == 'main' && github.event.pull_request.draft) && needs.scope.outputs.full == 'true' && (github.event_name != 'push' || github.ref != 'refs/heads/main') }}"),
    "failed full-scope producers must still permit diagnostic report rendering");
  assert.match(reports, /chromium-evidence.mjs render-artifacts/);
  assert.match(ui, /chromium-extended:/);
  assert.match(ui, /firefox-extended:/);
});

test("CI runs release workflow diagnostics only through the shared glob", () => {
  const ci = read("check-health.yml");
  assert.match(ci, /find scripts\/diagnostics -maxdepth 1 -name '\*\.test\.mjs'/);
  assert.ok(ci.includes("grep -q '\\.github/workflows/'"));
  assert.doesNotMatch(ci, /node --test scripts\/diagnostics\/release-workflow.test.mjs/);
});

test("Windows rejects a cancelled scope before requesting native runners or starting shards", () => {
  const caller = workflowJob(read("ci.yml"), "windows");
  const workflow = read("windows-workspace.yml");
  const build = workflowJob(read("windows-build.yml"), "build");
  const tests = workflowJob(workflow, "tests");
  assert.ok(caller.includes("upstream_result: ${{ needs.frontend.result == 'success' && needs.scope.result || 'failure' }}"));
  assert.match(workflow, /upstream_result:\n        type: string\n        required: true/u);
  assert.equal(build.match(/^    if: (.+)$/mu)?.[1], "${{ !cancelled() }}");
  assert.equal(tests.match(/^    if: (.+)$/mu)?.[1], "${{ !cancelled() }}");
  for (const job of [build, tests]) {
    assert.equal(job.match(/^    runs-on: (.+)$/mu)?.[1],
      "${{ inputs.upstream_result == 'success' && inputs.full != 'false' && inputs.full != 'windows-web' && inputs.verified_source == '' && 'windows-latest' || 'ubuntu-latest' }}");
    assert.ok(job.includes("upstream_result: ${{ inputs.upstream_result || 'failure' }}"));
    assert.doesNotMatch(job, /continue-on-error: true/u);
  }
});

test("Windows builds once then requires eight complete serial archive partitions", () => {
  assert.match(workflowJob(read("ci.yml"), "checks-linux"), /name: checks \(ubuntu-latest\)/);
  assert.match(read("ci.yml"), /uses: \.\/\.github\/workflows\/windows-workspace\.yml/);
  const windows = read("windows-workspace.yml");
  assert.match(workflowJob(read("ci.yml"), "windows"), /needs: .*windows-build/u);
  assert.match(windows, /shard: \[3, 8, 5, 1, 4, 6, 2, 7\]/);
  assert.doesNotMatch(workflowJob(windows, "tests"), /uses: actions\/setup-node@/u);
  assert.match(readFileSync(new URL("../../.github/actions/ci-scope/action.yml", import.meta.url), "utf8"), /uses: actions\/setup-node@[\s\S]*node-version: '22'/u);
  assert.match(windows, /name: Windows workspace tests \(\$\{\{ matrix.shard \}\}\/8\)/);
  assert.match(windows, /ref: \$\{\{ github.sha \}\}/);
  assert.match(windows, /toolchain: \$\{\{ inputs.rust \}\}/);
  assert.match(windows, /RUST_TEST_THREADS: '1'/);
  assert.ok(windows.includes(`cargo-nextest@${versions.nextest},cargo-llvm-cov@${versions.llvmCov}`));
  assert.match(windows, /if-no-files-found: error/);
  assert.doesNotMatch(windows.split("  tests:\n")[1], /Swatinem\/rust-cache|cargo build|npm ci/);
});

test("optional pack job retains unique dist checks without repeating baseline browsers", () => {
  const ui = read("e2e-ui.yml");
  const packs = ui.split("  packs:\n")[1].split("  portable-shards:\n")[0];
  assert.match(packs, /name: Optional pack UI and asset check/);
  assert.match(packs, /npm run build && node .*check-variant-assets.mjs/);
  assert.match(packs, /npm run check:build-syntax/);
  assert.match(packs, /needs: \[scope, health, unit-coverage\]/);
  assert.doesNotMatch(packs.replaceAll("unit-coverage", ""), /playwright install|playwright test|coverage|codecov|download-artifact/);
});


test("ASan protocol fixture has one authoritative producer before compilation", () => {
  const sanitizer = read("sanitizers.yml");
  assert.equal((sanitizer.match(/node --test scripts\/ci\/asan-cli.test.mjs/g) ?? []).length, 1);
  assert.doesNotMatch(read("ci.yml"), /node --test[^\n]*asan-cli.test.mjs/);
  assert.ok(sanitizer.indexOf("asan-cli.test.mjs") < sanitizer.indexOf("asan.mjs build"));
});


test("removed pack browser selection remains entirely in the authoritative full Chromium inventory", () => {
  const cli = fileURLToPath(new URL("../../frontend/node_modules/@playwright/test/cli.js", import.meta.url));
  function list(args) {
    const result = spawnSync(process.execPath, [cli, "test", ...args, "--list", "--reporter=json"], { cwd: new URL("../../frontend/", import.meta.url), encoding: "utf8" });
    assert.equal(result.status, 0, result.stderr);
    const paths = [];
    function visit(suite) {
      for (const spec of suite.specs ?? []) for (const item of spec.tests) {
        if (args.length) assert.equal(item.expectedStatus, "passed");
        paths.push(JSON.stringify([spec.file, spec.title, item.projectName]));
      }
      for (const child of suite.suites ?? []) visit(child);
    }
    visit(JSON.parse(result.stdout));
    return paths;
  }
  const baseline = list([]);
  const removed = list(["e2e/stickers.spec.ts", "e2e/packs-empty.spec.ts", "--grep", "starts without"]);
  assert.equal(removed.length, 2);
  for (const path of removed) assert.equal(baseline.filter(candidate => candidate === path).length, 1);
});

test("historical incident rigs are manual while required native acceptance remains automatic", () => {
  for (const file of ["linux-renderer-diagnostics.yml", "linux-tray-diagnostics.yml", "native-window-diagnostics.yml", "windows-network-diagnostics.yml"]) {
    const source = read(file);
    assert.match(source, /workflow_dispatch:/);
    assert.doesNotMatch(source, /^  (?:push|pull_request|schedule):/m);
  }
  const backend = read("e2e-backend.yml");
  assert.match(backend, /pull_request:/);
  assert.match(backend, /uses: \.\/\.github\/workflows\/hidden-contacts-native\.yml/);
});

test("Windows producer validates native Perl before every Cargo build boundary", () => {
  const producer = read("windows-build.yml");
  const bootstrap = producer.indexOf("node scripts/ci/windows-native-deps.mjs");
  assert.ok(
    bootstrap >= 0,
    "vendored OpenSSL must not inherit bare Git/MSYS perl",
  );
  for (const boundary of [
    "scripts/ci/windows-coverage-cli.test.mjs",
    "windows-coverage.mjs produce",
    "cargo llvm-cov show-env",
  ]) {
    assert.ok(bootstrap < producer.indexOf(boundary), boundary);
  }
  assert.doesNotMatch(
    producer,
    /OPENSSL_NO_VENDOR:\s*['"]?1|continue-on-error:\s*true/u,
  );
});

test("actual native Perl acceptance runs in the serial Windows producer after bootstrap", () => {
  const producer = read("windows-build.yml");
  const contract = producer.split(/^      - /m).find((step) =>
    step.startsWith("name: Validate archive and coverage contracts\n"),
  );
  assert.ok(contract);
  assert.match(contract, /run: node --test --test-concurrency=1 /u);
  assert.ok(contract.includes("scripts/ci/windows-native-deps.test.mjs"));
  assert.ok(
    producer.indexOf("node scripts/ci/windows-native-deps.mjs") <
      producer.indexOf("scripts/ci/windows-native-deps.test.mjs"),
  );
  const scopeGuard = /^        if: \$\{\{ steps\.scope\.outputs\.full == 'true' && inputs\.verified_source == '' \}\}\n/mu;
  assert.match(contract, scopeGuard);
  assert.doesNotMatch(contract.replace(scopeGuard, ""), /continue-on-error|\|\| true|\n\s*if:/u);
});

test("ordinary process hang policy preserves heavy-case margin and dedicated exceptions", () => {
  const config = readFileSync(
    new URL("../../.config/nextest.toml", import.meta.url),
    "utf8",
  );
  const section = nextestProfileSection(config, "default");
  assert(section, "ordinary profile must explicitly bound stuck processes");
  const policy = section.match(
    /slow-timeout = \{ period = "(\d+)s", terminate-after = (\d+), grace-period = "5s" \}/u,
  );
  assert(policy, "ordinary process watchdog must fail and terminate");
  assert.equal(Number(policy[1]), 60);
  assert.equal(Number(policy[2]), 15);
  assert.equal(Number(policy[1]) * Number(policy[2]), 900);
  assert.match(config, /heavy.*400s/u);
  assert.match(
    config,
    /period = "15s", terminate-after = 4, grace-period = "5s"/u,
  );
  assert.match(
    config,
    /period = "30s", terminate-after = 10, grace-period = "5s"/u,
  );

  assert.doesNotMatch(config, /on-timeout\s*=\s*"pass"/u);
});

const reservationPlatforms = {
  Linux: 'cfg(target_os = "linux")',
  macOS: 'cfg(target_os = "macos")',
  "Linux and macOS": 'cfg(any(target_os = "linux", target_os = "macos"))',
};

for (const [pkg, name, hosts = "Linux"] of [
  ["mesh-talk-core", "node::account_group::tests::selected_source_control_latency::selected_source_receipt_overtakes_another_siblings_held_control_over_noise"],
  ["mesh-talk-core", "node::account_group::tests::messages::reference_member_sends_over_noise_without_public_membership_or_optional_history", "Linux and macOS"],
  ["mesh-talk-core", "node::account_group::tests::messages::failed_private_send_copy_retries_the_same_source_frame_before_terminal_adoption", "macOS"],
  ["mesh-talk-core", "node::account_group::tests::optional_custody_latency::external_custody_reaches_sibling_while_authenticated_history_is_held", "macOS"],
  ["mesh-talk-core", "node::account_group::tests::selected_same_source_control_latency::same_source_cold_preparation_replaces_a_retired_partial_candidate"],
  ["mesh-talk-core", "node::account_group::tests::selected_same_source_control_latency::selected_source_lower_key_receipt_preserves_both_partial_control_comparisons"],
  ["mesh-talk", "contact_policy::native_mesh_tests::registered_hide_keeps_real_multi_device_delivery_and_restart_history"],
  ["mesh-talk-core", "node::account_group::tests::files::retired_file_copy_cannot_publish_a_prepared_managed_cache"],
  ["mesh-talk-core", "node::account_group::tests::files::concurrent_signed_public_chunk_cannot_corrupt_a_same_account_file_result"],
  ["mesh-talk-core", "node::channels::account_self_control::tests::reference_modern_decline_uses_noise_and_keeps_left_without_acceptance_or_archive"],
  ["mesh-talk-core", "node::account_group::tests::legacy_leave_reference::reference_only_legacy_account_leave_uses_original_source_over_noise_with_history_off"],
  ["mesh-talk-core", "node::account_group::tests::simple_controls::legacy_reference_owner_policy_and_dissolve_commit_real_source_effects_over_noise", "Linux and macOS"],
  ["mesh-talk-core", "node::account_group::tests::simple_controls::modern_reference_owner_policy_and_dissolve_commit_real_source_effects_over_noise"],
  ["mesh-talk-core", "node::account_documents::tests::group_inventory_publication_progresses_while_unrelated_peer_sync_is_held"],
  ["mesh-talk-core", "node::account_sync::selection_tests::account_wake_requires_fresh_inventory_despite_received_owner_access", "Linux and macOS"],
]) {
  test(`Reserve four slots on ${hosts} without changing deadlines for ${name}`, () => {
    const config = readFileSync(new URL("../../.config/nextest.toml", import.meta.url), "utf8");
    const overrides = config.split("[[profile.default.overrides]]").slice(1)
      .map(section => section.split(/^\[/mu)[0])
      .filter(section => section.includes(name));
    assert.equal(overrides.length, 1);
    const [entry] = overrides;
    // Compare complete settings because the private-copy test name contains "retries".
    const settings = entry.split(/\r?\n/u).map(line => line.trim())
      .filter(line => line && !line.startsWith("#"));
    assert.deepEqual(settings.sort(), [
      `filter = 'package(=${pkg}) & test(=${name})'`,
      `platform = '${reservationPlatforms[hosts]}'`,
      "priority = 100",
      "threads-required = 4",
    ]);
  });
}

test("Nextest fixture acceleration changes only its owned profile", () => {
  const policy = 'slow-timeout = { period = "60s", terminate-after = 15, grace-period = "5s" }';
  for (const newline of ["\n", "\r\n"]) {
    const config = ['[profile.default]', policy, '[[profile.default.overrides]]', 'priority = 100', '[profile.mutants]', policy, 'test-threads = 4', ''].join(newline);
    const accelerated = replaceNextestProfileText(config, "default", policy, policy.replace('"60s"', '"100ms"'));
    assert.match(nextestProfileSection(accelerated, "default"), /period = "100ms"/u);
    assert.equal(nextestProfileSection(accelerated, "mutants"), nextestProfileSection(config, "mutants"));
    assert.equal(accelerated.slice(accelerated.indexOf('[[profile.default.overrides]]')), config.slice(config.indexOf('[[profile.default.overrides]]')));
    assert.throws(() => replaceNextestProfileText(config, "absent", policy, ""), /expected one Nextest profile/u);
    assert.throws(() => replaceNextestProfileText(config, "default", "absent policy", ""), /expected one replacement/u);
  }
});


test("frontend audits share the lockfile-installed tool and policy", () => {
  const frontend = name => JSON.parse(readFileSync(new URL(`../../frontend/${name}`, import.meta.url), "utf8"));
  const manifest = frontend("package.json"), lock = frontend("package-lock.json");
  assert.equal(manifest.devDependencies["audit-ci"], "7.1.0");
  assert.equal(lock.packages[""].devDependencies["audit-ci"], manifest.devDependencies["audit-ci"]);
  const tool = lock.packages["node_modules/audit-ci"];
  assert.equal(tool.version, manifest.devDependencies["audit-ci"]);
  assert.equal(tool.integrity, "sha512-PjjEejlST57S/aDbeWLic0glJ8CNl/ekY3kfGFPMrPkmuaYaDKcMH0F9x9yS9Vp6URhuefSCubl/G0Y2r6oP0g==");
  assert.equal(manifest.scripts["audit:ci"], "audit-ci --config audit-ci.json");
  const audit = step(read("check-health.yml"), "Audit frontend dependencies");
  assert.match(audit, /working-directory: frontend\n        run: npm run audit:ci\n/u);
  const local = readFileSync(new URL("../check-health.sh", import.meta.url), "utf8");
  assert.match(local, /if ! npm run audit:ci --prefix frontend; then/u);
  for (const source of [audit, local]) assert.doesNotMatch(source, /npx[^\n]*audit-ci|npm (?:exec|install)[^\n]*audit-ci/u);
  assert.deepEqual(frontend("audit-ci.json"), {
    "$schema": "https://github.com/IBM/audit-ci/raw/main/docs/schema.json",
    high: true,
    allowlist: [],
    "report-type": "summary",
  });
});


test("macOS archives start independently and retain the complete native Host owner", () => {
  const ci = read("ci.yml");
  const linux = workflowJob(ci, "checks");
  const native = workflowJob(ci, "macos-native");
  const producer = workflowJob(ci, "macos-remaining-build");
  const consumers = workflowJob(ci, "macos-remaining-tests");
  const collector = workflowJob(ci, "checks-macos");
  assert.match(linux, /^    needs: \[scope, verified-workspace, frontend\]$/mu);
  assert.match(native, /^    needs: \[scope, frontend, verified-workspace, checks\]$/mu);
  assert.match(producer, /^    needs: \[scope\]$/mu);
  assert.match(linux, /name: Linux native archive producer/u);
  assert.doesNotMatch(linux, /matrix:|needs:.*macos/u);
  assert.match(native, /runs-on: macos-latest/u);
  assert.match(native, /needs\.scope\.outputs\.full == 'true'/u);
  for (const command of ["cargo check --workspace --locked", "Restore workspace frontend"]) assert.ok(native.includes(command), command);
  assert.doesNotMatch(native, /cargo test --workspace --doc/u);
  for (const excluded of ["cargo clippy --workspace --all-targets -- -D warnings", "npm run check:build-syntax"]) assert.ok(!native.includes(excluded), excluded);
  assert.match(native, /workspace-coverage\.sh macos-host\n/u);
  assert.doesNotMatch(native, /workspace-coverage\.sh macos\n/u);
  const fixture = step(native, "Verify coverage accumulation with the actual tool");
  assert.doesNotMatch(fixture, /linux-crash-diagnostics/u);
  assert.match(step(linux, "Verify coverage accumulation with the actual tool"), /linux-crash-diagnostics\.test\.mjs/u);
  for (const file of ["macos-remaining-cli", "notification-native"]) assert.ok(fixture.includes(`scripts/ci/${file}.test.mjs`), file);
  assert.match(fixture, /--test-concurrency=1/u);
  assert.doesNotMatch(fixture, /backend-coverage|native-host-coverage|rust-profile/u);
  assert.doesNotMatch(read("windows-workspace.yml"), /backend-coverage|rust-profile|diagnostics\/windows-coverage\.test/u);
  const toolInstall = native.indexOf(`tool: cargo-llvm-cov@${versions.llvmCov},cargo-nextest@${versions.nextest}`);
  assert.ok(toolInstall >= 0, "native coverage fixture requires the canonical pinned tools");
  assert.ok(toolInstall < native.indexOf("scripts/ci/macos-remaining-cli.test.mjs"));
  assert.equal((ci.match(/scripts\/ci\/macos-remaining-cli.test.mjs/gu) ?? []).length, 1);
  assert.match(consumers, /^    needs: \[scope, macos-remaining-build\]$/mu);
  assert.ok(consumers.includes("macOS remaining tests (${{ matrix.shard }}/" + macShards.length + ")"));
  assert.doesNotMatch(collector, /MESH_MACOS_SHARD_5_ATTEMPT|macos-remaining-results-5/u);
  const shardList = macShards.join(", ");
  assert.match(consumers, new RegExp(`fail-fast: false[\\s\\S]*shard: \\[${shardList}\\]`, "u"));
  for (const block of [producer, consumers]) {
    assert.match(block, /runs-on: macos-latest/u);
    assert.match(block, /node-version: 22/u);
    assert.match(block, /tool: cargo-nextest@0\.9\.150/u);
    assert.doesNotMatch(block, /cache: npm|npm ci|npm run|llvm-cov|llvm-tools|cargo clippy|cargo build|cargo test|frontend/u);
    assert.match(block, /CARGO_BUILD_JOBS: '2'/u);
    assert.match(block, /CARGO_INCREMENTAL: '0'/u);
    assert.doesNotMatch(block, /CARGO_TARGET_DIR|RUSTFLAGS/u);
  }
  assert.match(producer, /\/usr\/bin\/time -l node scripts\/ci\/windows-coverage\.mjs produce-macos-remaining "\$RUNNER_TEMP\/macos-remaining-archive" --github-output/u);
  for (const output of ["rustVersion", "manifestSha256", "archiveSha256"]) assert.ok(producer.includes(`${output}: \${{ steps.archive.outputs.${output} }}`));
  assert.ok(consumers.includes("toolchain: ${{ needs.macos-remaining-build.outputs.rustVersion }}"));
  assert.match(consumers, /RUST_TEST_THREADS: '4'/u);
  assert.doesNotMatch(consumers, /rust-cache|cargo install/u);
  assert.match(consumers, /consume-macos-remaining .*"\$MANIFEST_SHA" "\$ARCHIVE_SHA"/u);
  assert.match(linux, /^    needs: \[scope, verified-workspace, frontend\]$/mu);
  assert.match(native, /shared-key: workspace-checks-checks/u);
  assert.match(producer, /shared-key: macos-remaining-deps/u);
  assert.doesNotMatch(producer, /shared-key: workspace-checks-checks/u);
  for (const block of [native, producer]) {
    assert.doesNotMatch(block, /^          key:/mu);
    const cache = block.split("uses: Swatinem/rust-cache@v2")[0];
    assert.doesNotMatch(cache, /CARGO_BUILD_JOBS|CARGO_TARGET_DIR|RUST_TEST_THREADS/u);
  }
  const trustedPush = "github.event_name == 'push' && github.ref == 'refs/heads/main'";
  assert.ok(producer.includes("save-if: ${{ " + trustedPush + " }}"));
  assert.match(producer, /cache-workspace-crates: false/u);
  assert.match(producer, /cache-bin: false/u);
  const nativeCache = step(native, "Cache Rust build");
  assert.ok(nativeCache.includes("save-if: ${{ " + trustedPush + " && steps.scope.outputs.macos_inline == 'true' && needs.scope.outputs.macos_remaining_required == 'false' && needs.scope.outputs.macos_source == '' }}"));
  assert.match(nativeCache, /cache-workspace-crates: false/u);
  assert.doesNotMatch(nativeCache, /cache-on-failure: true/u);
  assert.match(collector, /name: checks \(macos-latest\)/u);
  assert.match(collector,/timeout-minutes: 15/u);
  for(const lane of [native,producer,consumers]) assert.match(lane,/timeout-minutes: 90/u);
  assert.match(collector, /runs-on: ubuntu-latest/u);
  assert.match(collector, /needs: \[scope, macos-native, macos-remaining-build, macos-remaining-tests\]/u);
  assert.doesNotMatch(collector, /macos-remaining-binaries|rust-toolchain|rust-cache|receipt\.json.*write/u);
  assert.match(collector, /collect-macos-remaining .*"\$MANIFEST_SHA" "\$ARCHIVE_SHA"/u);
  for (const [variable, job] of [["NATIVE", "macos-native"], ["PRODUCER", "macos-remaining-build"]]) assert.ok(collector.includes(`MESH_MACOS_${variable}_RESULT: \${{ needs.${job}.result }}`));
  assert.ok(collector.includes("MESH_MACOS_CONSUMERS_RESULT: ${{ steps.normalize_macos_consumers.outputs.result }}"));
  assert.equal((ci.match(/run_command: empty-upload/gu) ?? []).length, 1);
});

test("macOS full-scope readiness rejects every unsuccessful native, producer or aggregate result", () => {
  const collector = workflowJob(read("ci.yml"), "checks-macos");
  const guard = step(collector, "Require every actual macOS lane before collection");
  const command = guard.split("        run: |\n")[1].replace(/^          /gmu, "");
  assert.ok(collector.indexOf("Require every actual macOS lane") < collector.indexOf("uses: actions/download-artifact@"));
  for (const result of ["failure", "cancelled", "skipped", "unknown", ""]) {
    for (const variable of ["NATIVE_RESULT", "PRODUCER_RESULT", "CONSUMERS_RESULT"]) {
      const env = { ...process.env, NATIVE_RESULT: "success", PRODUCER_RESULT: "success", CONSUMERS_RESULT: "success", [variable]: result };
      assert.notEqual(spawnSync("bash", ["-e", "-c", command], { env }).status, 0, `${variable}=${result}`);
    }
  }
  assert.equal(spawnSync("bash", ["-e", "-c", command], { env: { ...process.env, NATIVE_RESULT: "success", PRODUCER_RESULT: "success", CONSUMERS_RESULT: "success" } }).status, 0);
});

test("macOS partial rerun gate accepts abandoned aggregate only with resolved shard attempts", () => {
  const collector = workflowJob(read("ci.yml"), "checks-macos");
  const guard = step(collector, "Require producer and resolved shard evidence on partial reruns");
  const command = guard.split("        run: |\n")[1].replace(/^          /gmu, "");
  const base = {
    ...process.env,
    GITHUB_RUN_ATTEMPT: "2",
    NATIVE_RESULT: "success",
    PRODUCER_RESULT: "success",
    CONSUMERS_RESULT: "abandoned",
    MESH_MACOS_SHARD_1_ATTEMPT: "1",
    MESH_MACOS_SHARD_2_ATTEMPT: "1",
    MESH_MACOS_SHARD_3_ATTEMPT: "2",
    MESH_MACOS_SHARD_4_ATTEMPT: "2",
  };
  assert.equal(spawnSync("bash", ["-e", "-c", command], { env: base }).status, 0);
  for (const status of ["failure", "cancelled", "skipped", "unknown", ""]) {
    assert.notEqual(spawnSync("bash", ["-e", "-c", command], { env: { ...base, CONSUMERS_RESULT: status } }).status, 0, `CONSUMERS_RESULT=${status}`);
  }
  for (const variable of [
    "MESH_MACOS_SHARD_1_ATTEMPT",
    "MESH_MACOS_SHARD_2_ATTEMPT",
    "MESH_MACOS_SHARD_3_ATTEMPT",
    "MESH_MACOS_SHARD_4_ATTEMPT",
  ]) {
    assert.notEqual(spawnSync("bash", ["-e", "-c", command], { env: { ...base, [variable]: "0" } }).status, 0, `${variable}=0`);
  }
});


test("a verified main push reuses only the uninstrumented macOS selection", () => {
  const ci = read("ci.yml");
  const scope = workflowJob(ci, "scope");
  assert.match(scope, /if: github\.event_name == 'push' && github\.ref == 'refs\/heads\/main' && !github\.event\.forced && !github\.event\.created && steps\.scope\.outputs\.full == 'true' && vars\.MAIN_CI_REUSE != 'off'/u);
  assert.ok(scope.includes("steps.evidence.outcome == 'success' && steps.evidence.outputs.source || ''"));
  assert.ok(scope.includes("run: node scripts/ci/macos-reuse-inputs.mjs"));
  assert.ok(scope.includes("if: steps.macos_inputs.outcome == 'success' && steps.macos_inputs.outputs.eligible == 'true'"));
  assert.ok(scope.includes("run: node scripts/ci/verified-main-results.mjs ci"));
  assert.ok(workflowJob(ci, "macos-remaining-build").includes("needs.scope.outputs.macos_source == ''"));
  assert.ok(workflowJob(ci, "macos-remaining-tests").includes("needs.macos-remaining-build.result == 'success'"));
  for (const job of ["checks", "linux-default-tests", "linux-ignored-tests", "checks-linux", "windows"])
    assert.doesNotMatch(workflowJob(ci, job), /macos_source/u, job);

  const collector = workflowJob(ci, "checks-macos");
  const mac = workflowJob(ci, "macos-native");
  assert.doesNotMatch(step(mac, "Test + coverage (macOS)"), /macos_source/u);
  assert.ok(step(mac, "Run native remaining cases alongside Host").includes("needs.scope.outputs.macos_source == ''"));
  const [reuse, ...fresh] = collector.split(/^      - /mu).slice(3);
  assert.ok(reuse.includes("needs.scope.outputs.macos_source != ''"));
  const reduced = fresh.find((block) =>
    block.startsWith("name: Accept reduced macOS scope when PR changes are non-native\n"),
  );
  assert.ok(reduced);
  assert.ok(reduced.includes("needs.scope.outputs.macos_required != 'true'"));
  for (const block of fresh) {
    if (block === reduced) continue;
    assert.ok(block.includes("needs.scope.outputs.macos_source == ''"));
  }
  const guard = "Accept verified PR partitions and require fresh native coverage";
  const env = { NATIVE_RESULT: "success", PRODUCER_RESULT: "skipped", CONSUMERS_RESULT: "skipped", GITHUB_STEP_SUMMARY: "/dev/null" };
  assert.equal(runGate("ci.yml", guard, env).status, 0);
  for (const variable of ["NATIVE_RESULT", "PRODUCER_RESULT", "CONSUMERS_RESULT"]) {
    for (const result of ["success", "skipped", "cancelled", "failure", ""]) {
      if (result !== env[variable]) assert.notEqual(runGate("ci.yml", guard, { ...env, [variable]: result }).status, 0, `${variable}=${result}`);
    }
  }
  const candidate = workflowJob(ci, "candidate");
  assert.ok(candidate.includes("github.event_name == 'pull_request' && github.base_ref == 'main'"));
  assert.ok(candidate.includes("needs.scope.outputs.full == 'true'"));
  for (const job of ["scope", "checks-linux", "checks-macos", "windows"])
    assert.ok(candidate.includes(`needs.${job}.result == 'success'`));
  assert.ok(candidate.includes("Verified ci for PR ${{ github.event.pull_request.number }} at ${{ github.sha }}"));
});

test("macOS archives bind transient binaries and shard receipts to their producing jobs", () => {
  const ci = read("ci.yml");
  const producer = workflowJob(ci, "macos-remaining-build");
  const consumers = workflowJob(ci, "macos-remaining-tests");
  const collector = workflowJob(ci, "checks-macos");
  const binary = step(producer, "Upload transient test binaries");
  assert.match(binary, /path: \$\{\{ runner\.temp \}\}\/macos-remaining-archive\/workspace\.tar\.zst/u);
  assert.match(binary, /compression-level: 0/u);
  assert.match(binary, /retention-days: 1\n/u);
  const metadata = step(producer, "Upload sealed small metadata");
  for (const file of ["manifest.json", "inventory-*.json", "feature-resolution.json"]) assert.ok(metadata.includes(file));
  assert.doesNotMatch(metadata, /workspace\.tar|target\/|dSYM/u);
  assert.match(metadata, /if-no-files-found: error/u);
  const diagnostics = step(producer, "Preserve raw producer diagnostics");
  assert.match(diagnostics, /if: \$\{\{ always\(\) \}\}/u);
  assert.match(diagnostics, /continue-on-error: true/u);
  assert.match(step(producer, "Produce sealed remaining workspace archive"), /set -o pipefail[\s\S]*2>&1 \| tee/u);
  const receipts = step(consumers, "Preserve receipts and raw execution diagnostics");
  assert.match(receipts, /if: \$\{\{ always\(\) \}\}/u);
  assert.match(receipts, /path: \$\{\{ runner\.temp \}\}\/macos-remaining-results\//u);
  assert.doesNotMatch(receipts, /target\/|dSYM|workspace\.tar/u);
  for (const block of [producer, consumers]) {
    for (const artifact of block.matchAll(/^          name: macos-remaining-.*$/gmu)) assert.ok(artifact[0].includes("${{ github.sha }}-${{ github.run_id }}-${{ github.run_attempt }}"), artifact[0]);
    assert.doesNotMatch(block, /^        run:.*\$\{\{ needs\./mu, "trusted outputs must enter shell through environment");
  }
  for (const role of ["binariesId", "metadataId"]) {
    assert.ok(consumers.includes(`artifact-ids: ${"$"}{{ needs.macos-remaining-build.outputs.${role} }}`));
  }
  assert.ok(collector.includes("ARCHIVE_PLATFORM: macos"));
  assert.ok(collector.includes("run: *resolve_archive_attempts"));
  for (const shard of macShards) assert.ok(collector.includes(`env.MESH_MACOS_SHARD_${shard}_ATTEMPT || github.run_attempt`));
  assert.equal((collector.match(/uses: actions\/download-artifact@/gu) ?? []).length, 1 + macShards.length);
});


test("pure source gates are canonical while portable checks stay on Ubuntu", async () => {
  for (const file of ["ci.yml", "windows-build.yml", "windows-workspace.yml"]) {
    assert.doesNotMatch(read(file), /node scripts\/(?:validation\/standards|check-repository-hygiene)\.mjs/u, file);
  }
  const health = read("check-health.yml");
  const platform = workflowJob(health, "platform"), source = workflowJob(health, "source");
  assert.match(platform, /matrix:\n        include:\n          - os: ubuntu-latest\n            lane: portable-a/u);
  assert.doesNotMatch(platform, /macos-26-intel|windows-latest/u);
  assert.equal((platform.match(/node scripts\/check-repository-hygiene\.mjs/gu) ?? []).length, 1);
  assert.match(platform, /scripts\/validation\/stage\.mjs diagnostics/u);
  assert.match(platform, /find scripts\/diagnostics -maxdepth 1 -name '\*\.test\.mjs'/u);
  assert.ok(platform.includes("grep -q '\\.github/workflows/'"));
  for (const file of ["standards-wiring", "repository-hygiene", "validation-standards"]) assert.ok(readdirSync(new URL("./", import.meta.url)).includes(`${file}.test.mjs`));
  const docs = step(source, "Check documentation ownership, whitespace and hygiene");
  assert.match(docs, /if: steps\.scope\.outputs\.full == 'false'/u);
  for (const command of ["git diff --check HEAD^1 HEAD", "node scripts/validation/standards.mjs", "node scripts/check-repository-hygiene.mjs"]) assert.ok(docs.includes(command));
  const ui = read("e2e-ui.yml");
  assert.match(workflowJob(ui, "health"), /needs: \[scope\][\s\S]*uses: \.\/\.github\/workflows\/check-health\.yml[\s\S]*full: \$\{\{ needs\.scope\.outputs\.full \}\}/u);

});

test("Codecov receives the frontend and Rust coverage produced by CI", () => {
  const workflow = readFileSync(new URL("../../.github/workflows/ci.yml", import.meta.url), "utf8");
  const step = workflow.split(/^      - /m).find((value) => value.startsWith("name: Upload coverage to Codecov\n"));
  assert.ok(step, "the Codecov upload step must exist");
  const ui = readFileSync(new URL("../../.github/workflows/e2e-ui.yml", import.meta.url), "utf8");
  assert.match(ui, /files: frontend\/coverage\/lcov\.info/, "UI unit lane publishes current frontend coverage");
  assert.match(step, /files:.*linux-default-results-1\/coverage.lcov.*linux-default-results-2\/coverage.lcov.*backend-eval-results\/coverage.lcov/, "all three genuine Rust coverage cohorts must upload");
});

test("native workspace jobs retain their own builds, doctests and platform coverage", () => {
  const workflow=read("ci.yml");
  const staticQuality=workflowJob(workflow,"linux-static-quality");
  for(const [id,os] of [["checks","ubuntu-latest"],["macos-native","macos-latest"]]) {
    const block=workflowJob(workflow,id);
    assert.match(block,new RegExp(`runs-on: ${os}`,"u"));assert.match(block,/shell: bash/u);assert.doesNotMatch(block,/matrix:/u);
    const install=step(block,"Install cargo-llvm-cov and cargo-nextest");
    assert.ok(install.includes("steps.scope.outputs.full == 'true' }}"));
    if (id === "checks") {
      const setup = step(block, "Prepare and verify Linux native crash evidence");
      assert.doesNotMatch(install + setup, /linux_source/u);
      assert.ok(block.indexOf(install) < block.indexOf(setup));
      assert.match(setup, /linux-crash-diagnostics.mjs selftest/u);
    }
    assert.ok(install.includes(`cargo-llvm-cov@${versions.llvmCov},cargo-nextest@${versions.nextest}`));
    if (id === "checks") {
      assert.equal(step(block, "Clippy"), undefined);
      assert.equal(step(block, "Build workspace"), undefined);
    } else {
      assert.equal(step(block, "Clippy"), undefined);
      const build = step(block, "Check workspace compile (macOS)");
      assert.ok(build.includes("cargo check --workspace --locked"));
      assert.match(build, /working-directory: src-tauri/u);
      assert.match(build, /steps\.scope\.outputs\.full == 'true'/u);
      assert.ok(block.indexOf("name: Restore workspace frontend") < block.indexOf("name: Check workspace compile (macOS)"));
    }
    assert.deepEqual(
      [...block.matchAll(/cargo test --workspace([^\n]*)/gu)].map((match) => match[1].trim()),
      [],
      "native jobs must avoid duplicate standalone cargo test execution",
    );
  }
  for(const [name,command] of [["Clippy","cargo clippy --workspace --all-targets -- -D warnings"],["Workspace doctests (Linux)","cargo test --workspace --doc --locked"]]) {
    const boundary=step(staticQuality,name);assert.ok(boundary.includes(command));
    if (name !== "Workspace doctests (Linux)") assert.match(boundary,/working-directory: src-tauri/u);
    assert.match(boundary,/steps.scope.outputs.full == 'true'/u);
  }
  assert.ok(staticQuality.indexOf("name: Restore workspace frontend") < staticQuality.indexOf("name: Clippy"));
  const linux=workflowJob(workflow,"checks");
  assert.match(step(linux,"Produce sealed Linux workspace archive"),/linux-workspace.sh produce/u);
  assert.doesNotMatch(linux,/workspace-coverage.sh linux|name: Upload coverage to Codecov/u);
  const mac=workflowJob(workflow,"macos-native"),pass=step(mac,"Test + coverage (macOS)");
  assert.match(pass,/working-directory: src-tauri/u);assert.match(pass,/shell: bash/u);
  assert.match(pass,/bash \.\.\/scripts\/ci\/workspace-coverage.sh macos-host/u);
  assert.match(pass,/cargo llvm-cov show-env --sh/u);
  assert.match(pass,/native-workspace\.mjs macos-host/u);
  assert.match(pass,/MESH_TALK_TEST_TIMING/u);
  assert.match(pass,/RUST_TEST_THREADS: 4\n          NEXTEST_TEST_THREADS: 4/u);
  const upload=step(mac,"Upload coverage to Codecov");
  assert.ok(upload.split("\n").some(line => line.trim() === "files: src-tauri/lcov.info,src-tauri/native-icons.lcov"),
    "macOS must upload both workspace and packaged icon coverage");
  assert.ok(upload.includes("name: workspace-macos-latest-"));
  assert.match(upload,/if: \$\{\{ steps\.scope\.outputs\.full == 'true' && \(!\(github\.event_name == 'pull_request' && github\.base_ref == 'dev' && github\.event\.pull_request\.user\.login == 'dependabot\[bot\]'\)\) \}\}/u);
  assert.match(upload,/fail_ci_if_error: true/u);assert.doesNotMatch(upload,/frontend\/coverage|matrix\.os/u);
  const windows=read("windows-workspace.yml");
  for(const command of ["windows-coverage.mjs consume","fail_ci_if_error: true"]) assert.ok(windows.includes(command),command);
  const windowsProducer=workflowJob(read("windows-build.yml"),"build");
  assert.ok(windowsProducer.includes("windows-coverage.mjs produce"));
  for (const removed of ["cargo test --workspace --doc --locked", "cargo build --workspace --locked", "cargo clippy --workspace --all-targets -- -D warnings"]) {
    assert.doesNotMatch(windowsProducer, new RegExp(removed.replace(/[.*+?^${}()|[\]\\]/gu, "\\$&"), "u"), removed);
  }
});

test("portable labels stay stable while their execution shifts off scarce macOS runners", () => {
  const ui = read("e2e-ui.yml");
  const job = id => workflowJob(ui, id);
  const health = readFileSync(new URL("../../.github/workflows/check-health.yml", import.meta.url), "utf8");
  const rust = readFileSync(new URL("../../.github/workflows/ci.yml", import.meta.url), "utf8");
  const native = readFileSync(new URL("../../.github/workflows/hidden-contacts-native.yml", import.meta.url), "utf8");
  assert.equal(job("desktop"), undefined);
  assert.equal(job("desktop-windows"), undefined);
  assert.match(job("portable-shards"), /runs-on: ubuntu-24.04/);
  assert.match(job("portable"), /name: WebKit portable evidence/);
  assert.match(job("chromium-extended"), /name: Extended Chromium portable \(\$\{\{ matrix\.lane \}\}\)/);
  assert.match(job("chromium-extended"), /- lane: extended-a\n\s+os: ubuntu-24\.04/);
  assert.doesNotMatch(job("chromium-extended"), /lane: extended-b|lane: extended-c/);
  assert.match(job("chromium-extended"), /timeout-minutes: 20\n/);
  assert.match(job("chromium-extended"), /EVAL_CHROMIUM_PARALLEL: "1"/);
  assert.equal(ui.match(/EVAL_CHROMIUM_PARALLEL:/g)?.length, 1);
  assert.match(job("portable-evidence"), /chromium-evidence.mjs collect-artifacts/);
  assert.match(job("reports"), /chromium-evidence.mjs render-artifacts/);
  assert.match(health, /matrix:\n        include:\n          - os: ubuntu-latest\n            lane: portable-a/);
  assert.match(workflowJob(health, "platform"), /runs-on: .*matrix\.os/);
  assert.match(workflowJob(rust, "checks"), /runs-on: ubuntu-latest/);
  for (const id of ["macos-native", "macos-remaining-build", "macos-remaining-tests"])
    assert.match(workflowJob(rust, id), /runs-on: macos-latest/);
  assert.match(workflowJob(rust, "checks-macos"), /runs-on: ubuntu-latest/);
  assert.match(native, /- os: macos-latest\n\s+lane: native-c\n\s+runner: ubuntu-24.04/);
  assert.match(workflowJob(read("e2e-backend.yml"), "backend-platform"), /- os: macos-26-intel\n\s+lane: backend-b\n\s+runner: ubuntu-latest/);
});


test("Linux full-scope aggregate rejects unsuccessful or missing lanes before downloads", () => {
  const collector=workflowJob(read("ci.yml"),"checks-linux");
  const values={METADATA_ID:"123",PRODUCER_RESULT:"success",CONSUMERS_RESULT:"success",IGNORED_RESULT:"success",STATIC_RESULT:"success"};
  assert.equal(runGate("ci.yml","Require every actual Linux lane before collection",values).status,0);
  for (const id of ["", "0", "abc"]) assert.notEqual(runGate("ci.yml","Require every actual Linux lane before collection",{...values,METADATA_ID:id}).status,0);
  for(const variable of ["PRODUCER_RESULT","CONSUMERS_RESULT","IGNORED_RESULT","STATIC_RESULT"]) for(const status of ["failure","cancelled","skipped","unknown",""]) assert.notEqual(runGate("ci.yml","Require every actual Linux lane before collection",{...values,[variable]:status}).status,0);
  assert.match(collector,/collect-linux .*"\$MANIFEST_SHA" "\$ARCHIVE_SHA"/u);
  assert.doesNotMatch(collector,/linux-workspace-binaries|rust-toolchain|rust-cache/u);
  for(const value of ["PRODUCER","CONSUMERS","IGNORED","STATIC"]) assert.ok(collector.includes(`MESH_LINUX_${value}_RESULT`));
  for(const lane of ["linux-default-tests","linux-ignored-tests"]) assert.match(workflowJob(read("ci.yml"),lane),/needs: \[scope, verified-workspace, checks\]/u);
});

for (const profile of ["help", "frontend"]) {
  test(`selected ${profile} dependencies reject failed, cancelled and missing acceptance`, () => {
    for (const result of ["failure", "cancelled", "skipped", ""]) {
      assert.notEqual(runGate("ci.yml", "Require selected dependency acceptance", { PROFILE: profile, DEPENDENCIES: result }).status, 0);
    }
    assert.equal(runGate("ci.yml", "Require selected dependency acceptance", { PROFILE: profile, DEPENDENCIES: "success" }).status, 0);
  });
}
test("scoped acceptance revalidates exact source and executes real npm/browser owners", () => {
  const source = read("dependency-acceptance.yml");
  assert.match(source, /uses: \.\/\.github\/actions\/ci-scope/u);
  assert.match(source, /test "\$EXPECTED" = "\$ACTUAL"/u);
  for (const command of ["node --test tools/help/*.test.mjs", "npm run test:coverage", "npm run audit:ci", "ui-visual-regression.spec.ts", "EVAL_BROWSER: webkit", "scripts/ci/ui-runner.mjs"]) assert.ok(source.includes(command), command);
  assert.doesNotMatch(source, /pull_request_target|secrets: inherit|continue-on-error/u);
});

test("dependency updates cannot generate or automatically merge PRs", async () => {
  const { existsSync } = await import("node:fs");
  for (const path of [
    ".github/dependabot.yml",
    ".github/dependabot.yaml",
    ".github/workflows/dependabot-auto-merge.yml",
  ]) {
    assert.equal(
      existsSync(new URL(`../../${path}`, import.meta.url)),
      false,
      path,
    );
  }
  const renovate = JSON.parse(
    readFileSync(new URL("../../.github/renovate.json", import.meta.url), "utf8"),
  );
  assert.equal(renovate.enabled, false);
  const advisory = read("glib-0.20-watch.yml");
  assert.match(advisory, /contents: read/u);
  assert.doesNotMatch(
    advisory,
    /contents: write|pull-requests:|create-pull-request|gh pr (?:create|merge)/u,
  );
  assert.match(advisory, /cargo update -p tauri/u);
  assert.match(advisory, /python3 -B scripts\/ci\/glib-migration\.py/u);
  assert.match(advisory, /cargo build --lib --bins/u);
  assert.match(advisory, /cargo test --lib/u);
});

test("reduced UI acceptance still requires source and health checks", () => {
  const gate = workflowJob(read("e2e-ui.yml"), "ui-gate");
  assert.match(gate, /needs: \[[^\n]*health, scope\]/u);
  const check = step(gate, "Require scoped source and health acceptance");
  assert.ok(check);
  const script = check.split("        run: ")[1].trim();
  for (const result of ["success", "failure", "cancelled", "skipped", ""]) {
    const run = spawnSync("bash", ["-e", "-c", script], { env: { ...process.env, HEALTH: result } });
    assert.equal(run.status === 0, result === "success");
  }
});

test("macOS native notification coverage is appended once after defaults and before upload", () => {
  const source = read("ci.yml");
  const native = source.split("  macos-native:\n")[1].split("  macos-remaining-build:\n")[0];
  const control = step(native, "Verify native notification submission without prompting");
  assert.ok(control);
  assert.match(control, /steps\.scope\.outputs\.full == 'true'/u);
  assert.doesNotMatch(control, /continue-on-error/u);
  assert.match(control, /CARGO_TARGET_DIR: \$\{\{ github\.workspace \}\}\/target\/llvm-cov-target/u);
  assert.match(control, /CARGO_LLVM_COV_TARGET_DIR: \$\{\{ github\.workspace \}\}\/target\/llvm-cov-target/u);
  assert.match(control, /coverage_environment="\$\(cargo llvm-cov show-env --sh\)"/u);
  assert.ok(control.indexOf("notification-native.mjs") < control.indexOf("cargo llvm-cov report --lcov"));
  assert.equal(source.split("\n").filter(line => line.trim() === "cargo llvm-cov report --lcov --output-path lcov.info").length, 1);
  assert.ok(native.indexOf("name: Test + coverage (macOS)") < native.indexOf("name: Verify native notification"));
  assert.ok(native.indexOf("name: Verify native notification") < native.indexOf("name: Upload coverage to Codecov"));
  assert.match(native, /--test-concurrency=1 [^\n]*scripts\/ci\/notification-native\.test\.mjs/u);
});

test("Linux archive consumers bind tools, binaries, metadata and receipts to their producing attempts", () => {
  const producer = read("ci.yml");
  const consumer = read("linux-workspace-consumer.yml");
  assert.match(producer, /toolsArtifactId: \$\{\{ steps\.validation_tools\.outputs\.artifact-id \}\}/u);
  const aggregate = workflowJob(producer, "checks-linux");
  for (const id of ["binaries", "metadata"]) {
    assert.ok(workflowJob(producer, "checks").includes(`${id}Id: \${{ steps.linux_${id}.outputs.artifact-id }}`));
    for (const caller of ["linux-default-tests", "linux-ignored-tests"]) {
      assert.ok(workflowJob(producer, caller).includes(`${id}_id: \${{ needs.checks.outputs.${id}Id }}`));
      assert.ok(workflowJob(producer, caller).includes("producer_attempt: ${{ needs.checks.outputs.producerAttempt }}"));
    }
    assert.ok(consumer.includes(`artifact-ids: \${{ inputs.${id}_id }}`));
  }
  assert.ok(consumer.includes("MESH_LINUX_PRODUCER_ATTEMPT: ${{ inputs.producer_attempt }}"));
  assert.ok(aggregate.includes("artifact-ids: ${{ needs.checks.outputs.metadataId }}"));
  assert.ok(aggregate.includes("ARCHIVE_PLATFORM: linux"));
  const lookup = step(aggregate, "Resolve successful Linux execution attempts on partial reruns");
  assert.ok(lookup.includes("run: &resolve_archive_attempts"));
  assert.match(lookup, /gh api --paginate --slurp "[^"]+\/jobs\?filter=all&per_page=50"/u);
  for (const role of ["SHARD_1", "SHARD_2", "IGNORED"]) {
    assert.ok(aggregate.includes(`env.MESH_LINUX_${role}_ATTEMPT || github.run_attempt`));
  }
  assert.match(consumer, /artifact-ids: \$\{\{ inputs\.tools_artifact_id \}\}/u);
  assert.match(consumer, /sha256sum --check --strict SHA256SUMS/u);
  assert.match(consumer, /diff -u identity/u);
  assert.doesNotMatch(consumer, /taiki-e\/install-action/);
  assert.match(consumer, /install -m 0755 "\$tools\/cargo-nextest" "\$tools\/cargo-llvm-cov" "\$cargo_bin\/"/u);
  assert.match(consumer, /cargo-nextest" --version/);
  assert.match(consumer, /cargo-llvm-cov" llvm-cov --version/u);
});


test("Linux sealed tool identity permits a consumer rerun without accepting another source or run", () => {
  const consumer = read("linux-workspace-consumer.yml");
  const validation = consumer.match(/          # Validate producer attempt[\s\S]*?          # End producer attempt validation/u)?.[0];
  assert.ok(validation, "producer attempt validation must be present");
  const script = "set -e\n" + validation.replace(/^          /gm, "");
  const sha = "a".repeat(40);
  for (const [identity, expected, producerAttempt = "1"] of [
    [`${sha} 123 1`, 0], [`${sha} 123 2`, 0, "2"], [`${sha} 123 1`, 1, "2"],
    [`${sha} 123 3`, 1], [`${sha} 456 1`, 1],
    [`${"b".repeat(40)} 123 1`, 1], [`${sha} 123 0`, 1],
    [`${sha} 123 999999999999999999999999999999`, 1], [`${sha} 123 invalid`, 1], [`${sha} 123 1 extra`, 1],
  ]) {
    const result = spawnSync("bash", ["-c", script.replace("< identity", "<<< \"$TEST_IDENTITY\"").replace("diff -u identity", "diff -u <(printf '%s\\n' \"$TEST_IDENTITY\")")], {
      encoding: "utf8",
      env: { ...process.env, GITHUB_SHA: sha, GITHUB_RUN_ID: "123", GITHUB_RUN_ATTEMPT: "2", TEST_IDENTITY: identity, MESH_LINUX_PRODUCER_ATTEMPT: producerAttempt },
    });
    assert.equal(result.status === 0 ? 0 : 1, expected, `${identity}: ${result.stderr}`);
  }
});

test("portable backend lanes no longer include dead macOS-only setup steps", () => {
  const job = workflowJob(read("e2e-backend.yml"), "backend-platform");
  assert.doesNotMatch(job, /Configure hosted macOS multicast route/u);
  assert.doesNotMatch(job, /Build native backend scenario binaries/u);
  assert.match(job, /name: Run multi-process E2E/u);
});

test("main Rust coverage reuse is platform-specific and requires successful publication and fresh Linux idle evidence", () => {
  const ci = read("ci.yml");
  const scope = workflowJob(ci, "verified-workspace");
  for (const lane of ["linux-default-tests", "linux-ignored-tests"]) {
    assert.match(workflowJob(ci, lane), /^    if: .*needs\.verified-workspace\.outputs\.linux_source == ''/mu);
  }
  for (const [platform, shards] of [["linux", [0, 1, 2]], ["windows", [1, 2, 3, 4, 5, 6, 7, 8]]]) {
    assert.ok(scope.includes(`${platform}_source: ${"$"}{{ steps.${platform}_coverage.outcome == 'success' && ${platform === "linux" ? "steps.inventory.outcome == 'success' && " : ""}steps.rust_evidence.outputs.${platform} || '' }}`));
    const upload = step(scope, `Publish verified ${platform === "linux" ? "Linux" : "Windows"} coverage on the main commit`);
    assert.ok(upload.includes(`steps.rust_evidence.outputs.${platform} != ''`));
    assert.match(upload, /disable_search: true/u);
    for (const shard of shards) assert.ok(upload.includes(`/${platform}-${shard}.lcov`));
  }
  const gate = "Accept verified Linux execution with the current resource build";
  const values = { PRODUCER_RESULT: "success", DEFAULT_RESULT: "skipped", IGNORED_RESULT: "skipped", STATIC_RESULT: "success", GITHUB_STEP_SUMMARY: "/dev/null" };
  assert.equal(runGate("ci.yml", gate, values).status, 0);
  for (const key of Object.keys(values).filter(key => key.endsWith("_RESULT"))) {
    for (const result of ["success", "skipped", "cancelled", "failure", ""]) {
      if (values[key] !== result) assert.notEqual(runGate("ci.yml", gate, { ...values, [key]: result }).status, 0);
    }
  }
  const linuxProducer = workflowJob(ci, "checks");
  for (const name of ["Restore workspace frontend", "Install Tauri system dependencies (Linux)"]) {
    assert.ok(step(linuxProducer, name).includes("needs.verified-workspace.outputs.linux_source == ''"), name);
  }
  assert.doesNotMatch(linuxProducer, /Build headless node/u);
  const headless = step(workflowJob(ci, "linux-static-quality"), "Build headless node for current Linux measurements");
  assert.ok(headless.includes("steps.scope.outputs.full == 'true'"));
  assert.doesNotMatch(headless, /linux_source/u);
  assert.match(headless, /run: cargo build -p mesh-talk-core --locked --bin mesh-talk-node$/mu);
  for (const name of ["Measure Linux headless idle resources", "Preserve Linux resource benchmark", "Prepare and verify Linux native crash evidence", "Collect Linux native crash evidence and retire its storage"]) {
    assert.doesNotMatch(step(workflowJob(ci, name.includes("crash") ? "checks" : "linux-static-quality"), name), /linux_source/u);
  }
  assert.doesNotMatch(step(workflowJob(ci, "checks-linux"), "Require Linux idle measurement and evidence"), /linux_source/u);
  assert.ok(workflowJob(ci, "windows").includes("verified_source: ${{ needs.verified-workspace.outputs.windows_source }}"));
});

test("native builds verify one Ubuntu frontend while compiling their own binaries", () => {
  const file = "hidden-contacts-native.yml", workflow = read(file);
  const linux = workflowJob(workflow, "native"), windows = workflowJob(workflow, "windows-native");
  assert.match(linux, /needs: \[linux-build, native-frontend\]/u);
  const producer = workflowJob(workflow, "native-frontend");
  assert.match(producer, /runs-on: ubuntu-24\.04/u);
  assert.match(producer, /Verify fail-closed evidence validator/u);
  assert.match(producer, /npm ci .*\n\s+npm run build/u);
  assert.match(producer, /nativeArtifactDigest\("frontend\/dist"\)/u);
  assert.equal(workflow.match(/npm ci/gu).length, 1);
  for (const block of [linux, workflowJob(workflow, "linux-build")]) {
    assert.doesNotMatch(block, /npm ci|npm run build|cache: npm|evidence validator/u);
    assert.match(block, /artifact-ids: .*needs.native-frontend.outputs.artifact/u);
    assert.match(block, /NATIVE_FRONTEND_SHA256: .*needs.native-frontend.outputs.digest/u);
    assert.match(block, /native-build.mjs --ci-frontend/u);
    const check = env => runStep(step(block, "Require shared frontend proof"), {
      RESULT: "success", ARTIFACT: "123", DIGEST: "b".repeat(64), ...env,
    }).status;
    assert.equal(check({}), 0);
    for (const invalid of [{ RESULT: "failure" }, { ARTIFACT: "" }, { DIGEST: "abc" }]) assert.notEqual(check(invalid), 0);
  }
  assert.match(linux, /steps: &native_checks/u);
  assert.match(linux, /artifact-ids: .*env.LINUX_ARTIFACT/u);
  assert.match(linux, /native-build.mjs --restore/u);
  const driver = step(linux, "Build production app, CLI and native driver with verified frontend");
  assert.match(driver, /runner.os == 'Windows'/u);
  assert.match(driver, /CARGO_BUILD_JOBS: '3'/u);
  assert.match(driver, /run: node scripts\/validation\/native-build\.mjs --ci-frontend --ci-driver$/mu);
  assert.doesNotMatch(workflowJob(workflow, "linux-build"), /--ci-driver/u);
  assert.match(windows, /needs: \[native-frontend\]/u);
  assert.match(windows, /steps: \*native_checks/u);
  assert.match(workflow, /upstream_result:\n        type: string\n        required: true/u);
  assert.ok(linux.includes("upstream_result: ${{ inputs.upstream_result || (github.event_name == 'workflow_dispatch' && 'success' || 'failure') }}"));
  const choose = Function("github", "inputs", "matrix", "fromJSON", "needs", "return " +
    windows.match(/^    runs-on: \x24\{\{ (.*) \}\}$/mu)[1].replaceAll("needs.native-frontend", "needs.frontend"));
  const runner = (upstream_result, event_name = "pull_request", full = "true", verified_sources = "{}", frontend = "success") =>
    choose({ event_name }, { upstream_result, full, verified_sources }, { os: "windows-2022", runner: "windows-2022" }, JSON.parse, { frontend: { result: frontend } });
  assert.equal(runner("success", "pull_request", "true", "{}", "cancelled"), "ubuntu-latest");
  for (const outcome of ["failure", "cancelled", "skipped", ""]) assert.equal(runner(outcome), "ubuntu-latest");
  assert.equal(runner("success"), "windows-2022");
  assert.equal(runner("", "workflow_dispatch", ""), "windows-2022");
  assert.equal(runner("failure", "workflow_dispatch"), "ubuntu-latest");
  assert.equal(runner("success", "push", "true", '{"windows-2022":"receipt"}'), "ubuntu-latest");
  const gate = env => runGate(file, "Require a successful Linux producer before download", {
    RESULT: "success", ARTIFACT: "123", MANIFEST: "a".repeat(64), ...env,
  }).status;
  assert.equal(gate({}), 0);
  for (const invalid of [{ RESULT: "failure" }, { RESULT: "skipped" }, { ARTIFACT: "" }, { MANIFEST: "abc" }]) assert.notEqual(gate(invalid), 0);
});

test("one scoped frontend build feeds all four native workspace consumers", () => {
  const ci = read("ci.yml"), producer = workflowJob(ci, "frontend");
  assert.match(producer, /full: auto/u);
  assert.match(producer, /cache: npm/u);
  assert.match(producer, /npm run check:build-syntax/u);
  assert.match(producer, /path: frontend\/dist\//u);
  assert.match(producer, /if-no-files-found: error/u);
  for (const block of [...["checks", "linux-static-quality", "macos-native"].map(id => workflowJob(ci,id)),
    workflowJob(read("windows-build.yml"), "build")]) {
    assert.doesNotMatch(block, /npm ci|npm run build|cache: npm/u);
    const guard = step(block, "Require workspace frontend artifact ID");
    const restore = step(block, "Restore workspace frontend");
    assert.ok(block.indexOf(guard) < block.indexOf(restore));
    assert.match(restore, /artifact-ids: .*?(needs.frontend.outputs.artifact|inputs.frontend_artifact)/u);
    assert.match(restore, /path: frontend\/dist/u);
    const script = guard.match(/run: '(.+)'/u)[1];
    for (const id of ["", "0", "1,2", "123"]) {
      assert.equal(spawnSync("bash", ["-c", script], { env: { ARTIFACT: id } }).status === 0, id === "123");
    }
  }
});

test("main publishes both UI reports or requires fresh unit and Linux browser execution", () => {
  const ui = read("e2e-ui.yml");
  assert.ok(ui.includes('push:\n    branches: ["main", "dev"]'));
  for (const id of ["health", "reports", "portable-evidence", "packs", "portable-shards", "portable", "firefox-extended", "ui-gate"]) {
    assert.ok(workflowJob(ui, id).includes("(github.event_name != 'push' || github.ref != 'refs/heads/main')"), id);
  }
  for (const id of ["unit-coverage", "linux"]) {
    assert.ok(workflowJob(ui, id).includes("needs.scope.outputs.full == 'true' && needs.scope.outputs.linux_source == ''"));
  }
  for (const name of ["Preserve candidate browser line coverage", "Stage verified line coverage for this push"]) {
    const upload = step(ui, name);
    for (const file of ["e2e.lcov", "lcov.info"]) assert.ok(upload.includes("/" + file), name);
  }
  const unit = step(ui, "Publish verified unit coverage on main");
  assert.ok(unit.includes("needs.scope.outputs.linux_source != ''"));
  assert.ok(unit.includes("files: frontend/coverage/lcov.info"));
  for (const upload of [unit, step(ui, "Upload browser coverage")]) {
    assert.match(upload, /disable_search: true/u);
    assert.match(upload, /fail_ci_if_error: true/u);
  }
  for (const source of ["", "verified"]) {
    for (const baseline of ["success", "skipped", "failure", "cancelled"]) {
      for (const units of ["success", "skipped", "failure", "cancelled"]) {
        const result = runGate("e2e-ui.yml", "Require all browser shards",
          { LINUX_SOURCE: source, BASELINE: baseline, UNIT_COVERAGE: units });
        assert.equal(result.status === 0, baseline === units && units === (source ? "skipped" : "success"));
      }
    }
  }
});

test("main version reuse retains current version consumers and seals only executed reports", () => {
  const ci = read("ci.yml");
  const frontend = workflowJob(ci, "frontend");
  const validation = step(frontend, "Validate current version consumers on main");
  assert.ok(frontend.indexOf("Install frontend dependencies") < frontend.indexOf(validation));
  assert.ok(frontend.indexOf(validation) < frontend.indexOf("Publish workspace frontend"));
  for (const required of ["refs/heads/main", "version.mjs check", "cargo metadata --locked",
    "release-updater.test.mjs", "UpdatePanel.test.ts", "HelpDialog.test.ts"]) assert.ok(validation.includes(required));
  assert.doesNotMatch(validation, /continue-on-error/u);
  assert.match(workflowJob(ci, "verified-workspace"), /fetch-depth: 2/u);
  const flows = step(read("e2e-ui.yml"), "Validate current version browser flows");
  assert.ok(flows.includes("needs.scope.outputs.linux_source != '' && needs.scope.outputs.version_parent == 'true'"));
  for (const spec of ["help", "site-discovery", "update-flow"]) assert.ok(flows.includes(`e2e/${spec}.spec.ts`));
  assert.doesNotMatch(flows, /continue-on-error/u);
  const browser = step(read("e2e-ui.yml"), "Preserve candidate browser line coverage");
  assert.ok(browser.includes("github.ref == 'refs/heads/main' && needs.scope.outputs.linux_source == ''"));
  for (const file of ["windows-workspace.yml", "linux-workspace-consumer.yml"]) {
    const seal = read(file).split("name: Sealed Rust coverage artifact")[1].split("env:")[0];
    assert.ok(seal.includes("github.event_name == 'push' && github.ref == 'refs/heads/main'"));
    if (file === "windows-workspace.yml") assert.ok(seal.includes("inputs.verified_source == ''"));
  }
});

test("scoped native jobs bind the Linux producer and the macOS collector demands inline execution", () => {
  const ci = read("ci.yml"), host = workflowJob(ci, "macos-native"), windows = workflowJob(ci, "windows");
  const consumer = workflowJob(read("windows-workspace.yml"), "tests");
  for (const block of [host, windows]) {
    assert.match(block, /needs: \[.*checks\]/u);
    for (const key of ["metadataId", "producerAttempt", "manifestSha256"])
      assert.ok(block.includes("needs.checks.outputs." + key));
  }
  assert.ok(windows.includes("needs.scope.outputs.native_profile == 'web' && 'windows-web'"));
  assert.match(consumer, /NATIVE_PROFILE: .*steps.scope.outputs.native_profile/u);
  assert.match(consumer, /native-workspace\.mjs windows .*matrix.shard/u);
  assert.match(workflowJob(ci, "scope"), /macos_remaining_required: .*inputs.diagnostic_timing && 'true' \|\| steps.scope.outputs.macos_remaining_required/u);
  assert.match(host, /inline_result: .*steps.native_cases.outcome/u);
  assert.match(host, /steps.scope.outputs.macos_inline == 'true'[\s\S]+native-workspace\.mjs macos/u);
  const label = "Accept native-only macOS validation when remaining archive is unnecessary";
  const gate = step(ci, label);
  assert.match(gate, /INLINE_REQUIRED: .*steps.scope.outputs.macos_inline/u);
  assert.match(gate, /INLINE_RESULT: .*needs.macos-native.outputs.inline_result/u);
  const env = { NATIVE_RESULT: "success", PRODUCER_RESULT: "skipped", CONSUMERS_RESULT: "skipped",
    INLINE_REQUIRED: "true", INLINE_RESULT: "success" };
  assert.equal(runGate("ci.yml", label, env).status, 0);
  assert.equal(runGate("ci.yml", label, { ...env, INLINE_REQUIRED: "false", INLINE_RESULT: "skipped" }).status, 0);
  for (const value of ["", "unknown", "false"])
    assert.notEqual(runGate("ci.yml", label, { ...env, INLINE_REQUIRED: value }).status, 0);
  for (const result of ["skipped", "failure", "cancelled", ""])
    assert.notEqual(runGate("ci.yml", label, { ...env, INLINE_RESULT: result }).status, 0);
  for (const [key, value] of [["NATIVE_RESULT", "failure"], ["PRODUCER_RESULT", "cancelled"], ["CONSUMERS_RESULT", "success"]])
    assert.notEqual(runGate("ci.yml", label, { ...env, [key]: value }).status, 0);
});

test("Windows and Linux compile independently and both artifacts gate native shards", () => {
  const ci = read("ci.yml");
  const producer = workflowJob(ci, "windows-build");
  const consumer = workflowJob(ci, "windows");
  assert.match(producer, /^    name: windows$/mu);
  assert.match(producer, /needs: \[scope, verified-workspace, frontend\]/u);
  assert.ok(producer.includes("uses: ./.github/workflows/windows-build.yml"));
  assert.doesNotMatch(producer, /linux_|needs\.checks|secrets:/u);
  assert.match(consumer, /needs: \[scope, verified-workspace, frontend, windows-build, checks\]/u);
  assert.ok(consumer.includes("!cancelled() && needs.windows-build.result == 'success' && needs.checks.result == 'success'"));
  const archive = read("windows-build.yml");
  assert.match(archive, /^    name: Windows workspace build$/mu);
  for (const key of ["verified", "rust", "archive_id", "producer_attempt"]) {
    assert.ok(archive.includes("      " + key + ":\n        value: ${{ jobs.build.outputs." + key + " }}"));
    assert.ok(consumer.includes("      " + key + ": ${{ needs.windows-build.outputs." + key + " }}"));
    assert.ok(read("windows-workspace.yml").includes("inputs." + key + " }}"));
  }
  for (const block of [producer, consumer]) {
    assert.ok(block.includes("needs.scope.outputs.native_profile == 'web' && 'windows-web'"));
    assert.ok(block.includes("verified_source: ${{ needs.verified-workspace.outputs.windows_source }}"));
    assert.ok(block.includes("upstream_result: ${{ needs.frontend.result == 'success' && needs.scope.result || 'failure' }}"));
  }
});

test("Windows native shards reject missing producer outputs before any archive download", () => {
  const name = "Require the Windows producer identity before installing or downloading";
  const file = "windows-workspace.yml";
  assert.ok(read(file).indexOf(name) < read(file).indexOf("actions/download-artifact"));
  const env = { RUST_VERSION: "1.100.1", WINDOWS_ARCHIVE: "2345", PRODUCER_ATTEMPT: "2", GITHUB_RUN_ATTEMPT: "3" };
  assert.equal(runGate(file, name, env).status, 0);
  for (const changed of [{ RUST_VERSION: "" }, { WINDOWS_ARCHIVE: "" }, { WINDOWS_ARCHIVE: "22,23" }, { PRODUCER_ATTEMPT: "0" }, { PRODUCER_ATTEMPT: "4" }]) {
    assert.notEqual(runGate(file, name, { ...env, ...changed }).status, 0);
  }
});

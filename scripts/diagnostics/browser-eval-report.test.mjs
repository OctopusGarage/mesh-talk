import assert from "node:assert/strict";
import { test } from "node:test";
import { spawnSync } from "node:child_process";
import { fileURLToPath } from "node:url";
import { requiredBrowserPaths } from "../evals/browser-report.mjs";

const complete = () => ({ stats: { expected: 1, unexpected: 0, skipped: 0, flaky: 0 }, errors: [], suites: [{ title: "portable-core.spec.ts", specs: [{ id: "fixture-id", title: "fixture case", ok: true, tests: [{ projectName: "chromium", status: "expected", results: [{ status: "passed", attachments: ["portable-browser-evidence", "portable-browser-screenshot", "trace"].map(name => ({ name, path: `/tmp/evidence/${name}` })) }] }] }] }] });
test("portable matrix requires existing receipt and media cases in both tiers", async () => {
  const { requiredBrowserPaths } = await import("../evals/browser-report.mjs");
  for (const [tier, count] of [["core", 114], ["extended", 115]]) {
    const paths = requiredBrowserPaths(tier);
    assert.equal(paths.length, count);
    for (const [file, title] of [
      ["attachment-approval.spec.ts", "group reception is independent of private chats and supports keyboard selection"],
      ["media-scroll.spec.ts", "message rows stay flat and Escape restores the actual menu opener"],
      ["portable-core.spec.ts", "message Copy ignores automatic word selection and copies checked rows in log order"],
    ]) assert.equal(paths.filter(path => path[0] === file && path[1] === title).length, 1);
    assert.ok(paths.some(path => path[0] === "browser-error-evidence.spec.ts" && path[1] === "browser evidence retains nested causes and preserves the strict error gate"));
    assert.ok(paths.some(path => path[0] === "portable-core.spec.ts" && path[1] === "presence waits for node readiness without showing a startup failure"));
    assert.ok(paths.some(path => path[1] === "city avatar thumbnails load after scrolling the gallery"));
    assert.equal(paths.filter(path => path[0] === "automatic-delivery.spec.ts").length, 31);
    for (const target of ["private", "group"]) assert.ok(paths.some(path => path[0] === "automatic-delivery.spec.ts" && path[1] === `pasted photo stays inline while ${target} submission is held`));
    assert.ok(paths.some(path => path[0] === "automatic-delivery.spec.ts" && path[1] === "private message shows a mailbox only for its confirmed custody"));
    for (const size of ["390x560", "1280x720"]) {
      for (const source of ["sender", "member", "post_office", "linked_device", "unknown"]) {
        const title = `received-message source ${source} stays accessible at ${size}`;
        assert.equal(paths.filter(path => path[0] === "automatic-delivery.spec.ts" && path[1] === title).length, 1);
      }
    }
    for (const kind of ["text", "sticker", "file card"]) assert.equal(paths.filter(path => path[0] === "automatic-delivery.spec.ts" && path[1] === `${kind} stays Awaiting until explicit authoritative mock projection`).length, 1);
    assert.ok(paths.some(path => path[0] === "automatic-delivery.spec.ts" && path[1] === "group history shows one file while both submit and operation status are unavailable"));
    assert.ok(paths.some(path => path[0] === "automatic-delivery.spec.ts" && path[1] === "typed channel File stays pending until canonical metadata commits and original-ID replay stays singular"));
    assert.ok(paths.some(path => path[0] === "automatic-delivery.spec.ts" && path[1] === "a scoped native delivery invalidation refreshes status without a polling response"));
    assert.ok(paths.some(path => path[0] === "automatic-delivery.spec.ts" && path[1] === "linked-device channel history waits for copy confirmation before showing a check"));
    assert.ok(paths.some(path => path[0] === "automatic-delivery.spec.ts" && path[1] === "group image record discloses member and post-office copies separately from file bytes"));
    for (const result of ["acceptance", "rejection"]) assert.ok(paths.some(path => path[0] === "automatic-delivery.spec.ts" && path[1] === `submitted text stays in its bubble after ${result} and navigation`));
    for (const size of ["1280x800", "760x620", "320x360"]) {
      assert.ok(paths.some(path => path[1] === `delivery details preserve keyboard focus and fit ${size}`));
    }
    assert.ok(paths.some(path => path[1] === "delivery details close on navigation and app lock, including a late status response"));
    assert.ok(paths.some(path => path[0] === "automatic-delivery.spec.ts" && path[1] === "delivery recovery survives its receipt and returns focus safely, then retires on logout"));
    assert.equal(paths.filter(path => path[0] === "media-recovery.spec.ts").length, 1);
    assert.equal(paths.filter(path => path[0] === "media-lifecycle.spec.ts").length, 4);
    assert.equal(paths.filter(path => path[0] === "media-scroll.spec.ts").length, 18);
    assert.ok(paths.some(path => path[0] === "media-scroll.spec.ts" && path[1] === "panoramic image failure keeps recovery controls inside the card"));
    assert.ok(paths.some(path => path[0] === "media-scroll.spec.ts" && path[1] === "legacy decode preserves the first visible message while reading history"));
    for (const metadata of ["dimensioned", "legacy"]) {
      assert.ok(paths.some(path => path[0] === "media-scroll.spec.ts" && path[1] === `scrolling upward through cold mixed ${metadata} image rows keeps visible messages moving in the gesture direction`));
      for (const shape of ["portrait", "panorama", "square", "small"]) {
        assert.ok(paths.some(path => path[0] === "media-scroll.spec.ts" && path[1] === `${shape} ${metadata} images fit their original proportions without padding in a short window`));
      }
    }
    assert.equal(paths.filter(path => path[0] === "screenshot-portable.spec.ts").length, 11);
    assert.ok(paths.some(path => path[0] === "screenshot-portable.spec.ts" && path[1] === "two Enter events in one turn stage one attachment"));
    assert.ok(paths.some(path => path[0] === "screenshot-portable.spec.ts" && path[1] === "screenshot dismissal observes timely DOM commits and rejects missing or late transitions"));
    assert.ok(paths.some(path => path[0] === "screenshot-portable.spec.ts" && path[1] === "Enter sends a staged screenshot after capture loses input focus"));
    assert.ok(paths.some(path => path[0] === "screenshot-portable.spec.ts" && path[1] === "clipboard denial retains the edited screenshot for retry without staging"));
    assert.equal(paths.filter(path => path[0] === "file-send-progress.spec.ts").length, 6);
    assert.equal(paths.filter(path => path[0] === "directory-transfer.spec.ts").length, 3);
    assert.equal(paths.filter(path => path[0] === "attachment-approval.spec.ts").length, 5);
    assert.ok(paths.some(path => path[0] === "attachment-approval.spec.ts" && path[1] === "an expired previously ready attachment becomes unavailable"));
    assert.equal(paths.filter(path => path[0] === "unread-badge.spec.ts").length, 15);
    assert.ok(paths.some(path => path[0] === "unread-badge.spec.ts" && path[1] === "channel mention indicator survives later traffic and clears when the mention is viewed"));
    assert.ok(paths.some(path => path[0] === "unread-badge.spec.ts" && path[1] === "channel mention indicator survives later traffic and clears when the mention is viewed after deferred initial presentation"));
    assert.ok(paths.some(path => path[0] === "unread-badge.spec.ts" && path[1] === "one logical DM remains one unread badge across duplicate live events and history scanning"));
    const report = complete();
    report.stats.expected = count;
    report.suites = paths.map(([file, ...titles], index) => {
      const suite = { title: file };
      let parent = suite;
      for (const title of titles.slice(0, -1)) {
        const child = { title };
        parent.suites = [child];
        parent = child;
      }
      parent.specs = [{ ...complete().suites[0].specs[0], id: `case-${index}`, title: titles.at(-1), tests: [{ ...complete().suites[0].specs[0].tests[0], results: [{ ...complete().suites[0].specs[0].tests[0].results[0], attachments: ["portable-browser-evidence", "portable-browser-screenshot", "trace"].map(name => ({ name, path: `/tmp/case-${index}/${name}` })) }] }] }];
      return suite;
    });
    const { validateBrowserReport } = await import("../evals/browser-report.mjs");
    assert.equal(validateBrowserReport(report, { count, browser: "chromium", expectedPaths: paths }).length, count);
    const substituted = structuredClone(report);
    const linkedCopy = substituted.suites.find(suite => suite.specs?.[0].title === "linked-device channel history waits for copy confirmation before showing a check");
    linkedCopy.specs[0].title = "unregistered replacement with the same executed count";
    assert.throws(() => validateBrowserReport(substituted, { count, browser: "chromium", expectedPaths: paths }), /workflow matrix differs/);
    // A superficially successful result containing only old cases must not pass.
    report.suites = report.suites.filter(suite => suite.title === "portable-core.spec.ts");
    assert.throws(() => validateBrowserReport(report, { count, browser: "chromium", expectedPaths: paths }));
  }
});
test("portable report requires exact executed case count and zero skipped or flaky cases", async () => {
  const { validateBrowserReport } = await import("../evals/browser-report.mjs");
  assert.equal(validateBrowserReport(complete(), { count: 1, browser: "chromium" }).length, 1);
  for (const stats of [{ expected: 0 }, { skipped: 1 }, { flaky: 1 }, { unexpected: 1 }]) assert.throws(() => validateBrowserReport({ ...complete(), stats: { ...complete().stats, ...stats } }, { count: 1, browser: "chromium" }));
});
test("portable evidence rejects duplicate scenarios, reused files and unexpected scenario substitutions", async () => {
  const { validateBrowserReport } = await import("../evals/browser-report.mjs");
  const report = complete(); report.stats.expected = 2;
  report.suites[0].specs.push(structuredClone(report.suites[0].specs[0]));
  assert.throws(() => validateBrowserReport(report, { count: 2, browser: "chromium" }));
  report.suites[0].specs[1].id = "different-id";
  report.suites[0].specs[1].title = "different case";
  assert.throws(() => validateBrowserReport(report, { count: 2, browser: "chromium" }));
  assert.throws(() => validateBrowserReport(complete(), { count: 1, browser: "chromium", expectedPaths: [["portable-core.spec.ts", "another case"]] }));
});
test("portable report rejects missing traces, browser mismatches and error reports", async () => {
  const { validateBrowserReport } = await import("../evals/browser-report.mjs");
  assert.throws(() => validateBrowserReport(complete(), { count: 1, browser: "webkit" }));
  assert.throws(() => validateBrowserReport({ ...complete(), errors: [{ message: "browser crashed" }] }, { count: 1, browser: "chromium" }));
  const report = complete(); report.suites[0].specs[0].tests[0].results[0].attachments.pop();
  assert.throws(() => validateBrowserReport(report, { count: 1, browser: "chromium" }));
});
test("swapping evidence between viewports fails even when titles and revision match", async () => {
  const { validateScenarioIdentity } = await import("../evals/browser-report.mjs");
  const result = { scenarioTitle: "profile", scenarioPath: ["portable-core.spec.ts", "760x520 browser-only core", "profile"] };
  assert.doesNotThrow(() => validateScenarioIdentity({ scenario: "profile", scenarioPath: result.scenarioPath }, result));
  assert.throws(() => validateScenarioIdentity({ scenario: "profile", scenarioPath: ["portable-core.spec.ts", "1040x720 browser-only core", "profile"] }, result));
});


test("isolated portable shards preserve the complete strict inventory and every failure", async () => {
  const { portableShards, mergePortableReports } = await import("../evals/portable-runner.mjs");
  const { validateBrowserReport } = await import("../evals/browser-report.mjs");
  assert.equal(portableShards("win32"), 6);
  assert.equal(portableShards("win32", 80), 4);
  assert.equal(portableShards("win32", 81), 5);
  assert.equal(portableShards("linux", 40, "firefox"), 1);
  assert.equal(portableShards("linux", 41, "firefox"), 2);
  assert.equal(portableShards("linux", 121, "firefox"), 4);
  assert.equal(portableShards("linux", 114, "webkit"), 1);
  assert.equal(portableShards("darwin", 114, "firefox"), 1);
  assert.equal(portableShards("win32", 114, "firefox"), 6);
  for (const count of [0, -1, NaN, Infinity]) assert.throws(() => portableShards("win32", count), /inventory/);
  for (const os of ["darwin", "linux"]) assert.equal(portableShards(os), 1);
  const first = complete(), second = structuredClone(first);
  second.suites[0].specs[0].id = "second";
  second.suites[0].specs[0].title = "second case";
  for (const attachment of second.suites[0].specs[0].tests[0].results[0].attachments) attachment.path += "-second";
  const options = { count: 2, browser: "chromium", expectedPaths: [
    ["portable-core.spec.ts", "fixture case"], ["portable-core.spec.ts", "second case"],
  ] };
  assert.equal(validateBrowserReport(mergePortableReports([first, second]), options).length, 2);
  assert.throws(() => validateBrowserReport(mergePortableReports([first]), options), /Missing or zero/);
  assert.throws(() => validateBrowserReport(mergePortableReports([first, first]), options), /Duplicate/);
  for (const statistic of ["unexpected", "skipped", "flaky"]) {
    const bad = structuredClone(second); bad.stats[statistic] = 1;
    assert.throws(() => validateBrowserReport(mergePortableReports([first, bad]), options), /Nonpassing/);
  }
  const bad = structuredClone(second); bad.errors.push({ message: "worker failed" });
  assert.throws(() => validateBrowserReport(mergePortableReports([first, bad]), options), /harness errors/);
  assert.throws(() => mergePortableReports([]), /Missing/);
});

for (const browser of ["chromium", "webkit", "firefox"]) for (const tier of ["core", "extended"]) {
  test(`portable ${browser} ${tier} inventory matches Playwright discovery`, async () => {
    const { requiredBrowserPaths } = await import("../evals/browser-report.mjs");
    const frontend = fileURLToPath(new URL("../../frontend/", import.meta.url));
    const cli = fileURLToPath(new URL("../../frontend/node_modules/@playwright/test/cli.js", import.meta.url));
    const listed = spawnSync(process.execPath, [cli, "test", "--config", "playwright.portable.config.ts", "--list", "--reporter=json"], {
      cwd: frontend,
      env: { ...process.env, EVAL_BROWSER: browser, EVAL_TIER: tier, EVAL_FIREFOX_PARALLEL: "1", EVAL_CHROMIUM_PARALLEL: "1" },
      encoding: "utf8", maxBuffer: 8 * 1024 * 1024, timeout: 120_000,
    });
    assert.equal(listed.status, 0, listed.stderr || listed.stdout);
    const report = JSON.parse(listed.stdout);
    const parallel = browser === "firefox" || (browser === "chromium" && tier === "extended");
    assert.equal(report.config.workers, parallel ? 2 : 1);
    assert.equal(report.config.projects[0].retries, 0);
    assert.deepEqual(report.errors, []);
    const paths = [];
    function visit(suite, parents = []) {
      const current = [...parents, suite.title];
      for (const spec of suite.specs ?? []) paths.push([...current, spec.title]);
      for (const child of suite.suites ?? []) visit(child, current);
    }
    for (const suite of report.suites ?? []) visit(suite);
    assert.deepEqual(paths.map(path => JSON.stringify(path)).sort(), requiredBrowserPaths(tier).map(path => JSON.stringify(path)).sort());
  });
}

for (const [platform, browser, limit] of [
  ["win32", "chromium", 20],
  ["linux", "firefox", 40],
]) for (const tier of ["core", "extended"]) {
  test(`${platform} portable ${browser} ${tier} batches bound per-process work without omitting scenarios`, async () => {
    const { portableShards } = await import("../evals/portable-runner.mjs");
    const { requiredBrowserPaths } = await import("../evals/browser-report.mjs");
    const expected = requiredBrowserPaths(tier).map(path => JSON.stringify(path)).sort();
    const count = portableShards(platform, expected.length, browser);
    assert.equal(count, Math.ceil(expected.length / limit));
    const frontend = fileURLToPath(new URL("../../frontend/", import.meta.url));
    const cli = fileURLToPath(new URL("../../frontend/node_modules/@playwright/test/cli.js", import.meta.url));
    const actual = [];
    for (let shard = 1; shard <= count; shard++) {
      const listed = spawnSync(process.execPath, [cli, "test", "--config", "playwright.portable.config.ts", `--shard=${shard}/${count}`, "--list", "--reporter=json"], {
        cwd: frontend, env: { ...process.env, EVAL_BROWSER: browser, EVAL_TIER: tier, EVAL_FIREFOX_PARALLEL: "1", EVAL_CHROMIUM_PARALLEL: "0" }, encoding: "utf8", maxBuffer: 8 * 1024 * 1024, timeout: 120_000,
      });
      assert.equal(listed.status, 0, listed.stderr || listed.stdout);
      const report = JSON.parse(listed.stdout);
      assert.deepEqual(report.errors, []);
      assert.equal(report.config.workers, browser === "firefox" ? 2 : 1);
      assert.equal(report.config.projects[0].retries, 0);
      const paths = [];
      function visit(suite, parents = []) {
        const current = [...parents, suite.title];
        for (const spec of suite.specs ?? []) paths.push(JSON.stringify([...current, spec.title]));
        for (const child of suite.suites ?? []) visit(child, current);
      }
      for (const suite of report.suites ?? []) visit(suite);
      assert.ok(paths.length > 0 && paths.length <= limit, `${platform} ${browser} process would run ${paths.length} scenarios`);
      actual.push(...paths);
    }
    assert.deepEqual(actual.sort(), expected, "Every scenario must execute exactly once across the bounded batches");
  });
}

test("parallel WebKit partitions require exact source/run/attempt and both distinct producers", async () => {
  const { validatePartitions } = await import("../evals/portable-runner.mjs");
  const identity = { sourceSha: "a".repeat(40), runId: "17", runAttempt: "2", tier: "core", browser: "webkit", platform: "darwin" };
  const rows = [1, 2].map(shard => ({ schema: 1, ...identity, total: 2, shard }));
  assert.doesNotThrow(() => validatePartitions(rows, identity));
  for (const field of Object.keys(identity)) {
    const broken = structuredClone(rows); broken[0][field] += "wrong";
    assert.throws(() => validatePartitions(broken, identity), /Wrong/);
  }
  assert.throws(() => validatePartitions(rows.slice(1), identity), /Missing/);
  assert.throws(() => validatePartitions([rows[0], rows[0]], identity), /Duplicate/);
  for (const field of ["schema", "total", "shard"]) {
    const broken = structuredClone(rows); broken[0][field] = 99;
    assert.throws(() => validatePartitions(broken, identity));
  }
});

for (const tier of ["core", "extended"]) {
  test(`parallel WebKit ${tier} discovery preserves the exact full inventory`, () => {
    const cli = fileURLToPath(new URL("../../frontend/node_modules/@playwright/test/cli.js", import.meta.url));
    const paths = [];
    for (const shard of [1, 2]) {
      const listed = spawnSync(process.execPath, [cli, "test", "--config", "playwright.portable.config.ts", `--shard=${shard}/2`, "--list", "--reporter=json"], {
        cwd: new URL("../../frontend/", import.meta.url), env: { ...process.env, EVAL_BROWSER: "webkit", EVAL_TIER: tier }, encoding: "utf8", timeout: 120000,
      });
      assert.equal(listed.status, 0, listed.stderr);
      const local = [];
      const visit = (suite, parents = []) => {
        const path = [...parents, suite.title];
        for (const spec of suite.specs ?? []) local.push([...path, spec.title]);
        for (const child of suite.suites ?? []) visit(child, path);
      };
      for (const suite of JSON.parse(listed.stdout).suites) visit(suite);
      assert.ok(local.length > 0 && local.length <= Math.ceil(requiredBrowserPaths(tier).length / 2));
      paths.push(...local);
    }
    assert.deepEqual(paths.map(JSON.stringify).sort(), requiredBrowserPaths(tier).map(JSON.stringify).sort());
  });
}

test("WebKit partition evidence survives producer removal and the strict full union rejects stale and partial evidence", async t => {
  const { mkdtemp, mkdir, writeFile, readFile, rm } = await import("node:fs/promises");
  const { tmpdir } = await import("node:os");
  const { join, resolve } = await import("node:path");
  const { pngFixture } = await import("./test-fixtures/png.mjs");
  const { traceFixture } = await import("./test-fixtures/trace.mjs");
  const { sealPartition, collectPartitions } = await import("../evals/portable-runner.mjs");
  const root = await mkdtemp(join(tmpdir(), "mesh-webkit-union-"));
  t.after(() => rm(root, { recursive: true, force: true }));
  const identity = { sourceSha: "a".repeat(40), runId: "17", runAttempt: "2", tier: "core", browser: "webkit", platform: process.platform };
  await assert.rejects(sealPartition("missing", "unused", 1, { ...identity, platform: "wrong" }), /producer differs/);
  const input = join(root, "collected"), paths = requiredBrowserPaths("core");
  for (const shard of [1, 2]) {
    const raw = join(root, `raw-${shard}`); await mkdir(raw);
    const selected = paths.filter((_, i) => i % 2 === shard - 1);
    const report = { stats: { expected: selected.length, skipped: 0, flaky: 0, unexpected: 0 }, errors: [], suites: [] };
    for (const [i, path] of selected.entries()) {
      const suite = { title: path[0] }; let parent = suite;
      for (const title of path.slice(1, -1)) { const child = { title }; parent.suites = [child]; parent = child; }
      const attachments = ["portable-browser-evidence", "portable-browser-screenshot", "trace"].map(name => ({ name, path: resolve(raw, `${i}-${name}`) }));
      parent.specs = [{ id: `${shard}-${i}`, title: path.at(-1), ok: true, tests: [{ projectName: "webkit", status: "expected", results: [{ status: "passed", attachments }] }] }];
      report.suites.push(suite);
      const evidence = { ...identity, native: false, mocked: true, status: "passed", scenarioPath: path, scenario: path.at(-1), pageErrors: [], viewport: { width: 64, height: 64 } };
      for (const attachment of attachments) await writeFile(attachment.path, attachment.name === "portable-browser-evidence" ? JSON.stringify(evidence) : attachment.name === "trace" ? traceFixture() : pngFixture());
    }
    const reportPath = join(raw, "results.json"); await writeFile(reportPath, JSON.stringify(report));
    await sealPartition(reportPath, join(input, String(shard)), shard, identity);
    await rm(raw, { recursive: true });
  }
  await collectPartitions(input, identity);
  const report = JSON.parse(await readFile(join(input, "results.json"), "utf8"));
  assert.equal(report.stats.expected, paths.length);
  await rm(join(input, "results.json"));
  const manifestFile = join(input, "1/partition.json");
  const manifest = JSON.parse(await readFile(manifestFile, "utf8"));
  await writeFile(manifestFile, JSON.stringify({ ...manifest, runAttempt: "1" }));
  await assert.rejects(collectPartitions(input, identity), /Wrong WebKit partition runAttempt/);
  await writeFile(manifestFile, JSON.stringify(manifest));
  const evidenceFile = join(input, "1/case-0-portable-browser-evidence");
  const evidence = JSON.parse(await readFile(evidenceFile, "utf8"));
  await writeFile(evidenceFile, JSON.stringify({ ...evidence, sourceSha: "b".repeat(40) }));
  await assert.rejects(collectPartitions(input, identity), /Stale browser evidence/);
});

test("isolated replay only selects current exact portable paths and compares observable state", async () => {
  const { inventory, selectCase, readRun, difference } = await import("../validation/scenario.mjs");
  const rows = inventory();
  assert.deepEqual(rows.map(row => row.parts), requiredBrowserPaths("extended"));
  for (const { id, parts } of rows) {
    const [file, , pattern] = selectCase(id).args;
    assert.ok(new RegExp(file).test(parts[0]));
    const matches = rows.filter(row => new RegExp(pattern).test(["chromium", ...row.parts].join(" ")));
    assert.deepEqual(matches.map(row => row.id), [id]);
  }
  assert.throws(() => selectCase("--headed"), /Unknown/);
  await assert.rejects(readRun(".", "../untrusted"), /Invalid run/);
  const before = { ...rows[0], runtime: { dialogs: 0, logs: 1 }, status: "passed" };
  const after = { ...before, runtime: { dialogs: 1, logs: 1 } };
  assert.deepEqual(difference(before, after).changes, { dialogs: [0, 1] });
  assert.equal(difference(before, { ...before, runtime: null }).observable, false);
  assert.throws(() => difference(before, rows[1]), /Different scenarios/);
});

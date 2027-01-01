import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { readFile, realpath, writeFile } from "node:fs/promises";
import { dirname, resolve, relative, isAbsolute } from "node:path";
import { pathToFileURL } from "node:url";
import { createHash } from "node:crypto";
import { inspectPng } from "./png-evidence.mjs";
import { inspectTrace } from "./trace-evidence.mjs";

const EVIDENCE = ["portable-browser-evidence", "portable-browser-screenshot", "trace"];
export function requiredBrowserPaths(tier) {
  const paths = [
    ["browser-error-evidence.spec.ts", "browser evidence retains nested causes and preserves the strict error gate"],
    ["portable-core.spec.ts", "presence waits for node readiness without showing a startup failure"],
    ["portable-core.spec.ts", "chat startup does not import each preset image as a module"],
    ["portable-core.spec.ts", "portable authentication rejects the wrong password"],
    ["portable-core.spec.ts", "portable registration sign in and sign out"],
    ["portable-core.spec.ts", "light theme persists across browser reload and sign in"],
    ["portable-core.spec.ts", "city avatar thumbnails load after scrolling the gallery"],
    ["portable-core.spec.ts", "message Copy ignores automatic word selection and copies checked rows in log order"],
  ];
  for (const size of ["760x520", "1040x720"]) for (const title of [
    "shell and avatar expose bounded interactive targets", "DM sends and renders incoming event delivery",
    "group conversation sends and renders incoming events", "profile dialog fits and preserves keyboard focus while renaming",
    "settings switches light dark and Chinese English within bounds", "Unicode multiline and unbroken wide messages stay in the log",
  ]) paths.push(["portable-core.spec.ts", `${size} browser-only core`, title]);
  if (tier === "extended") paths.push(["portable-core.spec.ts", "@extended palette locale resize and repeated dialog DOM retention smoke"]);
  for (const size of ["1280x800", "760x620", "320x360"]) {
    paths.push(["automatic-delivery.spec.ts", `delivery details preserve keyboard focus and fit ${size}`]);
  }
  for (const size of ["390x560", "1280x720"]) {
    for (const source of ["sender", "member", "post_office", "linked_device", "unknown"]) {
      paths.push(["automatic-delivery.spec.ts", `received-message source ${source} stays accessible at ${size}`]);
    }
  }
  paths.push(
    ["automatic-delivery.spec.ts", "delivery recovery survives its receipt and returns focus safely, then retires on logout"],
    ["automatic-delivery.spec.ts", "delivery details close on navigation and app lock, including a late status response"],
    ["automatic-delivery.spec.ts", "text stays Awaiting until explicit authoritative mock projection"],
    ["automatic-delivery.spec.ts", "sticker stays Awaiting until explicit authoritative mock projection"],
    ["automatic-delivery.spec.ts", "file card stays Awaiting until explicit authoritative mock projection"],
    ["automatic-delivery.spec.ts", "a native picker completed after conversation navigation cannot send to the new conversation"],
    ["automatic-delivery.spec.ts", "a pending local text acceptance moves the submitted text out of the composer"],
    ["automatic-delivery.spec.ts", "a scoped native delivery invalidation refreshes status without a polling response"],
    ["automatic-delivery.spec.ts", "submitted text stays in its bubble after acceptance and navigation"],
    ["automatic-delivery.spec.ts", "submitted text stays in its bubble after rejection and navigation"],
    ["automatic-delivery.spec.ts", "channel acceptance reconciles repeated text once and confirmed post-office custody clears the waiting indicator"],
    ["automatic-delivery.spec.ts", "linked-device channel history waits for copy confirmation before showing a check"],
    ["automatic-delivery.spec.ts", "private message shows a mailbox only for its confirmed custody"],
    ["automatic-delivery.spec.ts", "group image record discloses member and post-office copies separately from file bytes"],
    ["automatic-delivery.spec.ts", "pasted photo stays inline while private submission is held"],
    ["automatic-delivery.spec.ts", "pasted photo stays inline while group submission is held"],
    ["automatic-delivery.spec.ts", "group history shows one file while both submit and operation status are unavailable"],
    ["automatic-delivery.spec.ts", "typed channel File stays pending until canonical metadata commits and original-ID replay stays singular"],
    ["media-recovery.spec.ts", "legacy media availability recovery preserves the stable fileConv and full-size actions"],
    ["media-lifecycle.spec.ts", "same-identity disable/re-enable never returns a revoked URL"],
    ["media-lifecycle.spec.ts", "cleanup during an admitted durable read prevents fallback and blob creation"],
    ["media-lifecycle.spec.ts", "same UUID relogin revokes the old owned URL exactly once"],
    ["media-lifecycle.spec.ts", "ordinary media survives remount and is revoked on relogin and idle logout"],
    ["media-scroll.spec.ts", "image rows reserve their final geometry before bytes load"],
    ["media-scroll.spec.ts", "message rows stay flat and Escape restores the actual menu opener"],
    ["media-scroll.spec.ts", "scrolling away and returning to latest reuses media without changing row height"],
    ["media-scroll.spec.ts", "scrolling upward through cold mixed legacy image rows keeps visible messages moving in the gesture direction after pauses"],
    ...["dimensioned", "legacy"].flatMap(metadata => [
      ["media-scroll.spec.ts", `scrolling upward through cold mixed ${metadata} image rows keeps visible messages moving in the gesture direction`],
      ...["portrait", "panorama", "square", "small"].map(shape =>
        ["media-scroll.spec.ts", `${shape} ${metadata} images fit their original proportions without padding in a short window`]),
    ]),
    ["media-scroll.spec.ts", "legacy decode preserves the first visible message while reading history"],
    ["media-scroll.spec.ts", "panoramic image failure keeps recovery controls inside the card"],
    ["media-scroll.spec.ts", "unsupported image retains its loading geometry"],
    ["media-scroll.spec.ts", "unsupported video retains its loading geometry"],
    ["screenshot-portable.spec.ts", "Enter sends a staged screenshot after capture loses input focus"],
    ["screenshot-portable.spec.ts", "two Enter events in one turn stage one attachment"],
    ["screenshot-portable.spec.ts", "screenshot selection annotation and explicit send produce cropped PNG"],
    ["screenshot-portable.spec.ts", "hidden screenshot capture cancels without sending"],
    ["screenshot-portable.spec.ts", "clipboard denial retains the edited screenshot for retry without staging"],
    ["screenshot-portable.spec.ts", "sender previews a screenshot when media IPC returns fallback byte arrays"],
    ["screenshot-portable.spec.ts", "rectangle arrow text and undo remain usable before send"],
    ["screenshot-portable.spec.ts", "unavailable capture is disabled and failed send preserves staged screenshot"],
    ["screenshot-portable.spec.ts", "desktop overlay at 1280x720 preserves Retina crop and keeps controls in bounds"],
    ["screenshot-portable.spec.ts", "desktop overlay at 760x620 preserves Retina crop and keeps controls in bounds"],
    ["screenshot-portable.spec.ts", "screenshot dismissal observes timely DOM commits and rejects missing or late transitions"],
    ["file-send-progress.spec.ts", "file sender preserves measured upload state until recipient custody"],
    ["file-send-progress.spec.ts", "image sender preserves measured upload state until recipient custody"],
    ["file-send-progress.spec.ts", "concurrent sends keep progress with their own file bubbles"],
    ["file-send-progress.spec.ts", "deletes an oversized failed attachment before it has a message ID"],
    ["file-send-progress.spec.ts", "a failed folder send removes preparing progress and offers retry"],
    ["file-send-progress.spec.ts", "receive progress follows measured chunks with the shared motion cadence"],
    ["directory-transfer.spec.ts", "folder picker sends its path as an attachment"],
    ["directory-transfer.spec.ts", "received folder waits until ready and automatically extracts through save-to-dir"],
    ["directory-transfer.spec.ts", "folders automatically use Downloads and expose Reveal in chat and history"],
    ["attachment-approval.spec.ts", "incoming folder waits for approval and can be declined or received"],
    ["attachment-approval.spec.ts", "global and per-contact automatic receive controls persist their selection"],
    ["attachment-approval.spec.ts", "group reception is independent of private chats and supports keyboard selection"],
    ["attachment-approval.spec.ts", "manual video policy keeps pending videos accessible in Received files"],
    ["attachment-approval.spec.ts", "an expired previously ready attachment becomes unavailable"],
    ["unread-badge.spec.ts", "incoming unread count reaches the OS badge and clears on read and logout"],
    ["unread-badge.spec.ts", "an open chat remains unread while Mesh-Talk is in the background"],
    ["unread-badge.spec.ts", "clicking an already open conversation clears unread after app activation"],
    ["unread-badge.spec.ts", "background channel messages and files clear only when that chat is viewed"],
    ["unread-badge.spec.ts", "foreground delivery is read only in the conversation being viewed"],
    ["unread-badge.spec.ts", "unread messages survive reopening the same account and clear after reading"],
    ["unread-badge.spec.ts", "early messages and files gain unread badges when their sender appears in discovery"],
    ["unread-badge.spec.ts", "an undiscovered sender remains unread across restart until discovery"],
    ["unread-badge.spec.ts", "history load failure leaves unread until the chat can be viewed"],
    ["unread-badge.spec.ts", "a replacement account does not inherit unread after identity lookup fails"],
    ["unread-badge.spec.ts", "one logical DM remains one unread badge across duplicate live events and history scanning"],
    ["unread-badge.spec.ts", "channel mention indicator survives later traffic and clears when the mention is viewed"],
    ["unread-badge.spec.ts", "channel mention indicator survives later traffic and clears when the mention is viewed after deferred initial presentation"],
    ["unread-badge.spec.ts", "unread review clears undiscovered senders and hidden channels without hiding later arrivals"],
    ["unread-badge.spec.ts", "unread review exposes failed badge updates and retries the current cleared count"],
  );
  return paths;
}
export function validateBrowserReport(report, { count, browser, expectedPaths }) {
  assert.equal(report.stats?.expected, count, "Missing or zero executed portable scenarios");
  for (const key of ["unexpected", "skipped", "flaky"]) assert.equal(report.stats?.[key], 0, `Nonpassing portable result: ${key}`);
  assert.deepEqual(report.errors, [], "Portable browser harness errors");
  const results = [];
  const seenIds = new Set(), seenPaths = new Set(), seenFiles = new Set();
  function visit(suite, parents = []) {
    const suitePath = [...parents, suite.title];
    for (const spec of suite.specs ?? []) {
      assert.equal(spec.ok, true, "Failed portable spec");
      const scenarioPath = [...suitePath, spec.title], key = JSON.stringify(scenarioPath);
      assert.ok(typeof spec.id === "string" && !seenIds.has(spec.id) && !seenPaths.has(key), "Duplicate or unidentified portable scenario");
      seenIds.add(spec.id); seenPaths.add(key);
      for (const test of spec.tests ?? []) {
        assert.equal(test.projectName, browser, "Unexpected browser evidence");
        assert.equal(test.status, "expected", "Nonpassing scenario outcome");
        assert.equal(test.results.length, 1, "Retries cannot conceal flaky portable scenarios");
        const result = test.results[0];
        assert.equal(result.status, "passed", "Missing actual scenario pass");
        for (const name of EVIDENCE) {
          const files = result.attachments.filter(attachment => attachment.name === name && typeof attachment.path === "string");
          assert.equal(files.length, 1, `Missing unique evidence: ${name}`);
          const path = resolve(files[0].path);
          assert.ok(!seenFiles.has(path), "Evidence file reused across scenarios");
          seenFiles.add(path);
        }
        results.push({ ...result, scenarioPath, scenarioTitle: spec.title, testId: spec.id });
      }
    }
    for (const child of suite.suites ?? []) visit(child, suitePath);
  }
  for (const suite of report.suites ?? []) visit(suite);
  assert.equal(results.length, count, "Portable report statistics do not match executed cases");
  if (expectedPaths) assert.deepEqual([...seenPaths].sort(), expectedPaths.map(path => JSON.stringify(path)).sort(), "Expected portable workflow matrix differs from executed scenarios");
  return results;
}

export function validateScenarioIdentity(evidence, result) {
  assert.deepEqual(evidence.scenarioPath, result.scenarioPath, "Evidence belongs to a different portable scenario");
  assert.equal(evidence.scenario, result.scenarioTitle, "Scenario title substitution");
}

export async function validateBrowserEvidence(reportPath, { tier = "core", browser = "chromium", sourceSha, platform = process.platform, expectedPaths = requiredBrowserPaths(tier) } = {}) {
  reportPath = resolve(reportPath);
  const root = await realpath(dirname(reportPath));
  assert.match(sourceSha, /^[a-f0-9]{40}$/);
  const report = JSON.parse(await readFile(reportPath, "utf8"));
  const results = validateBrowserReport(report, { count: expectedPaths.length, browser, expectedPaths });
  const scenarios = [];
  const canonicalFiles = new Set();
  for (const result of results) {
    const files = {};
    const digests = {};
    for (const name of EVIDENCE) {
      const path = await realpath(resolve(root, result.attachments.find(attachment => attachment.name === name).path));
      assert.ok(!canonicalFiles.has(path), "Evidence alias reused across scenarios");
      canonicalFiles.add(path);
      const local = relative(root, path);
      assert.ok(local !== ".." && !local.startsWith(`..${process.platform === "win32" ? "\\" : "/"}`) && !isAbsolute(local), "Evidence must remain inside portable artifact directory");
      files[name] = await readFile(path);
      digests[name] = createHash("sha256").update(files[name]).digest("hex");
    }
    const evidence = JSON.parse(files["portable-browser-evidence"].toString("utf8"));
    validateScenarioIdentity(evidence, result);
    assert.equal(evidence.sourceSha, sourceSha, "Stale browser evidence");
    assert.equal(evidence.platform, platform, "Wrong operating system evidence");
    assert.equal(evidence.browser, browser, "Wrong browser evidence");
    assert.equal(evidence.mocked, true, "Browser IPC boundary must be disclosed");
    assert.equal(evidence.native, false, "Browser evidence cannot claim native coverage");
    assert.equal(evidence.status, "passed", "Scenario evidence reports failure");
    assert.deepEqual(evidence.pageErrors, [], "Uncaught page errors");
    assert.ok(!evidence.screenshotError && !evidence.fixtureError, "Failed evidence capture");
    const png = inspectPng(files["portable-browser-screenshot"]);
    assert.equal(png.width, evidence.viewport?.width, "Screenshot differs from tested viewport width");
    assert.equal(png.height, evidence.viewport?.height, "Screenshot differs from tested viewport height");
    const trace = inspectTrace(files.trace);
    scenarios.push({ ...(tier === "replay" ? { runtime: evidence.runtime ?? null } : {}), scenario: evidence.scenario, scenarioPath: evidence.scenarioPath, passed: true, evidenceDigests: digests, screenshot: png, trace });
  }
  const validated = { schema: 1, sourceSha, platform, browser, tier, native: false, mocked: true, scenarios };
  await writeFile(resolve(root, "validated-report.json"), JSON.stringify(validated, null, 2));
  return validated;
}
async function main() {
  const tier = process.env.EVAL_TIER ?? "core", browser = process.env.EVAL_BROWSER ?? "chromium";
  assert.ok(["core", "extended"].includes(tier), "Unsupported portable tier");
  assert.ok(["chromium", "webkit", "firefox"].includes(browser), "Unsupported portable browser");
  const sourceSha = execFileSync("git", ["rev-parse", "HEAD"], { encoding: "utf8" }).trim();
  if (process.env.EVAL_SOURCE_SHA !== undefined) assert.equal(process.env.EVAL_SOURCE_SHA, sourceSha, "Source revision mismatch");
  const result = await validateBrowserEvidence(process.argv[2] ?? "frontend/eval-results/portable/chromium/core/results.json", { tier, browser, sourceSha });
  console.log(`Validated ${result.scenarios.length} ${browser} ${process.platform} portable scenarios and their evidence`);
}
if (process.argv[1] && import.meta.url === pathToFileURL(resolve(process.argv[1])).href) await main();

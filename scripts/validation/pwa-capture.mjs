import { createRequire } from "node:module";
import { appendFile, readFile } from "node:fs/promises";
import { join } from "node:path";
import assert from "node:assert/strict";

const captured = new Set();
const failures = [];

export async function openChatConnections(page) {
  await page.locator("#settings").click();
  await page.locator("#chat-connection").click();
  await page.locator("#connections").waitFor();
}

export async function openManualTransfer(page) {
  const panel = page.locator("#manual-transfer");
  if (!(await panel.evaluate((section) => section.open)))
    await panel.locator("summary").click();
}

export async function verifyPhoneAudit() {
  if (!process.env.PWA_A11Y_REPORT) return;
  const suite = JSON.parse(
    await readFile(
      new URL(
        "../../docs/evals/mobile-pwa-ai-eval-suite.json",
        import.meta.url,
      ),
      "utf8",
    ),
  );
  const required = new Set(suite.cases.flatMap((entry) => entry.captures));
  assert.deepEqual(
    [...required].filter((name) => !captured.has(name)),
    [],
    "Missing audited PWA states",
  );
  assert.deepEqual(failures, [], "Unexpected accessibility violations");
  console.log("Audited PWA states", captured.size, "required", required.size);
}

// Synthetic accounts only. Never export an invitation, grant or raw camera frame.
export async function capturePhone(page, name) {
  if (!process.env.PWA_EVAL_DIR) {
    assert.ok(
      !process.env.PWA_A11Y_REPORT,
      "Set PWA_EVAL_DIR for accessibility checks",
    );
    return;
  }
  // A viewport resize can precede the app's scheduled layout by a frame.
  if (name === "chat")
    await page.waitForFunction(
      (height) =>
        Math.abs(document.querySelector("main").clientHeight - height) <= 1,
      page.viewportSize().height,
    );
  // An expanded section may be below the fold even when Playwright reports
  // the content as visible. Frame its last field before masking it.
  const anchor = {
    devices: "#peer-details",
    suggested: "#manual-office > summary",
    grant: "#copy-grant",
  }[name];
  if (anchor) {
    const field = page.locator(anchor);
    await field.scrollIntoViewIfNeeded();
    assert.ok(
      await field.evaluate((el) => {
        const rect = el.getBoundingClientRect();
        return rect.top >= 0 && rect.bottom <= innerHeight + 1;
      }),
      name + " detail outside viewport",
    );
  }
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - innerWidth,
  );
  assert.ok(overflow <= 1, name + " has horizontal overflow");
  const selection = await page.evaluate(() => {
    const bad = [];
    for (const el of document.querySelectorAll(
      "button,summary,h1,h2,h3,textarea,input:not([type=checkbox]),a,code,[role=status],label,p,small,li,span,bdi",
    )) {
      if (!el.getClientRects().length) continue;
      const style = getComputedStyle(el);
      const blocked = (style.userSelect || style.webkitUserSelect) === "none";
      if (
        blocked ===
        el.matches("input,textarea,code,#linked,#peer-details,#nodes bdi")
      )
        bad.push(el.id || el.tagName);
    }
    return bad;
  });
  assert.deepEqual(
    selection,
    [],
    name + " selection mismatch: " + selection.join(", "),
  );
  const small = await page.evaluate(() => {
    const host =
      document.querySelector("dialog[open]") ?? document.querySelector("main");
    return [...host.querySelectorAll("button,input,textarea,select,summary,a")]
      .filter((el) => {
        const { width, height } = el.getBoundingClientRect();
        return width > 0 && height > 0 && (width < 43.9 || height < 43.9);
      })
      .map((el) => el.id || el.tagName);
  });
  assert.deepEqual(
    small,
    [],
    name + " has undersized controls: " + small.join(", "),
  );
  if (process.env.PWA_A11Y_REPORT) {
    const { AxeBuilder } = createRequire(
      new URL("../../frontend/package.json", import.meta.url),
    )("@axe-core/playwright");
    // Measure final colors, not the transient opacity of an opening sheet.
    // Opening certificate help can replace a transition without settling
    // its original finished promise. Check the live animations each frame.
    await page.waitForFunction(
      () => !document.getAnimations().some((item) =>
        item.effect?.getComputedTiming().endTime < 1000 &&
        (item.pending || item.playState === "running")),
      undefined,
      { timeout: 3000 },
    );
    const audit = await new AxeBuilder({ page })
      .withTags(["wcag2a", "wcag2aa", "wcag21a", "wcag21aa", "wcag22aa"])
      .analyze();
    // Do not export raw DOM, IDs generated from peers, or form values.
    // Axe can defer aria-controls checks for collapsed targets. Resolve
    // references against the live DOM even when their panel is hidden.
    const references = await page.evaluate(() =>
      [
        ...document.querySelectorAll(
          "[aria-controls],[aria-labelledby],[aria-describedby]",
        ),
      ].every((node) =>
        ["aria-controls", "aria-labelledby", "aria-describedby"].every(
          (attr) => {
            const value = node.getAttribute(attr);
            return (
              value === null ||
              value
                .trim()
                .split(/\s+/)
                .every((id) => document.getElementById(id))
            );
          },
        ),
      ),
    );
    assert.ok(references, name + " has a missing ARIA target");
    const rules = (rows) =>
      rows.map(({ id, impact, nodes }) => ({
        id,
        impact,
        count: nodes.length,
      }));
    const standalone =
      (await page.locator("html[data-standalone]").count()) > 0;
    for (const { id } of audit.violations) failures.push({ name, id });
    await appendFile(
      process.env.PWA_A11Y_REPORT,
      JSON.stringify({
        name,
        standalone,
        violations: rules(audit.violations),
        incomplete: rules(audit.incomplete),
      }) + "\n",
    );
  }
  // A moving dialog can outpace a coordinate mask. Hide the actual fields
  // for the duration of capture, including content in the browser top layer.
  const privateFields =
    "#invitation,#grant-data,#camera video,#office-key,#device-id,#peer-details";
  await page.screenshot({
    animations: "disabled",
    path: join(process.env.PWA_EVAL_DIR, name + ".png"),
    style:
      privateFields +
      " { opacity: 0 !important; transition: none !important; }",
    mask: [page.locator(privateFields).filter({ visible: true })],
    maskColor: "#284742",
  });
  if (process.env.PWA_A11Y_REPORT) captured.add(name);
}

import { join } from "node:path";
import assert from "node:assert/strict";

// Synthetic accounts only. Never export an invitation, grant or raw camera frame.
export async function capturePhone(page, name) {
  if (!process.env.PWA_EVAL_DIR) return;
  const overflow = await page.evaluate(
    () => document.documentElement.scrollWidth - innerWidth,
  );
  assert.ok(overflow <= 1, name + " has horizontal overflow");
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
  await page.screenshot({
    animations: "disabled",
    path: join(process.env.PWA_EVAL_DIR, name + ".png"),
    mask: [
      page.locator(
        "#invitation:visible,#grant-data:visible,#camera video:visible,#office-key:visible,#device-id:visible,#peer-details:visible",
      ),
    ],
    maskColor: "#284742",
  });
}

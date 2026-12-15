import { test, expect } from "./tauri-mock";
import {
  enterChat,
  openBobDm,
  revealComposerTools,
  BOB,
} from "./helpers/session";

test("send-time countdown expires both directions without reopening and rejects stale history", async ({
  page,
}) => {
  // Install before navigation so every timer and monotonic clock in the chat
  // owner uses the same controlled timeline.
  await page.clock.install();
  await enterChat(page);
  await openBobDm(page);
  const frozen = await page.evaluate(() => Date.now() + 1000);
  await page.clock.pauseAt(new Date(frozen));
  const expiry = page.getByTestId("composer-expiry");
  await expect(expiry).toBeHidden();
  await revealComposerTools(page);
  await expiry.click();
  await expect(page.getByRole("button", { name: "No expiry" })).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await page.getByRole("button", { name: "1 min", exact: true }).click();
  const summary = page.getByRole("button", {
    name: "Expire after send · 1 min",
  });
  await expect(summary).toBeVisible();
  await summary.click();
  await expect(
    page.getByRole("button", { name: "1 min", exact: true }),
  ).toHaveAttribute("aria-pressed", "true");
  await page.getByRole("button", { name: "No expiry" }).click();
  await expect(summary).toBeHidden();
  await expect(page.getByTestId("composer-input")).toBeFocused();
  await revealComposerTools(page);
  await expiry.click();
  await page.getByRole("button", { name: "1 min", exact: true }).click();
  await page.getByTestId("composer-input").fill("temporary outgoing message");
  await page.getByTestId("composer-send").click();
  const outgoing = page
    .getByTestId("message-bubble")
    .filter({ hasText: "temporary outgoing message" });
  await expect(outgoing.getByTestId("message-expiry")).toHaveText("1:00");
  await page.evaluate(({ account, device }) => {
    const mock = window as unknown as {
      __mockInject: (
        conv: string,
        text: string,
        who: string,
        metadata: { wall_clock: number; expires_at_ms: number },
      ) => void;
      __mockEmit: (event: string, payload: unknown) => void;
    };
    mock.__mockInject(`acc:${account}`, "temporary incoming message", device, {
      wall_clock: Date.now(),
      expires_at_ms: Date.now() + 60_000,
    });
    mock.__mockEmit("dm-received", {
      from: device,
      from_name: "Bob",
      text: "temporary incoming message",
      reply_to: null,
    });
  }, BOB);
  const incoming = page
    .getByTestId("message-bubble")
    .filter({ hasText: "temporary incoming message" });
  await expect(incoming.getByTestId("message-expiry")).toHaveText("1:00");
  await page.clock.fastForward(1000);
  await expect(outgoing.getByTestId("message-expiry")).toHaveText("0:59");
  await page.clock.fastForward(60_000);
  await expect(outgoing).toHaveCount(0);
  await expect(incoming).toHaveCount(0);
  await page.getByTestId("conversation-history-trigger").click();
  await expect(page.getByTestId("conversation-history-dialog")).toBeVisible();
  await expect(
    page.getByText("temporary outgoing message", { exact: true }),
  ).toHaveCount(0);
  await expect(
    page.getByText("temporary incoming message", { exact: true }),
  ).toHaveCount(0);
});

test("keyboard users can enter tools, dismiss expiry and continue composing", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await page.getByTestId("composer-more-tools").press("Enter");
  await expect(
    page.locator("#composer-tools button:enabled").first(),
  ).toBeFocused();
  const expiry = page.getByTestId("composer-expiry");
  await expiry.press("Enter");
  await expect(page.getByRole("button", { name: "No expiry" })).toBeFocused();
  // Simulate a responsive layout hiding the trigger while its portal is open.
  const tools = page.locator("#composer-tools");
  await tools.evaluate((el) => {
    el.style.display = "none";
  });
  await expect(page.getByRole("button", { name: "No expiry" })).toBeHidden();
  await tools.evaluate((el) => {
    el.style.removeProperty("display");
  });
  await expect(page.getByRole("button", { name: "No expiry" })).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(expiry).toBeFocused();
  await page.getByTestId("composer-emoji").press("Enter");
  await expect(page.getByTestId("composer-emoji-tab")).toBeFocused();
  await page.keyboard.press("ArrowLeft");
  await expect(page.getByTestId("composer-stickers")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("composer-emoji")).toBeFocused();
});

test("composer menus follow their summary buttons with tools expanded or collapsed", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await revealComposerTools(page);
  await page.getByTestId("composer-expiry").click();
  await page.getByRole("button", { name: "5 min", exact: true }).click();
  await page.getByTestId("composer-protection").click();
  await page.getByTestId("composer-protection-click").click();
  for (const collapsed of [false, true]) {
    if (collapsed) {
      await page.setViewportSize({ width: 760, height: 520 });
      await page.getByTestId("composer-more-tools").click();
      await expect(page.getByTestId("composer-expiry")).toBeHidden();
    }
    for (const name of [/Expire after send · 5 min/, /Click to view · Text/]) {
      const summary = page
        .getByTestId("composer")
        .getByRole("button", { name });
      await summary.click();
      const menu = page.getByRole("dialog");
      await expect(menu).toBeVisible();
      await expect
        .poll(async () => {
          const anchor = await summary.boundingBox();
          const box = await menu.boundingBox();
          if (!anchor || !box) return false;
          return (
            Math.abs(anchor.y - box.y - box.height) < 16 &&
            box.x < anchor.x + anchor.width &&
            box.x + box.width > anchor.x
          );
        })
        .toBe(true);
      await page.keyboard.press("Escape");
      await expect(summary).toBeFocused();
    }
  }
});

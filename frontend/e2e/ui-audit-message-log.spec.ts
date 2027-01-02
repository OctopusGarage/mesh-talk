import type { Locator } from "@playwright/test";
import { test, expect } from "./tauri-mock";
import { enterChat, openBobDm } from "./helpers/session";
import {
  expectMinTargetSize,
  expectNoHorizontalOverflow,
  expectVisibleFocus,
} from "./helpers/ui-audit";

test.use({ viewport: { width: 1100, height: 760 } });

test("follow-up controls preserve the compact message width", async ({
  page,
}) => {
  await page.setViewportSize({ width: 760, height: 620 });
  await enterChat(page);
  await openBobDm(page);
  await page.getByTestId("composer-input").fill("A longer message ".repeat(4));
  await page.getByTestId("composer-send").click();
  const row = page.getByTestId("message-bubble").last();
  const flag = row.getByTestId("message-flag");
  await expect(flag).toBeVisible();
  await row.hover();
  await expect(flag).toBeInViewport({ ratio: 1 });
  // Text, reply and menu share 72% of the row inside its padding. The follow-up
  // button must not take space away from that original content.
  const width = await row.evaluate((el) => {
    const style = getComputedStyle(el);
    const inner =
      el.clientWidth -
      parseFloat(style.paddingLeft) -
      parseFloat(style.paddingRight);
    const bubble = el.querySelector<HTMLElement>("[data-context-menu]")!;
    const actions = el.querySelector<HTMLElement>(
      '[data-testid="message-reply"]',
    )!.parentElement!;
    const gap = parseFloat(getComputedStyle(bubble.parentElement!).columnGap);
    return (bubble.offsetWidth + actions.offsetWidth + gap) / inner;
  });
  expect(width).toBeCloseTo(0.72, 2);
  await flag.click();
  await expect(flag).toHaveAttribute("aria-pressed", "true");
  await expectNoHorizontalOverflow(page, "compact message with follow-up");
});

test("message log actions, menus, and reaction chips stay usable", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);

  const firstBubble = page.getByTestId("message-bubble").first();
  const replyAction = firstBubble.getByTestId("message-reply");
  await expect(firstBubble.getByTestId("message-react")).toHaveCount(0);
  await firstBubble.hover();
  await expectMinTargetSize(replyAction, 32);

  await page.mouse.move(0, 0);
  await expectVisibleFocus(page, replyAction);
  await replyAction.focus();
  await expectActionRowVisible(replyAction);
  await firstBubble.locator("[data-context-menu]").click({ button: "right" });
  const reactAction = page.getByTestId("msg-react");
  await expectVisibleFocus(page, reactAction, { dismissAfter: false });
  await reactAction.click();
  await expect(page.getByTestId("reaction-picker")).toBeVisible();
  await expect(page.getByTestId("reaction-picker")).toHaveAttribute(
    "data-state",
    "open",
  );
  await page.getByTestId("reaction-option-🔥").click();
  const firstReactionChip = page.getByTestId("reaction-chip").first();
  await expect(firstReactionChip).toBeVisible();
  await expectVisibleFocus(page, firstReactionChip);
  await expectNoHorizontalOverflow(page, "message log after reaction");

  await page.getByTestId("composer-input").fill("bottom edge menu target");
  await page.getByTestId("composer-send").click();
  const edgeBubble = page.getByTestId("message-bubble").last();
  const messageText = edgeBubble.getByText("bottom edge menu target");
  await messageText.scrollIntoViewIfNeeded();
  const textBox = await messageText.boundingBox();
  expect(textBox).not.toBeNull();
  await messageText.click({
    button: "right",
    position: {
      x: Math.max(1, textBox!.width - 1),
      y: Math.max(1, textBox!.height - 1),
    },
  });
  await expect(page.getByTestId("message-context-menu")).toBeVisible();
  const menuBox = await page.getByTestId("message-context-menu").boundingBox();
  expect(menuBox).not.toBeNull();
  const viewport = page.viewportSize();
  expect(viewport).not.toBeNull();
  expect(menuBox!.x).toBeGreaterThanOrEqual(0);
  expect(menuBox!.y).toBeGreaterThanOrEqual(0);
  expect(menuBox!.x + menuBox!.width).toBeLessThanOrEqual(viewport!.width);
  expect(menuBox!.y + menuBox!.height).toBeLessThanOrEqual(viewport!.height);
});

test("adjacent messages from one sender share a timestamp only within a local day", async ({
  page,
}) => {
  // Start two minutes before midnight in the configured Asia/Tokyo timezone.
  await page.clock.install({ time: new Date("2030-03-08T23:58:00+09:00") });
  await enterChat(page);
  await openBobDm(page);
  const input = page.getByTestId("composer-input");
  for (const text of ["first grouped message", "second grouped message"]) {
    await input.fill(text);
    await page.getByTestId("composer-send").click();
  }

  const first = page
    .getByTestId("message-bubble")
    .filter({ hasText: "first grouped message" });
  const second = page
    .getByTestId("message-bubble")
    .filter({ hasText: "second grouped message" });
  await expect(first).toBeVisible();
  await expect(first.getByTestId("message-time")).toHaveCount(0);
  await expect(second.getByTestId("message-time")).toBeVisible();

  // Cross midnight while staying inside the five-minute grouping window.
  await page.clock.fastForward(130_000);
  await input.fill("first message after midnight");
  await page.getByTestId("composer-send").click();
  const nextDay = page
    .getByTestId("message-bubble")
    .filter({ hasText: "first message after midnight" });
  await expect(nextDay.getByTestId("message-time")).toBeVisible();
  await expect(second.getByTestId("message-time")).toBeVisible();
  await expect(first.getByTestId("message-time")).toHaveCount(0);
});

async function expectActionRowVisible(action: Locator) {
  await expect(action).toBeFocused();
  await expect
    .poll(
      async () =>
        action.evaluate((button) => {
          const row = button.parentElement;
          return {
            active: button === document.activeElement,
            tag: row?.tagName,
            className: row?.className,
            opacity: row ? Number(getComputedStyle(row).opacity) : 0,
          };
        }),
      {
        message: "focused action row should be opaque",
      },
    )
    .toMatchObject({ opacity: 1 });
}

test("reaction picker stays with its message when scrolling", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  const input = page.getByTestId("composer-input");
  await input.fill("scrollable history ".repeat(300));
  await page.getByTestId("composer-send").click();
  const longMessage = page.getByTestId("message-bubble").last();
  const longText = longMessage.getByText(/^scrollable history/);
  await expect(longText).toBeInViewport();
  await expect(longMessage.getByTestId("message-reply")).not.toBeInViewport();
  const bounds = await longText.boundingBox();
  const viewport = await page.getByRole("log").boundingBox();
  await page.mouse.click(bounds!.x + 30, viewport!.y + viewport!.height / 2, {
    button: "right",
  });
  await page.getByTestId("msg-react").click();
  const picker = page.getByTestId("reaction-picker");
  await expect(picker).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(picker).toHaveCount(0);

  await input.fill("reaction anchor");
  await page.getByTestId("composer-send").click();
  const log = page.getByRole("log");
  const message = log.getByText("reaction anchor", { exact: true });
  await expect(message).toBeInViewport();
  await message.click({ button: "right" });
  await page.getByTestId("msg-react").click();
  await expect(picker).toBeVisible();
  await log.hover({ position: { x: 10, y: 100 } });
  await page.mouse.wheel(0, -160);
  await expect(message).not.toBeInViewport();
  await expect(message).toBeAttached();
  await expect(picker).toHaveCount(0);
  await page.mouse.wheel(0, 160);
  await expect(message).toBeInViewport();
  await expect(picker).toHaveCount(0);
  await message.click({ button: "right" });
  await page.getByTestId("msg-react").click();
  await expect(picker).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(picker).toHaveCount(0);
});

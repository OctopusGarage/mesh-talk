import type { Locator, Page } from "@playwright/test";
import { BOB, CHANNEL, enterChat, openBobDm } from "./helpers/session";
import { selectSettingsCategory } from "./helpers/settings";
import { openSidebarMenuAction } from "./helpers/sidebar-actions";
import { expect, test } from "./tauri-mock";

async function openLayout(page: Page) {
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "appearance");
}

async function closeLayout(page: Page) {
  await page
    .getByTestId("settings-dialog")
    .getByRole("button", { name: "Close", exact: true })
    .click();
}

function choice(page: Page, group: string, option: string) {
  return page
    .getByRole("group", { name: group, exact: true })
    .getByRole("radio", { name: option, exact: true });
}

async function selectChoice(page: Page, group: string, option: string) {
  const radio = choice(page, group, option);
  await radio.check();
  await expect(radio).toBeChecked();
  await expect(radio).toBeEnabled();
}

function message(page: Page, text: string) {
  return page
    .getByRole("log", { includeHidden: true })
    .getByText(text, { exact: true });
}

function side(text: Locator) {
  return text.evaluate((el) => {
    const row = el
      .closest("[data-message-id], figure")!
      .getBoundingClientRect();
    const bubble = el.getBoundingClientRect();
    return bubble.left + bubble.right < row.left + row.right ? "left" : "right";
  });
}

function size(text: Locator) {
  return text.evaluate((el) => parseFloat(getComputedStyle(el).fontSize));
}

test("alignment, spacing and text size apply to active chats and restore from desktop settings", async ({
  page,
}) => {
  await enterChat(page, "tester", "/?data=chat-layout");
  await openBobDm(page);
  const mine = message(page, "thanks! glad to be here");
  const theirs = message(page, "hey, welcome to the mesh");
  await expect.poll(() => side(mine)).toBe("right");
  await expect.poll(() => side(theirs)).toBe("left");
  const gap = async () => {
    const [a, b] = await Promise.all([
      theirs.boundingBox(),
      mine.boundingBox(),
    ]);
    if (!a || !b) throw new Error("Missing direct messages");
    return b.y - (a.y + a.height);
  };
  const standardSize = await size(mine);
  const comfortableGap = await gap();
  const draft = page.getByTestId("composer-input");
  await draft.fill("Unsaved draft while adjusting appearance");
  await openLayout(page);
  await expect(choice(page, "My messages", "Right")).toBeChecked();
  await expect(choice(page, "Message spacing", "Comfortable")).toBeChecked();
  await expect(choice(page, "Message text size", "Standard")).toBeChecked();
  const preview = page.getByRole("figure", { name: "Preview" });
  const previewMine = preview.getByText("See you there!", { exact: true });
  await expect.poll(() => side(previewMine)).toBe("right");
  const right = choice(page, "My messages", "Right");
  await right.focus();
  await right.press("ArrowLeft");
  await expect(choice(page, "My messages", "Left")).toBeChecked();
  await expect.poll(() => side(previewMine)).toBe("left");
  await expect.poll(() => side(mine)).toBe("left");
  await selectChoice(page, "Message spacing", "Compact");
  await closeLayout(page);
  await expect.poll(() => side(mine)).toBe("left");
  await expect.poll(() => side(theirs)).toBe("right");
  await expect.poll(gap).toBeLessThan(comfortableGap);
  await openLayout(page);
  await selectChoice(page, "Message text size", "Large");
  await closeLayout(page);
  await expect.poll(() => size(mine)).toBeGreaterThan(standardSize);
  const largeSize = await size(mine);
  await openLayout(page);
  await selectChoice(page, "Message text size", "Larger");
  await closeLayout(page);
  await expect.poll(() => size(theirs)).toBeGreaterThan(largeSize);
  await expect(draft).toHaveValue("Unsaved draft while adjusting appearance");

  await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
  const channelPeer = message(page, "channel kickoff");
  const channelCarol = message(page, "Ready to join");
  await expect.poll(() => side(channelPeer)).toBe("right");
  await expect.poll(() => side(channelCarol)).toBe("right");
  const author = page
    .getByRole("article")
    .filter({ hasText: "channel kickoff" })
    .getByRole("button", { name: "bob", exact: true });
  await expect.poll(() => side(author)).toBe("right");
  await draft.fill("My channel message");
  await draft.press("Enter");
  const channelMine = message(page, "My channel message");
  await expect.poll(() => side(channelMine)).toBe("left");
  await openLayout(page);
  await selectChoice(page, "My messages", "Right");
  await closeLayout(page);
  await expect.poll(() => side(channelMine)).toBe("right");
  await expect.poll(() => side(channelPeer)).toBe("left");
  await expect.poll(() => side(channelCarol)).toBe("left");
  await expect.poll(() => side(author)).toBe("left");
  await openLayout(page);
  await selectChoice(page, "My messages", "Left");
  await closeLayout(page);

  await enterChat(page, "tester", "/?data=chat-layout");
  await openBobDm(page);
  await expect.poll(() => side(mine)).toBe("left");
  await expect.poll(() => size(mine)).toBeGreaterThan(largeSize);
  await openLayout(page);
  await expect(choice(page, "Message spacing", "Compact")).toBeChecked();
});

test("failed layout write leaves the chat and settings at the saved side", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await openLayout(page);
  await page.evaluate(() =>
    (
      window as unknown as { __mockFailNext: (command: string) => void }
    ).__mockFailNext("set_app_settings"),
  );
  await choice(page, "My messages", "Left").click();
  await expect(
    page
      .getByRole("group", { name: "My messages", exact: true })
      .getByRole("alert"),
  ).toContainText("Couldn’t save the change: My messages · Left");
  await expect(choice(page, "My messages", "Right")).toBeChecked();
  await closeLayout(page);
  await expect
    .poll(() => side(message(page, "thanks! glad to be here")))
    .toBe("right");
  await openLayout(page);
  await selectChoice(page, "My messages", "Left");
  await closeLayout(page);
  await expect
    .poll(() => side(message(page, "thanks! glad to be here")))
    .toBe("left");
});

test("layout changes preserve the latest edge and the mid-history reading position", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(({ account, device }) => {
    const mock = window as unknown as {
      __mockInject: (
        c: string,
        t: string,
        who: string,
        m: { id: string },
      ) => void;
    };
    for (let i = 0; i < 140; i++)
      mock.__mockInject(
        `acc:${account}`,
        `History ${i}: ${"Wrapping chat text. ".repeat(8)}`,
        device,
        { id: `layout-history-${i}` },
      );
  }, BOB);
  await page.getByTestId(`conversation-row-${BOB.account}`).click();
  const log = page.getByRole("log");
  const bottom = () =>
    log.evaluate((el) => el.scrollHeight - el.clientHeight - el.scrollTop);
  await expect.poll(bottom).toBeLessThanOrEqual(2);
  await expect(log.getByText(/^History 139:/)).toBeInViewport();
  await openLayout(page);
  await selectChoice(page, "Message text size", "Larger");
  await closeLayout(page);
  await expect.poll(bottom).toBeLessThanOrEqual(2);
  await expect(log.getByText(/^History 139:/)).toBeInViewport();
  await log.hover();
  await page.mouse.wheel(0, -2200);
  await expect(page.getByTestId("jump-to-latest")).toBeVisible();
  const hasVisibleHistoryRow = () =>
    log.evaluate((el) => {
      const bounds = el.getBoundingClientRect();
      return [...el.querySelectorAll<HTMLElement>("[data-message-id]")].some(
        (row) => {
          const rect = row.getBoundingClientRect();
          return rect.bottom > bounds.top && rect.top < bounds.bottom;
        },
      );
    });
  await expect.poll(hasVisibleHistoryRow).toBe(true);
  const anchor = await log.evaluate((el) => {
    const bounds = el.getBoundingClientRect();
    const row = [...el.querySelectorAll<HTMLElement>("[data-message-id]")].find(
      (r) =>
        r.getBoundingClientRect().bottom > bounds.top &&
        r.getBoundingClientRect().top < bounds.bottom,
    );
    if (!row) throw new Error("Missing visible history row");
    return {
      id: row.dataset.messageId!,
      offset: row.getBoundingClientRect().top - bounds.top,
    };
  });
  await openLayout(page);
  await selectChoice(page, "Message spacing", "Compact");
  await selectChoice(page, "Message text size", "Standard");
  await closeLayout(page);
  await expect(page.getByTestId("jump-to-latest")).toBeVisible();
  const row = log.locator(`[data-message-id="${anchor.id}"]`);
  await expect(row).toBeAttached();
  await expect
    .poll(() =>
      row.evaluate(
        (el, offset) =>
          Math.abs(
            el.getBoundingClientRect().top -
              el.closest('[role="log"]')!.getBoundingClientRect().top -
              offset,
          ),
        anchor.offset,
      ),
    )
    .toBeLessThanOrEqual(2);
});

test("Escape and Close restore the persistent settings menu button", async ({
  page,
}) => {
  await enterChat(page);
  const more = page.getByTestId("sidebar-overflow");
  await openLayout(page);
  await choice(page, "My messages", "Right").focus();
  await page.keyboard.press("Escape");
  await expect(more).toBeFocused();
  await page.keyboard.press("Enter");
  await page.getByTestId("sidebar-nav-settings").click();
  await closeLayout(page);
  await expect(more).toBeFocused();
});

test("a short desktop window shows all preview speakers beside the layout choices", async ({
  page,
}) => {
  await page.setViewportSize({ width: 760, height: 620 });
  await enterChat(page);
  await openLayout(page);
  await selectChoice(page, "Message text size", "Larger");
  const section = page.getByRole("region", { name: "Chat layout" });
  await section.evaluate((el) => el.scrollIntoView({ block: "start" }));
  const last = section.getByText("Sam", { exact: true });
  await expect
    .poll(() =>
      last.evaluate((el) => {
        const r = el.getBoundingClientRect();
        return (
          document.elementFromPoint(
            (r.left + r.right) / 2,
            (r.top + r.bottom) / 2,
          ) === el
        );
      }),
    )
    .toBe(true);
  await expect(
    section.getByRole("radio", { name: "Left", exact: true }),
  ).toBeInViewport();
});

test("narrow stacked layout offers a keyboard jump to its preview", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 520 });
  await enterChat(page);
  await openLayout(page);
  const section = page.getByRole("region", { name: "Chat layout" });
  const jump = section.getByRole("button", { name: "Preview" });
  await jump.focus();
  await jump.press("Enter");
  const preview = section.getByRole("figure", { name: "Preview" });
  await expect(preview).toBeFocused();
  await expect(preview.getByText("Sam", { exact: true })).toBeInViewport();
});

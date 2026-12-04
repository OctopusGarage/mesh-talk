import { test, expect } from "./tauri-mock";
import { BOB, CHANNEL, enterChat } from "./helpers/session";

test("short conversation names stay visible beside message times at minimum sidebar width", async ({
  page,
}) => {
  await page.addInitScript(() => {
    localStorage.setItem("mesh-talk-sidebar-width", "230");
  });
  await enterChat(page);
  await page.getByTestId(`conversation-row-${BOB.account}`).click();
  await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();

  const unread = page.getByTestId("unread-review-trigger");
  const files = page.getByTestId("sidebar-action-files");
  const [unreadBox, filesBox] = await Promise.all([
    unread.boundingBox(),
    files.boundingBox(),
  ]);
  expect(Math.abs(unreadBox!.y - filesBox!.y)).toBeLessThanOrEqual(1);
  expect(unreadBox!.x + unreadBox!.width).toBeLessThanOrEqual(filesBox!.x);
  expect(unreadBox!.height).toBeGreaterThanOrEqual(44);
  expect(filesBox!.height).toBeGreaterThanOrEqual(44);
  await page
    .locator(".sidebar-tools")
    .screenshot({ path: test.info().outputPath("sidebar-tools-row.png") });
  await unread.click();
  await expect(
    page.getByRole("dialog", { name: "Unread messages", exact: true }),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await files.click();
  await expect(page.getByTestId("files-tray")).toBeVisible();
  await page.keyboard.press("Escape");

  for (const [id, name] of [
    [BOB.account, "bob"],
    [CHANNEL.id, "team"],
  ]) {
    const row = page.getByTestId(`conversation-row-${id}`);
    const title = row.getByText(name, { exact: true });
    await expect(title).toBeVisible();
    const fits = await title.evaluate(
      (el) => el.scrollWidth <= el.clientWidth + 1,
    );
    expect(fits, `${name} should fit without being hidden by its time`).toBe(
      true,
    );
  }
});

test("conversation selection and keyboard focus paint separate targets", async ({
  page,
  browserName,
}) => {
  // macOS WebKit uses Option-Tab to include buttons with default keyboard navigation.
  const nextControl =
    browserName === "webkit" && process.platform === "darwin"
      ? "Alt+Tab"
      : "Tab";
  await enterChat(page);
  const conversation = page.getByTestId(`conversation-row-${BOB.account}`);
  const row = page.locator(".conversation-row").filter({ has: conversation });
  const avatar = page.getByTestId(`contact-profile-${BOB.account}`);
  const actions = page.getByTestId(`conversation-actions-${BOB.account}`);

  await conversation.click();
  await expect(conversation).toHaveAttribute("aria-current", "true");
  await expect(row).toHaveCSS("outline-style", "none");
  await expect(conversation).toHaveCSS("box-shadow", "none");

  await avatar.focus();
  for (const forcedColors of ["none", "active"] as const) {
    await page.emulateMedia({ forcedColors });
    await page.keyboard.press(nextControl);
    await expect(conversation).toBeFocused();
    await expect(row).toHaveCSS("outline-width", "2px");
    await expect(row).toHaveCSS("outline-offset", "-2px");
    await expect(conversation).toHaveCSS("outline-style", "none");
    await expect(conversation).toHaveCSS("box-shadow", "none");

    await page.keyboard.press(nextControl);
    await expect(actions).toBeFocused();
    await expect(row).toHaveCSS("outline-style", "none");
    if (forcedColors === "active") {
      await expect(actions).toHaveCSS("outline-style", "solid");
    } else {
      await expect(actions).toHaveCSS("outline-style", "none");
      await expect(actions).toHaveCSS(
        "box-shadow",
        /rgb\([^)]+\) 0px 0px 0px 2px/,
      );
    }
    await avatar.focus();
  }
});

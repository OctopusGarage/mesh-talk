import { test, expect } from "./tauri-mock";
import {
  BOB,
  CAROL,
  CHANNEL,
  enterChat,
  waitForChatShell,
} from "./helpers/session";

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

test("compact shortcuts leave room for conversations and folded contacts leave keyboard navigation", async ({
  page,
}) => {
  await enterChat(page);
  const nav = page.getByTestId("conversation-nav");
  for (const height of [520, 620, 720, 800]) {
    await page.setViewportSize({ width: 760, height });
    const box = await nav.boundingBox();
    expect(box!.height).toBeGreaterThanOrEqual(height - 320);
    const header = page.getByTestId("self-identity");
    expect(
      await header.evaluate((el) => el.scrollHeight <= el.clientHeight),
    ).toBe(true);
  }
  const toggle = page.getByTestId("direct-messages-toggle");
  const offline = page.getByTestId("offline-contacts-toggle");
  await offline.click();
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await expect(offline).toBeHidden();
  await expect(
    page.getByTestId(`conversation-row-${BOB.account}`),
  ).toBeHidden();
  const group = page.getByTestId(`conversation-row-${CHANNEL.id}`);
  await expect(group).toHaveAttribute("data-nav-position", "1");
  await expect(group).toBeInViewport();
  await toggle.press("Enter");
  await expect(offline).toHaveAttribute("aria-expanded", "true");
  await expect(
    page.getByTestId(`conversation-row-${BOB.account}`),
  ).toBeVisible();
});

test("personal chat collapses independently, keeps a shortcut and retries a failed save", async ({
  page,
}) => {
  await page.setViewportSize({ width: 760, height: 520 });
  await page.addInitScript(() =>
    localStorage.setItem("mesh-talk-sidebar-width", "230"),
  );
  await enterChat(page);
  const toggle = page.getByTestId("personal-toggle");
  const self = page.getByTestId("conversation-row-acc_self_aaaa1111");
  const bob = page.getByTestId(`conversation-row-${BOB.account}`);
  const shortcut = page.getByTestId("personal-shortcut");
  await expect(self).toBeVisible();
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await page.evaluate(() => {
    const ipc = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = ipc.invoke;
    let fail = true;
    ipc.invoke = async (cmd, args) => {
      if (
        cmd === "set_app_settings" &&
        (args.patch as { personal_chat_collapsed?: boolean })
          ?.personal_chat_collapsed &&
        fail
      ) {
        fail = false;
        throw new Error("disk full");
      }
      return invoke(cmd, args);
    };
  });
  await toggle.click();
  await expect(
    page.getByText("Couldn’t save the sidebar layout. Try again."),
  ).toBeVisible();
  await expect(self).toBeVisible();
  await toggle.press("Enter");
  await expect(shortcut).toBeVisible();
  await expect(toggle).toBeFocused();
  const direct = page.getByTestId("direct-messages-toggle");
  const label = direct.locator("span").first();
  const checkHeading = async () => {
    const title = await label.boundingBox();
    const arrow = await direct.locator("svg").boundingBox();
    expect(title!.height).toBeLessThan(20);
    expect(arrow!.x - (title!.x + title!.width)).toBeLessThanOrEqual(8);
    const sidebar = await page.getByTestId("sidebar").boundingBox();
    const button = await toggle.boundingBox();
    expect(sidebar!.width).toBe(230);
    expect(button!.x).toBeGreaterThanOrEqual(sidebar!.x);
    expect(button!.x + Math.max(32, button!.width)).toBeLessThanOrEqual(
      sidebar!.x + sidebar!.width,
    );
    await expect(direct).toHaveAccessibleName("Direct messages");
  };
  await checkHeading();
  // Exercise wider text even on hosts with narrow system fonts.
  const wideFont = await page.addStyleTag({
    content:
      '[data-testid="direct-messages-toggle"] > span:first-child { letter-spacing: 2px !important; }',
  });
  await checkHeading();
  await expect(label).toHaveAttribute("title", "Direct messages");
  await wideFont.evaluate((node) => {
    node.parentNode?.removeChild(node);
  });
  await shortcut.hover();
  await expect(page.getByRole("tooltip")).toHaveText("Message Yourself");
  await page.mouse.move(400, 300);
  await expect(self).toHaveCount(0);
  await expect(bob).toHaveAttribute("data-nav-position", "1");
  await expect(page.getByTestId("direct-messages-toggle")).toHaveAttribute(
    "aria-expanded",
    "true",
  );
  await bob.press("ArrowDown");
  await expect(
    page.getByTestId(`conversation-row-${CHANNEL.id}`),
  ).toBeFocused();
  await page.getByTestId("sidebar-overflow").click();
  await page.getByTestId("sidebar-sign-out").click();
  await page.getByTestId("login-tab-signin").click();
  await page.getByTestId("login-username").fill("tester");
  await page.getByTestId("login-password").fill("password123");
  await page.getByTestId("login-submit").click();
  await waitForChatShell(page);
  await expect(shortcut).toBeVisible();
  await expect(self).toHaveCount(0);
  await page
    .getByTestId("sidebar")
    .screenshot({ path: test.info().outputPath("personal-compact.png") });
  await shortcut.click();
  await expect(shortcut).toHaveAttribute("aria-current", "true");
  await expect(self).toHaveCount(0);
  await toggle.press("Enter");
  await expect(self).toHaveAttribute("aria-current", "true");
  await expect(toggle).toBeFocused();
  await expect(bob).toHaveAttribute("data-nav-position", "2");
  await expect(shortcut).toHaveCount(0);
  await toggle.click();
  await expect(shortcut).toBeVisible();
  await page.mouse.move(400, 300);
  await expect(page.getByRole("tooltip")).toBeHidden();
  await expect(toggle).not.toBeFocused();
});

test("single-line direct messages open from both edges of the row", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId("offline-contacts-toggle").click();
  const contact = page.getByTestId(`conversation-row-${CAROL.account}`);
  const row = page.locator(".conversation-row").filter({ has: contact });
  for (const edge of ["bottom", "top"]) {
    await page.getByTestId(`conversation-row-${BOB.account}`).click();
    await expect(contact).toBeVisible();
    const box = await row.boundingBox();
    await row.click({
      position: { x: box!.width / 2, y: edge === "top" ? 4 : box!.height - 4 },
    });
    await expect(contact).toHaveAttribute("aria-current", "true");
  }
});

test("DM avatar, name and menu retain their own pointer targets", async ({
  page,
}) => {
  await enterChat(page);
  const contact = page.getByTestId(`conversation-row-${BOB.account}`);
  await contact.getByText("bob", { exact: true }).hover();
  await page.getByTestId(`contact-profile-${BOB.account}`).click();
  await expect(page.getByTestId("member-profile-dialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await contact.hover();
  await page.getByTestId(`conversation-actions-${BOB.account}`).click();
  await expect(
    page.getByTestId(`conversation-rename-${BOB.account}`),
  ).toBeVisible();
  await expect(contact).not.toHaveAttribute("aria-current", "true");
});

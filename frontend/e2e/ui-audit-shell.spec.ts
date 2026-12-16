import { expect, test } from "./tauri-mock";
import { openSidebarMenuAction } from "./helpers/sidebar-actions";
import { enterChat, BOB, CAROL } from "./helpers/session";
import {
  expectElementsWithin,
  expectMinTargetSize,
  expectNoHorizontalOverflow,
  expectVisibleFocus,
} from "./helpers/ui-audit";

test.use({ viewport: { width: 1100, height: 760 } });

test("app shell stays fixed while inner panes retain their scroll areas", async ({
  page,
}) => {
  await enterChat(page);

  const layout = await page.evaluate(() => {
    const html = getComputedStyle(document.documentElement);
    const body = getComputedStyle(document.body);
    const nav = document.querySelector('[data-testid="sidebar"] nav');
    if (!nav) throw new Error("Sidebar navigation missing");
    return {
      htmlOverflow: html.overflowY,
      bodyOverflow: body.overflowY,
      htmlOverscroll: html.overscrollBehaviorY,
      bodyOverscroll: body.overscrollBehaviorY,
      navOverflow: getComputedStyle(nav).overflowY,
    };
  });

  expect(layout).toEqual({
    htmlOverflow: "hidden",
    bodyOverflow: "hidden",
    htmlOverscroll: "none",
    bodyOverscroll: "none",
    navOverflow: "auto",
  });
});

test("shell and sidebar meet baseline layout and interaction invariants", async ({
  page,
}) => {
  await enterChat(page);

  await expectNoHorizontalOverflow(page, "chat shell");
  await expect(page.getByTestId("sidebar-action-search")).toHaveText(
    "Search messages",
  );
  const files = page.getByTestId("sidebar-action-files");
  await expect(files).toHaveText("Received");
  await expect(files).toHaveAccessibleName("Received files");
  await expect(files).toHaveAttribute("title", "Received files");
  await expect(page.getByTestId("lan-online-count")).toHaveText("1", {
    useInnerText: true,
  });
  await expect(page.getByTestId("lan-online-count")).toHaveAttribute(
    "aria-label",
    "People observed online by this client: 1",
  );
  await page.getByTestId("sidebar-overflow").click();
  await expect(page.getByTestId("sidebar-nav-connection")).toHaveText(
    "Connection",
  );
  await expect(page.getByTestId("sidebar-nav-settings")).toHaveText("Settings");
  await openSidebarMenuAction(page, "sidebar-nav-connection");
  await expect(page.getByTestId("diagnostics-dialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await expect(page.getByTestId("settings-dialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("sidebar-overflow-menu")).toBeHidden();
  await page.getByRole("button", { name: "New channel" }).click();
  await expect(page.getByTestId("create-channel-dialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await expectMinTargetSize(
    page.getByTestId("sidebar-action-search"),
    32,
    "sidebar search",
  );
  await expectMinTargetSize(
    page.getByTestId("sidebar-action-files"),
    32,
    "received files",
  );
  await expectElementsWithin(
    page,
    '[data-testid^="conversation-row-"]',
    '[data-testid="sidebar"]',
  );

  await page.getByTestId(`conversation-row-${BOB.account}`).hover();
  await expectVisibleFocus(page, page.getByTestId("sidebar-overflow"));
  await expectMinTargetSize(
    page.getByTestId(`conversation-actions-${BOB.account}`),
    32,
    "conversation actions",
  );
  await page.getByTestId(`conversation-actions-${BOB.account}`).click();
  for (const id of [
    "open-profile",
    "sidebar-overflow",
    `conversation-rename-${BOB.account}`,
    `conversation-pin-${BOB.account}`,
  ]) {
    await expectMinTargetSize(page.getByTestId(id), 32, id);
  }

  await expect(
    page.getByTestId(`conversation-rename-${BOB.account}`),
  ).toHaveAttribute("aria-label", /bob/i);
  await expect(
    page.getByTestId(`conversation-pin-${BOB.account}`),
  ).toHaveAttribute("aria-label", /bob/i);
  await expectVisibleFocus(
    page,
    page.getByTestId(`conversation-rename-${BOB.account}`),
  );
  await page.getByTestId(`conversation-actions-${BOB.account}`).click();
  await expectVisibleFocus(
    page,
    page.getByTestId(`conversation-pin-${BOB.account}`),
  );
  await page.keyboard.press("Escape");
  const conversation = page.getByTestId(`conversation-row-${BOB.account}`);
  await page.getByTestId(`contact-profile-${BOB.account}`).focus();
  await page.keyboard.press("Tab");
  await expect(conversation).toBeFocused();
  const row = page.locator(".conversation-row").filter({ has: conversation });
  await expect(row).toHaveCSS("outline-style", "solid");
  await expect(row).toHaveCSS("outline-width", "2px");

  await page.getByTestId(`conversation-row-${BOB.account}`).click();
  await expect(
    page.getByTestId(`conversation-row-${BOB.account}`),
  ).toContainText("thanks! glad to be here");
});

test("sidebar files stay on one line and connection and settings remain in the footer menu", async ({
  page,
}) => {
  await page.addInitScript(() => {
    localStorage.setItem("mesh-talk-sidebar-width", "230");
  });
  await page.setViewportSize({ width: 760, height: 520 });
  await enterChat(page);

  const files = page.getByTestId("sidebar-action-files");
  await expect(files).toBeVisible();
  const fileLabel = await files
    .locator(".sidebar-tool-label")
    .evaluate((label) => ({
      content: label.scrollWidth,
      box: label.clientWidth,
    }));
  expect(fileLabel.content).toBeLessThanOrEqual(fileLabel.box + 1);

  await page.getByTestId("sidebar-overflow").click();
  const menu = page.getByTestId("sidebar-overflow-menu");
  for (const id of [
    "sidebar-nav-connection",
    "sidebar-nav-settings",
    "sidebar-action-link",
    "sidebar-action-about",
  ]) {
    await expect(menu.getByTestId(id)).toBeVisible();
  }
});

test("stranded prompt dismiss target meets interaction invariants", async ({
  page,
}) => {
  await page.clock.install();
  await enterChat(page);

  await page.evaluate(
    ({ bob, carol }) => {
      const setPresence = (
        window as unknown as {
          __mockSetPresence?: (
            next: Record<
              string,
              { online: boolean; last_seen_secs: number | null }
            >,
          ) => void;
        }
      ).__mockSetPresence;
      if (!setPresence) throw new Error("__mockSetPresence is not installed");
      setPresence({
        [bob]: { online: false, last_seen_secs: 120 },
        [carol]: { online: false, last_seen_secs: 120 },
      });
    },
    { bob: BOB.account, carol: CAROL.account },
  );

  await page.clock.runFor(25_000);

  await expectMinTargetSize(
    page.getByTestId("stranded-dismiss"),
    32,
    "stranded-dismiss",
  );
  await expect(page.getByTestId("stranded-dismiss")).toHaveAttribute(
    "aria-label",
    "Dismiss",
  );
  await expectVisibleFocus(page, page.getByTestId("stranded-dismiss"));
});

for (const language of [
  "en",
  "es",
  "ja",
  "zh-Hans",
  "zh-Hant",
  "yue",
  "pt-BR",
  "ko",
]) {
  test(`sidebar actions fit in ${language}`, async ({ page }) => {
    await page.addInitScript((nextLanguage) => {
      localStorage.setItem("mesh-talk-lang", nextLanguage);
      localStorage.setItem("mesh-talk-sidebar-width", "230");
    }, language);
    await enterChat(page);
    const labels = page.getByTestId("sidebar-shortcuts").locator("button span");
    await expect(labels).toHaveCount(4);
    for (const label of await labels.all()) {
      expect(
        await label.evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
      ).toBe(true);
    }
    const marks = page.locator('[data-testid="sidebar"] svg[data-stage]');
    await expect(marks).toHaveCount(3);
    for (const mark of await marks.all()) {
      expect(
        await mark.evaluate((icon) => {
          const name = icon.previousElementSibling as HTMLElement;
          return (
            name.scrollWidth <= name.clientWidth + 1 &&
            name.getBoundingClientRect().height <= 21
          );
        }),
        language + " stage mark crowds the feature name",
      ).toBe(true);
    }
    const toggle = page.getByTestId("offline-contacts-toggle");
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await expectMinTargetSize(toggle, 32, "offline contacts");
    await expectElementsWithin(
      page,
      '[data-testid="offline-contacts-toggle"]',
      '[data-testid="conversation-nav"]',
    );
    const bounds = await page.evaluate(() => {
      const sidebar = document.querySelector('[data-testid="sidebar"]');
      const search = document.querySelector(
        '[data-testid="sidebar-action-search"]',
      );
      const searchLabel = search?.querySelector("span");
      const files = document.querySelector(
        '[data-testid="sidebar-action-files"]',
      );
      if (!sidebar || !search || !searchLabel || !files)
        throw new Error("Sidebar action missing");
      return {
        sidebar: sidebar.getBoundingClientRect().right,
        search: search.getBoundingClientRect().right,
        searchLabelFits: searchLabel.scrollWidth <= searchLabel.clientWidth + 1,
        files: files.getBoundingClientRect().right,
      };
    });
    expect(
      bounds.search,
      `${language}: search exceeds sidebar`,
    ).toBeLessThanOrEqual(bounds.sidebar + 0.5);
    expect(
      bounds.files,
      `${language}: files exceeds sidebar`,
    ).toBeLessThanOrEqual(bounds.sidebar + 0.5);
    expect(bounds.searchLabelFits, `${language}: search label is clipped`).toBe(
      true,
    );
  });
}

test("stage icons explain themselves on hover and focus without changing navigation", async ({
  page,
  browserName,
}) => {
  const tab =
    browserName === "webkit" && process.platform === "darwin"
      ? "Alt+Tab"
      : "Tab";
  await page.addInitScript(() =>
    localStorage.setItem("mesh-talk-sidebar-width", "230"),
  );
  await enterChat(page);
  const sidebar = page.getByTestId("sidebar");
  const tip = page.getByRole("tooltip");
  for (const [name, label, stage, hint] of [
    ["Nearby posts", "Nearby", "experimental", "may change or disappear"],
    ["Moments", "Moments", "experimental", "may change or disappear"],
    ["My drive", "Drive", "preview", "still being refined"],
  ]) {
    const action = sidebar.getByRole("button", { name, exact: true });
    await expect(action).toHaveText(label);
    await expect(
      action.locator('svg[data-stage="' + stage + '"]'),
    ).toBeVisible();
    await action.click();
    const dialog = page.getByRole("dialog", { name, exact: true });
    await expect(dialog).toBeVisible();
    await expect(tip).toHaveCount(0);
    await dialog.getByRole("button", { name: "Close", exact: true }).click();
    await expect(action).toBeFocused();
    await expect(tip).toHaveCount(0);
    await action.hover();
    await expect(tip).toContainText(hint);
    await page.mouse.move(720, 370);
    await expect(tip).toHaveCount(0);
    await page.keyboard.press("Shift+" + tab);
    await page.keyboard.press(tab);
    await expect(action).toBeFocused();
    await expect(tip.filter({ hasText: name })).toContainText(hint);
    await page.keyboard.press("Escape");
    await expect(tip).toHaveCount(0);
    await expect(action).toBeFocused();
    await expect(page.getByRole("dialog")).toHaveCount(0);
  }
  await page.keyboard.press("Enter");
  await expect(page.getByRole("dialog")).toBeVisible();
  await expect(tip).toHaveCount(0);
});

test("settings and contact verification use the same keyboard hint behavior", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId(`conversation-row-${BOB.account}`).click();
  const verify = page.getByTestId("verify-trigger");
  await expect(verify).toHaveText("");
  await verify.focus();
  const tip = page.getByRole("tooltip");
  await expect(tip).toContainText("Verify contact");
  await page.keyboard.press("Escape");
  await expect(tip).toHaveCount(0);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  const row = page.locator("#setting-early-access-forum");
  await row.focus();
  await expect(tip).toContainText("Experimental");
  await page.keyboard.press("Escape");
  await expect(tip).toHaveCount(0);
  await expect(row).toBeVisible();
  await expect(row).toBeFocused();
});

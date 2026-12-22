import { selectSettingsCategory } from "./helpers/settings";
import type { Locator, Page } from "@playwright/test";
import { expect, test } from "./tauri-mock";
import { openSidebarMenuAction } from "./helpers/sidebar-actions";
import { enterChat, BOB, CAROL, CHANNEL } from "./helpers/session";
import {
  expectElementsWithin,
  expectMinTargetSize,
  expectNoHorizontalOverflow,
  expectVisibleFocus,
} from "./helpers/ui-audit";

test.use({ viewport: { width: 1100, height: 760 } });

async function expectStageBadges(page: Page) {
  const shortcuts = page.getByTestId("sidebar-shortcuts");
  await expect(
    shortcuts.locator("[data-tool] svg:not([data-stage])"),
  ).toHaveCount(5);
  const badges = shortcuts.locator("svg[data-stage]");
  await expect(badges).toHaveCount(3);
  for (const badge of await badges.all()) {
    await expect(badge).toBeVisible();
    await expect(badge).toHaveAttribute("aria-hidden", "true");
    const bounds = await badge.evaluate((mark) => {
      const button = mark.closest("button")!.getBoundingClientRect();
      const icon = mark.previousElementSibling!.getBoundingClientRect();
      const box = mark.getBoundingClientRect();
      return {
        size: box.width,
        inside: box.top >= button.top && box.right <= button.right,
        corner:
          box.top < icon.top && box.left < icon.right && box.right > icon.right,
        offset: Math.abs(
          icon.left + icon.width / 2 - button.left - button.width / 2,
        ),
      };
    });
    expect(bounds.size).toBe(10);
    expect(bounds.inside).toBe(true);
    expect(bounds.corner).toBe(true);
    expect(bounds.offset).toBeLessThan(1);
  }
}

async function expectReadingSize(text: Locator, pixels: number) {
  await expect(text).toHaveCSS("font-size", `${pixels}px`);
  await expect(text).toHaveCSS("line-height", `${pixels * 1.5}px`);
}

for (const [option, pixels] of [
  ["Standard", 15],
  ["Large", 16],
  ["Larger", 18],
] as const) {
  test(`reading size ${option} matches the preview and leaves the composer stable`, async ({
    page,
  }) => {
    const route = "/?data=chat-layout";
    await enterChat(page, "tester", route);
    const direct = page.getByTestId(`conversation-row-${BOB.account}`);
    await direct.click();
    const input = page.getByTestId("composer-input");
    await input.fill("Unsent draft");
    await openSidebarMenuAction(page, "sidebar-nav-settings");
    await selectSettingsCategory(page, "appearance");
    const dialog = page.getByTestId("settings-dialog");
    const group = dialog.getByRole("group", {
      name: "Message text size",
      exact: true,
    });
    const radio = group.getByRole("radio", { name: option, exact: true });
    const samples = dialog.locator("#chat-layout-preview p");
    await expect(samples).toHaveCount(3);
    if (option === "Large") {
      await page.evaluate(() =>
        (
          window as unknown as { __mockFailNext: (command: string) => void }
        ).__mockFailNext("set_app_settings"),
      );
      const standard = group.getByRole("radio", { name: "Standard" });
      await standard.focus();
      await standard.press("ArrowRight");
      await expect(radio).toBeFocused();
      await expect(radio).toHaveCSS("outline-style", "solid");
      await expect(group.getByRole("alert")).toContainText(
        "Couldn’t save the change: Message text size · Large",
      );
      await expect(
        group.getByRole("radio", { name: "Standard" }),
      ).toBeChecked();
      await expectReadingSize(samples.first(), 15);
      await radio.press("Space");
    }
    if (option !== "Large") await radio.check();
    await expect(radio).toBeChecked();
    await expect(radio).toBeEnabled();
    await expect(group.getByRole("alert")).toHaveCount(0);
    for (const sample of await samples.all())
      await expectReadingSize(sample, pixels);
    await dialog.getByRole("button", { name: "Close", exact: true }).click();
    await expect(input).toHaveValue("Unsent draft");
    const log = page.getByRole("log");
    await expectReadingSize(log.getByText("hey, welcome to the mesh"), pixels);
    await expect(input).toHaveCSS("font-size", "15px");
    await expect(input).toHaveCSS("line-height", "24px");
    await enterChat(page, "tester", route);
    await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
    await expectReadingSize(log.getByText("channel kickoff"), pixels);
    await expect(input).toHaveCSS("font-size", "15px");
  });
}

test("compact rows keep long names, mentions and announcements inside the unread row", async ({
  page,
}) => {
  await page.addInitScript(() =>
    localStorage.setItem("mesh-talk-sidebar-width", "230"),
  );
  await enterChat(page);
  const name = "产品体验 Design review and release planning";
  await page.evaluate(
    async ({ id, name }) => {
      const path = "/src/store/chat.ts";
      const { useChat } = await import(/* @vite-ignore */ path);
      const { channels, ledger, unread } = useChat.getState();
      const key = `channel:${id}`;
      useChat.setState({
        channels: channels.map((c: { channel_id: string }) =>
          c.channel_id === id
            ? {
                ...c,
                name,
                metadata: {
                  announcement: {
                    content: "Schedule",
                    author: "bob",
                    revision: "r1",
                  },
                },
              }
            : c,
        ),
        ledger: {
          ...ledger,
          [key]: {
            mention: { seen: false, suppressed: false, mentioned: true },
          },
        },
        unread: { ...unread, [key]: 42 },
      });
    },
    { id: CHANNEL.id, name },
  );
  const row = page.getByTestId(`conversation-row-${CHANNEL.id}`);
  await expect(
    row.locator("..").getByText("42", { exact: true }),
  ).toBeVisible();
  const labels = [
    row.getByText(name, { exact: true }),
    row.getByText("[Mentioned you]", { exact: true }),
    row.getByText("New announcement", { exact: true }),
  ];
  for (const label of labels) {
    await expect(label).toBeVisible();
    await expect(label).toHaveCSS("text-overflow", "ellipsis");
    expect(await label.evaluate((el) => el.clientWidth)).toBeGreaterThan(20);
  }
  await expect(
    row.locator("div[title]").filter({ hasText: "New announcement" }),
  ).toHaveAttribute("title", /Mentioned you.*New announcement/);
  expect(
    await row.evaluate((el) => el.scrollWidth - el.clientWidth),
  ).toBeLessThanOrEqual(1);
});

test("enlarged sign-in controls fit a short desktop window", async ({
  page,
}) => {
  await page.setViewportSize({ width: 760, height: 520 });
  await page.goto("/");
  await page.evaluate(() => (document.documentElement.style.fontSize = "20px"));
  await page.getByTestId("login-tab-signin").click();
  for (const id of ["login-username", "login-password", "login-submit"]) {
    const control = page.getByTestId(id);
    await control.scrollIntoViewIfNeeded();
    await expect(control).toBeInViewport({ ratio: 1 });
    expect(
      await control.evaluate((el) =>
        Math.max(
          el.scrollWidth - el.clientWidth,
          el.scrollHeight - el.clientHeight,
        ),
      ),
    ).toBeLessThanOrEqual(1);
  }
});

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
    const shortcuts = page.getByTestId("sidebar-shortcuts");
    await page.setViewportSize({ width: 1320, height: 760 });
    await expect(shortcuts).toHaveAttribute("data-navigation", "labels");
    const buttons = shortcuts.locator("[data-tool]");
    await expect(buttons).toHaveCount(5);
    await expectStageBadges(page);
    for (const button of await buttons.all()) {
      await expect(button).toHaveAccessibleName(/.+/);
      await expect(button.locator(":scope > span:last-child")).toBeVisible();
      await expectMinTargetSize(button, 40, "compact shortcut");
    }
    await expect(page.getByTestId("connection-status")).toHaveCount(0);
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

test("Favorites keeps its name and hint as the sidebar resizes", async ({
  page,
}) => {
  await page.addInitScript(() =>
    localStorage.setItem("mesh-talk-sidebar-width", "230"),
  );
  await enterChat(page);
  const sidebar = page.getByTestId("sidebar");
  await page
    .getByRole("button", { name: "Expand navigation", exact: true })
    .click();
  const favorites = page.getByTestId("sidebar-shortcuts").getByRole("button", {
    name: "Favorites",
    exact: true,
  });
  await expect(favorites.locator("span")).toBeVisible();
  await sidebar.screenshot({ path: test.info().outputPath("narrow.png") });
  await favorites.hover();
  await expect(page.getByRole("tooltip")).toHaveText("Favorites");
  await favorites.click();
  await expect(page.getByTestId("message-favorites")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(favorites).toBeFocused();
  await expect(page.getByRole("tooltip")).toHaveCount(0);
  const handle = page.getByTestId("sidebar-resize-handle");
  for (let i = 0; i < 4; i++) await handle.press("ArrowRight");
  await expect(favorites.locator("span")).toBeVisible();
  await expectStageBadges(page);
  await sidebar.screenshot({ path: test.info().outputPath("wide.png") });
});

test("cancelling a delayed shortcut restores keyboard focus", async ({
  page,
}) => {
  let release!: () => void;
  const gate = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route("**/FavoritesContents.tsx*", async (route) => {
    await gate;
    await route.continue();
  });
  try {
    await enterChat(page);
    const trigger = page.getByTestId("open-message-favorites");
    await trigger.press("Enter");
    await expect(
      page
        .getByRole("region", { name: "Favorites" })
        .getByRole("button", { name: "Back" }),
    ).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(trigger).toBeFocused();
    await expect(page.getByRole("tooltip")).toHaveCount(0);
  } finally {
    release();
  }
});

test.describe("touch sidebar", () => {
  test.use({ hasTouch: true });
  test("shortcuts keep visible labels on narrow touch devices", async ({
    page,
  }) => {
    await page.addInitScript(() =>
      localStorage.setItem("mesh-talk-sidebar-width", "230"),
    );
    await enterChat(page);
    await expectStageBadges(page);
    const labels = page
      .getByTestId("sidebar-shortcuts")
      .locator("button > span:last-child");
    await expect(labels).toHaveCount(5);
    for (const label of await labels.all()) {
      await expect(label).toBeVisible();
      expect(
        await label.evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
      ).toBe(true);
    }
  });
});

test("shortcut hints explain feature stages on hover and focus without changing navigation", async ({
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
  const sidebar = page.getByTestId("sidebar-shortcuts");
  const tip = page.getByRole("tooltip");
  for (const [name, label, stage, hint] of [
    ["Forum", "Forum", "experimental", "may change or disappear"],
    ["Moments", "Moments", "experimental", "may change or disappear"],
    ["My drive", "Drive", "preview", "still being refined"],
  ]) {
    const action = sidebar.getByRole("button", { name, exact: true });
    await expect(action).toHaveText(label);
    await expect(action.locator(`svg[data-stage="${stage}"]`)).toBeVisible();
    await action.click();
    const dialog = page.getByRole(name === "Forum" ? "main" : "region", {
      name,
      exact: true,
    });
    await expect(dialog).toBeVisible();
    await expect(
      dialog.locator('h2 svg[data-stage="' + stage + '"]'),
    ).toBeVisible();
    await expect(tip).toHaveCount(0);
    await page.keyboard.press("Escape");
    await expect(action).toBeFocused();
    await expect(tip).toHaveCount(0);
    await page.mouse.move(720, 370);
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
  await expect(page.getByRole("region", { name: "My drive" })).toBeVisible();
  await expect(tip).toHaveCount(0);
});

test("settings and contact verification use the same keyboard hint behavior", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId(`conversation-row-${BOB.account}`).click();
  await page.getByTestId("conversation-more").click();
  const verify = page.getByTestId("verify-trigger");
  await expect(verify).toHaveText("Verify contact");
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

test("workspace navigation collapses independently, can be hidden and restored from the keyboard", async ({
  page,
  browserName,
}) => {
  const tab =
    browserName === "webkit" && process.platform === "darwin"
      ? "Alt+Tab"
      : "Tab";
  await enterChat(page);
  const rail = page.getByTestId("sidebar-shortcuts");
  const sidebar = page.getByTestId("sidebar");
  await expect(rail).toHaveAttribute("data-navigation", "icons");
  await expect(rail).toHaveCSS("width", "48px");
  await expectStageBadges(page);
  const before = await sidebar.boundingBox();
  await page.getByRole("button", { name: "Hide conversation list" }).click();
  await expect(sidebar).toBeHidden();
  await expect(rail).toHaveCSS("width", "48px");
  const enterFocus = page.getByRole("button", { name: "Enter focus mode" });
  await expect(enterFocus).not.toHaveAttribute("aria-keyshortcuts", /Shift/);
  await enterFocus.press("Enter");
  await expect(rail).toHaveAttribute("data-navigation", "hidden");
  await expect(
    page.getByRole("button", { name: "Exit focus mode" }),
  ).toHaveAttribute("aria-keyshortcuts", "Control+Shift+B Meta+Shift+B");
  await page.keyboard.press("Control+Shift+B");
  await expect(rail).toHaveAttribute("data-navigation", "icons");
  await expect(sidebar).toBeHidden();
  await page.getByRole("button", { name: "Show conversation list" }).click();
  await expect(sidebar).toBeVisible();
  await rail
    .getByRole("button", { name: "Expand navigation", exact: true })
    .click();
  await expect(rail).toHaveCSS("width", "72px");
  await expect(
    rail.locator('[data-tool="forum"] > span:last-child'),
  ).toBeVisible();
  await rail
    .getByRole("button", { name: "Navigation bar", exact: true })
    .click();
  const picker = page.locator("[data-navigation-menu] select");
  const expectFlatPicker = async () => {
    await expect(picker).toBeFocused();
    await expect(picker).toHaveCSS("outline-style", "none");
    await expect(picker).toHaveCSS("box-shadow", "none");
    await expect(picker).toHaveCSS("border-width", "0px");
  };
  await expectFlatPicker();
  await picker.click();
  const choices = page.getByRole("menuitemradio");
  await expect(choices).toHaveCount(4);
  await expect(choices.nth(1)).toHaveAttribute("aria-checked", "true");
  await expect(choices.nth(1)).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(choices.nth(2)).toBeFocused();
  await expect(choices.nth(2)).toHaveCSS("outline-style", "none");
  await expect(choices.nth(2)).toHaveCSS("box-shadow", "none");
  await expect(choices.nth(2)).toHaveCSS("border-width", "0px");
  await page.keyboard.press("Escape");
  await expectFlatPicker();
  await page.keyboard.press(tab);
  const hide = page.getByRole("button", {
    name: "Hide navigation",
    exact: true,
  });
  await expect(hide).toBeFocused();
  await expect(hide).toHaveCSS("outline-style", "none");
  await page.keyboard.press("Shift+" + tab);
  await expectFlatPicker();
  await expect(picker).not.toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
  await picker.press("ArrowDown");
  await choices.nth(2).click();
  await expect(rail).toHaveAttribute("data-navigation", "icons");
  await rail
    .getByRole("button", { name: "Navigation bar", exact: true })
    .click();
  await picker.press("Enter");
  await expect(choices.nth(2)).toBeFocused();
  await page.keyboard.press("ArrowUp");
  await expect(choices.nth(1)).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(rail).toHaveAttribute("data-navigation", "labels");
  await rail
    .getByRole("button", { name: "Navigation bar", exact: true })
    .click();
  await page
    .getByRole("button", { name: "Hide navigation", exact: true })
    .click();
  const trigger = rail.getByRole("button", { name: "Show navigation" });
  await expect(trigger).toBeVisible();
  await expect(rail).toHaveCSS("width", "0px");
  await trigger.press("Enter");
  const menu = page.locator("[data-navigation-menu]");
  await expect(
    menu.getByRole("button", { name: "Forum", exact: true }),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(menu).toHaveCount(0);
  await expect(trigger).toBeFocused();
  await trigger.click();
  await menu.getByRole("button", { name: "Forum", exact: true }).click();
  await expect(page.getByRole("main", { name: "Forum" })).toBeVisible();
  await expect(menu).toHaveCount(0);
  await trigger.click();
  await menu.getByRole("button", { name: "Chat", exact: true }).click();
  await expect(sidebar).toBeVisible();
  expect((await sidebar.boundingBox())?.width).toBe(before?.width);
  await page.keyboard.press("Control+Shift+B");
  await expect(rail).toHaveAttribute("data-navigation", "labels");
});

test("Appearance keeps long choices, pending layout and preview distinct", async ({
  page,
}) => {
  await page.setViewportSize({ width: 760, height: 560 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await enterChat(page);
  await page.evaluate(async () => {
    const path = "/src/lib/i18n.ts";
    const { default: i18n } = await import(/* @vite-ignore */ path);
    i18n.addResource(
      "en",
      "translation",
      "settings.chatLayout.left",
      "Align my outgoing messages with the left edge of this conversation",
    );
    i18n.addResource(
      "en",
      "translation",
      "settings.chatLayout.right",
      "Keep my own messages on the right edge of the conversation",
    );
    const system = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args: unknown) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = system.invoke.bind(system);
    system.invoke = async (cmd, args) => {
      if (cmd === "set_app_settings") {
        await new Promise<void>((resolve) =>
          window.addEventListener("reject-layout", () => resolve(), {
            once: true,
          }),
        );
        throw Error("Layout unavailable");
      }
      return invoke(cmd, args);
    };
  });
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "appearance");
  const dialog = page.getByTestId("settings-dialog");
  const language = dialog.getByTestId("settings-language-select");
  await language.click();
  const selected = page.getByRole("menuitemradio", { checked: true });
  await expect(selected).toBeFocused();
  await expect(selected).toBeInViewport();
  await page.keyboard.press("End");
  await expect(page.getByRole("menuitemradio").last()).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(language).toBeFocused();
  await expect(language).toHaveCSS("outline-style", "none");
  await expect(language).toHaveCSS("box-shadow", "none");
  await expect(language).toHaveValue("en");
  await expect(dialog.getByTestId("theme-dark")).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  const radio = dialog.locator(
    'input[name="chat_message_side"][value="right"]',
  );
  await radio.focus();
  await page.keyboard.press("ArrowLeft");
  const feedback = dialog.locator("#feedback-chat_message_side");
  await expect(feedback).toContainText("Saving Align my outgoing");
  await expect(feedback).toContainText("Current setting is Keep my own");
  const preview = dialog.locator("#chat-layout-preview");
  await expect(preview.locator("p").first()).toHaveCSS("font-size", "15px");
  await expect(preview.locator("p").first()).toHaveCSS("line-height", "22.5px");
  for (const item of [
    feedback,
    preview,
    dialog.getByTestId("theme-picker"),
    dialog,
  ]) {
    await item.scrollIntoViewIfNeeded();
    expect(
      await item.evaluate((el) => el.scrollWidth - el.clientWidth),
    ).toBeLessThanOrEqual(1);
  }
  await dialog.locator('[aria-controls="chat-layout-preview"]').click();
  await expect(preview).toBeFocused();
  await page.evaluate(() => window.dispatchEvent(new Event("reject-layout")));
  await expect(feedback.getByRole("alert")).toBeVisible();
  await expect(radio).toBeChecked();
});

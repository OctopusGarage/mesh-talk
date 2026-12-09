import { selectSettingsCategory } from "./helpers/settings";
import { resolve } from "node:path";
import { test, expect } from "./tauri-mock";
import { enterChat } from "./helpers/session";
import { openSidebarMenuAction } from "./helpers/sidebar-actions";

test("starts without avatar and theme libraries but accepts ZIPs", async ({
  page,
}) => {
  const catalogs: string[] = [];
  page.on("request", (request) => {
    if (new URL(request.url()).pathname.endsWith("/marketplace/catalog.json"))
      catalogs.push(request.url());
  });
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "appearance");
  await expect(page.getByTestId("theme-dark")).toBeVisible();
  await expect(page.getByTestId("theme-barcelona")).toHaveCount(0);
  expect(catalogs).toHaveLength(0);
  await expect(page.getByTestId("pack-manager-theme")).toHaveCount(0);
  await page
    .getByRole("button", { name: "Browse themes", exact: true })
    .click();
  await expect.poll(() => catalogs.length).toBeGreaterThan(0);
  await page
    .getByTestId("pack-manager-theme")
    .locator('input[type="file"]')
    .setInputFiles(resolve("../site/market/packs/barcelona.zip"));
  await expect(page.getByTestId("theme-barcelona")).toBeVisible();

  await page.keyboard.press("Escape");
  await page.getByTestId("conversation-row-chan_team_dddd4444").click();
  await page
    .getByRole("button", { name: "My group photo", exact: true })
    .click();
  await page.getByText(/Choose from gallery/).click();
  await expect(
    page.getByTestId("avatar-gallery").locator("button"),
  ).toHaveCount(0);
  await page.getByRole("button", { name: "Libraries", exact: true }).click();
  await page
    .getByTestId("pack-manager-avatar")
    .locator('input[type="file"]')
    .setInputFiles(resolve("../site/market/packs/clubs.zip"));
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(
    page.getByRole("button", { name: "Clubs", exact: true }),
  ).toBeVisible();
});

test("opens the desktop icon marketplace from the current icon without losing the selected fallback", async ({
  page,
}, testInfo) => {
  await page.setViewportSize({ width: 890, height: 660 });
  await enterChat(page);
  await page.evaluate(() => {
    Object.defineProperty(window, "isTauri", {
      value: true,
      configurable: true,
    });
    Object.defineProperty(navigator, "userAgent", {
      value: "Macintosh",
      configurable: true,
    });
    const runtime = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            command: string,
            args?: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = runtime.invoke.bind(runtime);
    runtime.invoke = (command, args) =>
      command === "get_app_icon_theme"
        ? Promise.resolve({
            desktop: null,
            brand: null,
            defaultPreset: "aurora",
            customized: true,
            warning: false,
          })
        : invoke(command, args);
  });
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "appearance");
  await expect(page.getByText("Custom icon", { exact: true })).toBeVisible();
  const change = page.getByRole("button", { name: "Change icon" });
  await expect(change).toHaveAttribute("aria-expanded", "false");
  const overview = testInfo.outputPath("appearance-overview.png");
  await page.getByTestId("settings-dialog").screenshot({ path: overview });
  await testInfo.attach("appearance-overview", {
    path: overview,
    contentType: "image/png",
  });
  await change.click();
  await expect(
    page.getByRole("button", { name: "Remove custom icon and use Aurora" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Browse icon packs" }).click();
  const dialog = page.getByTestId("settings-dialog");
  const close = dialog.locator(":scope > button").filter({ hasText: "Close" });
  await expect(close).toBeInViewport({ ratio: 1 });
  const toggle = page.getByTestId("appearance-marketplace-toggle");
  await expect(toggle).toBeFocused();
  // The dialog frame must stay fixed while keyboard focus reveals the marketplace.
  await expect.poll(() => dialog.evaluate((el) => el.scrollTop)).toBe(0);
  await expect(
    dialog.getByRole("heading", { name: "Settings", exact: true }),
  ).toBeInViewport({ ratio: 1 });
  // A short catalog can hit the end of the pane before its heading reaches the top.
  await expect
    .poll(() =>
      toggle.evaluate((el) => {
        const panel = el.closest<HTMLElement>("#settings-category-panel")!;
        const offset =
          el.getBoundingClientRect().top - panel.getBoundingClientRect().top;
        return Math.min(
          Math.abs(offset),
          panel.scrollHeight - panel.clientHeight - panel.scrollTop,
        );
      }),
    )
    .toBeLessThan(12);
  await close.click({ trial: true });
  const market = page.getByRole("region", { name: "Marketplace", exact: true });
  await expect(
    market.getByRole("button", { name: "App icon", exact: true }),
  ).toHaveAttribute("aria-pressed", "true");
  await expect(
    market.getByRole("button", { name: "App icon", exact: true }),
  ).toBeInViewport({ ratio: 1 });
  await market.getByRole("button", { name: "Avatars", exact: true }).click();
  await market
    .getByRole("combobox", { name: "Avatars", exact: true })
    .selectOption("group");
  await expect(market.getByTestId("pack-manager-avatar")).toBeVisible();
  await market.getByRole("button", { name: "Stickers", exact: true }).click();
  await expect(market.getByTestId("pack-manager-sticker")).toBeVisible();
  await page.getByTestId("appearance-marketplace-toggle").click();
  await expect(market.getByTestId("pack-manager-sticker")).toHaveCount(0);
  await page.setViewportSize({ width: 390, height: 520 });
  await page
    .getByRole("button", { name: "Browse themes", exact: true })
    .click();
  await expect(toggle).toBeFocused();
  await expect(
    market.getByRole("button", { name: "Themes & wallpapers", exact: true }),
  ).toBeInViewport({ ratio: 1 });
  await expect(close).toBeInViewport({ ratio: 1 });
  await close.click();
  await expect(dialog).toBeHidden();
});

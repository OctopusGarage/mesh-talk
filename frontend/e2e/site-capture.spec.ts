import { selectSettingsCategory } from "./helpers/settings";
import { openSidebarMenuAction } from "./helpers/sidebar-actions";
import { mkdir } from "node:fs/promises";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";
import { test, expect } from "./tauri-mock";
import { seedMarketPacks } from "./helpers/packs";
import { enterChat, BOB, CHANNEL } from "./helpers/session";

test.use({
  viewport: { width: 1280, height: 800 },
  deviceScaleFactor: 2,
  reducedMotion: "reduce",
});

test.skip(
  process.env.MESH_TALK_CAPTURE_SITE !== "1",
  "Run explicitly when refreshing site and README screenshots.",
);

const output = resolve("../tmp/site-captures");

async function waitForThemePaint(page: import("@playwright/test").Page) {
  await page.evaluate(async () => {
    await Promise.all(
      document
        .getAnimations()
        .filter((animation) => animation instanceof CSSTransition)
        .map((animation) => animation.finished.catch(() => {})),
    );
  });
}

test("capture current desktop surfaces for the site and README", async ({
  page,
}) => {
  test.setTimeout(90_000);
  await mkdir(output, { recursive: true });
  const avatarFiles: Record<string, string> = {
    "players/Cesc Fàbregas.webp": resolve(
      "e2e/fixtures/site-capture/Cesc-Fabregas.webp",
    ),
    "players/Lionel Messi.webp": resolve(
      "e2e/fixtures/site-capture/Lionel Messi.webp",
    ),
    "players/Neymar.webp": resolve("e2e/fixtures/site-capture/Neymar.webp"),
    "clubs/02-barcelona.svg": resolve(
      "e2e/fixtures/site-capture/02-barcelona.svg",
    ),
  };
  await page.route("**/site-capture/avatars/**", (route) => {
    const pathname = decodeURIComponent(
      new URL(route.request().url()).pathname,
    );
    const name = pathname.slice("/site-capture/avatars/".length);
    const file = avatarFiles[name];
    if (!file) return route.fulfill({ status: 404, body: "Unknown avatar" });
    return route.fulfill({
      body: readFileSync(file),
      contentType: file.endsWith(".svg") ? "image/svg+xml" : "image/webp",
    });
  });
  await seedMarketPacks(page, [
    "messi",
    "barcelona",
    "argentina",
    "players",
    "clubs",
    "google-noto",
  ]);
  const light = process.env.MESH_TALK_CAPTURE_LIGHT === "1";
  await page.addInitScript(
    (theme) => localStorage.setItem("mesh-talk-theme", theme),
    light ? "light" : "dark",
  );
  await enterChat(page, "Cesc Fàbregas", "/?data=site");

  await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
  await expect(page.getByTestId("conversation-header")).toBeVisible();
  await expect(
    page
      .getByRole("log")
      .getByText("I'll bring the match balls. See you there! ⚽"),
  ).toBeVisible();
  await page.evaluate(async () => {
    await document.fonts.ready;
    await Promise.all(
      [...document.images].map((img) => img.decode().catch(() => {})),
    );
  });
  const avatarImages = await page.evaluate(() => {
    const images = [...document.images].filter((image) =>
      image.src.includes("/avatars/"),
    );
    return {
      count: images.length,
      broken: images.filter((image) => image.naturalWidth === 0).length,
    };
  });
  expect(avatarImages.count).toBeGreaterThan(0);
  expect(avatarImages.broken).toBe(0);
  const neutral = await page.screenshot({
    path: resolve(
      output,
      light ? "app-conversations-light.png" : "app-conversations.png",
    ),
    scale: "device",
  });
  expect(neutral.readUInt32BE(16)).toBe(2560);
  expect(neutral.readUInt32BE(20)).toBe(1600);
  await page.getByTestId(`conversation-row-${BOB.account}`).click();
  if (!(await page.getByTestId("verify-trigger").isVisible()))
    await page.getByTestId("conversation-more").click();
  await page.getByTestId("verify-trigger").click();
  await expect(page.getByTestId("verify-dialog")).toBeVisible();
  await page.screenshot({
    path: resolve(
      output,
      light ? "app-verification-light.png" : "app-verification.png",
    ),
    scale: "device",
  });
  if (light) return;
  await page.keyboard.press("Escape");
  await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
  await expect(
    page
      .getByRole("log")
      .getByText("I'll bring the match balls. See you there! ⚽"),
  ).toBeVisible();
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "appearance");
  await page.getByTestId("theme-messi").click();
  await waitForThemePaint(page);
  await page.keyboard.press("Escape");
  await page.screenshot({
    path: resolve(output, "hero-messi.png"),
    scale: "device",
  });

  await page.getByTestId("sidebar-overflow").click();
  await expect(page.getByTestId("sidebar-overflow-menu")).toBeVisible();
  await page.screenshot({ path: resolve(output, "sidebar-utilities.png") });
  await page.keyboard.press("Escape");

  for (const theme of ["barcelona", "argentina"] as const) {
    await openSidebarMenuAction(page, "sidebar-nav-settings");
    await selectSettingsCategory(page, "appearance");
    await page.getByTestId(`theme-${theme}`).click();
    await expect(page.locator("html")).toHaveAttribute("data-palette", theme);
    await waitForThemePaint(page);
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("settings-dialog")).toBeHidden();
    await page.evaluate(() => (document.activeElement as HTMLElement)?.blur());
    await page.mouse.move(1000, 110);
    await page.screenshot({ path: resolve(output, `hero-${theme}.png`) });
  }

  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "appearance");
  await page.getByTestId("theme-messi").click();
  await page.keyboard.press("Escape");

  await page.getByTestId(`conversation-row-${BOB.account}`).click();
  await expect(page.getByTestId("conversation-header")).toBeVisible();
  if (!(await page.getByTestId("verify-trigger").isVisible()))
    await page.getByTestId("conversation-more").click();
  await page.getByTestId("verify-trigger").click();
  await expect(page.getByTestId("verify-dialog")).toBeVisible();
  await page.screenshot({ path: resolve(output, "verify.png") });
  await page.keyboard.press("Escape");

  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "appearance");
  await expect(page.getByTestId("settings-dialog")).toBeVisible();
  await page.screenshot({ path: resolve(output, "settings.png") });
  await expect(page.getByTestId("theme-picker")).toBeVisible();
  await page.getByTestId("theme-barcelona").click();
  await waitForThemePaint(page);
  await page.screenshot({ path: resolve(output, "themes.png") });
  await page.getByTestId("theme-messi").click();
  await page.keyboard.press("Escape");

  await page.getByTestId("composer-more-tools").click();
  await page.getByTestId("composer-emoji").click();
  await page.getByTestId("composer-stickers").click();
  const grid = page.getByTestId("sticker-grid-scroll");
  await expect(page.getByTestId("sticker-pack-switcher")).toHaveText(
    "Google Noto",
  );
  const thumbs = grid.locator("img");
  await expect(thumbs).toHaveCount(40);
  await thumbs.evaluateAll(async (images) => {
    await Promise.all(
      images.map((image) => (image as HTMLImageElement).decode()),
    );
  });
  await page.mouse.move(1000, 110);
  await page.screenshot({ path: resolve(output, "stickers.png") });
  await page.keyboard.press("Escape");

  await page.getByTestId("open-profile").click();
  await page.getByRole("button", { name: "Change your photo" }).click();
  await page.getByText(/Choose from gallery/).click();
  await expect(page.getByTestId("avatar-gallery")).toBeVisible();
  await page.screenshot({ path: resolve(output, "avatars-players.png") });
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");

  await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
  await page
    .getByRole("button", { name: "My group photo", exact: true })
    .click();
  await page.getByText(/Choose from gallery/).click();
  await expect(page.getByTestId("avatar-gallery")).toBeVisible();
  await page.screenshot({ path: resolve(output, "avatars-clubs.png") });
});

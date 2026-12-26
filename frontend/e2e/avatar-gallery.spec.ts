import { showConversationList } from "./helpers/sidebar-actions";
import { waitForChatShell } from "./helpers/session";
import { test, expect } from "./tauri-mock";
import { seedMarketPacks, waitForPackBootstrap } from "./helpers/packs";
const CHANNEL = "chan_team_dddd4444";
test.use({ viewport: { width: 1100, height: 800 } });

async function login(page: import("@playwright/test").Page) {
  await page.goto("/");
  await page.getByTestId("login-tab-signin").click();
  await page.getByTestId("login-username").fill("tester");
  await page.getByTestId("login-password").fill("password123");
  await page.getByTestId("login-submit").click();
  await waitForChatShell(page);
  await waitForPackBootstrap(page);
}

test("personal avatar gallery offers the player pack", async ({ page }) => {
  await seedMarketPacks(page, ["players"]);
  await login(page);
  await page.getByTestId("open-profile").click();
  await page.getByRole("button", { name: "Change your photo" }).click();
  await page.getByText(/Choose from gallery/).click();
  await expect(page.getByTestId("avatar-gallery")).toBeVisible();
  await page.getByRole("button", { name: "Football", exact: true }).click();
  const tiles = page.getByTestId("avatar-gallery").locator("button");
  await expect.poll(async () => tiles.count()).toBe(18); // 18 players
});

test("personal avatar gallery offers all Cat Acrylic portraits", async ({
  page,
}) => {
  await seedMarketPacks(page, ["cat-acrylic-avatars"]);
  await login(page);
  await page.getByTestId("open-profile").click();
  await page.getByRole("button", { name: "Change your photo" }).click();
  await page.getByText(/Choose from gallery/).click();
  await page.getByRole("button", { name: "Cat Acrylic", exact: true }).click();
  const gallery = page.getByTestId("avatar-gallery");
  await expect(gallery.locator("button")).toHaveCount(50);
  await gallery.getByRole("button", { name: "Cat 01" }).click();
  await expect(gallery).toBeHidden();
});

test("installed avatar tabs retain their translated names", async ({
  page,
}) => {
  await page.addInitScript(() => localStorage.setItem("mesh-talk-lang", "ja"));
  await seedMarketPacks(page, ["players"]);
  await login(page);
  await page.getByTestId("open-profile").click();
  await page.getByRole("button", { name: "自分の写真を変更" }).click();
  await page.getByText("ギャラリーから選択…").click();
  await expect(
    page.getByRole("button", { name: "サッカー", exact: true }),
  ).toBeVisible();
});

test("group avatar gallery offers the club pack", async ({ page }) => {
  await seedMarketPacks(page, ["clubs"]);
  await login(page);
  await page.getByTestId(`conversation-row-${CHANNEL}`).click();
  await expect(page.getByTestId("conversation-header")).toBeVisible();
  await page.getByRole("button", { name: "My group photo" }).click();
  await page.getByText(/Choose from gallery/).click();
  await expect(page.getByTestId("avatar-gallery")).toBeVisible();
  await page.getByRole("button", { name: "Clubs", exact: true }).click();
  await expect
    .poll(async () =>
      page.getByTestId("avatar-gallery").locator("button").count(),
    )
    .toBeGreaterThanOrEqual(19);
  for (const club of [
    "Inter Miami CF",
    "Tottenham Hotspur",
    "Newcastle United",
    "AS Roma",
    "Napoli",
  ]) {
    await expect(
      page.getByTestId("avatar-gallery").getByRole("button", { name: club }),
    ).toBeVisible();
  }
});

test("narrow gallery shows distinct pack covers before switching and restores the selected pack after management", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 700 });
  await seedMarketPacks(page, ["players", "cat-acrylic-avatars"]);
  await login(page);
  await showConversationList(page);
  await page.getByTestId("open-profile").click();
  await page.getByRole("button", { name: "Change your photo" }).click();
  await page.getByText(/Choose from gallery/).click();
  const nav = page.getByRole("navigation", { name: "Choose an avatar" });
  const football = nav.getByRole("button", { name: "Football", exact: true });
  const cats = nav.getByRole("button", { name: "Cat Acrylic", exact: true });
  for (const pack of [football, cats]) {
    await expect
      .poll(() =>
        pack
          .locator("img")
          .evaluate((img: HTMLImageElement) => img.naturalWidth),
      )
      .toBeGreaterThan(1);
  }
  expect(await football.locator("img").getAttribute("src")).not.toEqual(
    await cats.locator("img").getAttribute("src"),
  );
  expect(await nav.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(
    true,
  );
  await cats.click();
  await page.getByRole("button", { name: "Libraries", exact: true }).click();
  await expect(page.getByTestId("pack-manager-avatar")).toBeVisible();
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(cats).toHaveAttribute("aria-pressed", "true");
  await expect(
    page.getByTestId("avatar-gallery").getByRole("button"),
  ).toHaveCount(50);
});

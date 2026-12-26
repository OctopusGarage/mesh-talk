import { selectSettingsCategory } from "./helpers/settings";
import { resolve } from "node:path";
import { readFileSync } from "node:fs";
import { strFromU8, strToU8, unzipSync, zipSync } from "fflate";
import { test, expect } from "./tauri-mock";
import { enterChat } from "./helpers/session";
import { revealComposerTools } from "./helpers/session";
import { seedMarketPacks, waitForPackBootstrap } from "./helpers/packs";
import { openSidebarMenuAction } from "./helpers/sidebar-actions";

test("installed sticker packs remain available without bundled assets", async ({
  page,
}) => {
  await seedMarketPacks(page, ["google-noto"]);
  await enterChat(page);
  await page.getByTestId("conversation-row-acc_bob_bbbb2222").click();
  await revealComposerTools(page);
  await page.getByTestId("composer-emoji").click();
  await page.getByTestId("composer-stickers").click();
  await expect(
    page.getByTestId("sticker-option-pack:google-noto:1f602"),
  ).toBeVisible();
});

test("installed themes persist without restoring a removed theme after restart", async ({
  page,
}) => {
  await seedMarketPacks(page, ["nature", "barcelona"]);
  await enterChat(page);
  await waitForPackBootstrap(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "appearance");
  await page.getByTestId("appearance-marketplace-toggle").click();
  await page
    .getByTestId("pack-manager-theme")
    .getByRole("button", { name: "Remove Barcelona" })
    .click();
  await page
    .getByRole("button", { name: "Confirm removal · Barcelona", exact: true })
    .click();
  await expect(page.getByTestId("theme-barcelona")).toHaveCount(0);
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "appearance");
  await expect(page.getByTestId("theme-barcelona")).toHaveCount(0);
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "appearance");
  await expect(page.getByTestId("theme-nature")).toBeVisible();
  await expect(page.getByTestId("theme-barcelona")).toHaveCount(0);
});

test("an installed theme keeps its selection and removal after restart", async ({
  page,
}) => {
  await seedMarketPacks(page, ["barcelona"]);
  await enterChat(page);
  await waitForPackBootstrap(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "appearance");
  const manager = page.getByTestId("pack-manager-theme");
  await expect(page.getByTestId("theme-barcelona")).toBeVisible();
  await page.getByTestId("theme-barcelona").click();
  await expect(page.locator("html")).toHaveAttribute(
    "data-palette",
    "barcelona",
  );
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "appearance");
  await expect(page.getByTestId("theme-barcelona")).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await page.getByTestId("appearance-marketplace-toggle").click();
  await manager.getByRole("button", { name: "Remove Barcelona" }).click();
  await page
    .getByRole("button", { name: "Confirm removal · Barcelona", exact: true })
    .click();
  await expect(page.locator("html")).not.toHaveAttribute(
    "data-palette",
    "barcelona",
  );
  await expect(page.getByTestId("theme-dark")).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "appearance");
  await expect(page.getByTestId("theme-barcelona")).toHaveCount(0);
});

test("installing a group pack cannot replace a personal pack with the same ID", async ({
  page,
}) => {
  await seedMarketPacks(page, ["players"]);
  const files = unzipSync(
    readFileSync(resolve("../site/market/packs/clubs.zip")),
  );
  const manifest = JSON.parse(strFromU8(files["manifest.json"])) as Record<
    string,
    unknown
  >;
  files["manifest.json"] = strToU8(
    JSON.stringify({
      ...manifest,
      id: "players",
    }),
  );
  await enterChat(page);
  await page.getByTestId("conversation-row-chan_team_dddd4444").click();
  await page
    .getByRole("button", { name: "My group photo", exact: true })
    .click();
  await page.getByText(/Choose from gallery/).click();
  await page.getByRole("button", { name: "Libraries", exact: true }).click();
  const manager = page.getByTestId("pack-manager-avatar");
  await manager.locator('input[type="file"]').setInputFiles({
    name: "players.zip",
    mimeType: "application/zip",
    buffer: Buffer.from(zipSync(files)),
  });
  await expect(manager.getByRole("alert")).toContainText("pack ID");
  await enterChat(page);
  await page.getByTestId("open-profile").click();
  await page.getByRole("button", { name: "Change your photo" }).click();
  await page.getByText(/Choose from gallery/).click();
  await expect(
    page.getByRole("button", { name: "Football", exact: true }),
  ).toBeVisible();
});

test("installs a channel avatar library from ZIP", async ({ page }) => {
  await seedMarketPacks(page, ["clubs"]);
  await enterChat(page);
  await page.getByTestId("conversation-row-chan_team_dddd4444").click();
  await page
    .getByRole("button", { name: "My group photo", exact: true })
    .click();
  await page.getByText(/Choose from gallery/).click();
  await expect(
    page.getByRole("button", { name: "Clubs", exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Libraries", exact: true }).click();
  await page
    .getByTestId("pack-manager-avatar")
    .getByRole("button", { name: "Remove Football clubs" })
    .click();
  await page
    .getByRole("button", {
      name: "Confirm removal · Football clubs",
      exact: true,
    })
    .click();
  await expect(
    page.getByRole("button", { name: "Remove Football clubs" }),
  ).toHaveCount(0);
  await page
    .getByTestId("pack-manager-avatar")
    .locator('input[type="file"]')
    .setInputFiles(resolve("../site/market/packs/clubs.zip"));
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(
    page.getByRole("button", { name: "Clubs", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByTestId("avatar-gallery").locator("button"),
  ).not.toHaveCount(0);
});

test("installs a verified marketplace download", async ({ page }) => {
  await seedMarketPacks(page, ["players"]);
  const catalog = JSON.parse(
    readFileSync(resolve("../site/market/catalog.json"), "utf8"),
  ) as { id: string }[];
  const player = catalog.find((item) => item.id === "players");
  if (!player) throw new Error("Missing players catalog entry");
  await page.route("**/marketplace/catalog.json", (route) =>
    route.fulfill({
      contentType: "application/json",
      headers: { "access-control-allow-origin": "*" },
      body: JSON.stringify({ schemaVersion: 1, packs: [player] }),
    }),
  );
  await page.route("**/marketplace/packs/players/*/*.zip", (route) =>
    route.fulfill({
      contentType: "application/zip",
      headers: { "access-control-allow-origin": "*" },
      body: readFileSync(resolve("../site/market/packs/players.zip")),
    }),
  );
  await enterChat(page);
  await page.getByTestId("open-profile").click();
  await page.getByRole("button", { name: "Change your photo" }).click();
  await page.getByText(/Choose from gallery/).click();
  await page.getByRole("button", { name: "Libraries", exact: true }).click();
  const manager = page.getByTestId("pack-manager-avatar");
  await expect(
    manager.getByRole("button", {
      name: "Replace from this source",
      exact: true,
    }),
  ).toBeVisible();
  await manager.getByRole("button", { name: "Remove Football stars" }).click();
  await page
    .getByRole("button", {
      name: "Confirm removal · Football stars",
      exact: true,
    })
    .click();
  await manager.getByRole("button", { name: "Install", exact: true }).click();
  await expect(
    manager.getByRole("button", { name: "Reinstall", exact: true }),
  ).toBeEnabled();
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(
    page.getByRole("button", { name: "Football", exact: true }),
  ).toBeVisible();
});

test("can retry the marketplace after a temporary catalog failure", async ({
  page,
}) => {
  await seedMarketPacks(page, ["players"]);
  let requests = 0;
  let recover = false;
  const catalog = JSON.parse(
    readFileSync(resolve("../site/market/catalog.json"), "utf8"),
  ) as { id: string }[];
  await page.route("**/marketplace/catalog.json", (route) => {
    requests += 1;
    return route.fulfill({
      status: recover ? 200 : 503,
      contentType: "application/json",
      headers: { "access-control-allow-origin": "*" },
      body: JSON.stringify({
        schemaVersion: 1,
        packs: catalog.filter((item) => item.id === "players"),
      }),
    });
  });
  await enterChat(page);
  await page.getByTestId("open-profile").click();
  await page.getByRole("button", { name: "Change your photo" }).click();
  await page.getByText(/Choose from gallery/).click();
  await page.getByRole("button", { name: "Libraries", exact: true }).click();
  const manager = page.getByTestId("pack-manager-avatar");
  const retry = manager.getByRole("button", { name: "Retry" });
  await expect(retry).toBeVisible();
  recover = true;
  await retry.click();
  await expect(
    manager.getByRole("button", {
      name: "Replace from this source",
      exact: true,
    }),
  ).toBeVisible();
  expect(requests).toBeGreaterThanOrEqual(2);
});

test("rejects a catalog entry with an external download URL", async ({
  page,
}) => {
  const catalog = JSON.parse(
    readFileSync(resolve("../site/market/catalog.json"), "utf8"),
  ) as { id: string; file: string }[];
  const player = catalog.find((item) => item.id === "players");
  if (!player) throw new Error("Missing players catalog entry");
  await page.route("**/marketplace/catalog.json", (route) =>
    route.fulfill({
      contentType: "application/json",
      headers: { "access-control-allow-origin": "*" },
      body: JSON.stringify({
        schemaVersion: 1,
        packs: [{ ...player, file: "https://example.com/players.zip" }],
      }),
    }),
  );
  await enterChat(page);
  await page.getByTestId("open-profile").click();
  await page.getByRole("button", { name: "Change your photo" }).click();
  await page.getByText(/Choose from gallery/).click();
  await page.getByRole("button", { name: "Libraries", exact: true }).click();
  const manager = page.getByTestId("pack-manager-avatar");
  await expect(manager.getByRole("button", { name: "Retry" })).toBeVisible();
  await expect(
    manager.getByRole("button", { name: "Install", exact: true }),
  ).toHaveCount(0);
});

test("rejects a marketplace ZIP whose contents differ from its listing", async ({
  page,
}) => {
  await seedMarketPacks(page, ["players"]);
  const catalog = JSON.parse(
    readFileSync(resolve("../site/market/catalog.json"), "utf8"),
  ) as { id: string; name: string }[];
  const player = catalog.find((item) => item.id === "players");
  if (!player) throw new Error("Missing players catalog entry");
  await page.route("**/marketplace/catalog.json", (route) =>
    route.fulfill({
      contentType: "application/json",
      headers: { "access-control-allow-origin": "*" },
      body: JSON.stringify({
        schemaVersion: 1,
        packs: [{ ...player, name: "A different listing" }],
      }),
    }),
  );
  await page.route("**/marketplace/packs/players/*/*.zip", (route) =>
    route.fulfill({
      contentType: "application/zip",
      headers: { "access-control-allow-origin": "*" },
      body: readFileSync(resolve("../site/market/packs/players.zip")),
    }),
  );
  await enterChat(page);
  await page.getByTestId("open-profile").click();
  await page.getByRole("button", { name: "Change your photo" }).click();
  await page.getByText(/Choose from gallery/).click();
  await page.getByRole("button", { name: "Libraries", exact: true }).click();
  const manager = page.getByTestId("pack-manager-avatar");
  await manager.getByRole("button", { name: "Remove Football stars" }).click();
  await page
    .getByRole("button", {
      name: "Confirm removal · Football stars",
      exact: true,
    })
    .click();
  await manager.getByRole("button", { name: "Install", exact: true }).click();
  await expect(manager.getByRole("alert")).toContainText(
    "does not match its marketplace listing",
  );
  await expect(
    page.getByRole("button", { name: "Football", exact: true }),
  ).toHaveCount(0);
});

test("rejects an image that has a PNG signature but cannot be decoded", async ({
  page,
}) => {
  const zip = zipSync({
    "manifest.json": strToU8(
      JSON.stringify({
        format: 1,
        id: "broken.image",
        version: "1.0.0",
        name: "Broken image",
        kind: "avatar",
        category: "personal",
        fit: "cover",
        avatars: [{ label: "Broken", file: "images/broken.png" }],
      }),
    ),
    "images/broken.png": new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10, 0]),
  });
  await enterChat(page);
  await waitForPackBootstrap(page);
  await page.getByTestId("open-profile").click();
  await page.getByRole("button", { name: "Change your photo" }).click();
  await page.getByText(/Choose from gallery/).click();
  await page.getByRole("button", { name: "Libraries", exact: true }).click();
  const manager = page.getByTestId("pack-manager-avatar");
  await manager.locator('input[type="file"]').setInputFiles({
    name: "broken.zip",
    mimeType: "application/zip",
    buffer: Buffer.from(zip),
  });
  await expect(manager.getByRole("alert")).toContainText("cannot be decoded");
  await expect(manager.getByText("Broken image")).toHaveCount(0);
});

test("downloads from the official and two subscribed markets with explicit same-ID replacement", async ({
  page,
}) => {
  const entries = JSON.parse(
    readFileSync(resolve("../site/market/catalog.json"), "utf8"),
  ) as { id: string; file: string; name: string }[];
  const nature = entries.find(({ id }) => id === "nature")!;
  const barcelona = entries.find(({ id }) => id === "barcelona")!;
  const official = "https://octopusgarage.github.io/marketplace";
  const design = "https://design.example/market";
  const friends = "https://friends.example/market";
  const downloads: string[] = [];
  let designOffline = false;
  for (const [base, entry] of [
    [official, nature],
    [design, barcelona],
    [friends, barcelona],
  ] as const) {
    await page.route(`${base}/catalog.json`, (route) =>
      route.fulfill({
        status: base === design && designOffline ? 503 : 200,
        contentType: "application/json",
        headers: { "access-control-allow-origin": "*" },
        json: { schemaVersion: 1, packs: [entry] },
      }),
    );
    await page.route(`${base}/${entry.file}`, (route) => {
      downloads.push(base);
      return route.fulfill({
        contentType: "application/zip",
        headers: { "access-control-allow-origin": "*" },
        body: readFileSync(resolve(`../site/market/packs/${entry.id}.zip`)),
      });
    });
  }

  const openAppearance = async () => {
    await openSidebarMenuAction(page, "sidebar-nav-settings");
    await selectSettingsCategory(page, "appearance");
    await page.getByTestId("appearance-marketplace-toggle").click();
  };
  await enterChat(page);
  await waitForPackBootstrap(page);
  await openAppearance();
  const manager = page.getByTestId("pack-manager-theme");
  await manager.getByRole("button", { name: "Install", exact: true }).click();
  await expect(page.getByTestId("theme-nature")).toBeVisible();
  await manager.getByRole("button", { name: "Manage marketplaces" }).click();

  const add = async (base: string) => {
    await manager
      .getByRole("textbox", { name: "Marketplace catalog URL" })
      .fill(`${base}/catalog.json`);
    await manager.getByRole("button", { name: "Preview", exact: true }).click();
    await manager
      .getByRole("button", { name: "Add marketplace", exact: true })
      .click();
  };
  const urlInput = manager.getByRole("textbox", {
    name: "Marketplace catalog URL",
  });
  await urlInput.fill(design + "/catalog.json");
  await manager.getByRole("button", { name: "Preview", exact: true }).click();
  await expect(
    manager.getByRole("button", { name: "Add marketplace", exact: true }),
  ).toBeEnabled();
  const categories = page.locator("#appearance-marketplace-content");
  await categories
    .getByRole("button", { name: "Avatars", exact: true })
    .click();
  await categories
    .getByRole("button", { name: "Themes & wallpapers", exact: true })
    .click();
  await expect(urlInput).toHaveValue(design + "/catalog.json");
  await page.getByTestId("appearance-marketplace-toggle").click();
  await page.getByTestId("appearance-marketplace-toggle").click();
  await expect(urlInput).toHaveValue(design + "/catalog.json");
  await manager
    .getByRole("button", { name: "Add marketplace", exact: true })
    .click();
  await manager.getByRole("button", { name: "Install", exact: true }).click();
  await expect(page.getByTestId("theme-barcelona")).toBeVisible();
  await add(friends);
  await manager
    .getByRole("button", { name: "Replace from this source", exact: true })
    .click();
  expect(downloads).toEqual([official, design]);
  await manager.getByRole("button", { name: "Confirm replacement" }).click();
  await expect.poll(() => downloads).toEqual([official, design, friends]);
  await expect(
    manager.getByRole("button", { name: "Reinstall", exact: true }),
  ).toBeEnabled();

  designOffline = true;
  await enterChat(page);
  await waitForPackBootstrap(page);
  await openAppearance();
  await expect(manager.getByRole("combobox")).toHaveValue("");
  await expect(
    manager
      .getByText(barcelona.name, { exact: false })
      .filter({ hasText: "v1." })
      .first(),
  ).toBeVisible();
  await expect(manager.getByRole("status")).toContainText("design.example");
  await manager.getByRole("button", { name: "Manage marketplaces" }).click();
  await manager
    .getByRole("listitem")
    .filter({ hasText: friends })
    .getByRole("button", { name: "Remove source" })
    .click();
  await expect(
    manager.getByRole("button", { name: "Cancel", exact: true }),
  ).toBeFocused();
  await manager.getByRole("button", { name: "Confirm removal" }).click();
  await expect(
    manager.getByRole("option", { name: `${friends}/catalog.json` }),
  ).toHaveCount(0);
  await expect(page.getByTestId("theme-barcelona")).toBeVisible();
});

import { test, expect } from "./tauri-mock";
import { resolve } from "node:path";
import { readFileSync } from "node:fs";
import { createHash } from "node:crypto";
import { strToU8, unzipSync, zipSync } from "fflate";
import { parsePack, type StickerPack } from "../src/lib/pack";
import type { Page } from "@playwright/test";
import { revealComposerTools, seedThemeBeforeLoad } from "./helpers/session";
import {
  seedCustomizationPacks,
  seedMarketPacks,
  waitForPackBootstrap,
} from "./helpers/packs";

const BOB = { account: "acc_bob_bbbb2222" };

async function enterBobDm(page: Page) {
  test.setTimeout(
    process.platform === "win32" || process.env.MESH_TALK_E2E_COVERAGE === "1"
      ? 90_000
      : 60_000,
  );
  await page.goto("/");
  if (!(await page.getByTestId("chat-shell").isVisible())) {
    await page.getByTestId("login-tab-signin").click();
    await page.getByTestId("login-username").fill("tester");
    await page.getByTestId("login-password").fill("password123");
    await page.getByTestId("login-submit").click();
  }
  await expect(page.getByTestId("chat-shell")).toBeVisible({ timeout: 30_000 });
  await page.getByTestId(`conversation-row-${BOB.account}`).click();
  await expect(page.getByText("hey, welcome to the mesh")).toBeVisible();
  await waitForPackBootstrap(page);
}

test.use({ viewport: { width: 1100, height: 800 } });

test("open the sticker panel and send an animated sticker", async ({
  page,
}) => {
  await seedMarketPacks(page, ["google-noto"]);
  await enterBobDm(page);

  await revealComposerTools(page);
  await page.getByTestId("composer-emoji").click();
  await page.getByTestId("composer-stickers").click();
  const panel = page.getByTestId("sticker-panel");
  await expect(panel).toBeVisible();
  await expect(page.getByTestId("sticker-pack-switcher")).toHaveText(
    "Google Noto",
  );
  await expect(
    panel.locator('[data-testid^="sticker-option-pack:google-noto:"]'),
  ).toHaveCount(40);
  await expect(panel.locator("img").first()).toBeVisible();
  await expect
    .poll(() =>
      panel
        .locator("img")
        .first()
        .evaluate((img) => (img as HTMLImageElement).naturalWidth),
    )
    .toBeGreaterThan(0);

  // Send the "face with tears of joy" sticker from the removable pack.
  await page.getByTestId("sticker-option-pack:google-noto:1f602").click();
  // Panel closes and the sticker lands as its own full-size artwork message.
  await expect(panel).toBeHidden();
  await expect(page.getByTestId("message-sticker").last()).toBeVisible();
});

test("searches 30 installed packs while keeping navigation fixed and stale selections out of the grid", async ({
  page,
}) => {
  const noto = parsePack(
    readFileSync(resolve("../site/market/packs/google-noto.zip")),
  );
  if (noto.kind !== "sticker")
    throw new Error("Expected the Noto sticker fixture");
  const themes = [
    "健身达人 · Training Day",
    "周末出游 · Weekend Adventures",
    "工作日常 · Office Chats",
    "女王发话 · Queen Says",
  ];
  const packs: StickerPack[] = Array.from({ length: 30 }, (_, index) => ({
    format: 1,
    kind: "sticker",
    id: `studio-${index.toString().padStart(2, "0")}`,
    name: `表情工作室 ${index} / ${index === 0 ? "VeryLongLibraryNameWithoutBreaksForCheckingNarrowPanels" : themes[index % themes.length]}`,
    version: "1.0.0",
    stickers:
      index === 0
        ? noto.stickers
        : Array.from({ length: 1 }, (_, i) => ({
            id: `item-${i}`,
            label: `Sticker ${i}`,
            fallback: "🙂",
            url: "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+aOioAAAAASUVORK5CYII=",
          })),
  }));
  await page.goto("/");
  await waitForPackBootstrap(page);
  await seedCustomizationPacks(page, packs);
  await page.setViewportSize({ width: 760, height: 620 });
  await enterBobDm(page);
  const catalogs: string[] = [];
  page.on("request", (request) => {
    if (new URL(request.url()).pathname.endsWith("/marketplace/catalog.json"))
      catalogs.push(request.url());
  });

  await revealComposerTools(page);
  await page.getByTestId("composer-emoji").click();
  await page.getByTestId("composer-stickers").click();
  const panel = page.getByTestId("sticker-panel");
  const switcher = page.getByTestId("sticker-pack-switcher");
  const search = page.getByTestId("sticker-pack-search");
  const grid = page.getByTestId("sticker-grid-scroll");
  await switcher.click();
  await expect(panel.getByRole("button", { pressed: true })).toHaveCount(1);
  await expect(panel.locator("button[aria-pressed]")).toHaveCount(30);
  await expect(search).toBeFocused();
  await page
    .getByTestId("expression-picker")
    .screenshot({ path: test.info().outputPath("pack-chooser.png") });
  await search.fill("no-matches");
  await expect(panel.locator("button[aria-pressed]")).toHaveCount(0);
  await search.fill("表情工作室 0 / verylong");
  await expect(panel.locator("button[aria-pressed]")).toHaveCount(1);
  const first = page.getByTestId("sticker-pack-studio-00");
  await expect(first).toHaveText(packs[0].name);
  expect(
    await first.evaluate((e) => e.scrollWidth - e.clientWidth),
  ).toBeLessThanOrEqual(1);
  await search.press("ArrowDown");
  await expect(first).toBeFocused();
  await first.press("Enter");
  await expect(switcher).toBeFocused();
  await expect(grid.getByRole("button")).toHaveCount(noto.stickers.length);
  const top = await switcher.evaluate((e) => e.getBoundingClientRect().top);
  await grid.evaluate((e) => {
    e.scrollTop = e.scrollHeight;
  });
  expect(await grid.evaluate((e) => e.scrollTop)).toBeGreaterThan(0);
  expect(
    await switcher.evaluate((e) => e.getBoundingClientRect().top),
  ).toBeCloseTo(top, 1);

  await page
    .getByTestId("expression-picker")
    .screenshot({ path: test.info().outputPath("scrolled-grid.png") });

  // Deliver the second selection's real pack read after the third is already visible.
  await page.evaluate(async () => {
    const storePath = "/src/store/packs.ts";
    const { usePacks } = (await import(
      /* @vite-ignore */ storePath
    )) as typeof import("../src/store/packs");
    const read = usePacks.getState().readPack;
    const fixture = window as unknown as {
      releaseStickerRead?: () => void;
      lateStickerReadFinished?: boolean;
    };
    usePacks.setState({
      readPack: async (...args) => {
        const pack = await read(...args);
        if (args[0] === "studio-17") {
          await new Promise<void>((resolve) => {
            fixture.releaseStickerRead = resolve;
          });
          fixture.lateStickerReadFinished = true;
        }
        return pack;
      },
    });
  });
  await switcher.click();
  await search.fill("工作室 17 /");
  await page.getByTestId("sticker-pack-studio-17").click();
  await page.waitForFunction(
    () =>
      typeof (window as unknown as { releaseStickerRead?: () => void })
        .releaseStickerRead === "function",
  );
  await switcher.click();
  await search.fill("工作室 29 /");
  await page.getByTestId("sticker-pack-studio-29").click();
  const selected = page.getByTestId("sticker-option-pack:studio-29:item-0");
  await expect(selected).toBeVisible();
  expect(await grid.evaluate((e) => e.scrollTop)).toBe(0);
  await page.evaluate(() =>
    (
      window as unknown as { releaseStickerRead: () => void }
    ).releaseStickerRead(),
  );
  await page.waitForFunction(
    () =>
      (window as unknown as { lateStickerReadFinished: boolean })
        .lateStickerReadFinished,
  );
  await expect(selected).toBeVisible();
  await expect(grid.getByRole("button")).toHaveCount(1);
  await switcher.click();
  await expect(page.getByTestId("sticker-pack-studio-29")).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  expect(catalogs).toHaveLength(0);
  await page.getByTestId("sticker-pack-manage").click();
  await expect(page.getByTestId("pack-manager-sticker")).toBeVisible();
  await expect.poll(() => catalogs.length).toBeGreaterThan(0);
  await page.getByTestId("sticker-pack-back").click();
  await expect(page.getByTestId("sticker-pack-studio-29")).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await page.getByTestId("sticker-pack-back").click();
  await expect(selected).toBeVisible();
});

test("starts without Google Noto and can install it", async ({ page }) => {
  await enterBobDm(page);
  await revealComposerTools(page);
  await page.getByTestId("composer-emoji").click();
  await page.getByTestId("composer-stickers").click();
  await expect(page.getByTestId("sticker-pack-google-noto")).toHaveCount(0);
  await page.getByTestId("sticker-pack-manage").click();
  await page
    .getByTestId("pack-manager-sticker")
    .locator('input[type="file"]')
    .setInputFiles(resolve("../site/market/packs/google-noto.zip"));
  await expect(
    page
      .getByTestId("pack-manager-sticker")
      .getByRole("button", { name: "Remove Google Noto" }),
  ).toBeVisible();
  await page.getByTestId("sticker-pack-back").click();
  await page.getByTestId("sticker-pack-google-noto").click();
  await expect(
    page.getByTestId("sticker-option-pack:google-noto:1f602"),
  ).toBeVisible();
});

test("an installed cat sticker collection can send artwork", async ({
  page,
}) => {
  await seedMarketPacks(page, ["cats"]);
  await enterBobDm(page);
  await revealComposerTools(page);
  await page.getByTestId("composer-emoji").click();
  await page.getByTestId("composer-stickers").click();
  await expect(page.getByTestId("sticker-pack-switcher")).toContainText(
    "Cat Stickers",
  );
  const panel = page.getByTestId("sticker-panel");
  await expect(
    panel.locator('[data-testid^="sticker-option-pack:cats:"]'),
  ).toHaveCount(45);
  const option = page.getByTestId("sticker-option-pack:cats:cat-01-01");
  const label = await option.getAttribute("title");
  await expect(option.locator("img")).toBeVisible();
  // Hold the real admission boundary so the selected, immutable artwork must
  // carry the pending stage before any canonical file source exists.
  await page.evaluate(() => {
    const win = window as unknown as {
      __releaseSticker?: () => void;
      __TAURI_INTERNALS__: {
        invoke: (
          cmd: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };
    const original = win.__TAURI_INTERNALS__.invoke;
    win.__TAURI_INTERNALS__.invoke = (cmd, args) =>
      cmd === "owner_enqueue_file"
        ? new Promise((resolve, reject) => {
            win.__releaseSticker = () => {
              void original(cmd, args).then(resolve, reject);
            };
          })
        : original(cmd, args);
  });
  await option.click();
  const bubble = page.getByTestId("message-bubble").last();
  const preview = bubble.getByTestId("outgoing-media-preview");
  await expect(preview).toBeVisible();
  await expect
    .poll(() =>
      preview.evaluate((img) => (img as HTMLImageElement).naturalWidth),
    )
    .toBeGreaterThan(0);
  await expect(bubble.getByTestId("message-sticker-fallback")).toHaveCount(0);
  await expect(bubble.getByText(/Loading|Waiting for file/)).toHaveCount(0);
  await expect(bubble.getByRole("progressbar")).toHaveCount(0);
  await expect(bubble.locator("[data-context-menu]")).toHaveCSS(
    "background-color",
    "rgba(0, 0, 0, 0)",
  );
  const before = await preview.boundingBox();
  expect(before?.height).toBeCloseTo(128, 2);
  await expect(bubble.locator(".bg-bubble-own")).toHaveCount(0);
  await page.screenshot({
    path: test.info().outputPath("sticker-pending-desktop.png"),
  });
  await page.setViewportSize({ width: 760, height: 700 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await expect(preview).toBeVisible();
  expect((await preview.boundingBox())?.height).toBeCloseTo(128, 2);
  await page.screenshot({
    path: test.info().outputPath("sticker-pending-narrow-reduced.png"),
  });
  await page.evaluate(() =>
    (window as unknown as { __releaseSticker: () => void }).__releaseSticker(),
  );
  await expect(preview).toHaveCount(0);
  const canonical = page.getByTestId("message-sticker").last();
  await expect(canonical).toBeVisible();
  expect((await canonical.boundingBox())?.height).toBeCloseTo(
    before!.height,
    2,
  );
  await expect(page.getByTestId("message-sticker").last()).toHaveAttribute(
    "alt",
    `[${label}]`,
  );
});

test("removing a sticker ZIP preserves sent image bytes and label", async ({
  page,
}) => {
  const files = unzipSync(
    readFileSync(resolve("../site/market/packs/google-noto.zip")),
  );
  const manifest = JSON.parse(new TextDecoder().decode(files["manifest.json"]));
  manifest.id = "imported-noto";
  manifest.name = "Imported Noto";
  const sticker = manifest.stickers.find(
    (entry: { id: string; label: string; file: string }) =>
      entry.id === "1f602",
  );
  if (!sticker) throw new Error("Missing Joy sticker fixture");
  // Removal needs one real animated asset. The installation and panel scenarios
  // above retain the complete 40-item archive and inventory assertions.
  manifest.stickers = [sticker];
  const bytes = files[sticker.file];
  const archive = zipSync({
    "manifest.json": strToU8(JSON.stringify(manifest)),
    [sticker.file]: bytes,
  });
  const expectedDigest = createHash("sha256").update(bytes).digest("hex");
  const sentImageDigest = () =>
    page
      .getByTestId("message-sticker")
      .last()
      .evaluate(async (image) => {
        const response = await fetch((image as HTMLImageElement).src);
        const digest = await crypto.subtle.digest(
          "SHA-256",
          await response.arrayBuffer(),
        );
        return Array.from(new Uint8Array(digest), (byte) =>
          byte.toString(16).padStart(2, "0"),
        ).join("");
      });
  await enterBobDm(page);
  await revealComposerTools(page);
  await page.getByTestId("composer-emoji").click();
  await page.getByTestId("composer-stickers").click();
  await page.getByTestId("sticker-pack-manage").click();
  const manager = page.getByTestId("pack-manager-sticker");
  // A distinct ID keeps bundled seeding separate from the manual import lifecycle.
  const remove = manager.getByRole("button", { name: "Remove Imported Noto" });
  await expect(remove).toHaveCount(0);
  await manager.locator('input[type="file"]').setInputFiles({
    name: "imported-noto.zip",
    mimeType: "application/zip",
    buffer: Buffer.from(archive),
  });
  // Keep the real ZIP import/validation and account-scoped persistence path.
  await expect(remove).toBeVisible({
    timeout: 30_000,
  });
  await page.getByTestId("sticker-pack-back").click();
  await page.getByTestId("sticker-pack-imported-noto").click();
  await page.getByTestId("sticker-option-pack:imported-noto:1f602").click();
  await expect(page.getByTestId("message-sticker").last()).toHaveAttribute(
    "src",
    /^blob:/,
  );
  expect(await sentImageDigest()).toBe(expectedDigest);

  await page.getByTestId("composer-emoji").click();
  await page.getByTestId("composer-stickers").click();
  await page.getByTestId("sticker-pack-switcher").click();
  await page.getByTestId("sticker-pack-manage").click();
  await remove.click();
  await manager
    .getByRole("button", {
      name: "Confirm removal · Imported Noto",
      exact: true,
    })
    .click();
  await expect(remove).toHaveCount(0);
  await expect(manager).toBeVisible();
  await expect(
    page.getByTestId("sticker-option-pack:imported-noto:1f602"),
  ).toHaveCount(0);
  await expect(page.getByTestId("message-sticker").last()).toHaveAttribute(
    "src",
    /^blob:/,
  );
  expect(await sentImageDigest()).toBe(expectedDigest);
  await expect(page.getByTestId("message-sticker").last()).toHaveAttribute(
    "alt",
    `[${sticker.label}]`,
  );
  await expect(
    page.getByTestId(`conversation-row-${BOB.account}`),
  ).toContainText(`[${sticker.label}]`);
  // enterBobDm performs the cold navigation that verifies persisted removal.
  await enterBobDm(page);
  await revealComposerTools(page);
  await page.getByTestId("composer-emoji").click();
  await page.getByTestId("composer-stickers").click();
  await expect(page.getByTestId("sticker-pack-manage")).toBeVisible();
  await expect(
    page.getByTestId("sticker-option-pack:imported-noto:1f602"),
  ).toHaveCount(0);
});

test("a custom noto pack can be selected by its own name", async ({ page }) => {
  const files = unzipSync(
    readFileSync(resolve("../site/market/packs/google-noto.zip")),
  );
  const manifest = JSON.parse(new TextDecoder().decode(files["manifest.json"]));
  manifest.id = "noto";
  manifest.name = "Custom Noto";
  files["manifest.json"] = strToU8(JSON.stringify(manifest));
  await enterBobDm(page);
  await revealComposerTools(page);
  await page.getByTestId("composer-emoji").click();
  await page.getByTestId("composer-stickers").click();
  await page.getByTestId("sticker-pack-manage").click();
  await page
    .getByTestId("pack-manager-sticker")
    .locator('input[type="file"]')
    .setInputFiles({
      name: "noto.zip",
      mimeType: "application/zip",
      buffer: Buffer.from(zipSync(files)),
    });
  await expect(
    page
      .getByTestId("pack-manager-sticker")
      .getByRole("button", { name: "Remove Custom Noto" }),
  ).toBeVisible();
  await page.getByTestId("sticker-pack-back").click();
  await page.getByTestId("sticker-pack-noto").click();
  await expect(
    page.getByTestId("sticker-option-pack:noto:1f602"),
  ).toBeVisible();
  await page.getByTestId("sticker-pack-switcher").click();
  await expect(page.getByTestId("sticker-pack-google-noto")).toHaveCount(0);
});

test("installs a sticker from the verified marketplace catalog", async ({
  page,
}) => {
  const catalog = JSON.parse(
    readFileSync(resolve("../site/market/catalog.json"), "utf8"),
  ) as { id: string }[];
  const entry = catalog.find((item) => item.id === "google-noto");
  if (!entry) throw new Error("Missing sticker catalog entry");
  await page.route("**/marketplace/catalog.json", (route) =>
    route.fulfill({
      contentType: "application/json",
      headers: { "access-control-allow-origin": "*" },
      body: JSON.stringify({ schemaVersion: 1, packs: [entry] }),
    }),
  );
  await page.route("**/marketplace/packs/google-noto/*/*.zip", (route) =>
    route.fulfill({
      contentType: "application/zip",
      headers: { "access-control-allow-origin": "*" },
      body: readFileSync(resolve("../site/market/packs/google-noto.zip")),
    }),
  );
  await enterBobDm(page);
  await revealComposerTools(page);
  await page.getByTestId("composer-emoji").click();
  await page.getByTestId("composer-stickers").click();
  await page.getByTestId("sticker-pack-manage").click();
  const manager = page.getByTestId("pack-manager-sticker");
  await manager.getByRole("button", { name: /^(Install|Reinstall)$/ }).click();
  await expect(
    page
      .getByTestId("pack-manager-sticker")
      .getByRole("button", { name: "Remove Google Noto" }),
  ).toBeVisible();
  await page.getByTestId("sticker-pack-back").click();
  await page.getByTestId("sticker-pack-google-noto").click();
  await expect(
    page.getByTestId("sticker-option-pack:google-noto:1f602"),
  ).toBeVisible();
});

test("composer popovers dismiss on an outside click (no second button press)", async ({
  page,
}) => {
  await enterBobDm(page);

  // Emoji picker: open, then click elsewhere (the message log) → it closes by itself.
  await revealComposerTools(page);
  await page.getByTestId("composer-emoji").click();
  await expect(page.getByTestId("emoji-picker")).toBeVisible();
  await page.getByTestId("conversation-header").click();
  await expect(page.getByTestId("emoji-picker")).toBeHidden();

  // Sticker panel: open, then dismiss with Escape.
  await revealComposerTools(page);
  await page.getByTestId("composer-emoji").click();
  await page.getByTestId("composer-stickers").click();
  await expect(page.getByTestId("sticker-panel")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("sticker-panel")).toBeHidden();
});

test("received sticker image displays without installing the sender's pack", async ({
  page,
}) => {
  await enterBobDm(page);
  const files = unzipSync(
    readFileSync(resolve("../site/market/packs/google-noto.zip")),
  );
  const manifest = JSON.parse(new TextDecoder().decode(files["manifest.json"]));
  const item = manifest.stickers[0];
  const bytes = Array.from(files[item.file]);
  const name = `mt-sticker-v1-${Buffer.from(`pack:uninstalled:${item.id}\n${item.fallback}`).toString("base64url")}.webp`;
  await page.evaluate(
    ({ name, bytes, account }) => {
      const inject = (
        window as unknown as {
          __mockInjectStickerMedia: (
            conv: string,
            name: string,
            bytes: number[],
            mime: string,
          ) => string;
        }
      ).__mockInjectStickerMedia;
      inject(`acc:${account}`, name, bytes, "image/webp");
    },
    { name, bytes, account: BOB.account },
  );
  await expect(page.getByTestId("message-sticker").last()).toHaveAttribute(
    "src",
    /^blob:/,
  );
  await expect(page.getByTestId("message-sticker").last()).toHaveAttribute(
    "alt",
    "[Sticker]",
  );
  await expect
    .poll(() =>
      page
        .getByTestId("message-sticker")
        .last()
        .evaluate((img) => (img as HTMLImageElement).naturalWidth),
    )
    .toBeGreaterThan(0);
  await page.getByTestId("message-sticker").last().click({ button: "right" });
  await page.getByTestId("save-sticker").click();
  await revealComposerTools(page);
  await page.getByTestId("composer-emoji").click();
  await page.getByTestId("composer-stickers").click();
  await expect(page.getByTestId("sticker-pack-uninstalled")).toHaveCount(0);
  const panel = page.getByTestId("sticker-panel");
  await panel.getByRole("button", { name: "My stickers", exact: true }).click();
  const saved = panel.locator("[data-sticker-hash]");
  await expect(saved).toHaveAttribute(
    "data-sticker-hash",
    createHash("sha256").update(Buffer.from(bytes)).digest("hex"),
  );
  await saved.click();
  await expect(page.getByTestId("message-sticker")).toHaveCount(2);
});

for (const theme of ["light", "dark"] as const) {
  test(`semantic stickers stay readable across previews, replies and history (${theme})`, async ({
    page,
  }, testInfo) => {
    await seedThemeBeforeLoad(page, theme);
    await enterBobDm(page);
    const files = unzipSync(
      readFileSync(resolve("../site/market/packs/cats.zip")),
    );
    const manifest = JSON.parse(
      new TextDecoder().decode(files["manifest.json"]),
    );
    const item = manifest.stickers[0];
    const bytes = Array.from(files[item.file]);
    const ext = item.file.split(".").pop();
    const mime = ext === "jpg" ? "image/jpeg" : `image/${ext}`;
    const name = `mt-sticker-v2-${Buffer.from(`pack:uninstalled:calm\n🙂\n静下心`).toString("base64url")}.${ext}`;
    await page.evaluate(
      ({ name, bytes, mime, account }) => {
        (
          window as unknown as {
            __mockInjectStickerMedia: (
              conv: string,
              name: string,
              bytes: number[],
              mime: string,
            ) => string;
          }
        ).__mockInjectStickerMedia(`acc:${account}`, name, bytes, mime);
      },
      { name, bytes, mime, account: BOB.account },
    );
    const sticker = page.getByTestId("message-sticker").last();
    await expect(sticker).toHaveAttribute("alt", "[静下心]");
    await expect(sticker).toHaveAttribute("src", /^blob:/);
    await expect(
      page.getByTestId(`conversation-row-${BOB.account}`),
    ).toContainText("[静下心]");
    await expect(page.getByTestId("chat-shell")).not.toContainText(name);
    await sticker.click({ button: "right" });
    await page.getByTestId("msg-reply").click();
    await expect(page.getByTestId("composer-reply-banner")).toContainText(
      "[静下心]",
    );
    await page.getByRole("button", { name: "Cancel reply" }).click();
    await page.getByTestId("conversation-history-trigger").click();
    await page.getByTestId("history-search-input").fill("静下心");
    await expect(page.getByTestId("history-row")).toHaveCount(1);
    await expect(page.getByTestId("history-row")).toContainText("[静下心]");
    await expect(
      page.getByTestId("conversation-history-dialog"),
    ).not.toContainText(name);
    await page.keyboard.press("Escape");
    for (const viewport of [
      { width: 1100, height: 800 },
      { width: 760, height: 620 },
    ]) {
      await page.setViewportSize(viewport);
      await expect(sticker).toBeVisible();
      await expect
        .poll(async () => {
          const bounds = await sticker.boundingBox();
          return (
            bounds !== null &&
            bounds.width >= 120 &&
            bounds.width <= 128 &&
            bounds.height >= 120 &&
            bounds.height <= 128
          );
        })
        .toBe(true);
      const screenshotName = `sticker-${theme}-${viewport.width}x${viewport.height}`;
      const path = testInfo.outputPath(`${screenshotName}.png`);
      await page.screenshot({ path });
      await testInfo.attach(screenshotName, { path, contentType: "image/png" });
    }
  });
}

test("organize, tag, export and restore individual stickers without installing a pack", async ({
  page,
}, info) => {
  const pack = parsePack(
    readFileSync(resolve("../site/market/packs/google-noto.zip")),
  );
  if (pack.kind !== "sticker") throw Error("fixture");
  await enterBobDm(page);
  await revealComposerTools(page);
  await page.getByTestId("composer-emoji").click();
  await page.getByTestId("composer-stickers").click();
  const panel = page.getByTestId("sticker-panel");
  const button = (name: string) =>
    panel.getByRole("button", { name, exact: true });
  await button("My stickers").click();
  await panel.locator("input[multiple]").setInputFiles(
    pack.stickers.slice(0, 21).map(({ url }, i) => {
      const [header, body] = url.split(",");
      const mimeType = header.slice(5, -7);
      return {
        name: i + "." + mimeType.split("/")[1],
        mimeType,
        buffer: Buffer.from(body, "base64"),
      };
    }),
  );
  const tiles = panel.locator("[data-sticker-hash]");
  await expect(button("Next page")).toBeEnabled();
  await expect(tiles.first()).toBeEnabled();
  const hash = await tiles.first().getAttribute("data-sticker-hash");
  await tiles.first().hover();
  await page.mouse.down();
  await button("Next page").hover();
  await expect(tiles).toHaveCount(1);
  await tiles.first().hover();
  await page.mouse.up();
  await expect(tiles.first()).toHaveAttribute("data-sticker-hash", hash!);
  await tiles.first().click({ button: "right" });
  await page.getByText("Edit search tags", { exact: true }).click();
  await panel.getByLabel("Edit search tags").fill("discarded-tag");
  await button("Cancel").press("Enter");
  await expect(tiles.first()).toBeFocused();
  await tiles.first().click({ button: "right" });
  await page.getByText("Edit search tags", { exact: true }).click();
  await expect(panel.getByLabel("Edit search tags")).not.toHaveValue(
    "discarded-tag",
  );
  await panel.getByLabel("Edit search tags").fill("personal-wave");
  await button("Save").click();
  const search = panel.getByRole("searchbox");
  await search.fill("personal-wave");
  await expect(tiles).toHaveCount(1);
  await search.fill("");
  await button("Organize").click();
  const download = page.waitForEvent("download");
  await button("Export stickers").click();
  const archive = info.outputPath("saved.mtstickers");
  await (await download).saveAs(archive);
  const first = await tiles.first().getAttribute("data-sticker-hash");
  await tiles.first().click();
  await button("Next page").click();
  await tiles.first().click();
  await button("Remove from my stickers").click();
  await expect(tiles).toHaveCount(19);
  await button("Undo").click();
  await expect(button("Next page")).toBeVisible();
  await button("Previous page").click();
  await expect(tiles.first()).toHaveAttribute("data-sticker-hash", first!);
  if (await button("Organize").isVisible()) await button("Organize").click();
  await tiles.first().click();
  await button("Remove from my stickers").click();
  await panel.locator('input[accept=".mtstickers"]').setInputFiles(archive);
  await expect(panel.getByText("Added to stickers")).toBeVisible();
  await expect(button("Next page")).toBeEnabled();
});

test("save one installed sticker and resend it from the personal collection", async ({
  page,
}) => {
  await seedMarketPacks(page, ["google-noto"]);
  await enterBobDm(page);
  await revealComposerTools(page);
  await page.getByTestId("composer-emoji").click();
  await page.getByTestId("composer-stickers").click();
  const panel = page.getByTestId("sticker-panel");
  const source = page.getByTestId("sticker-option-pack:google-noto:1f602");
  await source.click({ button: "right" });
  await page.getByTestId("save-sticker").click();
  await panel.getByRole("button", { name: "My stickers", exact: true }).click();
  const saved = panel.locator("[data-sticker-hash]");
  await expect(saved).toHaveCount(1);
  await saved.click();
  await expect(page.getByTestId("message-sticker").last()).toBeVisible();
  await page.getByTestId("message-sticker").last().click({ button: "right" });
  await expect(page.getByTestId("save-sticker")).toBeDisabled();
});

test("installs a shared pack without subscribing, retries and reopens offline", async ({
  page,
}, testInfo) => {
  await page.setViewportSize({ width: 760, height: 620 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  const base = "https://stickers.example/community";
  const url = base + "/catalog.json";
  const zip = readFileSync(resolve("../site/market/packs/google-noto.zip"));
  const files = unzipSync(zip);
  const manifest = JSON.parse(new TextDecoder().decode(files["manifest.json"]));
  const item = manifest.stickers[0];
  const listing = JSON.parse(
    readFileSync(resolve("../site/market/catalog.json"), "utf8"),
  ).find((p: { id: string }) => p.id === "google-noto");
  const hits: string[] = [];
  const headers = { "access-control-allow-origin": "*" };
  await page.route(base + "/**", (route) => {
    const request = route.request().url();
    hits.push(request);
    if (request === url)
      return route.fulfill({
        headers,
        status: hits.length === 1 ? 503 : 200,
        json: { schemaVersion: 1, packs: [listing] },
      });
    if (request === base + "/" + listing.file)
      return route.fulfill({
        headers,
        contentType: "application/zip",
        body: zip,
      });
    return route.abort();
  });
  await enterBobDm(page);
  const name = `mt-sticker-v1-${Buffer.from(`pack:google-noto:${item.id}\n${item.fallback}`).toString("base64url")}.webp`;
  await page.evaluate(
    async ({ name, art, account, origin }) => {
      const path = "/src/lib/stickerOrigin.ts";
      const { attachOrigin } = await import(/* @vite-ignore */ path);
      const bytes = attachOrigin(Uint8Array.from(art), "image/webp", origin);
      (
        window as unknown as {
          __mockInjectStickerMedia: (
            conv: string,
            name: string,
            bytes: number[],
            mime: string,
          ) => string;
        }
      ).__mockInjectStickerMedia(
        "acc:" + account,
        name,
        Array.from(bytes),
        "image/webp",
      );
    },
    {
      name,
      art: Array.from(files[item.file]),
      account: BOB.account,
      origin: { url, sha256: listing.sha256, version: listing.version },
    },
  );
  const button = page
    .getByRole("button", { name: /^View sticker pack · / })
    .last();
  await button.press("Enter");
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText(url);
  const install = dialog.getByRole("button", { name: "Install sticker pack" });
  await expect(install).toBeVisible();
  expect(hits).toEqual([]);
  await expect(dialog).toHaveCSS("animation-name", "none");
  await page.screenshot({
    animations: "disabled",
    path: testInfo.outputPath("sticker-source.png"),
  });
  await install.click();
  await expect(dialog.getByRole("alert")).toContainText("unavailable");
  await expect(install).toBeFocused();
  await install.click();
  const open = dialog.getByRole("button", { name: "Open in sticker picker" });
  await expect(open).toBeVisible();
  await expect(dialog.locator("img")).toHaveCount(manifest.stickers.length);
  await page.screenshot({
    animations: "disabled",
    path: testInfo.outputPath("sticker-installed.png"),
  });
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  await expect(button).toBeFocused();
  await button.click();
  await open.press("Enter");
  await expect(page.getByTestId("sticker-pack-switcher")).toBeFocused();
  await expect(page.getByTestId("sticker-pack-switcher")).toHaveText(
    "Google Noto",
  );
  await expect(page.getByTestId("message-sticker")).toHaveCount(1);
  await page.getByTestId("sticker-option-pack:google-noto:1f602").click();
  await expect(page.getByTestId("message-sticker")).toHaveCount(2);
  const forwarded = await page.evaluate(async () => {
    const path = "/src/lib/stickerOrigin.ts";
    const { splitOrigin } = await import(/* @vite-ignore */ path);
    const bytes = (window as unknown as { __lastWrittenFileBytes: number[] })
      .__lastWrittenFileBytes;
    return splitOrigin(Uint8Array.from(bytes), "image/webp").origin;
  });
  expect(forwarded).toEqual({
    url,
    sha256: listing.sha256,
    version: listing.version,
  });
  expect(hits).toEqual([url, url, base + "/" + listing.file]);
  expect(
    await page.evaluate(() =>
      Object.keys(localStorage)
        .filter((k) => k.startsWith("mock-marketplace-registry:"))
        .map((k) => localStorage[k])
        .join(),
    ),
  ).not.toContain(url);
});

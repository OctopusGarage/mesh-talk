import { test, expect } from "./tauri-mock";
import {
  enterChat,
  openBobDm,
  revealComposerAttachments,
  revealComposerCamera,
} from "./helpers/session";
import { seedMarketPacks } from "./helpers/packs";
import { prepareForScreenshot, snapshotName } from "./helpers/visual-snapshot";
import {
  expectElementsWithin,
  expectMinTargetSize,
  expectNoHorizontalOverflow,
  expectVisibleFocus,
} from "./helpers/ui-audit";

test.use({ viewport: { width: 820, height: 620 } });

test("composer toolbar targets have visible keyboard focus at narrow width", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await page.getByTestId("composer-input").fill("composer audit");
  await page.getByTestId("composer-more-tools").click();

  for (const id of [
    "composer-screenshot",
    "composer-camera-menu",
    "composer-attachments",
    "composer-emoji",
    "composer-voice",
    "composer-send",
  ]) {
    await expectMinTargetSize(page.getByTestId(id), 36, id);
    await expectVisibleFocus(page, page.getByTestId(id));
  }

  for (const id of [
    "composer-attach",
    "composer-attach-directory",
    "composer-image",
    "composer-camera",
  ]) {
    if (id.startsWith("composer-attach")) await revealComposerAttachments(page);
    else await revealComposerCamera(page);
    await expectMinTargetSize(page.getByTestId(id), 36, id);
    await expectVisibleFocus(page, page.getByTestId(id));
  }
});

test("expression popovers fit and support keyboard navigation at narrow width", async ({
  page,
}) => {
  await seedMarketPacks(page, ["google-noto"]);
  await enterChat(page);
  await openBobDm(page);
  await page.getByTestId("composer-input").fill("composer audit");
  await page.getByTestId("composer-more-tools").click();
  await page.getByTestId("composer-emoji").click();
  await expect(page.getByTestId("composer-emoji")).toHaveAttribute(
    "aria-expanded",
    "true",
  );
  await expect(page.getByTestId("emoji-picker")).toBeVisible();
  await expectElementsWithin(page, '[data-testid="expression-picker"]', "body");
  await expectMinTargetSize(
    page.getByTestId("composer-stickers"),
    36,
    "sticker tab",
  );
  await page.getByTestId("composer-emoji-tab").focus();
  await page.keyboard.press("ArrowRight");
  await expect(page.getByTestId("sticker-panel")).toBeVisible();
  await expect(page.getByTestId("composer-stickers")).toBeFocused();
  await page.keyboard.press("ArrowLeft");
  await expect(page.getByTestId("emoji-picker")).toBeVisible();
  await expectVisibleFocus(page, page.getByTestId("emoji-option-😀"));
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("composer-emoji")).toHaveAttribute(
    "aria-expanded",
    "false",
  );

  await page.getByTestId("composer-emoji").click();
  await page.getByTestId("composer-stickers").click();
  await expect(page.getByTestId("sticker-panel")).toBeVisible();
  await expectElementsWithin(page, '[data-testid="expression-picker"]', "body");
  await expectVisibleFocus(
    page,
    page.getByTestId("sticker-option-pack:google-noto:1f602"),
  );
  await page.keyboard.press("Escape");
});

test("screenshot menu fits and has visible keyboard focus at narrow width", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await page.getByTestId("composer-input").fill("composer audit");
  await page.getByTestId("composer-more-tools").click();
  await page.getByTestId("composer-screenshot").click();
  await expect(page.getByTestId("screenshot-menu")).toBeVisible();
  await expectElementsWithin(page, '[data-testid="screenshot-menu"]', "body");
  await expectVisibleFocus(page, page.getByTestId("screenshot-now"));
  await expectNoHorizontalOverflow(page, "composer popovers");
});

test.describe("composer visual baselines", () => {
  test.use({ viewport: { width: 1280, height: 800 } });

  test("composer toolbar and input row match the committed baseline", async ({
    page,
  }) => {
    await enterChat(page);
    await openBobDm(page);
    await page.getByTestId("composer-input").fill("composer audit");
    await prepareForScreenshot(page);

    await expect(page.getByTestId("composer")).toHaveScreenshot(
      snapshotName("composer-toolbar", "dark", 1280, 800),
    );
  });
});

test.describe("narrow composer pane", () => {
  test.use({ viewport: { width: 760, height: 620 } });

  test("composer popovers fit when a persisted wide sidebar narrows the chat pane", async ({
    page,
  }) => {
    await seedMarketPacks(page, ["google-noto"]);
    await page.addInitScript(() => {
      localStorage.setItem("mesh-talk-sidebar-width", "460");
    });
    await enterChat(page);
    await openBobDm(page);
    await prepareForScreenshot(page);
    await page.getByTestId("composer-more-tools").click();

    await revealComposerAttachments(page);
    await expect(page.getByTestId("composer-attach-directory")).toBeVisible();
    await expectElementsWithin(
      page,
      '[data-composer-popover][data-state="open"]',
      "body",
    );
    await expectNoHorizontalOverflow(page, "narrow pane attachment menu");
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("composer-attachments")).toBeFocused();
    await revealComposerCamera(page);
    await expect(page.getByTestId("composer-image")).toBeVisible();
    await expectElementsWithin(
      page,
      '[data-composer-popover][data-state="open"]',
      "body",
    );
    await expectNoHorizontalOverflow(page, "narrow pane camera menu");
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("composer-camera-menu")).toBeFocused();

    await page.getByTestId("composer-emoji").click();
    await expect(page.getByTestId("emoji-picker")).toBeVisible();
    await expectElementsWithin(
      page,
      '[data-testid="expression-picker"]',
      "body",
    );
    await expectNoHorizontalOverflow(page, "narrow pane emoji picker");
    await expect(page.getByTestId("expression-picker")).toHaveScreenshot(
      snapshotName("composer-emoji", "dark", 760, 620),
      {
        maxDiffPixelRatio: 0.2,
      },
    );
    await page.keyboard.press("Escape");

    await page.getByTestId("composer-emoji").click();
    await page.getByTestId("composer-stickers").click();
    await expect(page.getByTestId("sticker-panel")).toBeVisible();
    await expectElementsWithin(
      page,
      '[data-testid="expression-picker"]',
      "body",
    );
    await expectNoHorizontalOverflow(page, "narrow pane sticker panel");
    await expect(page.getByTestId("sticker-pack-switcher")).toContainText(
      "Google Noto",
    );
    await expect(
      page.getByTestId("sticker-option-pack:google-noto:1f602"),
    ).toBeVisible();
    const thumb = page
      .getByTestId("sticker-option-pack:google-noto:1f602")
      .locator("img");
    await expect(thumb).toBeVisible();
    const { width, height } = await thumb.evaluate((image) => {
      const box = image.getBoundingClientRect();
      return { width: box.width, height: box.height };
    });
    expect(height, `Thumbnail is ${width} × ${height} CSS pixels`).toBeCloseTo(
      width,
      1,
    );
    await expect(thumb).toHaveCSS("object-fit", "contain");
    await expect(page.getByTestId("expression-picker")).toHaveScreenshot(
      snapshotName("composer-stickers", "dark", 760, 620),
    );
    await page.keyboard.press("Escape");

    await page.getByTestId("composer-screenshot").click();
    await expect(page.getByTestId("screenshot-menu")).toBeVisible();
    await expectElementsWithin(page, '[data-testid="screenshot-menu"]', "body");
    await expectNoHorizontalOverflow(page, "narrow pane screenshot menu");
    await expect(page.getByTestId("screenshot-menu")).toHaveScreenshot(
      snapshotName("composer-screenshot", "dark", 760, 620),
      {
        maxDiffPixelRatio: 0.08,
      },
    );
  });
});

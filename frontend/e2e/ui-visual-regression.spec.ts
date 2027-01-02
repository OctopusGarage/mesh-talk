import { test, expect } from "./tauri-mock";
import {
  waitForChatShell,
  enterChat,
  openBobDm,
  seedThemeBeforeLoad,
} from "./helpers/session";
import {
  prepareForScreenshot,
  snapshotName,
  windowsSnapshotProfile,
} from "./helpers/visual-snapshot";

const THEMES = [
  "light",
  "dark",
  "oled",
  "argentina",
  "barcelona",
  "messi",
  "nature",
  "cat-acrylic",
] as const;

const VIEWPORTS = [
  { width: 1280, height: 800 },
  { width: 760, height: 620 },
] as const;

test("first-run sign-in keeps a quiet, bounded surface", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/");
  await expect(page.getByTestId("login-form")).toBeVisible();
  await prepareForScreenshot(page);
  await expect(page).toHaveScreenshot(snapshotName("login", "dark", 1280, 800));
});

for (const theme of ["light", "dark"] as const) {
  test(`first-run registration remains readable in a short ${theme} window`, async ({
    page,
  }) => {
    await seedThemeBeforeLoad(page, theme);
    await page.setViewportSize({ width: 760, height: 520 });
    await page.goto("/");
    await page.getByTestId("login-tab-register").click();
    await expect(page.getByTestId("login-stay-signed-in")).toBeEnabled();
    await expect(page.getByTestId("login-submit")).toBeInViewport();
    await prepareForScreenshot(page);
    const mark = page
      .locator(".login-panel")
      .getByRole("img", { name: "Mesh-Talk" });
    await expect(mark).toHaveCSS("width", "40px");
    await expect(mark).toHaveCSS("height", "40px");
    const name = snapshotName("register", theme, 760, 520);
    // Native system font metrics change wrapping and form height in this short
    // viewport. Reuse reviewed platform/font references without relaxing the diff.
    const profile =
      process.platform === "win32"
        ? await windowsSnapshotProfile(page.locator("#password-guidance"))
        : process.platform;
    const reference = ["linux", "win32"].includes(process.platform)
      ? name.replace(".png", `-${profile}.png`)
      : name;
    await expect(page).toHaveScreenshot(reference);
  });
}

test("no peers offers a direct connection path", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto("/");
  await page.evaluate(() => {
    (
      window as unknown as { __mockClearRoster: () => void }
    ).__mockClearRoster();
  });
  await page.getByTestId("login-tab-signin").click();
  await page.getByTestId("login-username").fill("tester");
  await page.getByTestId("login-password").fill("password123");
  await page.getByTestId("login-submit").click();
  await waitForChatShell(page);
  const shell = page.getByTestId("chat-shell");
  const help = shell.getByRole("button", {
    name: "Connection help",
    exact: true,
  });
  await prepareForScreenshot(page);
  for (const action of [
    shell.getByRole("button", { name: "Connect to someone", exact: true }),
    help,
    shell.getByRole("button", { name: "Connect a phone", exact: true }),
  ]) {
    await expect(action).toBeVisible();
    await expect(action).toBeInViewport({ ratio: 1 });
  }
  await expect(shell).toHaveScreenshot(
    snapshotName("no-peers", "dark", 1280, 800),
  );
  await help.click();
  await expect(page.getByTestId("diagnostics-dialog")).toBeVisible();
  await expect(page.getByTestId("diagnostics-tab-help")).toHaveAttribute(
    "data-state",
    "active",
  );
});

test("empty conversation keeps the composer in view", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await enterChat(page);
  await openBobDm(page);
  await page.getByTestId("conversation-history-trigger").click();
  await page.getByTestId("clear-history").click();
  await page.getByTestId("clear-history-confirm").click();
  await expect(page.getByTestId("conversation-empty")).toBeVisible();
  await expect(page.getByTestId("composer-input")).toBeVisible();
  await expect(page.getByTestId("clear-history-dialog")).toBeHidden();
  await expect(page.getByTestId("conversation-history-dialog")).toBeHidden();
  await prepareForScreenshot(page);
  await expect(page.getByTestId("chat-shell")).toHaveScreenshot(
    snapshotName("conversation-empty", "dark", 1280, 800),
  );
});

test("failed send keeps retry visible beside the message", async ({ page }) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  // Keep the sidebar preview and failed bubble on the same stable clock.
  await page.clock.setFixedTime(new Date("2026-01-16T03:00:00Z"));
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate(() => {
    (
      window as unknown as { __mockFailNext: (command: string) => void }
    ).__mockFailNext("owner_enqueue_text");
  });
  await page
    .getByTestId("composer-input")
    .fill("Please send this when you can");
  await page.getByTestId("composer-send").click();
  await expect(
    page.getByText("Couldn't send — network unreachable"),
  ).toBeVisible();
  await expect(page.getByRole("button", { name: "Retry" })).toBeVisible();
  await prepareForScreenshot(page);
  await expect(page.getByTestId("chat-shell")).toHaveScreenshot(
    snapshotName("failed-send", "dark", 1280, 800),
  );
  const retry = page.getByRole("button", { name: "Retry" });
  await retry.focus();
  await retry.press("Enter");
  await expect(retry).toHaveCount(0);
  await expect(
    page
      .getByTestId("message-bubble")
      .filter({ hasText: "Please send this when you can" }),
  ).toHaveCount(1);
});

for (const viewport of VIEWPORTS) {
  test.describe(`shell matrix ${viewport.width}x${viewport.height}`, () => {
    test.use({ viewport });

    for (const theme of THEMES) {
      test(`shell ${theme}`, async ({ page }) => {
        await seedThemeBeforeLoad(page, theme);
        await enterChat(page);
        if (!["light", "dark", "oled"].includes(theme)) {
          await expect(page.locator("html")).toHaveAttribute(
            "data-palette",
            theme,
          );
          await expect
            .poll(() =>
              page.evaluate(async (id) => {
                const path = "/src/store/packs.ts";
                const { installedTheme } = await import(
                  /* @vite-ignore */ path
                );
                return installedTheme(id)?.id;
              }, theme),
            )
            .toBe(theme);
        }
        await prepareForScreenshot(page);
        await openBobDm(page);

        const shell = page.getByTestId("chat-shell");
        await expect(shell).toBeVisible();
        const rail = shell.getByTestId("sidebar-shortcuts");
        await expect(rail).toHaveAttribute(
          "data-navigation",
          viewport.width === 760 ? "icons" : "labels",
        );
        await expect(
          rail.getByRole("button", { name: "My drive", exact: true }),
        ).toBeInViewport({ ratio: 1 });
        await expect(shell.getByTestId("composer-input")).toBeInViewport({
          ratio: 1,
        });
        const name = snapshotName(
          "chat-shell",
          theme,
          viewport.width,
          viewport.height,
        );
        // The wide acrylic header and compact shells expose enough native font variation to need
        // reviewed platform references; keep the same strict comparison threshold.
        const profile =
          process.platform === "win32" &&
          ["light", "dark", "oled"].includes(theme) &&
          viewport.width === 760
            ? await windowsSnapshotProfile(
                page.getByText("hey, welcome to the mesh", { exact: true }),
              )
            : process.platform;
        const needsPlatformReference =
          (theme === "cat-acrylic" &&
            viewport.width === 1280 &&
            process.platform === "darwin") ||
          (viewport.width === 760 &&
            ((["light", "dark", "oled"].includes(theme) &&
              ["linux", "win32"].includes(process.platform)) ||
              (theme === "cat-acrylic" && process.platform === "linux")));
        const reference = needsPlatformReference
          ? name.replace(".png", `-${profile}.png`)
          : name;
        await expect(shell).toHaveScreenshot(
          reference,
          // Detailed artwork rasterizes differently on Linux and macOS at compact size.
          ["argentina", "barcelona", "messi", "nature", "cat-acrylic"].includes(
            theme,
          ) && viewport.width === 760
            ? { maxDiffPixelRatio: 0.04 }
            : {},
        );
      });
    }
  });
}

for (const theme of ["light", "dark"] as const) {
  for (const viewport of [
    { width: 1280, height: 800 },
    { width: 760, height: 520 },
  ]) {
    test(`unread review ${theme} ${viewport.width}x${viewport.height}`, async ({
      page,
    }) => {
      await seedThemeBeforeLoad(page, theme);
      await page.setViewportSize(viewport);
      await enterChat(page);
      await page.evaluate(() => {
        const emit = (
          window as unknown as {
            __mockEmit: (event: string, payload: unknown) => void;
          }
        ).__mockEmit;
        emit("dm-received", {
          from: "device_bob_2222",
          from_name: "bob",
          text: "An unread message",
          message_id: "review-dm",
          from_account: "acc_bob_bbbb2222",
          reply_to: null,
        });
        emit("dm-received", {
          from: "sender-not-in-directory",
          from_name: "Unknown",
          text: "Waiting for discovery",
          reply_to: null,
        });
      });
      await page.getByTestId("unread-review-trigger").click();
      const review = page.getByTestId("unread-review");
      await expect(
        review.getByText("Waiting to identify sender", { exact: true }),
      ).toBeVisible();
      await expect(
        review.getByRole("button", { name: "Mark all as read", exact: true }),
      ).toBeInViewport();
      expect(
        await review.evaluate(
          (element) => element.scrollWidth <= element.clientWidth + 1,
        ),
      ).toBe(true);
      await prepareForScreenshot(page);
      const name = snapshotName(
        "unread-review",
        theme,
        viewport.width,
        viewport.height,
      );
      const profile =
        process.platform === "win32"
          ? await windowsSnapshotProfile(
              review.getByText("Waiting to identify sender", { exact: true }),
            )
          : process.platform;
      const reference = ["linux", "win32"].includes(process.platform)
        ? name.replace(".png", `-${profile}.png`)
        : name;
      await expect(review).toHaveScreenshot(reference);
      await page.keyboard.press("Escape");
      await expect(page.getByTestId("unread-review-trigger")).toBeFocused();
    });
  }
}

test("tab motion follows pointer input and respects keyboard and reduced motion", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await page.goto("/");
  const tabs = page.getByRole("tablist");
  await page.getByTestId("login-tab-register").click();
  await expect(tabs).toHaveAttribute("data-pointer-motion", "true");
  await expect(tabs.locator(".tab-indicator")).toBeVisible();
  await page.getByTestId("login-tab-register").press("ArrowLeft");
  await expect(page.getByTestId("login-tab-signin")).toHaveAttribute(
    "data-state",
    "active",
  );
  await expect(tabs).not.toHaveAttribute("data-pointer-motion");
  await page.getByTestId("login-tab-signin").evaluate((tab) => {
    tab.style.width = "120px";
    tab.style.justifySelf = "start";
  });
  await expect
    .poll(async () =>
      tabs
        .locator(".tab-indicator")
        .evaluate((el) => el.getBoundingClientRect().width),
    )
    .toBe(120);
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.getByTestId("login-tab-register").click();
  await expect(tabs.locator(".tab-indicator")).toHaveCSS(
    "transition-property",
    "color, background-color, border-color, opacity",
  );
});

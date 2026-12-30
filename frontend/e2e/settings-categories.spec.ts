import zhHans from "../src/locales/zh-Hans.json" with { type: "json" };
import type { Page } from "@playwright/test";
import { test, expect } from "./tauri-mock";
import { enterChat } from "./helpers/session";
import { openSidebarMenuAction } from "./helpers/sidebar-actions";
import { selectSettingsCategory, settingsCategories } from "./helpers/settings";
import { expectDialogFitsViewport } from "./helpers/ui-audit";

async function failLoadUntilRetry(page: Page, command: string) {
  await page.evaluate((blocked) => {
    const win = window as unknown as {
      __settingsBlockedLoad: string | null;
      __TAURI_INTERNALS__: {
        invoke: (
          command: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };
    win.__settingsBlockedLoad = blocked;
    const original = win.__TAURI_INTERNALS__.invoke;
    win.__TAURI_INTERNALS__.invoke = (next, args) =>
      next === win.__settingsBlockedLoad
        ? Promise.reject(new Error("load unavailable"))
        : original(next, args);
  }, command);
}
async function allowLoadRetry(page: Page) {
  await page.evaluate(() => {
    (
      window as unknown as { __settingsBlockedLoad: string | null }
    ).__settingsBlockedLoad = null;
  });
}

for (const viewport of [
  { width: 1440, height: 1000 },
  { width: 760, height: 520 },
]) {
  test(`all settings categories expose one page at ${viewport.width}x${viewport.height}`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport);
    await enterChat(page);
    await openSidebarMenuAction(page, "sidebar-nav-settings");
    const dialog = page.getByTestId("settings-dialog");
    await expect(page.getByTestId("settings-page-general")).toBeVisible();
    const general = page.getByTestId("settings-nav-general");
    await general.focus();
    await general.press("ArrowDown");
    await expect(page.getByTestId("settings-nav-appearance")).toBeFocused();
    await expect(general).toHaveAttribute("aria-current", "page");
    await page.keyboard.press("End");
    await expect(page.getByTestId("settings-nav-integrations")).toBeFocused();
    await page.keyboard.press(
      (await page.evaluate(() =>
        /Mac OS X|Macintosh/i.test(navigator.userAgent),
      ))
        ? "Meta+f"
        : "Control+f",
    );
    await expect(
      dialog.getByRole("combobox", { name: "Search settings" }),
    ).toBeFocused();
    await page.keyboard.press("Shift+Tab");
    for (const category of Object.keys(
      settingsCategories,
    ) as (keyof typeof settingsCategories)[]) {
      await selectSettingsCategory(page, category);
      const panel = page.getByTestId(`settings-page-${category}`);
      const controlByCategory = {
        general: "#setting-launch-at-login",
        shortcuts: "#setting-screenshot-capture",
        appearance: '[data-testid="theme-picker"]',
        notifications: "#setting-notifications",
        connection: "#setting-discovery-scope",
        delivery: "#setting-post-office",
        assistance: "#setting-assistance-enabled",
        permissions: '[data-testid="notification-permission"]',
        privacy: "#setting-privacy-level",
        integrations: "#setting-local-agent-access",
        files: '[data-testid="global-attachment-receive"]',
        history: '[data-testid="settings-retention-select"]',
      };
      await expect(panel.locator(controlByCategory[category])).toBeVisible();
      await expect(
        panel.getByRole("heading", {
          name: settingsCategories[category],
          exact: true,
        }),
      ).toBeVisible();
      await expect(
        dialog.locator('[data-testid^="settings-page-"]'),
      ).toHaveCount(1);
      await expect(dialog.locator('[aria-current="page"]')).toHaveCount(1);
      await expectDialogFitsViewport(page, "settings-dialog");
      expect(
        await dialog.evaluate(
          (element) => element.scrollWidth - element.clientWidth,
        ),
      ).toBeLessThanOrEqual(1);
      await expect(
        dialog.getByRole("heading", { name: "Settings", exact: true }),
      ).toBeInViewport();
      await expect(
        dialog.getByRole("button", { name: "Close", exact: true }),
      ).toBeInViewport();
      await expect(
        page.getByTestId(`settings-nav-${category}`),
      ).toBeInViewport();
    }
  });
}

test("retention tightening waits for confirmation and cancellation preserves history", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const win = window as unknown as {
      __retentionWrites: number[];
      __TAURI_INTERNALS__: {
        invoke: (
          command: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };
    win.__retentionWrites = [];
    const original = win.__TAURI_INTERNALS__.invoke;
    win.__TAURI_INTERNALS__.invoke = async (command, args) => {
      if (
        command === "set_app_settings" &&
        typeof (args.settings as Record<string, unknown>)?.retention_days ===
          "number"
      )
        win.__retentionWrites.push(
          (args.settings as { retention_days: number }).retention_days,
        );
      return original(command, args);
    };
  });
  const writes = () =>
    page.evaluate(
      () =>
        (window as unknown as { __retentionWrites: number[] })
          .__retentionWrites,
    );
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "history");
  const retention = page.getByTestId("settings-retention-select");
  await expect(retention).toHaveValue("0");
  await retention.selectOption("30");
  await expect(
    page.getByRole("button", { name: "Delete older history", exact: true }),
  ).toBeVisible();
  expect(await writes()).toEqual([]);
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(retention).toHaveValue("0");
  expect(await writes()).toEqual([]);
  await retention.selectOption("30");
  await page
    .getByRole("button", { name: "Delete older history", exact: true })
    .click();
  await expect(retention).toHaveValue("30");
  expect(await writes()).toEqual([30]);
  await retention.selectOption("7");
  await expect(
    page.getByRole("button", { name: "Delete older history", exact: true }),
  ).toBeVisible();
  expect(await writes()).toEqual([30]);
  await page
    .getByRole("button", { name: "Create a backup first", exact: true })
    .click();
  await expect(page.getByTestId("recovery-export-key")).toBeVisible();
  expect(await writes()).toEqual([30]);
});

test("privacy preset and notification preview share saved state across pages", async ({
  page,
}) => {
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "privacy");
  await page.getByLabel("Device privacy preset").selectOption("strict");
  const saveStatus = page
    .getByTestId("settings-dialog")
    .locator('[role="status"][aria-live="polite"]');
  await expect(saveStatus).toHaveText("Preset selection is not applied yet.");
  await page.getByRole("button", { name: "Apply preset", exact: true }).click();
  await expect(saveStatus).toHaveText("Saved");
  await page
    .getByRole("button", {
      name: "Manage message previews in Notifications & calls",
      exact: true,
    })
    .click();
  await expect(page.getByTestId("settings-nav-notifications")).toHaveAttribute(
    "aria-current",
    "page",
  );
  const preview = page.getByRole("switch", {
    name: "Show message previews",
    exact: true,
  });
  await expect(preview).toBeFocused();
  await expect(preview).toHaveAttribute("aria-checked", "false");
  await preview.click();
  await expect(preview).toHaveAttribute("aria-checked", "true");
  await selectSettingsCategory(page, "privacy");
  await expect(page.getByLabel("Device privacy preset")).toHaveValue("custom");
  await expect(page.getByLabel("Automatic lock")).toHaveValue("60");
  await selectSettingsCategory(page, "notifications");
  await expect(preview).toHaveAttribute("aria-checked", "true");
});

test("relay dependencies explain disabled controls and retain saved preferences", async ({
  page,
}) => {
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "connection");
  const relay = page.getByRole("switch", {
    name: "Use post-office relays",
    exact: true,
  });
  const bridge = page.getByRole("switch", {
    name: "Discover peers through a post office",
    exact: true,
  });
  const send = page.getByRole("switch", {
    name: "Send through post offices",
    exact: true,
  });
  const receive = page.getByRole("switch", {
    name: "Receive through post offices",
    exact: true,
  });
  const preferred = page.locator("#setting-bridge-hub");
  await bridge.click();
  await selectSettingsCategory(page, "delivery");
  await page.getByText("Advanced delivery settings").click();
  await send.click();
  await relay.click();
  await expect(send).toBeDisabled();
  await expect(receive).toBeDisabled();
  await expect(preferred).toBeDisabled();
  await expect(
    page
      .getByText(
        "Inactive because post-office relays are off. Your saved preference is kept.",
      )
      .first(),
  ).toBeVisible();
  await selectSettingsCategory(page, "connection");
  await expect(bridge).toBeDisabled();
  await selectSettingsCategory(page, "delivery");
  await relay.click();
  await page.getByText("Advanced delivery settings").click();
  await expect(send).toHaveAttribute("aria-checked", "false");
  await expect(receive).toHaveAttribute("aria-checked", "true");
  await selectSettingsCategory(page, "connection");
  await expect(bridge).toBeEnabled();
  await expect(bridge).toHaveAttribute("aria-checked", "true");
  await page.getByTestId("invisible-switch").click();
  await page.getByTestId("invisible-confirm").click();
  await expect(bridge).toBeDisabled();
  await expect(bridge).toHaveAttribute("aria-checked", "true");
  await expect(
    page.getByText("Inactive while Invisible mode is on.").first(),
  ).toBeVisible();
});

test("unavailable privacy disables bridge discovery with an explanation", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const win = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke: (
          command: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };
    const original = win.__TAURI_INTERNALS__.invoke;
    win.__TAURI_INTERNALS__.invoke = (command, args) =>
      command === "get_privacy"
        ? Promise.reject(new Error("privacy unavailable"))
        : original(command, args);
  });
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "connection");
  await expect(
    page.getByRole("switch", {
      name: "Discover peers through a post office",
      exact: true,
    }),
  ).toBeDisabled();
  await expect(page.getByTestId("settings-page-connection")).toContainText(
    /privacy.*unavailable|privacy.*could.*load|privacy.*loaded/i,
  );
});

test("receiving policy load failure has an unknown disabled value and retry recovers", async ({
  page,
}) => {
  await enterChat(page);
  await failLoadUntilRetry(page, "attachment_receive_policy");
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "files");
  const settings = page.getByTestId("global-attachment-settings");
  const receive = page.getByTestId("global-attachment-receive");
  await expect(receive).toBeDisabled();
  await expect(receive).toHaveValue("");
  await expect(settings.getByRole("alert")).toBeVisible();
  await expect(settings.getByRole("alert")).not.toContainText(
    /\{\{?error\}\}?/,
  );
  await allowLoadRetry(page);
  await settings.getByRole("button", { name: "Retry", exact: true }).click();
  await expect(receive).toBeEnabled();
  await expect(receive).toHaveValue("ask");
  await page.evaluate(() =>
    (
      window as unknown as { __mockFailNext: (command: string) => void }
    ).__mockFailNext("set_attachment_global_auto"),
  );
  await receive.selectOption("auto");
  await expect(settings.getByRole("alert")).toBeVisible();
  await expect(settings.getByRole("alert")).not.toContainText(
    /\{\{?error\}\}?/,
  );
  await expect(receive).toHaveValue("ask");
  await receive.selectOption("auto");
  await expect(receive).toHaveValue("auto");
});

test("backup status read failure is distinguished from no backup and can be retried", async ({
  page,
}) => {
  await enterChat(page);
  await failLoadUntilRetry(page, "backup_status");
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "history");
  const status = page.getByTestId("backup-status-summary");
  await expect(status.getByRole("alert")).toBeVisible();
  await expect(status.getByRole("alert")).not.toContainText(/\{\{?error\}\}?/);
  await allowLoadRetry(page);
  await status.getByRole("button", { name: "Retry", exact: true }).click();
  await expect(status.getByRole("alert")).toHaveCount(0);
  await expect(status.getByRole("status")).toBeVisible();
});

test("backup setup read failure keeps export disabled and retry preserves the key", async ({
  page,
}) => {
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "history");
  await page.evaluate(() =>
    (
      window as unknown as { __mockFailNext: (command: string) => void }
    ).__mockFailNext("backup_setup"),
  );
  await page
    .getByRole("button", { name: "Create encrypted backup", exact: true })
    .click();
  await expect(page.getByRole("alert")).toContainText("network unreachable");
  await expect(page.getByTestId("recovery-export")).toBeDisabled();
  await expect(page.getByTestId("recovery-export-key")).toHaveCount(0);
  await page.getByRole("button", { name: "Retry", exact: true }).click();
  await expect(page.getByTestId("recovery-export-key")).toBeVisible();
  await expect(page.getByTestId("recovery-export")).toBeDisabled();
});

for (const viewport of [
  { width: 1440, height: 1000 },
  { width: 760, height: 520 },
]) {
  for (const theme of ["light", "dark"]) {
    for (const language of ["en", "es"]) {
      test(`settings layout supports ${theme} theme and ${language} locale at ${viewport.width}x${viewport.height}`, async ({
        page,
      }, testInfo) => {
        // Each case captures every category; keep the ordinary assertion deadlines.
        test.setTimeout(90_000);
        await page.setViewportSize(viewport);
        await enterChat(page);
        await openSidebarMenuAction(page, "sidebar-nav-settings");
        await selectSettingsCategory(page, "appearance");
        await page.getByTestId(`theme-${theme}`).click();
        await selectSettingsCategory(page, "appearance");
        await page
          .getByTestId("settings-language-select")
          .selectOption(language);
        for (const category of Object.keys(
          settingsCategories,
        ) as (keyof typeof settingsCategories)[]) {
          await selectSettingsCategory(page, category);
          await expectDialogFitsViewport(page, "settings-dialog");
          const dialog = page.getByTestId("settings-dialog");
          expect(
            await dialog.evaluate(
              (element) => element.scrollWidth - element.clientWidth,
            ),
          ).toBeLessThanOrEqual(1);
          await expect(
            page.getByTestId(`settings-nav-${category}`),
          ).toBeInViewport();
          await dialog.screenshot({
            path: testInfo.outputPath(
              `settings-${category}-${theme}-${language}-${viewport.width}x${viewport.height}.png`,
            ),
            animations: "disabled",
          });
        }
        await selectSettingsCategory(page, "privacy");
        await page.screenshot({
          path: testInfo.outputPath(
            `settings-${theme}-${language}-${viewport.width}x${viewport.height}.png`,
          ),
          animations: "disabled",
        });
      });
    }
  }
}

for (const viewport of [
  { width: 1280, height: 900 },
  { width: 390, height: 844 },
]) {
  test(`settings task ownership and Agent navigation at ${viewport.width}px`, async ({
    page,
  }, testInfo) => {
    await page.setViewportSize(viewport);
    await enterChat(page);
    await openSidebarMenuAction(page, "sidebar-nav-settings");
    const dialog = page.getByTestId("settings-dialog");
    await expect(dialog.getByRole("navigation").getByRole("group")).toHaveCount(
      3,
    );
    await expect(
      page
        .getByTestId("settings-page-general")
        .locator("#setting-launch-at-login"),
    ).toBeVisible();
    await expect(dialog.locator("#setting-language")).toHaveCount(0);
    await expect(dialog.locator("#setting-screenshot-capture")).toHaveCount(0);
    await selectSettingsCategory(page, "appearance");
    await expect(dialog.locator("#setting-language")).toBeVisible();
    await selectSettingsCategory(page, "shortcuts");
    const capture = dialog.locator("#setting-screenshot-capture");
    await capture.click();
    await expect(capture).toHaveAttribute("aria-pressed", "true");
    await page.keyboard.press("Escape");
    await expect(dialog).toBeVisible();
    await expect(capture).toHaveAttribute("aria-pressed", "false");
    await dialog.screenshot({
      path: testInfo.outputPath(`shortcuts-${viewport.width}.png`),
      animations: "disabled",
    });
    await selectSettingsCategory(page, "privacy");
    await dialog.getByRole("button", { name: "Manage agent access" }).click();
    await expect(page.getByTestId("settings-nav-integrations")).toHaveAttribute(
      "aria-current",
      "page",
    );
    await expect(dialog.locator("#setting-local-agent-access")).toBeVisible();
    // No conversations are granted in this fixture, so the unavailable switch
    // cannot take focus. The destination region is the accessible fallback.
    await expect(dialog.locator("#settings-category-panel")).toBeFocused();
    await selectSettingsCategory(page, "general");
    await dialog.screenshot({
      path: testInfo.outputPath(`organized-settings-${viewport.width}.png`),
      animations: "disabled",
    });
    const bounds = (await dialog.boundingBox())!;
    expect(bounds.x).toBeGreaterThanOrEqual(0);
    expect(bounds.x + bounds.width).toBeLessThanOrEqual(viewport.width);
  });
}

test("recovery codes fit their rows at supported settings widths", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const ipc = Reflect.get(window, "__TAURI_INTERNALS__");
    const original = ipc.invoke.bind(ipc);
    ipc.invoke = (command: string, args: unknown) => {
      if (command === "account_totp_status")
        return Promise.resolve({
          enabled: false,
          generation: 0,
          recovery_remaining: 0,
        });
      if (command === "account_totp_begin")
        return Promise.resolve({
          otpauth_uri: "otpauth://totp/test?secret=TEST",
          manual_seed: "TEST",
          recovery_codes: Array.from({ length: 10 }, (_, i) =>
            i.toString(16).padStart(64, "a"),
          ),
        });
      return original(command, args);
    };
  });
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "appearance");
  await page.getByTestId("settings-language-select").selectOption("zh-Hans");
  await selectSettingsCategory(page, "privacy");
  const panel = page.getByTestId("settings-page-privacy");
  await panel
    .getByRole("button", { name: zhHans.totp.enable, exact: true })
    .click();
  await expect(
    panel.getByText(zhHans.totp.scan, { exact: true }),
  ).toBeVisible();
  await panel.getByText(zhHans.totp.seed, { exact: true }).click();
  await expect(
    panel.getByText(zhHans.totp.manualHelp, { exact: true }),
  ).toBeVisible();
  await panel
    .getByRole("button", { name: zhHans.totp.next, exact: true })
    .click();
  await expect(
    panel.getByText(zhHans.totp.recovery, { exact: true }),
  ).toBeVisible();
  const rows = panel
    .getByRole("listitem")
    .filter({ hasText: /^[a-f0-9]{64}$/ });
  await expect(rows).toHaveCount(10);
  for (const width of [760, 1040, 1440]) {
    await page.setViewportSize({ width, height: 720 });
    expect(
      await rows.evaluateAll((elements) =>
        elements.every((element, i) => {
          const row = element.getBoundingClientRect();
          const text = document.createRange();
          text.selectNodeContents(element);
          return (
            Array.from(text.getClientRects()).every(
              (rect) =>
                rect.left >= row.left - 1 && rect.right <= row.right + 1,
            ) &&
            (i === 0 ||
              elements[i - 1].getBoundingClientRect().bottom <= row.top + 1)
          );
        }),
      ),
    ).toBe(true);
    const content = page.locator("#settings-category-panel");
    expect(
      await content.evaluate((el) => el.scrollWidth - el.clientWidth),
    ).toBeLessThanOrEqual(1);
  }
  await panel
    .getByRole("button", { name: zhHans.totp.ack, exact: true })
    .click();
  await expect(
    panel.getByRole("textbox", { name: zhHans.totp.sixDigits }),
  ).toHaveAccessibleDescription(zhHans.totp.codeHelp);
});

test("authenticator setup retries the Windows password prompt before displaying a QR code", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const ipc = Reflect.get(window, "__TAURI_INTERNALS__");
    const original = ipc.invoke.bind(ipc);
    let enabled = false;
    ipc.invoke = async (
      command: string,
      args: { password?: string; code?: string },
    ) => {
      if (command === "account_totp_status")
        return { enabled, generation: Number(enabled), recovery_remaining: 0 };
      if (command === "account_totp_confirm") {
        if (args.code !== "123456")
          throw { kind: "invalid-enrollment-code", message: "Invalid code" };
        enabled = true;
        return { sync_pending: false };
      }
      if (command !== "account_totp_begin") return original(command, args);
      if (!args.password)
        throw { kind: "authentication-required", message: "Verify identity" };
      if (args.password !== "correct")
        throw { kind: "auth", message: "Invalid password" };
      return {
        otpauth_uri: "otpauth://totp/test?secret=TEST",
        manual_seed: "TEST",
        recovery_codes: [],
      };
    };
  });
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "privacy");
  const panel = page.getByTestId("settings-page-privacy");
  await panel.getByRole("button", { name: "Set up", exact: true }).click();
  const prompt = page.getByTestId("sensitive-verification-dialog");
  await prompt.locator("input").fill("incorrect");
  await prompt.getByRole("button", { name: "Continue" }).click();
  await expect(panel.getByRole("alert")).toContainText(
    "Incorrect account password",
  );
  await panel
    .getByRole("button", { name: "Re-enter password", exact: true })
    .click();
  await prompt.locator("input").fill("correct");
  await prompt.getByRole("button", { name: "Continue" }).click();
  await expect(panel.getByText("1 / 3")).toBeVisible();
  await panel.getByRole("button", { name: "Continue", exact: true }).click();
  await panel
    .getByRole("button", { name: "I have saved my recovery codes." })
    .click();
  const code = panel.locator("#account-totp-confirm");
  await code.fill("000000");
  await panel.getByRole("button", { name: "Confirm enrollment" }).click();
  await expect(panel.getByRole("alert")).toContainText(
    "Incorrect verification code",
  );
  await expect(prompt).toBeHidden();
  await expect(code).toBeFocused();
  await expect(code).toHaveAttribute("aria-invalid", "true");
  await expect(code).toHaveAccessibleDescription(/Incorrect verification code/);
  await code.fill("123456");
  await expect(panel.getByRole("alert")).toBeHidden();
  await panel.getByRole("button", { name: "Confirm enrollment" }).click();
  await expect(
    panel.getByText("Enabled locally", { exact: true }),
  ).toBeVisible();
  await expect(prompt).toBeHidden();
  await expect(panel.getByRole("textbox")).toHaveCount(0);
  await panel.getByRole("button", { name: "Disable", exact: true }).click();
  const recoveryInput = panel.getByRole("textbox");
  await expect(recoveryInput).toBeFocused();
  expect((await recoveryInput.boundingBox())!.width).toBeLessThanOrEqual(288);
  await panel.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(panel.getByRole("textbox")).toHaveCount(0);
});

test("pausing assistance keeps incoming sources and saved upload choices separate", async ({
  page,
}) => {
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "assistance");
  const master = page.locator("#setting-assistance-enabled");
  const files = page.locator("#setting-assistance-files");
  await expect(files).toHaveValue("auto");
  await files.selectOption("always");
  await expect(files).toHaveValue("always");
  await master.click();
  await expect(files).toBeDisabled();
  await selectSettingsCategory(page, "delivery");
  const receive = page.locator("#setting-assistance-receive_files");
  await expect(receive).toBeChecked();
  await receive.click();
  await expect(receive).not.toBeChecked();
  await selectSettingsCategory(page, "assistance");
  await expect(master).not.toBeChecked();
  await master.click();
  await expect(files).toBeEnabled();
  await expect(files).toHaveValue("always");
  await selectSettingsCategory(page, "delivery");
  await expect(receive).not.toBeChecked();
});

for (const width of [1280, 390]) {
  test(`settings search opens the requested control without changing values at ${width}px`, async ({
    page,
  }) => {
    await page.setViewportSize({ width, height: 620 });
    await enterChat(page);
    await openSidebarMenuAction(page, "sidebar-nav-settings");
    const dialog = page.getByTestId("settings-dialog");
    const search = dialog.getByRole("combobox", { name: "Search settings" });
    await search.fill("does not exist");
    await expect(dialog.getByText("No matching settings")).toBeVisible();
    await search.press("Escape");
    await expect(search).toHaveValue("");
    await expect(dialog).toBeVisible();
    await search.fill("through post offices");
    await expect(dialog.getByRole("option")).toHaveCount(2);
    await search.press("ArrowDown");
    await expect(dialog.getByRole("option", { selected: true })).toContainText(
      "Receive",
    );
    await search.press("Enter");
    const receive = page.locator("#setting-post-office-receive");
    await expect(receive).toBeFocused();
    await expect(receive).toBeChecked();
    await expect(receive).toBeInViewport();
    await search.fill("send through");
    await dialog.getByRole("listbox").getByRole("option").click();
    await expect(page.locator("#setting-post-office-send")).toBeFocused();
    await search.fill("language");
    await search.press("Enter");
    await expect(page.getByTestId("settings-language-select")).toBeFocused();
    await page.getByTestId("settings-language-select").selectOption("zh-Hans");
    const zhSearch = dialog.getByRole("combobox", {
      name: zhHans.settings.search,
    });
    await zhSearch.fill(zhHans.settings.chatLayout.size);
    await zhSearch.press("Enter");
    await expect(page.locator("#setting-chat-layout")).toBeFocused();
    await zhSearch.fill(zhHans.settings.assist.files);
    await zhSearch.press("Enter");
    await expect(page.locator("#setting-assistance-files")).toBeFocused();
    await expectDialogFitsViewport(page, "settings-dialog");
  });
}

test("discovery and announcements can be changed independently", async ({
  page,
}) => {
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "connection");
  const find = page.locator("#setting-discover-peers");
  const announce = page.locator("#setting-announce-device");
  const directory = page.locator("#setting-bridge-discovery");
  await expect(find).toBeChecked();
  await expect(announce).toBeChecked();
  await directory.click();
  await expect(directory).toBeChecked();
  await announce.click();
  await expect(announce).not.toBeChecked();
  await expect(find).toBeChecked();
  await expect(directory).toBeDisabled();
  await expect(directory).toBeChecked();
  await find.click();
  await expect(find).not.toBeChecked();
  await announce.click();
  await expect(announce).toBeChecked();
  await expect(directory).toBeDisabled();
  await selectSettingsCategory(page, "delivery");
  await selectSettingsCategory(page, "connection");
  await expect(find).not.toBeChecked();
  await find.click();
  await expect(directory).toBeEnabled();
  await expect(directory).toBeChecked();
});

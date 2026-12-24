import { openSidebarMenuAction } from "./helpers/sidebar-actions";
import { selectSettingsCategory } from "./helpers/settings";
import { waitForChatShell } from "./helpers/session";
import { test, expect } from "./tauri-mock";
test.use({ viewport: { width: 1100, height: 800 } });

async function login(page: import("@playwright/test").Page) {
  await page.goto("/");
  await page.getByTestId("login-tab-signin").click();
  await page.getByTestId("login-username").fill("tester");
  await page.getByTestId("login-password").fill("password123");
  await page.getByTestId("login-submit").click();
  await waitForChatShell(page);
}

test("clicking your avatar opens the profile and lets you rename inline", async ({
  page,
}) => {
  await login(page);
  // Starts as the login username (no nickname set yet).
  await expect(page.getByTestId("sidebar-own-name")).toHaveText("tester");

  // Tap the avatar → profile dialog (WeChat/Telegram pattern).
  await page.getByTestId("open-profile").click();
  await expect(page.getByTestId("profile-dialog")).toBeVisible();
  // The login username is shown read-only so it's never confused with the nickname.
  await expect(page.getByTestId("profile-username")).toHaveText("tester");

  // Click the name to edit it inline.
  await page.getByTestId("profile-name").click();
  const input = page.getByTestId("profile-name-input");
  await expect(input).toHaveValue("tester");
  await input.fill("候选");
  await input.dispatchEvent("keydown", { key: "Enter", isComposing: true });
  await expect(input).toBeEditable();
  await input.press("Escape");
  await expect(page.getByTestId("profile-name-text")).toHaveText("tester");
  await page.getByTestId("profile-name").click();
  await expect(input).toHaveValue("tester");
  await input.fill("老王 🐻"); // spaces + unicode + emoji are allowed
  await page.evaluate(() =>
    (
      window as unknown as { __mockFailNext: (command: string) => void }
    ).__mockFailNext("rename_account"),
  );
  await page.getByTestId("profile-name-save").click();
  await expect(
    page.getByTestId("profile-dialog").getByRole("alert"),
  ).toContainText("Couldn’t save your display name");
  await expect(input).toHaveValue("老王 🐻");
  await expect(page.getByTestId("sidebar-own-name")).toHaveText("tester");
  await page.getByTestId("profile-name-save").click();

  // The store updates from the command's returned user, so both the profile and the
  // sidebar identity reflect it.
  await expect(page.getByTestId("profile-name-text")).toHaveText("老王 🐻");
  await expect(page.getByTestId("sidebar-own-name")).toHaveText("老王 🐻");
  // The login username is unchanged by the rename — still shown for sign-in.
  await expect(page.getByTestId("profile-username")).toHaveText("tester");
});

test("device name survives reopening the profile independently of the nickname", async ({
  page,
}) => {
  await login(page);
  await page.getByTestId("open-profile").click();
  const editor = page.getByTestId("device-name");
  await editor.getByRole("button").click();
  await expect(editor.getByRole("checkbox")).not.toBeChecked();
  await editor.getByRole("textbox").fill("Studio Mac");
  await editor.getByRole("button", { name: /save/i }).click();
  await expect(editor).toContainText("Studio Mac");
  await page.keyboard.press("Escape");
  await page.getByTestId("open-profile").click();
  await expect(editor).toContainText("Studio Mac");
  await expect(page.getByTestId("sidebar-own-name")).toHaveText("tester");
});

test("personal download size is local to Files & downloads", async ({
  page,
}) => {
  await login(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "files");
  const limit = page.locator("#setting-personal-download-limit");
  await expect(limit).toHaveValue("50");
  await limit.selectOption("custom");
  await expect(page.getByText(/Current limit: 50 MiB/)).toBeVisible();
  const editor = page.getByRole("spinbutton", { name: /Custom/ });
  for (const value of ["", "0", "1.5", "1048577"]) {
    await editor.fill(value);
    await expect(editor).toHaveAttribute("aria-invalid", "true");
    await expect(editor).toHaveAccessibleDescription(/whole number/);
  }
  await editor.fill("73");
  await limit.selectOption("10");
  await expect(limit).toHaveValue("10");
  await limit.selectOption("custom");
  await expect(editor).toHaveValue("73");
  await selectSettingsCategory(page, "general");
  await selectSettingsCategory(page, "files");
  await expect(editor).toHaveValue("73");
  await page.keyboard.press("Escape");
  const discard = page
    .getByRole("dialog")
    .filter({
      has: page.getByRole("button", { name: "Discard changes", exact: true }),
    })
    .last();
  await expect(discard).toContainText("custom download limit");
  await discard.getByRole("button", { name: "Cancel" }).click();
  await expect(editor).toHaveValue("73");
  await editor.locator("..").getByRole("button", { name: "Cancel" }).click();
  await expect(limit).toHaveValue("10");
  await limit.selectOption("0");
  await expect(limit).toHaveValue("0");
  await selectSettingsCategory(page, "general");
  await selectSettingsCategory(page, "files");
  await expect(limit).toHaveValue("0");
  await expect(page.getByTestId("device-name")).toHaveCount(0);
});

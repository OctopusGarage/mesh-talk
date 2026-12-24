import { selectSettingsCategory } from "./helpers/settings";
import { expect, test } from "./tauri-mock";
import { waitForChatShell, enterChat } from "./helpers/session";
import { openSidebarMenuAction } from "./helpers/sidebar-actions";

test("privacy presets remain editable and manual lock requires reauthentication", async ({
  page,
}) => {
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "privacy");
  await page.getByLabel("Device privacy preset").selectOption("strict");
  await expect(page.getByLabel("Automatic lock")).toBeDisabled();
  await page.keyboard.press("Escape");
  const discard = page.getByRole("dialog", {
    name: "Discard unsaved changes?",
  });
  await expect(discard).toBeVisible();
  await discard.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(page.getByLabel("Device privacy preset")).toHaveValue("strict");
  await selectSettingsCategory(page, "general");
  await selectSettingsCategory(page, "privacy");
  await expect(page.getByLabel("Device privacy preset")).toHaveValue("strict");
  await expect(page.getByLabel("Automatic lock")).toBeDisabled();
  await page.getByRole("button", { name: "Apply preset", exact: true }).click();
  await expect(page.getByLabel("Automatic lock")).toHaveValue("60");
  await expect(
    page.getByRole("switch", { name: "Lock when hidden" }),
  ).toHaveAttribute("aria-checked", "true");
  await page.getByRole("switch", { name: "Lock when hidden" }).click();
  await expect(page.getByLabel("Device privacy preset")).toHaveValue("custom");
  await page.getByRole("dialog").press("Escape");

  await openSidebarMenuAction(page, "sidebar-lock");
  await expect(page.getByTestId("lock-screen")).toBeVisible();
  await expect(page.getByTestId("chat-shell")).toHaveCount(0);
  await page.getByPlaceholder("Password").fill("wrong");
  await page.getByRole("button", { name: "Unlock", exact: true }).click();
  await expect(page.getByTestId("lock-screen")).toBeVisible();
  await page.getByPlaceholder("Password").fill("password123");
  await page.getByRole("button", { name: "Unlock", exact: true }).click();
  await waitForChatShell(page);
});

test("an acknowledged preset is not marked unsaved when readback fails", async ({
  page,
}) => {
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "privacy");
  await page.getByLabel("Device privacy preset").selectOption("strict");
  await page.evaluate(() => {
    // A patch reads the base before writing. Fail only the reread after
    // set_app_settings has actually acknowledged the new preset.
    const mock = window as unknown as {
      __mockFailNext: (cmd: string) => void;
      __TAURI_INTERNALS__: {
        invoke: (cmd: string, ...args: unknown[]) => Promise<unknown>;
      };
    };
    const ipc = mock.__TAURI_INTERNALS__;
    const invoke = ipc.invoke;
    ipc.invoke = async (cmd, ...args) => {
      const value = await invoke.call(ipc, cmd, ...args);
      if (cmd === "set_app_settings") {
        ipc.invoke = invoke;
        mock.__mockFailNext("get_app_settings");
      }
      return value;
    };
  });
  await page.getByRole("button", { name: "Apply preset", exact: true }).click();
  const error = page.getByTestId("settings-error");
  await expect(error).toContainText("The change was saved");
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("settings-dialog")).toBeHidden();
  await expect(
    page.getByRole("dialog", { name: "Discard unsaved changes?" }),
  ).toHaveCount(0);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "privacy");
  await expect(page.getByLabel("Device privacy preset")).toHaveValue("strict");
});

import {
  expandOfflineContacts,
  showConversationList,
} from "./helpers/sidebar-actions";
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
test("edits an ordinary profile with one nickname and read-only creation metadata", async ({
  page,
}, testInfo) => {
  await login(page);
  await page.getByTestId("open-profile").click();
  const panel = page.getByTestId("account-profile-panel");
  await expect(panel).toContainText("Unknown");
  await expect(panel.locator('input[type="date"]')).toHaveCount(0);
  await expect(panel.getByRole("textbox")).toHaveCount(1);
  await panel
    .getByLabel("About", { exact: true })
    .fill("A public introduction");
  await panel.getByRole("button", { name: "Save About", exact: true }).click();
  await expect(panel.getByRole("status")).toHaveText("About saved");
  await page.getByTestId("profile-name").click();
  await page.getByTestId("profile-name-input").fill("Alice");
  await page.getByTestId("profile-name-save").click();
  await expect(page.getByTestId("profile-name")).toBeFocused();
  await expect(page.getByTestId("profile-name-text")).toHaveText("Alice");
  await expect(panel).not.toContainText(/signed|witness|JSON|publish/i);
  await panel.getByText("Account ID and QR code", { exact: true }).click();
  await expect(
    panel.getByRole("img", { name: "Account ID QR code" }),
  ).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath("profile-desktop.png") });
  await page.setViewportSize({ width: 390, height: 844 });

  await page.screenshot({ path: testInfo.outputPath("profile-mobile.png") });
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
  ).toBe(true);
  await page.keyboard.press("Escape");
  await showConversationList(page);
  await page.getByTestId("open-profile").click();
  await expect(panel.getByLabel("About", { exact: true })).toHaveValue(
    "A public introduction",
  );
  await expect(page.getByTestId("profile-name-text")).toHaveText("Alice");
});
test("shows contact profile read-only while preserving private verification history", async ({
  page,
}) => {
  const duplicateKeys: string[] = [];
  page.on("console", (message) => {
    if (message.type() === "error" && message.text().includes("same key"))
      duplicateKeys.push(message.text());
  });
  await login(page);
  await page.getByTestId("conversation-row-acc_bob_bbbb2222").click();
  await expect(page.getByTestId("conversation-bio")).toHaveText(
    "Hello from Bob",
  );
  await page.getByTestId("conversation-member-profile").click();
  await expect(page.getByTestId("member-profile-dialog")).toContainText(
    "Hello from Bob",
  );
  expect(duplicateKeys).toEqual([]);
  await page.keyboard.press("Escape");
  if (!(await page.getByTestId("verify-trigger").isVisible()))
    await page.getByTestId("conversation-more").click();
  await page.getByTestId("verify-trigger").click();
  const dialog = page.getByTestId("verify-dialog");
  const panel = dialog.getByTestId("account-profile-panel");
  await expect(panel).toContainText("Hello from Bob");
  await expect(panel.getByRole("textbox")).toHaveCount(0);
  await dialog
    .getByText("Private observation history", { exact: true })
    .click();
  await expect(dialog).toContainText("Stored only on this device.");
  await expect(dialog).not.toContainText(/signed|witness|JSON|export/i);
  await page.keyboard.press("Escape");
  if (!(await page.getByTestId("verify-trigger").isVisible()))
    await page.getByTestId("conversation-more").click();
  await expect(page.getByTestId("verify-trigger")).toHaveAttribute(
    "data-trust",
    "unverified",
  );
});

test("updates header About from profile events and clears it when switching contacts", async ({
  page,
}, testInfo) => {
  await login(page);
  await page.getByTestId("conversation-row-acc_bob_bbbb2222").click();
  await expect(page.getByTestId("conversation-bio")).toHaveText(
    "Hello from Bob",
  );
  const bio = "A long personal status with 中文 and emoji 🌱. ".repeat(12);
  await page.evaluate((bio) => {
    const host = window as unknown as {
      __mockSetAccountBio: (id: string, bio: string, note: string) => void;
      __mockEmit: (name: string, payload: unknown) => void;
    };
    host.__mockSetAccountBio(
      "acc_bob_bbbb2222",
      bio,
      "Back after a walk along the waterfront",
    );
    host.__mockEmit("profile-received", {
      account_id: "acc_bob_bbbb2222",
      avatar: null,
    });
  }, bio);
  await expect(page.getByTestId("conversation-bio")).toHaveText(bio.trim());
  await expect(page.getByTestId("conversation-bio")).toHaveAttribute(
    "title",
    bio.trim(),
  );
  await expect(page.getByTestId("conversation-more")).toBeVisible();
  await page.screenshot({
    path: testInfo.outputPath("header-about-desktop.png"),
  });
  await page.setViewportSize({ width: 768, height: 844 });
  await expect(page.getByTestId("conversation-more")).toBeVisible();
  await page.screenshot({
    path: testInfo.outputPath("header-about-compact.png"),
  });
  const status = page.getByTestId("personal-status-header");
  await expect(status).toBeInViewport({ ratio: 1 });
  await status.focus();
  await page.keyboard.press("Enter");
  await expect(
    page
      .getByRole("dialog")
      .getByText("Back after a walk along the waterfront"),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(status).toBeFocused();
  const action = await page.getByTestId("conversation-more").boundingBox();
  expect(action).not.toBeNull();
  expect(action!.x + action!.width).toBeLessThanOrEqual(768);
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
  ).toBe(true);
  await page.setViewportSize({ width: 1100, height: 800 });
  await expandOfflineContacts(page);
  await page.getByTestId("conversation-row-acc_carol_cccc3333").click();
  await expect(status).toHaveCount(0);
  await expect(page.getByTestId("conversation-bio")).toHaveCount(0);
});

test("personal status keeps actions visible in a short window and cancels an edit", async ({
  page,
}, testInfo) => {
  await login(page);
  const shortcut = page.getByTestId("personal-status-shortcut");
  await page.emulateMedia({ reducedMotion: "reduce" });
  await shortcut.focus();
  await page.keyboard.press("Enter");
  const dialog = page.getByRole("dialog").last();
  await expect(dialog).toContainText(
    "Visible to the same people as your About. Expires after 24 hours.",
  );
  await dialog.getByRole("button", { name: /Happy/ }).click();
  await page.setViewportSize({ width: 760, height: 500 });
  const submit = dialog.getByRole("button", {
    name: "Set status",
    exact: true,
  });
  await page.screenshot({ path: testInfo.outputPath("status-short.png") });
  await expect(submit).toBeInViewport({ ratio: 1 });
  await dialog.getByRole("textbox").fill("Weekend");
  await submit.click();
  await expect(shortcut).toHaveAccessibleName(/Weekend/);
  await shortcut.click();
  await dialog.getByRole("button", { name: "Edit", exact: true }).click();
  await expect(dialog.getByRole("textbox")).toBeFocused();
  await dialog.getByRole("textbox").fill("Discard this");
  await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
  await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(dialog.getByRole("textbox")).toHaveValue("Discard this");
  await page.keyboard.press("Escape");
  await dialog.getByRole("button", { name: "Discard", exact: true }).click();
  await expect(shortcut).toHaveAccessibleName(/Weekend/);
  await shortcut.click();
  await dialog.getByRole("button", { name: "End status" }).click();
  await expect(shortcut).toHaveAccessibleName(/Set status/);
});

test("keeps an unsaved About draft until explicit discard", async ({
  page,
}) => {
  await login(page);
  await page.getByTestId("open-profile").click();
  await page.getByTestId("profile-name").click();
  await page.getByTestId("profile-name-input").fill("Unsaved name");
  await page
    .getByTestId("profile-dialog")
    .getByRole("button", { name: "Close", exact: true })
    .click();
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(page.getByTestId("profile-name-input")).toHaveValue(
    "Unsaved name",
  );
  await page.getByTestId("profile-name-input").focus();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("profile-name")).toBeFocused();
  const about = page.getByLabel("About", { exact: true });
  await page.getByTestId("profile-name").click();
  await page.getByTestId("profile-name-input").fill("Another draft");
  await about.fill("Unfinished");
  await expect(
    page.getByRole("button", { name: "Save About", exact: true }),
  ).toBeEnabled();
  await expect(
    page.getByRole("button", { name: /Save display name/i }),
  ).toBeEnabled();
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(about).toHaveValue("Unfinished");
  await expect(page.getByTestId("profile-name-input")).toHaveValue(
    "Another draft",
  );
  await about.focus();
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Discard", exact: true }).click();
  await expect(page.getByTestId("profile-dialog")).toBeHidden();
});

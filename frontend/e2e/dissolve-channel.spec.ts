import { waitForChatShell } from "./helpers/session";
import { expect, test } from "./tauri-mock";

test("owner can dissolve a channel and keep its history read-only", async ({
  page,
}) => {
  await page.goto("/");
  await page.getByTestId("login-tab-signin").click();
  await page.getByTestId("login-username").fill("tester");
  await page.getByTestId("login-password").fill("password123");
  await page.getByTestId("login-submit").click();
  await waitForChatShell(page);
  await page.getByTestId("conversation-row-chan_team_dddd4444").click();
  await page.getByTestId("conversation-more").click();
  await page.getByTestId("group-settings-trigger").click();
  await page.getByTestId("dissolve-channel-trigger").click();
  await expect(page.getByTestId("dissolve-channel-dialog")).toBeVisible();
  await page.getByTestId("dissolve-channel-confirm").click();
  await expect(page.getByTestId("dissolve-channel-dialog")).toBeHidden();
  // Successful dissolution closes the member dialog after roster refresh.
  // Do not assert against its transient dissolved render during that refresh.
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(
    page
      .getByTestId("conversation-header")
      .getByText("Dissolved channel", { exact: true }),
  ).toBeVisible();
  await expect(
    page
      .getByRole("status")
      .filter({ hasText: /^The owner dissolved this channel/i }),
  ).toBeVisible();
  await expect(page.getByTestId("members-trigger")).toBeVisible();
  await expect(page.getByTestId("dissolve-channel-trigger")).toHaveCount(0);
  await page.getByTestId("conversation-more").click();
  await page.getByTestId("group-settings-trigger").click();
  await expect(
    page
      .getByRole("dialog")
      .getByRole("paragraph")
      .filter({ hasText: /^The owner dissolved this channel/i }),
  ).toBeVisible();
  await expect(page.getByTestId("dissolve-channel-trigger")).toHaveCount(0);
  await expect(
    page
      .getByRole("dialog")
      .getByRole("button", { name: "Delete chat", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("dialog").getByRole("button", { name: "Leave channel" }),
  ).toHaveCount(0);
});

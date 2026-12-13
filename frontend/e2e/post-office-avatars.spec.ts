import { test, expect } from "./tauri-mock";
import { enterChat, seedTheme } from "./helpers/session";
import { openSidebarMenuAction } from "./helpers/sidebar-actions";

for (const theme of ["light", "dark"] as const) {
  test(`post office avatars in ${theme}`, async ({ page }) => {
    await seedTheme(page, theme);
    await enterChat(page, "tester", "/?data=post-office");
    await openSidebarMenuAction(page, "sidebar-nav-connection");
    await page.getByTestId("diagnostics-tab-peers").click();
    await expect(page.locator("[data-post-office-avatar]")).toHaveCount(3);
    await expect(
      page.getByRole("img", { name: "bob", exact: true }).last(),
    ).toBeVisible();
  });
}

test("a gateway hint explains a missing route without adding a fourth office", async ({
  page,
}) => {
  await enterChat(page, "tester", "/?data=post-office");
  await openSidebarMenuAction(page, "sidebar-nav-connection");
  await page.getByTestId("diagnostics-tab-peers").click();
  const dialog = page.getByTestId("diagnostics-dialog");
  const summary = dialog
    .locator("summary")
    .filter({ hasText: "Route details" });
  await summary.focus();
  await page.keyboard.press("Enter");
  await expect(dialog.getByText("Downstream office")).toBeVisible();
  await expect(dialog.getByText(/no verified host/)).toBeVisible();
  await expect(dialog.getByText("Estimated cost 23 ms")).toBeVisible();
  await expect(dialog.locator("[data-post-office-avatar]")).toHaveCount(3);
  await summary.click();
  await expect(dialog.getByText("Downstream office")).toBeHidden();
});

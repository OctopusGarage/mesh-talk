import { expect, test } from "./tauri-mock";

test.use({
  userAgent:
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15",
});

for (const viewport of [
  { width: 1040, height: 720 },
  { width: 760, height: 520 },
]) {
  test(`Mac authentication actions fit ${viewport.width}x${viewport.height}`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport);
    await page.goto("/");
    await expect(page.getByTestId("mac-auth-guidance")).toBeVisible();
    for (const tab of ["signin", "register"]) {
      await page.getByTestId(`login-tab-${tab}`).click();
      await expect(page.getByTestId("login-submit")).toBeInViewport({
        ratio: 1,
      });
      if (tab === "signin") {
        for (const action of [
          page.getByTestId("login-link-device"),
          page.getByRole("button", { name: "Restore from encrypted backup" }),
          page.getByTestId("login-help"),
        ]) {
          await expect(action).toBeInViewport({ ratio: 1 });
        }
      }
    }
  });
}

test("disclosure keys preserve focus and checkboxes keep native fallback", async ({
  page,
}) => {
  await page.goto("/");
  await page.getByTestId("login-tab-signin").click();
  const help = page.getByTestId("login-form").locator("summary");
  const details = help.locator("..");
  await help.press("ArrowRight");
  await expect(details).toHaveJSProperty("open", true);
  await expect(help).toBeFocused();
  await help.press("ArrowRight");
  await expect(details).toHaveJSProperty("open", true);
  await help.press("ArrowLeft");
  await expect(details).toHaveJSProperty("open", false);
  await help.press("Space");
  await expect(details).toHaveJSProperty("open", true);
  await help.click();
  await expect(details).toHaveJSProperty("open", false);
  const stay = page.getByTestId("login-stay-signed-in");
  await expect(stay).toBeEnabled();
  await expect(stay).toHaveCSS("appearance", "none");
  const checked = await stay.isChecked();
  await stay.press("Space");
  await expect(stay).toBeChecked({ checked: !checked });
  await expect(stay).toBeFocused();
  await expect(stay).toHaveCSS("outline-style", "solid");
  await page.emulateMedia({ forcedColors: "active" });
  await expect(stay).not.toHaveCSS("appearance", "none");
});

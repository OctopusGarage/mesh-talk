import { enterChat } from "./helpers/session";
import { test, expect } from "./tauri-mock";
test.use({ viewport: { width: 1100, height: 800 } });
test("footer counts only presence-ONLINE people, not every roster entry", async ({
  page,
}) => {
  await enterChat(page);
  const count = page.getByTestId("lan-online-count");
  await expect(count).toBeVisible();
  // Mock roster = bob + carol, but only bob is presence-ONLINE (carol last seen 120s ago).
  // The count must reflect the online dot (1), NOT raw roster membership (2).
  await expect(count).toHaveText("1", { useInnerText: true });
  const hint = page.getByRole("tooltip");
  await count.hover();
  await expect(hint).toHaveText("People observed online by this client: 1");
  await page.mouse.move(500, 400);
  await expect(hint).toBeHidden();
  await page.getByTestId("sidebar-overflow").focus();
  await page.keyboard.press("Tab");
  await expect(count).toBeFocused();
  await expect(hint).toHaveText("People observed online by this client: 1");
  await page.keyboard.press("Escape");
  await expect(hint).toBeHidden();
  await expect(count).toBeFocused();
  await expect(count).toHaveAttribute(
    "aria-label",
    "People observed online by this client: 1",
  );
});

test.describe("touch footer", () => {
  test.use({ hasTouch: true });
  test("keeps the online label without hover", async ({ page }) => {
    await enterChat(page);
    await expect(page.getByTestId("lan-online-count")).toHaveText("1 online", {
      useInnerText: true,
    });
  });
});

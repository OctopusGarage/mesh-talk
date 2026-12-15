import { selectSettingsCategory } from "./helpers/settings";
import { openSidebarMenuAction } from "./helpers/sidebar-actions";
import { expect, test } from "./tauri-mock";
import { enterChat } from "./helpers/session";

test("origin sharing defaults off and can be disabled after bridge discovery is turned off", async ({
  page,
}) => {
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "connection");
  const sharing = page.getByRole("switch", {
    name: "Share my originating post office",
  });
  const bridge = page.getByRole("switch", {
    name: "Discover peers through a post office",
  });
  await expect(sharing).toHaveAttribute("aria-checked", "false");
  await expect(sharing).toBeDisabled();
  await bridge.click();
  await expect(sharing).toBeEnabled();
  await sharing.click();
  await expect(sharing).toHaveAttribute("aria-checked", "true");
  await page.getByRole("button", { name: "Close" }).click();
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "connection");
  await expect(sharing).toHaveAttribute("aria-checked", "true");
  await bridge.click();
  await expect(bridge).toHaveAttribute("aria-checked", "false");
  await expect(sharing).toBeEnabled();
  await sharing.click();
  await expect(sharing).toHaveAttribute("aria-checked", "false");
  await expect(sharing).toBeDisabled();
});

test("reopening settings selects App behavior", async ({ page }) => {
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "appearance");
  await page
    .getByTestId("settings-dialog")
    .getByRole("button", { name: "Close" })
    .click();
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await expect(page.getByTestId("settings-nav-general")).toHaveAttribute(
    "aria-current",
    "page",
  );
  await expect(page.getByTestId("settings-page-general")).toBeVisible();
  await expect(page.getByTestId("settings-page-appearance")).toHaveCount(0);
});

test("post-office preference is on by default and persists across settings reopen", async ({
  page,
}) => {
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "delivery");
  const relay = page.getByRole("switch", { name: "Use post-office relays" });
  await expect(relay).toHaveAttribute("aria-checked", "true");
  await expect(page.getByTestId("post-office-status")).toHaveText(
    "No post office available",
  );
  await relay.click();
  await expect(relay).toHaveAttribute("aria-checked", "false");
  await expect(page.getByTestId("post-office-status")).toHaveText(
    "Post offices are turned off",
  );
  await page.getByRole("button", { name: "Close" }).click();
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "delivery");
  await expect(relay).toHaveAttribute("aria-checked", "false");
});

test("bridge discovery is off by default and requires post-office relays", async ({
  page,
}) => {
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "connection");
  const bridge = page.getByRole("switch", {
    name: "Discover peers through a post office",
  });
  const relay = page.getByRole("switch", { name: "Use post-office relays" });
  await expect(bridge).toHaveAttribute("aria-checked", "false");
  await bridge.click();
  await expect(bridge).toHaveAttribute("aria-checked", "true");
  await selectSettingsCategory(page, "delivery");
  await relay.click();
  await selectSettingsCategory(page, "connection");
  await expect(bridge).toBeDisabled();
  await page.getByRole("button", { name: "Close" }).click();
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "connection");
  await expect(bridge).toHaveAttribute("aria-checked", "true");
  await expect(bridge).toBeDisabled();
});

test("selecting a directly routed post office persists across settings reopen", async ({
  page,
}) => {
  await enterChat(page, "tester", "/?data=post-office");
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "delivery");
  await page.getByText("Advanced delivery settings").click();
  await expect(page.getByTestId("post-office-status")).toHaveText(
    "Post office available",
  );
  const preferred = page.locator("#setting-bridge-hub");
  await expect(preferred).toBeEnabled();
  await expect(preferred.locator("option")).toHaveCount(3);
  await expect(
    preferred.locator("option", { hasText: "remote relay node" }),
  ).toHaveCount(0);
  await expect(
    preferred.locator("option", { hasText: "Tailscale relay node" }),
  ).toHaveCount(1);
  await preferred.selectOption("66666666666666666666666666666666");
  await expect(preferred).toHaveValue("66666666666666666666666666666666");
  await page.getByRole("button", { name: "Close" }).click();
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "delivery");
  await page.getByText("Advanced delivery settings").click();
  await expect(preferred).toHaveValue("66666666666666666666666666666666");
});

test("a failed settings save keeps the stored value and offers recovery", async ({
  page,
}) => {
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "notifications");
  const notifications = page.getByRole("switch", { name: "Notifications" });
  await expect(notifications).toBeEnabled();
  await expect(notifications).toHaveAttribute("aria-checked", "true");

  await page.evaluate(() => {
    (
      window as unknown as { __mockFailNext: (command: string) => void }
    ).__mockFailNext("set_app_settings");
  });
  await notifications.click();
  await expect(page.getByTestId("settings-error")).toContainText(
    "Couldn’t save the change",
  );
  await expect(notifications).toHaveAttribute("aria-checked", "true");
  await selectSettingsCategory(page, "general");
  await selectSettingsCategory(page, "notifications");
  await expect(page.getByTestId("settings-error")).toContainText(
    "Couldn’t save the change",
  );

  await page
    .getByTestId("settings-error")
    .getByRole("button", { name: "Dismiss" })
    .click();
  await expect(page.getByTestId("settings-error")).toHaveCount(0);
  await expect(notifications).toBeEnabled();
  await notifications.click();
  await expect(notifications).toHaveAttribute("aria-checked", "false");
});

test("a failed settings load is explained and can be retried", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    (
      window as unknown as { __mockFailNext: (command: string) => void }
    ).__mockFailNext("get_app_settings");
  });
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "notifications");
  await expect(page.getByTestId("settings-error")).toContainText(
    "Couldn’t load settings",
  );
  const notifications = page.getByRole("switch", { name: "Notifications" });
  await expect(notifications).toHaveCount(0);
  await page
    .getByTestId("settings-error")
    .getByRole("button", { name: "Retry" })
    .click();
  await expect(page.getByTestId("settings-error")).toHaveCount(0);
  await expect(notifications).toBeEnabled();
});

test("relay directions persist independently and physical LAN scope gates bridge discovery", async ({
  page,
}) => {
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "connection");
  const send = page.getByRole("switch", {
    name: "Send through post offices",
    exact: true,
  });
  const receive = page.getByRole("switch", {
    name: "Receive through post offices",
    exact: true,
  });
  const scope = page.getByRole("combobox", {
    name: "Device discovery scope",
    exact: true,
  });
  const bridge = page.getByRole("switch", {
    name: "Discover peers through a post office",
    exact: true,
  });
  await expect(scope).toHaveValue("routed");
  await bridge.click();
  await expect(bridge).toHaveAttribute("aria-checked", "true");
  await selectSettingsCategory(page, "delivery");
  await page.getByText("Advanced delivery settings").click();
  await expect(send).toHaveAttribute("aria-checked", "true");
  await send.click();
  await expect(receive).toHaveAttribute("aria-checked", "true");
  await selectSettingsCategory(page, "connection");
  await scope.selectOption("local");
  await expect(bridge).toBeDisabled();
  await page.getByRole("button", { name: "Close" }).click();
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "delivery");
  await page.getByText("Advanced delivery settings").click();
  await expect(send).toHaveAttribute("aria-checked", "false");
  await expect(receive).toHaveAttribute("aria-checked", "true");
  await selectSettingsCategory(page, "connection");
  await expect(scope).toHaveValue("local");
  await expect(bridge).toHaveAttribute("aria-checked", "true");
  await scope.selectOption("routed");
  await expect(bridge).toBeEnabled();
  await expect(bridge).toHaveAttribute("aria-checked", "true");
  await selectSettingsCategory(page, "delivery");
  await page.getByText("Advanced delivery settings").click();
  await page
    .getByRole("switch", { name: "Use post-office relays", exact: true })
    .click();
  await expect(send).toBeDisabled();
  await expect(receive).toBeDisabled();
});

test("a failed speculative category load recovers on activation without an error panel", async ({
  page,
}) => {
  let requests = 0;
  await page.route(
    "**/src/features/chat/settings/HistorySettings.tsx*",
    async (route) => {
      if (++requests === 1) await route.abort();
      else await route.continue();
    },
  );
  await enterChat(page);
  // Opening the dialog can place a category under the stationary pointer.
  const failure = page.waitForEvent("requestfailed", (request) =>
    request.url().includes("/HistorySettings.tsx"),
  );
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  const history = page.getByTestId("settings-nav-history");
  await history.hover();
  await failure;
  await expect(page.getByTestId("settings-page-general")).toBeVisible();
  await history.click();
  const panel = page.getByTestId("settings-page-history");
  await expect(panel.getByTestId("settings-retention-select")).toBeVisible();
  await expect(panel.getByRole("alert")).toHaveCount(0);
  expect(requests).toBe(2);
});

test("a failed category module retries without closing settings", async ({
  page,
}) => {
  let available = false;
  let requests = 0;
  await page.route(
    "**/src/features/chat/settings/HistorySettings.tsx*",
    async (route) => {
      requests++;
      if (!available) await route.abort();
      else await route.continue();
    },
  );
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await page.getByTestId("settings-nav-history").click();
  const panel = page.getByTestId("settings-page-history");
  await expect(panel.getByRole("alert")).toBeVisible();
  const failedRequests = requests;
  expect(failedRequests).toBeGreaterThan(0);
  available = true;
  await panel.getByRole("button", { name: "Retry", exact: true }).click();
  await expect(panel.getByTestId("settings-retention-select")).toBeVisible();
  expect(requests).toBe(failedRequests + 1);
  await page.getByTestId("settings-nav-general").click();
  await expect(page.locator("#setting-launch-at-login")).toBeVisible();
});

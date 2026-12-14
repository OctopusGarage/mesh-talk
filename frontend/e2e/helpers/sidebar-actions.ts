import { expect, type Page } from "@playwright/test";

export async function openSidebarMenuAction(
  page: Page,
  id:
    | "sidebar-nav-connection"
    | "sidebar-nav-settings"
    | "sidebar-nav-help"
    | "sidebar-lock",
) {
  const trigger = page.getByTestId("sidebar-overflow");
  if ((await trigger.getAttribute("aria-expanded")) !== "true")
    await trigger.click();
  await expect(trigger).toHaveAttribute("aria-expanded", "true");
  const menu = page.getByTestId("sidebar-overflow-menu");
  await expect(menu).toHaveAttribute("data-state", "open");
  await menu.getByTestId(id).click();
}

export async function expandOfflineContacts(page: Page) {
  const toggle = page.getByTestId("offline-contacts-toggle");
  if ((await toggle.getAttribute("aria-expanded")) !== "true")
    await toggle.click();
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
}

import { selectSettingsCategory } from "./helpers/settings";
import { openSidebarMenuAction } from "./helpers/sidebar-actions";
import { test as base, expect } from "./tauri-mock";
import type { CDPSession, Page } from "@playwright/test";
import { enterChat } from "./helpers/session";

const test = base.extend<{ touchSession: CDPSession }>({
  touchSession: async ({ page }, provide) => {
    const session = await page.context().newCDPSession(page);
    try {
      await provide(session);
    } finally {
      await session.detach();
    }
  },
});

async function establishNoHoverTouch(page: Page, touchSession: CDPSession) {
  // Context options describe the intended device, but browser state can differ
  // after startup. Establish native input emulation after navigation and verify
  // the same media features that activate the real responsive CSS.
  await touchSession.send("Emulation.setTouchEmulationEnabled", {
    enabled: true,
    maxTouchPoints: 1,
  });
  await expect
    .poll(() =>
      page.evaluate(() => ({
        hoverNone: matchMedia("(hover: none)").matches,
        pointerCoarse: matchMedia("(pointer: coarse)").matches,
        touchPoints: navigator.maxTouchPoints,
      })),
    )
    .toEqual({ hoverNone: true, pointerCoarse: true, touchPoints: 1 });
}

// Touch-capable desktop devices can still hover; model a mobile touch device
// for the no-hover assertions below.
test.use({
  hasTouch: true,
  isMobile: true,
  viewport: { width: 760, height: 520 },
});

test("frequent icon controls keep a 44px touch target", async ({
  page,
  touchSession,
}) => {
  await enterChat(page);
  await establishNoHoverTouch(page, touchSession);
  expect(await page.evaluate(() => matchMedia("(hover: none)").matches)).toBe(
    true,
  );
  await page.getByTestId("conversation-row-acc_bob_bbbb2222").click();

  for (const testId of [
    "composer-more-tools",
    "composer-send",
    "conversation-actions-acc_bob_bbbb2222",
  ]) {
    const box = await page.getByTestId(testId).boundingBox();
    expect(box, testId).not.toBeNull();
    expect(box!.width, testId).toBeGreaterThanOrEqual(44);
    expect(box!.height, testId).toBeGreaterThanOrEqual(44);
  }
  await page.getByTestId("composer-more-tools").click();
  const emoji = await page.getByTestId("composer-emoji").boundingBox();
  expect(emoji?.width).toBeGreaterThanOrEqual(44);
  expect(emoji?.height).toBeGreaterThanOrEqual(44);
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= innerWidth,
    ),
  ).toBe(true);

  await page.getByTestId("message-bubble").first().hover();
  await page.getByTestId("message-reply").first().click();
  const cancelReply = await page
    .getByRole("button", { name: "Cancel reply" })
    .boundingBox();
  expect(cancelReply?.width).toBeGreaterThanOrEqual(44);
  expect(cancelReply?.height).toBeGreaterThanOrEqual(44);

  await page.evaluate(() => {
    (
      window as unknown as {
        __mockEmit: (event: string, payload: unknown) => void;
      }
    ).__mockEmit("file-received", {
      from: "device_bob_2222",
      name: "report.pdf",
      size: 5678,
      file_conv: "touch_target_file",
      conv: "acc_bob_bbbb2222",
      mime: "application/pdf",
      media: false,
    });
  });
  await page.getByTestId("sidebar-action-files").click();
  const dismiss = page.getByTestId("files-tray").getByRole("button", {
    name: "Dismiss",
  });
  await expect(dismiss).toBeVisible();
  const box = await dismiss.boundingBox();
  expect(box?.width).toBeGreaterThanOrEqual(44);
  expect(box?.height).toBeGreaterThanOrEqual(44);
});

test("settings switches keep a compact track inside a usable touch target", async ({
  page,
  touchSession,
}) => {
  await enterChat(page);
  await establishNoHoverTouch(page, touchSession);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "appearance");
  await selectSettingsCategory(page, "appearance");
  const wallpaper = page.getByTestId("settings-wallpaper");
  const bounds = await wallpaper.boundingBox();
  expect(bounds?.width).toBeGreaterThanOrEqual(44);
  expect(bounds?.height).toBeGreaterThanOrEqual(44);
  const before = await wallpaper.getAttribute("aria-checked");
  await wallpaper.tap();
  await expect(wallpaper).toHaveAttribute(
    "aria-checked",
    before === "true" ? "false" : "true",
  );
  await wallpaper.focus();
  await expect(wallpaper).toBeFocused();
  await wallpaper.press("Space");
  await expect(wallpaper).toHaveAttribute("aria-checked", before ?? "false");
});

test("form inputs and selects keep 44px touch targets", async ({
  page,
  touchSession,
}) => {
  await enterChat(page);
  await establishNoHoverTouch(page, touchSession);

  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "appearance");
  const settings = page.getByRole("dialog");
  const language = page.getByTestId("settings-language-select");
  expect(
    Math.round((await language.boundingBox())!.height),
  ).toBeGreaterThanOrEqual(44);
  await settings.getByRole("button", { name: "Close" }).click();

  await page.getByRole("button", { name: "New channel" }).click();
  const channel = page.getByTestId("create-channel-dialog");
  const name = channel.getByRole("textbox", { name: "Channel name" });
  expect(Math.round((await name.boundingBox())!.height)).toBeGreaterThanOrEqual(
    44,
  );
  await name.tap();
  await name.fill("Touch test");
  await expect(name).toHaveValue("Touch test");
  await channel.getByRole("button", { name: "Cancel" }).click();
  await page
    .getByRole("dialog", { name: "Discard unsaved changes?" })
    .getByRole("button", { name: "Discard changes" })
    .click();

  // Finish the modal's exit and deferred trigger focus restoration before
  // opening a popover that would otherwise be dismissed by that old focus.
  await expect(channel).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "New channel", exact: true }),
  ).toBeFocused();
  const overflow = page.getByTestId("sidebar-overflow");
  await overflow.click();
  await expect(overflow).toHaveAttribute("aria-expanded", "true");
  await expect(page.getByTestId("sidebar-overflow-menu")).toBeVisible();
  const linkAction = page.getByTestId("sidebar-action-link");
  await linkAction.click();
  await page.locator("#link-view-computer").click();
  await page.evaluate(() => {
    const host = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args: unknown) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const original = host.invoke;
    host.invoke = async (cmd, args) => {
      if (cmd === "begin_device_enrollment") return { id: "touch" };
      if (cmd === "probe_device_enrollment")
        return [
          {
            id: "source",
            nickname: "Alex",
            device_id: "source-device",
            account_id: "source-account",
            addresses: [],
          },
        ];
      return original(cmd, args);
    };
  });
  await page.locator("#link-pane-computer summary").tap();
  await page.getByTestId("sign-out-to-pair").tap();
  const link = page.getByTestId("device-enrollment-dialog");
  const computer = link.getByRole("combobox", { name: "Computer" });
  await computer.selectOption("source");
  for (const control of [
    computer,
    link.getByRole("textbox", { name: "Pairing code" }),
    link.getByRole("button", { name: "Choose QR image" }),
  ]) {
    // Observe the newly opened surface through the normal assertion budget.
    await expect
      .poll(
        async () => {
          const bounds = await control.boundingBox();
          return bounds ? Math.round(bounds.height) : 0;
        },
        { message: `Touch target must reach 44px: ${control}` },
      )
      .toBeGreaterThanOrEqual(44);
  }
});

test("touch setup restores native device state and usable targets after state loss", async ({
  page,
  touchSession,
}) => {
  await enterChat(page);
  await page.getByTestId("conversation-row-acc_bob_bbbb2222").click();
  const control = page.getByTestId("composer-more-tools");
  await expect(control).toBeVisible();
  await touchSession.send("Emulation.setTouchEmulationEnabled", {
    enabled: false,
  });
  expect(await page.evaluate(() => navigator.maxTouchPoints)).toBe(0);
  // Disabling touch removes this native capability, but the host may still
  // report hover:none (including headless Linux). A small CSS target is not
  // a portable witness of native touch loss; maxTouchPoints above is.

  await establishNoHoverTouch(page, touchSession);
  const bounds = await control.boundingBox();
  expect(bounds?.width).toBeGreaterThanOrEqual(44);
  expect(bounds?.height).toBeGreaterThanOrEqual(44);
  await control.tap();
  await expect(page.getByTestId("composer-emoji")).toBeVisible();
});

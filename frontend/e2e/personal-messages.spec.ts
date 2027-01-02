import { expect, test } from "./tauri-mock";
import { enterChat, enterChatShell } from "./helpers/session";

const PERSONAL = "acc_self_aaaa1111";

for (const viewport of [
  { width: 1280, height: 800 },
  { width: 760, height: 620 },
]) {
  test(`personal notes work without peers at ${viewport.width}x${viewport.height}`, async ({
    page,
  }, testInfo) => {
    await page.setViewportSize(viewport);
    await enterChatShell(page, "personal", "/?data=empty");
    const entry = page.getByTestId(`conversation-row-${PERSONAL}`);
    await expect(entry).toHaveCount(1);
    await expect(entry).toHaveAccessibleName(/Message Yourself/);
    await entry.click();
    const header = page.getByTestId("conversation-header");
    await expect(header).toContainText("Message Yourself");
    const devices = page.getByTestId("personal-devices");
    await expect(devices).toHaveCount(0);
    await header.getByTestId("personal-devices-trigger").click();
    await expect(devices).toContainText("This device");
    await expect(devices).toContainText("No other linked devices yet");
    const current = devices.locator(
      'button[data-device-id="device_self_0001"]',
    );
    await expect(devices).not.toContainText("device_self_0001");
    await current.click();
    await expect(devices).toContainText("device_self_0001");
    await page.keyboard.press("Escape");
    await expect(current).toBeFocused();
    const bounds = await devices.boundingBox();
    expect(bounds!.x).toBeGreaterThanOrEqual(0);
    expect(bounds!.x + bounds!.width).toBeLessThanOrEqual(viewport.width);
    await page.screenshot({ path: testInfo.outputPath("saved-devices.png") });
    await devices
      .getByRole("button", { name: "Link a device", exact: true })
      .click();
    await expect(page.getByTestId("link-device-dialog")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("link-device-dialog")).toHaveCount(0);
    await page.keyboard.press("Escape");
    await expect(devices).toHaveCount(0);

    await expect(page.getByTestId("composer-expiry")).toHaveCount(0);
    await expect(header.getByTestId("conversation-member-profile")).toHaveCount(
      0,
    );
    await expect(
      header.getByRole("button", { name: /call|verify/i }),
    ).toHaveCount(0);
    await page
      .getByTestId("composer-input")
      .fill("A note for my other devices");
    await page.getByTestId("composer-send").click();
    const log = page.getByRole("log");
    await expect(
      log.getByText("A note for my other devices", { exact: true }),
    ).toHaveCount(1);
    await expect(
      log.getByText("Saved on this device", { exact: true }),
    ).toBeVisible();
    await expect(log.locator("[data-delivery]")).toHaveCount(0);
    await entry.click();
    await expect(
      log.getByText("A note for my other devices", { exact: true }),
    ).toHaveCount(1);
    await page.screenshot({ path: testInfo.outputPath("saved-messages.png") });
  });
}

test("personal entry participates in keyboard navigation without contact actions", async ({
  page,
}) => {
  await enterChat(page);
  const entry = page.getByTestId(`conversation-row-${PERSONAL}`);
  await entry.focus();
  await page.keyboard.press("Enter");
  await expect(page.getByTestId("conversation-header")).toContainText(
    "Message Yourself",
  );
  await expect(
    page.getByTestId(`conversation-actions-${PERSONAL}`),
  ).toHaveCount(0);
  await expect(page.getByTestId(`contact-profile-${PERSONAL}`)).toHaveCount(0);
  await page.keyboard.press("ArrowDown");
  await expect(
    page.getByTestId("conversation-row-acc_bob_bbbb2222"),
  ).toBeFocused();
});

test("older linked devices explain the file metadata limitation without enabling downloads", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const api = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (command: string, args: unknown) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = api.invoke;
    api.invoke = (command, args) =>
      command === "get_device_sync_status"
        ? Promise.resolve([
            {
              device_id: "older-sibling",
              phase: "up_to_date",
              pending_attachments: 0,
              error: null,
              legacy_file_metadata: true,
            },
          ])
        : invoke(command, args);
  });
  await page.getByTestId("sidebar-overflow").click();
  await page
    .getByRole("button", { name: "Link a device", exact: true })
    .click();
  const dialog = page.getByTestId("link-device-dialog");
  await page.locator("#link-view-sync").click();
  await expect(
    dialog.getByText(
      "Upgrade this linked device to sync file information separately from file downloads.",
      { exact: true },
    ),
  ).toBeVisible();
  await expect(
    dialog.getByRole("switch", { name: "Attachments", exact: true }),
  ).not.toBeChecked();
});

test("Message Yourself shows certified online and offline devices without exposing other accounts", async ({
  page,
}, testInfo) => {
  await enterChat(page);
  await page.evaluate(() => {
    const api = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (command: string, args: unknown) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = api.invoke;
    api.invoke = (command, args) => {
      if (command === "get_device_hostnames")
        return Promise.resolve({
          phones: ["phone-test-0001", "phone-test-0002"],
          revoked: [],
          info: {
            device_self_0001: {
              client: "desktop",
              platform: "macos",
              systemVersion: "15.5",
              version: "1.0.0",
              channel: "stable",
            },
            "linked-online-device": {
              client: "desktop",
              platform: "windows",
              systemVersion: "11 (26100)",
              version: "1.0.0",
              channel: "stable",
            },
            "phone-test-0001": {
              client: "pwa",
              platform: "iphone",
              channel: "stable",
              version: "1.0.0",
            },
            "phone-test-0002": {
              client: "pwa",
              platform: "iphone",
              channel: "dev",
              version: "1.0.0",
            },
          },
          names: {
            device_self_0001: "Kingson-MacBook",
            "linked-online-device": "Office-PC",
            "previously-linked-device": "Offline-Laptop",
            device_bob_2222: "Other-account-private-host",
          },
        });
      if (command === "get_device_sync_status")
        return Promise.resolve([
          {
            device_id: "linked-online-device",
            phase: "disabled",
            pending_attachments: 0,
            error: null,
          },
          {
            device_id: "previously-linked-device",
            phase: "up_to_date",
            pending_attachments: 0,
            error: null,
          },
        ]);
      if (command === "get_presence")
        return Promise.resolve({
          acc_self_aaaa1111: {
            online: true,
            last_seen_secs: 0,
            devices: [
              {
                user_id: "linked-online-device",
                evidence: [
                  {
                    source: "authenticated",
                    last_seen_secs: 0,
                    expires_in_secs: 30,
                  },
                ],
              },
            ],
          },
        });
      return invoke(command, args);
    };
  });
  await page.getByTestId(`conversation-row-${PERSONAL}`).click();
  const trigger = page.getByTestId("personal-devices-trigger");
  await expect(trigger).toContainText("2 online");
  await trigger.click();
  const panel = page.getByTestId("personal-devices");
  await expect(
    panel.locator('[data-device-id="linked-online-device"]'),
  ).toContainText("Online");
  await expect(
    panel.locator('[data-device-id="previously-linked-device"]'),
  ).toContainText("Offline");
  await expect(
    panel.locator('[data-device-id="device_self_0001"]'),
  ).toContainText("Kingson-MacBook");
  await expect(panel).toContainText("macOS 15.5");
  await expect(panel).toContainText("Windows 11 · Desktop");
  await expect(panel).toContainText("Development");
  await expect(
    panel.locator('[data-device-id="linked-online-device"]'),
  ).toContainText("Office-PC");
  await expect(
    panel.locator('[data-device-id="previously-linked-device"]'),
  ).toContainText("Offline-Laptop");
  await expect(panel).not.toContainText("Other-account-private-host");
  await expect(panel).not.toContainText("device_bob_2222");
  await expect(panel).not.toContainText("device_carol_3333");
  await page.screenshot({
    path: testInfo.outputPath("saved-devices-mixed.png"),
  });
  const phone = panel.locator('button[data-device-id="phone-test-0002"]');
  await phone.click();
  await expect(panel).toContainText("PWA · 1.0.0 · Development");
  await expect(panel).toContainText("phone-test-0002");
  await page.keyboard.press("Escape");
  await expect(phone).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(panel).toHaveCount(0);
  await expect(trigger).toBeFocused();
});

for (const enabled of [false, true]) {
  test.describe(`Linked PC settings with calls ${enabled ? "on" : "off"}`, () => {
    test.use({ mockCallsEnabled: enabled });
    test("opens remote access settings without starting capture", async ({
      page,
    }, testInfo) => {
      const keyErrors: string[] = [];
      page.on("console", (message) => {
        if (message.type() === "error" && message.text().includes("same key"))
          keyErrors.push(message.text());
      });
      await page.setViewportSize({ width: 760, height: 620 });
      // Remote access is opt-in independently of the calls setting.
      await page.addInitScript(() => {
        const api = (
          window as unknown as {
            __TAURI_INTERNALS__: {
              invoke(command: string, args: unknown): Promise<unknown>;
            };
          }
        ).__TAURI_INTERNALS__;
        const invoke = api.invoke.bind(api);
        api.invoke = async (command, args) => {
          const result = await invoke(command, args);
          if (command !== "get_app_settings") return result;
          const settings = result as {
            optional_features?: Record<string, boolean>;
          };
          return {
            ...settings,
            optional_features: {
              ...settings.optional_features,
              remoteControl: true,
            },
          };
        };
      });
      await enterChat(page);
      await page.evaluate(() => {
        Object.defineProperty(window, "isTauri", {
          value: true,
          configurable: true,
        });
        Object.defineProperty(navigator.mediaDevices, "getDisplayMedia", {
          value: async () => {
            document.body.dataset.pickerOpened = "yes";
            throw new Error("Unexpected picker");
          },
        });
        const api = (
          window as unknown as {
            __TAURI_INTERNALS__: {
              invoke: (command: string, args: unknown) => Promise<unknown>;
            };
          }
        ).__TAURI_INTERNALS__;
        const invoke = api.invoke;
        api.invoke = (command, args) =>
          command === "get_device_sync_status"
            ? Promise.resolve([
                {
                  device_id: "remote-pc",
                  phase: "offline",
                  pending_attachments: 0,
                  error: null,
                },
              ])
            : invoke(command, args);
      });
      await page.getByTestId(`conversation-row-${PERSONAL}`).click();
      const trigger = page.getByTestId("personal-devices-trigger");
      await trigger.click();
      const panel = page.getByTestId("personal-devices");
      await panel.locator('button[data-device-id="remote-pc"]').click();
      await expect(panel).toContainText(
        enabled ? "No known route" : "Calls are off",
      );
      await expect(panel).toContainText("Experimental");
      await page.screenshot({
        path: testInfo.outputPath("devices.png"),
        animations: "disabled",
      });
      await panel
        .getByRole("button", { name: "Remote access settings" })
        .click();
      await expect(panel).toHaveCount(0);
      const calls = page.locator("#setting-calls");
      const heading = page.locator("#setting-remote-view");
      await expect(enabled ? heading : calls).toBeFocused();
      await expect(calls).toBeChecked({ checked: enabled });
      await expect(heading).toHaveCount(enabled ? 1 : 0);
      await expect(enabled ? heading : calls).toBeInViewport();
      if (enabled) {
        const access = heading.locator("..");
        const load = access.getByRole("button", {
          name: "Devices",
          exact: true,
        });
        const choices = access.getByRole("combobox", { name: "Devices" });
        const approve = access.getByRole("button", {
          name: "Choose what to share for 8 hours",
        });
        await load.click();
        await choices.selectOption("remote-pc");
        await expect(approve).toBeEnabled();
        await page.evaluate(async () => {
          const host = window as unknown as {
            __mockEmit: (event: string, payload: unknown) => void;
            __TAURI_INTERNALS__: {
              invoke: (command: string, args: unknown) => Promise<unknown>;
            };
          };
          const api = host.__TAURI_INTERNALS__;
          const invoke = api.invoke;
          const identity = await invoke("owner_node_identity", {
            owner: "u_self",
          });
          api.invoke = async (command, args) => {
            const result = await invoke(command, args);
            if (command !== "owner_reception_page") return result;
            api.invoke = invoke;
            const page = result as { receipts: unknown[] };
            return {
              ...page,
              receipts: [
                ...page.receipts,
                { kind: "state", event: { kinds: ["sync_status"] } },
              ],
            };
          };
          host.__mockEmit("node-reception-wake", identity);
        });
        await expect(choices).toHaveCount(0);
        await load.click();
        await expect(choices).toHaveValue("");
        await expect(approve).toBeDisabled();
      }
      expect(keyErrors).toEqual([]);
      await expect(page.locator("body")).not.toHaveAttribute(
        "data-picker-opened",
        "yes",
      );
      await page.keyboard.press("Escape");
      await expect(trigger).toBeFocused();
      await expect(panel).toHaveCount(0);
    });
  });
}

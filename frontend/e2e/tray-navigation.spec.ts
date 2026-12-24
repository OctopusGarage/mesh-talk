import { test, expect } from "./tauri-mock";
import { waitForChatShell, enterChat } from "./helpers/session";

// Exercises the real React listeners through the Tauri event fixture. Native
// menu rendering and window activation require a separate desktop check.
for (const [action, dialog] of [
  ["settings", "settings-dialog"],
  ["diagnostics", "diagnostics-dialog"],
  ["about", "about-dialog"],
  ["help", "help-dialog"],
] as const) {
  test(`tray ${action} opens over a single-pane Forum and returns to it`, async ({
    page,
  }) => {
    await page.setViewportSize({ width: 780, height: 650 });
    await enterChat(page);
    const forum = page.getByRole("button", { name: "Forum", exact: true });
    await forum.click();
    const surface = page.getByRole("main", { name: "Forum" });
    await expect(surface).toBeVisible();
    await forum.focus();
    await page.evaluate(
      (payload) =>
        (
          window as unknown as { __mockEmit: (e: string, p: unknown) => void }
        ).__mockEmit("tray-navigate", [payload, 81]),
      action,
    );
    await expect(page.getByTestId(dialog)).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId(dialog)).not.toBeVisible();
    await expect(surface).toBeVisible();
    await expect(forum).toBeFocused();
  });
  test(`tray ${action} opens its existing dialog`, async ({ page }) => {
    await enterChat(page);
    await page.evaluate((payload) => {
      const emit = (
        window as unknown as {
          __mockEmit: (event: string, payload: unknown) => void;
        }
      ).__mockEmit;
      emit("tray-navigate", payload);
    }, action);
    await expect(page.getByTestId(dialog)).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId(dialog)).not.toBeVisible();
    await waitForChatShell(page);
  });
}

test("About opens before sign-in and returns to the login screen", async ({
  page,
}) => {
  await page.goto("/");
  await expect(page.getByTestId("login-help")).toBeVisible();
  await page.getByTestId("login-help").focus();
  await page.evaluate(() => {
    (
      window as unknown as {
        __mockEmit: (event: string, payload: unknown) => void;
      }
    ).__mockEmit("tray-navigate", "about");
  });
  const about = page.getByTestId("about-dialog");
  await expect(
    about.getByRole("button", { name: "Licenses and notices" }),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(about).toBeHidden();
  await expect(page.getByTestId("login-help")).toBeFocused();
  await expect(page.getByTestId("login-help")).toBeVisible();
});

test("an unknown tray destination does not open a dialog", async ({ page }) => {
  await enterChat(page);
  await page.evaluate(() => {
    (
      window as unknown as {
        __mockEmit: (event: string, payload: unknown) => void;
      }
    ).__mockEmit("tray-navigate", "unknown");
  });
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await waitForChatShell(page);
});

test("switching tray destinations replaces the open dialog", async ({
  page,
}) => {
  await enterChat(page);
  for (const destination of ["settings", "help", "diagnostics", "about"]) {
    await page.evaluate((payload) => {
      (
        window as unknown as {
          __mockEmit: (event: string, payload: unknown) => void;
        }
      ).__mockEmit("tray-navigate", payload);
    }, destination);
    await expect(page.getByTestId(`${destination}-dialog`)).toBeVisible();
    await expect(page.getByRole("dialog", { includeHidden: true })).toHaveCount(
      1,
    );
  }
});

test("About remains reachable through the sidebar menu", async ({ page }) => {
  await enterChat(page);
  await page.getByTestId("sidebar-overflow").click();
  await page.getByTestId("sidebar-action-about").click();
  await expect(page.getByTestId("about-dialog")).toBeVisible();
  const about = page.getByTestId("about-dialog");
  const notices = about.getByRole("button", { name: "Licenses and notices" });
  const response = page.waitForResponse(
    (res) => new URL(res.url()).pathname === "/licenses/desktop.json",
  );
  await notices.click();
  expect((await response).ok()).toBe(true);
  const filter = about.getByRole("searchbox");
  await filter.fill("nothing-matches-this-component");
  await expect(about.getByText("No matching components.")).toBeVisible();
  await filter.fill("lucide-react");
  const entry = about.getByRole("button", { name: /lucide-react/ });
  await entry.click();
  await expect(
    about.getByText(/The following Lucide icons are derived/),
  ).toBeVisible();
  await about.getByRole("button", { name: "About", exact: true }).click();
  await expect(notices).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("about-dialog")).not.toBeVisible();
});

test("tray diagnostics releases resource sampling when closed", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const win = window as unknown as {
      __mockEmit: (event: string, payload: unknown) => void;
      __resourceLeaseCalls: string[];
      __TAURI_INTERNALS__: {
        invoke: (
          cmd: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };
    const invoke = win.__TAURI_INTERNALS__.invoke.bind(win.__TAURI_INTERNALS__);
    win.__resourceLeaseCalls = [];
    win.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
      if (cmd === "env_info") {
        const env = await invoke(cmd, args);
        return {
          ...(env as Record<string, unknown>),
          desktop_ready_ms: 125,
          initial_interface_ms: 390,
        };
      }
      if (cmd === "start_host_resource_sampling") {
        win.__resourceLeaseCalls.push("start");
        return 7;
      }
      if (cmd === "host_resource_sample") {
        win.__resourceLeaseCalls.push(
          `sample:${args.ticket}:${args.includeBacklog}`,
        );
        return {
          processes: [
            {
              pid: 1,
              birth: "host",
              cpu_ms: 0,
              resident_bytes: 20_000_000,
              disk_write_bytes: null,
              io_write_bytes: null,
            },
          ],
          sampled_at_ms: 100,
          bounded: false,
          authenticated_channels: 2,
          sent_frame_bytes: 120,
          received_frame_bytes: 64,
          messages: {
            accepted: 8,
            delivered: 6,
            rejected: 1,
            send_request_errors: 1,
            route_restarts: 1,
            direct_storage_holds: 4,
            relay_storage_holds: 2,
            attachments_accepted: 1,
            attachments_declined: 0,
            attempt_timeouts: 2,
            retries_scheduled: 3,
            received_direct: [{ count: 4, bytes: 120 }],
            received_group: [{ count: 2, bytes: 45 }],
            catch_up: 2,
            history_sync: 0,
            own_device_sync: 0,
            duplicate_direct_events: 1,
            attachments_verified: 1,
            verified_attachment_bytes: 1000,
            delivery_latency: [2, 3, 1, 0, 0, 0, 0, 0],
          },
          direct_backlog: args.includeBacklog ? [2, 1300] : null,
        };
      }
      if (cmd === "stop_host_resource_sampling") {
        win.__resourceLeaseCalls.push(`stop:${args.ticket}`);
        return;
      }
      return invoke(cmd, args);
    };
    win.__mockEmit("tray-navigate", "diagnostics");
  });
  const dialog = page.getByTestId("diagnostics-dialog");
  const start = dialog.getByRole("button", { name: "Start sampling" });
  await expect(start).toBeVisible();
  await expect(dialog.getByText("Desktop host ready in 125 ms")).toBeVisible();
  await expect(
    dialog.getByText("Initial interface prepared in 390 ms"),
  ).toBeVisible();
  const calls = () =>
    page.evaluate(
      () =>
        (window as unknown as { __resourceLeaseCalls: string[] })
          .__resourceLeaseCalls,
    );
  expect(await calls()).toEqual([]);
  await start.click();
  await expect(
    dialog.locator("dl").getByText("20 MB", { exact: true }).first(),
  ).toBeVisible();
  await expect(dialog.getByText("120 byte", { exact: true })).toBeVisible();
  await expect(dialog.getByRole("table", { includeHidden: true })).toHaveCount(
    0,
  );
  await dialog.getByText("Message activity", { exact: true }).click();
  await expect(dialog.getByText("Confirmed direct deliveries")).toBeVisible();
  await expect(
    dialog.getByRole("heading", { name: "Delivery and latency" }),
  ).toBeVisible();
  await expect(
    dialog.getByRole("heading", { name: "Failures and retries" }),
  ).toBeVisible();
  await expect(
    dialog.getByRole("heading", { name: "CPU and memory" }),
  ).toBeVisible();
  await expect(dialog.getByText("≤ 250 ms")).toBeVisible();
  await expect(dialog.getByText("4 · 120 byte")).toBeVisible();
  await page.setViewportSize({ width: 390, height: 720 });
  await expect
    .poll(() =>
      dialog.evaluate((element) => element.scrollWidth <= element.clientWidth),
    )
    .toBe(true);
  await expect.poll(calls).toContain("sample:7:true");
  await dialog.getByText("Message activity", { exact: true }).click();
  await expect(dialog.getByRole("table", { includeHidden: true })).toHaveCount(
    0,
  );
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  await expect
    .poll(async () => {
      const observed = await calls();
      return observed[observed.length - 1];
    })
    .toBe("stop:7");
  expect((await calls()).slice(0, 2)).toEqual(["start", "sample:7:false"]);
});
test("tray reuses settings already opened from the sidebar", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId("sidebar-overflow").click();
  await page.getByTestId("sidebar-nav-settings").click();
  const settings = page.getByTestId("settings-dialog");
  await expect(settings).toBeVisible();
  await page.evaluate(() =>
    (
      window as unknown as {
        __mockEmit: (name: string, target: string) => void;
      }
    ).__mockEmit("tray-navigate", "settings"),
  );
  await expect(settings).toHaveCount(1);
  await page.keyboard.press("Escape");
  await expect(settings).toHaveCount(0);
  await expect(page.getByTestId("sidebar-overflow")).toBeFocused();
});

test("a rejected hide keeps the editor usable and announces the tray retry path", async ({
  page,
}) => {
  await enterChat(page);
  const menu = page.getByTestId("sidebar-overflow");
  await menu.focus();
  const result = (ok: boolean) =>
    page.evaluate(
      (value) =>
        (
          window as unknown as {
            __mockEmit: (event: string, value: boolean) => void;
          }
        ).__mockEmit("main-window-hide-result", value),
      ok,
    );
  await result(false);
  const error = page.getByRole("alert").filter({ hasText: "Couldn’t hide" });
  await expect(error).toContainText("Choose Hide");
  await error.getByRole("button").click();
  await expect(error).toHaveCount(0);
  await expect(menu).toBeVisible();
  await result(false);
  await expect(error).toBeVisible();
  await result(true);
  await expect(error).toHaveCount(0);
});

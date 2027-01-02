import { openSidebarMenuAction } from "./helpers/sidebar-actions";
import { test, expect } from "./tauri-mock";
import { enterChat, CHANNEL } from "./helpers/session";

test.use({ viewport: { width: 760, height: 520 } });

for (const viewport of [
  { width: 760, height: 520 },
  { width: 390, height: 720 },
]) {
  test(`pairing connection guidance and recovery stay usable at ${viewport.width}px`, async ({
    page,
  }, testInfo) => {
    await page.setViewportSize(viewport);
    await enterChat(page);
    await page.evaluate(() => {
      const internals = (
        window as unknown as {
          __TAURI_INTERNALS__: {
            invoke: (
              command: string,
              args?: unknown,
              options?: unknown,
            ) => Promise<unknown>;
          };
        }
      ).__TAURI_INTERNALS__;
      const invoke = internals.invoke.bind(internals);
      internals.invoke = (command, args, options) =>
        command === "link_device"
          ? Promise.reject({
              kind: "link-timeout",
              message: "pairing response timed out (probe diagnostic)",
            })
          : invoke(command, args, options);
    });
    const action = page.getByTestId("sidebar-action-link");
    if (!(await action.isVisible()))
      await page.getByTestId("sidebar-overflow").click();
    await action.click();
    await page.locator("#link-view-computer").click();
    const dialog = page.getByTestId("link-device-dialog");
    await expect(
      dialog.getByText(/shared network or a reachable VPN/),
    ).toBeAttached();
    await dialog
      .getByRole("combobox", { name: "Device" })
      .selectOption("device_bob_2222");
    await dialog
      .getByRole("textbox", { name: "pairing code" })
      .fill("0123 4567 89ab cdef 0123 4567 89ab cdef");
    await expect(
      dialog.getByText("Keep this device’s account", { exact: true }),
    ).toBeAttached();
    await expect(dialog.getByTestId("link-account-change")).toContainText(
      "bob",
    );
    await expect(dialog.getByTestId("link-account-change")).toContainText(
      "keeps its account",
    );
    await expect(dialog.getByTestId("link-adopt-account")).toBeDisabled();
    await dialog.locator("#link-account-consent").check();
    await dialog.getByTestId("link-adopt-account").click();
    const feedback = dialog.locator("#link-device-feedback");
    await expect(feedback).toContainText("didn’t answer in time");
    await feedback.scrollIntoViewIfNeeded();
    await expect(feedback).toBeInViewport();
    await expect(feedback.locator("details")).not.toHaveAttribute("open");
    await feedback.getByText("Technical details").click();
    await expect(feedback.getByText(/probe diagnostic/)).toBeVisible();
    await feedback.getByText("Technical details").click();
    await dialog.getByTestId("link-refresh-devices").click();
    await expect(dialog.getByRole("status")).toContainText(
      "Discovery requested",
    );
    await expect(dialog.getByTestId("link-adopt-account")).toBeEnabled();
    expect(
      await dialog.evaluate(
        (element) => element.scrollWidth <= element.clientWidth + 1,
      ),
    ).toBe(true);
    await feedback.scrollIntoViewIfNeeded();
    await dialog.screenshot({
      path: testInfo.outputPath(`pairing-${viewport.width}.png`),
    });
  });
}

test("member removal and dialog close have visible, usable focus targets", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
  await page.getByTestId("members-trigger").click();
  const dialog = page.getByRole("dialog");
  const remove = dialog.getByRole("button", { name: "Remove" }).first();
  await remove.focus();
  await expect(remove).toHaveCSS("opacity", "1");

  for (const target of [
    remove,
    dialog.getByRole("button", { name: "Close" }),
  ]) {
    const box = await target.boundingBox();
    expect(box).not.toBeNull();
    // Chromium can report a CSS 44px edge as 43.999969 after compositing.
    expect(Math.round(box!.width)).toBeGreaterThanOrEqual(44);
    expect(Math.round(box!.height)).toBeGreaterThanOrEqual(44);
  }
});

test("device-linking fields are named and failed clipboard writes are announced", async ({
  page,
}) => {
  await enterChat(page);
  const linkAction = page.getByTestId("sidebar-action-link");
  if (!(await linkAction.isVisible())) {
    await page.getByTestId("sidebar-overflow").click();
  }
  await linkAction.click();
  await page.locator("#link-view-computer").click();
  const dialog = page.getByTestId("link-device-dialog");
  await expect(dialog.getByRole("combobox", { name: "Device" })).toBeVisible();
  await expect(
    dialog.getByRole("textbox", { name: "pairing code" }),
  ).toBeVisible();

  await dialog.getByTestId("link-show-code").click();
  await page.evaluate(() => {
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        writeText: async () => {
          throw new Error("Clipboard denied");
        },
      },
    });
  });
  await dialog.locator('button[title="Copy"]').click();
  await expect(dialog.getByRole("alert")).toContainText("Couldn't copy");
});

test("device linking offers user devices but excludes post office nodes", async ({
  page,
}) => {
  await enterChat(page, "tester", "/?data=post-office");
  const linkAction = page.getByTestId("sidebar-action-link");
  if (!(await linkAction.isVisible())) {
    await page.getByTestId("sidebar-overflow").click();
  }
  await linkAction.click();
  await page.locator("#link-view-computer").click();
  const devices = page
    .getByTestId("link-device-dialog")
    .getByRole("combobox", { name: "Device" });
  await expect(devices.getByRole("option", { name: /bob/ })).toBeAttached();
  await expect(devices.getByRole("option", { name: /relay node/ })).toHaveCount(
    0,
  );
});

test("device linking excludes mailbox-only devices before accepting a code", async ({
  page,
}) => {
  await enterChat(page, "tester", "/?data=pairing-routes");
  const action = page.getByTestId("sidebar-action-link");
  if (!(await action.isVisible()))
    await page.getByTestId("sidebar-overflow").click();
  await action.click();
  await page.locator("#link-view-computer").click();
  const dialog = page.getByTestId("link-device-dialog");
  const devices = dialog.getByRole("combobox", { name: "Device" });
  await expect(devices.locator("option[value=device_bob_2222]")).toHaveCount(1);
  await expect(devices.locator("option[value=device_carol_3333]")).toHaveCount(
    0,
  );
  await expect(dialog.locator("#link-device-route-hint")).toContainText(
    "cannot be selected",
  );
  const code = dialog.getByRole("textbox", { name: "pairing code" });
  await expect(code).toBeDisabled();
  const link = dialog.getByTestId("link-adopt-account");
  await expect(link).toBeDisabled();
  await devices.selectOption("device_bob_2222");
  await expect(code).toBeEnabled();
  await expect(code).toHaveValue("");
  await code.fill("0123456789abcdef0123456789abcdef");
  await expect(link).toBeDisabled();
  await dialog.locator("#link-account-consent").check();
  await expect(link).toBeEnabled();
});

test("linked-device history choice is local and survives reopening", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId("sidebar-overflow").click();
  await page.getByTestId("sidebar-action-link").click();
  await page.locator("#link-view-sync").click();
  const dialog = page.getByTestId("link-device-dialog");
  const history = dialog.getByRole("switch", {
    name: "Message history",
  });
  const profile = dialog.getByRole("switch", { name: "Account profile" });
  const attachments = dialog.getByRole("switch", { name: "Attachments" });
  const appearance = dialog.getByRole("switch", {
    name: "Preferences and libraries",
  });
  const contacts = dialog.getByRole("switch", { name: "Contacts" });
  await expect(history).toHaveAttribute("aria-checked", "true");
  await expect(profile).toHaveAttribute("aria-checked", "true");
  await expect(attachments).toHaveAttribute("aria-checked", "false");
  await expect(appearance).toHaveAttribute("aria-checked", "false");
  await expect(contacts).toHaveAttribute("aria-checked", "false");
  await history.click();
  await profile.click();
  await attachments.click();
  await appearance.click();
  await contacts.click();
  await expect(history).toHaveAttribute("aria-checked", "false");
  await expect(profile).toHaveAttribute("aria-checked", "false");
  await expect(attachments).toHaveAttribute("aria-checked", "true");
  await expect(appearance).toHaveAttribute("aria-checked", "true");
  await expect(contacts).toHaveAttribute("aria-checked", "true");

  await dialog.getByRole("button", { name: "Close" }).click();
  const linkAction = page.getByTestId("sidebar-action-link");
  if (!(await linkAction.isVisible()))
    await page.getByTestId("sidebar-overflow").click();
  await linkAction.click();
  await page.locator("#link-view-sync").click();
  await expect(history).toHaveAttribute("aria-checked", "false");
  await expect(profile).toHaveAttribute("aria-checked", "false");
  await expect(attachments).toHaveAttribute("aria-checked", "true");
  await expect(appearance).toHaveAttribute("aria-checked", "true");
  await expect(contacts).toHaveAttribute("aria-checked", "true");
});

test("linked-device status shows pending attachments and failures", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const tauri = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = tauri.invoke.bind(tauri);
    tauri.invoke = (cmd, args) =>
      cmd === "get_device_sync_status"
        ? Promise.resolve([
            {
              device_id: "abcd1234".repeat(4),
              phase: "error",
              pending_attachments: 2,
              error: "source offline",
            },
          ])
        : invoke(cmd, args);
  });
  await page.getByTestId("sidebar-overflow").click();
  await page.getByTestId("sidebar-action-link").click();
  await page.locator("#link-view-sync").click();
  const dialog = page.getByTestId("link-device-dialog");
  await expect(dialog).toContainText("2 attachments pending");
  await expect(dialog.getByRole("alert")).toContainText("source offline");
});

test("failed sync choice leaves the device policy unchanged", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const tauri = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = tauri.invoke.bind(tauri);
    tauri.invoke = (cmd, args) =>
      cmd === "set_device_sync_category"
        ? Promise.reject(new Error("disk write failed"))
        : invoke(cmd, args);
  });
  await page.getByTestId("sidebar-overflow").click();
  await page.getByTestId("sidebar-action-link").click();
  await page.locator("#link-view-sync").click();
  const dialog = page.getByTestId("link-device-dialog");
  const history = dialog.getByRole("switch", {
    name: "Message history",
  });
  await expect(history).toHaveAttribute("aria-checked", "true");
  await history.click();
  await expect(dialog.getByRole("alert")).toContainText("disk write failed");
  await expect(history).toHaveAttribute("aria-checked", "true");
});

test("late sync choice cannot replace policy after the dialog reopens", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const win = window as unknown as {
      __resolveSyncSave?: (policy: unknown) => void;
      __TAURI_INTERNALS__: {
        invoke: (
          cmd: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };
    const invoke = win.__TAURI_INTERNALS__.invoke.bind(win.__TAURI_INTERNALS__);
    win.__TAURI_INTERNALS__.invoke = (cmd, args) =>
      cmd === "set_device_sync_category"
        ? new Promise((resolve) => {
            win.__resolveSyncSave = resolve;
          })
        : invoke(cmd, args);
  });
  await page.getByTestId("sidebar-overflow").click();
  await page.getByTestId("sidebar-action-link").click();
  await page.locator("#link-view-sync").click();
  const dialog = page.getByTestId("link-device-dialog");
  const history = dialog.getByRole("switch", { name: "Message history" });
  await expect(history).toHaveAttribute("aria-checked", "true");
  await history.click();
  await page.waitForFunction(
    () =>
      typeof (window as unknown as { __resolveSyncSave?: unknown })
        .__resolveSyncSave === "function",
  );
  await dialog.getByRole("button", { name: "Close" }).click();
  const linkAction = page.getByTestId("sidebar-action-link");
  if (!(await linkAction.isVisible()))
    await page.getByTestId("sidebar-overflow").click();
  await linkAction.click();
  await page.locator("#link-view-sync").click();
  await expect(history).toHaveAttribute("aria-checked", "true");
  await page.evaluate(() => {
    (
      window as unknown as { __resolveSyncSave: (policy: unknown) => void }
    ).__resolveSyncSave({
      history: false,
      attachments: false,
      profile: true,
      appearance: false,
      contacts: false,
    });
  });
  await expect(history).toBeEnabled();
  await expect(history).toHaveAttribute("aria-checked", "true");
});

test("diagnostics copy controls report clipboard failure", async ({ page }) => {
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-connection");
  const dialog = page.getByTestId("diagnostics-dialog");
  await page.evaluate(() => {
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        writeText: async () => {
          throw new Error("Clipboard denied");
        },
      },
    });
  });

  await dialog.locator('button[title="Copy"]').first().click();
  await expect(dialog.getByRole("alert")).toContainText("Couldn't copy");

  await page.getByTestId("diagnostics-tab-help").click();
  await dialog.locator('button[title="Copy"]').first().click();
  await expect(dialog.getByRole("alert")).toContainText("Couldn't copy");
});

for (const theme of [null, "oled"] as const) {
  test(`pairing publishes ${theme ? "saved appearance only" : "no fresh appearance defaults"}`, async ({
    page,
  }) => {
    await page.addInitScript((savedTheme) => {
      if (savedTheme) localStorage.setItem("mesh-talk-theme", savedTheme);
    }, theme);
    await enterChat(page);
    await page.evaluate(() => {
      const win = window as typeof window & {
        __appearanceWrites: { key: unknown; value: unknown }[];
        __TAURI_INTERNALS__: {
          invoke: (
            command: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      };
      win.__appearanceWrites = [];
      const original = win.__TAURI_INTERNALS__.invoke;
      win.__TAURI_INTERNALS__.invoke = (command, args) => {
        if (
          ["seed_account_preference", "set_account_preference"].includes(
            command,
          ) &&
          args.category === "appearance"
        ) {
          win.__appearanceWrites.push({ key: args.key, value: args.value });
        }
        return original(command, args);
      };
    });
    await page.getByTestId("sidebar-overflow").click();
    await page.getByTestId("sidebar-action-link").click();
    await page.locator("#link-view-computer").click();
    await expect(page.locator("#link-sync-all")).not.toBeChecked();
    await page.locator("#link-sync-all").check();
    await page.getByTestId("link-show-code").click();
    await expect(page.getByTestId("pairing-code")).toBeVisible();
    const writes = await page.evaluate(
      () =>
        (
          window as typeof window & {
            __appearanceWrites: { key: unknown; value: unknown }[];
          }
        ).__appearanceWrites,
    );
    expect(writes).toEqual(theme ? [{ key: "theme", value: theme }] : []);
  });
}

test("closing during code generation cleans up the late pairing session", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const tauri = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = tauri.invoke.bind(tauri);
    let release: (() => void) | undefined;
    let starts = 0;
    let stops = 0;
    (window as unknown as Record<string, unknown>).__linkProbe = {
      release: () => release?.(),
      counts: () => ({ starts, stops }),
    };
    tauri.invoke = (cmd, args) => {
      if (cmd === "start_linking") {
        starts += 1;
        return new Promise((resolve, reject) => {
          release = () => void invoke(cmd, args).then(resolve, reject);
        });
      }
      if (cmd === "stop_linking") stops += 1;
      return invoke(cmd, args);
    };
  });
  await page.getByTestId("sidebar-overflow").click();
  await page.getByTestId("sidebar-action-link").click();
  await page.locator("#link-view-computer").click();
  const dialog = page.getByTestId("link-device-dialog");
  const show = dialog.getByTestId("link-show-code");
  await show.click();
  await expect(show).toBeDisabled();
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (
            window as unknown as {
              __linkProbe: { counts: () => { starts: number } };
            }
          ).__linkProbe.counts().starts,
      ),
    )
    .toBe(1);
  await dialog.getByRole("button", { name: "Close" }).click();
  await page.evaluate(() =>
    (
      window as unknown as { __linkProbe: { release: () => void } }
    ).__linkProbe.release(),
  );
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (
            window as unknown as {
              __linkProbe: { counts: () => { stops: number } };
            }
          ).__linkProbe.counts().stops,
      ),
    )
    .toBe(1);
  const linkAction = page.getByTestId("sidebar-action-link");
  if (!(await linkAction.isVisible())) {
    await page.getByTestId("sidebar-overflow").click();
  }
  await linkAction.click();
  await page.locator("#link-view-computer").click();
  await expect(page.getByTestId("pairing-code")).toHaveCount(0);
  await expect(page.getByTestId("link-show-code")).toBeEnabled();
});

test("a new pairing code waits for the previous session to stop", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const tauri = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = tauri.invoke.bind(tauri);
    let release: (() => void) | undefined;
    let starts = 0;
    (window as unknown as Record<string, unknown>).__stopProbe = {
      release: () => release?.(),
      starts: () => starts,
    };
    tauri.invoke = (cmd, args) => {
      if (cmd === "start_linking") starts += 1;
      if (cmd === "stop_linking") {
        return new Promise((resolve, reject) => {
          release = () => void invoke(cmd, args).then(resolve, reject);
        });
      }
      return invoke(cmd, args);
    };
  });
  await page.getByTestId("sidebar-overflow").click();
  await page.getByTestId("sidebar-action-link").click();
  await page.locator("#link-view-computer").click();
  await page.getByTestId("link-show-code").click();
  await expect(page.getByTestId("pairing-code")).toBeVisible();
  await page
    .getByTestId("link-device-dialog")
    .getByRole("button", { name: "Close" })
    .click();
  await expect(page.getByTestId("pairing-code")).toHaveCount(0);
  await expect(page.getByTestId("link-show-code")).toHaveCount(0);
  await expect(
    page.getByTestId("link-device-dialog").getByRole("status"),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("link-device-dialog")).toHaveCount(0);
  const linkAction = page.getByTestId("sidebar-action-link");
  const launcher = page.getByTestId("sidebar-overflow");
  await expect(
    page.locator(
      '[data-testid="sidebar-action-link"]:focus, [data-testid="sidebar-overflow"]:focus',
    ),
  ).toHaveCount(1);
  if (!(await linkAction.isVisible())) await launcher.click();
  await linkAction.click();
  await expect(page.getByTestId("link-phone")).toBeDisabled();
  await page.locator("#link-view-computer").click();
  await expect(page.getByTestId("link-show-code")).toBeDisabled();
  await expect(page.getByTestId("pairing-code")).toHaveCount(0);
  expect(
    await page.evaluate(() =>
      (
        window as unknown as { __stopProbe: { starts: () => number } }
      ).__stopProbe.starts(),
    ),
  ).toBe(1);
  await page.evaluate(() =>
    (
      window as unknown as { __stopProbe: { release: () => void } }
    ).__stopProbe.release(),
  );
  await expect(page.getByTestId("link-show-code")).toBeEnabled();
  await page.getByTestId("link-show-code").click();
  await expect(page.getByTestId("pairing-code")).toBeVisible();
  expect(
    await page.evaluate(() =>
      (
        window as unknown as { __stopProbe: { starts: () => number } }
      ).__stopProbe.starts(),
    ),
  ).toBe(2);
});

test("pairing preference seeds preserve existing values and reject retired accounts", async ({
  page,
}) => {
  await enterChat(page);
  const result = await page.evaluate(async () => {
    const invoke = (
      window as typeof window & {
        __TAURI_INTERNALS__: {
          invoke: (
            command: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__.invoke;
    const scope = {
      owner: "u_self",
      expectedAccount: "acc_self_aaaa1111",
      category: "appearance",
      key: "theme",
    };
    const first = await invoke("seed_account_preference", {
      ...scope,
      value: "oled",
    });
    const second = await invoke("seed_account_preference", {
      ...scope,
      value: "light",
    });
    let rejected = false;
    try {
      await invoke("seed_account_preference", {
        ...scope,
        expectedAccount: "retired-account",
        key: "accent",
        value: "blue",
      });
    } catch {
      rejected = true;
    }
    return {
      first,
      second,
      rejected,
      rows: await invoke("get_account_preferences", scope),
    };
  });
  expect(result.first).toMatchObject({ key: "theme", value: "oled" });
  expect(result.second).toEqual(result.first);
  expect(result.rejected).toBe(true);
  expect(result.rows).toEqual([result.first]);
});

test("welcome phone setup asks before enabling access and can renew a cancelled code", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const host = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            name: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = host.invoke.bind(host);
    const state = document.body.dataset;
    host.invoke = (name, args) => {
      if (name === "phone_gateway_settings") {
        if (args.change) state.phoneWrite = "true";
        const ready = !!state.phoneReady;
        return Promise.resolve({
          enabled: ready,
          running: ready,
          phones: [],
          host: "desktop.local",
          origin: "https://example.test",
        });
      }
      if (name === "start_phone_linking") {
        state.phoneIssues = String(Number(state.phoneIssues ?? 0) + 1);
        return Promise.resolve(
          "https://example.test/mesh-talk/pwa/#link=private",
        );
      }
      return invoke(name, args);
    };
  });
  const open = page.getByTestId("welcome-link-phone");
  await open.click();
  const show = page.getByTestId("link-phone");
  const setup = page.locator("[data-setup-phone]");
  await expect(setup).toBeVisible();
  await expect(show).toBeHidden();
  await setup.click();
  await expect(
    page.getByTestId("phone-gateway").locator("summary"),
  ).toBeFocused();
  await expect(page.locator("body")).not.toHaveAttribute("data-phone-write");
  await page.keyboard.press("Escape");
  await expect(open).toBeFocused();
  await page.evaluate(() => {
    document.body.dataset.phoneReady = "true";
  });
  await open.click();
  await expect(page.locator("[data-gateway-status]")).toBeVisible();
  await expect(setup).toBeHidden();
  await expect(page.locator("body")).not.toHaveAttribute("data-phone-issues");
  for (const count of ["1", "2"]) {
    await show.click();
    await page.locator("[data-cancel-phone]").click();
    await expect(show).toBeEnabled();
    await expect(page.locator("body")).toHaveAttribute(
      "data-phone-issues",
      count,
    );
  }
});

for (const language of ["en", "zh-Hans"]) {
  test(`sidebar phone pairing keeps the entire LAN QR scannable and cancels on close (${language})`, async ({
    page,
  }) => {
    const chinese = language === "zh-Hans";
    const certificateHint = chinese
      ? /根证书指纹与二维码/
      : /root fingerprint.*QR code/;
    await page.addInitScript(
      (lang) => localStorage.setItem("mesh-talk-lang", lang),
      language,
    );
    await page.emulateMedia({ reducedMotion: "reduce" });
    const loginName = "test_account_laptop_12345678";
    await enterChat(page, loginName, "/?data=phone-pairing");
    await page.evaluate(() => {
      const tauri = (
        window as unknown as {
          __TAURI_INTERNALS__: {
            invoke: (
              name: string,
              args: Record<string, unknown>,
            ) => Promise<unknown>;
          };
        }
      ).__TAURI_INTERNALS__;
      const invoke = tauri.invoke.bind(tauri);
      tauri.invoke = (name, args) => {
        const origins = [
          "https://example.test",
          "https://mesh-talk-preview-12345678.example.workers.test",
        ];
        if (name === "phone_gateway_settings") {
          const change = args.change as string[] | undefined;
          return Promise.resolve({
            host: "desktop.local",
            phones: [],
            origin: change?.[1] ?? origins.join(","),
            enabled: true,
            running: true,
            restartRequired: !!change,
          });
        }
        if (name === "start_phone_linking") {
          const url =
            origins[0] +
            "/mesh-talk/pwa/#link=" +
            "ab".repeat(16) +
            ("." + "ef".repeat(32)).repeat(3) +
            ".https://desktop.local:8877&tls=1.u.1.2." +
            "ab".repeat(32) +
            "&ca=" +
            "cd".repeat(32) +
            "." +
            "z".repeat(570);
          return Promise.resolve(
            args.includeOrigins
              ? {
                  url,
                  origins: [
                    ...origins,
                    origins[0],
                    "malformed",
                    "",
                    "http://other.test",
                    "https://user@other.test",
                    "https://other.test/#link=private",
                    "https://other.test/mesh-talk/pwa/",
                    null,
                  ],
                }
              : url,
          );
        }
        if (name === "stop_linking") document.body.dataset.linkStopped = "true";
        return invoke(name, args);
      };
    });
    const openPairing = async () => {
      const menu = page.getByTestId("sidebar-overflow");
      if ((await menu.getAttribute("aria-expanded")) !== "true")
        await menu.click();
      await page.getByTestId("sidebar-action-link").click();
    };
    await openPairing();
    await expect(page.getByTestId("link-show-code")).toBeHidden();
    await expect(page.locator("#link-sync-all")).toBeHidden();
    await expect(page.getByTestId("account-login-sync-status")).toBeHidden();
    await expect(page.locator("[data-pairing-login]")).toHaveText(loginName);
    await expect(page.locator("#link-pane-web section").first()).toContainText(
      chinese ? "共享剪贴板" : "shared clipboards",
    );
    await page.locator("#link-view-sync").press("Enter");
    const rotate = page.getByTestId("review-rekey");
    await expect(rotate).toBeVisible();
    await rotate.press("Enter");
    await expect(page.locator("#cancel-rekey")).toBeFocused();
    await page.keyboard.press("Escape");
    await expect(rotate).toBeFocused();
    await page.locator("#link-view-web").press("Enter");
    const help = page.locator("#link-pane-web summary", {
      hasText: chinese ? "在这台电脑上配对" : "Pair on this computer",
    });
    await help.press("Enter");
    await expect(page.getByText(certificateHint)).toBeVisible();
    await expect(
      page.getByText("https://desktop.local:8877", { exact: true }),
    ).toBeVisible();
    await help.click();
    await page.getByTestId("link-phone").click();
    const dialog = page.getByTestId("link-device-dialog");
    const qr = dialog.getByTestId("phone-qr");
    await expect(dialog.locator("[data-pairing-login]")).toHaveText(loginName);
    const site = dialog.getByRole("combobox", {
      name: chinese ? "信任的 PWA 站点" : "Trusted PWA sites",
    });
    await expect(site.locator("option")).toHaveCount(2);
    await expect(site).toHaveValue("https://example.test");
    await expect(dialog.getByRole("heading")).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(site).toBeFocused();
    await site.selectOption(
      "https://mesh-talk-preview-12345678.example.workers.test",
    );
    await expect(site).toHaveValue(
      "https://mesh-talk-preview-12345678.example.workers.test",
    );
    await expect(dialog.getByRole("timer")).toHaveText(/^[12]:[0-5]\d$/);
    await expect(dialog.locator("bdi")).toHaveText(
      "mesh-talk-preview-12345678.example.workers.test",
    );
    await page.keyboard.press("Tab");
    const target = dialog.getByRole("combobox").nth(1);
    await expect(target).toBeFocused();
    await target.selectOption("b".repeat(32));
    await expect(dialog).toContainText("b".repeat(32));
    for (const [width, height] of [
      [760, 520],
      [390, 720],
      [1040, 720],
      [1280, 800],
    ]) {
      await page.setViewportSize({ width, height });
      await dialog.evaluate((el) => {
        el.scrollTop = 0;
      });
      await expect(qr).toBeInViewport({ ratio: 0.999 });
      const scan = dialog.locator("[data-scan-instructions]");
      await expect(scan).toContainText(
        chinese ? "共享剪贴板" : "shared clipboards",
      );
      const cancel = dialog.getByRole("button", {
        name: chinese ? "取消配对码" : "Cancel pairing code",
        exact: true,
      });
      await expect(scan).toContainText(
        chinese ? "扫描电脑二维码" : "Scan computer code",
      );
      await expect(scan).toContainText(
        chinese ? "两分钟内仅可用一次" : "One use within two minutes",
      );
      await expect(scan).toContainText(
        chinese ? "连接此设备" : "Link this device",
      );
      await expect(scan).toContainText(
        chinese ? "设备信息与重新配对" : "Devices and pairing",
      );
      if (width >= 760) {
        await expect(scan).toBeInViewport({ ratio: 0.999 });
        await expect(cancel).toBeInViewport({ ratio: 0.999 });
      } else {
        for (const action of [
          dialog.locator("[data-open-pwa]"),
          scan,
          cancel,
        ]) {
          await action.scrollIntoViewIfNeeded();
          await expect(action).toBeInViewport({ ratio: 0.999 });
        }
        const original = await qr.innerHTML();
        for (const selector of [
          "[data-qr-help]",
          "[data-review-certificate]",
        ]) {
          const details = dialog.locator(selector);
          const toggle = details.locator("summary");
          await toggle.focus();
          await page.keyboard.press("Enter");
          await expect(details).toHaveAttribute("open", "");
          expect(
            await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth),
          ).toBe(true);
          await page.keyboard.press("Enter");
          await expect(toggle).toBeFocused();
        }
        expect(await qr.innerHTML()).toBe(original);
      }
      const box = await qr.boundingBox();
      expect(box!.height).toBeCloseTo(box!.width, 0);
      expect(
        await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth),
      ).toBe(true);
    }
    await expect(dialog.getByTestId("phone-root")).toContainText("CDCDCDCD");
    await expect(dialog).not.toContainText("#link=");
    const qrBefore = await qr.innerHTML();
    const instructions = dialog.locator("[data-qr-help] summary");
    await instructions.focus();
    await page.keyboard.press("Enter");
    await expect(
      dialog.getByText("https://desktop.local:8877", { exact: true }),
    ).toBeVisible();
    await expect(dialog.getByText(/Win \+ Shift \+ S/)).toBeVisible();
    await expect(dialog.locator("[data-qr-help]")).toContainText(
      chinese ? "不同步的本地文件夹" : "private, unsynced folder",
    );
    await expect(dialog.getByText(certificateHint)).toBeVisible();
    await page.keyboard.press("Enter");
    expect(await qr.innerHTML()).toBe(qrBefore);
    await expect(page.locator("body")).not.toHaveAttribute(
      "data-link-stopped",
      "true",
    );
    await page.setViewportSize({ width: 760, height: 520 });
    const review = dialog.locator("[data-review-certificate] summary");
    await review.focus();
    await page.keyboard.press("Enter");
    await expect(
      dialog.locator("[data-review-certificate] code"),
    ).toBeVisible();
    await expect(dialog.locator("[data-cancel-phone]")).toBeInViewport();
    await page.keyboard.press("Escape");
    await expect(qr).toHaveCount(0);
    await expect(page.locator("body")).toHaveAttribute(
      "data-link-stopped",
      "true",
    );

    await page.setViewportSize({ width: 760, height: 520 });
    await openPairing();
    const gateway = dialog.getByTestId("phone-gateway");
    await gateway.locator("summary").click();
    await gateway.locator("[data-add-preview]").click();
    await gateway
      .getByRole("button", { name: chinese ? "保存" : "Save", exact: true })
      .click();
    const status = dialog.locator("[data-gateway-status]");
    await expect(status).toContainText(
      chinese ? "完全退出并重新打开 Mesh Talk" : "Quit and reopen Mesh Talk",
    );
    await expect(status).toBeInViewport({ ratio: 0.999 });
    await expect(dialog.getByTestId("link-phone")).toBeDisabled();
  });
}

for (const language of ["en", "zh-Hans"]) {
  test(`pairing distinguishes web access from sync with this computer (${language})`, async ({
    page,
  }, testInfo) => {
    const chinese = language === "zh-Hans";
    await page.addInitScript(
      (lang) => localStorage.setItem("mesh-talk-lang", lang),
      language,
    );
    await page.emulateMedia({ reducedMotion: "reduce" });
    await enterChat(page);
    await page.evaluate(() => {
      const host = (
        window as unknown as {
          __TAURI_INTERNALS__: {
            invoke: (
              command: string,
              args: Record<string, unknown>,
            ) => Promise<unknown>;
          };
        }
      ).__TAURI_INTERNALS__;
      const invoke = host.invoke.bind(host);
      const ids = Array.from(
        { length: 10 },
        (_, i) => "ab12cd34" + i.toString().repeat(24),
      );
      const phones = ids.slice(0, 4);
      const names = [
        "Work iPad",
        "Home iPhone",
        "Chrome on Mac",
        "",
        "Family Mac",
        "Study PC",
        "Travel laptop",
        "Library",
        "Laptop",
        "Ubuntu",
      ];
      const directory = {
        names: Object.fromEntries(ids.map((id, i) => [id, names[i]])),
        phones,
        info: Object.fromEntries(
          ids
            .filter((_, i) => i !== 3)
            .map((id, i) => [
              id,
              {
                client: phones.includes(id) ? "pwa" : "desktop",
                platform:
                  ["ipad", "iphone", "macos", "macos", "windows"][i] ?? "linux",
                systemVersion: ["18.3", "18.4", "15", "15", "11"][i] ?? null,
                version: null,
                channel: i === 0 ? "dev" : "stable",
              },
            ]),
        ),
        revoked: [],
      };
      host.invoke = (command, args) => {
        if (command === "get_device_hostnames")
          return Promise.resolve(directory);
        if (command === "phone_gateway_settings")
          return Promise.resolve({
            host: "desktop.local",
            enabled: true,
            running: true,
            origin: "https://example.test",
            phones,
          });
        if (command === "get_device_sync_status")
          return Promise.resolve(
            ids.map((device_id) => ({
              device_id,
              phase: "offline",
              pending_attachments: 0,
              error: null,
            })),
          );
        if (command === "revoke_phone_access")
          document.body.dataset.unexpectedRevoke = "true";
        return invoke(command, args);
      };
    });
    const action = page.getByTestId("sidebar-action-link");
    if (!(await action.isVisible()))
      await page.getByTestId("sidebar-overflow").click();
    await action.click();
    const dialog = page.getByTestId("link-device-dialog");
    const gateway = dialog.getByTestId("phone-gateway");
    await gateway.locator(":scope > summary").press("Enter");
    const grants = gateway.locator("[data-web-grants]");
    await expect(grants.getByRole("heading")).toHaveText(
      chinese ? "已授权的网页设备 · 4" : "Web devices with access · 4",
    );
    await expect(grants.getByText("Work iPad")).toBeVisible();
    await expect(grants.getByText("Home iPhone")).toBeVisible();
    await expect(grants.locator("[data-revoke-device]")).toHaveCount(4);
    await expect(grants.locator("code:visible")).toHaveCount(0);
    await grants.scrollIntoViewIfNeeded();
    await page.screenshot({ path: testInfo.outputPath("grants.png") });
    const review = grants.locator("[data-revoke-device]").nth(1);
    await review.press("Enter");
    const cancel = grants.locator("[data-cancel-revoke]");
    await expect(cancel).toBeFocused();
    await expect(grants.locator("code:visible")).toHaveText(
      "ab12cd34" + "1".repeat(24),
    );
    await expect(grants).toContainText(
      chinese ? "独立邮局授权" : "post office permissions",
    );
    await page.setViewportSize({ width: 390, height: 720 });
    await cancel.scrollIntoViewIfNeeded();
    await expect
      .poll(() => dialog.evaluate((el) => el.scrollWidth - el.clientWidth))
      .toBeLessThan(2);
    const fullId = grants.locator("code:visible");
    expect(
      await fullId.evaluate((node) => {
        const range = document.createRange();
        range.selectNodeContents(node);
        return range.getClientRects().length;
      }),
    ).toBe(1);
    await page.screenshot({ path: testInfo.outputPath("review-narrow.png") });
    await page.keyboard.press("Escape");
    await expect(review).toBeFocused();
    await expect(page.locator("body")).not.toHaveAttribute(
      "data-unexpected-revoke",
      "true",
    );
    await page.setViewportSize({ width: 760, height: 600 });
    await dialog.locator("#link-view-sync").click();
    const sync = dialog.locator("[data-sync-devices]");
    await expect(sync.getByRole("heading")).toHaveText(
      chinese ? "与本机的同步状态 · 10" : "Sync with this computer · 10",
    );
    await expect(
      sync.locator("[data-idle-sync] [data-sync-device]"),
    ).toHaveCount(6);
    await expect(
      sync.locator("[data-web-sync] [data-sync-device]"),
    ).toHaveCount(4);
    await expect(sync.locator("[data-sync-device]:visible")).toHaveCount(0);
    await sync.scrollIntoViewIfNeeded();
    await page.screenshot({ path: testInfo.outputPath("sync.png") });
    const web = sync.locator("[data-web-sync]");
    await web.locator(":scope > summary").press("Enter");
    await expect(web.getByText("Home iPhone")).toBeVisible();
    await expect(web).not.toContainText("Family Mac");
    await expect(sync).not.toContainText(chinese ? "离线" : "Offline");
    await web.locator("[data-sync-device] summary").first().press("Enter");
    await expect(web.locator("code:visible")).toHaveText(
      "ab12cd34" + "0".repeat(24),
    );
  });
}

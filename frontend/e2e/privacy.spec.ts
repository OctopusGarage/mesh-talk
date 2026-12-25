import { waitForChatShell } from "./helpers/session";
import { selectSettingsCategory } from "./helpers/settings";
import { openSidebarMenuAction } from "./helpers/sidebar-actions";
import { test, expect } from "./tauri-mock";
const bob = "b".repeat(32);
test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    const ipc = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            command: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const original = ipc.invoke;
    ipc.invoke = async (command, args) => {
      if (command === "list_accounts")
        return [
          { account_id: "b".repeat(32), names: ["Bob"], device_count: 2 },
        ];
      if (
        ![
          "get_privacy",
          "set_invisible",
          "set_privacy_allowed",
          "set_personal_privacy",
        ].includes(command)
      )
        return original(command, args);
      const key = `privacy-e2e-${String(args.owner)}`;
      const saved = localStorage.getItem(key);
      const state = saved
        ? JSON.parse(saved)
        : {
            owner: args.owner,
            version: 2,
            invisible: false,
            contacts_only: false,
            blocked_accounts: [],
            allowed_accounts: [],
          };
      if (command === "set_invisible") state.invisible = args.invisible;
      if (command === "set_privacy_allowed")
        state.allowed_accounts = args.allowed
          ? [{ id: args.account, name: "Bob", source: "Manual" }]
          : [];
      if (command === "set_personal_privacy") {
        if (args.account === null) {
          state.contacts_only = args.enabled;
        } else {
          state.blocked_accounts = args.enabled ? [args.account] : [];
        }
      }
      localStorage.setItem(key, JSON.stringify(state));
      return state;
    };
  });
});
async function settings(page: import("@playwright/test").Page) {
  await page.goto("/");
  await page.getByTestId("login-username").fill("tester");
  await page.getByTestId("login-password").fill("a strong password");
  await page.getByTestId("login-submit").click();
  await waitForChatShell(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "connection");
}
for (const autoLock of [false, true]) {
  test(`foreground lock observation ${autoLock ? "shields" : "preserves"} an open settings portal and fails closed`, async ({
    page,
  }) => {
    if (autoLock) {
      await page.addInitScript(() => {
        const ipc = (
          window as unknown as {
            __TAURI_INTERNALS__: {
              invoke: (command: string, args: unknown) => Promise<unknown>;
            };
          }
        ).__TAURI_INTERNALS__;
        const original = ipc.invoke;
        ipc.invoke = async (command, args) => {
          const result = await original(command, args);
          if (
            command === "get_app_settings" ||
            command === "reconcile_account_settings"
          )
            return { ...(result as object), auto_lock_seconds: 60 };
          return result;
        };
      });
    }
    await settings(page);
    const body = page.locator("body");
    await page.evaluate(() => {
      const host = window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (c: string, a: unknown) => Promise<unknown>;
        };
        releaseLockRead?: () => void;
      };
      const ipc = host.__TAURI_INTERNALS__;
      const original = ipc.invoke;
      let first = true;
      ipc.invoke = async (command, args) => {
        if (command !== "lock_status") return original(command, args);
        if (!first) throw new Error("unavailable");
        first = false;
        await new Promise<void>((resolve) => {
          host.releaseLockRead = resolve;
        });
        return null;
      };
      window.dispatchEvent(new Event("focus"));
    });
    await expect
      .poll(() => page.evaluate(() => "releaseLockRead" in window))
      .toBe(true);
    await expect(body).toHaveCSS("opacity", autoLock ? "0" : "1");
    await expect(body).toHaveJSProperty("inert", autoLock);
    await page.evaluate(() =>
      (window as unknown as { releaseLockRead: () => void }).releaseLockRead(),
    );
    await expect(body).toHaveCSS("opacity", "1");
    await expect(body).toHaveJSProperty("inert", false);
    await expect(page.getByRole("dialog").first()).toBeVisible();
    await page.evaluate(() => window.dispatchEvent(new Event("focus")));
    await expect(page.getByTestId("lock-screen")).toBeVisible();
    await expect(page.getByTestId("chat-shell")).toHaveCount(0);
    await expect(body).toHaveJSProperty("inert", false);
  });
}

test("profile presence waits for the node before loading visibility", async ({
  page,
}) => {
  await page.addInitScript(() => {
    const ipc = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            command: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const original = ipc.invoke;
    let nodeReady = false;
    ipc.invoke = async (command, args) => {
      if (command === "owner_node_identity") {
        const identity = await original(command, args);
        nodeReady = true;
        return identity;
      }
      if (command === "get_privacy" && !nodeReady)
        throw new Error("Node not started");
      return original(command, args);
    };
  });
  await page.goto("/");
  await page.getByTestId("login-username").fill("tester");
  await page.getByTestId("login-password").fill("a strong password");
  await page.getByTestId("login-submit").click();
  await waitForChatShell(page);
  await expect(
    page.getByTestId("open-profile").locator('[role="status"]'),
  ).toHaveAttribute("aria-label", "online");
});
test("a failed startup visibility read recovers on focus without opening settings", async ({
  page,
}) => {
  await page.goto("/");
  await page.evaluate(() => {
    const host = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke: (c: string, a: unknown) => Promise<unknown>;
      };
    };
    const ipc = host.__TAURI_INTERNALS__;
    const invoke = ipc.invoke;
    ipc.invoke = async (command, args) => {
      if (
        command === "get_privacy" &&
        !sessionStorage.getItem("allowPrivacy")
      ) {
        sessionStorage.setItem("failedPrivacy", "1");
        throw new Error("temporary read failure");
      }
      return invoke(command, args);
    };
  });
  await page.getByTestId("login-username").fill("tester");
  await page.getByTestId("login-password").fill("a strong password");
  await page.getByTestId("login-submit").click();
  await waitForChatShell(page);
  await expect
    .poll(() => page.evaluate(() => sessionStorage.getItem("failedPrivacy")))
    .toBe("1");
  const dot = page.getByTestId("open-profile").locator('[role="status"]');
  await expect(dot).toHaveCount(0);
  await page.evaluate(() => {
    sessionStorage.setItem("allowPrivacy", "1");
    window.dispatchEvent(new Event("focus"));
  });
  await expect(dot).toHaveAttribute("aria-label", "online");
});

test("invisible mode requires confirmation and survives reload", async ({
  page,
}) => {
  await settings(page);
  const ownPresence = page
    .getByTestId("open-profile")
    .locator('[role="status"]');
  await expect(ownPresence).toHaveAttribute("aria-label", "online");
  const toggle = page.getByTestId("invisible-switch");
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await toggle.click();
  await expect(page.getByTestId("invisible-cancel")).toBeFocused();
  await expect(
    page.getByText(
      "Offline delivery requires a manually allowed trusted relay account. Missing verified sender identity is rejected; old relay versions may not support delivery while invisible.",
    ),
  ).toBeVisible();
  await page.getByTestId("invisible-cancel").click();
  await expect(toggle).toBeFocused();
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await toggle.click();
  await page.getByTestId("invisible-confirm").click();
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await expect(ownPresence).toHaveAttribute("aria-label", "offline");
  await page.reload();
  await page.getByTestId("login-username").fill("tester");
  await page.getByTestId("login-password").fill("a strong password");
  await page.getByTestId("login-submit").click();
  await waitForChatShell(page);
  await expect(ownPresence).toHaveAttribute("aria-label", "offline");
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "connection");
  await expect(page.getByTestId("invisible-switch")).toHaveAttribute(
    "aria-checked",
    "true",
  );
});
test("personal privacy controls reflect acknowledged account settings", async ({
  page,
}) => {
  await settings(page);
  const toggle = page.getByRole("switch", { name: "Approved contacts only" });
  await expect(toggle).toHaveAttribute("aria-checked", "false");
  await toggle.click();
  await expect(toggle).toHaveAttribute("aria-checked", "true");
  await page.getByTestId("manage-privacy").click();
  await page.getByRole("button", { name: "Block Bob" }).click();
  await expect(page.getByRole("button", { name: "Unblock Bob" })).toBeVisible();
  await page.getByRole("button", { name: "Unblock Bob" }).click();
  await expect(page.getByRole("button", { name: "Block Bob" })).toBeVisible();
});
test("permission management supports search, grant and confirmed revoke", async ({
  page,
}) => {
  await settings(page);
  await page.getByTestId("manage-privacy").click();
  await page.getByTestId("privacy-search").fill("Bob");
  await page.getByTestId(`privacy-allow-${bob}`).click();
  await expect(page.getByTestId(`privacy-revoke-${bob}`)).toBeVisible();
  await page.getByTestId(`privacy-revoke-${bob}`).click();
  await expect(page.getByTestId("privacy-revoke-cancel")).toBeFocused();
  await page.getByTestId("privacy-revoke-cancel").click();
  await expect(page.getByTestId(`privacy-revoke-${bob}`)).toBeFocused();
  await expect(page.getByTestId(`privacy-revoke-${bob}`)).toBeVisible();
  await page.getByTestId(`privacy-revoke-${bob}`).click();
  await page.getByTestId("privacy-revoke-confirm").click();
  await expect(page.getByTestId(`privacy-allow-${bob}`)).toBeVisible();
});

test("failed load disables privacy controls and offers retry", async ({
  page,
}) => {
  await page.addInitScript(() => {
    const ipc = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (c: string, a: Record<string, unknown>) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const original = ipc.invoke;
    const flags = window as unknown as { privacyLoadFails: boolean };
    flags.privacyLoadFails = true;
    ipc.invoke = async (c, a) => {
      if (c === "get_privacy" && flags.privacyLoadFails)
        throw new Error("cannot read");
      return original(c, a);
    };
  });
  await settings(page);
  await expect(page.getByTestId("invisible-switch")).toBeDisabled();
  await expect(page.getByTestId("manage-privacy")).toBeDisabled();
  await page.evaluate(() => {
    (window as unknown as { privacyLoadFails: boolean }).privacyLoadFails =
      false;
  });
  await page
    .getByRole("region", { name: "Invisible mode" })
    .getByRole("button", { name: "Retry", exact: true })
    .click();
  await expect(page.getByTestId("invisible-switch")).toBeEnabled();
});

test("failed mode save keeps the old state and supports retry", async ({
  page,
}) => {
  await page.addInitScript(() => {
    const ipc = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (c: string, a: Record<string, unknown>) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const original = ipc.invoke;
    let fail = true;
    ipc.invoke = async (c, a) => {
      if (c === "set_invisible" && fail) {
        fail = false;
        throw new Error("disk full");
      }
      return original(c, a);
    };
  });
  await settings(page);
  const ownPresence = page
    .getByTestId("open-profile")
    .locator('[role="status"]');
  await expect(ownPresence).toHaveAttribute("aria-label", "online");
  await page.getByTestId("invisible-switch").click();
  await page.getByTestId("invisible-confirm").click();
  await expect(page.getByTestId("invisible-switch")).toHaveAttribute(
    "aria-checked",
    "false",
  );
  await expect(ownPresence).toHaveAttribute("aria-label", "online");
  await expect(page.getByTestId("invisible-confirm")).toBeVisible();
  await expect(
    page
      .getByText(
        "Could not save the change. The previous permission remains in effect; retry.",
      )
      .first(),
  ).toBeVisible();
  await page.getByTestId("invisible-confirm").click();
  await expect(page.getByTestId("invisible-switch")).toHaveAttribute(
    "aria-checked",
    "true",
  );
  await expect(ownPresence).toHaveAttribute("aria-label", "offline");
});

test("offline initiated permissions remain manageable in a narrow layout", async ({
  page,
}) => {
  await page.setViewportSize({ width: 360, height: 780 });
  await page.addInitScript(() => {
    localStorage.setItem(
      "privacy-e2e-u_self",
      JSON.stringify({
        owner: "u_self",
        version: 1,
        invisible: true,
        allowed_accounts: [
          {
            id: "d".repeat(32),
            name: "Dormant offline contact",
            source: "Initiated",
          },
        ],
      }),
    );
  });
  await settings(page);
  await page.getByTestId("manage-privacy").click();
  await page.getByTestId("privacy-search").fill("Dormant");
  await expect(
    page.getByText("Allowed after you contacted them"),
  ).toBeVisible();
  const revoke = page.getByTestId(`privacy-revoke-${"d".repeat(32)}`);
  await expect(revoke).toBeVisible();
  const width = await page
    .getByTestId("privacy-dialog")
    .evaluate((e) => e.scrollWidth <= e.clientWidth);
  expect(width).toBe(true);
  await revoke.click();
  await page.getByTestId("privacy-revoke-confirm").click();
  await expect(revoke).toHaveCount(0);
});

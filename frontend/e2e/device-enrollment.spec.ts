import { test, expect } from "./tauri-mock";
import { enterChat, waitForChatShell } from "./helpers/session";
import type { Page } from "@playwright/test";

type Probe = {
  __enrollmentCalls: string[];
  __holdEnrollment?: boolean;
  __localLogin?: { name: string | null };
  __expireDuringAuthorization?: number;
  __consume?: (authorized: boolean) => void;
  __releaseLogout?: () => void;
  __failure?: { kind: string; message: string };
};
const calls = (page: Page) =>
  page.evaluate(() => (window as unknown as Probe).__enrollmentCalls);
async function openComputer(page: Page) {
  await enterChat(page);
  await openLinkDialog(page);
}
async function openLinkDialog(page: Page) {
  const action = page.getByTestId("sidebar-action-link");
  if (!(await action.isVisible()))
    await page.getByTestId("sidebar-overflow").click();
  await action.click();
  await page.locator("#link-view-computer").click();
}

async function renameDuringPairing(page: Page, fail: boolean) {
  await page.getByTestId("open-profile").click();
  await page.getByTestId("profile-name").click();
  const name = page.getByTestId("profile-name-input");
  await name.fill("New display name");
  if (fail)
    await page.evaluate(() =>
      (
        window as unknown as { __mockFailNext: (command: string) => void }
      ).__mockFailNext("rename_account"),
    );
  await page.getByTestId("profile-name-save").click();
  if (fail) {
    await expect(
      page.getByTestId("profile-dialog").getByRole("alert"),
    ).toBeVisible();
    await name.press("Escape");
  } else
    await expect(page.getByTestId("profile-name-text")).toHaveText(
      "New display name",
    );
  await page
    .getByTestId("profile-dialog")
    .getByRole("button", { name: "Close", exact: true })
    .click();
}

// A deterministic native enrollment boundary; no source password enters the page.
test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    const host = window as unknown as Probe & {
      __TAURI_INTERNALS__: {
        invoke: (
          command: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };
    host.__enrollmentCalls = [];
    const original = host.__TAURI_INTERNALS__.invoke;
    let prepared = false;
    host.__TAURI_INTERNALS__.invoke = async (command, args) => {
      host.__enrollmentCalls.push(command);
      if (command === "finish_linking_preparation") {
        prepared = args.request === 1 && args.ready === true;
        return true;
      }
      if (command === "stop_linking" && host.__expireDuringAuthorization)
        return false;
      if (command === "start_linking") {
        if (host.__expireDuringAuthorization)
          Date.now = () => host.__expireDuringAuthorization! + 1000;
        prepared = false;
        await (
          args.onPrepare as { onmessage: (id: number) => Promise<void> }
        ).onmessage(1);
        if (!prepared) throw new Error("Preparation did not complete");
        const receipt = args.onInvitationEnd as {
          onmessage: (authorized: boolean) => void;
        };
        host.__consume = (authorized) => receipt.onmessage(authorized);
      }
      if (command === "logout" && host.__failure)
        await new Promise<void>((resolve) => {
          host.__releaseLogout = resolve;
        });
      if (host.__holdEnrollment) {
        if (command === "complete_device_enrollment")
          return new Promise<never>(() => {});
        if (command === "cancel_device_enrollment")
          return new Promise((resolve) =>
            window.setTimeout(() => resolve(true), 3000),
          );
      }
      if (command === "complete_device_enrollment" && host.__failure)
        throw host.__failure;
      if (command === "begin_device_enrollment") return { id: "test-attempt" };
      if (command === "probe_device_enrollment")
        return [
          {
            id: "verified-source",
            local_login: host.__localLogin,
            device_id: "source-device",
            account_id: "source-account",
            nickname: "Source nickname",
            addresses: ["192.0.2.4:48484"],
          },
        ];
      if (command === "cancel_device_enrollment") return null;
      if (command === "complete_device_enrollment")
        return {
          success: true,
          token: "fixture-session",
          user: { id: "u_self", username: "tester", display_name: "tester" },
        };
      return original(command, args);
    };
  });
});

for (const name of ["returning-login", null]) {
  test(`pairing ${name ? "signs in to the local account with source approval and no password" : "leaves ambiguous local aliases unselected"}`, async ({
    page,
  }) => {
    await page.setViewportSize({ width: 390, height: 600 });
    await page.goto("/");
    await page.getByTestId("login-tab-register").click();
    await page.getByTestId("login-username").fill("retired-login");
    await page.getByTestId("login-password").fill("retired-input");
    await page.evaluate((name) => {
      (window as unknown as Probe).__localLogin = { name };
    }, name);
    await page.getByTestId("login-link-device").click();
    const dialog = page.getByTestId("device-enrollment-dialog");
    await expect(page.locator("#enrollment-source")).toHaveValue(
      "verified-source",
    );
    const device = dialog.getByTestId("enrollment-source-device");
    if (name) {
      await expect(device).toBeVisible();
      await expect(device).toHaveText("source-device");
      await expect(dialog).toContainText("without typing your password");
      await expect(
        dialog.getByRole("status").filter({ hasText: name }),
      ).toBeVisible();
      await expect(
        dialog.locator('input[type="password"],#enrollment-history'),
      ).toHaveCount(0);
      const action = dialog.getByRole("button", { name: "Sign in and sync" });
      await dialog.locator("#enrollment-code").fill("e".repeat(32));
      await expect(action).toBeDisabled();
      await dialog.locator("#enrollment-consent").check();
      await action.press("Enter");
      await page
        .getByRole("button", { name: "Show conversation list" })
        .click();
      await expect(page.getByTestId("self-identity")).toBeVisible();
      await expect(page.getByTestId("login-form")).toBeHidden();
      const issued = await calls(page);
      expect(
        issued.filter((c) => c === "complete_device_enrollment"),
      ).toHaveLength(1);
      for (const c of [
        "register",
        "login",
        "start_linking",
        "cancel_device_enrollment",
      ])
        expect(issued).not.toContain(c);
      return;
    }
    await expect(device).toBeHidden();
    const details = dialog.locator("summary").first();
    await details.focus();
    await page.keyboard.press("Enter");
    await expect(device).toBeVisible();
    await expect(device).toHaveText("source-device");
    await expect(dialog.getByTestId("enrollment-source-account")).toHaveText(
      "source-account",
    );
    await page.keyboard.press("Enter");
    await expect(device).toBeHidden();
    await expect(
      dialog
        .getByRole("status")
        .filter({ hasText: "This account is on this computer" }),
    ).toBeVisible();
    await expect(
      dialog.locator(
        "#enrollment-code,#enrollment-history,#enrollment-consent",
      ),
    ).toHaveCount(0);
    await expect(dialog).not.toContainText("Show pairing code");
    const action = page.getByTestId("enrollment-sign-in");
    await action.focus();
    await page.keyboard.press("Enter");
    await expect(dialog).toBeHidden();
    await expect(page.getByTestId("login-tab-signin")).toHaveAttribute(
      "aria-selected",
      "true",
    );
    await expect(page.getByTestId("login-username")).toHaveValue(name ?? "");
    await expect(page.getByTestId("login-password")).toHaveValue("");
    await expect(
      page.getByTestId(name ? "login-password" : "login-username"),
    ).toBeFocused();
    await expect.poll(() => calls(page)).toContain("cancel_device_enrollment");
    const issued = await calls(page);
    for (const operation of [
      "start_linking",
      "complete_device_enrollment",
      "register",
      "login",
    ])
      expect(issued).not.toContain(operation);
  });
}

test("confirmed stop returns from registration to clean sign-in without replay", async ({
  page,
}) => {
  await page.clock.install();
  await page.goto("/");
  await page.getByTestId("login-tab-register").click();
  await page.getByTestId("login-username").fill("old-login");
  await page.getByTestId("login-password").fill("old-secret");
  await page.evaluate(() => {
    (window as unknown as Probe).__holdEnrollment = true;
  });
  await page.getByTestId("login-link-device").click();
  await page.locator("#enrollment-source").selectOption("verified-source");
  await page.locator("#enrollment-code").fill("d".repeat(32));
  await page.locator("#enrollment-consent").check();
  await page.getByTestId("enrollment-submit").click();
  await expect(page.getByTestId("enrollment-submit")).toBeDisabled();
  await page.clock.fastForward(31000);
  await page.getByRole("button", { name: "Stop setup here" }).click();
  await expect(page.getByText(/Checking whether setup can stop/)).toBeVisible();
  await expect(page.getByTestId("enrollment-submit")).toBeDisabled();
  await page.clock.fastForward(3500);
  await expect(page.getByTestId("login-tab-signin")).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await expect(page.getByTestId("login-username")).toBeFocused();
  await expect(page.getByTestId("login-username")).toHaveValue("");
  await expect(page.getByTestId("login-password")).toHaveValue("");
  expect(
    (await calls(page)).filter(
      (command) => command === "complete_device_enrollment",
    ),
  ).toHaveLength(1);
});

test("links from a signed-out desktop without creating an unrelated account", async ({
  page,
}) => {
  await page.goto("/");
  await page.getByTestId("login-link-device").click();
  const dialog = page.getByTestId("device-enrollment-dialog");
  await expect(dialog).toBeVisible();
  await expect(dialog).toContainText("same login name and password");
  await expect(dialog.locator('input[type="password"]')).toHaveCount(0);
  await expect(page.getByTestId("enrollment-submit")).toBeDisabled();
  await page.locator("#enrollment-source").selectOption("verified-source");
  await expect(page.locator("#enrollment-history")).not.toBeChecked();
  await expect(page.getByTestId("enrollment-source-account")).toHaveText(
    "source-account",
  );
  await page
    .locator("#enrollment-code")
    .fill("abcd abcd abcd abcd abcd abcd abcd abcd");
  await page.locator("#enrollment-consent").check();
  await page.getByTestId("enrollment-submit").click();
  await expect(page.getByTestId("login-form")).toBeHidden();
  await expect(page.getByTestId("self-identity")).toBeVisible();
  const commands = await calls(page);
  expect(commands).toContain("complete_device_enrollment");
  expect(commands).not.toContain("register");
  expect(commands).not.toContain("login");
});

test("keeps source consent reachable in a narrow window and cancels without signing in", async ({
  page,
}) => {
  await page.setViewportSize({ width: 420, height: 600 });
  await page.goto("/");
  await page.getByTestId("login-link-device").click();
  const dialog = page.getByTestId("device-enrollment-dialog");
  await page.locator("#enrollment-source").selectOption("verified-source");
  await page.locator("#enrollment-code").fill("a".repeat(32));
  await page.locator("#enrollment-consent").check();
  await expect(page.getByTestId("enrollment-submit")).toBeEnabled();
  expect(
    await dialog.evaluate((node) => node.scrollWidth <= node.clientWidth),
  ).toBe(true);
  await page.getByTestId("enrollment-cancel").click();
  await expect(dialog).toBeHidden();
  await expect(page.getByTestId("login-form")).toBeVisible();
  await expect.poll(() => calls(page)).toContain("cancel_device_enrollment");
});

for (const viewport of [
  { width: 760, height: 520 },
  { width: 390, height: 720 },
]) {
  test(`pairing connection guidance and recovery stay usable at ${viewport.width}px`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport);
    await openComputer(page);
    await page.evaluate(() => {
      (window as unknown as Probe).__failure = {
        kind: "link-timeout",
        message: "pairing response timed out (probe diagnostic)",
      };
    });
    const receive = page.locator("#link-pane-computer summary");
    await expect(receive).toContainText("Sign out to use the other computer");
    await expect(receive).toBeInViewport();
    await receive.press("Enter");
    expect(await calls(page)).not.toContain("logout");
    await page.getByTestId("sign-out-to-pair").click();
    await expect.poll(() => calls(page)).toContain("logout");
    expect(await calls(page)).not.toContain("begin_device_enrollment");
    await page.evaluate(() => (window as unknown as Probe).__releaseLogout!());
    const dialog = page.getByTestId("device-enrollment-dialog");
    await dialog
      .getByRole("combobox", { name: "Computer" })
      .selectOption("verified-source");
    const field = dialog.getByRole("textbox", { name: "Pairing code" });
    await field.fill("abcg");
    const consent = dialog.locator("#enrollment-consent");
    await expect(consent).toBeDisabled();
    await field.fill("0123 4567 89ab cdef 0123 4567 89ab cdef");
    expect(
      await field.evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
    ).toBe(true);
    await expect(dialog.getByTestId("enrollment-submit")).toBeDisabled();
    await consent.check();
    await dialog.getByTestId("enrollment-submit").click();
    const feedback = dialog.locator("#enrollment-feedback");
    await expect(feedback).toContainText("didn’t answer in time");
    await expect(field).toBeFocused();
    await expect(field).toHaveValue("");
    await expect(consent).not.toBeChecked();
    await expect(feedback.locator("details")).not.toHaveAttribute("open");
    await feedback.getByText("Technical details").click();
    await expect(feedback.getByText("link-timeout")).toBeVisible();
    await expect(feedback).not.toContainText("probe diagnostic");
    await dialog.getByText(/Connection tips/).click();
    await expect(dialog.getByText(/shared LAN/)).toBeVisible();
    expect(
      await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
    ).toBe(true);
    await dialog.getByTestId("enrollment-scan").click();
    await expect(dialog.locator("#enrollment-source")).toBeFocused();
    await expect(field).toBeDisabled();
    await dialog.getByTestId("enrollment-cancel").click();
    await expect(page.getByTestId("login-form")).toBeVisible();
    expect(await calls(page)).not.toContain("link_device");
  });
}

for (const outcome of [
  "confirmed",
  "rejected before lock",
  "rejected during lock",
] as const) {
  test(`pairing protects cancellation across lock and unlock when ${outcome}`, async ({
    page,
  }) => {
    await openComputer(page);
    await page.getByTestId("link-show-code").click();
    await expect(page.getByTestId("computer-qr")).toBeVisible();
    await page.evaluate(() => {
      const host = window as unknown as {
        __releaseStop: (ok: boolean) => void;
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args: unknown) => Promise<unknown>;
        };
      };
      const invoke = host.__TAURI_INTERNALS__.invoke;
      host.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
        if (cmd === "stop_linking")
          await new Promise<void>((resolve, reject) => {
            host.__releaseStop = (ok) =>
              ok ? resolve() : reject(new Error("offline"));
          });
        return invoke(cmd, args);
      };
    });
    await page.getByRole("button", { name: "Cancel pairing code" }).click();
    await expect(page.locator("[data-dismiss-pending]")).toBeVisible();
    const finish = (ok: boolean) =>
      page.evaluate(
        (ok) =>
          (
            window as unknown as { __releaseStop: (ok: boolean) => void }
          ).__releaseStop(ok),
        ok,
      );
    if (outcome === "rejected before lock") {
      await finish(false);
      await expect(
        page.getByTestId("link-device-dialog").getByRole("alert"),
      ).toBeVisible();
    }
    await page.evaluate(async () => {
      const host = window as unknown as {
        __mockEmit: (event: string, payload: null) => void;
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args: unknown) => Promise<unknown>;
        };
      };
      await host.__TAURI_INTERNALS__.invoke("lock_app", {});
      host.__mockEmit("app-locked", null);
    });
    await expect(page.getByTestId("lock-screen")).toBeVisible();
    await expect(page.getByTestId("link-device-dialog")).toHaveCount(0);
    if (outcome === "rejected during lock") await finish(false);
    await page.getByPlaceholder("Password").fill("password123");
    await page.getByRole("button", { name: "Unlock", exact: true }).click();
    await waitForChatShell(page);
    if (outcome === "confirmed") await renameDuringPairing(page, false);
    await openLinkDialog(page);
    await expect(page.getByTestId("link-show-code")).toBeDisabled();
    await page.locator("#link-view-web").click();
    await expect(page.getByTestId("link-phone")).toBeDisabled();
    if (outcome !== "confirmed") {
      await expect(page.getByTestId("link-device-dialog")).toContainText(
        "The previous code may still work",
      );
      expect(
        (await calls(page)).filter((c) => c === "start_linking"),
      ).toHaveLength(1);
      return;
    }
    await finish(true);
    await expect(page.getByTestId("link-phone")).toBeEnabled();
    await page.locator("#link-view-computer").click();
    await expect(page.getByTestId("link-show-code")).toBeEnabled();
    expect(
      (await calls(page)).filter((c) => c === "start_linking"),
    ).toHaveLength(1);
  });
}

test("pairing protects a hidden Forum edit until its save succeeds", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const api = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args: unknown) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = api.invoke;
    let fail = true;
    api.invoke = async (cmd, args) => {
      if (cmd === "nearby_watch") return;
      if (cmd === "nearby_personal") {
        if (fail) {
          fail = false;
          throw Error("Unable to save post");
        }
        return;
      }
      return invoke(cmd, args);
    };
  });
  const forum = page.getByRole("button", { name: "Forum", exact: true });
  const chat = page
    .getByTestId("sidebar-shortcuts")
    .getByRole("button", { name: "Chat", exact: true });
  await forum.click();
  await page.getByRole("button", { name: "Write a post" }).click();
  const editor = page.getByRole("main", { name: "Forum" }).locator("textarea");
  await editor.fill("recover this unpublished post");
  const pair = async (renameFails?: boolean) => {
    await chat.click();
    if (renameFails !== undefined) await renameDuringPairing(page, renameFails);
    await openLinkDialog(page);
    await page.locator("#link-pane-computer summary").press("Enter");
    await page.getByTestId("sign-out-to-pair").click();
  };
  for (const failed of [true, false]) {
    await pair(failed);
    await expect(page.getByTestId("link-device-dialog")).toContainText(
      "Return to Forum",
    );
    await expect(page.getByTestId("sign-out-to-pair")).toBeFocused();
    expect(await calls(page)).not.toContain("logout");
    await page.keyboard.press("Escape");
    await forum.click();
    await expect(editor).toHaveValue("recover this unpublished post");
    await page.getByRole("button", { name: "Save draft", exact: true }).click();
    if (failed)
      await expect(page.getByText("Unable to save post")).toBeVisible();
  }
  await expect(editor).toBeHidden();
  await pair();
  await expect(page.getByTestId("device-enrollment-dialog")).toBeVisible();
});

test("pairing reads an issued QR locally by file or paste and never submits on decode", async ({
  page,
}) => {
  await openComputer(page);
  await page.getByTestId("link-show-code").click();
  const png = await page
    .getByTestId("computer-qr")
    .screenshot({ animations: "disabled" });
  await page.goto("/");
  await page.getByTestId("login-link-device").click();
  const dialog = page.getByTestId("device-enrollment-dialog");
  await dialog.locator("#enrollment-source").selectOption("verified-source");
  const picker = dialog.locator('input[type="file"]');
  const field = dialog.locator("#enrollment-code");
  const consent = dialog.locator("#enrollment-consent");
  await picker.setInputFiles({
    name: "bad.png",
    mimeType: "image/png",
    buffer: Buffer.from("not an image"),
  });
  await expect(dialog.getByRole("alert")).toContainText("PNG or JPEG");
  await picker.setInputFiles({
    name: "code.png",
    mimeType: "image/png",
    buffer: png,
  });
  await expect(field).toHaveValue("0123456789abcdef0123456789abcdef");
  await expect(consent).not.toBeChecked();
  await consent.check();
  const paste = (count: number) =>
    field.evaluate(
      (el, { bytes, count }) => {
        const clipboardData = new DataTransfer();
        for (let i = 0; i < count; i++) {
          clipboardData.items.add(
            new File([Uint8Array.from(bytes)], `clipboard-${i}.png`, {
              type: "image/png",
            }),
          );
        }
        el.dispatchEvent(
          new ClipboardEvent("paste", {
            bubbles: true,
            cancelable: true,
            clipboardData,
          }),
        );
      },
      { bytes: Array.from(png), count },
    );
  await paste(2);
  await expect(dialog.getByRole("alert")).toContainText("just one PNG or JPEG");
  await expect(consent).not.toBeChecked();
  await expect(field).toHaveValue("0123456789abcdef0123456789abcdef");
  await consent.check();
  await paste(1);
  await expect(dialog.getByRole("alert")).toHaveCount(0);
  await expect(consent).not.toBeChecked();
  await expect(field).toHaveValue("0123456789abcdef0123456789abcdef");
  await expect(page.getByTestId("enrollment-submit")).toBeDisabled();
  expect(await calls(page)).not.toContain("complete_device_enrollment");
});

for (const kind of ["link-login-conflict", "link-sign-in-required"]) {
  for (const dismiss of ["back", "escape", "close"]) {
    test(`pairing returns from registration to sign-in on ${dismiss} after ${kind}`, async ({
      page,
    }) => {
      await page.goto("/");
      await page.getByTestId("login-tab-register").click();
      await page.evaluate((kind) => {
        (window as unknown as Probe).__failure = {
          kind,
          message: "test detail",
        };
      }, kind);
      await page.getByTestId("login-link-device").click();
      const dialog = page.getByTestId("device-enrollment-dialog");
      await page.locator("#enrollment-source").selectOption("verified-source");
      await page.locator("#enrollment-code").fill("a".repeat(32));
      await page.locator("#enrollment-consent").check();
      await page.getByTestId("enrollment-submit").click();
      await expect(
        dialog.getByRole("heading", {
          name:
            kind === "link-sign-in-required"
              ? "Account saved"
              : "Login name already in use",
        }),
      ).toBeVisible();
      await expect(
        dialog.getByRole("button", { name: "Back to sign-in" }),
      ).toBeFocused();
      if (dismiss === "close")
        await dialog
          .getByRole("button", { name: "Close", exact: true })
          .click();
      else await page.keyboard.press(dismiss === "escape" ? "Escape" : "Enter");
      await expect(page.getByTestId("login-tab-signin")).toHaveAttribute(
        "aria-selected",
        "true",
      );
      await expect(page.getByTestId("login-username")).toBeFocused();
      expect((await calls(page)).includes("cancel_device_enrollment")).toBe(
        kind === "link-login-conflict",
      );
    });
  }
}

for (const locale of ["en", "zh-CN"]) {
  test.describe("pairing with identical nicknames in " + locale, () => {
    test.use({
      locale,
      reducedMotion: "reduce",
      viewport: { width: 760, height: 520 },
    });
    test("supports keyboard selection and keeps the matching ID visible at enlarged text", async ({
      page,
    }) => {
      await page.goto("/");
      await page.evaluate(() => {
        const api = (
          window as unknown as {
            __TAURI_INTERNALS__: {
              invoke: (cmd: string, args: unknown) => Promise<unknown>;
            };
          }
        ).__TAURI_INTERNALS__;
        const orig = api.invoke;
        api.invoke = async (cmd, args) =>
          cmd === "probe_device_enrollment"
            ? ["aaaaaaaa", "bbbbbbbb"].map((id) => ({
                id,
                device_id: "abcdef01" + id.repeat(3),
                nickname: "Desk".repeat(26),
                account_id: "0123456789abcdef".repeat(2),
                addresses: [],
              }))
            : orig(cmd, args);
      });
      const trigger = page.getByTestId("login-link-device");
      await trigger.press("Enter");
      const dialog = page.getByTestId("device-enrollment-dialog");
      const select = dialog.locator("#enrollment-source");
      await expect(select).toBeEnabled();
      await select.press("F4");
      const choices = page.getByRole("menuitemradio");
      await expect(choices.first()).toBeFocused();
      await expect(choices.nth(1)).toContainText("abcdef01" + "a".repeat(24));
      await expect(choices.last()).toContainText("abcdef01" + "b".repeat(24));
      await page.keyboard.press("ArrowDown");
      await expect(choices.nth(1)).toBeFocused();
      await page.keyboard.press("ArrowDown");
      await expect(choices.last()).toBeFocused();
      await page.keyboard.press("Enter");
      const id = dialog.getByTestId("enrollment-source-device");
      await expect(id).toHaveText("abcdef01" + "b".repeat(24));
      const field = dialog.locator("#enrollment-code");
      await expect(dialog.locator("#enrollment-code-hint")).toContainText(
        "0–9",
      );
      await expect(dialog.locator("#enrollment-code-hint")).toContainText(
        "A–F",
      );
      await field.fill("b".repeat(32));
      await expect(dialog.locator("#enrollment-code-hint")).toContainText(
        locale === "en" ? "One use" : "仅可用一次",
      );
      await expect(id).toBeInViewport();
      await page.addStyleTag({ content: "html {font-size: 125% !important}" });
      await page.setViewportSize({ width: 390, height: 600 });
      await id.scrollIntoViewIfNeeded();
      await expect(id).toBeInViewport({ ratio: 0.999 });
      await dialog.locator("#enrollment-consent").press("Space");
      const submit = dialog.getByTestId("enrollment-submit");
      await expect(submit).toBeEnabled();
      await submit.scrollIntoViewIfNeeded();
      await expect(submit).toBeInViewport({ ratio: 0.999 });
      expect(
        await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth + 1),
      ).toBe(true);
      await page.keyboard.press("Escape");
      await expect(trigger).toBeFocused();
    });
  });
}

test("pairing authorization automatically closes the original computer QR and restores focus", async ({
  page,
}) => {
  await openComputer(page);
  await page.getByTestId("link-show-code").press("Enter");
  await expect(page.getByTestId("computer-qr").locator("svg")).toBeVisible();
  await page.evaluate(() => (window as unknown as Probe).__consume!(true));
  await expect(page.getByTestId("link-device-dialog")).toHaveCount(0);
  await expect(page.getByTestId("pairing-code")).toHaveCount(0);
  await expect(page.getByTestId("computer-qr")).toHaveCount(0);
  const notice = page.getByTestId("pairing-notice");
  await expect(notice).toContainText("Confirm sign-in on the new computer");
  await expect(notice).not.toContainText("01234567");
  await expect(page.getByTestId("sidebar-action-link")).toBeFocused();
  expect(await calls(page)).not.toContain("stop_linking");
  await openLinkDialog(page);
  await page.getByTestId("link-show-code").click();
  await expect(page.getByTestId("computer-qr")).toBeVisible();
  await expect(notice).toHaveCount(0);
  expect(
    (await calls(page)).filter(
      (command) => command === "finish_linking_preparation",
    ),
  ).toHaveLength(2);
});

test("pairing invalidation immediately retires copy and QR, then offers regeneration", async ({
  page,
}) => {
  await openComputer(page);
  const generate = page.getByTestId("link-show-code");
  await generate.click();
  await expect(page.getByTestId("computer-qr")).toBeVisible();
  const copy = page.locator('button[aria-describedby="computer-pairing-code"]');
  await copy.focus();
  await expect(copy).toBeFocused();
  await page.evaluate(() => (window as unknown as Probe).__consume!(false));
  await expect(page.getByTestId("computer-qr")).toHaveCount(0);
  await expect(page.getByTestId("pairing-code")).toHaveCount(0);
  await expect(page.getByTestId("link-device-dialog")).toContainText(
    "no longer valid",
  );
  await expect(page.getByTestId("pairing-notice")).toHaveCount(0);
  await expect(generate).toBeFocused();
  await generate.press("Enter");
  await expect(page.getByTestId("computer-qr")).toBeVisible();
  expect(await calls(page)).not.toContain("stop_linking");
});

test("pairing conceals an expired QR while its committed authorization is in transit", async ({
  page,
}) => {
  await openComputer(page);
  await page.evaluate(() => {
    const start = Date.now();
    (window as unknown as Probe).__expireDuringAuthorization = start;
    Date.now = () => start;
  });
  await page.getByTestId("link-show-code").press("Enter");
  await expect(page.getByTestId("computer-qr")).toBeVisible();
  await page.evaluate(() => {
    const start = (window as unknown as Probe).__expireDuringAuthorization!;
    Date.now = () => start + 120000;
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await expect(page.getByTestId("computer-qr")).toHaveCount(0);
  await expect(page.getByTestId("pairing-code")).toHaveCount(0);
  await expect(page.getByTestId("pairing-notice")).toHaveCount(0);
  expect((await calls(page)).filter((c) => c === "stop_linking")).toHaveLength(
    1,
  );
  await page.evaluate(() => (window as unknown as Probe).__consume!(true));
  await expect(page.getByTestId("link-device-dialog")).toHaveCount(0);
  await expect(page.getByTestId("pairing-notice")).toHaveCount(1);
  await expect(page.getByTestId("sidebar-action-link")).toBeFocused();
});

test("pairing reports authorization after dismissed cancellation without closing a fresh visit", async ({
  page,
}) => {
  await openComputer(page);
  await page.getByTestId("link-show-code").click();
  await expect(page.getByTestId("computer-qr")).toBeVisible();
  await page.evaluate(() => {
    const host = window as unknown as {
      __releaseStop: () => void;
      __TAURI_INTERNALS__: {
        invoke: (name: string, args: unknown) => Promise<unknown>;
      };
    };
    const invoke = host.__TAURI_INTERNALS__.invoke;
    host.__TAURI_INTERNALS__.invoke = (name, args) =>
      name === "stop_linking"
        ? new Promise((resolve) => {
            host.__releaseStop = () => resolve(false);
          })
        : invoke(name, args);
  });
  await page.getByRole("button", { name: "Cancel pairing code" }).click();
  await page.locator("[data-dismiss-pending]").click();
  await expect(page.getByTestId("sidebar-action-link")).toBeFocused();
  await openLinkDialog(page);
  await page.evaluate(() =>
    (window as unknown as { __releaseStop: () => void }).__releaseStop(),
  );
  const notice = page.getByTestId("pairing-notice");
  await expect(notice).toContainText("may already be authorized");
  await expect(page.getByTestId("link-show-code")).toBeDisabled();
  await page.evaluate(() => (window as unknown as Probe).__consume!(true));
  await expect(notice).toContainText("Computer authorized");
  await expect(page.getByTestId("link-device-dialog")).toBeVisible();
  await expect(page.getByTestId("link-show-code")).toBeEnabled();
  await expect(page.getByTestId("computer-qr")).toHaveCount(0);
});

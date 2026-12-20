import {
  enterChat,
  openBobDm,
  revealComposerAttachments,
  revealComposerCamera,
  waitForChatShell,
} from "./helpers/session";
import { test, expect } from "./tauri-mock";

// Less frequent composer actions are available from an explicit tools control.
const BOB = "acc_bob_bbbb2222";
test.use({ viewport: { width: 1100, height: 760 } });

test("composer reveals secondary actions on demand", async ({ page }) => {
  await page.goto("/");
  await page.getByTestId("login-tab-signin").click();
  await page.getByTestId("login-username").fill("tester");
  await page.getByTestId("login-password").fill("password123");
  await page.getByTestId("login-submit").click();
  await waitForChatShell(page);
  await page.getByTestId(`conversation-row-${BOB}`).click();
  await expect(page.getByTestId("composer-input")).toBeVisible();
  await expect(page.getByTestId("composer-more-tools")).toHaveAttribute(
    "aria-expanded",
    "false",
  );
  await page.getByTestId("composer-more-tools").click();
  await expect(page.getByTestId("composer-more-tools")).toHaveAttribute(
    "aria-expanded",
    "true",
  );

  for (const id of [
    "composer-screenshot",
    "composer-camera-menu",
    "composer-attachments",
    "composer-emoji",
    "composer-voice",
    "composer-send",
  ]) {
    await expect(page.getByTestId(id)).toBeVisible();
  }

  // Secondary-toolbar controls remain above the input, including the attachment trigger.
  const inp = (await page.getByTestId("composer-input").boundingBox())!;
  for (const id of [
    "composer-screenshot",
    "composer-camera-menu",
    "composer-attachments",
    "composer-emoji",
  ]) {
    const b = (await page.getByTestId(id).boundingBox())!;
    expect(b.y + b.height).toBeLessThanOrEqual(inp.y + 2);
  }

  const mic = (await page.getByTestId("composer-voice").boundingBox())!;
  const send = (await page.getByTestId("composer-send").boundingBox())!;
  expect(mic.y).toBe(send.y);
  expect(mic.x + mic.width).toBeLessThanOrEqual(send.x);
  for (const [trigger, reveal, actions] of [
    [
      "composer-attachments",
      revealComposerAttachments,
      ["composer-attach", "composer-attach-directory"],
    ],
    [
      "composer-camera-menu",
      revealComposerCamera,
      ["composer-image", "composer-camera"],
    ],
  ] as const) {
    for (const id of actions)
      await expect(page.getByTestId(id)).not.toBeVisible();
    await reveal(page);
    for (const id of actions) await expect(page.getByTestId(id)).toBeVisible();
    if (trigger === "composer-attachments") {
      const settings = page.getByTestId("composer-transfer-settings");
      await expect(settings).toHaveText("Standard · Encrypted");
      await expect(settings).toHaveAttribute("aria-expanded", "false");
      await settings.click();
      const encrypted = page.getByTestId("composer-mode-encrypted");
      const standard = page.getByTestId("composer-mode-standard");
      const direct = page.getByTestId("composer-mode-direct");
      const rows = page.locator("label").filter({ has: standard.or(direct) });
      await expect(standard).toBeChecked();
      await expect(encrypted).toBeChecked();
      await page.getByTestId("composer-mode-plain").click();
      await expect(encrypted).not.toBeChecked();
      await expect(page.getByRole("alert")).toContainText("Public data only");
      await settings.click();
      await expect(settings).toHaveText("Standard · Unencrypted");
      await expect(page.getByRole("alert")).toContainText("Public data only");
      await settings.click();
      const expectFlatRows = async () => {
        await expect(rows).toHaveCount(2);
        for (const row of await rows.all()) {
          await expect(row).toHaveCSS("box-shadow", "none");
          await expect(row).toHaveCSS("outline-style", "none");
          await expect(row).toHaveCSS("border-width", "0px");
        }
      };
      await expectFlatRows();
      await rows.last().click();
      await expect(direct).toBeChecked();
      await expect(direct).toBeFocused();
      await expectFlatRows();
      await expect(page.getByTestId("composer-attach-directory")).toHaveCount(
        0,
      );
      await expect(page.getByTestId("direct-pick")).toBeEnabled();
      const options = page.locator(
        '[data-composer-popover] input[type="checkbox"]',
      );
      await expect(encrypted).toBeChecked();
      await expect(options).toBeHidden();
      await expect(options.last()).not.toBeChecked();
      await page.keyboard.press("ArrowUp");
      await expect(standard).toBeChecked();
      await expect(encrypted).toBeChecked();
      await expect(standard).toBeFocused();
      await expect(standard).toHaveCSS("outline-style", "solid");
      await page.keyboard.press("ArrowDown");
      await expect(direct).toBeChecked();
      await expect(direct).toBeFocused();
      await expect(direct).toHaveCSS("outline-style", "solid");
      await expectFlatRows();
    }
    await page.keyboard.press("Escape");
    await expect(page.getByTestId(trigger)).toHaveAttribute(
      "aria-expanded",
      "false",
    );
    await expect(page.getByTestId(trigger)).toBeFocused();
  }

  await page.getByTestId("composer-emoji").click();
  await page.getByTestId("composer-emoji-tab").focus();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("expression-picker")).toHaveCount(0);
  await expect(page.getByTestId("composer-emoji")).toBeFocused();

  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.keyboard.press("Enter");
  await expect(page.getByTestId("expression-picker")).toBeVisible();
  await expect(page.getByTestId("expression-picker")).toHaveCSS(
    "transform",
    // Browsers may serialize an identity transform as either value.
    /^(none|matrix\(1, 0, 0, 1, 0, 0\))$/,
  );
  await expect(page.getByTestId("expression-picker")).toHaveCSS("opacity", "1");
});

test("Enter confirms IME composition before it can send", async ({ page }) => {
  await page.goto("/");
  await page.getByTestId("login-tab-signin").click();
  await page.getByTestId("login-username").fill("tester");
  await page.getByTestId("login-password").fill("password123");
  await page.getByTestId("login-submit").click();
  await page.getByTestId(`conversation-row-${BOB}`).click();
  const input = page.getByTestId("composer-input");
  await input.fill("composing a message");
  await input.dispatchEvent("keydown", {
    key: "Enter",
    code: "Enter",
    bubbles: true,
    isComposing: true,
  });
  await expect(input).toHaveValue("composing a message");
  await expect(
    page.getByTestId("message-bubble").getByText("composing a message"),
  ).toHaveCount(0);

  // macOS WebKit can end composition before dispatching the confirming Enter.
  await input.dispatchEvent("compositionend", { data: "composing a message" });
  await input.dispatchEvent("keydown", {
    key: "Enter",
    code: "Enter",
    bubbles: true,
    isComposing: false,
    keyCode: 229,
  });
  await expect(input).toHaveValue("composing a message");
  await expect(
    page.getByTestId("message-bubble").getByText("composing a message"),
  ).toHaveCount(0);

  await input.press("Shift+Enter");
  await expect(input).toHaveValue("composing a message\n");
  await input.press("Enter");
  await expect(
    page.getByTestId("message-bubble").getByText("composing a message"),
  ).toBeVisible();
});

test("code blocks preserve literal content through compose and send", async ({
  page,
}) => {
  await page.goto("/");
  await page.getByTestId("login-tab-signin").click();
  await page.getByTestId("login-username").fill("tester");
  await page.getByTestId("login-password").fill("password123");
  await page.getByTestId("login-submit").click();
  await waitForChatShell(page);
  await page.getByTestId(`conversation-row-${BOB}`).click();
  const codeEntry = page.getByTestId("composer-code");
  await expect(codeEntry).toBeHidden();
  await page.getByTestId("composer-more-tools").click();
  await codeEntry.click();
  await expect(page.getByTestId("composer-code-exit")).toBeVisible();
  await expect(page.getByTestId("composer-more-tools")).toHaveAttribute(
    "aria-expanded",
    "false",
  );
  await page
    .getByLabel("Code language", { exact: true })
    .selectOption("typescript");
  const input = page.getByTestId("composer-input");
  const code = '  const html = "<b>@alice https://example.com</b>";\n\n```';
  await input.fill(code);
  await input.press("End");
  await input.press("Enter");
  await expect(input).toHaveValue(code + "\n");
  await expect(page.getByTestId("message-code-block")).toHaveCount(0);
  await page.getByTestId("composer-send").click();
  const card = page.getByTestId("message-code-block").last();
  await expect(card).toBeVisible();
  await expect(card.locator("code")).toHaveText(code + "\n", {
    useInnerText: false,
  });
  expect(await card.locator("code").textContent()).toBe(code + "\n");
  await expect(card.locator("a, b")).toHaveCount(0);
  await expect(card.getByTestId("code-copy")).toBeVisible();
  await expect(input).toHaveValue("");
});

test("unavailable direct route refresh keeps the attachment menu in place", async ({
  page,
}) => {
  await page.setViewportSize({ width: 960, height: 640 });
  await enterChat(page);
  await openBobDm(page);
  const refresh = await page.evaluateHandle(async (account) => {
    const path = "/src/store/chat.ts";
    const { useChat } = await import(/* @vite-ignore */ path);
    const api = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args?: { action?: { kind: string } },
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = api.invoke;
    let barrier: Promise<void> | undefined;
    let release: () => void;
    api.invoke = async (cmd, args) => {
      if (cmd !== "owner_direct_file" || args?.action?.kind !== "devices")
        return invoke(cmd, args);
      await barrier;
      return [];
    };
    return {
      changeAddress() {
        barrier = new Promise<void>((resolve) => {
          release = resolve;
        });
        useChat.setState({
          peers: useChat
            .getState()
            .peers.map((p: import("../src/lib/types").PeerInfo) =>
              p.account_id === account
                ? { ...p, addr: "192.168.1.20:47101" }
                : p,
            ),
        });
      },
      finish() {
        release();
      },
    };
  }, BOB);
  await revealComposerAttachments(page);
  const menu = page.locator('[data-composer-popover][role="dialog"]');
  const settings = page.getByTestId("composer-transfer-settings");
  await expect(settings).toHaveText("Standard · Encrypted");
  await settings.click();
  const modes = menu
    .locator("fieldset")
    .filter({ has: page.getByTestId("composer-mode-direct") });
  const info = menu.getByRole("tooltip");
  await expect(info).toBeHidden();
  await page.getByTestId("composer-direct-info").focus();
  await expect(info).toHaveText("Direct connection unavailable.");
  await expect(info).toBeVisible();
  await expect
    .poll(() => menu.evaluate((el) => el.getAnimations().length))
    .toBe(0);
  const before = await menu.boundingBox();
  await refresh.evaluate((control) => control.changeAddress());
  await expect(modes).toHaveAttribute("aria-busy", "true");
  expect(await menu.boundingBox()).toEqual(before);
  await expect(info).toBeVisible();
  await expect(page.getByTestId("composer-attach")).toBeEnabled();
  await refresh.evaluate((control) => control.finish());
  await expect(modes).toHaveAttribute("aria-busy", "false");
  await expect(page.getByTestId("composer-mode-direct")).toBeDisabled();
  expect(await menu.boundingBox()).toEqual(before);
});

import {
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
      const encrypted = page.getByTestId("composer-mode-encrypted");
      const plain = page.getByTestId("composer-mode-plain");
      const rows = page.locator("label").filter({ has: encrypted.or(plain) });
      await expect(encrypted).toBeChecked();
      await expect(rows.first()).toContainText("Recommended");
      await expect(rows.last()).toContainText("May be faster");
      await expect(rows.last()).toContainText("Public data only");
      await expect(rows.last().getByText("May be faster")).toHaveAttribute(
        "title",
        /loopback.+16 MiB.+64 MiB.+vary/,
      );
      await expect(rows.last().locator("svg.lucide-zap")).toBeVisible();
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
      await expect(plain).toBeChecked();
      await expectFlatRows();
      const direct = page.getByTestId("composer-mode-direct");
      await expect(direct).toBeEnabled();
      await page.keyboard.press("ArrowDown");
      await expect(direct).toBeChecked();
      await expect(direct).toBeFocused();
      await expect(direct).toHaveCSS("outline-style", "solid");
      await expect(direct.locator("..")).toHaveCSS("outline-style", "none");
      await expect(page.getByTestId("composer-attach-directory")).toHaveCount(
        0,
      );
      await plain.click();
      await direct.click();
      await expect(direct).toBeChecked();
      await page.keyboard.press("ArrowUp");
      await expect(plain).toBeChecked();
      await page.keyboard.press("ArrowUp");
      await expect(encrypted).toBeChecked();
      await expect(encrypted).toBeFocused();
      await expect(encrypted).toHaveCSS("outline-style", "solid");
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

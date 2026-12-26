import {
  BOB,
  enterChat,
  CHANNEL,
  waitForChatShell,
  revealComposerAttachments,
} from "./helpers/session";
import { selectSettingsCategory } from "./helpers/settings";
import { openSidebarMenuAction } from "./helpers/sidebar-actions";
import { test, expect } from "./tauri-mock";
import type { Page } from "@playwright/test";

async function enterBobDm(page: Page) {
  await page.goto("/");
  await page.getByTestId("login-tab-signin").click();
  await page.getByTestId("login-username").fill("tester");
  await page.getByTestId("login-password").fill("password123");
  await page.getByTestId("login-submit").click();
  await waitForChatShell(page);
  await page.getByTestId(`conversation-row-${BOB.account}`).click();
  await expect(
    page.getByRole("log").getByText("hey, welcome to the mesh"),
  ).toBeVisible();
}

test.use({ viewport: { width: 1100, height: 800 } });

test("group chat stays usable when recall verification fails", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    (
      window as unknown as { __mockFailNext: (command: string) => void }
    ).__mockFailNext("recall_policy");
  });
  await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
  await page.getByTestId("conversation-more").click();
  await page
    .getByRole("button", { name: "Unlimited recall", exact: true })
    .click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toContainText("verify recall rules");
  await expect(page.getByTestId("recall-mode-banner")).toHaveCount(0);
  await page.keyboard.press("Escape");
  await page.getByTestId("composer-input").fill("ordinary group message");
  await page.getByTestId("composer-send").click();
  await expect(
    page
      .getByTestId("message-bubble")
      .filter({ hasText: "ordinary group message" }),
  ).toBeVisible();
});

for (const [kind, id] of [
  ["private", BOB.account],
  ["group", CHANNEL.id],
]) {
  test(`${kind} chat keeps the enabled reminder and sends through a failed refresh`, async ({
    page,
  }) => {
    await enterChat(page);
    await page.evaluate((channelId) => {
      const host = window as unknown as {
        __TAURI_INTERNALS__: {
          invoke(
            command: string,
            args?: Record<string, unknown>,
          ): Promise<unknown>;
        };
        __mockEmit(event: string, payload: unknown): void;
        refreshRecall(): Promise<void>;
      };
      const invoke = host.__TAURI_INTERNALS__.invoke.bind(
        host.__TAURI_INTERNALS__,
      );
      let fail = false;
      host.__TAURI_INTERNALS__.invoke = async (command, args) => {
        if (command !== "recall_policy") return invoke(command, args);
        if (fail) throw new Error("verification unavailable");
        return { ...((await invoke(command, args)) as object), enabled: true };
      };
      host.refreshRecall = async () => {
        const identity = (await invoke("owner_node_identity", {
          owner: "u_self",
        })) as object;
        fail = true;
        host.__mockEmit("channel-changed", {
          ...identity,
          channel_id: channelId,
        });
      };
    }, CHANNEL.id);
    await page.getByTestId(`conversation-row-${id}`).click();
    const reminder = page.getByTestId("recall-mode-banner");
    await expect(reminder).toContainText("Unlimited recall is on");
    const input = page.getByTestId("composer-input");
    await input.fill("continue chatting");
    await page.evaluate(() =>
      (window as unknown as { refreshRecall(): Promise<void> }).refreshRecall(),
    );
    await expect(input).toBeFocused();
    await input.press("Enter");
    await expect(
      page
        .getByTestId("message-bubble")
        .filter({ hasText: "continue chatting" }),
    ).toBeVisible();
    await expect(reminder).toContainText("Unlimited recall is on");
    await reminder.click();
    await expect(page.getByRole("dialog")).toContainText("verify recall rules");
  });
}

test("recall a freshly-sent message → it becomes a placeholder", async ({
  page,
}) => {
  await enterBobDm(page);
  // Send a fresh message (recall-eligible because it's "now").
  await page.getByTestId("composer-input").fill("oops typo");
  await page.getByTestId("composer-send").click();
  const bubble = page.getByRole("log").getByText("oops typo");
  await expect(bubble).toBeVisible();

  // Recall it via the context menu.
  await bubble.click({ button: "right" });
  await expect(page.getByTestId("message-context-menu")).toBeVisible();
  await page.getByTestId("msg-recall").click();

  await page.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(bubble).toBeVisible();
  await expect(
    bubble.locator("xpath=ancestor::*[@data-message-id][1]"),
  ).toBeFocused();
  await bubble.click({ button: "right" });
  await page.getByTestId("msg-recall").click();
  await page.getByTestId("recall-message-confirm").click();

  // The content is gone, replaced by a local recall notice.
  await expect(page.getByRole("log").getByText("oops typo")).toHaveCount(0);
  await expect(page.getByTestId("message-recalled")).toBeVisible();
  await expect(
    page.getByText("Recall requested. Others may still see the message."),
  ).toBeVisible();
  await page.getByTestId("message-recalled").click({ button: "right" });
  await expect(page.getByTestId("msg-delete")).toHaveText(
    "Delete on this device",
  );
  await page.keyboard.press("Escape");

  // "Re-edit" drops the original text back into the composer (WeChat behaviour).
  await page.getByTestId("msg-reedit").click();
  await expect(page.getByTestId("composer-input")).toHaveValue("oops typo");
});

test("delete a message removes it locally", async ({ page }) => {
  await enterBobDm(page);
  await page.getByTestId("composer-input").fill("delete me");
  await page.getByTestId("composer-send").click();
  const bubble = page.getByRole("log").getByText("delete me");
  await expect(bubble).toBeVisible();

  await bubble.click({ button: "right" });
  await page.getByTestId("msg-delete").click();
  await expect(page.getByTestId("delete-message-dialog")).toBeVisible();
  await expect(
    page.getByText("This removes the message from this device only.", {
      exact: false,
    }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(bubble).toBeVisible();
  await bubble.click({ button: "right" });
  await page.getByTestId("msg-delete").click();
  await page.getByTestId("delete-message-confirm").click();
  await expect(page.getByRole("log").getByText("delete me")).toHaveCount(0);
});

test("a seeded (old) message offers delete but not recall", async ({
  page,
}) => {
  await enterBobDm(page);
  // My seeded reply is older than the 2-minute window → no recall, but delete is allowed.
  await page
    .getByRole("log")
    .getByText("thanks! glad to be here")
    .click({ button: "right" });
  await expect(page.getByTestId("message-context-menu")).toBeVisible();
  await expect(page.getByTestId("msg-delete")).toBeVisible();
  await expect(page.getByTestId("msg-recall")).toHaveCount(0);
});

test("clear chat history (from the history dialog) empties the conversation", async ({
  page,
}) => {
  await enterBobDm(page);
  // Clear lives inside the conversation-history dialog, not directly in the header.
  await page.getByTestId("conversation-history-trigger").click();
  await expect(page.getByTestId("conversation-history-dialog")).toBeVisible();
  await page.getByTestId("clear-history").click();
  await expect(page.getByTestId("clear-history-dialog")).toBeVisible();
  await page.evaluate(() => {
    const win = window as unknown as { __mockFailNext: (cmd: string) => void };
    win.__mockFailNext("clear_conversation");
  });
  const confirm = page.getByTestId("clear-history-confirm");
  await confirm.click();
  await expect(
    page.getByTestId("clear-history-dialog").getByRole("alert"),
  ).toBeVisible();
  await expect(confirm).toBeEnabled();
  await page.evaluate(() => {
    (
      window as unknown as { __mockDeferNext: (command: string) => void }
    ).__mockDeferNext("clear_conversation");
  });
  await confirm.click();
  const dialog = page.getByTestId("clear-history-dialog");
  await expect(confirm).toBeDisabled();
  await expect(dialog.getByRole("button", { name: "Cancel" })).toBeDisabled();
  await expect(dialog.getByRole("button", { name: "Close" })).toBeDisabled();
  await page.keyboard.press("Escape");
  await page.mouse.click(3, 3);
  await expect(dialog).toBeVisible();
  await page.evaluate(() =>
    (
      window as unknown as { __mockReleaseDeferred: () => void }
    ).__mockReleaseDeferred(),
  );
  await expect(dialog).toBeHidden();
  // The history dialog closes and the seeded messages are gone.
  await expect(
    page.getByRole("log").getByText("hey, welcome to the mesh"),
  ).toHaveCount(0);
  await expect(page.getByTestId("message-bubble")).toHaveCount(0);
});

test("retention setting persists", async ({ page }) => {
  await enterBobDm(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "history");
  const sel = page.getByTestId("settings-retention-select");
  await expect(sel).toBeVisible();
  await sel.selectOption("30");
  await page.getByRole("button", { name: "Create a backup first" }).click();
  const backup = page.getByRole("dialog", { name: "Create encrypted backup" });
  await expect(backup).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(backup).toBeHidden();
  await page
    .getByRole("button", { name: "Delete older history", exact: true })
    .click();
  await expect(sel).toHaveValue("30");
});

for (const [recipient, plain] of [
  ["acc_bob_bbbb2222", false],
  ["acc_bob_bbbb2222", true],
  ["chan_team_dddd4444", true],
  ["acc_self_aaaa1111", false],
] as const) {
  test(`recall a new attachment for ${recipient}, plaintext=${plain}`, async ({
    page,
  }) => {
    await enterBobDm(page);
    if (recipient !== BOB.account)
      await page.getByTestId(`conversation-row-${recipient}`).click();
    await page.evaluate(() => {
      const bridge = (
        window as unknown as {
          __TAURI_INTERNALS__: {
            invoke: (
              cmd: string,
              args: Record<string, unknown>,
            ) => Promise<unknown>;
          };
        }
      ).__TAURI_INTERNALS__;
      const invoke = bridge.invoke;
      bridge.invoke = (cmd, args) =>
        cmd === "plugin:dialog|open"
          ? Promise.resolve("/tmp/recall-test.bin")
          : invoke(cmd, args);
    });
    await revealComposerAttachments(page);
    if (plain) {
      await page.getByTestId("composer-transfer-settings").click();
      await page.getByTestId("composer-mode-plain").click();
    }
    await page.getByTestId("composer-attach").click();
    const file = page
      .getByRole("log")
      .getByText("recall-test.bin", { exact: true });
    await expect(file).toBeVisible();
    await file.click({ button: "right" });
    await page.getByTestId("msg-recall").click({ timeout: 4000 });
    await page.getByTestId("recall-message-confirm").click();
    await expect(file).toHaveCount(0);
    await expect(page.getByTestId("message-recalled")).toBeVisible();
  });
}

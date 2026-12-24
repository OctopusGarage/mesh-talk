import { test, expect } from "./tauri-mock";
import { enterChat } from "./helpers/session";

test("replaces reaction pages and removes an owned reaction outside the inline prefix", async ({
  page,
}) => {
  await enterChat(page, "reaction-pages", "/?data=reactions-paged");
  await page.getByTestId("conversation-row-acc_bob_bbbb2222").click();
  await expect(page.getByTestId("reaction-chip")).toHaveCount(128);
  await expect(
    page.getByRole("button", { name: "More reactions", exact: true }),
  ).toHaveCount(0);
  await page
    .getByTestId("message-bubble")
    .filter({ hasText: "hey, welcome to the mesh" })
    .locator("[data-context-menu]")
    .click({ button: "right" });
  await page.getByTestId("msg-more-reactions").click();
  const dialog = page.getByTestId("reaction-summary-dialog");
  await expect(
    dialog.getByRole("button", { name: /Add reaction-/ }),
  ).toHaveCount(128);
  await page.evaluate(() => {
    const ipc = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = ipc.invoke;
    ipc.invoke = (cmd, args) => {
      if (cmd === "owner_reaction_summaries" && args?.cursor === "mock:128") {
        ipc.invoke = invoke;
        return Promise.reject(new Error("Page temporarily unavailable"));
      }
      return invoke.call(ipc, cmd, args);
    };
  });
  await dialog.getByRole("button", { name: "Next page", exact: true }).click();
  await expect(dialog.getByRole("alert")).toContainText(
    "Page temporarily unavailable",
  );
  await expect(
    dialog.getByRole("button", { name: "Start over" }),
  ).toBeEnabled();
  await dialog.getByRole("button", { name: "Retry", exact: true }).click();
  await expect(
    dialog.getByRole("button", { name: /Add reaction-/ }),
  ).toHaveCount(71);
  await expect(
    dialog.getByRole("button", {
      name: "Remove your reaction-199 reaction",
      exact: true,
    }),
  ).toBeVisible();
  await expect(
    dialog.getByRole("button", {
      name: "Add reaction-000 reaction",
      exact: true,
    }),
  ).toHaveCount(0);
  await dialog
    .getByRole("button", {
      name: "Remove your reaction-199 reaction",
      exact: true,
    })
    .click();
  await expect(
    dialog.getByRole("button", { name: "Next page", exact: true }),
  ).toBeVisible();
  await dialog.getByRole("button", { name: "Next page", exact: true }).click();
  await expect(
    dialog.getByRole("button", {
      name: "Add reaction-199 reaction",
      exact: true,
    }),
  ).toBeVisible();
  await expect(
    dialog.getByRole("button", {
      name: "Remove your reaction-199 reaction",
      exact: true,
    }),
  ).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
});

test("exact search context permits reaction inspection and paging without mutation", async ({
  page,
}) => {
  await enterChat(page, "reaction-context", "/?data=reactions-paged");
  await page.getByTestId("conversation-row-acc_bob_bbbb2222").click();
  await expect(page.getByTestId("composer-input")).toBeEditable();
  await expect(page.getByTestId("reaction-chip")).toHaveCount(128);

  await page.getByTestId("sidebar-action-search").click();
  await page.getByTestId("search-input").fill("welcome");
  await expect(page.getByTestId("search-result")).toHaveCount(1);
  await page.getByTestId("search-result").click();
  await expect(page.getByTestId("search-dialog")).toBeHidden();
  const bubble = page
    .getByTestId("message-bubble")
    .filter({ hasText: "hey, welcome to the mesh" });
  // This is a read-only exact context within an otherwise writable chat.
  const inline = bubble.getByTestId("reaction-chip").first();
  await expect(inline).toBeDisabled();
  await expect(inline).toHaveAccessibleName(/reaction-.*you haven’t reacted/);
  await bubble.locator("[data-context-menu]").click({ button: "right" });
  await expect(page.getByTestId("msg-react")).toHaveAttribute(
    "data-disabled",
    "",
  );
  await expect(page.getByTestId("msg-more-reactions")).not.toHaveAttribute(
    "data-disabled",
  );
  await page.getByTestId("msg-more-reactions").click();
  const dialog = page.getByTestId("reaction-summary-dialog");
  const additions = dialog.getByRole("button", {
    name: /reaction-.*you haven’t reacted/,
  });
  await expect(additions).toHaveCount(128);
  const next = dialog.getByRole("button", { name: "Next page", exact: true });
  await expect(next).toBeEnabled();
  await expect(additions.first()).toBeDisabled();
  await next.click();
  await expect(additions).toHaveCount(71);
  const start = dialog.getByRole("button", { name: "Start over", exact: true });
  await expect(start).toBeEnabled();
  await expect(additions.first()).toBeDisabled();
  await expect(
    dialog.getByRole("button", {
      name: "reaction-199 · 2, including you",
      exact: true,
    }),
  ).toBeDisabled();
  await start.click();
  await expect(additions).toHaveCount(128);
  await expect(next).toBeEnabled();
  await expect(additions.first()).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();

  await page
    .getByRole("button", { name: "Jump to latest messages", exact: true })
    .first()
    .click();
  await bubble.locator("[data-context-menu]").click({ button: "right" });
  await expect(page.getByTestId("msg-react")).not.toHaveAttribute(
    "data-disabled",
  );
  await page.keyboard.press("Escape");
});

test("group counts open without changing participation or listing names", async ({
  page,
}) => {
  await enterChat(page, "reaction-counts", "/?data=reactions-paged");
  await page.getByTestId("conversation-row-chan_team_dddd4444").click();
  const count = page.getByTestId("reaction-count");
  await expect(count).toHaveAccessibleName("👍 · 3, including you");
  await count.focus();
  await page.keyboard.press("Enter");
  const dialog = page.getByTestId("reaction-summary-dialog");
  const mine = dialog.getByRole("button", { name: "Remove your 👍 reaction" });
  await expect(mine).toHaveAttribute("aria-pressed", "true");
  await expect(mine).toHaveAccessibleDescription("3");
  await expect(dialog).not.toContainText(/bob|carol|device_|acc_/i);
  await page.keyboard.press("Escape");
  await expect(dialog).toBeHidden();
  await expect(count).toBeFocused();
  await expect(count).toHaveText("3");
  await count.click();
  await mine.click();
  const add = dialog.getByRole("button", { name: "Add 👍 reaction" });
  await expect(add).toHaveAttribute("aria-pressed", "false");
  await expect(add).toHaveAccessibleDescription("2");
  await page.keyboard.press("Escape");
  await expect(count).toHaveAccessibleName("👍 · 2, you haven’t reacted");
  await page.getByTestId("conversation-row-acc_bob_bbbb2222").click();
  await expect(page.getByTestId("reaction-count").first()).toHaveText("1");
  await expect(dialog).toBeHidden();
});

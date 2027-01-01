import { selectSettingsCategory } from "./helpers/settings";
import { test, expect } from "./helpers/portable-evidence";
import { enterChat, openBobDm, BOB } from "./helpers/session";
import { openSidebarMenuAction } from "./helpers/sidebar-actions";

// Successful portable scenarios retain evidence in the full Chromium run.
test.use({ trace: "on" });

test("incoming folder waits for approval and can be declined or received", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate(({ account, device }) => {
    const win = window as unknown as Window & {
      __approved: boolean;
      __declined: boolean;
      __ready: boolean;
      __mockEmit: (name: string, payload: unknown) => void;
      __TAURI_INTERNALS__: {
        invoke: (
          cmd: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };
    win.__approved = false;
    win.__declined = false;
    win.__ready = false;
    const original = win.__TAURI_INTERNALS__.invoke;
    win.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
      if (cmd === "file_statuses")
        return (args.fileConvs as string[]).map((file_conv) => ({
          file_conv,
          done: win.__ready ? 2 : 0,
          total: 2,
          ready: win.__ready,
          consent: win.__declined
            ? "declined"
            : win.__approved
              ? "accepted"
              : "pending",
        }));
      if (cmd === "decide_attachment") {
        win.__approved = Boolean(args.accept);
        win.__declined = !win.__approved;
        return null;
      }
      const result = await original(cmd, args);
      if (cmd === "owner_account_history" && args.account === account)
        return [
          ...(result as unknown[]),
          {
            id: "folder-offer",
            from_me: false,
            who: device,
            text: "",
            wall_clock: Date.now(),
            reply_to: null,
            file: {
              file_conv: "fc_offer_folder",
              name: "archive.tar",
              size: 4096,
              mime: "application/x-mesh-talk-directory-tar",
              media: false,
            },
          },
        ];
      return result;
    };
    win.__mockEmit("file-received", {
      conv: account,
      from: device,
      name: "archive.tar",
      size: 4096,
      mime: "application/x-mesh-talk-directory-tar",
      file_conv: "fc_offer_folder",
      media: false,
    });
  }, BOB);
  const bubble = page
    .getByTestId("message-bubble")
    .filter({ hasText: "archive" });
  await expect(
    bubble.getByText("Waiting for your approval to receive this attachment."),
  ).toBeVisible();
  await expect(bubble.getByRole("button", { name: "Loading" })).toBeDisabled();
  await bubble.getByRole("button", { name: "Decline" }).click();
  await expect(bubble.getByText("You declined this attachment.")).toBeVisible();
  await page.getByTestId("sidebar-action-files").click();
  const tray = page.getByTestId("files-tray");
  await expect(tray.getByText("You declined this attachment.")).toBeVisible();
  await expect(
    tray.getByRole("button", { name: "Loading…", exact: true }),
  ).toHaveCount(0);
  await expect(
    tray.getByRole("button", { name: "Save", exact: true }),
  ).toHaveCount(0);
  await tray.getByRole("button", { name: "Receive" }).click();
  await expect(
    tray.getByText("Waiting for your approval to receive this attachment."),
  ).toHaveCount(0);
  await expect(
    tray.getByRole("button", { name: "Loading…", exact: true }),
  ).toBeDisabled();
  await page.evaluate(async () => {
    const host = window as unknown as {
      __ready: boolean;
      __TAURI_INTERNALS__: {
        invoke(cmd: string, args: Record<string, unknown>): Promise<unknown>;
      };
      __mockEmit(event: string, payload: unknown): void;
    };
    host.__ready = true;
    // Completed host-side receive work publishes its scoped files change.
    const identity = await host.__TAURI_INTERNALS__.invoke(
      "owner_node_identity",
      { owner: "u_self" },
    );
    host.__mockEmit("node-state-changed", {
      ...(identity as Record<string, unknown>),
      kind: "files",
    });
  });
  await expect(
    tray.getByRole("button", { name: "Reveal", exact: true }),
  ).toBeVisible();
});

test("global and per-contact automatic receive controls persist their selection", async ({
  page,
}) => {
  await enterChat(page);
  await openSidebarMenuAction(page, "sidebar-nav-settings");
  await selectSettingsCategory(page, "files");
  const global = page.getByTestId("global-attachment-receive");
  await expect(global).toHaveValue("ask");
  await global.selectOption("auto");
  await expect(global).toHaveValue("auto");
  const limit = page.getByTestId("attachment-auto-limit");
  await expect(limit).toHaveValue("all");
  await limit.click();
  await page
    .getByRole("menuitemradio", { name: "50 MiB", exact: true })
    .click();
  await expect(limit).toHaveValue("50");
  await page.keyboard.press("Escape");
  await openBobDm(page);
  await page.getByTestId("conversation-more").click();
  await page.getByTestId("contact-settings-trigger").click();
  const contact = page.getByTestId("contact-attachment-receive");
  await expect(contact).toHaveValue("inherit");
  await contact.selectOption("ask");
  await expect(contact).toHaveValue("ask");
  await page.getByTestId("contact-settings-trigger").click();
  await page.getByTestId("contact-settings-trigger").click();
  await expect(contact).toHaveValue("ask");
});

test("group reception is independent of private chats and supports keyboard selection", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId("conversation-row-chan_team_dddd4444").click();
  await page.getByTestId("conversation-more").click();
  await expect(page.getByTestId("contact-settings-trigger")).toHaveCount(0);
  const trigger = page.getByTestId("group-settings-receive-trigger");
  await trigger.click();
  const group = page.getByTestId("group-attachment-receive");
  await expect(group).toHaveValue("inherit");
  await group.click();
  await expect(
    page.getByRole("menuitemradio", { checked: true }),
  ).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(
    page.getByRole("menuitemradio", {
      name: "Ask before receiving",
      exact: true,
      checked: false,
    }),
  ).toBeFocused();
  await expect(group).toHaveValue("inherit");
  await page.keyboard.press("Enter");
  await expect(group).toHaveValue("ask");
  await trigger.click();
  await trigger.click();
  await expect(group).toHaveValue("ask");
  await group.selectOption("inherit");
  await expect(group).toHaveValue("inherit");
});

test("manual video policy keeps pending videos accessible in Received files", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate(({ account, device }) => {
    const win = window as unknown as Window & {
      __mockEmit: (name: string, payload: unknown) => void;
      __TAURI_INTERNALS__: {
        invoke: (
          cmd: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };
    const original = win.__TAURI_INTERNALS__.invoke;
    win.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
      if (cmd === "file_statuses")
        return (args.fileConvs as string[]).map((file_conv) => ({
          file_conv,
          done: 0,
          total: 3,
          ready: false,
          consent: "pending",
        }));
      const result = await original(cmd, args);
      if (cmd === "owner_account_history" && args.account === account)
        return [
          ...(result as unknown[]),
          {
            id: "video-offer",
            from_me: false,
            who: device,
            text: "",
            wall_clock: Date.now(),
            reply_to: null,
            file: {
              file_conv: "fc_offer_video",
              name: "clip.mp4",
              size: 10485760,
              mime: "video/mp4",
              media: true,
            },
          },
        ];
      return result;
    };
    win.__mockEmit("file-received", {
      conv: account,
      from: device,
      name: "clip.mp4",
      size: 10485760,
      mime: "video/mp4",
      file_conv: "fc_offer_video",
      media: true,
    });
  }, BOB);
  const bubble = page
    .getByTestId("message-bubble")
    .filter({ hasText: "clip.mp4" });
  await expect(bubble.getByRole("button", { name: "Receive" })).toBeVisible();
  await expect(bubble.getByRole("button", { name: "Save" })).toBeDisabled();
  await page.getByTestId("sidebar-action-files").click();
  await expect(
    page.getByTestId("files-tray").getByText("clip.mp4"),
  ).toBeVisible();
});

test("an expired previously ready attachment becomes unavailable", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(({ account, device }) => {
    const win = window as unknown as {
      __expired: boolean;
      __TAURI_INTERNALS__: {
        invoke: (
          cmd: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };
    win.__expired = false;
    const original = win.__TAURI_INTERNALS__.invoke;
    win.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
      if (cmd === "file_statuses")
        return (args.fileConvs as string[]).map((file_conv) => ({
          file_conv,
          ready: !win.__expired,
          done: win.__expired ? 0 : 1,
          total: win.__expired ? 0 : 1,
        }));
      const result = await original(cmd, args);
      if (cmd === "owner_account_history" && args.account === account)
        return [
          ...(result as unknown[]),
          {
            id: "expired-file",
            from_me: false,
            who: device,
            text: "",
            wall_clock: Date.now(),
            file: {
              file_conv: "fc_expiring",
              name: "expires.pdf",
              size: 42,
              mime: "application/pdf",
              media: false,
            },
          },
        ];
      return result;
    };
  }, BOB);
  await openBobDm(page);
  const bubble = page
    .getByTestId("message-bubble")
    .filter({ hasText: "expires.pdf" });
  await expect(
    bubble.getByRole("button", { name: "Save", exact: true }),
  ).toBeEnabled();
  await page.evaluate(async () => {
    const host = window as unknown as {
      __expired: boolean;
      __TAURI_INTERNALS__: {
        invoke(cmd: string, args: Record<string, unknown>): Promise<unknown>;
      };
      __mockEmit(event: string, payload: unknown): void;
    };
    host.__expired = true;
    // This fixture changes host availability, not a message's known deadline.
    // Publish the same scoped invalidation as a real host-side file change.
    const identity = await host.__TAURI_INTERNALS__.invoke(
      "owner_node_identity",
      { owner: "u_self" },
    );
    host.__mockEmit("node-state-changed", {
      ...(identity as Record<string, unknown>),
      kind: "files",
    });
  });
  await expect(
    bubble.getByRole("button", { name: "Save", exact: true }),
  ).toBeDisabled();
  await expect(bubble.getByRole("status")).toContainText(/unavailable/i);
});

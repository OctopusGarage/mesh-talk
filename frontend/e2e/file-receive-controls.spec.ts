import { test, expect } from "./tauri-mock";
import { enterChat, openBobDm, BOB } from "./helpers/session";

test("an incomplete attachment shows progress and cannot be saved from chat or tray", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate(({ account, device }) => {
    const win = window as unknown as Window & {
      __transferReady: boolean;
      __transferSaves: number;
      __mockEmit: (name: string, payload: unknown) => void;
      __TAURI_INTERNALS__: {
        invoke: (
          cmd: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };
    let consent = "accepted";
    win.__transferReady = false;
    win.__transferSaves = 0;
    const original = win.__TAURI_INTERNALS__.invoke;
    win.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
      if (cmd === "decide_attachment") {
        consent = args.accept ? "accepted" : "declined";
        return null;
      }
      if (cmd === "file_statuses") {
        return (args.fileConvs as string[]).map((file_conv) => ({
          file_conv,
          done: win.__transferReady ? 4 : 2,
          consent,
          receive_space_shortfall: document.body.dataset.lowSpace
            ? 1048577
            : undefined,
          total: 4,
          ready: win.__transferReady,
          transfer_mode: "plainTcp",
          short_custody_deadline_ms: Date.now() - 60_000,
          short_custody_elapsed: true,
        }));
      }
      if (cmd === "save_file" || cmd === "save_file_to_dir")
        win.__transferSaves++;
      const result = await original(cmd, args);
      if (cmd === "owner_account_history" && args.account === account)
        return [
          ...(result as unknown[]),
          {
            id: "received-attachment",
            from_me: false,
            who: device,
            text: "",
            wall_clock: Date.now(),
            reply_to: null,
            file: {
              file_conv: "fc_incomplete_attachment",
              transfer_mode: "plainTcp",
              name: "report.pdf",
              size: 70_000_000,
              mime: "application/pdf",
              media: false,
            },
          },
        ];
      return result;
    };
    win.__mockEmit("file-received", {
      conv: account,
      from: device,
      name: "report.pdf",
      size: 70_000_000,
      mime: "application/pdf",
      file_conv: "fc_incomplete_attachment",
      media: false,
    });
  }, BOB);
  const bubble = page
    .getByTestId("message-bubble")
    .filter({ hasText: "report.pdf" });
  await expect(bubble.getByRole("progressbar")).toHaveAttribute(
    "aria-valuenow",
    "50",
  );
  await expect(bubble.getByRole("button", { name: "Loading…" })).toBeDisabled();
  const details = bubble.getByLabel("Transfer details · Unencrypted transfer");
  await expect(details).toBeVisible();
  await expect(bubble.getByTestId("file-transfer-mode")).toBeHidden();
  await expect(bubble.getByTestId("file-custody-deadline")).toBeHidden();
  await details.click();
  await expect(bubble.getByTestId("file-custody-deadline")).toBeVisible();
  await expect(bubble.getByTestId("file-transfer-mode")).toHaveText(
    "Unencrypted transfer",
  );
  await expect(bubble.getByTestId("file-custody-deadline")).toContainText(
    "still supply the file",
  );

  await details.press("Enter");
  await expect(bubble.getByTestId("file-custody-deadline")).toBeHidden();

  const setLowSpace = (low: boolean) =>
    page.evaluate(async (low) => {
      const host = window as unknown as {
        __transferReady: boolean;
        __TAURI_INTERNALS__: {
          invoke(cmd: string, args: Record<string, unknown>): Promise<unknown>;
        };
        __mockEmit(event: string, payload: unknown): void;
      };
      if (low) document.body.dataset.lowSpace = "yes";
      else delete document.body.dataset.lowSpace;

      const identity = await host.__TAURI_INTERNALS__.invoke(
        "owner_node_identity",
        { owner: "u_self" },
      );
      host.__mockEmit("node-state-changed", {
        ...(identity as Record<string, unknown>),
        kind: "files",
      });
    }, low);
  await setLowSpace(true);
  const warning = bubble.getByTestId("receive-space");
  await expect(warning).toContainText("50%");
  await expect(warning).toContainText("2 MiB");
  await expect(bubble.getByRole("progressbar")).toHaveCount(0);
  await setLowSpace(false);
  await expect(bubble.getByRole("progressbar")).toHaveAttribute(
    "aria-valuenow",
    "50",
  );
  await expect(warning).toHaveCount(0);

  await page.getByTestId("conversation-history-trigger").click();
  const history = page.getByTestId("conversation-history-dialog");
  await history.getByRole("tab", { name: /Files/ }).click();
  const historyFile = history
    .getByTestId("history-file-item")
    .filter({ hasText: "report.pdf" });
  await expect(historyFile.getByTestId("file-custody-deadline")).toBeVisible();
  await expect(historyFile.getByTestId("file-transfer-mode")).toHaveText(
    "Unencrypted transfer",
  );
  await expect(historyFile.getByRole("progressbar")).toHaveAttribute(
    "aria-valuenow",
    "50",
  );
  await expect(
    historyFile.getByRole("button", { name: "Save" }),
  ).toBeDisabled();
  await page.keyboard.press("Escape");

  await page.getByTestId("sidebar-action-files").click();
  const tray = page.getByTestId("files-tray");
  await expect(tray.getByTestId("file-custody-deadline")).toBeVisible();
  await expect(tray.getByTestId("file-transfer-mode")).toHaveText(
    "Unencrypted transfer",
  );
  await expect(tray.getByRole("progressbar")).toHaveAttribute(
    "aria-valuenow",
    "50",
  );
  await expect(
    tray.getByRole("button", { name: "Loading…", exact: true }),
  ).toBeDisabled();
  await expect(tray.getByRole("button", { name: "Save as…" })).toHaveCount(0);
  await tray.getByRole("button", { name: "Stop receiving" }).click();
  await expect(tray.getByText("You declined this attachment.")).toBeVisible();
  await tray.getByRole("button", { name: "Receive", exact: true }).click();
  await expect(tray.getByRole("progressbar")).toHaveAttribute(
    "aria-valuenow",
    "50",
  );
  expect(
    await page.evaluate(
      () => (window as unknown as { __transferSaves: number }).__transferSaves,
    ),
  ).toBe(0);

  await page.evaluate(async () => {
    const host = window as unknown as {
      __transferReady: boolean;
      __TAURI_INTERNALS__: {
        invoke(cmd: string, args: Record<string, unknown>): Promise<unknown>;
      };
      __mockEmit(event: string, payload: unknown): void;
    };
    host.__transferReady = true;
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
  await expect(tray.getByRole("button", { name: "Reveal" })).toBeVisible();
  await expect(bubble.getByRole("progressbar")).toHaveCount(0);
  await expect(bubble.getByTestId("file-custody-deadline")).toHaveCount(0);
  await expect(bubble.getByTestId("file-transfer-mode")).toHaveText(
    "Unencrypted transfer",
  );

  await expect(tray.getByRole("button", { name: "Reveal" })).toBeVisible();
  expect(
    await page.evaluate(
      () => (window as unknown as { __transferSaves: number }).__transferSaves,
    ),
  ).toBe(1);
  await page.keyboard.press("Escape");
  await page.getByTestId("conversation-history-trigger").click();
  await history.getByRole("tab", { name: /Files/ }).click();
  await expect(
    historyFile.getByRole("button", { name: "Reveal" }),
  ).toBeEnabled();
});

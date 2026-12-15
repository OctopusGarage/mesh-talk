import { test, expect } from "./helpers/portable-evidence";
import {
  enterChat,
  openBobDm,
  revealComposerAttachments,
  revealComposerCamera,
} from "./helpers/session";

// Successful portable scenarios retain evidence in the full Chromium run.
test.use({ trace: "on" });

for (const attachment of [
  { kind: "file", path: "/tmp/large.bin", button: "composer-attach" },
  { kind: "image", path: "/tmp/photo.png", button: "composer-image" },
])
  test(`${attachment.kind} sender preserves measured upload state until recipient custody`, async ({
    page,
  }, testInfo) => {
    await enterChat(page);
    await openBobDm(page);
    await page.evaluate((path) => {
      const win = window as unknown as Window & {
        __upload: {
          id: string;
          done: number;
          delivered: boolean;
          consent: "pending" | "accepted";
          observed: number[];
          confirmed: boolean;
        };
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      };
      const original = win.__TAURI_INTERNALS__.invoke;
      win.__upload = {
        id: "",
        done: 0,
        delivered: false,
        consent: path.endsWith(".bin") ? "pending" : "accepted",
        observed: [],
        confirmed: false,
      };
      win.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
        if (
          cmd === "group_attachment_receipts" &&
          args.direct === true &&
          args.manifest === win.__upload.id
        )
          return {
            entries: [
              {
                device_id: "bob_bbbb2222",
                state: "accepted",
                progress: { done: 2, total: 8 },
              },
              { device_id: "offline_device", state: "declined" },
            ],
            next_cursor: null,
          };
        if (cmd === "download_projection") {
          const change = args.change as {
            kind: string;
            id: string;
            path?: string;
          };
          if (change.kind === "original") {
            if (change.path) {
              if (change.path !== path) throw Error("wrong source");
              return [change.id];
            }
            return path;
          }
        }
        if (cmd === "plugin:opener|reveal_item_in_dir") {
          document.body.dataset.revealed = String((args.paths as string[])[0]);
          return;
        }
        if (cmd === "plugin:dialog|open") return path;
        const result = await original(cmd, args);
        if (cmd === "owner_enqueue_file")
          win.__upload.id = (result as { id: string }).id;
        if (cmd === "owner_delivery_statuses")
          return (result as Array<{ id: string; status: string }>).map(
            (row) => {
              if (row.id !== win.__upload.id) return row;
              const upload = win.__upload;
              if (!upload.observed.includes(upload.done))
                upload.observed.push(upload.done);
              upload.confirmed = upload.delivered;
              return {
                ...row,
                // Receipt of a card must not stop byte/custody observation.
                status: "delivered",
                file_progress: {
                  done: upload.done,
                  total: 8,
                  delivered: upload.delivered,
                  consent: upload.consent,
                },
              };
            },
          );
        return result;
      };
    }, attachment.path);
    if (attachment.kind === "image") await revealComposerCamera(page);
    else await revealComposerAttachments(page);
    await page.getByTestId(attachment.button).click();
    const bubble = page.getByTestId("message-bubble").last();
    await expect(
      bubble.locator('[data-delivery="delivered"]'),
    ).toHaveAccessibleName("File offer received");
    if (attachment.kind === "file") {
      await expect(
        bubble.getByText("Waiting for recipient approval…", { exact: true }),
      ).toBeVisible();
      await bubble.getByRole("button", { name: /Show original in/ }).click();
      await expect(page.locator("body")).toHaveAttribute(
        "data-revealed",
        attachment.path,
      );
      await bubble
        .getByText("large.bin", { exact: true })
        .click({ button: "right" });
      await expect(
        page.getByRole("menuitem", { name: "Copy original path" }),
      ).toBeVisible();
      await expect(
        page.getByRole("menuitem", { name: "Save sent copy as…" }),
      ).toBeVisible();
      await page.keyboard.press("Escape");
      await page.evaluate(() => {
        (
          window as unknown as { __upload: { consent: string } }
        ).__upload.consent = "accepted";
      });
    }
    if (attachment.kind === "file") {
      await expect(
        bubble.getByRole("progressbar", {
          name: /Waiting for file transfer to start/,
        }),
      ).toHaveAttribute("aria-valuenow", "0");
    } else {
      await expect(bubble.getByRole("progressbar")).toHaveCount(0);
      await expect(bubble.getByTestId("file-image")).toBeVisible();
      await expect(bubble.getByText(/Waiting for file/)).toHaveCount(0);
    }
    await page.evaluate(
      () =>
        ((window as unknown as { __upload: { done: number } }).__upload.done =
          2),
    );
    if (attachment.kind === "file")
      await expect(bubble.getByText("25%", { exact: true })).toBeVisible();
    else
      await expect
        .poll(() =>
          page.evaluate(() =>
            (
              window as unknown as { __upload: { observed: number[] } }
            ).__upload.observed.includes(2),
          ),
        )
        .toBe(true);
    await page.evaluate(
      () =>
        ((window as unknown as { __upload: { done: number } }).__upload.done =
          4),
    );
    if (attachment.kind === "file")
      await expect(bubble.getByText(/left/)).toBeVisible();
    else {
      await expect
        .poll(() =>
          page.evaluate(() =>
            (
              window as unknown as { __upload: { observed: number[] } }
            ).__upload.observed.includes(4),
          ),
        )
        .toBe(true);
      await expect(bubble.getByRole("progressbar")).toHaveAttribute(
        "aria-valuenow",
        "50",
      );
      await expect(bubble.getByText(/left/)).toHaveCount(0);
    }
    if (attachment.kind === "file") {
      await page.evaluate(() => {
        (
          window as unknown as { __upload: { consent: string } }
        ).__upload.consent = "mixed";
      });
      await expect(bubble.getByText("Device statuses differ")).toBeVisible();
      await expect(
        bubble.getByText("Recipient declined this attachment"),
      ).toHaveCount(0);
      const receipts = bubble
        .locator("details")
        .filter({ hasText: "Recipient devices" });
      await receipts.locator("summary").click();
      await expect(
        receipts.getByText("Declined", { exact: true }),
      ).toBeVisible();
      await expect(receipts.getByText("25%", { exact: true })).toBeVisible();
      await expect(receipts.getByText(/Last checked/)).toBeVisible();
      await testInfo.attach("recipient-devices", {
        body: await bubble.screenshot(),
        contentType: "image/png",
      });
      await receipts.locator("summary").click();
      await page.evaluate(() => {
        (
          window as unknown as { __upload: { consent: string } }
        ).__upload.consent = "accepted";
      });
      await expect(bubble.getByText("50%", { exact: true })).toBeVisible();
    } else await expect(bubble.getByText("Recipient devices")).toHaveCount(0);
    const halfProgressImage = testInfo.outputPath("upload-half.png");
    await page.screenshot({ path: halfProgressImage });
    await testInfo.attach("upload-at-half", {
      path: halfProgressImage,
      contentType: "image/png",
    });
    await page.evaluate(() => {
      const state = (
        window as unknown as { __upload: { done: number; delivered: boolean } }
      ).__upload;
      state.done = 8;
    });
    if (attachment.kind === "file") {
      await expect(
        bubble.getByRole("progressbar", { name: /Confirming receipt/ }),
      ).toHaveAttribute("aria-valuenow", "100");
      await expect(bubble.getByText("100%", { exact: true })).toBeVisible();
    } else {
      await expect
        .poll(() =>
          page.evaluate(() =>
            (
              window as unknown as { __upload: { observed: number[] } }
            ).__upload.observed.includes(8),
          ),
        )
        .toBe(true);
      await expect(bubble.getByRole("progressbar")).toHaveCount(0);
    }
    await page.evaluate(() => {
      const state = (window as unknown as { __upload: { delivered: boolean } })
        .__upload;
      state.delivered = true;
    });
    await expect
      .poll(() =>
        page.evaluate(
          () =>
            (window as unknown as { __upload: { confirmed: boolean } }).__upload
              .confirmed,
        ),
      )
      .toBe(true);
    await expect(bubble.getByRole("progressbar")).toHaveCount(0);
    if (attachment.kind === "file")
      await expect(bubble.getByText(/^Received ·/)).toBeVisible();
  });

test("concurrent sends keep progress with their own file bubbles", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate(() => {
    const win = window as unknown as Window & {
      __sendProgress: {
        requests: Array<{ key: string; release: () => void }>;
        emit: (key: string, done: number, total?: number) => void;
      };
      __mockEmit: (name: string, payload: unknown) => void;
      __TAURI_INTERNALS__: {
        invoke: (
          cmd: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };
    let picked = 0;
    const original = win.__TAURI_INTERNALS__.invoke;
    const requests: Array<{ key: string; release: () => void }> = [];
    win.__sendProgress = {
      requests,
      emit: (key, done, total = 4) =>
        win.__mockEmit("file-progress", {
          file_conv: key,
          direction: "prepare",
          done,
          total,
        }),
    };
    win.__TAURI_INTERNALS__.invoke = (cmd, args) => {
      if (cmd === "plugin:dialog|open")
        return Promise.resolve(`/tmp/${++picked === 1 ? "alpha" : "beta"}.bin`);
      if (cmd === "owner_enqueue_file")
        return new Promise((resolve, reject) => {
          requests.push({
            key: String(args.progressKey),
            release: () => void original(cmd, args).then(resolve, reject),
          });
        });
      return original(cmd, args);
    };
  });

  await revealComposerAttachments(page);
  await page.getByTestId("composer-attach").click();
  await revealComposerAttachments(page);
  await page.getByTestId("composer-attach").click();
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (window as unknown as { __sendProgress: { requests: unknown[] } })
            .__sendProgress.requests.length,
      ),
    )
    .toBe(2);
  const keys = await page.evaluate(() =>
    (
      window as unknown as {
        __sendProgress: { requests: Array<{ key: string }> };
      }
    ).__sendProgress.requests.map((r) => r.key),
  );
  expect(keys[0]).not.toBe(keys[1]);
  for (const name of ["alpha.bin", "beta.bin"]) {
    const bubble = page.getByTestId("message-bubble").filter({ hasText: name });
    await expect(bubble).toHaveAttribute("data-outgoing-file", "pending");
    await expect(bubble.getByRole("progressbar")).toHaveCount(0);
    await expect(bubble.getByText(/\d+%/)).toHaveCount(0);
  }
  await page.evaluate(([first, second]) => {
    const state = (
      window as unknown as {
        __sendProgress: {
          emit: (key: string, done: number, total?: number) => void;
        };
      }
    ).__sendProgress;
    state.emit(first, 1);
    state.emit(second, 2);
  }, keys);
  await expect(
    page
      .getByTestId("message-bubble")
      .filter({ hasText: "alpha.bin" })
      .getByText("25%", { exact: true }),
  ).toBeVisible();
  await expect(
    page
      .getByTestId("message-bubble")
      .filter({ hasText: "beta.bin" })
      .getByText("50%", { exact: true }),
  ).toBeVisible();
  await page.evaluate(([first]) => {
    (
      window as unknown as {
        __sendProgress: {
          emit: (key: string, done: number, total?: number) => void;
        };
      }
    ).__sendProgress.emit(first, 200, 201);
  }, keys);
  const firstBar = page
    .getByTestId("message-bubble")
    .filter({ hasText: "alpha.bin" })
    .getByRole("progressbar", { name: /Preparing/ });
  await expect(firstBar).toHaveAttribute("aria-valuenow", "99");
  await expect(firstBar).toHaveAttribute("aria-valuemin", "0");
  await expect(firstBar).toHaveAttribute("aria-valuemax", "100");
  await expect(
    page
      .getByTestId("message-bubble")
      .filter({ hasText: "alpha.bin" })
      .getByText("99%", { exact: true }),
  ).toBeVisible();
  await page.evaluate(() => {
    for (const request of (
      window as unknown as {
        __sendProgress: { requests: Array<{ release: () => void }> };
      }
    ).__sendProgress.requests)
      request.release();
  });
});

test("a failed folder send removes preparing progress and offers retry", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate(() => {
    const w = window as unknown as Window & {
      __mockFailNext: (command: string, message: string) => void;
      __TAURI_INTERNALS__: {
        invoke: (
          cmd: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };
    const invoke = w.__TAURI_INTERNALS__.invoke;
    w.__TAURI_INTERNALS__.invoke = (cmd, args) =>
      cmd === "plugin:dialog|open"
        ? Promise.resolve("/tmp/impressionist_paintings")
        : invoke(cmd, args);
    w.__mockFailNext(
      "owner_enqueue_file",
      "invalid input: file manifest exceeds transport frame",
    );
  });
  await revealComposerAttachments(page);
  await page.getByTestId("composer-attach").click();
  const bubble = page.getByTestId("message-bubble").last();
  await expect(bubble.getByText("Failed to send")).toBeVisible();
  await expect(bubble.getByRole("progressbar")).toHaveCount(0);
  await expect(bubble.getByRole("button", { name: "Retry" })).toBeVisible();
  await expect(page.getByRole("alert")).toContainText(
    "This attachment has too much metadata to send",
  );
  await expect(page.getByRole("alert")).toContainText("Failed to send");
  await expect(page.getByRole("alert")).not.toContainText(
    "Action needs attention",
  );
  await bubble.getByRole("button", { name: "Retry" }).click();
  await expect(bubble.getByText("Failed to send")).toHaveCount(0);
});

test("deletes an oversized failed attachment before it has a message ID", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate(() => {
    const w = window as unknown as {
      __mockFailNext(command: string, message: string): void;
      __TAURI_INTERNALS__: {
        invoke(cmd: string, args: Record<string, unknown>): Promise<unknown>;
      };
    };
    const invoke = w.__TAURI_INTERNALS__.invoke;
    w.__TAURI_INTERNALS__.invoke = (cmd, args) =>
      cmd === "plugin:dialog|open"
        ? Promise.resolve("/tmp/oversized.iso")
        : invoke(cmd, args);
    w.__mockFailNext(
      "owner_enqueue_file",
      "invalid input: file too large: 9830400001 bytes (max 9830400000)",
    );
  });
  await revealComposerAttachments(page);
  await page.getByTestId("composer-attach").click();
  const card = page
    .getByTestId("message-bubble")
    .filter({ hasText: "oversized.iso" });
  await expect(
    card.getByText("File exceeds the transfer size limit"),
  ).toBeVisible();
  await expect(card.getByRole("button", { name: "Retry" })).toHaveCount(0);
  await card
    .getByText("oversized.iso", { exact: true })
    .click({ button: "right" });
  await page.getByTestId("msg-delete").click();
  await page.getByTestId("delete-message-confirm").click();
  await expect(card).toHaveCount(0);
});

test("receive progress follows measured chunks with the shared motion cadence", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await enterChat(page);
  await page.evaluate(() => {
    const win = window as unknown as {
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
          ready: false,
          done: 4,
          total: 10,
          consent: "accepted",
        }));
      const value = await original(cmd, args);
      if (
        cmd === "owner_account_history" &&
        args.account === "acc_bob_bbbb2222"
      )
        return [
          ...(value as unknown[]),
          {
            id: "receive-cadence",
            from_me: false,
            who: "device_bob_2222",
            text: "",
            wall_clock: Date.now(),
            reply_to: null,
            file: {
              file_conv: "receive-cadence",
              name: "receiving.bin",
              size: 10,
              mime: "application/octet-stream",
              media: false,
            },
          },
        ];
      return value;
    };
  });
  await openBobDm(page);
  const progress = page
    .getByTestId("message-bubble")
    .filter({ hasText: "receiving.bin" })
    .getByRole("progressbar");
  await expect(progress).toHaveAttribute("aria-valuenow", "40");
  const fill = progress.locator("div");
  await expect(fill).toHaveCSS("transition-duration", "0.1s");
  await expect(fill).toHaveCSS("transition-timing-function", "linear");
  await expect(fill).toHaveCSS("transform", "matrix(0.4, 0, 0, 1, 0, 0)");
  await page.emulateMedia({ reducedMotion: "reduce" });
  await expect(fill).toHaveCSS(
    "transition-property",
    "color, background-color, border-color, opacity",
  );
});

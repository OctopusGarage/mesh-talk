import { expandOfflineContacts } from "./helpers/sidebar-actions";
import { test, expect } from "./helpers/portable-evidence";
import {
  enterChat,
  openBobDm,
  revealComposerTools,
  revealComposerAttachments,
  BOB,
} from "./helpers/session";
import { seedMarketPacks } from "./helpers/packs";
import { seedThemeBeforeLoad } from "./helpers/session";
import type { Page } from "@playwright/test";

// Successful portable scenarios retain evidence in the full Chromium run.
test.use({ trace: "on" });

async function observeLocalDelivery(page: Page) {
  await page.evaluate(() => {
    const scope = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke: (
          command: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
      __deliveryDetailsFixture: {
        observation: { kind: string; age_ms: number; reason?: string } | null;
        hold: boolean;
        entered: boolean;
        seenKind: string | null;
        release: () => void;
      };
    };
    const state = {
      observation: {
        kind: "retry_scheduled",
        age_ms: 180000,
        reason: "post_office_disabled",
      } as {
        kind: string;
        age_ms: number;
        reason?: string;
      } | null,
      hold: false,
      entered: false,
      seenKind: null as string | null,
      release: () => {},
    };
    scope.__deliveryDetailsFixture = state;
    const original = scope.__TAURI_INTERNALS__.invoke;
    scope.__TAURI_INTERNALS__.invoke = async (command, args) => {
      const result = await original(command, args);
      if (command !== "owner_delivery_statuses") return result;
      state.seenKind = state.observation?.kind ?? null;
      const rows = (result as Array<{ id: string; status: string }>).map(
        (row) => ({
          ...row,
          ...(row.status === "awaiting" && state.observation
            ? { observation: state.observation }
            : {}),
        }),
      );
      if (!state.hold) return rows;
      state.entered = true;
      return new Promise((resolve) => {
        state.release = () => resolve(rows);
      });
    };
  });
}

async function notifyDeliveryChanged(page: Page) {
  await page.evaluate(async () => {
    const host = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke(command: string, args: Record<string, unknown>): Promise<object>;
      };
      __mockEmit(event: string, payload: unknown): void;
    };
    const identity = await host.__TAURI_INTERNALS__.invoke(
      "owner_node_identity",
      {
        owner: "u_self",
      },
    );
    host.__mockEmit("node-state-changed", { ...identity, kind: "delivery" });
  });
}

for (const viewport of [
  { width: 1280, height: 800, theme: "dark" },
  { width: 760, height: 620, theme: "light" },
  { width: 320, height: 360, theme: "dark" },
]) {
  test(`delivery details preserve keyboard focus and fit ${viewport.width}x${viewport.height}`, async ({
    page,
  }, testInfo) => {
    const holdDiagnostics = viewport.width === 1280;
    let release!: () => void;
    if (holdDiagnostics) {
      const held = new Promise<void>((resolve) => {
        release = resolve;
      });
      await page.route(
        "**/src/features/chat/DiagnosticsDialog.tsx*",
        async (route) => {
          await held;
          await route.continue();
        },
      );
    }
    await page.setViewportSize(viewport);
    await seedThemeBeforeLoad(page, viewport.theme);
    await enterChat(page);
    await openBobDm(page);
    if (viewport.width < 760) {
      // Native windows have a 760px minimum. Isolate the conversation to stress
      // inline details at 320px without the desktop rail consuming its width.
      await page.getByTestId("sidebar").evaluate((element) => {
        element.style.display = "none";
      });
    }
    await observeLocalDelivery(page);
    await page
      .getByTestId("composer-input")
      .fill("Inspect this local delivery");
    await page.getByTestId("composer-send").click();
    const bubble = page
      .getByTestId("message-bubble")
      .filter({ hasText: "Inspect this local delivery" });
    const trigger = bubble.getByTestId("delivery-details-trigger");
    await expect(trigger).toBeVisible();
    await trigger.focus();
    await trigger.press("Enter");
    const details = page.getByTestId("delivery-details");
    await expect(details).toBeVisible();
    await expect(details).toHaveAccessibleName("Delivery details");
    await expect(details).toContainText(/Retry was scheduled .*minutes ago\./);
    await expect(details).toContainText(
      "Post-office sending was disabled on this device",
    );
    await expect(
      details.getByRole("button", { name: "Review delivery settings" }),
    ).toBeVisible();
    await expect(details.locator("[aria-live]")).toHaveCount(0);
    await expect(bubble.getByRole("button", { name: /resend/i })).toHaveCount(
      0,
    );
    const timeBounds = await bubble.getByTestId("message-time").boundingBox();
    const triggerBounds = await trigger.boundingBox();
    expect(timeBounds!.x + timeBounds!.width).toBeLessThanOrEqual(
      triggerBounds!.x,
    );
    const bounds = await details.boundingBox();
    expect(bounds).not.toBeNull();
    expect(bounds!.x).toBeGreaterThanOrEqual(0);
    expect(
      await details.evaluate((element) => getComputedStyle(element).position),
    ).toBe("static");
    expect(
      await details.evaluate(
        (element) => element.closest('[data-testid="message-bubble"]') !== null,
      ),
    ).toBe(true);
    expect(bounds!.x + bounds!.width).toBeLessThanOrEqual(viewport.width);
    const layout = await details.evaluate((element) => {
      const bounds = element.getBoundingClientRect();
      const overflowingChildren = Array.from(element.querySelectorAll("*"))
        .filter((child) => {
          // Inline boxes have no clientWidth. Firefox still reports their
          // scrollWidth, so check each line fragment against the disclosure.
          if (getComputedStyle(child).display === "inline") {
            return Array.from(child.getClientRects()).some(
              (rect) =>
                rect.left < bounds.left - 0.01 ||
                rect.right > bounds.right + 0.01,
            );
          }
          return child.scrollWidth > child.clientWidth;
        })
        .map((child) => ({
          tag: child.tagName,
          left: child.getBoundingClientRect().left - bounds.left,
          right: child.getBoundingClientRect().right - bounds.left,
          classes: child.getAttribute("class"),
          scrollWidth: child.scrollWidth,
          clientWidth: child.clientWidth,
          width: child.getBoundingClientRect().width,
        }));
      return {
        scrollWidth: element.scrollWidth,
        clientWidth: element.clientWidth,
        width: bounds.width,
        overflowingChildren,
      };
    });
    expect(layout.scrollWidth, JSON.stringify(layout)).toBeLessThanOrEqual(
      layout.clientWidth,
    );
    expect(layout.overflowingChildren, JSON.stringify(layout)).toEqual([]);
    await page.screenshot({
      path: testInfo.outputPath("delivery-details-open.png"),
    });
    await details.press("Escape");
    await expect(details).toBeHidden();
    await expect(trigger).toBeFocused();
    await trigger.press("Space");
    await expect(details).toBeVisible();
    await details
      .getByRole("button", { name: "Review delivery settings" })
      .click();
    const settings = page
      .getByRole("dialog")
      .filter({ has: page.locator("#setting-post-office") });
    await expect(settings).toBeVisible();
    await expect(page.locator("#setting-post-office")).toBeFocused();
    await settings.press("Escape");
    await expect(settings).toBeHidden();
    await expect(trigger).toBeFocused();
    await page.evaluate(() => {
      (
        window as unknown as {
          __deliveryDetailsFixture: { observation: unknown };
        }
      ).__deliveryDetailsFixture.observation = {
        kind: "retry_scheduled",
        age_ms: 0,
        reason: "no_known_route",
      };
    });
    await notifyDeliveryChanged(page);
    await trigger.focus();
    await trigger.press("Enter");
    await expect(details).toContainText(
      "No eligible route was known to this device",
    );
    await details
      .getByRole("button", { name: "Open connection diagnostics" })
      .click();
    if (holdDiagnostics) {
      try {
        const loading = page.getByRole("dialog");
        await expect(
          loading.getByRole("button", { name: "Cancel" }),
        ).toBeVisible();
        await loading.press("Escape");
        await expect(loading).toBeHidden();
        await expect(trigger).toBeFocused();
      } finally {
        release();
      }
      await trigger.press("Enter");
      await details
        .getByRole("button", { name: "Open connection diagnostics" })
        .click();
    }
    const diagnostics = page.getByTestId("diagnostics-dialog");
    await expect(diagnostics).toBeVisible();
    await diagnostics.press("Escape");
    await expect(diagnostics).toBeHidden();
    await expect(trigger).toBeFocused();
    await trigger.focus();
    await trigger.press("Enter");
    await page.evaluate(() => {
      (
        window as unknown as {
          __deliveryDetailsFixture: { observation: unknown };
        }
      ).__deliveryDetailsFixture.observation = null;
    });
    await notifyDeliveryChanged(page);
    await expect(details).toContainText(
      "No current local attempt details are available.",
    );
    await page.evaluate(() => {
      (
        window as unknown as {
          __deliveryDetailsFixture: { observation: unknown };
        }
      ).__deliveryDetailsFixture.observation = {
        kind: "future_phase",
        age_ms: 0,
      };
    });
    await notifyDeliveryChanged(page);
    await expect
      .poll(() =>
        page.evaluate(
          () =>
            (
              window as unknown as {
                __deliveryDetailsFixture: { seenKind: string | null };
              }
            ).__deliveryDetailsFixture.seenKind,
        ),
      )
      .toBe("future_phase");
    await expect(details).toContainText(
      "No current local attempt details are available.",
    );
    await page.evaluate(async (account) => {
      const scope = window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: Record<string, unknown>,
          ) => Promise<Array<{ id: string }>>;
        };
        __mockSetDelivery: (
          account: string,
          id: string,
          status: string,
        ) => void;
      };
      await scope.__TAURI_INTERNALS__
        .invoke("owner_account_history", {
          owner: "u_self",
          account,
          limit: 500,
        })
        .then((rows) => {
          scope.__mockSetDelivery(
            account,
            rows[rows.length - 1]!.id,
            "delivered",
          );
        });
    }, BOB.account);
    await notifyDeliveryChanged(page);
    await expect(details).toBeHidden();
    await expect(trigger).toHaveCount(0);
    await expect(bubble.locator('[data-delivery="delivered"]')).toBeVisible();
  });
}

test("delivery details close on navigation and app lock, including a late status response", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await observeLocalDelivery(page);
  await page.getByTestId("composer-input").fill("Owner-scoped delivery detail");
  await page.getByTestId("composer-send").click();
  const trigger = page.getByTestId("delivery-details-trigger");
  await trigger.click();
  await expect(page.getByTestId("delivery-details")).toBeVisible();
  await expandOfflineContacts(page);
  await page.getByTestId("conversation-row-acc_carol_cccc3333").click();
  await expect(page.getByTestId("delivery-details")).toBeHidden();
  await openBobDm(page);
  await expect(page.getByTestId("delivery-details")).toBeHidden();
  await trigger.click();
  await expect(page.getByTestId("delivery-details")).toBeVisible();
  await page.evaluate(() => {
    (
      window as unknown as { __deliveryDetailsFixture: { hold: boolean } }
    ).__deliveryDetailsFixture.hold = true;
  });
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (
            window as unknown as {
              __deliveryDetailsFixture: { entered: boolean };
            }
          ).__deliveryDetailsFixture.entered,
      ),
    )
    .toBe(true);
  await page.evaluate(async () => {
    const scope = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke: (
          cmd: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
      __mockEmit: (event: string, payload: unknown) => void;
      __deliveryDetailsFixture: { release: () => void };
    };
    // macOS automatically attempts biometric unlock on the lock screen.
    // Keep this privacy scenario locked by modelling cancelled authentication.
    const original = scope.__TAURI_INTERNALS__.invoke;
    scope.__TAURI_INTERNALS__.invoke = async (command, args) => {
      if (command === "unlock_app") throw new Error("Authentication cancelled");
      return original(command, args);
    };
    await scope.__TAURI_INTERNALS__.invoke("lock_app", {});
    scope.__mockEmit("app-locked", null);
    scope.__deliveryDetailsFixture.release();
  });
  await expect(page.getByTestId("chat-shell")).toBeHidden();
  await expect(page.getByTestId("delivery-details")).toBeHidden();
  await expect(page.getByTestId("delivery-details-trigger")).toHaveCount(0);
});

for (const kind of ["text", "sticker", "file card"] as const) {
  test(`${kind} stays Awaiting until explicit authoritative mock projection`, async ({
    page,
  }) => {
    if (kind === "sticker") await seedMarketPacks(page, ["cats"]);
    await enterChat(page);
    await openBobDm(page);
    await page.evaluate(() => {
      const w = window as unknown as Record<string, unknown>;
      const internals = w.__TAURI_INTERNALS__ as {
        invoke: (
          cmd: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
      const original = internals.invoke;
      const accepted: string[] = [];
      w.__acceptedDeliveryIds = accepted;
      internals.invoke = async (cmd, args) => {
        if (cmd === "plugin:dialog|open") return "/tmp/card.txt";
        const result = await original(cmd, args);
        if (cmd === "owner_enqueue_text" || cmd === "owner_enqueue_sticker")
          accepted.push(result as string);
        if (cmd === "owner_enqueue_file")
          accepted.push((result as { id: string }).id);
        return result;
      };
    });
    if (kind === "text") {
      await page.getByTestId("composer-input").fill("automatic delivery");
      await page.getByTestId("composer-send").click();
    } else if (kind === "sticker") {
      await revealComposerTools(page);
      await page.getByTestId("composer-emoji").click();
      await page.getByTestId("composer-stickers").click();
      await page.getByTestId("sticker-option-pack:cats:cat-01-01").click();
    } else {
      await revealComposerAttachments(page);
      await page.getByTestId("composer-attach").click();
      await expect(
        page.getByTestId("message-bubble").filter({ hasText: "card.txt" }),
      ).toBeVisible();
    }
    await expect(page.locator('[data-delivery="awaiting"]')).toHaveCount(1);
    await expect(page.locator('[data-delivery="delivered"]')).toHaveCount(0);
    const awaitingCard = page
      .getByTestId("message-bubble")
      .filter({ hasText: "card.txt" });
    if (kind === "file card") {
      await awaitingCard.getByTestId("delivery-details-trigger").click();
      const fileDetails = page.getByTestId("delivery-details");
      await expect(fileDetails).toContainText(
        "File download and reading are separate.",
      );
      await expect(fileDetails).not.toContainText("File card delivered.");
      await fileDetails.press("Escape");
    }
    // This is a UI presentation mock, not authenticated receipt protocol evidence.
    await page.evaluate((account) => {
      const w = window as unknown as {
        __acceptedDeliveryIds: string[];
        __mockSetDelivery: (
          account: string,
          id: string,
          status: string,
        ) => void;
      };
      for (const id of w.__acceptedDeliveryIds)
        w.__mockSetDelivery(account, id, "delivered");
    }, BOB.account);
    await expect(page.locator('[data-delivery="delivered"]')).toHaveCount(1);
    if (kind === "file card") {
      const cardReceipt = page
        .getByTestId("message-bubble")
        .filter({ hasText: "card.txt" })
        .locator('[data-delivery="delivered"]');
      await expect(cardReceipt).toHaveAccessibleName("File offer received");
      await cardReceipt.focus();
      await expect(page.getByRole("tooltip")).toHaveCount(0);
      await expect(cardReceipt).toHaveAttribute("aria-expanded", "false");
      await cardReceipt.press("Enter");
      await expect(awaitingCard.getByTestId("message-status")).toContainText(
        "File card delivered",
      );
    }
  });
}

test("a native picker completed after conversation navigation cannot send to the new conversation", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate(() => {
    const w = window as unknown as Record<string, unknown>;
    const internals = w.__TAURI_INTERNALS__ as {
      invoke: (cmd: string, args: Record<string, unknown>) => Promise<unknown>;
    };
    const original = internals.invoke;
    const state = {
      enqueues: 0,
      entered: false,
      release: (_path: string) => {},
    };
    w.__pickerRace = state;
    internals.invoke = async (cmd, args) => {
      if (cmd === "plugin:dialog|open") {
        state.entered = true;
        return new Promise((resolve) => {
          state.release = resolve;
        });
      }
      if (cmd === "owner_enqueue_file") state.enqueues++;
      return original(cmd, args);
    };
  });
  await revealComposerAttachments(page);
  await page.getByTestId("composer-attach").click();
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (window as unknown as { __pickerRace: { entered: boolean } })
            .__pickerRace.entered,
      ),
    )
    .toBe(true);
  await expandOfflineContacts(page);
  await page.getByTestId("conversation-row-acc_carol_cccc3333").click();
  // Exact retired-picker completion is covered through ConversationView in conversationIntake.test.ts.
  const enqueues = await page.evaluate(() => {
    const state = (
      window as unknown as {
        __pickerRace: { enqueues: number; release: (path: string) => void };
      }
    ).__pickerRace;
    state.release("/tmp/stale.txt");
    return state.enqueues;
  });
  expect(enqueues).toBe(0);
  await expect(page.getByText("stale.txt")).toHaveCount(0);
  await page.evaluate(() => {
    (
      window as unknown as { __pickerRace: { entered: boolean } }
    ).__pickerRace.entered = false;
  });
  await revealComposerAttachments(page);
  await page.getByTestId("composer-attach").click();
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (window as unknown as { __pickerRace: { entered: boolean } })
            .__pickerRace.entered,
      ),
    )
    .toBe(true);
  await page.evaluate(() => {
    (
      window as unknown as { __pickerRace: { release: (path: string) => void } }
    ).__pickerRace.release("/tmp/current.txt");
  });
  await expect(
    page.getByRole("log").getByText("current.txt", { exact: true }),
  ).toBeVisible();
  await expect(page.getByTestId("conversation-header")).toContainText("carol");
  expect(
    await page.evaluate(
      () =>
        (window as unknown as { __pickerRace: { enqueues: number } })
          .__pickerRace.enqueues,
    ),
  ).toBe(1);
});

test("a pending local text acceptance moves the submitted text out of the composer", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate(() => {
    const w = window as unknown as Record<string, unknown>;
    const internals = w.__TAURI_INTERNALS__ as {
      invoke: (cmd: string, args: Record<string, unknown>) => Promise<unknown>;
    };
    const original = internals.invoke;
    internals.invoke = async (cmd, args) => {
      if (cmd === "owner_enqueue_text") return new Promise(() => {});
      return original(cmd, args);
    };
  });
  const input = page.getByTestId("composer-input");
  await input.fill("queued during hotspot handoff");
  await page.getByTestId("composer-send").click();
  await expect(
    page
      .getByTestId("message-bubble")
      .filter({ hasText: "queued during hotspot handoff" }),
  ).toHaveCount(1);
  await expect(input).toHaveValue("");
  await input.fill("my next draft");
  await expect(input).toHaveValue("my next draft");
  await expect(page.getByTestId("composer-send")).toBeEnabled();
});

for (const accepted of [true, false]) {
  test(`submitted text stays in its bubble after ${accepted ? "acceptance" : "rejection"} and navigation`, async ({
    page,
  }) => {
    await enterChat(page);
    await openBobDm(page);
    await page.evaluate(() => {
      const w = window as unknown as Record<string, unknown>;
      const internals = w.__TAURI_INTERNALS__ as {
        invoke: (
          cmd: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
      const original = internals.invoke;
      internals.invoke = async (cmd, args) => {
        if (cmd === "owner_enqueue_text")
          return new Promise((resolve, reject) => {
            w.__settleHandoffSend = (accepted: boolean) => {
              if (accepted) resolve(original(cmd, args));
              else reject(new Error("local acceptance rejected"));
            };
          });
        return original(cmd, args);
      };
    });
    const submitted = "submitted exactly once during handoff";
    const input = page.getByTestId("composer-input");
    await input.fill(submitted);
    await page.getByTestId("composer-send").click();
    await expect(input).toHaveValue("");
    const bubble = page
      .getByTestId("message-bubble")
      .filter({ hasText: submitted });
    await expect(bubble).toHaveCount(1);
    await input.fill("a separate next draft");
    await expandOfflineContacts(page);
    await page.getByTestId("conversation-row-acc_carol_cccc3333").click();
    await openBobDm(page);
    await expect(input).toHaveValue("a separate next draft");
    await page.evaluate((accepted) => {
      (
        window as unknown as {
          __settleHandoffSend: (accepted: boolean) => void;
        }
      ).__settleHandoffSend(accepted);
    }, accepted);
    if (accepted)
      await expect(bubble.locator('[data-delivery="awaiting"]')).toBeVisible();
    else
      await expect(bubble.getByRole("button", { name: "Retry" })).toBeVisible();
    await expect(input).toHaveValue("a separate next draft");
    await expect(bubble).toHaveCount(1);
  });
}

test("private message shows a mailbox only for its confirmed custody", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate(() => {
    const host = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke(
          command: string,
          args: Record<string, unknown>,
        ): Promise<unknown>;
      };
      __mockEmit(event: string, payload: unknown): void;
      __setCustody: (custody?: string, delivered?: boolean) => Promise<void>;
    };
    const original = host.__TAURI_INTERNALS__.invoke.bind(
      host.__TAURI_INTERNALS__,
    );
    let id: unknown;
    let custody: string | undefined;
    let delivered = false;
    host.__TAURI_INTERNALS__.invoke = async (command, args) => {
      if (
        command === "owner_delivery_statuses" &&
        (args.ids as unknown[]).includes(id)
      ) {
        return [{ id, status: delivered ? "delivered" : "awaiting", custody }];
      }
      const result = await original(command, args);
      if (command === "owner_enqueue_text") id = result;
      return result;
    };
    host.__setCustody = async (next, confirmed = false) => {
      custody = next;
      delivered = confirmed;
      const identity = (await original("owner_node_identity", {
        owner: "u_self",
      })) as Record<string, unknown>;
      host.__mockEmit("node-state-changed", { ...identity, kind: "delivery" });
    };
  });
  await page.getByTestId("composer-input").fill("exact mailbox confirmation");
  await page.getByTestId("composer-send").click();
  const bubble = page
    .getByTestId("message-bubble")
    .filter({ hasText: "exact mailbox confirmation" });
  await expect(bubble.locator('[data-delivery="awaiting"]')).toBeVisible();
  await expect(bubble.locator("[data-delivery-custody]")).toHaveCount(0);
  for (const custody of [
    "post_office",
    "recipient_registered_office",
    "post_office",
  ]) {
    await page.evaluate(
      (value) =>
        (
          window as unknown as { __setCustody(value: string): Promise<void> }
        ).__setCustody(value),
      custody,
    );
    await expect(
      bubble.locator(`[data-delivery-custody="${custody}"]`),
    ).toBeVisible();
    await expect(bubble.locator('[data-delivery="delivered"]')).toHaveCount(0);
  }
  await page.evaluate(() =>
    (
      window as unknown as {
        __setCustody(value: string, delivered: boolean): Promise<void>;
      }
    ).__setCustody("recipient_registered_office", true),
  );
  await expect(bubble.locator('[data-delivery="delivered"]')).toBeVisible();
  await expect(bubble.locator("[data-delivery-custody]")).toHaveCount(0);
});

test("a scoped native delivery invalidation refreshes status without a polling response", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate(() => {
    const host = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke(
          command: string,
          args: Record<string, unknown>,
        ): Promise<unknown>;
      };
      __mockEmit(event: string, payload: unknown): void;
      __mockSetDelivery(account: string, id: string, status: string): void;
      __pushDelivery: {
        id: string;
        allowed: boolean;
        reads: number;
        second?: boolean;
      };
    };
    const original = host.__TAURI_INTERNALS__.invoke.bind(
      host.__TAURI_INTERNALS__,
    );
    host.__pushDelivery = { id: "", allowed: false, reads: 0 };
    host.__TAURI_INTERNALS__.invoke = async (command, args) => {
      if (command === "owner_delivery_statuses") {
        if (!host.__pushDelivery.allowed)
          return (args.ids as string[])
            .filter((id) => id === host.__pushDelivery.id)
            .map((id) => ({ id, status: "awaiting" }));
        host.__pushDelivery.reads++;
        if (host.__pushDelivery.second) {
          return [
            {
              id: host.__pushDelivery.id,
              status: "delivered",
              other_confirmations: [
                { confirmed_at: 1000, receipt_received_at: 2000 },
              ],
            },
          ];
        }
      }
      const result = await original(command, args);
      if (command === "owner_enqueue_text")
        host.__pushDelivery.id = result as string;
      return result;
    };
  });
  await page.getByTestId("composer-input").fill("push driven status");
  await page.getByTestId("composer-send").click();
  await expect(page.locator('[data-delivery="awaiting"]')).toHaveCount(1);
  await page.evaluate(async (account) => {
    const host = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke(
          command: string,
          args: Record<string, unknown>,
        ): Promise<unknown>;
      };
      __mockEmit(event: string, payload: unknown): void;
      __mockSetDelivery(account: string, id: string, status: string): void;
      __pushDelivery: { id: string; allowed: boolean; reads: number };
    };
    const identity = (await host.__TAURI_INTERNALS__.invoke(
      "owner_node_identity",
      { owner: "u_self" },
    )) as Record<string, string>;
    host.__mockSetDelivery(account, host.__pushDelivery.id, "delivered");
    host.__pushDelivery.allowed = true;
    host.__mockEmit("node-state-changed", { ...identity, kind: "delivery" });
    host.__pushDelivery.allowed = false;
  }, BOB.account);
  await expect(page.locator('[data-delivery="delivered"]')).toHaveCount(1);
  expect(
    await page.evaluate(
      () =>
        (window as unknown as { __pushDelivery: { reads: number } })
          .__pushDelivery.reads,
    ),
  ).toBe(1);

  // A later device receipt leaves the summary at Delivered.
  await page.evaluate(() => {
    (
      window as unknown as { __pushDelivery: { allowed: boolean } }
    ).__pushDelivery.allowed = true;
  });
  const bubble = page
    .getByTestId("message-bubble")
    .filter({ hasText: "push driven status" });
  await bubble.getByTestId("message-info-trigger").click();
  const panel = bubble.getByTestId("message-info");
  await expect(panel).toBeVisible();
  await expect(panel).not.toContainText("Recipient device · 2");
  await page.evaluate(() => {
    (
      window as unknown as { __pushDelivery: { second: boolean } }
    ).__pushDelivery.second = true;
  });
  await notifyDeliveryChanged(page);
  await expect(panel).toContainText("Recipient device · 2");
  await expect(bubble.locator('[data-delivery="delivered"]')).toHaveCount(1);
});

test("delivery recovery survives its receipt and returns focus safely, then retires on logout", async ({
  page,
}) => {
  await enterChat(page);
  await openBobDm(page);
  await observeLocalDelivery(page);
  await page
    .getByTestId("composer-input")
    .fill("Keep recovery open through receipt");
  await page.getByTestId("composer-send").click();
  const bubble = page
    .getByTestId("message-bubble")
    .filter({ hasText: "Keep recovery open through receipt" });
  const trigger = bubble.getByTestId("delivery-details-trigger");
  await trigger.focus();
  await trigger.press("Enter");
  await page
    .getByTestId("delivery-details")
    .getByRole("button", { name: "Review delivery settings" })
    .click();
  const settings = page.getByTestId("settings-dialog");
  await expect(settings).toBeVisible();
  await page.evaluate(async (account) => {
    const scope = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke(
          command: string,
          args: Record<string, unknown>,
        ): Promise<unknown>;
      };
      __mockEmit(event: string, payload: unknown): void;
      __mockSetDelivery(account: string, id: string, status: string): void;
    };
    const rows = (await scope.__TAURI_INTERNALS__.invoke(
      "owner_account_history",
      { owner: "u_self", account, limit: 500 },
    )) as { id: string }[];
    const identity = (await scope.__TAURI_INTERNALS__.invoke(
      "owner_node_identity",
      { owner: "u_self" },
    )) as Record<string, string>;
    scope.__mockSetDelivery(account, rows[rows.length - 1].id, "delivered");
    scope.__mockEmit("node-state-changed", { ...identity, kind: "delivery" });
  }, BOB.account);
  await expect(trigger).toHaveCount(0);
  await expect(settings).toBeVisible();
  await settings.press("Escape");
  await expect(settings).toBeHidden();
  await expect(page.getByTestId("chat-shell")).toBeFocused();
  await page.getByTestId("composer-input").fill("Retire recovery on logout");
  await page.getByTestId("composer-send").click();
  const next = page
    .getByTestId("message-bubble")
    .filter({ hasText: "Retire recovery on logout" })
    .getByTestId("delivery-details-trigger");
  await next.focus();
  await next.press("Enter");
  await page
    .getByTestId("delivery-details")
    .getByRole("button", { name: "Review delivery settings" })
    .click();
  await expect(settings).toBeVisible();
  await page.evaluate(async () => {
    const modulePath = "/src/store/auth.ts";
    const { useAuth } = await import(/* @vite-ignore */ modulePath);
    await useAuth.getState().logout();
  });
  await expect(settings).toBeHidden();
  await expect(page.getByTestId("chat-shell")).toHaveCount(0);
});

test("channel acceptance reconciles repeated text once and confirmed post-office custody clears the waiting indicator", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId("conversation-row-chan_team_dddd4444").click();
  await page.evaluate(() => {
    const w = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke: (
          cmd: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
      __channelCustody: boolean;
    };
    const original = w.__TAURI_INTERNALS__.invoke;
    w.__channelCustody = false;
    w.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
      if (cmd === "send_channel_message")
        throw new Error("Legacy fanout IPC must not gate local acceptance");
      if (cmd === "channel_custody_statuses")
        return (args.ids as string[]).map((id) => ({
          id,
          replicas: 0,
          post_offices: w.__channelCustody ? 1 : 0,
        }));
      return original(cmd, args);
    };
  });
  for (let i = 0; i < 2; i++) {
    await page.getByTestId("composer-input").fill("same channel text");
    await page.getByTestId("composer-send").click();
  }
  const bubbles = page
    .getByTestId("message-bubble")
    .filter({ hasText: "same channel text" });
  await expect(bubbles).toHaveCount(2);
  await expect(bubbles.filter({ hasText: "sending…" })).toHaveCount(0);
  await expect(bubbles.locator('[data-custody="0"]')).toHaveCount(2);
  await page.evaluate(() => {
    (window as unknown as { __channelCustody: boolean }).__channelCustody =
      true;
  });
  await expect(bubbles.locator('[data-custody="1"]')).toHaveCount(2);
  await expect(
    bubbles.getByRole("button", {
      name: "Post office confirmed a stored copy",
    }),
  ).toHaveCount(2);
  await expect(bubbles).toHaveCount(2);
});

test("linked-device channel history waits for copy confirmation before showing a check", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate(() => {
    const scope = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke(
          command: string,
          args: Record<string, unknown>,
        ): Promise<unknown>;
      };
      __linkedCopyConfirmed: boolean;
    };
    const original = scope.__TAURI_INTERNALS__.invoke;
    scope.__linkedCopyConfirmed = false;
    scope.__TAURI_INTERNALS__.invoke = async (command, args) => {
      if (command === "channel_custody_statuses")
        return scope.__linkedCopyConfirmed
          ? [{ id: "sibling-authored", replicas: 1, post_offices: 0 }]
          : [];
      if (command === "channel_history") {
        const history = (await original(command, args)) as unknown[];
        return [
          ...history,
          {
            id: "sibling-authored",
            from_me: true,
            who: "device_linked_sibling",
            text: "Group message synced from my linked device",
            wall_clock: 1_700_000_200_000,
            reply_to: null,
          },
        ];
      }
      return original(command, args);
    };
  });
  await page.getByTestId("conversation-row-chan_team_dddd4444").click();
  const bubble = page
    .getByTestId("message-bubble")
    .filter({ hasText: "Group message synced from my linked device" });
  await expect(bubble.locator('[data-custody="unknown"]')).toBeVisible();
  await expect(bubble.locator("[data-custody]")).toHaveAccessibleName(
    "Copy status unavailable",
  );
  await expect(bubble).not.toContainText("No member copy confirmed");
  await expect(bubble).not.toContainText("✓");
  await expect(bubble.locator("[data-delivery]")).toHaveCount(0);
  await bubble.locator("[data-custody]").focus();
  await expect(bubble.getByTestId("message-status")).toHaveCount(0);
  await bubble.locator("[data-custody]").press("Enter");
  await expect(bubble.getByTestId("message-status")).toContainText(
    "Another linked device may have newer information.",
  );
  await page.evaluate(() => {
    (
      window as unknown as { __linkedCopyConfirmed: boolean }
    ).__linkedCopyConfirmed = true;
  });
  await expect(bubble.locator('[data-custody="1"]')).toBeVisible();
  await expect(
    bubble.getByRole("button", { name: "Last confirmed: 1 member copy" }),
  ).toBeVisible();
  await expect(bubble.locator("[data-status-count]")).toHaveCount(0);
  await expect(bubble.getByTestId("message-status")).toHaveCount(0);
  await expect(bubble.locator("[data-delivery]")).toHaveCount(0);
});

test("group image record discloses member and post-office copies separately from file bytes", async ({
  page,
}) => {
  await page.setViewportSize({ width: 390, height: 700 });
  await enterChat(page);
  await page.evaluate(() => {
    const scope = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke(
          command: string,
          args: Record<string, unknown>,
        ): Promise<unknown>;
      };
    };
    const original = scope.__TAURI_INTERNALS__.invoke;
    let receiptReads = 0;
    scope.__TAURI_INTERNALS__.invoke = async (command, args) => {
      if (command === "channel_custody_statuses")
        return [{ id: "image-record", replicas: 1, post_offices: 1 }];
      if (command === "file_statuses")
        return [{ file_conv: "image-bytes", done: 0, total: 1, ready: false }];
      if (command === "group_attachment_receipts") {
        receiptReads++;
        return {
          entries:
            receiptReads === 1
              ? []
              : [
                  {
                    device_id: "bob_bbbb2222",
                    ...(receiptReads === 2
                      ? { state: "pending" }
                      : receiptReads === 3
                        ? { state: "accepted" }
                        : {
                            state: "accepted",
                            progress: {
                              done: receiptReads === 4 ? 3 : 6,
                              total: 8,
                            },
                          }),
                  },
                ],
          next_cursor: null,
        };
      }
      if (command === "channel_history")
        return [
          ...((await original(command, args)) as unknown[]),
          {
            id: "image-record",
            from_me: true,
            who: "you",
            text: "",
            wall_clock: 1_700_000_200_000,
            reply_to: null,
            file: {
              file_conv: "image-bytes",
              name: "record-photo.png",
              image_dimensions: [594, 556],
              size: 120,
              mime: "image/png",
              media: true,
            },
          },
        ];
      return original(command, args);
    };
  });
  await page.getByTestId("conversation-row-chan_team_dddd4444").click();
  const bubble = page.getByRole("article", { name: /\[Photo\]/ });
  await expect(bubble.locator("[data-media-frame]")).toBeVisible();
  const frame = await bubble.locator("[data-media-frame]").boundingBox();
  expect(frame!.width).toBeCloseTo(320, 1);
  expect(frame!.height).toBeCloseTo((320 * 556) / 594, 1);
  const member = bubble.getByRole("button", {
    name: "Last confirmed: 1 member copy",
  });
  const office = bubble.getByRole("button", {
    name: "Post office confirmed a stored copy",
  });
  await expect(member).toBeVisible();
  await expect(office).toBeVisible();
  for (const button of [member, office]) {
    await button.focus();
    await button.press("Enter");
    await expect(bubble.getByTestId("message-status")).toContainText(
      "file message record only",
    );
    await expect(bubble.getByTestId("message-status")).toContainText(
      "do not confirm that all image or file bytes are stored",
    );
    await button.press("Escape");
  }
  await page.clock.install();
  const receipts = bubble.locator("details");
  await receipts.locator("summary").click();
  await expect(receipts.getByText("No receipts received yet.")).toBeVisible();
  await page.clock.fastForward(10_500);
  await expect(
    receipts.getByText("Awaiting approval", { exact: true }),
  ).toBeVisible();
  await page.clock.fastForward(3_500);
  await expect(receipts.getByText("Accepted", { exact: true })).toBeVisible();
  await page.clock.fastForward(10_500);
  await expect(receipts.getByText("38%", { exact: true })).toBeVisible();
  await page.clock.fastForward(3_500);
  await expect(receipts.getByText("75%", { exact: true })).toBeVisible();
  await expect(receipts.getByText("Received", { exact: true })).toHaveCount(0);
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= window.innerWidth,
    ),
  ).toBe(true);
});

for (const group of [true, false]) {
  test(`pasted photo stays inline while ${group ? "group" : "private"} submission is held`, async ({
    page,
  }) => {
    await enterChat(page);
    if (group)
      await page.getByTestId("conversation-row-chan_team_dddd4444").click();
    else await openBobDm(page);
    const input = page.getByTestId("composer-input");
    const paste = await input.evaluate(async (element, group) => {
      const host = window as unknown as {
        __mockDeferNext(command: string): void;
      };
      host.__mockDeferNext(
        group ? "owner_submit_account_group_file" : "owner_enqueue_file",
      );
      const canvas = document.createElement("canvas");
      canvas.width = 96;
      canvas.height = 64;
      const blob = await new Promise<Blob>((resolve) =>
        canvas.toBlob((blob) => resolve(blob!)),
      );
      const data = new DataTransfer();
      data.items.add(new File([blob], "inline.png", { type: "image/png" }));
      const event = new ClipboardEvent("paste", {
        bubbles: true,
        cancelable: true,
        clipboardData: data,
      });
      // Firefox drops the supplied files when constructing a synthetic paste.
      if (!event.clipboardData?.files.length) {
        Object.defineProperty(event, "clipboardData", { value: data });
      }
      element.dispatchEvent(event);
      return {
        files: event.clipboardData?.files.length,
        prevented: event.defaultPrevented,
      };
    }, group);
    expect(paste).toEqual({ files: 1, prevented: true });
    await expect(page.getByTestId("composer-pending-files")).toBeVisible();
    await input.press("Enter");
    const pending = page
      .getByRole("log")
      .locator('[data-outgoing-file="pending"]');
    await expect(pending.getByTestId("outgoing-media-preview")).toBeVisible();
    await expect(page.getByTestId("composer-pending-files")).toHaveCount(0);
    await expect(page.getByText("File details pending")).toHaveCount(0);
    await input.fill("next draft");
    await expect(page.getByTestId("composer-send")).toBeEnabled();
    await page.evaluate(() =>
      (
        window as unknown as { __mockReleaseDeferred(): void }
      ).__mockReleaseDeferred(),
    );
    await expect(pending).toHaveCount(0);
    await expect(input).toHaveValue("next draft");
  });
}

test("group history shows one file while both submit and operation status are unavailable", async ({
  page,
}) => {
  await enterChat(page);
  const group = page.getByTestId("conversation-row-chan_team_dddd4444");
  await group.click();
  await page.evaluate(() => {
    const host = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke(
          command: string,
          args: Record<string, unknown>,
        ): Promise<unknown>;
      };
      __releaseUpload(): void;
    };
    const original = host.__TAURI_INTERNALS__.invoke;
    let held = true;
    const gate = new Promise<void>((resolve) => {
      host.__releaseUpload = () => {
        held = false;
        resolve();
      };
    });
    host.__TAURI_INTERNALS__.invoke = async (command, args) => {
      if (command === "plugin:dialog|open") return "/tmp/late-status.mp4";
      if (held && command === "owner_account_group_operation_status")
        return null;
      if (held && command === "owner_list_account_group_operations") return [];
      const result = await original(command, args);
      if (command === "owner_submit_account_group_file") await gate;
      return result;
    };
  });
  await revealComposerAttachments(page);
  await page.getByTestId("composer-attach").click();
  const upload = page
    .getByRole("log")
    .locator('[data-outgoing-file="pending"]');
  await expect(upload).toBeVisible();
  await expandOfflineContacts(page);
  await page.getByTestId("conversation-row-acc_carol_cccc3333").click();
  await expect(upload).toHaveCount(0);
  await group.click();
  const bubble = page
    .getByTestId("message-bubble")
    .filter({ hasText: "late-status.mp4" });
  await expect(bubble.getByText("123 B", { exact: true })).toBeVisible();
  await expect(bubble).toHaveCount(1);
  await expect(upload).toHaveCount(0);
  await expect(page.getByTestId("file-confirmation")).toBeVisible();
  await page.evaluate(() =>
    (window as unknown as { __releaseUpload(): void }).__releaseUpload(),
  );
  await expect(page.getByTestId("file-confirmation")).toHaveCount(0);
  await expect(bubble).toHaveCount(1);
});

test("typed channel File stays pending until canonical metadata commits and original-ID replay stays singular", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId("conversation-row-chan_team_dddd4444").click();
  await page.evaluate(() => {
    const host = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke(
          command: string,
          args: Record<string, unknown>,
        ): Promise<unknown>;
      };
      __mockDeferNext(command: string): void;
      __typedFileArgs?: Record<string, unknown>;
      __groupReceiptReads: Record<string, unknown>[];
    };
    host.__groupReceiptReads = [];
    const original = host.__TAURI_INTERNALS__.invoke;
    host.__TAURI_INTERNALS__.invoke = async (command, args) => {
      if (command === "plugin:dialog|open")
        return "/tmp/account-group-upload.bin";
      if (command === "file_statuses")
        return (args.fileConvs as string[]).map((file_conv) => ({
          file_conv,
          transfer_mode: "encrypted",
          done: 1,
          total: 1,
          ready: true,
        }));
      if (command === "group_attachment_receipts") {
        host.__groupReceiptReads.push(args);
        if ([1, 3].includes(host.__groupReceiptReads.length))
          throw new Error("injected local read failure");
        return args.cursor
          ? {
              entries: [{ device_id: "third-device", state: "declined" }],
              next_cursor: null,
            }
          : {
              entries: [
                { device_id: "bob_bbbb2222", state: "completed" },
                { device_id: "another-device", state: "accepted" },
              ],
              next_cursor: "next-receipt-page",
            };
      }
      if (command === "owner_submit_account_group_file")
        host.__typedFileArgs = { ...args };
      return original(command, args);
    };
    host.__mockDeferNext("owner_submit_account_group_file");
  });
  await revealComposerAttachments(page);
  await page.getByTestId("composer-attach").click();
  const bubble = page
    .getByTestId("message-bubble")
    .filter({ hasText: "account-group-upload.bin" });
  const upload = page
    .getByRole("log")
    .locator('[data-outgoing-file="pending"]');
  await expect(upload).toContainText("account-group-upload.bin");
  await expect(bubble).toHaveCount(1);
  await expect(page.getByTestId("group-upload")).toHaveCount(0);
  await expect(upload.getByRole("progressbar")).toHaveCount(0);
  const progress = (done: number) =>
    page.evaluate((done) => {
      const host = window as unknown as {
        __typedFileArgs: { progressKey: string };
        __mockEmit(name: string, payload: Record<string, unknown>): void;
      };
      host.__mockEmit("file-progress", {
        file_conv: host.__typedFileArgs.progressKey,
        direction: "prepare",
        done,
        total: 4,
      });
    }, done);
  await progress(1);
  const preparation = upload.getByRole("progressbar", { name: /Preparing/ });
  await expect(preparation).toHaveAttribute("aria-valuenow", "25");
  await progress(4);
  await expect(preparation).toHaveCount(0);
  await expect(upload).not.toContainText("File details pending");
  await expect(upload.getByText("0 B", { exact: true })).toHaveCount(0);
  await expect(
    page.getByText(
      "The result is unconfirmed. Check this operation before retrying.",
      { exact: true },
    ),
  ).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "Check status", exact: true }),
  ).toHaveCount(0);
  await page.evaluate(() =>
    (
      window as unknown as { __mockReleaseDeferred(): void }
    ).__mockReleaseDeferred(),
  );
  await expect(upload).toHaveCount(0);
  await expect(bubble).toHaveCount(1);
  await expect(bubble.getByText("123 B", { exact: true })).toBeVisible();
  const result = await page.evaluate(async () => {
    const host = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke(
          command: string,
          args: Record<string, unknown>,
        ): Promise<unknown>;
      };
      __typedFileArgs: Record<string, unknown>;
    };
    const args = host.__typedFileArgs;
    const replay = (await host.__TAURI_INTERNALS__.invoke(
      "owner_submit_account_group_file",
      args,
    )) as { phase: { kind: string }; primary_event: string };
    const rows = (await host.__TAURI_INTERNALS__.invoke("channel_history", {
      channelId: args.channelId,
    })) as Array<{ id: string; file?: { file_conv: string } }>;
    return {
      operationId: args.operationId,
      phase: replay.phase.kind,
      canonical: rows.filter((row) => row.id === replay.primary_event),
    };
  });
  expect(result.operationId).toMatch(/^[a-f0-9]{64}$/);
  expect(result.phase).toBe("committed");
  expect(result.canonical).toHaveLength(1);
  expect(result.canonical[0].file?.file_conv).toMatch(/^fc_/);
  await expect(bubble).toHaveCount(1);
  const reads = () =>
    page.evaluate(
      () =>
        (
          window as unknown as {
            __groupReceiptReads: Record<string, unknown>[];
          }
        ).__groupReceiptReads,
    );
  await page.setViewportSize({ width: 760, height: 560 });
  const trigger = bubble.getByLabel("Member device receipts");
  const disclosure = bubble
    .locator("details")
    .filter({ has: page.getByLabel("Member device receipts") });
  const transfer = bubble.getByLabel("Transfer details · Encrypted transfer");
  await expect(trigger).toBeVisible();
  await expect(disclosure.getByText("Member device receipts")).toBeHidden();
  await transfer.click();
  await expect(bubble.getByTestId("file-transfer-mode")).toBeVisible();
  expect(await reads()).toHaveLength(0);
  await trigger.focus();
  await trigger.press("Enter");
  await expect(bubble.getByTestId("file-transfer-mode")).toBeHidden();
  await expect(disclosure.getByText("Member device receipts")).toBeVisible();
  await expect(disclosure.getByRole("alert")).toHaveText(
    /Could not load receipts/,
  );
  await disclosure.getByRole("button", { name: "Retry" }).click();
  await expect(disclosure.getByText("Received", { exact: true })).toBeVisible();
  await expect(disclosure.getByText("Accepted", { exact: true })).toBeVisible();
  await expect(disclosure.getByRole("progressbar")).toHaveCount(0);
  expect(
    await disclosure.evaluate(
      (panel) => panel.scrollWidth <= panel.clientWidth,
    ),
  ).toBe(true);
  await disclosure.getByRole("button", { name: "Next page" }).click();
  await expect(disclosure.getByRole("alert")).toBeVisible();
  await disclosure.getByRole("button", { name: "Retry" }).click();
  await expect(disclosure.getByText("Declined", { exact: true })).toBeVisible();
  await expect(
    disclosure.getByRole("button", { name: "Next page" }),
  ).toHaveCount(0);
  await transfer.click();
  await expect(disclosure.getByText("Declined", { exact: true })).toBeHidden();
  await expect(bubble.getByTestId("file-transfer-mode")).toBeVisible();
  expect(await reads()).toEqual(
    [null, null, "next-receipt-page", "next-receipt-page"].map((cursor) => ({
      owner: "u_self",
      fileConv: result.canonical[0].file?.file_conv,
      manifest: result.canonical[0].id,
      cursor,
    })),
  );
});

for (const viewport of [
  { width: 390, height: 560 },
  { width: 1280, height: 720 },
]) {
  for (const [source, label] of [
    ["sender", "Received from the sender"],
    ["member", "Received from another member"],
    ["post_office", "Received from a post office"],
    ["linked_device", "Received from a linked device"],
    [null, "Reception source unknown"],
  ] as const) {
    test(`received-message source ${source ?? "unknown"} stays accessible at ${viewport.width}x${viewport.height}`, async ({
      page,
    }) => {
      await page.setViewportSize(viewport);
      await enterChat(page);
      await page.evaluate((received_via) => {
        const host = window as unknown as {
          __TAURI_INTERNALS__: {
            invoke(
              command: string,
              args: Record<string, unknown>,
            ): Promise<unknown>;
          };
        };
        const original = host.__TAURI_INTERNALS__.invoke;
        host.__TAURI_INTERNALS__.invoke = async (command, args) => {
          if (command === "channel_history")
            return [
              {
                id: "reception-source-example",
                from_me: false,
                who: "bob_bbbb2222",
                text: "Reception source example",
                wall_clock: 1_700_000_200_000,
                reply_to: null,
                file: null,
                recalled: false,
                recalled_text: null,
                sticker: null,
                ...(received_via ? { received_via } : {}),
              },
            ];
          return original(command, args);
        };
      }, source);
      await page.getByTestId("conversation-row-chan_team_dddd4444").click();
      const bubble = page
        .getByTestId("message-bubble")
        .filter({ hasText: "Reception source example" });
      const trigger = bubble.getByTestId("message-source-trigger");
      await expect(trigger).toHaveAccessibleName(label);
      await expect(
        bubble.locator("[data-custody], [data-delivery]"),
      ).toHaveCount(0);
      await expect(bubble.getByTestId("message-time")).toBeVisible();
      await trigger.focus();
      await trigger.press("Enter");
      const details = bubble.getByTestId("message-source");
      await expect(details).toBeVisible();
      await expect(details).toContainText("first reached this device");
      await expect(details).toContainText(
        source ? "file downloads" : "was not recorded",
      );
      const box = await details.boundingBox();
      expect(box).not.toBeNull();
      expect(box!.x).toBeGreaterThanOrEqual(0);
      expect(box!.x + box!.width).toBeLessThanOrEqual(viewport.width);
      await details.press("Escape");
      await expect(details).toHaveCount(0);
      await expect(trigger).toBeFocused();
    });
  }
}

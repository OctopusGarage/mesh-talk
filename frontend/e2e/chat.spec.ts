import { expectMessageHighlight } from "./helpers/message-highlight";
import { selectSettingsCategory } from "./helpers/settings";
import {
  expandOfflineContacts,
  openSidebarMenuAction,
} from "./helpers/sidebar-actions";
import { seedMarketPacks } from "./helpers/packs";
import { test, expect } from "./tauri-mock";
import type { Page } from "@playwright/test";
import {
  waitForChatShell,
  enterChat,
  revealComposerTools,
} from "./helpers/session";

// Stable scenario ids — mirror e2e/tauri-mock.ts.
const BOB = { account: "acc_bob_bbbb2222" };
const CAROL = { account: "acc_carol_cccc3333" };
const CHANNEL = { id: "chan_team_dddd4444" };

async function register(page: Page, user = "tester", path = "/") {
  await page.goto(path);
  await page.getByTestId("login-tab-register").click();
  await page.getByTestId("login-username").fill(user);
  await page.getByTestId("login-password").fill("password123");
  await page.getByTestId("login-submit").click();
}

/** Open Bob's DM and wait for its (seeded) history to render. */
async function openBobDm(page: Page) {
  await page.getByTestId(`conversation-row-${BOB.account}`).click();
  await expect(page.getByTestId("conversation-header")).toBeVisible();
  await expect(
    page.getByRole("log").getByText("hey, welcome to the mesh"),
  ).toBeVisible();
}

test.describe("Mesh-Talk UI flow", () => {
  test("creating an account enters the chat shell directly", async ({
    page,
  }) => {
    await register(page);
    await expect(page.getByTestId("account-protection")).toBeVisible();
    await expect(page.getByTestId("login-form")).toBeHidden();

    await waitForChatShell(page);
    // Identity is present (the glyph + own name), and no blank/black screen regression.
    await expect(page.getByTestId("self-identity")).toBeVisible();
    await expect(page.locator("#root")).not.toBeEmpty();
    await expect(page.getByText("Something went wrong")).toHaveCount(0);
    await expect(page.getByText("Direct messages")).toBeVisible();
  });

  test("post-login view never collapses to a blank/black screen", async ({
    page,
  }) => {
    await enterChat(page, "guard");
    await expect(page.locator("#root")).not.toBeEmpty();
    await waitForChatShell(page);
    await expect(page.getByText("Something went wrong")).toHaveCount(0);
  });

  test("conversation list shows peers with presence; switch DM ↔ channel", async ({
    page,
  }) => {
    await enterChat(page);
    const toggle = page.getByTestId("offline-contacts-toggle");
    const carol = page.getByTestId(`conversation-row-${CAROL.account}`);
    await expect(toggle).toHaveAttribute("aria-expanded", "false");
    await expect(carol).toHaveCount(0);
    await toggle.press("Enter");
    await expect(carol).toBeVisible();
    await toggle.press("Space");
    await expect(carol).toHaveCount(0);
    await expect(
      page.getByTestId(`conversation-row-${BOB.account}`),
    ).toBeVisible();
    await expect(
      page.getByTestId(`conversation-row-${CHANNEL.id}`),
    ).toBeVisible();

    // Open the DM, then switch to the channel — header + history follow.
    await openBobDm(page);
    await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
    await expect(
      page.getByRole("log").getByText("channel kickoff"),
    ).toBeVisible();
    // Back to a DM.
    await expandOfflineContacts(page);
    await page.getByTestId(`conversation-row-${CAROL.account}`).click();
    await expect(page.getByTestId("conversation-empty")).toBeVisible();
  });

  test("compose + send a message shows an optimistic bubble", async ({
    page,
  }) => {
    await enterChat(page);
    await openBobDm(page);
    const box = page.getByTestId("composer-input");
    await box.fill("hello e2e");
    await page.getByTestId("composer-send").click();
    await expect(page.getByRole("log").getByText("hello e2e")).toBeVisible();
    await expect(box).toBeFocused();
  });

  test("drafts stay with their conversation when switching chats", async ({
    page,
  }) => {
    await enterChat(page);
    await openBobDm(page);
    const input = page.getByTestId("composer-input");
    await input.fill("draft for Bob");

    await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
    await expect(input).toHaveValue("");
    await input.fill("draft for team");

    await page.getByTestId(`conversation-row-${BOB.account}`).click();
    await expect(input).toHaveValue("draft for Bob");
    await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
    await expect(input).toHaveValue("draft for team");
  });

  test("reply context does not carry into another conversation", async ({
    page,
  }) => {
    await enterChat(page);
    await openBobDm(page);
    await page.getByTestId("message-bubble").first().hover();
    await page.getByTestId("message-reply").first().click();
    await expect(page.getByTestId("composer-reply-banner")).toBeVisible();

    await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
    await expect(page.getByTestId("composer-reply-banner")).toHaveCount(0);
  });

  test("returning to a conversation restores its reading position", async ({
    page,
  }) => {
    await enterChat(page);
    await openBobDm(page);
    const input = page.getByTestId("composer-input");
    await input.fill(`long-start ${"mesh message ".repeat(500)} long-end`);
    await page.getByTestId("composer-send").click();
    await input.fill("latest-after-reading");
    await page.getByTestId("composer-send").click();

    const log = page.getByRole("log");
    await expect(log.getByText("latest-after-reading")).toBeInViewport();
    await log.hover();
    await page.mouse.wheel(0, -600);
    const jump = page.getByRole("button", { name: "Jump to latest messages" });
    await expect(jump).toBeVisible();
    const before = await log.evaluate((element) => element.scrollTop);
    expect(before).toBeGreaterThan(0);

    await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
    await page.getByTestId(`conversation-row-${BOB.account}`).click();
    await expect(jump).toBeVisible();
    await expect
      .poll(() => log.evaluate((element) => element.scrollTop))
      .toBeGreaterThanOrEqual(before - 2);
    await expect
      .poll(() => log.evaluate((element) => element.scrollTop))
      .toBeLessThanOrEqual(before + 2);
  });

  test("jump to latest reveals a message after an oversized bubble", async ({
    page,
  }) => {
    await enterChat(page);
    await openBobDm(page);
    const box = page.getByTestId("composer-input");
    await box.fill(`long-start ${"mesh message ".repeat(500)} long-end`);
    await page.getByTestId("composer-send").click();
    await box.fill("latest-after-long-message");
    await page.getByTestId("composer-send").click();

    const log = page.getByRole("log");
    await log.evaluate((element) => {
      element.scrollTop = element.scrollHeight;
    });
    await expect(
      page.getByRole("log").getByText("latest-after-long-message"),
    ).toBeInViewport();
    await expect
      .poll(() =>
        log.evaluate((element) => element.scrollHeight - element.clientHeight),
      )
      .toBeGreaterThan(48);
    // Use a reader's wheel gesture so Virtuoso receives the scroll interaction
    // before the jump control is clicked.
    await log.hover();
    await page.mouse.wheel(0, -10_000);
    await expect
      .poll(() =>
        log.evaluate(
          (element) =>
            element.scrollHeight - element.clientHeight - element.scrollTop,
        ),
      )
      .toBeGreaterThan(48);
    const jump = page.getByRole("button", { name: "Jump to latest messages" });
    await expect(jump).toBeVisible();
    await jump.click();
    await expect(
      page.getByRole("log").getByText("latest-after-long-message"),
    ).toBeInViewport();
    await expect
      .poll(() =>
        log.evaluate(
          (element) =>
            element.scrollHeight - element.clientHeight - element.scrollTop,
        ),
      )
      .toBeLessThan(48);

    await log.hover();
    await page.mouse.wheel(0, -10_000);
    await expect(jump).toBeVisible();
    await box.fill("sent while reading history");
    await box.press("Shift+Enter");
    await expect(jump).toBeVisible();
    await box.press("Enter");
    await expect(
      log.getByText("sent while reading history", { exact: true }),
    ).toBeInViewport();
    await expect(jump).toBeHidden();
  });

  test("initial variable-height history keeps latest navigation available across resize", async ({
    page,
  }) => {
    await enterChat(page);
    await page.evaluate(({ account }) => {
      const inject = (
        window as unknown as {
          __mockInject: (
            conversation: string,
            text: string,
            who: string,
            metadata: { id: string },
          ) => void;
        }
      ).__mockInject;
      // Populate backend history before opening: Virtuoso must measure a cold
      // list with oversized multilingual rows, without a reader scroll event.
      for (let i = 0; i < 4; i++)
        inject(
          `acc:${account}`,
          `hydrated-long-${i} ${"mesh消息🙂 café ".repeat(180)}`,
          "bob",
          { id: `hydrated-long-${i}` },
        );
      inject(`acc:${account}`, "latest-hydrated-tail", "bob", {
        id: "hydrated-tail",
      });
    }, BOB);
    await page.getByTestId(`conversation-row-${BOB.account}`).click();
    const log = page.getByRole("log");
    const tail = log.getByText("latest-hydrated-tail", { exact: true });
    const jump = page.getByTestId("jump-to-latest");
    const revealLatest = async () => {
      await expect
        .poll(() =>
          log.evaluate((element) => {
            const bounds = element.getBoundingClientRect();
            const row = [
              ...element.querySelectorAll('[data-testid="message-bubble"]'),
            ].find((bubble) =>
              bubble.textContent?.includes("latest-hydrated-tail"),
            );
            const rect = row?.getBoundingClientRect();
            const button = document
              .querySelector('[data-testid="jump-to-latest"]')
              ?.getBoundingClientRect();
            return (
              (!!rect &&
                rect.bottom > bounds.top &&
                rect.top < bounds.bottom) ||
              (!!button && button.width > 0 && button.height > 0)
            );
          }),
        )
        .toBe(true);
      if (await jump.isVisible()) {
        try {
          await jump.click({ timeout: 1000 });
        } catch {
          // Live-edge correction can remove the control between observation
          // and click. Accept that race only when the actual tail is visible.
          await expect(tail).toBeInViewport();
        }
      }
      await expect(tail).toBeInViewport();
    };
    await revealLatest();
    await expect
      .poll(() =>
        log.evaluate((element) => element.scrollHeight - element.clientHeight),
      )
      .toBeGreaterThan(48);
    // Actual layout reflows the long rows. No scrollTop assignment, fabricated
    // scroll event, or virtualizer stub supplies the expected movement.
    await page.setViewportSize({ width: 760, height: 520 });
    await revealLatest();
    await page.setViewportSize({ width: 1280, height: 720 });
    await revealLatest();
  });

  test("Enter sends, Shift+Enter inserts a newline", async ({ page }) => {
    await enterChat(page);
    await openBobDm(page);
    const box = page.getByTestId("composer-input");

    // Shift+Enter must NOT send — it adds a newline and the text stays in the box.
    await box.fill("line one");
    await box.press("Shift+Enter");
    await box.pressSequentially("line two");
    await expect(box).toHaveValue("line one\nline two");

    // Enter sends and clears the composer.
    await box.press("Enter");
    await expect(box).toHaveValue("");
    await expect(page.getByRole("log").getByText("line one")).toBeVisible();
  });

  test("URLs in messages render as clickable links", async ({ page }) => {
    await enterChat(page);
    await openBobDm(page);
    await page.evaluate(() => {
      const tauri = (
        window as unknown as {
          __TAURI_INTERNALS__: {
            invoke: (
              cmd: string,
              args: Record<string, unknown>,
            ) => Promise<unknown>;
          };
        }
      ).__TAURI_INTERNALS__;
      const invoke = tauri.invoke.bind(tauri);
      (window as unknown as { __openedUrls: string[] }).__openedUrls = [];
      tauri.invoke = async (cmd, args) => {
        if (cmd === "plugin:opener|open_url")
          (window as unknown as { __openedUrls: string[] }).__openedUrls.push(
            String(args.url),
          );
        return invoke(cmd, args);
      };
    });
    const box = page.getByTestId("composer-input");
    await box.fill("visit https://example.com today");
    await page.getByTestId("composer-send").click();
    const link = page.getByRole("link", { name: "https://example.com" });
    await expect(link).toBeVisible();
    const appUrl = page.url();
    await link.click();
    await expect
      .poll(() =>
        page.evaluate(
          () => (window as unknown as { __openedUrls: string[] }).__openedUrls,
        ),
      )
      .toEqual(["https://example.com"]);
    await expect(page).toHaveURL(appUrl);
  });

  test("emoji picker inserts into the composer", async ({ page }) => {
    await enterChat(page);
    await openBobDm(page);
    await revealComposerTools(page);
    await page.getByTestId("composer-emoji").click();
    await expect(page.getByTestId("emoji-picker")).toBeVisible();
    await page.getByTestId("emoji-option-🎉").click();
    await expect(page.getByTestId("composer-input")).toHaveValue("🎉");
  });

  test("screenshot button opens a two-option menu and captures", async ({
    page,
    context,
  }) => {
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    await enterChat(page);
    await openBobDm(page);
    // The screenshot button lives in the composer toolbar.
    await revealComposerTools(page);
    await page.getByTestId("composer-screenshot").click();
    // The menu offers both capture modes.
    await expect(page.getByTestId("screenshot-menu")).toBeVisible();
    await expect(page.getByTestId("screenshot-now")).toBeVisible();
    await expect(page.getByTestId("screenshot-hidden")).toBeVisible();
    // Capture opens the editor; the screenshot is sent only after region selection
    // and an explicit Send action.
    await page.getByTestId("screenshot-now").click();
    await expect(page.getByTestId("screenshot-menu")).toHaveCount(0);
    await expect(page.getByTestId("screenshot-editor")).toBeVisible();
    await expect(page.getByTestId("screenshot-send")).toBeDisabled();
    await expect(page.getByRole("article", { name: /\[Photo\]/ })).toHaveCount(
      0,
    );
    await page
      .getByTestId("screenshot-canvas")
      .dragTo(page.getByTestId("screenshot-canvas"), {
        sourcePosition: { x: 10, y: 10 },
        targetPosition: { x: 80, y: 60 },
      });
    await expect(page.getByTestId("screenshot-send")).toBeEnabled();
    await page.getByRole("button", { name: "Draw", exact: true }).click();
    await page
      .getByTestId("screenshot-canvas")
      .dragTo(page.getByTestId("screenshot-canvas"), {
        sourcePosition: { x: 25, y: 25 },
        targetPosition: { x: 60, y: 45 },
      });
    await page.getByTestId("screenshot-send").click();
    await expect(page.getByTestId("composer-pending-files")).toContainText(
      /screenshot-\d+\.png/,
    );
    await page.getByTestId("composer-send").click();
    await expect(page.getByTestId("screenshot-editor")).toHaveCount(0);
    await expect(
      page.getByRole("article", { name: /\[Photo\]/ }),
    ).toBeVisible();
    const crop = await page.evaluate(() => {
      const bytes = (window as unknown as { __lastWrittenFileBytes?: number[] })
        .__lastWrittenFileBytes;
      if (!bytes) return null;
      const view = new DataView(new Uint8Array(bytes).buffer);
      return { width: view.getUint32(16), height: view.getUint32(20) };
    });
    expect(crop).toEqual({ width: 70, height: 50 });
    await expect(page.getByText("Something went wrong")).toHaveCount(0);

    // The "hide window & capture" mode also runs cleanly.
    await revealComposerTools(page);
    await page.getByTestId("composer-screenshot").click();
    await expect(page.getByTestId("screenshot-hidden")).toBeVisible();
    await page.getByTestId("screenshot-hidden").click();
    await expect(page.getByTestId("screenshot-menu")).toHaveCount(0);
    await expect(page.getByTestId("screenshot-editor")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("screenshot-editor")).toHaveCount(0);
    await expect(page.getByText("Something went wrong")).toHaveCount(0);
  });

  test("unavailable screen capture cannot be opened", async ({ page }) => {
    await enterChat(page, "tester", "/?data=screenshot-unavailable");
    await openBobDm(page);
    await revealComposerTools(page);
    await expect(page.getByTestId("composer-screenshot")).toBeDisabled();
  });

  test("screenshot stays staged when sending fails", async ({
    page,
    context,
  }) => {
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    await enterChat(page, "tester", "/?data=screenshot-write-fails");
    await openBobDm(page);
    await revealComposerTools(page);
    await page.getByTestId("composer-screenshot").click();
    await page.getByTestId("screenshot-now").click();
    await expect(page.getByTestId("screenshot-editor")).toBeVisible();
    await page
      .getByTestId("screenshot-canvas")
      .dragTo(page.getByTestId("screenshot-canvas"), {
        sourcePosition: { x: 10, y: 10 },
        targetPosition: { x: 80, y: 60 },
      });
    await page.getByTestId("screenshot-send").click();
    await expect(page.getByTestId("composer-pending-files")).toContainText(
      /screenshot-\d+\.png/,
    );
    await page.getByTestId("composer-send").click();
    await expect(page.getByTestId("composer").getByRole("alert")).toBeVisible();
    await expect(page.getByTestId("composer-pending-files")).toContainText(
      /screenshot-\d+\.png/,
    );
    await expect(page.getByTestId("screenshot-editor")).toHaveCount(0);
  });

  test("add an emoji reaction and see the chip", async ({ page }) => {
    await enterChat(page);
    await openBobDm(page);
    // React to the first (seeded) incoming message.
    const firstBubble = page.getByTestId("message-bubble").first();
    await firstBubble.hover();
    await expect(firstBubble.getByTestId("message-react")).toHaveCount(0);
    await firstBubble.locator("[data-context-menu]").click({ button: "right" });
    await page.getByTestId("msg-react").click();
    await expect(page.getByTestId("reaction-picker")).toBeVisible();
    await page.getByTestId("reaction-option-🔥").click();
    await expect(page.getByTestId("reaction-chip").first()).toBeVisible();
    await expect(page.getByTestId("reaction-chip").first()).toContainText("🔥");
  });

  test("right-click a message bubble opens the context menu; Copy works", async ({
    page,
    context,
  }) => {
    // The custom menu calls navigator.clipboard.writeText — grant it in headless Chromium.
    await context.grantPermissions(["clipboard-read", "clipboard-write"]);
    await enterChat(page);
    await openBobDm(page);

    const firstBubble = page.getByTestId("message-bubble").first();
    const menuTarget = firstBubble.locator("[data-context-menu]").first();
    await menuTarget.focus();
    await menuTarget.press("Shift+F10");
    await expect(page.getByTestId("message-context-menu")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(menuTarget).toBeFocused();
    await firstBubble.hover();
    const moreActions = firstBubble.getByTestId("message-more");
    await moreActions.click();
    await expect(page.getByTestId("msg-copy")).toBeVisible();
    await page.keyboard.press("Escape");
    await expect(moreActions).toBeFocused();
    const text = firstBubble.locator("[data-selection-source]").first();
    await text.evaluate((node) => {
      const leaf = node.firstChild!;
      window.getSelection()!.setBaseAndExtent(leaf, 0, leaf, 3);
    });
    await menuTarget.press("Shift+F10");
    const menu = page.getByTestId("message-context-menu");
    await expect(menu.getByRole("menuitem", { name: /^Copy/ })).toHaveCount(1);
    await page.getByTestId("msg-copy").click({ timeout: 5000 });
    expect(await page.evaluate(() => navigator.clipboard.readText())).toBe(
      "hey",
    );
    await page.evaluate(() => window.getSelection()?.removeAllRanges());
    // Right-click the bubble → our custom in-app menu opens (not the browser menu).
    await firstBubble
      .getByText("hey, welcome to the mesh")
      .click({ button: "right" });
    await expect(page.getByTestId("message-context-menu")).toBeVisible();
    const copy = page.getByTestId("msg-copy");
    await expect(copy).toHaveText("Copy");
    await expect(menu.getByRole("menuitem", { name: /^Copy/ })).toHaveCount(1);
    await expect(
      menu.locator('[data-testid="msg-reply"] .lucide-corner-up-left'),
    ).toBeVisible();
    await expect(
      menu.locator('[data-testid="msg-forward"] .lucide-corner-up-right'),
    ).toBeVisible();
    await expect(page.getByTestId("msg-reply")).toBeVisible();
    await expect(page.getByTestId("msg-react")).toBeVisible();

    // Copy puts the message text on the clipboard and closes the menu — no error.
    await copy.click();
    await expect(page.getByTestId("message-context-menu")).toHaveCount(0);
    const clip = await page.evaluate(() => navigator.clipboard.readText());
    expect(clip).toBe("hey, welcome to the mesh");
    await expect(page.getByText("Something went wrong")).toHaveCount(0);

    // Reply from the context menu opens the composer reply banner.
    await firstBubble
      .getByText("hey, welcome to the mesh")
      .click({ button: "right" });
    const composer = page.getByTestId("composer-input");
    await page.getByTestId("msg-reply").click();
    await expect(page.getByTestId("composer-reply-banner")).toBeVisible();
    await expect(composer).toBeFocused();
    await composer.fill("Keep the draft");
    await page.getByRole("button", { name: "Cancel reply" }).click();
    await expect(composer).toBeFocused();
    await expect(composer).toHaveValue("Keep the draft");
  });

  test("@-mention autocomplete inserts a mention", async ({ page }) => {
    await enterChat(page);
    // The channel has members (bob, carol) to mention.
    await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
    await expect(
      page.getByRole("log").getByText("channel kickoff"),
    ).toBeVisible();
    const box = page.getByTestId("composer-input");
    await box.fill("@ca");
    await expect(page.getByTestId("mention-popover")).toBeVisible();
    await page.getByTestId("mention-option-carol").click();
    await expect(box).toHaveValue("@carol ");
  });

  test("follow-ups keep the draft, open the original across chats and support reply, completion and undo", async ({
    page,
  }) => {
    await enterChat(page);
    await openBobDm(page);
    const message = page
      .getByRole("log")
      .getByTestId("message-bubble")
      .filter({ hasText: "hey, welcome to the mesh" });
    const flag = message.getByTestId("message-flag");
    const toggle = page.getByTestId("follow-ups-toggle");
    const composer = page.getByTestId("composer-input");
    await expect(toggle).toHaveCount(0);
    await composer.fill("unfinished thought");
    await message.hover();
    await flag.click();
    await expect(flag).toHaveAttribute("aria-pressed", "true");
    await expect(toggle).toHaveAccessibleName("Follow-ups");
    await expect(toggle).toHaveText("");
    await expect(composer).toBeFocused();
    await expect(composer).toHaveValue("unfinished thought");
    await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
    await expect(
      page.getByRole("log").getByText("channel kickoff"),
    ).toBeVisible();
    await toggle.click();
    const item = page.getByTestId("follow-up-open");
    await expect(item).toContainText("hey, welcome to the mesh");
    await expectMessageHighlight(page, "65".padStart(64, "0"), () =>
      item.click(),
    );
    await expect(item).toHaveAttribute("aria-current", "true");
    await expect(composer).toHaveValue("unfinished thought");
    await message.hover();
    await message.getByTestId("message-reply").click();
    await expect(page.getByTestId("composer-reply-banner")).toContainText(
      "hey, welcome to the mesh",
    );
    await page.getByTestId("follow-up-done").click();
    await expect(item).toHaveCount(0);
    await expect(toggle).toHaveCount(0);
    await expect(page.getByTestId("conversation-nav")).toBeVisible();
    await page.getByRole("button", { name: "Undo", exact: true }).click();
    await expect(toggle).toHaveAttribute("aria-pressed", "false");
    await toggle.click();
    await expect(item).toContainText("hey, welcome to the mesh");
    await expect(flag).toHaveAttribute("aria-pressed", "true");
    // The row spans the log. Only the bubble owns the context menu.
    await message.locator("[data-context-menu]").click({ button: "right" });
    const menu = page.getByTestId("message-context-menu");
    await expect(menu).toBeVisible();
    const done = menu.getByTestId("msg-flag");
    await expect(done).toHaveAccessibleName("Mark as done");
    await done.click();
    await expect(item).toHaveCount(0);
    await expect(toggle).toHaveCount(0);
    await expect(message).toBeVisible();
  });

  test("reply-to shows the banner and the parent snippet", async ({ page }) => {
    await enterChat(page);
    await openBobDm(page);
    const firstBubble = page.getByTestId("message-bubble").first();
    await firstBubble.hover();
    await firstBubble.getByTestId("message-reply").click();
    // Composer banner appears referencing the parent.
    await expect(page.getByTestId("composer-reply-banner")).toBeVisible();
    await expect(page.getByTestId("composer-reply-banner")).toContainText(
      "hey, welcome to the mesh",
    );
    // Send the reply; the new bubble carries a parent snippet.
    await page.getByTestId("composer-input").fill("replying now");
    await page.getByTestId("composer-send").click();
    await expect(page.getByRole("log").getByText("replying now")).toBeVisible();
    await expect(
      page.getByTestId("message-parent-snippet").first(),
    ).toBeVisible();
    const quote = page.getByTestId("message-parent-snippet").first();
    await expect(quote).toHaveRole("button");
    await quote.focus();
    const parentId = await firstBubble
      .locator("xpath=..")
      .getAttribute("data-message-id");
    expect(parentId).not.toBeNull();
    await expectMessageHighlight(page, parentId!, () =>
      page.keyboard.press("Enter"),
    );
  });

  test("Find preserves the composer selection and belongs to the top dialog", async ({
    page,
  }) => {
    await enterChat(page);
    await page.getByTestId(`conversation-row-${BOB.account}`).click();
    const composer = page.getByTestId("composer-input");
    await composer.fill("continue this draft");
    await composer.evaluate((el) =>
      (el as HTMLTextAreaElement).setSelectionRange(3, 8),
    );
    const find = (await page.evaluate(() =>
      /Mac OS X|Macintosh/i.test(navigator.userAgent),
    ))
      ? "Meta+f"
      : "Control+f";
    await composer.press(find);
    const query = page.getByTestId("search-input");
    await expect(query).toBeFocused();
    await query.fill("welcome");
    await query.press(find);
    await expect(page.getByRole("dialog")).toHaveCount(1);
    expect(
      await query.evaluate((el) => (el as HTMLInputElement).selectionEnd),
    ).toBe(7);
    await query.press("Escape");
    await expect(composer).toBeFocused();
    await expect(composer).toHaveValue("continue this draft");
    expect(
      await composer.evaluate((el) => [
        (el as HTMLTextAreaElement).selectionStart,
        (el as HTMLTextAreaElement).selectionEnd,
      ]),
    ).toEqual([3, 8]);
    await page.getByTestId("open-profile").click();
    await page.keyboard.press(find);
    await expect(page.getByTestId("profile-dialog")).toBeVisible();
    await expect(page.getByTestId("search-dialog")).toHaveCount(0);
  });

  test("search opens, queries, shows results, and navigates", async ({
    page,
  }) => {
    await enterChat(page);
    await page.getByTestId("sidebar-action-search").click();
    await expect(page.getByTestId("search-dialog")).toBeVisible();
    await page.getByTestId("search-input").fill("welcome");
    const result = page.getByTestId("search-result").first();
    await expect(result).toBeVisible();
    // The first seeded Bob message uses canonical hex event ID 101 (0x65).
    await expectMessageHighlight(page, "65".padStart(64, "0"), () =>
      result.click(),
    );
    // Navigated into the conversation containing the hit.
    await expect(page.getByTestId("conversation-header")).toBeVisible();
    await expect(
      page.getByTestId("message-bubble").getByText("hey, welcome to the mesh"),
    ).toBeVisible();
  });

  test("search opens the selected identical message in bounded older context", async ({
    page,
  }) => {
    await page.setViewportSize({ width: 760, height: 520 });
    await enterChat(page);
    await page.evaluate(() => {
      const inject = (
        window as unknown as {
          __mockInject: (
            conv: string,
            text: string,
            who: string,
            metadata?: { id?: string; wall_clock?: number },
          ) => void;
        }
      ).__mockInject;
      const message = "Earlier notes. ".repeat(60) + "identical search phrase";
      for (const id of ["exact-one", "exact-two"])
        inject("acc:acc_bob_bbbb2222", message, "bob", {
          id,
          wall_clock: 1_700_000_000_000,
        });
      for (let i = 0; i < 240; i++)
        inject("acc:acc_bob_bbbb2222", `recent filler ${i}`, "bob");
    });
    await page.getByTestId("sidebar-action-search").click();
    await page.getByTestId("search-input").fill("identical search phrase");
    await expect(page.getByTestId("search-result")).toHaveCount(2);
    await expect(
      page.getByTestId("search-result").first().locator("mark"),
    ).toBeInViewport({ ratio: 1 });
    await expectMessageHighlight(
      page,
      "exact-two",
      () => page.getByTestId("search-result").nth(1).click(),
      "exact-one",
    );
    const selected = page.locator('[data-message-id="exact-two"]');
    await expect(selected).toBeInViewport();
    await expect(page.locator('[data-message-id="exact-one"]')).not.toHaveClass(
      /bg-signal/,
    );
    await expect(page.getByRole("log")).not.toContainText("recent filler 239");
    await page
      .getByRole("button", { name: "Jump to latest messages", exact: true })
      .first()
      .click();
    await expect(page.getByRole("log")).toContainText("recent filler 239");
    // Search again while the same conversation already owns a mounted viewport.
    await page.getByTestId("sidebar-action-search").click();
    await expect(page.getByTestId("search-result")).toHaveCount(2);
    await expectMessageHighlight(
      page,
      "exact-one",
      () => page.getByTestId("search-result").nth(0).click(),
      "exact-two",
    );
    await expect(page.locator('[data-message-id="exact-one"]')).toBeVisible();
    const composer = page.getByTestId("composer-input");
    await composer.fill("sent from search history");
    await composer.press("Enter");
    await expect(
      page
        .getByRole("log")
        .getByText("sent from search history", { exact: true }),
    ).toBeInViewport();
  });

  test("unavailable exact search context stays in the dialog with useful feedback", async ({
    page,
  }) => {
    await enterChat(page);
    await page.getByTestId("sidebar-action-search").click();
    await page.getByTestId("search-input").fill("welcome");
    await expect(page.getByTestId("search-result")).toHaveCount(1);
    await page.evaluate(() =>
      (
        window as unknown as { __mockFailNext: (command: string) => void }
      ).__mockFailNext("owner_search_context"),
    );
    await page.getByTestId("search-result").click();
    await expect(page.getByTestId("search-dialog")).toBeVisible();
    await expect(page.getByRole("alert")).toContainText(
      "This message is no longer available",
    );
  });

  test("search failure offers retry and never exposes stale results", async ({
    page,
  }) => {
    await enterChat(page);
    await page.getByTestId("sidebar-action-search").click();
    await page.evaluate(() => {
      (
        window as unknown as { __mockFailNext: (command: string) => void }
      ).__mockFailNext("owner_search_recent");
    });
    await page.getByTestId("search-input").fill("welcome");
    await expect(page.getByRole("alert")).toContainText(
      "Search could not finish",
    );
    await expect(page.getByTestId("search-result")).toHaveCount(0);
    await page
      .getByRole("alert")
      .getByRole("button", { name: "Retry" })
      .click();
    await expect(page.getByTestId("search-result")).toHaveCount(1);
  });

  test("group history silently recovers from changing checkpoints", async ({
    page,
  }) => {
    await enterChat(page);
    await page.evaluate(() => {
      const host = window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (cmd: string, args: unknown) => Promise<unknown>;
        };
      };
      const ipc = host.__TAURI_INTERNALS__;
      const invoke = ipc.invoke.bind(ipc);
      let attempts = 0;
      ipc.invoke = async (cmd, args) => {
        if (cmd === "channel_history" && ++attempts <= 2)
          throw { kind: "history-pending", message: "Updating" };
        return invoke(cmd, args);
      };
      const observer = new MutationObserver(() => {
        if (
          document.querySelector(
            '[role="alert"], [data-testid="history-refresh-issue"]',
          )
        )
          document.body.dataset.historyFlash = "true";
      });
      observer.observe(document.body, { childList: true, subtree: true });
    });
    await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
    const box = page.getByTestId("composer-input");
    await box.fill("draft during recovery");
    await expect(
      page.getByRole("log").getByText("channel kickoff"),
    ).toBeVisible();
    await expect(box).toHaveValue("draft during recovery");
    await expect(box).toBeFocused();
    await expect(page.locator("body")).not.toHaveAttribute(
      "data-history-flash",
      "true",
    );
  });

  test("group history refresh keeps the message log and composer usable", async ({
    page,
  }) => {
    await enterChat(page);
    await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
    const log = page.getByRole("log");
    await expect(log.getByText("channel kickoff")).toBeVisible();
    const box = page.getByTestId("composer-input");
    await box.fill("still typing");
    await page.evaluate((channel_id) => {
      const host = window as unknown as {
        __mockEmit: (name: string, event: unknown) => void;
        __mockFailNext: (cmd: string) => void;
      };
      host.__mockFailNext("channel_history");
      host.__mockEmit("channel-message", {
        channel_id,
        channel_name: "team",
        from: "device_bob_2222",
        text: "late",
        reply_to: null,
        event_id: "late",
        arrival_kind: "catch_up",
        received_at: Date.now(),
        batch_complete: false,
      });
    }, CHANNEL.id);
    const issue = page.getByTestId("history-refresh-issue");
    await expect(issue).toBeVisible();
    await expect(page.getByRole("alert")).toHaveCount(0);
    await expect(log.getByText("channel kickoff")).toBeVisible();
    await expect(box).toBeFocused();
    const bounds = await issue.boundingBox();
    expect(bounds!.y + bounds!.height).toBeLessThanOrEqual(
      (await log.boundingBox())!.y,
    );
    await issue.getByRole("button", { name: "Retry" }).click();
    await expect(issue).toBeHidden();
    await expect(box).toHaveValue("still typing");
  });

  test("history failure keeps the conversation in a retryable state", async ({
    page,
  }) => {
    await enterChat(page);
    await page.evaluate(() => {
      (
        window as unknown as { __mockFailNext: (command: string) => void }
      ).__mockFailNext("owner_account_history");
    });
    await page.getByTestId(`conversation-row-${BOB.account}`).click();
    await expect(page.getByRole("alert")).toContainText(
      "Conversation history could not load",
    );
    await expect(page.getByTestId("conversation-empty")).toHaveCount(0);
    await page
      .getByRole("alert")
      .getByRole("button", { name: "Retry" })
      .click();
    await expect(
      page.getByRole("log").getByText("hey, welcome to the mesh"),
    ).toBeVisible();
  });

  test("sidebar row arrows do not steal keys from action buttons", async ({
    page,
  }) => {
    await enterChat(page);
    const row = page.getByTestId(`conversation-row-${BOB.account}`);
    const action = page.getByTestId(`conversation-actions-${BOB.account}`);
    await row.focus();
    await page.keyboard.press("ArrowDown");
    await expect(
      page.getByTestId(`conversation-row-${CHANNEL.id}`),
    ).toBeFocused();
    await action.focus();
    await page.keyboard.press("ArrowDown");
    await expect(action).toBeFocused();
  });

  test("sidebar resize persists only the completed drag", async ({ page }) => {
    await enterChat(page);
    const handle = page.getByTestId("sidebar-resize-handle");
    await expect(handle).toHaveAttribute("aria-valuemin", "230");
    await expect(handle).toHaveAttribute("aria-valuemax", "460");
    await expect(handle).toHaveAttribute("aria-valuenow", "284");
    const box = (await handle.boundingBox())!;
    const initial = await page.evaluate(() =>
      localStorage.getItem("mesh-talk-sidebar-width"),
    );
    await page.mouse.move(box.x + box.width / 2, box.y + box.height / 2);
    await page.mouse.down();
    await page.mouse.move(box.x + 80, box.y + box.height / 2);
    const draggedWidth = await page
      .getByTestId("sidebar")
      .evaluate((el) => Number.parseFloat(getComputedStyle(el).width));
    expect(draggedWidth).toBeGreaterThan(284);
    expect(
      await page.evaluate(() =>
        localStorage.getItem("mesh-talk-sidebar-width"),
      ),
    ).toBe(initial);
    await page.mouse.up();
    expect(
      Number(
        await page.evaluate(() =>
          localStorage.getItem("mesh-talk-sidebar-width"),
        ),
      ),
    ).toBe(draggedWidth);
    await expect(handle).toHaveAttribute("aria-valuenow", String(draggedWidth));
    await handle.focus();
    await page.keyboard.press("ArrowLeft");
    await expect(handle).toHaveAttribute(
      "aria-valuenow",
      String(draggedWidth - 16),
    );
    await expect(handle).toHaveAttribute(
      "aria-valuetext",
      `${draggedWidth - 16} px`,
    );
  });

  test("Files tray opens", async ({ page }) => {
    await enterChat(page);
    // "Received files" is a top-level action (not in the overflow menu).
    await page.getByTestId("sidebar-action-files").click();
    await expect(page.getByTestId("files-tray")).toBeVisible();
    await expect(page.getByText("Nothing received yet.")).toBeVisible();
  });

  test("Verify-contact dialog shows the safety number and marks verified", async ({
    page,
  }) => {
    await enterChat(page);
    await openBobDm(page);
    if (!(await page.getByTestId("verify-trigger").isVisible()))
      await page.getByTestId("conversation-more").click();
    await page.getByTestId("verify-trigger").click();
    await expect(page.getByTestId("verify-dialog")).toBeVisible();
    await expect(page.getByTestId("safety-number")).toBeVisible();
    await page.getByTestId("verify-mark-button").click();
    await expect(page.getByTestId("verify-verified-banner")).toBeVisible();

    // Regression: the header shield must reflect "verified" WITHOUT re-opening the dialog.
    // Close it, switch away and back so the dialog re-mounts fresh, and check the trigger.
    await page.keyboard.press("Escape");
    await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
    await expect(page.getByTestId("conversation-header")).toBeVisible();
    await openBobDm(page);
    if (!(await page.getByTestId("verify-trigger").isVisible()))
      await page.getByTestId("conversation-more").click();
    await expect(page.getByTestId("verify-trigger")).toHaveAttribute(
      "data-trust",
      "verified",
    );
    await expect(page.getByTestId("verify-trigger")).toHaveAttribute(
      "aria-label",
      "Safety number verified",
    );
  });

  test("Settings: pick themes (light, oled, brand palette)", async ({
    page,
  }) => {
    await seedMarketPacks(page, ["barcelona", "messi"]);
    await enterChat(page);
    // App boots dark.
    await expect(page.locator("html")).toHaveClass(/dark/);

    await openSidebarMenuAction(page, "sidebar-nav-settings");
    await selectSettingsCategory(page, "appearance");
    await selectSettingsCategory(page, "appearance");
    await expect(page.getByTestId("theme-picker")).toBeVisible();

    await page.getByTestId("theme-light").click();
    await expect(page.locator("html")).not.toHaveClass(/dark/);

    await page.getByTestId("theme-oled").click();
    await expect(page.locator("html")).toHaveClass(/oled/);
    await expect(page.locator("html")).toHaveClass(/dark/);

    // A dark brand palette sets data-palette over the dark base.
    await page.getByTestId("theme-barcelona").click();
    await expect(page.locator("html")).toHaveAttribute(
      "data-palette",
      "barcelona",
    );
    await expect(page.locator("html")).toHaveClass(/dark/);

    // Messi is the light brand palette — data-palette set, but on the LIGHT base.
    await page.getByTestId("theme-messi").click();
    await expect(page.locator("html")).toHaveAttribute("data-palette", "messi");
    await expect(page.locator("html")).not.toHaveClass(/dark/);
  });

  test("Settings: switch language EN ↔ 中文", async ({ page }) => {
    await enterChat(page);
    const sidebar = page.getByTestId("conversation-nav");
    await expect(
      sidebar.getByText("Direct messages", { exact: true }),
    ).toBeVisible();

    await openSidebarMenuAction(page, "sidebar-nav-settings");
    await selectSettingsCategory(page, "appearance");
    const lang = page.getByTestId("settings-language-select");
    await lang.selectOption("zh-Hans");
    await expect(lang).toHaveValue("zh-Hans");
    // Sidebar section label re-renders in Simplified Chinese.
    await expect(sidebar.getByText("私信", { exact: true })).toBeVisible({
      timeout: 15_000,
    });

    await lang.selectOption("en");
    await expect(lang).toHaveValue("en");
    await expect(
      sidebar.getByText("Direct messages", { exact: true }),
    ).toBeVisible({ timeout: 15_000 });
  });

  test("Diagnostics: peers / env / logs / troubleshoot present", async ({
    page,
  }) => {
    await enterChat(page);
    await openSidebarMenuAction(page, "sidebar-nav-connection");
    await expect(page.getByTestId("diagnostics-dialog")).toBeVisible();
    // Overview (default tab) shows the environment facts.
    await expect(page.getByText("This device")).toBeVisible();
    await expect(page.getByText("Environment")).toBeVisible();

    // Peers tab lists the discovered roster.
    await page.getByTestId("diagnostics-tab-peers").click();
    await expect(page.getByText("Discovered peers")).toBeVisible();
    // A discovered peer's address (unique to the peers panel) is shown.
    await expect(page.getByText("192.168.1.20:47100")).toBeVisible();

    // Logs tab.
    await page.getByTestId("diagnostics-tab-logs").click();
    await expect(
      page.getByRole("button", { name: "Reveal logs folder" }),
    ).toBeVisible();

    // Troubleshoot tab.
    await page.getByTestId("diagnostics-tab-help").click();
    await expect(page.getByText("Troubleshoot").first()).toBeVisible();
  });

  test("Link-device dialog opens", async ({ page }) => {
    await enterChat(page);
    await page.getByTestId("sidebar-overflow").click();
    await page.getByTestId("sidebar-action-link").click();
    await page.locator("#link-view-computer").click();
    await expect(page.getByTestId("link-device-dialog")).toBeVisible();
    const linking = page.getByTestId("link-device-dialog");
    await expect(
      linking.getByText("Keep this device’s account", { exact: true }),
    ).toBeVisible();
    await expect(
      linking.getByText("Switch this device to another account", {
        exact: true,
      }),
    ).toBeVisible();
    await expect(linking.getByTestId("link-source-identity")).toContainText(
      "tester",
    );

    // Show the pairing code: the FULL 32-char code must be visible (the user types it on the
    // other device) and must NOT overflow its container — regression for the truncated/
    // overflowing text-xl display.
    await page.getByTestId("link-show-code").click();
    const codeEl = page.getByTestId("pairing-code");
    await expect(codeEl).toBeVisible();
    const shown = (await codeEl.textContent())?.replace(/\s/g, "");
    expect(shown).toBe("0123456789abcdef0123456789abcdef");
    const overflowPx = await codeEl.evaluate(
      (el) => el.scrollWidth - el.clientWidth,
    );
    expect(overflowPx).toBeLessThanOrEqual(1);
  });

  test("pin a contact moves it to the Pinned section", async ({ page }) => {
    await enterChat(page);
    await expandOfflineContacts(page);
    const row = page.getByTestId(`conversation-row-${CAROL.account}`);
    await row.hover();
    await page.getByTestId(`conversation-actions-${CAROL.account}`).click();
    await page.getByTestId(`conversation-pin-${CAROL.account}`).click();
    await expect(row).toBeVisible();
    await expect(page.getByTestId("offline-contacts-toggle")).toHaveCount(0);
    // The "Pinned" section appears.
    await expect(page.getByText("Pinned")).toBeVisible();
  });

  test("simulated inbound message lands in the open conversation", async ({
    page,
  }) => {
    await enterChat(page);
    await openBobDm(page);
    // Persist a new incoming message into the mock store, then emit the inbound event —
    // the active-conversation handler reloads history, which now returns it.
    await page.evaluate(() => {
      const w = window as unknown as Record<string, unknown>;
      (w.__mockInject as (c: string, t: string, who: string) => void)(
        "acc:acc_bob_bbbb2222",
        "ping from bob",
        "device_bob_2222",
      );
      (w.__mockEmit as (e: string, p: unknown) => void)("dm-received", {
        from: "device_bob_2222",
        from_name: "bob",
        text: "ping from bob",
        reply_to: null,
      });
    });
    await expect(
      page.getByRole("log").getByText("ping from bob"),
    ).toBeVisible();
    await expect(page.getByText("Something went wrong")).toHaveCount(0);
  });

  test("sign out returns to the login screen", async ({ page }) => {
    await enterChat(page);
    await page.getByTestId("sidebar-overflow").click();
    await page.getByTestId("sidebar-sign-out").click();
    await expect(page.getByTestId("login-form")).toBeVisible();
    await expect(page.getByTestId("login-submit")).toBeVisible();
  });
});

test("a direct conversation renders completed and interrupted call history", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate((account) => {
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
    const original = ipc.invoke.bind(ipc);
    ipc.invoke = async (cmd, args) => {
      if (cmd !== "owner_account_history" || args.account !== account)
        return original(cmd, args);
      const rows = (await original(cmd, args)) as Array<
        Record<string, unknown>
      >;
      const wall = Date.now();
      return [
        ...rows,
        ...[
          { outgoing: false, video: true, outcome: "completed", seconds: 222 },
          {
            outgoing: true,
            video: false,
            outcome: "interrupted",
            seconds: null,
          },
        ].map((summary, index) => ({
          id: null,
          who: account,
          text: "",
          from_me: summary.outgoing,
          wall_clock: wall + index,
          call: { ...summary, call_id: String(index) },
          reply_to: null,
          recalled: false,
          file: null,
          sticker: null,
        })),
      ];
    };
  }, CAROL.account);
  await expandOfflineContacts(page);
  await page.getByTestId(`conversation-row-${CAROL.account}`).click();
  await expect(
    page.getByRole("log").getByText(/Incoming · Video call · 03:42/),
  ).toBeVisible();
  await expect(
    page.getByRole("log").getByText(/Outgoing · Voice call · Interrupted$/),
  ).toBeVisible();
  await openBobDm(page);
  await expect(page.getByText(/Video call · 03:42/)).toHaveCount(0);
});

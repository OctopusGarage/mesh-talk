import { expandOfflineContacts } from "./helpers/sidebar-actions";
import { test, expect } from "./tauri-mock";
import {
  enterChat,
  revealComposerTools,
  revealComposerAttachments,
  revealComposerCamera,
} from "./helpers/session";

test("protected text stays concealed in bubbles and sidebar, reveals temporarily and hides on blur", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId("conversation-row-acc_bob_bbbb2222").click();
  await revealComposerTools(page);
  await page.getByTestId("composer-protection").click();
  await page.getByTestId("composer-protection-click").click();
  await page.keyboard.press("Escape");
  await page
    .getByTestId("composer-input")
    .fill("Private content for one reveal");
  await page.getByTestId("composer-send").click();
  const bubble = page.getByTestId("protected-message");
  await expect(bubble).toBeVisible();
  await expect(
    page.getByText("Private content for one reveal", { exact: true }),
  ).toHaveCount(0);
  await expect(
    page.getByTestId("conversation-row-acc_bob_bbbb2222"),
  ).not.toContainText("Private content for one reveal");
  await bubble.getByRole("button", { name: "Click to view" }).click();
  await expect(bubble.getByTestId("protected-message-body")).toHaveText(
    "Private content for one reveal",
  );
  await page.screenshot({ path: "test-results/protected-message-visible.png" });
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await expect(bubble.getByTestId("protected-message-body")).toHaveCount(0);
  await expect(
    bubble.getByRole("button", { name: "Click to view" }),
  ).toBeVisible();
});

test("verification cancellation and failure remain concealed, every reveal expires and needs verification again", async ({
  page,
}) => {
  await page.addInitScript(() =>
    Object.defineProperty(navigator, "userAgent", {
      value: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
    }),
  );
  await enterChat(page);
  await page.getByTestId("conversation-row-acc_bob_bbbb2222").click();
  await revealComposerTools(page);
  await page.getByTestId("composer-protection").click();
  await page.getByTestId("composer-protection-authenticate").click();
  await page.getByTestId("composer-input").fill("Verified private text");
  await page.getByTestId("composer-send").click();
  const bubble = page.getByTestId("protected-message");
  await expect(bubble).toBeVisible();
  await bubble.getByRole("button", { name: "Verify and view" }).click();
  await bubble.getByRole("button", { name: "Cancel" }).click();
  await expect(
    bubble.getByRole("button", { name: "Verify and view" }),
  ).toBeFocused();
  await bubble.getByRole("button", { name: "Verify and view" }).click();
  const password = bubble.getByLabel("Password", { exact: true });
  await password.fill("temporary");
  await password.press("Escape");
  const verify = bubble.getByRole("button", { name: "Verify and view" });
  await expect(verify).toBeFocused();
  await verify.click();
  await expect(password).toBeEmpty();
  await password.fill("discarded");
  await page.evaluate(() => {
    window.dispatchEvent(new Event("protected-message-reveal"));
  });
  await expect(bubble.getByLabel("Password", { exact: true })).toHaveCount(0);
  await expect(bubble.getByTestId("protected-message-body")).toHaveCount(0);
  await bubble.getByRole("button", { name: "Verify and view" }).click();
  await bubble.getByLabel("Password", { exact: true }).fill("incorrect");
  await bubble.getByRole("button", { name: "Verify and view" }).click();
  await expect(bubble.getByRole("alert")).toBeVisible();
  await expect(bubble.getByTestId("protected-message-body")).toHaveCount(0);
  await page.clock.install();
  await bubble.getByRole("button", { name: "Verify and view" }).click();
  await bubble.getByLabel("Password", { exact: true }).fill("password123");
  await bubble.getByRole("button", { name: "Verify and view" }).click();
  await expect(bubble.getByTestId("protected-message-body")).toHaveText(
    "Verified private text",
  );
  await page.clock.fastForward(30000);
  await expect(bubble.getByTestId("protected-message-body")).toHaveCount(0);
  await bubble.getByRole("button", { name: "Verify and view" }).click();
  await expect(bubble.getByLabel("Password", { exact: true })).toBeEmpty();
  await bubble.getByLabel("Password", { exact: true }).fill("password123");
  await bubble.getByRole("button", { name: "Verify and view" }).click();
  await expect(bubble.getByTestId("protected-message-body")).toHaveText(
    "Verified private text",
  );
  await expandOfflineContacts(page);
  await page.getByTestId("conversation-row-acc_carol_cccc3333").click();
  await expect(page.getByTestId("protected-message-body")).toHaveCount(0);
});

test("protected composer and concealed bubble fit a narrow conversation", async ({
  page,
}) => {
  await page.setViewportSize({ width: 760, height: 520 });
  await enterChat(page);
  await page.getByTestId("conversation-row-acc_bob_bbbb2222").click();
  await revealComposerTools(page);
  await page.getByTestId("composer-protection").click();
  await page.getByTestId("composer-protection-click").click();
  await revealComposerAttachments(page);
  await expect(page.getByTestId("composer-attach")).toBeDisabled();
  await expect(page.getByTestId("composer-attach-directory")).toBeDisabled();
  await expect(page.getByTestId("composer-mode-encrypted")).toHaveCount(0);
  await expect(page.getByTestId("composer-mode-direct")).toHaveCount(0);
  await expect(page.getByTestId("composer-voice")).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("composer-attachments")).toBeFocused();
  await revealComposerCamera(page);
  await expect(page.getByTestId("composer-image")).toBeEnabled();
  await expect(page.getByTestId("composer-camera")).toBeEnabled();
  await page.keyboard.press("Escape");
  await page.getByTestId("composer-input").fill("Narrow private message");
  await page.getByTestId("composer-send").click();
  await expect(page.getByTestId("protected-message")).toBeVisible();
  expect(
    await page.evaluate(
      () => document.documentElement.scrollWidth <= window.innerWidth,
    ),
  ).toBe(true);
  const bounds = await page.getByTestId("composer").evaluate((dock) => {
    const pane = dock.getBoundingClientRect();
    const input = dock.querySelector("textarea")!.getBoundingClientRect();
    const send = dock
      .querySelector('[data-testid="composer-send"]')!
      .getBoundingClientRect();
    return {
      inputWidth: input.width,
      sendRight: send.right,
      paneRight: pane.right,
      inputLeft: input.left,
      paneLeft: pane.left,
    };
  });
  expect(bounds.inputWidth).toBeGreaterThanOrEqual(160);
  expect(bounds.inputLeft).toBeGreaterThanOrEqual(bounds.paneLeft);
  expect(bounds.sendRight).toBeLessThanOrEqual(bounds.paneRight);
  const bubbleBounds = await page
    .getByTestId("protected-message")
    .boundingBox();
  expect(bubbleBounds!.x).toBeGreaterThanOrEqual(bounds.paneLeft);
  expect(bubbleBounds!.x + bubbleBounds!.width).toBeLessThanOrEqual(
    bounds.paneRight,
  );
  await page.screenshot({
    path: "test-results/protected-message-minimum-window.png",
  });
});

test("keeps a protected draft's mode when switching conversations and returning", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId("conversation-row-acc_bob_bbbb2222").click();
  await revealComposerTools(page);
  await page.getByTestId("composer-protection").click();
  await page.getByTestId("composer-protection-click").click();
  await page
    .getByTestId("composer-input")
    .fill("Protected draft across navigation");
  await expandOfflineContacts(page);
  await page.getByTestId("conversation-row-acc_carol_cccc3333").click();
  await page.getByTestId("conversation-row-acc_bob_bbbb2222").click();
  await expect(page.getByTestId("composer-input")).toHaveValue(
    "Protected draft across navigation",
  );
  await expect(page.getByTestId("composer")).toContainText(
    "Text & images · hides after 30 seconds",
  );
  await page.getByTestId("composer-send").click();
  await expect(page.getByTestId("protected-message")).toBeVisible();
  await expect(
    page.getByText("Protected draft across navigation", { exact: true }),
  ).toHaveCount(0);
});

test("clears accepted protected draft after navigation away and remount before settlement", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId("conversation-row-acc_bob_bbbb2222").click();
  await revealComposerTools(page);
  await page.getByTestId("composer-protection").click();
  await page.getByTestId("composer-protection-click").click();
  await page.getByTestId("composer-input").fill("Deferred protected draft");
  await page.evaluate(() =>
    (
      window as unknown as { __mockDeferNext: (command: string) => void }
    ).__mockDeferNext("owner_enqueue_text"),
  );
  await page.getByTestId("composer-send").click();
  await expandOfflineContacts(page);
  await page.getByTestId("conversation-row-acc_carol_cccc3333").click();
  await page.getByTestId("conversation-row-acc_bob_bbbb2222").click();
  await expect(page.getByTestId("composer-input")).toHaveValue(
    "Deferred protected draft",
  );
  await expect(page.getByTestId("composer-send")).toBeDisabled();
  await page.evaluate(() =>
    (
      window as unknown as { __mockReleaseDeferred: () => void }
    ).__mockReleaseDeferred(),
  );
  await expect(page.getByTestId("composer-input")).toBeEmpty();
  await expect(page.getByTestId("composer")).not.toContainText(
    "Text & images · hides after 30 seconds",
  );
  await page.getByTestId("composer-input").fill("Next ordinary text");
  await expect(page.getByTestId("composer-send")).toBeEnabled();
  await page.getByTestId("composer-send").click();
  await expect(
    page.getByRole("log").getByText("Next ordinary text", { exact: true }),
  ).toBeVisible();
});

test("protected pasted image reveals through a local revocable URL and expires without export", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId("conversation-row-acc_bob_bbbb2222").click();
  await revealComposerTools(page);
  await page.getByTestId("composer-protection").click();
  await page.getByTestId("composer-protection-click").click();
  await page.evaluate(() => {
    const target = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke: (command: string, args?: unknown) => Promise<unknown>;
      };
      __protectedReadCalls: string[];
    };
    target.__protectedReadCalls = [];
    const invoke = target.__TAURI_INTERNALS__.invoke;
    target.__TAURI_INTERNALS__.invoke = (command, args) => {
      if (
        command === "read_media" ||
        command === "read_media_preview" ||
        command === "read_file"
      )
        target.__protectedReadCalls.push(command);
      return invoke(command, args);
    };
  });
  await page.getByTestId("composer-input").evaluate((input) => {
    const canvas = document.createElement("canvas");
    canvas.width = 100;
    canvas.height = 60;
    const context = canvas.getContext("2d")!;
    context.fillStyle = "#227866";
    context.fillRect(0, 0, 100, 60);
    const bytes = Uint8Array.from(
      atob(canvas.toDataURL("image/png").split(",")[1]),
      (char) => char.charCodeAt(0),
    );
    const transfer = new DataTransfer();
    transfer.items.add(new File([bytes], "private.png", { type: "image/png" }));
    input.dispatchEvent(
      new ClipboardEvent("paste", {
        bubbles: true,
        cancelable: true,
        clipboardData: transfer,
      }),
    );
  });
  await expect(page.getByTestId("composer-pending-image")).toBeVisible();
  await page.getByTestId("composer-send").click();
  const bubble = page.getByTestId("protected-message");
  await expect(bubble).toBeVisible();
  await expect(bubble.locator("img")).toHaveCount(0);
  await page.clock.install();
  await bubble.getByRole("button", { name: "Click to view" }).click();
  await expect(
    bubble.getByRole("img", { name: "Protected image" }),
  ).toBeVisible();
  await page.screenshot({ path: "test-results/protected-image-visible.png" });
  const url = await bubble.getByRole("img").getAttribute("src");
  expect(url).toMatch(/^blob:/);
  await page.clock.fastForward(30000);
  await expect(bubble.locator("img")).toHaveCount(0);
  expect(
    await page.evaluate(async (url) => {
      try {
        await fetch(url!);
        return false;
      } catch {
        return true;
      }
    }, url),
  ).toBe(true);
  await bubble.getByRole("button", { name: "Click to view" }).click();
  await expect(bubble.getByRole("img")).toBeVisible();
  expect(
    await page.evaluate(
      () =>
        (window as unknown as { __protectedReadCalls: string[] })
          .__protectedReadCalls,
    ),
  ).toEqual([]);
  await expandOfflineContacts(page);
  await page.getByTestId("conversation-row-acc_carol_cccc3333").click();
  await expect(page.getByTestId("protected-message-body")).toHaveCount(0);
});

test("protected text and images are excluded from Favorites menus and selection snapshots", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId("conversation-row-acc_bob_bbbb2222").click();
  const selectProtection = async () => {
    await revealComposerTools(page);
    await page.getByTestId("composer-protection").click();
    await page.getByTestId("composer-protection-click").click();
  };
  await selectProtection();
  await page
    .getByTestId("composer-input")
    .fill("Private favorite snapshot content");
  await page.getByTestId("composer-send").click();
  await expect(page.getByTestId("protected-message")).toHaveCount(1);
  await selectProtection();
  await page.getByTestId("composer-input").evaluate((input) => {
    const canvas = document.createElement("canvas");
    canvas.width = 10;
    canvas.height = 10;
    const bytes = Uint8Array.from(
      atob(canvas.toDataURL("image/png").split(",")[1]),
      (char) => char.charCodeAt(0),
    );
    const transfer = new DataTransfer();
    transfer.items.add(
      new File([bytes], "private-favorite-filename.png", { type: "image/png" }),
    );
    input.dispatchEvent(
      new ClipboardEvent("paste", {
        bubbles: true,
        cancelable: true,
        clipboardData: transfer,
      }),
    );
  });
  await page.getByTestId("composer-send").click();
  await expect(page.getByTestId("protected-message")).toHaveCount(2);
  for (let index = 0; index < 2; index++) {
    await page
      .getByTestId("protected-message")
      .nth(index)
      .click({ button: "right" });
    await expect(page.getByTestId("message-context-menu")).toBeVisible();
    await expect(page.getByTestId("msg-collect")).toHaveCount(0);
    await expect(page.getByTestId("msg-select-messages")).toHaveCount(0);
    await page.keyboard.press("Escape");
  }
  await page
    .getByRole("log")
    .getByText("hey, welcome to the mesh")
    .click({ button: "right" });
  await page.getByTestId("msg-select-messages").click();
  await expect(
    page.getByRole("log").locator('input[type="checkbox"]:disabled'),
  ).toHaveCount(2);
  await expect(page.getByRole("log")).not.toContainText(
    "Private favorite snapshot content",
  );
  await expect(page.getByRole("log")).not.toContainText(
    "private-favorite-filename.png",
  );
  await page
    .getByTestId("favorite-selection-toolbar")
    .getByRole("button", { name: "Collect", exact: true })
    .click();
  await expect(page.getByTestId("favorite-editor")).toContainText(
    "hey, welcome to the mesh",
  );
  await expect(page.getByTestId("favorite-editor")).not.toContainText(
    "Private favorite snapshot content",
  );
  await expect(page.getByTestId("favorite-editor")).not.toContainText(
    "private-favorite-filename.png",
  );
});

test("protected draft reload preserves verification mode and conceals its sidebar preview", async ({
  page,
}) => {
  await page.addInitScript(() =>
    Object.defineProperty(navigator, "userAgent", {
      value: "Mozilla/5.0 (Windows NT 10.0; Win64; x64)",
    }),
  );
  await enterChat(page);
  const bob = page.getByTestId("conversation-row-acc_bob_bbbb2222");
  const carol = page.getByTestId("conversation-row-acc_carol_cccc3333");
  await bob.click();
  await revealComposerTools(page);
  await page.getByTestId("composer-protection").click();
  await page.getByTestId("composer-protection-authenticate").click();
  await page.getByTestId("composer-input").fill("Secret retained draft");
  await expandOfflineContacts(page);
  await carol.click();
  await expect(bob).toContainText("[Draft]");
  await expect(bob).toContainText("Protected message");
  await expect(bob).not.toContainText("Secret retained draft");
  expect(await bob.innerHTML()).not.toContain("Secret retained draft");
  await expect
    .poll(() =>
      page.evaluate(() =>
        localStorage.getItem("mock-drafts-u_self:acc_self_aaaa1111"),
      ),
    )
    .toContain("authenticate");
  await page.reload();
  await page.getByTestId("login-tab-signin").click();
  await page.getByTestId("login-username").fill("tester");
  await page.getByTestId("login-password").fill("password123");
  await page.getByTestId("login-submit").click();
  await bob.click();
  await expect(page.getByTestId("composer-input")).toHaveValue(
    "Secret retained draft",
  );
  await page.getByTestId("composer-send").click();
  await expect(page.getByTestId("composer-input")).toBeEmpty();
  const bubble = page.getByTestId("protected-message");
  await bubble.getByRole("button", { name: "Verify and view" }).click();
  await expect(bubble.getByRole("textbox")).toBeVisible();
  await expect
    .poll(() =>
      page.evaluate(() =>
        localStorage.getItem("mock-drafts-u_self:acc_self_aaaa1111"),
      ),
    )
    .not.toContain("Secret retained draft");
});

test("local hiding keeps an ordinary message out of previews during a temporary reveal", async ({
  page,
}) => {
  await enterChat(page);
  const row = page.getByTestId("conversation-row-acc_bob_bbbb2222");
  await row.click();
  const secret = "Local concealment regression sample";
  await page.getByTestId("composer-input").fill(secret);
  await page.getByTestId("composer-send").click();
  const article = page.getByRole("article").filter({ hasText: secret });
  await article.getByText(secret, { exact: true }).click({ button: "right" });
  const items = page.getByTestId("message-context-menu").getByRole("menuitem");
  await expect(items.nth(0)).toHaveAttribute("data-testid", "msg-copy");
  await expect(items.nth(1)).toHaveAttribute("data-testid", "msg-reply");
  await expect(items.last()).toHaveAttribute("data-testid", "msg-delete");
  await page.getByRole("menuitem", { name: "Hide on this device" }).click();
  const reveal = page.getByRole("button", {
    name: /Hidden message.*Click to view/,
  });
  await expect(reveal).toBeVisible();
  await expect(row).not.toContainText(secret);
  await expect(article).toHaveCount(0);
  await reveal.click();
  await expect(article).toBeVisible();
  await expect(row).not.toContainText(secret);
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await expect(reveal).toBeVisible();
  await reveal.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Remove local hiding" }).click();
  await expect(article).toBeVisible();
  await expect(row).toContainText(secret);
});

test("received message stays hidden across sign-in and the next reveal expires", async ({
  page,
}) => {
  await enterChat(page);
  const group = page.getByTestId("conversation-row-chan_team_dddd4444");
  await group.click();
  const body = page
    .getByRole("article")
    .getByText("channel kickoff", { exact: true });
  await body.click({ button: "right" });
  await page.getByRole("menuitem", { name: "Hide on this device" }).click();
  await enterChat(page);
  await group.click();
  const reveal = page.getByRole("button", {
    name: /Hidden message.*Click to view/,
  });
  await expect(reveal).toBeVisible();
  await expect(body).toHaveCount(0);
  await page.clock.install();
  await reveal.click();
  await expect(body).toBeVisible();
  await page.clock.fastForward(30_000);
  await expect(reveal).toBeVisible();
  await expect(body).toHaveCount(0);
});

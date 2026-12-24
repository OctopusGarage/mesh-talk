import { test, expect } from "./tauri-mock";
import { BOB, enterChatShell, seedTheme } from "./helpers/session";
import type { NearbyPost } from "../src/lib/api/nearby";

test("publishes Markdown with selected and pasted images and opens its saved copy offline", async ({
  page,
  context,
}) => {
  await enterChatShell(page);
  await page.evaluate(() => {
    const system = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = system.invoke.bind(system);
    type Detail = {
      body: string;
      images: string[];
      markdown: boolean;
      revision: number;
    };
    let rejectFirstOfflineRead = true;
    let scope = "off",
      row: NearbyPost | null = null,
      remote: NearbyPost | null = null,
      detail: Detail | null = null,
      saved:
        | ({
            post: NearbyPost;
            saved_revision: number;
            withdrawn: boolean;
          } & Detail)
        | null = null;
    system.invoke = async (cmd, args) => {
      switch (cmd) {
        case "nearby_board":
          return {
            scope,
            sharing: scope !== "off",
            peers: [],
            more: false,
            posts: [...(row ? [row] : []), ...(remote ? [remote] : [])],
          };
        case "nearby_scope":
          scope = String(args.scope);
          return;
        case "nearby_personal":
        case "nearby_watch":
        case "nearby_close":
          return;
        case "nearby_write":
          detail = {
            body: String(args.body),
            images: args.images as string[],
            markdown: args.markdown === true,
            revision: 1,
          };
          row = {
            id: String(args.id),
            device: "device_self_0001",
            author: "acc_self_aaaa1111",
            owned: true,
            cached: true,
            preview: detail.body
              .split("\n\n")
              .slice(1)
              .join("\n\n")
              .slice(0, 96),
            updated: 0,
            revision: 1,
          };
          remote = {
            ...row,
            owned: false,
            device: "peer_device",
            author: "acc_peer",
            id: "remote-copy",
            preview: "Published by peer",
          };
          return;
        case "nearby_read":
          return detail;
        case "nearby_bookmark":
          if (!detail || !remote || args.id !== remote.id)
            throw Error("Missing remote post");
          saved = {
            ...structuredClone(detail),
            post: {
              ...remote,
              preview: "Published by peer " + "帖".repeat(200),
            },
            withdrawn: false,
            saved_revision: 1,
          };
          return;
        case "nearby_cache_bytes":
          return 1024;
        case "nearby_clear_cache":
          remote = null;
          return;
        case "nearby_favorites": {
          if (!saved) return [[], false];
          const copy = { ...saved, body: null, images: [] };
          const fillers = Array.from(
            { length: args.offset ? 16 : 32 },
            (_, index) => ({
              ...copy,
              post: {
                ...copy.post,
                id: "page-" + args.offset + "-" + index,
                preview: "Other saved post " + index,
              },
            }),
          );
          return args.offset ? [[...fillers, copy], false] : [fillers, true];
        }
        case "nearby_favorite":
          if (!remote && rejectFirstOfflineRead) {
            rejectFirstOfflineRead = false;
            throw Error("Temporary read failure");
          }
          return saved;
        default:
          return invoke(cmd, args);
      }
    };
  });
  await page.getByTestId(`conversation-row-${BOB.account}`).click();
  const chatDraft = page.getByTestId("composer-input");
  await chatDraft.fill("Still writing in chat");
  const automatic: string[] = [];
  page.on("request", (r) => {
    if (r.url().includes("tracker.invalid")) automatic.push(r.url());
  });
  await page.getByRole("button", { name: "Forum", exact: true }).click();
  const dialog = page.getByRole("main", { name: "Forum" });
  await dialog.locator("summary").focus();
  await page.keyboard.press("Enter");
  const scope = dialog.getByRole("combobox");
  await scope.selectOption("all_eligible");
  await expect(scope).toHaveValue("all_eligible");
  await dialog.getByRole("button", { name: "Write a post" }).click();
  await dialog
    .getByRole("textbox", { name: "Title (optional)" })
    .fill("Image journal");
  const text = dialog.locator("textarea");
  const markdown = "**Hello**\n![remote](https://tracker.invalid/remote.png)\n";
  await expect(
    dialog.getByRole("button", { name: "Publish", exact: true }),
  ).toBeInViewport({ ratio: 1 });
  await text.fill(markdown + "long line\n".repeat(60));
  const permission = dialog.getByRole("checkbox", {
    name: /Let readers redistribute/,
  });
  await expect(permission).not.toBeChecked();
  await permission.check();
  await text.focus();
  await text.evaluate((field) =>
    (field as HTMLTextAreaElement).setSelectionRange(2, 7, "forward"),
  );
  await page.keyboard.press("Shift+ArrowLeft");
  await expect(text).toHaveJSProperty("selectionStart", 2);
  await expect(text).toHaveJSProperty("selectionEnd", 6);
  await text.evaluate((field) => {
    field.scrollTop = 140;
  });
  await expect(text).toHaveJSProperty("scrollTop", 140);
  await page
    .getByTestId("sidebar-shortcuts")
    .getByRole("button", { name: "Chat", exact: true })
    .click();
  await expect(chatDraft).toHaveValue("Still writing in chat");
  await page.getByRole("button", { name: "Forum", exact: true }).click();
  await expect(text).toHaveValue(/Hello/);
  await expect(text).toBeFocused();
  await expect(text).toHaveJSProperty("selectionStart", 2);
  await expect(text).toHaveJSProperty("selectionEnd", 6);
  await expect(text).toHaveJSProperty("scrollTop", 140);
  await text.fill(markdown);
  await text.evaluate((field) => {
    const body = field as HTMLTextAreaElement;
    body.setSelectionRange(body.value.length, body.value.length);
  });
  await expect(permission).toBeChecked();
  const png = await page.evaluate(() => {
    const canvas = document.createElement("canvas");
    canvas.width = 8;
    canvas.height = 8;
    const ctx = canvas.getContext("2d")!;
    ctx.fillStyle = "blue";
    ctx.fillRect(0, 0, 8, 8);
    return canvas.toDataURL("image/png").split(",")[1];
  });
  await dialog.locator("input[type=file]").setInputFiles({
    name: "blue.png",
    mimeType: "image/png",
    buffer: Buffer.from(png, "base64"),
  });
  await expect(text).toHaveValue(/!\[blue\.png\]\(photo-1\)/);
  await text.evaluate(async (field) => {
    const canvas = document.createElement("canvas");
    canvas.width = 12;
    canvas.height = 6;
    const ctx = canvas.getContext("2d")!;
    ctx.fillStyle = "red";
    ctx.fillRect(0, 0, 12, 6);
    const blob = await new Promise<Blob>((r) =>
      canvas.toBlob((b) => r(b!), "image/png"),
    );
    const data = new DataTransfer();
    data.items.add(new File([blob], "red.png", { type: "image/png" }));
    const input = field as HTMLTextAreaElement;
    input.setSelectionRange(input.value.length, input.value.length);
    input.dispatchEvent(
      new ClipboardEvent("paste", {
        clipboardData: data,
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  await expect(text).toHaveValue(/!\[red\.png\]\(photo-2\)/);
  await dialog
    .getByRole("textbox", { name: "Title (optional)" })
    .press("Enter");
  await expect(text).toBeFocused();
  const originalSize = page.viewportSize()!;
  for (const [width, height] of [
    [560, 760],
    [970, 630],
    [1280, 720],
    [1440, 900],
  ]) {
    await page.setViewportSize({ width, height });
    await expect(
      dialog.getByRole("button", { name: "Publish", exact: true }),
    ).toBeInViewport({ ratio: 1 });
  }
  await page.setViewportSize(originalSize);
  await text.evaluate((el) =>
    (el as HTMLTextAreaElement).setSelectionRange(2, 5),
  );
  const preview = dialog.getByRole("button", { name: "Preview", exact: true });
  await preview.click();
  await expect(
    dialog.getByRole("heading", { name: "Image journal" }),
  ).toBeVisible();
  await expect(dialog.getByRole("img", { name: "red.png" })).toBeVisible();
  await dialog.getByRole("button", { name: "Edit", exact: true }).click();
  await expect(text).toBeFocused();
  await expect(text).toHaveJSProperty("selectionStart", 2);
  await expect(text).toHaveJSProperty("selectionEnd", 5);
  await expect(text).toHaveValue(/photo-1/);
  await expect(text).not.toHaveValue(/mesh-image:/);
  await dialog.getByRole("button", { name: "Publish", exact: true }).click();
  const entry = dialog.getByRole("button", { name: /Image journal/ });
  await expect(entry).toContainText("Hello");
  await expect(entry).not.toContainText("![");
  await entry.click();
  await expect(
    dialog.getByRole("heading", { name: "Image journal" }),
  ).toBeVisible();
  await expect(dialog.locator("strong", { hasText: "Hello" })).toBeVisible();
  for (const name of ["blue.png", "red.png"]) {
    const image = dialog.getByRole("img", { name });
    await expect(image).toHaveAttribute("src", /^data:image\/jpeg;base64,/);
    await expect
      .poll(() => image.evaluate((el) => (el as HTMLImageElement).naturalWidth))
      .toBeGreaterThan(0);
  }
  await dialog.getByRole("button", { name: "Edit", exact: true }).click();
  await expect(
    dialog.getByRole("textbox", { name: "Title (optional)" }),
  ).toHaveValue("Image journal");
  await expect(dialog.locator("textarea")).not.toHaveValue(/# Image journal/);
  await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
  await dialog.getByRole("button", { name: "Back to posts" }).click();
  await expect(
    dialog.getByRole("button", { name: /Image journal/ }),
  ).toBeFocused();
  await dialog.getByRole("button", { name: /Published by peer/ }).click();
  await dialog.getByRole("button", { name: "Save post", exact: true }).click();
  await expect(
    dialog.getByText("Post added to saved posts · Available offline"),
  ).toBeVisible();
  await dialog.getByRole("button", { name: "Back to posts" }).click();
  await dialog.locator("summary").click();
  await dialog
    .getByRole("button", { name: "Clear browsing cache", exact: true })
    .click();
  await dialog
    .getByRole("button", { name: "Clear browsing cache and keep saved posts?" })
    .click();
  await expect(
    dialog.getByRole("button", { name: /Published by peer/ }),
  ).toHaveCount(0);
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 560, height: 640 });
  await context.setOffline(true);
  await dialog
    .getByRole("button", { name: "Saved posts", exact: true })
    .click();
  await dialog.getByRole("button", { name: "Next page", exact: true }).click();
  const savedRow = dialog.getByRole("button", { name: /Published by peer/ });
  await expect(savedRow).toBeVisible();
  expect(
    await savedRow.evaluate((el) => el.scrollWidth <= el.clientWidth),
  ).toBe(true);
  await savedRow.click();
  const retry = dialog.getByRole("button", { name: "Retry", exact: true });
  await expect(retry).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(
    dialog.getByRole("heading", { name: "Image journal" }),
  ).toBeVisible();
  await expect(dialog.getByRole("img", { name: "red.png" })).toBeVisible();
  await dialog
    .getByRole("button", { name: "Saved posts", exact: true })
    .click();
  await expect(savedRow).toBeFocused();
  await expect(savedRow).toBeInViewport();
  await expect(
    dialog.getByRole("button", { name: "Previous page", exact: true }),
  ).toBeVisible();
  await page.keyboard.press("Enter");
  await expect(
    dialog.getByRole("heading", { name: "Image journal" }),
  ).toBeVisible();
  const note = dialog.locator("textarea");
  const longNote = "Keep this local note".repeat(50);
  await note.fill(longNote);
  await expect(
    dialog.getByRole("button", { name: "Save", exact: true }),
  ).toBeEnabled();
  expect(await dialog.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(
    true,
  );
  await expect(
    dialog.getByRole("button", { name: "Saved posts", exact: true }),
  ).toBeInViewport();
  await page
    .getByTestId("sidebar-shortcuts")
    .getByRole("button", { name: "Chat", exact: true })
    .click();
  await page.getByRole("button", { name: "Forum", exact: true }).click();
  await expect(note).toHaveValue(longNote);
  await expect(
    dialog.getByRole("heading", { name: "Image journal" }),
  ).toBeVisible();
  expect(automatic).toEqual([]);
});

test("Forum preserves its two-pane reader and collapses cleanly on narrow screens", async ({
  page,
}, testInfo) => {
  await enterChatShell(page);
  await page.evaluate(() => {
    const system = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = system.invoke.bind(system);
    const posts = [
      "Building a local archive",
      "Quiet hours for the workshop",
      "Weekend photo walk",
    ].map((title, index) => ({
      author: "acc_writer",
      device: "device_writer",
      id: String(index),
      owned: false,
      cached: true,
      revision: 1,
      updated: 1700000000000 - index * 100000,
      preview: title + "\n\nA field guide for the neighborhood. #workshop",
    }));
    let hosting = false;
    system.invoke = async (cmd, args) => {
      if (cmd === "nearby_board")
        return {
          posts,
          scope: "lan",
          hosting,
          sharing: true,
          peers: [],
          more: false,
          workspace: args.open
            ? { history: true, seen: [], draft: null }
            : undefined,
        };
      if (cmd === "nearby_scope") {
        hosting = Boolean(args.hosting);
        return;
      }
      if (
        cmd === "nearby_watch" ||
        cmd === "nearby_close" ||
        cmd === "nearby_personal"
      )
        return;
      if (cmd === "nearby_read")
        return {
          body:
            posts[Number(args.id)].preview +
            "\n\n" +
            "Local copies stay readable when the author is away. ".repeat(120),
          revision: 1,
        };
      return invoke(cmd, args);
    };
  });
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.getByRole("button", { name: "Forum", exact: true }).click();
  const forum = page.getByRole("main", { name: "Forum" });
  await expect(
    forum.getByRole("button", { name: "Chat", exact: true }),
  ).toHaveCount(0);
  await forum.locator("summary").first().click();
  const hosting = forum.getByRole("checkbox", { name: /Host synced posts/ });
  await hosting.check();
  await expect(hosting).toBeChecked();
  await forum.locator("summary").first().click();
  const entry = forum.getByRole("button", { name: /Building a local archive/ });
  await entry.click();
  const article = forum.locator("article");
  await expect(article).toBeVisible();
  await expect(entry).toBeVisible();
  const reader = article.locator(
    "xpath=ancestor::div[contains(@class,'overflow-y-auto')][1]",
  );
  await reader.evaluate((el) => {
    el.scrollTop = 320;
  });
  await expect.poll(() => reader.evaluate((el) => el.scrollTop)).toBe(320);
  const rail = page.getByTestId("sidebar-shortcuts");
  await rail.getByRole("button", { name: "Chat", exact: true }).click();
  await expect(article).toBeHidden();
  await rail.getByRole("button", { name: "Forum" }).click();
  await expect(article).toBeVisible();
  await expect.poll(() => reader.evaluate((el) => el.scrollTop)).toBe(320);
  const split = rail.getByRole("button", { name: "Show alongside chat" });
  await split.click();
  await expect(page.locator("[data-chat-pane]")).toBeVisible();
  await expect(article).toBeVisible();
  const divider = page.getByRole("separator", { name: "Resize chat and page" });
  await divider.press("ArrowLeft");
  await expect(divider).toHaveAttribute("aria-valuenow", "50");
  const initialSize = page.viewportSize()!;
  await page.setViewportSize({ width: 1040, height: 720 });
  await expect(page.locator("[data-chat-pane]")).toHaveAttribute(
    "data-list",
    "closed",
  );
  const listToggle = page.getByRole("button", {
    name: "Show conversation list",
  });
  await listToggle.press("Enter");
  await page.keyboard.press("Tab");
  await expect
    .poll(() =>
      page
        .getByTestId("sidebar")
        .evaluate((el) => el.contains(document.activeElement)),
    )
    .toBe(true);
  // Escape goes to the list immediately after leaving the trigger, even
  // when its hint was still animating during the keyboard transition.
  await page.keyboard.press("Escape");
  await expect(listToggle).toBeFocused();
  await listToggle.click();
  await expect(page.getByTestId("sidebar")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("sidebar")).toBeHidden();
  await page.getByRole("button", { name: "Enter focus mode" }).click();
  await expect(divider).toBeHidden();
  await expect(article).toBeVisible();
  await page.getByRole("button", { name: "Exit focus mode" }).click();
  await expect(divider).toHaveAttribute("aria-valuenow", "50");
  await expect(rail).toHaveCSS("width", "48px");
  const minimum = 888;
  await page.setViewportSize({ width: minimum, height: 720 });
  await expect(divider).toHaveAttribute("aria-valuemin", "51");
  await expect(divider).toHaveAttribute("aria-valuemax", "52");
  await divider.press("ArrowRight");
  await page.setViewportSize(initialSize);
  await expect(divider).toHaveAttribute("aria-valuenow", "50");
  await page.setViewportSize({ width: minimum, height: 720 });
  await expect(divider).toHaveAttribute("aria-valuemin", "51");
  await divider.press("ArrowLeft");
  await expect(divider).toHaveAttribute("aria-valuenow", "52");
  const grip = (await divider.boundingBox())!;
  await page.mouse.move(grip.x + 3, grip.y + 45);
  await page.mouse.down({ button: "right" });
  await page.mouse.move(grip.x + 95, grip.y + 45);
  await page.mouse.up({ button: "right" });
  await expect(divider).toHaveAttribute("aria-valuenow", "52");
  await page.mouse.move(grip.x + 3, grip.y + 45);
  await page.mouse.down();
  await page.mouse.move(grip.x + 95, grip.y + 45);
  await expect(divider).toHaveAttribute("aria-valuenow", "51");
  await page.keyboard.press("Escape");
  await page.mouse.up();
  await expect(divider).toHaveAttribute("aria-valuenow", "52");
  await page.mouse.move(grip.x + 3, grip.y + 45);
  await page.mouse.down();
  await page.mouse.move(grip.x + 95, grip.y + 45);
  await expect(divider).toHaveAttribute("aria-valuenow", "51");
  await divider.dispatchEvent("pointercancel", {
    pointerId: 1,
    isPrimary: true,
  });
  await page.mouse.up();
  await expect(divider).toHaveAttribute("aria-valuenow", "52");
  await page.mouse.move(grip.x + 3, grip.y + 45);
  await page.mouse.down();
  await page.mouse.move(grip.x + 95, grip.y + 45);
  await expect(divider).toHaveAttribute("aria-valuenow", "51");
  await divider.evaluate((el) => el.releasePointerCapture(1));
  await page.mouse.move(grip.x + 96, grip.y + 45);
  await page.mouse.up();
  await expect(divider).toHaveAttribute("aria-valuenow", "52");
  await page.mouse.move(grip.x + 3, grip.y + 45);
  await page.mouse.down();
  await page.mouse.move(grip.x + 95, grip.y + 45);
  await page.mouse.up();
  await expect(divider).toHaveAttribute("aria-valuenow", "51");
  expect(
    (await page.locator("[data-chat-pane]").boundingBox())!.width,
  ).toBeGreaterThanOrEqual(400);
  expect(
    (await page.locator('[data-workspace="forum"]').boundingBox())!.width,
  ).toBeGreaterThanOrEqual(420);
  await divider.focus();
  await page.setViewportSize({ width: minimum - 1, height: 720 });
  await expect(divider).toBeHidden();
  await expect(page.locator("[data-forum-surface]")).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(entry).toBeFocused();
  await entry.press("Enter");
  await expect(article).toBeVisible();
  await page.setViewportSize(initialSize);
  await expect(divider).toHaveAttribute("aria-valuenow", "51");
  await divider.press("Escape");
  await expect(article).toBeHidden();
  await expect(rail.getByRole("button", { name: "Forum" })).toBeFocused();
  await rail.getByRole("button", { name: "Forum" }).click();
  await expect(divider).toHaveAttribute("aria-valuenow", "51");
  await rail.getByRole("button", { name: "Hide chat pane" }).click();
  await expect(entry).toBeVisible();
  const row = await entry.boundingBox(),
    body = await article.boundingBox();
  expect(row!.x + row!.width).toBeLessThan(body!.x);
  await split.focus();
  await page.setViewportSize({ width: minimum - 1, height: 720 });
  await expect(split).toBeHidden();
  await expect(page.locator("[data-forum-surface]")).toBeFocused();
  for (const width of [1280, 560]) {
    await page.setViewportSize({ width, height: 760 });
    await expect(article).toBeVisible();
    if (width < 1024) await expect(entry).toBeHidden();
    expect(
      await forum.evaluate((el) => el.scrollWidth - el.clientWidth),
    ).toBeLessThanOrEqual(1);
    await expect(
      forum.getByRole("button", { name: "Back to posts" }),
    ).toBeInViewport({ ratio: 1 });
    await testInfo.attach("forum-" + width, {
      body: await forum.screenshot({ animations: "disabled" }),
      contentType: "image/png",
    });
  }
  await forum.getByRole("button", { name: "Back to posts" }).click();
  await expect(entry).toBeFocused();
  await expect(entry).toBeInViewport();
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

test.describe("macOS Forum header", () => {
  test.use({
    userAgent:
      "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15",
    viewport: { width: 970, height: 630 },
  });
  test("integrates the title into the drag band with one Chat destination", async ({
    page,
  }, testInfo) => {
    await seedTheme(page, "light");
    await enterChatShell(page);
    await page.getByRole("button", { name: "Forum", exact: true }).click();
    const forum = page.getByRole("main", { name: "Forum" });
    await expect(page.locator("html")).toHaveAttribute("data-os", "macos");
    await expect(
      forum.getByRole("button", { name: "Write a post" }),
    ).toBeVisible();
    await expect(
      forum.getByRole("button", { name: "Chat", exact: true }),
    ).toHaveCount(0);
    const region = page.locator('[data-workspace="forum"]');
    await expect(region).toHaveCSS("padding-top", "0px");
    await expect(region).not.toHaveCSS("background-color", "rgba(0, 0, 0, 0)");
    await expect
      .poll(() =>
        forum
          .locator("[data-forum-heading]")
          .evaluate((el) => el.getBoundingClientRect().top),
      )
      .toBe(0);
    const rail = page.getByTestId("sidebar-shortcuts");
    await rail
      .getByRole("button", { name: "Expand navigation", exact: true })
      .click();
    await expect(rail).toHaveCSS("width", "72px");
    await expect(region).toHaveCSS("padding-top", "0px");
    await expect(
      rail.getByRole("button", { name: "Chat", exact: true }),
    ).toBeVisible();
    await testInfo.attach("forum-macos-titlebar", {
      body: await page.screenshot({
        path: testInfo.outputPath("titlebar.png"),
        animations: "disabled",
      }),
      contentType: "image/png",
    });
    const search = forum.getByRole("searchbox");
    await search.fill("local archive");
    await search.evaluate((el: HTMLInputElement) => el.setSelectionRange(2, 6));
    await page.getByRole("button", { name: "Chat", exact: true }).click();
    await page.getByRole("button", { name: "Forum", exact: true }).click();
    await expect(search).toBeFocused();
    await expect(search).toHaveValue("local archive");
    await expect(search).toHaveJSProperty("selectionStart", 2);
    await expect(search).toHaveJSProperty("selectionEnd", 6);
  });
});

test("split file drops reach only the pane under the pointer", async ({
  page,
}) => {
  await enterChatShell(page);
  await page.getByTestId(`conversation-row-${BOB.account}`).click();
  await page.evaluate(() => {
    const bridge = window as unknown as {
      drops: string[];
      __TAURI_INTERNALS__: {
        invoke: (
          cmd: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };
    bridge.drops = [];
    const system = bridge.__TAURI_INTERNALS__;
    const invoke = system.invoke.bind(system);
    system.invoke = async (cmd, args) => {
      if (cmd === "nearby_board")
        return {
          scope: "off",
          sharing: false,
          peers: [],
          more: false,
          posts: [],
        };
      if (cmd === "nearby_watch" || cmd === "nearby_close") return;
      if (cmd === "nearby_dropped_image" || cmd === "owner_enqueue_file") {
        bridge.drops.push(cmd + " " + args.path);
        throw Error("Fixture intercepted file");
      }
      return invoke(cmd, args);
    };
  });
  await page.getByRole("button", { name: "Forum", exact: true }).click();
  await page.getByRole("button", { name: "Write a post" }).click();
  await page.getByRole("button", { name: "Show alongside chat" }).click();
  const editor = page.getByRole("main", { name: "Forum" }).locator("textarea");
  const chat = page.getByTestId("composer-input");
  const divider = page.getByRole("separator", { name: "Resize chat and page" });
  async function drop(target: typeof editor, path: string, cover = false) {
    await expect(target).toBeVisible();
    await target.evaluate(
      (el, { path, cover }) => {
        const rect = el.getBoundingClientRect();
        const x = rect.left + rect.width / 2,
          y = rect.top + rect.height / 2;
        const blocker = document.createElement("button");
        if (cover) {
          blocker.style.cssText = `position:fixed;left:${x - 10}px;top:${y - 10}px;width:20px;height:20px;z-index:999999`;
          document.body.append(blocker);
        }
        (
          window as unknown as {
            __mockEmit: (name: string, payload: unknown) => void;
          }
        ).__mockEmit("tauri://drag-drop", {
          paths: [path],
          position: { x: x * devicePixelRatio, y: y * devicePixelRatio },
        });
        blocker.remove();
      },
      { path, cover },
    );
  }
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await page.evaluate(() =>
    (
      window as unknown as {
        __mockEmit: (name: string, payload: unknown) => void;
      }
    ).__mockEmit("tauri://drag-drop", {
      paths: ["/fixture/no-position.png"],
      position: {},
    }),
  );
  await drop(divider, "/fixture/divider.png");
  await drop(editor, "/fixture/covered.png", true);
  await drop(chat, "/fixture/covered.txt", true);
  await drop(editor, "/fixture/forum.png");
  await drop(chat, "/fixture/chat.txt");
  expect(errors).toEqual([]);
  await expect
    .poll(() =>
      page.evaluate(() => (window as unknown as { drops: string[] }).drops),
    )
    .toEqual([
      "nearby_dropped_image /fixture/forum.png",
      "owner_enqueue_file /fixture/chat.txt",
    ]);
});

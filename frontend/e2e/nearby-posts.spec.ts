import { test, expect } from "./tauri-mock";
import { BOB, enterChatShell } from "./helpers/session";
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
            post: { ...remote },
            withdrawn: false,
            saved_revision: 1,
          };
          return;
        case "nearby_cache_bytes":
          return 1024;
        case "nearby_clear_cache":
          remote = null;
          return;
        case "nearby_favorites":
          return [saved ? [{ ...saved, body: null, images: [] }] : [], false];
        case "nearby_favorite":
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
  await text.fill("**Hello**\n![remote](https://tracker.invalid/remote.png)\n");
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
  await expect(text).toHaveValue(/!\[blue\.png\]\(mesh-image:[a-f0-9]{64}\)/);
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
  await expect(text).toHaveValue(/!\[red\.png\]\(mesh-image:[a-f0-9]{64}\)/);
  const preview = dialog.getByRole("button", { name: "Preview", exact: true });
  await preview.click();
  await expect(
    dialog.getByRole("heading", { name: "Image journal" }),
  ).toBeVisible();
  await expect(dialog.getByRole("img", { name: "red.png" })).toBeVisible();
  await preview.click();
  await expect(text).toHaveValue(/mesh-image:/);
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
  await expect(dialog.getByText("Post added to saved posts")).toBeVisible();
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
  await context.setOffline(true);
  await dialog
    .getByRole("button", { name: "Saved posts", exact: true })
    .click();
  await dialog.getByRole("button", { name: /Published by peer/ }).click();
  await expect(
    dialog.getByRole("heading", { name: "Image journal" }),
  ).toBeVisible();
  await expect(dialog.getByRole("img", { name: "red.png" })).toBeVisible();
  const note = dialog.locator("textarea");
  await note.fill("Keep this local note");
  await page
    .getByTestId("sidebar-shortcuts")
    .getByRole("button", { name: "Chat", exact: true })
    .click();
  await page.getByRole("button", { name: "Forum", exact: true }).click();
  await expect(note).toHaveValue("Keep this local note");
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
  await page.getByRole("button", { name: "Show conversation list" }).click();
  await expect(page.getByTestId("sidebar")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("sidebar")).toBeHidden();
  await page.getByRole("button", { name: "Enter focus mode" }).click();
  await expect(divider).toBeHidden();
  await expect(article).toBeVisible();
  await page.getByRole("button", { name: "Exit focus mode" }).click();
  await expect(divider).toHaveAttribute("aria-valuenow", "50");
  await page.setViewportSize({ width: 800, height: 720 });
  await expect(divider).toBeHidden();
  await page.setViewportSize(initialSize);
  await expect(divider).toHaveAttribute("aria-valuenow", "50");
  await divider.press("Escape");
  await expect(article).toBeHidden();
  await expect(rail.getByRole("button", { name: "Forum" })).toBeFocused();
  await rail.getByRole("button", { name: "Forum" }).click();
  await expect(divider).toHaveAttribute("aria-valuenow", "50");
  await rail.getByRole("button", { name: "Hide chat pane" }).click();
  await expect(entry).toBeVisible();
  const row = await entry.boundingBox(),
    body = await article.boundingBox();
  expect(row!.x + row!.width).toBeLessThan(body!.x);
  for (const width of [1280, 560]) {
    await page.setViewportSize({ width, height: 760 });
    await expect(article).toBeVisible();
    if (width < 1024) await expect(entry).toBeHidden();
    expect(
      await forum.evaluate((el) => el.scrollWidth - el.clientWidth),
    ).toBeLessThanOrEqual(1);
    await testInfo.attach("forum-" + width, {
      body: await forum.screenshot({ animations: "disabled" }),
      contentType: "image/png",
    });
  }
  await forum.getByRole("button", { name: "Back to posts" }).click();
  await expect(entry).toBeFocused();
  await expect(page.getByRole("dialog")).toHaveCount(0);
});

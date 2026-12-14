import { test, expect } from "./tauri-mock";
import { enterChatShell } from "./helpers/session";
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
  const automatic: string[] = [];
  page.on("request", (r) => {
    if (r.url().includes("tracker.invalid")) automatic.push(r.url());
  });
  await page.getByRole("button", { name: "Nearby posts", exact: true }).click();
  const dialog = page.getByRole("dialog");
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
  expect(automatic).toEqual([]);
});

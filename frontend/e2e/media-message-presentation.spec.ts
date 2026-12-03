import { test, expect } from "./tauri-mock";
import { createElement } from "react";
import { renderToStaticMarkup } from "react-dom/server";
import { QRCodeSVG } from "qrcode.react";
import {
  BOB,
  enterChat,
  openBobDm,
  revealComposerAttachments,
  seedThemeBeforeLoad,
} from "./helpers/session";

test("recognizes a chat image QR code and opens its link only on request", async ({
  page,
}) => {
  const url = "https://example.com/mesh-talk-qr";
  const svg = renderToStaticMarkup(
    createElement(QRCodeSVG, {
      xmlns: "http://www.w3.org/2000/svg",
      value: url,
      size: 240,
      marginSize: 4,
    }),
  );
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate(async (source) => {
    const image = new Image();
    image.src = "data:image/svg+xml," + encodeURIComponent(source);
    await image.decode();
    const canvas = document.createElement("canvas");
    canvas.width = image.naturalWidth;
    canvas.height = image.naturalHeight;
    canvas.getContext("2d")!.drawImage(image, 0, 0);
    const blob = await new Promise<Blob>((resolve) =>
      canvas.toBlob((value) => resolve(value!), "image/png"),
    );
    const bytes = Array.from(new Uint8Array(await blob.arrayBuffer()));
    const win = window as unknown as {
      __qrOpened: unknown[];
      __TAURI_INTERNALS__: {
        invoke: (
          cmd: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };
    win.__qrOpened = [];
    const invoke = win.__TAURI_INTERNALS__.invoke;
    win.__TAURI_INTERNALS__.invoke = (cmd, args) => {
      if (cmd === "plugin:dialog|open") return Promise.resolve("/tmp/qr.png");
      if (cmd === "read_media_preview" || cmd === "read_media")
        return Promise.resolve(bytes);
      if (cmd === "plugin:opener|open_url") {
        win.__qrOpened.push(args.url);
        return Promise.resolve();
      }
      return invoke(cmd, args);
    };
  }, svg);
  await revealComposerAttachments(page);
  await page.getByTestId("composer-image").click();
  await page.getByRole("button", { name: "View full size" }).last().click();
  const preview = page.getByTestId("file-image-lightbox");
  const result = preview.getByRole("region", { name: "Recognize QR code" });
  await expect(result).toHaveCount(0);
  await expect(
    preview.getByRole("button", { name: "Recognize QR code" }),
  ).toBeVisible();
  await preview.getByRole("img").click({ button: "right" });
  await page.getByRole("menuitem", { name: "Recognize QR code" }).click();
  await expect(result.getByText(url)).toBeVisible();
  const opened = () =>
    page.evaluate(
      () => (window as unknown as { __qrOpened: unknown[] }).__qrOpened,
    );
  expect(await opened()).toEqual([]);
  await result.getByRole("button", { name: "Open link" }).click();
  expect(await opened()).toEqual([url]);
  await page.keyboard.press("Escape");
  await expect(result).toBeHidden();
});

test("retries the original image after a failed thumbnail and original read", async ({
  page,
}) => {
  await enterChat(page);
  await page.evaluate((account) => {
    const win = window as unknown as {
      __TAURI_INTERNALS__: {
        invoke: (
          cmd: string,
          args: Record<string, unknown>,
        ) => Promise<unknown>;
      };
    };
    const original = win.__TAURI_INTERNALS__.invoke;
    const canvas = document.createElement("canvas");
    canvas.width = canvas.height = 32;
    canvas.getContext("2d")!.fillRect(0, 0, 32, 32);
    const png = Array.from(atob(canvas.toDataURL().split(",")[1]), (c) =>
      c.charCodeAt(0),
    );
    const fileConv = "original-retry-photo";
    let originals = 0;
    win.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
      if (cmd === "owner_account_history" && args.account === account)
        return [
          {
            id: "original-retry-message",
            from_me: false,
            who: "device_bob_2222",
            text: "",
            wall_clock: 1700000000000,
            file: {
              file_conv: fileConv,
              name: "retry-photo.png",
              size: png.length,
              mime: "image/png",
              media: true,
            },
          },
        ];
      if (args?.fileConv === fileConv) {
        if (cmd === "read_media_preview")
          throw new Error("Thumbnail unavailable");
        if (cmd === "read_media") {
          if (++originals > 1) return png;
          throw new Error("Original temporarily unavailable");
        }
        if (cmd === "read_file")
          throw new Error("Original temporarily unavailable");
      }
      return original(cmd, args);
    };
  }, BOB.account);
  await page.getByTestId(`conversation-row-${BOB.account}`).click();
  const fallback = page.getByTestId("file-image-unsupported");
  const original = fallback.getByRole("button", { name: "View full size" });
  await original.click();
  await expect(
    page.getByText(/Original temporarily unavailable/),
  ).toBeVisible();
  await original.click();
  await expect(page.getByTestId("file-image-lightbox")).toBeVisible();
});

for (const scene of [
  {
    theme: "light",
    viewport: { width: 1100, height: 800 },
    width: 800,
    height: 400,
  },
  {
    theme: "dark",
    viewport: { width: 760, height: 700 },
    width: 400,
    height: 800,
  },
]) {
  test(`photo preparation stays quiet and preserves proportions (${scene.theme})`, async ({
    page,
  }, info) => {
    await page.setViewportSize(scene.viewport);
    await page.emulateMedia({ reducedMotion: "reduce" });
    await seedThemeBeforeLoad(page, scene.theme);
    await enterChat(page);
    await openBobDm(page);
    await page.evaluate(async ({ width, height }) => {
      const canvas = document.createElement("canvas");
      canvas.width = width;
      canvas.height = height;
      const context = canvas.getContext("2d")!;
      context.fillStyle = "#3c7b70";
      context.fillRect(0, 0, width, height);
      context.fillStyle = "#ece1ba";
      context.fillRect(width / 4, height / 4, width / 2, height / 2);
      const blob = await new Promise<Blob>((resolve) =>
        canvas.toBlob((value) => resolve(value!), "image/png"),
      );
      const bytes = Array.from(new Uint8Array(await blob.arrayBuffer()));
      const win = window as unknown as {
        __photo: { release?: () => void; originals: number };
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      };
      win.__photo = { originals: 0 };
      const invoke = win.__TAURI_INTERNALS__.invoke;
      win.__TAURI_INTERNALS__.invoke = (cmd, args) => {
        if (cmd === "plugin:dialog|open")
          return Promise.resolve("/tmp/photo.png");
        if (cmd === "owner_enqueue_file")
          return new Promise((resolve, reject) => {
            win.__photo.release = () => {
              void invoke(cmd, args).then(resolve, reject);
            };
          });
        if (cmd === "read_media_preview") return Promise.resolve(bytes);
        if (cmd === "read_media") {
          win.__photo.originals++;
          return Promise.resolve(bytes);
        }
        return invoke(cmd, args);
      };
    }, scene);
    await revealComposerAttachments(page);
    await page.getByTestId("composer-image").click();
    const bubble = page.getByTestId("message-bubble").last();
    const pending = bubble.locator("[data-media-placeholder]");
    await expect(pending).toBeVisible();
    await expect(bubble).toHaveAccessibleName(/photo.*sending/i);
    await expect(bubble.getByRole("progressbar")).toHaveCount(0);
    await expect(bubble.getByText(/Waiting for file|\d+%/)).toHaveCount(0);
    const waitingBounds = await pending.boundingBox();
    expect(waitingBounds!.width).toBeLessThanOrEqual(192);
    expect(waitingBounds!.height).toBeLessThanOrEqual(144);
    await page.screenshot({
      path: info.outputPath(`photo-${scene.theme}-pending.png`),
    });
    await page.evaluate(() =>
      (
        window as unknown as { __photo: { release: () => void } }
      ).__photo.release(),
    );
    const photo = bubble.getByTestId("file-image");
    await expect(photo).toBeVisible();
    await expect(photo).toHaveCSS("opacity", "1");
    const bounds = await photo.boundingBox();
    expect(bounds!.width).toBeLessThanOrEqual(320);
    expect(bounds!.height).toBeLessThanOrEqual(320);
    expect(bounds!.width / bounds!.height).toBeCloseTo(
      scene.width / scene.height,
      1,
    );
    await expect(bubble.getByRole("progressbar")).toHaveCount(0);
    expect(
      await page.evaluate(
        () =>
          (window as unknown as { __photo: { originals: number } }).__photo
            .originals,
      ),
    ).toBe(0);
    await page.screenshot({
      path: info.outputPath(`photo-${scene.theme}-ready.png`),
    });
    await photo.click();
    const preview = page.getByTestId("file-image-lightbox");
    await expect(preview).toBeVisible();
    const close = preview.getByRole("button", { name: "Close" });
    await expect(close).toBeFocused();
    await page.keyboard.press("Shift+Tab");
    await expect(preview.getByRole("button").last()).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(close).toBeFocused();
    await expect
      .poll(() =>
        page.evaluate(
          () =>
            (window as unknown as { __photo: { originals: number } }).__photo
              .originals,
        ),
      )
      .toBeGreaterThan(0);
    await page.keyboard.press("Escape");
    await expect(page.getByTestId("file-image-lightbox")).toBeHidden();
  });
}

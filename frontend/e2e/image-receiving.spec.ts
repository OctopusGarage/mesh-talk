import type { Page } from "@playwright/test";
import { test, expect } from "./helpers/portable-evidence";
import { BOB, enterChat, seedThemeBeforeLoad } from "./helpers/session";

type ReceivingWindow = Window & {
  __mockEmit: (event: string, payload: unknown) => void;
  __imageReceiving: {
    done: number;
    ready: boolean;
    releaseRead: (() => void) | null;
    reads: number;
    thumbnailReads: number;
  };
  __TAURI_INTERNALS__: {
    invoke: (
      command: string,
      args: Record<string, unknown>,
    ) => Promise<unknown>;
  };
};

async function seedImage(
  page: Page,
  done = 0,
  delayedDecode = false,
  early = false,
) {
  await enterChat(page);
  const png = await page.evaluate(
    ({ account, device, done, delayedDecode, early }) => {
      const win = window as unknown as ReceivingWindow;
      win.__imageReceiving = {
        done,
        ready: false,
        releaseRead: null,
        reads: 0,
        thumbnailReads: 0,
      };
      const canvas = document.createElement("canvas");
      canvas.width = 800;
      canvas.height = delayedDecode ? 1024 : 600;
      const context = canvas.getContext("2d")!;
      context.fillStyle = "#d3e9df";
      context.fillRect(0, 0, canvas.width, canvas.height);
      context.fillStyle = "#356b60";
      context.fillRect(80, 80, 640, 440);
      const base64 = canvas.toDataURL("image/png").split(",")[1];
      const bytes = Uint8Array.from(atob(base64), (char) =>
        char.charCodeAt(0),
      ).buffer;
      const original = win.__TAURI_INTERNALS__.invoke;
      win.__TAURI_INTERNALS__.invoke = async (command, args) => {
        const probe = win.__imageReceiving;
        if (command === "file_statuses")
          return (args.fileConvs as string[]).map((file_conv) => ({
            file_conv,
            done: probe.done,
            total: 4,
            ready: probe.ready,
            ...(early && { consent: "accepted", transfer_mode: "encrypted" }),
          }));
        if (command === "early_thumbnail") {
          probe.thumbnailReads++;
          return bytes;
        }
        if (
          (command === "read_media" || command === "read_media_preview") &&
          args.fileConv === "receiving-image"
        ) {
          probe.reads++;
          await new Promise<void>((resolve) => {
            probe.releaseRead = resolve;
          });
          return bytes;
        }
        if (command === "owner_account_history" && args.account === account)
          return [
            {
              id: "receiving-message",
              from_me: false,
              who: device,
              text: "",
              wall_clock: 1700000000000,
              reply_to: null,
              file: {
                name: "receipt.png",
                image_dimensions: delayedDecode
                  ? [canvas.width, canvas.height]
                  : undefined,
                size: bytes.byteLength,
                mime: "image/png",
                file_conv: "receiving-image",
                media: true,
              },
            },
          ];
        return original(command, args);
      };
      if (delayedDecode) {
        // Keep the real <img> load path pending after the media read has completed.
        // This fixture URL is fulfilled with the same PNG; production uses Blob URLs.
        const createObjectURL = URL.createObjectURL.bind(URL);
        URL.createObjectURL = (value) =>
          win.__imageReceiving.reads === 1 &&
          value instanceof Blob &&
          value.type === "image/png"
            ? `${location.origin}/receiving-fixture.png`
            : createObjectURL(value);
      }
      return base64;
    },
    { ...BOB, done, delayedDecode, early },
  );
  await page.getByTestId(`conversation-row-${BOB.account}`).click();
  return { row: page.locator('[data-message-id="receiving-message"]'), png };
}

test("image receipt preserves its frame through chunks, local read and image loading", async ({
  page,
}) => {
  let releaseImage!: () => void;
  let requestImage!: () => void;
  const requested = new Promise<void>((resolve) => {
    requestImage = resolve;
  });
  const release = new Promise<void>((resolve) => {
    releaseImage = resolve;
  });
  let png = "";
  await page.route("**/receiving-fixture.png", async (route) => {
    requestImage();
    await release;
    await route.fulfill({
      contentType: "image/png",
      body: Buffer.from(png, "base64"),
    });
  });
  try {
    const seeded = await seedImage(page, 0, true);
    png = seeded.png;
    const row = seeded.row;
    const initial = await row.boundingBox();
    const frame = row.locator("[data-media-frame]");
    const expectReservedFrame = async () => {
      const box = await frame.boundingBox();
      expect(box!.width).toBeCloseTo(250, 1);
      expect(box!.height).toBeCloseTo(320, 1);
    };
    await expectReservedFrame();
    await expect(row.getByRole("progressbar")).toHaveAttribute(
      "aria-valuenow",
      "0",
    );
    await expect(
      row.getByRole("status").filter({ hasText: /^Waiting for image$/ }),
    ).toBeVisible();
    const waiting = row.locator(".image-wait-surface");
    await expect(waiting).toBeVisible();
    await expect(waiting).toHaveText("");
    const motion = () =>
      waiting.evaluate((el) => {
        const style = getComputedStyle(el, "::before");
        return [style.animationName, style.animationIterationCount];
      });
    await page.emulateMedia({ reducedMotion: "no-preference" });
    await expect.poll(motion).toEqual(["image-wait-light", "2"]);
    const dot = waiting.locator(".image-wait-dots circle").first();
    await expect(dot).toHaveCSS("animation-name", "image-wait-pulse");
    await expect(dot).toHaveCSS("animation-iteration-count", "3");
    await page.emulateMedia({ reducedMotion: "reduce" });
    await expect.poll(motion).toEqual(["none", "1"]);
    await expect(dot).toHaveCSS("animation-name", "none");
    await expect(row.getByText("0%", { exact: true })).toHaveCount(0);
    expect(
      await page.evaluate(
        () => (window as unknown as ReceivingWindow).__imageReceiving.reads,
      ),
    ).toBe(0);
    await page.evaluate(async () => {
      const host = window as unknown as ReceivingWindow;
      host.__imageReceiving.done = 3;
      const identity = await host.__TAURI_INTERNALS__.invoke(
        "owner_node_identity",
        { owner: "u_self" },
      );
      host.__mockEmit("node-state-changed", {
        ...(identity as Record<string, unknown>),
        kind: "files",
      });
    });
    await expect(row.getByRole("progressbar")).toHaveAttribute(
      "aria-valuenow",
      "75",
    );
    await expect(row.getByText("Receiving image · 75%")).toBeVisible();
    await expectReservedFrame();
    await page.evaluate(async () => {
      const host = window as unknown as ReceivingWindow;
      host.__imageReceiving.done = 4;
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
      row.getByRole("status").filter({ hasText: /^Preparing image$/ }),
    ).toBeVisible();
    await expect(row.getByRole("progressbar")).toHaveCount(0);
    await page.evaluate(async () => {
      const host = window as unknown as ReceivingWindow;
      host.__imageReceiving.ready = true;
      const identity = await host.__TAURI_INTERNALS__.invoke(
        "owner_node_identity",
        { owner: "u_self" },
      );
      host.__mockEmit("node-state-changed", {
        ...(identity as Record<string, unknown>),
        kind: "files",
      });
    });
    await expect
      .poll(() =>
        page.evaluate(
          () => (window as unknown as ReceivingWindow).__imageReceiving.reads,
        ),
      )
      .toBe(1);
    await expect(row.getByTestId("file-image")).toHaveCount(0);
    await expectReservedFrame();
    const preparingSurface = await waiting.elementHandle();
    await page.evaluate(() =>
      (window as unknown as ReceivingWindow).__imageReceiving.releaseRead!(),
    );
    await requested;
    await expectReservedFrame();
    expect(await preparingSurface!.evaluate((el) => el.isConnected)).toBe(true);
    const image = row.getByTestId("file-image");
    await expect(image).toHaveCSS("opacity", "0");
    await expect(
      row.getByRole("button", { name: "View full size" }),
    ).toBeDisabled();
    await expect(
      row.getByRole("status").filter({ hasText: /^Preparing image$/ }),
    ).toBeVisible();
    releaseImage();
    await expect
      .poll(() =>
        image.evaluate((element) => (element as HTMLImageElement).naturalWidth),
      )
      .toBe(800);
    await expect(image).toHaveCSS("opacity", "1");
    await expect(
      row.getByRole("status").filter({ hasText: /^Preparing image$/ }),
    ).toHaveCount(0);
    await expect(
      row.getByRole("button", { name: "View full size" }),
    ).toBeEnabled();
    await expectReservedFrame();
    const final = await row.boundingBox();
    expect(Math.abs(final!.height - initial!.height)).toBeLessThanOrEqual(1);
    await page.emulateMedia({ reducedMotion: "no-preference" });
    await image.click();
    const dialog = page.getByTestId("file-image-lightbox");
    await expect(dialog).toBeVisible();
    const preview = dialog.getByTestId("image-preview-backdrop");
    await expect(preview).toBeVisible();
    await expect(preview).toHaveCSS("background-image", /receiving-fixture/);
    await expect(dialog.locator("img")).toBeHidden();
    await expect(dialog.getByRole("status")).toHaveText("Preparing image");
    await expect(dialog.locator(".image-original-wait")).toHaveCSS(
      "animation-name",
      "image-wait-appear",
    );
    await page.emulateMedia({ reducedMotion: "reduce" });
    await expect(dialog.locator(".image-original-wait")).toHaveCSS(
      "animation-name",
      "none",
    );
    await expect
      .poll(() =>
        page.evaluate(
          () => (window as unknown as ReceivingWindow).__imageReceiving.reads,
        ),
      )
      .toBe(2);
    await page.evaluate(() =>
      (window as unknown as ReceivingWindow).__imageReceiving.releaseRead!(),
    );
    const original = dialog.locator("img");
    await expect(original).toBeVisible();
    await expect(preview).toHaveCount(0);
    const firstBounds = await original.boundingBox();
    await page.keyboard.press("Escape");
    await expect(dialog).toBeHidden();
    await image.click();
    await expect(original).toBeVisible();
    await expect(preview).toHaveCount(0);
    const reopened = await original.boundingBox();
    for (const axis of ["width", "height", "x", "y"] as const)
      expect(reopened![axis]).toBeCloseTo(firstBounds![axis], 1);
    expect(
      await page.evaluate(
        () => (window as unknown as ReceivingWindow).__imageReceiving.reads,
      ),
    ).toBe(2);
    await page.keyboard.press("Escape");
    await expect(
      row.getByRole("button", { name: "View full size" }),
    ).toBeFocused();
  } finally {
    releaseImage();
  }
});

test("keeps an early image in its frame until the local preview loads", async ({
  page,
}) => {
  const { row } = await seedImage(page, 2, false, true);
  const thumb = row.locator('img[alt=""]');
  await expect(thumb).toBeVisible();
  const frame = row.locator("[data-media-frame]");
  const before = await frame.boundingBox();
  await page.evaluate(async () => {
    const host = window as unknown as ReceivingWindow;
    host.__imageReceiving.done = 4;
    host.__imageReceiving.ready = true;
    const identity = await host.__TAURI_INTERNALS__.invoke(
      "owner_node_identity",
      { owner: "u_self" },
    );
    host.__mockEmit("node-state-changed", {
      ...(identity as Record<string, unknown>),
      kind: "files",
    });
  });
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as unknown as ReceivingWindow).__imageReceiving.reads,
      ),
    )
    .toBe(1);
  await expect(thumb).toBeVisible();
  await expect(row.getByRole("button", { name: "View full size" })).toHaveCount(
    0,
  );
  await page.evaluate(() =>
    (window as unknown as ReceivingWindow).__imageReceiving.releaseRead!(),
  );
  await expect(row.getByTestId("file-image")).toHaveCSS("opacity", "1");
  await expect(thumb).toHaveCount(0);
  expect((await frame.boundingBox())!.height).toBeCloseTo(before!.height, 1);
  expect(
    await page.evaluate(
      () =>
        (window as unknown as ReceivingWindow).__imageReceiving.thumbnailReads,
    ),
  ).toBe(1);
});

for (const theme of ["light", "dark", "oled", "cat-acrylic"]) {
  test(`image progress stays legible and bounded in ${theme}`, async ({
    page,
  }, testInfo) => {
    await seedThemeBeforeLoad(page, theme);
    await page.setViewportSize({
      width: theme === "dark" ? 760 : 1280,
      height: 800,
    });
    const { row } = await seedImage(page, 3);
    const progress = row.getByRole("progressbar");
    await expect(progress).toHaveAttribute("aria-valuenow", "75");
    const frame = row.locator('[title="receipt.png"]');
    const dimensions = await frame.boundingBox();
    expect(dimensions!.width).toBeLessThanOrEqual(320);
    expect(dimensions!.width / dimensions!.height).toBeCloseTo(4 / 3, 1);
    const contrast = await frame.evaluate((element) => {
      const canvas = document.createElement("canvas");
      canvas.width = canvas.height = 1;
      const ctx = canvas.getContext("2d")!;
      const color = (value: string) => {
        ctx.clearRect(0, 0, 1, 1);
        ctx.fillStyle = value;
        ctx.fillRect(0, 0, 1, 1);
        return Array.from(ctx.getImageData(0, 0, 1, 1).data);
      };
      const luminance = (rgb: number[]) =>
        rgb
          .slice(0, 3)
          .map((value) => {
            const channel = value / 255;
            return channel <= 0.04045
              ? channel / 12.92
              : ((channel + 0.055) / 1.055) ** 2.4;
          })
          .reduce(
            (sum, channel, i) => sum + channel * [0.2126, 0.7152, 0.0722][i],
            0,
          );
      const background = color(getComputedStyle(element).backgroundColor);
      const against = (foreground: number[]) => {
        const a = luminance(foreground),
          b = luminance(background);
        return (Math.max(a, b) + 0.05) / (Math.min(a, b) + 0.05);
      };
      return {
        alpha: background[3],
        text: Array.from(element.querySelectorAll("p")).map((text) =>
          against(color(getComputedStyle(text).color)),
        ),
        ring: against(
          color(
            getComputedStyle(element.querySelector("circle:last-of-type")!)
              .color,
          ),
        ),
        overflow: element.scrollWidth > element.clientWidth,
      };
    });
    expect(contrast.alpha).toBe(255);
    expect(contrast.text.every((ratio) => ratio >= 4.5)).toBe(true);
    expect(contrast.ring).toBeGreaterThanOrEqual(3);
    expect(contrast.overflow).toBe(false);
    await page.emulateMedia({ reducedMotion: "reduce" });
    const ring = progress.locator("circle").last();
    await expect
      .poll(() =>
        ring.evaluate(
          (element) => getComputedStyle(element).transitionProperty,
        ),
      )
      .not.toContain("stroke-dashoffset");
    await testInfo.attach(`image-receiving-${theme}`, {
      body: await row.screenshot(),
      contentType: "image/png",
    });
  });
}

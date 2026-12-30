import { readFileSync } from "node:fs";
import { test, expect } from "./helpers/portable-evidence";
import { BOB, CHANNEL, enterChat, openBobDm } from "./helpers/session";

const clips = (
  JSON.parse(
    readFileSync(
      new URL("./fixtures/video-metadata.json", import.meta.url),
      "utf8",
    ),
  ) as {
    clips: Array<{
      width: number;
      height: number;
      base64: string;
      mime: string;
    }>;
  }
).clips;
async function holdPlayerSource(page: import("@playwright/test").Page) {
  await page.evaluate(() => {
    const original = HTMLMediaElement.prototype.setAttribute;
    const transforms: string[] = [];
    let finishSamples!: () => void;
    const samplesComplete = new Promise<void>((resolve) => {
      finishSamples = resolve;
    });
    const observer = new MutationObserver(() => {
      const player = document.querySelector(
        '[data-testid="file-video-player"]',
      );
      if (!player) return;
      observer.disconnect();
      let count = 0;
      function sample() {
        for (
          let parent = player!.parentElement;
          parent;
          parent = parent.parentElement
        ) {
          const transform = getComputedStyle(parent).transform;
          if (transform !== "none") transforms.push(transform);
        }
        if (++count < 18) requestAnimationFrame(sample);
        else finishSamples();
      }
      requestAnimationFrame(sample);
    });
    observer.observe(document.body, { childList: true, subtree: true });
    const held: Array<{ node: HTMLMediaElement; src: string }> = [];
    HTMLMediaElement.prototype.setAttribute = function (name, value) {
      if (name === "src" && this.tagName === "VIDEO") {
        held.push({ node: this, src: value });
        return;
      }
      return original.call(this, name, value);
    };
    Object.assign(window, {
      __playerTransforms: transforms,
      __playerSamplesComplete: samplesComplete,
      __releasePlayer: () => {
        HTMLMediaElement.prototype.setAttribute = original;
        for (const { node, src } of held) original.call(node, "src", src);
      },
    });
  });
}

for (const { width, height, viewport } of [
  { width: 640, height: 360, viewport: { width: 1040, height: 720 } },
  { width: 1920, height: 1080, viewport: { width: 760, height: 520 } },
  { width: 1080, height: 1920, viewport: { width: 760, height: 520 } },
]) {
  test(`video keeps ${width}x${height} geometry while metadata loads`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport);
    await enterChat(page);
    await page.evaluate(
      async ({ account, device, encoded }) => {
        const bytes = Uint8Array.from(atob(encoded), (value) =>
          value.charCodeAt(0),
        ).buffer;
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
          if (cmd === "read_media" && args.fileConv === "video-layout")
            return bytes;
          if (cmd === "file_statuses")
            return (args.fileConvs as string[]).map((file_conv) => ({
              file_conv,
              ready: true,
              done: 1,
              total: 1,
            }));
          const value = await original(cmd, args);
          if (cmd === "owner_account_history" && args.account === account)
            return [
              ...(value as unknown[]),
              {
                id: "video-layout",
                from_me: false,
                who: device,
                text: "",
                wall_clock: Date.now(),
                reply_to: null,
                file: {
                  file_conv: "video-layout",
                  name: "clip.webm",
                  size: bytes.byteLength,
                  media: true,
                  mime: "video/webm",
                },
              },
            ];
          return value;
        };
      },
      {
        ...BOB,
        encoded: clips.find(
          (clip) => clip.width === width && clip.height === height,
        )!.base64,
      },
    );
    await openBobDm(page);
    await expect(page.getByTestId("file-video")).toHaveJSProperty(
      "naturalWidth",
      Math.round(width * Math.min(1, 1280 / Math.max(width, height))),
    );
    await holdPlayerSource(page);
    await page.getByTestId("file-video").click();
    const player = page.getByTestId("file-video-player");
    await expect(player).toBeVisible();
    const preview = page.getByTestId("file-video-lightbox");
    const close = preview.getByRole("button", { name: "Close" });
    await expect(close).toBeFocused();
    await page.keyboard.press("Shift+Tab");
    await expect(preview.getByRole("button").last()).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(close).toBeFocused();
    // Keep playback and native controls on a stable, unscaled surface.
    await page.evaluate(
      () =>
        (window as unknown as { __playerSamplesComplete: Promise<void> })
          .__playerSamplesComplete,
    );
    expect(
      await page.evaluate(
        () =>
          (window as unknown as { __playerTransforms: string[] })
            .__playerTransforms,
      ),
    ).toEqual([]);
    // Layout dimensions must also stay stable while metadata is unavailable.
    const before = await player.evaluate((el) => ({
      width: (el as HTMLVideoElement).offsetWidth,
      height: (el as HTMLVideoElement).offsetHeight,
      ready: (el as HTMLVideoElement).readyState,
    }));
    expect(before.ready).toBe(0);
    await page.evaluate(() =>
      (window as unknown as { __releasePlayer: () => void }).__releasePlayer(),
    );
    await expect(player).toHaveJSProperty("videoWidth", width);
    const after = await player.evaluate((el) => ({
      width: (el as HTMLVideoElement).offsetWidth,
      height: (el as HTMLVideoElement).offsetHeight,
    }));
    expect(before).toMatchObject(after);
    expect(after.width).toBeLessThanOrEqual(viewport.width - 48);
    expect(after.height).toBeLessThanOrEqual(viewport.height - 48);
    expect(after.width / after.height).toBeCloseTo(width / height, 1);
    await page.keyboard.press("Escape");
    await expect(player).not.toBeVisible();
    await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
    await openBobDm(page);
    await expect(page.getByTestId("file-video")).toHaveJSProperty(
      "naturalWidth",
      Math.round(width * Math.min(1, 1280 / Math.max(width, height))),
    );
    await holdPlayerSource(page);
    await page.getByTestId("file-video").click();
    await page.evaluate(
      () =>
        (window as unknown as { __playerSamplesComplete: Promise<void> })
          .__playerSamplesComplete,
    );
    expect(
      await page.evaluate(
        () =>
          (window as unknown as { __playerTransforms: string[] })
            .__playerTransforms,
      ),
    ).toEqual([]);
    const cached = await player.evaluate((el) => ({
      width: (el as HTMLVideoElement).offsetWidth,
      height: (el as HTMLVideoElement).offsetHeight,
      ready: (el as HTMLVideoElement).readyState,
    }));
    expect(cached).toMatchObject({ ...after, ready: 0 });
    await page.evaluate(() =>
      (window as unknown as { __releasePlayer: () => void }).__releasePlayer(),
    );
    await expect(player).toHaveJSProperty("videoWidth", width);
  });
}

async function openPartialVideo(
  page: import("@playwright/test").Page,
  clip?: number[],
  userAgent?: string,
) {
  await enterChat(page);
  await page.evaluate(
    ({ account, device, clip, userAgent }) => {
      if (userAgent)
        Object.defineProperty(navigator, "userAgent", {
          value: userAgent,
        });
      const win = window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
          convertFileSrc: (path: string, protocol: string) => string;
        };
        fullReads: number;
        reads: number;
      };
      const api = win.__TAURI_INTERNALS__;
      const original = api.invoke;
      win.fullReads = 0;
      win.reads = 0;
      api.convertFileSrc = () =>
        clip
          ? "meshvideo://localhost/token"
          : location.origin + "/progressive-clip.webm";
      api.invoke = async (cmd, args) => {
        if (clip && cmd === "read_video_range") {
          if (args.token !== "token") throw Error("unexpected reader");
          if (Number(args.length) > 256 * 1024) throw Error("oversized range");
          win.reads++;
          const start = Number(args.start);
          return clip.slice(start, start + Math.min(Number(args.length), 1024));
        }
        if (cmd === "open_video_reader" && args.fileConv === "partial")
          return "token";
        if (cmd === "close_video_reader" || cmd === "activate_video_reader")
          return;
        if (
          ["read_file", "read_media"].includes(cmd) &&
          args.fileConv === "partial"
        )
          win.fullReads++;
        if (cmd === "file_statuses")
          return (args.fileConvs as string[]).map((file_conv) => ({
            file_conv,
            ready: false,
            done: 1,
            total: 4096,
            consent: "accepted",
            transfer_mode: "encrypted",
          }));
        const result = await original(cmd, args);
        if (cmd === "owner_account_history" && args.account === account)
          return [
            ...(result as unknown[]),
            {
              id: "partial-video",
              from_me: false,
              who: device,
              text: "",
              wall_clock: Date.now(),
              reply_to: null,
              file: {
                file_conv: "partial",
                name: "clip.webm",
                size: clip?.length ?? 180 * 1024 * 1024,
                media: false,
                mime: "video/webm",
              },
            },
          ];
        return result;
      };
    },
    { ...BOB, clip, userAgent },
  );
  await openBobDm(page);
}

for (const [platform, userAgent] of [
  [
    "Linux",
    "Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/605.1.15 Safari/605.1.15",
  ],
  [
    "macOS",
    "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15",
  ],
] as const) {
  test(`${platform} MediaSource decodes an incomplete WebM through bounded IPC`, async ({
    page,
    browserName,
  }) => {
    test.skip(
      browserName !== "chromium",
      "Portable MediaSource regression uses Chromium WebM support",
    );
    await openPartialVideo(
      page,
      Array.from(Buffer.from(clips[0].base64, "base64")),
      userAgent,
    );
    const video = page.locator('[data-video-reader] video[src^="blob:"]');
    await expect(video).toHaveJSProperty("videoWidth", clips[0].width);
    expect(
      await video.evaluate((el: HTMLVideoElement) => el.duration),
    ).toBeCloseTo(0.3, 2);
    await expect(video).toHaveJSProperty("paused", true);
    await video.evaluate(async (el: HTMLVideoElement) => {
      el.muted = true;
      await el.play();
    });
    await expect(video).toHaveJSProperty("ended", true);
    const reads = await page.evaluate(() => {
      const { reads, fullReads } = window as unknown as {
        reads: number;
        fullReads: number;
      };
      return { reads, fullReads };
    });
    expect(reads.reads).toBeGreaterThan(1);
    expect(reads.fullReads).toBe(0);
  });
}

test("accepted incomplete video decodes a frame from ranges without a full read", async ({
  page,
}) => {
  const bytes = Buffer.from(clips[0].base64, "base64");
  let ranges = 0;
  await page.route("**/progressive-clip.webm", async (route) => {
    const match = /^bytes=(\d+)-(\d*)$/.exec(
      route.request().headers().range ?? "",
    );
    if (!match) return route.abort();
    ranges++;
    const first = Number(match[1]);
    const last = Math.min(
      bytes.length - 1,
      match[2] ? Number(match[2]) : bytes.length - 1,
      first + 1023,
    );
    await route.fulfill({
      status: 206,
      headers: {
        "Content-Type": "video/webm",
        "Content-Range": `bytes ${first}-${last}/${bytes.length}`,
        "Accept-Ranges": "bytes",
        "Cache-Control": "no-store",
      },
      body: bytes.subarray(first, last + 1),
    });
  });
  await openPartialVideo(page);
  const video = page.locator('video[src*="progressive-clip"]');
  await expect(video).toBeVisible();
  await expect
    .poll(() => video.evaluate((el: HTMLVideoElement) => el.readyState))
    .toBeGreaterThanOrEqual(2);
  await expect(video).toHaveJSProperty("paused", true);
  await expect(video).toHaveJSProperty("videoWidth", clips[0].width);
  // Simulate losing the reader after a real seek. Retry must reopen the
  // range-backed source at the same position, without autoplay or a full read.
  const position = await video.evaluate(async (el: HTMLVideoElement) => {
    el.muted = true;
    await el.play();
    el.pause();
    const seeked = new Promise<void>((resolve) =>
      el.addEventListener("seeked", () => resolve(), { once: true }),
    );
    el.currentTime = el.duration / 2;
    await seeked;
    const at = el.currentTime;
    el.dispatchEvent(new Event("error"));
    return at;
  });
  expect(position).toBeGreaterThan(0.1);
  expect(ranges).toBeGreaterThan(1);
  const beforeRetry = ranges;
  await page
    .locator("[data-video-reader] button")
    .filter({ hasText: /Retry/i })
    .click();
  await expect(video).toBeVisible();
  await expect
    .poll(() =>
      video.evaluate((el: HTMLVideoElement) =>
        el.readyState >= 2 && !el.seeking ? el.currentTime : -1,
      ),
    )
    .toBeCloseTo(position, 2);
  await expect(video).toHaveJSProperty("paused", true);
  expect(ranges).toBeGreaterThan(beforeRetry);
  // A route recovery must reopen the same position without another click.
  await video.evaluate((el: HTMLVideoElement) => {
    Object.defineProperty(el, "error", { value: { code: 2 } });
    el.dispatchEvent(new Event("error"));
  });
  const retry = page
    .locator("[data-video-reader] button")
    .filter({ hasText: /Retry/i });
  await expect(retry).toBeVisible();
  const beforeOnline = ranges;
  await page.evaluate(() => window.dispatchEvent(new Event("online")));
  await expect(video).toBeVisible();
  await expect
    .poll(() =>
      video.evaluate((el: HTMLVideoElement) =>
        el.readyState >= 2 && !el.seeking ? el.currentTime : -1,
      ),
    )
    .toBeCloseTo(position, 2);
  expect(ranges).toBeGreaterThan(beforeOnline);
  await expect(video).toHaveJSProperty("paused", true);
  await video.evaluate(async (el: HTMLVideoElement) => {
    el.muted = true;
    await el.play();
  });
  await expect(video).toHaveJSProperty("ended", true);
  expect(
    await page.evaluate(
      () => (window as unknown as { fullReads: number }).fullReads,
    ),
  ).toBe(0);
});

test("plays the selected clip in the group timeline before send confirmation", async ({
  page,
}) => {
  await enterChat(page);
  await page.getByTestId(`conversation-row-${CHANNEL.id}`).click();
  const input = page.getByTestId("composer-input");
  await input.evaluate((element, clip) => {
    const host = window as unknown as {
      __mockDeferNext(command: string): void;
    };
    host.__mockDeferNext("owner_submit_account_group_file");
    const bytes = Uint8Array.from(atob(clip.base64), (c) => c.charCodeAt(0));
    const data = new DataTransfer();
    data.items.add(new File([bytes], "local.webm", { type: "video/webm" }));
    element.dispatchEvent(
      new ClipboardEvent("paste", {
        clipboardData: data,
        bubbles: true,
        cancelable: true,
      }),
    );
  }, clips[0]);
  await expect(page.getByTestId("composer-pending-files")).toBeVisible();
  await input.press("Enter");
  const video = page.getByRole("log").getByTestId("outgoing-video-preview");
  await expect(video).toHaveJSProperty("videoWidth", clips[0].width);
  await video.evaluate(async (element) => {
    const player = element as HTMLVideoElement;
    player.muted = true;
    await player.play();
  });
  await expect(video).toHaveJSProperty("ended", true);
  await page.evaluate(() =>
    (
      window as unknown as { __mockReleaseDeferred(): void }
    ).__mockReleaseDeferred(),
  );
  await expect(page.locator('[data-outgoing-file="pending"]')).toHaveCount(0);
});

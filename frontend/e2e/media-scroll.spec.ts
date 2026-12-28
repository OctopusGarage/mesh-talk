import { test, expect } from "./helpers/portable-evidence";
import { enterChat, BOB } from "./helpers/session";

// Successful portable scenarios retain evidence in the full Chromium run.
test.use({ trace: "on" });

type MediaScrollProbe = {
  reads: Record<string, number>;
  pending: Array<() => void>;
  released: boolean;
};
type ProbeWindow = Window & {
  __mediaScroll: MediaScrollProbe;
  __flights: Animation[];
  __TAURI_INTERNALS__: {
    invoke: (cmd: string, args: Record<string, unknown>) => Promise<unknown>;
  };
};

async function seedImages(
  page: import("@playwright/test").Page,
  count = 60,
  media = { width: 800, height: 600, video: false, invalid: false },
  withDimensions = false,
  interleaveText = false,
) {
  await enterChat(page);
  await page.evaluate(
    ({ count, media, withDimensions, interleaveText }) => {
      const win = window as unknown as ProbeWindow;
      win.__mediaScroll = { reads: {}, pending: [], released: false };
      const canvas = document.createElement("canvas");
      canvas.width = media.width;
      canvas.height = media.height;
      canvas.getContext("2d")!.fillRect(0, 0, media.width, media.height);
      const png = Uint8Array.from(
        atob(canvas.toDataURL().split(",")[1]),
        (char) => char.charCodeAt(0),
      ).buffer;
      const original = win.__TAURI_INTERNALS__.invoke;
      win.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
        const probe = win.__mediaScroll;
        if (
          (cmd === "read_media" || cmd === "read_media_preview") &&
          String(args.fileConv).startsWith("scroll-image-")
        ) {
          const id = String(args.fileConv);
          probe.reads[id] = (probe.reads[id] ?? 0) + 1;
          if (!probe.released)
            await new Promise<void>((resolve) => probe.pending.push(resolve));
          return media.invalid ? new ArrayBuffer(1) : png;
        }
        if (
          cmd === "owner_account_history" &&
          args.account === "acc_bob_bbbb2222"
        ) {
          return Array.from({ length: count }, (_, i) => ({
            id: `scroll-message-${i}`,
            from_me: false,
            who: "device_bob_2222",
            text: interleaveText && i % 3 !== 1 ? `Reference row ${i}` : "",
            wall_clock: 1700000000000 + i * 1000,
            reply_to: null,
            file:
              interleaveText && i % 3 !== 1
                ? null
                : {
                    name: `image-${i}.${media.video ? "webm" : "png"}`,
                    size: png.byteLength,
                    mime: media.video ? "video/webm" : "image/png",
                    image_dimensions: withDimensions
                      ? [media.width, media.height]
                      : undefined,
                    file_conv: `scroll-image-${i}`,
                    media: true,
                  },
          }));
        }
        return original(cmd, args);
      };
    },
    { count, media, withDimensions, interleaveText },
  );
  await page.getByTestId(`conversation-row-${BOB.account}`).click();
}
async function releaseImages(page: import("@playwright/test").Page) {
  await page.evaluate(() => {
    const probe = (window as unknown as ProbeWindow).__mediaScroll;
    probe.released = true;
    for (const resolve of probe.pending.splice(0)) resolve();
  });
}

// A virtualized row may be absent between renders. Sample decode and geometry
// in one browser task; the outer assertion owns readiness, not a locator wait.
async function readMediaRow(
  page: Pick<import("@playwright/test").Page, "evaluate">,
  messageId: string,
) {
  return page.evaluate((id) => {
    const rows = document.querySelectorAll(`[data-message-id="${id}"]`);
    if (rows.length > 1) throw new Error(`Duplicate message row: ${id}`);
    const row = rows[0];
    if (!row) return undefined;
    const images = row.querySelectorAll<HTMLImageElement>(
      '[data-testid="file-image"]',
    );
    if (images.length > 1) throw new Error(`Duplicate media image: ${id}`);
    const image = images[0];
    const box = image?.getBoundingClientRect();
    return {
      height: row.getBoundingClientRect().height,
      naturalWidth: image?.naturalWidth,
      imageAspectRatio:
        box && box.height > 0 ? box.width / box.height : undefined,
    };
  }, messageId);
}

test("message rows stay flat and Escape restores the actual menu opener", async ({
  page,
}) => {
  await page.setViewportSize({ width: 990, height: 760 });
  await seedImages(page, 3, undefined, true, true);
  await releaseImages(page);
  const imageRow = page.locator('[data-message-id="scroll-message-1"]');
  const textRow = page.locator('[data-message-id="scroll-message-2"]');
  await expect(imageRow.getByTestId("file-image")).toBeVisible();

  for (const [row, key] of [
    [imageRow, "Escape"],
    [textRow, "ArrowDown"],
  ] as const) {
    // A click in the gutter focuses the fallback row. A key then exposes
    // the browser outline, even though the click alone looked correct.
    await row.click({ position: { x: 8, y: 12 } });
    await page.keyboard.press(key);
    await expect(row).toBeFocused();
    await expect(row).toHaveCSS("outline-style", "none");
  }
  const history = page.locator(".conversation-log-surface");
  await history.focus();
  await expect(history).toBeFocused();
  await expect(history).toHaveCSS("outline-style", "none");

  const menu = page.getByTestId("message-context-menu");
  const more = imageRow.getByTestId("message-more");
  await imageRow.hover();
  await more.click();
  await expect(menu).toBeVisible();
  await page.mouse.move(0, 0);
  await page.keyboard.press("Escape");
  await expect(more).toBeFocused();
  await expect(more.locator("..")).toHaveCSS("opacity", "1");
  await expect(more).not.toHaveCSS("box-shadow", "none");

  // Reopen from the keyboard and navigate inside the menu before dismissal.
  await page.keyboard.press("Enter");
  await expect(menu).toBeVisible();
  await page.keyboard.press("Home");
  await expect(
    menu
      .getByRole("menuitem")
      .and(page.locator(':not([aria-disabled="true"])'))
      .first(),
  ).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(more).toBeFocused();
  await expect(more.locator("..")).toHaveCSS("opacity", "1");
  await expect(more).not.toHaveCSS("box-shadow", "none");

  const bubble = textRow.locator('[aria-keyshortcuts="Shift+F10"]');
  await textRow.focus();
  for (let step = 0; step < 6; step++) {
    await page.keyboard.press("Tab");
    if (await bubble.evaluate((el) => el === document.activeElement)) break;
  }
  await expect(bubble).toBeFocused();
  await expect(bubble).not.toHaveCSS("outline-style", "none");
  await page.keyboard.press("Shift+F10");
  await expect(menu).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(bubble).toBeFocused();
  await expect(bubble).not.toHaveCSS("outline-style", "none");
});

test("image rows reserve their final geometry before bytes load", async ({
  page,
}) => {
  await seedImages(page, 1);
  const row = page.locator('[data-message-id="scroll-message-0"]');
  await expect(row.getByRole("status")).toBeVisible();
  let before = 0;
  await expect
    .poll(async () => {
      before = (await row.boundingBox())?.height ?? 0;
      return before;
    })
    .toBeGreaterThan(0);
  await releaseImages(page);
  const image = row.getByTestId("file-image");
  await expect
    .poll(() => image.evaluate((el) => (el as HTMLImageElement).naturalWidth))
    .toBe(800);
  await expect
    .poll(
      async () => {
        const box = await row.boundingBox();
        return box ? Math.abs(box.height - before) : undefined;
      },
      { message: "Loading must not resize a media row" },
    )
    .toBeLessThanOrEqual(1);
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await page.evaluate(() => {
    const flights = ((window as unknown as ProbeWindow).__flights =
      [] as Animation[]);
    const animate = Element.prototype.animate;
    Element.prototype.animate = function (...args) {
      const animation = animate.apply(this, args);
      if (this.hasAttribute("data-image-stage")) flights.push(animation);
      return animation;
    };
  });
  const countFlights = () =>
    page.evaluate(() => (window as unknown as ProbeWindow).__flights.length);
  const stage = page.locator("[data-image-stage]");
  await image.click();
  await expect(stage).toBeVisible();
  const bounds = await stage.evaluate(async (el) => {
    await (window as unknown as ProbeWindow).__flights[0].finished;
    return el.getBoundingClientRect().toJSON();
  });
  const thumb = (await image.boundingBox())!;
  const scroll = () =>
    page
      .getByRole("log", { includeHidden: true })
      .evaluate((el) => el.scrollTop);
  const initialScroll = await scroll();
  const toolbar = page.locator('[data-preview-bar][role="group"]');
  await toolbar.evaluate((el) => {
    el.style.maxWidth = "144px";
  });
  const steps =
    (await page
      .getByTestId("file-image-lightbox")
      .locator("button:enabled")
      .count()) + 2;
  for (const key of [
    ...Array(steps).fill("Tab"),
    ...Array(steps).fill("Shift+Tab"),
  ]) {
    await page.keyboard.press(key);
    expect(await scroll()).toBe(initialScroll);
    expect(
      await page.evaluate(() => {
        const el = document.activeElement!;
        const bar = el.closest("[data-preview-bar]");
        if (!bar) return true;
        const rect = el.getBoundingClientRect(),
          bounds = bar.getBoundingClientRect();
        return rect.left >= bounds.left - 1 && rect.right <= bounds.right + 1;
      }),
    ).toBe(true);
  }
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("file-image-lightbox")).toHaveCount(0);
  await expect(image.locator("xpath=ancestor::button[1]")).toBeFocused();
  expect(await countFlights()).toBe(2);
  const exit = await page.evaluate(() => {
    const [entry, animation] = (window as unknown as ProbeWindow).__flights;
    const entryOrigin = (entry.effect as KeyframeEffect).getKeyframes()[0];
    const origin = (animation.effect as KeyframeEffect).getKeyframes()[0];
    const matrix = new DOMMatrix(String(origin.transform));
    return {
      entry: entryOrigin.transform,
      exit: origin.transform,
      rate: animation.playbackRate,
      dx: matrix.e,
      dy: matrix.f,
    };
  });
  expect(exit.entry).toEqual(exit.exit);
  expect(await scroll()).toBe(initialScroll);
  expect(exit.rate).toBeLessThan(0);
  expect(bounds.x + bounds.width / 2 + exit.dx).toBeCloseTo(
    thumb.x + thumb.width / 2,
    0,
  );
  expect(bounds.y + bounds.height / 2 + exit.dy).toBeCloseTo(
    thumb.y + thumb.height / 2,
    0,
  );

  // Stretch only this entry to keep dismissal inside the running animation.
  const slowEntry = () =>
    image.evaluate((el) => {
      const animate = Element.prototype.animate;
      Element.prototype.animate = function (...args) {
        const animation = animate.apply(this, args);
        if (this.hasAttribute("data-image-stage")) {
          Element.prototype.animate = animate;
          animation.playbackRate = 0.001;
          animation.currentTime = 100;
        }
        return animation;
      };
      (el as HTMLImageElement).click();
    });
  await slowEntry();
  await expect(stage).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(stage).toHaveCount(0);
  expect(await countFlights()).toBe(3);
  expect(
    await page.evaluate(
      () => (window as unknown as ProbeWindow).__flights[2].playbackRate,
    ),
  ).toBeLessThan(0);

  await image.click();
  await stage.evaluate(async () => {
    await (window as unknown as ProbeWindow).__flights[3].finished;
  });
  await image.evaluate((el) => {
    el.style.transform = "translateY(-200vh)";
  });
  await page.keyboard.press("Escape");
  await expect(stage).toHaveCount(0);
  expect(await countFlights()).toBe(4);
  await image.evaluate((el) => {
    el.style.transform = "";
  });
  await slowEntry();
  await expect(stage).toBeVisible();
  await page.keyboard.press("Equal");
  await expect(stage.locator("[data-zoomed]")).toHaveCount(1);
  expect(
    await page.evaluate(
      () => (window as unknown as ProbeWindow).__flights[4].playState,
    ),
  ).toBe("idle");
  await page.keyboard.press("Escape");
  await expect(stage).toHaveCount(0);
  expect(await countFlights()).toBe(5);
  await page.emulateMedia({ reducedMotion: "reduce" });
  await image.click();
  await expect(stage).toBeVisible();
  expect(await countFlights()).toBe(5);
  await page.keyboard.press("Escape");
  await expect(page.getByTestId("file-image-lightbox")).toHaveCount(0);
});

test("scrolling away and returning to latest reuses media without changing row height", async ({
  page,
}) => {
  await seedImages(page, 60, {
    width: 1600,
    height: 200,
    video: false,
    invalid: false,
  });
  const row = page.locator('[data-message-id="scroll-message-59"]');
  const log = page.getByRole("log");
  // Sample the live edge inside the browser. Resolving the accessible log
  // for each sample can consume the assertion budget before reading scrollTop.
  const waitForLiveEdge = () =>
    page.waitForFunction(() => {
      const scroller = document.querySelector('[role="log"]');
      return (
        scroller !== null &&
        scroller.scrollTop > 0 &&
        Math.abs(
          scroller.scrollHeight - scroller.clientHeight - scroller.scrollTop,
        ) <= 1
      );
    });
  await expect(row.getByRole("status")).toBeVisible();
  await waitForLiveEdge();
  await expect(log).toHaveCSS("overscroll-behavior-y", "none");
  await expect(row).toBeInViewport();
  await releaseImages(page);
  // Decode and layout belong to the same mounted row. The virtualizer can
  // retire it between two successful browser observations.
  await expect
    .poll(() => readMediaRow(page, "scroll-message-59"))
    .toMatchObject({
      naturalWidth: 1600,
      imageAspectRatio: expect.closeTo(8, 1),
    });
  await expect(row).toBeVisible();
  // Verify the live edge again after the legacy images change layout.
  await waitForLiveEdge();
  // Capture a positive baseline through the same nonwaiting geometry observer.
  let initialHeight = 0;
  await expect
    .poll(async () => {
      initialHeight =
        (await readMediaRow(page, "scroll-message-59"))?.height ?? 0;
      return initialHeight;
    })
    .toBeGreaterThan(0);
  const readsBefore = await page.evaluate(
    () =>
      (window as unknown as ProbeWindow).__mediaScroll.reads["scroll-image-59"],
  );
  // This fixture owns a cache-remount boundary, not browser paging behavior.
  // Let trusted input reach React's reader handler, then set that boundary in
  // the same event task so queued layout corrections cannot consume the intent.
  await log.focus();
  await expect(log).toBeFocused();
  await log.evaluate((scroller) => {
    window.addEventListener(
      "keydown",
      (event) => {
        if (event.target !== scroller || event.key !== "Home") return;
        event.preventDefault();
        scroller.scrollTo({ top: 0, behavior: "instant" });
      },
      { once: true },
    );
  });
  await log.press("Home");
  await expect.poll(() => log.evaluate((element) => element.scrollTop)).toBe(0);
  await expect(row).toHaveCount(0);
  // This observer exposes one DOM snapshot, so a future attachment-waiting
  // implementation fails this absent-row control immediately.
  const snapshotOnly = {
    evaluate: page.evaluate.bind(page),
  };
  expect(await readMediaRow(snapshotOnly, "scroll-message-59")).toBeUndefined();
  await page.getByTestId("jump-to-latest").click();
  await expect(row.getByTestId("file-image")).toBeVisible();
  // The virtualizer can replace this row after visibility but before geometry
  // is read. A missing box is pending, never a successful height measurement.
  await expect
    .poll(async () => (await readMediaRow(page, "scroll-message-59"))?.height)
    .toBe(initialHeight);
  const readsAfter = await page.evaluate(
    () =>
      (window as unknown as ProbeWindow).__mediaScroll.reads["scroll-image-59"],
  );
  expect(readsAfter, "Virtualized remount must reuse the live media URL").toBe(
    readsBefore,
  );
  // Independent sampler controls must not consume the cache retention window.
  // Preserve the strict locator's duplicate rejection even for hidden images.
  await page.evaluate(() => {
    const control = document.createElement("div");
    control.dataset.messageId = "media-snapshot-control";
    control.hidden = true;
    const canvas = document.createElement("canvas");
    canvas.width = 16;
    canvas.height = 16;
    canvas.getContext("2d")!.fillRect(0, 0, 16, 16);
    for (let index = 0; index < 2; index++) {
      const image = document.createElement("img");
      image.src = canvas.toDataURL();
      image.alt = "Duplicate-image validation fixture";
      image.dataset.testid = "file-image";
      control.append(image);
    }
    document.body.append(control);
  });
  try {
    await expect(
      readMediaRow(snapshotOnly, "media-snapshot-control"),
    ).rejects.toThrow("Duplicate media image");
  } finally {
    await page.evaluate(() => {
      document
        .querySelector('[data-message-id="media-snapshot-control"]')
        ?.remove();
    });
  }
});

for (const withDimensions of [true, false]) {
  for (const [label, width, height] of [
    ["portrait", 300, 900],
    ["panorama", 1600, 200],
    ["square", 640, 640],
    ["small", 48, 32],
  ] as const) {
    test(`${label} ${withDimensions ? "dimensioned" : "legacy"} images fit their original proportions without padding in a short window`, async ({
      page,
    }) => {
      await page.setViewportSize({ width: 820, height: 620 });
      await seedImages(
        page,
        1,
        { width, height, video: false, invalid: false },
        withDimensions,
      );
      const row = page.locator('[data-message-id="scroll-message-0"]');
      await expect(row.getByRole("status")).toBeVisible();
      const waitingFrame = row.locator("[data-media-frame]");
      if (withDimensions)
        await expect
          .poll(async () => {
            const box = await waitingFrame.boundingBox();
            return box && box.width / box.height;
          })
          .toBeCloseTo(width / height, 1);
      const waitingHeight = (await row.boundingBox())!.height;
      await releaseImages(page);
      const image = row.getByTestId("file-image");
      await expect
        .poll(() =>
          image.evaluate(
            (element) => (element as HTMLImageElement).naturalWidth,
          ),
        )
        .toBe(width);
      const measurement = {
        current: null as {
          image: { width: number; height: number };
          frame: { width: number; height: number };
        } | null,
      };
      await expect
        .poll(async () => {
          // Keep image and frame geometry from the same visible, decoded instance.
          measurement.current = await image.evaluate(
            (element: HTMLImageElement, expectedWidth) => {
              const box = element.getBoundingClientRect();
              const frame = element.parentElement?.getBoundingClientRect();
              if (
                getComputedStyle(element).visibility !== "visible" ||
                element.naturalWidth !== expectedWidth ||
                box.width === 0 ||
                box.height === 0 ||
                !frame ||
                frame.width === 0 ||
                frame.height === 0
              )
                return null;
              return {
                image: { width: box.width, height: box.height },
                frame: { width: frame.width, height: frame.height },
              };
            },
            width,
          );
          const box = measurement.current?.image;
          return box ? box.width / box.height : undefined;
        })
        .toBeCloseTo(width / height, 1);
      const { image: box, frame } = measurement.current!;
      expect(box.width).toBeLessThanOrEqual(Math.min(width, 320));
      expect(box.height).toBeLessThanOrEqual(Math.min(height, 320));
      expect(Math.abs(frame.width - box.width)).toBeLessThanOrEqual(1);
      expect(Math.abs(frame.height - box.height)).toBeLessThanOrEqual(1);
      if (withDimensions)
        expect(
          Math.abs((await row.boundingBox())!.height - waitingHeight),
        ).toBeLessThanOrEqual(1);
      await expect(image).toHaveCSS("object-fit", "contain");
      await page.screenshot({ path: test.info().outputPath(`${label}.png`) });
      expect(
        await page.evaluate(
          () => document.documentElement.scrollWidth <= window.innerWidth,
        ),
      ).toBe(true);
    });
  }
}
test("panoramic image failure keeps recovery controls inside the card", async ({
  page,
}) => {
  await seedImages(
    page,
    1,
    { width: 1600, height: 200, video: false, invalid: true },
    true,
  );
  await releaseImages(page);
  const card = page.getByTestId("file-image-unsupported");
  await expect(card.getByTestId("media-fallback-save")).toBeEnabled();
  expect(
    await card.evaluate(
      (el) =>
        el.scrollHeight <= el.clientHeight && el.scrollWidth <= el.clientWidth,
    ),
  ).toBe(true);
  for (const action of await card.getByRole("button").all())
    await action.click({ trial: true });
});

for (const video of [false, true]) {
  test(`unsupported ${video ? "video" : "image"} retains its loading geometry`, async ({
    page,
  }) => {
    await seedImages(page, 1, {
      width: 800,
      height: 600,
      video,
      invalid: true,
    });
    const row = page.locator('[data-message-id="scroll-message-0"]');
    await expect(row.getByRole("status")).toBeVisible();
    const before = await row.evaluate(
      (element) => element.getBoundingClientRect().height,
    );
    await releaseImages(page);
    await expect(
      row.getByTestId(video ? "file-video" : "file-image-unsupported"),
    ).toBeVisible();
    expect(
      await row.evaluate((element) => element.getBoundingClientRect().height),
    ).toBe(before);
    if (video) {
      await row.getByTestId("file-video").click();
      await expect(page.getByTestId("file-video-unsupported")).toBeVisible();
      await expect(page.getByTestId("media-detail-save")).toBeEnabled();
    } else await expect(row.getByTestId("media-fallback-save")).toBeEnabled();
  });
}

for (const scenario of ["dimensioned", "legacy", "legacy with pauses"]) {
  const withDimensions = scenario === "dimensioned";
  const pauseForSettlement = scenario === "legacy with pauses";
  test(`scrolling upward through cold mixed ${withDimensions ? "dimensioned" : "legacy"} image rows keeps visible messages moving in the gesture direction${pauseForSettlement ? " after pauses" : ""}`, async ({
    page,
  }) => {
    await seedImages(
      page,
      60,
      { width: 200, height: 900, video: false, invalid: false },
      withDimensions,
      true,
    );
    const log = page.getByRole("log");
    await expect
      .poll(() =>
        log.evaluate((el) => el.scrollHeight - el.clientHeight - el.scrollTop),
      )
      .toBeLessThanOrEqual(1);
    await expect(
      log.locator('[data-message-id="scroll-message-59"]'),
    ).toBeInViewport();
    await log.hover();
    const sample = () =>
      log.evaluate((el) => {
        const bounds = el.getBoundingClientRect();
        const positions: Record<string, number> = {};
        for (const row of el.querySelectorAll<HTMLElement>(
          "[data-message-id]",
        )) {
          const r = row.getBoundingClientRect();
          if (r.bottom > bounds.top && r.top < bounds.bottom)
            positions[row.dataset.messageId!] = r.top;
        }
        return positions;
      });
    let previous = await sample();
    const movements: Array<{
      frame: number;
      id: string;
      before: number;
      after: number;
    }> = [];
    let sharedSamples = 0,
      greatestReversal = 0,
      distance = 0;
    for (let i = 0; i < 30; i++) {
      // Replay gaps around the measured reversal in the scheduled Chromium run.
      // Keep the pre-pause sample so settlement movement is also checked.
      if (pauseForSettlement && (i === 25 || i === 26))
        await page.waitForTimeout(300);
      await page.mouse.wheel(0, -60);
      if (i === 6) await releaseImages(page);
      await page.evaluate(
        () =>
          new Promise<void>((ok) =>
            requestAnimationFrame(() =>
              requestAnimationFrame(() => setTimeout(ok, 0)),
            ),
          ),
      );
      const next = await sample();

      for (const [id, top] of Object.entries(next)) {
        if (previous[id] === undefined) continue;
        // Legacy decode may grow another visible row. The reader anchor is
        // the first visible message; dimensioned rows retain the stronger
        // all-row direction contract because their sizes are already known.
        if (!withDimensions && id !== Object.keys(previous)[0]) continue;
        const delta = top - previous[id];
        movements.push({ frame: i, id, before: previous[id], after: top });
        greatestReversal = Math.max(greatestReversal, -delta);
        distance = Math.max(distance, delta);
        sharedSamples++;
      }
      previous = next;
    }
    await test.info().attach("visible-row-movements", {
      body: JSON.stringify(movements),
      contentType: "application/json",
    });
    expect(sharedSamples).toBeGreaterThan(20);
    expect(distance).toBeGreaterThan(10);
    expect(greatestReversal).toBeLessThanOrEqual(1);
    // Opening at the newest message must not hydrate the oldest image as a
    // stepping stone. This gesture stays in the newest part of the history.
    expect(
      await page.evaluate(
        () =>
          (window as unknown as ProbeWindow).__mediaScroll.reads[
            "scroll-image-1"
          ] ?? 0,
      ),
    ).toBe(0);
    await expect(
      log.locator('[data-message-id="scroll-message-59"]'),
    ).not.toBeInViewport();
    // Deferred legacy geometry must settle as soon as the gesture ends.
    await expect
      .poll(() =>
        log.evaluate((el) => {
          const bounds = el.getBoundingClientRect();
          const visible = [
            ...el.querySelectorAll<HTMLImageElement>(
              '[data-testid="file-image"]',
            ),
          ].filter((image) => {
            const box = image.getBoundingClientRect();
            return box.bottom > bounds.top && box.top < bounds.bottom;
          });
          return (
            visible.length > 0 &&
            visible.every((image) => {
              const box = image.getBoundingClientRect();
              const frame = image
                .closest("[data-media-frame]")!
                .getBoundingClientRect();
              return (
                image.naturalWidth === 200 &&
                Math.abs(frame.width - box.width) <= 1 &&
                Math.abs(frame.height - box.height) <= 1
              );
            })
          );
        }),
      )
      .toBe(true);
  });
}

test("legacy decode preserves the first visible message while reading history", async ({
  page,
}) => {
  await seedImages(
    page,
    60,
    { width: 200, height: 900, video: false, invalid: false },
    false,
    true,
  );
  const log = page.getByRole("log");
  // Virtuoso lays out its initial rows while hidden. Their rectangles can
  // intersect the viewport before the list accepts a reader's first gesture.
  const newest = log.locator('[data-message-id="scroll-message-59"]');
  await expect(newest).toBeVisible();
  await expect(newest).toBeInViewport();
  await expect
    .poll(() =>
      log.evaluate((el) => el.scrollHeight - el.clientHeight - el.scrollTop),
    )
    .toBeLessThanOrEqual(1);
  await log.hover();
  await page.mouse.wheel(0, -500);
  await expect(page.getByTestId("jump-to-latest")).toBeVisible();
  // Exercise decode after the viewport owner's 250ms gesture window expires.
  await page.waitForTimeout(300);
  const anchor = await log.evaluate((el) => {
    const bounds = el.getBoundingClientRect();
    const row = [...el.querySelectorAll<HTMLElement>("[data-message-id]")].find(
      (row) => row.getBoundingClientRect().bottom > bounds.top,
    );
    if (!row) throw new Error("No visible reading anchor");
    const bottomGap = el.scrollHeight - el.clientHeight - el.scrollTop;
    if (bottomGap <= 48)
      throw new Error(
        `Reading anchor must be outside the live edge (gap: ${bottomGap}px)`,
      );
    return {
      id: row.dataset.messageId!,
      offset: row.getBoundingClientRect().top - bounds.top,
    };
  });
  await releaseImages(page);
  await expect
    .poll(() =>
      log
        .locator('[data-testid="file-image"]')
        .evaluateAll((images) =>
          images.some(
            (image) => (image as HTMLImageElement).naturalWidth === 200,
          ),
        ),
    )
    .toBe(true);
  const offsets = await log.evaluate(async (el, anchor) => {
    const samples: number[] = [];
    for (let frame = 0; frame < 12; frame++) {
      // ResizeObserver runs after animation callbacks but before paint. Sample
      // the completed frame rather than its intermediate layout.
      await new Promise<void>((resolve) =>
        requestAnimationFrame(() => setTimeout(resolve, 0)),
      );
      const row = [
        ...el.querySelectorAll<HTMLElement>("[data-message-id]"),
      ].find((row) => row.dataset.messageId === anchor.id);
      if (!row) throw new Error("Reading anchor disappeared during decode");
      samples.push(
        row.getBoundingClientRect().top - el.getBoundingClientRect().top,
      );
    }
    return samples;
  }, anchor);
  for (const offset of offsets)
    expect(Math.abs(offset - anchor.offset)).toBeLessThanOrEqual(1);
});

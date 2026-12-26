import { expect, test, type Locator } from "@playwright/test";
import { servePublicSite } from "./helpers/public-site";

// During a switch the player is intentionally detached. A missing single-element
// assertion can trigger a full-page ARIA snapshot that crashes headless Firefox.
// Sample only the reel and require exactly one player with the requested source.
async function expectClip(player: Locator, clip: string) {
  await expect
    .poll(() =>
      player.evaluateAll((nodes) =>
        nodes.map((node) => node.getAttribute("src")),
      ),
    )
    .toEqual([expect.stringMatching(new RegExp(`tour-${clip}\\.mp4$`))]);
}

let hosted: Awaited<ReturnType<typeof servePublicSite>>;
test.beforeAll(async () => {
  hosted = await servePublicSite();
});
test.afterAll(async () => {
  await hosted?.close();
});
test.beforeEach(async ({ page }) => {
  await page.route("https://api.github.com/repos/**", (route) =>
    route.fulfill({ status: 503, json: { message: "Offline fixture" } }),
  );
});

for (const reducedMotion of ["no-preference", "reduce"] as const) {
  test(`preview and gallery stay usable with ${reducedMotion} motion`, async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion });
    await page.goto(hosted.url);
    const preview = page.locator("#customization-image");
    await expect(page.locator("h1")).toBeVisible();
    await page.locator("#theme-barcelona").click();
    await expect(preview).toHaveAttribute("src", /hero-barcelona\.webp$/);
    await page.locator("#theme-argentina").click();
    await expect(preview).toHaveAttribute("src", /hero-argentina\.webp$/);

    const opener = page.locator(".customization-link");
    await opener.click();
    const viewer = page.locator(".image-viewer");
    await expect(viewer).toBeVisible();
    await expect(viewer.locator("img")).toHaveAttribute(
      "src",
      /hero-argentina@2x\.webp$/,
    );
    const position = await viewer.locator(".viewer-position").textContent();
    await page.keyboard.press("ArrowRight");
    await expect(viewer.locator(".viewer-position")).not.toHaveText(position!);
    // Closing during a transition must immediately release the native modal
    // and restore its opener, with no delayed animation resurrecting it.
    await page.keyboard.press("Escape");
    await expect(viewer).toBeHidden();
    await expect(opener).toBeFocused();
    await opener.click();
    await expect(viewer).toBeVisible();
    await expect(viewer.locator("img")).toHaveAttribute(
      "src",
      /hero-argentina@2x\.webp$/,
    );
    await page.keyboard.press("Escape");
    await expect(opener).toBeFocused();

    await expect
      .poll(() => page.evaluate(() => document.getAnimations().length))
      .toBe(0);
    await expect(preview).toHaveCSS("opacity", "1");
    await expect(preview).toHaveCSS("transform", "none");
  });
}

test("a live reduced-motion preference cancels arrivals and future transitions", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await page.goto(hosted.url);
  await page.locator(".preview-link").click();
  await page.emulateMedia({ reducedMotion: "reduce" });
  await expect
    .poll(() => page.evaluate(() => document.getAnimations().length))
    .toBe(0);
  const viewer = page.locator(".image-viewer");
  await expect(viewer).toHaveCSS("transform", "none");
  await page.keyboard.press("ArrowRight");
  await expect(viewer.locator(".viewer-position")).toHaveText(/^2 \/ /);
  await expect(viewer.locator("img")).toHaveCSS("transform", "none");
  expect(await page.evaluate(() => document.getAnimations().length)).toBe(0);
  await page.keyboard.press("Escape");
  await expect(page.locator(".preview-link")).toBeFocused();
});

test("a native gallery arrival is bounded and does not delay dismissal", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await page.goto(hosted.url);
  const animations = await page
    .locator(".preview-link")
    .evaluate(async (link) => {
      (link as HTMLAnchorElement).click();
      await new Promise(requestAnimationFrame);
      return document
        .querySelector(".image-viewer")!
        .getAnimations()
        .map((animation) => animation.effect!.getComputedTiming());
    });
  expect(animations.length).toBeGreaterThan(0);
  for (const timing of animations) {
    expect(timing.iterations).toBe(1);
    expect(Number(timing.endTime)).toBeLessThanOrEqual(800);
  }
  await page.keyboard.press("Escape");
  await expect(page.locator(".image-viewer")).toBeHidden();
  await expect(page.locator(".preview-link")).toBeFocused();
});

test("late image loading cannot restore an outdated theme or leave motion running", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "no-preference" });
  let releaseImage!: () => void;
  const holdImage = new Promise<void>((resolve) => {
    releaseImage = resolve;
  });
  await page.route("**/screenshots/hero-barcelona.webp", async (route) => {
    await holdImage;
    await route.continue();
  });
  await page.goto(hosted.url);
  await page.locator("#theme-barcelona").click();
  await page.locator("#theme-argentina").click();
  releaseImage();
  const preview = page.locator("#customization-image");
  await expect(preview).toHaveAttribute("src", /hero-argentina\.webp$/);
  await expect
    .poll(() => preview.evaluate((image: HTMLImageElement) => image.complete))
    .toBe(true);
  await expect
    .poll(() => page.evaluate(() => document.getAnimations().length))
    .toBe(0);
  await expect(preview).toHaveCSS("opacity", "1");
  await expect(preview).toHaveCSS("transform", "none");
  await expect(page.locator("#theme-argentina")).toHaveAttribute(
    "aria-selected",
    "true",
  );
});

test("a pending theme keeps the previous complete preview and selection", async ({
  page,
}) => {
  let release!: () => void;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route("**/screenshots/hero-barcelona.webp", async (route) => {
    await held;
    await route.continue();
  });
  await page.goto(hosted.url);
  await page.locator("#theme-barcelona").click();
  await expect(page.locator("#customization-panel")).toHaveAttribute(
    "aria-busy",
    "true",
  );
  await expect(page.locator("#customization-image")).toHaveAttribute(
    "src",
    /hero-messi\.webp$/,
  );
  await expect(page.locator("#theme-messi")).toHaveAttribute(
    "aria-selected",
    "true",
  );
  await page.locator("#theme-argentina").click();
  await expect(page.locator("#customization-image")).toHaveAttribute(
    "src",
    /hero-argentina\.webp$/,
  );
  release();
  await expect(page.locator("#theme-argentina")).toHaveAttribute(
    "aria-selected",
    "true",
  );
});

test("failed previews retain the current image and can be retried", async ({
  page,
}) => {
  await page.route("**/screenshots/hero-barcelona.webp", (route) =>
    route.fulfill({ status: 404, body: "Missing fixture" }),
  );
  await page.goto(hosted.url);
  await page.locator("#theme-barcelona").click();
  await expect(page.locator(".preview-status")).toContainText("couldn’t load");
  await expect(page.locator("#customization-image")).toHaveAttribute(
    "src",
    /hero-messi\.webp$/,
  );
  await page.unroute("**/screenshots/hero-barcelona.webp");
  await page.locator("#theme-barcelona").click();
  await expect(page.locator("#customization-image")).toHaveAttribute(
    "src",
    /hero-barcelona\.webp$/,
  );
  await expect(page.locator(".preview-status")).toHaveText("");
});

test("manual mode loads only the selected clip and releases it on dismissal", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  const requests: string[] = [];
  page.on("request", (request) => {
    if (request.url().endsWith(".mp4")) requests.push(request.url());
  });
  await page.goto(new URL("zh-hans/", hosted.url).href);
  const links = page.locator(".tour-clips a");
  const clips = [
    "overview",
    "messages",
    "calls",
    "capture",
    "files",
    "devices",
    "offline",
    "privacy",
    "temporary",
    "agents",
    "style",
  ];
  await expect(links).toHaveCount(clips.length);
  await expect(page.locator("#reel-calls")).toContainText("群语音会议");
  expect(requests).toEqual([]);
  const video = page.locator(".reel video");
  const posters = page.locator(".reel-strip button");
  await expect(posters).toHaveCount(clips.length);
  for (const [i, link] of (await links.all()).entries()) {
    const url = await link.evaluate((a: HTMLAnchorElement) => a.href);
    expect(url.endsWith(`/tour-${clips[i]}.mp4`)).toBe(true);
    await posters.nth(i).click();
    await expect(posters.nth(i)).toHaveAttribute("aria-pressed", "true");
    await expect(link).toBeVisible();
    await link.press("Enter");
    await expect.poll(() => requests.includes(url)).toBe(true);
    if (await video.count()) await page.keyboard.press("Escape");
    await expect(video).toHaveCount(0);
    await expect(link).toBeFocused();
  }
});

test("tour subtitles stay in English on localized pages and clear on dismissal", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto(new URL("zh-hans/", hosted.url).href);
  await page.locator('.reel-strip [data-clip="temporary"]').click();
  // Inspect cues before media decoding so this works without an H.264 codec.
  const result = await page.evaluate(() => {
    const stage = document.querySelector(".tour-clips")!;
    const play = () => {
      stage.querySelector<HTMLAnchorElement>('[data-position="0"] a')!.click();
      return stage.querySelector("video")!;
    };
    const video = play();
    const track = video.textTracks[0];
    const notes = Array.from(track.cues!, (cue) => (cue as VTTCue).text);
    stage.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
    const cleared = track.cues?.length;
    document
      .querySelector<HTMLButtonElement>('.reel-strip [data-clip="offline"]')!
      .click();
    const next = play();
    return {
      notes,
      language: track.language,
      cleared,
      tracks: next.textTracks.length,
      first: (next.textTracks[0].cues![0] as VTTCue).text,
    };
  });
  expect(result.language).toBe("en");
  expect(result.notes).toEqual([
    "This chat expires three days after creation.",
    "Three days later, the chat disappears for everyone.",
  ]);
  expect(result.cleared).toBe(0);
  expect(result.tracks).toBe(1);
  expect(result.first).toContain("The post office holds a copy");
});

test("the English cue follows the frame across resizing, seeking and dismissal", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto(new URL("zh-hans/#tour-temporary/expiry", hosted.url).href);
  await page.locator(".motion-toggle").click();
  const video = page.locator(".reel video");
  await expectClip(video, "temporary");
  const caption = page.locator(".window-caption");
  await expect(caption).toHaveText(
    "Three days later, the chat disappears for everyone.",
  );
  await video.evaluate((v: HTMLVideoElement) => v.pause());
  await expect(page.locator(".reel-slide .window-caption")).toBeVisible();
  await expect(caption).toHaveCSS("animation-name", "none");
  expect(
    await video.evaluate((v: HTMLVideoElement) => v.textTracks[0].mode),
  ).toBe("hidden");
  await page.setViewportSize({ width: 390, height: 844 });
  await expect(page.locator(".reel-bar .window-caption")).toBeVisible();
  await video.evaluate((v: HTMLVideoElement) => {
    v.currentTime = 6;
  });
  await expect(caption).toHaveText(
    "This chat expires three days after creation.",
  );
  await page.keyboard.press("Escape");
  await expect(caption).toHaveCount(0);
  await expect(page.locator(".clip-story")).toBeVisible();
});

test("tour arrows, drag and keyboard wrap without fetching media", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 375, height: 780 });
  await page.goto(hosted.url);
  const active = page.locator('.reel-slide[data-position="0"] a');
  await page.locator(".reel").scrollIntoViewIfNeeded();
  await page.getByRole("button", { name: "Previous video" }).click();
  await expect(active).toHaveAttribute("href", /tour-style/);
  await expect(page.locator(".reel-strip button").last()).toBeInViewport({
    ratio: 0.95,
  });
  await page.keyboard.press("ArrowRight");
  await expect(active).toHaveAttribute("href", /tour-overview/);
  await active.scrollIntoViewIfNeeded();
  const box = await active.boundingBox();
  const x = box!.x + box!.width / 2,
    y = box!.y + box!.height / 2;
  await page.mouse.move(x, y);
  await page.mouse.down();
  await page.mouse.move(x - 135, y, { steps: 8 });
  await page.mouse.up();
  await expect(active).toHaveAttribute("href", /tour-messages/);
  await expect(page.locator(".reel video")).toHaveCount(0);
});

test("a failed tour restores its direct file link", async ({ page }) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.route("**/*.mp4", (route) => route.abort());
  await page.goto(hosted.url);
  const first = page.locator(".tour-clips a").first();
  await first.click();
  await expect(page.locator(".reel-slide").first()).toHaveAttribute(
    "data-failed",
    "true",
  );
  await expect(first).toHaveAttribute("href", /tour-overview\.mp4$/);
  await expect(first).toBeFocused();
});

test("a horizontal trackpad gesture advances once and vertical scrolling does not", async ({
  page,
}) => {
  await page.goto(hosted.url);
  const stage = page.locator(".tour-clips");
  const active = stage.locator('[data-position="0"] a');
  await stage.evaluate((el) => {
    for (const deltaX of [18, 33, 68, 44, 8])
      el.dispatchEvent(new WheelEvent("wheel", { deltaX }));
    el.dispatchEvent(new WheelEvent("wheel", { deltaY: 148 }));
  });
  await expect(active).toHaveAttribute("href", /tour-messages/);
  await expect(page.locator(".reel video")).toHaveCount(0);
});

test("offline simulation distinguishes custody, missing sources and delivery", async ({
  page,
}) => {
  await page.goto(hosted.url + "#recovery");
  const demo = page.locator(".delivery");
  const [alice, office, bob, carol] = await demo.locator(".peers button").all();
  const send = demo.getByRole("button", { name: "Send file" });
  await send.click();
  await expect(office).toContainText("Encrypted copy");
  const tally = demo.locator(".receipt-count b");
  await expect(tally).toHaveText("0 / 2");
  await expect(office.locator(".copy-origin")).toHaveText("From Alice");
  await expect(bob).not.toContainText("Received");
  await alice.click();
  await office.click();
  await bob.click();
  await expect(demo.locator("output")).toContainText("No copy is reachable");
  await expect(demo).toHaveAttribute("data-unreachable", "");
  await expect(tally).toHaveText("0 / 2");
  await expect(bob).not.toContainText("Received");
  await office.click();
  await expect(bob).toContainText("Received");
  await expect(bob.locator(".copy-origin")).toHaveText("From Post office");
  await expect(tally).toHaveText("1 / 2");
  await expect(demo).not.toHaveAttribute("data-unreachable", "");
  await expect(carol).not.toContainText("Received");
  await office.click();
  await carol.click();
  await expect(carol.locator(".copy-origin")).toHaveText("From Bob");
  await expect(tally).toHaveText("2 / 2");
  await expect(demo.locator("output")).toContainText("Both recipients");
  await demo.getByRole("button", { name: "Reset" }).click();
  await expect(send).toBeEnabled();
  await expect(demo.locator("[data-copy]")).toHaveCount(0);
  await expect(tally).toHaveText("0 / 2");
  await expect(demo.locator(".copy-origin:visible")).toHaveCount(0);
  await page.locator("#path-recovery").focus();
  await page.keyboard.press("ArrowRight");
  await expect(page.locator("#how")).toBeVisible();
  await expect(page).toHaveURL(/#how$/);
});

test("scene links seek within one player and switching never moves the page", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1280, height: 800 });
  await page.goto(hosted.url + "#tour-calls");
  const player = page.locator(".reel video");
  await expectClip(player, "calls");
  await expect(player).toHaveJSProperty("paused", false);
  await page.locator(".scenes button").last().click();
  await expect
    .poll(() => player.evaluate((v: HTMLVideoElement) => v.currentTime))
    .toBeGreaterThanOrEqual(15);
  const current = page.locator(".scenes [aria-current]");
  await expect(current).toHaveText("Group");
  await expect(current).toHaveAttribute("data-time", "0:15");
  await expect
    .poll(() =>
      current.evaluate((button) => {
        const row = button.parentElement!;
        const highlight = getComputedStyle(row, "::before");
        const right =
          row.getBoundingClientRect().left +
          new DOMMatrixReadOnly(highlight.transform).m41 +
          parseFloat(highlight.width);
        return Math.abs(right - button.getBoundingClientRect().right);
      }),
    )
    .toBeLessThan(1);
  await page.locator(".scenes button").nth(1).click();
  await expect(current).toHaveText("Video");
  await expect
    .poll(() => player.evaluate((v: HTMLVideoElement) => v.currentTime))
    .toBeGreaterThanOrEqual(7.5);
  await page.locator(".scenes button").first().click();
  await expect(current).toHaveText("Voice");
  await expect
    .poll(() => player.evaluate((v: HTMLVideoElement) => v.currentTime))
    .toBeLessThan(7.5);
  await expect(page.locator(".reel-note")).toBeInViewport({ ratio: 1 });
  await page.evaluate(() => scrollBy({ top: 210, behavior: "instant" }));
  const before = await page.evaluate(() => scrollY);
  await page.locator('[data-clip="files"]').click();
  await expectClip(player, "files");
  await expect(player).toHaveJSProperty("paused", false);
  await expect(player).toHaveCSS("opacity", "1");
  expect(await page.evaluate(() => scrollY)).toBe(before);
  await page.setViewportSize({ width: 390, height: 844 });
  await page
    .locator(".reel")
    .evaluate((el) => el.scrollIntoView({ behavior: "instant" }));
  const tops = await page.locator(".reel-strip button").evaluateAll((buttons) =>
    buttons.map((b) => {
      (b as HTMLButtonElement).click();
      return document.querySelector(".tour-clips")!.getBoundingClientRect().top;
    }),
  );
  expect(Math.max(...tops) - Math.min(...tops)).toBeLessThan(1);
  await page.setViewportSize({ width: 320, height: 700 });
  await expect(page.locator('[data-clip="style"]')).toBeInViewport({
    ratio: 0.99,
  });
});

test("clip fragments start muted and selection plays without another click", async ({
  page,
}) => {
  await page.goto(hosted.url + "#tour-devices");
  const video = page.locator(".reel video");
  await expectClip(video, "devices");
  await expect(video).toHaveJSProperty("muted", true);
  await expect(video).toHaveJSProperty("paused", false);
  await page.locator('[data-clip="calls"]').click();
  await expectClip(video, "calls");
  await expect(video).toHaveJSProperty("paused", false);
  await expect(page).toHaveURL(/#tour-calls$/);
  await page.locator(".reel-bar button").last().click();
  await expectClip(video, "capture");
  await page.keyboard.press("ArrowRight");
  await expectClip(video, "files");
  await expect(video).toHaveJSProperty("paused", false);
  await expect
    .poll(() => video.evaluate((el: HTMLVideoElement) => el.readyState))
    .toBeGreaterThan(0);
  await video.evaluate((el: HTMLVideoElement) => {
    // Exercise the actual end event and automatic advance.
    el.playbackRate = 12;
  });
  await expectClip(video, "devices");
  await page.locator(".motion-toggle").click();
  await expect(video).toHaveJSProperty("paused", true);
  await page.locator(".duet .dawn a").click();
  await expect(page).toHaveURL(/#tour-messages$/);
  await expect(video).toHaveCount(0);
});

test("data saving keeps the tour manual and appearance follows the selected mode", async ({
  page,
}) => {
  await page.addInitScript(() =>
    Object.defineProperty(navigator, "connection", {
      value: { saveData: true },
    }),
  );
  await page.emulateMedia({ colorScheme: "dark" });
  await page.goto(hosted.url + "#tour-files");
  await expect(page.locator(".motion-toggle")).toHaveText("Play");
  await expect(page.locator(".reel video")).toHaveCount(0);
  const mode = page.locator(".appearance");
  await mode.click();
  await expect(page.locator("html")).toHaveClass(/daylight/);
  for (const name of ["conversations", "verification"]) {
    const image = page.locator(`a[data-zoom] img[src*="app-${name}"]`);
    await image.scrollIntoViewIfNeeded();
    await expect
      .poll(() =>
        image.evaluate(
          (img: HTMLImageElement) =>
            img.complete &&
            img.naturalWidth > 0 &&
            img.currentSrc.includes("-light"),
        ),
      )
      .toBe(true);
    await expect(image.locator("..")).toHaveAttribute(
      "href",
      /-light@2x.webp$/,
    );
  }
  await mode.click();
  await expect(page.locator("html")).not.toHaveClass(/daylight/);
  await page.emulateMedia({ colorScheme: "light" });
  await expect(page.locator("html")).toHaveClass(/daylight/);
});

test("local notes expire, reset and never interpret HTML, and pack choices update the preview", async ({
  page,
}) => {
  await page.goto(hosted.url + "#try-chat");
  const box = page.locator("#try-chat");
  await box.locator("input").first().fill("<strong>Hello</strong>");
  await box.locator("form button").click();
  const output = box.locator("output");
  await expect(output).not.toContainText("Hello");
  await box.getByRole("button", { name: "Open message" }).click();
  await expect(output.locator("bdi")).toHaveText("<strong>Hello</strong>");
  await expect(output.locator("strong")).toHaveCount(0);
  await expect(output).toHaveText("Message expired", { timeout: 8000 });
  await box.getByRole("button", { name: "Reset" }).click();
  await expect(output).toHaveText("Waiting for a message");
  await page.clock.install();
  await box.locator('[value="protected"]').check();
  await box.locator("form button").click();
  await expect(output.locator("bdi")).toBeEmpty();
  await box.getByRole("button", { name: "Simulate verification" }).click();
  await expect(output.locator("bdi")).toHaveText("Meet at sunrise? ☀️");
  await page.clock.fastForward(30001);
  await expect(output.locator("bdi")).toBeEmpty();
  await box.getByRole("button", { name: "Simulate verification" }).click();
  await expect(output.locator("bdi")).toHaveText("Meet at sunrise? ☀️");
  await box.locator('[value="normal"]').check();
  await box.locator("input").first().fill("Hello June");
  await box.locator("form button").click();
  await page.clock.fastForward(30001);
  await expect(output.locator("bdi")).toHaveText("Hello June");
  await page.locator("#theme-argentina").click();
  await page.locator('[data-face="owl"]').click();
  await page.locator('[data-stamp="fox"]').click();
  await expect(page.locator(".pack-sample")).toHaveAttribute(
    "data-look",
    "argentina",
  );
  await expect(page.locator(".pack-sample strong use")).toHaveAttribute(
    "href",
    "#owl",
  );
  await expect(page.locator(".stamp use")).toHaveAttribute("href", "#fox");
  await page.locator(".reset-pack").click();
  await expect(page.locator(".pack-sample")).toHaveAttribute(
    "data-look",
    "messi",
  );
  await expect(page.locator(".stamp use")).toHaveAttribute("href", "#sun");
});

test("theme comparison follows keyboard and pointer without opening zoom", async ({
  page,
}) => {
  await page.goto(hosted.url);
  const preview = page.locator(".customization-link");
  await preview.scrollIntoViewIfNeeded();
  const range = page.getByRole("slider", { name: "Compare with default" });
  await range.press("ArrowRight");
  await expect(range).toHaveValue("47");
  await preview.hover();
  await expect(preview).toHaveCSS("--split", "47%");
  const box = (await preview.boundingBox())!;
  await page.mouse.move(box.x + box.width * 0.47, box.y + 60);
  await page.mouse.down();
  await page.mouse.move(box.x + box.width * 0.7, box.y + 60);
  await page.mouse.up();
  expect(Number(await range.inputValue())).toBeGreaterThan(65);
  await expect(page.locator(".image-viewer")).toBeHidden();
});

test("download keeps dark text when hovered, focused and current", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1360, height: 880 });
  await page.goto(hosted.url);
  const download = page.locator(".nav-download");
  await download.hover();
  await expect(download).toHaveCSS("color", "rgb(9, 15, 18)");
  await page.mouse.move(0, 0);
  await download.focus();
  await expect(download).toHaveCSS("color", "rgb(9, 15, 18)");
  await download.click();
  await expect(download).toHaveAttribute("aria-current", "location");
  await expect(download).toHaveCSS("color", "rgb(9, 15, 18)");
});

test("hero exchange has distinct themes and a complete reduced motion state", async ({
  page,
}) => {
  await page.goto(hosted.url);
  const duet = page.locator(".duet");
  await expect(duet.locator(".dawn a")).toHaveAttribute(
    "href",
    "#tour-messages",
  );
  await expect(duet.locator(".dusk a")).toHaveAttribute("href", "#tour-files");
  await expect(duet.locator(".file-card")).toHaveCount(2);
  const themes = await duet
    .locator(".chat-window")
    .evaluateAll((windows) =>
      windows.map((window) => getComputedStyle(window).backgroundImage),
    );
  expect(new Set(themes).size).toBe(2);
  await page.emulateMedia({ reducedMotion: "reduce" });
  await expect(duet.locator(".audio-note")).toHaveCSS("opacity", "1");
  expect(
    await duet.evaluate((el) => el.getAnimations({ subtree: true }).length),
  ).toBe(0);
  await expect(page.locator("video")).toHaveCount(0);
});

test("rapid changes load just the final clip and leaving the tour pauses playback", async ({
  page,
}) => {
  const clips = new Set<string>();
  page.on("request", (request) => {
    if (request.url().endsWith(".mp4"))
      clips.add(new URL(request.url()).pathname.split("/").pop()!);
  });
  await page.goto(hosted.url);
  await page.locator(".tour-clips").evaluate((stage) => {
    stage.scrollIntoView({ block: "center", behavior: "instant" });
    for (const key of ["messages", "privacy", "style"])
      document
        .querySelector<HTMLButtonElement>(`[data-clip="${key}"]`)!
        .click();
  });
  const player = page.locator(".reel video");
  await expectClip(player, "style");
  await expect(player).toHaveJSProperty("paused", false);
  await expect.poll(() => [...clips]).toEqual(["tour-style.mp4"]);
  await page
    .locator("#faq")
    .evaluate((el) => el.scrollIntoView({ behavior: "instant" }));
  await expect(player).toHaveJSProperty("paused", true);
  const back = () =>
    page
      .locator(".reel")
      .evaluate((el) => el.scrollIntoView({ behavior: "instant" }));
  await back();
  await expect(player).toHaveJSProperty("paused", false);
  await page.locator(".motion-toggle").click();
  await page
    .locator("#faq")
    .evaluate((el) => el.scrollIntoView({ behavior: "instant" }));
  await expect(player).not.toBeInViewport();
  await back();
  await expect(player).toBeInViewport();
  await page.waitForTimeout(350);
  await expect(player).toHaveJSProperty("paused", true);
  await page.emulateMedia({ reducedMotion: "reduce" });
  await expect(player).toHaveCount(0);
  await expect(page.locator(".motion-toggle")).toHaveText("Play");
});

test("autoplay keeps a clean poster through selection and a delayed first frame", async ({
  page,
}) => {
  let release!: () => void;
  const held = new Promise<void>((resolve) => {
    release = resolve;
  });
  await page.route("**/tour-calls.mp4", async (route) => {
    await held;
    await route.continue();
  });
  await page.goto(hosted.url + "#tour-files");
  const video = page.locator(".reel video");
  await expectClip(video, "files");
  await expect(video).toHaveCSS("opacity", "1");
  const poster = page.locator('.reel-slide[data-position="0"] a');
  const badge = () =>
    poster.evaluate((el) => getComputedStyle(el, "::after").content);
  try {
    // Inspect the selection event itself, before the media debounce can finish.
    const initial = await page
      .locator('[data-clip="calls"]')
      .evaluate((button) => {
        (button as HTMLButtonElement).click();
        const active = document.querySelector(
          '.reel-slide[data-position="0"] a',
        )!;
        return getComputedStyle(active, "::after").content;
      });
    expect(initial).toBe("none");
    await expectClip(video, "calls");
    await expect(video).toHaveCSS("opacity", "0");
    await expect(poster.locator("img")).toBeVisible();
    expect(await badge()).toBe("none");
  } finally {
    release();
  }
  await expect(video).toHaveCSS("opacity", "1");
  await expect(video).toHaveCSS("transform", "none");
  await expect(video).toHaveJSProperty("controls", false);
  await expect(
    page.locator(".reel-close, .reel-slide small, .reel progress"),
  ).toHaveCount(0);
  await video.hover({ force: true });
  await poster.click();
  await expect(video).toHaveJSProperty("paused", true);
  await expect(page.locator(".motion-toggle")).toHaveText("Play");
  await poster.press("Space");
  await expect(video).toHaveJSProperty("paused", false);
  await page.keyboard.press("Escape");
  await expect(video).toHaveCount(0);
  expect(await badge()).toBe("none");
});

test("blocked autoplay keeps the poster clean and allows a manual retry", async ({
  page,
}) => {
  await page.addInitScript(() => {
    const play = HTMLMediaElement.prototype.play;
    HTMLMediaElement.prototype.play = () => {
      HTMLMediaElement.prototype.play = play;
      return Promise.reject(new DOMException("Blocked", "NotAllowedError"));
    };
  });
  await page.goto(hosted.url + "#tour-messages");
  const video = page.locator(".reel video");
  await expectClip(video, "messages");
  await expect(video).toHaveJSProperty("controls", false);
  await expect(video).toHaveCSS("opacity", "0");
  await expect(video).toHaveAttribute("poster", /tour-messages.webp$/);
  const toggle = page.locator(".motion-toggle");
  await expect(toggle).toHaveText("Play");
  await toggle.click();
  await expect(video).toHaveCSS("opacity", "1");
  await expect(toggle).toHaveText("Pause");
});

test("chapter fragments survive manual mode and localized pages without preloading", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.goto(new URL("zh-hans/#tour-offline/reconnect", hosted.url).href);
  const player = page.locator(".reel video");
  const current = page.locator(".scenes button[aria-current]");
  await expect(current).toHaveCount(1);
  await expect(page.locator(".scenes button").nth(1)).toHaveAttribute(
    "aria-current",
    "true",
  );
  await expect(player).toHaveCount(0);
  await page.locator(".motion-toggle").click();
  await expectClip(player, "offline");
  await expect
    .poll(() => player.evaluate((v: HTMLVideoElement) => v.currentTime))
    .toBeGreaterThanOrEqual(9);
  await page.locator(".scenes button").first().click();
  await expect(page).toHaveURL(/#tour-offline\/offline$/);
  await page.goto(new URL("zh-hans/#tour-calls/unknown", hosted.url).href);
  await expect(page.locator(".scenes button").first()).toHaveAttribute(
    "aria-current",
    "true",
  );
  await expect(player).toHaveCount(0);
});

test("workflows open the requested tour and the comparison stays usable on phones", async ({
  page,
}) => {
  await page.setViewportSize({ width: 320, height: 720 });
  await page.goto(hosted.url + "#features");
  await page.locator('.workflows a[href="#tour-files/group"]').click();
  await expect(page.locator(".reel-strip [aria-pressed=true]")).toHaveAttribute(
    "data-clip",
    "files",
  );
  await page.locator('.workflows a[href="#tour-files/group"]').click();
  await expect(page.locator(".tour-clips")).toBeInViewport();
  const player = page.locator(".reel video");
  await expectClip(player, "files");
  await expect
    .poll(() => player.evaluate((v: HTMLVideoElement) => v.currentTime))
    .toBeGreaterThanOrEqual(8.2);
  const focus = page.locator(".panel-focus button");
  await focus.nth(3).click();
  await expect(player).toHaveCSS("object-position", "100% 50%");
  await expect(player).toHaveJSProperty("paused", false);
  await expect(page.locator(".reel video")).toHaveCount(1);
  await player.evaluate((video: HTMLVideoElement) => {
    video.pause();
    video.currentTime = 10;
  });
  const note = page.locator(".window-caption");
  await expect(note).toHaveText("Each group member receives a separate copy.");
  expect(await note.evaluate((el) => el.scrollWidth <= el.clientWidth)).toBe(
    true,
  );
  await focus.first().click();
  const summary = page.locator(".reel-bar .window-caption");
  await expect(summary).toHaveText(
    "Each group member receives a separate copy.",
  );
  await expect(page.locator(".clip-story")).toBeHidden();
  const bounds = await summary.boundingBox();
  const arrow = await page.locator(".reel-bar button").first().boundingBox();
  expect(bounds!.y).toBeGreaterThanOrEqual(arrow!.y + arrow!.height);
  const frame = page.locator(".tour-clips");
  const top = await frame.evaluate((el) => el.getBoundingClientRect().top);
  await player.evaluate((video: HTMLVideoElement) => {
    video.currentTime = 13;
  });
  await expect(summary).toBeHidden();
  await expect(page.locator(".clip-story")).toBeVisible();
  expect(
    await frame.evaluate((el) => el.getBoundingClientRect().top),
  ).toBeCloseTo(top, 0);
  await page.locator(".scenes button").first().click();
  await expect(focus.nth(3)).toBeHidden();
  await expect(page).toHaveURL(/#tour-files\/direct$/);
  await expect(page.locator(".workflows [data-tour^=devices]")).toHaveAttribute(
    "href",
    "#tour-devices/reconnect",
  );
  await expect(page.locator(".workflows [data-tour^=offline]")).toHaveAttribute(
    "href",
    "#tour-offline/reconnect",
  );
  await page.locator(".feature-guides summary").click();
  await expect(page.locator(".cap").last()).toBeVisible();
  await page.locator(".route-compare summary").click();
  await expect(page.locator(".route-compare tbody tr")).toHaveCount(6);
  expect(
    await page.evaluate(() => document.documentElement.scrollWidth),
  ).toBeLessThanOrEqual(320);
});

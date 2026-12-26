import { test, expect } from "./helpers/portable-evidence";
import { enterChat, openBobDm, revealComposerCamera } from "./helpers/session";

for (const viewport of [
  { width: 1440, height: 1000 },
  { width: 760, height: 520 },
]) {
  test(`camera review and explicit attachment confirmation at ${viewport.width}`, async ({
    page,
  }, testInfo) => {
    await page.setViewportSize(viewport);
    await page.addInitScript(() => {
      const original = navigator.mediaDevices;
      Object.defineProperty(navigator, "mediaDevices", {
        configurable: true,
        value: {
          getUserMedia: async () => {
            const canvas = document.createElement("canvas");
            canvas.width = 640;
            canvas.height = 480;
            const ctx = canvas.getContext("2d")!;
            ctx.fillStyle = "#375e76";
            ctx.fillRect(0, 0, 640, 480);
            return canvas.captureStream(10);
          },
          enumerateDevices: () => original.enumerateDevices(),
        },
      });
    });
    await enterChat(page);
    await openBobDm(page);
    await page.getByTestId("composer-input").fill("Photo draft");
    await revealComposerCamera(page);
    await page.getByTestId("composer-camera").click();
    await expect(page.getByTestId("camera-shutter")).toBeEnabled();
    await page.screenshot({ path: testInfo.outputPath("camera-preview.png") });
    await page.getByTestId("camera-shutter").click();
    await expect(page.getByTestId("camera-photo")).toBeVisible();
    await expect(page.getByTestId("composer-pending-image")).toHaveCount(0);
    await expect(page.getByTestId("camera-instructions")).toBeFocused();
    await page.keyboard.press("Enter");
    await expect(page.getByTestId("camera-photo")).toBeVisible();
    await expect(page.getByTestId("composer-pending-image")).toHaveCount(0);
    await page.getByTestId("camera-retake").click();
    await expect(page.getByTestId("camera-cancel-live")).toBeFocused();
    await expect(page.getByTestId("camera-shutter")).toBeEnabled();
    await page.getByTestId("camera-shutter").click();
    await expect(page.getByTestId("camera-photo")).toBeVisible();
    await page.screenshot({
      path: testInfo.outputPath("camera-review.png"),
      animations: "disabled",
    });
    await page.getByTestId("camera-use-photo").click();
    await expect(page.getByTestId("camera-dialog")).toHaveCount(0);
    await expect(page.getByTestId("composer-pending-image")).toBeVisible();
    await expect(page.getByTestId("composer-input")).toHaveValue("Photo draft");
    await expect(page.getByTestId("composer-input")).toBeFocused();
  });
}

test("record with sound, replay, retake and send only the confirmed clip", async ({
  page,
}, testInfo) => {
  await page.setViewportSize({ width: 760, height: 520 });
  await page.addInitScript(() => {
    Object.defineProperty(navigator.mediaDevices, "getUserMedia", {
      value: async (constraints: MediaStreamConstraints) => {
        const data = document.documentElement.dataset;
        if (constraints.audio) {
          const audio = new AudioContext();
          const tone = audio.createOscillator(),
            destination = audio.createMediaStreamDestination();
          tone.connect(destination);
          tone.start();
          await audio.resume();
          data.mic = "live";
          const track = destination.stream.getAudioTracks()[0],
            stop = track.stop.bind(track);
          track.stop = () => {
            stop();
            void audio.close();
            data.mic = track.readyState;
          };
          return destination.stream;
        }
        const canvas = document.createElement("canvas");
        canvas.width = 640;
        canvas.height = 360;
        const ctx = canvas.getContext("2d")!;
        const paint = () => {
          ctx.fillStyle = "#375e76";
          ctx.fillRect(0, 0, 640, 360);
          ctx.fillStyle = "white";
          ctx.fillRect((Date.now() / 8) % 600, 176, 40, 8);
        };
        paint();
        const timer = setInterval(paint, 80);
        const stream = canvas.captureStream(12);
        const track = stream.getVideoTracks()[0],
          stop = track.stop.bind(track);
        data.camera = "live";
        track.stop = () => {
          clearInterval(timer);
          stop();
          data.camera = track.readyState;
        };
        return stream;
      },
    });
  });
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate(() => {
    const ipc = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: unknown,
            opts?: { headers: Record<string, string> },
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = ipc.invoke.bind(ipc);
    ipc.invoke = async (cmd, args, opts) => {
      if (cmd === "write_camera_video") {
        if (!(args instanceof Uint8Array) || !args.length)
          throw Error("Empty binary video");
        const name = opts!.headers["x-video-name"];
        document.documentElement.dataset.stagedVideo = name;
        return invoke("write_temp_file", { bytes: Array.from(args), name });
      }
      if (cmd === "owner_enqueue_file")
        document.documentElement.dataset.videoSent = String(
          (args as { media: boolean }).media,
        );
      return invoke(cmd, args, opts);
    };
  });
  const html = page.locator("html");
  await page.getByTestId("composer-input").fill("Video draft");
  await revealComposerCamera(page);
  await page.getByTestId("composer-camera").click();
  await page.getByTestId("camera-mode-video").click();
  await expect(page.getByTestId("camera-record")).toBeEnabled();
  await expect(html).not.toHaveAttribute("data-mic", "live");
  for (const first of [true, false]) {
    await page.getByTestId("camera-record").click();
    await expect(page.getByTestId("camera-timer")).toContainText("00:01");
    await expect(html).toHaveAttribute("data-mic", "live");
    if (first)
      await page.screenshot({
        path: testInfo.outputPath("camera-recording.png"),
      });
    await page.getByTestId("camera-stop").click();
    await expect(html).toHaveAttribute("data-mic", "ended");
    await expect(html).toHaveAttribute("data-camera", "ended");
    const player = page.getByTestId("camera-playback");
    await expect(player).toBeVisible();
    await player.evaluate(async (el: HTMLVideoElement) => {
      el.muted = true;
      await el.play();
    });
    await expect
      .poll(() => player.evaluate((el: HTMLVideoElement) => el.currentTime))
      .toBeGreaterThan(0);
    await expect(page.getByTestId("composer-pending-video")).toHaveCount(0);
    if (first) await page.getByTestId("camera-retake").click();
  }
  await page.getByTestId("camera-use-video").click();
  await expect(page.getByTestId("composer-pending-video")).toBeVisible();
  await expect(page.getByTestId("composer-input")).toHaveValue("Video draft");
  await expect(html).not.toHaveAttribute("data-staged-video", /.+/);
  await page.getByTestId("composer-send").click();
  await expect(html).toHaveAttribute(
    "data-staged-video",
    /^video-\d+\.(webm|mp4)$/,
  );
  await expect(html).toHaveAttribute("data-video-sent", "true");
  await expect(page.getByTestId("composer-pending-video")).toHaveCount(0);
});

test("Mac opens local media files by default and Photos only on explicit selection", async ({
  page,
}, testInfo) => {
  await page.addInitScript(() => {
    Object.defineProperty(navigator, "userAgent", {
      value: "Macintosh; Mac OS X",
    });
    Object.defineProperty(navigator.mediaDevices, "getUserMedia", {
      value: async () => {
        document.documentElement.dataset.unexpectedCamera = "true";
        throw Error("Unexpected browser camera");
      },
    });
  });
  await enterChat(page);
  await openBobDm(page);
  await page.evaluate(() => {
    const ipc = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            cmd: string,
            args: unknown,
            options?: unknown,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const original = ipc.invoke.bind(ipc);
    ipc.invoke = async (cmd, args, options) => {
      if (cmd === "plugin:dialog|open") {
        document.documentElement.dataset.localPicker = "true";
        return null;
      }
      if (cmd === "pick_mac_media") {
        document.documentElement.dataset.picker = JSON.stringify(
          Object.keys(args as object).sort(),
        );
        return [];
      }
      return original(cmd, args, options);
    };
  });
  const initial = page.url();
  await revealComposerCamera(page);
  const menu = page
    .locator("[data-composer-popover]")
    .filter({ has: page.getByTestId("composer-camera") });
  await expect(menu.getByRole("button")).toHaveCount(3);
  await expect(page.getByTestId("composer-image")).toBeVisible();
  await page.screenshot({ path: testInfo.outputPath("media-menu.png") });
  await page.getByTestId("composer-image").click();
  await expect(page.locator("html")).toHaveAttribute(
    "data-local-picker",
    "true",
  );
  await expect(page.locator("html")).not.toHaveAttribute("data-picker", /.+/);
  await revealComposerCamera(page);
  await page.getByTestId("composer-photo-library").click();
  await expect(page.locator("html")).toHaveAttribute(
    "data-picker",
    JSON.stringify(["id", "imagesOnly", "labels", "owner"]),
  );
  await expect(page.locator("html")).not.toHaveAttribute(
    "data-unexpected-camera",
    "true",
  );
  await expect(page.getByTestId("camera-dialog")).toHaveCount(0);
  expect(page.url()).toBe(initial);
});

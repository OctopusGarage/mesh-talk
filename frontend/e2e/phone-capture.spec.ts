import { test, expect } from "./helpers/portable-evidence";
import {
  enterChat,
  openBobDm,
  revealComposerTools,
  revealComposerCamera,
} from "./helpers/session";
import { execFileSync } from "node:child_process";
import { join } from "node:path";
import jsQR from "jsqr";

// Use the shipped mobile bundle and real WebRTC. Only the two camera feeds,
// static HTTPS origin and Tauri shell are synthetic.
for (const scenario of [
  "retake and send photo and video",
  "protected photo and lock",
  "lost receipt",
  "switch chat",
] as const)
  test("phone capture: " + scenario, async ({ page, context }, info) => {
    await context.grantPermissions(["camera", "microphone"]);
    const site = info.outputPath("capture");
    execFileSync(process.execPath, [
      "node_modules/vite/bin/vite.js",
      "build",
      "phone",
      "--base",
      "./",
      "--outDir",
      site,
    ]);
    await page.addInitScript(() => {
      const canvas = document.createElement("canvas");
      canvas.width = 800;
      canvas.height = 800;
      canvas.id = "return-feed";
      Object.defineProperty(navigator.mediaDevices, "getUserMedia", {
        value: async () => {
          canvas.hidden = true;
          document.body.append(canvas);
          const stream = canvas.captureStream(10);
          canvas.getContext("2d")!.fillRect(0, 0, 800, 800);
          return stream;
        },
      });
    });
    await enterChat(page);
    await openBobDm(page);
    if (scenario === "protected photo and lock") {
      await revealComposerTools(page);
      await page.getByTestId("composer-protection").click();
      await page.getByTestId("composer-protection-click").click();
      await page.keyboard.press("Escape");
    }
    await page.evaluate((scenario) => {
      if (scenario === "lost receipt") {
        const send = RTCDataChannel.prototype.send;
        RTCDataChannel.prototype.send = function (
          data: string | Blob | ArrayBuffer | ArrayBufferView,
        ) {
          if (typeof data === "string" && data.startsWith("queued:")) {
            this.close();
            return;
          }
          Reflect.apply(send, this, [data]);
        };
      }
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
            throw Error("Missing clip");
          return invoke("write_temp_file", {
            bytes: Array.from(args),
            name: opts!.headers["x-video-name"],
          });
        }
        if (
          cmd === "owner_enqueue_file" &&
          (args as { media: boolean }).media
        ) {
          const d = document.documentElement.dataset;
          d.phoneProtection = String(
            (args as { protection?: string }).protection,
          );
          d.phoneCount = String(Number(d.phoneCount ?? 0) + 1);
        }
        return invoke(cmd, args, opts);
      };
    }, scenario);
    await revealComposerCamera(page);
    await page.getByTestId("composer-phone").click();
    const qr = page
      .locator('[role="dialog"] svg[viewBox^="0 0 "]:not(.lucide)')
      .last();
    await expect(qr).toBeVisible({ timeout: 12000 });
    const pixels = await qr.evaluate(async (svg) => {
      const im = new Image();
      im.src =
        "data:image/svg+xml," +
        encodeURIComponent(new XMLSerializer().serializeToString(svg));
      await im.decode();
      const c = document.createElement("canvas");
      c.width = c.height = 700;
      const ctx = c.getContext("2d")!;
      ctx.drawImage(im, 0, 0, 700, 700);
      return Array.from(
        ctx.getImageData(0, 0, 700, 700).data.filter((_, i) => i % 4 === 0),
      );
    });
    const url = jsQR(
      new Uint8ClampedArray(pixels.flatMap((v) => [v, v, v, 255])),
      700,
      700,
    )?.data;
    if (!url?.startsWith("https://octopusgarage.github.io/mesh-talk/capture/#"))
      throw Error("Unreadable offer");
    const phone = await context.newPage();
    await phone.setViewportSize({ width: 390, height: 844 });
    await phone.route(
      "https://octopusgarage.github.io/mesh-talk/capture/**",
      (route) => {
        const path =
          new URL(route.request().url()).pathname.split("/capture/")[1] ||
          "index.html";
        if (
          !/^([a-zA-Z0-9_-]+\/)?[a-zA-Z0-9_.-]+$/.test(path) ||
          path.includes("..")
        )
          throw Error("Path");
        return route.fulfill({ path: join(site, path) });
      },
    );
    await phone.addInitScript(() => {
      Object.defineProperty(navigator.mediaDevices, "getUserMedia", {
        value: async (c: MediaStreamConstraints) => {
          if (c.audio) {
            const audio = new AudioContext();
            const output = audio.createMediaStreamDestination();
            const tone = audio.createOscillator();
            tone.connect(output);
            tone.start();
            output.stream
              .getAudioTracks()[0]
              .addEventListener("ended", () => void audio.close());
            return output.stream;
          }
          const canvas = document.createElement("canvas");
          canvas.width = 540;
          canvas.height = 780;
          const ctx = canvas.getContext("2d")!;
          const draw = () => {
            ctx.fillStyle = "#91b4c9";
            ctx.fillRect(0, 0, 540, 780);
            ctx.fillStyle = "#ffe4ab";
            ctx.beginPath();
            ctx.arc(350, 240, 96, 0, 7);
            ctx.fill();
            ctx.fillStyle = "#25605a";
            ctx.beginPath();
            ctx.moveTo(0, 400);
            ctx.lineTo(540, 580);
            ctx.lineTo(540, 780);
            ctx.lineTo(0, 780);
            ctx.fill();
          };
          draw();
          const stream = canvas.captureStream(15);
          const interval = setInterval(() => {
            if (!stream.active) clearInterval(interval);
            else draw();
          }, 80);
          return stream;
        },
      });
    });
    await phone.goto(url);
    await phone.getByRole("button", { name: "Pair with computer" }).click();
    const response = phone.locator("section svg");
    await expect(response).toBeVisible({ timeout: 12000 });
    const svg = await response.evaluate((node) =>
      new XMLSerializer().serializeToString(node),
    );
    await page.evaluate(async (value) => {
      const img = new Image();
      img.src = "data:image/svg+xml," + encodeURIComponent(value);
      await img.decode();
      const ctx = (
        document.getElementById("return-feed") as HTMLCanvasElement
      ).getContext("2d")!;
      ctx.fillStyle = "white";
      ctx.fillRect(0, 0, 800, 800);
      ctx.drawImage(img, 60, 60, 680, 680);
    }, svg);
    const take = phone.getByRole("button", { name: "Take photo" });
    await expect(take).toBeEnabled({ timeout: 18000 });
    if (scenario === "switch chat") {
      await take.click();
      await expect(phone.getByRole("button", { name: "Retake" })).toBeVisible();
      await page.evaluate(async () => {
        const path = "/src/store/chat.ts";
        const { useChat } = await import(path);
        useChat.setState({
          active: { kind: "account", id: "other", name: "Other" },
        });
      });
      await expect(phone.getByRole("status")).toContainText("Disconnected");
      await expect(page.locator("html")).not.toHaveAttribute(
        "data-phone-count",
        "1",
      );
      await phone.close();
      return;
    }
    if (scenario === "protected photo and lock") {
      await expect(phone.getByRole("button", { name: "Video" })).toHaveCount(0);
      await expect(phone.getByLabel("Choose media")).toHaveAttribute(
        "accept",
        "image/*",
      );
    }
    await expect
      .poll(() =>
        phone.locator("video").evaluate((node) => {
          const v = node as HTMLVideoElement;
          const c = document.createElement("canvas");
          c.width = c.height = 1;
          const ctx = c.getContext("2d")!;
          ctx.drawImage(v, 0, 0, 1, 1);
          return ctx.getImageData(0, 0, 1, 1).data[1];
        }),
      )
      .toBeGreaterThan(20);
    await phone.screenshot({ path: info.outputPath("mobile-photo.png") });
    await take.click();
    await phone.getByRole("button", { name: "Retake" }).click();
    await expect(page.locator("html")).not.toHaveAttribute(
      "data-phone-count",
      "1",
    );
    await take.click();
    await expect(phone.getByRole("img", { name: "Preview" })).toBeVisible();
    await phone.screenshot({ path: info.outputPath("mobile-review.png") });
    await phone.getByRole("button", { name: "Send" }).click();
    await expect(page.locator("html")).toHaveAttribute("data-phone-count", "1");
    if (scenario === "lost receipt") {
      await expect(phone.getByRole("status")).toContainText("Check the chat");
      await expect(phone.getByRole("button", { name: "Send" })).toHaveCount(0);
      await expect(page.locator("html")).toHaveAttribute(
        "data-phone-count",
        "1",
      );
      await phone.close();
      return;
    }
    await phone.getByRole("button", { name: "Capture more" }).click();
    if (scenario === "protected photo and lock") {
      await expect(page.locator("html")).toHaveAttribute(
        "data-phone-protection",
        "click",
      );
      await page.evaluate(async () => {
        const scope = window as unknown as {
          __TAURI_INTERNALS__: {
            invoke: (cmd: string, args: unknown) => Promise<unknown>;
          };
          __mockEmit: (name: string, data: null) => void;
        };
        const invoke = scope.__TAURI_INTERNALS__.invoke;
        scope.__TAURI_INTERNALS__.invoke = async (cmd, args) => {
          if (cmd === "unlock_app") throw Error("Authentication cancelled");
          return invoke(cmd, args);
        };
        await scope.__TAURI_INTERNALS__.invoke("lock_app", {});
        scope.__mockEmit("app-locked", null);
      });
      await expect(page.getByTestId("chat-shell")).toBeHidden();
      await expect(phone.getByRole("status")).toContainText("Disconnected");
      await phone.close();
      return;
    }
    await phone.getByRole("button", { name: "Video" }).click();
    await phone.setViewportSize({ width: 844, height: 390 });
    const flip = phone.getByRole("button", { name: "Flip camera" });
    await flip.click();
    await expect(phone.getByRole("button", { name: "Record" })).toBeEnabled();
    await phone
      .locator("video.front")
      .evaluate(
        (node) =>
          new Promise<void>((done) =>
            (node as HTMLVideoElement).requestVideoFrameCallback(() => done()),
          ),
      );
    await phone.screenshot({ path: info.outputPath("mobile-landscape.png") });
    expect(
      await phone.evaluate(
        () =>
          document.documentElement.scrollHeight <= innerHeight &&
          document.documentElement.scrollWidth <= innerWidth,
      ),
    ).toBe(true);
    await phone.setViewportSize({ width: 390, height: 844 });
    await phone.getByRole("button", { name: "Record" }).click();
    await expect(phone.locator("output")).toContainText("0:01");
    await phone.screenshot({ path: info.outputPath("mobile-video.png") });
    await phone.getByRole("button", { name: "Stop" }).click();
    const player = phone.locator("video[controls]");
    await expect(player).toBeVisible();
    // Decode the recorded synthetic tone without playing it on the host.
    expect(
      await player.evaluate(async (element) => {
        const video = element as HTMLVideoElement;
        const audio = new AudioContext();
        try {
          const source = audio.createMediaElementSource(video);
          const analyser = audio.createAnalyser();
          source.connect(analyser);
          const samples = new Float32Array(analyser.fftSize);
          await audio.resume();
          await video.play();
          return await new Promise<boolean>((resolve) => {
            const measure = () => {
              analyser.getFloatTimeDomainData(samples);
              if (samples.some((s) => Math.abs(s) > 0.01)) resolve(true);
              else if (video.ended || video.error) resolve(false);
              else requestAnimationFrame(measure);
            };
            measure();
          });
        } finally {
          video.pause();
          await audio.close();
        }
      }),
    ).toBe(true);
    await phone.getByRole("button", { name: "Send" }).click();
    await expect(page.locator("html")).toHaveAttribute("data-phone-count", "2");
    await expect(
      phone.getByRole("button", { name: "Capture more" }),
    ).toBeVisible();
    await page.getByRole("button", { name: "Disconnect" }).click();
    await expect(phone.getByRole("status")).toContainText("Disconnected");
    await phone.close();
  });

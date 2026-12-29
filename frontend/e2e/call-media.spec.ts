import { test, expect, chromium, type Browser } from "@playwright/test";

import { randomBytes } from "node:crypto";
import { collectPageCoverage } from "./helpers/browser-coverage";
import { GroupVoiceLoss } from "./helpers/group-voice-loss";
import { openCallSignalingHost } from "./helpers/call-signaling-host";
import { prepareCallMedia } from "./helpers/call-media-harness";

// Production call engine and real Chromium capture/ICE/DTLS-SRTP. The backend
// signaling boundary is substituted; this does not prove native/Tailscale media.
test.use({
  launchOptions: {
    args: [
      "--use-fake-device-for-media-stream",
      "--use-fake-ui-for-media-stream",
      // Keep the synthetic playout clock independent of the Mac speaker device.
      "--disable-audio-output",
      "--autoplay-policy=no-user-gesture-required",
      // The local relay fixture exposes a single site interface.
      ...(process.env.MESH_TALK_GROUP_MEMBER_HOST ||
      process.env.MESH_TALK_GROUP_DIRECT_IPS
        ? ["--disable-features=WebRtcHideLocalIpsWithMdns"]
        : []),
      ...(process.env.MESH_TALK_GROUP_TEST_TURN_URL &&
      !process.env.MESH_TALK_GROUP_MEMBER_HOST
        ? ["--force-webrtc-ip-handling-policy=default_public_interface_only"]
        : []),
    ],
  },
});

type Signal = { target: string; payload: string };
declare global {
  interface Window {
    __testWindowTrack?: MediaStreamTrack;
    __beforeCallAnswer: () => Promise<void>;
    __callIceGate: {
      ready: Promise<void>;
      release: () => void;
      listeners: () => number;
    };
  }
}
for (const scenario of [
  { name: "video", video: true, cameras: [true, true], remoteVideo: [1, 1] },
  {
    name: "video with deferred native answer application",
    video: true,
    cameras: [true, true],
    remoteVideo: [1, 1],
    deferredAnswer: true,
  },
  {
    name: "video with deferred native ICE readiness",
    video: true,
    cameras: [true, true],
    remoteVideo: [1, 1],
    deferredIce: true,
  },
  {
    name: "video terminated during native ICE preparation",
    video: true,
    cameras: [true, true],
    remoteVideo: [1, 1],
    deferredIce: true,
    terminalBeforeConnected: true,
  },
  { name: "voice", video: false, cameras: [true, true], remoteVideo: [0, 0] },
  ...(["caller", "callee"] as const).map((inBandPeer) => ({
    name: `voice with an in-band-only whiteboard ${inBandPeer}`,
    video: false,
    cameras: [true, true],
    remoteVideo: [0, 0],
    inBandPeer,
  })),
  {
    name: "voice with a peer without whiteboard support",
    video: false,
    cameras: [true, true],
    remoteVideo: [0, 0],
    legacyCaller: true,
  },
  {
    name: "video with audio-only fallback",
    video: true,
    cameras: [false, false],
    remoteVideo: [0, 0],
  },
  {
    name: "video with no caller camera",
    video: true,
    cameras: [false, true],
    remoteVideo: [1, 0],
  },
  {
    name: "video with no callee camera",
    video: true,
    cameras: [true, false],
    remoteVideo: [0, 1],
  },
]) {
  test(`real ${scenario.name} call plays remote media and releases capture on hangup`, async ({
    browser,
    baseURL,
  }) => {
    const contextA = await browser.newContext({
      permissions: ["microphone", "camera"],
    });
    const contextB = await browser.newContext({
      permissions: ["microphone", "camera"],
    });
    const a = await contextA.newPage();
    const b = await contextB.newPage();
    const coverage = await Promise.all([a, b].map(collectPageCoverage));
    let releaseAnswer = () => {};
    let answerDelay: ReturnType<typeof setTimeout> | undefined;
    try {
      const answers: Signal[] = [];
      if ("inBandPeer" in scenario) {
        const peer = scenario.inBandPeer === "caller" ? a : b;
        await peer.addInitScript(() => {
          const create = RTCPeerConnection.prototype.createDataChannel;
          RTCPeerConnection.prototype.createDataChannel = function (
            label,
            options,
          ) {
            if (options?.negotiated)
              throw new DOMException("Unavailable", "NotSupportedError");
            return create.call(this, label, options);
          };
        });
      }
      if ("legacyCaller" in scenario) {
        // Old callers create a media-only SDP offer. Exercise the actual
        // Chromium negotiation and playback with that optional API absent.
        await a.addInitScript(() => {
          Object.defineProperty(
            RTCPeerConnection.prototype,
            "createDataChannel",
            {
              value: undefined,
            },
          );
        });
      }
      if ("deferredIce" in scenario) {
        await b.clock.install();
        await b.addInitScript({
          content: `
          const NativeConnection = window.RTCPeerConnection;
          const nativeState = Object.getOwnPropertyDescriptor(NativeConnection.prototype, 'iceGatheringState').get;
          let held = true, nativeComplete, observerEntered;
          const completed = new Promise(resolve => { nativeComplete = resolve; });
          const observing = new Promise(resolve => { observerEntered = resolve; });
          const pending = new Map(), nativeEvents = new WeakMap();
          window.__callIceGate = {
            ready: Promise.all([completed, observing]).then(() => {}),
            listeners: () => pending.size,
            release() {
              held = false;
              for (const [listener, entry] of [...pending]) {
                if (entry.event) {
                  entry.event = null;
                  listener.call(entry.connection, entry.completeEvent);
                }
              }
            },
          };
          window.RTCPeerConnection = class extends NativeConnection {
            constructor(options) {
              super(options);
              super.addEventListener('icegatheringstatechange', event => {
                if (nativeState.call(this) === 'complete') { nativeEvents.set(this, event); nativeComplete(); }
              });
            }
            get iceGatheringState() { return held ? 'gathering' : nativeState.call(this); }
            get localDescription() {
              const description = super.localDescription;
              if (!held || !description) return description;
              return new RTCSessionDescription({ type: description.type, sdp: description.sdp.split('\\r\\n')
                .filter(line => !line.startsWith('a=candidate:') && line !== 'a=end-of-candidates').join('\\r\\n') });
            }
            addEventListener(type, listener, options) {
              if (type !== 'icegatheringstatechange') return super.addEventListener(type, listener, options);
              const entry = { connection: this, event: null, completeEvent: null, wrapped: null };
              entry.wrapped = event => {
                if (held && nativeState.call(this) === 'complete') {
                  entry.event = event; entry.completeEvent = event;
                } else listener.call(this, event);
              };
              if (nativeEvents.has(this)) entry.event = entry.completeEvent = nativeEvents.get(this);
              pending.set(listener, entry);
              observerEntered();
              return super.addEventListener(type, entry.wrapped, options);
            }
            removeEventListener(type, listener, options) {
              const entry = type === 'icegatheringstatechange' && pending.get(listener);
              if (entry) { pending.delete(listener); return super.removeEventListener(type, entry.wrapped, options); }
              return super.removeEventListener(type, listener, options);
            }
          };
        `,
        });
      }
      let answerObserved = Promise.resolve();
      if ("deferredAnswer" in scenario) {
        let observeAnswer = () => {};
        answerObserved = new Promise<void>((resolve) => {
          observeAnswer = resolve;
        });
        const answerReady = new Promise<void>((resolve) => {
          releaseAnswer = resolve;
        });
        await a.exposeFunction("__beforeCallAnswer", async () => {
          observeAnswer();
          await answerReady;
        });
        await a.addInitScript(() => {
          const apply = RTCPeerConnection.prototype.setRemoteDescription;
          RTCPeerConnection.prototype.setRemoteDescription = async function (
            description,
          ) {
            if (description?.type === "answer")
              await window.__beforeCallAnswer();
            return Reflect.apply(apply, this, [description]);
          };
        });
      }
      await a.exposeFunction("__deliverCallSignal", async (signal: Signal) => {
        expect(signal.target).toBe("device-b");
        await b.evaluate(
          ({ payload }) =>
            window.__callMediaHarness.signal("device-a", payload),
          signal,
        );
      });
      await b.exposeFunction("__deliverCallSignal", async (signal: Signal) => {
        expect(signal.target).toBe("device-a");
        if (JSON.parse(signal.payload).kind === "answer") answers.push(signal);
        await a.evaluate(
          ({ payload }) =>
            window.__callMediaHarness.signal("device-b", payload),
          signal,
        );
      });
      await Promise.all([
        prepareCallMedia(a, baseURL!, "device-a", false, !scenario.cameras[0]),
        prepareCallMedia(b, baseURL!, "device-b", false, !scenario.cameras[1]),
      ]);
      await a.evaluate(
        (video) => window.__callMediaHarness.start("device-b", video),
        scenario.video,
      );
      await expect
        .poll(() => b.evaluate(() => window.__callMediaHarness.phase()))
        .toBe("incoming");
      await b.getByTestId("call-accept").click();
      if ("deferredIce" in scenario) {
        await b.evaluate(() => window.__callIceGate.ready);
        await b.clock.runFor(2_001);
        // A non-trickle answer must not escape before actual native readiness.
        expect(answers.length).toBe(0);
        if ("terminalBeforeConnected" in scenario) {
          const outcome = b.evaluate(async () => {
            try {
              await window.__callMediaHarness.waitForConnection();
              return "connected";
            } catch {
              return "ended";
            }
          });
          await expect
            .poll(() =>
              b.evaluate(() => window.__callMediaHarness.connectionWaiters()),
            )
            .toBe(1);
          await b.clock.resume();
          await b.getByTestId("call-hangup").click();
          expect(await outcome).toBe("ended");
          expect(
            await b.evaluate(() =>
              window.__callMediaHarness.connectionWaiters(),
            ),
          ).toBe(0);
          expect(await b.evaluate(() => window.__callIceGate.listeners())).toBe(
            0,
          );
          await b.evaluate(() => window.__callIceGate.release());
          expect(answers.length).toBe(0);
          for (const page of [a, b]) {
            await expect
              .poll(() =>
                page.evaluate(() => window.__callMediaHarness.phase()),
              )
              .toBe("idle");
            await expect
              .poll(() =>
                page.evaluate(() => window.__callMediaHarness.cleaned()),
              )
              .toBe(true);
          }
          return;
        }
        await b.evaluate(() => window.__callIceGate.release());
        await b.clock.resume();
      }
      if ("deferredAnswer" in scenario) {
        await answerObserved;
        // A real native negotiation may remain pending beyond Playwright's
        // default assertion timeout while the production call is still live.
        // Hold precisely that boundary, then use the real SDP and media engine.
        answerDelay = setTimeout(releaseAnswer, 6_000);
      }
      for (const [index, page] of [a, b].entries()) {
        await page.evaluate(() =>
          window.__callMediaHarness.waitForConnection(),
        );
        expect(
          await page.evaluate(() =>
            window.__callMediaHarness.connectionWaiters(),
          ),
        ).toBe(0);
        await expect
          .poll(
            async () => {
              const stats = await page.evaluate(() =>
                window.__callMediaHarness.stats(),
              );
              return (
                stats.dtls === true &&
                Number(stats.audioSamples) > 0 &&
                (!scenario.remoteVideo[index] ||
                  Number(stats.videoFrames) > 0) &&
                [
                  "audioSent",
                  "audioReceived",
                  ...(scenario.remoteVideo[index] ? ["videoReceived"] : []),
                  ...(scenario.remoteVideo[1 - index] ? ["videoSent"] : []),
                ].every((key) => Number(stats[key]) > 0)
              );
            },
            { timeout: 10_000 },
          )
          .toBe(true);
        await expect
          .poll(() => page.evaluate(() => window.__callMediaHarness.playback()))
          .toEqual({
            playing: true,
            players: 1,
            videoTracks: scenario.remoteVideo[index],
          });
      }
      if (scenario.name === "video") {
        const limits = () =>
          a.evaluate(() => window.__callMediaHarness.videoLimit());
        const initial = await limits();
        await a.evaluate(() => window.__callMediaHarness.injectAudioLoss(0.25));
        await expect
          .poll(limits, { timeout: 12000 })
          .toEqual({ bitrate: 160000, fps: 8, upload: 56 });
        const remote = () =>
          b.evaluate(() => window.__callMediaHarness.stats());
        const before = await remote();
        await expect
          .poll(async () => {
            const current = await remote();
            return (
              Number(current.audioSamples) > Number(before.audioSamples) &&
              Number(current.videoFrames) > Number(before.videoFrames)
            );
          })
          .toBe(true);
        await a.evaluate(() => window.__callMediaHarness.injectAudioLoss(0));
        await expect.poll(limits, { timeout: 10000 }).toEqual(initial);
      }
      if ("legacyCaller" in scenario) {
        for (const page of [a, b]) {
          await expect(page.getByTestId("whiteboard-invite")).toHaveCount(0);
        }
      }
      if (scenario.name === "voice" || "inBandPeer" in scenario) {
        await a.getByTestId("whiteboard-invite").click();
        await b.getByTestId("whiteboard-accept").click();
        await Promise.all(
          [a, b].map(async (page, index) => {
            const canvas = page.getByTestId("whiteboard-canvas");
            await expect(canvas).toBeVisible();
            const bounds = await canvas.boundingBox();
            if (!bounds) throw new Error("Missing whiteboard bounds");
            const x = bounds.x + bounds.width * (index ? 0.65 : 0.25);
            const y = bounds.y + bounds.height * 0.4;
            await page.mouse.move(x, y);
            await page.mouse.down();
            await page.mouse.move(x + 30, y + 20, { steps: 4 });
            await page.mouse.up();
          }),
        );
        for (const page of [a, b]) {
          await expect(page.getByTestId("whiteboard-object")).toHaveCount(2);
        }
        await a.getByRole("button", { name: "Preview & export PNG" }).click();
        const preview = a.getByRole("img", { name: "Preview PNG" });
        await expect(preview).toBeVisible();
        // Decode the exported PNG, including actual ink on both halves.
        expect(
          await preview.evaluate(async (image: HTMLImageElement) => {
            await image.decode();
            const canvas = document.createElement("canvas");
            canvas.width = 320;
            canvas.height = 180;
            const ctx = canvas.getContext("2d")!;
            ctx.drawImage(image, 0, 0, canvas.width, canvas.height);
            const pixels = ctx.getImageData(
              0,
              0,
              canvas.width,
              canvas.height,
            ).data;
            const ink = [0, 0];
            for (let i = 0; i < pixels.length; i += 4) {
              if (
                pixels[i + 3] === 255 &&
                Math.min(...pixels.subarray(i, i + 3)) < 160
              )
                ink[(i / 4) % canvas.width < canvas.width / 2 ? 0 : 1]++;
            }
            return ink.every((count) => count > 0);
          }),
        ).toBe(true);
        await a.getByRole("button", { name: "Back", exact: true }).click();
        const retainedObject = b.getByTestId("whiteboard-object");
        await a.getByTestId("whiteboard-undo").click();
        await expect(retainedObject).toHaveCount(1);
        await b.getByTestId("whiteboard-undo").click();
        for (const page of [a, b]) {
          await expect(page.getByTestId("whiteboard-object")).toHaveCount(0);
          expect(
            (await page.evaluate(() => window.__callMediaHarness.playback()))
              .playing,
          ).toBe(true);
        }
        await a.getByRole("button", { name: "Arrow", exact: true }).click();
        const surface = a.getByTestId("whiteboard-canvas").locator("..");
        await surface.focus();
        await a.keyboard.press("Enter");
        await a.keyboard.press("Shift+ArrowRight");
        await a.keyboard.press("Escape");
        await expect(retainedObject).toHaveCount(0);
        await a.keyboard.press("Enter");
        await a.keyboard.press("Shift+ArrowRight");
        await a.keyboard.press("Enter");
        await expect(retainedObject).toHaveAttribute("data-kind", "arrow");
        await b.getByRole("button", { name: "Text", exact: true }).click();
        await b
          .getByRole("textbox", { name: "Text to place on the board" })
          .fill("Keyboard label");
        await b.keyboard.press("Enter");
        for (let i = 0; i < 13; i++) await b.keyboard.press("Shift+ArrowRight");
        for (let i = 0; i < 8; i++) await b.keyboard.press("Shift+ArrowDown");
        await b.keyboard.press("Enter");
        await expect(a.getByTestId("whiteboard-object")).toHaveCount(2);
        await a.getByText("Marks by author", { exact: false }).click();
        await a.getByRole("button", { name: /Keyboard label/ }).click();
        await expect(
          a.getByRole("button", { name: /Keyboard label/ }),
        ).toHaveAttribute("aria-pressed", "true");
        const surroundsText = await a
          .getByTestId("whiteboard-canvas")
          .evaluate((svg) => {
            const text = svg.querySelector("text")!.getBBox();
            const outline = svg
              .parentElement!.querySelector<SVGRectElement>(
                "svg[aria-hidden] rect",
              )!
              .getBBox();
            return (
              text.x + text.width <=
                (svg as unknown as SVGSVGElement).viewBox.baseVal.width &&
              text.y + text.height <=
                (svg as unknown as SVGSVGElement).viewBox.baseVal.height &&
              outline.x < text.x &&
              outline.y < text.y &&
              outline.x + outline.width > text.x + text.width &&
              outline.y + outline.height > text.y + text.height &&
              !svg.querySelector("[stroke-dasharray]")
            );
          });
        expect(surroundsText).toBe(true);
      }
      if (scenario.name === "video") {
        await a.evaluate(() => {
          navigator.mediaDevices.getDisplayMedia = async () => {
            const canvas = document.createElement("canvas");
            canvas.width = 1920;
            canvas.height = 1080;
            const context = canvas.getContext("2d")!;
            const stream = canvas.captureStream(10);
            const track =
              stream.getVideoTracks()[0] as CanvasCaptureMediaStreamTrack;
            track.getSettings = () => ({ displaySurface: "window" });
            // Keep producing frames after replaceTrack attaches the sender.
            // A single frame captured before attachment can be missed.
            let alternate = false;
            const draw = () => {
              if (track.readyState === "ended") return;
              context.fillStyle = alternate ? "#eb00eb" : "#ff00ff";
              alternate = !alternate;
              context.fillRect(0, 0, canvas.width, canvas.height);
              context.fillStyle = "black";
              context.font = "16px sans-serif";
              context.fillText("Quarterly report", 64, 64);
              track.requestFrame();
              window.setTimeout(draw, 100);
            };
            draw();
            window.__testWindowTrack = track;
            return stream;
          };
        });
        const share = a.getByTestId("call-window-share");
        await share.click();
        await expect(a.getByText("Sharing a window")).toBeVisible();
        const receivesWindow = () =>
          b
            .locator("video")
            .first()
            .evaluate((video: HTMLVideoElement) => {
              if (!video.videoWidth || video.readyState < 2) return null;
              const canvas = document.createElement("canvas");
              canvas.width = canvas.height = 1;
              const context = canvas.getContext("2d")!;
              context.drawImage(video, 0, 0, 1, 1);
              const [red, green, blue] = context.getImageData(0, 0, 1, 1).data;
              return red > 200 && green < 60 && blue > 200;
            });
        await expect.poll(receivesWindow).toBe(true);
        const player = b.locator("video").first();
        const remoteElement = await player.elementHandle();
        const compact = await player.boundingBox();
        const expand = b.getByRole("button", { name: "Expand video" });
        await expand.click();
        await expect
          .poll(async () => (await player.boundingBox())?.width ?? 0)
          .toBeGreaterThan(compact!.width);
        await expect(
          b.getByRole("button", { name: "Show my preview" }),
        ).toBeVisible();
        await expect.poll(receivesWindow).toBe(true);
        await b.getByRole("button", { name: "Show my preview" }).click();
        await expect(b.locator("video")).toHaveCount(2);
        await b.getByRole("button", { name: "Hide my preview" }).click();
        await expect(b.locator("video")).toHaveCount(1);
        expect(
          await player.evaluate(
            (current, original) => current === original,
            remoteElement,
          ),
        ).toBe(true);
        const viewport = b.viewportSize()!;
        await b.setViewportSize({ width: 390, height: 720 });
        await b
          .getByRole("button", { name: "Actual size (1:1)", exact: true })
          .click();
        const readingPane = b.getByRole("region", {
          name: "Actual size (1:1)",
        });
        await expect
          .poll(() =>
            readingPane.evaluate((el) => el.scrollWidth > el.clientWidth),
          )
          .toBe(true);
        await readingPane.focus();
        await b.keyboard.press("ArrowRight");
        await expect
          .poll(() => readingPane.evaluate((el) => el.scrollLeft))
          .toBeGreaterThan(0);
        await expect(b.getByTestId("call-hangup")).toBeInViewport();
        await b.getByRole("button", { name: "Fit to view" }).click();
        await expect(readingPane).toHaveCount(0);
        await b.setViewportSize(viewport);
        await b.keyboard.press("Escape");
        await expect(expand).toBeFocused();
        await expect
          .poll(async () => (await player.boundingBox())?.width)
          .toBe(compact!.width);
        await share.click();
        await expect(a.getByText("Sharing a window")).toHaveCount(0);
        await expect
          .poll(() => a.evaluate(() => window.__testWindowTrack?.readyState))
          .toBe("ended");
        await expect.poll(receivesWindow).toBe(false);
        await share.click();
        await expect(a.getByText("Sharing a window")).toBeVisible();
      }
      await (scenario.name === "video" ? b : a)
        .getByTestId("call-hangup")
        .click();
      if (scenario.name === "video") {
        await expect
          .poll(() => a.evaluate(() => window.__testWindowTrack?.readyState))
          .toBe("ended");
      }
      for (const page of [a, b]) {
        await expect
          .poll(() => page.evaluate(() => window.__callMediaHarness.phase()))
          .toBe("idle");
        await expect
          .poll(() => page.evaluate(() => window.__callMediaHarness.cleaned()))
          .toBe(true);
      }
      for (const page of [a, b]) {
        await expect
          .poll(() => page.evaluate(() => window.__callMediaHarness.history()))
          .toEqual([
            {
              outgoing: page === a,
              video: scenario.video,
              outcome: "completed",
              seconds: expect.any(Number),
            },
          ]);
      }
      if (scenario.name === "voice") {
        await b.evaluate(() =>
          window.__callMediaHarness.start("device-a", false),
        );
        await expect(
          a.getByRole("button", { name: "Save previous sketch" }),
        ).toBeVisible();
        await a.evaluate(() => {
          const api = (
            window as unknown as {
              __TAURI_INTERNALS__: {
                invoke: (
                  cmd: string,
                  args: { bytes: number[] },
                ) => Promise<unknown>;
              };
            }
          ).__TAURI_INTERNALS__;
          const original = api.invoke;
          api.invoke = async (cmd, args) => {
            if (cmd !== "save_whiteboard_snapshot") return original(cmd, args);
            const image = await createImageBitmap(
              new Blob([new Uint8Array(args.bytes)], { type: "image/png" }),
            );
            if (image.width !== 1600 || image.height !== 900)
              throw Error("Unexpected saved dimensions");
            image.close();
            return "/Downloads/previous-sketch.png";
          };
        });
        await a.getByRole("button", { name: "Save previous sketch" }).click();
        await expect(a.getByText(/previous-sketch\.png/)).toBeVisible();
        await a.getByTestId("call-accept").click();
        await expect
          .poll(() => a.evaluate(() => window.__callMediaHarness.phase()))
          .toBe("connected");
        await a.getByTestId("call-hangup").click();
      }
    } finally {
      clearTimeout(answerDelay);
      releaseAnswer();
      if ("deferredIce" in scenario)
        await b.evaluate(() => window.__callIceGate?.release()).catch(() => {});
      try {
        await Promise.all(coverage.map((finish) => finish()));
      } finally {
        await Promise.all([contextA.close(), contextB.close()]);
      }
    }
  });
}

for (const count of [2, 3, 4])
  test(`${count} group members join, hear every peer and end the meeting`, async ({
    browser,
    baseURL,
  }) => {
    const turn = process.env.MESH_TALK_GROUP_TEST_TURN_URL;
    const memberPath = count === 3 && !!process.env.MESH_TALK_GROUP_MEMBER_HOST;
    const leafHost = memberPath && !!process.env.MESH_TALK_GROUP_LEAF_HOST;
    const hostIndex = leafHost ? 1 : 0;
    const binary =
      count === 2
        ? process.env.MESH_TALK_GROUP_SDK_HOST
        : memberPath
          ? process.env.MESH_TALK_GROUP_MEMBER_HOST
          : undefined;
    const liveOffices = count === 2 && !!process.env.MESH_TEST_LIVE_OFFICES;
    if (liveOffices) {
      if (!binary) throw new Error("Live offices require the SDK host");
      test.setTimeout(180000);
    }
    const directIps =
      count === 2
        ? process.env.MESH_TALK_GROUP_DIRECT_IPS?.split(",")
        : undefined;
    if (directIps && (directIps.length !== count || turn))
      throw new Error(
        "Direct path verification requires two endpoint addresses and no TURN server",
      );
    const siteUrls =
      count === 3 || liveOffices
        ? process.env.MESH_TALK_GROUP_SITE_TURN_URLS?.split(",")
        : undefined;
    if (siteUrls && (!turn || siteUrls.length !== count))
      throw new Error(
        "Expected one TURN URL per participant and a configured relay",
      );
    const loss =
      memberPath && process.env.MESH_TALK_GROUP_LOSS_BIND
        ? new GroupVoiceLoss()
        : undefined;
    if (loss) test.setTimeout(150000);
    const bindIps = process.env.MESH_TALK_GROUP_LOSS_BIND?.split(",");
    const sourceIps = process.env.MESH_TALK_GROUP_LOSS_SOURCES?.split(",");
    const trials = new Set<string>();
    let switchAck = false;
    const mappedPorts = new Set<number>();
    const advertisedTypes = Array.from(
      { length: count },
      () => new Set<string>(),
    );
    const remoteBrowsers: Browser[] = [];
    const endpoints =
      count > 2
        ? process.env.MESH_TALK_GROUP_CDP?.split(",")
        : count === 2 && process.env.MESH_TALK_GROUP_PAIR_CDP
          ? [process.env.MESH_TALK_GROUP_PAIR_CDP]
          : undefined;
    if (endpoints && endpoints.length !== count - 1)
      throw new Error(
        "Expected one remote browser endpoint per remote participant",
      );
    const contexts: import("@playwright/test").BrowserContext[] = [];
    try {
      for (let i = 0; i < count; i++) {
        const remote =
          i > 0 && endpoints
            ? await chromium.connectOverCDP(endpoints[i - 1])
            : undefined;
        if (remote) remoteBrowsers.push(remote);
        contexts.push(
          await (remote ?? browser).newContext({ permissions: ["microphone"] }),
        );
      }
    } catch (error) {
      await Promise.all(contexts.map((context) => context.close()));
      await Promise.all(remoteBrowsers.map((remote) => remote.close()));
      throw error;
    }
    const sdk = binary
      ? openCallSignalingHost(
          binary,
          Array.from({ length: 2 }, () => ({
            listener: "127.0.0.1",
            credential:
              process.env.MESH_TALK_GROUP_TEST_TURN_SECRET ??
              randomBytes(32).toString("hex"),
            url: turn,
          })),
          memberPath,
        )
      : undefined;
    try {
      const ids = sdk
        ? await sdk.ids
        : ["a", "b", "c", "d"].slice(0, count).map((id) => id.repeat(32));
      const group = sdk ? await sdk.createGroup() : "c".repeat(64);
      const pages = await Promise.all(
        contexts.map((context) => context.newPage()),
      );
      for (const [index, page] of pages.entries()) {
        const peers = ids.filter((id) => id !== ids[index]);
        if (sdk) {
          await page.exposeFunction(
            "__meetingMember",
            (group: string, device: string) => sdk.member(index, group, device),
          );
          if (memberPath) {
            await page.exposeFunction(
              "__meetingNative",
              async (command: string, args: Record<string, unknown>) => {
                if (command === "group_voice_envelope") {
                  const request = args.request as {
                    direction: string;
                    data: string;
                  };
                  if (request.direction === "seal") {
                    const packet = JSON.parse(request.data);
                    if (loss && (packet.probe || packet.kind === "route"))
                      console.info(
                        "Group path trial",
                        index,
                        packet.probe ?? packet.phase,
                        loss.droppedPackets,
                      );
                    if (packet.kind === "offer" && packet.probe)
                      trials.add(packet.connection);
                    if (
                      packet.kind === "route" &&
                      packet.phase === "ack" &&
                      trials.has(packet.connection)
                    )
                      switchAck = true;
                    if (packet.sdp && !trials.has(packet.connection)) {
                      expect(packet.sdp).toContain("a=candidate:meshmember");
                      packet.sdp = packet.sdp
                        .split("\r\n")
                        .filter(
                          (line: string) =>
                            !line.startsWith("a=candidate:") ||
                            line.startsWith("a=candidate:meshmember"),
                        )
                        .join("\r\n");
                      request.data = JSON.stringify(packet);
                    }
                  }
                }
                let result = await sdk.native(index, command, args);
                if (
                  command === "group_voice_media_grant" &&
                  index === 0 &&
                  Array.isArray(result)
                ) {
                  if (loss && sourceIps && bindIps) {
                    const target = ids.indexOf(
                      (args.grant as { target: string }).target,
                    );
                    result = await loss.map(
                      Number(result[1]),
                      bindIps[target],
                      sourceIps[target],
                    );
                  }
                  mappedPorts.add(Number((result as [string, number])[1]));
                }
                if (result === null)
                  throw new Error(
                    "Native meeting operation declined: " + command,
                  );
                return result;
              },
            );
          }
          if (turn && !memberPath && !liveOffices)
            await page.exposeFunction("__getCallIceServers", () =>
              sdk.ice(index),
            );
        }
        await page.exposeFunction(
          "__deliverCallSignal",
          async ({ target, payload }: Signal) => {
            expect(peers).toContain(target);
            if (memberPath && index !== 0 && target !== ids[0])
              throw new Error("No endpoint signaling route");
            const received =
              sdk && !memberPath
                ? await sdk.signal(index, target, payload)
                : { from: ids[index], payload };
            await pages[ids.indexOf(target)].evaluate(
              ([from, data]) => window.__groupVoiceHarness.signal(from, data),
              [received.from, received.payload],
            );
          },
        );
        const servers = turn
          ? [
              {
                urls: siteUrls?.[index] ?? turn,
                username: process.env.MESH_TALK_GROUP_TEST_TURN_USER,
                credential: process.env.MESH_TALK_GROUP_TEST_TURN_PASSWORD,
              },
            ]
          : [];
        await prepareCallMedia(
          page,
          baseURL!,
          ids[index],
          false,
          false,
          directIps ? [directIps[index]] : undefined,
          servers,
        );
        if (endpoints || liveOffices) {
          page.on("console", (message) => {
            const candidate =
              /^group-test ICE candidate (host|srflx|prflx|relay)$/.exec(
                message.text(),
              );
            if (candidate) advertisedTypes[index].add(candidate[1]);
            if (message.text().startsWith("group-test ICE "))
              console.log(index, message.text());
          });
          await page.evaluate(() => {
            const Peer = window.RTCPeerConnection;
            window.RTCPeerConnection = class extends Peer {
              constructor(config?: RTCConfiguration) {
                super(config);
                this.addEventListener("icecandidate", (event) =>
                  console.info(
                    "group-test ICE candidate",
                    event.candidate?.type ?? "complete",
                  ),
                );
                this.addEventListener("icecandidateerror", (event) =>
                  console.info("group-test ICE error", event.errorCode),
                );
                this.addEventListener("connectionstatechange", () =>
                  console.info("group-test ICE state", this.connectionState),
                );
              }
            };
          });
        }
        if (turn && !memberPath) {
          await page.evaluate(() => {
            const Native = window.RTCPeerConnection;
            window.RTCPeerConnection = class extends Native {
              constructor(config?: RTCConfiguration) {
                super({ ...config, iceTransportPolicy: "relay" });
              }
              override setConfiguration(config: RTCConfiguration) {
                super.setConfiguration({
                  ...config,
                  iceTransportPolicy: "relay",
                });
              }
            };
          });
        }
        await page.evaluate(
          async ({ self, peers, group }) => {
            const internals = Reflect.get(window, "__TAURI_INTERNALS__");
            const original = internals.invoke;
            internals.invoke = (
              command: string,
              args: { groupId: string; deviceId: string },
            ) =>
              command === "group_voice_member"
                ? window.__meetingMember
                  ? window.__meetingMember(args.groupId, args.deviceId)
                  : Promise.resolve(
                      args.groupId === group &&
                        [self, ...peers].includes(args.deviceId)
                        ? args.deviceId
                        : null,
                    )
                : window.__meetingNative &&
                    [
                      "group_voice_envelope",
                      "group_voice_media_grant",
                      "group_voice_media_retire",
                    ].includes(command)
                  ? window.__meetingNative(command, args)
                  : original(command, args);
            const path = "/e2e/call-dialog-harness.tsx";
            window.__groupVoiceHarness = await (
              await import(path)
            ).mountGroupVoice(self, peers, group);
          },
          {
            self: ids[index],
            peers: leafHost && index !== 0 ? [ids[0]] : peers,
            group,
          },
        );
      }
      await pages[hostIndex]
        .getByRole("button", { name: /groupVoice.start|Start group voice/i })
        .click();
      await expect(pages[hostIndex].getByRole("status")).toContainText(
        /groupVoice.waiting|Waiting for others/i,
      );
      for (const joiner of pages.filter((_, index) => index !== hostIndex)) {
        await joiner
          .getByRole("button", { name: /groupVoice.join|Join group voice/i })
          .click();
        await expect(joiner.getByRole("status")).toContainText(
          /call.inCall|In call/i,
          { timeout: 20_000 },
        );
      }
      for (const page of pages) {
        await expect
          .poll(
            () =>
              page
                .locator("audio")
                .evaluateAll(
                  (elements) =>
                    elements.filter(
                      (audio) =>
                        audio instanceof HTMLAudioElement &&
                        !audio.paused &&
                        audio.currentTime > 0,
                    ).length,
                ),
            { timeout: 20_000 },
          )
          .toBe(count - 1);
        for (let leg = 0; leg < count - 1; leg++) {
          const stats = () =>
            page.evaluate(
              (index) => window.__callMediaHarness.stats(index),
              leg,
            );
          if (directIps) {
            const index = pages.indexOf(page);
            await expect.poll(stats).toMatchObject({
              localAddress: directIps[index],
              remoteAddress: directIps[1 - index],
              dtls: true,
            });
          }
          if (liveOffices && siteUrls) {
            // NAT at a TURN site may rewrite the allocation's external source
            // port. Check the selected local allocation and TURN server at each endpoint.
            expect([...advertisedTypes[pages.indexOf(page)]]).toEqual([
              "relay",
            ]);
            await expect.poll(stats).toMatchObject({
              localServer: siteUrls[pages.indexOf(page)].split("?")[0],
              localType: expect.stringMatching(/^(relay|prflx)$/),
              remoteType: expect.stringMatching(/^(relay|prflx)$/),
              dtls: true,
            });
          } else if (turn && !memberPath)
            await expect.poll(stats).toMatchObject({
              localType: "relay",
              remoteType: "relay",
              dtls: true,
            });
          if (
            memberPath &&
            pages.indexOf(page) > 0 &&
            leg === (leafHost && page === pages[2] ? 0 : 1)
          ) {
            await expect
              .poll(
                async () => mappedPorts.has(Number((await stats()).remotePort)),
                { timeout: 20000 },
              )
              .toBe(true);
          }
          const first = Number((await stats()).audioSamples);
          await expect
            .poll(async () => Number((await stats()).audioSamples))
            .toBeGreaterThan(first);
        }
      }
      if (loss) {
        loss.enabled = true;
        const timer = setInterval(() => {
          void pages[2]
            .evaluate(async () => {
              const reports = await Promise.all(
                [1, 2].map((i) =>
                  window.__callMediaHarness.stats(i).catch(() => null),
                ),
              );
              return reports.map(
                (row) =>
                  row && [
                    row.remoteType,
                    row.remotePort,
                    row.audioSamples,
                    row.audioLoss,
                    row.audioPackets,
                    row.rtt,
                  ],
              );
            })
            .then((values) =>
              console.info(
                "Group path measurements",
                loss.droppedPackets,
                values,
              ),
            )
            .catch(() => {});
        }, 4000);
        try {
          await expect.poll(() => switchAck, { timeout: 60000 }).toBe(true);
        } finally {
          clearInterval(timer);
        }
        expect(loss.droppedPackets).toBeGreaterThan(0);
        for (const page of pages.slice(1)) {
          const stats = () =>
            page.evaluate(() => window.__callMediaHarness.stats(2));
          await expect
            .poll(stats)
            .toMatchObject({ dtls: true, remoteType: "relay" });
          expect(mappedPorts.has(Number((await stats()).remotePort))).toBe(
            false,
          );
          const samples = Number((await stats()).audioSamples);
          await expect
            .poll(async () => Number((await stats()).audioSamples))
            .toBeGreaterThan(samples);
        }
      } else if (count === 3) {
        const other = memberPath ? 1 : 0;
        const unaffected = memberPath ? 0 : 1;
        const previousPorts = new Set(mappedPorts);
        await pages[2].evaluate(
          (index) => window.__callMediaHarness.failConnection(index),
          leafHost ? 0 : other,
        );
        for (const [page, index] of [
          [pages[2], 2],
          [pages[other], 2],
          [pages[unaffected], 0],
          [pages[unaffected], 1],
        ] as const) {
          const stats = () =>
            page.evaluate(
              (index) => window.__callMediaHarness.stats(index),
              index,
            );
          await expect
            .poll(
              async () =>
                await stats().then(
                  (result) => result.dtls,
                  () => false,
                ),
              { timeout: 20000 },
            )
            .toBe(true);
          if (memberPath && index === 2) {
            const port = Number((await stats()).remotePort);
            expect(mappedPorts.has(port)).toBe(true);
            expect(previousPorts.has(port)).toBe(false);
          }
          const previous = Number((await stats()).audioSamples);
          await expect
            .poll(async () => Number((await stats()).audioSamples))
            .toBeGreaterThan(previous);
        }
      }
      await pages[hostIndex]
        .getByRole("button", { name: /groupVoice.end|End meeting/i })
        .click();
      for (const page of pages) {
        await expect
          .poll(() => page.evaluate(() => window.__groupVoiceHarness.idle()))
          .toBe(true);
        await expect(page.locator("audio")).toHaveCount(0);
      }
    } finally {
      try {
        await Promise.all(contexts.map((context) => context.close()));
      } finally {
        loss?.close();
        await Promise.all(remoteBrowsers.map((remote) => remote.close()));
        await sdk?.close();
      }
    }
  });

declare global {
  interface Window {
    __meetingNative?: (
      command: string,
      args: Record<string, unknown>,
    ) => Promise<unknown>;
    __meetingMember?: (group: string, device: string) => Promise<string | null>;
    __groupVoiceHarness: Awaited<
      ReturnType<typeof import("./call-dialog-harness").mountGroupVoice>
    >;
  }
}

test("two devices answer one account call and only the winner keeps media", async ({
  browser,
  baseURL,
}) => {
  const ids = ["caller", "desktop", "laptop"];
  const contexts = await Promise.all(
    ids.map(() =>
      browser.newContext({ permissions: ["microphone", "camera"] }),
    ),
  );
  try {
    const pages = await Promise.all(
      contexts.map((context) => context.newPage()),
    );
    const [caller, desktop, laptop] = pages;
    const requests = new Map<string, string>();
    let droppedGrant = false;
    await Promise.all(
      pages.map(async (page, i) => {
        await page.exposeFunction(
          "__deliverCallSignal",
          async ({ target, payload }: Signal) => {
            const from = ids[i];
            const pickup = JSON.parse(payload).pickup;
            if (pickup === "grant" && !droppedGrant) {
              droppedGrant = true;
              return;
            }
            if (pickup === "request" && !requests.has(from)) {
              requests.set(from, payload);
              return;
            }
            const destination = pages[ids.indexOf(target)];
            await destination.evaluate(
              ({ from, payload }) =>
                window.__callMediaHarness.signal(from, payload),
              { from, payload },
            );
          },
        );
        await prepareCallMedia(page, baseURL!, ids[i]);
      }),
    );
    await caller.evaluate(() =>
      window.__callMediaHarness.start("recipient-account", false, [
        "desktop",
        "laptop",
      ]),
    );
    await Promise.all(
      [desktop, laptop].map((page) => page.getByTestId("call-accept").click()),
    );
    await expect.poll(() => requests.size).toBe(2);
    for (const from of ["laptop", "desktop"]) {
      await caller.evaluate(
        ({ from, payload }) => window.__callMediaHarness.signal(from, payload),
        { from, payload: requests.get(from)! },
      );
    }
    await expect(desktop.getByText("Answered on another device")).toBeVisible();
    await expect
      .poll(() =>
        desktop.evaluate(() => window.__callMediaHarness.neverCaptured()),
      )
      .toBe(true);
    for (const page of [caller, laptop]) {
      await expect
        .poll(
          () =>
            page.evaluate(async () =>
              Number((await window.__callMediaHarness.stats()).audioSamples),
            ),
          { timeout: 15_000 },
        )
        .toBeGreaterThan(0);
    }
    await laptop.evaluate(() => window.__callMediaHarness.hangup());
    for (const page of [caller, laptop])
      await expect
        .poll(() => page.evaluate(() => window.__callMediaHarness.cleaned()))
        .toBe(true);
  } finally {
    await Promise.all(contexts.map((context) => context.close()));
  }
});

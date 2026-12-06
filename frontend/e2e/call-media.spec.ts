import { test, expect } from "@playwright/test";

import { randomBytes } from "node:crypto";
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
      // The local relay fixture exposes a single site interface.
      ...(process.env.MESH_TALK_GROUP_TEST_TURN_URL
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
    let releaseAnswer = () => {};
    let answerDelay: ReturnType<typeof setTimeout> | undefined;
    try {
      const answers: Signal[] = [];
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
      if ("legacyCaller" in scenario) {
        for (const page of [a, b]) {
          await expect(page.getByTestId("whiteboard-invite")).toHaveCount(0);
        }
      }
      if (scenario.name === "voice") {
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
        await a.getByRole("button", { name: "Preview PNG" }).click();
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
      }
      if (scenario.name === "video") {
        await a.evaluate(() => {
          navigator.mediaDevices.getDisplayMedia = async () => {
            const canvas = document.createElement("canvas");
            canvas.width = 640;
            canvas.height = 480;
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
    } finally {
      clearTimeout(answerDelay);
      releaseAnswer();
      if ("deferredIce" in scenario)
        await b.evaluate(() => window.__callIceGate?.release()).catch(() => {});
      await Promise.all([contextA.close(), contextB.close()]);
    }
  });
}

for (const count of [2, 3])
  test(`${count} group members join, hear every peer and end the meeting`, async ({
    browser,
    baseURL,
  }) => {
    const turn = process.env.MESH_TALK_GROUP_TEST_TURN_URL;
    const binary =
      count === 2 ? process.env.MESH_TALK_GROUP_SDK_HOST : undefined;
    const contexts = await Promise.all(
      Array.from({ length: count }, () =>
        browser.newContext({ permissions: ["microphone"] }),
      ),
    );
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
        )
      : undefined;
    try {
      const ids = sdk
        ? await sdk.ids
        : ["a", "b", "c"].slice(0, count).map((id) => id.repeat(32));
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
          if (turn)
            await page.exposeFunction("__getCallIceServers", () =>
              sdk.ice(index),
            );
        }
        await page.exposeFunction(
          "__deliverCallSignal",
          async ({ target, payload }: Signal) => {
            expect(peers).toContain(target);
            const received = sdk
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
                urls: turn,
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
          undefined,
          servers,
        );
        if (turn) {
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
                : original(command, args);
            const path = "/e2e/call-dialog-harness.tsx";
            window.__groupVoiceHarness = await (
              await import(path)
            ).mountGroupVoice(self, peers, group);
          },
          { self: ids[index], peers, group },
        );
      }
      await pages[0]
        .getByRole("button", { name: /groupVoice.start|Start group voice/i })
        .click();
      await expect(pages[0].getByRole("status")).toContainText(
        /groupVoice.waiting|Waiting for others/i,
      );
      for (const joiner of pages.slice(1)) {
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
          if (turn)
            await expect.poll(stats).toMatchObject({
              localType: "relay",
              remoteType: "relay",
              dtls: true,
            });
          const first = Number((await stats()).audioSamples);
          await expect
            .poll(async () => Number((await stats()).audioSamples))
            .toBeGreaterThan(first);
        }
      }
      await pages[0]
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
        await sdk?.close();
      }
    }
  });

declare global {
  interface Window {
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

import { afterEach, expect, it, vi } from "vitest";
import { recordCameraClip, VIDEO_BYTES, videoFormat } from "./mediaRecording";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

function setup() {
  vi.useFakeTimers();
  const camera = Object.assign(new EventTarget(), { stop: vi.fn() });
  const mic = Object.assign(new EventTarget(), { stop: vi.fn() });
  const microphone = { getTracks: () => [mic], getAudioTracks: () => [mic] };
  const request = vi.fn().mockResolvedValue(microphone);
  vi.stubGlobal("navigator", { mediaDevices: { getUserMedia: request } });
  vi.stubGlobal(
    "MediaStream",
    class {
      constructor(readonly tracks: unknown[]) {}
    },
  );
  class Recorder extends EventTarget {
    static instance: Recorder;
    static isTypeSupported = vi.fn((type: string) =>
      type.startsWith("video/webm"),
    );
    state = "inactive";
    constructor(
      readonly stream: { tracks: unknown[] },
      readonly options: MediaRecorderOptions,
    ) {
      super();
      Recorder.instance = this;
    }
    start() {
      this.state = "recording";
    }
    chunk(blob: Blob) {
      this.dispatchEvent(
        Object.assign(new Event("dataavailable"), { data: blob }),
      );
    }
    stop = vi.fn(() => {
      this.state = "inactive";
      this.chunk(new Blob(["last"]));
      this.dispatchEvent(new Event("stop"));
    });
  }
  vi.stubGlobal("MediaRecorder", Recorder);
  const controller = new AbortController();
  const start = vi.fn();
  const record = () =>
    recordCameraClip(
      camera as unknown as MediaStreamTrack,
      controller.signal,
      start,
    );
  return {
    camera,
    mic,
    request,
    controller,
    start,
    record,
    microphone,
    native: () => Recorder.instance,
    Recorder,
  };
}

it("prefers MP4 and does not acquire a microphone when no format is available", () => {
  const f = setup();
  f.Recorder.isTypeSupported.mockReturnValue(true);
  expect(videoFormat()?.extension).toBe("mp4");
  f.Recorder.isTypeSupported.mockReturnValue(false);
  expect(f.record).toThrow();
  expect(f.request).not.toHaveBeenCalled();
});

it("records both tracks, includes the final chunk and stops at 60 seconds", async () => {
  const f = setup();
  const result = f.record();
  await Promise.resolve();
  expect(f.native().stream.tracks).toEqual([f.camera, f.mic]);
  expect(f.native().options).toMatchObject({
    mimeType: "video/webm;codecs=vp8,opus",
    videoBitsPerSecond: 2500000,
    audioBitsPerSecond: 96000,
  });
  f.native().chunk(new Blob(["first"]));
  await vi.advanceTimersByTimeAsync(59999);
  expect(f.native().stop).not.toHaveBeenCalled();
  await vi.advanceTimersByTimeAsync(1);
  expect(await result).toMatchObject({
    name: expect.stringMatching(/^video-\d+\.webm$/),
    type: "video/webm",
    size: 9,
  });
  expect(f.mic.stop).toHaveBeenCalledOnce();
  expect(f.camera.stop).not.toHaveBeenCalled();
  expect(vi.getTimerCount()).toBe(0);
});

it("releases a late microphone after cancellation", async () => {
  const f = setup();
  let finish!: (v: unknown) => void;
  f.request.mockReturnValueOnce(
    new Promise((resolve) => {
      finish = resolve;
    }),
  );
  const result = f.record();
  f.controller.abort();
  finish(f.microphone);
  expect(await result).toBeNull();
  expect(f.mic.stop).toHaveBeenCalledOnce();
  expect(f.start).not.toHaveBeenCalled();
});

it.each(["quota", "lost microphone", "cancel", "stalled stop"] as const)(
  "cleans up on %s",
  async (reason) => {
    const f = setup();
    const result = f.record();
    await Promise.resolve();
    const expected =
      reason === "cancel"
        ? expect(result).resolves.toBeNull()
        : expect(result).rejects.toMatchObject({
            name:
              reason === "quota" ? "QuotaExceededError" : "NotReadableError",
          });
    if (reason === "quota") f.native().chunk({ size: VIDEO_BYTES + 1 } as Blob);
    if (reason === "lost microphone") f.mic.dispatchEvent(new Event("ended"));
    if (reason === "cancel") f.controller.abort();
    if (reason === "stalled stop") {
      f.native().stop.mockImplementation(() => {});
      f.start.mock.calls[0][0]();
      await vi.advanceTimersByTimeAsync(5000);
    }
    await expected;
    expect(f.mic.stop).toHaveBeenCalledOnce();
    expect(vi.getTimerCount()).toBe(0);
  },
);

it("does not request the microphone for an already cancelled clip", async () => {
  const f = setup();
  f.controller.abort();
  expect(await f.record()).toBeNull();
  expect(f.request).not.toHaveBeenCalled();
});

it.each(["camera", "microphone"] as const)(
  "rejects an ended %s before recording",
  async (device) => {
    const f = setup();
    Object.assign(device === "camera" ? f.camera : f.mic, {
      readyState: "ended",
    });
    await expect(f.record()).rejects.toMatchObject({
      name: "NotReadableError",
    });
    expect(f.mic.stop).toHaveBeenCalledOnce();
    expect(f.start).not.toHaveBeenCalled();
  },
);

it("selects the audio input paired with the active camera", async () => {
  const f = setup();
  Object.assign(f.camera, {
    label: "Phone iPhone",
    getSettings: () => ({ groupId: "phone" }),
  });
  Object.assign(navigator.mediaDevices, {
    enumerateDevices: async () => [
      { kind: "audioinput", label: "Mac", deviceId: "mac" },
      {
        kind: "audioinput",
        label: "iPhone",
        groupId: "phone",
        deviceId: "phone-mic",
      },
    ],
  });
  const result = f.record();
  await vi.advanceTimersByTimeAsync(0);
  expect(f.request).toHaveBeenCalledWith({
    audio: { deviceId: { exact: "phone-mic" } },
  });
  f.controller.abort();
  expect(await result).toBeNull();
});
it("refuses to record a distant default mic when the phone mic cannot be identified", async () => {
  const f = setup();
  Object.assign(f.camera, { label: "iPhone Camera" });
  Object.assign(navigator.mediaDevices, {
    enumerateDevices: async () => [
      { kind: "audioinput", label: "Mac", deviceId: "mac" },
    ],
  });
  await expect(f.record()).rejects.toMatchObject({ name: "NotFoundError" });
  expect(f.request).not.toHaveBeenCalled();
});

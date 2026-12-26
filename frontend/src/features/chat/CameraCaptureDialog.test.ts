// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import "@/lib/i18n";
import * as recording from "./attachments/mediaRecording";
import { CameraCaptureDialog } from "./CameraCaptureDialog";
let root: Root;
let host: HTMLDivElement;
const stop = vi.fn();
const confirm = vi.fn();
const cancel = vi.fn();
const getUserMedia = vi.fn();
const enumerateDevices = vi.fn();
const endedListeners: Array<() => void> = [];
const stream = (deviceId = "camera") => {
  const videoTrack = {
    getSettings: () => ({ facingMode: "user", deviceId }),
    addEventListener: (
      event: string,
      listener: EventListenerOrEventListenerObject,
    ) => {
      if (event === "ended") endedListeners.push(listener as () => void);
    },
  };
  return {
    getTracks: () => [{ stop }],
    getVideoTracks: () => [videoTrack],
  } as unknown as MediaStream;
};
const cameraDevice = (
  deviceId: string,
  label: string,
  kind: MediaDeviceKind = "videoinput",
) =>
  ({
    deviceId,
    label,
    kind,
  }) as MediaDeviceInfo;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("URL", {
    createObjectURL: vi.fn(() => "blob:photo"),
    revokeObjectURL: vi.fn(),
  });
  Object.defineProperty(navigator, "mediaDevices", {
    configurable: true,
    value: { getUserMedia, enumerateDevices },
  });
  vi.spyOn(HTMLMediaElement.prototype, "play").mockResolvedValue();
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
    drawImage: vi.fn(),
  } as unknown as CanvasRenderingContext2D);
  vi.spyOn(HTMLCanvasElement.prototype, "toBlob").mockImplementation((cb) =>
    cb(new Blob(["photo"], { type: "image/jpeg" })),
  );
  stop.mockClear();
  confirm.mockClear();
  cancel.mockClear();
  endedListeners.length = 0;
  enumerateDevices.mockReset().mockResolvedValue([]);
  getUserMedia.mockReset().mockResolvedValue(stream());
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});
async function render() {
  await act(async () =>
    root.render(
      createElement(CameraCaptureDialog, {
        onCancel: cancel,
        onConfirm: confirm,
        onPickImage: vi.fn(),
      }),
    ),
  );
}
async function click(id: string) {
  await act(async () =>
    document.querySelector<HTMLButtonElement>(`[data-testid="${id}"]`)!.click(),
  );
}
it("releases a late camera permission result after cancellation", async () => {
  let resolve!: (s: MediaStream) => void;
  getUserMedia.mockReturnValue(
    new Promise<MediaStream>((r) => {
      resolve = r;
    }),
  );
  await render();
  await act(async () => root.render(null));
  await act(async () => resolve(stream()));
  expect(stop).toHaveBeenCalledOnce();
  expect(confirm).not.toHaveBeenCalled();
});
it("captures locally, releases the camera and waits for explicit confirmation", async () => {
  await render();
  const video = document.querySelector("video")!;
  Object.defineProperties(video, {
    videoWidth: { value: 1280 },
    videoHeight: { value: 720 },
  });
  await act(async () => video.dispatchEvent(new Event("loadeddata")));
  await click("camera-shutter");
  expect(confirm).not.toHaveBeenCalled();
  expect(stop).toHaveBeenCalledOnce();
  expect(document.querySelector('[data-testid="camera-photo"]')).not.toBeNull();
  await click("camera-use-photo");
  expect(confirm).not.toHaveBeenCalled();
  await act(async () =>
    document
      .querySelector('[data-testid="camera-photo"]')!
      .dispatchEvent(new Event("load")),
  );
  await click("camera-use-photo");
  expect(confirm.mock.calls[0][0]).toBeInstanceOf(File);
});
it("cancels review without confirming or reopening the camera", async () => {
  await render();
  const video = document.querySelector("video")!;
  Object.defineProperties(video, {
    videoWidth: { value: 640 },
    videoHeight: { value: 480 },
  });
  await act(async () => video.dispatchEvent(new Event("loadeddata")));
  await click("camera-shutter");
  await click("camera-cancel-review");
  expect(cancel).toHaveBeenCalledOnce();
  expect(confirm).not.toHaveBeenCalled();
  expect(getUserMedia).toHaveBeenCalledOnce();
});
it("discards an encoded photo when the camera disconnects during capture", async () => {
  await render();
  const video = document.querySelector("video")!;
  Object.defineProperties(video, {
    videoWidth: { value: 640 },
    videoHeight: { value: 480 },
  });
  await act(async () => video.dispatchEvent(new Event("loadeddata")));
  let finish!: BlobCallback;
  vi.mocked(HTMLCanvasElement.prototype.toBlob).mockImplementationOnce((cb) => {
    finish = cb;
  });
  await click("camera-shutter");
  await act(async () => endedListeners[0]());
  await act(async () => finish(new Blob(["late"])));
  expect(document.querySelector('[data-testid="camera-photo"]')).toBeNull();
  expect(document.querySelector('[role="alert"]')).not.toBeNull();
  expect(URL.createObjectURL).not.toHaveBeenCalled();
});
it("allows retaking without submitting the previous photo", async () => {
  await render();
  const video = document.querySelector("video")!;
  Object.defineProperties(video, {
    videoWidth: { value: 640 },
    videoHeight: { value: 480 },
  });
  await act(async () => video.dispatchEvent(new Event("loadeddata")));
  await click("camera-shutter");
  await act(async () =>
    document
      .querySelector('[data-testid="camera-photo"]')!
      .dispatchEvent(new Event("error")),
  );
  expect(document.querySelector('[role="alert"]')).not.toBeNull();
  await click("camera-use-photo");
  expect(confirm).not.toHaveBeenCalled();
  await click("camera-retake");
  expect(getUserMedia).toHaveBeenCalledTimes(2);
  expect(document.querySelector("video")?.srcObject).not.toBeNull();
  expect(confirm).not.toHaveBeenCalled();
});
it("offers recovery when permission is denied without requesting audio", async () => {
  getUserMedia.mockRejectedValue(new DOMException("denied", "NotAllowedError"));
  await render();
  expect(document.querySelector('[role="alert"]')?.textContent).toContain(
    "permission",
  );
  expect(
    document.querySelector('[data-testid="camera-pick-image"]'),
  ).not.toBeNull();
  expect(getUserMedia.mock.calls[0][0].audio).toBe(false);
});

it("prefers the built-in camera and opens Continuity Camera only after selection", async () => {
  const devices = [
    cameraDevice("phone", "iPhone Continuity Camera"),
    cameraDevice("audio", "Built-in Microphone", "audioinput"),
    cameraDevice("usb", ""),
    cameraDevice("builtin", "FaceTime HD Camera"),
  ];
  enumerateDevices.mockResolvedValue(devices);
  getUserMedia.mockImplementation((constraints: MediaStreamConstraints) => {
    const video = constraints.video as MediaTrackConstraints;
    const id = (video.deviceId as ConstrainDOMStringParameters | undefined)
      ?.exact;
    return Promise.resolve(stream(String(id ?? "automatic")));
  });

  await render();
  await vi.waitFor(() => expect(enumerateDevices).toHaveBeenCalledTimes(2));

  expect(getUserMedia).toHaveBeenCalledTimes(1);
  expect(getUserMedia.mock.calls[0][0].audio).toBe(false);
  expect(getUserMedia.mock.calls[0][0].video).toMatchObject({
    deviceId: { exact: "builtin" },
  });
  expect(
    document
      .querySelector<HTMLButtonElement>('[data-testid="camera-device-builtin"]')
      ?.getAttribute("aria-pressed"),
  ).toBe("true");
  expect(
    document
      .querySelector('[data-testid="camera-device-external"]')
      ?.getAttribute("aria-label"),
  ).toContain("Camera 2");
  expect(
    document.querySelector('[data-testid="camera-device-continuity"]'),
  ).not.toBeNull();
  expect(
    document.querySelector('[data-testid="camera-device-audio"]'),
  ).toBeNull();

  await click("camera-device-builtin");
  expect(getUserMedia).toHaveBeenCalledOnce();
  await click("camera-device-continuity");
  await vi.waitFor(() => expect(getUserMedia).toHaveBeenCalledTimes(2));
  expect(getUserMedia.mock.calls[1][0].video).toMatchObject({
    deviceId: { exact: "phone" },
  });

  const video = document.querySelector("video")!;
  await act(async () => video.dispatchEvent(new Event("loadeddata")));
  expect(
    document.querySelector('[data-testid="camera-switch"]'),
  ).not.toBeNull();
  await click("camera-switch");
  await vi.waitFor(() => expect(getUserMedia).toHaveBeenCalledTimes(3));
  expect(getUserMedia.mock.calls[2][0].video).toMatchObject({
    deviceId: { exact: "usb" },
  });
});

it("tries another local camera when the preferred built-in device fails", async () => {
  enumerateDevices.mockResolvedValue([
    cameraDevice("phone", "iPhone Continuity Camera"),
    cameraDevice("builtin", "Integrated Camera"),
    cameraDevice("usb", "USB Camera"),
  ]);
  getUserMedia.mockImplementation((constraints: MediaStreamConstraints) => {
    const video = constraints.video as MediaTrackConstraints;
    const id = (video.deviceId as ConstrainDOMStringParameters | undefined)
      ?.exact;
    if (id === "builtin")
      return Promise.reject(new DOMException("busy", "NotReadableError"));
    return Promise.resolve(stream(String(id ?? "automatic")));
  });

  await render();
  await vi.waitFor(() => expect(getUserMedia).toHaveBeenCalledTimes(2));

  expect(getUserMedia.mock.calls[0][0].video).toMatchObject({
    deviceId: { exact: "builtin" },
  });
  expect(getUserMedia.mock.calls[1][0].video).toMatchObject({
    deviceId: { exact: "usb" },
  });
  expect(
    getUserMedia.mock.calls.some(([options]) =>
      JSON.stringify(options.video).includes("phone"),
    ),
  ).toBe(false);
  expect(document.querySelector('[role="alert"]')).toBeNull();
});

it("waits for explicit retry after its active track ends", async () => {
  enumerateDevices.mockResolvedValue([
    cameraDevice("builtin", "Built-in Camera"),
    cameraDevice("phone", "iPhone Continuity Camera"),
  ]);
  getUserMedia.mockImplementation((constraints: MediaStreamConstraints) => {
    const video = constraints.video as MediaTrackConstraints;
    const id = (video.deviceId as ConstrainDOMStringParameters | undefined)
      ?.exact;
    return Promise.resolve(stream(String(id ?? "automatic")));
  });

  await render();
  await vi.waitFor(() => expect(getUserMedia).toHaveBeenCalledTimes(1));
  expect(endedListeners).toHaveLength(1);

  await act(async () => endedListeners[0]());
  expect(getUserMedia).toHaveBeenCalledTimes(1);
  const retry = Array.from(document.querySelectorAll("button")).find(
    (b) => b.textContent === "Retry",
  );
  expect(retry).toBeDefined();
  await act(async () => retry!.click());
  await vi.waitFor(() => expect(getUserMedia).toHaveBeenCalledTimes(2));

  expect(stop).toHaveBeenCalled();
  expect(getUserMedia.mock.calls[1][0].video).toMatchObject({
    deviceId: { exact: "builtin" },
  });
});

it("uses generic camera constraints when enumeration is unavailable", async () => {
  enumerateDevices.mockRejectedValue(new Error("device list unavailable"));

  await render();
  await vi.waitFor(() => expect(getUserMedia).toHaveBeenCalledOnce());

  expect(getUserMedia.mock.calls[0][0].video).toMatchObject({
    facingMode: "user",
  });
  await vi.waitFor(() => expect(enumerateDevices).toHaveBeenCalledTimes(2));
  expect(document.querySelector('[role="alert"]')).toBeNull();
});

it("keeps Continuity Camera out of automatic fallback and retries after a local failure", async () => {
  enumerateDevices.mockResolvedValue([
    cameraDevice("phone", "iPhone Continuity Camera"),
    cameraDevice("builtin", "Internal Camera"),
  ]);
  getUserMedia
    .mockRejectedValueOnce(new DOMException("busy", "NotReadableError"))
    .mockResolvedValue(stream("builtin"));

  await render();
  await vi.waitFor(() =>
    expect(document.querySelector('[role="alert"]')?.textContent).toContain(
      "camera",
    ),
  );
  expect(getUserMedia).toHaveBeenCalledOnce();
  expect(getUserMedia.mock.calls[0][0].video).toMatchObject({
    deviceId: { exact: "builtin" },
  });

  const retry = Array.from(
    document.querySelectorAll<HTMLButtonElement>('[role="dialog"] button'),
  ).find((button) => button.textContent?.includes("Retry"));
  expect(retry).toBeDefined();
  await act(async () => retry!.click());
  await vi.waitFor(() => expect(getUserMedia).toHaveBeenCalledTimes(2));

  expect(getUserMedia.mock.calls[1][0].video).toMatchObject({
    deviceId: { exact: "builtin" },
  });
  expect(document.querySelector('[role="alert"]')).toBeNull();
});

it("stops before trying another device when enumeration resolves after cancellation", async () => {
  let resolveDevices!: (devices: MediaDeviceInfo[]) => void;
  enumerateDevices.mockReturnValue(
    new Promise<MediaDeviceInfo[]>((resolve) => {
      resolveDevices = resolve;
    }),
  );

  await render();
  await act(async () => root.render(null));
  await act(async () =>
    resolveDevices([cameraDevice("builtin", "Built-in Camera")]),
  );

  expect(getUserMedia).not.toHaveBeenCalled();
});

it("ignores a late camera-ended event after the dialog closes", async () => {
  await render();
  await vi.waitFor(() => expect(getUserMedia).toHaveBeenCalledOnce());
  expect(endedListeners).toHaveLength(1);

  await act(async () => root.render(null));
  await act(async () => endedListeners[0]());

  expect(getUserMedia).toHaveBeenCalledOnce();
});

it("ignores device labels that arrive after the dialog closes", async () => {
  let resolveLabels!: (devices: MediaDeviceInfo[]) => void;
  enumerateDevices
    .mockResolvedValueOnce([cameraDevice("builtin", "")])
    .mockReturnValueOnce(
      new Promise<MediaDeviceInfo[]>((resolve) => {
        resolveLabels = resolve;
      }),
    );

  await render();
  await vi.waitFor(() => expect(enumerateDevices).toHaveBeenCalledTimes(2));
  await act(async () => root.render(null));
  await act(async () =>
    resolveLabels([cameraDevice("builtin", "Built-in Camera")]),
  );

  expect(
    document.querySelector('[data-testid="camera-device-builtin"]'),
  ).toBeNull();
});

it("does not acquire the next device after cancellation during a camera request", async () => {
  enumerateDevices.mockResolvedValue([
    cameraDevice("builtin", "Built-in Camera"),
    cameraDevice("usb", "USB Camera"),
  ]);
  let rejectCamera!: (error: Error) => void;
  getUserMedia.mockReturnValue(
    new Promise<MediaStream>((_, reject) => {
      rejectCamera = reject;
    }),
  );

  await render();
  await vi.waitFor(() => expect(getUserMedia).toHaveBeenCalledOnce());
  await act(async () => root.render(null));
  await act(async () =>
    rejectCamera(new DOMException("busy", "NotReadableError")),
  );

  expect(getUserMedia).toHaveBeenCalledOnce();
});

it("discards a late encoded photo after the dialog closes", async () => {
  let encode!: BlobCallback;
  vi.mocked(HTMLCanvasElement.prototype.toBlob).mockImplementation(
    (callback) => {
      encode = callback;
    },
  );
  await render();
  const video = document.querySelector("video")!;
  Object.defineProperties(video, {
    videoWidth: { value: 640 },
    videoHeight: { value: 480 },
  });
  await act(async () => video.dispatchEvent(new Event("loadeddata")));
  await click("camera-shutter");
  await act(async () => root.render(null));
  await act(async () => encode(new Blob(["late"], { type: "image/jpeg" })));
  expect(confirm).not.toHaveBeenCalled();
  expect(stop).toHaveBeenCalledOnce();
  expect(document.querySelector('[data-testid="camera-photo"]')).toBeNull();
});

it.each(["Labali Desk View Camera", "iPhone Desk View Camera", "桌上视角相机"])(
  "distinguishes %s from the standard and built-in cameras without shortening names",
  async (label) => {
    const longName = "Labali Camera with a very long custom device name";
    enumerateDevices.mockResolvedValue([
      cameraDevice("builtin", "FaceTime HD Camera"),
      cameraDevice("desk", label),
      cameraDevice("normal", longName),
    ]);
    getUserMedia
      .mockResolvedValueOnce(stream("builtin"))
      .mockResolvedValueOnce(stream("desk"));
    await render();
    const icons = new Set<string | null>();
    for (const [kind, name, hint] of [
      ["builtin", "FaceTime HD Camera", "Built-in"],
      ["desk", label, "Show your desk from above"],
      ["external", longName, "Standard camera view"],
    ]) {
      const button = document.querySelector<HTMLButtonElement>(
        `[data-testid="camera-device-${kind}"]`,
      )!;
      expect(button.textContent).toBe("");
      expect(button.getAttribute("aria-label")).toBe(name);
      expect(
        document.getElementById(button.getAttribute("aria-describedby")!)
          ?.textContent,
      ).toContain(hint);
      expect(button.nextElementSibling?.textContent).toContain(name);
      icons.add(button.querySelector("svg")!.getAttribute("class"));
    }
    expect(icons.size).toBe(3);
    await click("camera-device-desk");
    expect(getUserMedia).toHaveBeenLastCalledWith(
      expect.objectContaining({
        audio: false,
        video: expect.objectContaining({ deviceId: { exact: "desk" } }),
      }),
    );
    expect(
      document
        .querySelector('[data-testid="camera-device-desk"]')
        ?.getAttribute("aria-pressed"),
    ).toBe("true");
  },
);

it("omits the video switch for photo-only messages", async () => {
  await act(async () =>
    root.render(
      createElement(CameraCaptureDialog, {
        allowVideo: false,
        onCancel: vi.fn(),
        onConfirm: confirm,
        onPickImage: vi.fn(),
      }),
    ),
  );
  expect(
    document.querySelector('[data-testid="camera-mode-video"]'),
  ).toBeNull();
  expect(getUserMedia.mock.calls[0][0].audio).toBe(false);
});

it("requests sound only on Record, and keeps photo capture available after denial", async () => {
  vi.stubGlobal(
    "MediaRecorder",
    class {
      static isTypeSupported() {
        return true;
      }
    },
  );
  await render();
  await click("camera-mode-video");
  expect(
    getUserMedia.mock.calls[getUserMedia.mock.calls.length - 1][0],
  ).toMatchObject({
    audio: false,
    video: {
      width: { ideal: 1280 },
      height: { ideal: 720 },
      frameRate: { ideal: 30, max: 30 },
    },
  });
  await act(async () =>
    document.querySelector("video")!.dispatchEvent(new Event("loadeddata")),
  );
  getUserMedia.mockRejectedValueOnce(
    new DOMException("denied", "NotAllowedError"),
  );
  await click("camera-record");
  expect(getUserMedia).toHaveBeenLastCalledWith({ audio: true });
  expect(document.querySelector('[role="alert"]')?.textContent).toContain(
    "microphone",
  );
  await click("camera-mode-photo");
  expect(
    document.querySelector('[data-testid="camera-shutter"]'),
  ).not.toBeNull();
  expect(confirm).not.toHaveBeenCalled();
});

async function readyVideo() {
  vi.stubGlobal("MediaRecorder", { isTypeSupported: () => true });
  await render();
  await click("camera-mode-video");
  await click("camera-mode-video");
  await act(async () => {
    document.querySelector("video")!.dispatchEvent(new Event("loadeddata"));
  });
}

it("counts recording time and waits for confirmation after stopping a clip", async () => {
  const file = new File(["clip"], "clip.mp4", { type: "video/mp4" });
  vi.spyOn(recording, "recordCameraClip").mockImplementationOnce(
    (_track, _signal, started) =>
      new Promise<File>((resolve) => started(() => resolve(file))),
  );
  await readyVideo();
  vi.useFakeTimers();
  try {
    await click("camera-record");
    act(() => vi.advanceTimersByTime(2000));
    expect(
      document.querySelector('[data-testid="camera-timer"]')?.textContent,
    ).toContain("00:02");
    await click("camera-stop");
    expect(document.querySelector('[data-testid="camera-timer"]')).toBeNull();
    expect(
      document.querySelector('[data-testid="camera-playback"]'),
    ).not.toBeNull();
    expect(confirm).not.toHaveBeenCalled();
    expect(document.body.textContent).toContain("Review your video");
    await click("camera-use-video");
    expect(confirm).not.toHaveBeenCalled();
    await act(async () =>
      document
        .querySelector('[data-testid="camera-playback"]')!
        .dispatchEvent(new Event("loadeddata")),
    );
    await click("camera-use-video");
    expect(confirm.mock.calls[0][0]).toBe(file);
  } finally {
    vi.useRealTimers();
  }
});

it("blocks review for empty recordings and reports failed playback", async () => {
  vi.spyOn(recording, "recordCameraClip")
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce(
      new File(["broken"], "bad.mp4", { type: "video/mp4" }),
    );
  await readyVideo();
  await click("camera-record");
  expect(document.querySelector('[role="alert"]')).not.toBeNull();
  expect(document.querySelector('[data-testid="camera-playback"]')).toBeNull();
  await act(async () => root.render(null));
  await readyVideo();
  await click("camera-record");
  act(() => {
    document
      .querySelector('[data-testid="camera-playback"]')!
      .dispatchEvent(new Event("error"));
  });
  expect(document.querySelector('[role="alert"]')).not.toBeNull();
  expect(confirm).not.toHaveBeenCalled();
});

it.each(["success", "error"])(
  "ignores late recorder %s after closing the camera",
  async (outcome) => {
    let settle!: () => void;
    const record = vi
      .spyOn(recording, "recordCameraClip")
      .mockImplementationOnce(
        () =>
          new Promise<File>((resolve, reject) => {
            settle = () =>
              outcome === "success"
                ? resolve(new File(["late"], "late.mp4"))
                : reject(new Error("closed"));
          }),
      );
    await readyVideo();
    await click("camera-record");
    await act(async () => root.render(null));
    expect(record.mock.calls[0][1].aborted).toBe(true);
    await act(async () => settle());
    expect(confirm).not.toHaveBeenCalled();
    expect(
      document.querySelector('[data-testid="camera-playback"]'),
    ).toBeNull();
  },
);

it("cancels the three second shutter and waits the full ten seconds on retry", async () => {
  await render();
  const video = document.querySelector("video")!;
  Object.defineProperties(video, {
    videoWidth: { value: 1280 },
    videoHeight: { value: 720 },
  });
  await act(async () => video.dispatchEvent(new Event("loadeddata")));
  vi.useFakeTimers();
  try {
    await click("camera-delay");
    await click("camera-shutter");
    await act(async () => vi.advanceTimersByTime(2000));
    await click("camera-countdown");
    expect(document.activeElement?.getAttribute("data-testid")).toBe(
      "camera-shutter",
    );
    await click("camera-delay");
    await click("camera-shutter");
    await act(async () => vi.advanceTimersByTime(9800));
    expect(stop).not.toHaveBeenCalled();
    await act(async () => vi.advanceTimersByTime(200));
    expect(stop).toHaveBeenCalledOnce();
    expect(confirm).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});

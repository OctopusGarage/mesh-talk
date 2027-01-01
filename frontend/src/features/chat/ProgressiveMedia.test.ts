// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi, afterEach } from "vitest";
import { notifySyncInvalidation } from "@/lib/syncInvalidation";
import { ProgressiveMedia } from "./ProgressiveMedia";
const mocks = vi.hoisted(() => ({
  openVideoReader: vi.fn(),
  fileStatuses: vi.fn(),
  segmented: vi.fn<typeof import("./mediaSourceVideo").mediaSourceVideo>(
    () => ({
      url: "blob:segmented-reader",
      advance: vi.fn(),
      notifyProgress: vi.fn(),
      close: vi.fn(),
    }),
  ),
  readVideoRange: vi.fn(),
  activateVideoReader: vi.fn(async () => {}),
  closeVideoReader: vi.fn(async () => {}),
  earlyThumbnail: vi.fn(),
  current: vi.fn(() => true),
  epoch: 0,
}));
vi.mock("./mediaSourceVideo", () => ({
  mediaSourceVideo: mocks.segmented,
}));
vi.mock("@/lib/api", () => ({ chat: mocks }));
vi.mock("@/store/chat", () => ({
  captureChatOwnership: () => ({ owner: "alice", current: mocks.current }),
}));
vi.mock("@/store/ownership", () => ({
  captureRuntimeOwner: () => {
    const epoch = mocks.epoch;
    return { current: () => epoch === mocks.epoch };
  },
}));
vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (s: string) => "meshvideo://localhost/" + s,
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (k: string) => k }),
}));
afterEach(() => {
  vi.useRealTimers();
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});
async function mount(
  video: boolean,
  onPlaying?: (playing: boolean) => void,
  videoMime?: string,
  videoSize = 1000,
) {
  const host = document.createElement("div");
  const root = createRoot(host);
  await act(async () =>
    root.render(
      createElement(
        ProgressiveMedia,
        { fileConv: "file", video, videoSize, videoMime, onPlaying },
        "download",
      ),
    ),
  );
  return { host, close: () => act(async () => root.unmount()) };
}
it("releases video readers and restores download on codec failure", async () => {
  mocks.openVideoReader.mockResolvedValue("token");
  const { host, close } = await mount(true);
  const video = host.querySelector("video")!;
  expect(video.src).toContain("token");
  expect(video.preload).toBe("metadata");
  await act(async () => video.dispatchEvent(new Event("error")));
  expect(host.textContent).toContain("download");
  mocks.openVideoReader.mockResolvedValueOnce("second");
  await act(async () => host.querySelector("button")!.click());
  expect(host.querySelector("video")?.src).toContain("second");
  await close();
  expect(mocks.closeVideoReader).toHaveBeenCalledWith("token");
  expect(mocks.closeVideoReader).toHaveBeenCalledWith("second");
});
it("restores a playing video's last position on retry without autoplay or reusing its reader", async () => {
  mocks.openVideoReader
    .mockResolvedValueOnce("first")
    .mockResolvedValueOnce("retry");
  const { host, close } = await mount(true);
  const first = host.querySelector("video")!;
  await act(async () => first.dispatchEvent(new Event("play")));
  first.currentTime = 72.25;
  await act(async () => first.dispatchEvent(new Event("timeupdate")));
  // A failed decoder can drop its position before reporting the error.
  first.currentTime = 0;
  await act(async () => first.dispatchEvent(new Event("error")));
  expect(mocks.closeVideoReader).toHaveBeenCalledExactlyOnceWith("first");
  await act(async () => host.querySelector("button")!.click());
  const retry = host.querySelector("video")!;
  expect(retry.src).toContain("retry");
  Object.defineProperty(retry, "duration", { value: 180 });
  await act(async () => retry.dispatchEvent(new Event("loadedmetadata")));
  expect(retry.currentTime).toBe(72.25);
  expect(retry.paused).toBe(true);
  expect(mocks.activateVideoReader).toHaveBeenCalledExactlyOnceWith("first");
  await close();
  expect(mocks.closeVideoReader).toHaveBeenLastCalledWith("retry");
});

it.each(["ended", "rewound", "shorter", "new session"])(
  "discards an invalid resume point on retry (%s)",
  async (scenario) => {
    mocks.openVideoReader
      .mockResolvedValueOnce("old")
      .mockResolvedValueOnce("fresh");
    const { host, close } = await mount(true);
    const first = host.querySelector("video")!;
    await act(async () => first.dispatchEvent(new Event("play")));
    first.currentTime = 25;
    await act(async () => first.dispatchEvent(new Event("timeupdate")));
    if (scenario === "ended") {
      await act(async () => first.dispatchEvent(new Event("ended")));
    }
    if (scenario === "rewound") {
      first.currentTime = 0;
      await act(async () => first.dispatchEvent(new Event("seeked")));
    }
    await act(async () => first.dispatchEvent(new Event("error")));
    if (scenario === "new session") mocks.epoch++;
    await act(async () => host.querySelector("button")!.click());
    const retry = host.querySelector("video")!;
    Object.defineProperty(retry, "duration", {
      value: scenario === "shorter" ? 20 : 100,
    });
    await act(async () => retry.dispatchEvent(new Event("loadedmetadata")));
    expect(retry.currentTime).toBe(0.04);
    await close();
  },
);

it("retires a late capability after withdrawal", async () => {
  let finish!: (value: string) => void;
  mocks.openVideoReader.mockReturnValue(
    new Promise<string>((resolve) => {
      finish = resolve;
    }),
  );
  const { host, close } = await mount(true);
  await close();
  await act(async () => finish("late"));
  expect(host.querySelector("video")).toBeNull();
  expect(mocks.closeVideoReader).toHaveBeenCalledExactlyOnceWith("late");
});
it("revokes the thumbnail without publishing stale owners or requiring peer support", async () => {
  const revoke = vi.fn();
  vi.stubGlobal("URL", {
    createObjectURL: () => "blob:thumb",
    revokeObjectURL: revoke,
  });
  mocks.earlyThumbnail.mockResolvedValue(new ArrayBuffer(12));
  const preview = await mount(false);
  expect(preview.host.querySelector("img")?.src).toBe("blob:thumb");
  await preview.close();
  expect(revoke).toHaveBeenCalledWith("blob:thumb");
  mocks.current.mockReturnValueOnce(false);
  const stale = await mount(false);
  expect(stale.host.textContent).toBe("download");
  await stale.close();
  mocks.earlyThumbnail.mockRejectedValueOnce(new Error("old peer"));
  const old = await mount(false);
  expect(old.host.textContent).toBe("download");
  await old.close();
});

it("opens only visible clips, keeps playing offscreen and releases after pause", async () => {
  let notify!: (visible: boolean) => void;
  const disconnect = vi.fn();
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      constructor(callback: (entries: { isIntersecting: boolean }[]) => void) {
        notify = (visible) => callback([{ isIntersecting: visible }]);
      }
      observe = vi.fn();
      disconnect = disconnect;
    },
  );
  mocks.openVideoReader.mockResolvedValueOnce("visible");
  const playing = vi.fn();
  const { host, close } = await mount(true, playing);
  expect(mocks.openVideoReader).not.toHaveBeenCalled();
  await act(async () => notify(true));
  const clip = host.querySelector("video")!;
  Object.defineProperty(clip, "duration", { value: 0.04 });
  await act(async () => {
    clip.dispatchEvent(new Event("loadedmetadata"));
  });
  expect(clip.currentTime).toBe(0.02);
  clip.currentTime = 0.03;
  await act(async () => {
    clip.dispatchEvent(new Event("loadedmetadata"));
  });
  expect(clip.currentTime).toBe(0.03);
  await act(async () => {
    clip.dispatchEvent(new Event("play"));
  });
  expect(playing).toHaveBeenLastCalledWith(true);
  expect(mocks.activateVideoReader).toHaveBeenCalledExactlyOnceWith("visible");
  await act(async () => notify(false));
  expect(host.querySelector("video")).toBe(clip);
  expect(mocks.closeVideoReader).not.toHaveBeenCalled();
  await act(async () => {
    clip.dispatchEvent(new Event("pause"));
  });
  expect(playing).toHaveBeenLastCalledWith(false);
  expect(mocks.closeVideoReader).toHaveBeenCalledExactlyOnceWith("visible");
  expect(host.textContent).toContain("download");
  mocks.openVideoReader.mockResolvedValueOnce("back");
  await act(async () => notify(true));
  const back = host.querySelector("video")!;
  Object.defineProperty(back, "duration", { value: 0.04 });
  await act(async () => back.dispatchEvent(new Event("loadedmetadata")));
  expect(back.currentTime).toBe(0.03);
  expect(mocks.activateVideoReader).toHaveBeenCalledTimes(1);
  await close();
  expect(disconnect).toHaveBeenCalledOnce();
});

it("releases an unavailable video reader after activation fails", async () => {
  mocks.openVideoReader.mockResolvedValueOnce("revoked");
  mocks.activateVideoReader.mockRejectedValueOnce(new Error("revoked"));
  const { host, close } = await mount(true);
  await act(async () => {
    host.querySelector("video")!.dispatchEvent(new Event("play"));
  });
  expect(host.textContent).toContain("download");
  expect(mocks.closeVideoReader).toHaveBeenCalledExactlyOnceWith("revoked");
  await close();
});

it("revokes unreadable thumbnails and restores the file controls", async () => {
  const revoke = vi.fn();
  vi.stubGlobal("URL", {
    createObjectURL: () => "blob:bad",
    revokeObjectURL: revoke,
  });
  mocks.earlyThumbnail.mockResolvedValueOnce(new ArrayBuffer(2));
  const playing = vi.fn();
  const { host, close } = await mount(false, playing);
  await act(async () => {
    host.querySelector("img")!.dispatchEvent(new Event("error"));
  });
  expect(host.textContent).toContain("download");
  expect(playing).toHaveBeenCalledWith(false);
  expect(revoke).toHaveBeenCalledExactlyOnceWith("blob:bad");
  await close();
});

it("ignores reader failures after the file has left the conversation", async () => {
  let rejectReader!: (reason: Error) => void;
  mocks.openVideoReader.mockReturnValueOnce(
    new Promise<string>((_, reject) => {
      rejectReader = reject;
    }),
  );
  const { host, close } = await mount(true);
  await close();
  await act(async () => rejectReader(new Error("owner withdrawn")));
  expect(host.childElementCount).toBe(0);
  expect(mocks.activateVideoReader).not.toHaveBeenCalled();
  expect(mocks.closeVideoReader).not.toHaveBeenCalled();
});

it("ignores a late activation failure after retry replaced the reader", async () => {
  let rejectActivation!: (reason: Error) => void;
  const pending = new Promise<void>((_, reject) => {
    rejectActivation = reject;
  });
  mocks.openVideoReader
    .mockResolvedValueOnce("old")
    .mockResolvedValueOnce("new");
  mocks.activateVideoReader.mockReturnValueOnce(pending);
  const { host, close } = await mount(true);
  const first = host.querySelector("video")!;
  await act(async () => first.dispatchEvent(new Event("play")));
  await act(async () => first.dispatchEvent(new Event("error")));
  await act(async () => host.querySelector("button")!.click());
  await act(async () => rejectActivation(new Error("released")));
  expect(host.querySelector("video")?.src).toContain("new");
  expect(mocks.closeVideoReader).toHaveBeenCalledExactlyOnceWith("old");
  await close();
});

it("coalesces route recovery during a failed read and displays the retry", async () => {
  vi.useFakeTimers();
  vi.stubGlobal("URL", {
    createObjectURL: () => "blob:recovered",
    revokeObjectURL: vi.fn(),
  });
  let reject!: (error: Error) => void;
  mocks.earlyThumbnail
    .mockReturnValueOnce(
      new Promise((_, fail) => {
        reject = fail;
      }),
    )
    .mockResolvedValueOnce(new ArrayBuffer(8));
  const view = await mount(false);
  const roster = () =>
    notifySyncInvalidation({ kind: "roster", owner: "alice" });
  roster();
  roster();
  await act(async () => reject(new Error("no route")));
  roster();
  await act(async () => vi.advanceTimersByTimeAsync(249).then(() => {}));
  expect(mocks.earlyThumbnail).toHaveBeenCalledTimes(1);
  await act(async () => vi.advanceTimersByTimeAsync(1).then(() => {}));
  expect(view.host.querySelector("img")?.src).toBe("blob:recovered");
  roster();
  expect(vi.getTimerCount()).toBe(0);
  await view.close();
});

it("ignores unrelated owners, bounds recovery and cancels pending work", async () => {
  vi.useFakeTimers();
  mocks.earlyThumbnail.mockRejectedValue(new Error("unsupported"));
  const view = await mount(false);
  notifySyncInvalidation({ kind: "roster", owner: "bob" });
  notifySyncInvalidation({ kind: "files", owner: "alice" });
  await vi.advanceTimersByTimeAsync(1000);
  expect(mocks.earlyThumbnail).toHaveBeenCalledTimes(1);
  for (let i = 0; i < 5; i++) {
    window.dispatchEvent(new Event("online"));
    await vi.advanceTimersByTimeAsync(1000);
  }
  expect(mocks.earlyThumbnail).toHaveBeenCalledTimes(3);
  await view.close();
  const next = await mount(false);
  window.dispatchEvent(new Event("online"));
  await next.close();
  await vi.advanceTimersByTimeAsync(1000);
  expect(mocks.earlyThumbnail).toHaveBeenCalledTimes(4);
});

it("keeps disposed IPC charged and skips withdrawn queued thumbnails", async () => {
  const finish: (() => void)[] = [];
  mocks.earlyThumbnail.mockImplementation(
    () =>
      new Promise((_, fail) => finish.push(() => fail(new Error("offline")))),
  );
  const views = [];
  for (let i = 0; i < 5; i++) views.push(await mount(false));
  expect(finish).toHaveLength(3);
  await views[0].close();
  await views[3].close();
  expect(finish).toHaveLength(3);
  await act(async () => finish[0]());
  expect(finish).toHaveLength(4);
  for (const i of [1, 2, 4]) await views[i].close();
  await act(async () => {
    finish.slice(1).forEach((done) => done());
  });
  expect(finish).toHaveLength(4);
});

it("recovers on the first partial chunk without polling on subsequent renders", async () => {
  vi.useFakeTimers();
  mocks.earlyThumbnail.mockRejectedValue(new Error("offline"));
  const root = createRoot(document.createElement("div"));
  const render = (receiving: boolean) =>
    act(async () => {
      root.render(
        createElement(ProgressiveMedia, {
          fileConv: "picture",
          video: false,
          inlineThumbnail: { request: true, receiving, onDisplay: vi.fn() },
        }),
      );
    });
  await render(false);
  await render(true);
  await vi.advanceTimersByTimeAsync(250);
  await render(true);
  await vi.advanceTimersByTimeAsync(5000);
  expect(mocks.earlyThumbnail).toHaveBeenCalledTimes(2);
  await act(async () => root.unmount());
});
it("recovers the playhead on a matching route change without autoplay and caps retries", async () => {
  mocks.openVideoReader
    .mockResolvedValueOnce("first")
    .mockRejectedValueOnce(new Error("still offline"))
    .mockResolvedValueOnce("fresh");
  const { host, close } = await mount(true);
  const first = host.querySelector("video")!;
  await act(async () => first.dispatchEvent(new Event("play")));
  first.currentTime = 43;
  Object.defineProperty(first, "error", { value: { code: 2 } });
  await act(async () => first.dispatchEvent(new Event("error")));
  const roster = (owner: string) =>
    notifySyncInvalidation({ kind: "roster", owner });
  await act(async () => roster("bob"));
  expect(mocks.openVideoReader).toHaveBeenCalledTimes(1);
  await act(async () => {
    roster("alice");
    roster("alice");
  });
  expect(mocks.openVideoReader).toHaveBeenCalledTimes(2);
  await act(async () => window.dispatchEvent(new Event("online")));
  const restored = host.querySelector("video")!;
  Object.defineProperty(restored, "duration", { value: 100 });
  await act(async () => restored.dispatchEvent(new Event("loadedmetadata")));
  expect(restored.currentTime).toBe(43);
  expect(restored.paused).toBe(true);
  expect(mocks.activateVideoReader).toHaveBeenCalledExactlyOnceWith("first");
  Object.defineProperty(restored, "error", { value: { code: 2 } });
  await act(async () => restored.dispatchEvent(new Event("error")));
  await act(async () => window.dispatchEvent(new Event("online")));
  expect(mocks.openVideoReader).toHaveBeenCalledTimes(3);
  expect(host.textContent).toContain("download");
  await close();
});

it("leaves codec errors, stale sessions and withdrawn videos on manual fallback", async () => {
  mocks.openVideoReader.mockResolvedValueOnce("bad-codec");
  const { host, close } = await mount(true);
  const first = host.querySelector("video")!;
  Object.defineProperty(first, "error", { value: { code: 3 } });
  await act(async () => first.dispatchEvent(new Event("error")));
  await act(async () => window.dispatchEvent(new Event("online")));
  expect(mocks.openVideoReader).toHaveBeenCalledTimes(1);
  mocks.openVideoReader.mockRejectedValueOnce(new Error("missing"));
  await act(async () => host.querySelector("button")!.click());
  mocks.current.mockReturnValue(false);
  await act(async () => window.dispatchEvent(new Event("online")));
  mocks.current.mockReturnValue(true);
  await close();
  window.dispatchEvent(new Event("online"));
  expect(mocks.openVideoReader).toHaveBeenCalledTimes(2);
});

it("wakes a failed visible reader on the first chunk and never polls for more", async () => {
  vi.useFakeTimers();
  const host = document.createElement("div");
  const root = createRoot(host);
  mocks.openVideoReader
    .mockRejectedValueOnce(new Error("offline"))
    .mockResolvedValueOnce("receiving");
  const render = (receivingVideo: boolean) =>
    act(async () => {
      root.render(
        createElement(ProgressiveMedia, {
          fileConv: "movie",
          video: true,
          receivedChunks: receivingVideo ? 1 : 0,
        }),
      );
    });
  await render(false);
  expect(host.querySelector("video")).toBeNull();
  await render(true);
  expect(host.querySelector("video")?.src).toContain("receiving");
  await render(true);
  await act(async () => window.dispatchEvent(new Event("online")));
  await vi.advanceTimersByTimeAsync(10000);
  expect(mocks.openVideoReader).toHaveBeenCalledTimes(2);
  expect(mocks.activateVideoReader).not.toHaveBeenCalled();
  await act(async () => root.unmount());
  expect(mocks.closeVideoReader).toHaveBeenCalledExactlyOnceWith("receiving");
  expect(vi.getTimerCount()).toBe(0);
});

it("waits for a decoded Linux frame before resuming and never seeks for the initial poster", async () => {
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  vi.stubGlobal("navigator", {
    userAgent: "Mozilla/5.0 (X11; Linux aarch64) AppleWebKit/605.1.15",
  });
  vi.stubGlobal("MediaSource", class {});
  mocks.openVideoReader
    .mockResolvedValueOnce("linux")
    .mockResolvedValueOnce("retry");
  const { host, close } = await mount(true);
  try {
    const initial = host.querySelector("video")!;
    expect(initial.src).toBe("blob:segmented-reader");
    Object.defineProperty(initial, "duration", { value: 110 });
    await act(async () => initial.dispatchEvent(new Event("loadedmetadata")));
    expect(initial.currentTime).toBe(0);
    await act(async () => initial.dispatchEvent(new Event("loadeddata")));
    expect(initial.currentTime).toBe(0);
    await act(async () => initial.dispatchEvent(new Event("play")));
    initial.currentTime = 83;
    await act(async () => initial.dispatchEvent(new Event("error")));
    await act(async () => host.querySelector("button")!.click());
    const retry = host.querySelector("video")!;
    Object.defineProperty(retry, "duration", { value: 110 });
    await act(async () => retry.dispatchEvent(new Event("loadedmetadata")));
    expect(retry.currentTime).toBe(0);
    await act(async () => retry.dispatchEvent(new Event("loadeddata")));
    expect(retry.currentTime).toBe(83);
    expect(retry.paused).toBe(true);
  } finally {
    await close();
  }
});

async function macPlayback(mac = true) {
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  vi.stubGlobal("navigator", { userAgent: mac ? "Macintosh" : "Windows NT" });
  mocks.openVideoReader.mockResolvedValueOnce("mac-reader");
  const host = document.createElement("div");
  const root = createRoot(host);
  const progress = (receivedChunks: number, available = false) =>
    act(async () => {
      root.render(
        createElement(ProgressiveMedia, {
          fileConv: "movie",
          video: true,
          receivedChunks,
          available,
        }),
      );
    });
  await progress(64);
  const clip = host.querySelector("video")!;
  const playback = { paused: false, totalVideoFrames: 68 };
  Object.defineProperty(clip, "paused", { get: () => playback.paused });
  const play = vi.fn(async () => {});
  clip.play = play;
  clip.load = vi.fn();
  clip.playbackRate = 1.25;
  Object.assign(clip, { getVideoPlaybackQuality: () => playback });
  const event = (type: string, seconds: number) =>
    act(async () => {
      clip.currentTime = seconds;
      clip.dispatchEvent(new Event(type));
    });
  await event("play", 1);
  await event("seeking", 83);
  await event("seeked", 83);
  return {
    clip,
    playback,
    progress,
    event,
    play,
    host,
    close: () => act(async () => root.unmount()),
  };
}

it.each(["chunks", "export"])(
  "recovers a frozen Mac picture on %s without following the drifting clock",
  async (signal) => {
    const { clip, progress, event, close } = await macPlayback();
    await event("timeupdate", 86);
    expect(clip.load).not.toHaveBeenCalled();
    await progress(signal === "chunks" ? 65 : 0, signal === "export");
    expect(clip.load).toHaveBeenCalledTimes(1);
    expect(clip.currentTime).toBe(83);
    expect(clip.playbackRate).toBe(1.25);
    expect(clip.play).toHaveBeenCalledTimes(1);
    expect(mocks.openVideoReader).toHaveBeenCalledTimes(1);
    expect(mocks.closeVideoReader).not.toHaveBeenCalled();
    await close();
  },
);

it.each(["paused", "new seek", "frames", "owner", "runtime", "windows"])(
  "leaves stalled recovery inactive for %s",
  async (reason) => {
    const { clip, playback, progress, event, close } = await macPlayback(
      reason !== "windows",
    );
    try {
      await event("timeupdate", 86);
      if (reason === "paused") playback.paused = true;
      if (reason === "frames") playback.totalVideoFrames++;
      if (reason === "owner") mocks.current.mockReturnValue(false);
      if (reason === "runtime") mocks.epoch++;
      if (reason === "new seek") {
        await event("seeking", 96);
        await event("seeked", 96);
      }
      await progress(70);
      await event("timeupdate", reason === "new seek" ? 96.5 : 93);
      expect(clip.load).not.toHaveBeenCalled();
      expect(clip.play).not.toHaveBeenCalled();
    } finally {
      mocks.current.mockReturnValue(true);
      await close();
    }
  },
);

it("holds the clock before a frozen seek can falsely end the clip and wakes on progress alone", async () => {
  const { clip, progress, event, close } = await macPlayback();
  Object.defineProperty(clip, "duration", { value: 110 });
  await event("seeking", 106);
  await event("seeked", 106);
  await event("timeupdate", 109);
  expect(clip.playbackRate).toBe(0);
  await progress(80);
  expect(clip.currentTime).toBe(106);
  expect(clip.playbackRate).toBe(1.25);
  expect(clip.play).toHaveBeenCalledTimes(1);
  await close();
});

it("stops automatic reloads at two per reader and keeps manual retry", async () => {
  const { clip, progress, event, close, host } = await macPlayback();
  for (const chunks of [71, 82, 93]) {
    await event("seeked", 83);
    await event("timeupdate", 86);
    await progress(chunks);
  }
  expect(clip.load).toHaveBeenCalledTimes(2);
  expect(host.querySelector("button")).not.toBeNull();
  expect(mocks.closeVideoReader).toHaveBeenCalledExactlyOnceWith("mac-reader");
  await close();
});

it("returns control to the user if WebKit rejects playback on reload", async () => {
  const { play, progress, event, close, host } = await macPlayback();
  play.mockRejectedValueOnce(new DOMException("denied", "NotAllowedError"));
  await event("timeupdate", 86);
  await progress(80);
  expect(host.querySelector("button")).not.toBeNull();
  await close();
});

it("corrects an empty decoder clock once after reconnection without overriding a new seek", async () => {
  const { clip, playback, progress, event, close } = await macPlayback();
  await event("timeupdate", 86);
  await progress(70);
  playback.totalVideoFrames = 0;
  await event("seeking", 83);
  await event("seeked", 83);
  await event("timeupdate", 86);
  expect(clip.currentTime).toBe(83);
  expect(clip.load).toHaveBeenCalledTimes(1);
  await event("seeking", 15);
  await event("seeked", 15);
  await event("timeupdate", 18);
  expect(clip.currentTime).toBe(18);
  await close();
});

it("leaves a slow frame counter alone during uninterrupted download", async () => {
  const { clip, progress, event, close } = await macPlayback();
  for (let i = 1; i <= 8; i++) {
    await progress(64 + i);
    await event("timeupdate", 83 + i / 2);
  }
  expect(clip.playbackRate).toBe(1.25);
  expect(clip.load).not.toHaveBeenCalled();
  await close();
});

it("preserves the target if a second outage interrupts the first frame after reload", async () => {
  const { clip, playback, progress, event, close } = await macPlayback();
  await event("timeupdate", 86);
  await progress(70);
  playback.totalVideoFrames = 0;
  await event("seeked", 83);
  await event("timeupdate", 86);
  await event("seeked", 83);
  await event("timeupdate", 86);
  expect(clip.playbackRate).toBe(0);
  expect(clip.load).toHaveBeenCalledTimes(1);
  await progress(121);
  await progress(200);
  expect(clip.load).toHaveBeenCalledTimes(1);
  await progress(0, true);
  expect(clip.currentTime).toBe(83);
  expect(clip.playbackRate).toBe(1.25);
  expect(clip.load).toHaveBeenCalledTimes(2);
  await close();
});

it.each([
  ["Macintosh", "video/webm", true, "blob:segmented-reader"],
  ["Macintosh", "video/mp4", true, "meshvideo://localhost/token"],
  ["Macintosh", "video/mp4", false, "meshvideo://localhost/token"],
  ["Macintosh", "video/webm", false, "meshvideo://localhost/token"],
  ["Windows NT", "video/webm", true, "meshvideo://localhost/token"],
])(
  "selects the native playback path for %s %s with MediaSource=%s",
  async (userAgent, mime, mse, url) => {
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    vi.stubGlobal("navigator", { userAgent });
    vi.stubGlobal("MediaSource", mse ? class {} : undefined);
    mocks.openVideoReader.mockResolvedValueOnce("token");
    const { host, close } = await mount(true, undefined, mime);
    try {
      const clip = host.querySelector("video")!;
      expect(clip.src).toBe(url);
      Object.defineProperty(clip, "duration", { value: 110 });
      await act(async () => clip.dispatchEvent(new Event("loadedmetadata")));
      expect(clip.currentTime).toBe(url.startsWith("blob:") ? 0 : 0.04);
      expect(mocks.activateVideoReader).not.toHaveBeenCalled();
    } finally {
      await close();
    }
    expect(mocks.closeVideoReader).toHaveBeenCalledExactlyOnceWith("token");
  },
);

function macMp4() {
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  vi.stubGlobal("navigator", { userAgent: "Macintosh" });
  vi.stubGlobal("MediaSource", class {});
  mocks.openVideoReader.mockResolvedValueOnce("token");
}

function boxHeader(type: string, size: number, extended = false) {
  const bytes = new Uint8Array(extended ? 16 : 8);
  const view = new DataView(bytes.buffer);
  view.setUint32(0, extended ? 1 : size);
  bytes.set(new TextEncoder().encode(type), 4);
  if (extended) view.setBigUint64(8, BigInt(size));
  return bytes;
}

it.each([
  ["tail index", boxHeader("mdat", 19_316_895), true],
  ["extended media size", boxHeader("mdat", 19_316_895, true), true],
  ["front index", boxHeader("moov", 74_271), true],
  ["extended front index", boxHeader("moov", 74_271, true), true],
  ["truncated front index", boxHeader("moov", 80, true).slice(0, 12), false],
  ["invalid index size", boxHeader("moov", 90_000_000), false],
  ["truncated header", boxHeader("mdat", 40, true).slice(0, 12), false],
  ["media extends to EOF", boxHeader("mdat", 0), false],
  ["invalid box", boxHeader("free", 4), false],
  ["padding beyond probe", boxHeader("free", 8192), true],
  ["invalid media size", boxHeader("mdat", 90_000_000), false],
] as const)(
  "selects macOS MP4 playback for %s",
  async (_, header, segmented) => {
    macMp4();
    // Top-level boxes only. The padding contains a misleading box name.
    const prefix = Uint8Array.from([
      ...boxHeader("ftyp", 16),
      ...new TextEncoder().encode("isom0000"),
      ...boxHeader("free", 16),
      ...boxHeader("moov", 8),
      ...header,
    ]);
    mocks.readVideoRange.mockResolvedValueOnce(prefix.buffer);
    const { host, close } = await mount(
      true,
      undefined,
      "video/mp4",
      19_391_206,
    );
    try {
      expect(host.querySelector("video")?.src).toBe(
        segmented ? "blob:segmented-reader" : "meshvideo://localhost/token",
      );
      expect(mocks.readVideoRange).toHaveBeenCalledExactlyOnceWith(
        "token",
        0,
        4096,
      );
      expect(mocks.activateVideoReader).not.toHaveBeenCalled();
    } finally {
      await close();
    }
  },
);

it("seeks a front-indexed macOS MP4 on the same segmented reader without a native reload", async () => {
  macMp4();
  mocks.readVideoRange.mockResolvedValueOnce(boxHeader("moov", 74_047).buffer);
  const { host, close } = await mount(true, undefined, "video/mp4", 18_177_530);
  try {
    const clip = host.querySelector("video")!;
    Object.defineProperty(clip, "duration", { value: 110 });
    Object.defineProperty(clip, "paused", { value: false });
    clip.load = vi.fn();
    clip.getVideoPlaybackQuality = vi.fn(
      () =>
        ({
          totalVideoFrames: 38,
        }) as VideoPlaybackQuality,
    );
    await act(async () => clip.dispatchEvent(new Event("play")));
    clip.currentTime = 83;
    await act(async () => clip.dispatchEvent(new Event("seeking")));
    await act(async () => clip.dispatchEvent(new Event("seeked")));
    clip.currentTime = 86;
    await act(async () => clip.dispatchEvent(new Event("timeupdate")));
    expect(clip.playbackRate).toBe(1);
    expect(clip.load).not.toHaveBeenCalled();
    expect(mocks.segmented).toHaveBeenCalledTimes(1);
    const stream = mocks.segmented.mock.results[0].value;
    expect(stream.advance).toHaveBeenCalledWith(clip, true);
    expect(mocks.openVideoReader).toHaveBeenCalledTimes(1);
    expect(mocks.closeVideoReader).not.toHaveBeenCalled();
  } finally {
    await close();
  }
  expect(mocks.segmented.mock.results[0].value.close).toHaveBeenCalledTimes(1);
  expect(mocks.closeVideoReader).toHaveBeenCalledExactlyOnceWith("token");
});

it("avoids direct macOS metadata probes when the initial MP4 read fails", async () => {
  macMp4();
  mocks.readVideoRange.mockRejectedValueOnce(Error("busy"));
  const { host, close } = await mount(true, undefined, "video/mp4", 19_391_206);
  try {
    expect(host.querySelector("video")?.src).toBe("blob:segmented-reader");
    expect(mocks.readVideoRange).toHaveBeenCalledTimes(1);
  } finally {
    await close();
  }
});

it("retires a macOS reader while the MP4 header is in flight", async () => {
  macMp4();
  let finish!: (data: number[]) => void;
  mocks.readVideoRange.mockImplementationOnce(
    () =>
      new Promise<number[]>((resolve) => {
        finish = resolve;
      }),
  );
  const { host, close } = await mount(true, undefined, "video/mp4", 19_391_206);
  expect(host.querySelector("video")).toBeNull();
  await close();
  await act(async () => finish([...boxHeader("mdat", 19_316_895)]));
  expect(mocks.closeVideoReader).toHaveBeenCalledExactlyOnceWith("token");
  expect(mocks.activateVideoReader).not.toHaveBeenCalled();
});

it("only waits for macOS playback progress while the current file can receive chunks", async () => {
  macMp4();
  const { close } = await mount(true, undefined, "video/webm");
  const progress = mocks.segmented.mock.calls[0][3];
  try {
    mocks.fileStatuses
      .mockResolvedValueOnce([{ done: 3, total: 10 }])
      .mockResolvedValueOnce([{ ready: true, done: 10, total: 10 }])
      .mockResolvedValueOnce([{ ready: false, done: 0, total: 0 }])
      .mockResolvedValueOnce([{ unavailable: true, done: 3, total: 10 }]);
    expect(await progress()).toBe(3);
    expect(await progress()).toBe(Infinity);
    expect(await progress()).toBe(Infinity);
    expect(await progress()).toBeNull();
    expect(mocks.fileStatuses).toHaveBeenLastCalledWith(["file"]);
  } finally {
    await close();
  }
  expect(await progress()).toBeNull();
  expect(mocks.fileStatuses).toHaveBeenCalledTimes(4);
});

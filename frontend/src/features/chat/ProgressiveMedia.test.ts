// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi, afterEach } from "vitest";
import { ProgressiveMedia } from "./ProgressiveMedia";
const mocks = vi.hoisted(() => ({
  openVideoReader: vi.fn(),
  activateVideoReader: vi.fn(async () => {}),
  closeVideoReader: vi.fn(async () => {}),
  earlyThumbnail: vi.fn(),
  current: vi.fn(() => true),
}));
vi.mock("@/lib/api", () => ({ chat: mocks }));
vi.mock("@/store/chat", () => ({
  captureChatOwnership: () => ({ current: mocks.current }),
}));
vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (s: string) => "meshvideo://localhost/" + s,
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (k: string) => k }),
}));
afterEach(() => {
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});
async function mount(video: boolean, onPlaying?: (playing: boolean) => void) {
  const host = document.createElement("div");
  const root = createRoot(host);
  await act(async () =>
    root.render(
      createElement(
        ProgressiveMedia,
        { fileConv: "file", video, onPlaying },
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

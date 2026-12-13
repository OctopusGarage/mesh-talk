// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi, afterEach } from "vitest";
import { ProgressiveMedia } from "./ProgressiveMedia";
const mocks = vi.hoisted(() => ({
  openVideoReader: vi.fn(),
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
async function mount(video: boolean) {
  const host = document.createElement("div");
  const root = createRoot(host);
  await act(async () =>
    root.render(
      createElement(ProgressiveMedia, { fileConv: "file", video }, "download"),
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
  expect(host.textContent).toBe("download");
  await close();
  expect(mocks.closeVideoReader).toHaveBeenCalledExactlyOnceWith("token");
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

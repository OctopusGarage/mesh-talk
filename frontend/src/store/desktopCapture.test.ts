import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { captureDesktop, nativeScreens } from "./desktopCapture";
const api = vi.hoisted(() => ({
  open: vi.fn(),
  frame: vi.fn(),
  watch: vi.fn(),
  end: vi.fn(),
}));
vi.mock("@/lib/api/calls", () => ({ desktops: api, linkedInput: api }));
const info = { token: "visit", width: 3840, height: 2160, count: 2 };
const release = vi.fn(),
  stop = vi.fn(),
  drawImage = vi.fn(),
  close = vi.fn();
const track = { stop: vi.fn() };
const canvas = {
  width: 0,
  height: 0,
  getContext: vi.fn(),
  captureStream: vi.fn(),
};
const bitmap = vi.fn();
beforeEach(() => {
  vi.useFakeTimers();
  api.watch.mockResolvedValue({ release, generation: 7 });
  api.open.mockResolvedValue(info);
  api.frame.mockResolvedValue(new Uint8Array([1]));
  canvas.getContext.mockReturnValue({ drawImage });
  canvas.captureStream.mockReturnValue({ getVideoTracks: () => [track] });
  vi.stubGlobal("document", { createElement: () => canvas });
  vi.stubGlobal("createImageBitmap", bitmap.mockResolvedValue({ close }));
});
afterEach(() => {
  vi.useRealTimers();
  vi.unstubAllGlobals();
  vi.resetAllMocks();
});
function start(controller: AbortController) {
  return captureDesktop("local", "viewer", 1, 10, controller.signal, stop);
}
it("preserves native monitor geometry while limiting frames and reporting a failed refresh", async () => {
  const c = new AbortController();
  const result = await start(c);
  expect(api.open).toHaveBeenCalledWith("local", "viewer", 7, 1);
  expect(drawImage).toHaveBeenCalledWith({ close }, 0, 0, 1920, 1080);
  expect(nativeScreens.get(result.track)).toEqual({
    width: 3840,
    height: 2160,
  });
  expect(canvas.captureStream).toHaveBeenCalledWith(8);
  api.frame.mockRejectedValueOnce(Error("unavailable"));
  await vi.advanceTimersByTimeAsync(124);
  expect(api.frame).toHaveBeenCalledOnce();
  await vi.advanceTimersByTimeAsync(1);
  expect(stop).toHaveBeenCalledOnce();
  c.abort();
  expect(track.stop).toHaveBeenCalledOnce();
  expect(release).toHaveBeenCalledOnce();
  expect(vi.getTimerCount()).toBe(0);
});
it.each(["open", "frame", "decode", "canvas", "track"])(
  "retires the native watch and token if capture is interrupted during %s",
  async (phase) => {
    const c = new AbortController();
    if (phase === "open")
      api.open.mockImplementationOnce(async () => {
        c.abort();
        return info;
      });
    if (phase === "frame")
      api.frame.mockImplementationOnce(async () => {
        c.abort();
        return new Uint8Array();
      });
    if (phase === "decode")
      bitmap.mockImplementationOnce(async () => {
        c.abort();
        return { close };
      });
    if (phase === "canvas") canvas.getContext.mockReturnValueOnce(null);
    if (phase === "track")
      canvas.captureStream.mockReturnValueOnce({ getVideoTracks: () => [] });
    await expect(start(c)).rejects.toThrow();
    expect(release).toHaveBeenCalledOnce();
    expect(api.end).toHaveBeenCalledExactlyOnceWith("visit");
    expect(vi.getTimerCount()).toBe(0);
    if (phase === "decode") {
      expect(close).toHaveBeenCalledOnce();
      expect(drawImage).not.toHaveBeenCalled();
    }
  },
);

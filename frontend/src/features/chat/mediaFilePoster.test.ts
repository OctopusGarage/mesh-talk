// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import {
  cachedVideoPoster,
  captureVideoPoster,
  useVideoPoster,
} from "./mediaFile";
it("bounds failed video IDs and retries an evicted negative entry", async () => {
  (
    globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }
  ).IS_REACT_ACT_ENVIRONMENT = true;
  const load = vi
    .spyOn(HTMLMediaElement.prototype, "load")
    .mockImplementation(() => {});
  const create = document.createElement.bind(document);
  const videos: HTMLVideoElement[] = [];
  const spy = vi
    .spyOn(document, "createElement")
    .mockImplementation((tag, options) => {
      const element = create(tag, options);
      if (tag === "video") videos.push(element as HTMLVideoElement);
      return element;
    });
  const root = createRoot(create("div"));
  function Probe({ id }: { id: string }) {
    useVideoPoster(`blob:${id}`, id);
    return null;
  }
  try {
    for (let i = 0; i < 65; i++) {
      await act(async () =>
        root.render(createElement(Probe, { id: `failed-${i}` })),
      );
      await act(async () =>
        videos[videos.length - 1]!.dispatchEvent(new Event("error")),
      );
    }
    expect(cachedVideoPoster("failed-64")).toBeUndefined();
    const count = videos.length;
    await act(async () =>
      root.render(createElement(Probe, { id: "failed-63" })),
    );
    expect(videos.length).toBe(count);
    await act(async () =>
      root.render(createElement(Probe, { id: "failed-64" })),
    );
    expect(videos.length).toBe(count);
    await act(async () =>
      root.render(createElement(Probe, { id: "failed-0" })),
    );
    expect(videos.length).toBe(count + 1);
    const clock = vi.spyOn(Date, "now").mockReturnValue(Date.now() + 31_000);
    try {
      await act(async () =>
        root.render(createElement(Probe, { id: "failed-64" })),
      );
      expect(videos.length).toBe(count + 2);
    } finally {
      clock.mockRestore();
    }
  } finally {
    await act(async () => root.unmount());
    spy.mockRestore();
    load.mockRestore();
  }
});

it("recovers a bounded portrait poster from the player without failing playback on canvas errors", () => {
  const video = document.createElement("video");
  const id = "portrait-recovery";
  expect(captureVideoPoster(video, id)).toBeNull();
  Object.defineProperties(video, {
    videoWidth: { value: 1080 },
    videoHeight: { value: 1920 },
  });
  const drawImage = vi.fn();
  const context = vi
    .spyOn(HTMLCanvasElement.prototype, "getContext")
    .mockReturnValueOnce(null)
    .mockReturnValue({ drawImage } as unknown as CanvasRenderingContext2D);
  const url = vi
    .spyOn(HTMLCanvasElement.prototype, "toDataURL")
    .mockImplementationOnce(() => {
      throw new Error("busy");
    })
    .mockReturnValueOnce("data:,")
    .mockReturnValue("data:image/jpeg;base64,YQ==");
  try {
    // A missing 2D context, a busy canvas and an empty export all permit a retry.
    for (let attempt = 0; attempt < 3; attempt++) {
      expect(captureVideoPoster(video, id)).toBeNull();
      expect(cachedVideoPoster(id)).toBeUndefined();
    }
    const uncached = captureVideoPoster(video);
    expect(uncached?.height).toBe(1920);
    expect(cachedVideoPoster(id)).toBeUndefined();
    const saved = captureVideoPoster(video, id);
    url.mockClear();
    expect(captureVideoPoster(video, id)).toBe(saved);
    expect(url).not.toHaveBeenCalled();
    expect(drawImage).toHaveBeenCalledWith(video, 0, 0, 720, 1280);
    expect(cachedVideoPoster(id)).toEqual({
      width: 1080,
      height: 1920,
      poster: "data:image/jpeg;base64,YQ==",
    });
  } finally {
    context.mockRestore();
    url.mockRestore();
  }
});

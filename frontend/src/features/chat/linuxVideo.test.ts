import { afterEach, expect, it, vi } from "vitest";
import { readFileSync } from "node:fs";
import { linuxVideo } from "./linuxVideo";
import { describeVideo, videoInput, videoSegments } from "./linuxVideoSegments";

const { readVideoRange } = vi.hoisted(() => ({ readVideoRange: vi.fn() }));
vi.mock("@/lib/api", () => ({ chat: { readVideoRange } }));
const clip = Buffer.from(
  JSON.parse(
    readFileSync(
      new URL("../../../e2e/fixtures/video-metadata.json", import.meta.url),
      "utf8",
    ),
  ).clips[0].base64,
  "base64",
);

afterEach(() => {
  readVideoRange.mockReset();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function serve() {
  readVideoRange.mockImplementation(async (token, start, length) => {
    expect(token).toBe("reader");
    expect(length).toBeLessThanOrEqual(256 * 1024);
    return Uint8Array.from(clip.subarray(start, start + Math.min(512, length)))
      .buffer;
  });
}

it("assembles short IPC responses and starts WebM fragments at a keyframe", async () => {
  serve();
  const input = videoInput("reader", clip.length, new AbortController().signal);
  try {
    const info = await describeVideo(input);
    expect(info.mime).toContain("video/webm");
    expect(info.duration).toBeGreaterThan(0);
    const parts = [];
    for await (const chunk of videoSegments(
      info,
      info.duration / 2,
      () => true,
    ))
      parts.push(...chunk);
    expect([...parts[0].subarray(0, 4)]).toEqual([0x1a, 0x45, 0xdf, 0xa3]);
    expect(parts.length).toBeGreaterThanOrEqual(3);
    expect(readVideoRange.mock.calls.length).toBeGreaterThan(1);
  } finally {
    input.dispose();
  }
});

class FakeSource extends EventTarget {
  static current: FakeSource;
  constructor() {
    super();
    FakeSource.current = this;
  }
  addSourceBuffer = vi.fn(() => {
    throw Error("Unsupported codec");
  });
}
function start() {
  vi.stubGlobal("MediaSource", FakeSource);
  vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:reader");
  vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => {});
  const failed = vi.fn();
  const reader = linuxVideo("reader", clip.length, failed);
  const source = FakeSource.current;
  source.dispatchEvent(new Event("sourceopen"));
  return { reader, failed, source };
}

it.each([null, new ArrayBuffer(0)])(
  "stops on rejected or empty IPC without spinning (%s)",
  async (value) => {
    if (value) readVideoRange.mockResolvedValue(value);
    else readVideoRange.mockRejectedValue(Error("closed"));
    const { reader, failed } = start();
    await vi.waitFor(() => expect(failed).toHaveBeenCalledWith("route"));
    expect(readVideoRange).toHaveBeenCalledTimes(1);
    reader.close();
    expect(URL.revokeObjectURL).toHaveBeenCalledWith("blob:reader");
  },
);

it("leaves unsupported formats to the manual save fallback", async () => {
  serve();
  const { reader, failed, source } = start();
  await vi.waitFor(() => expect(failed).toHaveBeenCalledWith("manual"));
  expect(source.addSourceBuffer).toHaveBeenCalledOnce();
  reader.close();
});

it("drops a pending range on release without loading another chunk", async () => {
  let deliver!: (bytes: ArrayBuffer) => void;
  readVideoRange.mockImplementation(
    () =>
      new Promise((resolve) => {
        deliver = resolve;
      }),
  );
  const { reader, failed, source } = start();
  await vi.waitFor(() => expect(readVideoRange).toHaveBeenCalledOnce());
  reader.close();
  deliver(new ArrayBuffer(512));
  await new Promise((resolve) => setTimeout(resolve, 0));
  expect(readVideoRange).toHaveBeenCalledOnce();
  expect(source.addSourceBuffer).not.toHaveBeenCalled();
  expect(failed).not.toHaveBeenCalled();
});

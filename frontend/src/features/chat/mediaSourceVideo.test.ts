import { afterEach, expect, it, vi } from "vitest";
import { readFileSync } from "node:fs";
import { EncodedPacketSink } from "mediabunny";
import * as deadlines from "@/lib/recoveryRefresh";
import { mediaSourceVideo } from "./mediaSourceVideo";
import * as segments from "./mediaSourceVideoSegments";
import {
  describeVideo,
  videoInput,
  videoSegments,
} from "./mediaSourceVideoSegments";

const { readVideoRange } = vi.hoisted(() => ({ readVideoRange: vi.fn() }));
vi.mock("@/lib/api", () => ({ chat: { readVideoRange } }));
const fixtures = JSON.parse(
  readFileSync(
    new URL("../../../e2e/fixtures/video-metadata.json", import.meta.url),
    "utf8",
  ),
);
const clip = Buffer.from(fixtures.clips[0].base64, "base64");

afterEach(() => {
  readVideoRange.mockReset();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

function serve(file = clip) {
  readVideoRange.mockImplementation(async (token, start, length) => {
    expect(token).toBe("reader");
    expect(length).toBeLessThanOrEqual(256 * 1024);
    return Uint8Array.from(file.subarray(start, start + Math.min(512, length)))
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

it("rejects oversized media samples before requesting any attachment bytes", async () => {
  const read = segments.videoRangeReader(
    "reader",
    8 * 1024 * 1024,
    new AbortController().signal,
  );
  await expect(read(0, 4 * 1024 * 1024 + 1)).rejects.toThrow(
    "Oversized media sample",
  );
  expect(readVideoRange).not.toHaveBeenCalled();
});

it("rejects incomplete metadata, unusable codecs and missing starting frames", async () => {
  serve();
  const input = videoInput("reader", clip.length, new AbortController().signal);
  try {
    const info = await describeVideo(input);
    vi.spyOn(input, "getPrimaryVideoTrack").mockResolvedValueOnce(null);
    await expect(describeVideo(input)).rejects.toThrow(
      "Missing video metadata",
    );
    const duration = vi.spyOn(input, "getDurationFromMetadata");
    for (const value of [0, Infinity, -1]) {
      duration.mockResolvedValueOnce(value);
      await expect(describeVideo(input)).rejects.toThrow(
        "Missing video metadata",
      );
    }
    vi.spyOn(info.video, "getCodec").mockResolvedValueOnce(null);
    const first = () => videoSegments(info, 0, () => true).next();
    await expect(first()).rejects.toThrow("Unsupported tracks");
    vi.spyOn(
      EncodedPacketSink.prototype,
      "getFirstPacket",
    ).mockResolvedValueOnce(null);
    await expect(first()).rejects.toThrow("Missing key frame");
  } finally {
    input.dispose();
  }
});

it("discards pending audio and video when a new seek supersedes the fragment", async () => {
  const file = Buffer.from(fixtures.avcAac.base64, "base64");
  serve(file);
  const input = videoInput("reader", file.length, new AbortController().signal);
  try {
    const info = await describeVideo(input);
    if (!info.audio) throw Error("Expected audio track");
    vi.spyOn(info.audio, "getCodec").mockResolvedValueOnce(null);
    await expect(videoSegments(info, 0, () => true).next()).rejects.toThrow(
      "Unsupported tracks",
    );
    const cancelled = videoSegments(info, 0, () => false);
    expect(await cancelled.next()).toEqual({ done: true, value: undefined });
  } finally {
    input.dispose();
  }
});

class FakeSource extends EventTarget {
  endOfStream = vi.fn();
  static current: FakeSource;
  constructor() {
    super();
    FakeSource.current = this;
  }
  addSourceBuffer = vi.fn((): { buffered: Partial<TimeRanges> } => {
    throw Error("Unsupported codec");
  });
}
function start(
  progress: () => Promise<number | null> = async () => 0,
  waitOnStall = false,
  size = clip.length,
) {
  vi.stubGlobal("MediaSource", FakeSource);
  vi.spyOn(URL, "createObjectURL").mockReturnValue("blob:reader");
  vi.spyOn(URL, "revokeObjectURL").mockImplementation(() => {});
  const failed = vi.fn();
  const reader = mediaSourceVideo(
    "reader",
    size,
    failed,
    progress,
    waitOnStall,
  );
  const source = FakeSource.current;
  source.dispatchEvent(new Event("sourceopen"));
  return { reader, failed, source };
}

it("remuxes both MP4 tracks after a seek and finishes after the final append", async () => {
  const file = Buffer.from(fixtures.avcAac.base64, "base64");
  serve(file);
  const { reader, source, failed } = start(async () => 1, true, file.length);
  const parts: Uint8Array[] = [];
  const target = Object.assign(new EventTarget(), {
    buffered: { length: 0 },
    appendBuffer: (part: Uint8Array) => {
      parts.push(part);
      queueMicrotask(() => target.dispatchEvent(new Event("updateend")));
    },
  });
  source.addSourceBuffer.mockReturnValue(target);
  try {
    reader.advance(
      { currentTime: 0.6, paused: false } as HTMLVideoElement,
      true,
    );
    await vi.waitFor(() => expect(source.endOfStream).toHaveBeenCalledOnce());
    expect(source.addSourceBuffer).toHaveBeenCalledWith(
      expect.stringMatching(/^video\/mp4;.*avc1.*mp4a/),
    );
    const output = Buffer.concat(parts);
    for (const box of ["ftyp", "moov", "vide", "soun", "moof", "mdat"])
      expect(output.includes(box)).toBe(true);
    expect(output.indexOf("moov")).toBeLessThan(output.indexOf("moof"));
    expect(failed).not.toHaveBeenCalled();
  } finally {
    reader.close();
  }
});

it("evicts old packets on refill and clears the buffer before a distant seek", async () => {
  serve();
  let end = 0;
  const writes: number[] = [];
  const starts: number[] = [];
  vi.spyOn(segments, "videoSegments").mockImplementation(
    async function* (_, at) {
      starts.push(at);
      yield [new Uint8Array([at + 21])];
      yield [new Uint8Array([at + 29])];
    },
  );
  const { reader, source, failed } = start(async () => 1, true);
  const finish = () =>
    queueMicrotask(() => target.dispatchEvent(new Event("updateend")));
  const target = Object.assign(new EventTarget(), {
    buffered: {
      get length() {
        return end ? 1 : 0;
      },
      start: () => 0,
      end: () => end,
    },
    appendBuffer: ([until]: Uint8Array) => {
      end = until;
      writes.push(end);
      finish();
    },
    remove: vi.fn((from: number, to: number) => {
      if (from === 0 && to === Infinity) end = 0;
      finish();
    }),
  });
  source.addSourceBuffer.mockReturnValue(target);
  try {
    reader.advance({ currentTime: 0, paused: false } as HTMLVideoElement);
    await vi.waitFor(() => expect(writes).toEqual([21]));
    reader.advance({ currentTime: 18, paused: false } as HTMLVideoElement);
    await vi.waitFor(() => expect(writes).toEqual([21, 29]));
    expect(target.remove).toHaveBeenNthCalledWith(1, 0, 10);
    reader.advance(
      { currentTime: 83, paused: false } as HTMLVideoElement,
      true,
    );
    await vi.waitFor(() => expect(writes).toEqual([21, 29, 104]));
    expect(target.remove).toHaveBeenNthCalledWith(2, 0, Infinity);
    expect(starts).toEqual([0, 83]);
    expect(failed).not.toHaveBeenCalled();
  } finally {
    reader.close();
  }
});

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

it("resumes the macOS opening fragment after a transient short-range failure before play", async () => {
  serve();
  readVideoRange
    .mockResolvedValueOnce(Uint8Array.from(clip.subarray(0, 64)).buffer)
    .mockRejectedValueOnce(Error("busy"));
  const scheduled = vi
    .spyOn(deadlines, "scheduleRefreshDeadline")
    .mockImplementation((_, fire) => {
      queueMicrotask(fire);
      return () => {};
    });
  const { reader, failed, source } = start(async () => 1, true);
  const target = Object.assign(new EventTarget(), {
    buffered: { length: 0 },
    appendBuffer: vi.fn(),
  });
  source.addSourceBuffer.mockReturnValue(target);
  try {
    await vi.waitFor(() => expect(target.appendBuffer).toHaveBeenCalledOnce());
    expect(readVideoRange.mock.calls[1][1]).toBe(64);
    expect(readVideoRange.mock.calls[2]).toEqual(readVideoRange.mock.calls[1]);
    expect(scheduled).toHaveBeenCalledExactlyOnceWith(
      500,
      expect.any(Function),
    );
    expect(failed).not.toHaveBeenCalled();
  } finally {
    reader.close();
  }
});

it.each(["busy", "unavailable", "closed"])(
  "bounds macOS opening reads before playback (%s)",
  async (state) => {
    readVideoRange.mockRejectedValue(Error("read failed"));
    const cancel = vi.fn();
    const delays: number[] = [];
    vi.spyOn(deadlines, "scheduleRefreshDeadline").mockImplementation(
      (ms, fire) => {
        delays.push(ms);
        if (state !== "closed") queueMicrotask(fire);
        return cancel;
      },
    );
    let chunks = 0;
    const { reader, failed } = start(
      async () => (state === "unavailable" ? null : ++chunks),
      true,
    );
    try {
      if (state === "closed") {
        await vi.waitFor(() => expect(delays).toEqual([500]));
      } else {
        await vi.waitFor(() => expect(failed).toHaveBeenCalledWith("route"));
        expect(delays).toEqual(state === "busy" ? [500, 1000] : []);
      }
    } finally {
      reader.close();
    }
    expect(readVideoRange).toHaveBeenCalledTimes(state === "busy" ? 3 : 1);
    if (state === "closed") {
      expect(cancel).toHaveBeenCalledOnce();
      expect(failed).not.toHaveBeenCalled();
    }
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

it("discards a late range failure and continues at the newest seek on the same reader", async () => {
  serve();
  const starts: number[] = [];
  let rejectRead!: (reason: Error) => void;
  const pending = new Promise<never>((_, reject) => {
    rejectRead = reject;
  });
  vi.spyOn(segments, "videoSegments").mockImplementation(
    async function* (_, start) {
      starts.push(start);
      if (start === 0) await pending;
      yield [new Uint8Array([start])];
    },
  );
  const target = Object.assign(new EventTarget(), {
    buffered: { length: 0 },
    appendBuffer: vi.fn(),
  });
  const { reader, source, failed } = start();
  source.addSourceBuffer.mockReturnValue(target);
  try {
    await vi.waitFor(() => expect(starts).toEqual([0]));
    for (const currentTime of [83, 15, 106])
      reader.advance({ currentTime, paused: false } as HTMLVideoElement, true);
    rejectRead(new segments.RangeUnavailable());
    await vi.waitFor(() => expect(starts).toEqual([0, 106]));
    expect(target.appendBuffer).toHaveBeenCalledWith(new Uint8Array([106]));
    expect(failed).not.toHaveBeenCalled();
  } finally {
    reader.close();
  }
});

it("resumes a failed range at the first unread byte while the seek still has demand", async () => {
  serve();
  readVideoRange
    .mockResolvedValueOnce(Uint8Array.from(clip.subarray(0, 64)).buffer)
    .mockRejectedValueOnce(Error("busy"));
  const retry = vi.fn().mockResolvedValueOnce(true);
  const owner = { retry };
  const input = videoInput(
    "reader",
    clip.length,
    new AbortController().signal,
    () => owner,
  );
  try {
    expect((await describeVideo(input)).mime).toContain("video/webm");
    expect(retry).toHaveBeenCalledOnce();
    expect(readVideoRange.mock.calls[1][1]).toBe(64);
    expect(readVideoRange.mock.calls[2]).toEqual(readVideoRange.mock.calls[1]);
  } finally {
    input.dispose();
  }
});

it.each([false, true])(
  "rejects a superseded worker before rereading (during progress check=%s)",
  async (duringCheck) => {
    const old = { retry: vi.fn() };
    const latest = { retry: vi.fn() };
    let owner = old;
    old.retry.mockImplementationOnce(async () => {
      owner = latest;
      return true;
    });
    readVideoRange.mockImplementationOnce(async () => {
      if (!duringCheck) owner = latest;
      throw Error("late prefetch");
    });
    const input = videoInput(
      "reader",
      clip.length,
      new AbortController().signal,
      () => owner,
    );
    try {
      await expect(describeVideo(input)).rejects.toBeInstanceOf(
        segments.RangeUnavailable,
      );
      expect(old.retry).toHaveBeenCalledTimes(duringCheck ? 1 : 0);
      expect(latest.retry).not.toHaveBeenCalled();
      expect(readVideoRange).toHaveBeenCalledOnce();
    } finally {
      input.dispose();
    }
  },
);

it("backs off per unread suffix without replenishing the target budget", async () => {
  serve();
  const delays: number[] = [];
  vi.spyOn(deadlines, "scheduleRefreshDeadline").mockImplementation(
    (ms, fire) => {
      delays.push(ms);
      queueMicrotask(fire);
      return () => {};
    },
  );
  const input = vi.spyOn(segments, "videoInput");
  let chunks = 0;
  vi.spyOn(segments, "videoSegments").mockImplementation(async function* () {
    const read = segments.videoRangeReader(
      "reader",
      18177530,
      new AbortController().signal,
      input.mock.calls[0][3],
    );
    // Replay the 83 s seek. The first request fails once. After five
    // successful pages, signed chunk 286 fails twice on a new page.
    const page = 65536;
    const first = 13500416;
    const target = 286 * 49152;
    let remaining = 2;
    readVideoRange
      .mockRejectedValueOnce(Error("busy"))
      .mockImplementation(async (_, offset, length) => {
        if (offset <= target && offset + length > target && remaining-- > 0)
          throw Error("busy");
        return new ArrayBuffer(length);
      });
    await read(first, first + 3 * page);
    for (let i = 3; i <= 8; i++)
      await read(first + i * page, first + (i + 1) * page);
    yield [];
    // Distinct subsequent failures still share the original target cap.
    for (let i = 10; i < 30; i += 2) {
      readVideoRange.mockRejectedValueOnce(Error("busy"));
      await read(first + i * page, first + (i + 1) * page);
      yield [];
    }
  });
  const { reader, source, failed } = start(async () => ++chunks, true);
  source.addSourceBuffer.mockReturnValue({ buffered: { length: 0 } });
  try {
    reader.advance(
      { currentTime: 83, paused: false } as HTMLVideoElement,
      true,
    );
    await vi.waitFor(() => expect(failed).toHaveBeenCalledWith("route"));
    expect(delays).toEqual([500, 100, 200, ...Array(9).fill(100)]);
  } finally {
    reader.close();
  }
});

it.each(["same", "seek", "revoked"])(
  "avoids repeated signed chunks only on contiguous authorized reads (%s)",
  async (action) => {
    const page = 64 * 1024;
    const chunk = 48 * 1024;
    const file = Uint8Array.from({ length: 3 * page }, (_, i) => i % 251);
    let owner = { retry: vi.fn(async () => false) };
    const read = segments.videoRangeReader(
      "reader",
      file.length,
      new AbortController().signal,
      () => owner,
    );
    readVideoRange.mockImplementation(async (_, offset, length) => {
      if (action === "revoked" && offset > 0) throw Error("withdrawn");
      return file.slice(offset, offset + length).buffer;
    });
    expect(Buffer.from(await read(0, page)).equals(file.slice(0, page))).toBe(
      true,
    );
    if (action === "seek") owner = { retry: vi.fn(async () => false) };
    if (action === "revoked") {
      expect(owner.retry).not.toHaveBeenCalled();
      await expect(read(page, 2 * page)).rejects.toBeInstanceOf(
        segments.RangeUnavailable,
      );
      expect(owner.retry).toHaveBeenCalledOnce();
      return;
    }
    for (const index of [1, 2]) {
      const bytes = await read(index * page, (index + 1) * page);
      expect(
        Buffer.from(bytes).equals(file.slice(index * page, (index + 1) * page)),
      ).toBe(true);
    }
    expect(
      readVideoRange.mock.calls.map(([, offset, length]) => [offset, length]),
    ).toEqual([
      [0, 2 * chunk],
      action === "seek" ? [page, 3 * chunk - page] : [2 * chunk, chunk],
      [3 * chunk, chunk],
    ]);
  },
);

it.each([
  { paused: true, counts: [1], allowed: 0, expected: [] },
  { paused: false, counts: [null], allowed: 0, expected: [] },
  { paused: false, counts: [0, 0, 0], allowed: 2, expected: [500, 1000] },
  {
    paused: false,
    counts: [0, 0, 4, 4],
    allowed: 3,
    expected: [500, 1000, 400],
  },
  {
    paused: false,
    counts: Array.from({ length: 13 }, (_, i) => i + 1),
    allowed: 12,
    expected: [500, 200, 400, ...Array(9).fill(500)],
  },
  {
    // Six quick rejections at the same offset while the download advances.
    // Losing progress on the next read restores the normal outage backoff.
    paused: false,
    counts: [1, 2, 3, 4, 5, 6, 6, 6],
    allowed: 7,
    expected: [500, 200, 400, 500, 500, 500, 4000],
  },
])(
  "caps recovery at $allowed additional reads (paused=$paused)",
  async ({ paused, counts, allowed, expected }) => {
    serve();
    const delays: number[] = [];
    vi.spyOn(deadlines, "scheduleRefreshDeadline").mockImplementation(
      (ms, fire) => {
        delays.push(ms);
        queueMicrotask(fire);
        return () => {};
      },
    );
    let done: number | null = 0;
    const input = vi.spyOn(segments, "videoInput");
    const attempts: boolean[] = [];
    vi.spyOn(segments, "videoSegments").mockImplementation(async function* () {
      for (const count of counts) {
        done = count;
        attempts.push(
          (await input.mock.calls[0][3]!()?.retry(attempts.length)) ?? false,
        );
        yield [];
      }
      throw new segments.RangeUnavailable();
    });
    const { reader, source, failed } = start(async () => done);
    source.addSourceBuffer.mockReturnValue({
      buffered: { length: 0 },
    });
    try {
      reader.advance({ currentTime: 83, paused } as HTMLVideoElement, true);
      await vi.waitFor(() => expect(failed).toHaveBeenCalledWith("route"));
      expect(delays).toEqual(expected);
      expect(attempts).toEqual([...Array(allowed).fill(true), false]);
      expect(failed).toHaveBeenCalledOnce();
    } finally {
      reader.close();
    }
  },
);

it("stops a superseded seek after the first successful partial range", async () => {
  serve();
  const input = vi.spyOn(segments, "videoInput");
  const starts: number[] = [];
  const { reader, source, failed } = start();
  const target = Object.assign(new EventTarget(), {
    buffered: { length: 0 },
    appendBuffer: vi.fn(),
  });
  source.addSourceBuffer.mockReturnValue(target);
  vi.spyOn(segments, "videoSegments").mockImplementation(
    async function* (_, at) {
      starts.push(at);
      if (at === 83) {
        const [, , signal, recovery, generation] = input.mock.calls[0];
        const read = segments.videoRangeReader(
          "reader",
          524288,
          signal,
          recovery,
          generation,
        );
        readVideoRange.mockClear().mockImplementation(async () => {
          reader.advance(
            { currentTime: 15, paused: false } as HTMLVideoElement,
            true,
          );
          return new ArrayBuffer(262144);
        });
        await read(0, 524288);
      }
      yield [new Uint8Array([at])];
    },
  );
  try {
    reader.advance(
      { currentTime: 83, paused: false } as HTMLVideoElement,
      true,
    );
    await vi.waitFor(() => expect(starts).toEqual([83, 15]));
    expect(readVideoRange).toHaveBeenCalledOnce();
    expect(failed).not.toHaveBeenCalled();
  } finally {
    reader.close();
  }
});

it("cancels a pending retry deadline when the user changes target", async () => {
  serve();
  const cancel = vi.fn();
  const scheduled = vi
    .spyOn(deadlines, "scheduleRefreshDeadline")
    .mockReturnValue(cancel);
  const input = vi.spyOn(segments, "videoInput");
  const starts: number[] = [];
  vi.spyOn(segments, "videoSegments").mockImplementation(
    async function* (_, at) {
      starts.push(at);
      if (at === 83) {
        if (!(await input.mock.calls[0][3]!()!.retry(0)))
          throw new segments.RangeUnavailable();
      }
      yield [new Uint8Array([at])];
    },
  );
  const target = Object.assign(new EventTarget(), {
    buffered: { length: 0 },
    appendBuffer: vi.fn(),
  });
  const { reader, source, failed } = start();
  source.addSourceBuffer.mockReturnValue(target);
  try {
    reader.advance(
      { currentTime: 83, paused: false } as HTMLVideoElement,
      true,
    );
    await vi.waitFor(() => expect(scheduled).toHaveBeenCalledOnce());
    reader.advance(
      { currentTime: 15, paused: false } as HTMLVideoElement,
      true,
    );
    await vi.waitFor(() => expect(starts).toEqual([83, 15]));
    expect(cancel).toHaveBeenCalledOnce();
    expect(target.appendBuffer).toHaveBeenCalledExactlyOnceWith(
      new Uint8Array([15]),
    );
    expect(failed).not.toHaveBeenCalled();
  } finally {
    reader.close();
  }
});

it("buffers past a paused seek within one frame of a fragment boundary", async () => {
  serve();
  let end = 0;
  const appended: number[] = [];
  vi.spyOn(segments, "videoSegments").mockImplementation(async function* () {
    for (const boundary of [7.964, 8.964, 9.964]) {
      end = boundary;
      appended.push(end);
      yield [];
    }
  });
  const { reader, source, failed } = start();
  source.addSourceBuffer.mockReturnValue({
    buffered: {
      get length() {
        return end ? 1 : 0;
      },
      start: () => 7.041,
      end: () => end,
    },
  });
  try {
    reader.advance(
      { currentTime: 7.936, paused: true } as HTMLVideoElement,
      true,
    );
    await vi.waitFor(() => expect(appended).toEqual([7.964, 8.964]));
    expect(failed).not.toHaveBeenCalled();
  } finally {
    reader.close();
  }
});

it.each(["progress", "export", "seek", "pause", "close", "drain", "complete"])(
  "keeps only current macOS playback pending through a long outage (%s)",
  async (event) => {
    serve();
    const delays: number[] = [];
    vi.spyOn(deadlines, "scheduleRefreshDeadline").mockImplementation(
      (ms, fire) => {
        delays.push(ms);
        queueMicrotask(fire);
        return () => {};
      },
    );
    const input = vi.spyOn(segments, "videoInput");
    const attempts: boolean[] = [];
    const progress = vi.fn(async () => (event === "complete" ? Infinity : 42));
    vi.spyOn(segments, "videoSegments").mockImplementation(
      async function* (_, at) {
        if (at === 83 || event === "drain") {
          const owner = input.mock.calls[0][3]!();
          for (let i = 0; i < 3; i++) {
            const retry = (await owner?.retry(attempts.length)) ?? false;
            attempts.push(retry);
            if (!retry) throw new segments.RangeUnavailable();
          }
        }
        yield [new Uint8Array([at])];
      },
    );
    const { reader, source, failed } = start(progress, true);
    const buffer = Object.assign(new EventTarget(), {
      buffered: { length: 0 },
      appendBuffer: vi.fn(),
    });
    source.addSourceBuffer.mockReturnValue(buffer);
    try {
      reader.advance(
        {
          currentTime: event === "drain" ? 1 : 83,
          paused: false,
        } as HTMLVideoElement,
        event !== "drain",
      );
      await vi.waitFor(() => expect(attempts.length).toBeGreaterThanOrEqual(2));
      expect(delays).toEqual([500, 1000]);
      expect(progress).toHaveBeenCalledTimes(3);
      if (event === "complete") {
        expect(attempts).toEqual([true, true, false]);
        expect(failed).toHaveBeenCalledWith("route");
        return;
      }
      reader.notifyProgress(42, false);
      await Promise.resolve();
      expect(attempts).toEqual([true, true]);
      if (event === "seek" || event === "pause")
        reader.advance(
          { currentTime: 15, paused: event === "pause" } as HTMLVideoElement,
          event === "seek",
        );
      if (event === "close") reader.close();
      reader.notifyProgress(event === "export" ? 0 : 43, event === "export");
      await vi.waitFor(() =>
        expect(attempts).toEqual([
          true,
          true,
          ["progress", "export", "drain"].includes(event),
        ]),
      );
      if (event === "pause") {
        expect(buffer.appendBuffer).not.toHaveBeenCalled();
        reader.advance({ currentTime: 15, paused: false } as HTMLVideoElement);
        await vi.waitFor(() =>
          expect(buffer.appendBuffer).toHaveBeenCalledExactlyOnceWith(
            new Uint8Array([15]),
          ),
        );
      }
      expect(failed).not.toHaveBeenCalled();
    } finally {
      reader.close();
    }
  },
);

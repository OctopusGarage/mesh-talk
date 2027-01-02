import { afterEach, beforeEach, expect, it, vi } from "vitest";
import {
  opusDecoder,
  opusEncoder,
  supportsGroupOpus,
  silenceGate,
  publicationRate,
  listenerRate,
} from "./opus";

const raw = new Float32Array(960);
const packet = new Uint8Array(60);
const send = vi.fn(),
  play = vi.fn(),
  fail = vi.fn(),
  release = vi.fn();
const encoded = vi.fn(),
  decoded = vi.fn(),
  close = vi.fn();
let enc: AudioEncoderInit, dec: AudioDecoderInit;
const support = vi.fn(async (config: AudioEncoderConfig) => ({
  supported: true,
  config,
}));

beforeEach(() => {
  vi.clearAllMocks();
  vi.stubGlobal(
    "AudioData",
    class {
      constructor(data: AudioDataInit) {
        Object.assign(this, data);
      }
      close = release;
    },
  );
  vi.stubGlobal(
    "EncodedAudioChunk",
    class {
      constructor(data: EncodedAudioChunkInit) {
        Object.assign(this, data);
      }
    },
  );
  vi.stubGlobal(
    "AudioEncoder",
    class {
      constructor(init: AudioEncoderInit) {
        enc = init;
      }
      static isConfigSupported = support;
      configure = vi.fn();
      encode = encoded;
      close = close;
    },
  );
  vi.stubGlobal(
    "AudioDecoder",
    class {
      constructor(init: AudioDecoderInit) {
        dec = init;
      }
      static isConfigSupported = support;
      configure = vi.fn();
      decode = decoded;
      close = close;
    },
  );
});
afterEach(() => vi.unstubAllGlobals());

function chunk(timestamp: number, size = 60) {
  enc.output({
    timestamp,
    byteLength: size,
    duration: 20000,
    copyTo(target: Uint8Array) {
      target.fill(42);
    },
  } as unknown as EncodedAudioChunk);
}
function output(timestamp: number, frames = 960) {
  dec.output({
    timestamp,
    numberOfChannels: 1,
    numberOfFrames: frames,
    sampleRate: 48000,
    close: release,
    copyTo(target: Float32Array) {
      target.fill(0.25);
    },
  } as unknown as AudioData);
}

it("requires both WebCodecs directions and confirmed constant-rate encoding", async () => {
  expect(await supportsGroupOpus()).toBe(true);
  expect(support).toHaveBeenCalledWith(
    expect.objectContaining({
      codec: "opus",
      bitrate: 24000,
      sampleRate: 48000,
      opus: expect.objectContaining({ frameDuration: 20000 }),
    }),
  );
  support.mockResolvedValueOnce({
    supported: true,
    config: { codec: "opus", sampleRate: 48000, numberOfChannels: 1 },
  });
  expect(await supportsGroupOpus()).toBe(false);
  support.mockRejectedValueOnce(Error("unsupported"));
  expect(await supportsGroupOpus()).toBe(false);
  vi.stubGlobal("AudioDecoder", undefined);
  expect(await supportsGroupOpus()).toBe(false);
  vi.stubGlobal("AudioData", undefined);
  expect(await supportsGroupOpus()).toBe(false);
});

it("matches rounded Chromium timestamps to one pending sequence and rejects replays", () => {
  const encoder = opusEncoder(send, fail);
  encoder.encode(14, raw);
  expect(encoded).toHaveBeenCalledWith(
    expect.objectContaining({ timestamp: 280000 }),
  );
  expect(release).toHaveBeenCalledOnce();
  chunk(279999);
  expect(send).toHaveBeenCalledWith(14, new Uint8Array(60).fill(42));
  chunk(279999);
  expect(fail).toHaveBeenCalledOnce();
  expect(close).toHaveBeenCalledOnce();
  chunk(280000);
  expect(send).toHaveBeenCalledOnce();
});

it("stops on non-CBR packets, codec errors or a stalled encoder", () => {
  let encoder = opusEncoder(send, fail);
  encoder.encode(0, raw);
  chunk(0, 61);
  enc.error(new DOMException());
  expect(fail).toHaveBeenCalledOnce();
  encoder = opusEncoder(send, fail);
  for (let n = 0; n < 6; n++) encoder.encode(n, raw);
  expect(encoded).toHaveBeenCalledTimes(5);
  expect(fail).toHaveBeenCalledTimes(2);
  encoder = opusEncoder(send, fail);
  encoded.mockImplementationOnce(() => {
    throw Error("device unavailable");
  });
  encoder.encode(0, raw);
  expect(fail).toHaveBeenCalledTimes(3);
  expect(release).toHaveBeenCalledTimes(6);
  expect(send).not.toHaveBeenCalled();
});

it("reorders within the playout margin, skips gaps and never decodes a duplicate", () => {
  const receiver = opusDecoder(play, fail);
  for (const n of [14, 16, 16, 15, 14, 1000000]) receiver.decode(n, packet);
  expect(decoded.mock.calls.map(([v]) => v.timestamp)).toEqual([
    280000, 300000, 320000, 340000,
  ]);
  output(279999);
  expect(play).toHaveBeenCalledWith(14, new Float32Array(960).fill(0.25));
  receiver.close();
  output(300000);
  dec.error(new DOMException());
  expect(play).toHaveBeenCalledOnce();
  expect(release).toHaveBeenCalledTimes(2);
  expect(fail).not.toHaveBeenCalled();
});

it("rejects wrong durations and bounds pending decodes", () => {
  const receiver = opusDecoder(play, fail);
  receiver.decode(0, packet);
  output(0, 480);
  expect(fail).toHaveBeenCalledOnce();
  expect(release).toHaveBeenCalledOnce();
  const stalled = opusDecoder(play, fail);
  for (let n = 0; n < 6; n++) stalled.decode(n, packet);
  expect(decoded).toHaveBeenCalledTimes(5);
  expect(fail).toHaveBeenCalledTimes(2);
  expect(play).not.toHaveBeenCalled();
});

it("handles a failed decoder setup without leaking an instance", () => {
  vi.stubGlobal(
    "AudioDecoder",
    class {
      configure() {
        throw Error("configuration failed");
      }
      close = close;
    },
  );
  expect(() => opusDecoder(play, fail)).toThrow("configuration failed");
  expect(close).toHaveBeenCalledOnce();
});

it("withdraws on invalid packets, decode exceptions and unwritable output", () => {
  opusDecoder(play, fail).decode(1, new Uint8Array(160));
  expect(decoded).not.toHaveBeenCalled();
  decoded.mockImplementationOnce(() => {
    throw Error("decoder lost");
  });
  opusDecoder(play, fail).decode(1, packet);
  opusDecoder(play, fail).decode(1, packet);
  dec.output({
    timestamp: 20000,
    numberOfChannels: 1,
    numberOfFrames: 960,
    sampleRate: 48000,
    copyTo() {
      throw Error("detached");
    },
    close: release,
  } as unknown as AudioData);
  expect(fail).toHaveBeenCalledTimes(3);
  expect(close).toHaveBeenCalledTimes(3);
  expect(release).toHaveBeenCalledOnce();
  expect(play).not.toHaveBeenCalled();
});

it("does not double-close codecs already reclaimed by the browser", () => {
  vi.stubGlobal(
    "AudioEncoder",
    class {
      state = "closed";
      configure() {}
      close = close;
    },
  );
  vi.stubGlobal(
    "AudioDecoder",
    class {
      state = "closed";
      configure() {}
      close = close;
    },
  );
  const encoder = opusEncoder(send, fail);
  encoder.close();
  encoder.close();
  opusDecoder(play, fail).close();
  expect(close).not.toHaveBeenCalled();
});

it("repairs a single loss from authenticated parity and never plays a late original twice", () => {
  const encoder = opusEncoder(send, fail);
  for (let n = 0; n < 6; n++) {
    encoder.encode(n, raw, 16);
    enc.output({
      timestamp: n * 20000,
      duration: 20000,
      byteLength: 40,
      copyTo(out: Uint8Array) {
        out.fill(n + 1);
      },
    } as unknown as EncodedAudioChunk);
  }
  const packets = send.mock.calls.map(([, bytes]) => bytes);
  expect(packets.map((p) => p.length)).toEqual([40, 40, 81, 40, 40, 81]);
  for (const order of [
    [0, 2, 1, 4, 5],
    [0, 1, 2, 5, 3],
  ]) {
    decoded.mockClear();
    const repaired = vi.fn();
    const receiver = opusDecoder(play, fail, repaired);
    for (const n of order) {
      const before = decoded.mock.calls.length;
      receiver.decode(n, packets[n]);
      for (const [data] of decoded.mock.calls.slice(before))
        output(data.timestamp);
    }
    expect(decoded.mock.calls.map(([d]) => [d.timestamp, d.data[0]])).toEqual(
      Array.from({ length: 6 }, (_, i) => [i * 20000, i + 1]),
    );
    expect(repaired).toHaveBeenCalledTimes(order[1] === 2 ? 2 : 1);
    receiver.close();
  }
  expect(fail).not.toHaveBeenCalled();
});

it("switches rate without accepting the wrong packet size for outstanding input", () => {
  const encoder = opusEncoder(send, fail);
  encoder.encode(0, raw);
  encoder.encode(1, raw, 32);
  encoder.encode(2, raw, 16);
  chunk(0);
  chunk(20000, 80);
  chunk(40000, 40);
  expect(send.mock.calls.map(([, data]) => data.length)).toEqual([60, 80, 40]);
  encoder.encode(3, raw, 16);
  chunk(60000, 60);
  expect(fail).toHaveBeenCalledOnce();
});

it("rejects unknown parity layouts and bounds loss recovery across a large jump", () => {
  const receiver = opusDecoder(play, fail, vi.fn());
  receiver.decode(0, new Uint8Array(40));
  receiver.decode(999999, new Uint8Array(80));
  expect(decoded).toHaveBeenCalledTimes(2);
  receiver.decode(1000000, new Uint8Array(81));
  expect(fail).toHaveBeenCalledOnce();
});

it("keeps a silence hangover and periodic live frames, then sends the very first speech frame", () => {
  const suppress = silenceGate();
  const sent = Array.from({ length: 215 }, (_, i) => i + 1).filter(
    () => !suppress(raw, true),
  );
  expect(sent.slice(0, 15)).toEqual(
    Array.from({ length: 15 }, (_, i) => i + 1),
  );
  expect(sent.slice(15)).toEqual(
    Array.from({ length: 10 }, (_, i) => 35 + 20 * i),
  );
  expect(suppress(new Float32Array(960).fill(-0.001), true)).toBe(false);
  expect(suppress(raw, true)).toBe(false);
});

it("requires sustained clean windows for upgrades, uses raw loss and limits feedback", () => {
  const report = listenerRate();
  expect(report(1, 8, 0)).toBeUndefined();
  expect(report(95, 100, 3000)).toBe(16);
  expect(report(100, 100, 6000)).toBeUndefined();
  expect(report(100, 100, 9000)).toBe(24);
  expect(report(100, 100, 12000)).toBe(32);
  expect(report(100, 100, 15000)).toBeUndefined();
  expect(report(100, 100, 21000)).toBe(32);
  expect(report(97, 100, 24000)).toBe(24);
  expect(report(96, 100, 27000)).toBe(16);
});

it("uses the lowest fresh listener rate, ignores stale reports and paces recovery", () => {
  const rates = publicationRate();
  const select = (now: number) => rates.select(["a", "b"], now);
  rates.report("a", 1, 32, 0);
  expect(select(1)).toBe(24);
  rates.report("b", 2, 32, 100);
  expect(select(100)).toBe(32);
  rates.report("a", 3, 16, 101);
  expect(select(101)).toBe(16);
  rates.report("a", 2, 32, 102);
  expect(select(102)).toBe(16);
  rates.report("a", 4, 32, 103);
  expect(select(104)).toBe(16);
  expect(select(3101)).toBe(32);
  expect(select(16100)).toBe(24);
});

it("skips a double loss without fabricating audio from the parity carrier", () => {
  const recovered = vi.fn();
  const receiver = opusDecoder(play, fail, recovered);
  const parity = new Uint8Array(81);
  parity[80] = 1;
  receiver.decode(2, parity);
  receiver.decode(5, parity);
  receiver.decode(6, new Uint8Array(40));
  expect(recovered).not.toHaveBeenCalled();
  expect(decoded.mock.calls.map(([v]) => v.timestamp)).toEqual([
    40000, 60000, 80000,
  ]);
  expect(fail).not.toHaveBeenCalled();
});

it("maps the continuous browser decoder clock back to network gaps", () => {
  const live = opusDecoder(play, fail);
  for (const n of [1, 2, 3]) {
    live.decode(n, packet);
    output(n * 20000);
  }
  for (const n of [5, 6, 7]) live.decode(n, packet);
  for (const time of [80000, 100000, 120000]) output(time);
  expect(play.mock.calls.map(([seq]) => seq)).toEqual([1, 2, 3, 5, 6, 7]);
});

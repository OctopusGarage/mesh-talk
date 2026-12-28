import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { opusDecoder, opusEncoder, supportsGroupOpus } from "./groupAudioOpus";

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
    280000, 300000, 320000, 20000000000,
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

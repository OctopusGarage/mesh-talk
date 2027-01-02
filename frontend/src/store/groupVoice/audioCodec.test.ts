import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { openGroupAudio } from "./audioCodec";
import { decodeMuLaw, FRAME_SAMPLES } from "./audioCodecSamples";
import { DISTRIBUTED_CAPACITY } from "./trackPacket";

function audioNode() {
  return {
    connect: vi.fn(),
    disconnect: vi.fn(),
    stop: vi.fn(),
    start: vi.fn(),
    playbackRate: { value: 1 },
    onended: null as (() => void) | null,
  };
}

const input = audioNode();
const capture = {
  ...audioNode(),
  port: {
    postMessage: vi.fn(),
    close: vi.fn(),
    onmessage: null as ((event: { data: Uint8Array }) => void) | null,
  },
};
const context = {
  currentTime: 0,
  resume: vi.fn(async () => {}),
  close: vi.fn(async () => {}),
  audioWorklet: { addModule: vi.fn(async () => {}) },
  createMediaStreamSource: vi.fn(() => input),
  createBufferSource: vi.fn(audioNode),
  createBuffer: vi.fn(() => ({ getChannelData: () => new Float32Array(160) })),
};
const frame = new Uint8Array(FRAME_SAMPLES).fill(255);
const stream = {} as MediaStream;

describe("group voice codec", () => {
  beforeEach(() => {
    vi.clearAllMocks();
    context.currentTime = 0;
    vi.stubGlobal(
      "AudioContext",
      class {
        constructor() {
          return context;
        }
      },
    );
    vi.stubGlobal(
      "AudioWorkletNode",
      class {
        constructor() {
          return capture;
        }
      },
    );
  });
  afterEach(() => vi.unstubAllGlobals());

  it("probes both directions by default and plays decoded mono samples", async () => {
    const support = vi.fn(async (config) => ({ supported: true, config }));
    const buffer = new Float32Array(960);
    context.createBuffer.mockReturnValueOnce({ getChannelData: () => buffer });
    Object.assign(context, { sampleRate: 48000 });
    vi.stubGlobal("AudioEncoder", { isConfigSupported: support });
    vi.stubGlobal("AudioDecoder", { isConfigSupported: support });
    vi.stubGlobal("AudioData", class {});
    vi.stubGlobal("EncodedAudioChunk", class {});
    try {
      const onFrame = vi.fn();
      const compatible = await openGroupAudio(stream, onFrame, false);
      expect(compatible.opus).toBe(false);
      expect(support).not.toHaveBeenCalled();
      compatible.close();
      const audio = await openGroupAudio(stream, onFrame);
      expect(support).toHaveBeenCalledTimes(2);
      expect(audio.opus).toBe(true);
      audio.setRawCapture(true);
      expect(capture.port.postMessage).toHaveBeenCalledWith("raw");
      const pcm = new Float32Array(960).fill(0.5);
      const post = capture.port.onmessage as unknown as (e: unknown) => void;
      post({ data: { frame, pcm } });
      expect(onFrame).toHaveBeenCalledWith(frame, pcm);
      audio.play("a", 1, pcm);
      expect(context.createBuffer).toHaveBeenCalledWith(1, 960, 48000);
      expect(buffer).toEqual(pcm);
      audio.setRawCapture(false);
      expect(capture.port.postMessage).toHaveBeenCalledWith("pcmu");
      audio.close();
    } finally {
      Reflect.deleteProperty(context, "sampleRate");
    }
  });

  it("starts PCMU when an Opus probe stalls and ignores late support", async () => {
    vi.useFakeTimers();
    Object.assign(context, { sampleRate: 48000 });
    let resolve!: () => void;
    const pending = new Promise<void>((done) => {
      resolve = done;
    });
    const support = vi.fn(async (config) => {
      await pending;
      return { supported: true, config };
    });
    vi.stubGlobal("AudioEncoder", { isConfigSupported: support });
    vi.stubGlobal("AudioDecoder", { isConfigSupported: support });
    vi.stubGlobal("AudioData", class {});
    vi.stubGlobal("EncodedAudioChunk", class {});
    try {
      const opening = openGroupAudio(stream, vi.fn());
      await vi.advanceTimersByTimeAsync(300);
      const audio = await opening;
      expect(support).toHaveBeenCalledTimes(2);
      expect(audio.opus).toBe(false);
      resolve();
      await vi.advanceTimersByTimeAsync(0);
      audio.setRawCapture(true);
      expect(capture.port.postMessage).not.toHaveBeenCalledWith("raw");
      audio.close();
      expect(vi.getTimerCount()).toBe(0);
    } finally {
      resolve();
      Reflect.deleteProperty(context, "sampleRate");
      vi.useRealTimers();
    }
  });

  it("switches raw capture only on whole frame boundaries while preserving PCMU", async () => {
    const messages: unknown[] = [];
    const port = {
      postMessage: (data: unknown) => messages.push(data),
      onmessage: null as null | ((event: { data: string }) => void),
    };
    vi.stubGlobal("sampleRate", 48000);
    vi.stubGlobal(
      "AudioWorkletProcessor",
      class {
        port = port;
      },
    );
    let capture!: { process(inputs: Float32Array[][]): boolean };
    vi.stubGlobal(
      "registerProcessor",
      (_: string, ctor: new () => typeof capture) => {
        capture = new ctor();
      },
    );
    const script = await import("./groupAudioCodecWorklet.js?raw");
    Function(script.default)();
    capture.process([[new Float32Array(128)]]);
    port.onmessage?.({ data: "raw" });
    const raw = Float32Array.from({ length: 960 }, (_, i) => i / 960);
    capture.process([[new Float32Array(832)]]);
    capture.process([[raw]]);
    expect(messages[0]).toEqual(new Uint8Array(160).fill(255));
    expect(messages[1]).toEqual({ frame: expect.any(Uint8Array), pcm: raw });
    port.onmessage?.({ data: "consumed" });
    port.onmessage?.({ data: "pcmu" });
    capture.process([[raw]]);
    expect(messages[2]).toEqual((messages[1] as { frame: Uint8Array }).frame);
  });

  it("decodes standard PCMU silence and peaks", () => {
    expect(decodeMuLaw[255]).toBe(0);
    expect(decodeMuLaw[128]).toBe(32124 / 32768);
    expect(decodeMuLaw[0]).toBe(-32124 / 32768);
  });

  it("schedules reordered packets through wraparound with bounded lookahead and recovers after a gap", async () => {
    const audio = await openGroupAudio(stream, vi.fn());
    const play = (seq: number) => audio.play("alice", seq, frame);
    play(0xfffffffe);
    play(0);
    play(0xffffffff);
    play(0);
    play(100);
    const nodes = context.createBufferSource.mock.results;
    expect(nodes).toHaveLength(3);
    [0.06, 0.1, 0.08].forEach((time, i) =>
      expect(nodes[i].value.start.mock.calls[0][0]).toBeCloseTo(time),
    );
    context.currentTime = 0.5;
    for (const node of nodes) node.value.onended?.();
    play(0xffffffff);
    play(100);
    expect(nodes).toHaveLength(4);
    expect(nodes[3].value.start.mock.calls[0][0]).toBeCloseTo(0.56);
    audio.close();
  });

  it("absorbs Opus jitter with bounded contiguous playout and resets after silence", async () => {
    const audio = await openGroupAudio(stream, vi.fn());
    const pcm = new Float32Array(960);
    const play = (n: number, now: number) => {
      context.currentTime = now;
      context.createBuffer.mockReturnValueOnce({
        getChannelData: () => new Float32Array(960),
      });
      audio.play("a", n, pcm);
      const nodes = context.createBufferSource.mock.results;
      const node = nodes[nodes.length - 1].value;
      node.onended();
      return {
        start: node.start.mock.calls[0][0],
        speed: node.playbackRate.value,
      };
    };
    expect(play(0, 0)).toEqual({ start: 0.06, speed: 1 });
    expect(play(1, 0.06).speed).toBe(0.99);
    expect(play(2, 0.061).start).toBeCloseTo(0.08 + 0.02 / 0.99, 6);
    const late = play(3, 0.18);
    expect(late.start).toBeGreaterThan(0.24);
    expect(late.start).toBeLessThanOrEqual(0.28);
    expect(play(4, 0.181).speed).toBe(1.01);
    expect(play(5, 0.6).start).toBeCloseTo(0.66);
    audio.close();
  });

  it("releases capture and scheduled audio on removal or close and ignores late callbacks", async () => {
    const onFrame = vi.fn();
    const audio = await openGroupAudio(stream, onFrame);
    const deliver = capture.port.onmessage!;
    deliver({ data: frame });
    expect(onFrame).toHaveBeenCalledWith(frame);
    expect(capture.port.postMessage).toHaveBeenCalledWith("consumed");
    audio.play("a", 0, frame);
    audio.play("b", 0, frame);
    audio.play("b", 1, new Uint8Array(5));
    audio.remove("a");
    const nodes = context.createBufferSource.mock.results;
    expect(nodes[0].value.stop).toHaveBeenCalledOnce();
    expect(nodes[1].value.stop).not.toHaveBeenCalled();
    audio.close();
    audio.close();
    deliver({ data: frame });
    audio.play("b", 1, frame);
    expect(nodes).toHaveLength(2);
    expect(nodes[1].value.stop).toHaveBeenCalledOnce();
    expect(onFrame).toHaveBeenCalledOnce();
    expect(input.disconnect).toHaveBeenCalledOnce();
    expect(capture.port.close).toHaveBeenCalledOnce();
    expect(context.close).toHaveBeenCalledOnce();
  });

  it("closes the context when worklet setup fails", async () => {
    context.audioWorklet.addModule.mockRejectedValueOnce(new Error("load"));
    await expect(openGroupAudio(stream, vi.fn())).rejects.toThrow("load");
    expect(context.close).toHaveBeenCalledOnce();
    expect(input.connect).not.toHaveBeenCalled();
  });

  it("bounds the number of playback sources and reuses a slot after removal", async () => {
    const audio = await openGroupAudio(stream, vi.fn());
    try {
      audio.remove("not-admitted");
      for (let i = 0; i < DISTRIBUTED_CAPACITY; i++)
        audio.play(`peer-${i}`, 0, frame);
      audio.play("overflow", 0, frame);
      expect(context.createBufferSource).toHaveBeenCalledTimes(
        DISTRIBUTED_CAPACITY,
      );
      audio.remove("peer-0");
      audio.play("overflow", 0, frame);
      expect(context.createBufferSource).toHaveBeenCalledTimes(
        DISTRIBUTED_CAPACITY + 1,
      );
    } finally {
      audio.close();
    }
  });

  it("releases the context when autoplay keeps resume pending", async () => {
    vi.useFakeTimers();
    try {
      context.resume.mockImplementationOnce(() => new Promise(() => {}));
      const rejected = expect(openGroupAudio(stream, vi.fn())).rejects.toThrow(
        "timed out",
      );
      await vi.advanceTimersByTimeAsync(5000);
      await rejected;
      expect(context.close).toHaveBeenCalledOnce();
      expect(input.connect).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });

  it("captures 20 ms frames at a fractional native rate and bounds in-flight frames", async () => {
    const messages: Uint8Array[] = [];
    const port = {
      postMessage: (value: Uint8Array) => messages.push(value),
      onmessage: null as ((event: { data: string }) => void) | null,
    };
    vi.stubGlobal("sampleRate", 44100);
    vi.stubGlobal(
      "AudioWorkletProcessor",
      class {
        port = port;
      },
    );
    let processor!: { process(inputs: Float32Array[][]): boolean };
    vi.stubGlobal(
      "registerProcessor",
      (_name: string, ctor: new () => typeof processor) => {
        processor = new ctor();
      },
    );
    await import("./groupAudioCodecWorklet.js?raw").then(
      ({ default: script }) => Function(script)(),
    );
    const quantum = new Float32Array(128).fill(0.5);
    for (let i = 0; i < 69; i++) {
      const before = messages.length;
      processor.process([[quantum]]);
      if (messages.length > before) port.onmessage?.({ data: "consumed" });
    }
    expect(messages).toHaveLength(10);
    expect(messages[0]).toEqual(new Uint8Array(160).fill(143));
    for (let i = 0; i < 69; i++) processor.process([[quantum]]);
    expect(messages).toHaveLength(12);
    port.onmessage?.({ data: "close" });
    expect(processor.process([[quantum]])).toBe(false);
  });
});

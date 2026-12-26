import { afterEach, describe, expect, it, vi } from "vitest";
import { sampler, prepareSpeech, speechLocale } from "./voiceInput";
const ipc = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke: ipc }));
describe("local speech bridge", () => {
  it.each([44100, 48000])(
    "retains exactly one second across partial callbacks at %i Hz",
    (rate) => {
      const sample = sampler(rate);
      const input = new Float32Array(rate).fill(1.1);
      const output = [];
      for (let offset = 0; offset < input.length; offset += 4096)
        output.push(...sample(input.subarray(offset, offset + 4096)));
      expect(output).toHaveLength(16000);
      expect(output.every((value) => value === 32767)).toBe(true);
    },
  );
  const scope = { owner: "local", account: "abc" };
  it("never changes provider or uploads audio on unsupported language", async () => {
    ipc.mockReset().mockResolvedValue("!unsupported");
    await expect(
      prepareSpeech(scope, "zh-HK", new AbortController().signal, vi.fn()),
    ).rejects.toThrow("!unsupported");
    expect(ipc).toHaveBeenCalledExactlyOnceWith(
      "voice_input",
      expect.objectContaining({ action: "start:zh-HK", pcm: [] }),
    );
  });
  it("retires a session when permission completes after cancellation", async () => {
    ipc.mockReset().mockResolvedValue("");
    const controller = new AbortController();
    const pending = prepareSpeech(scope, "zh-CN", controller.signal, vi.fn());
    controller.abort();
    await expect(pending).rejects.toThrow();
    expect(ipc.mock.calls.map(([, p]) => p.action)).toEqual([
      "start:zh-CN",
      "cancel",
    ]);
    expect(ipc.mock.calls[0][1].id).toBe(ipc.mock.calls[1][1].id);
  });
  it("rejects late final text after the user cancels", async () => {
    let finish!: (text: string) => void;
    ipc.mockReset().mockImplementation((_, p) =>
      p.action === "finish"
        ? new Promise((resolve) => {
            finish = resolve;
          })
        : Promise.resolve(""),
    );
    const controller = new AbortController();
    const session = await prepareSpeech(
      scope,
      "en-US",
      controller.signal,
      vi.fn(),
    );
    const pending = session.finish();
    await Promise.resolve();
    controller.abort();
    finish("stale");
    await expect(pending).rejects.toThrow();
  });
});

it.each([
  ["es-419", "es-419"],
  ["en-GB", "en-GB"],
  ["en-JP", "en-JP"],
  ["zh-Hant-HK", "zh-HK"],
  ["zh-Hant-CN", "zh-Hant-CN"],
  ["zh-Hans-HK", "zh-Hans-HK"],
  ["zh-Hans-CN", "zh-CN"],
])("preserves the system region for %s", (language, locale) => {
  vi.stubGlobal("navigator", { language });
  try {
    expect(speechLocale("system")).toBe(locale);
    expect(speechLocale("en-US")).toBe("en-US");
  } finally {
    vi.unstubAllGlobals();
  }
});

describe("speech audio lifecycle", () => {
  const scope = { owner: "local", account: "abc" };
  function session() {
    const partial = vi.fn();
    ipc
      .mockReset()
      .mockImplementation(
        async (_, p) =>
          ({ append: "preview", finish: " final " })[
            p.action as "append" | "finish"
          ] ?? "",
      );
    return {
      partial,
      ready: prepareSpeech(
        scope,
        "en-US",
        new AbortController().signal,
        partial,
      ),
    };
  }
  afterEach(() => vi.unstubAllGlobals());
  it("replays bounded audio in order without reopening the microphone", async () => {
    const samples = new Float32Array(4097);
    samples[4096] = -1;
    const decodeAudioData = vi.fn().mockResolvedValue({
      duration: 1,
      sampleRate: 16000,
      getChannelData: () => samples,
    });
    vi.stubGlobal(
      "OfflineAudioContext",
      class {
        decodeAudioData = decodeAudioData;
      },
    );
    const { ready, partial } = session();
    const speech = await ready;
    await speech.replay(new File(["audio"], "take.wav"));
    expect(partial).toHaveBeenCalledTimes(2);
    expect(ipc.mock.calls[1][1].pcm).toHaveLength(4096);
    expect(ipc.mock.calls[2][1].pcm).toEqual([-32767]);
    expect(await speech.finish()).toBe("final");
    expect(ipc.mock.calls.map(([, p]) => p.action)).toEqual([
      "start:en-US",
      "append",
      "append",
      "finish",
      "cancel",
    ]);
  });
  it.each([1, 5])(
    "settles the live stream and disconnects after %i synchronous callbacks",
    async (count) => {
      const processor = {
        connect: vi.fn(),
        disconnect: vi.fn(),
        onaudioprocess: null as null | ((event: object) => void),
      };
      const close = vi.fn(async () => {});
      vi.stubGlobal(
        "AudioContext",
        class {
          sampleRate = 16000;
          close = close;
          resume = async () => {};
          createScriptProcessor = () => processor;
          createMediaStreamSource = () => ({ connect: vi.fn() });
        },
      );
      const { ready, partial } = session();
      const speech = await ready;
      speech.listen({} as MediaStream);
      for (let i = 0; i < count; i++)
        processor.onaudioprocess!({
          inputBuffer: { getChannelData: () => new Float32Array([1]) },
        });
      if (count === 1) {
        expect(await speech.finish()).toBe("final");
        expect(partial).toHaveBeenCalledWith("preview");
      } else {
        await expect(speech.finish()).rejects.toThrow("!failed");
        expect(partial).not.toHaveBeenCalled();
      }
      expect(processor.onaudioprocess).toBeNull();
      expect(processor.disconnect).toHaveBeenCalledOnce();
      expect(close).toHaveBeenCalledOnce();
      expect(ipc.mock.calls[ipc.mock.calls.length - 1]?.[1].action).toBe(
        "cancel",
      );
    },
  );
});

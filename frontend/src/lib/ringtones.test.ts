import { describe, it, expect, vi, afterEach } from "vitest";
import {
  createMessageAlert,
  bindActionSounds,
  playActionSound,
  MESSAGE_TONES,
  importMessageTone,
  asRingtoneId,
  DEFAULT_RINGTONE,
  RINGTONE_IDS,
  playCallTone,
  previewRingtone,
} from "./ringtones";

describe("asRingtoneId", () => {
  it("accepts every known ringtone id unchanged", () => {
    for (const id of RINGTONE_IDS) expect(asRingtoneId(id)).toBe(id);
  });

  it("falls back to the default for unknown / empty / missing values", () => {
    expect(asRingtoneId("nope")).toBe(DEFAULT_RINGTONE);
    expect(asRingtoneId("")).toBe(DEFAULT_RINGTONE);
    expect(asRingtoneId(undefined)).toBe(DEFAULT_RINGTONE);
  });

  it("defaults to the classic ring", () => {
    expect(DEFAULT_RINGTONE).toBe("classic");
  });
});

describe("playCallTone", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("degrades to a no-op stopper when Web Audio is unavailable", () => {
    // No AudioContext on the window (e.g. an old/locked-down webview) → must not throw.
    vi.stubGlobal("window", {});
    const stop = playCallTone("incoming", "classic");
    expect(typeof stop).toBe("function");
    expect(() => stop()).not.toThrow();
  });
});

describe("ringtone lifetime", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  function audioContext() {
    vi.useFakeTimers();
    const start = vi.fn();
    const buffers: Float32Array[] = [];
    const gain = vi.fn(() => ({
      value: 1,
      setValueAtTime: vi.fn(),
      exponentialRampToValueAtTime: vi.fn(),
    }));
    const oscillator = vi.fn(() => ({
      type: "sine",
      frequency: {
        value: 0,
        setValueAtTime: vi.fn(),
        exponentialRampToValueAtTime: vi.fn(),
      },
      connect: vi.fn(),
      start: vi.fn(),
      stop: vi.fn(),
    }));
    const filter = vi.fn(() => ({
      type: "",
      frequency: {
        value: 0,
        setValueAtTime: vi.fn(),
        exponentialRampToValueAtTime: vi.fn(),
      },
      connect: vi.fn(),
    }));
    const resume = vi.fn().mockResolvedValue(undefined);
    const close = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("window", {
      AudioContext: class {
        currentTime = 0;
        createBuffer = (_channels: number, length: number) => {
          const samples = new Float32Array(length);
          buffers.push(samples);
          return { getChannelData: () => samples };
        };
        createBufferSource = () => ({ connect: vi.fn(), start });
        destination = {};
        createGain = () => ({ gain: gain(), connect: vi.fn() });
        createOscillator = oscillator;
        createBiquadFilter = filter;
        resume = resume;
        close = close;
      },
    });
    return { oscillator, filter, gain, resume, close, start, buffers };
  }

  it.each(["unknown", "unavailable", "undecodable"])(
    "falls back to a single chime for %s audio",
    async (reason) => {
      const { oscillator, close } = audioContext();
      const release = vi.fn().mockResolvedValue(undefined);
      vi.stubGlobal(
        "AudioContext",
        class {
          constructor() {
            if (reason === "unavailable") throw new Error("unavailable");
          }
          resume = async () => {};
          decodeAudioData = async () => {
            throw new Error("bad audio");
          };
          close = release;
        },
      );
      const alert = createMessageAlert();
      alert.play(
        reason === "unknown" ? "old-tone" : "data:audio/wav;base64,AQID",
      );
      await vi.advanceTimersByTimeAsync(4000);
      expect(oscillator).toHaveBeenCalled();
      expect(close).toHaveBeenCalledOnce();
      expect(release).toHaveBeenCalledTimes(reason === "undecodable" ? 1 : 0);
      expect(vi.getTimerCount()).toBe(0);
    },
  );

  it("synthesizes one call buffer per context and cancels the recurring ring", () => {
    const { buffers, start, close } = audioContext();
    const stop = playCallTone("incoming", "mesh");
    vi.advanceTimersByTime(3100);
    expect(start).toHaveBeenCalledTimes(2);
    expect(buffers).toHaveLength(1);
    expect(buffers[0]).toHaveLength(1371 * 48);
    stop();
    expect(vi.getTimerCount()).toBe(0);
    expect(close).toHaveBeenCalledOnce();
  });

  it("limits action bursts, respects policy and retires the correct owner", () => {
    const { start, close } = audioContext();
    const old = bindActionSounds(() => false);
    playActionSound("send");
    expect(start).not.toHaveBeenCalled();
    const current = bindActionSounds(() => true);
    old.release();
    playActionSound("send");
    playActionSound("ready");
    expect(start).toHaveBeenCalledOnce();
    playActionSound("retry");
    playActionSound("retry");
    expect(start).toHaveBeenCalledTimes(2);
    current.release();
    playActionSound("retry");
    expect(start).toHaveBeenCalledTimes(2);
    expect(close).toHaveBeenCalledTimes(2);
    expect(vi.getTimerCount()).toBe(0);
  });

  it("uses half gain for quiet and shares the alert budget with mentions", () => {
    const { buffers, gain } = audioContext();
    const alert = createMessageAlert();
    alert.play("felt", true);
    expect(gain.mock.results[0].value.value).toBe(0.5);
    alert.play("mention");
    expect(buffers).toHaveLength(1);
    vi.advanceTimersByTime(1200);
    alert.play("mention");
    expect(buffers[1]).toHaveLength(357 * 48);
    alert.stop();
  });

  it.each(MESSAGE_TONES)(
    "plays preset %s once and releases its audio context",
    (tone) => {
      const { oscillator, close, resume, start } = audioContext();
      const player = createMessageAlert();
      player.play(tone);
      const count = oscillator.mock.calls.length + start.mock.calls.length;
      expect(count).toBeGreaterThan(0);
      expect(count).toBeLessThanOrEqual(6);
      expect(resume).toHaveBeenCalledOnce();
      vi.advanceTimersByTime(1200);
      expect(oscillator.mock.calls.length + start.mock.calls.length).toBe(
        count,
      );
      expect(close).toHaveBeenCalledOnce();
      expect(vi.getTimerCount()).toBe(0);
    },
  );

  it("coalesces message bursts, releases audio, and rejects oversized imports before decoding", async () => {
    const { resume, close } = audioContext();
    const alert = createMessageAlert();
    alert.play("");
    alert.play("");
    expect(resume).toHaveBeenCalledTimes(1);
    vi.advanceTimersByTime(1200);
    expect(close).toHaveBeenCalledTimes(1);
    alert.play("");
    alert.stop();
    expect(close).toHaveBeenCalledTimes(2);
    expect(vi.getTimerCount()).toBe(0);
    await expect(
      importMessageTone({ name: "bad.wav", size: 524289 } as File),
    ).rejects.toThrow();
  });

  it.each([
    {
      ringtone: "classic",
      waveform: "sine",
      lowPass: 2000,
      frequencies: [400, 450],
      peak: 1,
      attack: 0.02,
      hold: 0.36,
      release: 0.4,
      tail: 0.02,
    },
    {
      ringtone: "digital",
      waveform: "square",
      lowPass: 3500,
      frequencies: [988],
      peak: 0.6,
      attack: 0.005,
      hold: 0.07,
      release: 0.09,
      tail: 0.02,
    },
    {
      ringtone: "marimba",
      waveform: "sine",
      lowPass: null,
      frequencies: [659.25, 1318.5],
      peak: 1,
      attack: 0.012,
      hold: null,
      release: 0.5,
      tail: 0.05,
    },
  ] as const)(
    "schedules an audible, bounded first note for $ringtone",
    ({
      ringtone,
      frequencies,
      waveform,
      lowPass,
      peak,
      attack,
      hold,
      release,
      tail,
    }) => {
      const { oscillator, filter, gain } = audioContext();
      const stop = previewRingtone(ringtone);
      if (lowPass === null) expect(filter).not.toHaveBeenCalled();
      else
        expect(filter.mock.results[0].value).toMatchObject({
          type: "lowpass",
          frequency: { value: lowPass },
        });
      const onset = 0.02;
      const envelope = gain.mock.results[1].value;
      expect(envelope.setValueAtTime).toHaveBeenNthCalledWith(1, 0.0001, onset);
      if (hold !== null) {
        expect(envelope.setValueAtTime.mock.calls[1][0]).toBe(peak);
        expect(envelope.setValueAtTime.mock.calls[1][1]).toBeCloseTo(
          onset + hold,
        );
      }
      expect(envelope.exponentialRampToValueAtTime.mock.calls[0][0]).toBe(peak);
      expect(
        envelope.exponentialRampToValueAtTime.mock.calls[0][1],
      ).toBeCloseTo(onset + attack);
      expect(envelope.exponentialRampToValueAtTime.mock.calls[1][0]).toBe(
        0.0001,
      );
      expect(
        envelope.exponentialRampToValueAtTime.mock.calls[1][1],
      ).toBeCloseTo(onset + release);
      frequencies.forEach((frequency, index) => {
        const note = oscillator.mock.results[index].value;
        expect(note.frequency.value).toBe(frequency);
        expect(note.type).toBe(waveform);
        expect(note.start).toHaveBeenCalledExactlyOnceWith(onset);
        expect(note.stop.mock.calls[0][0]).toBeCloseTo(onset + release + tail);
      });
      stop();
    },
  );

  it("repeats the selected incoming ring while waiting for pickup", async () => {
    const { oscillator } = audioContext();
    const stop = playCallTone("incoming", "digital");
    expect(oscillator).toHaveBeenCalledTimes(4);
    await vi.advanceTimersByTimeAsync(2200);
    expect(oscillator).toHaveBeenCalledTimes(8);
    stop();
  });

  it("releases a preview exactly once on early cancellation or natural completion", async () => {
    const { close, oscillator } = audioContext();
    const cancel = previewRingtone("classic");
    expect(oscillator).toHaveBeenCalledTimes(4);
    cancel();
    cancel();
    await vi.advanceTimersByTimeAsync(3400);
    expect(close).toHaveBeenCalledOnce();

    const finished = previewRingtone("classic");
    await vi.advanceTimersByTimeAsync(3399);
    expect(close).toHaveBeenCalledOnce();
    await vi.advanceTimersByTimeAsync(1);
    expect(close).toHaveBeenCalledTimes(2);
    finished();
    expect(close).toHaveBeenCalledTimes(2);
  });

  it("stops looping when a call retires", async () => {
    const { close, oscillator } = audioContext();
    const stop = playCallTone("outgoing", "marimba");
    expect(oscillator).toHaveBeenCalledTimes(2);
    await vi.advanceTimersByTimeAsync(4000);
    expect(oscillator).toHaveBeenCalledTimes(4);

    stop();
    await vi.advanceTimersByTimeAsync(8000);
    expect(oscillator).toHaveBeenCalledTimes(4);
    expect(close).toHaveBeenCalledOnce();
  });

  it("releases its schedule if the browser rejects audio resume", async () => {
    const { close, oscillator, resume } = audioContext();
    resume.mockRejectedValueOnce(new Error("audio is unavailable"));
    playCallTone("incoming", "classic");
    await vi.advanceTimersByTimeAsync(6000);
    expect(oscillator).toHaveBeenCalledTimes(4);
    expect(close).toHaveBeenCalledOnce();
  });
});

describe("custom message alerts", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });
  it.each(["mp3", "wav"])(
    "imports %s, plays a bounded preview and reuses one decoded buffer",
    async (extension) => {
      vi.useFakeTimers();
      const start = vi.fn(),
        close = vi.fn().mockResolvedValue(undefined);
      const decodeAudioData = vi.fn().mockResolvedValue({ duration: 4 });
      class Context {
        decodeAudioData = decodeAudioData;
        close = close;
        resume = async () => {};
        createGain = () => ({ gain: { value: 0 }, connect: vi.fn() });
        createBufferSource = () => ({ connect: vi.fn(), start });
      }
      vi.stubGlobal("AudioContext", Context);
      vi.stubGlobal("window", { AudioContext: Context });
      const data = await importMessageTone({
        name: "tone." + extension,
        size: 3,
        arrayBuffer: async () => new Uint8Array([1, 2, 3]).buffer,
      } as File);
      expect(data).toBe(
        "data:audio/" + (extension === "wav" ? "wav" : "mpeg") + ";base64,AQID",
      );
      const alert = createMessageAlert();
      alert.play(data);
      await vi.advanceTimersByTimeAsync(3500);
      expect(start).toHaveBeenCalledWith(0, 0, 3);
      alert.play(data);
      await vi.advanceTimersByTimeAsync(0);
      expect(start).toHaveBeenCalledTimes(2);
      expect(decodeAudioData).toHaveBeenCalledTimes(2);
      alert.stop();
      expect(close).toHaveBeenCalledTimes(3);
      expect(vi.getTimerCount()).toBe(0);
    },
  );
});

describe("message alert recovery", () => {
  afterEach(() => {
    vi.useRealTimers();
    vi.unstubAllGlobals();
  });

  it.each([0, 11])(
    "rejects a decoded duration of %i seconds and closes the context",
    async (duration) => {
      const close = vi.fn().mockResolvedValue(undefined);
      vi.stubGlobal(
        "AudioContext",
        class {
          decodeAudioData = async () => ({ duration });
          close = close;
        },
      );
      await expect(
        importMessageTone({
          name: "short.wav",
          size: 1,
          arrayBuffer: async () => new ArrayBuffer(1),
        } as File),
      ).rejects.toThrow("Invalid duration");
      expect(close).toHaveBeenCalledOnce();
    },
  );

  it.each(["resume", "decode", "decode rejection"] as const)(
    "never plays a retired import after delayed %s",
    async (stage) => {
      vi.useFakeTimers();
      let finish!: () => void;
      const pending = new Promise<void>((resolve, reject) => {
        finish =
          stage === "decode rejection"
            ? () => reject(new Error("bad audio"))
            : resolve;
      });
      const close = vi.fn().mockResolvedValue(undefined);
      const createBufferSource = vi.fn();
      const decodeAudioData = vi.fn(() => pending);
      class Context {
        resume = () => (stage === "resume" ? pending : Promise.resolve());
        decodeAudioData = decodeAudioData;
        createBufferSource = createBufferSource;
        close = close;
      }
      vi.stubGlobal("window", { AudioContext: Context });
      vi.stubGlobal("AudioContext", Context);
      const alert = createMessageAlert();
      alert.play("data:audio/wav;base64,AQID");
      await Promise.resolve();
      alert.stop();
      finish();
      await vi.advanceTimersByTimeAsync(4000);
      expect(decodeAudioData).toHaveBeenCalledTimes(stage === "resume" ? 0 : 1);
      expect(createBufferSource).not.toHaveBeenCalled();
      expect(close).toHaveBeenCalledOnce();
      expect(vi.getTimerCount()).toBe(0);
    },
  );
});

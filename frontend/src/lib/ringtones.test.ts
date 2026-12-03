import { describe, it, expect, vi, afterEach } from "vitest";
import {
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
    const gain = vi.fn(() => ({
      value: 1,
      setValueAtTime: vi.fn(),
      exponentialRampToValueAtTime: vi.fn(),
    }));
    const oscillator = vi.fn(() => ({
      type: "sine",
      frequency: { value: 0 },
      connect: vi.fn(),
      start: vi.fn(),
      stop: vi.fn(),
    }));
    const filter = vi.fn(() => ({
      type: "",
      frequency: { value: 0 },
      connect: vi.fn(),
    }));
    const resume = vi.fn().mockResolvedValue(undefined);
    const close = vi.fn().mockResolvedValue(undefined);
    vi.stubGlobal("window", {
      AudioContext: class {
        currentTime = 0;
        destination = {};
        createGain = () => ({ gain: gain(), connect: vi.fn() });
        createOscillator = oscillator;
        createBiquadFilter = filter;
        resume = resume;
        close = close;
      },
    });
    return { oscillator, filter, gain, resume, close };
  }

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

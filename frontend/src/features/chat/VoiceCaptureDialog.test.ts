// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import { VoiceCaptureDialog } from "./VoiceCaptureDialog";
const recording = vi.hoisted(() => vi.fn());
vi.mock("./attachments/voiceRecording", () => ({ recordVoiceClip: recording }));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
vi.mock("./mediaFile", () => ({ useFileObjectUrl: () => null }));
const host = document.createElement("div");
let root = createRoot(host);
const revoke = vi.fn();
beforeEach(() => {
  revoke.mockClear();
  vi.stubGlobal(
    "URL",
    class extends URL {
      static createObjectURL = () => "blob:voice";
      static revokeObjectURL = revoke;
    },
  );
});
afterEach(async () => {
  await act(async () => root.unmount());
  root = createRoot(host);
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
  recording.mockReset();
});
function button(label: string) {
  return [...host.querySelectorAll("button")].find(
    (b) => b.getAttribute("aria-label") === label || b.textContent === label,
  )!;
}
it("stops recording, previews, retries a refused send, and revokes the preview", async () => {
  let finish!: (file: File) => void;
  const file = new File(["audio"], "voice.m4a");
  const stop = vi.fn(() => finish(file));
  recording.mockImplementation((_signal, ready) => {
    ready(stop);
    return new Promise((resolve) => {
      finish = resolve;
    });
  });
  const send = vi.fn().mockResolvedValueOnce(false).mockResolvedValueOnce(true);
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, { onCancel: vi.fn(), onSend: send }),
    ),
  );

  await act(async () => button("voiceCapture.stop").click());
  expect(stop).toHaveBeenCalledOnce();
  expect(host.querySelector("[data-voice-message]")).not.toBeNull();
  recording.mockRejectedValueOnce(
    new DOMException("denied", "NotAllowedError"),
  );
  await act(async () => button("voiceCapture.again").click());
  expect(host.textContent).toContain("voiceCapture.permission");
  expect(host.querySelector("[data-voice-message]")).not.toBeNull();
  await act(async () => button("voiceCapture.discard").click());
  await act(async () => button("common.cancel").click());
  send
    .mockReset()
    .mockRejectedValueOnce(new Error("offline"))
    .mockResolvedValueOnce(false)
    .mockResolvedValueOnce(true);
  await act(async () => button("voiceCapture.send").click());
  expect(host.textContent).toContain("voiceCapture.sendFailed");
  await act(async () => button("voiceCapture.send").click());
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  await act(async () => button("voiceCapture.send").click());
  expect(send).toHaveBeenNthCalledWith(3, file);
  expect(button("common.cancel").disabled).toBe(true);
  await act(async () => root.unmount());
  root = createRoot(host);
  expect(revoke).toHaveBeenCalledWith("blob:voice");
});
it.each([null, new Error("permission denied")])(
  "reports capture failure %s and permits cancellation",
  async (outcome) => {
    recording.mockImplementation(async () => {
      if (outcome instanceof Error) throw outcome;
      return outcome;
    });
    const cancel = vi.fn();
    await act(async () =>
      root.render(
        createElement(VoiceCaptureDialog, {
          onCancel: cancel,
          onSend: vi.fn(),
        }),
      ),
    );

    expect(host.querySelector('[role="alert"]')?.textContent).toBe(
      "voiceCapture.failed",
    );
    await act(async () => button("common.cancel").click());
    expect(cancel).toHaveBeenCalledOnce();
  },
);
it("aborts an in-flight microphone request when dismissed", async () => {
  let signal!: AbortSignal;
  let finish!: (file: null) => void;
  recording.mockImplementation((value) => {
    signal = value;
    return new Promise((resolve) => {
      finish = resolve;
    });
  });
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, { onCancel: vi.fn(), onSend: vi.fn() }),
    ),
  );

  await act(async () => root.unmount());
  root = createRoot(host);
  expect(signal.aborted).toBe(true);
  await act(async () => finish(null));
});

it("honors dialog dismissal and ignores errors after capture is aborted", async () => {
  const cancel = vi.fn();
  let fail!: (error: Error) => void;
  recording.mockImplementation(
    () =>
      new Promise((_resolve, reject) => {
        fail = reject;
      }),
  );
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, { onCancel: cancel, onSend: vi.fn() }),
    ),
  );
  await act(async () => button("common.cancel").click());
  expect(cancel).toHaveBeenCalledOnce();
  await act(async () => fail(new Error("cancelled permission request")));
  expect(host.querySelector('[role="alert"]')).toBeNull();
});

it.each(["previous", "newTake"])(
  "restores both takes and sends only the explicit %s choice",
  async (choice) => {
    const clip = new File(["new"], "voice-note-2s.m4a", { type: "audio/mp4" });
    const previous = new File(["old"], "voice-note-1s.m4a", {
      type: "audio/mp4",
    });
    const retain = vi.fn(),
      onSend = vi.fn().mockResolvedValue(true),
      onCancel = vi.fn();
    await act(async () =>
      root.render(
        createElement(VoiceCaptureDialog, {
          initial: { clip, previous },
          retain,
          onSend,
          onCancel,
        }),
      ),
    );
    const key = async (key: string) =>
      act(async () => {
        host.querySelector("section")!.dispatchEvent(
          new KeyboardEvent("keydown", {
            key,
            bubbles: true,
            cancelable: true,
          }),
        );
      });
    await key("Enter");
    await key("Escape");
    expect(recording).not.toHaveBeenCalled();
    expect(host.querySelectorAll("[data-voice-message]")).toHaveLength(2);
    expect(onCancel).not.toHaveBeenCalled();
    await act(async () => button("voiceCapture." + choice).click());
    const selected = choice === "previous" ? previous : clip;
    expect(retain).toHaveBeenCalledWith(selected, null);
    expect(onSend).not.toHaveBeenCalled();
    await act(async () => button("voiceCapture.send").click());
    expect(onSend).toHaveBeenCalledWith(selected);
  },
);

it("samples a live microphone, releases the meter and settles the reserved draft on navigation", async () => {
  vi.useFakeTimers();
  const close = vi.fn().mockResolvedValue(undefined),
    connect = vi.fn(),
    fillRect = vi.fn();
  const stream = {} as MediaStream;
  const analyser = {
    getByteTimeDomainData: vi.fn((data: Uint8Array) => data.fill(145)),
  };
  vi.stubGlobal("matchMedia", () => ({ matches: false }));
  vi.stubGlobal(
    "AudioContext",
    class {
      createAnalyser() {
        return analyser;
      }
      createMediaStreamSource(input: MediaStream) {
        expect(input).toBe(stream);
        return { connect };
      }
      close = close;
    },
  );
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({
    fillRect,
    clearRect: vi.fn(),
  } as unknown as CanvasRenderingContext2D);
  const settle = vi.fn(),
    onSend = vi.fn(),
    stop = vi.fn();
  let finish!: (file: File) => void;
  recording.mockImplementation((_signal, ready) => {
    ready(stop, stream);
    return new Promise((resolve) => {
      finish = resolve;
    });
  });
  try {
    await act(async () =>
      root.render(
        createElement(VoiceCaptureDialog, {
          onCancel: vi.fn(),
          onSend,
          reserveDraft: () => settle,
        }),
      ),
    );
    await act(async () => vi.advanceTimersByTimeAsync(1000));
    expect(host.querySelector('[role="timer"]')?.textContent).toBe("0:01");
    expect(connect).toHaveBeenCalledWith(analyser);
    expect(fillRect).toHaveBeenCalledWith(252, 7.5, 2, 17);
    await act(async () => root.unmount());
    root = createRoot(host);
    expect(stop).toHaveBeenCalledOnce();
    expect(close).toHaveBeenCalledOnce();
    const count = fillRect.mock.calls.length;
    const file = new File(["new"], "voice-note-1s.m4a");
    await act(async () => finish(file));
    await vi.advanceTimersByTimeAsync(1000);
    expect(fillRect).toHaveBeenCalledTimes(count);
    expect(settle).toHaveBeenCalledWith(file);
    expect(onSend).not.toHaveBeenCalled();
  } finally {
    vi.useRealTimers();
  }
});
it("finalizes an interrupted recording before offering discard and keeps it on Escape", async () => {
  const file = new File(["audio"], "voice-note-2s.m4a");
  const retain = vi.fn(),
    onCancel = vi.fn(),
    onSend = vi.fn().mockResolvedValue(true);
  let finish!: (file: File) => void;
  const stop = vi.fn();
  recording.mockImplementation((_signal, ready, finishing) => {
    stop.mockImplementation(finishing);
    ready(stop);
    return new Promise((resolve) => {
      finish = resolve;
    });
  });
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, { retain, onCancel, onSend }),
    ),
  );
  const escape = async () =>
    act(async () => {
      host
        .querySelector("section")!
        .dispatchEvent(
          new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
        );
    });
  await escape();
  expect(stop).toHaveBeenCalledOnce();
  await escape();
  expect(onCancel).not.toHaveBeenCalled();
  await act(async () => finish(file));
  expect(button("common.cancel")).toBeTruthy();
  await escape();
  expect(retain).toHaveBeenCalledWith(file, null);
  await act(async () => button("voiceCapture.send").click());
  await escape();
  expect(onSend).toHaveBeenCalledWith(file);
  expect(onCancel).not.toHaveBeenCalled();
});

it("keeps the previous clip when a cancelled retake reports permission late", async () => {
  const clip = new File(["old"], "voice-note-1s.m4a");
  const reserveDraft = vi.fn(),
    onSend = vi.fn().mockResolvedValue(true),
    onCancel = vi.fn();
  let ready!: () => void;
  recording.mockImplementation(
    (_signal, start, finishing) =>
      new Promise((resolve) => {
        ready = () => {
          start(vi.fn());
          finishing();
          resolve(null);
        };
      }),
  );
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        initial: { clip, previous: null },
        reserveDraft,
        onCancel,
        onSend,
      }),
    ),
  );
  await act(async () => button("voiceCapture.again").click());
  await act(async () => button("common.cancel").click());
  await act(async () => ready());
  expect(reserveDraft).not.toHaveBeenCalled();
  expect(onCancel).not.toHaveBeenCalled();
  await act(async () => button("voiceCapture.send").click());
  expect(onSend).toHaveBeenCalledWith(clip);
});

const speechStart = vi.hoisted(() => vi.fn());
vi.mock("./attachments/voiceInput", () => ({
  prepareSpeech: speechStart,
  speechLanguages: ["zh-CN", "en-US"],
}));
it.each(["manual", "deadline"])(
  "keeps review on delayed key release after %s stop",
  async (kind) => {
    const file = new File(["audio"], "voice-note-1s.m4a");
    const release = new AbortController();
    let finish!: (text: string) => void;
    const speech = {
      scope: { owner: "a", account: "b" },
      language: "en-US",
      release: release.signal,
      onText: vi.fn(() => true),
    };
    speechStart.mockResolvedValueOnce({
      listen: vi.fn(),
      cancel: vi.fn(),
      disconnect: vi.fn(),
      finish: () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    });
    let stop!: () => void;
    recording.mockImplementation(
      (_signal, ready, stopping) =>
        new Promise((resolve) => {
          stop = vi.fn(() => {
            stopping();
            resolve(file);
          });
          ready(stop);
        }),
    );
    const onCancel = vi.fn(),
      onSend = vi.fn();
    await act(async () =>
      root.render(
        createElement(VoiceCaptureDialog, { speech, onCancel, onSend }),
      ),
    );
    await act(async () => {
      if (kind === "manual") button("voiceCapture.stop").click();
      else stop();
    });
    await act(async () => release.abort());
    await act(async () => finish("final"));
    expect(stop).toHaveBeenCalledTimes(1);
    expect(button("voiceCapture.original").disabled).toBe(false);
    expect(speech.onText).toHaveBeenCalledWith(file, "final");
    expect(onCancel).not.toHaveBeenCalled();
    expect(onSend).not.toHaveBeenCalled();
  },
);
it("clears interrupted partial words before replay and ignores the retired final result", async () => {
  const file = new File(["audio"], "voice-note-1s.m4a");
  const speech = {
    scope: { owner: "a", account: "b" },
    language: "en-US",
    onText: vi.fn(() => true),
  };
  let late!: (text: string) => void, finish!: (text: string) => void;
  const base = { cancel: vi.fn(), disconnect: vi.fn() };
  speechStart
    .mockImplementationOnce((_scope, _lang, _signal, partial) =>
      Promise.resolve({
        ...base,
        listen: () => partial("old words"),
        finish: () =>
          new Promise((resolve) => {
            late = resolve;
          }),
      }),
    )
    .mockResolvedValueOnce({
      ...base,
      replay: vi.fn(),
      finish: () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    });
  recording.mockImplementation(
    (_signal, ready, stopping) =>
      new Promise((resolve) =>
        ready(() => {
          stopping();
          resolve(file);
        }),
      ),
  );
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        speech,
        onCancel: vi.fn(),
        onSend: vi.fn(),
      }),
    ),
  );
  await act(async () => button("voiceCapture.stop").click());
  expect(host.textContent).toContain("old words");
  await act(async () => button("voiceCapture.stopSpeech").click());
  await act(async () => button("voiceCapture.transcribe").click());
  await act(async () => late("late"));
  expect(host.textContent).not.toContain("old words");
  expect(speech.onText).not.toHaveBeenCalled();
  await act(async () => finish("new words"));
  expect(speech.onText).toHaveBeenCalledExactlyOnceWith(file, "new words");
});

it.each([true, false])(
  "uses the complete take without a second microphone when toggle is %s",
  async (during) => {
    const file = new File(["audio"], "voice-note-1s.m4a");
    const speech = {
      scope: { owner: "a", account: "b" },
      language: "",
      auto: false,
      onText: vi.fn(() => true),
    };
    const replay = vi.fn();
    speechStart.mockClear().mockResolvedValueOnce({
      replay,
      cancel: vi.fn(),
      finish: async () => "all words",
    });
    recording.mockImplementation(
      (_signal, ready, stopping) =>
        new Promise((resolve) =>
          ready(() => {
            stopping();
            resolve(file);
          }),
        ),
    );
    await act(async () =>
      root.render(
        createElement(VoiceCaptureDialog, {
          speech,
          onCancel: vi.fn(),
          onSend: vi.fn(),
        }),
      ),
    );
    expect(recording).toHaveBeenCalledOnce();
    expect(speechStart).not.toHaveBeenCalled();
    if (during) await act(async () => button("voiceCapture.once").click());
    await act(async () => button("voiceCapture.stop").click());
    if (!during)
      await act(async () => button("voiceCapture.transcribe").click());
    expect(replay).toHaveBeenCalledWith(file);
    expect(speech.onText).toHaveBeenCalledWith(file, "all words");
    expect(recording).toHaveBeenCalledOnce();
  },
);

it("does not promise a recording while the microphone is still pending", async () => {
  speechStart.mockRejectedValueOnce(new Error("startup"));
  recording.mockImplementation(() => new Promise(() => {}));
  const speech = {
    scope: { owner: "a", account: "b" },
    language: "system",
    onText: vi.fn(),
  };
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        speech,
        onCancel: vi.fn(),
        onSend: vi.fn(),
      }),
    ),
  );
  expect(host.textContent).toContain("voiceCapture.startFailed");
  expect(host.textContent).not.toContain("voiceCapture.unavailable");
});

it.each([
  ["!permission", "speechPermission"],
  ["!unsupported", "unsupported"],
])("retains audio and reports %s when replay fails", async (reason, key) => {
  const file = new File(["audio"], "voice-note-1s.m4a");
  const speech = {
    scope: { owner: "a", account: "b" },
    language: "system",
    onText: vi.fn(),
  };
  speechStart.mockRejectedValueOnce(new Error(reason));
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        initial: { clip: file, previous: null },
        speech,
        onCancel: vi.fn(),
        onSend: vi.fn(),
      }),
    ),
  );
  await act(async () => button("voiceCapture.transcribe").click());
  expect(host.textContent).toContain("voiceCapture." + key);
  expect(button("voiceCapture.send").disabled).toBe(false);
  expect(recording).not.toHaveBeenCalled();
});

it("does not reacquire the microphone when the same opening remounts", async () => {
  const claimOpening = vi.fn().mockReturnValueOnce(true).mockReturnValue(false);
  recording.mockImplementation(() => new Promise(() => {}));
  const props = { claimOpening, onCancel: vi.fn(), onSend: vi.fn() };
  await act(async () => root.render(createElement(VoiceCaptureDialog, props)));
  await act(async () => root.render(null));
  await act(async () => root.render(createElement(VoiceCaptureDialog, props)));
  expect(claimOpening).toHaveBeenCalledTimes(2);
  expect(recording).toHaveBeenCalledOnce();
});

it("stops live transcription without stopping the recorder or inserting stale words", async () => {
  const file = new File(["audio"], "voice-note-1s.m4a");
  const cancel = vi.fn(),
    finish = vi.fn(),
    onText = vi.fn();
  const speech = {
    scope: { owner: "a", account: "b" },
    language: "en-US",
    auto: true,
    onText,
  };
  speechStart.mockImplementationOnce(
    async (_scope, _language, _signal, partial) => ({
      listen: () => partial("unfinished"),
      disconnect: vi.fn(),
      cancel,
      finish,
    }),
  );
  recording.mockImplementation(
    (_signal, ready, stopping) =>
      new Promise((resolve) =>
        ready(() => {
          stopping();
          resolve(file);
        }),
      ),
  );
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        speech,
        onCancel: vi.fn(),
        onSend: vi.fn(),
      }),
    ),
  );
  await act(async () => button("voiceCapture.stopSpeech").click());
  expect(cancel).toHaveBeenCalledOnce();
  expect(host.textContent).not.toContain("unfinished");
  await act(async () => button("voiceCapture.stop").click());
  expect(finish).not.toHaveBeenCalled();
  expect(onText).not.toHaveBeenCalled();
  expect(button("voiceCapture.send").disabled).toBe(false);
  expect(button("voiceCapture.transcribe").disabled).toBe(false);
});

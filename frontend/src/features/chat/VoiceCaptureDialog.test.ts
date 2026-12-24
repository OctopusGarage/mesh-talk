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
  ipc.mockReset();
});
function button(label: string) {
  return [...host.querySelectorAll("button")].find(
    (b) => b.getAttribute("aria-label") === label || b.textContent === label,
  )!;
}
it("shows microphone recovery when the WebView blocks recording", async () => {
  recording.mockRejectedValueOnce(new DOMException("blocked", "SecurityError"));
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, { onCancel: vi.fn(), onSend: vi.fn() }),
    ),
  );
  expect(host.textContent).toContain("voiceCapture.permission");
  expect(recording).toHaveBeenCalledOnce();
});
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
  const preference = Object.assign(new EventTarget(), { matches: false });
  vi.stubGlobal("matchMedia", () => preference);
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
    const samples = fillRect.mock.calls.length;
    await act(async () => {
      preference.matches = true;
      preference.dispatchEvent(new Event("change"));
    });
    await act(async () => vi.advanceTimersByTimeAsync(1000));
    expect(fillRect).toHaveBeenCalledTimes(samples);
    expect(close).toHaveBeenCalledOnce();
    expect(host.querySelector('[role="timer"]')?.textContent).toBe("0:02");
    await act(async () => {
      preference.matches = false;
      preference.dispatchEvent(new Event("change"));
    });
    await act(async () => vi.advanceTimersByTimeAsync(1000));
    expect(fillRect.mock.calls.length).toBeGreaterThan(samples);
    expect(host.querySelector('[role="timer"]')?.textContent).toBe("0:03");
    const visibility = vi.spyOn(document, "visibilityState", "get");
    visibility.mockReturnValue("hidden");
    document.dispatchEvent(new Event("visibilitychange"));
    const hiddenCount = fillRect.mock.calls.length;
    await act(async () => vi.advanceTimersByTimeAsync(1000));
    expect(fillRect).toHaveBeenCalledTimes(hiddenCount);
    expect(host.querySelector('[role="timer"]')?.textContent).toBe("0:04");
    visibility.mockReturnValue("visible");
    document.dispatchEvent(new Event("visibilitychange"));
    document.dispatchEvent(new Event("visibilitychange"));
    await act(async () => vi.advanceTimersByTimeAsync(100));
    expect(fillRect.mock.calls.length).toBeGreaterThan(hiddenCount);
    expect(stop).not.toHaveBeenCalled();
    await act(async () => root.unmount());
    root = createRoot(host);
    expect(stop).toHaveBeenCalledOnce();
    expect(close).toHaveBeenCalledTimes(3);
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

const ipc = vi.hoisted(() =>
  vi.fn(
    async (_command: string, _args?: unknown): Promise<unknown> => undefined,
  ),
);
vi.mock("@tauri-apps/api/core", () => ({ invoke: ipc }));
const speechStart = vi.hoisted(() => vi.fn());
vi.mock("./attachments/voiceInput", () => ({
  prepareSpeech: speechStart,
  speechLanguages: ["zh-CN", "en-US"],
  speechLocale: (language: string) =>
    language === "system" ? navigator.language : language,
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

it.each(["resume", "switch", "manual", "dismiss", "edited", "systemChange"])(
  "scopes settings recovery to the requested take: %s",
  async (mode) => {
    let ready = false;
    ipc.mockImplementation(async (cmd) =>
      cmd === "speech_readiness"
        ? {
            permission: "",
            languages: {
              "zh-CN": ready ? "ready" : "!setup",
              "en-US": "ready",
            },
          }
        : undefined,
    );
    const file = new File(["audio"], "voice-note-1s.m4a");
    const speech = {
      snapshot: vi.fn(),
      captureOrigin: () => () => mode !== "edited",
      scope: { owner: "a", account: "b" },
      language: mode === "systemChange" ? "system" : "zh-CN",
      onText: vi.fn(() => true),
    };
    const send = vi.fn();
    const replay = vi.fn();
    speechStart.mockClear();
    await act(async () =>
      root.render(
        createElement(VoiceCaptureDialog, {
          initial: { clip: file, previous: null },
          speech,
          onCancel: vi.fn(),
          onSend: send,
        }),
      ),
    );
    const select = host.querySelector("select")!;
    expect(select.options[0].text).toContain("English");
    expect(select.options[1].value).toBe("en-US");
    expect(select.options[2].text).toContain("voiceCapture.needsSetup");
    if (mode !== "manual") {
      speechStart.mockRejectedValueOnce(new Error("!setup"));
      await act(async () => button("voiceCapture.transcribe").click());
    }
    await act(async () => button("voiceCapture.openKeyboard").click());
    expect(ipc).toHaveBeenCalledWith("open_speech_settings", {
      target: "keyboard",
    });
    if (mode === "switch")
      await act(async () => {
        const current = host.querySelector("select")!;
        current.value = "en-US";
        current.dispatchEvent(new Event("change", { bubbles: true }));
      });
    if (mode === "systemChange")
      vi.stubGlobal("navigator", { language: "zh-CN" });
    if (mode === "dismiss") await act(async () => root.render(null));
    ready = true;
    if (mode === "resume")
      speechStart.mockResolvedValueOnce({
        replay,
        cancel: vi.fn(),
        finish: async () => "words",
      });
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(replay).toHaveBeenCalledTimes(mode === "resume" ? 1 : 0);
    expect(speechStart).toHaveBeenCalledTimes(
      mode === "resume" ? 2 : mode === "manual" ? 0 : 1,
    );
    if (mode === "resume") {
      expect(replay).toHaveBeenCalledWith(file);
      expect(speech.snapshot).toHaveBeenCalledOnce();
      expect(speech.onText).toHaveBeenCalledWith(file, "words");
    }
    expect(send).not.toHaveBeenCalled();
    expect(recording).not.toHaveBeenCalled();
  },
);
it("keeps the manual path when opening microphone settings fails and never reopens capture", async () => {
  ipc.mockImplementation(async (cmd) => {
    if (cmd === "open_speech_settings") throw Error("failed");
    return { permission: "microphone", languages: {} };
  });
  recording.mockRejectedValueOnce(
    new DOMException("denied", "NotAllowedError"),
  );
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        speech: {
          scope: { owner: "a", account: "b" },
          auto: false,
          onText: vi.fn(),
        },
        onCancel: vi.fn(),
        onSend: vi.fn(),
      }),
    ),
  );
  await act(async () => button("voiceCapture.openMic").click());
  expect(ipc).toHaveBeenCalledWith("open_speech_settings", {
    target: "microphone",
  });
  expect(host.textContent).toContain("voiceCapture.micPath");
  expect(host.textContent).toContain("voiceCapture.openFailed");
  await act(async () => button("voiceCapture.recheck").click());
  expect(recording).toHaveBeenCalledOnce();
});

it("retains language, setup guidance and playback after a rejected check", async () => {
  ipc
    .mockResolvedValueOnce({ permission: "", languages: { "zh-CN": "!setup" } })
    .mockRejectedValueOnce(Error("offline"))
    .mockResolvedValueOnce({ permission: "", languages: { "zh-CN": "ready" } });
  const clip = new File(["audio"], "voice-note-1s.m4a");
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        initial: { clip, previous: null },
        speech: {
          scope: { owner: "a", account: "b" },
          language: "zh-CN",
          onText: vi.fn(),
        },
        onCancel: vi.fn(),
        onSend: vi.fn(),
      }),
    ),
  );
  await act(async () => button("voiceCapture.recheck").click());
  expect(host.textContent).toContain("voiceCapture.checkFailed");
  expect(host.textContent).toContain("voiceCapture.setup");
  expect(host.querySelector("select")?.value).toBe("zh-CN");
  expect(host.querySelector("[data-voice-message]")).not.toBeNull();
  await act(async () => button("voiceCapture.recheck").click());
  expect(host.textContent).not.toContain("voiceCapture.checkFailed");
  expect(host.textContent).not.toContain("voiceCapture.setup");
});

it.each([false, true])(
  "moves keyboard focus to stop transcription and restores it on cancellation (inline %s)",
  async (restored) => {
    document.body.append(host);
    try {
      speechStart.mockImplementationOnce(() => new Promise(() => {}));
      const clip = new File(["audio"], "voice-note-1s.m4a");
      await act(async () =>
        root.render(
          createElement(VoiceCaptureDialog, {
            initial: { clip, previous: null },
            speech: {
              restored,
              scope: { owner: "a", account: "b" },
              onText: vi.fn(),
            },
            onCancel: vi.fn(),
            onSend: vi.fn(),
          }),
        ),
      );
      const transcribe = button(
        restored ? "voiceCapture.redo" : "voiceCapture.transcribe",
      );
      transcribe.focus();
      await act(async () => transcribe.click());
      expect(document.activeElement).toBe(button("voiceCapture.stopSpeech"));
      await act(async () => button("voiceCapture.stopSpeech").click());
      expect(document.activeElement).toBe(
        button(restored ? "voiceCapture.redo" : "voiceCapture.transcribe"),
      );
    } finally {
      host.remove();
    }
  },
);

it("focuses Record after microphone recovery without starting capture", async () => {
  document.body.append(host);
  try {
    ipc
      .mockResolvedValueOnce({ permission: "microphone", languages: {} })
      .mockResolvedValueOnce(undefined)
      .mockResolvedValueOnce({
        permission: "",
        languages: { "en-US": "ready" },
      });
    recording.mockRejectedValueOnce(
      new DOMException("denied", "NotAllowedError"),
    );
    await act(async () =>
      root.render(
        createElement(VoiceCaptureDialog, {
          speech: {
            scope: { owner: "a", account: "b" },
            auto: false,
            onText: vi.fn(),
          },
          onCancel: vi.fn(),
          onSend: vi.fn(),
        }),
      ),
    );
    const open = button("voiceCapture.openMic");
    open.focus();
    await act(async () => open.click());
    await act(async () => {
      window.dispatchEvent(new Event("focus"));
    });
    expect(document.activeElement).toBe(button("voiceCapture.record"));
    expect(recording).toHaveBeenCalledOnce();
  } finally {
    host.remove();
  }
});

it("does not infer consent to replay after settings from automatic transcription", async () => {
  const file = new File(["audio"], "voice-note-1s.m4a");
  let ready = false;
  ipc.mockImplementation(async (cmd) =>
    cmd === "speech_readiness"
      ? { permission: "", languages: { "zh-CN": ready ? "ready" : "!setup" } }
      : undefined,
  );
  speechStart.mockClear().mockRejectedValueOnce(new Error("!setup"));
  recording.mockImplementation(
    (_signal, start, stopping) =>
      new Promise((resolve) =>
        start(() => {
          stopping();
          resolve(file);
        }),
      ),
  );
  const send = vi.fn();
  const onText = vi.fn();
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        speech: {
          scope: { owner: "a", account: "b" },
          auto: true,
          language: "zh-CN",
          onText,
        },
        onCancel: vi.fn(),
        onSend: send,
      }),
    ),
  );
  await act(async () => button("voiceCapture.stop").click());
  await act(async () => button("voiceCapture.openKeyboard").click());
  ready = true;
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  expect(speechStart).toHaveBeenCalledOnce();
  expect(recording).toHaveBeenCalledOnce();
  expect(onText).not.toHaveBeenCalled();
  expect(send).not.toHaveBeenCalled();
  expect(button("voiceCapture.transcribe").disabled).toBe(false);
  expect(button("voiceCapture.send").disabled).toBe(false);
});

it("does not defer a mid-take request into a different system language", async () => {
  const clip = new File(["audio"], "voice-note-1s.m4a");
  const send = vi.fn();
  speechStart.mockClear();
  recording.mockImplementation(
    (_signal, start, stopping) =>
      new Promise((resolve) =>
        start(() => {
          stopping();
          resolve(clip);
        }),
      ),
  );
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        speech: {
          scope: { owner: "a", account: "b" },
          auto: false,
          language: "system",
          onText: vi.fn(),
        },
        onCancel: vi.fn(),
        onSend: send,
      }),
    ),
  );
  await act(async () => button("voiceCapture.once").click());
  vi.stubGlobal("navigator", { language: "zh-CN" });
  await act(async () => button("voiceCapture.stop").click());
  expect(host.textContent).toContain("voiceCapture.languageChanged");
  expect(speechStart).not.toHaveBeenCalled();
  expect(send).not.toHaveBeenCalled();
  expect(button("voiceCapture.transcribe").disabled).toBe(false);
});

it("keeps setup actionable after a generic failure and restores focus on readiness", async () => {
  document.body.append(host);
  try {
    const clip = new File(["audio"], "voice-note-1s.m4a");
    ipc
      .mockResolvedValueOnce({
        permission: "",
        languages: { "zh-CN": "!setup" },
      })
      .mockResolvedValueOnce({
        permission: "",
        languages: { "zh-CN": "ready" },
      });
    const send = vi.fn();
    const speech = {
      scope: { owner: "a", account: "b" },
      language: "zh-CN",
      onText: vi.fn(),
      captureOrigin: () => () => false,
    };
    await act(async () =>
      root.render(
        createElement(VoiceCaptureDialog, {
          initial: { clip, previous: null },
          speech,
          onCancel: vi.fn(),
          onSend: send,
        }),
      ),
    );
    speechStart.mockClear().mockRejectedValueOnce(Error("temporary failure"));
    await act(async () => button("voiceCapture.transcribe").click());
    expect(button("voiceCapture.openKeyboard")).toBeTruthy();
    expect(host.querySelector("[data-voice-message]")).not.toBeNull();
    expect(button("voiceCapture.send").disabled).toBe(false);
    const check = button("voiceCapture.recheck");
    check.focus();
    await act(async () => check.click());
    expect(document.activeElement).toBe(button("voiceCapture.transcribe"));
    expect(speechStart).toHaveBeenCalledOnce();
    expect(send).not.toHaveBeenCalled();
  } finally {
    host.remove();
  }
});

it("preserves independent speech guidance when microphone access returns after both denials", async () => {
  const clip = new File(["take"], "voice-note-1s.m4a");
  const onSend = vi.fn();
  speechStart.mockClear();
  ipc.mockImplementation(async (cmd) =>
    cmd === "speech_readiness"
      ? { permission: "both", languages: { "en-US": "ready" } }
      : undefined,
  );
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        initial: { clip, previous: null },
        speech: {
          scope: { owner: "a", account: "b" },
          auto: false,
          language: "en-US",
          onText: vi.fn(),
        },
        onCancel: vi.fn(),
        onSend,
      }),
    ),
  );
  expect(button("voiceCapture.openSpeech")).toBeTruthy();
  recording.mockRejectedValueOnce(
    new DOMException("denied", "NotAllowedError"),
  );
  await act(async () => button("voiceCapture.again").click());
  expect(button("voiceCapture.openSpeech")).toBeTruthy();
  await act(async () => button("voiceCapture.openMic").click());
  ipc.mockResolvedValueOnce({
    permission: "speech",
    languages: { "en-US": "ready" },
  });
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  expect(button("voiceCapture.openMic")).toBeUndefined();
  await act(async () => button("voiceCapture.openSpeech").click());
  expect(ipc).toHaveBeenCalledWith("open_speech_settings", {
    target: "speech",
  });
  expect(host.querySelector("[data-voice-message]")).not.toBeNull();
  expect(recording).toHaveBeenCalledOnce();
  expect(speechStart).not.toHaveBeenCalled();
  expect(onSend).not.toHaveBeenCalled();
});

it("labels both actions explicitly when cancelling a live take", async () => {
  const clip = new File(["take"], "voice-note-1s.m4a");
  recording.mockImplementation(
    (_signal, start, stopping) =>
      new Promise((resolve) =>
        start(() => {
          stopping();
          resolve(clip);
        }),
      ),
  );
  const onSend = vi.fn();
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, { onCancel: vi.fn(), onSend }),
    ),
  );
  await act(async () => button("common.cancel").click());
  expect(button("voiceCapture.discard")).toBeTruthy();
  expect(button("common.cancel")).toBeTruthy();
  expect(onSend).not.toHaveBeenCalled();
});

it("retains an es-419 take while showing other available languages and setup", async () => {
  vi.stubGlobal("navigator", { language: "es-419" });
  const clip = new File(["take"], "voice-note-1s.m4a");
  const onSend = vi.fn();
  speechStart.mockClear();
  ipc.mockImplementation(async (cmd) =>
    cmd === "speech_readiness"
      ? {
          permission: "",
          languages: {
            "es-419": "!unsupported",
            "en-US": "ready",
            "zh-CN": "!setup",
          },
        }
      : undefined,
  );
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        initial: { clip, previous: null },
        speech: {
          scope: { owner: "a", account: "b" },
          auto: false,
          language: "system",
          onText: vi.fn(),
        },
        onCancel: vi.fn(),
        onSend,
      }),
    ),
  );
  await act(async () => button("voiceCapture.openKeyboard").click());
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  const select = host.querySelector("select")!;
  expect(select.value).toBe("system");
  expect(select.options[0].text).toContain("Latin America");
  expect(select.options[1].value).toBe("en-US");
  expect(host.querySelector("[data-voice-message]")).not.toBeNull();
  expect(speechStart).not.toHaveBeenCalled();
  expect(onSend).not.toHaveBeenCalled();
});

it("attaches only the selected final transcript and preserves the user's correction on retry", async () => {
  const clip = new File(["recorded audio"], "voice-note-3s.m4a");
  const send = vi.fn().mockResolvedValue(false);
  const speech = {
    scope: { owner: "a", account: "b" },
    onText: vi.fn(() => true),
  };
  speechStart.mockResolvedValueOnce({
    replay: vi.fn(),
    cancel: vi.fn(),
    finish: async () => "final words",
  });
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        speech,
        initial: { clip, previous: null },
        onSend: send,
        onCancel: vi.fn(),
      }),
    ),
  );
  await act(async () => button("voiceCapture.transcribe").click());
  const opt = host.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
  expect(opt.checked).toBe(false);
  await act(async () => opt.click());
  const input = host.querySelector("textarea")!;
  expect(input.value).toBe("final words");
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value",
    )!.set!.call(input, "corrected");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => button("voiceCapture.sendBoth").click());
  expect(send).toHaveBeenCalledExactlyOnceWith(clip, "corrected");
  expect(host.querySelector("textarea")?.value).toBe("corrected");
  await act(async () =>
    host.querySelector<HTMLInputElement>('input[type="checkbox"]')!.click(),
  );
  await act(async () => button("voiceCapture.original").click());
  expect(send).toHaveBeenLastCalledWith(clip);
  await act(async () => button("voiceCapture.discardBoth").click());
  expect(host.textContent).toContain("corrected");
  await act(async () => button("common.cancel").click());
  await act(async () => optAfterCancel());
  function optAfterCancel() {
    host.querySelector<HTMLInputElement>('input[type="checkbox"]')!.click();
  }
  expect(host.querySelector("textarea")?.value).toBe("corrected");
  expect(send).toHaveBeenCalledTimes(2);
  expect(speech.onText).toHaveBeenCalledOnce();
});
it("offers manual text without speech support and blocks an empty caption", async () => {
  const clip = new File(["recorded audio"], "voice-note-3s.webm");
  const send = vi.fn();
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        initial: { clip, previous: null },
        onSend: send,
        onCancel: vi.fn(),
      }),
    ),
  );
  await act(async () =>
    host.querySelector<HTMLInputElement>('input[type="checkbox"]')!.click(),
  );
  const field = host.querySelector("textarea")!;
  expect(field.value).toBe("");
  const bubbled = vi.fn();
  const wrapper = document.createElement("div");
  wrapper.append(host);
  wrapper.addEventListener("keydown", bubbled);
  try {
    for (const key of ["Enter", "ArrowLeft"])
      field.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true }));
    expect(bubbled).toHaveBeenCalledOnce();
    expect(bubbled.mock.calls[0][0].key).toBe("ArrowLeft");
  } finally {
    host.remove();
  }
  expect(button("voiceCapture.sendBoth").disabled).toBe(true);
  expect(send).not.toHaveBeenCalled();
});

it("requires renewed selection when recognition replaces attached words", async () => {
  const clip = new File(["recorded audio"], "voice-note-3s.m4a");
  const send = vi.fn();
  for (const words of ["first", "replacement"])
    speechStart.mockResolvedValueOnce({
      replay: vi.fn(),
      cancel: vi.fn(),
      finish: async () => words,
    });
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        speech: {
          scope: { owner: "a", account: "b" },
          onText: () => true,
          edited: () => false,
        },
        initial: { clip, previous: null },
        onSend: send,
        onCancel: vi.fn(),
      }),
    ),
  );
  await act(async () => button("voiceCapture.transcribe").click());
  const checkbox = () =>
    host.querySelector<HTMLInputElement>('input[type="checkbox"]')!;
  await act(async () => checkbox().click());
  expect(host.querySelector("textarea")?.value).toBe("first");
  await act(async () => button("voiceCapture.redo").click());
  expect(checkbox().checked).toBe(false);
  await act(async () => checkbox().click());
  expect(host.querySelector("textarea")?.value).toBe("replacement");
  expect(send).not.toHaveBeenCalled();
});
it("requires explicit insertion before recognizing over an edited draft and honors composition Escape", async () => {
  const clip = new File(["recorded audio"], "voice-note-3s.m4a");
  const onText = vi.fn(() => true),
    setConfirming = vi.fn(),
    onCancel = vi.fn();
  const speech = {
    scope: { owner: "a", account: "b" },
    restored: true,
    edited: () => true,
    setConfirming,
    onText,
  };
  speechStart
    .mockReset()
    .mockImplementationOnce(async (_scope, _locale, _signal, partial) => {
      partial("pending");
      return {
        replay: vi.fn(),
        cancel: vi.fn(),
        finish: async () => "replacement",
      };
    });
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        speech,
        initial: { clip, previous: null },
        onCancel,
        onSend: vi.fn(),
      }),
    ),
  );
  const redo = async () => act(async () => button("voiceCapture.redo").click());
  const escape = async (isComposing = false) =>
    act(async () => {
      host.querySelector("section")!.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Escape",
          bubbles: true,
          isComposing,
        }),
      );
    });
  await redo();
  expect(setConfirming).toHaveBeenLastCalledWith(true);
  await escape(true);
  expect(button("voiceCapture.insert")).toBeDefined();
  await escape();
  expect(speechStart).not.toHaveBeenCalled();
  await redo();
  await act(async () => button("common.cancel").click());
  expect(speechStart).not.toHaveBeenCalled();
  await redo();
  await act(async () => button("voiceCapture.insert").click());
  expect(onText).toHaveBeenCalledWith(clip, "replacement");
  expect(setConfirming).toHaveBeenLastCalledWith(false);
  await escape();
  expect(onCancel).not.toHaveBeenCalled();
});
it("keeps the recording available after a busy speech service and a stale insertion", async () => {
  const clip = new File(["audio"], "voice-note-3s.m4a");
  const onText = vi.fn(() => false);
  speechStart
    .mockReset()
    .mockRejectedValueOnce(new Error("!busy"))
    .mockResolvedValueOnce({
      replay: vi.fn(),
      cancel: vi.fn(),
      finish: async () => "late",
    });
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        speech: { scope: { owner: "a", account: "b" }, onText },
        initial: { clip, previous: null },
        onCancel: vi.fn(),
        onSend: vi.fn(),
      }),
    ),
  );
  await act(async () => button("voiceCapture.transcribe").click());
  expect(host.textContent).toContain("voiceCapture.busy");
  await act(async () => button("voiceCapture.transcribe").click());
  expect(onText).toHaveBeenCalledWith(clip, "late");
  expect(host.textContent).toContain("voiceCapture.unavailable");
  expect(button("voiceCapture.send").disabled).toBe(false);
});
it("releases a held recording once when the microphone is ready", async () => {
  const release = new AbortController();
  const stop = vi.fn();
  recording.mockImplementation(
    (_signal, ready) => new Promise(() => ready(stop)),
  );
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        speech: {
          scope: { owner: "a", account: "b" },
          release: release.signal,
          onText: vi.fn(),
          auto: false,
        },
        onCancel: vi.fn(),
        onSend: vi.fn(),
      }),
    ),
  );
  await act(async () => release.abort());
  expect(stop).toHaveBeenCalledOnce();
});

it.each(["before", "pending"] as const)(
  "does not start a held recording after release %s speech setup",
  async (mode) => {
    const release = new AbortController();
    const onCancel = vi.fn();
    let reject!: (error: Error) => void;
    speechStart.mockReset().mockImplementation(
      () =>
        new Promise((_, fail) => {
          reject = fail;
        }),
    );
    if (mode === "before") release.abort();
    await act(async () =>
      root.render(
        createElement(VoiceCaptureDialog, {
          onCancel,
          onSend: vi.fn(),
          speech: {
            scope: { owner: "me", account: "peer" },
            language: "en-US",
            onText: vi.fn(),
            release: release.signal,
          },
        }),
      ),
    );
    if (mode === "pending") {
      await act(async () => release.abort());
      await act(async () => reject(new Error("late setup failure")));
    }
    expect(onCancel).toHaveBeenCalledOnce();
    expect(recording).not.toHaveBeenCalled();
    expect(host.textContent).not.toContain("voiceCapture.startFailed");
  },
);

it("keeps scrolled partial words in place and ignores recognizer callbacks after cancellation", async () => {
  const file = new File(["recording"], "voice-note-1s.wav");
  let partial!: (value: string) => void, reject!: (e: Error) => void;
  const onText = vi.fn();
  speechStart
    .mockReset()
    .mockImplementation(async (_scope, _language, _signal, update) => {
      partial = update;
      update("first line");
      return {
        replay: vi.fn(),
        finish: () =>
          new Promise((_, fail) => {
            reject = fail;
          }),
        cancel: vi.fn(),
      };
    });
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        initial: { clip: file, previous: null },
        speech: { scope: { owner: "me", account: "peer" }, onText },
        onCancel: vi.fn(),
        onSend: vi.fn(),
      }),
    ),
  );
  await act(async () => button("voiceCapture.transcribe").click());
  const words = host.querySelector<HTMLElement>("p[tabindex]")!;
  Object.defineProperties(words, {
    scrollHeight: { value: 200 },
    clientHeight: { value: 40 },
  });
  words.scrollTop = 18;
  words.dispatchEvent(new Event("scroll"));
  await act(async () => partial("second line"));
  expect(words.scrollTop).toBe(18);
  words.scrollTop = 157;
  words.dispatchEvent(new Event("scroll"));
  await act(async () => partial("third line"));
  expect(words.scrollTop).toBe(200);
  await act(async () => button("voiceCapture.stopSpeech").click());
  await act(async () => {
    partial("too late");
    reject(new Error("stale"));
  });
  expect(host.textContent).not.toContain("too late");
  expect(host.textContent).not.toContain("voiceCapture.unavailable");
  expect(onText).not.toHaveBeenCalled();
});

it("restores a linked transcript when a retake produces no clip", async () => {
  const file = new File(["audio"], "voice-note-2s.m4a");
  const reviewTake = vi.fn((clip: File | null) => !!clip);
  recording.mockResolvedValueOnce(null);
  await act(async () =>
    root.render(
      createElement(VoiceCaptureDialog, {
        initial: { clip: file, previous: null },
        speech: {
          scope: { owner: "me", account: "peer" },
          reviewTake,
          onText: vi.fn(),
        },
        onCancel: vi.fn(),
        onSend: vi.fn(),
      }),
    ),
  );
  await act(async () => button("voiceCapture.again").click());
  expect(reviewTake.mock.calls).toEqual([[null], [file]]);
  expect(host.textContent).toContain("voiceCapture.failed");
});

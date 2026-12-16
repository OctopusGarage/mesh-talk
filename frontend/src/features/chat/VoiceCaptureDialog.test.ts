// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { VoiceCaptureDialog } from "./VoiceCaptureDialog";
const recording = vi.hoisted(() => vi.fn());
vi.mock("./attachments/voiceRecording", () => ({ recordVoiceClip: recording }));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
vi.mock("./mediaFile", () => ({ useFileObjectUrl: () => null }));
const host = document.createElement("div");
let root = createRoot(host);
afterEach(async () => {
  await act(async () => root.unmount());
  root = createRoot(host);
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
  const create = vi.fn(() => "blob:voice");
  const revoke = vi.fn();
  Object.defineProperty(URL, "createObjectURL", {
    configurable: true,
    value: create,
  });
  Object.defineProperty(URL, "revokeObjectURL", {
    configurable: true,
    value: revoke,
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

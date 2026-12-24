// @vitest-environment jsdom
import { act, createElement, useState } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { useVoiceDraft, type VoicePanel } from "./useVoiceDraft";
vi.mock("@/lib/platform", async (importOriginal) => ({
  ...(await importOriginal<typeof import("@/lib/platform")>()),
  isMacOverlay: () => true,
}));
let cleanup: () => void;
afterEach(() => {
  cleanup?.();
  vi.unstubAllGlobals();
});
function draft() {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const editor = { current: null as HTMLTextAreaElement | null };
  const revision = { current: 0 };
  const clip = new File(["take"], "take.wav");
  let live = true;
  const panel: VoicePanel = {
    scope: { owner: "local", account: "a" },
    current: () => live,
    onCancel: vi.fn(),
    onSend: vi.fn(async () => true),
    captureRevision: () => () => live,
    restoreDetached: vi.fn(),
  };
  let voice!: ReturnType<typeof useVoiceDraft>;
  let show!: (value: boolean) => void;
  function Harness() {
    const [visible, setVisible] = useState(false);
    show = setVisible;
    const [text, change] = useState("one three");
    voice = useVoiceDraft(
      visible ? panel : undefined,
      () => setVisible(true),
      editor,
      text,
      revision,
      change,
      false,
    );
    return createElement("textarea", {
      ref: editor,
      value: text,
      readOnly: true,
    });
  }
  act(() => root.render(createElement(Harness)));
  cleanup = () => {
    act(() => root.unmount());
    host.remove();
  };
  const field = editor.current!;
  field.setSelectionRange(0, 3);
  return {
    field,
    clip,
    panel,
    revision,
    show,
    retire: () => {
      live = false;
    },
    get voice() {
      return voice;
    },
    get speech() {
      return voice.panel!.speech!;
    },
  };
}
it("inserts after a selection, replaces the same take and undoes only that take", () => {
  const d = draft();
  act(() => {
    expect(d.voice.start()).toBe(true);
  });
  const current = d.speech.captureOrigin();
  expect(current()).toBe(true);
  act(() => {
    expect(d.speech.onText(d.clip, "too")).toBe(true);
  });
  expect(d.field.value).toBe("one too three");
  expect(d.field.selectionStart).toBe(7);
  expect(d.voice.review).toBe(d.clip);
  expect(d.voice.isTranscript(d.clip)).toBe(true);
  act(() => {
    d.speech.onText(d.clip, "two");
  });
  expect(d.field.value).toBe("one two three");
  expect(d.speech.edited()).toBe(false);
  act(() => {
    expect(
      d.voice.undo(
        new KeyboardEvent("keydown", { metaKey: true, code: "KeyZ" }),
      ),
    ).toBe(true);
  });
  expect(d.field.value).toBe("one three");
  expect(d.speech.edited()).toBe(true);
});
it("rejects stale recognition and restores focus only for the current owner", () => {
  const d = draft();
  act(() => d.show(true));
  d.speech.snapshot();
  const valid = d.speech.captureOrigin();
  d.revision.current++;
  expect(valid()).toBe(false);
  expect(d.speech.onText(d.clip, "late")).toBe(false);
  d.voice.panel!.onCancel();
  expect(document.activeElement).toBe(d.field);
  d.field.blur();
  d.speech.snapshot();
  d.retire();
  expect(d.speech.onText(d.clip, "other account")).toBe(false);
  d.voice.panel!.onCancel();
  expect(document.activeElement).not.toBe(d.field);
  expect(d.field.value).toBe("one three");
});
it("retains a rejected take across reopening and clears its transcript only after send", async () => {
  const d = draft();
  act(() => {
    d.voice.start();
  });
  act(() => {
    d.speech.onText(d.clip, "two");
  });
  vi.mocked(d.panel.onSend).mockResolvedValueOnce(false);
  await act(async () => {
    expect(await d.voice.panel!.onSend(d.clip)).toBe(false);
  });
  expect(d.field.value).toBe("one two three");
  act(() => d.show(false));
  d.panel.initial = { clip: d.clip, previous: null };
  act(() => d.show(true));
  expect(d.speech.restored).toBe(true);
  expect(d.voice.review).toBe(d.clip);
  await act(async () => {
    expect(await d.voice.panel!.onSend(d.clip, "caption")).toBe(true);
  });
  expect(d.field.value).toBe("one three");
  expect(d.panel.onSend).toHaveBeenLastCalledWith(d.clip, "caption");
});
it("restores the draft when the recording is replaced", () => {
  const d = draft();
  act(() => {
    d.voice.start();
  });
  act(() => {
    d.speech.onText(d.clip, "two");
  });
  act(() => {
    expect(d.speech.reviewTake(new File([], "next.wav"))).toBe(false);
  });
  expect(d.field.value).toBe("one three");
  expect(d.voice.review).toBeNull();
});

it.each(["keyup", "blur"])("ends the held microphone gesture on %s", (kind) => {
  const d = draft();
  const shortcut = new KeyboardEvent("keydown", {
    code: "KeyM",
    ctrlKey: true,
    shiftKey: true,
    cancelable: true,
  });
  expect(d.voice.start(shortcut)).toBe(false);
  d.field.focus();
  act(() => {
    expect(d.voice.start(shortcut)).toBe(true);
  });
  expect(shortcut.defaultPrevented).toBe(true);
  const release = d.speech.release!;
  window.dispatchEvent(new KeyboardEvent("keyup", { code: "KeyQ" }));
  expect(release.aborted).toBe(false);
  window.dispatchEvent(new KeyboardEvent(kind, { code: "KeyM" }));
  expect(release.aborted).toBe(true);
});

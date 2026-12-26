// @vitest-environment jsdom
import "@/lib/i18n";
import { act, createElement as h, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { Composer } from "./Composer";
import type { useVoiceDraft } from "./useVoiceDraft";

const capture = vi.hoisted(() => ({
  panel: undefined as ReturnType<typeof useVoiceDraft>["panel"],
  result: "",
}));
vi.mock("@/lib/platform", async (original) => ({
  ...(await original<typeof import("@/lib/platform")>()),
  isMacOverlay: () => true,
}));
vi.mock("./chatViews", async (original) => ({
  ...(await original<typeof import("./chatViews")>()),
  VoiceCaptureDialog: (props: ReturnType<typeof useVoiceDraft>["panel"]) => {
    capture.panel = props;
    return null;
  },
}));
vi.mock("./useConversationTranslation", async () => {
  const { createContext } = await import("react");
  return {
    TranslationContext: createContext({
      scope: "chat",
      provider: "google",
      target: "en",
      manual_draft: true,
      visible: true,
    }),
    useMessageTranslation: (_id: string, input: string) => ({
      result:
        input && capture.result
          ? { status: 0, text: capture.result }
          : undefined,
      request: vi.fn(),
    }),
  };
});
vi.mock("./ConversationTranslation", () => ({ DraftTranslation: () => null }));
const send = vi.fn(() => true),
  cancel = vi.fn(),
  change = vi.fn();
function View() {
  const [recording, open] = useState(false);
  return h(Composer, {
    onSend: send,
    onDraftChange: change,
    placeholder: "Message",
    mentionNames: [],
    initialDraft: "hello",
    onVoice: () => open(true),
    voicePanel: recording
      ? {
          scope: { owner: "me", account: "mine" },
          current: () => true,
          onCancel() {
            cancel();
            open(false);
          },
          onSend: async () => true,
          captureRevision: () => () => true,
        }
      : undefined,
  });
}
let root: Root, host: HTMLDivElement, field: HTMLTextAreaElement;
beforeEach(async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  capture.result = "";
  capture.panel = undefined;
  send.mockClear();
  change.mockClear();
  cancel.mockClear();
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
  await act(async () => root.render(h(View)));
  field = host.querySelector("textarea")!;
  field.focus();
  field.setSelectionRange(5, 5);
});
afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});
const shortcut = async (
  code: string,
  options: KeyboardEventInit = { ctrlKey: true, shiftKey: true },
) => {
  const event = new KeyboardEvent("keydown", {
    code,
    bubbles: true,
    cancelable: true,
    ...options,
  });
  await act(async () => {
    field.dispatchEvent(event);
  });
  expect(event.defaultPrevented).toBe(true);
};
it.each(["undo", "send"])(
  "retains the text preceding a voice transcript on %s",
  async (action) => {
    await shortcut("KeyM");
    const speech = capture.panel!.speech!;
    window.dispatchEvent(new KeyboardEvent("keyup", { code: "KeyM" }));
    expect(speech.release?.aborted).toBe(true);
    const clip = new File(["take"], "take.wav");
    await act(async () => {
      expect(speech.onText(clip, "there")).toBe(true);
    });
    expect(field.value).toBe("hello there");
    expect(change).toHaveBeenCalledWith("hello there");
    if (action === "undo") {
      await shortcut("KeyZ", { metaKey: true });
      expect(field.value).toBe("hello");
      expect(send).not.toHaveBeenCalled();
    } else {
      await act(async () =>
        host
          .querySelector<HTMLButtonElement>('[data-testid="composer-send"]')!
          .click(),
      );
      expect(send).toHaveBeenCalledWith("hello there");
      expect(cancel).toHaveBeenCalledOnce();
      expect(field.value).toBe("");
    }
  },
);
it("waits for a requested translation and applies its result without submitting", async () => {
  await shortcut("KeyL");
  await shortcut("Enter", { key: "Enter" });
  expect(send).not.toHaveBeenCalled();
  capture.result = "bonjour";
  await act(async () => root.render(h(View)));
  expect(field.value).toBe("bonjour");
  expect(change).toHaveBeenLastCalledWith("bonjour");
});

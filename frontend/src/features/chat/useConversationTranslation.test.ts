// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { invoke } from "@tauri-apps/api/core";
import {
  TranslationContext,
  useConversationTranslation,
  useMessageTranslation,
} from "./useConversationTranslation";

vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@/lib/platform", () => ({ isMacOverlay: () => true }));
vi.mock("@/store/appLock", () => ({ useAppLock: () => false }));

function Row() {
  const { ref, result } = useMessageTranslation("same-id", "明天见");
  return createElement("span", { ref }, result?.text);
}
function Chat({ peer }: { peer: string }) {
  const value = useConversationTranslation({
    owner: "local",
    account: "account",
    generation: 1,
    peer,
  });
  return createElement(
    TranslationContext.Provider,
    { value },
    createElement("button", { onClick: value?.toggle }, String(value?.enabled)),
    createElement(Row),
  );
}

it("waits for visibility, ignores a retired peer's completion and restores only acknowledged settings", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  let visible!: () => void;
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      constructor(callback: (rows: { isIntersecting: boolean }[]) => void) {
        visible = () => callback([{ isIntersecting: true }]);
      }
      observe() {}
      disconnect() {}
    },
  );
  const host = document.createElement("div");
  const root = createRoot(host);
  let resolve!: (v: unknown) => void;
  const pending = new Promise((r) => {
    resolve = r;
  });
  const ipc = vi.mocked(invoke);
  ipc
    .mockResolvedValueOnce(true)
    .mockReturnValueOnce(pending)
    .mockResolvedValueOnce(false)
    .mockResolvedValueOnce(true)
    .mockResolvedValueOnce([0, "See you tomorrow"]);
  try {
    await act(async () => root.render(createElement(Chat, { peer: "a" })));
    expect(ipc).toHaveBeenCalledTimes(1);
    await act(async () => visible());
    expect(ipc).toHaveBeenLastCalledWith(
      "translate_message",
      expect.objectContaining({ peer: "a", text: "明天见" }),
    );
    await act(async () => root.render(createElement(Chat, { peer: "b" })));
    await act(async () => resolve([0, "stale"]));
    expect(host.textContent).toBe("false");
    await act(async () => host.querySelector("button")!.click());
    expect(ipc).toHaveBeenLastCalledWith(
      "conversation_translation",
      expect.objectContaining({ peer: "b", enabled: true }),
    );
    await act(async () => visible());
    expect(host.textContent).toBe("trueSee you tomorrow");
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

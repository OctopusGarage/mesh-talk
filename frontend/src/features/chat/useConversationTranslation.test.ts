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
vi.mock("@/lib/platform", () => ({ isTauri: () => true }));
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
    createElement(
      "button",
      { onClick: () => value?.update({ enabled: true }) },
      String(value?.enabled),
    ),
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
  const policy = {
    target: "en",
    direction: "both",
    preview: false,
    inherited: false,
  };
  const ipc = vi.mocked(invoke);
  ipc
    .mockResolvedValueOnce({ ...policy, enabled: true })
    .mockReturnValueOnce(pending)
    .mockResolvedValueOnce({ ...policy, enabled: false })
    .mockResolvedValueOnce({ ...policy, enabled: true })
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
      expect.objectContaining({
        peer: "b",
        policy: {
          ...{ target: "en", direction: "both", preview: false },
          enabled: true,
        },
      }),
    );
    await act(async () => visible());
    expect(host.textContent).toBe("trueSee you tomorrow");
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("debounces drafts, drops stale translations after a target change and cancels a pending preview", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  const ipc = vi.mocked(invoke).mockReset();
  const host = document.createElement("div");
  const root = createRoot(host);
  const scope = JSON.stringify({
    owner: "u",
    account: "a",
    peer: "group:test",
    generation: 1,
  });
  function Preview({ text }: { text: string }) {
    return createElement(
      "span",
      null,
      useMessageTranslation("draft", text, true, true).result?.text,
    );
  }
  const render = (text: string, target = "en", preview = true) =>
    root.render(
      createElement(
        TranslationContext.Provider,
        {
          value: {
            scope,
            target,
            enabled: false,
            preview,
            visible: true,
            direction: "both",
            inherited: false,
            saving: false,
            failed: false,
            update: async () => {},
            recent: [],
            missing: false,
            markMissing: vi.fn(),
            installation: 0,
            prepared: vi.fn(),
            retryLoad: undefined,
            retrySave: undefined,
          },
        },
        createElement(Preview, { text }),
      ),
    );
  let finish!: (v: unknown) => void;
  ipc
    .mockReturnValueOnce(
      new Promise((resolve) => {
        finish = resolve;
      }),
    )
    .mockResolvedValueOnce([0, "こんにちは"]);
  try {
    await act(async () => render("明"));
    await act(async () => vi.advanceTimersByTimeAsync(300));
    await act(async () => render("明天"));
    await act(async () => vi.advanceTimersByTimeAsync(449));
    expect(ipc).not.toHaveBeenCalled();
    await act(async () => vi.advanceTimersByTimeAsync(1));
    expect(ipc).toHaveBeenCalledWith(
      "translate_message",
      expect.objectContaining({ text: "明天", target: "en" }),
    );
    await act(async () => render("你好", "ja"));
    await act(async () => finish([0, "tomorrow"]));
    expect(host.textContent).toBe("");
    await act(async () => vi.advanceTimersByTimeAsync(450));
    expect(host.textContent).toBe("こんにちは");
    await act(async () => render("private", "ja", false));
    await act(async () => vi.advanceTimersByTimeAsync(500));
    expect(host.textContent).toBe("");
    expect(ipc).toHaveBeenCalledTimes(2);
  } finally {
    act(() => root.unmount());
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
});

it("limits automatic translation to the selected side and allows manual translation on the other side", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      constructor(
        private notify: (entries: { isIntersecting: boolean }[]) => void,
      ) {}
      observe() {
        this.notify([{ isIntersecting: true }]);
      }
      disconnect() {}
    },
  );
  const ipc = vi
    .mocked(invoke)
    .mockReset()
    .mockResolvedValue([0, "translated"]);
  const host = document.createElement("div");
  const root = createRoot(host);
  function Message({ mine }: { mine: boolean }) {
    const tx = useMessageTranslation(
      String(mine),
      mine ? "sent" : "received",
      mine,
    );
    return createElement(
      "button",
      { onClick: () => tx.request(true) },
      createElement("span", { ref: tx.ref }, tx.result?.text),
    );
  }
  try {
    await act(async () =>
      root.render(
        createElement(
          TranslationContext.Provider,
          {
            value: {
              scope: "{}",
              target: "zh",
              enabled: true,
              preview: false,
              visible: true,
              direction: "incoming",
              inherited: true,
              saving: false,
              failed: false,
              update: async () => {},
              recent: [],
              missing: false,
              markMissing: vi.fn(),
              installation: 0,
              prepared: vi.fn(),
              retryLoad: undefined,
              retrySave: undefined,
            },
          },
          createElement(Message, { mine: true }),
          createElement(Message, { mine: false }),
        ),
      ),
    );
    expect(ipc).toHaveBeenCalledTimes(1);
    expect(ipc).toHaveBeenCalledWith(
      "translate_message",
      expect.objectContaining({ text: "received", target: "zh" }),
    );
    await act(async () => host.querySelector("button")!.click());
    expect(ipc).toHaveBeenLastCalledWith(
      "translate_message",
      expect.objectContaining({ text: "sent", target: "zh" }),
    );
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

vi.mock("@/store/auth", () => ({
  useAuth: (pick: (state: unknown) => unknown) =>
    pick({ user: { id: "local" }, generation: 1 }),
}));
vi.mock("@/store/chat", () => ({
  useChat: (pick: (state: unknown) => unknown) =>
    pick({ myAccountId: "account" }),
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: "en" } }),
}));

it("keeps the acknowledged target on download cancellation and updates an inheriting chat after a default change", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const { TranslationDefaults } = await import("./ConversationTranslation");
  const ipc = vi.mocked(invoke).mockReset();
  let target = "en";
  const writes: string[] = [];
  ipc.mockImplementation(async (command, args) => {
    const input = args as {
      mode: number;
      peer: string;
      policy?: { target: string };
    };
    if (command === "translate_message")
      return input.mode === 1
        ? [0, JSON.stringify({ en: true, ja: false, zh: true })]
        : [3, ""];
    if (input.policy) {
      writes.push(input.peer);
      target = input.policy.target;
    }
    return {
      enabled: false,
      direction: "both",
      target,
      inherited: input.peer !== "defaults",
      preview: false,
    };
  });
  function Inheriting() {
    const state = useConversationTranslation({
      owner: "local",
      account: "account",
      peer: "bob",
      generation: 1,
    });
    return createElement("output", null, state?.target);
  }
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () =>
      root.render(
        createElement(
          "div",
          null,
          createElement(TranslationDefaults),
          createElement(Inheriting),
        ),
      ),
    );
    const select = host.querySelector<HTMLSelectElement>(
      "select:not([data-testid])",
    )!;
    const change = async (value: string) =>
      act(async () => {
        select.value = value;
        select.dispatchEvent(new Event("change", { bubbles: true }));
      });
    expect(select.options.length).toBe(3);
    await change("ja");
    expect(select.value).toBe("en");
    expect(writes).toEqual([]);
    expect(host.querySelector('[role="alert"]')).toBeTruthy();
    await act(async () =>
      host.querySelector<HTMLButtonElement>('[role="alert"] button')!.click(),
    );
    expect(
      ipc.mock.calls.filter(
        ([cmd, args]) =>
          cmd === "translate_message" && (args as { mode: number }).mode === 2,
      ),
    ).toHaveLength(2);
    expect(writes).toEqual([]);
    await change("zh");
    expect(writes).toEqual(["defaults"]);
    expect(host.querySelector("output")?.textContent).toBe("zh");
    expect(host.querySelector('[role="alert"]')).toBeNull();
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("retires an in-flight Google result when the same chat returns to local translation", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      constructor(
        private notify: (entries: { isIntersecting: boolean }[]) => void,
      ) {}
      observe() {
        this.notify([{ isIntersecting: true }]);
      }
      disconnect() {}
    },
  );
  const host = document.createElement("div");
  const root = createRoot(host);
  let finish!: (value: unknown) => void;
  const pending = new Promise((resolve) => {
    finish = resolve;
  });
  const ipc = vi.mocked(invoke).mockReset();
  const policy = {
    target: "en",
    direction: "both",
    preview: false,
    inherited: false,
    native_available: true,
  };
  ipc
    .mockResolvedValueOnce({ ...policy, enabled: true, provider: "google" })
    .mockReturnValueOnce(pending)
    .mockResolvedValueOnce({ ...policy, enabled: false, provider: "system" })
    .mockResolvedValueOnce({ ...policy, enabled: true, provider: "system" })
    .mockResolvedValueOnce([0, "Local result"]);
  function ChatWithService() {
    const value = useConversationTranslation({
      owner: "u",
      account: "a",
      generation: 1,
      peer: "bob",
    });
    return createElement(
      TranslationContext.Provider,
      { value },
      createElement("button", {
        onClick: () =>
          value?.update(
            value.provider === "google"
              ? { provider: "system", enabled: false }
              : { enabled: true },
          ),
      }),
      createElement(Row),
    );
  }
  try {
    await act(async () => root.render(createElement(ChatWithService)));
    expect(ipc).toHaveBeenLastCalledWith(
      "translate_message",
      expect.objectContaining({ online: { peer: "bob", purpose: "incoming" } }),
    );
    await act(async () => host.querySelector("button")!.click());
    await act(async () => host.querySelector("button")!.click());
    await act(async () => finish([0, "Old Google result"]));
    expect(host.textContent).toBe("Local result");
    expect(ipc.mock.calls[ipc.mock.calls.length - 1]?.[1]).not.toHaveProperty(
      "online",
    );
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

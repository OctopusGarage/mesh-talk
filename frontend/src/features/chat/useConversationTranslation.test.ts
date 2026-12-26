import { precedingText } from "./translationQueue";
// @vitest-environment jsdom
import { act, createElement, useContext } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import {
  useTranslationSession,
  type TranslationCache,
} from "./translationSession";
import { TranslationSessionProvider } from "./TranslationSessionProvider";
import { invoke } from "@tauri-apps/api/core";
import {
  TranslationContext,
  nativeRequest,
  useConversationTranslation,
  useComparison,
  useMessageTranslation,
} from "./useConversationTranslation";

vi.mock("./SettingsDialog", () => ({
  SettingsDialog: ({
    initialTarget,
    onCloseAutoFocus,
    onOpenChange,
  }: {
    initialTarget: { controlId: string };
    onCloseAutoFocus: (event: Event) => void;
    onOpenChange: (open: boolean) => void;
  }) =>
    createElement(
      "button",
      {
        "data-settings": initialTarget.controlId,
        onClick: () => {
          onOpenChange(false);
          onCloseAutoFocus(new Event("close", { cancelable: true }));
        },
      },
      "close settings",
    ),
}));
vi.mock("@tauri-apps/api/core", () => ({ invoke: vi.fn() }));
vi.mock("@/lib/platform", async (original) => ({
  ...(await original<typeof import("@/lib/platform")>()),
  isTauri: () => true,
}));
const lock = vi.hoisted(() => ({ locked: false }));
vi.mock("@/store/appLock", () => ({ useAppLock: () => lock.locked }));

function Preview({
  view,
  apply,
}: {
  view: typeof import("./ConversationTranslation").DraftTranslation;
  apply: (v: string) => void;
}) {
  const tx = useMessageTranslation("draft", "早上好", true, "draft");
  return createElement(view, { tx, text: "早上好", apply });
}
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
      useMessageTranslation("draft", text, true, "draft").result?.text,
    );
  }
  const prepared = vi.fn();
  const render = (
    text: string,
    target = "en",
    preview = true,
    installation = 0,
  ) =>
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
            attempted: undefined,
            update: async () => {},
            recent: [],
            missing: false,
            markMissing: vi.fn(),
            installation,
            provider: "google",
            prepared,
            picking: false,
            pickingDraft: false,
            pickerReturn: { current: undefined },
            relayReturn: { current: undefined },
            editingRelay: false,
            editorSlot: "relay",
            editRelay: vi.fn(),
            preferred: undefined,
            pickPreferred: vi.fn(),
            pickTarget: vi.fn(),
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
    // Installing an Apple comparison language must not re-upload a pending Google draft.
    await act(async () => render("明天", "en", true, 1));
    await act(async () => vi.advanceTimersByTimeAsync(500));
    expect(ipc).toHaveBeenCalledTimes(1);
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
              attempted: undefined,
              update: async () => {},
              recent: [],
              missing: false,
              markMissing: vi.fn(),
              installation: 0,
              prepared: vi.fn(),
              picking: false,
              pickingDraft: false,
              pickerReturn: { current: undefined },
              relayReturn: { current: undefined },
              editingRelay: false,
              editorSlot: "relay",
              editRelay: vi.fn(),
              preferred: undefined,
              pickPreferred: vi.fn(),
              pickTarget: vi.fn(),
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
vi.mock("react-i18next", async (original) => ({
  ...(await original<typeof import("react-i18next")>()),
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

it("only prepares a missing draft language pair after approval and keeps the draft through cancellation", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  const ipc = vi
    .mocked(invoke)
    .mockReset()
    .mockResolvedValueOnce({
      provider: "system",
      native_available: true,
      enabled: false,
      preview: true,
      target: "en",
      direction: "both",
      inherited: false,
    })
    .mockResolvedValueOnce([2, ""])
    .mockResolvedValueOnce([2, ""])
    .mockResolvedValueOnce([2, ""])
    .mockResolvedValueOnce([0, "Good morning"]);
  const { DraftTranslation } = await import("./ConversationTranslation");
  const apply = vi.fn();
  let otherLanguageInstalled!: () => void;
  function Editor() {
    const value = useConversationTranslation({
      owner: "u",
      account: "a",
      peer: "bob",
      generation: 1,
    });
    if (value) otherLanguageInstalled = value.prepared;
    return createElement(
      TranslationContext.Provider,
      { value },
      createElement(Preview, { view: DraftTranslation, apply }),
    );
  }
  const host = document.createElement("div");
  const root = createRoot(host);
  document.body.append(host);
  try {
    await act(async () => root.render(createElement(Editor)));
    await act(async () => vi.advanceTimersByTimeAsync(450));
    expect(ipc).toHaveBeenLastCalledWith(
      "translate_message",
      expect.objectContaining({ mode: 0 }),
    );
    host.querySelector("button")!.focus();
    for (let n = 0; n < 2; n++) {
      expect(host.querySelector("button")?.textContent).toBe(
        "translation.download",
      );
      await act(async () => host.querySelector("button")!.click());
      await act(async () => vi.advanceTimersByTimeAsync(450));
      expect(document.activeElement).toBe(host.querySelector("button"));
      expect(ipc).toHaveBeenLastCalledWith(
        "translate_message",
        expect.objectContaining({ mode: 2, text: "早上好", target: "en" }),
      );
      if (n === 0) {
        await act(async () => otherLanguageInstalled());
        await act(async () => vi.advanceTimersByTimeAsync(450));
        expect(ipc).toHaveBeenLastCalledWith(
          "translate_message",
          expect.objectContaining({ mode: 0 }),
        );
        host.querySelector("button")!.focus();
      }
    }
    expect(host.textContent).toContain("Good morning");
    expect(apply).not.toHaveBeenCalled();
    await act(async () => host.querySelector("button")!.click());
    expect(apply).toHaveBeenCalledWith("Good morning");
  } finally {
    act(() => root.unmount());
    host.remove();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
});

it("keeps hidden results across row remounts and scopes missing language warnings to affected messages", async () => {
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
    .mockImplementation(async (cmd, args) => {
      if (cmd === "conversation_translation")
        return {
          enabled: true,
          target: "en",
          preview: false,
          direction: "both",
          provider: "system",
        };
      return (args as { text: string }).text === "hola"
        ? [2, ""]
        : [0, "Hello"];
    });
  function Message({ id }: { id: string }) {
    const tx = useMessageTranslation(id, id);
    return createElement(
      "button",
      { id, onClick: () => tx.request(false) },
      createElement("span", { ref: tx.ref }, tx.result?.text),
    );
  }
  function List({ row }: { row: boolean }) {
    const value = useConversationTranslation({
      owner: "u",
      account: "a",
      generation: 1,
      peer: "bob",
    });
    return createElement(
      TranslationContext.Provider,
      { value },
      createElement("output", null, String(value?.missing)),
      createElement(Message, { id: "hola" }),
      row && createElement(Message, { id: "你好" }),
    );
  }
  const host = document.createElement("div");
  const root = createRoot(host);
  const render = (row: boolean | null) =>
    act(async () =>
      root.render(
        createElement(
          TranslationSessionProvider,
          { owner: "u", account: "a", generation: 1 },
          row === null ? createElement("aside") : createElement(List, { row }),
        ),
      ),
    );
  try {
    await render(false);
    expect(host.textContent).toBe("true");
    await render(true);
    expect(host.textContent).toBe("trueHello");
    await act(async () => host.querySelectorAll("button")[1].click());
    await render(null);
    await render(false);
    await render(true);
    expect(host.textContent).toBe("true");
    expect(ipc).toHaveBeenCalledTimes(5);
    await act(async () => host.querySelector("button")!.click());
    expect(host.textContent).toBe("false");
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("keeps language retry focused after failure and returns to the target when the inventory recovers", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const { TranslationDefaults } = await import("./ConversationTranslation");
  vi.mocked(invoke)
    .mockReset()
    .mockResolvedValueOnce({
      enabled: false,
      target: "en",
      direction: "both",
      preview: false,
      provider: "system",
    })
    .mockResolvedValueOnce([3, ""])
    .mockResolvedValueOnce([0, "{}"])
    .mockResolvedValueOnce([0, '{"en":true,"ja":true}']);
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(TranslationDefaults)));
    const button = host.querySelector<HTMLButtonElement>(
      '[role="alert"] button',
    )!;
    button.focus();
    await act(async () => button.click());
    expect(document.activeElement).toBe(button);
    await act(async () => button.click());
    expect(document.activeElement).toBe(host.querySelectorAll("select")[1]);
    expect(host.querySelector('[role="alert"]')).toBeNull();
  } finally {
    act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
  }
});

it("invalidates a failed local preview decision before inherited Google settings can reuse it", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  let provider = "system";
  const ipc = vi
    .mocked(invoke)
    .mockReset()
    .mockImplementation(async (_cmd, args) => {
      const input = args as { peer: string; policy?: { provider?: string } };
      if (input.policy) {
        if (input.peer !== "defaults") throw new Error("save failed");
        provider = input.policy.provider!;
      }
      return {
        provider,
        enabled: false,
        preview: false,
        direction: "both",
        target: "en",
        inherited: input.peer !== "defaults",
      };
    });
  let chat!: NonNullable<ReturnType<typeof useConversationTranslation>>;
  let defaults!: typeof chat;
  function Screen() {
    const user = { owner: "local", account: "a", generation: 1 };
    defaults = useConversationTranslation({ ...user, peer: "defaults" })!;
    chat = useConversationTranslation({ ...user, peer: "bob" })!;
    return null;
  }
  const root = createRoot(document.createElement("div"));
  try {
    await act(async () => root.render(createElement(Screen)));
    await act(async () => chat.update({ preview: true }));
    const stale = chat.retrySave!;
    expect(stale).toBeTypeOf("function");
    await act(async () => defaults.update({ provider: "google" }));
    expect(chat.provider).toBe("google");
    expect(chat.preview).toBe(false);
    expect(chat.retrySave).toBeUndefined();
    ipc.mockClear();
    await act(async () => stale());
    expect(ipc).not.toHaveBeenCalled();
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("retries only the initiating manual message when the unsupported target is corrected", async () => {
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
    .mockImplementation(async (cmd, args) => {
      const input = args as { target: string; policy?: { target: string } };
      if (cmd === "conversation_translation")
        return {
          enabled: false,
          preview: false,
          provider: "google",
          target: input.policy?.target ?? "en",
          direction: "both",
        };
      return input.target === "en" ? [4, ""] : [0, "Bonjour"];
    });
  function Item({ id }: { id: string }) {
    const tx = useMessageTranslation(id, id);
    return createElement(
      "button",
      {
        onClick: () =>
          tx.result?.status === 4 ? tx.changeTarget() : tx.request(true),
      },
      createElement("span", { ref: tx.ref }, tx.result?.text),
    );
  }
  let settings!: NonNullable<ReturnType<typeof useConversationTranslation>>;
  function List() {
    const value = useConversationTranslation({
      owner: "u",
      account: "a",
      generation: 1,
      peer: "bob",
    });
    if (value) settings = value;
    return createElement(
      TranslationContext.Provider,
      { value },
      createElement(Item, { id: "first" }),
      createElement(Item, { id: "second" }),
      value?.picking &&
        createElement("button", {
          onClick: () => value.update({ target: "fr" }),
        }),
    );
  }
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(List)));
    for (const i of [0, 0, 2])
      await act(async () => host.querySelectorAll("button")[i].click());
    expect(host.textContent).toBe("Bonjour");
    expect(ipc).toHaveBeenLastCalledWith(
      "translate_message",
      expect.objectContaining({ target: "fr", text: "first", mode: 0 }),
    );
    expect(ipc).toHaveBeenCalledTimes(4);
    expect(ipc).toHaveBeenLastCalledWith(
      "translate_message",
      expect.objectContaining({ online: { purpose: "manual", peer: "bob" } }),
    );
    await act(async () => settings.pickTarget(false));
    ipc.mockClear();
    await act(async () => settings.update({ target: "en" }));
    await act(async () => settings.update({ target: "fr" }));
    expect(host.textContent).toBe("");
    expect(ipc.mock.calls.map(([name]) => name)).toEqual([
      "conversation_translation",
      "conversation_translation",
    ]);
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

it.each([{ target: "ja" }, { direction: "incoming" as const }])(
  "identifies and retries the exact rejected change %o",
  async (patch) => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const policy = {
      enabled: false,
      target: "en",
      direction: "both",
      preview: false,
      provider: "system",
    };
    const ipc = vi
      .mocked(invoke)
      .mockReset()
      .mockResolvedValueOnce(policy)
      .mockRejectedValueOnce(new Error("busy"))
      .mockResolvedValueOnce({ ...policy, ...patch });
    let state!: NonNullable<ReturnType<typeof useConversationTranslation>>;
    function Chat() {
      state = useConversationTranslation({
        owner: "u",
        account: "a",
        peer: "bob",
        generation: 1,
      })!;
      return null;
    }
    const root = createRoot(document.createElement("div"));
    try {
      await act(async () => root.render(createElement(Chat)));
      await act(async () => state.update(patch));
      expect(state.attempted).toEqual(patch);
      expect(state).toMatchObject(policy);
      await act(async () => state.retrySave!());
      expect(ipc.mock.calls[2]).toEqual(ipc.mock.calls[1]);
      expect(state).toMatchObject(patch);
      expect(state.failed).toBe(false);
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
    }
  },
);

it("reuses only exact unlocked session results across full page unmounts, including an in-flight Google request", async () => {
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
  let finish!: (result: [number, string]) => void;
  const first = new Promise<[number, string]>((resolve) => {
    finish = resolve;
  });
  let requests = 0;
  let provider = "google";
  let revision = "first";
  let target = "en";
  let generation = 1;
  let text = "明天见";
  let restricted = false;
  vi.mocked(invoke)
    .mockReset()
    .mockImplementation(async (cmd) => {
      if (cmd === "conversation_translation")
        return {
          enabled: true,
          target,
          direction: "both",
          provider,
          relay:
            provider === "relay"
              ? {
                  revision,
                  model: "demo",
                  endpoint: "https://relay.example/v1",
                }
              : null,
          preview: false,
        };
      requests++;
      return requests === 1 ? first : [0, "result-" + requests];
    });
  function Message() {
    const tx = useMessageTranslation(
      "id",
      text,
      false,
      restricted ? "restricted" : "message",
    );
    return createElement(
      "span",
      { ref: tx.ref },
      tx.result?.text ?? (tx.autoPending ? "pending" : ""),
    );
  }
  function List({ peer, row }: { peer: string; row: boolean }) {
    const value = useConversationTranslation(
      peer
        ? {
            owner: "local",
            account: "a",
            generation,
            peer,
          }
        : null,
    );
    return createElement(
      TranslationContext.Provider,
      { value },
      row && createElement(Message),
    );
  }
  const host = document.createElement("div");
  const root = createRoot(host);
  const render = (peer: string, row = true) =>
    act(async () =>
      root.render(
        lock.locked
          ? null
          : createElement(
              TranslationSessionProvider,
              { owner: "local", account: "a", generation },
              peer === "other-page"
                ? createElement("aside")
                : createElement(List, { peer, row }),
            ),
      ),
    );
  try {
    await render("bob");
    await render("alice", false);
    await render("", false);
    await render("other-page");
    await render("bob");
    await act(async () => finish([0, "tomorrow"]));
    expect(host.textContent).toBe("tomorrow");
    expect(requests).toBe(1);
    await render("alice");
    expect(host.textContent).toBe("result-2");
    await render("other-page");
    await render("bob");
    expect(host.textContent).toBe("tomorrow");
    await render("bob", false);
    await render("bob");
    expect(host.textContent).toBe("tomorrow");
    expect(requests).toBe(2);
    text = "下午见";
    await render("bob");
    expect(host.textContent).toBe("result-3");
    await render("alice", false);
    target = "ja";
    await render("bob");
    expect(host.textContent).toBe("result-4");
    await render("alice", false);
    provider = "system";
    await render("bob");
    expect(host.textContent).toBe("result-5");
    generation++;
    await render("bob");
    expect(host.textContent).toBe("result-6");
    lock.locked = true;
    await render("bob");
    expect(host.textContent).toBe("");
    lock.locked = false;
    await render("bob");
    expect(host.textContent).toBe("result-7");
    restricted = true;
    await render("bob");
    expect(host.textContent).toBe("");
    await render("bob", false);
    await render("bob");
    expect(host.textContent).toBe("");
    expect(requests).toBe(7);
    restricted = false;
    provider = "relay";
    await render("other-page");
    await render("bob");
    expect(host.textContent).toBe("result-8");
    await render("other-page");
    await render("bob");
    expect(requests).toBe(8);
    revision = "second";
    await render("other-page");
    await render("bob");
    expect(host.textContent).toBe("result-9");
    expect(invoke).toHaveBeenLastCalledWith(
      "translate_message",
      expect.objectContaining({
        online: { peer: "bob", purpose: "incoming", relay_revision: "second" },
      }),
    );
  } finally {
    lock.locked = false;
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("retires the cache even if an old account's translation completes on another page", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  let finish!: (v: [number, string]) => void;
  const pending = new Promise<[number, string]>((resolve) => {
    finish = resolve;
  });
  const ipc = vi.mocked(invoke).mockReset().mockReturnValueOnce(pending);
  const done = vi.fn();
  let cache!: TranslationCache;
  const scope = { owner: "local", account: "first", generation: 1 };
  function Probe() {
    cache = useTranslationSession(scope)!.cache;
    return null;
  }
  const root = createRoot(document.createElement("div"));
  try {
    await act(async () =>
      root.render(
        createElement(TranslationSessionProvider, scope, createElement(Probe)),
      ),
    );
    cache.remember("existing", 0, "hello");
    cache.setHidden("first", "id", true);
    const send = (key: string) =>
      nativeRequest(
        JSON.stringify({ ...scope, peer: "bob" }),
        "en",
        "hola",
        0,
        done,
        false,
        "incoming",
        { cache, key },
      );
    send("running");
    send("queued");
    await act(async () =>
      root.render(
        createElement(
          TranslationSessionProvider,
          { ...scope, account: "second" },
          createElement("aside"),
        ),
      ),
    );
    await act(async () => finish([0, "late"]));
    expect(cache.get("existing")).toBeUndefined();
    expect(cache.get("running")).toBeUndefined();
    expect(cache.isHidden("first", "id")).toBe(false);
    expect(ipc).toHaveBeenCalledTimes(1);
    expect(done).not.toHaveBeenCalled();
  } finally {
    finish([0, "late"]);
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("retries the exact paused relay draft explicitly without applying it", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  const ipc = vi
    .mocked(invoke)
    .mockReset()
    .mockResolvedValueOnce({
      provider: "relay",
      relay: {
        endpoint: "https://relay.example/v1",
        model: "demo",
        revision: "one",
      },
      native_available: false,
      enabled: false,
      preview: true,
      target: "en",
      direction: "both",
      inherited: false,
    })
    .mockResolvedValueOnce([3, ""])
    .mockResolvedValueOnce([0, "Good morning"]);
  const { DraftTranslation } = await import("./ConversationTranslation");
  const apply = vi.fn();
  function Editor() {
    const value = useConversationTranslation({
      owner: "u",
      account: "a",
      peer: "bob",
      generation: 1,
    });
    return createElement(
      TranslationContext.Provider,
      { value },
      createElement(Preview, { view: DraftTranslation, apply }),
    );
  }
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(Editor)));
    await act(async () => vi.advanceTimersByTimeAsync(450));
    const check = (purpose: string) =>
      expect(ipc).toHaveBeenLastCalledWith(
        "translate_message",
        expect.objectContaining({
          text: "早上好",
          online: { peer: "bob", purpose, relay_revision: "one" },
        }),
      );
    check("draft");
    const retry = host.querySelector("button")!;
    expect(retry.textContent).toBe("translation.retry");
    await act(async () => retry.click());
    await act(async () => vi.advanceTimersByTimeAsync(450));
    check("draft_retry");
    expect(host.textContent).toContain("Good morning");
    expect(apply).not.toHaveBeenCalled();
  } finally {
    act(() => root.unmount());
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
});

it("retires visible and late relay translations before a delayed policy reload", async () => {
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
  let finish!: (v: unknown) => void;
  let reload!: (v: unknown) => void;
  const pending = new Promise((resolve) => {
    finish = resolve;
  });
  const reading = new Promise((resolve) => {
    reload = resolve;
  });
  const initial = {
    provider: "relay",
    relay: {
      endpoint: "https://example.org/v1",
      model: "demo",
      revision: "old",
    },
    enabled: true,
    preview: true,
    target: "en",
    direction: "both",
    inherited: true,
  };
  const next = { ...initial, enabled: false, preview: false, relay: null };
  let replaced = false;
  vi.mocked(invoke)
    .mockReset()
    .mockImplementation(async (cmd, args) => {
      if (cmd === "configure_translation_relay") {
        replaced = true;
        return next;
      }
      if (cmd === "conversation_translation")
        return replaced ? reading : initial;
      return (args as { text: string }).text === "明天见"
        ? [0, "old result"]
        : pending;
    });
  let defaults!: NonNullable<ReturnType<typeof useConversationTranslation>>;
  const user = { owner: "u", account: "a", generation: 1 };
  function Row({ text }: { text: string }) {
    const tx = useMessageTranslation(text, text);
    return createElement(
      "span",
      { ref: tx.ref },
      tx.result?.text ?? (tx.autoPending ? "waiting" : ""),
    );
  }
  function Screen() {
    defaults = useConversationTranslation({ ...user, peer: "defaults" })!;
    const value = useConversationTranslation({ ...user, peer: "bob" });
    return createElement(
      TranslationContext.Provider,
      { value },
      createElement(Row, { text: "明天见" }),
      createElement(Row, { text: "稍后见" }),
    );
  }
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () =>
      root.render(
        createElement(TranslationSessionProvider, user, createElement(Screen)),
      ),
    );
    expect(host.textContent).toBe("old resultwaiting");
    await act(async () => defaults.configureRelay!({ action: "remove" }));
    expect(host.textContent).toBe("");
    await act(async () => finish([0, "late result"]));
    expect(host.textContent).toBe("");
    await act(async () => reload(next));
    expect(host.textContent).toBe("");
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("runs comparisons independently, reuses each result and includes visible history in the selected direction", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const copy = vi.fn();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  const inspect = vi.spyOn(await import("./translationQueue"), "eligibleText");
  let historyVisible = false;
  const observers = new Set<() => void>();
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      constructor(
        private notify: (entries: { isIntersecting: boolean }[]) => void,
      ) {}
      private reveal = () => this.notify([{ isIntersecting: true }]);
      observe(el: HTMLElement) {
        if (el.dataset.history && !historyVisible) {
          this.notify([{ isIntersecting: true }, { isIntersecting: false }]);
          observers.add(this.reveal);
        } else this.reveal();
      }
      disconnect() {
        observers.delete(this.reveal);
      }
    },
  );
  const { ComparisonResults } = await import("./TranslationComparison");
  const scope = {
    owner: "local",
    account: "a",
    generation: 1,
    peer: "group:test",
  };
  let release!: (value: unknown) => void;
  const slow = new Promise((resolve) => {
    release = resolve;
  });
  const requests: string[] = [];
  const { ConversationMain } = await import("./ConversationTranslation");
  let resume!: (value: unknown) => void;
  let pending: Promise<unknown> | undefined;
  const policy = {
    provider: "system",
    enabled: true,
    target: "en",
    direction: "incoming",
    preview: false,
    compare: { google: 100, relay: 200 },
    relay: {
      endpoint: "https://relay.example/v1",
      model: "demo",
      revision: "one",
    },
  };
  vi.mocked(invoke)
    .mockReset()
    .mockImplementation(async (cmd, args) => {
      if (cmd === "conversation_translation") return pending ?? policy;
      const input = args as {
        text: string;
        online?: { relay_revision?: string; purpose: unknown };
      };
      const service = input.online
        ? input.online.relay_revision
          ? "relay"
          : "google"
        : "system";
      requests.push(service + " " + input.text);
      if (service === "google" && input.text === "新消息") return slow;
      return [0, service + " result"];
    });
  let comparison!: ReturnType<typeof useComparison>;
  function Message({
    at,
    text,
    mine = false,
  }: {
    at: number;
    text: string;
    mine?: boolean;
  }) {
    const tx = useMessageTranslation(String(at), text, mine);
    const control = useComparison(tx, String(at), text, mine, false);
    if (at === 300) comparison = control;
    const { results } = control;
    return createElement(
      "span",
      { ref: tx.ref, "data-history": at === 100 ? "true" : undefined },
      results
        ? createElement(ComparisonResults, { ...results, copy })
        : tx.result?.text,
    );
  }
  function Screen() {
    return createElement(
      ConversationMain,
      { scope },
      createElement(Message, { at: 300, text: "新消息" }),
      createElement(Message, { at: 100, text: "旧消息" }),
      createElement(Message, { at: 310, text: "发出的消息", mine: true }),
    );
  }
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const mount = (show: boolean) =>
    act(async () =>
      root.render(
        createElement(
          TranslationSessionProvider,
          scope,
          show && createElement(Screen),
        ),
      ),
    );
  try {
    await mount(true);
    expect(requests.sort()).toEqual([
      "google 新消息",
      "relay 新消息",
      "system 新消息",
    ]);
    expect(observers.size).toBe(1);
    expect(inspect).not.toHaveBeenCalledWith("旧消息");
    await act(async () => {
      historyVisible = true;
      observers.forEach((reveal) => reveal());
    });
    expect(requests.sort()).toEqual(
      [
        "google 新消息",
        "relay 新消息",
        "system 新消息",
        "system 旧消息",
        "relay 旧消息",
      ].sort(),
    );
    expect(host.textContent).toContain("relay result");
    expect(host.textContent).toContain("translation.translating");
    await mount(false);
    expect(observers.size).toBe(0);
    pending = new Promise((resolve) => {
      resume = resolve;
    });
    await mount(true);
    expect(host.textContent).toContain("relay result");
    expect(host.textContent).not.toContain("translation.translating");
    expect(requests).toHaveLength(5);
    await act(async () => resume(policy));
    await act(async () => release([0, "google result"]));
    expect(requests).toContain("google 旧消息");
    inspect.mockClear();
    expect(host.textContent).toContain("google result");
    await mount(false);
    historyVisible = false;
    const serialize = vi.spyOn(JSON, "stringify");
    try {
      await mount(true);
      await mount(true);
      expect(
        serialize.mock.calls.some(
          ([value]) => Array.isArray(value) && value.includes("旧消息"),
        ),
      ).toBe(false);
    } finally {
      serialize.mockRestore();
    }
    expect(host.textContent).toContain("relay result");
    expect(host.textContent).toContain("google result");
    expect(inspect).not.toHaveBeenCalledWith("旧消息");
    const button = (text: string) =>
      Array.from(host.querySelectorAll("button")).find(
        (b) => b.textContent === text,
      )!;
    act(() => comparison.results!.shuffle(["google", "relay", "system"]));
    act(() => button("translation.prefer").click());
    const selected = host
      .querySelector("[aria-pressed=true]")
      ?.getAttribute("aria-label");
    expect(selected).toContain("translation.prefer");
    await mount(false);
    await mount(true);
    expect(
      host.querySelector("[data-testid=translation-comparison]")?.textContent,
    ).not.toContain("Google");
    expect(
      host.querySelector("[aria-pressed=true]")?.getAttribute("aria-label"),
    ).toBe(selected);
    act(() => button("translation.reveal").click());
    expect(host.textContent).toContain("Google");
    act(() => comparison.results!.shuffle(["google", "relay", "system"]));
    act(() => comparison.open());
    await act(async () => comparison.dialog!.confirm(["relay"]));
    expect(host.textContent).toContain("relay result");
    expect(
      host.querySelector("[data-testid=translation-comparison]")?.textContent,
    ).not.toContain("google result");
    expect(host.querySelector("[aria-pressed=true]")).toBeNull();
    act(() => comparison.results!.shuffle(["system", "relay"]));
    act(() => button("translation.prefer").click());
    expect(host.querySelector("[aria-pressed=true]")).not.toBeNull();
    act(() => comparison.open());
    act(() =>
      comparison.dialog!.confirm(comparison.dialog!.initial, [
        "relay",
        "system",
      ]),
    );
    expect(host.querySelector("[aria-pressed=true]")).toBeNull();
    act(() => button("translation.reveal").click());
    expect(host.textContent).not.toContain("✓");
    host
      .querySelector<HTMLButtonElement>('[title="translation.copy"]')!
      .click();
    expect(copy).toHaveBeenCalledWith("system result");
    const menu = async (key: string) => {
      await act(async () =>
        host
          .querySelector<HTMLButtonElement>(
            '[aria-label="translation.compare · sidebar.moreActions"]',
          )!
          .click(),
      );
      const action = Array.from(document.body.querySelectorAll("button")).find(
        (b) => b.textContent?.startsWith("translation." + key),
      )!;
      await act(async () => action.click());
    };
    await menu("blind");
    expect(comparison.results!.blindOrder?.slice().sort()).toEqual([
      "relay",
      "system",
    ]);
    act(() => button("translation.reveal").click());
    await menu("preferred");
    expect(comparison.dialog).toBeFalsy();
    act(() => comparison.open());
    for (const invalid of [
      [],
      ["google", "google"],
      ["system"],
      ["google", "system", "relay"],
    ] as const) {
      act(() => comparison.dialog!.confirm([...invalid]));
      expect(comparison.dialog).toBeTruthy();
    }
    act(() => comparison.dialog!.close());
    expect(comparison.results?.extra).toEqual(["relay"]);
    act(() => comparison.results!.correctTarget());
    expect(comparison.results?.once).toBe(true);
    act(() => comparison.close());
    expect(comparison.results?.once).toBe(false);
    act(() => comparison.open());
    act(() => comparison.dialog!.close());
    expect(comparison.dialog).toBeNull();
    expect(requests).toHaveLength(6);
  } finally {
    host.remove();
    inspect.mockRestore();
    release([0, "done"]);
    act(() => root.unmount());
    vi.unstubAllGlobals();
  }
});

it.each(["direct", "group"])(
  "binds a one-time %s history grant to the visible dialogue and isolates automatic requests",
  async (kind) => {
    const line = (text: string) => ({
      outgoing: true,
      text,
      ...(kind === "group" && { speaker: 0 }),
    });
    const prefix = kind === "group" ? "group:" : "";
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    vi.stubGlobal(
      "IntersectionObserver",
      class {
        constructor(
          private callback: (rows: { isIntersecting: boolean }[]) => void,
        ) {}
        observe() {
          this.callback([{ isIntersecting: true }]);
        }
        disconnect() {}
      },
    );
    let automatic = false;
    const ipc = vi.mocked(invoke);
    ipc.mockReset().mockImplementation(async (command) =>
      command === "conversation_translation"
        ? {
            target: "en",
            direction: "both",
            preview: false,
            enabled: automatic,
            history_limit: automatic ? 3 : undefined,
            provider: "relay",
            relay: { revision: "1" },
          }
        : [0, "Done"],
    );
    const root = createRoot(document.createElement("div"));
    let tx!: ReturnType<typeof useMessageTranslation>;
    function Item({ previous }: { previous: string }) {
      tx = useMessageTranslation(
        "id",
        "收到",
        false,
        "message",
        undefined,
        () => (previous ? [line(previous)] : []),
      );
      return createElement("span", { ref: tx.ref }, tx.result?.text);
    }
    let shown = true;
    function Dialogue({ previous }: { previous: string }) {
      const value = useConversationTranslation({
        owner: "local",
        account: "account",
        generation: 1,
        peer: prefix + (automatic ? "b" : "a"),
      });
      return createElement(
        TranslationContext.Provider,
        { value: value && { ...value, visible: shown } },
        createElement(Item, { previous }),
      );
    }
    try {
      await act(async () =>
        root.render(createElement(Dialogue, { previous: "ready?" })),
      );
      expect(ipc).toHaveBeenCalledTimes(1);
      expect(tx.historyWindow).toBeUndefined();
      await act(async () => tx.withHistory!());
      expect([tx.historyCount, tx.historyWindow]).toEqual([1, 5]);
      expect(ipc).toHaveBeenLastCalledWith(
        "translate_message",
        expect.objectContaining({
          online: expect.objectContaining({
            peer: prefix + "a",
            purpose: "manual",
            history: {
              once: true,
              outgoing: false,
              lines: [line("ready?")],
            },
          }),
        }),
      );
      shown = false;
      await act(async () =>
        root.render(createElement(Dialogue, { previous: "ready?" })),
      );
      expect(tx.oneTimeHistory).toBe(false);
      expect(tx.withHistory).toBeUndefined();
      shown = true;
      await act(async () =>
        root.render(createElement(Dialogue, { previous: "ready?" })),
      );
      expect(tx.oneTimeHistory).toBe(false);
      expect(tx.result?.text).toBe("Done");
      expect([tx.historyCount, tx.historyWindow]).toEqual([1, 5]);
      expect(ipc).toHaveBeenCalledTimes(2);
      await act(async () => tx.withHistory!());
      expect(tx.oneTimeHistory).toBe(true);
      const callsBeforeEdit = ipc.mock.calls.length;
      await act(async () =>
        root.render(createElement(Dialogue, { previous: "different" })),
      );
      expect(tx.result).toBeUndefined();
      expect(ipc).toHaveBeenCalledTimes(callsBeforeEdit);
      await act(async () => tx.request(true));
      expect(ipc.mock.calls[ipc.mock.calls.length - 1][1]).not.toHaveProperty(
        "online.history",
      );
      await act(async () => tx.request(false));
      await act(async () =>
        root.render(createElement(Dialogue, { previous: "" })),
      );
      await act(async () => tx.withHistory!());
      expect([tx.historyCount, tx.historyWindow]).toEqual([0, 5]);
      expect(tx.result?.text).toBe("Done");
      expect(ipc.mock.calls[ipc.mock.calls.length - 1][1]).not.toHaveProperty(
        "online.history",
      );
      await act(async () =>
        root.render(createElement(Dialogue, { previous: "late" })),
      );
      expect(tx.historyWindow).toBeUndefined();
      expect(tx.result).toBeUndefined();
      await act(async () => tx.withHistory!());
      expect(tx.historyWindow).toBe(5);
      await act(async () => tx.request(true));
      expect(tx.historyWindow).toBeUndefined();
      expect(ipc.mock.calls[ipc.mock.calls.length - 1][1]).not.toHaveProperty(
        "online.history",
      );
      automatic = true;
      await act(async () =>
        root.render(createElement(Dialogue, { previous: "new" })),
      );
      expect(ipc).toHaveBeenLastCalledWith(
        "translate_message",
        expect.objectContaining({
          online: expect.objectContaining({
            peer: prefix + "b",
            purpose: "incoming",
            history: {
              once: false,
              outgoing: false,
              lines: [line("new")],
            },
          }),
        }),
      );
      await act(async () =>
        root.render(createElement(Dialogue, { previous: "edited" })),
      );
      expect(ipc).toHaveBeenLastCalledWith(
        "translate_message",
        expect.objectContaining({
          online: expect.objectContaining({
            history: expect.objectContaining({
              lines: [line("edited")],
            }),
          }),
        }),
      );
      expect([tx.historyCount, tx.historyWindow]).toEqual([1, 3]);
      const before = ipc.mock.calls.length;
      await act(async () =>
        root.render(createElement(Dialogue, { previous: "" })),
      );
      expect([tx.historyCount, tx.historyWindow]).toEqual([0, 3]);
      expect(ipc).toHaveBeenCalledTimes(before + 1);
      expect(ipc.mock.calls[before][1]).not.toHaveProperty("online.history");
    } finally {
      act(() => root.unmount());
      vi.unstubAllGlobals();
      ipc.mockReset();
    }
  },
);

it("offers opt-in group context in More even when automatic translation is off", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  const { ConversationMore } = await import("./ConversationTranslation");
  const peer = "group:" + "a".repeat(64);
  const ipc = vi.mocked(invoke).mockReset();
  ipc.mockImplementation(async (command, args) =>
    command === "translate_message"
      ? [0, JSON.stringify({ en: true })]
      : {
          target: "en",
          direction: "both",
          preview: false,
          enabled: false,
          provider: "relay",
          relay: {
            endpoint: "https://example.org/v1/chat/completions",
            revision: "1",
            model: "model",
          },
          inherited: !(args as { policy?: unknown }).policy,
          ...(args as { policy?: object }).policy,
        },
  );
  function Group() {
    const value = useConversationTranslation({
      owner: "local",
      account: "account",
      generation: 1,
      peer,
    });
    return createElement(
      TranslationContext.Provider,
      { value },
      createElement(ConversationMore, { children: null }),
    );
  }
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(Group)));
    for (const id of ["conversation-more", "translation-menu"]) {
      await act(async () =>
        document
          .querySelector<HTMLButtonElement>('[data-testid="' + id + '"]')!
          .click(),
      );
    }
    const notice = document.querySelector('[role="note"]');
    expect(notice?.textContent).toContain("translation.privacyTitle");
    expect(notice?.textContent).toContain("translation.privacyAdvice");
    expect(notice?.textContent).toContain("translation.privacyContext");
    expect(document.body.textContent).toContain(
      "translation.groupHistoryNotice",
    );
    const select = Array.from(document.querySelectorAll("select")).find((s) =>
      s.closest("label")?.textContent?.includes("translation.history"),
    )!;
    expect(select.value).toBe("0");
    const description = document.getElementById(
      select.getAttribute("aria-describedby")!,
    );
    expect(description?.textContent).toContain(
      "translation.groupHistoryNotice",
    );
    expect(description?.textContent).toContain("translation.historyWindow");
    await act(async () => {
      select.value = "5";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(ipc).toHaveBeenCalledWith(
      "conversation_translation",
      expect.objectContaining({
        peer,
        policy: expect.objectContaining({ history_limit: 5, enabled: false }),
      }),
    );
    expect(select.value).toBe("5");
  } finally {
    act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
    ipc.mockReset();
  }
});

it.each([
  ["google", "", true],
  ["system", "", false],
  ["relay", "https://api.example.org/v1", true],
  ["relay", "http://localhost:11434/v1", false],
  ["relay", "http://127.0.0.1:11434/v1", false],
  ["relay", "http://[::1]:11434/v1", false],
])(
  "describes the privacy risk for %s %s before automation is enabled",
  async (provider, endpoint, warns) => {
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    const { TranslationDefaults } = await import("./ConversationTranslation");
    const ipc = vi.mocked(invoke).mockReset();
    ipc.mockImplementation(async (command) =>
      command === "translate_message"
        ? [0, JSON.stringify({ en: true })]
        : {
            enabled: false,
            preview: false,
            target: "en",
            direction: "both",
            provider,
            native_available: true,
            relay: endpoint
              ? { endpoint, model: "model", revision: "1" }
              : null,
          },
    );
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    try {
      await act(async () => root.render(createElement(TranslationDefaults)));
      const control = host.querySelector(
        '[data-testid="translation-provider"]',
      )!;
      const description = document.getElementById(
        control.getAttribute("aria-describedby")!,
      )!;
      const notice = description.querySelector('[role="note"]');
      expect(!!notice).toBe(warns);
      if (warns) {
        expect(notice?.textContent).toContain("translation.privacyTitle");
        expect(notice?.textContent).toContain("translation.privacyAdvice");
        expect(notice?.textContent).toContain(
          endpoint ? "translation.relayNotice" : "translation.onlineNotice",
        );
      }
    } finally {
      act(() => root.unmount());
      host.remove();
      ipc.mockReset();
      vi.unstubAllGlobals();
    }
  },
);

it("retires a context-free display hint when a relay starts sharing history", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const identity = { owner: "local", account: "first", generation: 1 };
  const scope = { ...identity, peer: "bob" };
  const key = JSON.stringify(scope);
  const initial = {
    provider: "relay",
    relay: { revision: "1" },
    target: "en",
    direction: "both",
    enabled: true,
  };
  const ipc = vi
    .mocked(invoke)
    .mockReset()
    .mockResolvedValueOnce(initial)
    .mockResolvedValueOnce({ ...initial, history_limit: 5 })
    .mockReturnValueOnce(new Promise(() => {}));
  let session!: NonNullable<ReturnType<typeof useTranslationSession>>;
  function Probe() {
    session = useTranslationSession(scope)!;
    useConversationTranslation(scope);
    return null;
  }
  const root = createRoot(document.createElement("div"));
  const show = (revision: number) =>
    act(async () =>
      root.render(
        createElement(
          TranslationSessionProvider,
          identity,
          createElement(Probe, { key: revision }),
        ),
      ),
    );
  try {
    await show(1);
    expect(session.displays.has(key)).toBe(true);
    await show(2);
    expect(session.displays.has(key)).toBe(false);
    await show(3);
    expect(session.displays.has(key)).toBe(false);
    expect(ipc).toHaveBeenCalledTimes(3);
  } finally {
    act(() => root.unmount());
    vi.unstubAllGlobals();
    ipc.mockReset();
  }
});

it.each(["direct", "group"])(
  "sends only the displayed five-message %s window after 128 minutes, overnight, skipped rows and replies",
  async (kind) => {
    const prefix = kind === "group" ? "group:" : "";
    let visible!: (shown: boolean) => void;
    let historyLimit: number | undefined;
    vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
    vi.stubGlobal(
      "IntersectionObserver",
      class {
        constructor(
          private callback: (rows: { isIntersecting: boolean }[]) => void,
        ) {}
        observe() {
          visible = (shown) => this.callback([{ isIntersecting: shown }]);
          visible(true);
        }
        disconnect() {}
      },
    );

    const ipc = vi.mocked(invoke);
    ipc.mockReset().mockImplementation(async (command) =>
      command === "conversation_translation"
        ? {
            target: "en",
            direction: "both",
            enabled: false,
            provider: "relay",
            relay: { revision: "1" },
          }
        : [0, "Done"],
    );
    const host = document.createElement("div");
    const root = createRoot(host);
    let tx!: ReturnType<typeof useMessageTranslation>;
    const rows = [0, 1, 2, 3, 131, 1440, 2880].map((minute, i) => ({
      id: "row" + i,
      wallClock: minute * 60000,
      who: i === 1 ? "b" : "a",
      text: "message" + i,
      fromMe: i === 2,
      replyTo: null as string | null,
    }));
    let index = 4;
    const hidden = new Set<string>();
    const historyRead = vi.fn();
    function Item() {
      const m = rows[index];
      tx = useMessageTranslation(
        m.id,
        m.text,
        false,
        "message",
        undefined,
        (limit) => {
          historyRead();
          return precedingText(
            rows,
            index,
            limit,
            (id) => hidden.has(id),
            kind === "group" ? (device) => device : undefined,
          );
        },
      );
      return createElement(
        "span",
        { ref: tx.ref },
        tx.historyWindow ? tx.historyCount + " / " + tx.historyWindow : "",
      );
    }
    function Dialogue() {
      const value = useConversationTranslation({
        owner: "local",
        account: "account",
        generation: 1,
        peer: prefix + "window",
      });
      return createElement(
        TranslationContext.Provider,
        {
          value: value && {
            ...value,
            visible: true,
            history_limit: historyLimit,
          },
        },
        createElement(Item, { key: index }),
      );
    }
    async function check(at: number, expected: number[]) {
      index = at;
      await act(async () => root.render(createElement(Dialogue)));
      expect(host.textContent).toBe("");
      await act(async () => tx.withHistory!());
      expect(host.textContent).toBe(expected.length + " / 5");
      const args = ipc.mock.calls[ipc.mock.calls.length - 1][1];
      if (!expected.length) expect(args).not.toHaveProperty("online.history");
      else
        expect(args).toHaveProperty(
          "online.history.lines",
          expected.map((n) => ({
            text: rows[n].text,
            outgoing: n === 2,
            ...(kind === "group" && { speaker: n === 2 ? 0 : n === 1 ? 2 : 1 }),
          })),
        );
    }
    try {
      await check(4, [0, 1, 2, 3]);
      await check(5, [0, 1, 2, 3, 4]);
      hidden.add("row3");
      await check(6, [1, 2, 4, 5]);
      rows[6].replyTo = "row4";
      await check(6, [4]);
      hidden.add("row4");
      await check(6, []);
      historyLimit = 5;
      index = 4;
      hidden.clear();
      await act(async () => root.render(createElement(Dialogue)));
      await act(async () => tx.request(true));
      expect(tx.result?.text).toBe("Done");
      const sent = ipc.mock.calls.length;
      historyRead.mockClear();
      await act(async () => visible(false));
      expect(historyRead).not.toHaveBeenCalled();
      await act(async () => visible(true));
      expect(tx.result?.text).toBe("Done");
      expect(host.textContent).toBe("4 / 5");
      expect(ipc).toHaveBeenCalledTimes(sent);
    } finally {
      await act(async () => root.unmount());
      vi.unstubAllGlobals();
    }
  },
);

it("keeps acknowledged defaults on write failure and retries the exact setting before switching services", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const { TranslationDefaults } = await import("./ConversationTranslation");
  const ipc = vi.mocked(invoke).mockReset();
  let policy = {
    enabled: false,
    direction: "both",
    target: "en",
    preview: false,
    provider: "system",
    native_available: true,
  };
  let reject = false;
  const writes: object[] = [];
  ipc.mockImplementation(async (command, args) => {
    const input = args as { mode: number; policy?: object };
    if (command === "translate_message")
      return input.mode === 1
        ? [0, JSON.stringify({ en: true, zh: true, ja: false })]
        : [0, ""];
    if (input.policy) {
      writes.push(input.policy);
      if (reject) throw Error("offline");
      policy = { ...policy, ...input.policy };
    }
    return policy;
  });
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const select = (selector: string) =>
    host.querySelector<HTMLSelectElement>(selector)!;
  async function change(selector: string, value: string) {
    const field = select(selector);
    field.focus();
    await act(async () => {
      field.value = value;
      field.dispatchEvent(new Event("change", { bubbles: true }));
    });
  }
  try {
    await act(async () => root.render(createElement(TranslationDefaults)));
    const mode = "[data-draft-mode]",
      draft = "[data-draft-target]",
      target = "[data-translation-target]",
      provider = "[data-testid=translation-provider]";
    await change(mode, "manual");
    expect(select(mode).value).toBe("manual");
    await change(draft, "ja");
    expect(select(draft).value).toBe("ja");
    await change(draft, "");
    expect(select(draft).value).toBe("");
    await change(target, "ja");
    expect(select(target).value).toBe("ja");
    const direction = Array.from(host.querySelectorAll("select")).find((s) =>
      s.querySelector("option[value=incoming]"),
    )!;
    direction.dataset.direction = "";
    for (const [selector, value, label] of [
      [mode, "autoPreview", "translation.inputMode"],
      [draft, "zh", "translation.draftTarget"],
      [target, "zh", "translation.translate"],
      ["[data-direction]", "incoming", "translation.direction"],
      [provider, "google", "translation.google"],
    ]) {
      reject = true;
      const before = select(selector).value;
      await change(selector, value);
      expect(select(selector).value).toBe(before);
      const retry = Array.from(host.querySelectorAll("button")).find((b) =>
        b.textContent?.includes("translation.retry"),
      )!;
      expect(retry.textContent).toContain(label);
      const attempted = writes[writes.length - 1];
      reject = false;
      await act(async () => retry.click());
      expect(writes[writes.length - 1]).toEqual(attempted);
      expect(select(selector).value).toBe(value);
    }
    expect(policy).toMatchObject({
      provider: "google",
      enabled: false,
      preview: false,
      manual_draft: false,
    });
  } finally {
    act(() => root.unmount());
    host.remove();
    ipc.mockReset();
    vi.unstubAllGlobals();
  }
});

it("bounds blind one-off comparisons without saving them as automatic alternatives", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const { CompareDialog, ComparisonSettings } =
    await import("./TranslationComparison");
  const ipc = vi.mocked(invoke).mockReset();
  const relay = {
    endpoint: "https://example.org/v1",
    model: "small",
    revision: "1",
  };
  const policy = {
    enabled: true,
    target: "en",
    provider: "system",
    direction: "both",
    preview: false,
    relay,
    relays: { relay2: { ...relay, model: "large" } },
  };
  ipc.mockImplementation(async (_, args) => ({
    ...policy,
    ...(args as { policy?: object }).policy,
  }));
  const confirm = vi.fn(),
    close = vi.fn();
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const message = { current: document.createElement("span") };
  function Settings({ once }: { once: boolean }) {
    const state = useConversationTranslation({
      owner: "local",
      account: "account",
      generation: 1,
      peer: "comparison",
    });
    if (!state) return null;
    return once
      ? createElement(CompareDialog, {
          message,
          hidden: false,
          initial: [],
          state,
          close,
          confirm,
        })
      : createElement(ComparisonSettings, { state });
  }
  try {
    await act(async () => root.render(createElement(Settings, { once: true })));
    const dialog = document.querySelector("[role=dialog]")!;
    const [primary, google, first, second, blind] =
      dialog.querySelectorAll<HTMLInputElement>("input[type=checkbox]");
    const submit = Array.from(dialog.querySelectorAll("button")).find(
      (b) => b.textContent === "translation.compare",
    )!;
    expect(primary.disabled && primary.checked).toBe(true);
    expect(submit.disabled).toBe(true);
    await act(async () => google.click());
    await act(async () => first.click());
    expect(second.disabled).toBe(true);
    await act(async () => first.click());
    expect(second.disabled).toBe(false);
    await act(async () => second.click());
    await act(async () => blind.click());
    await act(async () => submit.click());
    expect(confirm).toHaveBeenCalledOnce();
    const [selected, order] = confirm.mock.calls[0];
    expect(selected).toEqual(["google", "relay2"]);
    expect([...order].sort()).toEqual(["google", "relay2", "system"]);
    expect(ipc).toHaveBeenCalledTimes(1);
    await act(async () =>
      root.render(createElement(Settings, { once: false })),
    );
    const automatic = host.querySelector<HTMLInputElement>("input")!;
    expect(automatic.checked).toBe(false);
    await act(async () => automatic.click());
    expect(automatic.checked).toBe(true);
    await act(async () => automatic.click());
    expect(automatic.checked).toBe(false);
    expect(ipc).toHaveBeenLastCalledWith(
      "conversation_translation",
      expect.objectContaining({
        policy: expect.objectContaining({ compare: {} }),
      }),
    );
  } finally {
    act(() => root.unmount());
    host.remove();
    ipc.mockReset();
    vi.unstubAllGlobals();
  }
});

it("recovers failed policy reads, keeps a failed quick switch open and disables automatic translation on retry", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  const { ConversationMore } = await import("./ConversationTranslation");
  const policy = {
    enabled: true,
    preview: true,
    provider: "system",
    target: "en",
    direction: "both",
    native_available: true,
    relay: {
      endpoint: "https://example.org/api",
      model: "small",
      revision: "a",
    },
  };
  const ipc = vi
    .mocked(invoke)
    .mockReset()
    .mockRejectedValueOnce(Error("offline"))
    .mockImplementation(async (cmd, args) =>
      cmd === "translate_message"
        ? [0, '{"en":true}']
        : { ...policy, ...(args as { policy?: object }).policy },
    );
  let current!: NonNullable<ReturnType<typeof useConversationTranslation>>;
  function Menu() {
    const state = useConversationTranslation({
      owner: "local",
      account: "account",
      peer: "bob",
      generation: 1,
    });
    if (state) current = state;
    return createElement(
      TranslationContext.Provider,
      { value: state },
      createElement(ConversationMore, { children: null }),
    );
  }
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(Menu)));
    const click = async (selector: string) =>
      act(async () =>
        document.querySelector<HTMLButtonElement>(selector)!.click(),
      );
    await click("[data-testid=conversation-more]");
    await click("[data-testid=translation-menu]");
    expect(document.querySelector("[role=alert]")?.textContent).toContain(
      "translation.failed",
    );
    await click("[role=alert] button");
    expect(current.enabled).toBe(true);
    await act(async () =>
      current.pickPreferred(["system", "google", "relay"], vi.fn()),
    );
    const choices = () =>
      document.querySelectorAll<HTMLButtonElement>(
        "[data-testid=translation-options] fieldset button",
      );
    expect(choices()[0].disabled).toBe(true);
    ipc.mockRejectedValueOnce(Error("not saved"));
    await act(async () => choices()[1].click());
    expect(current.provider).toBe("system");
    expect(document.querySelector("[role=alert]")?.textContent).toContain(
      "translation.notSaved",
    );
    await act(async () => choices()[1].click());
    expect(current).toMatchObject({
      picking: false,
      provider: "google",
      enabled: false,
      preview: false,
      manual_draft: false,
      compare: {},
    });
    expect(current.preferred).toBeUndefined();
  } finally {
    act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
    ipc.mockReset();
  }
});

it("only hands recovery focus to a unique visible language pair and retries restoring device defaults", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  const { ConversationMain, ConversationMore } =
    await import("./ConversationTranslation");
  const policy = {
    enabled: true,
    provider: "system",
    target: "en",
    direction: "both",
    native_available: true,
    draft_target: "fr",
    device_defaults: {
      enabled: true,
      provider: "google",
      target: "de",
      direction: "both",
      draft_target: "fr",
    },
  };
  const ipc = vi
    .mocked(invoke)
    .mockReset()
    .mockImplementation(async (cmd, args) =>
      cmd === "translate_message"
        ? [0, '{"en":true,"fr":true}']
        : {
            ...policy,
            inherited: (args as { reset?: boolean }).reset === true,
          },
    );
  let current!: NonNullable<ReturnType<typeof useConversationTranslation>>;
  function Controls() {
    const state = useContext(TranslationContext);
    if (state) current = state;
    return createElement(ConversationMore, { children: null });
  }
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const focus = vi.fn();
  const find = (label: string) =>
    Array.from(document.querySelectorAll("button")).find((b) =>
      b.textContent?.includes("translation." + label),
    )!;
  try {
    await act(async () =>
      root.render(
        createElement(
          ConversationMain,
          {
            scope: {
              owner: "local",
              account: "account",
              generation: 1,
              peer: "pairs",
            },
          },
          createElement(Controls),
          ...["en", "fr", "de"].map((code) =>
            createElement(
              "button",
              { key: code, "data-language-recovery": code },
              code,
            ),
          ),
        ),
      ),
    );
    const main = host.querySelector("main")!;
    const buttons = main.querySelectorAll<HTMLButtonElement>(
      "[data-language-recovery]",
    );
    for (const el of [main, ...buttons])
      el.getBoundingClientRect = () => new DOMRect(0, 0, 100, 100);
    await act(async () => {
      current.markMissing(new Set([Symbol()]));
      current.pickTarget(true, focus, true);
    });
    expect(document.body.textContent).toContain("translation.onlineNotice");
    await act(async () => find("pack").click());
    expect(document.body.textContent).toContain("translation.pairHelp");
    buttons[1].getBoundingClientRect = () => new DOMRect(0, 101, 10, 10);
    await act(async () => find("pack").click());
    await vi.waitFor(() => expect(document.activeElement).toBe(buttons[0]));
    expect(focus).not.toHaveBeenCalled();
    await act(async () => current.pickTarget(true, focus));
    for (const [patch, label] of [
      [{ history_limit: 10 }, "translation.history"],
      [{ compare: { google: 1 } }, "translation.google"],
      [{ enabled: false }, "translation.off"],
      [{ provider: "relay" }, "translation.notSaved"],
    ] as const) {
      ipc.mockRejectedValueOnce(Error("offline"));
      await act(async () => current.update(patch));
      expect(document.querySelector("[role=alert]")?.textContent).toContain(
        label,
      );
      expect(current.enabled).toBe(true);
    }
    ipc.mockRejectedValueOnce(Error("offline"));
    await act(async () => find("reset").click());
    expect(current.failed).toBe(true);
    expect(document.querySelector("[role=alert]")?.textContent).toContain(
      "translation.reset",
    );
    await act(async () => find("reset").click());
    expect(current.inherited).toBe(true);
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>("[data-testid=conversation-more]")!
        .click(),
    );
    await vi.waitFor(() => expect(focus).toHaveBeenCalledOnce());
    const restore = vi.fn();
    await act(async () => current.editRelay(true, restore));
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>(
          '[data-settings="setting-chat-translation"]',
        )!
        .click(),
    );
    expect(restore).toHaveBeenCalledOnce();
    expect(current.editingRelay).toBe(false);
  } finally {
    act(() => root.unmount());
    host.remove();
    ipc.mockReset();
    vi.unstubAllGlobals();
  }
});

it("offers draft recovery appropriate to the translation failure and retains focus through retry", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const { DraftTranslation } = await import("./ConversationTranslation");
  const ipc = vi.mocked(invoke).mockReset().mockResolvedValue({
    enabled: false,
    provider: "system",
    target: "en",
    draft_target: "fr",
    direction: "both",
  });
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const request = vi.fn(),
    focus = vi.fn(),
    apply = vi.fn();
  let current!: NonNullable<ReturnType<typeof useConversationTranslation>>;
  function Draft({ status, editor }: { status: number; editor: boolean }) {
    const state = useConversationTranslation({
      owner: "local",
      account: "account",
      generation: 1,
      peer: "draft-retry",
    });
    if (state) current = state;
    const tx = useMessageTranslation("draft", "text", false, "draft");
    return createElement(
      TranslationContext.Provider,
      { value: state },
      createElement(DraftTranslation, {
        tx: {
          ...tx,
          target: "fr",
          request,
          result: {
            status,
            key: "draft",
            text: " text ",
            installation: undefined,
          },
        },
        unsafe: status === -1,
        focusEditor: editor ? focus : undefined,
        text: "text",
        apply,
      }),
    );
  }
  const render = (status: number, editor = true) =>
    act(async () => root.render(createElement(Draft, { status, editor })));
  const button = () => host.querySelector("button")!;
  try {
    await render(-1);
    expect(host.textContent).toContain("translation.unsafeDraft");
    await render(0);
    expect(host.textContent).toContain("translation.unchanged");
    await render(2);
    expect(button().dataset.languageRecovery).toBe("fr");
    button().focus();
    button().click();
    expect(focus).toHaveBeenCalledOnce();
    expect(request).toHaveBeenCalledWith(true);
    await render(3, false);
    button().focus();
    button().click();
    button().blur();
    await render(4);
    expect(document.activeElement).toBe(button());
    await act(async () => button().click());
    expect(current.pickingDraft).toBe(true);
    await render(5);
    expect(host.textContent).toContain("translation.relayError_rejectedModel");
    await act(async () => button().click());
    expect(current.editingRelay).toBe(true);
    expect(current.relayReturn.current).toBe(focus);
    expect(apply).not.toHaveBeenCalled();
  } finally {
    act(() => root.unmount());
    host.remove();
    ipc.mockReset();
    vi.unstubAllGlobals();
  }
});

it("normalizes malformed translation responses and rejected IPC without poisoning later requests", async () => {
  const ipc = vi.mocked(invoke).mockReset();
  for (const reply of [
    null,
    [],
    ["0", "invalid"],
    [0, null],
    new Error("offline"),
    [0, "translated"],
  ]) {
    if (reply instanceof Error) ipc.mockRejectedValueOnce(reply);
    else ipc.mockResolvedValueOnce(reply);
    const result = await new Promise((resolve) =>
      nativeRequest(
        JSON.stringify({
          owner: "me",
          account: "account",
          peer: "alice",
          generation: 1,
        }),
        "fr",
        "hello",
        0,
        (status, text) => resolve([status, text]),
      ),
    );
    expect(result).toEqual(
      Array.isArray(reply) && reply[1] === "translated" ? reply : [3, ""],
    );
  }
  ipc.mockReset();
});

it("distinguishes comparison retries, unsupported targets and rejected models and hides history attribution while blind", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const { ComparisonResults } = await import("./TranslationComparison");
  const ipc = vi.mocked(invoke).mockReset().mockResolvedValue({
    provider: "system",
    enabled: false,
    target: "en",
    direction: "incoming",
    native_available: true,
  });
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const request = vi.fn(),
    setupRelay = vi.fn(),
    correctTarget = vi.fn();
  function Panel({ status, blind }: { status: number; blind: boolean }) {
    const state = useConversationTranslation({
      owner: "me",
      account: "account",
      peer: "alice",
      generation: 1,
    });
    const tx = useMessageTranslation("sample", "text", false);
    if (!state) return null;
    return createElement(
      TranslationContext.Provider,
      { value: state },
      createElement(ComparisonResults, {
        tx: {
          ...tx,
          request,
          setupRelay,
          historyWindow: 5,
          historyCount: 2,
          oneTimeHistory: true,
          target: "en",
          result: {
            status,
            key: "sample",
            text: status ? "" : "translated",
            installation: undefined,
          },
        },
        id: "sample",
        text: "text",
        mine: false,
        restricted: false,
        extra: [],
        version: 0,
        primary: "system",
        source: state,
        once: true,
        blindOrder: blind ? ["system"] : undefined,
        correctTarget,
        copy: vi.fn(),
        saveVote: vi.fn(),
        shuffle: vi.fn(),
      }),
    );
  }
  const render = (status: number, blind = false) =>
    act(async () => root.render(createElement(Panel, { status, blind })));
  const click = (label: string) =>
    act(async () =>
      host
        .querySelector<HTMLButtonElement>(
          '[aria-label^="translation.' + label + '"]',
        )!
        .click(),
    );
  try {
    await render(2, true);
    expect(
      host
        .querySelector("[data-language-recovery]")
        ?.getAttribute("data-language-recovery"),
    ).toBe("en");
    expect(host.textContent).not.toContain("translation.download");
    await render(3, true);
    expect(host.textContent).toContain("translation.blindRetry");
    await click("retry");
    expect(request).toHaveBeenCalledWith(true);
    await render(4);
    await click("target");
    expect(correctTarget).toHaveBeenCalledOnce();
    await render(5);
    await click("relaySetup");
    expect(setupRelay).toHaveBeenCalledOnce();
    expect(document.activeElement).toBe(host.querySelector("[role=group]"));
    await render(0, true);
    expect(host.textContent).toContain("translation.historyUsed");
    expect(host.textContent).not.toContain("translation.apple");
    await render(0);
    expect(host.textContent).toContain("translation.historyUsed");
    expect(host.textContent).toContain("translation.apple");
  } finally {
    act(() => root.unmount());
    host.remove();
    vi.unstubAllGlobals();
    ipc.mockReset();
  }
});

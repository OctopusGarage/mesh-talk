// @vitest-environment jsdom
import { act, createElement, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import "@/lib/i18n";
import { Composer } from "./Composer";
import pine from "@/assets/default-icons/pine.png";
import classicIcon from "@/assets/default-icons/classic.png";
import { useAppBrand } from "@/lib/appIconTheme";

let root: Root;
let container: HTMLDivElement;

vi.mock(import("@tauri-apps/api/core"), async (original) => ({
  ...(await original()),
  invoke: vi.fn(),
}));
const events = vi.hoisted(() => new Map<string, () => void>());
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (name: string, fn: () => void) => {
    events.set(name, fn);
    return () => {
      if (events.get(name) === fn) events.delete(name);
    };
  },
}));
vi.mock("@/lib/motion", () => ({ useMotionOK: () => false }));

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(HTMLElement.prototype, "getBoundingClientRect").mockReturnValue({
    left: 20,
    top: 440,
    width: 320,
    height: 80,
    right: 340,
    bottom: 520,
    x: 20,
    y: 20,
    toJSON() {},
  } as DOMRect);
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});

afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  useAppBrand.setState({ desktopSrc: null, brandSrc: null });
  vi.unstubAllGlobals();
});

it("shows a selection action button and applies replacement text", async () => {
  await act(async () =>
    root.render(
      createElement(
        StrictMode,
        null,
        createElement(Composer, {
          onSend: () => true,
          placeholder: "Message",
          mentionNames: [],
          initialDraft: "abc，ef",
        }),
      ),
    ),
  );
  const input = container.querySelector<HTMLTextAreaElement>(
    '[data-testid="composer-input"]',
  )!;
  await act(async () => input.focus());
  await act(async () => {
    input.setSelectionRange(1, 4);
    input.dispatchEvent(new Event("select", { bubbles: true }));
    input.dispatchEvent(new MouseEvent("mouseup", { bubbles: true }));
    input.dispatchEvent(
      new KeyboardEvent("keyup", { key: "ArrowRight", bubbles: true }),
    );
  });
  const action = container.querySelector<HTMLButtonElement>(
    '[data-testid="composer-selection-action"]',
  );
  expect(action).not.toBeNull();
  await act(async () => action!.focus());
  expect(document.activeElement).toBe(action);
  expect(action!.isConnected).toBe(true);
  const artwork = action!.querySelector("img")!;
  expect(artwork.getAttribute("src")).toBe(classicIcon);
  expect(artwork.draggable).toBe(false);
  await act(async () => useAppBrand.setState({ desktopSrc: pine }));
  expect(artwork.getAttribute("src")).toBe(pine);
  await act(async () => useAppBrand.setState({ desktopSrc: null }));
  await act(async () =>
    useAppBrand.setState({
      desktopSrc: "data:image/png;base64,ZG9jaw==",
      brandSrc: "data:image/png;base64,YnJhbmQ=",
    }),
  );
  expect(artwork.getAttribute("src")).toBe("data:image/png;base64,ZG9jaw==");
  await act(async () => useAppBrand.setState({ desktopSrc: null }));
  expect(artwork.getAttribute("src")).toBe(classicIcon);

  const api = await import("@tauri-apps/api/core");
  vi.mocked(api.invoke).mockResolvedValue([0, "translated"]);
  await act(async () => action!.click());
  const panel = document.body.querySelector<HTMLElement>(
    '[data-testid="composer-selection-panel"]',
  );
  expect(panel?.parentElement).toBe(document.body);
  expect(panel?.style.position).toBe("fixed");
  expect(parseFloat(panel!.style.bottom)).toBeGreaterThan(
    window.innerHeight - 440,
  );
  await act(async () =>
    Array.from(panel!.querySelectorAll("button"))
      .find((button) => button.textContent === "Translate & Replace")!
      .click(),
  );
  expect(input.value).toBe("atranslatedef");
});

it("places Select All beside short text in a wide composer", async () => {
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: vi.fn(),
        placeholder: "Message",
        mentionNames: [],
        initialDraft: "都提交一下，",
      }),
    ),
  );
  const input = container.querySelector<HTMLTextAreaElement>(
    '[data-testid="composer-input"]',
  )!;
  const box = input.getBoundingClientRect();
  vi.mocked(HTMLElement.prototype.getBoundingClientRect).mockImplementation(
    function (this: HTMLElement) {
      if (this.tagName === "SPAN" && this.textContent === "\u200b")
        return { ...box, left: 115, top: 448, width: 0, height: 20 };
      return { ...box, width: 736, right: 756 };
    },
  );
  await act(async () => {
    input.focus();
    input.select();
    document.dispatchEvent(new Event("selectionchange"));
  });
  const button = container.querySelector<HTMLButtonElement>(
    '[data-testid="composer-selection-action"]',
  )!;
  expect(parseFloat(button.style.left)).toBe(115 - box.left + 8);
});

it("keeps Select All inside the visible composer and waits for a click", async () => {
  const draft = "长文本\n".repeat(100);
  const onSend = vi.fn();
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend,
        placeholder: "Message",
        mentionNames: [],
        initialDraft: draft,
      }),
    ),
  );
  const input = container.querySelector<HTMLTextAreaElement>(
    '[data-testid="composer-input"]',
  )!;
  const { invoke } = await import("@tauri-apps/api/core");
  vi.mocked(invoke).mockReset().mockResolvedValue([0, "translated"]);
  await act(async () => {
    input.focus();
    input.select();
    document.dispatchEvent(new Event("selectionchange"));
    input.dispatchEvent(
      new KeyboardEvent("keyup", { key: "a", metaKey: true, bubbles: true }),
    );
  });
  const action = container.querySelector<HTMLButtonElement>(
    '[data-testid="composer-selection-action"]',
  )!;
  expect(parseFloat(action.style.left)).toBeLessThan(60);
  expect(parseFloat(action.style.top) + 32).toBeLessThanOrEqual(80);
  expect(invoke).not.toHaveBeenCalledWith(
    "translate_message",
    expect.anything(),
  );
  await act(async () => action.click());
  expect(invoke).toHaveBeenCalledWith(
    "translate_message",
    expect.objectContaining({ text: draft }),
  );
  expect(onSend).not.toHaveBeenCalled();
});

it("translates on opening and preserves the result if the source changed", async () => {
  const { SelectionPanel } = await import("./SelectionPanel");
  const api = await import("@tauri-apps/api/core");
  const invoke = vi
    .mocked(api.invoke)
    .mockReset()
    .mockResolvedValue([0, "你好"]);
  const close = vi.fn();
  const apply = vi.fn().mockRejectedValue(new Error("stale"));
  await act(async () =>
    root.render(
      createElement(SelectionPanel, { initial: "Hello", close, apply }),
    ),
  );
  const find = (label: string) =>
    Array.from(document.querySelectorAll("button")).find(
      (button) => button.textContent === label,
    )!;
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(invoke).toHaveBeenCalledWith(
    "translate_message",
    expect.objectContaining({ text: "Hello", target: "zh-Hans", mode: 0 }),
  );
  const writeText = vi
    .fn()
    .mockRejectedValueOnce(new Error("denied"))
    .mockResolvedValueOnce(undefined);
  vi.stubGlobal("navigator", { clipboard: { writeText } });
  await act(async () => find("Copy").click());
  expect(document.querySelector('[role="alert"]')?.textContent).toContain(
    "clipboard",
  );
  await act(async () => find("Copy").click());
  expect(writeText).toHaveBeenCalledWith("你好");
  expect(document.querySelector('[role="alert"]')).toBeNull();
  expect(document.querySelector('[role="status"]')?.textContent).toBe("copied");
  let finish!: () => void;
  writeText.mockImplementationOnce(
    () =>
      new Promise<void>((resolve) => {
        finish = resolve;
      }),
  );
  await act(async () => find("Copy").click());
  const result = document.querySelectorAll("textarea")[1];
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value",
    )!.set!.call(result, "编辑");
    result.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => finish());
  expect(document.querySelector('[role="status"]')?.textContent).toBe("");
  expect(find("Copy")).toBeDefined();
  await act(async () => find("Translate & Replace").click());
  expect(apply).toHaveBeenCalledWith("编辑");
  expect(close).not.toHaveBeenCalled();
  expect(document.querySelector('[role="alert"]')).not.toBeNull();
  expect(document.querySelectorAll("textarea")[1].value).toBe("编辑");
  invoke.mockRestore();
});

it("retires the entire translation editor when the account changes", async () => {
  const { useChat } = await import("@/store/chat");
  const { SelectionPanel } = await import("./SelectionPanel");
  const previous = useChat.getState().myAccountId;
  const { invoke } = await import("@tauri-apps/api/core");
  vi.mocked(invoke).mockReset().mockResolvedValue([0, "translated"]);
  const close = vi.fn();
  try {
    await act(async () =>
      root.render(
        createElement(SelectionPanel, { initial: "private selection", close }),
      ),
    );
    expect(document.querySelector("textarea")?.value).toBe("private selection");
    await act(async () => useChat.setState({ myAccountId: "replacement" }));
    expect(document.querySelector("textarea")).toBeNull();
    expect(close).toHaveBeenCalledOnce();
  } finally {
    await act(async () => root.render(null));
    useChat.setState({ myAccountId: previous });
  }
});

it("starts only the native assistant and stops it on disable", async () => {
  const { ExternalSelectionBridge } = await import("./ExternalSelectionBridge");
  const { setExternalSelectionEnabled, isExternalSelectionEnabled } =
    await import("@/lib/externalSelection");
  const { invoke } = await import("@tauri-apps/api/core");
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Macintosh");
  vi.mocked(invoke).mockReset().mockResolvedValue(undefined);
  localStorage.removeItem("mesh-talk.external-selection.enabled");
  expect(isExternalSelectionEnabled()).toBe(false);
  setExternalSelectionEnabled(true);
  await act(async () =>
    root.render(
      createElement(StrictMode, null, createElement(ExternalSelectionBridge)),
    ),
  );
  expect(invoke).toHaveBeenLastCalledWith("selection_overlay_set_active", {
    active: true,
  });
  expect(document.querySelector('[role="dialog"]')).toBeNull();
  const { useSelectionMonitor } = await import("@/lib/externalSelection");
  await act(async () => events.get("selection-menu-unavailable")!());
  expect(useSelectionMonitor.getState().failed).toBe(true);
  await act(async () =>
    useSelectionMonitor.setState((s) => ({ retry: s.retry + 1 })),
  );
  expect(useSelectionMonitor.getState().failed).toBe(false);
  expect(invoke).toHaveBeenLastCalledWith("selection_overlay_set_active", {
    active: true,
  });
  vi.mocked(invoke).mockRejectedValueOnce(new Error("unavailable"));
  await act(async () => setExternalSelectionEnabled(false));
  expect(useSelectionMonitor.getState().failed).toBe(true);
  await act(async () =>
    useSelectionMonitor.setState((s) => ({ retry: s.retry + 1 })),
  );
  expect(useSelectionMonitor.getState().failed).toBe(false);
  expect(invoke).toHaveBeenLastCalledWith("selection_overlay_set_active", {
    active: false,
  });
  vi.restoreAllMocks();
  localStorage.removeItem("mesh-talk.external-selection.enabled");
});

it.each([false, true])("refresh with edited=%s", async (edited) => {
  const { useAuth } = await import("@/store/auth");
  const { useChat } = await import("@/store/chat");
  const { SelectionPanel } = await import("./SelectionPanel");
  const { invoke } = await import("@tauri-apps/api/core");
  const { refreshDefaults } = await import("./translationSession");
  const previous = useAuth.getState().user;
  const account = useChat.getState().myAccountId;
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  useAuth.setState({
    user: { id: "local", username: "local", display_name: "local" },
  });
  useChat.setState({ myAccountId: "account" });
  const call = vi.mocked(invoke).mockReset();
  call
    .mockResolvedValueOnce({
      provider: "google",
      relays: {
        relay2: {
          name: "My AI",
          revision: "rev2",
          endpoint: "https://ai.example.test/v1",
        },
      },
    })
    .mockResolvedValueOnce([0, '{"de":true}'])
    .mockResolvedValue([0, "result"]);
  try {
    await act(async () =>
      root.render(
        createElement(SelectionPanel, {
          initial: "Hello",
          apply: vi.fn(),
          close: vi.fn(),
        }),
      ),
    );
    const [language, service] = document.querySelectorAll("select");
    const select = async (el: HTMLSelectElement, value: string) =>
      act(async () => {
        el.value = value;
        el.dispatchEvent(new Event("change", { bubbles: true }));
      });
    expect(service.textContent).toContain("My AI");
    expect(service.value).toBe("system");
    expect(call.mock.calls[call.mock.calls.length - 1]?.[1]).not.toHaveProperty(
      "online",
    );
    call.mockClear();
    await select(service, "google");
    await select(language, "de");
    expect(call).toHaveBeenCalledTimes(3);
    expect(call).toHaveBeenCalledWith("conversation_translation", {
      owner: "local",
      account: "account",
      peer: "defaults",
      selection: { provider: "google" },
    });

    expect(call).toHaveBeenCalledWith(
      "translate_message",
      expect.objectContaining({
        target: "de",
        text: "Hello",
        online: {
          peer: "defaults",
          purpose: { selection: { provider: "google" } },
        },
      }),
    );
    await select(service, "relay2");
    expect(document.body.textContent).toContain("ai.example.test");

    expect(document.querySelectorAll("textarea")[1].value).toBe("result");
    expect(call).toHaveBeenCalledTimes(5);
    expect(call).toHaveBeenCalledWith(
      "conversation_translation",
      expect.objectContaining({
        selection: { provider: "relay2", revision: "rev2" },
      }),
    );
    expect(call).toHaveBeenCalledWith(
      "translate_message",
      expect.objectContaining({
        online: {
          peer: "defaults",
          purpose: { selection: { provider: "relay2" } },
          relay_slot: "relay2",
          relay_revision: "rev2",
        },
      }),
    );
    const result = document.querySelectorAll("textarea")[1];
    if (edited)
      await act(async () => {
        Object.getOwnPropertyDescriptor(
          HTMLTextAreaElement.prototype,
          "value",
        )!.set!.call(result, "manual draft");
        result.dispatchEvent(new Event("input", { bubbles: true }));
      });
    if (!edited) {
      const input = document.querySelectorAll("textarea")[0];
      for (const [field, value] of [
        [result, "saved earlier"],
        [input, "edited source"],
      ] as const)
        await act(async () => {
          Object.getOwnPropertyDescriptor(
            HTMLTextAreaElement.prototype,
            "value",
          )!.set!.call(field, value);
          field.dispatchEvent(new Event("input", { bubbles: true }));
        });
      const translate = Array.from(document.querySelectorAll("button")).find(
        (b) => b.textContent === "Translate",
      )!;
      await act(async () => translate.click());
      expect(result.value).toBe("result");
    }
    call.mockResolvedValueOnce({}).mockResolvedValueOnce([0, "{}"]);
    await act(async () => refreshDefaults.forEach((refresh) => refresh(true)));
    expect(service.value).toBe(edited ? "stale" : "system");
    if (edited) {
      expect(language.disabled).toBe(true);
      await select(language, "en");
      expect(result.value).toBe("manual draft");
    }
    if (!edited)
      expect(document.body.textContent).toContain("retry with Apple");
    expect(call).toHaveBeenCalledTimes(edited ? 7 : 8);
    if (!edited) {
      expect(document.querySelectorAll("textarea")[0].value).toBe(
        "edited source",
      );
      expect(document.querySelectorAll("textarea")[2].value).toBe(
        "saved earlier",
      );
    }
    expect(result.value).toBe(edited ? "manual draft" : "");
    const actions = Array.from(document.querySelectorAll("button"));
    expect(
      actions.find((button) => button.textContent === "Copy")?.disabled,
    ).toBe(!edited);
    expect(
      actions.find((button) => button.textContent === "Translate & Replace")
        ?.disabled,
    ).toBe(true);

    await act(async () => root.render(null));
    call
      .mockClear()
      .mockResolvedValueOnce({ selection_provider: "google" })
      .mockResolvedValueOnce([0, "{}"]);
    await act(async () =>
      root.render(
        createElement(SelectionPanel, {
          initial: "Hello",
          apply: vi.fn(),
          close: vi.fn(),
        }),
      ),
    );
    const reopened = document.querySelectorAll("select")[1];
    expect(reopened.value).toBe("google");
    expect(call).toHaveBeenCalledTimes(3);
    expect(call).toHaveBeenLastCalledWith(
      "translate_message",
      expect.objectContaining({
        text: "Hello",
        mode: 0,
        online: {
          peer: "defaults",
          purpose: { selection: { provider: "google" } },
        },
      }),
    );
    await select(reopened, "system");
    expect(call).toHaveBeenCalledWith(
      "conversation_translation",
      expect.objectContaining({ selection: { provider: "system" } }),
    );
    await act(async () => root.render(null));
    call
      .mockClear()
      .mockResolvedValueOnce({ selection_provider: "google" })
      .mockResolvedValueOnce([0, "{}"]);
    await act(async () =>
      root.render(
        createElement(SelectionPanel, {
          initial: "Local only",
          authorized: "null",
          close: vi.fn(),
        }),
      ),
    );
    expect(document.querySelectorAll("select")[1].value).toBe("system");
    expect(call.mock.calls[call.mock.calls.length - 1]?.[1]).not.toHaveProperty(
      "online",
    );
    expect(call).not.toHaveBeenCalledWith(
      "conversation_translation",
      expect.objectContaining({ selection: expect.anything() }),
    );
    await act(async () => root.render(null));
    call
      .mockReset()
      .mockRejectedValueOnce(new Error("preferences unavailable"))
      .mockResolvedValueOnce([0, "{}"])
      .mockResolvedValue([0, "result"]);
    await act(async () =>
      root.render(
        createElement(SelectionPanel, {
          initial: "Check recipient",
          close: vi.fn(),
        }),
      ),
    );
    const warning = () => document.querySelector('[role="alert"]')?.textContent;
    expect(warning()).toContain("on-device");
    await select(document.querySelectorAll("select")[1], "google");
    expect(warning()).toContain("Google");
    expect(warning()).not.toContain("on-device");
    expect(call).toHaveBeenCalledWith(
      "translate_message",
      expect.objectContaining({
        text: "Check recipient",
        online: expect.objectContaining({
          purpose: { selection: { provider: "google" } },
        }),
      }),
    );
    await act(async () => root.render(null));
    const { SelectionActionButton } = await import("./SelectionPanel");
    for (const [slot, label] of [
      ["relay2", "Work"],
      ["relay3", "Home"],
    ]) {
      call.mockClear().mockResolvedValueOnce({
        selection_provider: slot,
        relays: {
          [slot]: {
            name: label,
            revision: "v1",
            endpoint: "https://shared.example.test/v1",
          },
        },
      });
      await act(async () =>
        root.render(createElement(SelectionActionButton, { key: slot })),
      );
      const name = container
        .querySelector("button")!
        .getAttribute("aria-label");
      expect(name).toContain(label);
      expect(name).toContain("shared.example.test");
      expect(call).toHaveBeenCalledTimes(1);
    }
    await act(async () => root.render(null));
    const { ExternalSelectionBridge } =
      await import("./ExternalSelectionBridge");
    const { setExternalSelectionEnabled } =
      await import("@/lib/externalSelection");
    vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Macintosh");
    setExternalSelectionEnabled(true);
    call
      .mockReset()
      .mockResolvedValueOnce({
        selection_provider: "google",
        relay: {
          name: "Local AI",
          revision: "rev1",
          endpoint: "https://ai.example.test/private/path",
          model: "hidden-model",
        },
      })
      .mockResolvedValueOnce([0, '{"de":true}'])
      .mockResolvedValue(undefined);
    document.documentElement.style.setProperty("--primary", "163 43% 30%");
    await act(async () => root.render(createElement(ExternalSelectionBridge)));
    const args = call.mock.calls[call.mock.calls.length - 1][1] as {
      options: string;
    };
    const options = JSON.parse(args.options);
    expect(options.preferred).toBe("google");
    expect(options.palette.primary).toBe("163 43% 30%");
    expect(
      options.choices.map((choice: { request: unknown }) => choice.request),
    ).toEqual([
      {
        owner: "local",
        account: "account",
        online: {
          peer: "defaults",
          purpose: { selection: { provider: "google" } },
        },
      },
      {
        owner: "local",
        account: "account",
        online: {
          peer: "defaults",
          purpose: { selection: { provider: "relay" } },
          relay_slot: "relay",
          relay_revision: "rev1",
        },
      },
    ]);
    expect(options.languages.de).toBeTruthy();
    call
      .mockResolvedValueOnce({ selection_provider: "system" })
      .mockResolvedValueOnce([0, "{}"]);
    await act(async () => events.get("selection-preference-changed")!());
    const updated = call.mock.calls[call.mock.calls.length - 1][1] as {
      options: string;
    };
    expect(JSON.parse(updated.options).preferred).toBe("system");
    expect(JSON.parse(updated.options).paletteOnly).toBe(false);
    call
      .mockReset()
      .mockResolvedValueOnce(undefined)
      .mockResolvedValueOnce({})
      .mockResolvedValueOnce([0, "{}"])
      .mockResolvedValue(undefined);
    await act(async () => useChat.setState({ myAccountId: "another" }));
    expect(call).toHaveBeenCalledWith("conversation_translation", {
      owner: "local",
      account: "another",
      peer: "defaults",
    });
    const other = call.mock.calls[call.mock.calls.length - 1][1] as {
      options: string;
    };
    expect(JSON.parse(other.options).preferred).toBe("system");
    expect(other.options).not.toContain("Local AI");
    expect(args.options).not.toMatch(/hidden-model|private\/path|Hello/);
  } finally {
    await act(async () => root.render(null));
    document.documentElement.style.removeProperty("--primary");
    localStorage.removeItem("mesh-talk.external-selection.enabled");
    vi.restoreAllMocks();
    useAuth.setState({ user: previous });
    useChat.setState({ myAccountId: account });
    call.mockRestore();
  }
});

it("offers copy-only translation for a drag inside one visible history message", async () => {
  const { HistorySelectionAction } = await import("./SelectionPanel");
  const { invoke } = await import("@tauri-apps/api/core");
  vi.mocked(invoke).mockReset().mockResolvedValue([0, "translated"]);
  await act(async () =>
    root.render(
      createElement(HistorySelectionAction, {
        surface: { current: container },
      }),
    ),
  );
  const message = document.createElement("span");
  message.textContent = "hello world";
  container.append(message);
  const range = document.createRange();
  range.setStart(message.firstChild!, 0);
  range.setEnd(message.firstChild!, 5);
  range.getClientRects = () =>
    [message.getBoundingClientRect()] as unknown as DOMRectList;
  const select = async () =>
    act(async () => {
      window.getSelection()!.removeAllRanges();
      window.getSelection()!.addRange(range);
      message.dispatchEvent(new MouseEvent("mouseup", { bubbles: true }));
    });
  const icon = () =>
    document.querySelector<HTMLButtonElement>(
      '[data-testid="history-selection-action"]',
    );
  await select();
  expect(icon()).toBeNull();
  message.dataset.selectionSource = "";
  await select();
  expect(icon()).not.toBeNull();
  await act(async () =>
    useAppBrand.setState({
      desktopSrc: "data:image/png;base64,ZG9jaw==",
      brandSrc: "data:image/png;base64,YnJhbmQ=",
    }),
  );
  expect(icon()?.querySelector("img")?.getAttribute("src")).toBe(
    "data:image/png;base64,ZG9jaw==",
  );
  expect(invoke).not.toHaveBeenCalled();
  await act(async () => {
    container.dispatchEvent(new Event("scroll"));
  });
  expect(icon()).toBeNull();
  await select();
  await act(async () => {
    window.getSelection()!.removeAllRanges();
    icon()!.click();
  });
  expect(icon()).toBeNull();
  expect(invoke).not.toHaveBeenCalled();
  await select();
  await act(async () => icon()!.click());
  const panel = document.querySelector(
    '[data-testid="composer-selection-panel"]',
  )!;
  expect(panel.querySelector("textarea")!.value).toBe("hello");
  expect(panel.textContent).not.toMatch(/Replace|替换/);
  expect(panel.textContent).toMatch(/Copy|复制/);
  expect(message.textContent).toBe("hello world");
  await act(async () => {
    document.dispatchEvent(
      new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
    );
  });
  expect(document.activeElement).toBe(message);
  message.blur();
  expect(message.hasAttribute("tabindex")).toBe(false);
});

it("offers a history translation after copy without reading the system clipboard", async () => {
  const { HistorySelectionAction } = await import("./SelectionPanel");
  const { invoke } = await import("@tauri-apps/api/core");
  vi.mocked(invoke).mockReset().mockResolvedValue([0, "translated"]);
  await act(async () =>
    root.render(
      createElement(HistorySelectionAction, {
        surface: { current: container },
      }),
    ),
  );
  const message = document.createElement("span");
  message.dataset.selectionSource = "";
  message.textContent = "copied message";
  container.append(message);
  const range = document.createRange();
  range.selectNodeContents(message);
  window.getSelection()!.removeAllRanges();
  window.getSelection()!.addRange(range);
  const old = Range.prototype.getClientRects;
  Range.prototype.getClientRects = () =>
    [message.getBoundingClientRect()] as unknown as DOMRectList;
  const icon = () =>
    document.querySelector<HTMLButtonElement>(
      '[data-testid="history-selection-action"]',
    );
  try {
    const cancelled = new Event("copy", { bubbles: true, cancelable: true });
    cancelled.preventDefault();
    await act(async () => {
      message.dispatchEvent(cancelled);
    });
    expect(icon()).toBeNull();
    await act(async () => {
      message.dispatchEvent(new Event("copy", { bubbles: true }));
    });
    expect(icon()).not.toBeNull();
    await act(async () => {
      container.dispatchEvent(new Event("scroll"));
      window.getSelection()!.removeAllRanges();
    });
    expect(icon()).toBeNull();
    await act(async () => {
      message.dispatchEvent(
        new Event("mesh-message-copied", { bubbles: true }),
      );
    });
    expect(icon()).not.toBeNull();
    expect(invoke).not.toHaveBeenCalled();
    const { useChat } = await import("@/store/chat");
    const account = useChat.getState().myAccountId;
    const stale = icon()!;
    try {
      await act(async () => {
        useChat.setState({ myAccountId: "other" });
        stale.click();
      });
      expect(icon()).toBeNull();
      expect(
        document.querySelector('[data-testid="composer-selection-panel"]'),
      ).toBeNull();
      expect(invoke).not.toHaveBeenCalled();
    } finally {
      await act(async () => useChat.setState({ myAccountId: account }));
    }
    expect(icon()).toBeNull();
    await act(async () => {
      message.dispatchEvent(
        new Event("mesh-message-copied", { bubbles: true }),
      );
    });
    await act(async () => icon()!.click());
    expect(
      document.querySelector<HTMLTextAreaElement>(
        '[data-testid="composer-selection-panel"] textarea',
      )!.value,
    ).toBe("copied message");
    const result = document.querySelectorAll("textarea")[1];
    await act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLTextAreaElement.prototype,
        "value",
      )!.set!.call(result, "keep my edit");
      result.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await act(async () =>
      root.render(
        createElement(HistorySelectionAction, {
          surface: { current: container },
          context: "next",
          enabled: false,
        }),
      ),
    );
    const cancel = Array.from(
      document.querySelectorAll<HTMLButtonElement>('[role="alert"] button'),
    ).find((button) => button.textContent === "Cancel");
    expect(cancel).toBeDefined();
    expect(document.activeElement).toBe(cancel);
    await act(async () => cancel!.click());
    expect(document.querySelectorAll("textarea")[1].value).toBe("keep my edit");
  } finally {
    Range.prototype.getClientRects = old;
  }
});

it.each([
  { initialProtection: "click" as const },
  { initialProtection: "authenticate" as const },
  { expiryDurationMs: 60000 },
])(
  "blocks selection translation in a restricted draft %j",
  async (restriction) => {
    await act(async () =>
      root.render(
        createElement(Composer, {
          onSend: () => true,
          placeholder: "Message",
          mentionNames: [],
          initialDraft: "private",
          ...restriction,
        }),
      ),
    );
    const input = container.querySelector<HTMLTextAreaElement>(
      '[data-testid="composer-input"]',
    )!;
    await act(async () => {
      input.focus();
      input.setSelectionRange(0, 4);
      input.dispatchEvent(new MouseEvent("mouseup", { bubbles: true }));
      document.dispatchEvent(new Event("selectionchange"));
    });
    expect(
      container.querySelector('[data-testid="composer-selection-action"]'),
    ).toBeNull();
  },
);

it("discards a draft selection when expiry is enabled and does not revive it", async () => {
  const render = async (expiryDurationMs: number | null) => {
    await act(async () =>
      root.render(
        createElement(Composer, {
          onSend: () => true,
          placeholder: "Message",
          mentionNames: [],
          initialDraft: "private",
          expiryDurationMs,
        }),
      ),
    );
  };
  await render(null);
  const input = container.querySelector<HTMLTextAreaElement>(
    '[data-testid="composer-input"]',
  )!;
  const action = () =>
    container.querySelector('[data-testid="composer-selection-action"]');
  await act(async () => {
    input.focus();
    input.setSelectionRange(0, 4);
    document.dispatchEvent(new Event("selectionchange"));
  });
  expect(action()).not.toBeNull();
  await render(60000);
  expect(action()).toBeNull();
  await render(null);
  expect(action()).toBeNull();
});

it("keeps both drafts editable or copyable after clipboard denial at the history limit", async () => {
  const { SelectionPanel } = await import("./SelectionPanel");
  const api = await import("@tauri-apps/api/core");
  const invoke = vi
    .mocked(api.invoke)
    .mockReset()
    .mockResolvedValue([0, "你好"]);
  const close = vi.fn();
  const apply = vi.fn().mockRejectedValue(new Error("stale"));
  await act(async () =>
    root.render(
      createElement(SelectionPanel, { initial: "Hello", close, apply }),
    ),
  );
  const find = (label: string) =>
    Array.from(document.querySelectorAll("button")).find(
      (button) => button.textContent === label,
    )!;
  const result = document.querySelectorAll("textarea")[1];
  const edit = (text: string) =>
    act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLTextAreaElement.prototype,
        "value",
      )!.set!.call(result, text);
      result.dispatchEvent(new Event("input", { bubbles: true }));
    });
  const history = "x".repeat(32000);
  await edit(history);
  await act(async () => find("Translate").click());
  const writeText = vi
    .fn()
    .mockRejectedValueOnce(new Error("denied"))
    .mockResolvedValueOnce(undefined);
  vi.stubGlobal("navigator", { clipboard: { writeText } });
  await act(async () => find("Copy").click());
  expect(document.body.textContent).toContain("clipboard");
  expect(result.readOnly).toBe(false);
  await edit("revised");
  expect(find("Translate").disabled).toBe(true);
  await act(async () => find("Copy").click());
  expect(writeText).toHaveBeenLastCalledWith("revised");
  expect(document.querySelectorAll("textarea")[2].value).toBe(history);
  expect(result.value).toBe("revised");
  invoke.mockRestore();
});

it("blocks language download during discard confirmation until editing resumes", async () => {
  const { SelectionPanel } = await import("./SelectionPanel");
  const api = await import("@tauri-apps/api/core");
  const invoke = vi.mocked(api.invoke).mockReset().mockResolvedValue([2, ""]);
  const close = vi.fn();
  const apply = vi.fn().mockRejectedValue(new Error("stale"));
  await act(async () =>
    root.render(
      createElement(SelectionPanel, { initial: "Hello", close, apply }),
    ),
  );
  const find = (label: string) =>
    Array.from(document.querySelectorAll("button")).find(
      (button) => button.textContent === label,
    )!;
  const input = document.querySelector("textarea")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(
      HTMLTextAreaElement.prototype,
      "value",
    )!.set!.call(input, "new text");
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => find("Translate").click());
  const download = find("Download languages");
  expect(download.disabled).toBe(false);
  await act(async () => find("Close").click());
  expect(download.disabled).toBe(true);
  await act(async () => download.click());
  expect(invoke).toHaveBeenCalledTimes(2);
  await act(async () => find("Cancel").click());
  expect(download.disabled).toBe(false);
  await act(async () => download.click());
  expect(invoke).toHaveBeenCalledTimes(3);
  invoke.mockRestore();
});

it("closes the selection picker before its editor on Escape", async () => {
  const { SelectionPanel } = await import("./SelectionPanel");
  const api = await import("@tauri-apps/api/core");
  const invoke = vi
    .mocked(api.invoke)
    .mockReset()
    .mockResolvedValue([0, "你好"]);
  const close = vi.fn();
  const apply = vi.fn().mockRejectedValue(new Error("stale"));
  await act(async () =>
    root.render(
      createElement(SelectionPanel, { initial: "Hello", close, apply }),
    ),
  );
  const escape = () =>
    act(async () => {
      document.activeElement!.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Escape",
          bubbles: true,
          cancelable: true,
        }),
      );
    });
  for (const field of document.querySelectorAll("select")) {
    await act(async () => field.click());
    const menu = document.querySelector('[role="menu"]')!;
    expect(menu).not.toBeNull();
    await act(async () => {
      menu.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    });
    expect(close).not.toHaveBeenCalled();
    await escape();
    expect(document.querySelector('[role="menu"]')).toBeNull();
    expect(close).not.toHaveBeenCalled();
  }
  await escape();
  expect(close).toHaveBeenCalledTimes(1);
  invoke.mockRestore();
});

it("handles hidden and scrolled selection anchors and refuses to overwrite a moved selection", async () => {
  const api = await import("@tauri-apps/api/core");
  vi.mocked(api.invoke).mockReset().mockResolvedValue([0, "translated"]);
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: vi.fn(),
        placeholder: "Message",
        mentionNames: [],
        initialDraft: "hello world",
      }),
    ),
  );
  const input = container.querySelector<HTMLTextAreaElement>(
    '[data-testid="composer-input"]',
  )!;
  const action = () =>
    container.querySelector<HTMLButtonElement>(
      '[data-testid="composer-selection-action"]',
    );
  const box = input.getBoundingClientRect();
  let hidden = true;
  vi.mocked(HTMLElement.prototype.getBoundingClientRect).mockImplementation(
    function (this: HTMLElement) {
      if (this === input && hidden) return { ...box, width: 0, height: 0 };
      if (this.tagName === "SPAN" && this.textContent === "\u200b")
        return { ...box, left: 500, top: 700 };
      return box;
    },
  );
  const select = async () =>
    act(async () => {
      input.focus();
      input.select();
      document.dispatchEvent(new Event("selectionchange"));
    });
  await select();
  expect(action()).toBeNull();
  hidden = false;
  await select();
  expect(action()?.style.left).toBe("20px");
  expect(action()?.style.top).toBe("24px");
  await act(async () => action()!.focus());
  await act(async () => action()!.blur());
  expect(action()).toBeNull();
  await select();
  await act(async () => action()!.click());
  const panel = document.querySelector(
    '[data-testid="composer-selection-panel"]',
  )!;
  await act(async () => {
    input.setSelectionRange(1, 4);
    Array.from(panel.querySelectorAll("button"))
      .find((button) => button.textContent === "Translate & Replace")!
      .click();
  });
  expect(input.value).toBe("hello world");
  expect(panel.querySelector('[role="alert"]')).not.toBeNull();
  expect(panel.querySelectorAll("textarea")[1].value).toBe("translated");
});

it("clears history actions for invalid selections, outside pointers and Escape", async () => {
  const { HistorySelectionAction } = await import("./SelectionPanel");
  await act(async () =>
    root.render(
      createElement(HistorySelectionAction, {
        surface: { current: container },
      }),
    ),
  );
  const message = document.createElement("span");
  message.dataset.selectionSource = "";
  container.append(message);
  const icon = () =>
    document.querySelector('[data-testid="history-selection-action"]');
  const selection = window.getSelection()!;
  const select = async (text: string, visible = true) =>
    act(async () => {
      selection.removeAllRanges();
      message.textContent = text;
      const range = document.createRange();
      range.selectNodeContents(message);
      range.getClientRects = () =>
        (visible
          ? [message.getBoundingClientRect()]
          : []) as unknown as DOMRectList;
      selection.addRange(range);
      message.dispatchEvent(new MouseEvent("mouseup", { bubbles: true }));
    });
  for (const invalid of ["", " ", "x".repeat(4001)]) {
    await select(invalid);
    expect(icon()).toBeNull();
  }
  await select("hello", false);
  expect(icon()).toBeNull();
  for (const event of [
    new Event("pointerdown"),
    new KeyboardEvent("keyup", { key: "Escape" }),
    new Event("selectionchange"),
  ]) {
    await select("hello");
    expect(icon()).not.toBeNull();
    await act(async () => {
      if (event.type === "selectionchange") selection.removeAllRanges();
      document.dispatchEvent(event);
    });
    expect(icon()).toBeNull();
  }
});

it("preserves successive translation edits when replacement is cancelled or interrupted by an outside pointer", async () => {
  const { SelectionPanel } = await import("./SelectionPanel");
  const api = await import("@tauri-apps/api/core");
  vi.mocked(api.invoke).mockReset().mockResolvedValue([0, "translated"]);
  const close = vi.fn(),
    apply = vi.fn().mockResolvedValue(undefined);
  const observe = vi.fn(),
    disconnect = vi.fn();
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe = observe;
      disconnect = disconnect;
    },
  );
  await act(async () =>
    root.render(
      createElement(SelectionPanel, {
        initial: "Hello",
        close,
        apply,
        anchor: container,
      }),
    ),
  );
  expect(observe).toHaveBeenCalledWith(container);
  const panel = document.querySelector<HTMLElement>(
    '[data-testid="composer-selection-panel"]',
  )!;
  const button = (name: string) =>
    Array.from(panel.querySelectorAll("button")).find(
      (b) => b.textContent === name,
    )!;
  const result = panel.querySelectorAll("textarea")[1];
  const edit = async (text: string) =>
    act(async () => {
      Object.getOwnPropertyDescriptor(
        HTMLTextAreaElement.prototype,
        "value",
      )!.set!.call(result, text);
      result.dispatchEvent(new Event("input", { bubbles: true }));
    });
  for (const text of ["first", "second"]) {
    await edit(text);
    await act(async () => button("Translate").click());
  }
  const history = panel.querySelectorAll("textarea")[2];
  expect(history.value).toBe("first\n\n——\n\nsecond");
  await act(async () => history.focus());
  expect(history.selectionEnd).toBe(history.value.length);
  await act(async () => {
    history.dispatchEvent(new Event("scroll"));
    container.dispatchEvent(new Event("scroll"));
    result.dispatchEvent(new Event("pointerdown", { bubbles: true }));
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Enter" }));
  });
  await act(async () => button("Translate & Replace").click());
  expect(apply).not.toHaveBeenCalled();
  expect(button("Cancel")).toBeDefined();
  await act(async () => {
    document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
  });
  expect(button("Cancel")).toBeUndefined();
  await act(async () => {
    document.body.dispatchEvent(new Event("pointerdown", { bubbles: true }));
  });
  expect(button("Cancel")).toBeDefined();
  expect(close).not.toHaveBeenCalled();
  expect(history.value).toContain("first");
  await act(async () => root.render(null));
  expect(disconnect).toHaveBeenCalled();
});

it.each(["existing", "detached", "unfocusable"] as const)(
  "restores the copied message after dismissal when its focus target is %s",
  async (mode) => {
    const { HistorySelectionAction } = await import("./SelectionPanel");
    const { invoke } = await import("@tauri-apps/api/core");
    vi.mocked(invoke).mockReset().mockResolvedValue([0, "translated"]);
    await act(async () =>
      root.render(
        createElement(HistorySelectionAction, {
          surface: { current: container },
        }),
      ),
    );
    const message = container.appendChild(document.createElement("span"));
    message.textContent = "hello";
    message.dataset.selectionSource = "";
    if (mode === "existing") message.tabIndex = 0;
    if (mode === "unfocusable") message.focus = () => {};
    const old = Range.prototype.getClientRects;
    Range.prototype.getClientRects = () =>
      [new DOMRect(0, 100, 25, 15)] as unknown as DOMRectList;
    try {
      await act(async () => {
        message.dispatchEvent(
          new Event("mesh-message-copied", { bubbles: true }),
        );
      });
      const action = document.querySelector<HTMLButtonElement>(
        '[data-testid="history-selection-action"]',
      )!;
      const down = new MouseEvent("mousedown", {
        bubbles: true,
        cancelable: true,
      });
      await act(async () => {
        window.getSelection()!.removeAllRanges();
        document.dispatchEvent(new Event("selectionchange"));
        action.dispatchEvent(new Event("pointerdown", { bubbles: true }));
        action.dispatchEvent(down);
        action.dispatchEvent(new MouseEvent("mouseup", { bubbles: true }));
        action.dispatchEvent(
          new KeyboardEvent("keyup", { key: "Enter", bubbles: true }),
        );
      });
      expect(down.defaultPrevented).toBe(true);
      expect(action.isConnected).toBe(true);
      await act(async () => action.click());
      if (mode === "detached") message.remove();
      await act(async () => {
        document.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
      });
      expect(
        document.querySelector('[data-testid="composer-selection-panel"]'),
      ).toBeNull();
      expect(document.activeElement === message).toBe(mode === "existing");
      expect(message.hasAttribute("tabindex")).toBe(mode === "existing");
    } finally {
      Range.prototype.getClientRects = old;
    }
  },
);

it("retries the current service preference without applying an earlier write failure or sending an empty selection", async () => {
  const { useAuth } = await import("@/store/auth");
  const { useChat } = await import("@/store/chat");
  const { SelectionPanel } = await import("./SelectionPanel");
  const api = await import("@tauri-apps/api/core");
  const preferences = await import("./useSelectionServices");
  const auth = useAuth.getState(),
    chat = useChat.getState();
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  useAuth.setState({
    user: { id: "local", username: "local", display_name: "local" },
  });
  useChat.setState({ myAccountId: "account" });
  const call = vi
    .mocked(api.invoke)
    .mockReset()
    .mockResolvedValueOnce({})
    .mockResolvedValueOnce([0, '{"de":true}'])
    .mockResolvedValue([0, "translation"]);
  let reject!: (error: Error) => void;
  const remember = vi
    .spyOn(preferences, "rememberSelectionService")
    .mockImplementationOnce(
      () =>
        new Promise<void>((_, fail) => {
          reject = fail;
        }),
    )
    .mockRejectedValueOnce(new Error("offline"))
    .mockResolvedValue(undefined);
  try {
    await act(async () =>
      root.render(
        createElement(SelectionPanel, { initial: "", close: vi.fn() }),
      ),
    );
    expect(call).not.toHaveBeenCalledWith(
      "translate_message",
      expect.objectContaining({ mode: 0 }),
    );
    await act(async () =>
      root.render(
        createElement(SelectionPanel, { initial: "Hello", close: vi.fn() }),
      ),
    );
    const [language, service] = document.querySelectorAll("select");
    const select = async (field: HTMLSelectElement, value: string) =>
      act(async () => {
        field.value = value;
        field.dispatchEvent(new Event("change", { bubbles: true }));
      });
    await select(service, "google");
    await select(language, "de");
    expect(language.value).toBe("de");
    await select(service, "system");
    expect(language.value).toBe("en");
    expect(document.body.textContent).toContain("Could not save service");
    await act(async () =>
      document
        .querySelector<HTMLButtonElement>('[role="alert"] button')!
        .click(),
    );
    expect(remember).toHaveBeenCalledTimes(3);
    await act(async () => reject(new Error("stale")));
    expect(document.body.textContent).not.toContain("Could not save service");
  } finally {
    await act(async () => root.render(null));
    remember.mockRestore();
    useChat.setState(chat, true);
    useAuth.setState(auth, true);
  }
});

it("keeps the selection action inside the editor if the text mirror returns nonfinite coordinates", async () => {
  await act(async () =>
    root.render(
      createElement(Composer, {
        onSend: vi.fn(),
        placeholder: "Message",
        mentionNames: [],
        initialDraft: "fragment",
      }),
    ),
  );
  const input = container.querySelector("textarea")!;
  const box = input.getBoundingClientRect();
  vi.mocked(HTMLElement.prototype.getBoundingClientRect).mockImplementation(
    function (this: HTMLElement) {
      return this.tagName === "SPAN" && this.textContent === "\u200b"
        ? { ...box, left: NaN, top: NaN }
        : box;
    },
  );
  const action = () =>
    container.querySelector<HTMLElement>(
      '[data-testid="composer-selection-action"]',
    );
  const select = async (end: number) =>
    act(async () => {
      input.focus();
      input.setSelectionRange(0, end);
      input.dispatchEvent(new MouseEvent("mouseup", { bubbles: true }));
    });
  await select(3);
  expect(action()?.style.left).toBe("6px");
  expect(action()?.style.top).toBe("4px");
  await select(0);
  expect(action()).toBeNull();
  await select(4);
  expect(action()).not.toBeNull();
  await act(async () => input.blur());
  expect(action()).toBeNull();
});

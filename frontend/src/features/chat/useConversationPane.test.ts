// @vitest-environment jsdom
import { act, createElement as h } from "react";
import { createRoot } from "react-dom/client";
import { beforeEach, afterEach, expect, it, vi } from "vitest";
import { useSettings } from "@/store/settings";
import { useChat } from "@/store/chat";
import { useConversationPane } from "./useConversationPane";
const initial = useSettings.getState(),
  chat = useChat.getState();
const save = vi.fn(async () => true);
const host = document.createElement("div");
let root: ReturnType<typeof createRoot>, size: () => void;
function Pane({ focused = false }: { focused?: boolean }) {
  const { pane, trigger, layout, bounds, toggle } = useConversationPane(
    true,
    true,
    focused,
  );
  return h(
    "div",
    {
      ref: pane,
      "data-list": layout,
      "data-bounds": [bounds.min, bounds.max].join("/"),
    },
    h(
      "div",
      { className: "workspace-layout-controls" },
      h("button", { ref: trigger, onClick: toggle }, "toggle"),
    ),
    h("aside", { className: "sidebar-container", tabIndex: -1 }),
    h("input"),
  );
}
const pane = () => host.querySelector("div")!,
  trigger = () => host.querySelector("button")!,
  bar = () => host.querySelector("aside")!;
function resize(width: number) {
  Object.defineProperty(pane(), "clientWidth", {
    configurable: true,
    value: width,
  });
  act(() => size());
}
function key(init: KeyboardEventInit, target: Element = document.body) {
  const event = new KeyboardEvent("keydown", {
    ...init,
    bubbles: true,
    cancelable: true,
  });
  act(() => {
    target.dispatchEvent(event);
  });
  return event.defaultPrevented;
}
const toggle = { ctrlKey: true, code: "KeyB" };
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      constructor(cb: () => void) {
        size = cb;
      }
      observe() {}
      disconnect() {}
    },
  );
  save.mockClear();
  useSettings.setState({
    preferenceState: "loaded",
    conversationListCollapsed: false,
    saveNavigation: save,
  });
  host.dataset.testid = "chat-shell";
  document.body.append(host);
  root = createRoot(host);
  act(() => root.render(h(Pane, {})));
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  useSettings.setState(initial);
  useChat.setState(chat);
  vi.unstubAllGlobals();
});
it("preserves list focus through compact layout and scopes Escape to the overlay", () => {
  resize(1000);
  expect(pane().dataset.bounds).toBe("42/60");
  bar().focus();
  resize(500);
  expect(document.activeElement).toBe(trigger());
  expect(pane().dataset.bounds).toBe("51/51");
  expect(key(toggle)).toBe(true);
  expect(document.activeElement).toBe(bar());
  expect(key({ key: "Escape" }, host.querySelector("input")!)).toBe(false);
  expect(key({ key: "Escape" }, bar())).toBe(true);
  expect(document.activeElement).toBe(trigger());
  expect(pane().dataset.list).toBe("closed");
  expect(save).not.toHaveBeenCalled();
});
it("closes a temporary list on outside pointer, conversation switch or wider collapsed layout", () => {
  resize(500);
  trigger().focus();
  act(() => {
    trigger().dispatchEvent(
      new MouseEvent("click", { bubbles: true, detail: 1 }),
    );
  });
  expect(document.activeElement).toBe(trigger());
  act(() => {
    host
      .querySelector("input")!
      .dispatchEvent(new Event("pointerdown", { bubbles: true }));
  });
  expect(pane().dataset.list).toBe("closed");
  key(toggle);
  act(() =>
    useChat.setState({
      active: { kind: "channel", id: "other", name: "Other" },
    }),
  );
  expect(document.activeElement).toBe(trigger());
  expect(pane().dataset.list).toBe("closed");
  key(toggle);
  act(() => useSettings.setState({ conversationListCollapsed: true }));
  resize(1000);
  expect(document.activeElement).toBe(trigger());
  expect(pane().dataset.list).toBe("closed");
});
it("reveals a follow-up inside the already active conversation", () => {
  resize(500);
  act(() =>
    useChat.setState({ active: { kind: "account", id: "bob", name: "Bob" } }),
  );
  key(toggle);
  expect(pane().dataset.list).toBe("overlay");
  const request = useChat.getState().activeRequest + 1;
  act(() =>
    useChat.setState({
      activeRequest: request,
      searchTarget: {
        request,
        key: "account:bob",
        reference: { kind: "account", target: "bob", message_id: "first" },
        followUp: true,
        context: [],
      },
    }),
  );
  expect(pane().dataset.list).toBe("closed");
  expect(document.activeElement).toBe(trigger());
});
it("saves wide list changes only from eligible shortcut targets when preferences are loaded", () => {
  resize(900);
  expect(key(toggle, host.querySelector("input")!)).toBe(false);
  expect(key({ ...toggle, repeat: true })).toBe(false);
  act(() => useSettings.setState({ navigationSaving: true }));
  expect(key(toggle)).toBe(false);
  act(() => useSettings.setState({ navigationSaving: false }));
  bar().focus();
  expect(key(toggle)).toBe(true);
  expect(save).toHaveBeenCalledExactlyOnceWith({
    conversation_list_collapsed: true,
  });
  expect(document.activeElement).toBe(trigger());
  act(() => root.render(h(Pane, { focused: true })));
  expect(key(toggle)).toBe(false);
});

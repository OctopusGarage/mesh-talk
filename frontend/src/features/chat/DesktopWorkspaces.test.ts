// @vitest-environment jsdom
import { act, createElement as h } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useChat } from "@/store/chat";
import { useContactPolicy } from "@/store/contactPolicy";
import { useSettings } from "@/store/settings";
import { DesktopWorkspaces, type Destination } from "./DesktopWorkspaces";
import { NavigationPreferences } from "./WorkspaceNavigation";

vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (k: string) => k }),
}));
vi.mock("./nearby/useMomentDraft", () => ({ useMomentDraft: () => ({}) }));
vi.mock("./useConversationPane", async (original) => ({
  ...(await original<typeof import("./useConversationPane")>()),
  useConversationPane: () => ({
    layout: "closed",
    bounds: { min: 38, max: 62 },
  }),
}));
vi.mock("./drive/DriveContents", () => ({
  default: ({ accounts }: { accounts: { account_id: string }[] }) =>
    h(
      "button",
      { "data-workspace-panel": "" },
      accounts.map((a) => a.account_id).join(","),
    ),
}));
vi.mock("./nearby/MomentsContents", () => ({
  default: () => h("button", { "data-workspace-panel": "" }, "Moments"),
}));
vi.mock("./favorites/FavoritesContents", async () => {
  const { Close } = await import("@radix-ui/react-dialog");
  return {
    default: () =>
      h(Close, { "aria-label": "Close favorites" }, "Close favorites"),
  };
});
const original = useSettings.getState();
const save = vi.fn<typeof original.saveNavigation>();
const host = document.createElement("div");
let root: ReturnType<typeof createRoot>;
const go = vi.fn(),
  toggle = vi.fn(),
  toggleFocus = vi.fn();
beforeEach(() => {
  vi.clearAllMocks();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  vi.stubGlobal("matchMedia", (query: string) => ({
    matches: query.includes("hover"),
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  }));
  document.body.append(host);
  root = createRoot(host);
  save.mockResolvedValue(true);
  useSettings.setState({
    preferenceState: "loaded",
    navigationMode: "auto",
    workspaceOrder: ["forum", "drive", "favorites"],
    saveNavigation: save,
    local: {
      ...original.local,
      features: {
        ...original.local.features,
        forum: true,
        drive: true,
        moments: true,
      },
    },
  });
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  useSettings.setState(original, true);
  vi.unstubAllGlobals();
});
async function render(
  active: Destination = "forum",
  split = true,
  focused = false,
  wide = true,
) {
  await act(async () =>
    root.render(
      h(DesktopWorkspaces, {
        owner: "local",
        active,
        split,
        focused,
        go,
        toggle,
        toggleFocus,
        wide,
        forum: h("button", { "data-forum-surface": "" }, "Forum"),
        children: h("input"),
      }),
    ),
  );
  await act(async () => vi.dynamicImportSettled());
}
const find = (selector: string) =>
  document.querySelector<HTMLElement>(selector)!;
async function click(selector: string) {
  await act(async () => find(selector).click());
}
function key(target: EventTarget, key: string, init: KeyboardEventInit = {}) {
  act(() => {
    target.dispatchEvent(
      new KeyboardEvent("keydown", {
        key,
        code: key,
        bubbles: true,
        cancelable: true,
        ...init,
      }),
    );
  });
}
it("commits only completed primary drags and clamps keyboard changes", async () => {
  await render();
  const bar = find("[role=separator]");
  host.getBoundingClientRect = () => new DOMRect(0, 0, 1000, 650);
  bar.setPointerCapture = vi.fn();
  bar.hasPointerCapture = () => true;
  bar.releasePointerCapture = vi.fn();
  function pointer(type: string, clientX = 0, pointerId = 3, isPrimary = true) {
    act(() => {
      bar.dispatchEvent(
        new PointerEvent(type, {
          bubbles: true,
          pointerId,
          button: 0,
          isPrimary,
          clientX,
        }),
      );
    });
  }
  const width = () => Number(bar.getAttribute("aria-valuenow"));
  expect(width()).toBe(48);
  pointer("pointerdown", 0, 4, false);
  expect(bar.setPointerCapture).not.toHaveBeenCalled();
  pointer("pointerdown");
  key(bar, "ArrowRight");
  key(bar, "End");
  for (const event of [
    "pointermove",
    "pointerup",
    "lostpointercapture",
    "pointercancel",
  ])
    pointer(event, 10, 4);
  host.getBoundingClientRect = () => new DOMRect();
  pointer("pointermove", 200);
  pointer("pointerup");
  expect(width()).toBe(48);
  host.getBoundingClientRect = () => new DOMRect(0, 0, 1000, 650);
  bar.hasPointerCapture = () => false;
  pointer("pointerdown");
  pointer("pointermove", 130);
  expect(width()).toBe(62);
  key(bar, "Escape");
  expect(bar.releasePointerCapture).not.toHaveBeenCalled();
  bar.hasPointerCapture = () => true;
  expect(width()).toBe(48);
  key(bar, "ArrowLeft");
  expect(width()).toBe(50);
  for (const stop of ["pointercancel", "lostpointercapture", "Escape"]) {
    pointer("pointerdown");
    pointer("pointermove", 130);
    expect(width()).toBe(62);
    if (stop === "Escape") key(bar, stop);
    else pointer(stop);
    expect(width()).toBe(50);
    expect(go).not.toHaveBeenCalled();
  }
  expect(bar.releasePointerCapture).toHaveBeenCalledWith(3);
  pointer("pointerdown");
  pointer("pointermove", 950);
  pointer("pointerup");
  key(bar, "ArrowRight");
  expect(width()).toBe(38);
  key(bar, "Escape");
  expect(go).toHaveBeenCalledWith("chat");
});
it("navigates between pinned and overflow destinations and returns focus after Escape", async () => {
  await render();
  await click("[data-tool=drive]");
  expect(go).toHaveBeenLastCalledWith("drive");
  await render("drive", false);
  expect(find("[data-workspace=drive]").contains(document.activeElement)).toBe(
    true,
  );
  await render("forum", false);
  await render("drive", false);
  expect(document.activeElement).toBe(find("[data-workspace-panel]"));
  key(document.activeElement!, "Escape");
  expect(go).toHaveBeenLastCalledWith("chat");
  await click("[data-tool=favorites]");
  expect(go).toHaveBeenLastCalledWith("favorites");
  await render("favorites");
  await click('[aria-label="Close favorites"]');
  expect(go).toHaveBeenLastCalledWith("chat");
  await render("moments");
  act(() => {
    find("nav [data-tool=chat]").focus();
    find("[data-active-workspace=true]").focus();
  });
  expect(document.activeElement).toBe(
    find("[data-active-workspace=true] [data-workspace-panel]"),
  );
  await click("[data-navigation-trigger]");
  await click("[data-tool=moments]");
  expect(go).toHaveBeenLastCalledWith("moments");
  await render("moments");
  await click(".workspace-split-toggle");
  expect(toggle).toHaveBeenCalledOnce();
  await click("[data-tool=chat]");
  expect(go).toHaveBeenLastCalledWith("chat");
});
it("suppresses navigation shortcuts while editing and restores the last visible mode", async () => {
  await render();
  const chord = { ctrlKey: true, shiftKey: true };
  key(find("input"), "KeyB", chord);
  expect(save).not.toHaveBeenCalled();
  key(document, "KeyB", chord);
  expect(save).toHaveBeenLastCalledWith({ workspace_navigation: "hidden" });
  act(() => useSettings.setState({ navigationMode: "hidden" }));
  key(document, "KeyB", chord);
  expect(save).toHaveBeenLastCalledWith({ workspace_navigation: "auto" });
  await render("forum", true, true);
  key(document, "KeyB", chord);
  expect(toggleFocus).toHaveBeenCalledOnce();
  await click("[data-navigation-trigger]");
  await click("[data-navigation-menu] [aria-keyshortcuts]");
  expect(toggleFocus).toHaveBeenCalledTimes(2);
});
it("changes navigation mode via rail, context menu and the hidden menu", async () => {
  await render();
  const collapse = find(
    "nav button[aria-expanded]:not([data-navigation-trigger])",
  );
  const press = new MouseEvent("mousedown", {
    bubbles: true,
    cancelable: true,
  });
  act(() => {
    collapse.dispatchEvent(press);
    collapse.click();
  });
  expect(press.defaultPrevented).toBe(true);
  expect(save).toHaveBeenCalledWith({ workspace_navigation: "labels" });
  await act(async () => {
    find("nav").dispatchEvent(
      new MouseEvent("contextmenu", { bubbles: true, cancelable: true }),
    );
  });
  await click("[data-navigation-menu] [aria-keyshortcuts]");
  expect(save).toHaveBeenLastCalledWith({ workspace_navigation: "hidden" });
  act(() => useSettings.setState({ navigationMode: "hidden" }));
  await click("[data-navigation-trigger]");
  await click("[data-tool=chat]");
  expect(go).toHaveBeenCalledWith("chat");
});
it("offers a recheck for delayed writes and restores focus after dismissing failure", async () => {
  const checkNavigation = vi.fn(),
    load = vi.fn();
  useSettings.setState({
    navigationSaving: true,
    navigationDelayed: true,
    checkNavigation,
    load,
  });
  await render();
  await click("[role=status] button");
  expect(checkNavigation).toHaveBeenCalledOnce();
  act(() => useSettings.setState({ navigationDelayed: false }));
  expect(find("[role=status]").textContent).toContain("settings.saving");
  act(() =>
    useSettings.setState({
      navigationSaving: false,
      preferenceState: "failed",
    }),
  );
  await click(".workspace-feedback button");
  expect(load).toHaveBeenCalledOnce();
  act(() =>
    useSettings.setState({
      preferenceState: "loaded",
      navigationError: "offline",
    }),
  );
  await click("[role=alert] button");
  expect(useSettings.getState().navigationError).toBe("");
  expect(document.activeElement).toBe(find("[data-navigation-trigger]"));
});
it("updates compact mode and reorders only visible shortcuts", async () => {
  await act(async () => root.render(h(NavigationPreferences)));
  await click("label [role=switch]");
  expect(save).toHaveBeenCalledWith({ compact_split_navigation: false });
  await click("fieldset button[title]:not(:disabled)");
  expect(save).toHaveBeenCalledWith({
    workspace_order: ["drive", "forum", "favorites"],
  });
  await click("fieldset [role=switch]");
  expect(save).toHaveBeenCalledWith({
    workspace_order: ["drive", "favorites"],
  });
  const select = find("select") as HTMLSelectElement;
  act(() => {
    select.value = "icons";
    select.dispatchEvent(new Event("change", { bubbles: true }));
  });
  expect(save).toHaveBeenCalledWith({ workspace_navigation: "icons" });
});
it("routes Escape according to focus and dismisses a menu without closing the workspace", async () => {
  await render("drive");
  const toggle = find(".workspace-split-toggle");
  act(() => toggle.focus());
  key(toggle, "Escape");
  expect(go).toHaveBeenCalledWith("chat");
  go.mockClear();
  const button = find(".workspace-layout-controls button");
  const press = new MouseEvent("mousedown", {
    bubbles: true,
    cancelable: true,
  });
  act(() => {
    button.dispatchEvent(press);
  });
  expect(press.defaultPrevented).toBe(true);
  expect(document.activeElement).toBe(button);
  await click("[data-navigation-trigger]");
  const menu = find("[data-navigation-menu]");
  act(() => {
    menu.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true }));
  });
  key(menu, "Escape", { isComposing: true });
  expect(menu.isConnected).toBe(true);
  key(menu, "Escape");
  expect(go).not.toHaveBeenCalled();
  act(() => find("[data-chat-pane] input").focus());
  key(document.body, "Escape");
  expect(go).not.toHaveBeenCalled();
  const region = find("[data-active-workspace=true]");
  const row = region.appendChild(document.createElement("button"));
  act(() => row.focus());
  row.remove();
  key(document.body, "Escape");
  expect(go).toHaveBeenCalledWith("chat");
  await render("chat", false);
  expect(find("nav [data-tool=chat]")).toBeTruthy();
});
it("uses a native change event from the keyboard menu choice", async () => {
  await act(async () => root.render(h(NavigationPreferences)));
  const field = find("select") as HTMLSelectElement;
  for (const type of ["pointerdown", "mousedown"]) {
    const event = new MouseEvent(type, { bubbles: true, cancelable: true });
    act(() => {
      field.dispatchEvent(event);
    });
    expect(event.defaultPrevented).toBe(true);
  }
  await act(async () => {
    field.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "F4",
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  const items = document.querySelectorAll<HTMLElement>("[role=menuitemradio]");
  expect(items[0].getAttribute("aria-checked")).toBe("true");
  key(items[0], "ArrowDown");
  await act(async () => items[2].click());
  expect(save).toHaveBeenCalledExactlyOnceWith({
    workspace_navigation: "icons",
  });
});

it("withholds drive recipients until contact policy loads and filters hidden accounts", async () => {
  const saved = useContactPolicy.getState(),
    chat = useChat.getState();
  try {
    useChat.setState({
      accounts: ["visible", "private"].map((account_id) => ({
        account_id,
        names: [],
        device_count: 1,
      })),
    });
    await render("drive");
    expect(find("[data-workspace-panel]").textContent).toBe("");
    act(() =>
      useContactPolicy.setState({
        loaded: true,
        contacts: { private: { account_id: "private", name: "Private" } },
      }),
    );
    expect(find("[data-workspace-panel]").textContent).toBe("visible");
  } finally {
    act(() => {
      useContactPolicy.setState(saved, true);
      useChat.setState(chat, true);
    });
  }
});

it("ignores secondary clicks and cancels a divider drag when the window narrows", async () => {
  await render();
  const bar = find("[role=separator]"),
    split = find(".workspace-split-toggle");
  for (const node of [
    find(".workspace-layout-controls"),
    find("nav button[aria-expanded]:not([data-navigation-trigger])"),
  ]) {
    const right = new MouseEvent("mousedown", {
      bubbles: true,
      button: 2,
      cancelable: true,
    });
    act(() => {
      node.dispatchEvent(right);
    });
    expect(right.defaultPrevented).toBe(false);
  }
  act(() => {
    bar.focus();
    bar.blur();
    split.focus();
    split.blur();
  });
  bar.setPointerCapture = vi.fn();
  act(() => {
    bar.dispatchEvent(
      new PointerEvent("pointerdown", {
        bubbles: true,
        isPrimary: true,
        pointerId: 1,
      }),
    );
  });
  await render("forum", false, false, false);
  expect(find("[role=separator]")).toBeNull();
  expect(document.activeElement).toBe(find("[data-forum-surface]"));
  await render("forum");
  expect(find("[role=separator]").getAttribute("aria-valuenow")).toBe("48");
});

it("restores visible controls when returning to a tool and sends focus back to chat after removal", async () => {
  await render("forum", false);
  const region = find("[data-workspace=forum]"),
    control = region.appendChild(document.createElement("button"));
  region.getBoundingClientRect = () => new DOMRect(0, 0, 300, 300);
  control.getBoundingClientRect = () => new DOMRect(1, 1, 30, 30);
  control.getClientRects = () =>
    [control.getBoundingClientRect()] as unknown as DOMRectList;
  act(() => control.focus());
  await render("drive", false);
  await render("forum", false);
  expect(document.activeElement).toBe(control);
  control.remove();
  await render("chat", false);
  expect(document.activeElement).toBe(find("nav [data-tool=chat]"));
});

it("keeps the compact rail usable after a failed save and ignores shortcuts until saving ends", async () => {
  vi.stubGlobal("matchMedia", () => ({
    matches: true,
    addEventListener: vi.fn(),
    removeEventListener: vi.fn(),
  }));
  useSettings.setState({ navigationSaving: true });
  await render("forum", false);
  const collapse = "nav button[aria-expanded]:not([data-navigation-trigger])";
  expect(find("nav").getAttribute("data-navigation")).toBe("icons");
  const chord = { ctrlKey: true, shiftKey: true };
  key(document, "KeyB", chord);
  await click(collapse);
  expect(save).not.toHaveBeenCalled();
  act(() => useSettings.setState({ navigationSaving: false }));
  save.mockResolvedValue(false);
  key(document, "KeyB", chord);
  await click(collapse);
  expect(save).toHaveBeenCalledTimes(2);
  key(find("nav"), "Escape");
  expect(go).toHaveBeenCalledWith("chat");
  act(() => useSettings.setState({ navigationMode: "hidden" }));
  await click("[data-navigation-trigger]");
  await click("[data-navigation-menu] [aria-keyshortcuts]");
  expect(save).toHaveBeenLastCalledWith({ workspace_navigation: "auto" });
  await click("[data-navigation-trigger]");
  await click("[data-navigation-menu] .workspace-split-toggle");
  expect(toggle).toHaveBeenCalledOnce();
  expect(find("[data-navigation-menu]")).toBeNull();
});

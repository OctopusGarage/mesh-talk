// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { EmptyState, StartupFailureState } from "./ConversationStates";
import { deferredView } from "./deferredView";

const controls = vi.hoisted(() => ({
  loaded: true,
  error: false,
  load: vi.fn(),
  reveal: vi.fn(),
}));
vi.mock("@/lib/appIconTheme", () => ({ useAppDisplayName: () => "Mesh Talk" }));
vi.mock("@/components/Logo", () => ({ Logo: () => null }));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));
vi.mock("@/store/chat", () => ({
  useChat: (select: CallableFunction) =>
    select({ accounts: [], channels: [], favorites: {} }),
}));
vi.mock("@/store/contactPolicy", () => ({
  useContactPolicy: Object.assign(
    (select: CallableFunction) => select(controls),
    { getState: () => controls },
  ),
}));
vi.mock("@/store/auth", () => ({
  useAuth: (select: CallableFunction) => select({ user: { id: "local" } }),
}));
vi.mock("@/lib/api", () => ({ obs: { logFile: async () => "local.log" } }));
vi.mock("@tauri-apps/plugin-opener", () => ({
  revealItemInDir: controls.reveal,
}));
vi.mock("./HiddenContactsDialog", () => ({ HiddenContactsDialog: () => null }));
vi.mock("./LinkDeviceDialog", () => ({
  LinkDeviceDialog: ({ welcome }: { welcome: boolean }) =>
    welcome ? createElement("button", null, "Connect a phone") : null,
}));
function Modal({
  open,
  onOpenChange,
  onCloseAutoFocus,
}: {
  open: boolean;
  onOpenChange: (open: boolean) => void;
  onCloseAutoFocus?: (event: Event) => void;
}) {
  return open
    ? createElement(
        "button",
        {
          onClick: () => {
            onCloseAutoFocus?.(new Event("close", { cancelable: true }));
            onOpenChange(false);
          },
        },
        "close",
      )
    : null;
}
vi.mock("./chatViews", () => ({ DiagnosticsDialog: Modal }));
vi.mock("./OfflineConnectDialog", () => ({ OfflineConnectDialog: Modal }));
let host: HTMLDivElement, root: ReturnType<typeof createRoot>;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  controls.loaded = true;
  controls.error = false;
  host = document.body.appendChild(document.createElement("div"));
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
  vi.clearAllMocks();
});
const click = (label: string) =>
  act(async () =>
    Array.from(host.querySelectorAll("button"))
      .find((b) => b.textContent === label)!
      .click(),
  );
it.each(["redesign.connectionHelp", "redesign.connectToSomeone"])(
  "transfers focus on closing %s when policy fails without stealing newer focus",
  async (label) => {
    const render = () =>
      act(async () => root.render(createElement(EmptyState)));
    await render();
    expect(host.textContent).toContain("Connect a phone");
    await click(label);
    controls.loaded = false;
    controls.error = true;
    await render();
    const alert = host.querySelector("[role=alert]")!;
    expect(alert.textContent).toBe("contactVisibility.loadError");
    const retry = host.querySelector("button")!;
    if (label === "redesign.connectionHelp") retry.focus();
    await click("close");
    expect(document.activeElement).toBe(
      label === "redesign.connectionHelp" ? retry : alert,
    );
    await click("contactVisibility.retry");
    expect(controls.load).toHaveBeenCalledWith("local");
  },
);
it("recovers from a failed log reveal and keeps startup help available", async () => {
  controls.reveal.mockRejectedValueOnce(Error("missing"));
  await act(async () => root.render(createElement(StartupFailureState)));
  await click("diagnostics.revealLogs");
  expect(host.textContent).toContain("diagnostics.actionFailed");
  await click("diagnostics.revealLogs");
  expect(controls.reveal).toHaveBeenCalledWith("local.log");
  expect(host.textContent).not.toContain("diagnostics.actionFailed");
  await click("redesign.openConnection");
  await click("close");
  expect(host.querySelectorAll("button")).toHaveLength(2);
});
it("leaves Escape to newer menus and ignores composition during a pending dialog import", async () => {
  const cancelLoad = vi.fn();
  const View = deferredView<object>(() => new Promise(() => {}));
  await act(async () => root.render(createElement(View, { cancelLoad })));
  const key = (init: KeyboardEventInit = {}) =>
    document.activeElement!.dispatchEvent(
      new KeyboardEvent("keydown", {
        key: "Escape",
        bubbles: true,
        cancelable: true,
        ...init,
      }),
    );
  const menu = host.appendChild(document.createElement("button"));
  menu.setAttribute("role", "menu");
  menu.focus();
  expect(key()).toBe(true);
  menu.remove();
  expect(key({ isComposing: true })).toBe(true);
  expect(key({ key: "Enter" })).toBe(true);
  expect(key()).toBe(false);
  expect(cancelLoad).toHaveBeenCalledOnce();
});
it("keeps page retry focus on the workspace until the next load settles", async () => {
  const cancelLoad = vi.fn();
  const load = vi
    .fn()
    .mockRejectedValueOnce(Error("offline"))
    .mockResolvedValue(() => createElement("strong", null, "ready"));
  const View = deferredView<object>(load, undefined, "page");
  host.tabIndex = -1;
  host.dataset.activeWorkspace = "true";
  await act(async () => root.render(createElement(View, { cancelLoad })));
  const button = host.querySelector("button")!;
  button.focus();
  button.dispatchEvent(
    new KeyboardEvent("keydown", { key: "Escape", bubbles: true }),
  );
  expect(cancelLoad).toHaveBeenCalledOnce();
  await click("common.retry");
  expect(document.activeElement).toBe(host);
  expect(host.textContent).toBe("ready");
  await View.warm();
  expect(load).toHaveBeenCalledTimes(2);
});

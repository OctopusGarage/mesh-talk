// @vitest-environment jsdom
import { act, createElement as h } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { TrayDestination } from "@/lib/trayNavigation";
import { SidebarUtilities } from "./SidebarUtilities";

type DialogProps = {
  open: boolean;
  onOpenChange: (value: boolean) => void;
  onCloseAutoFocus: (event: Event) => void;
  onNavigate?: (id: string) => void;
  initialTarget?: { controlId?: string };
};
const dialogs = new Map<string, DialogProps>();
function surface(name: string) {
  return (props: DialogProps) => {
    dialogs.set(name, props);
    return props.open
      ? h(
          "div",
          { role: "dialog", "data-testid": name + "-dialog" },
          props.initialTarget?.controlId,
        )
      : null;
  };
}
const state = vi.hoisted(() => ({
  logout: vi.fn(),
  toggle: vi.fn(),
  lock: vi.fn(),
}));
vi.mock("@/store/auth", () => ({
  useAuth: (read: (s: typeof state) => unknown) => read(state),
}));
vi.mock("@/store/appLock", () => ({
  useAppLock: (read: (s: typeof state) => unknown) => read(state),
}));
vi.mock("@/lib/theme", () => ({
  useTheme: (read: (s: typeof state) => unknown) => read(state),
}));
vi.mock("../LinkDeviceDialog", () => ({ LinkDeviceDialog: () => null }));
vi.mock("../UpdateIndicator", () => ({ UpdateIndicator: () => null }));
vi.mock("../settings/loadSettingsPage", () => ({ settingsIntent: () => ({}) }));
vi.mock("../chatViews", () => ({ DiagnosticsDialog: surface("diagnostics") }));
vi.mock("../SettingsDialog", () => ({ SettingsDialog: surface("settings") }));
vi.mock("../AboutDialog", () => ({ AboutDialog: surface("about") }));
vi.mock("@/features/help/HelpDialog", () => ({ HelpDialog: surface("help") }));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (k: string) => k }),
}));
const host = document.createElement("div");
let root: ReturnType<typeof createRoot>;
beforeEach(() => {
  vi.clearAllMocks();
  dialogs.clear();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal(
    "ResizeObserver",
    class {
      observe() {}
      unobserve() {}
      disconnect() {}
    },
  );
  document.body.append(host);
  root = createRoot(host);
});
afterEach(() => {
  act(() => root.unmount());
  host.remove();
  vi.unstubAllGlobals();
});
const find = (name: string) =>
  document.querySelector<HTMLElement>('[data-testid="' + name + '"]');
async function click(name: string) {
  await act(async () => find("sidebar-" + name)!.click());
}
it.each([
  ["nav-connection", "diagnostics"],
  ["nav-settings", "settings"],
  ["nav-help", "help"],
  ["action-about", "about"],
])(
  "opens %s through the utility menu and restores focus after dismissal",
  async (action, target) => {
    await act(async () => root.render(h(SidebarUtilities)));
    const trigger = find("sidebar-overflow")!;
    vi.spyOn(trigger, "getClientRects").mockReturnValue([
      new DOMRect(),
    ] as unknown as DOMRectList);
    await click("overflow");
    await click(action);
    expect(find(target + "-dialog")).toBeTruthy();
    const dialog = dialogs.get(target)!;
    act(() => dialog.onOpenChange(false));
    dialog.onCloseAutoFocus(new Event("close"));
    expect(document.activeElement).toBe(trigger);
  },
);
it("acknowledges a ready tray target and carries the help control across the dialog handoff", async () => {
  const previous = document.body.appendChild(document.createElement("button"));
  try {
    vi.spyOn(previous, "getClientRects").mockReturnValue([
      new DOMRect(),
    ] as unknown as DOMRectList);
    previous.focus();
    const acknowledge = vi.fn();
    await act(async () =>
      root.render(
        h(
          TrayDestination.Provider,
          { value: { target: "help", acknowledge } },
          h(SidebarUtilities),
        ),
      ),
    );
    expect(acknowledge).toHaveBeenCalledOnce();
    const help = dialogs.get("help")!;
    act(() => help.onNavigate!("unknown"));
    expect(find("help-dialog")).toBeTruthy();
    act(() => help.onNavigate!("download-location"));
    expect(find("settings-dialog")?.textContent).toBe(
      "setting-download-folder",
    );
    const close = new Event("close", { cancelable: true });
    help.onCloseAutoFocus(close);
    expect(close.defaultPrevented).toBe(true);
    const settings = dialogs.get("settings")!;
    previous.blur();
    act(() => settings.onOpenChange(false));
    settings.onCloseAutoFocus(new Event("close"));
    expect(document.activeElement).toBe(previous);
    act(() => {
      window.dispatchEvent(new Event("mesh-talk:open-about"));
    });
    expect(find("about-dialog")).toBeTruthy();
  } finally {
    previous.remove();
  }
});
it("keeps account switching, sign out, lock and theme actions distinct", async () => {
  await act(async () => root.render(h(SidebarUtilities)));
  await click("overflow");
  await click("theme-toggle");
  expect(state.toggle).toHaveBeenCalledOnce();
  await click("lock");
  expect(state.lock).toHaveBeenCalledOnce();
  await click("overflow");
  await click("switch-account");
  await click("overflow");
  await click("sign-out");
  expect(state.logout.mock.calls).toEqual([["switch"], []]);
});

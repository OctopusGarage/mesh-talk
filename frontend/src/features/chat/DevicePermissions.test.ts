// @vitest-environment jsdom
// @vitest-environment-options {"userAgent":"Macintosh"}
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { LinkedViewDialog } from "./LinkedViewDialog";
import { LaunchAtLogin } from "./settings/primitives";
import type { SettingsController } from "./settings/useSettingsController";
import { useNotificationPermission } from "@/lib/notify";
import { useSelectionOverlayPermission } from "@/lib/selectionOverlayPermission";
import { SelectionOverlayPermissionHelp } from "./SelectionOverlayPermissionHelp";
import {
  PermissionsPage,
  DevicePermissions,
  PermissionLink,
  ScreenPermissionDialog,
} from "./DevicePermissions";
const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@/lib/platform", () => ({
  isMacOverlay: vi.fn(() => true),
  supportsLinkedInputHost: () => true,
  isTauri: () => true,
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({
    t: (key: string) => key,
    i18n: { language: "zh-Hans" },
  }),
}));

it("rechecks on return, ignores stale reads and never grants on navigation", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  let resolve!: (value: string[]) => void;
  invoke.mockReturnValueOnce(
    new Promise<string[]>((done) => {
      resolve = done;
    }),
  );
  await act(async () => root.render(createElement(DevicePermissions)));
  expect(invoke).toHaveBeenCalledWith("device_permissions");
  const first = host.querySelector("button")!;
  invoke.mockRejectedValueOnce(Error("settings unavailable"));
  await act(async () => first.click());
  expect(invoke).toHaveBeenCalledWith("open_device_permission", {
    target: "screen",
    zh: true,
  });
  expect(host.textContent).toContain("notificationPermission.openFailed");
  expect(host.textContent).not.toContain("notificationPermission.granted");
  invoke.mockResolvedValueOnce({ screen: "granted" });
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  await act(async () => resolve([]));
  expect(host.textContent).toContain("notificationPermission.granted");
  await act(async () => root.unmount());
  window.dispatchEvent(new Event("focus"));
  expect(invoke).toHaveBeenCalledTimes(3);
});

it("refreshes permissions when System Settings returns without a focus event", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  invoke.mockReset().mockResolvedValueOnce({ accessibility: "unconfirmed" });
  await act(async () => root.render(createElement(DevicePermissions)));
  expect(host.textContent).toContain("permissions.off");

  await act(async () =>
    host.querySelector<HTMLButtonElement>("#permission-accessibility")!.click(),
  );
  expect(invoke).toHaveBeenLastCalledWith("open_device_permission", {
    target: "accessibility",
    zh: true,
  });

  invoke.mockResolvedValueOnce({ accessibility: "granted" });
  await act(async () => window.dispatchEvent(new Event("visibilitychange")));
  expect(host.textContent).toContain("notificationPermission.granted");
  await act(async () => root.unmount());
});

const events = vi.hoisted(() => ({ changed: () => {}, stop: vi.fn() }));
vi.mock("@tauri-apps/api/event", () => ({
  listen: async (_: string, changed: () => void) => {
    events.changed = changed;
    return events.stop;
  },
}));

it("offers first-use requests, distinguishes restricted and limited, and refreshes without focus", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  invoke.mockReset().mockResolvedValueOnce({
    camera: "prompt",
    microphone: "restricted",
    photos: "limited",
  });
  await act(async () => root.render(createElement(DevicePermissions)));
  expect(host.textContent).toContain("permissions.limited");
  expect(host.textContent).toContain("permissions.restricted");
  expect(host.querySelector("#permission-microphone")).toBeNull();
  await act(async () => {
    const camera = host.querySelector<HTMLButtonElement>("#permission-camera")!;
    camera.click();
    camera.click();
  });
  expect(invoke).toHaveBeenCalledTimes(2);
  expect(invoke).toHaveBeenCalledWith("open_device_permission", {
    target: "camera",
    request: true,
    zh: true,
  });
  invoke.mockResolvedValueOnce({ camera: "granted" });
  await act(async () => events.changed());
  expect(host.textContent).toContain("notificationPermission.granted");
  await act(async () => root.unmount());
  events.changed();
  expect(invoke).toHaveBeenCalledTimes(3);
  expect(events.stop).toHaveBeenCalled();
});

it("keeps Accessibility granted when remote input is unconfirmed", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  invoke.mockReset().mockResolvedValueOnce({
    accessibility: "granted",
    input: "unconfirmed",
    microphone: "prompt",
    camera: "restricted",
    photos: "limited",
  });
  await act(async () => root.render(createElement(DevicePermissions)));
  expect(host.querySelector("[data-review]")).toBeNull();
  expect(
    host.querySelector<HTMLButtonElement>("#permission-accessibility")
      ?.textContent,
  ).toBe("permissions.manage");
  expect(host.textContent).toContain("notificationPermission.granted");
  expect(host.textContent).not.toContain("permissions.remoteInput");
  await act(async () => root.unmount());
  host.remove();
});

it("uses the login-item owner and reports failures on the permissions page", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const setAutostartEnabled = vi.fn();
  const controller = {
    autostart: { loaded: true, on: false },
    setAutostartEnabled,
  } as unknown as SettingsController;
  await act(async () =>
    root.render(
      createElement(LaunchAtLogin, { controller, permissions: true }),
    ),
  );
  await act(async () =>
    host.querySelector<HTMLButtonElement>("#permission-login")!.click(),
  );
  expect(setAutostartEnabled).toHaveBeenCalledWith(true, "permissions");
  await act(async () =>
    root.render(
      createElement(LaunchAtLogin, {
        controller: {
          ...controller,
          autostartError: "Unavailable",
          autostart: { loaded: false, on: false },
        },
        permissions: true,
      }),
    ),
  );
  expect(host.querySelector('[role="alert"]')).not.toBeNull();
  expect(
    host.querySelector<HTMLButtonElement>("#permission-login")!.disabled,
  ).toBe(true);
  await act(async () => root.unmount());
});

it("shares inline reads, requests only on click and drops results after closing", async () => {
  const root = createRoot(
    document.body.appendChild(document.createElement("div")),
  );
  const host = document.body.lastElementChild!;
  const links = createElement(
    "div",
    null,
    createElement(PermissionLink, { target: "microphone" }),
    createElement(PermissionLink, { target: "camera" }),
  );
  invoke
    .mockReset()
    .mockResolvedValueOnce({ microphone: "prompt", camera: "denied" });
  await act(async () => root.render(links));
  expect(invoke).toHaveBeenCalledTimes(1);
  await act(async () => host.querySelector("button")!.click());
  expect(invoke).toHaveBeenLastCalledWith("open_device_permission", {
    target: "microphone",
    request: true,
    zh: true,
  });
  invoke.mockResolvedValueOnce({ microphone: "granted", camera: "restricted" });
  await act(async () => events.changed());
  expect(host.querySelectorAll("button")).toHaveLength(0);
  expect(host.textContent).toContain("permissions.restricted");
  expect(host.textContent).toContain("notificationPermission.granted");
  await act(async () => root.render(null));
  invoke.mockResolvedValueOnce({ microphone: "denied", camera: "denied" });
  await act(async () => root.render(links));
  expect(host.querySelectorAll("button")).toHaveLength(2);
  expect(invoke).toHaveBeenCalledTimes(4);
  await act(async () => root.unmount());
  host.remove();
});

it("includes notifications in review without requesting them on skip", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const previous = useNotificationPermission.getState();
  useNotificationPermission.setState({
    permission: {
      status: "prompt",
      platform: "macos",
      can_open_settings: true,
    },
  });
  invoke.mockReset().mockResolvedValueOnce({ camera: "denied" });
  await act(async () => root.render(createElement(DevicePermissions)));
  await act(async () =>
    host.querySelector<HTMLButtonElement>("[data-review]")!.click(),
  );
  expect(document.activeElement?.id).toBe("permission-camera");
  await act(async () =>
    [...host.querySelectorAll("button")]
      .find((b) => b.textContent?.includes("permissions.skip"))!
      .click(),
  );
  expect(document.activeElement?.id).toBe("permission-notifications");
  expect(document.activeElement?.textContent).toBe("permissions.enable");
  expect(invoke).toHaveBeenCalledTimes(1);
  const refresh = vi.fn().mockResolvedValue(undefined);
  useNotificationPermission.setState({ refresh });
  const action = (key: string) =>
    act(async () =>
      Array.from(host.querySelectorAll("button"))
        .find((b) => b.textContent === key)!
        .click(),
    );
  await action("permissions.finish");
  expect(host.textContent).not.toContain("permissions.finish");
  invoke.mockResolvedValueOnce({ camera: "granted" });
  await action("notificationPermission.checkAgain");
  expect(refresh).toHaveBeenCalledOnce();
  expect(invoke).toHaveBeenCalledTimes(2);
  await act(async () => root.unmount());
  useNotificationPermission.setState(previous);
  host.remove();
});

it("opens the selection guide once and replaces the action after grant", async () => {
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const previous = useSelectionOverlayPermission.getState();
  const permission = {
    status: "denied",
    platform: "macos",
    can_open_settings: true,
    can_drag: true,
  } as const;
  useSelectionOverlayPermission.setState({ permission });
  invoke.mockReset().mockResolvedValue(undefined);
  await act(async () =>
    root.render(createElement(SelectionOverlayPermissionHelp)),
  );
  expect(host.querySelectorAll("button")).toHaveLength(1);
  expect(host.textContent).toContain("notificationPermission.openSettings");
  await act(async () => {
    const button = host.querySelector("button")!;
    button.click();
    button.click();
  });
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(invoke).toHaveBeenCalledWith("open_selection_overlay_settings");
  expect(host.textContent).toContain("smartAssistant.checkNow");
  expect(host.textContent).toContain("smartAssistant.openedSettingsHint");
  invoke.mockRejectedValueOnce(new Error("unavailable"));
  await act(async () => host.querySelector("button")!.click());
  expect(host.querySelector('[role="alert"]')?.textContent).toContain(
    "smartAssistant.openSettingsFailed",
  );
  expect(host.textContent).toContain("notificationPermission.checkAgain");
  host.querySelectorAll("button")[1].focus();
  await act(async () =>
    useSelectionOverlayPermission.setState({
      permission: { ...permission, status: "granted" },
    }),
  );
  expect(host.querySelector("button")).toBeNull();
  expect(host.textContent).toContain("smartAssistant.permissionReady");
  expect(document.activeElement).toBe(host.querySelector('[role="status"]'));
  await act(async () => root.unmount());
  host.remove();
  useSelectionOverlayPermission.setState(previous);
});

it("keeps settings and recovery actions independent of native drag support", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  const snapshot = {
    screen: "unconfirmed",
    input: "unconfirmed",
    accessibility: "granted",
    camera: "denied",
  };
  invoke.mockReset().mockResolvedValueOnce({
    ...snapshot,
    drag_targets: ["screen", "input", "accessibility"],
  });
  await act(async () =>
    root.render(
      createElement(
        "div",
        null,
        createElement(DevicePermissions),
        createElement(PermissionLink, { target: "screen" }),
      ),
    ),
  );
  const action = (target: string) =>
    host.querySelector("#permission-" + target)?.textContent;
  expect(action("screen")).toBe("permissions.enable");
  expect(action("input")).toBeUndefined();
  expect(action("accessibility")).toBe("permissions.manage");
  expect(action("camera")).toBe("notificationPermission.openSettings");
  expect(host.querySelector(".lucide-grip-vertical")).toBeNull();
  const before = host.textContent;
  invoke.mockResolvedValueOnce(snapshot);
  await act(async () => events.changed());
  expect(host.textContent).toBe(before);
  expect(invoke).toHaveBeenCalledTimes(2);
  await act(async () => root.unmount());
});

it("offers settings for capture and waits for a separate retry after grant", async () => {
  const root = createRoot(document.createElement("div"));
  const retry = vi.fn();
  invoke
    .mockReset()
    .mockResolvedValueOnce({ screen: "unconfirmed", drag_targets: ["screen"] });
  await act(async () =>
    root.render(
      createElement(ScreenPermissionDialog, { close: vi.fn(), retry }),
    ),
  );
  const dialog = document.querySelector('[role="dialog"]')!;
  expect(dialog.textContent).toContain("permissions.help");
  const guide = Array.from(dialog.querySelectorAll("button")).find((b) =>
    b.textContent?.includes("notificationPermission.openSettings"),
  )!;
  await act(async () => guide.click());
  expect(invoke).toHaveBeenLastCalledWith("open_device_permission", {
    target: "screen",
    zh: true,
  });
  invoke.mockResolvedValueOnce({ screen: "granted", drag_targets: ["screen"] });
  await act(async () => events.changed());
  expect(dialog.textContent).not.toContain(
    "notificationPermission.openSettings",
  );
  expect(retry).not.toHaveBeenCalled();
  await act(async () =>
    Array.from(dialog.querySelectorAll("button"))
      .find((b) => b.textContent?.includes("screenshot.now"))!
      .click(),
  );
  expect(retry).toHaveBeenCalledOnce();
  await act(async () => root.unmount());
});

const visit = vi.hoisted(() => ({ reason: "", start: vi.fn() }));
vi.mock("@/store/linkedView", () => ({
  LinkedView: class {
    constructor(
      _peer: string,
      _owner: string,
      _host: boolean,
      private update: (s: unknown) => void,
    ) {}
    start() {
      visit.start();
      this.update({ phase: "failed", endReason: visit.reason });
      return true;
    }
    close() {}
  },
}));
it.each([
  [true, "hostControlFailed", "input"],
  [true, "prepareFailed", "screen"],
  [true, "monitorRequired", null],
  [true, "connectionLost", null],
  [false, "prepareFailed", null],
] as const)(
  "routes only local host failures to their guide (%s, %s)",
  async (host, reason, target) => {
    visit.reason = reason;
    visit.start.mockClear();
    invoke.mockReset().mockResolvedValue({
      drag_targets: ["screen", "input"],
      screen: "unconfirmed",
      input: "unconfirmed",
    });
    const root = createRoot(document.createElement("div"));
    await act(async () =>
      root.render(
        createElement(LinkedViewDialog, {
          owner: "me",
          peer: "other",
          host,
          allowed: true,
          dismiss: vi.fn(),
        }),
      ),
    );
    const guide = [...document.querySelectorAll("button")].find((b) =>
      b
        .getAttribute("aria-label")
        ?.startsWith("notificationPermission.openSettings · permissions."),
    );
    if (target) {
      expect(guide).toBeDefined();
      expect(invoke).toHaveBeenCalledTimes(1);
      await act(async () => guide!.click());
      expect(invoke).toHaveBeenLastCalledWith("open_device_permission", {
        target,
        zh: true,
      });
    } else {
      expect(guide).toBeUndefined();
      expect(invoke).not.toHaveBeenCalled();
    }
    expect(visit.start).toHaveBeenCalledOnce();
    await act(async () => root.unmount());
  },
);

it.each(["granted", "unconfirmed"])(
  "requests screen once and follows the refreshed %s status",
  async (screen) => {
    const host = document.createElement("div");
    const root = createRoot(host);
    invoke
      .mockReset()
      .mockResolvedValueOnce({
        screen: "unconfirmed",
        accessibility: "unconfirmed",
        drag_targets: ["screen", "accessibility"],
      })
      .mockResolvedValueOnce(undefined)
      .mockResolvedValueOnce({ screen });
    await act(async () => root.render(createElement(DevicePermissions)));
    const button = host.querySelector<HTMLButtonElement>("#permission-screen")!;
    expect(host.querySelector("#permission-accessibility")?.textContent).toBe(
      "permissions.enable",
    );
    await act(async () => {
      button.click();
      button.click();
    });
    expect(invoke.mock.calls).toEqual([
      ["device_permissions"],
      ["open_device_permission", { target: "screen", zh: true, request: true }],
      ["device_permissions"],
    ]);
    expect(button.textContent).toBe(
      screen === "granted"
        ? "permissions.manage"
        : "notificationPermission.openSettings",
    );
    await act(async () => button.click());
    expect(invoke).toHaveBeenLastCalledWith("open_device_permission", {
      target: "screen",
      zh: true,
    });
    await act(async () => root.unmount());
  },
);

it("keeps manual settings recovery available after a failed screen request", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  invoke
    .mockReset()
    .mockResolvedValueOnce({ screen: "unconfirmed" })
    .mockRejectedValueOnce(Error("unavailable"));
  await act(async () => root.render(createElement(DevicePermissions)));
  const button = host.querySelector<HTMLButtonElement>("#permission-screen")!;
  await act(async () => button.click());
  expect(host.textContent).toContain("notificationPermission.openFailed");
  expect(button.textContent).toBe("notificationPermission.openSettings");
  await act(async () => button.click());
  expect(invoke).toHaveBeenLastCalledWith("open_device_permission", {
    target: "screen",
    zh: true,
  });
  expect(host.textContent).not.toContain("notificationPermission.openFailed");
  await act(async () => root.unmount());
});

it("counts the shared Accessibility pane once and keeps both probes independent", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  invoke.mockReset().mockResolvedValueOnce({
    accessibility: "unconfirmed",
    input: "unconfirmed",
    screen: "unconfirmed",
    drag_targets: ["screen", "input", "accessibility"],
  });
  await act(async () => root.render(createElement(DevicePermissions)));
  expect(host.querySelector("[data-review]")?.textContent).toBe(
    "permissions.review · 2",
  );
  const button = host.querySelector<HTMLButtonElement>(
    "#permission-accessibility",
  )!;
  expect(button.textContent).toBe("permissions.enable");
  expect(host.querySelector("#permission-input")).toBeNull();
  await act(async () => button.click());
  expect(invoke).toHaveBeenLastCalledWith("open_device_permission", {
    target: "accessibility",
    zh: true,
  });
  invoke.mockResolvedValueOnce({
    accessibility: "granted",
    input: "unconfirmed",
  });
  await act(async () => events.changed());
  expect(host.textContent).not.toContain("permissions.remoteInput");
  expect(host.textContent).toContain("notificationPermission.granted");
  expect(button.textContent).toBe("permissions.manage");
  invoke.mockResolvedValueOnce({ accessibility: "granted", input: "granted" });
  await act(async () => events.changed());
  expect(button.textContent).toBe("permissions.manage");
  await act(async () => root.unmount());
});

it("uses Enable for local network without inventing a grant or a prompt", async () => {
  const host = document.createElement("div");
  const root = createRoot(host);
  invoke.mockReset().mockResolvedValueOnce({
    screen: "unconfirmed",
    accessibility: "unconfirmed",
  });
  await act(async () => root.render(createElement(DevicePermissions)));
  const button = host.querySelector<HTMLButtonElement>("#permission-network")!;
  expect(host.querySelector("[data-review]")?.textContent).toBe(
    "permissions.review · 2",
  );
  expect(button.className).toBe(
    host.querySelector("#permission-accessibility")?.className,
  );
  expect(button.textContent).toBe("permissions.enable");
  await act(async () => button.click());
  expect(invoke).toHaveBeenCalledWith("open_device_permission", {
    target: "network",
    zh: true,
  });
  expect(button.textContent).toBe("permissions.enable");
  await act(async () => root.unmount());
});

it.each(["cancel", "escape", "disable"])(
  "focuses Cancel before disabling the selection assistant and restores focus after %s",
  async (action) => {
    const { SmartAssistantSettings } =
      await import("./settings/SmartAssistantSettings");
    const { setExternalSelectionEnabled, isExternalSelectionEnabled } =
      await import("@/lib/externalSelection");
    const previous = isExternalSelectionEnabled();
    const host = document.createElement("div");
    document.body.append(host);
    const root = createRoot(host);
    try {
      invoke.mockReset().mockResolvedValue({
        status: "granted",
        platform: "macos",
        can_open_settings: true,
        can_drag: true,
      });
      setExternalSelectionEnabled(true);
      await act(async () =>
        root.render(createElement(SmartAssistantSettings, { saving: false })),
      );
      await act(async () =>
        host.querySelector<HTMLButtonElement>('[role="switch"]')!.click(),
      );
      expect(document.activeElement?.textContent).toBe("common.cancel");
      await act(async () => {
        if (action === "escape")
          document.activeElement!.dispatchEvent(
            new KeyboardEvent("keydown", {
              key: "Escape",
              bubbles: true,
              cancelable: true,
            }),
          );
        else if (action === "disable")
          Array.from(
            document.querySelectorAll<HTMLButtonElement>(
              '[role="dialog"] button',
            ),
          )
            .find((b) => b.textContent === "smartAssistant.disable")!
            .click();
        else (document.activeElement as HTMLButtonElement).click();
      });
      await vi.waitFor(() =>
        expect(document.activeElement).toBe(
          host.querySelector('[role="switch"]'),
        ),
      );
      expect(isExternalSelectionEnabled()).toBe(action !== "disable");
    } finally {
      await act(async () => root.unmount());
      host.remove();
      setExternalSelectionEnabled(previous);
    }
  },
);
it("uses Linux camera and microphone guidance without triggering native requests", async () => {
  const { isMacOverlay } = await import("@/lib/platform");
  vi.mocked(isMacOverlay).mockReturnValue(false);
  const agent = vi
    .spyOn(navigator, "userAgent", "get")
    .mockReturnValue("X11 Linux");
  const host = document.createElement("div");
  const root = createRoot(host);
  const controller = {
    autostart: { loaded: true, on: false },
    setAutostartEnabled: vi.fn(),
  } as unknown as SettingsController;
  invoke.mockReset();
  try {
    await act(async () =>
      root.render(
        createElement(PermissionsPage, {
          controller,
          presetDraft: null,
          onDraftChange: vi.fn(),
          onAgentSettings: vi.fn(),
          onVisibility: vi.fn(),
          onNotifications: vi.fn(),
        }),
      ),
    );
    expect(host.textContent?.match(/permissions\.linux/g)).toHaveLength(2);
    expect(host.querySelector("#permission-login")).toBeTruthy();
    expect(invoke).not.toHaveBeenCalledWith(
      "request_device_permission",
      expect.anything(),
    );
  } finally {
    await act(async () => root.unmount());
    agent.mockRestore();
    vi.mocked(isMacOverlay).mockReturnValue(true);
  }
});

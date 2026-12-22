// @vitest-environment jsdom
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
  DevicePermissions,
  PermissionLink,
  ScreenPermissionDialog,
} from "./DevicePermissions";
const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@/lib/platform", () => ({
  isMacOverlay: () => true,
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

it("reviews missing access without requesting the next device or equating AX with input", async () => {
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
  const click = async (selector: string) =>
    act(async () => host.querySelector<HTMLButtonElement>(selector)!.click());
  await click("[data-review]");
  expect(document.activeElement?.id).toBe("permission-input");
  expect(host.textContent).toContain("permissions.remoteInput");
  expect(host.textContent).toContain("permissions.skip");
  invoke.mockResolvedValueOnce(undefined).mockResolvedValueOnce({
    accessibility: "granted",
    input: "unconfirmed",
    microphone: "prompt",
  });
  await click("#permission-input");
  expect(invoke).toHaveBeenCalledWith("open_device_permission", {
    target: "input",
    request: true,
    zh: true,
  });
  invoke.mockResolvedValueOnce({
    accessibility: "granted",
    input: "granted",
    microphone: "prompt",
    camera: "restricted",
    photos: "limited",
  });
  await act(async () => events.changed());
  const next = [...host.querySelectorAll("button")].find((b) =>
    b.textContent?.includes("permissions.next"),
  )!;
  await act(async () => next.click());
  expect(document.activeElement?.id).toBe("permission-microphone");
  expect(invoke).toHaveBeenCalledTimes(4);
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
  await act(async () => root.unmount());
  useNotificationPermission.setState(previous);
  host.remove();
});

it("opens the selection guide once and replaces the action after grant", async () => {
  const host = document.createElement("div");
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
  expect(host.textContent).toContain("permissions.dragGuide");
  await act(async () => {
    const button = host.querySelector("button")!;
    button.click();
    button.click();
  });
  expect(invoke).toHaveBeenCalledTimes(1);
  expect(invoke).toHaveBeenCalledWith("open_selection_overlay_settings");
  await act(async () =>
    useSelectionOverlayPermission.setState({
      permission: { ...permission, status: "granted" },
    }),
  );
  expect(host.querySelector("button")).toBeNull();
  expect(host.textContent).toContain("smartAssistant.permissionReady");
  await act(async () => root.unmount());
  useSelectionOverlayPermission.setState(previous);
});

it("keeps drag guidance in supported recovery actions, not settings rows", async () => {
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
  expect(action("input")).toBe("permissions.enable");
  expect(action("accessibility")).toContain("permissions.manage");
  expect(action("camera")).not.toContain("permissions.dragGuide");
  expect(host.textContent?.match(/permissions\.dragGuide/g)).toHaveLength(1);
  invoke.mockResolvedValueOnce(snapshot);
  await act(async () => events.changed());
  expect(host.textContent).not.toContain("permissions.dragGuide");
  expect(invoke).toHaveBeenCalledTimes(2);
  await act(async () => root.unmount());
});

it("offers drag guidance for capture and waits for a separate retry after grant", async () => {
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
  expect(dialog.textContent).toContain("permissions.dragHint");
  const guide = Array.from(dialog.querySelectorAll("button")).find((b) =>
    b.textContent?.includes("permissions.dragGuide"),
  )!;
  await act(async () => guide.click());
  expect(invoke).toHaveBeenLastCalledWith("open_device_permission", {
    target: "screen",
    zh: true,
  });
  invoke.mockResolvedValueOnce({ screen: "granted", drag_targets: ["screen"] });
  await act(async () => events.changed());
  expect(dialog.textContent).not.toContain("permissions.dragGuide");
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
      b.textContent?.includes("permissions.dragGuide"),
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

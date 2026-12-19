// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { LaunchAtLogin } from "./settings/primitives";
import type { SettingsController } from "./settings/useSettingsController";
import { DevicePermissions } from "./DevicePermissions";
const invoke = vi.hoisted(() => vi.fn());
vi.mock("@tauri-apps/api/core", () => ({ invoke }));
vi.mock("@/lib/platform", () => ({
  isMacOverlay: () => true,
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
  await click("#permission-input");
  expect(invoke).toHaveBeenLastCalledWith("open_device_permission", {
    target: "input",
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
  expect(invoke).toHaveBeenCalledTimes(3);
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

// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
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

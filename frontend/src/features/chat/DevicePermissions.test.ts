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
  invoke.mockResolvedValueOnce(["screen"]);
  await act(async () => {
    window.dispatchEvent(new Event("focus"));
  });
  await act(async () => resolve([]));
  expect(host.textContent).toContain("notificationPermission.granted");
  await act(async () => root.unmount());
  window.dispatchEvent(new Event("focus"));
  expect(invoke).toHaveBeenCalledTimes(3);
});

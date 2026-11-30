// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import { AppIconSettings } from "./AppIconSettings";

const native = vi.hoisted(() => ({ invoke: vi.fn() }));
vi.mock("@tauri-apps/api/core", () => ({
  isTauri: () => true,
  invoke: native.invoke,
}));
vi.mock("react-i18next", () => ({
  useTranslation: () => ({ t: (key: string) => key }),
}));

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  native.invoke.mockReset();
});

it("shows Dock controls on macOS and hides unsupported Linux controls", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  native.invoke.mockResolvedValue(null);
  const platform = vi
    .spyOn(navigator, "userAgent", "get")
    .mockReturnValue("Macintosh");
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(AppIconSettings)));
    expect(host.textContent).toContain("settings.appIconDockDesc");
    expect(host.textContent).not.toContain("settings.appIconShortcut");
    platform.mockReturnValue("Linux x86_64");
    await act(async () => root.render(createElement(AppIconSettings)));
    expect(host.textContent).toBe("");
  } finally {
    await act(async () => root.unmount());
  }
});

it("restores the preview from disk and sends an explicit reset followed by shortcut creation", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows NT");
  native.invoke
    .mockResolvedValueOnce("aW1hZ2U=")
    .mockResolvedValueOnce(null)
    .mockResolvedValueOnce(undefined);
  const host = document.createElement("div");
  const root = createRoot(host);
  try {
    await act(async () => root.render(createElement(AppIconSettings)));
    expect(host.querySelector("img")?.getAttribute("src")).toBe(
      "data:image/png;base64,aW1hZ2U=",
    );
    const click = (name: string) =>
      act(async () => {
        Array.from(host.querySelectorAll("button"))
          .find((item) => item.textContent === name)!
          .click();
      });
    await click("settings.appIconReset");
    expect(native.invoke).toHaveBeenNthCalledWith(2, "set_custom_app_icon", {
      png: null,
    });
    expect(host.querySelector("img")).toBeNull();
    await click("settings.appIconShortcut");
    expect(native.invoke).toHaveBeenNthCalledWith(
      3,
      "create_app_icon_shortcut",
    );
    expect(host.querySelector('[role="status"]')?.textContent).toBe(
      "settings.appIconShortcutReady",
    );
  } finally {
    await act(async () => root.unmount());
  }
});

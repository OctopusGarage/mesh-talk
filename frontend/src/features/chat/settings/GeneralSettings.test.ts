// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import "@/lib/i18n";
import { useAppBrand } from "@/lib/appIconTheme";
import { GeneralSettings } from "./GeneralSettings";
import type { SettingsController } from "./useSettingsController";

afterEach(() => {
  useAppBrand.setState({ text: null, png: null, imageWait: null });
  vi.unstubAllGlobals();
});

it("interpolates the active display name into launch-at-login copy and updates switches", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const update = vi.fn().mockResolvedValue(undefined);
  const setAutostartEnabled = vi.fn().mockResolvedValue(undefined);
  const controller = {
    owner: "alice",
    identity: "alice:1",
    settings: { minimize_to_tray: false },
    saving: false,
    savedCategory: null,
    loadError: null,
    errors: {},
    autostart: { on: false, loaded: true },
    reload: vi.fn(),
    clearError: vi.fn(),
    update,
    setAutostartEnabled,
    chooseDownloadDir: vi.fn(),
    runSettingAction: vi.fn(),
  } as unknown as SettingsController;
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  try {
    await act(async () => {
      useAppBrand.setState({ text: "Ball Talk" });
      root.render(createElement(GeneralSettings, { controller }));
    });
    expect(host.textContent).toContain(
      "Start Ball Talk in the background when you sign in.",
    );
    const catalog = host.querySelector(
      'section[aria-labelledby="setting-early-access"]',
    )!;
    const entries = [...catalog.querySelectorAll("li")].map(
      (item) => item.textContent,
    );
    expect([...catalog.querySelectorAll("li")].map((item) => item.id)).toEqual([
      "setting-early-access-forum",
      "setting-early-access-moments",
      "setting-early-access-status",
      "setting-early-access-drive",
      "setting-early-access-remoteControl",
    ]);
    expect(entries).toEqual([
      expect.stringMatching(/Nearby posts.*Available by default/),
      expect.stringMatching(/Moments.*Available by default/),
      expect.stringMatching(/Today.*status.*Available by default/),
      expect.stringMatching(/My drive.*Available by default/),
      expect.stringMatching(/Remote viewing.*Off by default/),
    ]);
    expect(
      [...catalog.querySelectorAll("li")].map((item) =>
        item.getAttribute("aria-description"),
      ),
    ).toEqual([
      expect.stringContaining("Experimental"),
      expect.stringContaining("Experimental"),
      expect.stringContaining("Experimental"),
      expect.stringContaining("Preview"),
      expect.stringContaining("Experimental"),
    ]);
    expect(
      [...catalog.querySelectorAll("svg")].map((icon) =>
        icon.getAttribute("data-stage"),
      ),
    ).toEqual([
      "experimental",
      "experimental",
      "experimental",
      "preview",
      "experimental",
    ]);
    expect(update).not.toHaveBeenCalled();
    const switches = [
      ...host.querySelectorAll<HTMLButtonElement>('[role="switch"]'),
    ];
    await act(async () => switches[0].click());
    expect(setAutostartEnabled).toHaveBeenCalledWith(true);
    await act(async () => switches[1].click());
    expect(update).toHaveBeenCalledWith({ minimize_to_tray: true }, "general");
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

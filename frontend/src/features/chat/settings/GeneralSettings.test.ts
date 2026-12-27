// @vitest-environment jsdom
import { act, createElement } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, expect, it, vi } from "vitest";
import i18n from "@/lib/i18n";
vi.mock("../useSpeechReadiness", () => ({ useSpeechReadiness: () => ({}) }));
import { useAppBrand } from "@/lib/appIconTheme";
import { GeneralSettings } from "./GeneralSettings";
import type { SettingsController } from "./useSettingsController";

afterEach(() => {
  useAppBrand.setState({ text: null, brandSrc: null, imageWait: null });
  vi.unstubAllGlobals();
});

it("interpolates the active display name into launch-at-login copy and updates switches", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const update = vi.fn().mockResolvedValue(true);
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
    const toggle = (id: string) =>
      host.querySelector<HTMLButtonElement>(
        "#setting-early-access-" + id + ' [role="switch"]',
      )!;
    const action = (name: string) =>
      [...document.querySelectorAll("button")].find(
        (b) => b.textContent === name,
      )!;
    expect(toggle("remoteControl").getAttribute("aria-checked")).toBe("false");
    await act(async () => toggle("moments").click());
    update.mockResolvedValueOnce(false);
    await act(async () => action("Save").click());
    await act(async () =>
      root.render(
        createElement(GeneralSettings, {
          controller: { ...controller, settings: null },
        }),
      ),
    );
    await act(async () =>
      root.render(createElement(GeneralSettings, { controller })),
    );
    expect(action("Save")).toBeUndefined();
    update.mockClear();
    await act(async () =>
      host
        .querySelector<HTMLButtonElement>(
          '#setting-early-access-drive [role="switch"]',
        )!
        .click(),
    );
    expect(update).not.toHaveBeenCalled();
    await act(async () => action("Cancel").click());
    expect(controller.clearError).not.toHaveBeenCalled();
    expect(update).not.toHaveBeenCalled();
    await act(async () => toggle("drive").click());
    expect(toggle("drive").getAttribute("aria-description")).toContain(
      "Preview",
    );
    await act(async () =>
      root.render(
        createElement(GeneralSettings, {
          controller: { ...controller, saving: true },
        }),
      ),
    );
    expect(action("Close").disabled).toBe(true);
    expect(action("Cancel").disabled).toBe(true);
    expect(action("Saving…").disabled).toBe(true);
    await act(async () =>
      root.render(createElement(GeneralSettings, { controller })),
    );
    expect(action("Close").disabled).toBe(false);
    update.mockResolvedValueOnce(false);
    await act(async () => action("Save").click());
    expect(action("Save")).toBeDefined();
    await act(async () => action("Save").click());
    const paused = {
      drive: false,
      driveSharing: false,
      forum: true,
      moments: true,
      status: true,
      remoteControl: false,
    };
    expect(update).toHaveBeenLastCalledWith(
      { optional_features: paused },
      "general",
    );
    controller.settings!.optional_features = { ...paused, driveSharing: true };
    await act(async () =>
      root.render(createElement(GeneralSettings, { controller })),
    );
    await act(async () => toggle("drive").click());
    expect(update).toHaveBeenLastCalledWith(
      { optional_features: { ...paused, drive: true } },
      "general",
    );
    await act(async () => action("Turn all off").click());
    await act(async () => action("Save").click());
    expect(update).toHaveBeenLastCalledWith(
      {
        optional_features: {
          ...paused,
          forum: false,
          moments: false,
          status: false,
        },
      },
      "general",
    );
    const switches = [
      ...host.querySelectorAll<HTMLButtonElement>('[role="switch"]'),
    ];
    await act(async () => switches[0].click());
    expect(setAutostartEnabled).toHaveBeenCalledWith(true);
    await act(async () => switches[1].click());
    expect(update).toHaveBeenCalledWith({ minimize_to_tray: true }, "general");
    await act(async () => action(i18n.t("earlyAccess.reset")).click());
    expect(update).toHaveBeenLastCalledWith(
      {
        optional_features: expect.objectContaining({
          drive: true,
          forum: true,
        }),
      },
      "general",
    );
    controller.settings!.optional_features = { ...paused, drive: true };
    await act(async () =>
      root.render(createElement(GeneralSettings, { controller })),
    );
    update.mockClear();
    const sharing = host.querySelectorAll<HTMLButtonElement>(
      '#setting-early-access-drive [role="switch"]',
    )[1];
    await act(async () => sharing.click());
    expect(action(i18n.t("earlyAccess.sharing"))).toBeDefined();
    await act(async () => action("Close").click());
    expect(update).not.toHaveBeenCalled();
    expect(action(i18n.t("earlyAccess.sharing"))).toBeUndefined();
    vi.stubGlobal("__TAURI_INTERNALS__", {});
    const mac = vi
      .spyOn(navigator, "userAgent", "get")
      .mockReturnValue("Macintosh");
    try {
      await act(async () =>
        root.render(createElement(GeneralSettings, { controller })),
      );
      await act(async () =>
        host.querySelector<HTMLButtonElement>("#setting-speech-auto")!.click(),
      );
      expect(update).toHaveBeenLastCalledWith(
        { speech_auto_transcribe: true },
        "general",
      );
      const language = host.querySelector<HTMLSelectElement>(
        "#setting-speech-language",
      )!;
      const next = language.options[1].value;
      await act(async () => {
        language.value = next;
        language.dispatchEvent(new Event("change", { bubbles: true }));
      });
      expect(update).toHaveBeenLastCalledWith(
        { speech_language: next, speech_auto_transcribe: false },
        "general",
      );
    } finally {
      mac.mockRestore();
    }
  } finally {
    await act(async () => root.unmount());
    host.remove();
  }
});

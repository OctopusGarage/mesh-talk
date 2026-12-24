// @vitest-environment jsdom
import { act, createElement, useContext, useState } from "react";
import { MarketplaceSourceFilter } from "@/components/usePackMarketplaces";
import { createRoot } from "react-dom/client";
import { AppearanceSettings } from "./AppearanceSettings";
import {
  useLanguageChoice,
  type SettingsController,
} from "./useSettingsController";
import { usePacks } from "@/store/packs";
import { useTheme } from "@/lib/theme";
import { setLanguage, prepareAccountLanguage } from "@/lib/i18n";
import { expect, it, vi } from "vitest";
import {
  AppearanceMarketplace,
  type AppearanceMarketCategory,
} from "./AppearanceMarketplace";

vi.mock("react-i18next", async (original) => ({
  ...(await original<typeof import("react-i18next")>()),
  useTranslation: () => ({ t: (key: string) => key, i18n: { language: "en" } }),
}));
vi.mock("@/lib/i18n", async (original) => ({
  ...(await original<typeof import("@/lib/i18n")>()),
  setLanguage: vi.fn(),
  prepareAccountLanguage: vi.fn().mockResolvedValue(true),
}));
vi.mock("@/lib/usePack", () => ({ useThemePreview: vi.fn(() => ({})) }));
vi.mock("@tauri-apps/api/core", async (original) => ({
  ...(await original<typeof import("@tauri-apps/api/core")>()),
  isTauri: () => true,
  invoke: vi.fn().mockResolvedValue({ customized: false }),
}));
vi.mock("./AppIconMarketplace", () => ({
  AppIconMarketplace: () => createElement("output", null, "icons"),
}));
vi.mock("@/components/PackManager", () => ({
  PackManager: function FilterProbe({
    kind,
    category,
  }: {
    kind: string;
    category?: string;
  }) {
    const filter = useContext(MarketplaceSourceFilter)!;
    return createElement(
      "div",
      null,
      createElement("output", null, category ?? kind),
      createElement(
        "button",
        {
          "data-testid": "select-custom-source",
          onClick: () => filter[1]("custom"),
        },
        filter[0] || "All sources",
      ),
    );
  },
}));

it("mounts only the requested pack browser and supports both avatar audiences", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const host = document.createElement("div");
  const root = createRoot(host);
  function Hub({ native }: { native: boolean }) {
    const [category, setCategory] = useState<AppearanceMarketCategory | null>(
      null,
    );
    return createElement(AppearanceMarketplace, {
      category,
      onCategoryChange: setCategory,
      iconMarketplace: native ? createElement("output", null, "icons") : null,
    });
  }
  const toggle = () =>
    host.querySelector<HTMLButtonElement>(
      '[data-testid="appearance-marketplace-toggle"]',
    )!;
  const switchTo = async (label: string) => {
    const button = Array.from(host.querySelectorAll("button")).find(
      (item) => item.textContent === label,
    )!;
    await act(async () => button.click());
  };
  try {
    await act(async () => root.render(createElement(Hub, { native: false })));
    expect(host.querySelector("output")).toBeNull();
    await act(async () => toggle().click());
    expect(host.querySelector("output")?.textContent).toBe("theme");
    expect(host.textContent).not.toContain("settings.appIcon");
    const sourceControl = () =>
      host.querySelector<HTMLButtonElement>(
        '[data-testid="select-custom-source"]',
      )!;
    await act(async () => sourceControl().click());
    await switchTo("packs.marketAvatars");
    expect(sourceControl().textContent).toBe("custom");
    expect(host.querySelector("output")?.textContent).toBe("personal");
    const select = host.querySelector("select")!;
    await act(async () => {
      select.value = "group";
      select.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(host.querySelector("output")?.textContent).toBe("group");
    await switchTo("composer.stickers");
    expect(host.querySelector("output")?.textContent).toBe("sticker");
    await act(async () => root.render(createElement(Hub, { native: true })));
    await switchTo("settings.appIcon");
    expect(host.querySelectorAll("output")).toHaveLength(1);
    expect(host.querySelector("output")?.textContent).toBe("icons");
    await act(async () => toggle().click());
    expect(host.querySelector("output")).toBeNull();
    await act(async () => toggle().click());
    expect(sourceControl().textContent).toBe("All sources");
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("opens the requested appearance category, focuses its toggle, and keeps installed themes and wallpaper accessible", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Macintosh");
  const controller: Omit<SettingsController, "languageChoice"> = {
    owner: null,
    identity: null,
    layoutErrors: {},
    layoutEdits: [[], vi.fn()],
    latestLayout: { current: {} },
    confirmedLayout: [{}, vi.fn()],
    settings: null,
    saving: false,
    savingCategory: undefined,
    savedCategory: null,
    loadError: null,
    errors: {},
    autostartError: undefined,
    autostart: { on: false, loaded: false },
    reload: vi.fn(),
    clearError: vi.fn(),
    update: vi.fn(),
    setAutostartEnabled: vi.fn(),
    choosingFolder: false,
    chooseDownloadDir: vi.fn(),
    runSettingAction: vi.fn(),
  };
  const originalPacks = usePacks.getState();
  const originalTheme = useTheme.getState();
  const setTheme = vi.fn();
  let finish!: (prepared: boolean) => void;
  const prepareTheme = vi
    .fn()
    .mockImplementationOnce(
      () =>
        new Promise<boolean>((resolve) => {
          finish = resolve;
        }),
    )
    .mockResolvedValueOnce(true);
  usePacks.setState({ packs: [], prepareTheme });
  useTheme.setState({ set: setTheme, wallpaperEnabled: false });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const click = (name: string) =>
    act(async () =>
      [...host.querySelectorAll("button")]
        .find((button) => button.textContent === name)!
        .click(),
    );
  try {
    function Appearance() {
      const languageChoice = useLanguageChoice(null);
      return createElement(AppearanceSettings, {
        controller: { ...controller, languageChoice },
      });
    }
    await act(async () => root.render(createElement(Appearance)));
    expect(host.textContent).not.toContain("redesign.personalThemes");
    vi.mocked(prepareAccountLanguage).mockResolvedValueOnce(false);
    const language =
      host.querySelector<HTMLSelectElement>("#setting-language")!;
    await act(async () => {
      language.value = "ja";
      language.dispatchEvent(new Event("change", { bubbles: true }));
    });
    expect(setLanguage).not.toHaveBeenCalled();
    await click("common.retry · settings.language");
    expect(setLanguage).toHaveBeenCalledWith("ja");
    const wallpaper =
      host.querySelector<HTMLButtonElement>("#setting-wallpaper")!;
    await act(async () => wallpaper.click());
    expect(wallpaper.getAttribute("aria-checked")).toBe("true");
    await act(async () =>
      usePacks.setState({
        packs: [
          {
            format: 1,
            kind: "theme",
            base: "dark",
            colors: {},
            name: "Forest",
            id: "forest",
            version: "1.0.0",
          },
        ],
      }),
    );
    expect(host.textContent).toContain("redesign.personalThemes");
    await click("Forest");
    expect(host.textContent).toContain("settings.themePreparing");
    await act(async () => root.render(null));
    const installed = usePacks.getState().packs;
    usePacks.setState({ packs: [] });
    await act(async () => finish(true));
    await act(async () => root.render(createElement(Appearance)));
    expect(host.textContent).not.toContain("settings.themePreparing");
    expect(host.querySelector('[role="alert"]')?.textContent).toContain(
      "settings.themeApplyFailed",
    );
    expect(setTheme).not.toHaveBeenCalled();
    expect(host.querySelector('[role="alert"]')?.textContent).toContain(
      "common.dismiss",
    );
    await act(async () => usePacks.setState({ packs: installed }));
    await click("common.retry · settings.theme");
    expect(setTheme).toHaveBeenCalledWith("forest");
    await click("packs.browseThemes");
    const toggle = host.querySelector(
      '[data-testid="appearance-marketplace-toggle"]',
    );
    expect(document.activeElement).toBe(toggle);
    expect(host.querySelector("output")?.textContent).toBe("theme");
    await click("settings.appIconChange");
    await click("settings.appIconMarketplaceOpen");
    expect(document.activeElement).toBe(toggle);
    expect(host.querySelector("output")?.textContent).toBe("icons");

    const panel = document.createElement("div");
    panel.id = "settings-category-panel";
    panel.scrollTop = 10;
    panel.getBoundingClientRect = () => ({ top: 100 }) as DOMRect;
    host.getBoundingClientRect = () => ({ top: 145 }) as DOMRect;
    panel.append(host);
    document.body.append(panel);
    const section = host.lastElementChild as HTMLElement;
    section.getBoundingClientRect = () => ({ top: 145 }) as DOMRect;
    await click("packs.browseThemes");
    expect(panel.scrollTop).toBe(55);
    await act(async () => (toggle as HTMLButtonElement).click());
    expect(host.querySelector("output")).toBeNull();
    const currentLanguage =
      host.querySelector<HTMLSelectElement>("#setting-language")!;
    let finishLanguage!: (ok: boolean) => void;
    vi.mocked(prepareAccountLanguage).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finishLanguage = resolve;
        }),
    );
    await act(async () => {
      currentLanguage.value = "es";
      currentLanguage.dispatchEvent(new Event("change", { bubbles: true }));
    });
    const cancel = host.querySelector<HTMLButtonElement>(
      "#language-status button",
    )!;
    act(() => {
      cancel.focus();
      cancel.click();
    });
    expect(document.activeElement).toBe(currentLanguage);
    await act(async () => finishLanguage(true));
    expect(setLanguage).not.toHaveBeenCalledWith("es");
    await click("packs.browseMarket");
    expect(host.querySelector("output")?.textContent).toBe("theme");
    vi.mocked(prepareAccountLanguage).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finishLanguage = resolve;
        }),
    );
    await act(async () => {
      currentLanguage.value = "ko";
      currentLanguage.dispatchEvent(new Event("change", { bubbles: true }));
    });
    const focusedCancel = host.querySelector<HTMLButtonElement>(
      "#language-status button",
    )!;
    act(() => focusedCancel.focus());
    await act(async () => finishLanguage(true));
    expect(document.activeElement).toBe(currentLanguage);
    expect(setLanguage).toHaveBeenCalledWith("ko");
    panel.remove();
  } finally {
    await act(async () => root.unmount());
    host.remove();
    usePacks.setState(originalPacks);
    useTheme.setState(originalTheme);
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
    localStorage.clear();
  }
});

it("keeps the latest language preparation alive when Settings closes", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const root = createRoot(document.createElement("div"));
  let choice!: ReturnType<typeof useLanguageChoice>;
  function Control() {
    choice = useLanguageChoice(null);
    return null;
  }
  let finish!: (ok: boolean) => void;
  vi.mocked(setLanguage).mockClear();
  vi.mocked(prepareAccountLanguage).mockImplementationOnce(
    () =>
      new Promise((resolve) => {
        finish = resolve;
      }),
  );
  try {
    await act(async () => root.render(createElement(Control)));
    let pending!: Promise<void>;
    await act(async () => {
      pending = choice.chooseLanguage("ja");
    });
    await act(async () => root.render(null));
    await act(async () => {
      finish(true);
      await pending;
    });
    expect(setLanguage).toHaveBeenCalledWith("ja");
    await act(async () => root.render(createElement(Control)));
    vi.mocked(prepareAccountLanguage).mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          finish = resolve;
        }),
    );
    await act(async () => {
      pending = choice.chooseLanguage("es");
    });
    await act(async () => {
      choice.cancelLanguage();
      finish(true);
      await pending;
    });
    expect(setLanguage).toHaveBeenCalledTimes(1);
    expect(choice.loadingLanguage).toBeUndefined();
    await act(async () => choice.cancelLanguage());
    vi.mocked(prepareAccountLanguage).mockRejectedValueOnce(
      new Error("language unavailable"),
    );
    await act(async () => choice.chooseLanguage("ko"));
    expect(choice.failedLanguage).toBe("ko");
    await act(async () => choice.chooseLanguage("en"));
    expect(choice.failedLanguage).toBeUndefined();
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});

it("keeps platform theme save retry separate from missing pack preparation and preview retry", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const { ThemePicker } = await import("../ThemePicker");
  const { useAppearanceWrites } = await import("@/lib/appearancePersistence");
  const { useThemePreview } = await import("@/lib/usePack");
  const retry = vi.fn(),
    saveRetry = vi.fn(),
    set = vi.fn();
  vi.mocked(useThemePreview).mockImplementation(
    (id, _wallpaper, visible) =>
      ({
        error: id === "dark" && visible,
        retry,
        loading: false,
        value: undefined,
      }) as ReturnType<typeof useThemePreview>,
  );
  const old = useTheme.getState(),
    packs = usePacks.getState(),
    writes = useAppearanceWrites.getState();
  const observers = new Map<
    Element,
    (entries: { isIntersecting: boolean }[]) => void
  >();
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      constructor(
        private readonly callback: (
          entries: { isIntersecting: boolean }[],
        ) => void,
      ) {}
      observe(element: Element) {
        observers.set(element, this.callback);
      }
      disconnect() {
        for (const [el, cb] of observers)
          if (cb === this.callback) observers.delete(el);
      }
    },
  );
  const pack = {
    format: 1 as const,
    id: "forest",
    name: "Forest",
    version: "1.0.0",
    kind: "theme" as const,
    base: "dark" as const,
    colors: {},
  };
  useTheme.setState({ theme: "dark", set });
  usePacks.setState({ packs: [pack], prepareTheme: async () => false });
  useAppearanceWrites.setState({
    theme: {
      state: "failed",
      value: "dark",
      error: "failed",
      retry: saveRetry,
    },
  });
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const click = (label: string) =>
    act(async () =>
      Array.from(host.querySelectorAll("button"))
        .find((b) => b.textContent === label)!
        .click(),
    );
  try {
    await act(async () => root.render(createElement(ThemePicker)));
    expect(observers.size).toBeGreaterThan(0);
    await act(async () => {
      for (const cb of observers.values()) cb([{ isIntersecting: true }]);
    });
    await click("common.retry · common.save");
    expect(saveRetry).toHaveBeenCalledOnce();
    expect(document.activeElement?.id).toBe("theme-card-dark");
    await click("common.retry · settings.chatLayout.preview");
    expect(retry).toHaveBeenCalledOnce();
    await click("Forest");
    expect(set).not.toHaveBeenCalled();
    await act(async () => usePacks.setState({ packs: [] }));
    await click("common.dismiss");
    expect(document.activeElement?.id).toBe("theme-card-dark");
    await act(async () => useTheme.setState({ theme: "forest" }));
    expect(host.textContent).toContain("settings.themeUnavailable");
    await act(async () =>
      usePacks.setState({ packs: [pack], selectedTheme: pack }),
    );
    expect(host.textContent).not.toContain("settings.themeUnavailable");
    await act(async () => usePacks.setState({ selectedTheme: undefined }));
    expect(host.textContent).not.toContain("settings.themeUnavailable");
    for (const success of [true, false]) {
      let settle!: (ok: boolean) => void;
      await act(async () =>
        usePacks.setState({
          prepareTheme: () =>
            new Promise((resolve) => {
              settle = resolve;
            }),
        }),
      );
      await click("Forest");
      await act(async () =>
        host.querySelector<HTMLButtonElement>("#theme-card-light")!.click(),
      );
      await act(async () => settle(success));
      expect(set).toHaveBeenLastCalledWith("light");
      expect(host.textContent).not.toContain("settings.themeApplyFailed");
      expect(host.textContent).not.toContain("settings.themePreparing");
    }
    expect(useThemePreview).toHaveBeenCalled();
  } finally {
    act(() => root.unmount());
    host.remove();
    useTheme.setState(old, true);
    usePacks.setState(packs, true);
    useAppearanceWrites.setState(writes, true);
    vi.mocked(useThemePreview).mockReset();
    vi.unstubAllGlobals();
  }
});
